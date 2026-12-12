//! Video frames for export: every frame waits for its exact decode.
//!
//! The viewport shows the best frame decoded so far and never waits; an
//! export must never show a stand-in, so it asks each stream for the exact
//! frame with [`VideoStream::frame_blocking`]. Streams open lazily on first
//! use, including video inside nested compositions, and close with the
//! export.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use voxy_core::{AssetId, Document, Time};
use voxy_media::VideoFrame;
use voxy_media::cache::FrameCache;
use voxy_media::stream::{StreamOptions, VideoStream};
use voxy_render::VideoFrames;

use crate::job::LastError;

/// Decoded frames kept for an export: about 60 frames of 1080p.
const CACHE_BYTES: usize = 512 << 20;

/// How long one frame may take to decode before the export fails.
const FRAME_TIMEOUT: Duration = Duration::from_secs(60);

/// Exact video frames, decoded on demand.
pub struct BlockingVideo {
    doc: Arc<Document>,
    asset_root: Option<PathBuf>,
    cache: Arc<FrameCache>,
    streams: Mutex<HashMap<AssetId, Result<VideoStream, String>>>,
    error: LastError,
}

impl std::fmt::Debug for BlockingVideo {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("BlockingVideo").finish_non_exhaustive()
    }
}

impl BlockingVideo {
    pub fn new(doc: Arc<Document>, asset_root: Option<PathBuf>) -> Self {
        BlockingVideo {
            doc,
            asset_root,
            cache: Arc::new(FrameCache::new(CACHE_BYTES)),
            streams: Mutex::new(HashMap::new()),
            error: LastError::default(),
        }
    }

    /// The last decode error, if any, cleared by reading it.
    pub fn take_error(&self) -> Option<String> {
        self.error.take()
    }
}

impl VideoFrames for BlockingVideo {
    fn frame(&self, asset: AssetId, time: Time) -> Option<Arc<VideoFrame>> {
        let mut streams = self.streams.lock().unwrap_or_else(PoisonError::into_inner);
        let entry = streams.entry(asset).or_insert_with(|| {
            let info = self
                .doc
                .assets
                .get(asset)
                .ok_or_else(|| format!("video asset {asset} is not in the project"))?;
            let path = info.resolve(self.asset_root.as_deref());
            let options = StreamOptions {
                // An export reads frames in order and always waits for the
                // exact one: no keyframe stand-ins, no background scan.
                keyframe_preview: false,
                scan_keyframes: false,
                ..StreamOptions::default()
            };
            VideoStream::open(&path, self.cache.clone(), options, None).map_err(|e| e.to_string())
        });
        let result = match entry {
            Ok(stream) => stream
                .frame_blocking(time, FRAME_TIMEOUT)
                .map_err(|e| e.to_string()),
            Err(e) => Err(e.clone()),
        };
        match result {
            Ok(f) => Some(f),
            Err(e) => {
                self.error.set(e);
                None
            }
        }
    }
}
