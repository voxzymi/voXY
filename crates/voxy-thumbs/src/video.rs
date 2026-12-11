//! Video frames for thumbnails (design note §3, T4).
//!
//! The service opens its **own** decoders, on its own decode thread: the viewport's playback decoders
//! are never seeked by thumbnail work. A few decoders stay open (warm) for
//! the next request on the same file; a file changed on disk is reopened.
//! Waiting for a frame is bounded by the job's deadline and checks the
//! cancel token between decode steps; on timeout the frame is skipped and
//! the thumbnail is marked approximate (memory only, made again later).

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError, mpsc};
use std::thread::JoinHandle;
use std::time::Instant;

use voxy_core::{FrameRate, Time};
use voxy_media::VideoFrame;
use voxy_media::video::{DecodeOptions, HwAccel, SeekPlan, Step, VideoDecoder};

use crate::gpu::ThumbVideo;
use crate::key::FileStamp;
use crate::service::CancelToken;

/// Decoders kept open between requests (§6: at most 2 warm decoders).
pub const WARM_DECODERS: usize = 2;

struct Warm {
    path: PathBuf,
    stamp: Option<FileStamp>,
    decoder: VideoDecoder,
    used: Instant,
}

type Reply = Result<Option<Arc<VideoFrame>>, String>;

struct Request {
    path: PathBuf,
    time: Time,
    snap: bool,
    deadline: Instant,
    cancel: CancelToken,
    reply: mpsc::Sender<Reply>,
}

/// The thumbnail service's own video decoders. FFmpeg decoders cannot move
/// between threads, so they live on one decode thread, started on first use;
/// callers wait for its answer.
pub struct VideoPool {
    sender: Mutex<Option<mpsc::Sender<Request>>>,
    thread: Mutex<Option<JoinHandle<()>>>,
    warm: Arc<AtomicUsize>,
    options: DecodeOptions,
    capacity: usize,
}

impl std::fmt::Debug for VideoPool {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("VideoPool")
            .field("warm", &self.warm())
            .finish_non_exhaustive()
    }
}

impl Default for VideoPool {
    fn default() -> Self {
        VideoPool {
            sender: Mutex::new(None),
            thread: Mutex::new(None),
            warm: Arc::new(AtomicUsize::new(0)),
            // Software decode with few threads: small frames, many files.
            options: DecodeOptions {
                hardware: HwAccel::Off,
                threads: Some(2),
            },
            capacity: WARM_DECODERS,
        }
    }
}

impl Drop for VideoPool {
    fn drop(&mut self) {
        lock(&self.sender).take();
        if let Some(t) = lock(&self.thread).take() {
            let _ = t.join();
        }
    }
}

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

/// State of the decode thread.
struct Decoders {
    warm: Vec<Warm>,
    options: DecodeOptions,
    capacity: usize,
    count: Arc<AtomicUsize>,
}

impl Decoders {
    fn take(&mut self, path: &Path) -> Result<Warm, String> {
        let stamp = FileStamp::of(path);
        if let Some(i) = self.warm.iter().position(|w| w.path == path) {
            let w = self.warm.swap_remove(i);
            if w.stamp == stamp {
                return Ok(w);
            }
        }
        let decoder = VideoDecoder::open(path, self.options).map_err(|e| e.to_string())?;
        Ok(Warm {
            path: path.to_path_buf(),
            stamp,
            decoder,
            used: Instant::now(),
        })
    }

    fn put_back(&mut self, mut w: Warm) {
        w.used = Instant::now();
        self.warm.push(w);
        while self.warm.len() > self.capacity {
            let oldest = self
                .warm
                .iter()
                .enumerate()
                .min_by_key(|(_, w)| w.used)
                .map_or(0, |(i, _)| i);
            self.warm.swap_remove(oldest);
        }
    }

    fn answer(&mut self, r: &Request) -> Reply {
        let mut w = self.take(&r.path)?;
        // Scrub positions take the keyframe at or before the target: one
        // seek, no decoding forward.
        let mut steps_left = (r.snap && w.decoder.plan(r.time) == SeekPlan::Seek).then_some(1);
        loop {
            if r.cancel.is_cancelled() || Instant::now() > r.deadline {
                self.put_back(w);
                return Ok(None);
            }
            match w.decoder.step_toward(r.time) {
                Ok(Step::Ready) => break,
                Ok(Step::Continue) => {
                    if let Some(n) = steps_left.as_mut() {
                        *n -= 1;
                        if *n == 0 {
                            break;
                        }
                    }
                }
                // The decoder is in an unknown state: drop it.
                Err(e) => return Err(e.to_string()),
            }
        }
        let frame = w.decoder.current_frame().map_err(|e| e.to_string());
        self.put_back(w);
        frame.map(Some)
    }

    fn run(mut self, requests: &mpsc::Receiver<Request>) {
        while let Ok(r) = requests.recv() {
            let reply = self.answer(&r);
            self.count.store(self.warm.len(), Ordering::Relaxed);
            let _ = r.reply.send(reply);
        }
    }
}

impl VideoPool {
    /// Number of decoders currently open.
    pub fn warm(&self) -> usize {
        self.warm.load(Ordering::Relaxed)
    }

    fn sender(&self) -> Result<mpsc::Sender<Request>, String> {
        let mut sender = lock(&self.sender);
        if let Some(s) = sender.as_ref() {
            return Ok(s.clone());
        }
        let (tx, rx) = mpsc::channel();
        let (options, capacity, count) = (self.options, self.capacity, self.warm.clone());
        let thread = std::thread::Builder::new()
            .name("voxy-thumbs-decode".into())
            .spawn(move || {
                // Built on the thread: decoders never cross threads.
                let decoders = Decoders {
                    warm: Vec::new(),
                    options,
                    capacity,
                    count,
                };
                decoders.run(&rx);
            })
            .map_err(|e| format!("could not start the video decode thread: {e}"))?;
        *lock(&self.thread) = Some(thread);
        *sender = Some(tx.clone());
        Ok(tx)
    }
}

impl ThumbVideo for VideoPool {
    fn frame(
        &self,
        path: &Path,
        time: Time,
        snap: bool,
        deadline: Instant,
        cancel: &CancelToken,
    ) -> Reply {
        let (reply, answer) = mpsc::channel();
        self.sender()?
            .send(Request {
                path: path.to_path_buf(),
                time,
                snap,
                deadline,
                cancel: cancel.clone(),
                reply,
            })
            .map_err(|_| "the video decode thread stopped".to_owned())?;
        answer
            .recv()
            .map_err(|_| "the video decode thread stopped".to_owned())?
    }

    fn probe(&self, path: &Path) -> Option<([u32; 2], Option<Time>, Option<FrameRate>)> {
        let info = voxy_media::video::probe(path).ok()?;
        let v = info.video?;
        Some((
            [v.width, v.height],
            v.duration.or(info.duration),
            v.frame_rate,
        ))
    }
}
