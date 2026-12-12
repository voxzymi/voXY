//! voXY thumbnail service (design note `docs/design-thumbnails.md`).
//!
//! Thumbnails of footage and compositions for the Project panel, made
//! lazily for what is on screen, with a byte-bounded memory cache and a
//! bounded disk cache. Pixels come from the normal renderer
//! (`voxy-render`), so colour, effects and nested compositions match the
//! viewport; the service never changes the document and never shares GPU
//! state with the viewport or export.
//!
//! This crate has no UI code: `voxy-ui` turns finished [`Thumb`]s into
//! textures.
//!
//! - [`key`]: what a thumbnail shows and its cache key.
//! - [`memory`]: byte-bounded LRU.
//! - [`disk`]: bounded on-disk PNG cache in the OS cache folder.
//! - [`service`]: requests, priorities, cancellation and workers.
//! - [`settings`]: the `[thumbnails]` preferences and their limits.
//! - [`gpu`]: the renderer, through `voxy_render::render_frame`.
//! - `video` (feature `video`): the service's own video decoders.

pub mod disk;
pub mod fnv;
pub mod gpu;
pub mod key;
pub mod memory;
pub mod service;
pub mod settings;
#[cfg(feature = "video")]
pub mod video;

pub use disk::{
    CacheOs, CacheUsage, DiskCache, cache_dir_with, clear_dir, default_cache_dir, scan_usage,
};
pub use gpu::{GpuThumbRenderer, NoThumbVideo, ThumbVideo};
pub use key::{
    FileStamp, KeyContext, KeyError, PluginStamp, SizeBucket, ThumbKey, ThumbSource, ThumbSpec,
    ThumbTime, thumb_key,
};
pub use memory::{ByteLru, ByteSize};
pub use service::{
    CancelToken, DocView, Priority, RenderFailure, RenderRequest, Rendered, ServiceStats,
    ThumbPrefs, ThumbRenderer, ThumbService, ThumbState,
};
pub use settings::ThumbSettings;

/// A finished thumbnail: 8-bit sRGB RGBA, straight alpha, rows top to
/// bottom with no padding.
#[derive(Clone, PartialEq, Eq)]
pub struct Thumb {
    pub width: u32,
    pub height: u32,
    pub pixels: Vec<u8>,
    /// Made without everything it needs (a video frame that did not arrive
    /// in time, a failed plugin): shown, kept in memory only, and made again
    /// later.
    pub approximate: bool,
}

impl std::fmt::Debug for Thumb {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Thumb")
            .field("width", &self.width)
            .field("height", &self.height)
            .field("approximate", &self.approximate)
            .finish_non_exhaustive()
    }
}

impl ByteSize for Thumb {
    fn byte_size(&self) -> u64 {
        self.pixels.len() as u64
    }
}
