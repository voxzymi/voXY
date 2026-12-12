//! The export loop and the background job that runs it.
//!
//! [`run`] is the loop: render frame, write frame, report progress, check
//! for cancel. It is generic over where frames come from ([`FrameRenderer`])
//! and where they go ([`FrameSink`]), so the loop is tested without a GPU
//! and later formats (MP4, GIF) only add a sink.
//!
//! [`ExportJob`] runs the loop on its own thread with a [`GpuRenderer`]
//! that calls [`voxy_render::render_frame`], the same evaluate, plan and
//! compositor path the viewport uses, with its own [`Compositor`] so
//! nothing the viewport or a thumbnail does (zoom, preview resolution,
//! effect solo, cached targets) can reach the exported pixels.

use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::{Receiver, TryRecvError, channel};
use std::sync::{Arc, Mutex, PoisonError};
use std::thread::JoinHandle;

use voxy_core::external::ExternalEffects;
use voxy_core::{AssetId, CompId, Document, FrameRate};
use voxy_render::{Compositor, FrameRequest, OutputAlpha, RenderSettings, RgbaImage};

use crate::png::{PngSequence, PngSettings};
use crate::range::{RangeChoice, resolve_range};
use crate::size::{SizeChoice, export_settings, resolve_scale};
use crate::video::BlockingVideo;
use crate::{ExportError, FrameRange};

/// Where rendered frames come from.
pub trait FrameRenderer {
    /// Renders composition frame `frame`.
    fn render(&mut self, frame: i64) -> Result<RgbaImage, ExportError>;

    /// Things worth telling the user once the export ends (missing media,
    /// effects that passed the image through).
    fn warnings(&self) -> Vec<String> {
        Vec::new()
    }
}

/// Where rendered frames go.
pub trait FrameSink {
    /// Writes the frame at position `index` in the range (0 is the first).
    fn write(&mut self, index: u64, image: &RgbaImage) -> Result<(), ExportError>;

    /// Called once after the last frame.
    fn finish(&mut self) -> Result<(), ExportError> {
        Ok(())
    }

    /// Called instead of [`FrameSink::finish`] after a cancel or an error:
    /// removes anything incomplete.
    fn abort(&mut self) {}
}

/// Frames done out of the total, shared between the job and the UI.
#[derive(Debug, Default)]
pub struct Progress {
    done: AtomicU64,
    total: AtomicU64,
}

impl Progress {
    /// Frames written so far and the total.
    pub fn get(&self) -> (u64, u64) {
        (
            self.done.load(Ordering::Acquire),
            self.total.load(Ordering::Acquire),
        )
    }

    /// Written fraction, 0 to 1.
    pub fn fraction(&self) -> f32 {
        let (done, total) = self.get();
        if total == 0 {
            0.0
        } else {
            (done as f64 / total as f64) as f32
        }
    }
}

/// How a finished export ended.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Summary {
    /// Frames written.
    pub frames: u64,
    /// The export was cancelled before the last frame. Files already
    /// written are kept and complete.
    pub cancelled: bool,
    pub warnings: Vec<String>,
}

/// Renders every frame of `range` into `sink`, updating `progress` after
/// each written frame and stopping between frames once `cancel` is set.
/// After a cancel or an error the sink is aborted, so no partial file is
/// left; frames written before stay.
pub fn run(
    renderer: &mut dyn FrameRenderer,
    sink: &mut dyn FrameSink,
    range: FrameRange,
    cancel: &AtomicBool,
    progress: &Progress,
    on_frame: &dyn Fn(),
) -> Result<Summary, ExportError> {
    progress.total.store(range.len(), Ordering::Release);
    progress.done.store(0, Ordering::Release);
    let mut done = 0u64;
    let result = (|| {
        for (index, frame) in range.frames().enumerate() {
            if cancel.load(Ordering::Acquire) {
                return Ok(true);
            }
            let image = renderer.render(frame)?;
            if cancel.load(Ordering::Acquire) {
                return Ok(true);
            }
            sink.write(index as u64, &image)?;
            done += 1;
            progress.done.store(done, Ordering::Release);
            on_frame();
        }
        Ok(false)
    })();
    match result {
        Ok(false) => {
            if let Err(e) = sink.finish() {
                sink.abort();
                return Err(e);
            }
            Ok(Summary {
                frames: done,
                cancelled: false,
                warnings: renderer.warnings(),
            })
        }
        Ok(true) => {
            sink.abort();
            Ok(Summary {
                frames: done,
                cancelled: true,
                warnings: renderer.warnings(),
            })
        }
        Err(e) => {
            sink.abort();
            Err(e)
        }
    }
}

/// Which output format to write. Only PNG sequences exist in this build;
/// MP4 and GIF are planned (docs/progress.md, G1).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Output {
    PngSequence(PngSettings),
}

/// Everything an export needs besides the document and the GPU.
#[derive(Debug, Clone, PartialEq)]
pub struct ExportRequest {
    pub comp: CompId,
    pub range: RangeChoice,
    pub size: SizeChoice,
    pub output: Output,
}

/// A request resolved against a document: what will actually be written.
#[derive(Debug, Clone, PartialEq)]
pub struct ExportPlan {
    pub comp: CompId,
    pub frame_rate: FrameRate,
    pub range: FrameRange,
    pub settings: RenderSettings,
    /// Output size in pixels.
    pub size: (u32, u32),
}

impl ExportPlan {
    /// Resolves `request` against `doc`, checking the range and size. Files
    /// are checked separately, when the job starts.
    pub fn new(doc: &Document, request: &ExportRequest) -> Result<Self, ExportError> {
        let comp = doc.comp(request.comp).ok_or(ExportError::NoComposition)?;
        let range = resolve_range(comp, request.range)?;
        let settings = export_settings(resolve_scale(comp.width, comp.height, request.size)?);
        Ok(ExportPlan {
            comp: comp.id,
            frame_rate: comp.frame_rate,
            range,
            size: settings.output_size(comp.width, comp.height),
            settings,
        })
    }

    /// The request for composition frame `frame`: straight alpha, every
    /// effect, at the export scale.
    pub fn frame_request(&self, frame: i64) -> FrameRequest {
        FrameRequest {
            comp: self.comp,
            time: self.frame_rate.frame_to_time(frame),
            settings: self.settings,
            alpha: OutputAlpha::Straight,
        }
    }
}

/// The GPU an export renders on. The app passes eframe's device and queue
/// (the viewport's), so preview and export run on the same adapter; tests
/// pass a headless one.
#[derive(Debug, Clone)]
pub struct ExportGpu {
    pub device: voxy_render::wgpu::Device,
    pub queue: voxy_render::wgpu::Queue,
    /// Runs OpenFX effects; `None` passes them through (and says so).
    pub external: Option<Arc<dyn ExternalEffects>>,
}

/// Renders export frames through [`voxy_render::render_frame`].
#[derive(Debug)]
pub struct GpuRenderer {
    gpu: ExportGpu,
    compositor: Compositor,
    doc: Arc<Document>,
    plan: ExportPlan,
    video: BlockingVideo,
    missing: Vec<AssetId>,
    external_errors: Vec<String>,
}

impl GpuRenderer {
    /// A renderer with its own compositor. `asset_root` resolves relative
    /// media paths, as in the viewport.
    pub fn new(
        gpu: ExportGpu,
        doc: Arc<Document>,
        asset_root: Option<PathBuf>,
        plan: ExportPlan,
    ) -> Result<Self, ExportError> {
        let max = gpu.device.limits().max_texture_dimension_2d;
        let (width, height) = plan.size;
        if width > max || height > max {
            return Err(ExportError::TooLarge { width, height, max });
        }
        let mut compositor = Compositor::new(&gpu.device);
        compositor.set_asset_root(asset_root.clone());
        compositor.set_external(gpu.external.clone());
        Ok(GpuRenderer {
            video: BlockingVideo::new(doc.clone(), asset_root),
            gpu,
            compositor,
            doc,
            plan,
            missing: Vec::new(),
            external_errors: Vec::new(),
        })
    }
}

impl FrameRenderer for GpuRenderer {
    fn render(&mut self, frame: i64) -> Result<RgbaImage, ExportError> {
        let request = self.plan.frame_request(frame);
        let (image, report) = voxy_render::render_frame(
            &mut self.compositor,
            &self.gpu.device,
            &self.gpu.queue,
            &self.doc,
            &self.video,
            &request,
        )
        .ok_or(ExportError::NoComposition)?
        .map_err(|e| ExportError::Render {
            frame,
            reason: e.to_string(),
        })?;
        if !report.pending_video.is_empty() {
            let reason = self.video.take_error().unwrap_or_else(|| {
                format!(
                    "{} video layer(s) had no frame to show",
                    report.pending_video.len()
                )
            });
            return Err(ExportError::Video { frame, reason });
        }
        for a in report.missing_assets {
            if !self.missing.contains(&a) {
                self.missing.push(a);
            }
        }
        for (_, why) in report.external_errors {
            if !self.external_errors.contains(&why) {
                self.external_errors.push(why);
            }
        }
        Ok(image)
    }

    fn warnings(&self) -> Vec<String> {
        let mut out = Vec::new();
        if !self.missing.is_empty() {
            out.push(format!(
                "{} missing media file(s) were left out.",
                self.missing.len()
            ));
        }
        out.extend(
            self.external_errors
                .iter()
                .map(|e| format!("An OpenFX effect passed its input through: {e}")),
        );
        out
    }
}

/// A running export on a background thread.
pub struct ExportJob {
    progress: Arc<Progress>,
    cancel: Arc<AtomicBool>,
    rx: Receiver<Result<Summary, ExportError>>,
    handle: Option<JoinHandle<()>>,
    /// The first file's path, for "show in folder".
    first_file: PathBuf,
    result: Option<Result<Summary, ExportError>>,
}

impl std::fmt::Debug for ExportJob {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ExportJob")
            .field("progress", &self.progress.get())
            .finish_non_exhaustive()
    }
}

/// Called on the export thread after every written frame (the app asks
/// for a repaint).
pub type Notify = Arc<dyn Fn() + Send + Sync>;

impl ExportJob {
    /// Checks `request` (range, size, output folder, existing files) and
    /// starts the export. Errors found before any frame renders are
    /// returned here.
    pub fn start(
        gpu: ExportGpu,
        doc: Arc<Document>,
        asset_root: Option<PathBuf>,
        request: &ExportRequest,
        notify: Option<Notify>,
    ) -> Result<Self, ExportError> {
        let plan = ExportPlan::new(&doc, request)?;
        let Output::PngSequence(png) = &request.output;
        let mut sink = PngSequence::prepare(png, plan.range)?;
        let first_file = sink.path(0);
        let range = plan.range;
        let external = gpu.external.clone();
        let mut renderer = GpuRenderer::new(gpu, doc, asset_root, plan)?;
        let progress = Arc::new(Progress::default());
        progress.total.store(range.len(), Ordering::Release);
        let cancel = Arc::new(AtomicBool::new(false));
        let (tx, rx) = channel();
        let (p, c) = (progress.clone(), cancel.clone());
        let handle = std::thread::Builder::new()
            .name("voxy-export".to_owned())
            .spawn(move || {
                if let Some(x) = &external {
                    x.begin_sequence([range.first, range.last], false);
                }
                let notify_frame = || {
                    if let Some(n) = &notify {
                        n();
                    }
                };
                let result = run(&mut renderer, &mut sink, range, &c, &p, &notify_frame);
                if let Some(x) = &external {
                    x.end_sequence();
                }
                let _ = tx.send(result);
                notify_frame();
            })
            .map_err(|e| ExportError::Crashed(format!("cannot start the export thread: {e}")))?;
        Ok(ExportJob {
            progress,
            cancel,
            rx,
            handle: Some(handle),
            first_file,
            result: None,
        })
    }

    /// Frames written so far and the total.
    pub fn progress(&self) -> (u64, u64) {
        self.progress.get()
    }

    /// Written fraction, 0 to 1.
    pub fn fraction(&self) -> f32 {
        self.progress.fraction()
    }

    /// Asks the job to stop after the frame in progress.
    pub fn cancel(&self) {
        self.cancel.store(true, Ordering::Release);
    }

    /// Whether [`ExportJob::cancel`] was called.
    pub fn is_cancelling(&self) -> bool {
        self.cancel.load(Ordering::Acquire)
    }

    /// The path of the first frame's file.
    pub fn first_file(&self) -> &std::path::Path {
        &self.first_file
    }

    /// The result once the job has ended; `None` while it runs.
    pub fn poll(&mut self) -> Option<&Result<Summary, ExportError>> {
        if self.result.is_none() {
            match self.rx.try_recv() {
                Ok(r) => {
                    self.join();
                    self.result = Some(r);
                }
                Err(TryRecvError::Empty) => {}
                Err(TryRecvError::Disconnected) => {
                    let why = self.join();
                    self.result = Some(Err(ExportError::Crashed(why)));
                }
            }
        }
        self.result.as_ref()
    }

    /// Waits for the job to end and returns its result.
    pub fn wait(mut self) -> Result<Summary, ExportError> {
        if let Some(r) = self.result.take() {
            return r;
        }
        match self.rx.recv() {
            Ok(r) => {
                self.join();
                r
            }
            Err(_) => Err(ExportError::Crashed(self.join())),
        }
    }

    /// Joins the thread; returns a description of its panic, if any.
    fn join(&mut self) -> String {
        match self.handle.take().map(JoinHandle::join) {
            Some(Err(panic)) => panic
                .downcast_ref::<&str>()
                .map(|s| (*s).to_owned())
                .or_else(|| panic.downcast_ref::<String>().cloned())
                .unwrap_or_else(|| "the export thread panicked".to_owned()),
            _ => "the export thread ended without a result".to_owned(),
        }
    }
}

impl Drop for ExportJob {
    /// Dropping a running job cancels it and waits, so its files are
    /// complete or cleaned up before the app goes on.
    fn drop(&mut self) {
        if self.handle.is_some() {
            self.cancel();
            let _ = self.handle.take().map(JoinHandle::join);
        }
    }
}

/// Collected last errors, shared by the video source's methods.
#[derive(Debug, Default)]
pub(crate) struct LastError(Mutex<Option<String>>);

impl LastError {
    pub(crate) fn set(&self, e: String) {
        *self.0.lock().unwrap_or_else(PoisonError::into_inner) = Some(e);
    }

    pub(crate) fn take(&self) -> Option<String> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner).take()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::Cell;

    /// Frames whose pixels encode the frame number.
    struct Fake {
        rendered: Vec<i64>,
        cancel_at: Option<(i64, Arc<AtomicBool>)>,
        fail_at: Option<i64>,
    }

    impl Fake {
        fn new() -> Self {
            Fake {
                rendered: Vec::new(),
                cancel_at: None,
                fail_at: None,
            }
        }
    }

    impl FrameRenderer for Fake {
        fn render(&mut self, frame: i64) -> Result<RgbaImage, ExportError> {
            self.rendered.push(frame);
            if let Some((at, flag)) = &self.cancel_at
                && *at == frame
            {
                flag.store(true, Ordering::Release);
            }
            if self.fail_at == Some(frame) {
                return Err(ExportError::Render {
                    frame,
                    reason: "test".to_owned(),
                });
            }
            Ok(RgbaImage {
                width: 1,
                height: 1,
                pixels: vec![frame as u8; 4],
            })
        }

        fn warnings(&self) -> Vec<String> {
            vec!["note".to_owned()]
        }
    }

    #[derive(Default)]
    struct Sink {
        written: Vec<(u64, u8)>,
        finished: bool,
        aborted: bool,
    }

    impl FrameSink for Sink {
        fn write(&mut self, index: u64, image: &RgbaImage) -> Result<(), ExportError> {
            self.written.push((index, image.pixels[0]));
            Ok(())
        }
        fn finish(&mut self) -> Result<(), ExportError> {
            self.finished = true;
            Ok(())
        }
        fn abort(&mut self) {
            self.aborted = true;
        }
    }

    const RANGE: FrameRange = FrameRange { first: 5, last: 9 };

    #[test]
    fn every_frame_is_rendered_and_written_in_order_with_progress() {
        let progress = Progress::default();
        let calls = Cell::new(0u64);
        let seen = std::cell::RefCell::new(Vec::new());
        let on_frame = || {
            calls.set(calls.get() + 1);
            seen.borrow_mut().push(progress.get());
        };
        let mut sink = Sink::default();
        let summary = run(
            &mut Fake::new(),
            &mut sink,
            RANGE,
            &AtomicBool::new(false),
            &progress,
            &on_frame,
        )
        .unwrap();
        assert_eq!(summary.frames, 5);
        assert!(!summary.cancelled);
        assert_eq!(summary.warnings, ["note"]);
        assert_eq!(
            sink.written,
            [(0, 5), (1, 6), (2, 7), (3, 8), (4, 9)].to_vec()
        );
        assert!(sink.finished && !sink.aborted);
        assert_eq!(calls.get(), 5);
        assert_eq!(*seen.borrow(), [(1, 5), (2, 5), (3, 5), (4, 5), (5, 5)]);
        assert_eq!(progress.fraction(), 1.0);
    }

    #[test]
    fn cancel_stops_between_frames_and_aborts_the_sink() {
        let cancel = Arc::new(AtomicBool::new(false));
        let mut fake = Fake::new();
        fake.cancel_at = Some((7, cancel.clone()));
        let mut sink = Sink::default();
        let progress = Progress::default();
        let summary = run(&mut fake, &mut sink, RANGE, &cancel, &progress, &|| {}).unwrap();
        assert!(summary.cancelled);
        // Frame 7 was rendered when the cancel came, but is not written.
        assert_eq!(summary.frames, 2);
        assert_eq!(sink.written.len(), 2);
        assert_eq!(fake.rendered, [5, 6, 7]);
        assert!(sink.aborted && !sink.finished);
        assert_eq!(progress.get(), (2, 5));
    }

    #[test]
    fn a_cancel_before_the_start_writes_nothing() {
        let mut sink = Sink::default();
        let s = run(
            &mut Fake::new(),
            &mut sink,
            RANGE,
            &AtomicBool::new(true),
            &Progress::default(),
            &|| {},
        )
        .unwrap();
        assert_eq!((s.frames, s.cancelled), (0, true));
        assert_eq!(sink.written.len(), 0);
    }

    #[test]
    fn a_render_error_aborts_and_is_returned() {
        let mut fake = Fake::new();
        fake.fail_at = Some(6);
        let mut sink = Sink::default();
        let e = run(
            &mut fake,
            &mut sink,
            RANGE,
            &AtomicBool::new(false),
            &Progress::default(),
            &|| {},
        )
        .unwrap_err();
        assert!(matches!(e, ExportError::Render { frame: 6, .. }));
        assert!(e.to_string().contains("Frame 6"));
        assert_eq!(sink.written.len(), 1);
        assert!(sink.aborted);
    }

    #[test]
    fn png_cancel_mid_run_leaves_only_complete_frames() {
        let dir = tempfile::tempdir().unwrap();
        let settings = PngSettings {
            folder: dir.path().to_path_buf(),
            pattern: "c_####".to_owned(),
            start_number: 0,
            overwrite: false,
        };
        let mut sink = PngSequence::prepare(&settings, RANGE).unwrap();
        let cancel = Arc::new(AtomicBool::new(false));
        let mut fake = Fake::new();
        fake.cancel_at = Some((8, cancel.clone()));
        let s = run(
            &mut fake,
            &mut sink,
            RANGE,
            &cancel,
            &Progress::default(),
            &|| {},
        )
        .unwrap();
        assert!(s.cancelled);
        let mut names: Vec<String> = std::fs::read_dir(dir.path())
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        names.sort();
        assert_eq!(names, ["c_0000.png", "c_0001.png", "c_0002.png"]);
        for n in names {
            let img = image::open(dir.path().join(n)).unwrap();
            assert_eq!((img.width(), img.height()), (1, 1));
        }
    }

    #[test]
    fn plans_resolve_range_and_size_without_a_gpu() {
        let doc = Document::with_comp(
            "C",
            voxy_core::CompSettings {
                width: 640,
                height: 360,
                frame_rate: FrameRate::FPS_24,
                duration: FrameRate::FPS_24.frame_to_time(48),
                ..voxy_core::CompSettings::default()
            },
        );
        let comp = doc.main_comp.unwrap();
        let request = ExportRequest {
            comp,
            range: RangeChoice::Custom { first: 2, last: 4 },
            size: SizeChoice::Percent(50.0),
            output: Output::PngSequence(PngSettings {
                folder: PathBuf::from("."),
                pattern: "x_#".to_owned(),
                start_number: 0,
                overwrite: false,
            }),
        };
        let plan = ExportPlan::new(&doc, &request).unwrap();
        assert_eq!(plan.size, (320, 180));
        assert_eq!(plan.range.len(), 3);
        let fr = plan.frame_request(3);
        assert_eq!(fr.time, FrameRate::FPS_24.frame_to_time(3));
        assert_eq!(fr.alpha, OutputAlpha::Straight);
        assert_eq!(fr.settings.effects, voxy_render::EffectsView::All);
        let mut gone = request.clone();
        gone.comp = CompId(999_999);
        assert!(matches!(
            ExportPlan::new(&doc, &gone),
            Err(ExportError::NoComposition)
        ));
    }
}
