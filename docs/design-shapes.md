# voXY shape layers: design note (F1)

Status: **draft, awaiting the owner's approval.** No shape code exists yet.
F2 to F5 (section 12) start only after this note is approved, with the
answers to section 14 recorded here.

Scope: a new layer kind that draws resolution-independent vector shapes
(rectangle, ellipse, polygon/star, free bezier path) with fills and strokes,
animatable through the existing property and keyframe system, rendered on
the GPU with vello, and saved in the project file only when a project
contains shapes. Text layers, gradients, groups, trim paths, repeaters and
per-item blend modes are out of scope for v1 (section 13).

Starting point, checked against `main`:

- `voxy-core` has no geometry dependency (only `glam` and `libm`); `Value`
  has no path type; `LayerKind` has Solid, Image, Video, Precomp,
  Adjustment and Placeholder. Note that `voxy-core/src/shapes.rs` already
  exists and holds the **parametric easings**; shape-layer code therefore
  goes in a new module, `shape_layer.rs`, to avoid confusion.
- `voxy-vector` exists and only pins `vello = 0.11.0`, so that vello and
  eframe share `wgpu = 30`; `voxy-render` statically asserts it is the same
  `wgpu`. `kurbo 0.13.1` and `i_overlay 9.0.1` are workspace dependencies
  that no crate uses yet. Nothing is rasterized with vello today.
- The render plan (`voxy-render/src/plan.rs`) composites `DrawSource`s;
  layers with effects become a `ChainPlan` rendered in layer-local pixels at
  `ChainPlan::scale`. Effect mattes and layer inputs take a plain
  `DrawSource` (never a chain).
- Layer masks and track mattes are **not built**. Their slots are reserved
  in the render order (design-proposal §4.2, design-effects-ofx §3.1):
  source, masks, effects, track matte, transform and composite.

## 1. Layer kind and what it holds

```rust
LayerKind::Shape { items: Vec<ShapeItem> }   // index 0 = drawn on top

pub struct ShapeItem {
    pub id: ShapeItemId,          // from the document's id counter
    pub name: String,             // "Rectangle 1", "Path 3", ...
    pub visible: bool,
    pub geometry: Geometry,
    pub transform: Transform,     // same struct as the layer transform, own keys
    pub fill: Option<Fill>,
    pub stroke: Option<Stroke>,
}

pub enum Geometry {
    Rect    { position: Property, size: Property, roundness: Property },
    Ellipse { position: Property, size: Property },
    Star    { kind: StarKind /* Polygon | Star */, position: Property,
              points: Property, rotation: Property,
              outer_radius: Property, inner_radius: Property,
              outer_roundness: Property, inner_roundness: Property },
    Path    { path: Property /* Value::Path */ },
    // F5: Combine { op: BoolOp, children: Vec<ShapeItem> }  (section 9)
}
```

v1 is a **flat list of items**, each with its own fill and stroke. Items
paint bottom-up (last item first); inside one item the fill paints first,
then the stroke. A `group` item type is reserved in the format for later
(AE-style groups with shared paints, section 14 Q1).

The layer has no intrinsic size. Item geometry lives in layer-local pixels
around the layer origin; "New > Shape Layer" puts the layer's position at
the composition centre with anchor (0, 0), so a rectangle drawn at (0, 0)
appears centred. `Layer::properties()` returns every item property too, so
keyframe UI, "uses parametric easing" checks and validation see them with
no special cases.

## 2. Path model

A new value type in `voxy-core` (plain data, no kurbo):

```rust
Value::Path(Arc<PathValue>)                 // ValueKind::Path
pub struct PathValue { pub closed: bool, pub nodes: Vec<PathNode> }
pub struct PathNode {
    pub point: DVec2,       // layer-local px (inside the item's transform)
    pub tan_in: DVec2,      // relative to point; (0,0) = no handle
    pub tan_out: DVec2,     // relative to point
    pub smooth: bool,       // editing hint only: handles stay collinear
}
```

Segment *i* is the cubic `point[i], point[i]+tan_out[i],
point[i+1]+tan_in[i+1], point[i+1]`; a closed path adds the segment from the
last node to the first. Relative tangents make a dragged node carry its
handles and interpolate well. `smooth` never changes geometry, so it holds
(not interpolated) between keys. Per-vertex data in v1 is exactly point,
two tangents and the smooth flag; per-vertex width or colour is not v1.

**Primitives to bezier** is pure `voxy-core` code (needed by "Convert to
Path" and by morphing) using `libm` sin/cos as in `shapes.rs`, so it is
bit-identical on every platform. Ellipse: 4 nodes, handle length
`0.5522847498 × radius`. Rounded rectangle: 8 nodes with the same constant
on the clamped corner radius (`min(roundness, w/2, h/2)`), 4 nodes when 0.
Star: `2 × points` nodes, polygon: `points` nodes, roundness as tangent
length proportional to the perimeter step (AE-like). `points` is a scalar
rounded half away from zero, clamped to 3..=100.

### 2.1 Animation

Every geometry, transform, fill and stroke parameter is an ordinary
`Property` with a descriptor (keys like `shape.rect.size`,
`shape.star.points`, `shape.path`, `shape.transform.position`,
`shape.fill.color`, `shape.stroke.width`). They keyframe through the
existing `KeyframeTrack`, with every `Interp` including the five
parametric easings and bezier ease handles, and appear in the timeline
under their item. Item positions are spatial (motion paths) like
`transform.position`. A path property keyframes **as one value** (like AE's
"Path"), never vertex by vertex. Its keys carry the usual ease; the graph
editor shows a path's progress `f(u)` (0 to 100 %), since a path has no
single number to plot.

Not animatable (plain fields, edited by commands): item visibility, fill
rule, cap, join, star kind, closed flag (it follows the left key; see
2.2), smooth flags.

### 2.2 Morphing between keys (v1 rule)

At progress `p = f(u)`, for keys A and B:

1. **Same node count:** each node's `point`, `tan_in` and `tan_out` are
   mixed component-wise with the existing `mix` (exact at `p = 0` and
   `p = 1`, overshoot allowed). `closed` and `smooth` hold A's value.
2. **Different counts:** the path with fewer nodes is subdivided until the
   counts match. Each step splits the currently longest segment (length of
   its control polygon; ties go to the lowest index) at `t = 0.5` with
   de Casteljau. A split at 0.5 adds a node **without changing the shape**,
   so the key itself still looks exactly as authored. Then rule 1 applies.
   This runs on the fly in evaluation; the stored keys are never changed.
3. **Correspondence** is by index from node 0. No automatic rotation or
   matching in v1: F4 adds "Set First Vertex" so the user fixes a twisting
   morph, as in AE. Automatic best-rotation matching is a later option.
4. Open vs closed keys: `closed` holds A's value; the geometry still morphs.

Rule 2 is deterministic, total and cheap (at most 4096 nodes, section 7).
Property tests: the path equals A at `p = 0` and B at `p = 1` (after
subdivision, which preserves geometry), node counts match, splitting never
moves existing nodes.

## 3. Fills and strokes

| | v1 | Later |
|---|---|---|
| Fill | `color` (Color, linear straight alpha), `opacity` (0 to 1), `rule` nonzero / even-odd | Linear and radial gradients (needs `Value::Gradient`, design-proposal §3.2) |
| Stroke | `color`, `opacity`, `width` (0 to 10 000 px), `cap` butt / round / square, `join` miter / round / bevel, `miter_limit` (1 to 100), dash (below) | Gradient strokes, variable width, "stroke below fill", trim paths |

Dash: an optional `dash` with up to 4 lengths (dash, gap, dash, gap) and an
`offset`, all animatable scalars; an all-zero pattern means solid. It is
cheap because vello and kurbo stroke dashes natively (section 14 Q4). An
item with neither fill nor stroke draws nothing but still serves as a
geometry for "Convert to Path" and booleans.

## 4. Transforms

Each item has its own transform with the layer formula
`T(position) · R(rotation) · S(scale) · T(−anchor)` and an `opacity` that
multiplies the fill and stroke alpha (each paint separately, so a
half-transparent item shows its stroke over its fill; an offscreen item
group is not needed for that). The full map of a node to the output is
`output_from_local(layer, parents, preview scale) · item transform`. Strokes
are stroked in item space and then transformed, so a non-uniform item or
layer scale stretches the stroke (AE behaviour). Parenting, the layer
transform and the layer opacity are unchanged from today.

## 5. Blend modes, effects, masks and mattes

- **Blend mode and opacity** apply to the rendered shape layer as a whole,
  like any layer (format 0.7.0 rules). Per-item blend modes are not v1.
- **Effects** apply to the rendered shape layer like any layer, through the
  existing `ChainPlan` in layer-local space. The shape source is
  rasterized into the chain's source texture over the geometry bounds
  (section 6.3).
- **Masks (G2)** will use the same `PathValue`, the same morph rule and the
  same vello coverage rasterizer, so a mask path and a shape path animate
  identically, and "copy a shape path, paste as a mask" is a value copy.
  On a shape layer, masks sit in the reserved slot (after the source,
  before effects), as on every layer.
- **Track mattes (G2):** a shape layer can be a matte source and can have a
  matte. A matte source is rendered with its effects and transform, as for
  any layer, so nothing shape-specific is needed there.
- **Effect mattes and layer inputs (today):** the shape source is a new
  plain `DrawSource::Shape`, which `LayerInput` accepts. So from F3 a shape
  layer already works as an effect matte (alpha or luma) and as a
  Displacement Map or transition input, with no extra code.

## 6. Rendering with vello (F3)

### 6.1 Where it lives

| Crate | Adds |
|---|---|
| `voxy-core` | Model, `Value::Path`, primitives to bezier, morph, evaluation into `EvaluatedContent::Shape { items: Vec<EvaluatedShapeItem> }` (every property resolved, geometry as `PathValue` in item space). No GPU. |
| `voxy-vector` | Converts evaluated items to `kurbo::BezPath` and `kurbo::Stroke`; bounds (geometry plus half width times the miter factor); a `CoverageRasterizer` that owns one `vello::Renderer` (created lazily, on first shape layer, on the shared `wgpu::Device`). |
| `voxy-render` | `DrawSource::Shape { shape: Arc<ShapePlan>, opacity }`; `ShapePlan` holds the items, paints and the local-to-raster transform, with a content key from exact bits; a `shape_paint.wgsl` pass. |

### 6.2 Coverage, then colour in the working space

vello 0.11 renders only into `Rgba8Unorm` storage textures, while voXY
composites in `Rgba16Float`, premultiplied, in the project working space.
So vello never produces final colour. For each paint (one fill or one
stroke) vello draws the path in opaque white into an `Rgba8Unorm` coverage
texture; alpha is the coverage. The `shape_paint` pass then composites
`working_premultiplied(color) × opacity × coverage` with "over" into the
layer's `Rgba16Float` target, in paint order.

- **Working space:** coverage is a fraction, independent of colour space.
  Linear and SrgbCompat differ only in how the paint colour is encoded
  (the existing `working_premultiplied`) and in where the "over" happens,
  exactly as for solids today. Anti-aliased edges are therefore physically
  correct in linear projects and match browser-style rendering in
  SrgbCompat projects.
- **Precision:** 8-bit coverage gives 256 edge levels, which is what
  analytic AA delivers anyway; colour stays 16-bit float. Gradients later
  are evaluated in the paint shader, not by vello, for the same reason.
- **Anti-aliasing:** `AaConfig::Area` (analytic) for preview and export.
  Because every paint is rasterized alone, vello's conflation artefacts
  only remain inside a single self-overlapping path. No MSAA.
- **Batching:** v1 renders one coverage texture per paint, reused from a
  pool. If profiling shows dispatch cost, F3 packs all paints of a layer
  into tiles of one atlas texture and runs vello once per layer.

### 6.3 Resolution and offscreen targets

- **No effects, Normal blend, no matte:** the shape is rasterized straight
  at the output pixel grid with the full `output_from_local` transform, so
  it stays sharp at any layer scale (AE's "continuously rasterize" is
  always on). The raster rectangle is the transformed bounds clipped to
  the output; the paint pass writes into the composition target.
- **With effects or as a layer input:** the chain needs a layer-local
  source. The shape is rasterized in layer pixels at
  `scale = preview scale × k`, where `k` is the layer's largest world
  scale factor clamped to 1..=4 and rounded up to a quarter. Effects
  already scale their radii by the chain scale, so a blur looks the same
  but the shape is sharp. The raster rectangle is the local bounds
  intersected with the inverse-mapped composition plus the effects' ROI
  padding, and capped at 8192 px per side (larger is clipped, with a
  status note).
- The chain's `source_size` becomes a rectangle with an origin, because
  shape bounds can be negative. The kernels already work on regions with
  an origin, so only the source description in `ChainPlan` changes.

### 6.4 Determinism and goldens

- Geometry on the CPU is deterministic (`libm`, no FMA, fixed order).
  vello's GPU pipeline uses atomics for binning; its output must still be
  bit-identical across repeated renders on one machine and driver (Q4 in
  the design proposal). F3 includes a test that renders the same frame
  twice and compares bits; if that fails on some driver, goldens keep the
  existing tolerance and the failure is reported to the owner.
- **Goldens are Linux CI only** (lavapipe, `VOXY_REQUIRE_GPU=1`), with the
  existing `Tolerance`, as for every other golden. On Windows and macOS
  they run only against a local adapter and are skipped in CI. No
  `vello_cpu` cross-check in v1 (section 14 Q6).
- Golden set (small PNGs): each primitive with fill and stroke, caps and
  joins grid, dash, even-odd vs nonzero, a morph at three progress values,
  a scaled-up layer (sharpness), a shape with a blur, a shape as an effect
  matte, linear vs SrgbCompat.
- Content keys: `ShapePlan` hashes every node and paint parameter as exact
  bits, the AA mode and the raster scale, so static shapes are cached
  across frames like static layers today.

## 7. Project format (F2)

Written **only when a project contains at least one shape layer**. The
version is a slot, chosen when F2 merges: the next minor after the newest
version on `main` at that time (0.8.0 is labels in PR #21; markers will
probably take the next one). The code uses a named constant
`SHAPES_VERSION`, never a literal in the note.

**Rule for several features** (to be written into `voxy-format.md` by F2):
`required_version(doc)` is the **maximum** of the versions of the features
the document actually uses (base 0.5.0, parametric 0.6.0, effects 0.7.0,
labels 0.8.0, markers, shapes, ...). F2 turns today's if-chain into a
table of `(version, uses(doc))` and takes the maximum, so features are
independent and order-free, and two branches adding features only clash on
a constant. `FORMAT_VERSION` is the largest entry. Older builds refuse any
newer file with the existing "newer than supported" message; no partial
loading. No migration is needed: every older file is valid content.

```json
{ "type": "shape", "items": [
  { "id": 51, "name": "Rectangle 1", "visible": true,
    "geometry": { "type": "rect", "position": <Property shape.rect.position>,
                  "size": <Property shape.rect.size>, "roundness": <Property shape.rect.roundness> },
    "transform": { "anchor": ..., "position": ..., "scale": ..., "rotation": ..., "opacity": ... },
    "fill":   { "rule": "nonzero", "color": <Property>, "opacity": <Property> },
    "stroke": { "cap": "butt", "join": "miter", "width": <Property>, "color": <Property>,
                "opacity": <Property>, "miter_limit": <Property>,
                "dash": { "lengths": [<Property> x 1..4], "offset": <Property> } } } ] }
```

`geometry.type` is `rect`, `ellipse`, `star` (with `"kind": "polygon" |
"star"`) or `path` (with `"path": <Property shape.path>`). `fill`,
`stroke` and `dash` are absent when off. New property value type:

`{ "type": "path", "value": { "closed": true, "nodes": [ { "p": [x, y], "in": [dx, dy], "out": [dx, dy], "smooth": true } ] } }`

with `in`, `out` and `smooth` optional (default zero, zero, false).

**Validation** (on load and before save; out of range makes the file
invalid, values are not re-clamped on load, as today): at most 256 items
per layer; a path value has 1 to 4096 nodes and at most 65 536 nodes per
layer summed over all keys; all numbers finite and `|coordinate| ≤ 10⁶`;
size, radii, width and dash lengths ≥ 0 and ≤ 10⁵; roundness ≥ 0;
`points` 3 to 100; `miter_limit` 1 to 100; opacity 0 to 1; item IDs unique
across the document; unknown `geometry.type`, `rule`, `cap` or `join`
values are invalid (a newer feature always comes with a newer version).

## 8. Commands and undo (F2)

Every edit is one `Command`, one undo step; continuous drags carry a
`merge_key` (property plus interaction) and collapse into one step.

| Command | Notes |
|---|---|
| `AddShapeLayer { comp, item }` | Layer at comp centre, with one item; selects it. |
| `AddShapeItem`, `RemoveShapeItems`, `DuplicateShapeItems` | Removing the last item leaves an empty shape layer (allowed). |
| `ReorderShapeItem`, `RenameShapeItem`, `SetShapeItemVisible` | |
| `SetFill { item, Option<Fill> }`, `SetStroke { item, Option<Stroke> }` | Add or remove a paint (new paint gets default properties). |
| `SetFillRule`, `SetStrokeCap`, `SetStrokeJoin`, `SetStarKind` | Plain fields. |
| `SetProperty` (existing) | Every animatable value, including whole paths. Merges while dragging. |
| `EditPathNodes { prop, time, edit }` | Move nodes or handles (merges), insert node on a segment (exact split), delete nodes, toggle smooth, close/open, set first vertex. Writes a key at `time` if the property is keyframed. |
| `ConvertToPath { items }` | Primitive to free path at the current time (section 14 Q7). |
| `CombineItems` / `ReleaseCombine` (F5) | Section 9. |

Headless tests cover every command: apply, undo, redo, merge, the
"unchanged document records no step" rule, and invalid input refused
without changing the document.

## 9. Boolean operations (F5)

`Geometry::Combine { op: Union | Subtract | Intersect | Exclude, children }`,
live (re-evaluated every frame, so animated children keep animating).
Children are flattened to polylines at a tolerance of 0.1 output pixel
(scaled by the raster scale, and part of the content key), combined with
`i_overlay` (integer fixed-point core, deterministic), and the result is
filled and stroked like any geometry. "Release" restores the children;
"Convert to Path" on a combine bakes the current frame into a path with
corner nodes only (capped at 4096 nodes; refused with a message above
that). Path interpolation rules stay those of section 2.2.

## 10. UI scope (F4)

- **Tools** in the viewport toolbar: Pen (G), Rectangle / Ellipse / Star
  (Q cycles), with the existing selection tool. Exact keys are checked
  against the keymap for conflicts before F4 ships.
- **Pen:** click adds a corner node, click-drag pulls symmetric handles,
  click on the first node closes, Enter or Esc ends; on a selected path,
  click on a segment inserts a node, Alt converts corner/smooth, Ctrl/Cmd
  click deletes. Each committed node is one undo step.
- **Node editing:** marquee and shift selection of nodes, drag nodes and
  handles (merged steps), Delete removes nodes, arrow keys nudge.
  Overlays: item outlines, nodes, handles, item bounding box with the item
  transform gizmo.
- **Properties panel:** shape items as a list (add, remove, reorder,
  rename, visibility) and per item Geometry, Transform, Fill and Stroke
  groups with keyframe toggles, enum pickers and colour swatches. Timeline
  rows nest the same groups under the layer.
- **Menus:** Layer > New > Shape Layer; Layer > Shape > Add Rectangle,
  Ellipse, Star, Path; Convert to Path; Set First Vertex; and F5's
  Combine submenu. Context menus repeat these. Everything is an action in
  the action table, so the shortcut editor and command palette pick it up.

## 11. Dependencies and licences

| Crate | Version | Licence | Status |
|---|---|---|---|
| `vello` (+ `vello_encoding`, `vello_shaders`, `peniko`, `skrifa`) | 0.11.0 | Apache-2.0 OR MIT | Already in the tree and in `third-party-licenses.md`. |
| `kurbo` | 0.13.1 | Apache-2.0 OR MIT | Already in the tree. |
| `i_overlay` | 9.0.1 | MIT OR Apache-2.0 | Workspace entry, unused until F5. |
| `i_float` 5, `i_shape` 5, `i_tree` 0.19, `i_key_sort` 0.11 | | MIT | Pulled by `i_overlay` (rayon is optional and stays off). |

All are on the `deny.toml` allow-list and fit `LICENSING.md`; no new
licence class. F5 regenerates `third-party-licenses.md` and runs
`cargo deny check`. vello stays pinned in lock-step with `wgpu` and egui
(README "Pinned GPU stack").

## 12. Milestones, steps and estimates

Estimates are agent working days, each step a pushed commit.

**F2: model, commands, format (O), about 4 days.**
1. `Value::Path`, `PathValue`, JSON, validation, interpolation with the
   morph rule; unit and property tests.
2. `ShapeItem`, `Geometry`, `Fill`, `Stroke`, `LayerKind::Shape`,
   descriptors, `Layer::properties()`; primitives to bezier with exact tests.
3. Evaluation into `EvaluatedContent::Shape`; the planner skips it (draws
   nothing) until F3.
4. Version table refactor, `SHAPES_VERSION`, docs/voxy-format.md section;
   tests: shape-free projects keep their version, shape projects get the
   slot, older-version refusal, round trip byte-stable.
5. Commands from section 8 (without combine) with headless undo tests.

**F3: rendering and goldens (O), about 4 days. Goldens Linux GPU only.**
1. `voxy-vector` conversion and bounds (CPU tests).
2. `CoverageRasterizer` (lazy vello renderer) and `shape_paint.wgsl`;
   direct output-space path.
3. Chain path with scale `k`, origin offset, `DrawSource::Shape` as a
   layer input and effect matte.
4. Content keys, the bit-identical twice-render test, the golden set.

**F4: UI (S), about 5 days.** Tools and overlays; pen; node editing;
properties panel and timeline rows; menus and actions; UI tests where the
existing harness allows.

**F5: booleans and path rules (S), about 3 days.** `Combine` geometry and
commands, i_overlay integration, Convert to Path for combines, licence
regeneration, goldens for the four operations, morph regression tests.

## 13. Risks

1. **vello is pre-1.0 and 8-bit only.** Mitigated by using it for coverage
   only; a vello bump stays tied to the `wgpu`/egui pin.
2. **vello on lavapipe** may be slow or have driver issues in CI. F3 step 2
   checks this first; pipelines compile once per run, lazily.
3. **Determinism of vello's atomics** (6.4). Tested explicitly; fallback is
   tolerance, reported to the owner.
4. **Large or extreme geometry** (huge scale, thousands of nodes) can cost
   memory and time. The caps in sections 6.3 and 7 bound it.
5. **Morph quality:** index correspondence can twist. Accepted for v1;
   "Set First Vertex" is the fix, auto-matching is later.
6. **Scope creep** toward AE's full shape system (groups, trim paths,
   repeaters, merge modes). Kept out of v1 on purpose; the schema reserves
   a `group` item type.

## 14. Open questions for the owner (with recommendations)

| # | Question | Recommendation |
|---|---|---|
| Q1 | Flat list of items, each with its own fill and stroke, or AE-style nested groups with shared paints in v1? | **Flat list**, `group` reserved for later. |
| Q2 | Morph rule when node counts differ? | **Midpoint subdivision of the longest segments** of the smaller path, index correspondence, plus "Set First Vertex". |
| Q3 | Shapes under effects: rasterize at layer scale (soft when scaled up) or at `k ×` layer scale (sharp)? | **`k` from the layer's world scale, clamped 1 to 4.** |
| Q4 | Dashes in v1? Gradients in v1? | **Dashes yes, gradients no** (they need `Value::Gradient`; a follow-up after F5). |
| Q5 | Format version: fixed number now or slot chosen when F2 merges, with the max-of-features rule? | **Slot at merge time, max-of-features rule.** |
| Q6 | Goldens only on Linux lavapipe, or also a `vello_cpu` cross-check? | **Lavapipe only**, like all other goldens. |
| Q7 | "Convert to Path" on an animated primitive: bake only the current frame, or convert every keyframe? | **Current frame only**, one undo step, with a status message that the animation was dropped. |
| Q8 | Booleans live (non-destructive) or destructive only? | **Live**, with Convert to Path to bake. |

## 15. Alight Motion (on hold)

Compatibility stays on hold. When it resumes, AM's shape layers
(rectangle, ellipse, polygon/star, freehand drawing) would map to one
shape layer with one item each, paths to `PathValue`, and anything voXY
does not model (AM-specific stroke styles, brush strokes) kept in
`foreign` so a round trip preserves it.
