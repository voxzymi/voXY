#![allow(clippy::unwrap_used, clippy::many_single_char_names)]

use std::collections::HashSet;
use std::sync::Condvar;

use voxy_core::command::{AddSolidLayer, Command};
use voxy_core::{Asset, AssetKind, CompId, CompSettings, LinearRgba};

use super::*;
use crate::key::{SizeBucket, ThumbTime};

/// Renders a flat picture whose colour depends on the spec; records the
/// order of renders; can fail chosen specs, block until released, or mark
/// results approximate.
#[derive(Default)]
struct Fake {
    log: Mutex<Vec<ThumbSpec>>,
    fail: Mutex<HashSet<ThumbSpec>>,
    approximate: AtomicBool,
    blocking: AtomicBool,
    gate: Mutex<bool>,
    gate_cv: Condvar,
    saw_cancel: AtomicBool,
}

impl Fake {
    fn renders(&self) -> Vec<ThumbSpec> {
        lock(&self.log).clone()
    }

    fn release(&self) {
        *lock(&self.gate) = true;
        self.gate_cv.notify_all();
    }

    fn wait_started(&self, n: usize) {
        let deadline = Instant::now() + Duration::from_secs(10);
        while lock(&self.log).len() < n {
            assert!(Instant::now() < deadline, "render did not start");
            std::thread::sleep(Duration::from_millis(2));
        }
    }
}

impl ThumbRenderer for Fake {
    fn render(&self, r: &RenderRequest<'_>) -> Result<Rendered, RenderFailure> {
        lock(&self.log).push(r.spec);
        if self.blocking.load(Ordering::Relaxed) {
            let mut open = lock(&self.gate);
            while !*open && !r.cancel.is_cancelled() {
                open = self
                    .gate_cv
                    .wait_timeout(open, Duration::from_millis(5))
                    .unwrap()
                    .0;
            }
        }
        if r.cancel.is_cancelled() {
            self.saw_cancel.store(true, Ordering::Relaxed);
            return Err(RenderFailure::Cancelled);
        }
        if lock(&self.fail).contains(&r.spec) {
            return Err(RenderFailure::Failed("cannot decode".into()));
        }
        let (w, h) = r.spec.size.fit(16, 9);
        let shade = (r.time.flicks() % 251) as u8;
        Ok(Rendered {
            thumb: Thumb {
                width: w,
                height: h,
                pixels: [shade, 10, 20, 255].repeat((w * h) as usize),
                approximate: self.approximate.load(Ordering::Relaxed),
            },
            cacheable: true,
        })
    }
}

fn prefs(workers: usize) -> ThumbPrefs {
    ThumbPrefs {
        workers,
        cache_dir: None,
        ..ThumbPrefs::default()
    }
}

fn service(fake: &Arc<Fake>, prefs: ThumbPrefs) -> ThumbService {
    ThumbService::new(fake.clone(), prefs, || {})
}

/// A document with `n` compositions.
fn doc(n: usize) -> (Arc<Document>, Vec<CompId>) {
    let mut doc = Document::with_comp(
        "Demo",
        CompSettings {
            width: 32,
            height: 18,
            ..CompSettings::default()
        },
    );
    let mut ids = vec![doc.main_comp.unwrap()];
    for _ in 1..n {
        ids.push(doc.add_comp(CompSettings {
            width: 32,
            height: 18,
            ..CompSettings::default()
        }));
    }
    (Arc::new(doc), ids)
}

fn spec(id: CompId) -> ThumbSpec {
    ThumbSpec::poster(ThumbSource::Comp(id), SizeBucket::Small)
}

fn view(doc: &Arc<Document>, revision: u64) -> DocView<'_> {
    DocView {
        doc,
        revision,
        project_dir: None,
    }
}

fn visible(specs: &[ThumbSpec]) -> Vec<(ThumbSpec, Priority)> {
    specs.iter().map(|s| (*s, Priority::Visible)).collect()
}

#[test]
fn priority_order_then_reading_order() {
    let fake = Arc::new(Fake::default());
    let mut s = service(&fake, prefs(0));
    let (doc, ids) = doc(4);
    let [a, b, c, d] = [0, 1, 2, 3].map(|i| spec(ids[i]));
    s.want(
        view(&doc, 1),
        &[
            (a, Priority::Visible),
            (b, Priority::Hover),
            (c, Priority::Prefetch),
            (d, Priority::Visible),
        ],
    );
    assert_eq!(s.queued(), 4);
    assert_eq!(s.process_queued(), 4);
    assert_eq!(fake.renders(), vec![b, a, d, c]);
}

#[test]
fn pending_then_ready_with_upload_cap() {
    let fake = Arc::new(Fake::default());
    let mut s = service(&fake, prefs(0));
    let (doc, ids) = doc(20);
    let specs: Vec<_> = ids.iter().map(|&i| spec(i)).collect();
    s.want(view(&doc, 1), &visible(&specs));
    assert!(matches!(s.get(&specs[0]), ThumbState::Pending));
    s.process_queued();
    assert_eq!(s.poll(8).len(), 8);
    assert_eq!(s.poll(8).len(), 8);
    assert_eq!(s.poll(8).len(), 4);
    assert_eq!(s.poll(8).len(), 0);
    for sp in &specs {
        let ThumbState::Ready(t) = s.get(sp) else {
            panic!("not ready")
        };
        assert_eq!((t.width, t.height), (96, 54));
    }
    assert!(s.memory_used() > 0);
}

#[test]
fn in_flight_requests_are_deduplicated() {
    let fake = Arc::new(Fake::default());
    let mut s = service(&fake, prefs(0));
    let (doc, ids) = doc(1);
    let a = spec(ids[0]);
    s.want(
        view(&doc, 1),
        &[(a, Priority::Visible), (a, Priority::Hover)],
    );
    s.want(view(&doc, 1), &visible(&[a]));
    s.want(view(&doc, 1), &visible(&[a]));
    assert_eq!(s.queued(), 1);
    s.process_queued();
    s.poll(8);
    // Up to date: nothing more to do.
    s.want(view(&doc, 1), &visible(&[a]));
    assert_eq!(s.queued(), 0);
    assert_eq!(fake.renders().len(), 1);
}

#[test]
fn queued_items_that_leave_the_view_are_dropped() {
    let fake = Arc::new(Fake::default());
    let mut s = service(&fake, prefs(0));
    let (doc, ids) = doc(3);
    let [a, b, c] = [0, 1, 2].map(|i| spec(ids[i]));
    s.want(view(&doc, 1), &visible(&[a, b, c]));
    s.want(view(&doc, 1), &visible(&[b]));
    assert_eq!(s.queued(), 1);
    s.process_queued();
    assert_eq!(fake.renders(), vec![b]);
    s.poll(8);
    assert!(matches!(s.get(&a), ThumbState::Pending));
}

#[test]
fn running_job_is_cancelled_when_it_leaves_the_view() {
    let fake = Arc::new(Fake::default());
    fake.blocking.store(true, Ordering::Relaxed);
    let mut s = service(&fake, prefs(1));
    let (doc, ids) = doc(2);
    let [a, b] = [0, 1].map(|i| spec(ids[i]));
    s.want(view(&doc, 1), &visible(&[a]));
    fake.wait_started(1);
    s.want(view(&doc, 1), &visible(&[b]));
    fake.wait_started(2);
    fake.release();
    let deadline = Instant::now() + Duration::from_secs(10);
    while !matches!(s.get(&b), ThumbState::Ready(_)) {
        assert!(Instant::now() < deadline, "b never finished");
        s.poll(8);
        std::thread::sleep(Duration::from_millis(2));
    }
    assert!(fake.saw_cancel.load(Ordering::Relaxed));
    assert!(matches!(s.get(&a), ThumbState::Pending));
    assert_eq!(s.stats().cancelled, 1);
}

#[test]
fn composition_edits_are_debounced_and_show_stale() {
    let fake = Arc::new(Fake::default());
    let mut s = service(&fake, prefs(0));
    let (doc, ids) = doc(1);
    let a = spec(ids[0]);
    let t0 = Instant::now();
    s.want_at(t0, view(&doc, 1), &visible(&[a]));
    s.process_queued();
    s.poll(8);
    assert!(matches!(s.get(&a), ThumbState::Ready(_)));

    let mut edited = (*doc).clone();
    AddSolidLayer {
        comp: ids[0],
        name: None,
        color: LinearRgba::WHITE,
        index: 0,
    }
    .apply(&mut edited)
    .unwrap();
    let edited = Arc::new(edited);
    // Revision 2 first seen: wait.
    s.want_at(t0, view(&edited, 2), &visible(&[a]));
    assert_eq!(s.queued(), 0);
    assert!(matches!(s.get(&a), ThumbState::Stale(_)));
    s.want_at(
        t0 + Duration::from_millis(100),
        view(&edited, 2),
        &visible(&[a]),
    );
    assert_eq!(s.queued(), 0);
    // Another edit restarts the wait.
    s.want_at(
        t0 + Duration::from_millis(250),
        view(&edited, 3),
        &visible(&[a]),
    );
    s.want_at(
        t0 + Duration::from_millis(400),
        view(&edited, 3),
        &visible(&[a]),
    );
    assert_eq!(s.queued(), 0);
    s.want_at(
        t0 + Duration::from_millis(600),
        view(&edited, 3),
        &visible(&[a]),
    );
    assert_eq!(s.queued(), 1);
    s.process_queued();
    s.poll(8);
    assert!(matches!(s.get(&a), ThumbState::Ready(_)));
    assert_eq!(fake.renders().len(), 2);
}

#[test]
fn queue_is_bounded_keeping_the_most_urgent() {
    let fake = Arc::new(Fake::default());
    let mut s = service(
        &fake,
        ThumbPrefs {
            queue_limit: 4,
            ..prefs(0)
        },
    );
    let (doc, ids) = doc(10);
    let specs: Vec<_> = ids.iter().map(|&i| spec(i)).collect();
    let mut req = visible(&specs);
    req[9].1 = Priority::Hover;
    s.want(view(&doc, 1), &req);
    assert_eq!(s.queued(), 4);
    assert_eq!(s.stats().dropped, 6);
    s.process_queued();
    assert_eq!(fake.renders(), vec![specs[9], specs[0], specs[1], specs[2]]);
    // Dropped items come back on the next frame.
    s.want(view(&doc, 1), &req);
    assert_eq!(s.queued(), 4);
}

#[test]
fn failures_are_remembered_until_retry_or_change() {
    let fake = Arc::new(Fake::default());
    let mut s = service(&fake, prefs(0));
    let (doc, ids) = doc(1);
    let a = spec(ids[0]);
    lock(&fake.fail).insert(a);
    s.want(view(&doc, 1), &visible(&[a]));
    s.process_queued();
    s.poll(8);
    let ThumbState::Failed(reason) = s.get(&a) else {
        panic!("expected a failure")
    };
    assert_eq!(reason, "cannot decode");
    s.want(view(&doc, 1), &visible(&[a]));
    assert_eq!(s.queued(), 0, "same revision: not retried");
    // A new revision with the same key: the negative cache answers.
    s.want(view(&doc, 2), &visible(&[a]));
    s.process_queued();
    s.poll(8);
    assert!(matches!(s.get(&a), ThumbState::Failed(_)));
    assert_eq!(fake.renders().len(), 1);
    // Retry renders again.
    lock(&fake.fail).clear();
    s.retry(&a);
    s.want(view(&doc, 2), &visible(&[a]));
    s.process_queued();
    s.poll(8);
    assert!(matches!(s.get(&a), ThumbState::Ready(_)));
    assert_eq!(fake.renders().len(), 2);
}

#[test]
fn missing_media_fails_without_rendering() {
    let fake = Arc::new(Fake::default());
    let mut s = service(&fake, prefs(0));
    let mut d = Document::with_comp("Demo", CompSettings::default());
    let id = d.add_asset(Asset::new(
        AssetKind::Image,
        "gone",
        "/definitely/not/here/x.png",
    ));
    let d = Arc::new(d);
    let a = ThumbSpec::poster(ThumbSource::Asset(id), SizeBucket::Small);
    s.want(view(&d, 1), &visible(&[a]));
    s.process_queued();
    s.poll(8);
    let ThumbState::Failed(reason) = s.get(&a) else {
        panic!("expected a failure")
    };
    assert!(reason.contains("missing"), "{reason}");
    assert_eq!(fake.renders(), Vec::<ThumbSpec>::new());
}

#[test]
fn disk_cache_serves_a_new_session_and_skips_approximate() {
    let dir = tempfile::tempdir().unwrap();
    let (doc, ids) = doc(2);
    let [a, b] = [0, 1].map(|i| spec(ids[i]));
    let disk_prefs = || ThumbPrefs {
        cache_dir: Some(dir.path().to_path_buf()),
        ..prefs(0)
    };
    {
        let fake = Arc::new(Fake::default());
        let mut s = service(&fake, disk_prefs());
        s.want(view(&doc, 1), &visible(&[a]));
        s.process_queued();
        fake.approximate.store(true, Ordering::Relaxed);
        s.want(view(&doc, 1), &visible(&[a, b]));
        s.process_queued();
        assert_eq!(fake.renders().len(), 2);
        assert!(s.disk_used().unwrap() > 0);
    }
    let fake = Arc::new(Fake::default());
    let mut s = service(&fake, disk_prefs());
    s.want(view(&doc, 7), &visible(&[a, b]));
    s.process_queued();
    s.poll(8);
    assert_eq!(fake.renders(), vec![b], "a from disk, b was approximate");
    assert_eq!(s.stats().disk_hits, 1);
    assert!(matches!(s.get(&a), ThumbState::Ready(_)));
}

#[test]
fn approximate_results_are_made_again_later() {
    let fake = Arc::new(Fake::default());
    fake.approximate.store(true, Ordering::Relaxed);
    let mut s = service(&fake, prefs(0));
    let (doc, ids) = doc(1);
    let a = spec(ids[0]);
    let t0 = Instant::now();
    s.want_at(t0, view(&doc, 1), &visible(&[a]));
    s.process_queued();
    let first = s.poll(8);
    assert!(first[0].1.approximate);
    fake.approximate.store(false, Ordering::Relaxed);
    s.want_at(t0 + Duration::from_secs(11), view(&doc, 1), &visible(&[a]));
    s.process_queued();
    let second = s.poll(8);
    assert!(!second[0].1.approximate);
    assert_eq!(fake.renders().len(), 2);
}

#[test]
fn changed_media_file_gives_a_new_key_and_undo_the_old_one() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("photo.png");
    std::fs::write(&path, b"pixels").unwrap();
    let mut d = Document::with_comp("Demo", CompSettings::default());
    let id = d.add_asset(Asset::new(AssetKind::Image, "photo", "photo.png"));
    let d = Arc::new(d);
    let fake = Arc::new(Fake::default());
    let mut s = service(&fake, prefs(0));
    let a = ThumbSpec::poster(ThumbSource::Asset(id), SizeBucket::Small);
    let v = DocView {
        doc: &d,
        revision: 1,
        project_dir: Some(dir.path()),
    };
    let original = std::fs::metadata(&path).unwrap().modified().unwrap();
    let t0 = Instant::now();
    s.want_at(t0, v, &visible(&[a]));
    s.process_queued();
    s.poll(8);
    assert_eq!(fake.renders().len(), 1);

    // Within the re-check interval nothing is looked at again.
    let set_mtime = |t: std::time::SystemTime| {
        std::fs::File::options()
            .write(true)
            .open(&path)
            .unwrap()
            .set_modified(t)
            .unwrap();
    };
    set_mtime(original + Duration::from_secs(5));
    s.want_at(t0 + Duration::from_secs(1), v, &visible(&[a]));
    assert_eq!(s.queued(), 0);

    // After it, the new mtime gives a new key: a new render.
    s.want_at(t0 + Duration::from_secs(11), v, &visible(&[a]));
    s.process_queued();
    assert_eq!(s.poll(8).len(), 1);
    assert_eq!(fake.renders().len(), 2);

    // Putting the old file back finds the old picture (memory hit).
    set_mtime(original);
    s.want_at(t0 + Duration::from_secs(22), v, &visible(&[a]));
    s.process_queued();
    assert_eq!(s.poll(8).len(), 1, "picture changed back");
    assert_eq!(fake.renders().len(), 2);
    assert!(s.stats().memory_hits >= 1);
}

#[test]
fn scrub_and_time_specs_are_separate_items() {
    let fake = Arc::new(Fake::default());
    let mut s = service(&fake, prefs(0));
    let (doc, ids) = doc(1);
    let base = spec(ids[0]);
    let specs: Vec<_> = (0..4)
        .map(|i| ThumbSpec {
            time: ThumbTime::Scrub(i),
            ..base
        })
        .collect();
    s.want(view(&doc, 1), &visible(&specs));
    s.process_queued();
    assert_eq!(s.poll(16).len(), 4);
}

#[test]
fn disabled_service_does_nothing() {
    let fake = Arc::new(Fake::default());
    let mut s = service(
        &fake,
        ThumbPrefs {
            enabled: false,
            ..prefs(2)
        },
    );
    let (doc, ids) = doc(1);
    s.want(view(&doc, 1), &visible(&[spec(ids[0])]));
    assert_eq!(s.queued(), 0);
    assert!(s.threads.is_empty());
}

#[test]
fn disabled_thumbnails_produce_no_work() {
    let dir = tempfile::tempdir().unwrap();
    let fake = Arc::new(Fake::default());
    let mut s = service(
        &fake,
        ThumbPrefs {
            enabled: false,
            cache_dir: Some(dir.path().to_path_buf()),
            workers: 2,
            ..ThumbPrefs::default()
        },
    );
    let (doc, ids) = doc(3);
    let specs: Vec<ThumbSpec> = ids.iter().map(|id| spec(*id)).collect();
    s.want(view(&doc, 1), &visible(&specs));
    assert_eq!(s.queued(), 0);
    assert_eq!(s.process_queued(), 0);
    assert_eq!(s.poll(8).len(), 0);
    assert!(matches!(s.get(&specs[0]), ThumbState::Pending));
    assert_eq!(s.threads.len(), 0, "no worker threads start");
    assert_eq!(fake.renders(), Vec::<ThumbSpec>::new());
    assert_eq!(s.stats(), ServiceStats::default());
    assert!(s.disk_used().is_none(), "the disk cache is never opened");
    assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 0);
}

#[test]
fn clear_empties_memory_and_disk_and_resets_stats() {
    let dir = tempfile::tempdir().unwrap();
    let fake = Arc::new(Fake::default());
    let mut s = service(
        &fake,
        ThumbPrefs {
            cache_dir: Some(dir.path().to_path_buf()),
            ..prefs(0)
        },
    );
    let (doc, ids) = doc(3);
    let specs: Vec<ThumbSpec> = ids.iter().map(|id| spec(*id)).collect();
    s.want(view(&doc, 1), &visible(&specs));
    s.process_queued();
    s.poll(8);
    assert_eq!(s.stats().renders, 3);
    assert!(s.memory_used() > 0);
    let on_disk = s.disk_usage();
    assert_eq!(on_disk.files, 3);
    assert_eq!(crate::disk::scan_usage(dir.path()), on_disk);
    assert!(matches!(s.get(&specs[0]), ThumbState::Ready(_)));

    // One more request waits in the queue when Clear is pressed.
    let t0 = Instant::now();
    s.want_at(t0, view(&doc, 2), &visible(&specs));
    s.want_at(t0 + Duration::from_secs(1), view(&doc, 2), &visible(&specs));
    assert!(s.queued() > 0);

    let removed = s.clear().unwrap();
    assert_eq!(removed, on_disk);
    assert_eq!(s.queued(), 0);
    assert_eq!(s.memory_used(), 0);
    assert_eq!(s.disk_used(), Some(0));
    assert_eq!(s.disk_usage(), CacheUsage::default());
    assert_eq!(crate::disk::scan_usage(dir.path()), CacheUsage::default());
    assert_eq!(s.stats(), ServiceStats::default());
    assert_eq!(s.poll(8).len(), 0);
    assert!(matches!(s.get(&specs[0]), ThumbState::Pending));

    // Everything is made again, from scratch (no memory or disk hit).
    s.want(view(&doc, 2), &visible(&specs));
    s.process_queued();
    s.poll(8);
    let st = s.stats();
    assert_eq!((st.renders, st.memory_hits, st.disk_hits), (3, 0, 0));
    assert!(matches!(s.get(&specs[1]), ThumbState::Ready(_)));
    assert_eq!(s.disk_usage().files, 3);
}

#[test]
fn clear_works_before_the_disk_cache_was_opened_and_with_the_disk_off() {
    let dir = tempfile::tempdir().unwrap();
    let (doc, ids) = doc(2);
    let specs: Vec<ThumbSpec> = ids.iter().map(|id| spec(*id)).collect();
    // A first session leaves files behind.
    {
        let fake = Arc::new(Fake::default());
        let mut s = service(
            &fake,
            ThumbPrefs {
                cache_dir: Some(dir.path().to_path_buf()),
                ..prefs(0)
            },
        );
        s.want(view(&doc, 1), &visible(&specs));
        s.process_queued();
    }
    assert_eq!(crate::disk::scan_usage(dir.path()).files, 2);
    // A second session has not touched the disk yet, and has it switched off.
    let fake = Arc::new(Fake::default());
    let mut s = service(
        &fake,
        ThumbPrefs {
            cache_dir: Some(dir.path().to_path_buf()),
            disk_bytes: 0,
            ..prefs(0)
        },
    );
    assert!(s.disk_used().is_none());
    assert_eq!(s.disk_usage().files, 2, "counted from the folder");
    assert_eq!(s.clear().unwrap().files, 2);
    assert_eq!(crate::disk::scan_usage(dir.path()).files, 0);
    // No cache folder at all is fine.
    let mut none = service(&fake, prefs(0));
    assert_eq!(none.clear().unwrap(), CacheUsage::default());
}
