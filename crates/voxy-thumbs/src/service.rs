//! The thumbnail service: declarative requests, priorities, cancellation,
//! worker threads and the two caches (design note §4, §5, §7).
//!
//! Each UI frame calls [`ThumbService::want`] with everything on screen, in
//! priority order. Anything not in the latest list is cancelled: queued jobs
//! are dropped and running ones see their [`CancelToken`] set. Finished
//! thumbnails arrive through [`ThumbService::poll`]; [`ThumbService::get`]
//! says what to draw for a spec right now.
//!
//! The service only reads the document (an `Arc` snapshot); it never edits
//! it and never goes through `History`.

use std::collections::{HashMap, HashSet, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, OnceLock, PoisonError};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use voxy_core::{Document, EffectTypeId, Time};

use crate::Thumb;
use crate::disk::{CacheUsage, DiskCache};
use crate::key::{FileStamp, KeyContext, PluginStamp, ThumbKey, ThumbSource, ThumbSpec, thumb_key};
use crate::memory::ByteLru;

/// Request priority, most urgent first (§4).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Priority {
    /// The hovered item's scrub positions.
    Hover,
    /// The Project panel's info header.
    InfoHeader,
    /// Tiles on screen, in reading order.
    Visible,
    /// About one screen below what is visible, when idle.
    Prefetch,
    /// Effect previews (C2's hover).
    EffectPreview,
}

/// Set when a job's result is no longer wanted. Renderers check it between
/// steps (before decoding, between decode steps, before rendering).
#[derive(Debug, Clone, Default)]
pub struct CancelToken(Arc<AtomicBool>);

impl CancelToken {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn cancel(&self) {
        self.0.store(true, Ordering::Relaxed);
    }

    pub fn is_cancelled(&self) -> bool {
        self.0.load(Ordering::Relaxed)
    }
}

/// One render job handed to a [`ThumbRenderer`].
#[derive(Debug)]
pub struct RenderRequest<'a> {
    pub spec: ThumbSpec,
    /// Composition time, or source time for footage.
    pub time: Time,
    /// The nearest keyframe is good enough (scrub positions).
    pub snap: bool,
    pub doc: &'a Document,
    /// Directory of the `.voxy` file, for relative asset paths.
    pub project_dir: Option<&'a Path>,
    pub cancel: &'a CancelToken,
}

/// A rendered thumbnail.
#[derive(Debug, Clone)]
pub struct Rendered {
    pub thumb: Thumb,
    /// May go to the disk cache. `false` for results that depend on
    /// something transient (missing media drawn as a placeholder).
    pub cacheable: bool,
}

/// Why a render produced nothing.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RenderFailure {
    /// The cancel token was set; nothing is remembered.
    Cancelled,
    /// The source cannot be thumbnailed (decode error, ...). Remembered for
    /// the key until the source changes or [`ThumbService::retry`].
    Failed(String),
}

/// Makes thumbnail pixels. The real one renders on the GPU
/// ([`crate::gpu::GpuThumbRenderer`]); tests use a fake.
pub trait ThumbRenderer: Send + Sync {
    fn render(&self, request: &RenderRequest<'_>) -> Result<Rendered, RenderFailure>;

    /// Version and binary stamp of the plugin behind `type_id`, for cache
    /// keys; `None` for built-in effects.
    fn plugin_stamp(&self, type_id: &EffectTypeId) -> Option<PluginStamp> {
        let _ = type_id;
        None
    }
}

/// Service settings. The `[thumbnails]` preferences of §12 convert into
/// these with [`crate::settings::ThumbSettings::to_prefs`].
#[derive(Debug, Clone, PartialEq)]
pub struct ThumbPrefs {
    pub enabled: bool,
    /// Memory cache bound in bytes of RGBA pixels.
    pub memory_bytes: u64,
    /// Disk cache bound in bytes; 0 = no disk cache.
    pub disk_bytes: u64,
    /// The `thumbnails` cache folder; `None` = no disk cache.
    pub cache_dir: Option<PathBuf>,
    /// Worker threads. 0 runs nothing in the background: the owner calls
    /// [`ThumbService::process_queued`] (tests, tools).
    pub workers: usize,
    /// At most this many queued jobs; lower-priority extras are dropped
    /// (they come back next frame if still visible).
    pub queue_limit: usize,
    /// A composition edited this recently is not re-rendered yet.
    pub debounce: Duration,
    /// Media files are checked for changes at most this often.
    pub restat: Duration,
    /// Hover scrub on video and composition tiles. Read by the Project
    /// panel glue, not by the service.
    pub hover_scrub: bool,
    /// Render OpenFX effects in thumbnails. Read by the glue that hands the
    /// renderer its OpenFX runtime (`GpuThumbRenderer::set_external`); when
    /// off it passes `None`.
    pub include_openfx: bool,
}

impl Default for ThumbPrefs {
    fn default() -> Self {
        ThumbPrefs {
            enabled: true,
            memory_bytes: 128 << 20,
            disk_bytes: 512 << 20,
            cache_dir: crate::disk::default_cache_dir(),
            workers: 2,
            queue_limit: 256,
            debounce: Duration::from_millis(300),
            restat: Duration::from_secs(10),
            hover_scrub: true,
            include_openfx: true,
        }
    }
}

/// What to draw for a spec.
#[derive(Debug, Clone)]
pub enum ThumbState {
    /// Up to date.
    Ready(Arc<Thumb>),
    /// An older picture while the new one is made: draw it (no flicker).
    Stale(Arc<Thumb>),
    /// Nothing yet: draw the placeholder icon.
    Pending,
    /// No thumbnail possible; the reason goes in the tooltip.
    Failed(String),
}

/// The document as the UI sees it this frame.
#[derive(Debug, Clone, Copy)]
pub struct DocView<'a> {
    pub doc: &'a Arc<Document>,
    /// `History::revision()`: changes on every edit, undo and redo.
    pub revision: u64,
    pub project_dir: Option<&'a Path>,
}

/// Counters, for tests and diagnostics.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct ServiceStats {
    pub renders: u64,
    pub memory_hits: u64,
    pub disk_hits: u64,
    pub cancelled: u64,
    pub failed: u64,
    /// Jobs dropped because the queue was full.
    pub dropped: u64,
}

#[derive(Debug, Default)]
struct Counters {
    renders: AtomicU64,
    memory_hits: AtomicU64,
    disk_hits: AtomicU64,
    cancelled: AtomicU64,
    failed: AtomicU64,
    dropped: AtomicU64,
}

fn bump(c: &AtomicU64) {
    c.fetch_add(1, Ordering::Relaxed);
}

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

struct Job {
    spec: ThumbSpec,
    ticket: u64,
    doc: Arc<Document>,
    project_dir: Option<PathBuf>,
    priority: Priority,
    order: usize,
    issued: Instant,
    cancel: CancelToken,
}

#[derive(Default)]
struct Queue {
    /// Sorted, most urgent first.
    jobs: Vec<Job>,
    shutdown: bool,
}

enum Outcome {
    Ready(ThumbKey, Arc<Thumb>),
    Failed(Option<ThumbKey>, String),
    Cancelled,
}

struct Done {
    spec: ThumbSpec,
    ticket: u64,
    outcome: Outcome,
}

struct Shared {
    queue: Mutex<Queue>,
    wake: Condvar,
    memory: Mutex<ByteLru<ThumbKey, Arc<Thumb>>>,
    /// Opened on first use, on a worker thread (the startup scan never runs
    /// on the UI thread).
    disk: OnceLock<Option<Mutex<DiskCache>>>,
    disk_dir: Option<PathBuf>,
    disk_bytes: u64,
    disk_error_logged: AtomicBool,
    /// Failures by key, so another spec or a later frame does not render a
    /// known failure again.
    negative: Mutex<HashMap<ThumbKey, String>>,
    /// Media file stamps and when they were taken.
    stamps: Mutex<HashMap<PathBuf, (Instant, Option<FileStamp>)>>,
    restat: Duration,
    results: Mutex<Vec<Done>>,
    renderer: Arc<dyn ThumbRenderer>,
    notify: Box<dyn Fn() + Send + Sync>,
    counters: Counters,
}

impl Shared {
    fn disk(&self) -> Option<&Mutex<DiskCache>> {
        self.disk
            .get_or_init(|| {
                let dir = self.disk_dir.as_ref()?;
                match DiskCache::open(dir, self.disk_bytes) {
                    Ok(cache) => cache.map(Mutex::new),
                    Err(e) => {
                        tracing::warn!(
                            "thumbnail disk cache unavailable ({}): {e}; memory only",
                            dir.display()
                        );
                        None
                    }
                }
            })
            .as_ref()
    }

    fn stamp(&self, path: &Path, now: Instant) -> Option<FileStamp> {
        let mut stamps = lock(&self.stamps);
        if let Some((taken, stamp)) = stamps.get(path)
            && now.saturating_duration_since(*taken) < self.restat
            && *taken <= now
        {
            return *stamp;
        }
        let stamp = FileStamp::of(path);
        stamps.insert(path.to_path_buf(), (now, stamp));
        stamp
    }

    fn process(&self, job: &Job) -> Outcome {
        if job.cancel.is_cancelled() {
            return Outcome::Cancelled;
        }
        let stamp = |p: &Path| self.stamp(p, job.issued);
        let plugin = |t: &EffectTypeId| self.renderer.plugin_stamp(t);
        let ctx = KeyContext {
            doc: &job.doc,
            project_dir: job.project_dir.as_deref(),
            stamp: &stamp,
            plugin: &plugin,
        };
        let resolved = match thumb_key(&job.spec, &ctx) {
            Ok(r) => r,
            Err(e) => return Outcome::Failed(None, e.to_string()),
        };
        let key = resolved.key;
        if let Some(reason) = lock(&self.negative).get(&key) {
            return Outcome::Failed(Some(key), reason.clone());
        }
        if let Some(t) = lock(&self.memory).get(&key)
            && !t.approximate
        {
            bump(&self.counters.memory_hits);
            return Outcome::Ready(key, t);
        }
        if job.cancel.is_cancelled() {
            return Outcome::Cancelled;
        }
        if let Some(disk) = self.disk()
            && let Some(t) = lock(disk).get(key)
        {
            bump(&self.counters.disk_hits);
            let t = Arc::new(t);
            lock(&self.memory).insert(key, t.clone());
            return Outcome::Ready(key, t);
        }
        if job.cancel.is_cancelled() {
            return Outcome::Cancelled;
        }
        bump(&self.counters.renders);
        let request = RenderRequest {
            spec: job.spec,
            time: resolved.time,
            snap: resolved.snap,
            doc: &job.doc,
            project_dir: job.project_dir.as_deref(),
            cancel: &job.cancel,
        };
        match self.renderer.render(&request) {
            Ok(r) => {
                let to_disk = r.cacheable && !r.thumb.approximate;
                let thumb = Arc::new(r.thumb);
                lock(&self.memory).insert(key, thumb.clone());
                if to_disk
                    && !job.cancel.is_cancelled()
                    && let Some(disk) = self.disk()
                    && let Err(e) = lock(disk).put(key, &thumb)
                    && !self.disk_error_logged.swap(true, Ordering::Relaxed)
                {
                    tracing::warn!("could not write the thumbnail cache: {e}; memory only");
                }
                Outcome::Ready(key, thumb)
            }
            Err(RenderFailure::Cancelled) => Outcome::Cancelled,
            Err(RenderFailure::Failed(reason)) => {
                lock(&self.negative).insert(key, reason.clone());
                Outcome::Failed(Some(key), reason)
            }
        }
    }

    fn finish(&self, job: &Job, outcome: Outcome) {
        match &outcome {
            Outcome::Cancelled => bump(&self.counters.cancelled),
            Outcome::Failed(..) => bump(&self.counters.failed),
            Outcome::Ready(..) => {}
        }
        lock(&self.results).push(Done {
            spec: job.spec,
            ticket: job.ticket,
            outcome,
        });
        (self.notify)();
    }

    fn run_worker(&self) {
        loop {
            let job = {
                let mut q = lock(&self.queue);
                loop {
                    if q.shutdown {
                        return;
                    }
                    if !q.jobs.is_empty() {
                        break q.jobs.remove(0);
                    }
                    q = self.wake.wait(q).unwrap_or_else(PoisonError::into_inner);
                }
            };
            let outcome = self.process(&job);
            self.finish(&job, outcome);
        }
    }
}

#[derive(Debug, Clone, Copy)]
struct Shown {
    key: ThumbKey,
    revision: u64,
    epoch: u64,
    approximate: bool,
}

#[derive(Debug, Clone)]
struct Inflight {
    ticket: u64,
    revision: u64,
    epoch: u64,
    cancel: CancelToken,
}

#[derive(Debug, Clone)]
struct Failure {
    revision: u64,
    key: Option<ThumbKey>,
    reason: String,
}

#[derive(Debug, Default)]
struct Slot {
    shown: Option<Shown>,
    inflight: Option<Inflight>,
    failed: Option<Failure>,
    /// For debounce: the newest revision seen and since when.
    seen_revision: Option<(u64, Instant)>,
}

/// Slots kept for items not on screen, before the oldest are forgotten.
const MAX_IDLE_SLOTS: usize = 4096;

/// The thumbnail service. Owned by the UI thread.
pub struct ThumbService {
    shared: Arc<Shared>,
    prefs: ThumbPrefs,
    slots: HashMap<ThumbSpec, Slot>,
    ready: VecDeque<(ThumbSpec, Arc<Thumb>)>,
    revision: u64,
    next_ticket: u64,
    start: Instant,
    threads: Vec<JoinHandle<()>>,
}

impl std::fmt::Debug for ThumbService {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ThumbService")
            .field("prefs", &self.prefs)
            .field("slots", &self.slots.len())
            .field("threads", &self.threads.len())
            .finish_non_exhaustive()
    }
}

impl ThumbService {
    /// A service rendering with `renderer`. `notify` is called from worker
    /// threads when results land (the UI's `request_repaint`). Threads start
    /// on the first [`want`](Self::want).
    pub fn new(
        renderer: Arc<dyn ThumbRenderer>,
        prefs: ThumbPrefs,
        notify: impl Fn() + Send + Sync + 'static,
    ) -> Self {
        let disk_bytes = if prefs.cache_dir.is_some() {
            prefs.disk_bytes
        } else {
            0
        };
        let shared = Arc::new(Shared {
            queue: Mutex::new(Queue::default()),
            wake: Condvar::new(),
            memory: Mutex::new(ByteLru::new(prefs.memory_bytes)),
            disk: OnceLock::new(),
            disk_dir: prefs.cache_dir.clone(),
            disk_bytes,
            disk_error_logged: AtomicBool::new(false),
            negative: Mutex::new(HashMap::new()),
            stamps: Mutex::new(HashMap::new()),
            restat: prefs.restat,
            results: Mutex::new(Vec::new()),
            renderer,
            notify: Box::new(notify),
            counters: Counters::default(),
        });
        ThumbService {
            shared,
            prefs,
            slots: HashMap::new(),
            ready: VecDeque::new(),
            revision: 0,
            next_ticket: 0,
            start: Instant::now(),
            threads: Vec::new(),
        }
    }

    pub fn prefs(&self) -> &ThumbPrefs {
        &self.prefs
    }

    fn ensure_workers(&mut self) {
        while self.threads.len() < self.prefs.workers {
            let shared = self.shared.clone();
            let name = format!("voxy-thumbs-{}", self.threads.len());
            match std::thread::Builder::new()
                .name(name)
                .spawn(move || shared.run_worker())
            {
                Ok(t) => self.threads.push(t),
                Err(e) => {
                    tracing::warn!("could not start a thumbnail worker: {e}");
                    break;
                }
            }
        }
    }

    /// Declares everything on screen this frame, most urgent first. Cheap:
    /// no I/O, no rendering.
    pub fn want(&mut self, view: DocView<'_>, requests: &[(ThumbSpec, Priority)]) {
        self.want_at(Instant::now(), view, requests);
    }

    /// [`want`](Self::want) at an explicit time (tests drive the clock).
    pub fn want_at(&mut self, now: Instant, view: DocView<'_>, requests: &[(ThumbSpec, Priority)]) {
        if !self.prefs.enabled {
            return;
        }
        self.ensure_workers();
        let revision = view.revision;
        self.revision = revision;
        let restat = self.prefs.restat.as_nanos().max(1);
        let epoch = (now.saturating_duration_since(self.start).as_nanos() / restat) as u64;
        let debounce = self.prefs.debounce;

        let mut live = HashSet::with_capacity(requests.len());
        let mut q = lock(&self.shared.queue);
        for (order, &(spec, priority)) in requests.iter().enumerate() {
            if !live.insert(spec) {
                continue;
            }
            let slot = self.slots.entry(spec).or_default();
            if let Some(f) = &slot.failed {
                if f.revision == revision {
                    continue;
                }
                slot.failed = None;
            }
            if let Some(s) = slot.shown
                && s.revision == revision
                && s.epoch == epoch
                && lock(&self.shared.memory).contains(&s.key)
            {
                continue;
            }
            if let Some(inf) = &slot.inflight
                && inf.revision == revision
            {
                if let Some(job) = q.jobs.iter_mut().find(|j| j.ticket == inf.ticket) {
                    job.priority = priority;
                    job.order = order;
                }
                continue;
            }
            // Debounce composition edits that already have a picture.
            if matches!(spec.source, ThumbSource::Comp(_))
                && slot.shown.is_some_and(|s| s.revision != revision)
                && !debounce.is_zero()
            {
                match slot.seen_revision {
                    Some((r, since)) if r == revision => {
                        if now.saturating_duration_since(since) < debounce {
                            continue;
                        }
                    }
                    _ => {
                        slot.seen_revision = Some((revision, now));
                        continue;
                    }
                }
            }
            if let Some(old) = slot.inflight.take() {
                old.cancel.cancel();
                q.jobs.retain(|j| j.ticket != old.ticket);
            }
            self.next_ticket += 1;
            let cancel = CancelToken::new();
            slot.inflight = Some(Inflight {
                ticket: self.next_ticket,
                revision,
                epoch,
                cancel: cancel.clone(),
            });
            q.jobs.push(Job {
                spec,
                ticket: self.next_ticket,
                doc: view.doc.clone(),
                project_dir: view.project_dir.map(Path::to_path_buf),
                priority,
                order,
                issued: now,
                cancel,
            });
        }

        // Cancel everything that left the screen.
        for (spec, slot) in &mut self.slots {
            if !live.contains(spec)
                && let Some(inf) = slot.inflight.take()
            {
                inf.cancel.cancel();
            }
        }
        q.jobs
            .retain(|j| live.contains(&j.spec) && !j.cancel.is_cancelled());
        q.jobs.sort_by_key(|j| (j.priority, j.order));
        if q.jobs.len() > self.prefs.queue_limit {
            for job in q.jobs.drain(self.prefs.queue_limit..) {
                job.cancel.cancel();
                bump(&self.shared.counters.dropped);
                if let Some(slot) = self.slots.get_mut(&job.spec) {
                    slot.inflight = None;
                }
            }
        }
        let has_jobs = !q.jobs.is_empty();
        drop(q);
        if has_jobs {
            self.shared.wake.notify_all();
        }

        if self.slots.len() > MAX_IDLE_SLOTS + live.len() {
            self.slots
                .retain(|spec, slot| live.contains(spec) || slot.failed.is_some());
        }
    }

    /// Runs every queued job on the calling thread; returns how many ran.
    /// For `workers = 0` (tests, command-line tools).
    pub fn process_queued(&self) -> usize {
        let mut n = 0;
        loop {
            let job = {
                let mut q = lock(&self.shared.queue);
                if q.jobs.is_empty() {
                    break;
                }
                q.jobs.remove(0)
            };
            let outcome = self.shared.process(&job);
            self.shared.finish(&job, outcome);
            n += 1;
        }
        n
    }

    /// Number of jobs waiting (not running).
    pub fn queued(&self) -> usize {
        lock(&self.shared.queue).jobs.len()
    }

    /// Takes finished work into account and returns at most `max`
    /// thumbnails that became ready since the last call (the UI uploads
    /// them as textures; the rest come next frame).
    pub fn poll(&mut self, max: usize) -> Vec<(ThumbSpec, Arc<Thumb>)> {
        let done = std::mem::take(&mut *lock(&self.shared.results));
        for d in done {
            let Some(slot) = self.slots.get_mut(&d.spec) else {
                continue;
            };
            let Some(inf) = slot.inflight.as_ref().filter(|i| i.ticket == d.ticket) else {
                continue; // superseded
            };
            let (revision, epoch) = (inf.revision, inf.epoch);
            slot.inflight = None;
            match d.outcome {
                Outcome::Ready(key, thumb) => {
                    let changed = slot.shown.is_none_or(|s| s.key != key || s.approximate);
                    slot.shown = Some(Shown {
                        key,
                        revision,
                        epoch,
                        approximate: thumb.approximate,
                    });
                    slot.failed = None;
                    if changed || thumb.approximate {
                        self.ready.retain(|(s, _)| *s != d.spec);
                        self.ready.push_back((d.spec, thumb));
                    }
                }
                Outcome::Failed(key, reason) => {
                    slot.failed = Some(Failure {
                        revision,
                        key,
                        reason,
                    });
                }
                Outcome::Cancelled => {}
            }
        }
        let n = max.min(self.ready.len());
        self.ready.drain(..n).collect()
    }

    /// What to draw for `spec` now.
    pub fn get(&self, spec: &ThumbSpec) -> ThumbState {
        let Some(slot) = self.slots.get(spec) else {
            return ThumbState::Pending;
        };
        if let Some(f) = &slot.failed
            && f.revision == self.revision
        {
            return ThumbState::Failed(f.reason.clone());
        }
        if let Some(s) = slot.shown
            && let Some(t) = lock(&self.shared.memory).get(&s.key)
        {
            return if s.revision == self.revision {
                ThumbState::Ready(t)
            } else {
                ThumbState::Stale(t)
            };
        }
        ThumbState::Pending
    }

    /// Forgets a failure so the next [`want`](Self::want) tries again.
    pub fn retry(&mut self, spec: &ThumbSpec) {
        if let Some(f) = self.slots.get_mut(spec).and_then(|s| s.failed.take())
            && let Some(key) = f.key
        {
            lock(&self.shared.negative).remove(&key);
        }
    }

    /// Empties both caches: the memory LRU and the thumbnail files on disk
    /// (the folder is cleared even when the disk cache is off or was never
    /// opened this session). Queued and running jobs are cancelled, what was
    /// on screen is forgotten (the next [`want`](Self::want) makes it again)
    /// and the counters start from zero. Returns the files and bytes removed
    /// from disk. Meant for the Settings dialog, not for every frame.
    pub fn clear(&mut self) -> std::io::Result<CacheUsage> {
        {
            let mut q = lock(&self.shared.queue);
            for job in q.jobs.drain(..) {
                job.cancel.cancel();
            }
        }
        for slot in self.slots.values() {
            if let Some(inf) = &slot.inflight {
                inf.cancel.cancel();
            }
        }
        self.slots.clear();
        self.ready.clear();
        lock(&self.shared.results).clear();
        lock(&self.shared.memory).clear();
        lock(&self.shared.negative).clear();
        lock(&self.shared.stamps).clear();
        let c = &self.shared.counters;
        for a in [
            &c.renders,
            &c.memory_hits,
            &c.disk_hits,
            &c.cancelled,
            &c.failed,
            &c.dropped,
        ] {
            a.store(0, Ordering::Relaxed);
        }
        match self.shared.disk.get() {
            Some(Some(disk)) => lock(disk).clear(),
            _ => match &self.prefs.cache_dir {
                Some(dir) => crate::disk::clear_dir(dir),
                None => Ok(CacheUsage::default()),
            },
        }
    }

    /// What the thumbnail files on disk take: from the open cache when there
    /// is one, else by scanning the folder (so call it when a dialog opens,
    /// not every frame).
    pub fn disk_usage(&self) -> CacheUsage {
        match self.shared.disk.get() {
            Some(Some(disk)) => {
                let d = lock(disk);
                CacheUsage {
                    files: d.len() as u64,
                    bytes: d.used(),
                }
            }
            _ => self
                .prefs
                .cache_dir
                .as_deref()
                .map_or_default(crate::disk::scan_usage),
        }
    }

    /// Bytes held by the memory cache.
    pub fn memory_used(&self) -> u64 {
        lock(&self.shared.memory).used()
    }

    /// Bytes on disk, once the disk cache has been opened.
    pub fn disk_used(&self) -> Option<u64> {
        self.shared
            .disk
            .get()
            .and_then(Option::as_ref)
            .map(|d| lock(d).used())
    }

    pub fn stats(&self) -> ServiceStats {
        let c = &self.shared.counters;
        let l = |a: &AtomicU64| a.load(Ordering::Relaxed);
        ServiceStats {
            renders: l(&c.renders),
            memory_hits: l(&c.memory_hits),
            disk_hits: l(&c.disk_hits),
            cancelled: l(&c.cancelled),
            failed: l(&c.failed),
            dropped: l(&c.dropped),
        }
    }
}

impl Drop for ThumbService {
    fn drop(&mut self) {
        {
            let mut q = lock(&self.shared.queue);
            q.shutdown = true;
            for job in q.jobs.drain(..) {
                job.cancel.cancel();
            }
        }
        for slot in self.slots.values() {
            if let Some(inf) = &slot.inflight {
                inf.cancel.cancel();
            }
        }
        self.shared.wake.notify_all();
        for t in self.threads.drain(..) {
            let _ = t.join();
        }
    }
}

#[cfg(test)]
mod tests;
