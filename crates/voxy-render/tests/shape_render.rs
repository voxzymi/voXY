//! F3: shape layers rendered with vello coverage and the shape paint pass
//! (docs/design-shapes.md §6). Goldens run on Linux GPU only (lavapipe in
//! CI, `VOXY_REQUIRE_GPU=1`); without an adapter they are skipped.
//! Windows and macOS rendering is not covered by these goldens.

#![allow(clippy::unwrap_used)]

mod common;

use std::sync::Arc;

use common::{compare, gpu};
use voxy_core::command::{
    AddEffect, AddShapeItem, AddShapeLayer, AddSolidLayer, Command, SetDashCount, SetStroke,
};
use voxy_core::glam::DVec2;
use voxy_core::registry::{builtins, ids};
use voxy_core::{
    BlendMode, CompSettings, Document, EffectTypeId, FillRule, Geometry, LayerId, LayerKind,
    LineCap, LineJoin, LinearRgba, PathNode, PathValue, ShapeItem, ShapeTemplate, StarKind, Time,
    Value, WorkingSpace,
};
use voxy_render::{Compositor, FrameRequest, GpuContext, NoVideo, RgbaImage, render_frame};

const W: u32 = 128;
const H: u32 = 96;

fn doc(space: WorkingSpace) -> Document {
    let mut doc = Document::with_comp(
        "Shapes",
        CompSettings {
            width: W,
            height: H,
            background: LinearRgba::from_srgb8(24, 28, 40, 255),
            ..CompSettings::default()
        },
    );
    doc.meta.working_space = space;
    doc
}

/// Adds a shape layer (at the comp centre) with one item; returns it.
fn shape_layer(doc: &mut Document, template: ShapeTemplate) -> LayerId {
    let comp = doc.main_comp.unwrap();
    AddShapeLayer {
        comp,
        template,
        name: None,
        index: 0,
    }
    .apply(doc)
    .unwrap();
    doc.main().unwrap().layers[0].id
}

/// Adds an item on top of `layer`'s items.
fn add_item(doc: &mut Document, layer: LayerId, template: ShapeTemplate) {
    AddShapeItem {
        layer,
        template,
        index: 0,
    }
    .apply(doc)
    .unwrap();
}

fn items(doc: &mut Document, layer: LayerId) -> &mut Vec<ShapeItem> {
    match &mut doc.layer_mut(layer).unwrap().kind {
        LayerKind::Shape { items } => items,
        other => panic!("{other:?}"),
    }
}

fn fill(doc: &mut Document, layer: LayerId, i: usize, color: LinearRgba) {
    let f = items(doc, layer)[i].fill.as_mut().unwrap();
    f.color.set_static(Value::Color(color)).unwrap();
}

fn no_fill(doc: &mut Document, layer: LayerId, i: usize) {
    items(doc, layer)[i].fill = None;
}

/// Gives item `i` a stroke of `width` in `color`.
fn stroke(doc: &mut Document, layer: LayerId, i: usize, width: f64, color: LinearRgba) {
    let id = items(doc, layer)[i].id;
    SetStroke {
        layer,
        items: vec![id],
        enabled: true,
    }
    .apply(doc)
    .unwrap();
    let s = items(doc, layer)[i].stroke.as_mut().unwrap();
    s.width.set_static(Value::Scalar(width)).unwrap();
    s.color.set_static(Value::Color(color)).unwrap();
}

fn srgb(r: u8, g: u8, b: u8) -> LinearRgba {
    LinearRgba::from_srgb8(r, g, b, 255)
}

fn path(closed: bool, nodes: &[(f64, f64, f64, f64, f64, f64)]) -> PathValue {
    PathValue::new(
        closed,
        nodes
            .iter()
            .map(|&(x, y, ix, iy, ox, oy)| {
                PathNode::with_handles(DVec2::new(x, y), DVec2::new(ix, iy), DVec2::new(ox, oy))
            })
            .collect(),
    )
    .unwrap()
}

fn corner_path(closed: bool, points: &[(f64, f64)]) -> PathValue {
    PathValue::new(
        closed,
        points
            .iter()
            .map(|&(x, y)| PathNode::corner(DVec2::new(x, y)))
            .collect(),
    )
    .unwrap()
}

fn render_at(gpu: &GpuContext, c: &mut Compositor, doc: &Document, time: Time) -> RgbaImage {
    render_frame(
        c,
        &gpu.device,
        &gpu.queue,
        doc,
        &NoVideo,
        &FrameRequest::export(doc.main_comp.unwrap(), time),
    )
    .unwrap()
    .unwrap()
    .0
}

fn render(gpu: &GpuContext, doc: &Document) -> RgbaImage {
    render_at(gpu, &mut Compositor::new(&gpu.device), doc, Time::ZERO)
}

fn rect_scene() -> Document {
    let mut d = doc(WorkingSpace::Linear);
    let l = shape_layer(
        &mut d,
        ShapeTemplate::Rect {
            center: DVec2::ZERO,
            size: DVec2::new(80.0, 50.0),
            roundness: 12.0,
        },
    );
    fill(&mut d, l, 0, srgb(230, 120, 40));
    stroke(&mut d, l, 0, 4.0, srgb(250, 240, 220));
    d
}

fn ellipse_scene() -> Document {
    let mut d = doc(WorkingSpace::Linear);
    let l = shape_layer(
        &mut d,
        ShapeTemplate::Ellipse {
            center: DVec2::ZERO,
            size: DVec2::new(90.0, 60.0),
        },
    );
    fill(&mut d, l, 0, srgb(60, 160, 230));
    stroke(&mut d, l, 0, 3.0, srgb(20, 30, 60));
    d
}

fn star_scene() -> Document {
    let mut d = doc(WorkingSpace::Linear);
    let l = shape_layer(
        &mut d,
        ShapeTemplate::Star {
            kind: StarKind::Star,
            center: DVec2::new(-30.0, 0.0),
            points: 5.0,
            outer_radius: 30.0,
            inner_radius: 13.0,
        },
    );
    fill(&mut d, l, 0, srgb(250, 210, 60));
    add_item(
        &mut d,
        l,
        ShapeTemplate::Star {
            kind: StarKind::Polygon,
            center: DVec2::new(32.0, 0.0),
            points: 6.0,
            outer_radius: 26.0,
            inner_radius: 0.0,
        },
    );
    fill(&mut d, l, 0, srgb(120, 220, 140));
    stroke(&mut d, l, 0, 2.0, srgb(10, 60, 20));
    d
}

/// An open bezier path (stroke only, round caps) and a closed one (fill
/// and stroke).
fn paths_scene() -> Document {
    let mut d = doc(WorkingSpace::Linear);
    let open = path(
        false,
        &[
            (-55.0, 30.0, 0.0, 0.0, 10.0, -60.0),
            (-5.0, 0.0, -20.0, 30.0, 20.0, -30.0),
            (-20.0, -35.0, 10.0, 0.0, 0.0, 0.0),
        ],
    );
    let l = shape_layer(&mut d, ShapeTemplate::Path(open));
    no_fill(&mut d, l, 0);
    stroke(&mut d, l, 0, 6.0, srgb(240, 90, 120));
    items(&mut d, l)[0].stroke.as_mut().unwrap().cap = LineCap::Round;
    let closed = path(
        true,
        &[
            (20.0, -30.0, -15.0, 0.0, 15.0, 0.0),
            (55.0, 0.0, 0.0, -20.0, 0.0, 20.0),
            (25.0, 35.0, 20.0, 0.0, -20.0, 0.0),
            (10.0, 0.0, 0.0, 15.0, 0.0, -15.0),
        ],
    );
    add_item(&mut d, l, ShapeTemplate::Path(closed));
    fill(&mut d, l, 0, srgb(150, 110, 230));
    stroke(&mut d, l, 0, 2.0, srgb(255, 255, 255));
    d
}

/// Three zigzags, one per cap and join (butt/miter, round/round,
/// square/bevel), and a dashed line under them.
fn strokes_scene() -> Document {
    let mut d = doc(WorkingSpace::Linear);
    let zig = |y: f64| {
        corner_path(
            false,
            &[
                (-45.0, y + 8.0),
                (-15.0, y - 8.0),
                (15.0, y + 8.0),
                (45.0, y - 8.0),
            ],
        )
    };
    let l = shape_layer(&mut d, ShapeTemplate::Path(zig(-30.0)));
    let styles = [
        (LineCap::Butt, LineJoin::Miter, srgb(240, 200, 80)),
        (LineCap::Round, LineJoin::Round, srgb(110, 200, 250)),
        (LineCap::Square, LineJoin::Bevel, srgb(240, 120, 160)),
    ];
    for (i, (cap, join, color)) in styles.into_iter().enumerate() {
        if i > 0 {
            add_item(&mut d, l, ShapeTemplate::Path(zig(-30.0 + 25.0 * i as f64)));
        }
        no_fill(&mut d, l, 0);
        stroke(&mut d, l, 0, 8.0, color);
        let s = items(&mut d, l)[0].stroke.as_mut().unwrap();
        s.cap = cap;
        s.join = join;
    }
    add_item(
        &mut d,
        l,
        ShapeTemplate::Path(corner_path(false, &[(-55.0, 40.0), (55.0, 40.0)])),
    );
    no_fill(&mut d, l, 0);
    stroke(&mut d, l, 0, 4.0, srgb(230, 230, 230));
    let id = items(&mut d, l)[0].id;
    SetDashCount {
        layer: l,
        item: id,
        count: 2,
    }
    .apply(&mut d)
    .unwrap();
    let dash = items(&mut d, l)[0]
        .stroke
        .as_mut()
        .unwrap()
        .dash
        .as_mut()
        .unwrap();
    dash.lengths[0].set_static(Value::Scalar(12.0)).unwrap();
    dash.lengths[1].set_static(Value::Scalar(6.0)).unwrap();
    dash.offset.set_static(Value::Scalar(3.0)).unwrap();
    d
}

/// A pentagram (self-intersecting) filled nonzero (left) and even-odd
/// (right): the centre is a hole only on the right.
fn fill_rules_scene() -> Document {
    let mut d = doc(WorkingSpace::Linear);
    let star = |cx: f64| {
        let pts: Vec<(f64, f64)> = (0..5)
            .map(|i| {
                let a =
                    -std::f64::consts::FRAC_PI_2 + f64::from(i * 2) * std::f64::consts::TAU / 5.0;
                (cx + 30.0 * a.cos(), 3.0 + 30.0 * a.sin())
            })
            .collect();
        corner_path(true, &pts)
    };
    let l = shape_layer(&mut d, ShapeTemplate::Path(star(-32.0)));
    fill(&mut d, l, 0, srgb(240, 240, 120));
    add_item(&mut d, l, ShapeTemplate::Path(star(32.0)));
    fill(&mut d, l, 0, srgb(240, 240, 120));
    items(&mut d, l)[0].fill.as_mut().unwrap().rule = FillRule::EvenOdd;
    d
}

/// Overlapping items with item, fill and layer opacity, a stroke over a
/// half-transparent fill, and the layer in Multiply over a solid.
fn alpha_scene(space: WorkingSpace) -> Document {
    let mut d = doc(space);
    let comp = d.main_comp.unwrap();
    AddSolidLayer {
        comp,
        name: None,
        color: srgb(200, 200, 120),
        index: 0,
    }
    .apply(&mut d)
    .unwrap();
    let solid = d.main().unwrap().layers[0].id;
    d.layer_mut(solid)
        .unwrap()
        .transform
        .scale
        .set_static(Value::Vec2(DVec2::new(0.5, 1.0)))
        .unwrap();
    let l = shape_layer(
        &mut d,
        ShapeTemplate::Ellipse {
            center: DVec2::new(-20.0, 0.0),
            size: DVec2::new(70.0, 70.0),
        },
    );
    fill(&mut d, l, 0, srgb(255, 40, 40));
    items(&mut d, l)[0]
        .fill
        .as_mut()
        .unwrap()
        .opacity
        .set_static(Value::Scalar(0.6))
        .unwrap();
    stroke(&mut d, l, 0, 6.0, srgb(255, 255, 255));
    add_item(
        &mut d,
        l,
        ShapeTemplate::Rect {
            center: DVec2::new(20.0, 0.0),
            size: DVec2::new(60.0, 60.0),
            roundness: 0.0,
        },
    );
    fill(&mut d, l, 0, srgb(40, 90, 255));
    items(&mut d, l)[0]
        .transform
        .opacity
        .set_static(Value::Scalar(0.5))
        .unwrap();
    let layer = d.layer_mut(l).unwrap();
    layer
        .transform
        .opacity
        .set_static(Value::Scalar(0.8))
        .unwrap();
    layer.blend_mode = BlendMode::Multiply;
    d
}

/// A square path keyframed to a triangle (4 nodes to 3), rendered at the
/// middle of the morph.
fn morph_scene() -> Document {
    let mut d = doc(WorkingSpace::Linear);
    let square = corner_path(
        true,
        &[(-30.0, -30.0), (30.0, -30.0), (30.0, 30.0), (-30.0, 30.0)],
    );
    let triangle = corner_path(true, &[(0.0, -40.0), (40.0, 35.0), (-40.0, 35.0)]);
    let l = shape_layer(&mut d, ShapeTemplate::Path(square));
    fill(&mut d, l, 0, srgb(90, 220, 200));
    stroke(&mut d, l, 0, 3.0, srgb(10, 40, 40));
    let Geometry::Path { path } = &mut items(&mut d, l)[0].geometry else {
        panic!("a path item")
    };
    path.set_animated(Time::ZERO, true).unwrap();
    path.set_value_at(Time::from_secs(1), Value::Path(Arc::new(triangle)))
        .unwrap();
    d
}

/// A star under a Gaussian blur, on a layer scaled 2× (so the shape is
/// rasterized at k = 2 in the chain) and rotated through a parent.
fn effect_scene() -> Document {
    let mut d = doc(WorkingSpace::Linear);
    let l = shape_layer(
        &mut d,
        ShapeTemplate::Star {
            kind: StarKind::Star,
            center: DVec2::ZERO,
            points: 5.0,
            outer_radius: 18.0,
            inner_radius: 8.0,
        },
    );
    fill(&mut d, l, 0, srgb(255, 200, 80));
    stroke(&mut d, l, 0, 1.5, srgb(120, 40, 10));
    AddEffect {
        layer: l,
        index: None,
        def: builtins()
            .latest(&EffectTypeId::new(ids::GAUSSIAN_BLUR))
            .unwrap()
            .clone(),
    }
    .apply(&mut d)
    .unwrap();
    let fx = &mut d.layer_mut(l).unwrap().effects[0];
    let radius = fx.param("radius").unwrap().id;
    voxy_core::command::SetProperty {
        prop: radius,
        time: Time::ZERO,
        value: Value::Scalar(2.0),
    }
    .apply(&mut d)
    .unwrap();
    d.layer_mut(l)
        .unwrap()
        .transform
        .scale
        .set_static(Value::Vec2(DVec2::splat(2.0)))
        .unwrap();
    d
}

/// A small ellipse on a layer scaled 4×, rotated, with a rotated and
/// scaled item: rasterized in the output grid, so its edges stay sharp.
fn transform_scene() -> Document {
    let mut d = doc(WorkingSpace::Linear);
    let l = shape_layer(
        &mut d,
        ShapeTemplate::Rect {
            center: DVec2::ZERO,
            size: DVec2::new(16.0, 8.0),
            roundness: 2.0,
        },
    );
    fill(&mut d, l, 0, srgb(240, 150, 60));
    stroke(&mut d, l, 0, 0.5, srgb(255, 255, 255));
    let item = &mut items(&mut d, l)[0];
    item.transform
        .rotation
        .set_static(Value::Scalar(20.0))
        .unwrap();
    item.transform
        .scale
        .set_static(Value::Vec2(DVec2::new(1.0, 1.5)))
        .unwrap();
    let layer = d.layer_mut(l).unwrap();
    layer
        .transform
        .scale
        .set_static(Value::Vec2(DVec2::splat(4.0)))
        .unwrap();
    layer
        .transform
        .rotation
        .set_static(Value::Scalar(-10.0))
        .unwrap();
    d
}

#[test]
fn shape_goldens() {
    let Some(gpu) = gpu() else { return };
    let scenes: [(&str, Document, Time); 12] = [
        ("shape_rect", rect_scene(), Time::ZERO),
        ("shape_ellipse", ellipse_scene(), Time::ZERO),
        ("shape_star_polygon", star_scene(), Time::ZERO),
        ("shape_bezier_paths", paths_scene(), Time::ZERO),
        ("shape_strokes", strokes_scene(), Time::ZERO),
        ("shape_fill_rules", fill_rules_scene(), Time::ZERO),
        (
            "shape_alpha_linear",
            alpha_scene(WorkingSpace::Linear),
            Time::ZERO,
        ),
        (
            "shape_alpha_srgb",
            alpha_scene(WorkingSpace::SrgbCompat),
            Time::ZERO,
        ),
        ("shape_morph_mid", morph_scene(), Time::from_millis(500)),
        ("shape_effect_blur", effect_scene(), Time::ZERO),
        ("shape_transforms", transform_scene(), Time::ZERO),
        (
            "shape_half_scale",
            rect_scene(),
            Time::ZERO, // rendered at half preview scale below
        ),
    ];
    for (name, doc, time) in &scenes {
        let image = if *name == "shape_half_scale" {
            render_frame(
                &mut Compositor::new(&gpu.device),
                &gpu.device,
                &gpu.queue,
                doc,
                &NoVideo,
                &FrameRequest {
                    settings: voxy_render::RenderSettings::at_scale(0.5),
                    ..FrameRequest::export(doc.main_comp.unwrap(), *time)
                },
            )
            .unwrap()
            .unwrap()
            .0
        } else {
            render_at(&gpu, &mut Compositor::new(&gpu.device), doc, *time)
        };
        compare(name, &image);
    }
}

/// Shapes are visible where expected: a quick check independent of the
/// goldens (catches an all-background render).
#[test]
fn shapes_cover_their_geometry() {
    let Some(gpu) = gpu() else { return };
    let image = render(&gpu, &fill_rules_scene());
    let px = |x: u32, y: u32| {
        let i = ((y * W + x) * 4) as usize;
        [image.pixels[i], image.pixels[i + 1], image.pixels[i + 2]]
    };
    let background = px(2, 2);
    // Pentagram centres: (32, 51) nonzero (filled), (96, 51) even-odd (hole).
    assert_ne!(px(32, 51), background, "nonzero fills the centre");
    assert_eq!(px(96, 51), background, "even-odd leaves it empty");
    // A star tip is filled on both.
    assert_ne!(px(96, 28), background);
}

/// The same frame rendered twice (fresh compositors, and again from the
/// cache) is byte-identical (design-shapes §6.4).
#[test]
fn shape_rendering_is_deterministic() {
    let Some(gpu) = gpu() else { return };
    for doc in [strokes_scene(), paths_scene(), effect_scene()] {
        let a = render(&gpu, &doc);
        let b = render(&gpu, &doc);
        assert!(a.pixels == b.pixels, "fresh renders differ");
        let mut c = Compositor::new(&gpu.device);
        let first = render_at(&gpu, &mut c, &doc, Time::ZERO);
        let again = render_at(&gpu, &mut c, &doc, Time::ZERO);
        assert!(first.pixels == a.pixels && again.pixels == a.pixels);
    }
}

/// A static shape is cached across frames; an edit changes the content key
/// and re-rasterizes, so no stale picture is shown.
#[test]
fn shape_edits_invalidate_the_cache() {
    let Some(gpu) = gpu() else { return };
    let mut doc = ellipse_scene();
    let mut c = Compositor::new(&gpu.device);
    let first = render_at(&gpu, &mut c, &doc, Time::ZERO);
    let _ = render_at(&gpu, &mut c, &doc, Time::from_millis(40));
    let stats = c.shape_stats();
    assert_eq!((stats.renders, stats.reused), (1, 1), "{stats:?}");

    let l = doc.main().unwrap().layers[0].id;
    fill(&mut doc, l, 0, srgb(20, 200, 60));
    let edited = render_at(&gpu, &mut c, &doc, Time::ZERO);
    assert_eq!(c.shape_stats().renders, 2);
    assert!(edited.pixels != first.pixels, "the new colour shows");

    items(&mut doc, l)[0]
        .stroke
        .as_mut()
        .unwrap()
        .width
        .set_static(Value::Scalar(9.0))
        .unwrap();
    let wider = render_at(&gpu, &mut c, &doc, Time::ZERO);
    assert_eq!(c.shape_stats().renders, 3);
    assert!(wider.pixels != edited.pixels);
}
