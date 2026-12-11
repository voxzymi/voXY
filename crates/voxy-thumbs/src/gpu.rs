//! The real renderer: thumbnails through `voxy_render::render_frame`
//! (design note §3), so colour handling, working space, LUTs, effects and
//! nested compositions match the viewport exactly.
//!
//! - It owns its **own** [`Compositor`] on the shared device: no GPU cache,
//!   video slot or readback buffer is shared with the viewport or export.
//! - Compositions render at the scale that fits the size bucket, with every
//!   effect (`EffectsView::All`).
//! - Footage renders through a **scratch document** (never in `History`,
//!   never saved): one composition the size of the footage with one footage
//!   layer, so stills and videos take the same colour path as everything
//!   else.

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use voxy_core::command::{AddSourceLayer, Command};
use voxy_core::external::ExternalEffects;
use voxy_core::{
    Asset, AssetId, AssetKind, CompId, CompSettings, Document, FrameRate, LinearRgba, SourceRef,
    Time,
};
use voxy_render::{
    Compositor, FrameRequest, OutputAlpha, RenderSettings, VideoFrames, render_frame, wgpu,
};

use crate::Thumb;
use crate::key::{ThumbSource, ThumbSpec};
use crate::service::{CancelToken, RenderFailure, RenderRequest, Rendered, ThumbRenderer};

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Supplies video frames to thumbnail renders (T4: the service's own
/// decoders). Errors are reported so a footage thumbnail can fail with the
/// decoder's reason.
pub trait ThumbVideo: Send + Sync {
    /// The frame of `path` on screen at `time`, waiting for it at most until
    /// the renderer's time limit; `None` on timeout, cancel or error.
    fn frame(
        &self,
        path: &Path,
        time: Time,
        snap: bool,
        deadline: std::time::Instant,
        cancel: &CancelToken,
    ) -> Result<Option<Arc<voxy_media::VideoFrame>>, String>;

    /// Pixel size, duration and frame rate of a video whose record lacks
    /// them.
    fn probe(&self, path: &Path) -> Option<([u32; 2], Option<Time>, Option<FrameRate>)> {
        let _ = path;
        None
    }
}

/// No video support: video layers are skipped (results are approximate).
#[derive(Debug, Clone, Copy, Default)]
pub struct NoThumbVideo;

impl ThumbVideo for NoThumbVideo {
    fn frame(
        &self,
        _: &Path,
        _: Time,
        _: bool,
        _: std::time::Instant,
        _: &CancelToken,
    ) -> Result<Option<Arc<voxy_media::VideoFrame>>, String> {
        Ok(None)
    }
}

/// Renders thumbnails on the GPU.
pub struct GpuThumbRenderer {
    device: wgpu::Device,
    queue: wgpu::Queue,
    compositor: Mutex<Compositor>,
    video: Arc<dyn ThumbVideo>,
    /// Per-job limit for waiting on video frames and plugins (§3, §11).
    time_limit: std::time::Duration,
}

impl std::fmt::Debug for GpuThumbRenderer {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("GpuThumbRenderer").finish_non_exhaustive()
    }
}

impl GpuThumbRenderer {
    /// A renderer on `device` and `queue` (clones of eframe's, or a
    /// headless context's). Videos use the default decoders when the
    /// `video` feature is on.
    pub fn new(device: wgpu::Device, queue: wgpu::Queue) -> Self {
        Self::with_video(device, queue, default_video())
    }

    pub fn with_video(
        device: wgpu::Device,
        queue: wgpu::Queue,
        video: Arc<dyn ThumbVideo>,
    ) -> Self {
        let compositor = Compositor::new(&device);
        GpuThumbRenderer {
            device,
            queue,
            compositor: Mutex::new(compositor),
            video,
            time_limit: std::time::Duration::from_secs(2),
        }
    }

    /// Gives thumbnails the same OpenFX runtime as the viewport.
    pub fn set_external(&self, external: Option<Arc<dyn ExternalEffects>>) {
        lock(&self.compositor).set_external(external);
    }

    pub fn set_time_limit(&mut self, limit: std::time::Duration) {
        self.time_limit = limit;
    }

    #[allow(clippy::too_many_arguments)]
    fn render_comp(
        &self,
        doc: &Document,
        comp: CompId,
        time: Time,
        scale: f64,
        project_dir: Option<&Path>,
        snap: bool,
        cancel: &CancelToken,
    ) -> Result<(Thumb, voxy_render::RenderReport, Vec<String>), RenderFailure> {
        let deadline = std::time::Instant::now() + self.time_limit;
        let errors = Mutex::new(Vec::new());
        let frames = |asset: AssetId, t: Time| -> Option<Arc<voxy_media::VideoFrame>> {
            let info = doc.assets.get(asset)?;
            let path = info.resolve(project_dir);
            match self.video.frame(&path, t, snap, deadline, cancel) {
                Ok(f) => f,
                Err(e) => {
                    lock(&errors).push(e);
                    None
                }
            }
        };
        let mut c = lock(&self.compositor);
        if cancel.is_cancelled() {
            return Err(RenderFailure::Cancelled);
        }
        // Drop the compositor's caches between jobs: they are keyed by asset
        // ID and path, so a file changed in place would otherwise be reused.
        // (A job only runs on a cache miss, so little is lost.)
        c.set_asset_root(Some(PathBuf::from("\u{0}voxy-thumbs-reset")));
        c.set_asset_root(project_dir.map(Path::to_path_buf));
        let request = FrameRequest {
            comp,
            time,
            settings: RenderSettings::at_scale(scale),
            alpha: OutputAlpha::Straight,
        };
        let video: &dyn VideoFrames = &frames;
        let result = render_frame(&mut c, &self.device, &self.queue, doc, video, &request);
        drop(c);
        if cancel.is_cancelled() {
            return Err(RenderFailure::Cancelled);
        }
        match result {
            None => Err(RenderFailure::Failed("the item no longer exists".into())),
            Some(Err(e)) => Err(RenderFailure::Failed(e.to_string())),
            Some(Ok((img, report))) => Ok((
                Thumb {
                    width: img.width,
                    height: img.height,
                    pixels: img.pixels,
                    approximate: false,
                },
                report,
                errors.into_inner().unwrap_or_else(PoisonError::into_inner),
            )),
        }
    }

    fn footage_size(&self, asset: &Asset, path: &Path) -> Result<[u32; 2], RenderFailure> {
        if let Some(s) = asset.pixel_size.filter(|s| s[0] > 0 && s[1] > 0) {
            return Ok(s);
        }
        match asset.kind {
            AssetKind::Image => voxy_media::image_dimensions(path)
                .map(|(w, h)| [w, h])
                .map_err(|e| RenderFailure::Failed(e.to_string())),
            AssetKind::Video => self
                .video
                .probe(path)
                .map(|p| p.0)
                .ok_or_else(|| RenderFailure::Failed("unknown video size".into())),
            AssetKind::Lut => Err(RenderFailure::Failed(
                "this kind of item has no thumbnail".into(),
            )),
        }
    }
}

/// A scratch document showing `asset` alone: one composition of the
/// footage's size, transparent background, the document's working space,
/// lasting past `time`. Its asset path is absolute.
pub fn footage_document(
    doc: &Document,
    asset: &Asset,
    size: [u32; 2],
    time: Time,
    project_dir: Option<&Path>,
) -> Option<(Document, CompId)> {
    let rate = asset.frame_rate.unwrap_or(FrameRate::FPS_30);
    let frame = rate.frame_to_time(1);
    let length = asset.duration.unwrap_or(frame).max(time + frame).max(frame);
    let mut scratch = Document::with_comp(
        "thumbnail",
        CompSettings {
            name: "thumbnail".into(),
            width: size[0],
            height: size[1],
            frame_rate: rate,
            duration: length,
            background: LinearRgba::TRANSPARENT,
            ..CompSettings::default()
        },
    );
    scratch.meta.working_space = doc.meta.working_space;
    let comp = scratch.main_comp?;
    let mut copy = asset.clone();
    copy.path = asset.resolve(project_dir).to_string_lossy().into_owned();
    copy.folder = None;
    copy.pixel_size = Some(size);
    let id = scratch.add_asset(copy);
    AddSourceLayer {
        comp,
        source: SourceRef::Asset(id),
        index: 0,
        in_point: Time::ZERO,
    }
    .apply(&mut scratch)
    .ok()?;
    Some((scratch, comp))
}

impl ThumbRenderer for GpuThumbRenderer {
    fn render(&self, r: &RenderRequest<'_>) -> Result<Rendered, RenderFailure> {
        if r.cancel.is_cancelled() {
            return Err(RenderFailure::Cancelled);
        }
        let ThumbSpec { source, size, .. } = r.spec;
        match source {
            ThumbSource::Comp(id) => {
                let c = r
                    .doc
                    .comp(id)
                    .ok_or_else(|| RenderFailure::Failed("the item no longer exists".into()))?;
                let scale = size.scale(c.width, c.height);
                let (mut thumb, report, _) =
                    self.render_comp(r.doc, id, r.time, scale, r.project_dir, r.snap, r.cancel)?;
                thumb.approximate =
                    !report.pending_video.is_empty() || !report.external_errors.is_empty();
                Ok(Rendered {
                    thumb,
                    // Missing media draws as a placeholder: memory only.
                    cacheable: report.missing_assets.is_empty(),
                })
            }
            ThumbSource::Asset(id) => {
                let asset = r
                    .doc
                    .assets
                    .get(id)
                    .ok_or_else(|| RenderFailure::Failed("the item no longer exists".into()))?;
                let path = asset.resolve(r.project_dir);
                let px = self.footage_size(asset, &path)?;
                // Past the end shows the last frame.
                let frame = asset
                    .frame_rate
                    .unwrap_or(FrameRate::FPS_30)
                    .frame_to_time(1);
                let time = match asset.duration {
                    Some(d) if r.time >= d => (d - frame).max(Time::ZERO),
                    _ => r.time,
                };
                let (scratch, comp) = footage_document(r.doc, asset, px, time, r.project_dir)
                    .ok_or_else(|| RenderFailure::Failed("cannot build the preview".into()))?;
                let scale = size.scale(px[0], px[1]);
                let (mut thumb, report, errors) =
                    self.render_comp(&scratch, comp, time, scale, None, r.snap, r.cancel)?;
                if let Some(e) = errors.into_iter().next() {
                    return Err(RenderFailure::Failed(e));
                }
                if !report.missing_assets.is_empty() {
                    let reason = voxy_media::load_image(&path)
                        .err()
                        .map_or_else(|| "the image could not be loaded".into(), |e| e.to_string());
                    return Err(RenderFailure::Failed(reason));
                }
                thumb.approximate = !report.pending_video.is_empty();
                Ok(Rendered {
                    thumb,
                    cacheable: true,
                })
            }
        }
    }
}

#[cfg(feature = "video")]
fn default_video() -> Arc<dyn ThumbVideo> {
    Arc::new(crate::video::VideoPool::default())
}

#[cfg(not(feature = "video"))]
fn default_video() -> Arc<dyn ThumbVideo> {
    Arc::new(NoThumbVideo)
}
