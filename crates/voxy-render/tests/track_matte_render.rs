//! G2 slice 1: track mattes in the render graph (design proposal §4.2).
//! Plan tests run everywhere; pixel and golden tests need a GPU adapter
//! (Linux lavapipe in CI with `VOXY_REQUIRE_GPU=1`) and are skipped cleanly
//! without one.

#![allow(clippy::unwrap_used)]

mod common;

use std::sync::Arc;

use common::{compare, gpu};
use voxy_core::command::{AddEffect, AddSolidLayer, Command, SetTrackMatte};
use voxy_core::glam::DVec2;
use voxy_core::{
    CompId, CompSettings, Document, LayerId, LayerKind, LinearRgba, Time, TrackMatteMode, Value,
    WorkingSpace, evaluate, registry, srgb_to_linear,
};
use voxy_render::{
    Compositor, DrawSource, FrameRequest, GpuContext, NoVideo, RenderPlan, RenderSettings,
    RgbaImage, render_frame,
};

const W: u32 = 16;
const H: u32 = 8;

/// Adds a solid of `size` whose top-left corner sits at `at`, on top.
fn solid(doc: &mut Document, comp: CompId, color: LinearRgba, at: DVec2, size: DVec2) -> LayerId {
    AddSolidLayer {
        comp,
        name: None,
        color,
        index: 0,
    }
    .apply(doc)
    .unwrap();
    let id = doc.comp(comp).unwrap().layers[0].id;
    let l = doc.layer_mut(id).unwrap();
    if let LayerKind::Solid { size: s, .. } = &mut l.kind {
        s.set_static(Value::Vec2(size)).unwrap();
    }
    l.transform
        .anchor
        .set_static(Value::Vec2(DVec2::ZERO))
        .unwrap();
    l.transform.position.set_static(Value::Vec2(at)).unwrap();
    id
}

/// A black composition with a red layer limited by a matte covering the
/// left half (`matte_color`, opaque). Returns the document, the matted
/// layer and the matte source.
fn scene(
    space: WorkingSpace,
    mode: TrackMatteMode,
    matte_color: LinearRgba,
) -> (Document, LayerId, LayerId) {
    let mut doc = Document::with_comp(
        "Matte",
        CompSettings {
            width: W,
            height: H,
            background: LinearRgba::BLACK,
            ..CompSettings::default()
        },
    );
    doc.meta.working_space = space;
    let comp = doc.main_comp.unwrap();
    let red = solid(
        &mut doc,
        comp,
        LinearRgba::new(1.0, 0.0, 0.0, 1.0),
        DVec2::ZERO,
        DVec2::new(f64::from(W), f64::from(H)),
    );
    let matte = solid(
        &mut doc,
        comp,
        matte_color,
        DVec2::ZERO,
        DVec2::new(f64::from(W) / 2.0, f64::from(H)),
    );
    SetTrackMatte {
        layer: red,
        matte: Some(mode.with_source(matte)),
    }
    .apply(&mut doc)
    .unwrap();
    (doc, red, matte)
}

fn plan(doc: &Document) -> RenderPlan {
    let e = evaluate(doc, doc.main_comp.unwrap(), Time::ZERO).unwrap();
    RenderPlan::build(&e, &RenderSettings::default())
}

fn render(gpu: &GpuContext, c: &mut Compositor, doc: &Document) -> RgbaImage {
    render_frame(
        c,
        &gpu.device,
        &gpu.queue,
        doc,
        &NoVideo,
        &FrameRequest::export(doc.main_comp.unwrap(), Time::ZERO),
    )
    .unwrap()
    .unwrap()
    .0
}

fn px(img: &RgbaImage, x: u32, y: u32) -> [u8; 4] {
    let i = ((y * img.width + x) * 4) as usize;
    img.pixels[i..i + 4].try_into().unwrap()
}

/// Opaque grey whose working-space value is 0.5 in `space`.
fn half_grey(space: WorkingSpace) -> LinearRgba {
    let v = match space {
        WorkingSpace::Linear => 0.5,
        WorkingSpace::SrgbCompat => srgb_to_linear(0.5),
    };
    LinearRgba::new(v, v, v, 1.0)
}

// ------------------------------------------------------------------ plans

#[test]
fn the_matted_layer_becomes_a_chain_and_the_source_is_not_drawn() {
    let (doc, _, _) = scene(
        WorkingSpace::Linear,
        TrackMatteMode::Alpha,
        LinearRgba::WHITE,
    );
    let p = plan(&doc);
    assert_eq!(p.draws.len(), 1, "the matte source is not drawn by itself");
    let DrawSource::Chain { chain, opacity } = &p.draws[0].source else {
        panic!("a matted layer renders through a chain")
    };
    assert_eq!(*opacity, 1.0);
    assert_eq!(chain.effects.len(), 0);
    let m = chain.matte.as_ref().unwrap();
    assert_eq!(m.matte.mode(), TrackMatteMode::Alpha);
    let input = m.input.as_ref().unwrap();
    assert!(matches!(input.source, DrawSource::Solid(_)));
    assert_eq!(input.size, Some(DVec2::new(8.0, 8.0)));
}

#[test]
fn the_cache_key_follows_the_matte() {
    let (doc, red, matte) = scene(
        WorkingSpace::Linear,
        TrackMatteMode::Alpha,
        LinearRgba::WHITE,
    );
    let key = |d: &Document| plan(d).content_key();
    let base = key(&doc);
    assert_eq!(base, key(&doc.clone()), "stable");
    // Each mode gives its own key.
    for mode in [
        TrackMatteMode::AlphaInverted,
        TrackMatteMode::Luma,
        TrackMatteMode::LumaInverted,
    ] {
        let mut d = doc.clone();
        d.layer_mut(red).unwrap().matte = Some(mode.with_source(matte));
        assert_ne!(key(&d), base, "{mode:?}");
    }
    // Moving, recolouring or fading the matte source changes it too.
    let mut moved = doc.clone();
    moved
        .layer_mut(matte)
        .unwrap()
        .transform
        .position
        .set_static(Value::Vec2(DVec2::new(1.0, 0.0)))
        .unwrap();
    assert_ne!(key(&moved), base);
    let mut faded = doc.clone();
    faded
        .layer_mut(matte)
        .unwrap()
        .transform
        .opacity
        .set_static(Value::Scalar(0.5))
        .unwrap();
    assert_ne!(key(&faded), base);
    let mut recoloured = doc.clone();
    if let LayerKind::Solid { color, .. } = &mut recoloured.layer_mut(matte).unwrap().kind {
        color
            .set_static(Value::Color(LinearRgba::new(0.5, 0.5, 0.5, 1.0)))
            .unwrap();
    }
    assert_ne!(key(&recoloured), base);
    // Without the matte the layer is a plain draw again.
    let mut cleared = doc.clone();
    cleared.layer_mut(red).unwrap().matte = None;
    assert_ne!(key(&cleared), base);
    assert!(matches!(
        plan(&cleared).draws[1].source,
        DrawSource::Solid(_)
    ));
}

#[test]
fn a_matte_source_with_effects_is_drawn_through_its_own_chain() {
    let (mut doc, _, matte) = scene(
        WorkingSpace::Linear,
        TrackMatteMode::Luma,
        LinearRgba::WHITE,
    );
    let def = Arc::clone(
        registry::builtins()
            .latest(&voxy_core::EffectTypeId::new(registry::ids::INVERT))
            .unwrap(),
    );
    AddEffect {
        layer: matte,
        index: None,
        def,
    }
    .apply(&mut doc)
    .unwrap();
    let p = plan(&doc);
    let DrawSource::Chain { chain, .. } = &p.draws[0].source else {
        panic!("chain")
    };
    let input = chain.matte.as_ref().unwrap().input.as_ref().unwrap();
    let DrawSource::Chain { chain: inner, .. } = &input.source else {
        panic!("the matte source renders its effects")
    };
    assert_eq!(inner.effects.len(), 1);
}

// ----------------------------------------------------------------- pixels

/// Each mode, in both working spaces, against the expected values.
#[test]
fn every_mode_limits_the_layer_by_the_matte() {
    let Some(gpu) = gpu() else { return };
    let mut c = Compositor::new(&gpu.device);
    for space in [WorkingSpace::Linear, WorkingSpace::SrgbCompat] {
        // Red at half strength, as an 8-bit sRGB output value.
        let half = match space {
            WorkingSpace::Linear => (voxy_core::linear_to_srgb(0.5) * 255.0).round() as u8,
            WorkingSpace::SrgbCompat => 128,
        };
        let cases = [
            // (mode, matte colour, left pixel red, right pixel red)
            (TrackMatteMode::Alpha, LinearRgba::WHITE, 255, 0),
            (TrackMatteMode::AlphaInverted, LinearRgba::WHITE, 0, 255),
            (TrackMatteMode::Luma, half_grey(space), half, 0),
            (TrackMatteMode::LumaInverted, half_grey(space), half, 255),
            (TrackMatteMode::Luma, LinearRgba::WHITE, 255, 0),
            (TrackMatteMode::LumaInverted, LinearRgba::BLACK, 255, 255),
        ];
        for (mode, colour, left, right) in cases {
            let (doc, _, _) = scene(space, mode, colour);
            let img = render(&gpu, &mut c, &doc);
            for (x, want) in [(2, left), (13, right)] {
                let p = px(&img, x, 4);
                assert!(
                    p[0].abs_diff(want) <= 2 && p[1] <= 1 && p[2] <= 1 && p[3] == 255,
                    "{space:?} {mode:?} {colour:?} x={x}: {p:?}, want red {want}"
                );
            }
        }
    }
}

/// One golden per mode (Linux lavapipe references).
#[test]
fn goldens_per_mode() {
    let Some(gpu) = gpu() else { return };
    let mut c = Compositor::new(&gpu.device);
    for (mode, name) in [
        (TrackMatteMode::Alpha, "track_matte_alpha"),
        (TrackMatteMode::AlphaInverted, "track_matte_alpha_inverted"),
        (TrackMatteMode::Luma, "track_matte_luma"),
        (TrackMatteMode::LumaInverted, "track_matte_luma_inverted"),
    ] {
        let mut doc = Document::with_comp(
            "Matte",
            CompSettings {
                width: 32,
                height: 16,
                background: LinearRgba::new(0.0, 0.0, 0.2, 1.0),
                ..CompSettings::default()
            },
        );
        let comp = doc.main_comp.unwrap();
        let layer = solid(
            &mut doc,
            comp,
            LinearRgba::new(1.0, 0.6, 0.1, 1.0),
            DVec2::new(2.0, 2.0),
            DVec2::new(28.0, 12.0),
        );
        // A grey, partly transparent, rotated matte source over the
        // middle: soft coverage in luma and alpha, filtered edges.
        let block = solid(
            &mut doc,
            comp,
            LinearRgba::new(0.6, 0.6, 0.6, 0.75),
            DVec2::new(10.0, 1.0),
            DVec2::new(12.0, 14.0),
        );
        doc.layer_mut(block)
            .unwrap()
            .transform
            .rotation
            .set_static(Value::Scalar(15.0))
            .unwrap();
        SetTrackMatte {
            layer,
            matte: Some(mode.with_source(block)),
        }
        .apply(&mut doc)
        .unwrap();
        compare(name, &render(&gpu, &mut c, &doc));
    }
}

/// The matte is placed by both layers' transforms: a scaled matted layer
/// and a moved matte source line up in composition space.
#[test]
fn transforms_of_both_layers_are_respected() {
    let Some(gpu) = gpu() else { return };
    let mut c = Compositor::new(&gpu.device);
    let mut doc = Document::with_comp(
        "Matte",
        CompSettings {
            width: W,
            height: H,
            background: LinearRgba::BLACK,
            ..CompSettings::default()
        },
    );
    let comp = doc.main_comp.unwrap();
    let red = solid(
        &mut doc,
        comp,
        LinearRgba::new(1.0, 0.0, 0.0, 1.0),
        DVec2::ZERO,
        DVec2::new(8.0, 4.0),
    );
    doc.layer_mut(red)
        .unwrap()
        .transform
        .scale
        .set_static(Value::Vec2(DVec2::splat(2.0)))
        .unwrap();
    let matte = solid(
        &mut doc,
        comp,
        LinearRgba::WHITE,
        DVec2::new(12.0, 0.0),
        DVec2::new(4.0, 8.0),
    );
    SetTrackMatte {
        layer: red,
        matte: Some(TrackMatteMode::Alpha.with_source(matte)),
    }
    .apply(&mut doc)
    .unwrap();
    let img = render(&gpu, &mut c, &doc);
    assert_eq!(px(&img, 10, 4)[0], 0, "outside the matte");
    assert_eq!(px(&img, 14, 4)[0], 255, "inside the matte");
}

/// A matte source with an effect matters through its effect: inverting a
/// white source makes it black, so a luma matte hides the layer.
#[test]
fn the_matte_source_effects_apply() {
    let Some(gpu) = gpu() else { return };
    let mut c = Compositor::new(&gpu.device);
    let (mut doc, _, matte) = scene(
        WorkingSpace::Linear,
        TrackMatteMode::Luma,
        LinearRgba::WHITE,
    );
    assert_eq!(px(&render(&gpu, &mut c, &doc), 2, 4)[0], 255);
    let def = Arc::clone(
        registry::builtins()
            .latest(&voxy_core::EffectTypeId::new(registry::ids::INVERT))
            .unwrap(),
    );
    AddEffect {
        layer: matte,
        index: None,
        def,
    }
    .apply(&mut doc)
    .unwrap();
    assert_eq!(px(&render(&gpu, &mut c, &doc), 2, 4)[0], 0);
}

/// Inside a precomp the matte renders the same as at the top level.
#[test]
fn mattes_render_inside_a_precomp() {
    let Some(gpu) = gpu() else { return };
    let mut c = Compositor::new(&gpu.device);
    let (mut doc, _, _) = scene(
        WorkingSpace::Linear,
        TrackMatteMode::Alpha,
        LinearRgba::WHITE,
    );
    let child = doc.main_comp.unwrap();
    let parent = doc.add_comp(CompSettings {
        name: "Parent".into(),
        width: W,
        height: H,
        background: LinearRgba::BLACK,
        ..CompSettings::default()
    });
    voxy_core::command::AddSourceLayer {
        comp: parent,
        source: voxy_core::SourceRef::Comp(child),
        index: 0,
        in_point: Time::ZERO,
    }
    .apply(&mut doc)
    .unwrap();
    doc.main_comp = Some(parent);
    let img = render(&gpu, &mut c, &doc);
    assert_eq!(px(&img, 2, 4)[0], 255);
    assert_eq!(px(&img, 13, 4)[0], 0);
}
