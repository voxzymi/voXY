#![allow(clippy::unwrap_used)]

use std::path::Path;

use voxy_core::command::{AddSolidLayer, AddSourceLayer, Command, CreateComposition};
use voxy_core::{
    Asset, AssetKind, CommandReport, CompId, CompSettings, ContentHash, Document, FrameRate,
    LinearRgba, SourceRef, Time, WorkingSpace,
};

use super::*;

const STAMP: FileStamp = FileStamp {
    size: 1000,
    modified_ns: 1_700_000_000_000_000_000,
};

fn no_plugin(_: &EffectTypeId) -> Option<PluginStamp> {
    None
}

fn key_with(doc: &Document, spec: &ThumbSpec, stamp: FileStamp) -> ThumbKey {
    let stamp_fn = move |_: &Path| Some(stamp);
    let ctx = KeyContext {
        doc,
        project_dir: Some(Path::new("/projects/demo")),
        stamp: &stamp_fn,
        plugin: &no_plugin,
    };
    thumb_key(spec, &ctx).unwrap().key
}

fn key(doc: &Document, spec: &ThumbSpec) -> ThumbKey {
    key_with(doc, spec, STAMP)
}

/// Main comp holding an image layer and a precomp of a child with a solid.
fn doc() -> (Document, CompId, CompId, AssetId) {
    let mut doc = Document::with_comp(
        "Demo",
        CompSettings {
            width: 64,
            height: 48,
            ..CompSettings::default()
        },
    );
    let main = doc.main_comp.unwrap();
    let mut image = Asset::new(AssetKind::Image, "photo", "media/photo.png");
    image.pixel_size = Some([16, 8]);
    let image = doc.add_asset(image);
    AddSourceLayer {
        comp: main,
        source: SourceRef::Asset(image),
        index: 0,
        in_point: Time::ZERO,
    }
    .apply(&mut doc)
    .unwrap();
    let mut report = CommandReport::default();
    CreateComposition {
        settings: CompSettings {
            width: 20,
            height: 20,
            ..CompSettings::default()
        },
        folder: None,
    }
    .apply_reported(&mut doc, &mut report)
    .unwrap();
    let child = report.created_comps[0];
    AddSolidLayer {
        comp: child,
        name: None,
        color: LinearRgba::new(0.9, 0.2, 0.1, 1.0),
        index: 0,
    }
    .apply(&mut doc)
    .unwrap();
    AddSourceLayer {
        comp: main,
        source: SourceRef::Comp(child),
        index: 0,
        in_point: Time::ZERO,
    }
    .apply(&mut doc)
    .unwrap();
    (doc, main, child, image)
}

fn comp_spec(id: CompId) -> ThumbSpec {
    ThumbSpec::poster(ThumbSource::Comp(id), SizeBucket::Medium)
}

fn asset_spec(id: AssetId) -> ThumbSpec {
    ThumbSpec::poster(ThumbSource::Asset(id), SizeBucket::Medium)
}

#[test]
fn keys_are_stable_across_calls_and_save_reload() {
    let (doc, main, _, image) = doc();
    assert_eq!(key(&doc, &comp_spec(main)), key(&doc, &comp_spec(main)));
    let json = voxy_core::persist::to_json(&doc).unwrap();
    let reloaded = voxy_core::persist::from_json(&json).unwrap();
    assert_eq!(
        key(&doc, &comp_spec(main)),
        key(&reloaded, &comp_spec(main))
    );
    assert_eq!(
        key(&doc, &asset_spec(image)),
        key(&reloaded, &asset_spec(image))
    );
    // Hex form: 32 digits.
    assert_eq!(key(&doc, &comp_spec(main)).hex().len(), 32);
}

#[test]
fn every_spec_field_changes_the_key() {
    let (doc, main, child, _) = doc();
    let base = comp_spec(main);
    let k = key(&doc, &base);
    let mut keys = vec![k];
    for size in [SizeBucket::Small, SizeBucket::Large] {
        keys.push(key(&doc, &ThumbSpec { size, ..base }));
    }
    keys.push(key(
        &doc,
        &ThumbSpec {
            time: ThumbTime::At(Time::from_millis(500)),
            ..base
        },
    ));
    keys.push(key(
        &doc,
        &ThumbSpec {
            time: ThumbTime::Scrub(3),
            ..base
        },
    ));
    keys.push(key(&doc, &comp_spec(child)));
    let mut srgb = doc.clone();
    srgb.meta.working_space = WorkingSpace::SrgbCompat;
    keys.push(key(&srgb, &base));
    let stamp_fn = |_: &Path| Some(STAMP);
    let ctx = KeyContext {
        doc: &doc,
        project_dir: Some(Path::new("/projects/demo")),
        stamp: &stamp_fn,
        plugin: &no_plugin,
    };
    keys.push(
        thumb_key_with(&base, &ctx, voxy_render::RENDERER_VERSION + 1)
            .unwrap()
            .key,
    );
    let n = keys.len();
    keys.sort_unstable();
    keys.dedup();
    assert_eq!(keys.len(), n, "every variant has its own key");
    // Poster at time 0 and At(0) show the same picture: same key.
    assert_eq!(
        k,
        key(
            &doc,
            &ThumbSpec {
                time: ThumbTime::At(Time::ZERO),
                ..base
            }
        )
    );
}

#[test]
fn footage_fingerprint_fields_change_the_key() {
    let (doc, main, _, image) = doc();
    let spec = asset_spec(image);
    let k = key(&doc, &spec);
    let resized = FileStamp {
        size: 1001,
        ..STAMP
    };
    let touched = FileStamp {
        modified_ns: STAMP.modified_ns + 1,
        ..STAMP
    };
    assert_ne!(k, key_with(&doc, &spec, resized));
    assert_ne!(k, key_with(&doc, &spec, touched));
    // The composition using the file changes too.
    assert_ne!(
        key(&doc, &comp_spec(main)),
        key_with(&doc, &comp_spec(main), touched)
    );
    // A content hash replaces the path.
    let mut hashed = doc.clone();
    let mut asset = hashed.assets.get(image).unwrap().clone();
    asset.content_hash = Some(ContentHash {
        algo: "fnv1a64-sampled".into(),
        size: 1000,
        digest: "abc".into(),
    });
    std::sync::Arc::make_mut(&mut hashed.assets)
        .0
        .insert(image, asset.clone());
    let with_hash = key(&hashed, &spec);
    assert_ne!(k, with_hash);
    asset.content_hash.as_mut().unwrap().digest = "abd".into();
    std::sync::Arc::make_mut(&mut hashed.assets)
        .0
        .insert(image, asset.clone());
    assert_ne!(with_hash, key(&hashed, &spec));
    // With a content hash, moving the file does not change the key.
    let before_move = key(&hashed, &spec);
    asset.path = "elsewhere/photo.png".into();
    std::sync::Arc::make_mut(&mut hashed.assets)
        .0
        .insert(image, asset);
    assert_eq!(before_move, key(&hashed, &spec));
}

#[test]
fn nested_edit_changes_parent_and_renames_do_not() {
    let (doc, main, child, _) = doc();
    let k = key(&doc, &comp_spec(main));

    let mut edited = doc.clone();
    edited.comp_mut(child).unwrap().width = 21;
    assert_ne!(k, key(&edited, &comp_spec(main)), "nested edit");

    let mut edited = doc.clone();
    let mut fx = doc.clone();
    edited.comp_mut(main).unwrap().work_area = Some(voxy_core::WorkArea {
        start: Time::from_secs(1),
        end: Time::from_secs(2),
    });
    assert_ne!(k, key(&edited, &comp_spec(main)), "work area moves poster");

    // Renames and the viewport preview resolution do not change pixels.
    let mut renamed = doc.clone();
    renamed.comp_mut(main).unwrap().name = "Renamed".into();
    renamed.comp_mut(child).unwrap().name = "Child 2".into();
    let layer = std::sync::Arc::make_mut(&mut renamed.comp_mut(main).unwrap().layers[0]);
    layer.name = "layer renamed".into();
    assert_eq!(k, key(&renamed, &comp_spec(main)));

    // Undo: the old document gives the old key back.
    fx.comp_mut(child).unwrap().height = 30;
    assert_ne!(k, key(&fx, &comp_spec(main)));
    assert_eq!(k, key(&doc, &comp_spec(main)));
}

#[test]
fn effects_and_plugin_stamps_change_the_key() {
    use voxy_core::command::AddEffect;
    use voxy_core::registry::{builtins, ids};
    let (mut doc, main, _, _) = doc();
    let before = key(&doc, &comp_spec(main));
    let layer = doc.comp(main).unwrap().layers[0].id;
    AddEffect {
        layer,
        index: None,
        def: builtins()
            .latest(&EffectTypeId::new(ids::INVERT))
            .unwrap()
            .clone(),
    }
    .apply(&mut doc)
    .unwrap();
    assert_ne!(before, key(&doc, &comp_spec(main)), "added effect");
    // Pretend the effect comes from a plugin: its version and binary
    // feed the key.
    let stamp_fn = |_: &Path| Some(STAMP);
    let k = |version: &str| {
        let plugin = |_: &EffectTypeId| {
            Some(PluginStamp {
                version: version.to_owned(),
                binary_modified_ns: 5,
            })
        };
        let ctx = KeyContext {
            doc: &doc,
            project_dir: Some(Path::new("/projects/demo")),
            stamp: &stamp_fn,
            plugin: &plugin,
        };
        thumb_key(&comp_spec(main), &ctx).unwrap().key
    };
    assert_ne!(k("1.0"), k("1.1"));
    assert_ne!(k("1.0"), key(&doc, &comp_spec(main)));
}

#[test]
fn missing_and_unsupported_sources() {
    let (mut doc, _, _, image) = doc();
    let none = |_: &Path| None;
    let ctx = KeyContext {
        doc: &doc,
        project_dir: None,
        stamp: &none,
        plugin: &no_plugin,
    };
    assert!(matches!(
        thumb_key(&asset_spec(image), &ctx),
        Err(KeyError::Missing(_))
    ));
    assert_eq!(
        thumb_key(&comp_spec(CompId(9999)), &ctx),
        Err(KeyError::NoSource)
    );
    let lut = doc.add_asset(Asset::new(AssetKind::Lut, "look", "look.cube"));
    let stamp_fn = |_: &Path| Some(STAMP);
    let ctx = KeyContext {
        doc: &doc,
        project_dir: None,
        stamp: &stamp_fn,
        plugin: &no_plugin,
    };
    assert_eq!(
        thumb_key(&asset_spec(lut), &ctx),
        Err(KeyError::Unsupported)
    );
}

#[test]
fn video_poster_and_scrub_times() {
    let mut a = Asset::new(AssetKind::Video, "clip", "clip.mp4");
    a.frame_rate = Some(FrameRate::FPS_24);
    assert_eq!(video_poster_time(&a), Time::ZERO, "unknown length");
    a.duration = Some(Time::from_secs(60));
    assert_eq!(video_poster_time(&a), Time::from_secs(1));
    a.duration = Some(Time::from_secs(2));
    assert_eq!(video_poster_time(&a), Time::from_millis(200));
    a.duration = Some(FrameRate::FPS_24.frame_to_time(1));
    assert_eq!(video_poster_time(&a), Time::ZERO, "one frame");

    assert_eq!(scrub_time(Time::from_secs(16), 0), Time::ZERO);
    assert_eq!(scrub_time(Time::from_secs(16), 5), Time::from_secs(5));
    assert_eq!(scrub_time(Time::from_secs(16), 200), Time::from_secs(15));
}

#[test]
fn size_buckets() {
    assert_eq!(SizeBucket::for_pixels(64.0), SizeBucket::Small);
    assert_eq!(SizeBucket::for_pixels(97.0), SizeBucket::Medium);
    assert_eq!(SizeBucket::for_pixels(320.0), SizeBucket::Large);
    assert_eq!(SizeBucket::for_pixels(2000.0), SizeBucket::Large);
    assert_eq!(SizeBucket::Medium.fit(1920, 1080), (192, 108));
    assert_eq!(SizeBucket::Small.fit(10, 1000), (1, 96));
}
