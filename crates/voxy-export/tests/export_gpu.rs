//! Export through the real compositor (needs a GPU adapter; Linux CI uses
//! lavapipe). Without an adapter the tests are skipped, unless
//! `VOXY_REQUIRE_GPU=1`, in which case they fail.
//!
//! - Exporting the same range twice gives byte-identical files.
//! - The export does not depend on the viewport's state (preview
//!   resolution, other renders on the same device at the same time).
//! - Exported PNGs carry straight alpha.
//! - A golden check of one known frame (`VOXY_UPDATE_GOLDEN=1` rewrites it).

#![allow(clippy::unwrap_used)]

#[path = "../../voxy-render/tests/common/mod.rs"]
mod common;

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};

use voxy_core::command::{AddKeyframe, AddSolidLayer, Command, SetProperty};
use voxy_core::glam::DVec2;
use voxy_core::{
    CompSettings, Document, FrameRate, LayerKind, LinearRgba, PreviewResolution, Time, Value,
};
use voxy_export::{
    ExportGpu, ExportJob, ExportRequest, Output, PngSettings, RangeChoice, SizeChoice,
};
use voxy_render::{
    Compositor, FrameRequest, GpuContext, NoVideo, OutputAlpha, RenderSettings, RgbaImage,
    render_frame,
};

const RATE: FrameRate = FrameRate::FPS_24;

fn set(doc: &mut Document, prop: voxy_core::PropId, time: Time, value: Value) {
    SetProperty { prop, time, value }.apply(doc).unwrap();
}

/// 96×54, 8 frames, transparent background: an opaque red solid moving
/// right over a half-transparent blue one.
fn scene() -> Document {
    let mut doc = Document::with_comp(
        "Export Golden",
        CompSettings {
            width: 96,
            height: 54,
            frame_rate: RATE,
            duration: RATE.frame_to_time(8),
            background: LinearRgba::from_srgb8(0, 0, 0, 0),
            ..CompSettings::default()
        },
    );
    let comp = doc.main_comp.unwrap();
    let solid = |doc: &mut Document, color: LinearRgba, size: DVec2, pos: DVec2| {
        AddSolidLayer {
            comp,
            name: None,
            color,
            index: 0,
        }
        .apply(doc)
        .unwrap();
        let l = doc.main().unwrap().layers[0].clone();
        let LayerKind::Solid { size: s, .. } = &l.kind else {
            unreachable!()
        };
        set(doc, s.id, Time::ZERO, Value::Vec2(size));
        set(
            doc,
            l.transform.anchor.id,
            Time::ZERO,
            Value::Vec2(size / 2.0),
        );
        set(doc, l.transform.position.id, Time::ZERO, Value::Vec2(pos));
        l
    };
    let blue = solid(
        &mut doc,
        LinearRgba::from_srgb8(30, 60, 230, 255),
        DVec2::new(60.0, 40.0),
        DVec2::new(48.0, 27.0),
    );
    set(
        &mut doc,
        blue.transform.opacity.id,
        Time::ZERO,
        Value::Scalar(0.5),
    );
    let red = solid(
        &mut doc,
        LinearRgba::from_srgb8(220, 40, 40, 255),
        DVec2::new(16.0, 16.0),
        DVec2::new(12.0, 20.0),
    );
    let pos = red.transform.position.id;
    let end = RATE.frame_to_time(7);
    AddKeyframe {
        prop: pos,
        time: Time::ZERO,
    }
    .apply(&mut doc)
    .unwrap();
    AddKeyframe {
        prop: pos,
        time: end,
    }
    .apply(&mut doc)
    .unwrap();
    set(&mut doc, pos, end, Value::Vec2(DVec2::new(84.0, 34.0)));
    doc
}

fn export_gpu(gpu: &GpuContext) -> ExportGpu {
    ExportGpu {
        device: gpu.device.clone(),
        queue: gpu.queue.clone(),
        external: None,
    }
}

fn request(doc: &Document, folder: &Path) -> ExportRequest {
    ExportRequest {
        comp: doc.main_comp.unwrap(),
        range: RangeChoice::Full,
        size: SizeChoice::Full,
        output: Output::PngSequence(PngSettings {
            folder: folder.to_path_buf(),
            pattern: "frame_####".to_owned(),
            start_number: 0,
            overwrite: false,
        }),
    }
}

fn export(gpu: &GpuContext, doc: &Document, folder: &Path) -> Vec<(String, Vec<u8>)> {
    let summary = ExportJob::start(
        export_gpu(gpu),
        Arc::new(doc.clone()),
        None,
        &request(doc, folder),
        None,
    )
    .unwrap()
    .wait()
    .unwrap();
    assert!(!summary.cancelled);
    assert_eq!(summary.frames, 8);
    files(folder)
}

fn files(folder: &Path) -> Vec<(String, Vec<u8>)> {
    let mut v: Vec<(String, Vec<u8>)> = std::fs::read_dir(folder)
        .unwrap()
        .map(|e| {
            let e = e.unwrap();
            (
                e.file_name().to_string_lossy().into_owned(),
                std::fs::read(e.path()).unwrap(),
            )
        })
        .collect();
    v.sort();
    v
}

fn decode(bytes: &[u8]) -> RgbaImage {
    let img = image::load_from_memory(bytes).unwrap().into_rgba8();
    RgbaImage {
        width: img.width(),
        height: img.height(),
        pixels: img.into_raw(),
    }
}

#[test]
fn exporting_the_same_range_twice_is_byte_identical() {
    let Some(gpu) = common::gpu() else { return };
    let doc = scene();
    let (a, b) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
    let first = export(&gpu, &doc, a.path());
    let second = export(&gpu, &doc, b.path());
    let names: Vec<&str> = first.iter().map(|(n, _)| n.as_str()).collect();
    assert_eq!(names.first(), Some(&"frame_0000.png"));
    assert_eq!(names.last(), Some(&"frame_0007.png"));
    assert_eq!(first.len(), 8, "no temporary files are left");
    assert_eq!(first, second);
    // The animation is really in the files.
    assert_ne!(first[0].1, first[7].1);
}

#[test]
fn export_ignores_viewport_state_and_concurrent_renders() {
    let Some(gpu) = common::gpu() else { return };
    let doc = scene();
    let clean = tempfile::tempdir().unwrap();
    let reference = export(&gpu, &doc, clean.path());

    // The viewport's preview resolution is a composition field; export
    // must not see it.
    let mut low = doc.clone();
    let comp = low.main_comp.unwrap();
    let mut c = (**low.comps.get(&comp).unwrap()).clone();
    c.preview_resolution = PreviewResolution::Quarter;
    Arc::make_mut(&mut low.comps).insert(comp, Arc::new(c));

    // Meanwhile another compositor on the same device renders small
    // premultiplied frames, as the viewport and thumbnails do.
    let stop = Arc::new(AtomicBool::new(false));
    let renders = Arc::new(AtomicU64::new(0));
    let busy = {
        let (device, queue) = (gpu.device.clone(), gpu.queue.clone());
        let (stop, renders, doc) = (stop.clone(), renders.clone(), doc.clone());
        std::thread::spawn(move || {
            let mut compositor = Compositor::new(&device);
            let mut t = 0;
            while !stop.load(Ordering::Acquire) || renders.load(Ordering::Acquire) == 0 {
                let request = FrameRequest {
                    comp: doc.main_comp.unwrap(),
                    time: RATE.frame_to_time(t % 8),
                    settings: RenderSettings::at_scale(0.25),
                    alpha: OutputAlpha::Premultiplied,
                };
                render_frame(&mut compositor, &device, &queue, &doc, &NoVideo, &request)
                    .unwrap()
                    .unwrap();
                renders.fetch_add(1, Ordering::AcqRel);
                t += 1;
            }
        })
    };
    let other = tempfile::tempdir().unwrap();
    let during = export(&gpu, &low, other.path());
    stop.store(true, Ordering::Release);
    busy.join().unwrap();
    assert!(renders.load(Ordering::Acquire) > 0);
    assert_eq!(reference, during);
}

#[test]
fn exported_pngs_have_straight_alpha_and_match_render_frame() {
    let Some(gpu) = common::gpu() else { return };
    let doc = scene();
    let dir = tempfile::tempdir().unwrap();
    let out = export(&gpu, &doc, dir.path());
    let frame3 = decode(&out[3].1);
    assert_eq!((frame3.width, frame3.height), (96, 54));

    // The same call the viewport path makes, with export settings.
    let mut compositor = Compositor::new(&gpu.device);
    let (direct, _) = render_frame(
        &mut compositor,
        &gpu.device,
        &gpu.queue,
        &doc,
        &NoVideo,
        &FrameRequest::export(doc.main_comp.unwrap(), RATE.frame_to_time(3)),
    )
    .unwrap()
    .unwrap();
    assert_eq!(frame3, direct);

    // Inside the half-transparent blue solid only (top-left corner of it):
    // alpha about half, colour not darkened by premultiplication.
    let px = |x: u32, y: u32| {
        let i = ((y * frame3.width + x) * 4) as usize;
        <[u8; 4]>::try_from(&frame3.pixels[i..i + 4]).unwrap()
    };
    let [r, g, b, a] = px(20, 9);
    assert!((120..=136).contains(&a), "alpha {a}");
    assert!(b > 200 && r < 60 && g < 90, "straight colour {r},{g},{b}");
    // Outside everything: fully transparent.
    assert_eq!(px(1, 1)[3], 0);

    common::compare("export_png_frame3", &frame3);
}

#[test]
fn a_cancelled_job_leaves_only_complete_files_and_reports_progress() {
    let Some(gpu) = common::gpu() else { return };
    let mut doc = scene();
    let comp = doc.main_comp.unwrap();
    let mut c = (**doc.comps.get(&comp).unwrap()).clone();
    c.duration = RATE.frame_to_time(2000);
    Arc::make_mut(&mut doc.comps).insert(comp, Arc::new(c));
    let dir = tempfile::tempdir().unwrap();
    let notified = Arc::new(AtomicU64::new(0));
    let n = notified.clone();
    let job = ExportJob::start(
        export_gpu(&gpu),
        Arc::new(doc.clone()),
        None,
        &request(&doc, dir.path()),
        Some(Arc::new(move || {
            n.fetch_add(1, Ordering::AcqRel);
        })),
    )
    .unwrap();
    assert_eq!(job.progress().1, 2000);
    while job.progress().0 < 3 {
        std::thread::yield_now();
    }
    job.cancel();
    let first: PathBuf = job.first_file().to_path_buf();
    let summary = job.wait().unwrap();
    assert!(summary.cancelled);
    assert!(summary.frames >= 3 && summary.frames < 2000);
    // One notification per written frame, plus one at the end.
    assert_eq!(notified.load(Ordering::Acquire), summary.frames + 1);
    let out = files(dir.path());
    assert_eq!(out.len() as u64, summary.frames, "no partial files");
    assert_eq!(first, dir.path().join("frame_0000.png"));
    for (_, bytes) in out {
        assert_eq!(decode(&bytes).width, 96);
    }
}

#[test]
fn a_scaled_export_is_smaller_and_overwrite_protection_holds() {
    let Some(gpu) = common::gpu() else { return };
    let doc = scene();
    let dir = tempfile::tempdir().unwrap();
    let mut r = request(&doc, dir.path());
    r.size = SizeChoice::Percent(50.0);
    r.range = RangeChoice::Custom { first: 2, last: 3 };
    let start = || {
        ExportJob::start(export_gpu(&gpu), Arc::new(doc.clone()), None, &r, None)
            .map(ExportJob::wait)
    };
    let s = start().unwrap().unwrap();
    assert_eq!(s.frames, 2);
    let out = files(dir.path());
    assert_eq!(decode(&out[0].1).width, 48);
    // Running it again would replace those files.
    let e = start().unwrap_err();
    assert!(e.to_string().contains("would be replaced"), "{e}");
}
