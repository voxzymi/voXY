//! The editor's OpenFX runtime against the real sandbox: scanning a
//! bundle, rendering through it, and a crashing plugin being blocked
//! until Retry.

#![allow(clippy::unwrap_used)]

mod common;

use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use voxy_core::external::{CpuFrame, ExternalEffects, Region};
use voxy_core::glam::DVec2;
use voxy_core::{EffectId, EvaluatedEffect, Value, WorkingSpace};
use voxy_ofx_host::client::Timeouts;
use voxy_ofx_host::runtime::{OfxRuntime, plugin_type};

const EXE: &str = env!("CARGO_BIN_EXE_voxy-ofx-sandbox");

fn effect(id: u64, plugin: &str, gain: f64) -> EvaluatedEffect {
    EvaluatedEffect {
        id: EffectId(id),
        type_id: plugin_type(plugin),
        version: 1,
        params: vec![
            (Arc::from("gain"), Value::Scalar(gain)),
            (Arc::from("straight"), Value::Bool(false)),
        ],
        matte: None,
        frame: 0,
        layer_progress: 0.0,
        timeline: None,
    }
}

/// A 3×2 frame whose rows differ, to catch a flip.
fn frame() -> CpuFrame {
    let mut pixels = Vec::new();
    for y in 0..2 {
        for x in 0..3 {
            let v = 0.1 * f32::from(u8::try_from(x + 3 * y).unwrap());
            pixels.extend_from_slice(&[v, v / 2.0, 0.05, 1.0]);
        }
    }
    CpuFrame {
        width: 3,
        height: 2,
        origin: DVec2::ZERO,
        texel_scale: 1.0,
        layer_size: DVec2::new(3.0, 2.0),
        space: WorkingSpace::Linear,
        pixels,
        layers: Vec::new(),
    }
}

#[test]
fn scan_render_block_and_retry() {
    let tmp = tempfile::tempdir().unwrap();
    let bundle = common::bundle(tmp.path());
    let timeouts = Timeouts {
        render: Duration::from_millis(500),
        ..Timeouts::default()
    };
    let rt = OfxRuntime::new(Path::new(EXE), tmp.path(), timeouts).unwrap();
    let scan = rt.scan(std::slice::from_ref(&bundle));
    let mut names: Vec<&str> = scan.definitions.iter().map(|d| &*d.name).collect();
    names.sort_unstable();
    assert_eq!(
        names,
        [
            "Test Blur",
            "Test Fade",
            "Test Gain",
            "Test Gain",
            "Test Gain",
            "Test Keyer",
            "Test Lag",
            "Test Matte",
            "Test Solid",
            "Test Transform"
        ],
        "gain, crash, hang share the description"
    );
    assert_eq!(scan.problems, vec![]);
    assert!(rt.supports(&plugin_type("org.voxy.test.Gain")));

    let mut f = frame();
    let before = f.pixels.clone();
    rt.render(&effect(1, "org.voxy.test.Gain", 2.0), &mut f)
        .unwrap();
    let want: Vec<f32> = before
        .iter()
        .enumerate()
        .map(|(i, v)| if i % 4 == 3 { *v } else { v * 2.0 })
        .collect();
    assert!(
        f.pixels
            .iter()
            .zip(&want)
            .all(|(a, b)| (a - b).abs() < 1e-6),
        "{:?}",
        f.pixels
    );
    // A second render reuses the instance, with new parameters.
    let mut g = frame();
    rt.render(&effect(1, "org.voxy.test.Gain", 0.5), &mut g)
        .unwrap();
    assert!((g.pixels[4] - before[4] * 0.5).abs() < 1e-6);

    // The crash plugin kills its sandbox and is blocked.
    let err = rt
        .render(&effect(2, "org.voxy.test.Crash", 2.0), &mut frame())
        .unwrap_err();
    assert!(err.contains("crashed during Render"), "{err}");
    let blocked = rt.blocked(&plugin_type("org.voxy.test.Crash")).unwrap();
    assert!(!blocked.persistent);
    assert_eq!(
        rt.render(&effect(2, "org.voxy.test.Crash", 2.0), &mut frame())
            .unwrap_err(),
        err,
        "blocked: no new attempt"
    );

    // The gain plugin in the same bundle carries on in a new sandbox.
    let mut h = frame();
    rt.render(&effect(1, "org.voxy.test.Gain", 2.0), &mut h)
        .unwrap();
    assert_eq!(h.pixels, f.pixels);

    // A hang times out and blocks too.
    let err = rt
        .render(&effect(3, "org.voxy.test.Hang", 2.0), &mut frame())
        .unwrap_err();
    assert!(err.contains("did not finish Render"), "{err}");

    // Retry unblocks; the crash plugin crashes again and counts twice.
    rt.retry(&plugin_type("org.voxy.test.Crash"));
    assert_eq!(rt.blocked(&plugin_type("org.voxy.test.Crash")), None);
    assert!(
        rt.render(&effect(2, "org.voxy.test.Crash", 2.0), &mut frame())
            .is_err()
    );
}

#[test]
fn a_bundle_that_does_not_load_is_reported() {
    let tmp = tempfile::tempdir().unwrap();
    let rt = OfxRuntime::new(Path::new(EXE), tmp.path(), Timeouts::default()).unwrap();
    let empty = tmp.path().join("Empty.ofx.bundle");
    std::fs::create_dir_all(&empty).unwrap();
    let scan = rt.scan(&[empty]);
    assert_eq!(scan.definitions.len(), 0);
    assert_eq!(scan.problems.len(), 1);
    assert!(
        scan.problems[0].1.contains("no binary"),
        "{:?}",
        scan.problems
    );
}

#[test]
fn the_cache_skips_unchanged_bundles_and_redescribes_changed_ones() {
    let tmp = tempfile::tempdir().unwrap();
    let bundle = common::bundle(tmp.path());
    let cache = tmp.path().join("config").join("ofx-cache.json");

    let first = OfxRuntime::new(Path::new(EXE), tmp.path(), Timeouts::default()).unwrap();
    let a = first.scan_cached(std::slice::from_ref(&bundle), &cache);
    assert_eq!(first.sandboxes_running(), 1);
    assert!(cache.is_file());
    drop(first);

    let second = OfxRuntime::new(Path::new(EXE), tmp.path(), Timeouts::default()).unwrap();
    let b = second.scan_cached(std::slice::from_ref(&bundle), &cache);
    assert_eq!(second.sandboxes_running(), 0, "described from the cache");
    assert_eq!(a.definitions, b.definitions);
    // A plugin from the cache still renders: its sandbox starts on demand.
    let mut f = frame();
    second
        .render(&effect(9, "org.voxy.test.Gain", 2.0), &mut f)
        .unwrap();
    assert_eq!(second.sandboxes_running(), 1);
    drop(second);

    // A changed binary (here: one byte longer) is described again.
    let bin = std::fs::read_dir(bundle.join("Contents"))
        .unwrap()
        .next()
        .unwrap()
        .unwrap()
        .path()
        .join("VoxyTest.ofx");
    let mut bytes = std::fs::read(&bin).unwrap();
    bytes.push(0);
    std::fs::write(&bin, bytes).unwrap();
    let third = OfxRuntime::new(Path::new(EXE), tmp.path(), Timeouts::default()).unwrap();
    let c = third.scan_cached(std::slice::from_ref(&bundle), &cache);
    assert_eq!(third.sandboxes_running(), 1, "re-described");
    assert_eq!(c.definitions, a.definitions);
}

#[test]
fn a_generator_replaces_the_input() {
    let tmp = tempfile::tempdir().unwrap();
    let bundle = common::bundle(tmp.path());
    let rt = OfxRuntime::new(Path::new(EXE), tmp.path(), Timeouts::default()).unwrap();
    let scan = rt.scan(std::slice::from_ref(&bundle));
    let def = scan
        .definitions
        .iter()
        .find(|d| d.type_id == plugin_type("org.voxy.test.Solid"))
        .expect("the generator-only plugin is mapped");
    assert_eq!(
        def.params.iter().map(|p| &*p.name).collect::<Vec<_>>(),
        ["color"]
    );
    let fx = EvaluatedEffect {
        id: EffectId(1),
        type_id: plugin_type("org.voxy.test.Solid"),
        version: 1,
        params: vec![(
            Arc::from("color"),
            Value::Color(voxy_core::LinearRgba::new(0.5, 0.25, 1.0, 0.5)),
        )],
        matte: None,
        frame: 0,
        layer_progress: 0.0,
        timeline: None,
    };
    let mut f = frame();
    rt.render(&fx, &mut f).unwrap();
    for px in f.pixels.as_chunks::<4>().0 {
        assert_eq!(*px, [0.25, 0.125, 0.5, 0.5], "premultiplied colour");
    }
}

#[test]
fn an_identity_passes_the_input_through_without_rendering() {
    let tmp = tempfile::tempdir().unwrap();
    let bundle = common::bundle(tmp.path());
    let rt = OfxRuntime::new(Path::new(EXE), tmp.path(), Timeouts::default()).unwrap();
    rt.scan(std::slice::from_ref(&bundle));
    // The crash plugin is an identity at gain 1, so Render (which would
    // crash) is never called.
    let mut f = frame();
    rt.render(&effect(1, "org.voxy.test.Crash", 1.0), &mut f)
        .unwrap();
    assert_eq!(f, frame());
    assert_eq!(rt.blocked(&plugin_type("org.voxy.test.Crash")), None);
    // Not an identity: it renders, and crashes.
    assert!(
        rt.render(&effect(1, "org.voxy.test.Crash", 2.0), &mut frame())
            .is_err()
    );
}

fn blur(id: u64, radius: f64) -> EvaluatedEffect {
    EvaluatedEffect {
        id: EffectId(id),
        type_id: plugin_type("org.voxy.test.Blur"),
        version: 1,
        params: vec![(Arc::from("radius"), Value::Scalar(radius))],
        matte: None,
        frame: 0,
        layer_progress: 0.0,
        timeline: None,
    }
}

#[test]
fn the_plugins_region_of_definition_and_absolute_coordinates() {
    let tmp = tempfile::tempdir().unwrap();
    let bundle = common::bundle(tmp.path());
    let rt = OfxRuntime::new(Path::new(EXE), tmp.path(), Timeouts::default()).unwrap();
    rt.scan(std::slice::from_ref(&bundle));
    let layer = DVec2::new(4.0, 3.0);
    let input = Region {
        min: DVec2::ZERO,
        max: layer,
    };
    // Grown by the radius, in layer pixels (y down).
    assert_eq!(
        rt.region_of_definition(&blur(1, 2.0), input, layer),
        Region {
            min: DVec2::splat(-2.0),
            max: DVec2::new(6.0, 5.0),
        }
    );
    // A region off the layer's origin maps through canonical (y up) and
    // back unchanged.
    let off = Region {
        min: DVec2::new(1.0, -1.0),
        max: DVec2::new(3.0, 2.0),
    };
    assert_eq!(
        rt.region_of_definition(&blur(1, 1.0), off, layer),
        Region {
            min: DVec2::new(0.0, -2.0),
            max: DVec2::new(4.0, 3.0),
        }
    );
    // Not a plugin's effect: the input.
    assert_eq!(
        rt.region_of_definition(&effect(5, "nope", 1.0), off, layer),
        off
    );

    // A dot at layer (2, 1) in a buffer covering layer x 1..4, y 0..3 (not
    // at the layer's origin). The blur (radius 1) spreads it over the 3×3
    // box around it, which is the whole buffer.
    let (w, h) = (3u32, 3u32);
    let mut pixels = vec![0.0f32; (w * h * 4) as usize];
    let dot = ((w + 1) * 4) as usize; // buffer (1, 1) = layer (2, 1)
    pixels[dot..dot + 4].copy_from_slice(&[9.0, 9.0, 9.0, 9.0]);
    let mut f = CpuFrame {
        width: w,
        height: h,
        origin: DVec2::new(1.0, 0.0),
        texel_scale: 1.0,
        layer_size: layer,
        space: WorkingSpace::Linear,
        pixels,
        layers: Vec::new(),
    };
    rt.render(&blur(2, 1.0), &mut f).unwrap();
    for px in f.pixels.as_chunks::<4>().0 {
        assert_eq!(*px, [1.0; 4], "every pixel averages the dot over 9");
    }
}

fn fade(id: u64, auto: bool, transition: f64, progress: f64) -> EvaluatedEffect {
    EvaluatedEffect {
        id: EffectId(id),
        type_id: plugin_type("org.voxy.test.Fade"),
        version: 1,
        params: vec![
            (Arc::from("Transition"), Value::Scalar(transition)),
            (Arc::from("voxy.auto"), Value::Bool(auto)),
            (Arc::from("voxy.clip.SourceTo"), Value::Layer(None)),
        ],
        matte: None,
        frame: 0,
        layer_progress: progress,
        timeline: None,
    }
}

#[test]
fn a_transition_mixes_its_input_into_the_layer_it_names() {
    let tmp = tempfile::tempdir().unwrap();
    let bundle = common::bundle(tmp.path());
    let rt = OfxRuntime::new(Path::new(EXE), tmp.path(), Timeouts::default()).unwrap();
    let scan = rt.scan(std::slice::from_ref(&bundle));
    let def = scan
        .definitions
        .iter()
        .find(|d| d.type_id == plugin_type("org.voxy.test.Fade"))
        .unwrap();
    assert_eq!(def.category, voxy_core::registry::Category::Transition);
    assert_eq!(
        def.params.iter().map(|p| &*p.name).collect::<Vec<_>>(),
        ["Transition", "voxy.auto", "voxy.clip.SourceTo"]
    );

    let a = frame();
    let with_b = |f: &mut CpuFrame| {
        f.layers = vec![(Arc::from("voxy.clip.SourceTo"), vec![1.0; f.pixels.len()])];
    };
    // Auto off: Transition 0.25.
    let mut f = frame();
    with_b(&mut f);
    rt.render(&fade(1, false, 0.25, 0.9), &mut f).unwrap();
    for (out, a) in f.pixels.iter().zip(&a.pixels) {
        assert!((out - (a * 0.75 + 0.25)).abs() < 1e-6, "{out} from {a}");
    }
    // Auto on: the layer's progress (0.5) wins over Transition.
    let mut f = frame();
    with_b(&mut f);
    rt.render(&fade(1, true, 0.25, 0.5), &mut f).unwrap();
    for (out, a) in f.pixels.iter().zip(&a.pixels) {
        assert!((out - (a * 0.5 + 0.5)).abs() < 1e-6);
    }
    // At 1 the plugin is an identity on SourceTo: B is passed through.
    let mut f = frame();
    with_b(&mut f);
    rt.render(&fade(1, true, 0.0, 1.0), &mut f).unwrap();
    assert_eq!(f.pixels, vec![1.0; a.pixels.len()]);
    // No B layer: a fade to transparency.
    let mut f = frame();
    rt.render(&fade(1, false, 0.5, 0.0), &mut f).unwrap();
    for (out, a) in f.pixels.iter().zip(&a.pixels) {
        assert!((out - a * 0.5).abs() < 1e-6);
    }
}

fn matte(id: u64, invert: bool) -> EvaluatedEffect {
    EvaluatedEffect {
        id: EffectId(id),
        type_id: plugin_type("org.voxy.test.Matte"),
        version: 1,
        params: vec![
            (Arc::from("invert"), Value::Bool(invert)),
            (Arc::from("voxy.clip.Matte"), Value::Layer(None)),
        ],
        matte: None,
        frame: 0,
        layer_progress: 0.0,
        timeline: None,
    }
}

#[test]
fn a_general_context_plugin_reads_its_extra_clip_and_never_gets_a_mask() {
    let tmp = tempfile::tempdir().unwrap();
    let bundle = common::bundle(tmp.path());
    let rt = OfxRuntime::new(Path::new(EXE), tmp.path(), Timeouts::default()).unwrap();
    let scan = rt.scan(std::slice::from_ref(&bundle));
    let def = scan
        .definitions
        .iter()
        .find(|d| d.type_id == plugin_type("org.voxy.test.Matte"))
        .unwrap();
    // The extra clip is a layer reference; the mask clip has none.
    assert_eq!(
        def.params.iter().map(|p| &*p.name).collect::<Vec<_>>(),
        ["invert", "voxy.clip.Matte"]
    );
    let clip = def.param("voxy.clip.Matte").unwrap();
    assert_eq!(&*clip.desc.label, "Matte Layer");
    assert!(clip.hint.as_deref().unwrap().contains("(optional)"));

    // The matte layer's alpha: 0.25 everywhere.
    let a = frame();
    let mut f = frame();
    f.layers = vec![(
        Arc::from("voxy.clip.Matte"),
        [0.0, 0.0, 0.0, 0.25].repeat(f.pixels.len() / 4),
    )];
    let layers = f.layers.clone();
    rt.render(&matte(1, false), &mut f).unwrap();
    for (out, a) in f.pixels.iter().zip(&a.pixels) {
        assert!((out - a * 0.25).abs() < 1e-6);
    }
    let mut f = frame();
    f.layers = layers;
    rt.render(&matte(1, true), &mut f).unwrap();
    for (out, a) in f.pixels.iter().zip(&a.pixels) {
        assert!((out - a * 0.75).abs() < 1e-6);
    }
    // No matte layer: transparent, so the output is too.
    let mut f = frame();
    rt.render(&matte(1, false), &mut f).unwrap();
    assert!(f.pixels.iter().all(|v| *v == 0.0));
}

#[test]
fn a_plugin_reads_parameters_at_other_times_and_their_keys() {
    use voxy_core::{EffectTimeline, FrameRate, PropId, Property, PropertyDesc, Unit, ValueKind};
    let tmp = tempfile::tempdir().unwrap();
    let bundle = common::bundle(tmp.path());
    let rt = OfxRuntime::new(Path::new(EXE), tmp.path(), Timeouts::default()).unwrap();
    rt.scan(std::slice::from_ref(&bundle));

    // `gain` keyed 1 at frame 0 and 3 at frame 10 (linear), at 25 fps.
    let desc = Arc::new(PropertyDesc {
        key: "ofx:org.voxy.test.Lag/gain".into(),
        label: "gain".into(),
        kind: ValueKind::Scalar,
        default: Value::Scalar(1.0),
        range: None,
        soft_range: None,
        unit: Unit::None,
        animatable: true,
        spatial: false,
    });
    let rate = FrameRate::FPS_25;
    let mut gain = Property::with_default(PropId(1), desc);
    gain.set_animated(rate.frame_to_time(0), true).unwrap();
    gain.add_keyframe(rate.frame_to_time(10)).unwrap();
    gain.set_value_at(rate.frame_to_time(10), Value::Scalar(3.0))
        .unwrap();
    let timeline = Arc::new(EffectTimeline {
        frame_rate: rate,
        params: vec![(Arc::from("gain"), gain)],
    });
    let at = |frame: f64| match timeline.value_at("gain", frame).unwrap() {
        Value::Scalar(v) => v,
        other => panic!("{other:?}"),
    };
    assert!((at(4.0) - 1.8).abs() < 1e-9 && (at(5.0) - 2.0).abs() < 1e-9);
    assert_eq!(timeline.key_frames("gain").unwrap(), vec![0.0, 10.0]);

    // Rendered at frame 5, the plugin multiplies by gain at frame 4, which
    // only the editor knows, and writes the key count (2) into alpha.
    let fx = EvaluatedEffect {
        id: EffectId(1),
        type_id: plugin_type("org.voxy.test.Lag"),
        version: 1,
        params: vec![(Arc::from("gain"), Value::Scalar(at(5.0)))],
        matte: None,
        frame: 5,
        layer_progress: 0.0,
        timeline: Some(Arc::clone(&timeline)),
    };
    let a = frame();
    let mut f = frame();
    rt.render(&fx, &mut f).unwrap();
    for (out, a) in f
        .pixels
        .as_chunks::<4>()
        .0
        .iter()
        .zip(a.pixels.as_chunks::<4>().0)
    {
        for k in 0..3 {
            assert!((out[k] - a[k] * 1.8).abs() < 1e-5, "{out:?} from {a:?}");
        }
        assert_eq!(out[3], 2.0, "two keys");
    }

    // Without keys there is nothing to ask: the snapshot value holds.
    let still = EvaluatedEffect {
        timeline: None,
        params: vec![(Arc::from("gain"), Value::Scalar(2.0))],
        id: EffectId(2),
        ..fx
    };
    let mut f = frame();
    rt.render(&still, &mut f).unwrap();
    assert!((f.pixels[0] - a.pixels[0] * 2.0).abs() < 1e-6);
    assert_eq!(f.pixels[3], 0.0, "no keys");
}

#[test]
fn a_push_button_returns_the_plugins_edits_and_messages() {
    use voxy_ofx_host::runtime::PluginChange;
    let tmp = tempfile::tempdir().unwrap();
    let bundle = common::bundle(tmp.path());
    let rt = OfxRuntime::new(Path::new(EXE), tmp.path(), Timeouts::default()).unwrap();
    let scan = rt.scan(std::slice::from_ref(&bundle));
    let def = scan
        .definitions
        .iter()
        .find(|d| d.type_id == plugin_type("org.voxy.test.Lag"))
        .unwrap();
    assert_eq!(
        def.param("double").unwrap().flags.visibility,
        voxy_core::registry::ParamVisibility::Button
    );
    let fx = EvaluatedEffect {
        id: EffectId(1),
        type_id: plugin_type("org.voxy.test.Lag"),
        version: 1,
        params: vec![
            (Arc::from("gain"), Value::Scalar(1.5)),
            (Arc::from("double"), Value::Bool(false)),
        ],
        matte: None,
        frame: 3,
        layer_progress: 0.0,
        timeline: None,
    };
    let change = rt
        .instance_changed(&fx, DVec2::new(3.0, 2.0), "double")
        .unwrap();
    assert_eq!(
        change.changes,
        vec![PluginChange::Set {
            name: "gain".into(),
            frame: None,
            value: Value::Scalar(3.0),
        }]
    );
    assert_eq!(change.messages.len(), 1);
    assert_eq!(change.messages[0].text, "Gain doubled");
    // Another parameter: the plugin changes nothing.
    let none = rt
        .instance_changed(&fx, DVec2::new(3.0, 2.0), "gain")
        .unwrap();
    assert_eq!(none.changes, vec![]);
}

/// A document with one solid layer; returns it with the layer and its
/// composition.
fn doc_with_layer() -> (voxy_core::History, voxy_core::LayerId, voxy_core::CompId) {
    use voxy_core::command::AddSolidLayer;
    use voxy_core::{CompSettings, Document, History, LinearRgba};
    let doc = Document::with_comp(
        "Buttons",
        CompSettings {
            width: 64,
            height: 36,
            ..CompSettings::default()
        },
    );
    let comp = doc.main_comp.unwrap();
    let mut h = History::new(doc);
    h.execute(AddSolidLayer {
        comp,
        name: None,
        color: LinearRgba::new(1.0, 0.5, 0.25, 1.0),
        index: 0,
    })
    .unwrap();
    let layer = h.current().comp(comp).unwrap().layers[0].id;
    (h, layer, comp)
}

/// The effect `id` of `layer` at `time`, as the renderer would hand it to
/// a plugin.
fn evaluated(
    h: &voxy_core::History,
    comp: voxy_core::CompId,
    layer: voxy_core::LayerId,
) -> EvaluatedEffect {
    let eval = voxy_core::evaluate(h.current(), comp, voxy_core::Time::ZERO).unwrap();
    eval.layers
        .iter()
        .find(|l| l.id == layer)
        .unwrap()
        .effects
        .first()
        .cloned()
        .expect("the layer has an enabled effect")
}

fn gain_of(h: &voxy_core::History, layer: voxy_core::LayerId) -> Value {
    h.current().find_layer(layer).unwrap().1.effects[0]
        .param("gain")
        .unwrap()
        .value_at(voxy_core::Time::ZERO)
}

/// Pressing a push button end to end (the editor's click handler does these
/// steps): the plugin hears `InstanceChanged` through the real sandbox, what
/// it changes comes back as edits, one undo step applies them to the
/// document, and a button that does nothing gets a notice instead of
/// silence.
#[test]
fn a_button_press_reaches_the_plugin_and_changes_the_document_in_one_undo_step() {
    use voxy_core::command::{AddEffect, PluginParamEdits};
    use voxy_core::{FrameRate, Time};
    let tmp = tempfile::tempdir().unwrap();
    let bundle = common::bundle(tmp.path());
    let rt = OfxRuntime::new(Path::new(EXE), tmp.path(), Timeouts::default()).unwrap();
    let scan = rt.scan(std::slice::from_ref(&bundle));
    let def = scan
        .definitions
        .iter()
        .find(|d| d.type_id == plugin_type("org.voxy.test.Lag"))
        .unwrap();

    let (mut h, layer, comp) = doc_with_layer();
    h.execute(AddEffect {
        layer,
        index: None,
        def: Arc::new(def.clone()),
    })
    .unwrap();
    let effect = h.current().find_layer(layer).unwrap().1.effects[0].id;
    let before = gain_of(&h, layer);
    let Value::Scalar(start) = before else {
        panic!("gain is a scalar")
    };
    let rate = FrameRate::FPS_24;

    // The click: send the new values, hear back what the plugin did.
    let fx = evaluated(&h, comp, layer);
    let change = rt
        .instance_changed(&fx, DVec2::new(64.0, 36.0), "double")
        .unwrap();
    assert!(change.handled, "the plugin handled the button");
    assert_eq!(change.button_notice("Double"), None, "it did something");
    assert_eq!(
        change.visible_message().map(|m| m.text.as_str()),
        Some("Gain doubled")
    );

    // Its edits are one undo step of their own.
    let edits = change.edits(rate, Time::ZERO);
    assert_eq!(edits.len(), 1);
    h.execute(PluginParamEdits {
        layer,
        effect,
        edits,
        label: "Double".into(),
        merge: None,
    })
    .unwrap();
    assert_eq!(gain_of(&h, layer), Value::Scalar(start * 2.0));
    assert!(h.undo());
    assert_eq!(
        gain_of(&h, layer),
        before,
        "one undo restores it, and the effect is still there"
    );

    // The renderer's next frame sees the plugin's value after a redo.
    assert!(h.redo());
    let fx = evaluated(&h, comp, layer);
    assert!(
        fx.params
            .contains(&(Arc::from("gain"), Value::Scalar(start * 2.0)))
    );
}

/// A button the plugin does nothing with is reported, in both ways a
/// plugin can do nothing: handling the change without effect, or declining
/// it (`kOfxStatReplyDefault`).
#[test]
fn a_button_the_plugin_ignores_gets_a_notice() {
    let tmp = tempfile::tempdir().unwrap();
    let bundle = common::bundle(tmp.path());
    let rt = OfxRuntime::new(Path::new(EXE), tmp.path(), Timeouts::default()).unwrap();
    let scan = rt.scan(std::slice::from_ref(&bundle));
    let size = DVec2::new(3.0, 2.0);
    let at_defaults = |plugin: &str, id: u64| {
        let def = scan
            .definitions
            .iter()
            .find(|d| d.type_id == plugin_type(plugin))
            .unwrap();
        EvaluatedEffect {
            id: EffectId(id),
            type_id: def.type_id.clone(),
            version: 1,
            params: def
                .params
                .iter()
                .map(|p| (Arc::from(&*p.name), p.desc.default.clone()))
                .collect(),
            matte: None,
            frame: 0,
            layer_progress: 0.0,
            timeline: None,
        }
    };

    // Lag handles InstanceChanged, but only its "double" button does anything.
    let lag = at_defaults("org.voxy.test.Lag", 1);
    let quiet = rt.instance_changed(&lag, size, "gain").unwrap();
    assert!(quiet.handled);
    assert_eq!(quiet.changes, vec![]);
    let notice = quiet.button_notice("Gain").unwrap();
    assert!(
        notice.contains("\"Gain\"") && notice.contains("changed nothing"),
        "{notice}"
    );
    assert!(notice.contains("plugin windows"), "{notice}");

    // Blur has no InstanceChanged handler at all: the plugin declines.
    let blur = at_defaults("org.voxy.test.Blur", 2);
    let declined = rt.instance_changed(&blur, size, "size").unwrap();
    assert!(!declined.handled, "kOfxStatReplyDefault is not handling");
    assert_eq!(declined.changes, vec![]);
    let notice = declined.button_notice("Size").unwrap();
    assert!(notice.contains("does not respond"), "{notice}");

    // A plugin that only logs has done nothing the user can see.
    let mut logged = quiet.clone();
    logged.messages.push(voxy_ofx_host::effect::Message {
        kind: voxy_ofx_host::effect::MessageKind::Log,
        id: None,
        text: "internal".into(),
    });
    assert!(logged.button_notice("Gain").is_some());
    logged.messages[0].kind = voxy_ofx_host::effect::MessageKind::Message;
    assert_eq!(logged.button_notice("Gain"), None);
}

#[test]
fn renders_in_a_sequence_are_announced_to_the_plugin() {
    let tmp = tempfile::tempdir().unwrap();
    let bundle = common::bundle(tmp.path());
    let rt = OfxRuntime::new(Path::new(EXE), tmp.path(), Timeouts::default()).unwrap();
    rt.scan(std::slice::from_ref(&bundle));
    let fx = EvaluatedEffect {
        id: EffectId(1),
        type_id: plugin_type("org.voxy.test.Lag"),
        version: 1,
        params: vec![(Arc::from("gain"), Value::Scalar(1.0))],
        matte: None,
        frame: 0,
        layer_progress: 0.0,
        timeline: None,
    };
    let alpha = || {
        let mut f = frame();
        rt.render(&fx, &mut f).unwrap();
        f.pixels[3]
    };
    assert_eq!(alpha(), 0.0, "not in a sequence");
    rt.begin_sequence([0, 24], true);
    assert_eq!(alpha(), 110.0, "begun, and the render says sequential");
    assert_eq!(alpha(), 110.0, "begun once");
    rt.end_sequence();
    assert_eq!(alpha(), 0.0, "ended");
    // A new sequence starts over; ending twice is harmless.
    rt.begin_sequence([3, 4], false);
    assert_eq!(alpha(), 110.0);
    rt.end_sequence();
    rt.end_sequence();
    assert_eq!(alpha(), 0.0);
}
