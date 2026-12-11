//! Vector geometry and rasterization front-end for voXY.
//!
//! Shape layers (docs/design-shapes.md §6, F3) are converted here from
//! `voxy-core`'s evaluated items to `kurbo` paths and stroke styles
//! ([`paints`]), measured ([`layer_bounds`]), picked ([`hit_test`]) and
//! rasterized to 8-bit coverage with vello ([`CoverageRasterizer`]). Colour
//! never goes through vello: `voxy-render` composites the paint colour in
//! the working space, multiplied by the coverage.
//!
//! Text (`parley`) and boolean operations (`i_overlay`, F5) come later.

mod convert;
mod raster;

pub use convert::{
    Paint, PaintKind, affine, bez_path, hit_test, item_bounds, layer_bounds, paints, stroke_style,
};
pub use raster::{COVERAGE_FORMAT, CoverageRasterizer, RasterError};

/// The `kurbo` crate vello uses (the workspace's `kurbo`).
pub use kurbo;

/// vello's re-export of `wgpu`. `voxy-render` statically asserts that this is
/// the very same crate as the workspace `wgpu` (see the README's
/// "Pinned GPU stack" section).
pub use vello::wgpu;

/// Compile-time proof that the workspace `kurbo` is the one vello draws.
#[allow(dead_code)]
fn same_kurbo_as_vello(p: kurbo::BezPath) -> vello::kurbo::BezPath {
    p
}
