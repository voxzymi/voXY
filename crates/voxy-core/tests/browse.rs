//! C5: the timeline layer filter and the jump-to-layer ranking.

use std::sync::Arc;

use voxy_core::browse::{LayerFilter, rank_layers};
use voxy_core::command::{
    AddAdjustmentLayer, AddEffect, AddSolidLayer, RenameLayer, SetLayerLabel,
};
use voxy_core::registry::{EffectRegistry, ids};
use voxy_core::{
    CompId, CompSettings, Document, EffectTypeId, History, LabelColor, LayerId, LinearRgba,
};

struct Fixture {
    h: History,
    comp: CompId,
    sky: LayerId,
    title: LayerId,
    plate: LayerId,
    adj: LayerId,
}

fn fixture() -> Fixture {
    let doc = Document::with_comp(
        "Browse",
        CompSettings {
            width: 64,
            height: 36,
            ..CompSettings::default()
        },
    );
    let comp = doc.main_comp.expect("main composition");
    let mut h = History::new(doc);
    let solid = |h: &mut History, name: &str| {
        h.execute(AddSolidLayer {
            comp,
            name: Some(name.to_owned()),
            color: LinearRgba::new(0.5, 0.5, 0.5, 1.0),
            index: 0,
        })
        .expect("add solid");
        h.current().comp(comp).expect("comp").layers[0].id
    };
    let plate = solid(&mut h, "Sky Plate");
    let title = solid(&mut h, "Title Card");
    let sky = solid(&mut h, "Sky Glow");
    h.execute(AddAdjustmentLayer {
        comp,
        name: Some("Grade".to_owned()),
        index: 0,
    })
    .expect("add adjustment");
    let adj = h.current().comp(comp).expect("comp").layers[0].id;

    let reg = EffectRegistry::with_builtins();
    let blur = reg
        .latest(&EffectTypeId::new(ids::GAUSSIAN_BLUR))
        .expect("blur")
        .clone();
    for layer in [sky, adj] {
        h.execute(AddEffect {
            layer,
            index: None,
            def: Arc::clone(&blur),
        })
        .expect("add effect");
    }
    h.execute(SetLayerLabel {
        layers: vec![sky, title],
        label: Some(LabelColor::Red),
    })
    .expect("label");
    h.execute(SetLayerLabel {
        layers: vec![plate],
        label: Some(LabelColor::Blue),
    })
    .expect("label");
    Fixture {
        h,
        comp,
        sky,
        title,
        plate,
        adj,
    }
}

fn shown(f: &Fixture, text: &str) -> Vec<LayerId> {
    let comp = f.h.current().comp(f.comp).expect("comp");
    LayerFilter::parse(text)
        .visible(comp)
        .into_iter()
        .map(|l| l.id)
        .collect()
}

#[test]
fn an_empty_filter_shows_everything_in_stack_order() {
    let f = fixture();
    assert_eq!(shown(&f, ""), vec![f.adj, f.sky, f.title, f.plate]);
    assert_eq!(shown(&f, "   "), shown(&f, ""));
    assert!(LayerFilter::parse("").is_empty());
}

#[test]
fn filters_by_name() {
    let f = fixture();
    assert_eq!(shown(&f, "sky"), vec![f.sky, f.plate]);
    assert_eq!(
        shown(&f, "SKY plate"),
        vec![f.plate],
        "every word must match"
    );
    assert_eq!(shown(&f, "name:card"), vec![f.title]);
    assert_eq!(shown(&f, "nothing like this"), Vec::<LayerId>::new());
}

#[test]
fn filters_by_type() {
    let f = fixture();
    assert_eq!(shown(&f, "type:adjustment"), vec![f.adj]);
    assert_eq!(shown(&f, "type:solid"), vec![f.sky, f.title, f.plate]);
    // A plain word matches the type too.
    assert_eq!(shown(&f, "adjust"), vec![f.adj]);
    // A type word is not found in names for a typed term.
    assert_eq!(shown(&f, "type:grade"), Vec::<LayerId>::new());
}

#[test]
fn filters_by_effect() {
    let f = fixture();
    assert_eq!(shown(&f, "fx:gaussian"), vec![f.adj, f.sky]);
    assert_eq!(shown(&f, "effect:blur"), vec![f.adj, f.sky]);
    assert_eq!(shown(&f, "blur"), vec![f.adj, f.sky]);
    assert_eq!(shown(&f, "fx:invert"), Vec::<LayerId>::new());
}

#[test]
fn filters_by_label_color() {
    let f = fixture();
    assert_eq!(shown(&f, "label:red"), vec![f.sky, f.title]);
    assert_eq!(shown(&f, "color:blue"), vec![f.plate]);
    assert_eq!(shown(&f, "red"), vec![f.sky, f.title]);
    assert_eq!(shown(&f, "label:green"), Vec::<LayerId>::new());
}

#[test]
fn terms_combine_with_and() {
    let f = fixture();
    assert_eq!(shown(&f, "label:red fx:blur"), vec![f.sky]);
    assert_eq!(shown(&f, "type:solid label:red sky"), vec![f.sky]);
    assert_eq!(shown(&f, "label:blue fx:blur"), Vec::<LayerId>::new());
}

#[test]
fn filtering_is_a_view_setting_not_an_edit() {
    let f = fixture();
    let before = f.h.current().clone();
    let label = f.h.undo_label().map(str::to_owned);
    let _ = shown(&f, "sky");
    assert_eq!(f.h.current(), &before);
    assert_eq!(f.h.undo_label().map(str::to_owned), label);
}

#[test]
fn renaming_and_clearing_labels_changes_the_result() {
    let mut f = fixture();
    f.h.execute(RenameLayer {
        layer: f.title,
        name: "Lower Third".to_owned(),
    })
    .expect("rename");
    f.h.execute(SetLayerLabel {
        layers: vec![f.title],
        label: None,
    })
    .expect("clear");
    assert_eq!(shown(&f, "label:red"), vec![f.sky]);
    assert_eq!(shown(&f, "third"), vec![f.title]);
}

#[test]
fn quick_switcher_ranks_prefix_before_word_before_subsequence() {
    let f = fixture();
    let comp = f.h.current().comp(f.comp).expect("comp");
    // Both "Sky" layers start with it; stack order breaks the tie.
    assert_eq!(rank_layers(comp, "sky"), vec![f.sky, f.plate]);
    // "plate" is a word start in one layer only.
    assert_eq!(rank_layers(comp, "plate"), vec![f.plate]);
    // "tc" is a subsequence of "Title Card" only.
    assert_eq!(rank_layers(comp, "tc"), vec![f.title]);
    // An empty query lists everything in stack order.
    assert_eq!(rank_layers(comp, ""), vec![f.adj, f.sky, f.title, f.plate]);
    assert_eq!(rank_layers(comp, "zzz"), Vec::<LayerId>::new());
}
