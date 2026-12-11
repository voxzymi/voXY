//! GPU thumbnail tests (T3, T4). Without an adapter they are skipped,
//! unless `VOXY_REQUIRE_GPU=1` (CI on Linux lavapipe), which makes them fail.

#![allow(clippy::unwrap_used)]

#[cfg(feature = "video")]
#[path = "../../voxy-media/tests/common/mod.rs"]
mod media_fixture;

use std::path::Path;
use std::sync::Arc;
use std::time::{Duration, Instant};

use voxy_core::command::{AddSolidLayer, AddSourceLayer, Command, CreateComposition};
use voxy_core::{
    Asset, AssetKind, CommandReport, CompId, CompSettings, Document, LinearRgba, SourceRef, Time,
};
use voxy_render::{Compositor, FrameRequest, GpuContext, NoVideo, render_frame};
use voxy_thumbs::{
    CancelToken, DocView, GpuThumbRenderer, Priority, RenderFailure, RenderRequest, SizeBucket,
    Thumb, ThumbPrefs, ThumbRenderer, ThumbService, ThumbSource, ThumbSpec, ThumbState, ThumbTime,
};

fn gpu() -> Option<GpuContext> {
    match GpuContext::headless() {
        Ok(gpu) => {
            eprintln!("thumbnail GPU tests on {}", gpu.adapter_summary());
            Some(gpu)
        }
        Err(e) => {
            let required =
                std::env::var("VOXY_REQUIRE_GPU").is_ok_and(|v| !v.is_empty() && v != "0");
            assert!(
                !required,
                "VOXY_REQUIRE_GPU is set but no adapter is available: {e}"
            );
            eprintln!("skipping thumbnail GPU tests: {e}");
            None
        }
    }
}

fn pixel(t: &Thumb, x: u32, y: u32) -> [u8; 4] {
    let i = ((y * t.width + x) * 4) as usize;
    t.pixels[i..i + 4].try_into().unwrap()
}

fn near(a: [u8; 4], b: [u8; 4]) -> bool {
    a.iter().zip(b).all(|(x, y)| x.abs_diff(y) <= 4)
}

fn render(
    r: &GpuThumbRenderer,
    doc: &Document,
    spec: ThumbSpec,
    dir: Option<&Path>,
) -> Result<voxy_thumbs::Rendered, RenderFailure> {
    let time = voxy_thumbs::key::resolve_time(doc, &spec).unwrap();
    r.render(&RenderRequest {
        spec,
        time,
        snap: false,
        doc,
        project_dir: dir,
        cancel: &CancelToken::new(),
    })
}

/// A 40×20 PNG: left half red, right half blue.
fn write_image(dir: &Path) {
    let img = image::RgbaImage::from_fn(40, 20, |x, _| {
        if x < 20 {
            image::Rgba([255, 0, 0, 255])
        } else {
            image::Rgba([0, 0, 255, 255])
        }
    });
    img.save(dir.join("photo.png")).unwrap();
}

/// Main comp (64×48, black) with the image and a precomp of a 20×20 child
/// holding a red solid.
fn project(dir: &Path) -> (Document, CompId, CompId, voxy_core::AssetId) {
    write_image(dir);
    let mut doc = Document::with_comp(
        "Thumbs",
        CompSettings {
            width: 64,
            height: 48,
            ..CompSettings::default()
        },
    );
    let main = doc.main_comp.unwrap();
    let mut a = Asset::new(AssetKind::Image, "photo", "photo.png");
    a.pixel_size = Some([40, 20]);
    let image = doc.add_asset(a);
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
        color: LinearRgba::new(1.0, 0.0, 0.0, 1.0),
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

#[test]
fn still_image_thumbnail() {
    let Some(gpu) = gpu() else { return };
    let dir = tempfile::tempdir().unwrap();
    let (doc, _, _, image) = project(dir.path());
    let r = GpuThumbRenderer::new(gpu.device.clone(), gpu.queue.clone());
    let spec = ThumbSpec::poster(ThumbSource::Asset(image), SizeBucket::Medium);
    let out = render(&r, &doc, spec, Some(dir.path())).unwrap();
    assert!(out.cacheable);
    let t = out.thumb;
    assert!(!t.approximate);
    assert_eq!((t.width, t.height), (192, 96));
    assert!(
        near(pixel(&t, 48, 48), [255, 0, 0, 255]),
        "{:?}",
        pixel(&t, 48, 48)
    );
    assert!(
        near(pixel(&t, 144, 48), [0, 0, 255, 255]),
        "{:?}",
        pixel(&t, 144, 48)
    );

    // A file that is not an image fails with a reason.
    std::fs::write(dir.path().join("photo.png"), b"not a png").unwrap();
    let mut doc2 = doc.clone();
    std::sync::Arc::make_mut(&mut doc2.assets)
        .0
        .get_mut(&image)
        .unwrap()
        .pixel_size = None;
    let err = render(&r, &doc2, spec, Some(dir.path())).unwrap_err();
    assert!(matches!(err, RenderFailure::Failed(_)), "{err:?}");
}

#[test]
fn composition_with_nested_comp() {
    let Some(gpu) = gpu() else { return };
    let dir = tempfile::tempdir().unwrap();
    let (doc, main, _, _) = project(dir.path());
    let r = GpuThumbRenderer::new(gpu.device.clone(), gpu.queue.clone());
    let spec = ThumbSpec::poster(ThumbSource::Comp(main), SizeBucket::Small);
    let t = render(&r, &doc, spec, Some(dir.path())).unwrap().thumb;
    assert_eq!((t.width, t.height), (96, 72));
    assert!(
        near(pixel(&t, 48, 36), [255, 0, 0, 255]),
        "{:?}",
        pixel(&t, 48, 36)
    );
    assert!(
        near(pixel(&t, 2, 2), [0, 0, 0, 255]),
        "{:?}",
        pixel(&t, 2, 2)
    );
}

#[test]
fn missing_media_in_a_comp_is_not_disk_cacheable() {
    let Some(gpu) = gpu() else { return };
    let dir = tempfile::tempdir().unwrap();
    let (mut doc, main, _, image) = project(dir.path());
    AddSourceLayer {
        comp: main,
        source: SourceRef::Asset(image),
        index: 0,
        in_point: Time::ZERO,
    }
    .apply(&mut doc)
    .unwrap();
    std::fs::remove_file(dir.path().join("photo.png")).unwrap();
    let r = GpuThumbRenderer::new(gpu.device.clone(), gpu.queue.clone());
    let spec = ThumbSpec::poster(ThumbSource::Comp(main), SizeBucket::Small);
    let out = render(&r, &doc, spec, Some(dir.path())).unwrap();
    assert!(!out.cacheable);
}

fn wait_ready(s: &mut ThumbService, view: DocView<'_>, specs: &[ThumbSpec]) {
    let req: Vec<_> = specs.iter().map(|s| (*s, Priority::Visible)).collect();
    let deadline = Instant::now() + Duration::from_secs(60);
    loop {
        s.want(view, &req);
        s.poll(64);
        if specs
            .iter()
            .all(|sp| matches!(s.get(sp), ThumbState::Ready(_)))
        {
            return;
        }
        assert!(Instant::now() < deadline, "thumbnails never finished");
        std::thread::sleep(Duration::from_millis(5));
    }
}

#[test]
fn thumbnail_activity_never_changes_export_or_document() {
    let Some(gpu) = gpu() else { return };
    let dir = tempfile::tempdir().unwrap();
    let (doc, main, child, image) = project(dir.path());
    let export = |c: &mut Compositor, doc: &Document| {
        c.set_asset_root(Some(dir.path().to_path_buf()));
        render_frame(
            c,
            &gpu.device,
            &gpu.queue,
            doc,
            &NoVideo,
            &FrameRequest::export(main, Time::ZERO),
        )
        .unwrap()
        .unwrap()
        .0
    };
    let mut viewport = Compositor::new(&gpu.device);
    let before = export(&mut viewport, &doc);
    let saved = voxy_core::persist::to_json(&doc).unwrap();

    let shared = Arc::new(doc.clone());
    let cache = tempfile::tempdir().unwrap();
    let renderer = Arc::new(GpuThumbRenderer::new(gpu.device.clone(), gpu.queue.clone()));
    let mut s = ThumbService::new(
        renderer,
        ThumbPrefs {
            cache_dir: Some(cache.path().to_path_buf()),
            ..ThumbPrefs::default()
        },
        || {},
    );
    let mut specs = Vec::new();
    for size in SizeBucket::ALL {
        for source in [
            ThumbSource::Comp(main),
            ThumbSource::Comp(child),
            ThumbSource::Asset(image),
        ] {
            specs.push(ThumbSpec::poster(source, size));
            specs.push(ThumbSpec {
                source,
                time: ThumbTime::At(Time::from_millis(40)),
                size,
            });
        }
    }
    let view = DocView {
        doc: &shared,
        revision: 1,
        project_dir: Some(dir.path()),
    };
    wait_ready(&mut s, view, &specs);
    assert!(s.disk_used().unwrap() > 0);
    drop(s);

    let after = export(&mut viewport, &doc);
    let fresh = export(&mut Compositor::new(&gpu.device), &doc);
    assert_eq!(before, after, "export frame changed after thumbnail work");
    assert_eq!(before, fresh);
    assert_eq!(saved, voxy_core::persist::to_json(&shared).unwrap());
}

#[cfg(feature = "video")]
mod video {
    use voxy_core::FrameRate;

    use super::media_fixture::{BITS, BLOCK, Clip, H, encode};
    use super::*;

    fn index_of(t: &Thumb, scale: u32) -> u32 {
        let mut n = 0;
        for bit in 0..BITS {
            let x = (bit * BLOCK + BLOCK / 2) * scale;
            let y = H / 4 * scale;
            if pixel(t, x, y)[0] > 128 {
                n |= 1 << bit;
            }
        }
        n
    }

    fn clip_doc(dir: &Path) -> (Document, voxy_core::AssetId) {
        let path = encode(
            dir,
            "clip",
            &Clip {
                container: "mp4",
                codec: ffmpeg_next::codec::Id::MPEG4,
                rate: FrameRate::FPS_24,
                frames: 48,
                gop: 12,
                b_frames: 0,
            },
        );
        let mut doc = Document::with_comp("Video", CompSettings::default());
        let mut a = Asset::new(
            AssetKind::Video,
            "clip",
            path.file_name().unwrap().to_string_lossy(),
        );
        a.duration = Some(FrameRate::FPS_24.frame_to_time(48));
        a.frame_rate = Some(FrameRate::FPS_24);
        let id = doc.add_asset(a);
        (doc, id)
    }

    #[test]
    fn video_poster_and_exact_times() {
        let Some(gpu) = gpu() else { return };
        let dir = tempfile::tempdir().unwrap();
        let (doc, id) = clip_doc(dir.path());
        let r = GpuThumbRenderer::new(gpu.device.clone(), gpu.queue.clone());
        // 2 s clip: poster at 10% = 0.2 s = frame 4 at 24 fps. Pixel size
        // unknown in the record: probed.
        let poster = ThumbSpec::poster(ThumbSource::Asset(id), SizeBucket::Large);
        let out = render(&r, &doc, poster, Some(dir.path())).unwrap();
        assert!(!out.thumb.approximate);
        assert_eq!((out.thumb.width, out.thumb.height), (320, 192));
        assert_eq!(index_of(&out.thumb, 2), 4);
        let at = ThumbSpec {
            time: ThumbTime::At(Time::from_secs(1)),
            ..poster
        };
        let out = render(&r, &doc, at, Some(dir.path())).unwrap();
        assert_eq!(index_of(&out.thumb, 2), 24);
        // Past the end shows the last frame.
        let late = ThumbSpec {
            time: ThumbTime::At(Time::from_secs(5)),
            ..poster
        };
        let out = render(&r, &doc, late, Some(dir.path())).unwrap();
        assert_eq!(index_of(&out.thumb, 2), 47);
    }

    #[test]
    fn video_timeout_is_approximate_and_bad_file_fails() {
        let Some(gpu) = gpu() else { return };
        let dir = tempfile::tempdir().unwrap();
        let (doc, id) = clip_doc(dir.path());
        let mut r = GpuThumbRenderer::new(gpu.device.clone(), gpu.queue.clone());
        r.set_time_limit(Duration::ZERO);
        let poster = ThumbSpec::poster(ThumbSource::Asset(id), SizeBucket::Small);
        let mut doc_sized = doc.clone();
        std::sync::Arc::make_mut(&mut doc_sized.assets)
            .0
            .get_mut(&id)
            .unwrap()
            .pixel_size = Some([160, 96]);
        let out = render(&r, &doc_sized, poster, Some(dir.path())).unwrap();
        assert!(out.thumb.approximate, "no time to decode: approximate");

        r.set_time_limit(Duration::from_secs(2));
        std::fs::write(dir.path().join("clip.mp4"), b"garbage").unwrap();
        let err = render(&r, &doc_sized, poster, Some(dir.path())).unwrap_err();
        assert!(matches!(err, RenderFailure::Failed(_)), "{err:?}");
    }
}
