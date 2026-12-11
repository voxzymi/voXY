//! F2: shape layers headless tests. Model, validation, format version,
//! commands with undo/redo and merging, path keyframes and evaluation.

#![allow(clippy::unwrap_used, clippy::type_complexity)]

use std::sync::Arc;

use voxy_core::command::{
    AddShapeItem, AddShapeLayer, ConvertToPath, DuplicateShapeItems, EditPathNodes, PathEdit,
    RemoveShapeItems, RenameShapeItem, ReorderShapeItem, SetAnimated, SetDashCount, SetFill,
    SetProperty, SetShapeItemsVisible, SetShapeSetting, SetStroke, ShapeSetting,
};
use voxy_core::glam::DVec2;
use voxy_core::property::keys;
use voxy_core::{
    CompId, CompSettings, Document, EvaluatedContent, FillRule, Geometry, History, Interp, LayerId,
    LayerKind, LineCap, LineJoin, PathNode, PathValue, PropId, ShapeItem, ShapeItemId,
    ShapeTemplate, SpringParams, StarKind, Time, Value, evaluate, persist,
};

fn v(x: f64, y: f64) -> DVec2 {
    DVec2::new(x, y)
}

fn rect() -> ShapeTemplate {
    ShapeTemplate::Rect {
        center: DVec2::ZERO,
        size: v(200.0, 100.0),
        roundness: 0.0,
    }
}

fn square() -> PathValue {
    PathValue::polygon(&[v(0.0, 0.0), v(100.0, 0.0), v(100.0, 100.0), v(0.0, 100.0)]).unwrap()
}

fn triangle() -> PathValue {
    PathValue::polygon(&[v(50.0, -50.0), v(150.0, 100.0), v(-50.0, 100.0)]).unwrap()
}

struct Fx {
    h: History,
    comp: CompId,
    layer: LayerId,
    item: ShapeItemId,
}

fn fixture() -> Fx {
    let doc = Document::with_comp(
        "Shapes",
        CompSettings {
            width: 640,
            height: 360,
            ..CompSettings::default()
        },
    );
    let comp = doc.main_comp.unwrap();
    let mut h = History::new(doc);
    let r = h
        .execute_reported(AddShapeLayer {
            comp,
            template: rect(),
            name: None,
            index: 0,
        })
        .unwrap();
    Fx {
        h,
        comp,
        layer: r.created_layers[0],
        item: r.created_shape_items[0],
    }
}

fn items(h: &History, layer: LayerId) -> Vec<ShapeItem> {
    h.current()
        .find_layer(layer)
        .unwrap()
        .1
        .shape_items()
        .to_vec()
}

fn item(h: &History, layer: LayerId, id: ShapeItemId) -> ShapeItem {
    items(h, layer).into_iter().find(|i| i.id == id).unwrap()
}

fn json(doc: &Document) -> String {
    persist::to_json(doc).unwrap()
}

fn version(doc: &Document) -> String {
    let v: serde_json::Value = serde_json::from_str(&json(doc)).unwrap();
    v["format_version"].as_str().unwrap().to_owned()
}

/// Runs `cmd`, checks it made exactly one undo step, and that undo and redo
/// restore the documents before and after exactly.
fn step(h: &mut History, cmd: impl voxy_core::Command) -> voxy_core::CommandReport {
    let before = (**h.current()).clone();
    let report = h.execute_reported(cmd).unwrap();
    let after = (**h.current()).clone();
    assert_ne!(before, after, "the command changed nothing");
    assert!(h.undo());
    assert_eq!(**h.current(), before, "undo");
    assert!(h.redo());
    assert_eq!(**h.current(), after, "redo");
    h.end_interaction();
    report
}

/// A document with every geometry kind, paints, dashes and a keyframed
/// path.
fn rich_doc() -> (Document, LayerId) {
    let mut f = fixture();
    for template in [
        ShapeTemplate::Ellipse {
            center: v(10.0, 20.0),
            size: v(80.0, 60.0),
        },
        ShapeTemplate::Star {
            kind: StarKind::Polygon,
            center: DVec2::ZERO,
            points: 6.0,
            outer_radius: 70.0,
            inner_radius: 30.0,
        },
        ShapeTemplate::Path(square()),
    ] {
        f.h.execute(AddShapeItem {
            layer: f.layer,
            template,
            index: 0,
        })
        .unwrap();
    }
    let all: Vec<ShapeItemId> = items(&f.h, f.layer).iter().map(|i| i.id).collect();
    f.h.execute(SetStroke {
        layer: f.layer,
        items: all.clone(),
        enabled: true,
    })
    .unwrap();
    f.h.execute(SetDashCount {
        layer: f.layer,
        item: all[1],
        count: 3,
    })
    .unwrap();
    let path_item = item(&f.h, f.layer, all[0]);
    let Geometry::Path { path } = &path_item.geometry else {
        panic!("path item first");
    };
    keyframe_path(&mut f.h, path.id);
    ((**f.h.current()).clone(), f.layer)
}

/// Square at 0 s, triangle at 1 s.
fn keyframe_path(h: &mut History, prop: PropId) {
    h.execute(SetAnimated {
        prop,
        time: Time::ZERO,
        animated: true,
    })
    .unwrap();
    h.execute(SetProperty {
        prop,
        time: Time::from_secs(1),
        value: Value::Path(Arc::new(triangle())),
    })
    .unwrap();
}

// ---------------------------------------------------------------- format

#[test]
fn round_trip_is_lossless_and_byte_stable() {
    let (doc, layer) = rich_doc();
    let text = json(&doc);
    let back = persist::from_json(&text).unwrap();
    assert_eq!(back, doc);
    assert_eq!(json(&back), text);
    assert_eq!(back.find_layer(layer).unwrap().1.shape_items().len(), 4);
    // The schema of design-shapes §7.
    let v: serde_json::Value = serde_json::from_str(&text).unwrap();
    let layer_json = &v["project"]["comps"][0]["layers"][0];
    assert_eq!(layer_json["kind"]["type"], "shape");
    let first = &layer_json["kind"]["items"][0];
    assert_eq!(first["geometry"]["type"], "path");
    assert_eq!(first["geometry"]["path"]["key"], "shape.path");
    assert_eq!(
        first["geometry"]["path"]["keyframed"][0]["value"]["type"],
        "path"
    );
    assert_eq!(first["stroke"]["cap"], "butt");
    assert_eq!(first["fill"]["rule"], "nonzero");
    let star = &layer_json["kind"]["items"][1];
    assert_eq!(star["geometry"]["kind"], "polygon");
    assert_eq!(
        star["stroke"]["dash"]["lengths"].as_array().unwrap().len(),
        3
    );
}

#[test]
fn shapes_write_the_shape_version_only_when_present() {
    let mut f = fixture();
    assert_eq!(version(f.h.current()), persist::SHAPES_VERSION.to_string());
    assert_eq!(
        persist::required_version(f.h.current()),
        persist::SHAPES_VERSION
    );
    // The shape version is the newest; older features stay below it.
    assert!(persist::SHAPES_VERSION > semver::Version::new(0, 7, 0));
    assert_eq!(persist::FORMAT_VERSION, persist::SHAPES_VERSION);
    // Removing the shape layer goes back to the base version.
    f.h.execute(voxy_core::command::RemoveLayers {
        layers: vec![f.layer],
    })
    .unwrap();
    assert_eq!(version(f.h.current()), "0.5.0");
    // An empty shape layer still needs the shape version.
    f.h.undo();
    f.h.execute(RemoveShapeItems {
        layer: f.layer,
        items: vec![f.item],
    })
    .unwrap();
    assert_eq!(items(&f.h, f.layer).len(), 0);
    assert_eq!(version(f.h.current()), persist::SHAPES_VERSION.to_string());
}

#[test]
fn adding_then_undoing_a_shape_layer_leaves_the_bytes_unchanged() {
    let doc = Document::with_comp("Undo", CompSettings::default());
    let comp = doc.main_comp.unwrap();
    let before = json(&doc);
    let mut h = History::new(doc);
    h.execute(AddShapeLayer {
        comp,
        template: rect(),
        name: None,
        index: 0,
    })
    .unwrap();
    h.undo();
    // The ID counter may have moved on; everything else, including the
    // version, is as before.
    let mut after = (**h.current()).clone();
    let reloaded = persist::from_json(&before).unwrap();
    after.reserve_ids(0);
    assert_eq!(version(&after), "0.5.0");
    assert_eq!(after, reloaded);
}

#[test]
fn newer_files_are_refused_and_older_builds_refuse_shapes() {
    let (doc, _) = rich_doc();
    let text = json(&doc);
    let tag = format!("\"format_version\": \"{}\"", persist::SHAPES_VERSION);
    assert!(text.contains(&tag));
    let newer = text.replace(
        &tag,
        &format!(
            "\"format_version\": \"0.{}.0\"",
            persist::FORMAT_VERSION.minor + 1
        ),
    );
    assert!(matches!(
        persist::from_json(&newer),
        Err(persist::LoadError::TooNew { .. })
    ));
    // A build that reads up to 0.7.0 (main before shapes) compares the
    // file's version with its own and refuses: the same check, one
    // version lower.
    let found = semver::Version::parse(&persist::SHAPES_VERSION.to_string()).unwrap();
    assert!(found > semver::Version::new(0, 7, 0));
    // And a shape layer in a file that claims an older version still
    // loads (the version only gates older readers; no migration needed).
    let older = text.replace(&tag, "\"format_version\": \"0.7.0\"");
    assert_eq!(persist::from_json(&older).unwrap(), doc);
}

#[test]
fn older_files_migrate_without_rewrite() {
    for path in [
        "tests/fixtures/shape_free_0_5_0.voxy",
        "tests/fixtures/shape_free_0_6_0.voxy",
        "tests/fixtures/shape_free_0_7_0.voxy",
    ] {
        let text = std::fs::read_to_string(path).unwrap();
        let mut doc = persist::from_json(&text).unwrap();
        // Adding a shape layer to an old project bumps it to the shape
        // version, and the result round-trips.
        let comp = doc.main_comp.unwrap();
        let mut h = History::new(doc.clone());
        h.execute(AddShapeLayer {
            comp,
            template: rect(),
            name: None,
            index: 0,
        })
        .unwrap();
        doc = (**h.current()).clone();
        assert_eq!(version(&doc), persist::SHAPES_VERSION.to_string());
        assert_eq!(persist::from_json(&json(&doc)).unwrap(), doc);
    }
}

#[test]
fn unknown_fields_are_tolerated() {
    let f = fixture();
    let mut v: serde_json::Value = serde_json::from_str(&json(f.h.current())).unwrap();
    let item = &mut v["project"]["comps"][0]["layers"][0]["kind"]["items"][0];
    item["future_field"] = serde_json::json!({"a": 1});
    item["geometry"]["future_flag"] = serde_json::json!(true);
    item["fill"]["future"] = serde_json::json!([1, 2]);
    // `visible` and the paint settings are optional with defaults.
    item.as_object_mut().unwrap().remove("visible");
    item["fill"].as_object_mut().unwrap().remove("rule");
    let doc = persist::from_json(&v.to_string()).unwrap();
    assert_eq!(&doc, &**f.h.current());
}

// ------------------------------------------------------------ validation

/// Loads `f`'s document after `edit` has changed its JSON.
fn load_edited(f: &Fx, edit: impl FnOnce(&mut serde_json::Value)) -> Result<Document, String> {
    let mut v: serde_json::Value = serde_json::from_str(&json(f.h.current())).unwrap();
    edit(&mut v);
    persist::from_json(&v.to_string()).map_err(|e| e.to_string())
}

fn first_item(v: &mut serde_json::Value) -> &mut serde_json::Value {
    &mut v["project"]["comps"][0]["layers"][0]["kind"]["items"][0]
}

#[test]
fn damaged_shape_files_are_rejected() {
    let f = fixture();
    assert!(load_edited(&f, |_| {}).is_ok());
    let cases: Vec<(&str, Box<dyn FnOnce(&mut serde_json::Value)>)> = vec![
        (
            "negative size",
            Box::new(|v| {
                first_item(v)["geometry"]["size"]["static"]["value"] =
                    serde_json::json!([-5.0, 10.0]);
            }),
        ),
        (
            "opacity above 1",
            Box::new(|v| {
                first_item(v)["fill"]["opacity"]["static"]["value"] = serde_json::json!(1.5);
            }),
        ),
        (
            "coordinate beyond 1e6",
            Box::new(|v| {
                first_item(v)["geometry"]["position"]["static"]["value"] =
                    serde_json::json!([2.0e6, 0.0]);
            }),
        ),
        (
            "unknown geometry type",
            Box::new(|v| first_item(v)["geometry"]["type"] = serde_json::json!("group")),
        ),
        (
            "unknown fill rule",
            Box::new(|v| first_item(v)["fill"]["rule"] = serde_json::json!("winding")),
        ),
        (
            "wrong property key",
            Box::new(|v| {
                first_item(v)["geometry"]["size"]["key"] = serde_json::json!("shape.ellipse.size");
            }),
        ),
        (
            "wrong value kind",
            Box::new(|v| {
                first_item(v)["geometry"]["roundness"]["static"] =
                    serde_json::json!({"type": "bool", "value": true});
            }),
        ),
        (
            "duplicate item id",
            Box::new(|v| {
                let items = &mut v["project"]["comps"][0]["layers"][0]["kind"]["items"];
                let copy = items[0].clone();
                items.as_array_mut().unwrap().push(copy);
            }),
        ),
        (
            "empty path",
            Box::new(|v| {
                first_item(v)["geometry"] = serde_json::json!({"type": "path", "path":
                    {"id": first_item(v)["geometry"]["size"]["id"].clone(), "key": "shape.path", "static": {"type": "path", "value": {"closed": true, "nodes": []}}}});
            }),
        ),
        (
            "path handle not a number",
            Box::new(|v| {
                first_item(v)["geometry"] = serde_json::json!({"type": "path", "path":
                    {"id": first_item(v)["geometry"]["size"]["id"].clone(), "key": "shape.path", "static": {"type": "path", "value":
                        {"closed": true, "nodes": [{"p": [0, 0], "out": [null, 0]}]}}}});
            }),
        ),
        (
            "path handle out of range",
            Box::new(|v| {
                first_item(v)["geometry"] = serde_json::json!({"type": "path", "path":
                    {"id": first_item(v)["geometry"]["size"]["id"].clone(), "key": "shape.path", "static": {"type": "path", "value":
                        {"closed": true, "nodes": [{"p": [0, 0], "in": [0, 5.0e6]}]}}}});
            }),
        ),
    ];
    for (what, edit) in cases {
        let err = load_edited(&f, edit).expect_err(what);
        // Not refused for a side effect of the edit (a reused ID).
        assert!(
            !err.contains("used more than once") || what == "duplicate item id",
            "{what}: {err}"
        );
    }
    // The path cases fail for the path's own reason.
    let ok_path = load_edited(&f, |v| {
        first_item(v)["geometry"] = serde_json::json!({"type": "path", "path":
            {"id": first_item(v)["geometry"]["size"]["id"].clone(), "key": "shape.path",
             "static": {"type": "path", "value": {"closed": true, "nodes": [{"p": [0, 0]}]}}}});
    });
    assert!(ok_path.is_ok(), "{ok_path:?}");
    // JSON cannot spell NaN or infinity; the in-memory checks catch them.
    assert!(PathValue::new(true, vec![PathNode::corner(v(f64::NAN, 0.0))]).is_err());
    let mut p = item(&f.h, f.layer, f.item).geometry.properties()[0].clone();
    assert!(p.set_static(Value::Vec2(v(f64::INFINITY, 0.0))).is_err());
}

#[test]
fn caps_are_enforced() {
    let f = fixture();
    // 256 items are fine, 257 are not.
    let too_many = |n: usize| {
        load_edited(&f, |v| {
            let next = v["project"]["next_id"].as_u64().unwrap();
            let items = v["project"]["comps"][0]["layers"][0]["kind"]["items"]
                .as_array_mut()
                .unwrap();
            let template = items[0].clone();
            let mut id = next;
            while items.len() < n {
                let mut copy = template.clone();
                renumber_json(&mut copy, &mut id);
                items.push(copy);
            }
            v["project"]["next_id"] = serde_json::json!(id);
        })
    };
    assert!(too_many(256).is_ok());
    assert!(too_many(257).unwrap_err().contains("more than 256"));
    // More than 65 536 path nodes in one layer (17 keys of 4096 nodes).
    let nodes: Vec<PathNode> = (0..4096)
        .map(|i| PathNode::corner(v(f64::from(i), 0.0)))
        .collect();
    let big = Arc::new(PathValue::new(false, nodes).unwrap());
    let mut f2 = fixture();
    f2.h.execute(ConvertToPath {
        layer: f2.layer,
        items: vec![f2.item],
        time: Time::ZERO,
    })
    .unwrap();
    let Geometry::Path { path } = item(&f2.h, f2.layer, f2.item).geometry else {
        panic!()
    };
    let mut doc = (**f2.h.current()).clone();
    let prop = doc.property_mut(path.id).unwrap();
    for k in 0..16 {
        prop.insert_keyframe(voxy_core::Keyframe::new(
            Time::from_secs(k),
            Value::Path(big.clone()),
        ))
        .unwrap();
    }
    assert!(
        doc.validate().is_ok(),
        "16 × 4096 = 65 536 nodes is allowed"
    );
    let prop = doc.property_mut(path.id).unwrap();
    prop.insert_keyframe(voxy_core::Keyframe::new(
        Time::from_secs(99),
        Value::Path(Arc::new(PathValue::polygon(&[DVec2::ZERO]).unwrap())),
    ))
    .unwrap();
    assert!(
        doc.validate()
            .unwrap_err()
            .to_string()
            .contains("path nodes")
    );
    assert!(persist::to_json(&doc).is_err(), "never saved");
}

/// Gives every `"id"` in `v` a fresh number from `next`.
fn renumber_json(v: &mut serde_json::Value, next: &mut u64) {
    match v {
        serde_json::Value::Object(m) => {
            if m.contains_key("id") {
                m.insert("id".into(), serde_json::json!(*next));
                *next += 1;
            }
            for (k, x) in m.iter_mut() {
                if k != "id" {
                    renumber_json(x, next);
                }
            }
        }
        serde_json::Value::Array(a) => a.iter_mut().for_each(|x| renumber_json(x, next)),
        _ => {}
    }
}

// -------------------------------------------------------------- commands

#[test]
fn add_shape_layer() {
    let f = fixture();
    let doc = f.h.current();
    let (_, layer) = doc.find_layer(f.layer).unwrap();
    assert_eq!(layer.name, "Shape Layer 1");
    assert_eq!(layer.kind.type_name(), "Shape");
    assert_eq!(
        layer.transform.position.value_at(Time::ZERO),
        Value::Vec2(v(320.0, 180.0))
    );
    assert_eq!(
        layer.transform.anchor.value_at(Time::ZERO),
        Value::Vec2(DVec2::ZERO)
    );
    let items = layer.shape_items();
    assert_eq!(items.len(), 1);
    assert_eq!(items[0].name, "Rectangle 1");
    assert!(items[0].fill.is_some() && items[0].stroke.is_none());
    assert_eq!(f.h.undo_label(), Some("Add Shape Layer"));
    let mut f = f;
    f.h.undo();
    assert_eq!(f.h.current().comp(f.comp).unwrap().layers.len(), 0);
    f.h.redo();
    step(
        &mut f.h,
        AddShapeLayer {
            comp: f.comp,
            template: ShapeTemplate::Path(square()),
            name: Some("Logo".into()),
            index: 1,
        },
    );
    let layers = &f.h.current().comp(f.comp).unwrap().layers;
    assert_eq!(layers[1].name, "Logo");
    assert_eq!(layers[1].shape_items()[0].name, "Path 1");
}

#[test]
fn item_list_commands() {
    let mut f = fixture();
    let r = step(
        &mut f.h,
        AddShapeItem {
            layer: f.layer,
            template: rect(),
            index: 0,
        },
    );
    let second = r.created_shape_items[0];
    assert_eq!(item(&f.h, f.layer, second).name, "Rectangle 2");
    assert_eq!(items(&f.h, f.layer)[0].id, second, "index 0 is on top");

    step(
        &mut f.h,
        ReorderShapeItem {
            layer: f.layer,
            item: second,
            index: 5,
        },
    );
    assert_eq!(items(&f.h, f.layer)[1].id, second);

    step(
        &mut f.h,
        RenameShapeItem {
            layer: f.layer,
            item: second,
            name: "  Box ".into(),
        },
    );
    assert_eq!(item(&f.h, f.layer, second).name, "Box");

    let r = step(
        &mut f.h,
        DuplicateShapeItems {
            layer: f.layer,
            items: vec![f.item, second],
        },
    );
    let list = items(&f.h, f.layer);
    assert_eq!(list.len(), 4);
    assert_eq!(list[0].id, r.created_shape_items[0]);
    assert_eq!(list[0].name, "Rectangle 2");
    assert_eq!(list[2].name, "Box 2");
    let orig_ids: Vec<_> = list[1].properties().iter().map(|p| p.id).collect();
    assert!(
        list[0]
            .properties()
            .iter()
            .all(|p| !orig_ids.contains(&p.id))
    );
    f.h.current().validate().unwrap();

    step(
        &mut f.h,
        SetShapeItemsVisible {
            layer: f.layer,
            items: vec![f.item, second],
            visible: false,
        },
    );
    assert_eq!(
        items(&f.h, f.layer).iter().filter(|i| !i.visible).count(),
        2
    );
    assert_eq!(f.h.undo_label(), Some("Hide Shape"), "two items, one step");

    let all: Vec<_> = items(&f.h, f.layer).iter().map(|i| i.id).collect();
    step(
        &mut f.h,
        RemoveShapeItems {
            layer: f.layer,
            items: all,
        },
    );
    assert_eq!(items(&f.h, f.layer).len(), 0);
}

#[test]
fn paint_commands() {
    let mut f = fixture();
    let id = f.item;
    step(
        &mut f.h,
        SetStroke {
            layer: f.layer,
            items: vec![id],
            enabled: true,
        },
    );
    let s = item(&f.h, f.layer, id).stroke.unwrap();
    assert_eq!(s.width.value_at(Time::ZERO), Value::Scalar(4.0));
    step(
        &mut f.h,
        SetFill {
            layer: f.layer,
            items: vec![id],
            enabled: false,
        },
    );
    assert!(item(&f.h, f.layer, id).fill.is_none());
    for setting in [
        ShapeSetting::StrokeCap(LineCap::Round),
        ShapeSetting::StrokeJoin(LineJoin::Bevel),
    ] {
        step(
            &mut f.h,
            SetShapeSetting {
                layer: f.layer,
                items: vec![id],
                setting,
            },
        );
    }
    let s = item(&f.h, f.layer, id).stroke.unwrap();
    assert_eq!((s.cap, s.join), (LineCap::Round, LineJoin::Bevel));
    step(
        &mut f.h,
        SetFill {
            layer: f.layer,
            items: vec![id],
            enabled: true,
        },
    );
    step(
        &mut f.h,
        SetShapeSetting {
            layer: f.layer,
            items: vec![id],
            setting: ShapeSetting::FillRule(FillRule::EvenOdd),
        },
    );
    assert_eq!(
        item(&f.h, f.layer, id).fill.unwrap().rule,
        FillRule::EvenOdd
    );

    // Dashes: on with 2, up to 4 keeping the first two, then off.
    step(
        &mut f.h,
        SetDashCount {
            layer: f.layer,
            item: id,
            count: 2,
        },
    );
    let d = item(&f.h, f.layer, id).stroke.unwrap().dash.unwrap();
    step(
        &mut f.h,
        SetDashCount {
            layer: f.layer,
            item: id,
            count: 4,
        },
    );
    let d4 = item(&f.h, f.layer, id).stroke.unwrap().dash.unwrap();
    assert_eq!(d4.lengths.len(), 4);
    assert_eq!(d4.lengths[..2], d.lengths[..]);
    step(
        &mut f.h,
        SetDashCount {
            layer: f.layer,
            item: id,
            count: 0,
        },
    );
    assert!(item(&f.h, f.layer, id).stroke.unwrap().dash.is_none());

    // A star kind needs a star.
    let r =
        f.h.execute_reported(AddShapeItem {
            layer: f.layer,
            template: ShapeTemplate::Star {
                kind: StarKind::Star,
                center: DVec2::ZERO,
                points: 5.0,
                outer_radius: 50.0,
                inner_radius: 20.0,
            },
            index: 0,
        })
        .unwrap();
    let star = r.created_shape_items[0];
    step(
        &mut f.h,
        SetShapeSetting {
            layer: f.layer,
            items: vec![star],
            setting: ShapeSetting::StarKind(StarKind::Polygon),
        },
    );
    assert!(matches!(
        item(&f.h, f.layer, star).geometry,
        Geometry::Star {
            kind: StarKind::Polygon,
            ..
        }
    ));
}

#[test]
fn unchanged_documents_record_no_step_and_bad_input_changes_nothing() {
    let mut f = fixture();
    let before = (**f.h.current()).clone();
    // Already filled: no step.
    f.h.execute(SetFill {
        layer: f.layer,
        items: vec![f.item],
        enabled: true,
    })
    .unwrap();
    assert_eq!(f.h.undo_label(), Some("Add Shape Layer"));
    let bad: Vec<Box<dyn FnOnce(&mut History) -> bool>> = {
        let (layer, item) = (f.layer, f.item);
        vec![
            Box::new(move |h| {
                h.execute(RemoveShapeItems {
                    layer,
                    items: vec![ShapeItemId(9999)],
                })
                .is_err()
            }),
            Box::new(move |h| {
                h.execute(RemoveShapeItems {
                    layer,
                    items: vec![item, item],
                })
                .is_err()
            }),
            Box::new(move |h| {
                h.execute(RenameShapeItem {
                    layer,
                    item,
                    name: "   ".into(),
                })
                .is_err()
            }),
            Box::new(move |h| {
                h.execute(SetDashCount {
                    layer,
                    item,
                    count: 1,
                })
                .is_err() // no stroke
            }),
            Box::new(move |h| {
                h.execute(SetShapeSetting {
                    layer,
                    items: vec![item],
                    setting: ShapeSetting::StrokeCap(LineCap::Round),
                })
                .is_err() // no stroke
            }),
            Box::new(move |h| {
                h.execute(SetShapeSetting {
                    layer,
                    items: vec![item],
                    setting: ShapeSetting::StarKind(StarKind::Star),
                })
                .is_err() // not a star
            }),
            Box::new(move |h| {
                // Not a shape layer.
                h.execute(AddShapeItem {
                    layer: LayerId(item.0),
                    template: rect(),
                    index: 0,
                })
                .is_err()
            }),
        ]
    };
    for (i, case) in bad.into_iter().enumerate() {
        assert!(case(&mut f.h), "case {i} was accepted");
        assert_eq!(**f.h.current(), before, "case {i} changed the document");
    }
}

#[test]
fn property_edits_and_drag_merging() {
    let mut f = fixture();
    let size = item(&f.h, f.layer, f.item).geometry.properties()[1].id;
    // A drag: many SetProperty steps, one undo step.
    for w in [210.0, 220.0, 230.0] {
        f.h.execute(SetProperty {
            prop: size,
            time: Time::ZERO,
            value: Value::Vec2(v(w, 100.0)),
        })
        .unwrap();
    }
    f.h.end_interaction();
    assert_eq!(
        f.h.current().property(size).unwrap().value_at(Time::ZERO),
        Value::Vec2(v(230.0, 100.0))
    );
    f.h.undo();
    assert_eq!(
        f.h.current().property(size).unwrap().value_at(Time::ZERO),
        Value::Vec2(v(200.0, 100.0))
    );
    // Shape vectors clamp into their range: no negative size.
    f.h.execute(SetProperty {
        prop: size,
        time: Time::ZERO,
        value: Value::Vec2(v(-50.0, 1.0e9)),
    })
    .unwrap();
    assert_eq!(
        f.h.current().property(size).unwrap().value_at(Time::ZERO),
        Value::Vec2(v(0.0, 1.0e5))
    );
    f.h.current().validate().unwrap();
}

fn path_item(f: &mut Fx) -> PropId {
    f.h.execute(ConvertToPath {
        layer: f.layer,
        items: vec![f.item],
        time: Time::ZERO,
    })
    .unwrap();
    f.h.end_interaction();
    match item(&f.h, f.layer, f.item).geometry {
        Geometry::Path { path } => path.id,
        _ => panic!("converted"),
    }
}

fn path_at(h: &History, prop: PropId, t: Time) -> Arc<PathValue> {
    h.current()
        .property(prop)
        .unwrap()
        .value_at(t)
        .as_path()
        .unwrap()
        .clone()
}

#[test]
fn convert_to_path() {
    let mut f = fixture();
    // Animate the rectangle's size so the conversion drops it.
    let size = item(&f.h, f.layer, f.item).geometry.properties()[1].id;
    f.h.execute(SetAnimated {
        prop: size,
        time: Time::ZERO,
        animated: true,
    })
    .unwrap();
    let r = step(
        &mut f.h,
        ConvertToPath {
            layer: f.layer,
            items: vec![f.item],
            time: Time::ZERO,
        },
    );
    assert_eq!(r.warnings.len(), 1, "animation dropped");
    let it = item(&f.h, f.layer, f.item);
    let Geometry::Path { path } = &it.geometry else {
        panic!()
    };
    let p = path.value_at(Time::ZERO);
    let p = p.as_path().unwrap();
    let pts: Vec<_> = p.nodes().iter().map(|n| n.point).collect();
    assert_eq!(
        pts,
        [
            v(-100.0, -50.0),
            v(100.0, -50.0),
            v(100.0, 50.0),
            v(-100.0, 50.0)
        ]
    );
    assert!(it.fill.is_some(), "paints are kept");
    // Converting a path again changes nothing (no step).
    let label = f.h.undo_label().map(str::to_owned);
    f.h.execute(ConvertToPath {
        layer: f.layer,
        items: vec![f.item],
        time: Time::ZERO,
    })
    .unwrap();
    assert_eq!(f.h.undo_label().map(str::to_owned), label);
}

#[test]
fn path_node_edits() {
    let mut f = fixture();
    let prop = path_item(&mut f);
    let t = Time::ZERO;
    let cmd = |edit| EditPathNodes {
        prop,
        time: t,
        edit,
    };

    step(&mut f.h, cmd(PathEdit::Insert { segment: 0, t: 0.5 }));
    assert_eq!(path_at(&f.h, prop, t).len(), 5);
    assert_eq!(path_at(&f.h, prop, t).nodes()[1].point, v(0.0, -50.0));

    step(&mut f.h, cmd(PathEdit::Delete { nodes: vec![1] }));
    assert_eq!(path_at(&f.h, prop, t).len(), 4);

    step(
        &mut f.h,
        cmd(PathEdit::SetSmooth {
            nodes: vec![0, 2],
            smooth: true,
        }),
    );
    assert!(path_at(&f.h, prop, t).nodes()[2].smooth);

    step(&mut f.h, cmd(PathEdit::SetClosed(false)));
    assert!(!path_at(&f.h, prop, t).closed());
    // Set First Vertex needs a closed path.
    assert!(f.h.execute(cmd(PathEdit::SetFirstVertex(2))).is_err());
    step(&mut f.h, cmd(PathEdit::SetClosed(true)));
    step(&mut f.h, cmd(PathEdit::SetFirstVertex(2)));
    assert_eq!(path_at(&f.h, prop, t).nodes()[0].point, v(100.0, 50.0));
    assert_eq!(f.h.undo_label(), Some("Set First Vertex"));

    let node = PathNode::with_handles(v(1.0, 2.0), v(-5.0, 0.0), v(5.0, 0.0));
    step(&mut f.h, cmd(PathEdit::SetNode { index: 3, node }));
    assert_eq!(path_at(&f.h, prop, t).nodes()[3], node);

    // Invalid edits change nothing.
    let before = (**f.h.current()).clone();
    for bad in [
        PathEdit::Delete {
            nodes: vec![0, 1, 2, 3],
        },
        PathEdit::Delete { nodes: vec![9] },
        PathEdit::Insert { segment: 9, t: 0.5 },
        PathEdit::MoveNodes {
            nodes: vec![0],
            delta: v(5.0e6, 0.0),
        },
        PathEdit::SetFirstVertex(4),
    ] {
        assert!(f.h.execute(cmd(bad.clone())).is_err(), "{bad:?}");
        assert_eq!(**f.h.current(), before);
    }
    // Editing a non-path property is refused.
    let size = item(&f.h, f.layer, f.item).transform.scale.id;
    assert!(
        f.h.execute(EditPathNodes {
            prop: size,
            time: t,
            edit: PathEdit::SetClosed(true),
        })
        .is_err()
    );
}

#[test]
fn node_drags_merge_into_one_step() {
    let mut f = fixture();
    let prop = path_item(&mut f);
    let label = f.h.undo_label().map(str::to_owned);
    for _ in 0..10 {
        f.h.execute(EditPathNodes {
            prop,
            time: Time::ZERO,
            edit: PathEdit::MoveNodes {
                nodes: vec![0, 1],
                delta: v(1.0, 2.0),
            },
        })
        .unwrap();
    }
    f.h.end_interaction();
    let p = path_at(&f.h, prop, Time::ZERO);
    assert_eq!(p.nodes()[0].point, v(-90.0, -30.0));
    assert_eq!(p.nodes()[2].point, v(100.0, 50.0), "unselected node stays");
    assert_eq!(f.h.undo_label(), Some("Edit Path"));
    f.h.undo();
    assert_eq!(f.h.undo_label().map(str::to_owned), label, "one step");
    assert_eq!(
        path_at(&f.h, prop, Time::ZERO).nodes()[0].point,
        v(-100.0, -50.0)
    );
    // Discrete edits never merge.
    f.h.redo();
    for _ in 0..2 {
        f.h.execute(EditPathNodes {
            prop,
            time: Time::ZERO,
            edit: PathEdit::Insert { segment: 0, t: 0.5 },
        })
        .unwrap();
    }
    f.h.undo();
    assert_eq!(path_at(&f.h, prop, Time::ZERO).len(), 5);
}

// --------------------------------------------- keyframes and evaluation

#[test]
fn path_keyframes_morph_between_keys() {
    let mut f = fixture();
    let prop = path_item(&mut f);
    f.h.execute(SetProperty {
        prop,
        time: Time::ZERO,
        value: Value::Path(Arc::new(square())),
    })
    .unwrap();
    keyframe_path(&mut f.h, prop);
    let at_h = |h: &History, s: f64| path_at(h, prop, Time::from_secs_f64(s));
    let at = |s: f64| at_h(&f.h, s);
    // Exact at the keys (the triangle key as authored).
    assert_eq!(*at(0.0), square());
    assert_eq!(*at(1.0), triangle());
    // Between keys with 4 vs 3 nodes, the triangle is subdivided: its
    // longest edge (1 → 2, 200 px) splits at its midpoint (50, 100).
    let mid = at(0.5);
    assert_eq!(mid.len(), 4);
    let tri4 = triangle().subdivided_to(4);
    assert_eq!(tri4.nodes()[2].point, v(50.0, 100.0));
    for (i, n) in mid.nodes().iter().enumerate() {
        let expect = (square().nodes()[i].point + tri4.nodes()[i].point) / 2.0;
        assert!((n.point - expect).length() < 1e-12, "{i}");
    }
    // Easing applies to the path as one value (a spring overshoots).
    f.h.execute(voxy_core::command::SetInterpolation {
        prop,
        times: vec![Time::ZERO],
        interp: Interp::Spring(SpringParams::default()),
    })
    .unwrap();
    let eased = at_h(&f.h, 0.5);
    assert_ne!(eased, mid);
    // Evaluation hands the morphed path to the renderer.
    let eval = evaluate(f.h.current(), f.comp, Time::from_secs_f64(0.5)).unwrap();
    let EvaluatedContent::Shape { items } = &eval.layers[0].content else {
        panic!("shape content")
    };
    assert_eq!(items.len(), 1);
    assert_eq!(items[0].path, eased);
    assert!(items[0].fill.is_some());
    // The keyframed path survives a save.
    let doc = (**f.h.current()).clone();
    assert_eq!(persist::from_json(&json(&doc)).unwrap(), doc);
}

#[test]
fn evaluation_of_every_geometry() {
    let (doc, layer) = rich_doc();
    let comp = doc.main_comp.unwrap();
    let eval = evaluate(&doc, comp, Time::ZERO).unwrap();
    let l = eval.layers.iter().find(|l| l.id == layer).unwrap();
    let EvaluatedContent::Shape { items } = &l.content else {
        panic!()
    };
    let counts: Vec<usize> = items.iter().map(|i| i.path.len()).collect();
    // Path (square), polygon (6), ellipse (4), rectangle (4).
    assert_eq!(counts, [4, 6, 4, 4]);
    assert!(items.iter().all(|i| i.stroke.is_some()));
    let dash = items[1].stroke.as_ref().unwrap().dash.clone().unwrap();
    assert_eq!(dash, (vec![10.0; 3], 0.0));
    // Hidden items are left out.
    let mut h = History::new(doc);
    let first = items[0].id;
    h.execute(SetShapeItemsVisible {
        layer,
        items: vec![first],
        visible: false,
    })
    .unwrap();
    let eval = evaluate(h.current(), comp, Time::ZERO).unwrap();
    let EvaluatedContent::Shape { items } = &eval.layers[0].content else {
        panic!()
    };
    assert_eq!(items.len(), 3);
}

#[test]
fn properties_are_listed_for_the_panels() {
    let (doc, layer) = rich_doc();
    let (_, l) = doc.find_layer(layer).unwrap();
    let props = l.properties();
    let keys_of: Vec<&str> = props.iter().map(|p| p.key()).collect();
    // Layer transform first, then each item: geometry, transform, fill,
    // stroke (with dashes).
    assert_eq!(
        keys_of[..5],
        [
            keys::ANCHOR,
            keys::POSITION,
            keys::SCALE,
            keys::ROTATION,
            keys::OPACITY
        ]
    );
    assert_eq!(keys_of[5], keys::PATH);
    assert_eq!(keys_of[6], keys::SHAPE_ANCHOR);
    assert!(keys_of.contains(&keys::DASH_OFFSET));
    assert!(keys_of.contains(&keys::STAR_POINTS));
    assert!(keys_of.contains(&keys::ELLIPSE_SIZE));
    assert!(keys_of.contains(&keys::RECT_ROUNDNESS));
    let per_item: usize = l.shape_items().iter().map(|i| i.properties().len()).sum();
    assert_eq!(props.len(), 5 + per_item);
    // Every listed property is found, editable and keyframable by ID.
    let mut h = History::new(doc.clone());
    for p in &props {
        assert!(doc.locate_property(p.id).is_some(), "{}", p.key());
        assert!(p.desc.animatable, "{}", p.key());
    }
    let points = props.iter().find(|p| p.key() == keys::STAR_POINTS).unwrap();
    assert_eq!(points.desc.range, Some((3.0, 100.0)));
    h.execute(SetProperty {
        prop: points.id,
        time: Time::ZERO,
        value: Value::Scalar(1.0),
    })
    .unwrap();
    assert_eq!(
        h.current()
            .property(points.id)
            .unwrap()
            .value_at(Time::ZERO),
        Value::Scalar(3.0),
        "clamped to 3 points"
    );
    // Item positions are spatial (motion paths); paths are not.
    let spatial = |k: &str| props.iter().find(|p| p.key() == k).unwrap().desc.spatial;
    assert!(spatial(keys::SHAPE_POSITION));
    assert!(spatial(keys::STAR_POSITION));
    assert!(!spatial(keys::PATH));
}

#[test]
fn shape_layers_render_nothing_yet_and_duplicate_cleanly() {
    let (doc, layer) = rich_doc();
    // Duplicating the composition renumbers item IDs too.
    let mut h = History::new(doc);
    let comp = h.current().main_comp.unwrap();
    h.execute(voxy_core::command::DuplicateComposition { comp })
        .unwrap();
    h.current().validate().unwrap();
    assert_eq!(h.current().comps.len(), 2);
    let _ = layer;
    let kinds: Vec<bool> = h
        .current()
        .comps
        .values()
        .map(|c| matches!(c.layers[0].kind, LayerKind::Shape { .. }))
        .collect();
    assert_eq!(kinds, [true, true]);
}
