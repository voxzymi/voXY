//! C5: layer label colors (format 0.8.0): one undo step, and the version is
//! written only when a label exists.

use semver::Version;
use voxy_core::command::{AddSolidLayer, SetLayerLabel};
use voxy_core::{CompSettings, Document, History, LabelColor, LayerId, LinearRgba, persist};

fn fixture() -> (History, Vec<LayerId>) {
    let doc = Document::with_comp(
        "Labels",
        CompSettings {
            width: 64,
            height: 36,
            ..CompSettings::default()
        },
    );
    let comp = doc.main_comp.expect("main composition");
    let mut h = History::new(doc);
    for c in [0.2, 0.5, 0.8] {
        h.execute(AddSolidLayer {
            comp,
            name: None,
            color: LinearRgba::new(c, c, c, 1.0),
            index: 0,
        })
        .expect("add solid");
    }
    let ids = h
        .current()
        .comp(comp)
        .expect("comp")
        .layers
        .iter()
        .map(|l| l.id)
        .collect();
    (h, ids)
}

fn label(h: &History, id: LayerId) -> Option<LabelColor> {
    h.current().find_layer(id).expect("layer").1.label
}

#[test]
fn setting_a_label_is_one_undo_step_for_all_layers() {
    let (mut h, ids) = fixture();
    let before = h.current().clone();
    h.execute(SetLayerLabel {
        layers: vec![ids[0], ids[2]],
        label: Some(LabelColor::Red),
    })
    .expect("set label");
    assert_eq!(label(&h, ids[0]), Some(LabelColor::Red));
    assert_eq!(label(&h, ids[1]), None);
    assert_eq!(label(&h, ids[2]), Some(LabelColor::Red));

    assert!(h.undo());
    assert_eq!(h.current(), &before, "one undo restores everything");
    assert!(h.redo());
    assert_eq!(label(&h, ids[2]), Some(LabelColor::Red));

    h.execute(SetLayerLabel {
        layers: vec![ids[0]],
        label: None,
    })
    .expect("clear label");
    assert_eq!(label(&h, ids[0]), None);
    assert_eq!(label(&h, ids[2]), Some(LabelColor::Red));
}

#[test]
fn an_unknown_layer_changes_nothing() {
    let (mut h, ids) = fixture();
    let before = h.current().clone();
    let err = h.execute(SetLayerLabel {
        layers: vec![ids[0], LayerId(999_999)],
        label: Some(LabelColor::Blue),
    });
    assert!(err.is_err());
    assert_eq!(h.current(), &before);
}

#[test]
fn the_version_is_bumped_only_when_a_label_exists() {
    let (mut h, ids) = fixture();
    assert_eq!(
        persist::required_version(h.current()),
        Version::new(0, 5, 0)
    );
    let json = persist::to_json(h.current()).expect("save");
    assert!(json.contains("\"format_version\": \"0.5.0\""));
    assert!(
        !json.contains("\"label\""),
        "label-free projects stay label-free"
    );

    h.execute(SetLayerLabel {
        layers: vec![ids[1]],
        label: Some(LabelColor::Teal),
    })
    .expect("set label");
    assert_eq!(
        persist::required_version(h.current()),
        Version::new(0, 8, 0)
    );
    let json = persist::to_json(h.current()).expect("save");
    assert!(json.contains("\"format_version\": \"0.8.0\""));
    assert!(json.contains("\"label\": \"teal\""));
    assert_eq!(&persist::from_json(&json).expect("load"), &**h.current());

    // Clearing the last label returns the project to its old version.
    h.execute(SetLayerLabel {
        layers: vec![ids[1]],
        label: None,
    })
    .expect("clear label");
    assert_eq!(
        persist::required_version(h.current()),
        Version::new(0, 5, 0)
    );
}

#[test]
fn older_files_without_labels_load_and_are_written_with_the_old_version() {
    let (h, _) = fixture();
    let json = persist::to_json(h.current()).expect("save");
    // The same content as written by an older build: the version differs
    // and there is no label field.
    for old in ["0.5.0", "0.6.0", "0.7.0"] {
        let aged = json.replace("\"0.5.0\"", &format!("\"{old}\""));
        let doc = persist::from_json(&aged).expect("older file loads");
        assert_eq!(&doc, &**h.current(), "{old}");
        assert!(
            doc.comps
                .values()
                .all(|c| c.layers.iter().all(|l| l.label.is_none()))
        );
        assert_eq!(persist::required_version(&doc), Version::new(0, 5, 0));
    }
}

#[test]
fn a_label_in_an_older_version_file_is_still_read() {
    // Lenient reading: the label field is valid content for any build that
    // knows it, whatever the file claims.
    let (mut h, ids) = fixture();
    h.execute(SetLayerLabel {
        layers: vec![ids[0]],
        label: Some(LabelColor::Pink),
    })
    .expect("set label");
    let json = persist::to_json(h.current())
        .expect("save")
        .replace("\"0.8.0\"", "\"0.7.0\"");
    let doc = persist::from_json(&json).expect("load");
    assert_eq!(
        doc.find_layer(ids[0]).expect("layer").1.label,
        Some(LabelColor::Pink)
    );
}

#[test]
fn newer_than_supported_is_still_refused() {
    let (h, _) = fixture();
    let json = persist::to_json(h.current()).expect("save").replace(
        "\"0.5.0\"",
        &format!("\"0.{}.0\"", persist::FORMAT_VERSION.minor + 1),
    );
    assert!(persist::from_json(&json).is_err());
}

#[test]
fn an_unknown_label_name_makes_the_file_invalid() {
    let (mut h, ids) = fixture();
    h.execute(SetLayerLabel {
        layers: vec![ids[0]],
        label: Some(LabelColor::Red),
    })
    .expect("set label");
    let json = persist::to_json(h.current())
        .expect("save")
        .replace("\"red\"", "\"chartreuse\"");
    assert!(persist::from_json(&json).is_err());
}
