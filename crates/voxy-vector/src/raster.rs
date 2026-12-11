//! Coverage rasterization with vello (docs/design-shapes.md §6.2).
//!
//! vello 0.11 renders only into `Rgba8Unorm` storage textures, so it never
//! produces final colour: each paint is drawn alone, in opaque white, and
//! the texture's alpha is the paint's analytic (area) coverage. The caller
//! composites its colour through that coverage in its own working space.

use std::num::NonZeroUsize;

use kurbo::Affine;
use vello::peniko::Color;
use vello::wgpu;
use vello::{AaConfig, AaSupport, RenderParams, Renderer, RendererOptions, Scene};

use crate::convert::{Paint, PaintKind};

/// The format of coverage textures (vello's only target format). They need
/// `STORAGE_BINDING` usage.
pub const COVERAGE_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba8Unorm;

#[derive(Debug, thiserror::Error)]
pub enum RasterError {
    #[error("vector renderer unavailable: {0}")]
    Renderer(String),
    #[error("vector rasterization failed: {0}")]
    Render(String),
}

/// Owns one vello renderer, created lazily on the first paint (so projects
/// without shapes never compile vello's pipelines), on the caller's device.
#[derive(Default)]
pub struct CoverageRasterizer {
    renderer: Option<Renderer>,
    /// The reason the renderer could not be created; not retried.
    failed: Option<String>,
    scene: Scene,
}

impl std::fmt::Debug for CoverageRasterizer {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("CoverageRasterizer")
            .field("ready", &self.renderer.is_some())
            .field("failed", &self.failed)
            .finish_non_exhaustive()
    }
}

impl CoverageRasterizer {
    pub fn new() -> Self {
        Self::default()
    }

    fn renderer(&mut self, device: &wgpu::Device) -> Result<&mut Renderer, RasterError> {
        if let Some(reason) = &self.failed {
            return Err(RasterError::Renderer(reason.clone()));
        }
        if self.renderer.is_none() {
            let options = RendererOptions {
                use_cpu: false,
                antialiasing_support: AaSupport::area_only(),
                // One thread: pipelines build in a fixed order, and macOS
                // needs it anyway.
                num_init_threads: NonZeroUsize::new(1),
                pipeline_cache: None,
            };
            match Renderer::new(device, options) {
                Ok(r) => self.renderer = Some(r),
                Err(e) => {
                    self.failed = Some(e.to_string());
                    return Err(RasterError::Renderer(e.to_string()));
                }
            }
        }
        Ok(self.renderer.as_mut().expect("created above"))
    }

    /// Rasterizes `paint`'s coverage through `to_texels` (layer-local pixels
    /// to texels of `target`) into `target`, a [`COVERAGE_FORMAT`] texture
    /// of `size` with storage usage, cleared first. vello records and
    /// **submits** its own work on `queue`, so the coverage is ready for
    /// any later submission.
    pub fn render(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        paint: &Paint,
        to_texels: Affine,
        target: &wgpu::TextureView,
        size: (u32, u32),
    ) -> Result<(), RasterError> {
        self.scene.reset();
        let transform = to_texels * paint.transform;
        match &paint.kind {
            PaintKind::Fill(rule) => self.scene.fill(
                Paint::vello_fill(*rule),
                transform,
                Color::WHITE,
                None,
                &paint.path,
            ),
            PaintKind::Stroke(style) => {
                self.scene
                    .stroke(style, transform, Color::WHITE, None, &paint.path);
            }
        }
        let scene = std::mem::take(&mut self.scene);
        let result = self.renderer(device).and_then(|r| {
            r.render_to_texture(
                device,
                queue,
                &scene,
                target,
                &RenderParams {
                    base_color: Color::TRANSPARENT,
                    width: size.0,
                    height: size.1,
                    antialiasing_method: AaConfig::Area,
                },
            )
            .map_err(|e| RasterError::Render(e.to_string()))
        });
        self.scene = scene;
        result
    }
}
