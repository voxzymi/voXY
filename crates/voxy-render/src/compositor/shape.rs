//! Shape layers on the GPU (docs/design-shapes.md §6.2, §6.3).
//!
//! For each paint (one fill or one stroke, bottom-up) vello rasterizes the
//! path in opaque white into an 8-bit coverage texture
//! ([`voxy_vector::CoverageRasterizer`]); then the `shape_paint` pass
//! composites `working_premultiplied(colour) × alpha × coverage` with
//! premultiplied "over" into a 16-bit float target, so colour never leaves
//! the working space and anti-aliased edges blend in it. vello submits its
//! own work, so every paint is submitted in order: coverage, then paint.

use std::sync::Arc;

use voxy_core::glam::{DAffine2, DVec2};
use voxy_core::{EvaluatedShapeItem, WorkingSpace};
use voxy_vector::{COVERAGE_FORMAT, CoverageRasterizer, affine, paints};

use super::{Compositor, WORKING_FORMAT, pipeline, shader, uniform_entry};
use crate::plan::{ShapePlan, working_premultiplied};

/// The memory the cache of shape pictures may hold.
const SHAPE_BUDGET_BYTES: u64 = 256 * 1024 * 1024;

/// Counters for shape rendering.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct ShapeStats {
    /// Shape pictures rasterized (every paint of a layer).
    pub renders: u64,
    /// Draws that found their picture already rendered (same content key).
    pub reused: u64,
    /// Paints rasterized (coverage plus paint pass).
    pub paints: u64,
}

#[repr(C)]
#[derive(Clone, Copy, bytemuck::Pod, bytemuck::Zeroable)]
struct PaintUniform {
    color: [f32; 4],
}

/// The paint pass and its coverage texture, created on the first shape.
pub(super) struct ShapeGpu {
    rasterizer: CoverageRasterizer,
    pipeline: wgpu::RenderPipeline,
    layout: wgpu::BindGroupLayout,
    uniform: wgpu::Buffer,
    /// Coverage texture (grown as needed), its view and bind group.
    coverage: Option<((u32, u32), wgpu::TextureView, wgpu::BindGroup)>,
    /// Set once vello failed; logged once.
    warned: bool,
}

/// A rendered shape picture.
pub(super) struct ShapeEntry {
    plan: Arc<ShapePlan>,
    size: (u32, u32),
    used: u64,
    pub(super) bind_group: wgpu::BindGroup,
    _texture: wgpu::Texture,
}

impl ShapeGpu {
    fn new(device: &wgpu::Device) -> Self {
        let layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("voxy-shape-paint"),
            entries: &[
                uniform_entry(0, wgpu::ShaderStages::FRAGMENT, false),
                wgpu::BindGroupLayoutEntry {
                    binding: 1,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Float { filterable: false },
                        view_dimension: wgpu::TextureViewDimension::D2,
                        multisampled: false,
                    },
                    count: None,
                },
            ],
        });
        let module = shader(
            device,
            "voxy-shape-paint",
            include_str!("../shaders/shape_paint.wgsl"),
            false,
        );
        let pipeline = pipeline(
            device,
            "voxy-shape-paint",
            &module,
            &[Some(&layout)],
            WORKING_FORMAT,
            Some(wgpu::BlendState::PREMULTIPLIED_ALPHA_BLENDING),
        );
        let uniform = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("voxy-shape-paint"),
            size: std::mem::size_of::<PaintUniform>() as u64,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        ShapeGpu {
            rasterizer: CoverageRasterizer::new(),
            pipeline,
            layout,
            uniform,
            coverage: None,
            warned: false,
        }
    }

    /// A coverage texture at least `size` large.
    fn ensure_coverage(&mut self, device: &wgpu::Device, size: (u32, u32)) {
        if self
            .coverage
            .as_ref()
            .is_some_and(|((w, h), ..)| *w >= size.0 && *h >= size.1)
        {
            return;
        }
        let grown = self
            .coverage
            .as_ref()
            .map_or(size, |((w, h), ..)| ((*w).max(size.0), (*h).max(size.1)));
        let texture = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("voxy-shape-coverage"),
            size: wgpu::Extent3d {
                width: grown.0,
                height: grown.1,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: COVERAGE_FORMAT,
            usage: wgpu::TextureUsages::STORAGE_BINDING | wgpu::TextureUsages::TEXTURE_BINDING,
            view_formats: &[],
        });
        let view = texture.create_view(&wgpu::TextureViewDescriptor::default());
        let group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("voxy-shape-paint"),
            layout: &self.layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: self.uniform.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::TextureView(&view),
                },
            ],
        });
        self.coverage = Some((grown, view, group));
    }
}

impl Compositor {
    pub fn shape_stats(&self) -> ShapeStats {
        self.shape_stats
    }

    /// Draws `items` through `to_texels` (layer-local pixels to texels of
    /// `target`, a [`WORKING_FORMAT`] texture of `size`), clearing it to
    /// transparent first. Everything is submitted before this returns.
    /// Returns `false` if vello is unavailable (the target is left clear).
    #[allow(clippy::too_many_arguments)]
    pub(super) fn draw_shape_into(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        items: &[EvaluatedShapeItem],
        to_texels: DAffine2,
        space: WorkingSpace,
        target: &wgpu::TextureView,
        size: (u32, u32),
    ) -> bool {
        let gpu = self.shape_gpu.get_or_insert_with(|| ShapeGpu::new(device));
        let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
            label: Some("voxy-shape-clear"),
        });
        drop(encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("voxy-shape-clear"),
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: target,
                depth_slice: None,
                resolve_target: None,
                ops: wgpu::Operations {
                    load: wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT),
                    store: wgpu::StoreOp::Store,
                },
            })],
            ..Default::default()
        }));
        queue.submit([encoder.finish()]);

        let paints = paints(items);
        if paints.is_empty() {
            return true;
        }
        gpu.ensure_coverage(device, size);
        let to_texels = affine(to_texels);
        for paint in &paints {
            let ((_, view, group), rasterizer) =
                (gpu.coverage.as_ref().expect("ensured"), &mut gpu.rasterizer);
            if let Err(e) = rasterizer.render(device, queue, paint, to_texels, view, size) {
                if !gpu.warned {
                    tracing::warn!("shape layers cannot be drawn: {e}");
                    gpu.warned = true;
                }
                return false;
            }
            let alpha = paint.alpha as f32;
            let color = working_premultiplied(paint.color, space).map(|v| v * alpha);
            queue.write_buffer(&gpu.uniform, 0, bytemuck::bytes_of(&PaintUniform { color }));
            let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
                label: Some("voxy-shape-paint"),
            });
            {
                let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                    label: Some("voxy-shape-paint"),
                    color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                        view: target,
                        depth_slice: None,
                        resolve_target: None,
                        ops: wgpu::Operations {
                            load: wgpu::LoadOp::Load,
                            store: wgpu::StoreOp::Store,
                        },
                    })],
                    ..Default::default()
                });
                pass.set_pipeline(&gpu.pipeline);
                pass.set_bind_group(0, group, &[]);
                pass.draw(0..3, 0..1);
            }
            queue.submit([encoder.finish()]);
            self.shape_stats.paints += 1;
        }
        true
    }

    /// Renders `shape`'s picture (or finds it already rendered) and returns
    /// its cache key.
    pub(super) fn render_shape(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        shape: &Arc<ShapePlan>,
    ) -> Option<u64> {
        let key = shape.content_key();
        let size = shape.texels();
        if let Some(e) = self.shapes.get_mut(&key)
            && e.size == size
            && (Arc::ptr_eq(&e.plan, shape) || *e.plan == **shape)
        {
            e.used = self.frame_counter;
            self.shape_stats.reused += 1;
            return Some(key);
        }
        let texture = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("voxy-shape"),
            size: wgpu::Extent3d {
                width: size.0,
                height: size.1,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: WORKING_FORMAT,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING,
            view_formats: &[],
        });
        let view = texture.create_view(&wgpu::TextureViewDescriptor::default());
        let to_texels =
            DAffine2::from_scale(DVec2::splat(shape.texel_scale)) * shape.quad_from_local;
        let drawn = self.draw_shape_into(
            device,
            queue,
            &shape.items,
            to_texels,
            shape.working_space,
            &view,
            size,
        );
        if !drawn {
            return None;
        }
        self.shape_stats.renders += 1;
        let bind_group = self.image_bind_group(device, &view);
        self.shapes.insert(
            key,
            ShapeEntry {
                plan: Arc::clone(shape),
                size,
                used: self.frame_counter,
                bind_group,
                _texture: texture,
            },
        );
        Some(key)
    }

    /// Drops the least recently drawn shape pictures (never one drawn this
    /// frame) until the cache fits its budget.
    pub(super) fn trim_shapes(&mut self) {
        let bytes = |e: &ShapeEntry| u64::from(e.size.0) * u64::from(e.size.1) * 8;
        let mut total: u64 = self.shapes.values().map(bytes).sum();
        while total > SHAPE_BUDGET_BYTES {
            let oldest = self
                .shapes
                .iter()
                .filter(|(_, e)| e.used < self.frame_counter)
                .min_by_key(|(_, e)| e.used)
                .map(|(k, _)| *k);
            let Some(k) = oldest else { break };
            if let Some(e) = self.shapes.remove(&k) {
                total -= bytes(&e);
            }
        }
    }
}
