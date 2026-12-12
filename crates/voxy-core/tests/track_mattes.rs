//! G2 slice 1: layer-level track mattes (design proposal §3.1, §4.2): the
//! model, its command, undo, reference integrity, the project format and
//! evaluation.

#![allow(clippy::unwrap_used)]

use voxy_core::command::{
    AddSolidLayer, AddSourceLayer, DuplicateComposition, MoveLayer, PrecomposeLayers,
    PrecomposeMode, RemoveLayers, SetLayerVisible, SetTrackMatte, UnprecomposeLayer,
};
use voxy_core::{
    CommandError, CompId, CompSettings, Document, History, LayerId, LayerKind, LinearRgba,
    MatteChannel, SourceRef, Time, TrackMatte, TrackMatteMode, ValidationError, evaluate, persist,
};

struct Fixture {
    h: History,
    comp: CompId,
}

impl Fixture {
    /// A composition with `n` solids; `ids()[0]` is the top layer.
    fn new(n: usize) -> Self {
        let doc = Document::with_comp(
            "Mattes",
            CompSettings {
                width: 64,
                height: 36,
                ..CompSettings::default()
            },
        );
        let comp = doc.main_comp.unwrap();
        let mut h = History::new(doc);
        for i in 0..n {
            h.execute(AddSolidLayer {
                comp,
                name: Some(format!("Solid {i}")),
                color: LinearRgba::new(1.0, 0.5, 0.25, 1.0),
                index: 0,
            })
            .unwrap();
        }
        Fixture { h, comp }
    }

    fn ids(&self) -> Vec<LayerId> {
        self.ids_in(self.comp)
    }

    fn ids_in(&self, comp: CompId) -> Vec<LayerId> {
        self.doc()
            .comp(comp)
            .unwrap()
            .layers
            .iter()
            .map(|l| l.id)
            .collect()
    }

    fn doc(&self) -> &Document {
        self.h.current()
    }

    fn matte(&self, layer: LayerId) -> Option<TrackMatte> {
        self.doc().find_layer(layer).unwrap().1.matte
    }

    fn set(&mut self, layer: LayerId, matte: Option<TrackMatte>) -> Result<(), CommandError> {
        self.h.execute(SetTrackMatte { layer, matte })
    }
}

fn alpha(layer: LayerId) -> TrackMatte {
    TrackMatteMode::Alpha.with_source(layer)
}

#[test]
fn modes_map_to_channel_and_invert() {
    for mode in TrackMatteMode::ALL {
        let m = mode.with_source(LayerId(3));
        assert_eq!(m.mode(), mode);
        assert_eq!(m.channel, mode.channel());
        assert_eq!(m.invert, mode.inverted());
    }
    assert_eq!(TrackMatteMode::Luma.channel(), MatteChannel::Luma);
    // Coverage: alpha, luma of the premultiplied colour, inverted.
    let px = [0.5, 0.5, 0.5, 0.5];
    assert_eq!(alpha(LayerId(1)).coverage(px), 0.5);
    let luma = TrackMatteMode::Luma.with_source(LayerId(1)).coverage(px);
    assert!((luma - 0.5).abs() < 1e-6);
    let inv = TrackMatteMode::LumaInverted.with_source(LayerId(1));
    assert_eq!(inv.coverage([0.0; 4]), 1.0);
    assert_eq!(
        TrackMatteMode::AlphaInverted
            .with_source(LayerId(1))
            .coverage([0.0, 0.0, 0.0, 1.0]),
        0.0
    );
}

#[test]
fn set_and_clear_are_one_undo_step_each() {
    let mut f = Fixture::new(2);
    let [top, bottom] = f.ids()[..] else {
        unreachable!()
    };
    f.set(bottom, Some(alpha(top))).unwrap();
    assert_eq!(f.h.undo_label(), Some("Set Track Matte"));
    assert_eq!(f.matte(bottom), Some(alpha(top)));
    // Changing the mode is another single step.
    let luma = TrackMatteMode::LumaInverted.with_source(top);
    f.set(bottom, Some(luma)).unwrap();
    assert_eq!(f.matte(bottom), Some(luma));
    f.set(bottom, None).unwrap();
    assert_eq!(f.h.undo_label(), Some("Clear Track Matte"));
    assert_eq!(f.matte(bottom), None);
    assert!(f.h.undo());
    assert_eq!(f.matte(bottom), Some(luma));
    assert!(f.h.undo());
    assert_eq!(f.matte(bottom), Some(alpha(top)));
    assert!(f.h.undo());
    assert_eq!(f.matte(bottom), None);
    assert!(f.h.redo());
    assert_eq!(f.matte(bottom), Some(alpha(top)));
}

#[test]
fn self_other_comp_cycles_and_adjustment_layers_are_rejected() {
    let mut f = Fixture::new(3);
    let [a, b, c] = f.ids()[..] else {
        unreachable!()
    };
    assert!(matches!(
        f.set(a, Some(alpha(a))),
        Err(CommandError::Invalid(_))
    ));
    // A layer of another composition.
    let other = f.h.current().clone();
    let mut doc = (*other).clone();
    let comp2 = doc.add_comp(CompSettings::default());
    let mut h2 = History::new(doc);
    h2.execute(AddSolidLayer {
        comp: comp2,
        name: None,
        color: LinearRgba::WHITE,
        index: 0,
    })
    .unwrap();
    let foreign = h2.current().comp(comp2).unwrap().layers[0].id;
    assert!(matches!(
        h2.execute(SetTrackMatte {
            layer: a,
            matte: Some(alpha(foreign)),
        }),
        Err(CommandError::Invalid(_))
    ));
    // Chains are fine, cycles are not.
    f.set(a, Some(alpha(b))).unwrap();
    f.set(b, Some(alpha(c))).unwrap();
    assert!(matches!(
        f.set(c, Some(alpha(a))),
        Err(CommandError::Invalid(_))
    ));
    assert!(matches!(
        f.set(b, Some(alpha(a))),
        Err(CommandError::Invalid(_))
    ));
    // Missing layers.
    assert!(matches!(
        f.set(LayerId(9999), Some(alpha(a))),
        Err(CommandError::NotFound(_))
    ));
    assert!(matches!(
        f.set(c, Some(alpha(LayerId(9999)))),
        Err(CommandError::Invalid(_))
    ));
    // An adjustment layer cannot use one.
    f.h.execute(voxy_core::command::AddAdjustmentLayer {
        comp: f.comp,
        name: None,
        index: 0,
    })
    .unwrap();
    let adj = f.ids()[0];
    assert!(matches!(
        f.set(adj, Some(alpha(c))),
        Err(CommandError::Invalid(_))
    ));
    // Nothing above changed the document except the two good edits.
    assert_eq!(f.matte(a), Some(alpha(b)));
    assert_eq!(f.matte(b), Some(alpha(c)));
    assert_eq!(f.matte(c), None);
}

#[test]
fn reordering_keeps_the_reference() {
    let mut f = Fixture::new(3);
    let [a, _, c] = f.ids()[..] else {
        unreachable!()
    };
    f.set(c, Some(alpha(a))).unwrap();
    f.h.execute(MoveLayer {
        layer: a,
        to_index: 2,
    })
    .unwrap();
    f.h.execute(MoveLayer {
        layer: c,
        to_index: 0,
    })
    .unwrap();
    assert_eq!(f.matte(c), Some(alpha(a)));
}

#[test]
fn deleting_the_source_clears_the_matte_and_undo_restores_it() {
    let mut f = Fixture::new(2);
    let [top, bottom] = f.ids()[..] else {
        unreachable!()
    };
    f.set(bottom, Some(alpha(top))).unwrap();
    f.h.execute(RemoveLayers { layers: vec![top] }).unwrap();
    assert_eq!(f.matte(bottom), None);
    f.doc().validate().unwrap();
    assert!(f.h.undo());
    assert_eq!(f.matte(bottom), Some(alpha(top)));
}

#[test]
fn duplicating_a_composition_points_the_copy_at_the_copied_source() {
    let mut f = Fixture::new(2);
    let [top, bottom] = f.ids()[..] else {
        unreachable!()
    };
    let luma = TrackMatteMode::Luma.with_source(top);
    f.set(bottom, Some(luma)).unwrap();
    let report =
        f.h.execute_reported(DuplicateComposition { comp: f.comp })
            .unwrap();
    let copy = report.created_comps[0];
    let [ctop, cbottom] = f.ids_in(copy)[..] else {
        unreachable!()
    };
    assert_ne!(ctop, top);
    assert_eq!(
        f.matte(cbottom),
        Some(TrackMatteMode::Luma.with_source(ctop))
    );
    // The original is untouched.
    assert_eq!(f.matte(bottom), Some(luma));
    f.doc().validate().unwrap();
}

#[test]
fn precomposing_keeps_mattes_inside_and_clears_those_that_cross() {
    // Both layers together: the matte moves with them.
    let mut f = Fixture::new(3);
    let [a, b, c] = f.ids()[..] else {
        unreachable!()
    };
    f.set(b, Some(alpha(a))).unwrap();
    f.set(c, Some(alpha(b))).unwrap();
    f.h.execute(PrecomposeLayers {
        comp: f.comp,
        layers: vec![a, b],
        mode: PrecomposeMode::MoveAttributes,
        name: "Inner".into(),
        time: Time::ZERO,
    })
    .unwrap();
    assert_eq!(f.matte(b), Some(alpha(a)));
    // `c` stayed outside and its source moved in: cleared.
    assert_eq!(f.matte(c), None);
    f.doc().validate().unwrap();
}

#[test]
fn unprecomposing_clears_mattes_on_the_removed_precomp_layer() {
    let mut f = Fixture::new(2);
    let [a, b] = f.ids()[..] else { unreachable!() };
    let report =
        f.h.execute_reported(PrecomposeLayers {
            comp: f.comp,
            layers: vec![a],
            mode: PrecomposeMode::MoveAttributes,
            name: "Inner".into(),
            time: Time::ZERO,
        })
        .unwrap();
    let precomp = report.created_layers[0];
    f.set(b, Some(alpha(precomp))).unwrap();
    f.h.execute(UnprecomposeLayer { layer: precomp }).unwrap();
    assert_eq!(f.matte(b), None);
    f.doc().validate().unwrap();
}

fn version(doc: &Document) -> String {
    let v: serde_json::Value = serde_json::from_str(&persist::to_json(doc).unwrap()).unwrap();
    v["format_version"].as_str().unwrap().to_owned()
}

#[test]
fn mattes_are_written_as_their_own_version_only_when_used() {
    let mut f = Fixture::new(2);
    let [top, bottom] = f.ids()[..] else {
        unreachable!()
    };
    assert_eq!(version(f.doc()), "0.5.0");
    f.set(bottom, Some(TrackMatteMode::LumaInverted.with_source(top)))
        .unwrap();
    assert_eq!(version(f.doc()), persist::MATTES_VERSION.to_string());
    assert_eq!(persist::MATTES_VERSION, semver::Version::new(0, 11, 0));
    // Newer than every version an older build can read (effects 0.7.0,
    // labels 0.8.0, markers 0.9.0, shapes 0.10.0), so those builds refuse
    // the file instead of dropping the matte.
    assert!(persist::MATTES_VERSION > semver::Version::new(0, 10, 0));

    let json = persist::to_json(f.doc()).unwrap();
    assert!(json.contains("\"matte\""));
    let back = persist::from_json(&json).unwrap();
    assert_eq!(&back, &**f.h.current());

    // Clearing goes back to the older version, with no `matte` field.
    f.set(bottom, None).unwrap();
    assert_eq!(version(f.doc()), "0.5.0");
    assert!(!persist::to_json(f.doc()).unwrap().contains("\"matte\""));

    // A file from a newer build is refused, not misread.
    let newer = json.replace(
        &format!("\"format_version\": \"{}\"", persist::MATTES_VERSION),
        &format!(
            "\"format_version\": \"0.{}.0\"",
            persist::FORMAT_VERSION.minor + 1
        ),
    );
    assert!(matches!(
        persist::from_json(&newer),
        Err(persist::LoadError::TooNew { .. })
    ));
}

#[test]
fn a_build_that_reads_up_to_0_10_refuses_a_matte_file() {
    // What an older build does: it compares the file's version with the
    // newest it reads. Emulate that check against this file's header.
    let mut f = Fixture::new(2);
    let [top, bottom] = f.ids()[..] else {
        unreachable!()
    };
    f.set(bottom, Some(alpha(top))).unwrap();
    let json = persist::to_json(f.doc()).unwrap();
    let v: serde_json::Value = serde_json::from_str(&json).unwrap();
    let found = semver::Version::parse(v["format_version"].as_str().unwrap()).unwrap();
    for older in [(0, 7, 0), (0, 8, 0), (0, 9, 0), (0, 10, 0)] {
        let supported = semver::Version::new(older.0, older.1, older.2);
        assert!(found > supported, "{supported} would misread the file");
    }
}

#[test]
fn damaged_matte_references_fail_validation_on_load() {
    let mut f = Fixture::new(2);
    let [top, bottom] = f.ids()[..] else {
        unreachable!()
    };
    f.set(bottom, Some(alpha(top))).unwrap();
    let json = persist::to_json(f.doc()).unwrap();
    // Point the matte at a layer that does not exist.
    let mut v: serde_json::Value = serde_json::from_str(&json).unwrap();
    let layers = v["project"]["comps"][0]["layers"].as_array_mut().unwrap();
    let with = layers
        .iter_mut()
        .find(|l| l.get("matte").is_some())
        .unwrap();
    with["matte"]["layer"] = serde_json::json!(9999);
    let bad = serde_json::to_string(&v).unwrap();
    assert!(matches!(
        persist::from_json(&bad),
        Err(persist::LoadError::Invalid(
            ValidationError::MissingMatte { .. }
        ))
    ));
    // A cycle.
    let mut doc = (**f.h.current()).clone();
    doc.layer_mut(top).unwrap().matte = Some(alpha(bottom));
    assert!(matches!(
        doc.validate(),
        Err(ValidationError::MatteCycle(_))
    ));
}

#[test]
fn evaluation_hides_the_source_and_carries_it_on_the_matted_layer() {
    let mut f = Fixture::new(3);
    let [a, b, c] = f.ids()[..] else {
        unreachable!()
    };
    f.set(c, Some(TrackMatteMode::Luma.with_source(a))).unwrap();
    // Hiding the source does not switch the matte off.
    f.h.execute(SetLayerVisible {
        layer: a,
        visible: false,
    })
    .unwrap();
    let ev = evaluate(f.doc(), f.comp, Time::ZERO).unwrap();
    let ids: Vec<LayerId> = ev.layers.iter().map(|l| l.id).collect();
    assert_eq!(ids, vec![c, b], "the matte source is not drawn by itself");
    let hit = ev.layers[0].matte.as_ref().unwrap();
    assert_eq!(hit.matte, TrackMatteMode::Luma.with_source(a));
    assert_eq!(hit.source.as_ref().unwrap().id, a);
    assert!(ev.layers[1].matte.is_none());

    // Outside the source's in and out points there is no coverage.
    let mut doc = (**f.h.current()).clone();
    doc.layer_mut(a).unwrap().out_point = Time::from_secs(1);
    let late = evaluate(&doc, f.comp, Time::from_secs(2)).unwrap();
    let hit = late.layers[0].matte.as_ref().unwrap();
    assert!(hit.source.is_none());
    // Still not drawn by itself even while it is active and visible.
    doc.layer_mut(a).unwrap().flags.visible = true;
    let early = evaluate(&doc, f.comp, Time::ZERO).unwrap();
    assert!(early.layers.iter().all(|l| l.id != a));
}

#[test]
fn chained_mattes_evaluate_recursively() {
    let mut f = Fixture::new(3);
    let [a, b, c] = f.ids()[..] else {
        unreachable!()
    };
    f.set(c, Some(alpha(b))).unwrap();
    f.set(b, Some(alpha(a))).unwrap();
    let ev = evaluate(f.doc(), f.comp, Time::ZERO).unwrap();
    assert_eq!(ev.layers.len(), 1);
    let src_b = ev.layers[0]
        .matte
        .as_ref()
        .unwrap()
        .source
        .as_ref()
        .unwrap();
    assert_eq!(src_b.id, b);
    let src_a = src_b.matte.as_ref().unwrap().source.as_ref().unwrap();
    assert_eq!(src_a.id, a);
}

#[test]
fn mattes_inside_a_precomp_follow_its_time_mapping() {
    // A child composition with a matted layer whose source starts at 2 s.
    let mut f = Fixture::new(0);
    let mut doc = (**f.h.current()).clone();
    let child = doc.add_comp(CompSettings {
        name: "Child".into(),
        width: 64,
        height: 36,
        ..CompSettings::default()
    });
    let mut h = History::new(doc);
    for _ in 0..2 {
        h.execute(AddSolidLayer {
            comp: child,
            name: None,
            color: LinearRgba::WHITE,
            index: 0,
        })
        .unwrap();
    }
    let [src, user] = h
        .current()
        .comp(child)
        .unwrap()
        .layers
        .iter()
        .map(|l| l.id)
        .collect::<Vec<_>>()[..]
    else {
        unreachable!()
    };
    h.execute(SetTrackMatte {
        layer: user,
        matte: Some(alpha(src)),
    })
    .unwrap();
    let mut doc = (**h.current()).clone();
    doc.layer_mut(src).unwrap().in_point = Time::from_secs(2);
    f.h = History::new(doc);
    f.h.execute(AddSourceLayer {
        comp: f.comp,
        source: SourceRef::Comp(child),
        index: 0,
        in_point: Time::ZERO,
    })
    .unwrap();
    let pre = f.ids()[0];
    // Twice as fast: parent time 1.5 s shows child time 3 s.
    let mut doc = (**f.h.current()).clone();
    if let LayerKind::Precomp { speed, .. } = &mut doc.layer_mut(pre).unwrap().kind {
        *speed = 2.0;
    }
    let shown = |t: Time| {
        let ev = evaluate(&doc, f.comp, t).unwrap();
        let voxy_core::EvaluatedContent::Precomp {
            nested: voxy_core::Nested::Shown(inner),
            ..
        } = &ev.layers[0].content
        else {
            panic!("precomp shown")
        };
        assert_eq!(inner.layers.len(), 1);
        inner.layers[0].matte.as_ref().unwrap().source.is_some()
    };
    assert!(
        !shown(Time::from_secs_f64(0.5)),
        "child time 1 s: before the source"
    );
    assert!(
        shown(Time::from_secs_f64(1.5)),
        "child time 3 s: source active"
    );
}
