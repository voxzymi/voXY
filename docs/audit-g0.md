# G0: feature audit (report only)

Audited on `main` at `1d7fddb` (merge of PR #10), by reading code, tests and
docs. Nothing was built or run, and no code was changed. The owner chooses
the order of G1 to G6 (GATE).

Status words: **Exists-and-tested**, **Partial**, **Stub**, **Not present**.

## 1. Status table

| Area | Item | Status | Evidence (short) |
|---|---|---|---|
| Export | MP4 (H.264/H.265) | **Not present** | No encoder code anywhere. `ffmpeg-next` is used for decode only (`voxy-media` `video.rs`, `audio.rs`, `stream.rs`). |
| Export | GIF | **Not present** | No code. Also the `ffmpeg-next` `filter` feature (needed for `palettegen`/`paletteuse`) is not enabled in the root `Cargo.toml`. |
| Export | PNG sequence | **Not present** (parts exist) | No writer or loop. `voxy-render` `render_frame` + `FrameRequest::export` give straight-alpha RGBA8, and `image` has the `png` feature, so only the loop and file naming are missing. |
| Export | Export dialog, overrides, even-size check | **Not present** | No Export menu or action in `voxy-ui` (`menu.rs`, `actions.rs`); only "Export keymap". Listed in `deferred.md`. |
| Precomp audio mixing | | **Partial (building blocks only)** | Time mapping `Layer::child_time` is done and tested. Decode, `AudioClip`, `AudioEngine`, clock exist. No audio layer, no audio props, no mixer; the engine plays `Silence` (`voxy-ui` never calls `set_source`). |
| Parent backdrop | | **Not present** | Only "Unscheduled" in `deferred.md`. `parent_time_of` (`voxy-ui` `nav_time.rs`) and nested render exist. (`Backdrop` in `compositor.rs` is the blend-shader copy, unrelated.) |
| Viewport layer picking | hit testing | **Exists-and-tested** | `voxy-ui` `hit::pick`, `hit::layer_quad`, with unit tests (`picks_the_topmost_layer_under_the_point`, `an_adjustment_layer_is_not_picked`). Used only for effect drops (`effects_panel::viewport_effect_drop`). |
| Viewport layer picking | click-to-select, double-click, Alt-replace | **Not present** | `panels.rs::viewport_ui` adds the frame as a plain `egui::Image` with no click sense. Double-click on a precomp works only in the timeline (`timeline.rs` lines ~506 and ~635, `state.rs` ~555, tested). |
| Text layers | | **Not present** | No `LayerKind::Text`, no text model, no `parley`/`fontique` in any crate's dependencies (the workspace `Cargo.toml` declares `parley` but nothing uses it and it is not in `Cargo.lock`). `voxy-vector` is a 11-line stub that only re-exports vello's `wgpu`. |
| Layer masks | | **Not present** | No `Layer::masks`, no `Value::Path`, no mask node in the plan. Reserved slot is only a comment in `design-effects-ofx.md` (§3.1) and `plan.rs` header. |
| Track mattes | layer-level (`TrackMatte`) | **Not present** | No `Layer::matte`. |
| Track mattes | per-effect matte (`EffectMatte`) | **Exists-and-tested** (adjacent, not the G2 feature) | `voxy-core` `effect.rs` (`EffectMatte`, `MatteChannel`), `SetEffectMatte`, plan hashing in `plan.rs`, tests in `effect_commands.rs` and `effects_render.rs`. Limits where one effect applies only. |
| OFX plugin windows | native UI, interact suite | **Not present** | `docs/ofx-host.md`: "Overlays: no (interacts arrive in O-D)". No interact code in `voxy-ofx-host`. Deferred in `design-effects-ofx.md` §10. |

## 2. Per-area notes

### 2.1 Export (G1)

What the render path offers for reuse:

- `voxy_render::render_frame(compositor, device, queue, doc, video, &FrameRequest)`
  evaluates, plans and renders one frame to CPU memory (`RgbaImage`: RGBA8,
  sRGB-encoded, rows top to bottom, no padding). `FrameRequest::export` is
  already defined (full resolution, `OutputAlpha::Straight`) and used in
  tests. `RenderSettings` carries only `scale` and `effects`; export always
  uses defaults, so an override (resolution) never touches the document
  (`deferred.md`).
- Any `CompId` renders, so export of a nested comp or work area is the same
  call.
- Determinism: tests `rendering_is_deterministic` (golden.rs), `rendering_a_nested_scene_is_deterministic`
  (nested.rs) and the "deterministic across compositors" checks in
  `effects_render.rs` assert bit-identical bytes for a fresh and a reused
  `Compositor`. Design Q4 promises bit-identical on the same machine and
  driver, near-identical across GPUs. GPU tests run only on Linux
  (lavapipe), and skip silently when no GPU is available.
- Video input for export: the `VideoFrames` trait, and
  `VideoStream::frame_blocking` ("waits for the exact frame, for export and
  tests", `voxy-media` `stream.rs`).
- OFX sequence calls: `ExternalEffects::begin_sequence`/`end_sequence`
  exist and say "There is no video export yet; it will use the same calls"
  (`progress.md`).
- Time helpers: `FrameRate::frame_to_time`, `playback::frames_to_time`.

What is missing:

- Output is **8-bit RGBA only** (`OUTPUT_FORMAT = Rgba8Unorm`). 10-bit or
  16-bit PNG, or HDR, need a new readback format.
- Readback is synchronous per frame (`render_to_image` blocks on
  `read_buffer`). A usable exporter wants a small ring of readback buffers so
  GPU render, readback and encode overlap.
- RGBA to YUV conversion, colour range and matrix tagging (Rec.709), even
  dimension rule (Q5, `deferred.md`), progress, cancel, error reporting, a
  background thread (the compositor must be owned by that thread).
- Audio: nothing to put in the file (see 2.2).

FFmpeg usage today: **decode only.** `ffmpeg-next` with features `codec`,
`format`, `software-scaling`, `software-resampling` (root `Cargo.toml`).
`video.rs`, `audio.rs`, `stream.rs` open demuxers and decoders, with optional
hardware decode, resampling and `swscale`. There is no `encoder`, no muxer
output (`format::output`), no filter graph. `unsafe_code` is denied
workspace-wide, with narrow `#![allow(unsafe_code)]` modules for seeking FFI.

Sub-items:

- **PNG sequence**: smallest. The `image` crate (png feature, already a
  dependency of `voxy-media`) encodes. No new dependency. Best first
  milestone because it exercises the loop, naming, progress, cancel and the
  determinism check with no codec risk.
- **MP4**: needs the FFmpeg encoder API (`ffmpeg-next` `codec::encoder`,
  `format::output`), `h264_nvenc`, `h264_qsv`, `h264_amf`, `h264_videotoolbox`,
  `h264_mf` probing, then `libopenh264` fallback. Whether those encoders exist
  depends on the FFmpeg build voXY ships (LICENSING.md: LGPL, dynamic; CI uses
  BtbN's LGPL shared build on Windows, distro packages on Linux, Homebrew on
  macOS). Hardware encoders cannot be tested on CI runners.
- **GIF**: FFmpeg's native `gif` encoder plus `palettegen`/`paletteuse`
  filters need `libavfilter` and the `ffmpeg-next` `filter` feature
  (`libavfilter-dev` is already installed in the Linux CI job). Alternative:
  own median-cut quantiser in Rust (no filter feature, deterministic, no
  licence issue; `gifski` and `imagequant` are banned in `deny.toml`).

### 2.2 Precomp audio mixing (G4)

Exists:

- `Layer::child_time` is the single mapping for speed, loop and time remap
  (`voxy-core` `layer.rs`), tested; `nav_time.rs` has the inverse
  (`parent_time_of`) and ranges.
- `voxy-media` `audio.rs`: `AudioDecoder` (sample-exact seek, resampling to
  the engine rate as interleaved stereo `f32`), `AudioClip` (placed at an
  offset, gain). `playback.rs`: `AudioSource` trait, `AudioEngine`, master
  clock, feeder thread and ring (`rtrb`). Tests: `tests/audio_decode.rs`
  (`sequential_and_seek_are_sample_exact`, `resampling_keeps_timing`,
  `clip_on_the_timeline_plays_through_the_engine`), `tests/playback.rs`.
- `Asset::audio: Option<AudioInfo>` is recorded on assets.
- Audio crate: `cpal` (workspace dependency, feature `audio-device`).

Missing:

- `AssetKind` has only `Image`, `Video`, `Lut` ("Its audio is not used yet").
  No `Audio` asset kind or layer kind, no volume/pan properties, no
  `LayerFlags::audio_enabled` (`LayerFlags` is `visible`, `locked` only).
- No mixer: nothing walks the composition tree, sums sources, applies the
  mapping, or feeds `AudioEngine::set_source` (the UI plays `Silence`).
- Speed changes need a varispeed resampler (the decoder resamples at a fixed
  ratio). Time remap is non-linear, so it needs per-block ratios. Looping
  needs wrap handling at sample accuracy.
- Offline mixdown for export (G1) is the same mixer driven without a device.

### 2.3 Parent backdrop (G3, part 1)

Not present. `deferred.md` states the plan (design §7.5): a viewport pass
renders the parent comp at the mapped time under the child at 30% opacity and
outlines the child's bounds. Ready: nested rendering (`DrawSource::Comp`),
`Layer::child_time`, `nav_time::parent_time_of` (returns `None` for time
remap, loops, zero speed, so the backdrop must degrade gracefully),
`viewport::Slot` (`Main`, `Before`) already allows several textures per
viewport, and `render_frame` takes any `CompId`. Viewport only; export never
sees it.

### 2.4 Viewport layer picking and double-click (G3, part 2)

`hit::pick` is pure over `evaluate()` (topmost layer whose pixel rectangle
contains the point, skips adjustment layers) and is unit-tested. It tests the
layer rectangle, not alpha, and not masks. The screen to composition mapping
is `drops::view_to_comp`. What is missing is only the UI
glue: a click sense on the viewport image, selection on click,
double-click to open a precomp (reusing `EditorState`'s open-precomp action
and `precomp_double_click` preference), Alt-replace. Shift-click and marquee
are not implemented.

### 2.5 Text layers (G5)

Not present. `LayerKind` variants today (`voxy-core/src/layer.rs`):
`Solid`, `Image`, `Video`, `Precomp`, `Adjustment`, `Placeholder`. No `Shape`
(F-block), no `Text`, no `Group`, no `Audio`.

Dependencies: `parley = "0.11.1"` and `i_overlay` are declared in the
workspace `Cargo.toml` but used by no crate and absent from `Cargo.lock`.
`kurbo` and `skrifa` are in `Cargo.lock` only transitively (via vello). No
`fontique`, `swash`, `rustybuzz` or font asset kind. The only fonts in the
tree are egui's UI fonts (OFL, Ubuntu licence; LICENSING.md "Fonts").
`voxy-vector` is a stub; there is no vello scene building anywhere in
`voxy-render` (the compositor is wgpu pipelines and effect kernels). So the
first vector pass is needed by shapes (F3), masks and text alike.

### 2.6 Layer masks and track mattes (G2)

Model (`Layer` in `voxy-core/src/layer.rs`): fields are `id`, `name`, `kind`,
`in_point`, `out_point`, `start_offset`, `parent`, `transform`, `blend_mode`,
`effects`, `flags`, `foreign`. The design proposal (§3.1) lists
`matte: Option<TrackMatte>` and `masks: Vec<Mask>`, but neither was
implemented. `Value` has no `Path` variant (variants: Bool, Int, Scalar, Vec2,
Vec3, Color, Enum, String, Layer, Curve, Asset), so animated mask paths need
a new value type with vertex-wise interpolation (also needed by F2/F5 for
shapes).

Render: `plan.rs` (`RenderPlan`, `ChainPlan`, `DrawOp`, `EffectNode`) is a
chain of draws with per-layer effect nodes; the reserved slots are the
comments "layer masks: reserved slot" before the effect stack and "track
matte: reserved slot" after it (`design-effects-ofx.md` §3.1 order: source,
masks, effects, matte, transform, composite). Closest existing thing: the
effect matte (`EffectMatte`, alpha or luma, invert, `mix(in, fx(in), m)`),
which already renders another layer's coverage, and could be reused as the
building block for track mattes. Masks need rasterised path coverage, which
is vello (not wired up yet) or CPU rasterisation.

### 2.7 OFX plugin windows (G6)

Not present. The host is out-of-process (sandbox, `interprocess` + `postcard`
+ `memmap2`). Overlay interacts are declared unsupported. Magic Bullet Looks
(B1 in the queue) is a plugin the owner already tested that may need this (not verified here).
Native windows inside a sandbox process, and the OpenFX overlay interact suite
(OpenGL-style drawing into the host viewport), both need a new IPC protocol
(draw, pen and key events) on top of the existing one.

## 3. Sizes, risks, dependencies, licences

| Task | Size | Main risks | Depends on | New crates and licence notes |
|---|---|---|---|---|
| **G1** export | **L** (split: G1a PNG sequence + pipeline + dialog = M; G1b MP4 = M/L; G1c GIF = S/M) | Encoder availability differs per shipped FFmpeg build; hardware encoders untestable on CI; readback stalls without a buffer ring; 8-bit-only output; odd sizes; colour tagging (range, matrix); OFX plugins in sequential mode; patent licensing for H.264/HEVC is the distributor's job (LICENSING.md). | None for video-only. Audio track needs G4. | None for PNG. MP4 and GIF: more `ffmpeg-next` features (`filter` for GIF palette filters); OpenH264 is BSD-2 and only reachable through an FFmpeg configured with `libopenh264` (verify the Windows LGPL build has it, else ship it). kvazaar (BSD-3) same. `deny.toml` already bans `x264`, `x265`, `gifski`, `imagequant`; no change needed. A Rust `openh264` crate, if chosen instead, must pass `cargo deny`. |
| **G2** masks and track mattes | **L** (split: G2a track mattes = M; G2b masks + animated paths = L) | Touches the plan and compositor and every golden; new `Path` value, interpolation rules and a format bump (written only when used); mask feather needs blur; mask editing UI needs viewport interaction (G3) and the pen tool (F4). | G2a: none (reuse the effect-matte render code). G2b: path model and vello pass shared with shapes (F2, F3), so best after them. | None for G2a. G2b: vello and kurbo already present; `i_overlay` (MIT OR Apache-2.0, declared, not locked) only if boolean ops are used. |
| **G3** backdrop + picking | **S** (picking glue = S, backdrop = S/M) | Backdrop cost (a second full render per frame, needs a cache key `(comp, revision, time)`); inverse time mapping undefined for remap or loop; click-vs-gizmo conflicts; picking is rectangle-based, so it must be extended when shapes, text or masks arrive. | None. | None. |
| **G4** precomp audio mixing | **M/L** | Adds audio layers (new `LayerKind` or `AssetKind::Audio`, volume/pan, mute flags) and a format bump written only when used; varispeed resampling for speed and non-linear time remap; sample-accurate loops; real-time mixing off a document snapshot while editing; export mixdown needs the G1 muxer and an AAC encoder (FFmpeg native `aac`, LGPL). | Mixer and preview: none. Export audio: G1. | Preferably none (FFmpeg `swresample` is already enabled). A Rust resampler crate such as `rubato` (MIT) is an option, checked against `deny.toml`. |
| **G5** text layers | **L** (needs a design note and its GATE) | First vello scene pass in `voxy-render` (shared with F3); font availability differs per machine, so a project may render differently or fall back (needs font assets or a missing-font placeholder, and font licences when embedding); layout determinism across platforms; rich text and per-character animators are a model and UI project of their own; text editing UI in the viewport; format bump. | The vector pass from F3 (shapes) is the natural base. Masks (G2b) and picking (G3) interplay: text needs bounds in `hit::content_size`. | `parley` (Apache-2.0 OR MIT), `fontique`, `swash`/`skrifa` (MIT OR Apache-2.0), HarfBuzz-family shaping in Rust, ICU4X data (Unicode-3.0, already allowed in `deny.toml`). Everything must pass `cargo deny`. Fonts the user installs are not redistributed; fonts embedded in a project or shipped in voXY need their own licence review (LICENSING.md "Fonts"). |
| **G6** OFX plugin windows | **L** (design note and GATE; highest risk) | Cross-process native windows on three OSes; the OpenFX interact suite expects OpenGL overlay drawing in the host viewport while voXY uses wgpu (no GL context to share); sandbox IPC for events; focus and input routing with egui; per-plugin quirks. | New IPC messages in `voxy-ofx-host`; viewport event routing from G3 helps. | None new in principle; OpenFX headers are BSD-3 and already vendored. A GL or windowing crate would need a licence check. |

## 4. Recommended order

**G1, G3, G2, G4, G5, G6.**

1. **G1 export first.** It is the largest missing capability (nothing can
   leave the app today), the render path is ready (`render_frame`,
   `FrameRequest::export`, determinism tests), and it fixes the output
   contract (readback, even sizes, colour tagging) before more render
   features arrive. Every later feature (mattes, masks, text) then becomes
   exportable and gets a determinism check for free. Start with the PNG
   sequence (no new dependency), then MP4, then GIF.
2. **G3 viewport picking and backdrop second.** Small, independent and low
   risk. Click-to-select and double-click in the viewport are prerequisites
   for the editing UI of masks (G2b), text (G5) and OFX interacts (G6), so
   it is cheaper to land them before those.
3. **G2 masks and track mattes third.** They change the render graph, so they
   come after export exists to test through. Do track mattes (G2a) first
   because they reuse the effect-matte code; do masks (G2b) after the shape
   blocks (F2 to F4) so they share one path model, interpolation rules and
   vello pass instead of inventing two.
4. **G4 precomp audio mixing fourth.** It needs audio layers (new model and
   format bump) and its export half needs the G1 muxer. Preview mixing can
   land first.
5. **G5 text layers fifth.** The largest model and UI task. It reuses the
   vector pass from shapes, benefits from masks and mattes (matte by text is
   a common use), and needs picking bounds.
6. **G6 OFX plugin windows last.** Highest risk, blocks nothing, needs a
   design note and approval. Nothing else depends on it.

Owner decision: the order of G1 to G6 is the owner's choice (GATE). No G
task starts until the owner chooses.

## 5. Found along the way (not started)

- The workspace `Cargo.toml` declares `parley` and `i_overlay` but no crate
  uses them; they are not in `Cargo.lock`. Harmless, but the licence list in
  `docs/third-party-licenses.md` does not cover them until they are used.
- `docs/progress.md` row "Masks and mattes: None" is still accurate; the
  per-effect matte is the only matte code.
- If 16-bit or HDR export is wanted, that is a separate decision for G1: the
  compositor output is 8-bit only today.
