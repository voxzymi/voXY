# Progress: effects system and OpenFX hosting

Working branch: `claude/laughing-meitner-l06q1i`, started from `origin/main`
at `743b053` (merge of #3).

## Done

- **Step 0: repo sync and state report.** Local `main` fast-forwarded to
  `origin/main`. The working branch is at the same commit. State found:

  | Area | State |
  |---|---|
  | Shared property type | Exists: `voxy-core` `Property` / `PropertyDesc` (key, label, `ValueKind`, default, hard and soft range, `Unit`, animatable, spatial). `Value` covers Bool, Int, Scalar, Vec2, Vec3, Color, Enum, String. There is no layer-reference value. `Unit` covers None, Pixels, Degrees, Factor, Normalized, Seconds. |
  | Keyframes and easings | Exist: hold, linear, bézier and the five parametric easings (spring, bounce, oscillation, steps, stepped ramp), plus the graph editor and easing presets in `preferences.toml`. |
  | Effects | None. `Layer` has no effect stack, and there is no registry. `EffectId` is only mentioned in the design proposal. |
  | Blend modes | `BlendMode` has only `Normal`. The compositor uses fixed-function premultiplied "over". |
  | Masks and mattes | None in the model or the renderer. They are specced in `design-proposal.md` §3.1 and §4.2. |
  | Adjustment layers | No `LayerKind::Adjustment` yet. |
  | Render graph | `voxy-render::plan` is a chain of draws per composition. Nested compositions render offscreen with a content-hash key. There are no per-layer intermediate targets, no ROI, and no effect nodes. |
  | Working space | Exists: `WorkingSpace::{Linear, SrgbCompat}` per project. It is honoured by the plan and the compositor. |
  | `voxy-ofx-sys`, `voxy-ofx-host`, `voxy-ofx-sandbox` | Placeholder crates only, with no code and no dependencies. `third_party/openfx/` (the vendored headers) does not exist, and xtask has no `bindgen` command yet. |
  | Project format | 0.6.0. A file is written as 0.6.0 only when it uses parametric easings. |
  | CI | Linux x64, Windows x64, macOS arm64, macOS x64. GPU golden tests run on Linux (lavapipe). There are cargo-deny and license-list checks. |

- **Step 1: design note** `docs/design-effects-ofx.md`, approved with
  D1 to D8.
- **P-0: plugin research.** The shortlist in `docs/ofx-plugins.md` is
  approved (Q1 to Q4). The credits data file is `third_party/credits.toml`,
  and the README and LICENSING.md credit blocks (between the
  `credits:begin` and `credits:end` markers) are generated from it by
  `cargo xtask credits` (O-A). `docs/ofx-host.md` is
  started.

## Next, in order

1. E-A: the effect data model, the registry, commands and undo,
   placeholders for missing effects, format 0.7.0 only when used, and
   headless tests. It goes in small steps:
   1. **Done:** `Value::Layer`, `Value::Curve` (validated: 2 to 64 points,
      strictly increasing x, both in 0..=1, checked again on load) and
      `Value::Asset`. All three hold between keys. `AssetKind::Lut`
      moves to E-D group 2 together with the LUT effect, because it
      touches import and the Project panel.
   2. **Done:** `EffectId`, `EffectInstance` (`voxy_core::effect`),
      `Layer::effects`, and editable effect parameters in
      `Layer::properties()`.
      - Placeholders: an effect that cannot be read keeps its JSON
        verbatim, and its parameter IDs stay reserved.
      - Validation covers effect IDs and parameter keys.
   2b. **Done:** format 0.7.0, written only when a layer has effects,
       pulled forward so that no build ever saves effects under an older
       version number. It is documented in `docs/voxy-format.md`. Blend
       modes and adjustment layers join the 0.7.0 rule when they are added
       (D7).
   3. **Done:** the registry (`voxy_core::registry`: type and version
      lookup, validation of definitions, instantiation at defaults) and the
      group 1 built-in schemas. Group 1 is gaussian, box and directional
      blur, brightness/contrast, exposure (linear light), invert, tint, and
      hue/saturation/lightness. Enum parameters clamp to their choices.
   4. **Done:** the 17 `BlendMode` variants and `LayerKind::Adjustment`,
      model only: both are saved and loaded, and both write format 0.7.0
      (D7). The renderer still composites every mode as Normal until E-B,
      and draws nothing for adjustment layers until E-D. No UI sets either
      yet.
   5. **Done:** the commands (`voxy_core::command`), each one undo step:
      - `AddEffect`, `RemoveEffects`, `MoveEffect` and `DuplicateEffects`;
      - `SetEffectsEnabled`, `RenameEffect` and `SetEffectMatte` (the matte
        must be another layer in the same composition);
      - `PasteEffects`, onto several layers at once. Copies get new IDs,
        and references that leave the composition are cleared and
        reported;
      - `SetBlendMode` and `AddAdjustmentLayer`.

      Deleting layers (directly, or by removing their source) clears
      mattes and layer references to them. Copied layers (Duplicate
      Composition, Unprecompose) renumber their effects, including IDs
      inside a placeholder's preserved JSON, and remap references to the
      copies. Precompose clears references that would cross compositions.
   6. **Done:** loading resolves effects against the registry
      (`registry::resolve_effects`, `persist::from_json_resolved` with load
      warnings; plain `from_json` uses the built-ins). It fills in missing
      parameters, resets damaged values with a warning, keeps unknown
      types, newer versions or unknown parameters as placeholders, and
      restores placeholders once their definition is installed.
      - Fixed: a placeholder made from a loaded effect widened f32 colours
        to f64 digits. It is now built through text, so values stay
        exactly as in the file.
      - Migration of older built-in versions arrives with the first
        version 2 of a built-in; all are version 1 now.
   7. **Done:** the undo proptest (`tests/history_props.rs`) now mixes random
      effect-stack edits (add, remove, move, duplicate, enable, rename,
      matte, keyframed parameter edits, paste, blend mode, adjustment
      layers) with every existing layer, pool and precomp edit. Full undo
      restores the document exactly, save and load are lossless, and IDs
      are never reused. Run with 5000 cases locally.

   **E-A complete.** `cargo clippy -D warnings` is clean and all 565
   workspace tests pass on Linux.
2. E-B: the render-graph integration and group 1.
   1. The per-layer chain, in three slices:
      - 1a **done:** `EvaluatedLayer::effects` holds the enabled,
        non-placeholder effects with parameters at the frame time, plus an
        exact frame number for seeds. Placeholders are counted in
        `missing_effects`.
      - 1b **done:** `voxy_render::kernels` holds the CPU-side rules of
        each kernel (RoD and ROI, pure `f64`). The plan wraps layers with
        supported effects in `DrawSource::Chain` (source at full opacity,
        layer opacity after the effects). Chain content keys hash the
        source, every effect's type, version and evaluated parameters as
        exact bits, the scale and the working space, but not placement,
        and the frame only for seeded kernels. Effects without a kernel,
        and placeholders, pass through and are counted in the render
        report. The compositor still passes chains through.
        - Refinement of design §1.3: region rules live with the kernels in
          `voxy-render` (still GPU-free), because images and video know
          their size only when decoded.
      - 1c **done:** the compositor runs chains (`compositor/chain.rs`).
        The source is rendered into a layer-local buffer covering the
        chain's RoD at the preview scale (reduced, with a warning, if it
        would not fit the GPU). Effects run as full-buffer passes,
        ping-ponging between two textures. Results are cached by content
        key (512 MiB budget, LRU) and drawn through the layer's transform.
        - First kernel: invert, with goldens `effect_invert_linear` and
          `effect_invert_srgb_compat`.
        - Tests: inverting twice, a fully blended effect and a disabled
          effect all match the plain layer exactly. Static chains render
          once, moving a layer reuses them, and parameter and resolution
          changes re-render.
        - Fixed while testing: frames are zeroed for unseeded kernels, so
          static chains hit the cache.
        - The golden harness helpers moved to `tests/common/mod.rs`; the
          existing goldens are unchanged.
        - `docs/effects.md` started.
   2. **Done:** the blend modes. Normal keeps fixed-function "over", so
      existing goldens are unchanged. Any other mode copies the target
      into a backdrop texture and draws through `shaders/blend.wgsl`.
      - CPU reference in `voxy_render::blend`, with hand-computed values.
      - GPU test: 17 modes × 5 colour pairs × 2 working spaces, within
        2/255 (1/255 observed).
      - Golden `blend_modes`.
      - The draw's blend mode is part of the plan key.
   3. **Done:** the blurs. Gaussian and box share `convolve.wgsl`
      (separable, CPU `f64` weights via `libm`, up to 1023 taps per side);
      directional is `directional.wgsl`. Kernels can now take several
      passes, and each pass carries its own weights. The RoD grows by the
      reach unless Repeat Edge Pixels is on.
      - Tests: weights normalized and finite over the range; region rules;
        preview-scale parameters; the ROI test (a large blur spreads past
        the layer edge, and repeated edges stay inside); the half-resolution
        look matches full resolution (PSNR above 32 dB); radius 1000
        renders; two compositors give identical frames.
      - Four goldens: `effect_blur_gaussian`, `effect_blur_box`,
        `effect_blur_directional` and `effect_blur_repeat_edges`.
   4. **Done:** the colour basics.
      - Brightness/contrast, exposure (linear light, the same in both
        working spaces), tint and hue/saturation/lightness, on top of
        invert from 1c.
      - Defaults run no pass, so they are an exact pass-through (tested).
      - Outputs are capped at 60000 to stay inside RGBA16F; extreme
        settings followed by a blur stay finite (tested).
      - CPU grid test: every kernel's parameters are finite for every
        combination of min, default and max, in both spaces and at two
        scales.
      - Five goldens.
   5. **Done:** determinism and cache-key tests.
      - Every group 1 kernel stacked, with a blend mode on top, renders
        identically in fresh compositors, in both working spaces, and
        identically across frames.
      - Changing any parameter of any kernel, the version or the scale
        changes the chain key.
      - Effects apply to image and precomp sources; a collapsed precomp
        with effects renders through its chain.
      - `docs/effects.md` covers group 1 and the blend modes.

   **E-B complete.** `cargo clippy -D warnings` (Rust 1.99) is clean, and
   all 594 workspace tests pass on Linux.
3. E-C (complete, CI pending):
   1. **Done:** Effect Controls in the Properties panel.
      - One collapsible section per effect. The header has an enable
        toggle, the name (warning colour for placeholders), ▲/▼ to reorder,
        reset and remove.
      - Right-click the name for rename, copy, paste below, duplicate,
        reset and remove. "Add Effect" menu by category, and Paste.
      - Parameters reuse the keyframe controls (stopwatch, diamond, arrows,
        easing menu). New widgets for ints, enums (labelled choices), layer
        references (the other layers of the composition) and colours
        without alpha.
      - Placeholders show why they are unavailable, with read-only values.
      - Core: `ResetEffect` (all parameters back to static defaults, one
        undo step).
      - Opening and recovering projects resolve effects against the
        session's registry (`EditorState::effects`), and load warnings go to
        the status bar.
      - Effect parameters already appear in the timeline lanes and the
        graph editor, because they are layer properties.
      - Audit: every panel draws with all effects, a keyframed parameter, a
        disabled effect and a placeholder.
   2. **Done:** the Effects & Presets panel (`effects_panel.rs`).
      - It is a new dock tab, grouped with the Project panel by default.
      - Search matches every word in an effect's name, category or
        description. Categories are collapsible, with small painted glyphs
        as icons (no icon font).
      - Double-click applies an effect to the selected layer, in one undo
        step. Effects can be dragged onto a timeline layer, or onto the
        viewport, which applies them to the selected layer (the viewport
        has no layer picking yet).
      - Saved dock layouts from before the panel existed are kept: the
        panel joins the Project panel's group instead of the whole layout
        being refused (tested).
   3. **Done:** ten effect actions (twelve with step 5) in the action table, with no default
      shortcuts, so they can be rebound in the shortcut editor: Apply Last
      Effect, Copy, Paste, Duplicate, Remove, Remove All, Turn On or Off,
      Move Up, Move Down, Reset.
      - Clicking an effect's name in Effect Controls selects it, and the
        single-effect actions act on it (with a reason when they cannot).
      - New Effect menu. The Window menu already lists the Effects &
        Presets panel.
      - Tests: the full action sequence is one undo step per edit, and the
        audit runs every action with effects and a selected placeholder.
   4. **Done:** effect presets (`effect_presets.rs`).
      - Stored in `effect_presets.toml` in the per-user config directory,
        each preset holding its effects as project-file JSON (TOML cannot
        hold `null`).
      - Tolerant loader: a bad preset or file is dropped alone. Writes are
        atomic.
      - Save from the Effect Controls right-click menu (one effect, or the
        whole stack).
      - The Effects & Presets panel lists presets (filtered by the search)
        to double-click, apply or delete.
      - Applying resolves against the session registry, so the effects get
        real descriptors. It leaves out, and reports, effects that are not
        installed, and pastes in one undo step.
      - Core: `registry::resolve_effect` for effects outside a document.
   5. **Done:** solo and the before/after split.
      - `RenderSettings::effects` (`EffectsView`: all, bypass, or solo one
        effect). Export keeps the default (all); only the viewport changes
        it.
      - "Solo" in each effect header shows only that effect on its layer;
        other layers draw as usual. "Before/After" in Effect Controls
        splits the viewport: no effects left of a draggable divider.
      - The viewport has a second render target for the "before" frame,
        skipped while unchanged like the main one.
      - Both are plain editor state (`EffectsPreview`), never commands or
        saved, and reset when another project opens. Also two actions:
        Solo Effect and Before/After Split.
      - Tests: plan views (bypass, solo, a stale solo changes nothing) and
        no history entries.
   6. **Done:** on-canvas handles for point parameters (`gizmo.rs`).
      - Every enabled effect on the selected layer draws a handle for each
        parameter marked `gizmo: Point`, mapped from layer pixels through
        the layer's world transform (parents included). The effect clicked
        in Effect Controls is highlighted.
      - Dragging issues `SetProperty` at the current time (a key when the
        parameter is animated); its merge key makes one drag one undo step.
        A layer scaled to zero ignores the drag.
      - Core: the registry refuses a point gizmo on a parameter that is not
        a `Vec2`.
      - Group 1 has no point parameters, so the tests register their own
        definition. The first built-in users come in E-D.

   **E-C complete.** `cargo clippy -D warnings` (Rust 1.99) is clean, and
   all 610 workspace tests pass on Linux. CI green on all four platforms
   (run 38070338244), and `main` fast-forwarded to `9e3665d`.
4. E-D (in progress), group by group (design §5), each in small steps:
   1. **Done:** Radial Blur (spin) and Zoom Blur, the first built-ins with
      an on-canvas point (their centre).
      - Kernels get a `PassContext` (texel scale, working space and the
        buffer's origin in layer pixels), so position-based parameters
        reach the shader in buffer texels.
      - Region rules for both are tested on the CPU against sampled
        geometry: every sample a pixel reads is inside the ROI, and every
        pixel an input point reaches is inside the RoD.
      - Core: `AddEffect` starts point parameters at the centre of the
        layer's content when its size is known
        (`Document::content_size`).
      - Two goldens; `docs/effects.md` has the formulas. 613 workspace
        tests pass, clippy clean.
   2. **Done:** Levels (per channel or RGB, crossed points invert, no
      clipping above white) and Posterize. Three goldens, a CPU test of
      their parameter edge cases, and Levels joins the
      defaults-pass-through test.
   3. **Done:** Curves (RGB, red, green, blue and alpha) with a curve
      editor in Effect Controls (`curve_editor.rs`).
      - Core: `Curve::eval`, a monotone cubic (Fritsch–Carlson) in `f64`,
        tested to pass through its points, never overshoot and hold flat
        past the ends.
      - The renderer bakes four 256-entry tables (the RGB curve folded into
        red, green and blue), which fill the uniform's table exactly.
      - Editor helpers (move within neighbours, insert, remove, limits) are
        unit-tested; each edit is one `SetProperty`, so one drag is one undo
        step. A golden, and Curves joins the defaults-pass-through test.
        617 workspace tests pass, clippy clean.
   4. **Done:** Color Balance (shadow, midtone and highlight shifts with
      luma weights, optional preserve-luminosity). Two goldens.
      - Effect Controls now draws parameter groups as collapsible sections,
        nested (needed for OpenFX pages and groups too).
      - Core: the registry checks groups (unique IDs, each parent listed
        before its children, so no cycles). 617 tests pass, clippy clean.
   5. **Done:** Gradient Map (shadow, midtone and highlight stops, a
      midtone position and an amount). One golden.
   6. **Done:** `AssetKind::Lut` with import, and Apply LUT (`.cube`).
      - Core: `voxy_core::lut` (tolerant `.cube` parser, never panics, and
        `CubeLut::apply`, the CPU reference). A LUT asset is never a layer
        source (refused with the reason), and removing one clears the
        parameters that used it, in the same undo step.
      - **Format:** a project with a LUT asset is written as 0.7.0, like
        effects (docs/voxy-format.md).
      - Render: LUTs upload as 32-bit float 3D textures, read with
        `textureLoad` and interpolated by hand (bind group 2 for the LUT
        kernel only). A chain is re-rendered when a LUT's path changes, and
        a missing LUT passes through, is reported, and is retried.
      - UI: a LUT picker for asset parameters with "Import…" (one undo
        step), LUTs in the Import dialog and Project panel (own icon,
        Missing filter, relink).
      - Tests: the parser, the GPU against the CPU reference in both working
        spaces, the missing-file path, core rules, the import step.

   **E-D group 2 complete.** 624 workspace tests pass, clippy clean.

   Group 3, in steps:
   1. **Done:** Vignette and Pixelate. Kernels now also get the layer's own
      size (`PassContext::layer_size`), for effects relative to its edges.
      Three goldens and a region test for Pixelate's block grid.
   2. **Done:** Grain, the first seeded effect (design §3.4). The planner
      gives seeded kernels their layer's ID (`EffectNode::seed`, in the
      chain key) and keeps the frame only while Animate is on. Tests: same
      frame bit-identical (also across compositors), next frame different,
      Animate off still, one seed per layer; two goldens.
   3. **Done:** Chromatic Aberration (red and blue scaled `1 ± k` around a
      draggable centre). Region rules tested against sampled geometry; one
      golden. CI green on all four platforms for group 2 (run 38123139130,
      `bf3b52c`).
   4. **Done:** Drop Shadow and Inner Shadow, on new chain machinery:
      - Kernels can have several stages (shaders), with pipelines keyed by
        kernel and stage.
      - A kernel can keep its own input (bound as `orig`) while its passes
        ping-pong between the other textures; only such chains get a third
        texture. Landed first as its own commit with every golden
        unchanged.
      - Three goldens and a region and stage test.
   5. **Done:** Glow, in linear light (design §3.5): bright pass, blur,
      and an additive composite over the kept input. One golden.
   6. **Done:** Stroke (outside, behind the layer, or the outline alone),
      by jump flooding. Two goldens and an exact width check on the GPU.

   **E-D group 3 complete.** 630 workspace tests pass, clippy clean.

   Group 4:
   1. **Done:** Chroma Key (YCbCr chroma distance, spill suppression along
      the key's chroma), Luma Key (darker or brighter) and Matte Choker
      (square erode or dilate, then blur). Numeric GPU tests on known
      colours and edges, and two goldens.

   **E-D group 4 complete.** 634 workspace tests pass, clippy clean.

   Group 5:
   1. **Done:** Transform, Mirror, Wave, Ripple and Bulge (inverse-mapped
      bilinear sampling; maps in `f64`). Region rules tested against the
      maps; Transform checked pixel by pixel on the GPU; five goldens.
      - Found and fixed along the way: a kernel's RoD must contain its
        input region, since one buffer holds every stage of a chain. Now a
        tested invariant for every kernel across the parameter grid.
   2. **Done:** Tile (tile size and output area relative to the layer,
      optional mirrored edges). Region rules now take the layer's own
      rectangle instead of the unused scale. A seam test on the GPU and
      two goldens.
   3. **Done** (after group 6): layer inputs and Displacement Map.
      - Owner decision Q-E1 (a): an effect reading another layer gets its
        plain source placed by its transform, without its effects, opacity
        or blend mode (docs/effects.md, "Layer inputs").
      - The planner resolves the input (`EffectNode::input`) and hashes its
        source, size and placement into the chain key. The renderer draws
        it into its own texture (bound as `layer_in`) through a separate
        uniform buffer, so adjustment layers can read inputs mid-composite;
        nested compositions an adjustment input needs are rendered before
        the composite starts.
      - The transitions' Transition To layer is now visible and used.

   Group 6:
   1. **Done:** adjustment layers render (design §1.5).
      - Planned as one draw over the whole composition, after the layers
        below, holding its effect nodes (none: no draw).
      - The composite copies the target so far, runs the effects on it at
        the target's size (sharing `run_effects` with layer chains), and
        draws the result with "replace" semantics:
        `mix(below, result, opacity)`, or with another blend mode
        `mix(below, blend(below, result), opacity)`.
      - With adjustment layers, the composite is built on transparency and
        the composition's background goes under it at the end, so effects
        never touch the background (as in After Effects).
      - UI: New Adjustment Layer in the Layer menu and the action table.
      - Tests: inverted below only, background untouched, a layer above
        unaffected, effects off, opacity mix, Multiply against the CPU
        reference, the plan, and a golden.
   2. **Done:** Crossfade, Wipe, Slide and Zoom, with Progress and Auto
      (`EvaluatedEffect::layer_progress`, from exact flicks; zeroed in the
      plan unless Auto uses it, so time enters the key only then). The B
      layer is a hidden layer reference, transparent until Q-E1 is
      answered. Numeric GPU tests, Auto over the layer's duration, the key
      rule, three goldens.

   645 workspace tests pass, clippy clean. CI green on all four platforms
   for groups 4 to 6 (run 38139556171, `7f795b4`, after one re-run of
   macOS x64; see "Verified only on Linux" for the flake).

   **E-D complete.** Tests for layer inputs: a map shifts by its value, the
   input layer's own effects and opacity do not leak, its colour and
   position change the key but its effects and opacity do not, deleting it
   clears the reference in one undo step; two goldens. 650 workspace tests
   pass, clippy clean.
   Then groups 3 to 6 (group 6 brings adjustment-layer rendering and
   the transitions).
5. O-A: the OpenFX host, in-process test harness only (design §6). Steps:
   1. **Done:** OpenFX 1.5.1 headers (`include/*.h`) and `LICENSE.md`
      vendored into `third_party/openfx/`, with `VERSION` (tag, commit,
      SHA-256 of each file). `.gitattributes` keeps them byte for byte.
   2. **Done:** `cargo xtask bindgen [--check]` writes the checked-in
      `voxy-ofx-sys/src/bindings.rs` (libclang 18, rustfmt'd). GPU and
      OpenGL headers and `ofxOld.h` are left out; status codes are typed
      `OfxStatus`; the plugin exports are not declared. A new Linux CI job
      checks the header checksums and that regeneration gives no diff.
   3. **Done:** `voxy_ofx_host::discovery`: pure `roots(os, env, extra)`
      and `bundle_binaries(bundle, os, arch)`, plus a `scan` of the folders
      (recursive, `@` names skipped, bundles not searched inside). Every
      platform's rules are tested on every platform; the choices are in
      `docs/ofx-host.md`.
   4. Host suites in the in-process harness:
      1. **Done:** `props::PropSet` (typed, multi-valued, host- or
         plugin-writable), the live-handle registry, `OfxHost` and
         `fetchSuite`, and the property and memory suites, tested through
         `fetchSuite`. `voxy-ofx-host` needs Rust 1.99 (C-variadic
         functions, for the parameter suite); since O-B the whole
         workspace does (the editor links the host).
      2. **Done:** message (V1/V2, with a C99 printf formatter), progress
         (V1/V2, abort replies no), time line and multi-thread suites
         (recursive mutexes), on a host-side `effect::Effect` record. The
         choices are in `docs/ofx-host.md`.
      3. **Done:** parameter suite: `params::ParamSet` (descriptor and
         instance), every type's descriptor properties, the variadic value
         getters and setters, keys, derivative, integral, copy and edit
         groups, over a `ParamValues` store (`LocalValues` in the
         harness). Parametric parameters are refused as unsupported for
         now. Choices in `docs/ofx-host.md`.
      4. **Done:** image effect suite: the host property set
         (`host::host_props`), effect descriptors (general and per
         context) and instances (`effect::Effect`), clips, images
         (bottom-up, aligned, with deterministic 8/16-bit conversion),
         an `ImageSource` trait for clip images, and image memory.
      5. **Done:** `suites::driver` runs a plugin's actions (Load,
         Describe, DescribeInContext, CreateInstance, GetClipPreferences,
         GetRegionOfDefinition, GetRegionsOfInterest, IsIdentity, Render,
         sequence and instance-changed actions, DestroyInstance, Unload),
         with the D2 output rule. A Rust test plugin written against the
         raw C API runs its whole life through it.
   5. **Done (ahead of 4):** `cargo xtask credits [--check]` generates the
      README and LICENSING.md credit blocks from `third_party/credits.toml`
      and runs in CI. The check refuses copyleft or non-permissive
      licenses, unpinned commits, and downloads without a sha256; once
      `third_party/ofx-fixtures.toml` exists, every fixture must be an
      approved credit.
   **O-A complete.** CI green on `main` at `3a1d1e3` (merge of #4), all
   jobs on all four platforms (run 38151511685).
6. O-B: the sandbox process, CPU rendering of filter plugins (design
   §6.7). Steps:
   1. **Done:** `protocol`: versioned `Request`/`Reply` in
      length-prefixed `postcard` frames (16 MiB cap, exact decoding),
      serializable descriptions (no pointers cross), parameter snapshots,
      image slots and parameter edits. Round-trip and garbage tests, and
      a `cargo fuzz` target (`ofx_frame`).
   2. **Done:** `shm`: a `memmap2` mapping per sandbox in a private
      session folder (`/dev/shm` on Linux, temp elsewhere; 0700 on Unix),
      a 4 KiB header (magic, layout, length, abort flag, heartbeat),
      64-byte-aligned slots with bounds checks. The folder is locked while
      the session lives, removed on drop, and `clean_stale` removes folders
      whose lock is free (left by a crash), as D4 requires.
   3. The sandbox binary: loads a bundle, serves requests over a local
      socket.
      1. **Done:** `voxy-ofx-testplugins`, our own test plugins (gain,
         crash, hang) as a `cdylib` + `rlib` exporting `OfxGetPlugin`; the
         in-process harness now links the same gain plugin.
      2. **Done:** `voxy-ofx-sandbox`: bundle loading (`libloading`, in the
         sandbox only), the request server, local-socket channel
         (`interprocess`), heartbeat and abort thread. End-to-end tests
         build a real `.ofx.bundle` from the test plugins: describe,
         render through shared memory, messages, unload; a crashing
         plugin ends only the sandbox. Parameter queries at other times
         use the snapshot value until the editor-query step.
   4. **Done:** `client::Sandbox`: launch with a connect timeout,
      handshake, per-action timeouts, crash/hang/protocol errors that kill
      the sandbox and stick, abort flag; `Blocklist` (session, persistent
      after 3 failures, Retry). Tests: clean run, crash in Render, hang in
      Render (killed at a 0.5 s test timeout), a bundle that does not load,
      the blocklist rules.
   5. Effect definitions from descriptions; CPU rendering of filter
      plugins in the render graph.
      1. **Done:** `mapping`: a plugin's filter context as an `EffectDef`
         (`ofx:<id>`, major version), every parameter type per §6.6, value
         conversion both ways, strict base64 for Bytes. The gain test
         plugin registers in the effect registry. A Windows-only clippy
         lint from step 2 was fixed on the way (CI run 38557109300).
      2. **Done:** `voxy_core::external::{ExternalEffects, CpuFrame}` and
         the renderer's `External` kernel: readback, CPU provider, upload,
         between GPU passes; pass-through plus `RenderReport::
         external_errors` when there is no provider or it fails. GPU tests
         with a CPU invert provider (Linux, lavapipe).
      3. **Done:** `runtime::OfxRuntime`, the `ExternalEffects` provider:
         scans bundles into effect definitions, one sandbox per bundle,
         instances per effect, parameter snapshots, frames through shared
         memory (flipped, at the plugin's preferred depth), blocklist and
         Retry. Tested against the real sandbox: gain renders, crash and
         hang are blocked, the bundle's other plugins carry on.
      4. App wiring:
         1. **Done:** the discovery cache (`cache::DescribeCache`,
            `OfxRuntime::scan_cached`): unchanged bundles are not loaded at
            start-up. Sandbox channel names are now unique per process
            (two runtimes in one process collided in parallel tests).
         2. **Done:** the editor scans at start-up, before a project
            opens: standard folders plus Preferences' `ofx_plugin_paths`,
            cached descriptions, definitions registered, the runtime given
            to the viewport's compositor; persistent blocks are saved in
            Preferences (`ofx_blocked`). No plugins means no runtime and no
            session folder. The workspace `rust-version` is now 1.99 (the
            editor links the host, which needs C-variadic functions; CI
            already used 1.99).
   6. **Done:** UI messages: the effect header's ⚠ badge and error colour
      with the reason, a pass-through line with Retry in Effect Controls,
      blocked plugins marked in the Effects panel; Retry unblocks, forgets
      the errors and redraws. Persistent blocks live in Preferences
      (step 5.4.2).

   **O-B complete** for the requested scope (filter plugins). 709
   workspace tests pass; CI green on all four platforms at `f04f2f8`
   (run 38560685814). What is left
   for follow-up steps is listed at the end of `docs/ofx-host.md`.
7. O-C, on a fresh branch from `main` at `75ef443` (merge of #5). Steps:
   1. **Done:** generator context. A plugin without a filter context runs
      in its generator context: no `Source` clip, its output replaces the
      input. New test plugin `org.voxy.test.Solid` (generator only).
   2. **Done:** identity. IsIdentity before Render; when the plugin names
      `Source` at the frame, Render is skipped and the input passes
      through (tested with the crash plugin at gain 1, which never
      crashes). Other clips or times render instead, for now.
   3. **Done:** the plugin's region of definition grows the chain buffer
      (`ExternalEffects::region_of_definition`, capped at 4096 px past
      the input); regions of interest are covered by always passing the
      whole buffer; images carry absolute OpenFX coordinates (project =
      layer, y up). New test plugin `org.voxy.test.Blur` (box blur with
      RoD, ROI and identity). Tests: RoD through the sandbox, an off-origin
      buffer blurred correctly, and a GPU test where a provider's RoD
      widens a layer past its edge.
   3b. **Done (fix of an O-B bug):** the render planner cleared every
       non-seeded effect's frame number, OpenFX ones included, so plugins
       always rendered at time 0. OpenFX effects now keep the frame (and
       their chains are cached per frame). GPU test added.
   4. **Done:** transition context. Listed under Transitions; the input is
      `SourceFrom`; voXY adds Auto (`voxy.auto`, progress from the layer's
      duration) and Transition To (`voxy.clip.SourceTo`, a layer
      reference). `CpuFrame::layers` carries referenced layers to the
      provider (layer-input textures gained `COPY_SRC`). An identity on
      any input passes it through. New test plugin `org.voxy.test.Fade`.
      Tests: Auto on/off, identity on `SourceTo`, no B layer, the GPU path
      delivering the referenced layer, reserved parameter names.
   5. **Done:** general context. Extra input clips become
      `voxy.clip.<clip>` layer references; mask clips are never connected
      (the effect matte masks instead). New test plugin
      `org.voxy.test.Matte` (extra clip, optional mask that must stay
      unconnected).
   5b. **Done:** several layer inputs per effect. `EffectNode::inputs`
       lists every referenced active layer by parameter name (GPU kernels
       read the first, as before); OpenFX effects get all of them. The
       chain content key now hashes the input parameter names too
       (in-memory cache only; goldens unchanged). GPU test with three
       clip parameters, one unset.
   6. **Done:** parameter values at other times and key times. Snapshots
      carry key times (frames); a query for a keyed parameter at another
      time is a nested `ValueAt`/`Value` exchange during the action
      (protocol version 2), answered from `EvaluatedEffect::timeline`
      (new in `voxy-core`: an OpenFX effect's animated parameters and the
      frame rate). The sandbox server now owns its channel so plugin
      threads can ask. New test plugin `org.voxy.test.Lag` (reads its
      gain one frame back, counts keys).
   7. **Done:** push buttons, InstanceChanged, and plugin edits as
      undoable commands. Push buttons are buttons
      (`ParamVisibility::Button`); edits and button presses in Effect
      Controls call `OfxRuntime::instance_changed`; the plugin's edits
      become `PluginParamEdits`, which joins the user edit's undo step via
      `set_property_merge_key` (a drag stays one step) or is its own step
      for a button. Messages go to the status bar. The `Lag` test plugin
      gained a `double` button. Tests: runtime (edits and message come
      back), core (merging into the drag's step, undo/redo, unknown
      parameters skipped). The UI glue is not covered end to end (it would
      need the sandbox binary in `voxy-ui`'s tests).
   8. **Done:** Begin/EndSequenceRender. `ExternalEffects` gains
      `begin_sequence`/`end_sequence`; the runtime sends Begin to each
      instance before its first render in the run and End at the end;
      renders in between say sequential (and interactive). The editor
      announces playback (start/stop). There is no video export yet; it
      will use the same calls. The `Lag` test plugin reports what it
      sees.
   9. **Done:** persisted plugin state. New OpenFX instances record their
      plugin, version and context (`EffectOrigin::Ofx` now carries them;
      the `ofx` field was already in the 0.7.0 format, so nothing in the
      format changes). Custom and Bytes parameters carry a `ValueCheck`
      (1 MiB cap; strict base64) applied to every saved value on load,
      resetting bad ones with a warning. A plugin that now runs in another
      context than the saved one gives a placeholder (data kept). base64
      moved into `voxy-core`. Tests: round trip, damaged values, context
      change, missing then reinstalled plugin.
   10. Conformance suite.
       1. **Done (10a):** the harness
          (`voxy-ofx-sandbox/tests/conformance.rs`): through the real
          sandbox, every fixture plugin describes and maps with no
          problems and passes registry validation; each case renders a
          fixed 32×24 pattern (a second one for layer inputs) and matches
          its PNG golden in `tests/golden/ofx/` (±1 per 8-bit channel,
          `VOXY_UPDATE_GOLDEN=1` rewrites); identity cases must return the
          input exactly; every case renders the same twice (a fresh
          instance too). Fixtures: our own plugins, now with
          `org.voxy.test.Transform` and `org.voxy.test.Keyer` (with the
          blur, the P-0 Q2 trio). Goldens were checked by eye before
          being kept. CI at `8a5423a` (run 38709449721) green on every job
          that finished; macOS arm64 tests were still running.
       2. **Done (10b, after the owner's go-ahead):** the approved BSD-3
          samples (#1 to #11). `cargo xtask ofx-fixtures` builds them
          from `third_party/ofx-fixtures.toml` (pinned tarball; tarball
          sha256 plus a content hash of the extracted paths, computed from
          a git checkout of `ab77951`; system C++ compiler via `cc`; one
          bundle each; per-platform `skip` lists). New xtask dependencies
          `sha2`, `tar`, `flate2`, `cc` (MIT/Apache-2.0). CI builds them
          in the runner's temp folder (not cached, not uploaded) and the
          conformance suite requires them. All 11 build on Linux; all 12
          plugins describe and map; goldens checked by eye. Two **host
          bugs** found and fixed: a plugin could change the output depth
          although the host says it has no multiple clip depths; and
          parameters with a normalised *default* were sent as normalised
          values (OpenFX values are always canonical). Two upstream
          sample bugs noted for the table: DepthConverter addresses
          source pixels per component when converting, and Rectangle
          overwrites corner2's default with the colour's.
   11. **Done:** compatibility table in `docs/ofx-plugins.md` §5, from CI
       run 38711933727 at `5dc78b3`: all 11 samples built and passed on
       Windows, macOS arm64, macOS x64 and Linux; none skipped. The
       tarball sha256 that run downloaded is now pinned.

   **O-C complete.** What is left is listed at the end of
   `docs/ofx-host.md`.
8. O-D.

## Approved decisions

- Taken over from earlier work: an out-of-process sandbox with one helper
  process per plugin bundle (design proposal Q3), and bindgen output checked
  into `voxy-ofx-sys` with headers vendored from a pinned tag.
- Step 0: effects get an optional effect-matte reference only. Layer masks
  and track mattes stay a later milestone, with a reserved slot in the render
  order.
- Step 0: add `Value::Layer` for layer-reference parameters.
- Design note approved, with all of D1 to D8 as recommended (see its §11):
  - D1: add `Value::Curve` (validated, hold only), plus `AssetKind::Lut`
    with `Value::Asset`; gradient map uses three colour stops.
  - D2: hand plugins premultiplied images and convert the output.
  - D3: `interprocess` local sockets.
  - D4: `memmap2` over per-session files, cleaned up on exit and, after a
    crash, on the next launch.
  - D5: no GPU suites in O-A to O-D.
  - D6: batch order as listed, in small groups.
  - D7: blend modes and adjustment layers also write 0.7.0.
  - D8: W3C luma weights.
  - Also: OpenFX 1.5.1 headers, the macOS universal folder, and Custom
    parameters as the only plugin state.
- Q-E1 (E-D): layer inputs read the referenced layer's plain source,
  placed by its transform, without its effects or opacity (as After
  Effects); documented in docs/effects.md.
- P-0 answers:
  - Q1: the 11 BSD-3 OpenFX samples at `ab77951` are CI-only fixtures,
    never shipped.
  - Q2: blur, transform and keyer test plugins are written by us and
    licensed with voXY. No GPL plugins anywhere (CI, artifacts or downloads);
    Natron's plugins would need a separate decision.
  - Q3: Bytes parameters are stored as hidden base64, like Custom, capped
    at 1 MiB per value and validated on load.
  - Q4: no "Get free plugins" for now; revisit after O-C.

- Q-C1 (O-C step 10): the approved BSD-3 samples are built by our own
  minimal build: an xtask fetches the pinned source tarball (sha256 in
  `third_party/ofx-fixtures.toml`) and compiles only the needed sources
  and the Support library with the system C++ compiler. No Conan.
  OpenGL linked only where a plugin needs it to compile. CI test fixtures
  only, never uploaded.

## Open questions waiting on the owner

- None.

## Toolchain

- CI uses the current stable Rust (1.99 since 2026-09-28), and so does
  local work now. The workspace needs 1.99 since O-B. Clippy 1.99 added `assert_is_empty`, and the new tests
  follow it.

## Known flaky tests (outside the effects scope)

- `voxy-media` `audio_decode::clip_on_the_timeline_plays_through_the_engine`
  failed once on macOS x64 (run 38139556171, a sample came back as
  silence) and passed on re-run. It drives the audio engine with 2 ms
  sleeps while a decoder thread fills the buffer, so a slow runner can
  underrun. Not touched by this work; worth making the test wait for the
  decoder instead of sleeping, as a separate change.

## Verified only on Linux

- GPU golden and chain tests (`voxy-render`): lavapipe locally and on Linux
  CI. Other platforms skip them without an adapter, as before.

## Fixed along the way (outside the effects scope)

- `recovery::Session` IDs could collide on macOS (microsecond clock), which
  made `two_sessions_never_share_a_file` fail on macOS arm64 CI. IDs now
  include a per-process counter.

---

# UX overhaul (voXY feel) — U-A … U-I

Working branch: `claude/gifted-fermat-93dqjr`, started fresh from `origin/main`
at `86e1edf` (merge of #6). Design note: `docs/design-ux.md`.

## Done

- **Step U-0: repo sync and state report.** Local `main` fast-forwarded to
  `origin/main`; the working branch is at the same commit (0 ahead / 0 behind),
  so it is already a fresh branch from latest main. Surveyed what exists so
  nothing is duplicated — full table in `docs/design-ux.md` §1. Headlines:

  | Area | State |
  |---|---|
  | Import File… | **Exists.** `Action::FileImport` (`file.import`, Ctrl/Cmd+I) opens one multi-select picker accepting every supported type; `import_paths` is one undo step; type detected from contents/extension; failures named in the status bar, no crash. Legacy `LayerImportImage` / `LayerImportVideo` menu entries still present (to remove in U-A). |
  | OS drag-and-drop | **Exists** onto Project panel, timeline, viewport and empty state (`drops.rs`, `project_panel::os_drops`, `empty_state::pool_drop`), with highlight, label, snapping and modifiers. Missing: folder drop, content-hash reuse, paste import, background import with progress/cancel. |
  | Effect drag-and-drop | **Exists** (`effects_panel.rs`): onto a timeline layer, onto the viewport (applies to selection), double-click applies, user presets. Missing: viewport hit-test, multi-layer, Effect-Controls stack position, empty-target message, not-allowed cursor. |
  | Context menus | **Layer** and **effect** menus exist; Project rows have menus. Missing: empty-area menus (timeline/viewport/project) with New ▸, Apply Effect ▸ on a layer, viewport menu. |
  | Preferences | **Exist** (`prefs.rs`): TOML in OS config dir, tolerant loader. Missing: version/migration field, Settings dialog, appearance (theme/scale/density/accent/font), behavior prefs beyond precomp/tips, interface level. |
  | Layout / workspaces | Dock layout persists (`layout.rs`); Window menu + Reset Layout exist (`app.rs`); per-project layout in `ui_state`. Missing: named workspaces, reopen closed panels. |
  | Shortcut editor | **Exists** with rebind, Reset/Reset All, conflict detection. Missing: search, import/export keymap, presets. |
  | Action table | **Exists** (`actions.rs`) as the single source for menus/tooltips/shortcuts/editor. |
  | Project panel | Tree with sort/filter/search/missing/details header (`project_view.rs`). Missing: grid/compact/thumbnail views, breadcrumbs/folder nav, smart bins, favorites, hover preview, extended details strip. |
  | Command palette | **None.** |
  | Markers | **Deferred** (`deferred.md`, "After Milestone F"); needs a project-format change → owner decision before building. |

- **Step U-1: design note** `docs/design-ux.md` — what exists, the drop-target
  and menu tables, the central text-selection approach, the preferences schema
  and storage, the workspace model, and the §8 After-Effects-familiarity
  proposal with a recommendation per item. Owner approved §8 (do 8.1/8.3/8.5
  first, then 8.2/8.4 as small groups, after U-H) and markers (U-H, format bump
  written only when a project has markers; write a short marker note first).

- **U-A step 1: single Import command.** Removed the separate
  `LayerImportImage` / `LayerImportVideo` actions (menu entries, action table,
  dispatch, `import_image_dialog` / `import_video_dialog` / `import_video`, and
  the now-unused `Dialogs::pick_image` / `pick_video`). The Layer menu now
  offers `New Solid` / `New Adjustment Layer` and the one `Import…` command.
  `cargo clippy -p voxy-ui -D warnings` clean; 272 `voxy-ui` tests pass.

- **U-A step 2: content-hash reuse.** `probe_asset` now computes a content
  fingerprint (`ContentHash`, algo `fnv1a64-sampled`: file size + an FNV-1a
  hash of the whole file, or of start/middle/end 64 KiB samples when large;
  best-effort, `None` if unreadable). `Document::asset_by_content_hash` finds a
  matching item (lowest id, so the result is order-independent). `ImportAssets`
  and `DropItems` reuse the existing asset instead of adding a duplicate —
  within one import too — and report it in a new `CommandReport.reused_assets`.
  Status lines say so ("… reused 1 already in the project") via a shared
  `import_summary` helper. Reuse changes nothing in the document, so undo is
  unaffected. Tests: core reuse (import + drop-as-source, batch dedup), UI
  `content_hash` (same bytes match, one-byte change differs, missing file) and
  `import_summary`. `cargo clippy -D warnings` clean on `voxy-core` and
  `voxy-ui`; all core + UI tests pass.

- **U-A step 3: folder drop.** `expand_dropped_paths` walks a dropped folder
  (recursively, sorted, bounded to 10 000 entries), importing its supported
  files and counting unsupported ones as skipped; a top-level file is kept
  as-is and still named if it fails to probe. Wired into `import_paths`
  (Project panel), the new `drop_files` entry (timeline / viewport OS-file
  drops, replacing the old `drop_items_from_files` + `perform_drop` pair with a
  shared `perform_drop_inner`) and `new_comp_from_files` (empty-state footage
  tile). The status line reports skipped and failed counts and is never a
  silent no-op. Tests: `expand_dropped_paths` walk/count, folder import as one
  undo step with a "skipped N unsupported" status. clippy `-D warnings` clean;
  276 `voxy-ui` tests pass.

- **U-A step 4: paste import.** New `Action::FilePaste` (`file.paste`,
  Ctrl/Cmd+V, in the File menu) pastes from the system clipboard: a bitmap
  image (written to a PNG under the project's asset dir or a temp dir, then
  imported) or newline-separated file paths / `file://` URIs. With a
  composition open it imports and adds layers at the playhead as one undo step
  (via `drop_files`), otherwise imports into the project; an empty or unusable
  clipboard says so rather than doing nothing. Clipboard access is isolated in
  a new `clipboard` module (`arboard`, already in the tree via eframe; `image`
  promoted to a normal dep for PNG encoding); its pure parts — path parsing
  (plain paths, `file://`, `%XX`, junk skipped) and image-to-PNG writing — are
  unit-tested. `Ctrl/Cmd+V` keeps working inside text fields because the action
  does not fire while typing. clippy `-D warnings` clean; 279 `voxy-ui` tests
  pass.

- **U-A step 5: background import with progress and cancel.** New `import`
  module: `begin_import(paths, dest)` expands folders (fast), then probes each
  file's metadata and content hash on a worker thread (the slow part), so the
  UI never freezes. `poll_import` (called each frame) drains results, repaints
  while running, and applies the whole import as **one undo step** only once
  every file is probed — into the project (`ImportDest::Project`) or via a drop
  (`ImportDest::Drop`). The status bar shows "Importing N of M…" with a
  progress bar and a **Cancel** button; `cancel_import` drops the job so
  **nothing is applied and the document is unchanged**. The menu Import, OS
  drops onto the Project panel / timeline / viewport, and paste all route
  through it. The synchronous `import_paths` is kept as a test-only path; the
  empty-state footage tile (`new_comp_from_files`, with its agree/differ
  prompt) stays synchronous for now. Tests: completion as one undo step, cancel
  leaves the document unchanged, an all-unsupported folder imports nothing and
  says so, plus the existing timeline OS-drop test pumps the job to completion.
  clippy `-D warnings` clean; 282 `voxy-ui` tests pass; `voxy-app` builds.

- **U-A step 6: drop undo proptest.** Added a `Drop` case to the
  `history_props` edit generator (so `undo_redo_round_trip` and
  `save_load_round_trip` now exercise random file drops too) and a dedicated
  `random_drops_then_full_undo_restore_the_document` proptest in
  `tests/drop.rs`: a random sequence of timeline / viewport file drops (images
  and videos, 1–3 per drop, with sequence placement), each a command, then
  undoing everything restores the document exactly. `cargo fmt --check`,
  `clippy -D warnings`, and all `voxy-core` + `voxy-ui` tests pass. **U-A
  complete** pending the per-job CI report.

## Status

- **U-A complete and CI green.** All six U-A steps (single Import command,
  content-hash reuse, folder drop with skipped count, paste import, background
  import with progress + cancel, drop/undo proptest) are on
  `claude/gifted-fermat-93dqjr` at `eab6679`. CI run #56 (manual dispatch,
  since branch pushes do not trigger CI) is **green on all four platforms**:
  build + clippy + test and the determinism tables on Linux / Windows /
  macOS arm64 / macOS x64, plus rustfmt, cargo-deny, and the OpenFX bindings
  check. No PR opened.

## U-B: effect drag-and-drop with live feedback (in progress)

- **U-B step 1: multi-layer apply + compatibility + empty-target message.**
  `effects_panel::apply_to_layers` applies an effect to several layers as
  **one** undo step (skipping missing/incompatible ones); `apply` and
  `apply_to_selection` route through it, so a drop with a multi-layer selection
  already works once multi-select lands. A `can_apply(def, layer)` predicate is
  the hook for incompatible targets (no current layer kind is incompatible — it
  is for future audio-only layers). A drop with nothing to apply to shows
  `"Select or drop onto a layer"` instead of doing nothing. Apply helpers now
  take `&Arc<EffectDef>`. Tests: multi-layer one-undo-step, the empty-target
  message, and applying to an adjustment layer. clippy `-D warnings` and
  `fmt --check` clean; 9 `effects_panel` tests pass.
- **U-B step 2: live feedback over the timeline.** `timeline_effect_drop`
  replaces `drop_on_rows`: while an effect is dragged over the timeline it
  highlights the row under the pointer (or, on an empty spot, targets the
  selection), shows an "Add <effect> to <layer>" badge at the cursor, and sets
  a Copy / Not-allowed cursor; **Escape cancels** the drag. On release it
  applies to that row's layer, or to the selection on an empty spot, or says
  "Select or drop onto a layer". Tests drive a real egui frame: drop on a row,
  on an empty spot with a selection, and with nothing selected. clippy
  `-D warnings` and `fmt --check` clean; 287 `voxy-ui` tests pass.
- **U-B step 3: viewport hit-test.** New `hit` module: `hit::pick(doc, comp,
  time, point)` returns the topmost layer under a composition point and its
  outline (adjustment and unsized layers are not picked), pure over the
  evaluated composition and unit-tested. `drops::comp_to_view` maps a
  composition pixel back to the screen. `viewport_effect_drop` replaces
  `drop_on_rect`: while dragging it hit-tests the layer under the cursor (else
  the selection), **outlines** it, shows the "Add <effect> to <layer>" badge
  and the Copy / Not-allowed cursor, and on release applies to that layer (or
  the selection, or says "Select or drop onto a layer"). This introduces
  viewport layer picking; `docs/deferred.md` updated (double-click / Alt-replace
  can now reuse `hit::pick`). Tests: `hit::pick` (topmost / outside /
  adjustment) and a viewport-drop frame hitting the layer under the cursor.
  clippy `-D warnings` and `fmt --check` clean; 290 `voxy-ui` tests pass.
- **U-B step 4: drop into the Effect Controls stack at a position.**
  `effects_panel::apply_at` applies an effect at a given stack index (one undo
  step); `effect_controls_drop` shows an **insert line** between effect
  sections at the drop position (using each section's captured y-extent), with
  the "Add <effect> here" badge and Copy / Not-allowed cursor, and on release
  inserts there — including onto the "No effects" placeholder. Tests: `apply_at`
  inserts at the given index, and a frame-driven drop lands between two
  effects. clippy `-D warnings` and `fmt --check` clean; 292 `voxy-ui` tests
  pass.

**U-B complete** (B1–B4): effect drag-and-drop now has live feedback on the
timeline, viewport hit-test, multi-layer apply, Effect-Controls positioned
drop, the empty-target message and not-allowed cursor, Escape to cancel, and
one undo step per drop. Pending the per-job CI report.

## Design-note / deferred reconciliation

- **Viewport hit-test (U-B):** `docs/deferred.md` deferred "Viewport
  double-click and layer picking" for want of viewport hit testing. U-B's
  viewport effect-drop needs exactly that, so the hit-test is being built now
  (as an approved part of U-B). It also unblocks the deferred double-click /
  Alt-replace, which stay out of scope until their own step. `deferred.md` will
  be updated when the hit-test lands.

## Open questions waiting on the owner

- **§8 list:** which After-Effects-familiarity items to build (recommendation:
  8.1/8.3/8.5 first, then 8.2/8.4 as small groups). See `design-ux.md` §8.
- **Markers:** approve the project-format change (and its migration) before the
  markers panel / timeline markers are built; until then they are left out of U-H.

## U-C and U-D landed, merged into `main` (PR #7)

U-C (labels are not selectable: `theme::apply` turns off
`selectable_labels` / `multi_widget_text_select` globally, About dialog
"Copy version", a guard test) and U-D (empty-area context menus with New ▸;
Apply Effect ▸ on a layer; a transform-only **Null** layer at project format
`0.8.0`, written only when a project contains one; layer Duplicate, Rename
and new-layer placement above the selection at the playhead; Precompose with
a Move / Leave submenu) were completed on `claude/gifted-fermat-93dqjr` and
**merged into `main` via PR #7** (merge commit `c029103`). `main` now carries
U-A … U-D. This branch was restarted fresh from `origin/main` for the work
below. (The per-step U-C / U-D notes lived on the pre-merge branch; this entry
is the summary that survived into `main`.)

## Flaky-test hardening: `voxy-media` playback (done, this branch)

- **What and why.** CI run #64 (U-D head) was green on 10 of 11 jobs on both
  attempts; only `build + clippy + test (macOS x64 / Intel)` failed, at the
  `-p voxy-media --test playback` target. A dispatched run on `main` (#65,
  identical code after the PR #7 merge) showed the same Intel-runner trouble,
  while macOS arm64 / Linux x64 / Windows x64 ran the target green everywhere —
  so this is an environmental timing issue on the deprecated `macos-15-intel`
  runner, not a U-D regression (U-D never touched `voxy-media`). These are the
  audio-engine timing tests, which drain the ring faster than real time and
  assume a background feeder thread refilled it within a fixed `sleep`.
- **Fix (tests only, no production audio changes).** `crates/voxy-media/tests/
  playback.rs`: a new `pull_ready` helper polls with a **bounded deadline** on
  the engine's read-only `underrun_frames` counter — it returns the next buffer
  the feeder had *fully* ready (no underrun across the pull, hence gapless by
  construction) instead of sleeping a fixed 2 ms / 50 ms and asserting. The
  three feeder-dependent tests (`delivers_sample_accurate_audio…`,
  `underruns_keep_time_and_realign_audio`, `maps_stereo_to_any_channel_count`)
  now use it and assert gapless audio with forward progress rather than a fixed
  absolute stride (the first buffer still pins the absolute play position).
  Every test now **drops its `AudioEngine` explicitly** at the end so the feeder
  / null-output threads are joined before the test returns (`AudioEngine::drop`
  already sends `Shutdown` and joins; this just makes it happen before teardown,
  not during harness unwind). The real-time null-output measurement windows are
  unchanged (they already poll for the start condition and measure wall time
  directly).
- **Verified (Linux):** `fmt --check` clean, `clippy -p voxy-media --tests -D
  warnings` clean, the `playback` suite passes 8/8 on five consecutive runs.
  Per-job CI to follow; this is one small PR and is **not** to be merged without
  the owner's say-so.

## U-E: preferences foundation (complete)

Branch: `claude/ue-preferences`, started fresh from `origin/main` (which now
carries U-A … U-D and the playback-test hardening, PR #7 and #8 merged). Six
small steps; one PR into `main` when green (CI reported per job).

- **U-E step 1: schema version + migration scaffold.** `Preferences` gains a
  `[meta] version` table (`CURRENT_PREFS_VERSION = 1`) and a `migrate` hook run
  after every successful parse (design §5). A file written before versioning
  has no `[meta]` (version `0`) and is migrated to the current version with its
  settings intact; a file from a newer build keeps its higher version and still
  loads the settings this build understands (a warning is logged; preserving
  keys this build does not know is the next step). A freshly created
  `Preferences` is stamped with the current version. The tolerant loader is
  unchanged otherwise: a missing / corrupt file still gives defaults, a bad
  value still costs only its own key. Tests: the version defaults to current and
  round-trips to disk; an unversioned file migrates while keeping its values; a
  newer-version file still loads known settings. `fmt --check` and
  `clippy -p voxy-ui --all-targets -D warnings` clean; 295 `voxy-ui` tests pass.

- **U-E step 2: appearance section.** `Preferences` gains an `[appearance]`
  table (design §5): `theme` (dark / light / high_contrast), `accent`
  (`#RRGGBB`, default voXY violet `#7C5CFF`), `ui_scale` (auto / 1.0 / 1.25 /
  1.5 / 2.0), `font_size` (small / normal / large) and `timeline_density`
  (compact / normal / large). Each field parses **leniently**: a value this
  build does not recognise (an unknown enum variant, or a non-`#RRGGBB` accent)
  falls back to its own default while the neighbouring values are kept, so one
  bad setting never discards the section. Appearance is data only — it is not
  applied to the interface yet (that is a later step). Tests: defaults and a
  round trip through disk; a bad theme / scale / accent each falls back while
  valid neighbours survive. `fmt --check` and `clippy -p voxy-ui --all-targets
  -D warnings` clean; 295 `voxy-ui` tests pass.

- **U-E step 3: unknown-key preservation.** `Preferences` gains a skipped
  `unknown: toml::Table`. After a successful parse, top-level keys the schema
  does not know (a key or a whole `[section]` written by a newer build) are
  captured by diffing the raw document against the keys this build emits for
  itself; `save_to` merges them back verbatim, never overwriting a key this
  build owns. This completes the §5 defensive loader: a newer build's settings
  now survive a round trip through an older build instead of being dropped.
  (Unknown keys *nested* inside a known section are still ignored, as before.)
  Test: a stray top-level key and a whole unknown section are captured, written
  back to disk, and reload identically. `fmt --check` and `clippy -p voxy-ui
  --all-targets -D warnings` clean; 298 `voxy-ui` tests pass.

- **U-E step 4: Settings dialog shell.** New `settings` module and a modal
  **Settings** dialog (Edit ▸ Settings…, `Action::EditPreferences`, no default
  shortcut). A **Filter** box searches rows by label; the **Appearance** section
  (theme, accent colour via the swatch picker, interface scale, font size,
  timeline density) edits `prefs.appearance` and saves immediately through
  `save_prefs` — preferences are UI state, never document state, so this never
  touches the command/undo system. Enums gained `ALL` / `label` helpers for the
  combo boxes. While the dialog is open, shortcuts behind the modal do not fire
  (same gate as the shortcut editor). The dialog is drawn in both the app and
  the headless audit harness. Appearance is still only stored here — applying it
  to the live interface is the next step. Tests: the action opens the dialog and
  it draws over several frames; a change persists without undo; the filter and
  the hex⇄RGB helpers behave. `fmt --check` and `clippy -p voxy-ui
  --all-targets -D warnings` clean; 301 `voxy-ui` tests pass.

- **U-E step 5: apply theme, interface scale and timeline density live.**
  `theme::apply` now takes the `Theme` and builds the visuals for dark, light
  or high-contrast (a near-black, white-text, heavy-stroke dark variant); the
  app calls it every frame from `prefs.appearance`, so switching theme in
  Settings takes effect with no restart. Interface scale is applied the same
  way via `ctx.set_zoom_factor` (`UiScale::factor`; Auto → follow the system).
  Timeline density now drives the row height: `TimelineDensity::row_height`
  (compact 20 / normal 24 / large 30 pt) rides on the timeline's `Cx`, replacing
  the former `const ROW_H`. Accent and font size remain stored-only for now
  (the accent is a `const` used across many modules; applying it live is a
  separate change the owner has not asked for). Tests: every theme applies
  without panicking; the scale factors and density heights map as expected.
  `fmt --check` and `clippy -p voxy-ui -p voxy-app --all-targets -D warnings`
  clean; 303 `voxy-ui` tests pass and `voxy-app` builds.

- **U-E step 6: first behavior preferences.** The Settings dialog gains a
  **Behavior** section surfacing three preferences that already drive
  behaviour, so they no longer need hand-editing `preferences.toml`: **Autosave
  projects** (on/off plus the interval in minutes, backed by
  `autosave_seconds`), **Show the Tip of the Day**, and **Double-click a precomp
  layer** (current tab / own tab, `PrecompOpen`). Each saves immediately through
  `save_prefs`; the rows are covered by the search filter like Appearance.
  `PrecompOpen` gained `ALL` / `label`, and the stale "edit preferences.toml"
  note on `autosave_seconds` was removed. Tests: the behavior rows are
  searchable and an autosave change round-trips. `fmt --check` and `clippy
  -p voxy-ui -p voxy-app --all-targets -D warnings` clean; 305 `voxy-ui` tests
  pass and `voxy-app` builds.

**U-E complete** (steps 1–6): a versioned, migrating, forward-compatible
preferences store; an `[appearance]` section with per-key tolerant parsing; a
searchable Settings dialog (Edit ▸ Settings…); theme, interface scale and
timeline density applied live without a restart; and a Behavior section for the
first behaviour preferences. CI to be reported per job, then a PR into `main`
(not merged without the owner).

### Deferred to later U-E-area work (design §5, not yet built)

- Apply the **accent colour** live (today it is stored and editable but the
  interface still uses the `const` violet; making it live is a cross-module
  change) and apply **font size**.
- The remaining `[behavior]` fields: default still-image duration, new-layer
  placement / length, a snapping default (today Shift toggles snapping),
  confirmations, and "new composition opens in a tab".

## U-F: customizable layout (complete)

Branch `claude/uf-layout`, started from the U-E branch tip (U-F builds on
U-E's preferences code and U-E is not yet merged). Design §5–§6. Small steps,
push after each, CI per job once at the end, one PR when green (into `main` if
U-E has merged by then, else stacked on U-E).

- **U-F step 1: workspace data model + built-in layouts (plan a, data only).**
  `panels.rs` gains three new arrangements beside `default_layout` —
  `effects_layout`, `animate_layout`, `minimal_layout` — each a distinct,
  sound arrangement of **all** panels (the dock requires every panel exactly
  once, so workspaces differ by arrangement, not by which panels are present).
  `builtin_workspaces()` lists them in menu order: **Edit, Effects, Animate,
  Minimal** (voXY's own names and layouts). `prefs.rs` gains `Workspace`
  (`name` + `layout.rs` text) and `Workspaces` (`active` + a lenient `list`),
  stored under `[workspaces]`; the default is the four built-ins with Edit
  active. Not wired to the Window menu or startup yet — that is the next step.
  Tests: every built-in layout is sound and round-trips; the workspace defaults
  round-trip through the preferences file; one unreadable workspace entry is
  dropped alone. `fmt --check` and `clippy -p voxy-ui --all-targets -D warnings`
  clean; 308 `voxy-ui` tests pass.

- **U-F step 2: workspaces wired into the app (plan a, switching).** On
  startup the app applies the **active** workspace's layout (`restore_workspace`,
  falling back to the default when the active one is missing or unsound). The
  Window menu gains a **Workspace** switcher (radio list of Edit / Effects /
  Animate / Minimal) above the panel-focus list; switching applies that
  workspace and makes it active. Dragging panels now auto-saves the live
  arrangement into the **active** workspace (replacing the old single
  `dock_layout`), and **Reset Layout** resets the active workspace to its
  built-in arrangement. A **v1 → v2 migration** folds any legacy `dock_layout`
  into the Edit workspace so upgrading users keep their arrangement.
  (Per-project `ui_state` layout and Save-as / Rename / Delete come next.)
  Tests: `restore_workspace` uses the active workspace and falls back when it is
  missing; a legacy `dock_layout` migrates into the Edit workspace. `fmt
  --check` and `clippy -p voxy-ui -p voxy-app --all-targets -D warnings` clean;
  310 `voxy-ui` tests pass and `voxy-app` builds.

- **U-F step 3: workspace management (plan a, manage).** The Window menu gains
  **Save Workspace…**, **Rename Workspace…** and **Delete Workspace**. Save and
  Rename open a small modal name prompt that rejects an empty or already-used
  name (Rename may keep the active workspace's own name); Delete is disabled for
  the last workspace and otherwise switches to the first remaining one. The list
  edits are pure, tested methods on `Workspaces` (`contains`, `add`,
  `rename_active`, `delete_active`); the app wires them plus the dock, and the
  prompt gates shortcuts while open. Tests: add / rename / delete on
  `Workspaces`, including keeping the last one. `fmt --check` and `clippy
  -p voxy-ui -p voxy-app --all-targets -D warnings` clean; 311 `voxy-ui` tests
  pass and `voxy-app` builds.

- **U-F step 4: per-project layout in `ui_state` (plan a, complete).** A
  project now remembers its own dock arrangement: `compat::to_ui_state` writes
  an optional `layout` key and `layout_from_ui_state` reads it (UI-only, no
  project-format change). `EditorState` keeps the live layout in
  `current_layout` (saved into the project's `ui_state`) and exposes a
  `pending_layout` set on open; the app keeps `current_layout` in sync and, the
  frame after an open, applies a project's saved layout **over** the active
  workspace (design §6). Global workspaces still track the latest arrangement;
  a project with its own layout wins on open. Tests: the layout round-trips
  through `ui_state` and is optional; a saved project offers its layout on
  open. `fmt --check` and `clippy -p voxy-ui -p voxy-app --all-targets -D
  warnings` clean; 313 `voxy-ui` tests pass and `voxy-app` builds. **Plan a
  (workspaces) is complete.**

- **U-F step 5: close and reopen every panel (plan b).** Panels now show a
  close button and can be closed, except the last one (so the dock is never
  empty — `Panels.closeable` is false when a single panel remains). A layout
  is no longer required to contain every panel: `layout::sound` keeps the
  no-duplicate and well-formed checks but accepts a missing panel as simply
  closed, and the old auto-re-add (`ADDED_LATER` / `add_new_panels`) is gone.
  The Window menu lists every panel with a tick for the open ones: clicking an
  open panel focuses it, clicking a closed one reopens it (into the first
  leaf). Tests: a closed panel is accepted and stays closed through a round
  trip; the existing soundness / duplicate / broken-tree checks still hold.
  `fmt --check` and `clippy -p voxy-ui -p voxy-app --all-targets -D warnings`
  clean; 312 `voxy-ui` tests pass and `voxy-app` builds.

- **U-F step 6: interface level (plan c).** New `[interface] level` preference
  (`InterfaceLevel`: simple / standard / advanced, default standard, lenient
  parse) with a `shows_advanced()` helper (false only at Simple). The Settings
  dialog gains an **Interface** section to choose the level. First pro-option
  gated: the Composition Settings **Advanced** tab (pixel aspect, drop-frame,
  resolution…) is hidden at the Simple level, which forces the Basic tab. More
  options can be gated the same way incrementally. Tests: the level defaults to
  Standard and a bad value falls back; `shows_advanced` is false only at Simple;
  the comp dialog forces Basic at Simple. `fmt --check` and `clippy -p voxy-ui
  -p voxy-app --all-targets -D warnings` clean; 314 `voxy-ui` tests pass and
  `voxy-app` builds.

- **U-F step 7: shortcut keymap presets (plan d, part 1).** New
  `KeymapPreset` (voXY default / After Effects style). voXY resets to the
  built-in defaults; After Effects style layers a handful of AE shortcuts
  (new solid `Ctrl+Y`, new adjustment `Ctrl+Alt+Y`, composition settings
  `Ctrl+K`, remove all effects `Ctrl+Shift+E`, select all `Ctrl+A`) over the
  defaults, each **assigned** so the result is conflict-free. A **Preset** combo
  in the Keyboard Shortcuts dialog applies one. (Search, conflict notices and
  per-action Reset already existed in that dialog.) Tests: applying voXY
  restores defaults, After Effects sets its shortcut, and a preset leaves no
  conflicts. `fmt --check` and `clippy -p voxy-ui -p voxy-app --all-targets -D
  warnings` clean; 315 `voxy-ui` tests pass and `voxy-app` builds.

- **U-F step 8: shortcut keymap import / export (plan d, part 2 — plan d
  complete).** The `Dialogs` trait gains `export_keymap` / `import_keymap`
  file pickers (native TOML; `None` by default so headless tests are
  unaffected). `EditorState::export_keymap` writes the current overrides (only
  what differs from the defaults) as TOML; `import_keymap` resets to defaults,
  loads the file's bindings, saves to preferences, and the dialog reports how
  many were applied — warning, via `Keymap::conflicts`, when the imported map
  introduces clashes. **Import…** and **Export…** buttons sit in the Keyboard
  Shortcuts dialog. Test: a rebound keymap exports to a file and imports into a
  fresh state with the binding intact. `fmt --check` and `clippy -p voxy-ui
  -p voxy-app --all-targets -D warnings` clean; 316 `voxy-ui` tests pass and
  `voxy-app` builds. **Plan d (shortcut-editor upgrades) is complete.**

- **U-F step 9: live accent colour (plan e).** `theme::apply` now takes the
  accent colour and tints the egui selection, link and hover visuals with it;
  the app passes `theme::accent_color(&prefs.appearance.accent)` each frame, so
  the accent chosen in Settings takes effect live. A full live accent would be
  a large refactor (`ACCENT` is a `const` painted by hand in ~8 modules), which
  the owner gated out — so bespoke-painted accents keep the brand violet and
  this applies the accent only at the one global point, with no refactor.
  Tests: `accent_color` parses `#RRGGBB` or falls back; every theme still
  applies. `fmt --check` and `clippy -p voxy-ui -p voxy-app --all-targets -D
  warnings` clean; 317 `voxy-ui` tests pass and `voxy-app` builds.

**U-F complete** (steps 1–9): named global workspaces (built-ins, switching,
Save / Rename / Delete, Reset Layout, v1→v2 migration) with per-project layout
in `ui_state`; close & reopen every panel from the Window menu; an interface
level that hides pro-only options; shortcut-editor upgrades (presets, keymap
import / export, on top of the existing search / conflict notices / per-action
reset); and a live accent at the global visuals. CI per job to follow, then one
PR (not merged).

### Deferred (noted, not in U-F)

- Unifying the bespoke-painted accents (the `const ACCENT` call sites) so the
  accent preference recolours the whole interface, not just the egui visuals.

## C2: Effects & Presets browsing (done, this branch)

Branch `claude/c2-effects-browsing`, from `origin/main` (the panel and the
registry are on `main`; PR #11 only touches the Project panel, so this PR is
not stacked on it). Task C2 of `docs/ORCHESTRATION.md`.

- **Shared search index** (`voxy-core/src/search.rs`, UI-free, no GPU/FFmpeg):
  `SearchIndex::new(Vec<SearchEntry>)`, `search(query, Mode)` / `find(query,
  Mode)` return ranked hits. Every word must match; scores rank name (exact,
  prefix, word start, substring) above keywords, then category, then
  description; ties by shorter name, name, ID. `Mode::Fuzzy` adds
  letters-in-order matching in the name (for the FX Console, C3, and the
  command palette, C4); the panel uses `Mode::Substring`. A blank query lists
  everything by name. The registry feeds it: `EffectDef::search_entry()`,
  `EffectRegistry::search_index()`, and `registry::builtin_keywords` (a test
  requires keywords for every built-in; OpenFX plugins contribute their
  identifier and group-path parts). `EffectsPanel::index()` caches one index
  per registry for C3/C4 to share.
- **Preferences** `[effects] favorites / recents` (`EffectsPrefs` in
  `voxy-ui/src/prefs.rs`): effect type IDs, recents newest first and capped at
  12, repeats and blanks dropped on load, one bad entry costs only itself. An
  additive section, so the preferences schema version is **not** bumped (an
  older build keeps the section as unknown keys). Not in the project file, so
  no project-format change. Recording a use or toggling a star saves at once
  and is never an undo step; applying the effect itself still goes through
  `AddEffect` as before.
- **Panel** (`effects_browse.rs` builds the data, `effects_panel.rs` draws it):
  Favorites and Recently used on top, then Presets, then the category tree
  (built-ins in their order, plugin group paths like `Filter/Color` nested,
  a plugin group named like a built-in category shares its folder); while a
  search is active, one ranked list with the folder shown after each name.
  Star toggle on every row (painted, original) and in the context menu.
  Description on hover, plus the apply hint. **Greyed rows**: a blocklisted
  plugin (reason from the runtime, with the Retry hint), a favourite or
  recent whose effect is not installed, and an "Unavailable plugins" group
  for bundles that failed at start-up (`ofx_problems`), each with the reason
  on hover and beside it. Greyed effects cannot be double-click applied or
  dragged (the status bar shows the reason); previously a blocked effect
  could be applied and passed images through, which is no longer offered from
  the panel (an existing instance in a project is unchanged).
- **Tests** (headless): search ranking and matching (name / category /
  keywords / description, case, multi-word, fuzzy, non-ASCII, ties) and the
  registry feed (`voxy-core`); recents order and cap, favourites toggle and
  save/load without a version bump, tidy-on-load (`prefs`); tree shape,
  ranked results, favourites/recents, blocked and failed-plugin reasons,
  missing favourites, preset filtering (`effects_browse`); recents recorded
  on apply and untouched by undo, favourite toggles save to disk and never
  change the document revision, every section draws headless, the index is
  reused until the registry changes (`effects_panel`).
- **Not verified here** (no display): how the rows, stars, folder icons and
  greyed text look and feel, hover tooltip placement, double-click vs star
  click on small rows. The owner should eyeball the Effects & Presets panel
  with a few favourites, a blocked plugin and a failed bundle.

### Found along the way (C2)

- `cargo clippy -D warnings` on main (Rust 1.100) fails on `map_unwrap_or` at
  `voxy-core/src/command/precomp.rs:150` and `voxy-core/src/registry.rs`
  (existing `resolve_effect` code) and more; PR #12 fixes those. Run here with
  `-A clippy::map_unwrap_or`.
- `voxy-ui/src/tabs_ui.rs:116` trips `clippy::needless_range_loop` on Rust
  1.100 (not touched by C2; run with `-A clippy::needless_range_loop`).
- The OpenFX start-up problems (`ofx_problems`) are keyed by bundle path, not
  effect type, so a failed bundle cannot be matched to a favourite of its
  effect; such a favourite shows as "Not installed, or its plugin did not
  load".

## C4: Command palette and shortcuts cheat sheet (done, this branch)

Branch `claude/c4-command-palette`, **stacked on `claude/c2-effects-browsing`
(PR #18)** for the shared search index; retarget the PR to `main` once #18
merges. Task C4 of `docs/ORCHESTRATION.md`.

- **Command palette** (`voxy-ui/src/palette.rs`, drawn; `command_list.rs`,
  UI-free logic): `Action::EditCommandPalette` (`edit.command_palette`), default
  **Ctrl+K on Windows/Linux, Cmd+K on macOS** (the table's command key), in
  Edit > Command Palette and rebindable in the shortcut editor. It opens even
  while a text field has focus (like the file commands) and the same shortcut
  closes it. A popup over every action in the table: name, category, current
  shortcut (the live keymap), greyed with the reason (the same one the menus
  show) when it cannot run. Fuzzy search with the C2 index
  (`Mode::Fuzzy`: name beats keyword beats category, letters-in-order in the
  name; the shortcut text and the action ID's words are keywords, so `ctrl+s`
  finds Save). Empty query: recent commands first (newest first), then the
  rest by category in menu-bar order. With a query, a recent command wins a
  tie only. Up/Down move (wrapping), Enter runs, Esc closes, click runs.
  Enter or a click on a greyed row runs nothing and shows its reason in the
  footer; the palette stays open.
- **Same code path**: a chosen command goes
  `EditorState::perform_from_palette` -> `availability` check (as the shortcut
  dispatcher) -> `perform`, the function every menu item and shortcut ends in,
  so undo is identical (`a_command_run_through_the_palette_is_the_direct_path_...`
  compares the documents and the undo result).
- **Recents** live in preferences, `[commands] recents` (action IDs, newest
  first, capped at 8, repeats and blanks dropped on load). Additive section,
  so the preferences schema version is **not** bumped and there is **no
  project-format change**. Only commands run from the palette are recorded
  (recording every shortcut press would fill the list with Play/Pause and frame
  steps); saved at once, never an undo step, unchanged by undo.
- **Cheat sheet** (`cheat_sheet.rs`): `Action::HelpShortcutCheatSheet`
  (`help.shortcut_cheat_sheet`, no default shortcut), Help > Keyboard Shortcuts.
  A window with a search box (substring, plus shortcut text) listing command,
  category and current shortcuts for every action; "Not set" for an unbound one.
  It reads the live keymap each frame, so a rebound or reset shortcut shows at
  once. A reference only; editing stays in Edit > Keyboard Shortcuts….
- **Conflicts**: `Keymap::conflicts` found **one**: Composition Settings
  already held Ctrl/Cmd+K by default. The palette takes Ctrl/Cmd+K (the
  convention) and **Composition Settings' default moves to Ctrl/Cmd+Shift+K**
  (free); the default keymap again has no conflicts (test
  `the_command_palette_defaults_to_ctrl_or_cmd_k_and_nothing_else_uses_it`).
  A user who never rebound Composition Settings gets the palette on Ctrl+K
  where they had Composition Settings; saved overrides are untouched. The
  "After Effects style" preset still gives Ctrl+K to Composition Settings (as
  before), which takes it from the palette, so that preset also gives the
  palette **Ctrl+Shift+P** (free). The Tip of the Day for Composition Settings
  was shortened to stay within two lines with the longer shortcut. Also: on
  every platform egui's text fields treat the Ctrl modifier + K as "delete to
  end of line"; on Windows and Linux (Ctrl is the command key) the dispatcher
  consumes Ctrl+K before a text field sees it, so it opens the palette instead;
  on macOS Cmd+K is a different modifier and is untouched.
- **Tests** (headless): fuzzy ranking over the real action table, category
  order, recents first / newest first / unknown and repeated IDs / tie-break,
  disabled actions listed with reason and never `runnable`, live-keymap
  shortcuts (rebound shortcut searchable, old one not), cheat sheet blank and
  filtered lists, selection stepping (`command_list`); opening through the
  action table, Enter / Esc / Ctrl+K toggle / arrows on a headless egui frame,
  greyed Enter stays open with the reason, palette run == direct run and one
  undo step, a command that cannot run is neither run nor remembered, recents
  saved and reloaded (`palette`); the cheat sheet paints a rebound shortcut and
  "Not set" and never edits the document or keymap (`cheat_sheet`); recents
  order / cap / persistence without a version bump / tidy-on-load (`prefs`);
  default shortcut and preset (`actions`).
- **Not verified here** (no display): how the popup looks and feels (row
  spacing, selection colour, hover tooltip, scroll-into-view while holding an
  arrow key), keyboard focus in the search box on every platform, the macOS
  Cmd+K key itself (only the shortcut's formatting is tested), and the
  cheat sheet window's size and scrolling. Owner: open the palette with an
  empty project (greyed commands) and with a layer selected.
- **Likely merge-conflict spots with C3 (FX Console)**: `actions.rs` (both
  append enum variants, `ALL` entries and `def` arms at the end),
  `state.rs` (new `EditorState` fields next to `settings`, and new `perform`
  arms after `EffectSplit`), `app.rs` (the `dialogs()` list, the
  `shortcuts()` guard, a menu line), `lib.rs` (the `mod` list) and possibly
  `prefs.rs` (a new section field before `unknown`). All additive.

### Found along the way (C4)

- Nothing new beyond the C2 items (`map_unwrap_or` and `needless_range_loop`
  clippy failures on Rust 1.100, run here with `-A` for those pre-existing
  sites only).

## Next, in order (UX overhaul)

1. **U-E — preferences foundation** — **complete** (see the U-E section above;
   pending the per-job CI report and a PR into `main`).
2. **U-F — customizable layout** — next, not started (plan above). Then
   **U-G … U-I** browsing (project-panel views and navigation, command palette),
   in that order.
3. **Shape layer milestone** — its own milestone *after* U-D. Needs a short
   design note (new `LayerKind`, rendering, project-format bump written only
   when a project contains shapes, older builds refusing it as
   newer-than-supported) and the **owner's approval before any code**. Text
   layers remain deferred (`deferred.md`).
4. **Markers (in U-H)** — build with a project-format bump **written only when a
   project contains markers**, so older builds refuse those files as
   newer-than-supported and marker-free projects keep their version. A short
   marker note (what is stored, migration, tests) comes first. Approved in
   principle; the format change still wants the owner's explicit sign-off.
5. **§8 After-Effects familiarity** — 8.1 / 8.3 / 8.5 first, then 8.2 / 8.4 as
   small groups, after U-H.
