# Design note: image thumbnails (C1)

**Status: proposal, waiting for the owner's approval. No feature code until
then (GATE).** Open questions with recommended answers are in §15.

Written against `main` (1d7fddb, after #10) **plus PR #11** (`claude/ug-browsing`,
U-G: List / Grid / Compact views, tile size 64–160 px, folder navigation,
hover info). #11 is not merged yet; the UI steps here (T5, T6) wait for it.

All standing rules apply: `voxy-core` has no GPU, FFmpeg or UI code; every
document change goes through `History` (thumbnails make none); "voXY" is
spelled that way; icons and wording are voXY's own.

## 0. What exists today

| Area | Today | Consequence |
|---|---|---|
| Grid view (#11) | `draw_tile` in `voxy-ui/src/project_panel.rs` paints a large icon and the name; tile edge is `ViewSettings.tile_size` (64–160, in `ui_state`). | A tile gets an image slot; the icon stays as placeholder. |
| Info header | 44 px painted icon; comment "thumbnails arrive with the preview renderer". `deferred.md` row "Project panel thumbnails". | Same service fills it. This note closes that deferred row. |
| Hover | Tooltip with location and audio (#11 step 7); "hover *image* preview needs the preview renderer". | Hover scrub (§6) replaces the still in the tile while hovered. |
| Renderer | `voxy_render::render_frame(compositor, device, queue, doc, video, FrameRequest)` renders any `CompId` to an `RgbaImage`; `RenderSettings { scale, effects }`; `Compositor` is `&mut` and holds GPU caches; `set_external` attaches OpenFX. | A thumbnail worker owns its **own** `Compositor` on the shared device. |
| Media | `voxy-media`: `VideoDecoder` (open, `plan`, `frame_at`, `step_toward`), `load_image`, `FrameCache`. The UI's `MediaPool` feeds the viewport. | Thumbnails open their **own** decoders; the playback decoders are never seeked by them. |
| Document | `SharedDocument = Arc<ArcSwap<Document>>`, `History::revision()` changes on every edit/undo/redo. | Workers read snapshots without locking the UI. |
| Fingerprint | `ContentHash { algo: "fnv1a64-sampled", size, digest }` computed in `voxy-ui/state.rs` (3 × sampled blocks). | Reused in the footage key, plus mtime (the sample can miss a middle edit). |

## 1. What is thumbnailed

| Source | Image | Time | Where shown |
|---|---|---|---|
| Still image footage | the image, fitted | — | Grid tile, info header, hover |
| Video footage | one decoded frame | poster time (§15 Q2); hover scrub positions | Grid tile, info header, hover scrub |
| Composition | full render through the normal pipeline | work-area start in the grid (Q3); the open tab's current time in the info header | Grid tile, info header, hover scrub |
| Effect preview | the effect with default parameters on a built-in sample image | fixed | Effects panel hover (hook used by C2) |
| Folder | no image; painted icon | — | unchanged |
| LUT, audio-only | painted icon | — | unchanged |

Missing media is never requested; the existing "missing" icon stays.

## 2. Where it lives

New crate **`voxy-thumbs`** (depends on `voxy-core`, `voxy-render`,
`voxy-media`, `image`, `crossbeam-channel`, `tracing`; **no egui**). It owns
keys, caches, scheduling, workers and the render path. `voxy-ui` owns only the
glue: turning finished `RgbaImage`s into egui textures and drawing them.
`voxy-core` gets nothing (it already exposes `Document`, `ContentHash`,
`revision()`; the service only reads).

Main types (names, not final signatures):

- `ThumbService::new(gpu: GpuHandle, prefs: ThumbPrefs, notify: Notify)`; `GpuHandle` = cloned `wgpu::Device` + `Queue` from eframe's render state (or `GpuContext::headless()` in tests).
- `ThumbSource { Asset(AssetId), Comp(CompId), Effect(EffectTypeId) }`, `ThumbSpec { source, time: ThumbTime, size: SizeBucket }`.
- `ThumbService::want(&mut self, doc: &SharedDocument, frame: &[(ThumbSpec, Priority)])`
- `ThumbService::get(&self, spec) -> ThumbState { Ready(Arc<Thumb>), Stale(Arc<Thumb>), Pending, Failed(reason) }`
- `ThumbService::poll(&mut self) -> Vec<(ThumbSpec, Arc<Thumb>)>` (finished since last frame).
- Trait `ThumbRenderer` (real: GPU; tests: a fake), so the scheduler is tested without a GPU.

## 3. How it uses the renderer

Everything goes through `render_frame`, so colour handling, working space,
LUTs, effects and nested comps match the viewport exactly.

- **Compositions:** `FrameRequest { comp, time, settings: RenderSettings::at_scale(s), alpha: Straight }` with `s` fitting the comp into the size bucket; `EffectsView::All` always.
- **Footage:** a **scratch `Document`** (never in `History`, never saved) with one composition the size of the bucket-fitted footage and one footage layer, built in `voxy-thumbs` from the asset record. One render path for all kinds; no second colour pipeline.
- **Effect previews:** a scratch document with the built-in sample image (original voXY art, procedural, checked into the crate as code, not a file) and one effect at defaults.
- **Video frames** for the render come from the service's own decoders through a `VideoFrames` closure that waits for the exact frame up to a time limit (2 s). On timeout the layer is skipped as the renderer already does (`pending_video`); the result is marked **approximate**, shown, kept in memory only, and retried later.
- **OpenFX:** the worker's compositor gets the same external runtime as the viewport (`set_external`). Comps with OpenFX render at the lowest priority (Q6).
- **Size buckets:** long edge 96, 192 or 320 physical px (tile 64–160 px × UI scale up to 2). A tile picks the smallest bucket ≥ its physical size and downsizes when painting.

## 4. Request, cancel, priority

Declarative and visible-only. Each UI frame calls `want()` with the full list
of what is on screen; anything not in the latest list is cancelled.

- **Priority** (high to low): hover scrub of the hovered item; info header; visible tiles in reading order; one screen of prefetch below (when idle); effect previews.
- **Queue:** one priority queue under a mutex + condvar; jobs carry a `generation` and a `CancelToken(Arc<AtomicBool>)`. A new `want()` bumps the generation; queued jobs from older generations not in the new list are dropped, running ones get their token set.
- **Cancel points:** before decode, between `step_toward` steps, before render, before disk write. A GPU render already submitted runs to the end (≤ a few ms at 320 px).
- **Debounce:** a comp whose `revision` changed is re-requested after 300 ms of no further change (dragging a slider does not flood). The old image stays shown as `Stale` until the new one arrives, so no flicker.
- **Bounds:** at most 256 queued jobs; extra low-priority jobs are dropped (they come back next frame if still visible).

## 5. Threads (nothing heavy on the UI thread)

- **1 render thread**: owns the `Compositor`; GPU submits + readback.
- **2 decode threads**: `load_image`, video seek/decode (software decode, small thread count per decoder).
- **1 disk thread**: cache reads, writes, eviction, startup size scan, `stat` checks.
- **UI thread**: only `want()` (cheap, no I/O), `poll()`, and texture upload of at most 8 new thumbnails per frame (the rest next frame). Workers call `notify` (egui `request_repaint`) when results land.
- Workers start lazily on first `want()` and stop with the service. Disabled in prefs = no threads.

## 6. Hover scrub (video and compositions)

- While the pointer is over a Grid tile of a video or comp, its x position maps to one of **16 positions** across the item's duration (Q5). The tile shows that position's thumbnail; while it is pending, the **nearest cached position** is shown (never an empty tile).
- On hover start, all 16 positions are queued at hover priority (the one under the pointer first, then outward). One decoder per hovered video is kept warm and closed 5 s after hover ends (at most 2 warm decoders).
- Scrub positions use the **nearest keyframe** (fast seek, `SeekPlan`); the poster frame is exact. A thin progress line at the tile bottom shows the position.
- Leaving the tile restores the poster. Scrub is off when the `hover_scrub` pref is off.

## 7. Memory cache

- LRU keyed by the full key (§8), bounded by **bytes** (RGBA8), default 128 MB (≈1,500 thumbs at 192 px). Holds `Arc<Thumb>` (pixels + "approximate" flag).
- egui textures: a texture map in `voxy-ui` follows the memory cache (evicted entries drop their `TextureHandle`), capped at 512 textures.
- Negative cache: failures are remembered per key with a reason and retried only after the source changes or on Retry.

## 8. Disk cache

- **Location** (shared by all projects): Linux `$XDG_CACHE_HOME/voXY/thumbnails` (else `~/.cache/…`), macOS `~/Library/Caches/voXY/thumbnails`, Windows `%LOCALAPPDATA%\voXY\Cache\thumbnails`. Computed like `prefs::config_dir_with` (env-injected, testable). A `v1/` subfolder: a format change starts a new folder and deletes the old one.
- **Files:** PNG, 8-bit sRGB, straight alpha, `<2 hex>/<32 hex>.png`; written to a temp file and renamed (atomic). A file that fails to decode is a miss and is deleted.
- **Key** = 128-bit hash (in-tree FNV-1a 128, Q8) of: key version; kind; size bucket; time (flicks, or scrub index); working space; and
  - footage: `ContentHash` (algo, size, digest) + file size + mtime (ns) + `frame_rate`; when an asset has no `ContentHash` yet, the resolved absolute path stands in for it (computing one is left to import, not to thumbnails);
  - composition: canonical bytes of the composition **and every composition it nests**, the fingerprint of every asset they use, and each effect's `(type id, version)` plus the OpenFX plugin's version and binary mtime;
  - effect preview: effect `(type id, version)` (+ plugin version/mtime) + sample-image version.
  - a renderer version constant in `voxy-render` (bumped when output changes, e.g. a shader fix).
- **Invalidation** is by key: a changed file (mtime/size/hash), an edit, an undo, a plugin update or a renderer bump gives a new key; old files age out. The comp key is recomputed only when `revision()` changed, and footage `stat` is re-checked at most once per 10 s per visible asset, on the disk thread.
- **Bound and eviction:** default 512 MB. The disk thread scans sizes at startup (background) and keeps a running total; after a write that crosses the bound it deletes oldest-accessed files until under 90%. A read hit touches the file's mtime (`File::set_modified`, std, no new dependency).
- **Not stored on disk:** approximate results, the info-header tab-time render (changes constantly), anything rendered with a failed effect.

## 9. UI: placeholders and updates

- Tile and info header: `Ready`/`Stale` → image fitted with letterboxing on the tile background; `Pending` → the existing painted icon (no spinner, no layout change); `Failed` → icon with a small warning badge, reason in the tooltip.
- Approximate thumbs get no badge (they are replaced when exact).
- Selection, rename, drag, favorites ★ and the missing state draw over the image exactly as over the icon today; the `row_interaction` / `row_drops` code is untouched.
- List and Compact views keep icons (Q9 alternative: a 16 px thumb in List later).

## 10. Determinism and goldens

- Thumbnails never touch `Document` or `History` (test: `revision()` unchanged after a burst of thumbnail work).
- They use their own `Compositor`, so no GPU cache, video slot or readback buffer is shared with the viewport or export.
- Export code is not changed. Existing goldens are unaffected. New test: an export frame rendered before and after heavy thumbnail activity is byte-identical (Linux lavapipe).
- Thumbnail pixels themselves are not golden-tested beyond a few small Linux-only goldens (comp, still, effect preview), since they are view-only.

## 11. Errors

| Case | Behaviour |
|---|---|
| Missing / offline media | Not requested; existing missing icon. Comp thumbs render with the renderer's missing-media placeholder and are not written to disk. |
| Decode error | `Failed(reason)`; negative-cached until the file changes. |
| OpenFX plugin fails, crashes or times out | Render continues as the renderer already does for that effect; thumb marked approximate (memory only); warning badge with the plugin name. Never blocks other jobs; per-job limit 2 s. |
| GPU device lost / no adapter | Service switches to disabled for the session, one status-bar line, icons everywhere. |
| Disk full / read-only cache dir | Memory cache only; one log line; no user dialog. |

## 12. Preferences

New `[thumbnails]` section in the global `preferences.toml` (U-E foundation,
defensive loading, defaults on bad values):
`enabled = true`, `hover_scrub = true`, `include_openfx = true`,
`memory_mb = 128` (32–1024), `disk_mb = 512` (0 = no disk cache, up to 8192).
Settings dialog: these controls, the current disk usage, and **Clear Thumbnail
Cache**. No change to `ui_state` (tile size already exists from #11).

## 13. Project format

**No impact.** Nothing is written to `.voxy` files; no version bump. A
user-chosen poster frame would need one and is out of scope.

## 14. Tests plan (headless; GPU tests run on Linux lavapipe only)

- Keys: stable across runs and across a save/reload; each input field changes the key; nested-comp edit changes the parent's key.
- Memory LRU: byte bound respected, eviction order.
- Disk: tempdir; bound and eviction to 90%; atomic write; corrupt PNG = miss + delete; `disk_mb = 0`; cache-dir resolution per OS (env-injected).
- Scheduler with the fake renderer: priority order, cancel of items that left the view, generation drop, debounce, queue bound, at most 8 uploads per frame.
- Invalidation: touching a file's mtime gives a new key; undo restores the old key (a disk hit).
- GPU (Linux only, `GpuContext::headless`): still, video poster (FFmpeg fixture), comp with a nested comp, effect preview; small goldens; export byte-identical with thumbnail activity; `revision()` unchanged.
- UI (`voxy-ui` headless tests, existing style): tile shows texture when `Ready`, icon when `Pending`, badge when `Failed`; prefs round-trip and clamp.
- Windows/macOS CI run all non-GPU tests.

## 15. Open questions for the owner (recommended answer in bold)

1. **Q1 Crate.** New crate `voxy-thumbs`, or a module inside `voxy-render`? **New crate**: keeps `voxy-render` focused, and caching/threads/disk are not rendering.
2. **Q2 Video poster frame.** First frame, or a bit in? **min(1 s, 10% of duration)** (first frames are often black); frame 0 for clips under 1 frame.
3. **Q3 Composition time.** Grid: **the work-area start** (frame 0 when no work area is set; disk-cached); info header: **the open tab's current time** (memory only), as `design-project-panel.md` already says.
4. **Q4 Disk cache size and place.** **512 MB, OS cache folder, shared across projects**, user-adjustable, with Clear.
5. **Q5 Hover scrub.** **16 positions, keyframe-snapped, cached in memory and on disk.** (Alternative: memory only, if disk churn worries you.)
6. **Q6 OpenFX in thumbnails.** **Yes, lowest priority, 2 s limit per job, pref to turn off.** Thumbs then match the viewport; a slow plugin cannot stall the grid.
7. **Q7 Effect previews.** **Built-in sample image (original art), rendered on hover only; the service API lands in C1, the Effects-panel hover lands with C2.**
8. **Q8 Hash.** **In-tree 128-bit FNV-1a, no new dependency** (keys are not adversarial; avoids a cargo-deny/licence-list change). Alternative: add `blake3`.
9. **Q9 List view.** **Icons only in List/Compact for now**; a small thumbnail in List rows can follow later.
10. **Q10 Order vs #11.** **Start T1–T4 (no UI) right after approval; T5 onward waits for #11 to merge** (task A2's gate).

## 16. Milestones (small PR steps; estimates are focused agent-days)

| Step | Content | Estimate |
|---|---|---|
| T1 | `voxy-thumbs` skeleton: keys, memory LRU, disk cache (location, PNG, atomic write, bound, eviction). No GPU. | 1 d |
| T2 | Scheduler: `want`/`get`/`poll`, priorities, cancel, debounce, workers, fake renderer tests. | 1 d |
| T3 | GPU path: scratch-doc stills, comps via `render_frame`, own `Compositor`; lavapipe goldens; export byte-identical test. | 1.5 d |
| T4 | Video posters: own decoders, exact-frame wait with timeout, approximate results; stat-based invalidation. | 1 d |
| T5 | UI: Grid tiles + info header show thumbnails; placeholders, badges, upload cap; device-lost fallback. (needs #11) | 1 d |
| T6 | Hover scrub: 16 positions, nearest-cached fallback, warm decoders. | 1 d |
| T7 | Preferences, Settings controls, usage + Clear; close the `deferred.md` row. | 0.5 d |
| T8 | Effect previews API + sample image (UI hook with C2). | 0.5–1 d |

Total about 7.5–8 days. Done = Grid shows real thumbnails, hover scrub for
video, disk cache bounded (T1–T7).

## 17. Risks

- **Shared GPU queue:** thumbnail submits compete with the viewport. Mitigation: one render thread, small sizes, pause thumbnail renders while playback runs.
- **Canonical comp bytes:** the key needs a stable serialization (no `HashMap` ordering). Mitigation: a dedicated key writer walking `BTreeMap`/ordered data, with the save/reload stability test.
- **Decoder cost:** many videos in view means many opens. Mitigation: posters come from disk on later sessions; decode threads bounded at 2; warm decoders capped.
- **OpenFX sandbox contention** with the viewport. Mitigation: lowest priority, time limit, pref.
- **GPU coverage:** GPU tests run on Linux lavapipe only; Windows/macOS GPU paths are covered by manual checks.
- **mtime granularity** (FAT: 2 s) and the sampled hash can miss a quick in-place edit; size + hash + mtime together make this unlikely; Retry clears it.
- **8-bit sRGB thumbnails** clip HDR values; acceptable for a preview.
