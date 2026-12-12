//! voXY export.
//!
//! Renders a composition frame by frame through the compositor the viewport
//! uses ([`voxy_render::render_frame`], straight alpha, full quality) and
//! writes the frames to files. No UI here: the app's Export dialog builds an
//! [`ExportRequest`] and runs an [`ExportJob`] on a background thread.
//!
//! - [`range`]: which composition frames (work area, all, custom).
//! - [`size`]: output size overrides (percent, width, height); the
//!   composition is never changed.
//! - [`naming`]: `name_#####.png` file name patterns.
//! - [`png`]: PNG sequence output (straight-alpha RGBA8), written
//!   atomically per frame with overwrite protection.
//! - [`job`]: the cancellable, progress-reporting export loop and job.
//!
//! Formats so far: PNG sequence. MP4 and GIF are planned (G1 in
//! `docs/progress.md`); they add a [`job::FrameSink`] each.

#![cfg_attr(test, allow(clippy::unwrap_used))]

mod error;
pub mod job;
pub mod naming;
pub mod png;
pub mod range;
pub mod size;
mod video;

pub use error::ExportError;
pub use job::{
    ExportGpu, ExportJob, ExportPlan, ExportRequest, FrameRenderer, FrameSink, GpuRenderer, Output,
    Progress, Summary,
};
pub use png::{PngSequence, PngSettings};
pub use range::{FrameRange, RangeChoice};
pub use size::SizeChoice;
pub use video::BlockingVideo;
