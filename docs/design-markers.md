# Markers: design note (D1)

Status: **draft, awaiting the owner's approval.** No marker code exists yet.
D2 (the build) starts only after the owner approves this note and answers the
open questions in section 12.

Markers are named points (or short spans) on a composition's time axis. They
do not render. voXY uses them to navigate, to label beats and cues, and as
snap targets. This note says what is stored, how the project format changes,
how commands and undo work, what D2 builds, and how it is tested.

## 1. Kinds

| Kind | In D2? | Why |
|---|---|---|
| **Composition markers** | **Yes** | They cover the main uses: beats, sections, cues, notes for review. They live in one place, so they are simple to store, list and snap to. |
| **Layer markers** | **No (deferred)** | In AE they ride along with a layer and follow trims, splits, duplication and pre-compose. Each of those commands would need marker rules, which roughly doubles D2. Most of their value comes back for free in D2 through *child markers* (section 4): a precomp layer shows the markers of the composition it contains. If the owner wants real layer markers later, they reuse the same `Marker` type in an optional `Layer.markers` field with its own format bump. |

## 2. Fields

One marker:

| Field | Type | Notes |
|---|---|---|
| `id` | ID | From the document's single `next_id` counter, like every other node. Commands and the UI refer to markers by ID, never by index. |
| `time` | flicks (integer) | Composition time of the marker's start. |
| `duration` | flicks (integer) | Optional, absent means 0 (a point marker). A span marker covers `[time, time + duration)`. |
| `name` | string | Optional, absent means empty. Shown on the ruler. |
| `comment` | string | Optional, absent means empty. Multi-line text shown in the markers panel and the ruler tooltip. |
| `label` | label color | Optional, absent means the default marker color (a neutral theme color). |

**Color: recommend the same 9 label colors as C5** (`red`, `orange`, `yellow`,
`green`, `teal`, `blue`, `purple`, `pink`, `grey`, type `LabelColor`). One
palette means one menu, one set of swatches, one filter keyword (`color:red`
finds both layers and markers), and no second set of colors to keep readable in
light and dark themes. Free RGB colors are not worth the extra UI.

Markers are kept **sorted by `(time, id)`**. Several markers may share a time.

## 3. Where they live in the model

`Composition` gets `pub markers: Vec<Marker>` (in `voxy-core/src/comp.rs`; the
type in a new `voxy-core/src/marker.rs` with `MarkerId` in `id.rs`). No GPU,
media or UI code in core, as usual. Lookup helpers: `marker(id)`,
`markers_in(range)`, `next_after(t)`, `previous_before(t)`.

## 4. Time units and retiming

- Times are flicks in the composition's own time, the same as `in_point`,
  `out_point` and keyframe times. They are **not** offset by the composition's
  `start_offset` (that only changes the displayed timecode).
- New markers are placed at the playhead, which is already frame-aligned.
- **Frame-rate change** (Composition Settings): markers keep their real time,
  like keyframes. When the user picks "snap to frames" in the existing prompt,
  marker times and ends snap too, and the prompt's counts include them.
- **Duration change**: markers past the new end are **kept, not deleted**
  (lossless, and undo stays trivial). The ruler does not draw them; the panel
  lists them greyed with "after the end". Extending the duration again shows
  them.
- **Moving or trimming layers** never moves composition markers.
- **Nested compositions (child markers).** A precomp layer draws the markers
  of its child composition on its bar, read-only, mapped into parent time:
  `t = in_point + (c - start_offset) / speed`, repeated every child duration
  when `looping`, and only where `in_point <= t < out_point`. Layers with
  `time_remap` show no child markers in D2: a keyframed remap can map many
  parent times to one child time, and drawing them right needs a curve
  inversion that is not worth it yet (open question Q4). Child markers are
  also snap targets. They are never stored in the parent.
- **Duplicate Composition** copies the markers with new IDs.
  **Pre-compose** leaves markers in the parent composition; the new child gets
  none. **Unprecompose** does not copy the child's markers into the parent;
  they stay on the child composition, which still exists.

## 5. Project JSON

Optional `markers` array on a composition, **absent when empty**:

```json
"markers": [
  { "id": 91, "time": 705600000 },
  { "id": 92, "time": 1411200000, "duration": 352800000,
    "name": "Chorus", "comment": "Cut on the snare", "label": "teal" }
]
```

Empty strings, a zero duration and no label are omitted when written. The
array is written in `(time, id)` order; a loader sorts it anyway.

## 6. Format version rule

- Markers take the **next free version**. With C5 (layer labels, 0.8.0) merged
  first, as planned, that is **0.9.0**. If D2 were ever to land before C5, the
  two branches must agree on the order before either merges (Q1).
- **A project is written as 0.9.0 only if at least one composition has at
  least one marker.** Marker-free projects keep the version they need
  otherwise (0.8.0, 0.7.0, 0.6.0 or 0.5.0).
- **Several features in one project:** the file is written at the **highest
  version of any feature it actually uses.** Versions are cumulative: a 0.9.0
  reader reads everything from 0.5.0 to 0.9.0. So a project with markers and
  effects but no labels is 0.9.0; one with labels and effects is 0.8.0; one
  with only parametric easings is 0.6.0.
- **Older builds refuse newer files** with the existing "newer than supported"
  message; they never load part of it.
- **Migration 0.8.0 to 0.9.0:** none. Every 0.8.0 file is valid 0.9.0 content;
  a missing `markers` array means no markers.
- Implementation: `required_version` is today a newest-first chain of early
  returns, which equals "the maximum" only while each check is ordered right.
  D2 rewrites it as an explicit maximum over one small list of
  `(feature used?, version)` entries, so adding the next feature cannot get the
  order wrong. `FORMAT_VERSION` becomes 0.9.0, `docs/voxy-format.md` gets the
  0.9.0 row and the marker table.

## 7. Load validation

A file is invalid (refused with a clear message, nothing loaded) when:

- `time` or `duration` is not an integer (the JSON reader already rejects
  fractions, NaN and infinity for flick fields), `time < 0`, `duration < 0`, or
  `time + duration` overflows or exceeds a hard limit of
  `max(composition duration, MAX_COMP_DURATION)` (3 hours). Markers past the
  composition end are valid (section 4).
- an ID is not unique across the document or is not below `next_id`;
- `label` is not one of the 9 names;
- `name` is longer than 256 characters or `comment` longer than 4 096;
- a composition has more than 10 000 markers.

The same checks run before saving (voXY never writes an invalid document) and
inside every marker command, so the UI cannot create a file voXY would refuse.

## 8. Commands and undo

All in `voxy-core/src/command/markers.rs`, each **one undo step**, each acting
on any number of markers at once (several markers = still one step):

| Command | Does | Label |
|---|---|---|
| `AddMarkers { comp, markers }` | Adds markers with fresh IDs; returns the IDs. | "Add Marker" |
| `MoveMarkers { comp, ids, delta }` | Shifts times; refused if any would go below 0. | "Move Marker" |
| `EditMarkers { comp, ids, name?, comment?, label?, duration? }` | Sets only the given fields on every named marker: rename, recolor, set span. | "Rename Marker", "Set Marker Color", "Edit Marker" |
| `DeleteMarkers { comp, ids }` | Removes markers. | "Delete Marker" |

Commands work on a copy and an unknown ID changes nothing, as in C5's
`SetLayerLabel`. A drag on the ruler uses the timeline's existing pattern: one
history transaction re-applied from the original times each frame, so the
whole drag is one undo step. Composition Settings' frame-rate snap stays one
step with markers included.

## 9. UI scope for D2

- **Ruler:** markers drawn as small flags in their label color, span markers
  as a band; the name is shown when there is room. Click selects, drag moves
  (snaps, see below), double-click opens the edit popup (name, comment, color,
  duration), right-click gives Rename, Color ▸ (the 9 colors and None),
  Delete. Child markers on precomp bars are drawn hollow and cannot be edited
  from the parent.
- **Markers panel** (a dockable panel in the existing layout): one row per
  marker of the active composition (timecode, duration, color, name, first
  line of the comment), sorted by time. Click jumps the playhead; inline
  rename; multi-select with Shift/Ctrl for recolor and delete in one step. A
  search box matches name and comment, and accepts `color:` / `label:` terms
  the same way as C5's timeline filter. The C5 layer filter does not hide
  markers (markers are not layers).
- **Navigation:** jump to next / previous marker (child markers included).
- **Actions** (all through the action table, so they appear in menus, the
  shortcut editor and the C4 palette; recommended defaults, all rebindable):
  Add Marker at playhead `M`; Next Marker `Shift+M`; Previous Marker
  `Ctrl/Cmd+Shift+M`; Delete selected markers via the existing Delete
  action when the ruler or panel has focus; Toggle Snapping (no default key).
  `M` is unbound today; D2 checks for conflicts with C5 and C4 bindings.
- **Snapping:** one function returns the snap candidates for a composition
  (time 0, end, playhead, layer in/out points, markers, child markers). It is
  used by the existing drop snapping, by marker drags, and (Q3) by layer
  move/trim drags and the playhead scrub. A **Snapping toggle** in the
  timeline header and the View menu, default on, stored in `preferences.toml`
  with the **tolerance in screen points** (default 8, the current `SNAP_PX`,
  range 2 to 20). Holding **Shift** still inverts snapping for one drag.
- Panel selection and the toggle are UI state; nothing UI-only goes in the
  document.

## 10. Export and interop

None in D2. Markers do not render and are not written to video files, EDL,
chapters or Alight Motion files (AM compatibility stays on hold). Chapter
export can be proposed with the export milestone (G1).

## 11. Tests

Core (headless, `voxy-core/tests/markers.rs` and `persist.rs`):

- **Round-trip:** a document with point and span markers, all fields, several
  compositions, saves and loads to an identical document; unsorted input is
  sorted on load.
- **Version rule:** no markers gives the old version (0.8.0, 0.7.0, 0.6.0, 0.5.0
  cases unchanged); one marker gives 0.9.0; markers plus each older feature
  gives 0.9.0; deleting the last marker drops back to the lower version.
- **Older-build refusal:** a 0.9.0 file is refused by a reader whose newest
  version is 0.8.0 (same mechanism as the existing `newer_versions_are_refused`).
- **Migration:** every older fixture still loads with no markers.
- **Validation:** negative time, negative duration, overflow, too long name or
  comment, bad label, duplicate ID, ID at or above `next_id`, more than 10 000
  markers; each refused with its own error.
- **Commands and undo:** each command applies, undoes and redoes to identical
  snapshots; multi-marker edits are one step; a bad ID changes nothing;
  move below 0 is refused; frame-rate snap includes markers; duplicate
  composition copies markers with new IDs.
- **Time mapping:** child markers for speed 1, speed 2, a start offset,
  looping, trimmed in/out, and time remap (none shown).
- **Next/previous:** ties, ends, empty lists.

UI (unit tests in `voxy-ui`): snap candidates include markers; tolerance
in points scales with zoom; Shift inverts; the toggle off disables snapping;
action table defaults have no conflicts.

## 12. D2 milestones

| Step | Content | Effort |
|---|---|---|
| D2a | `Marker` type, `Composition.markers`, JSON, validation, `required_version` as a maximum, 0.9.0, format doc. Tests: round-trip, version rule, refusal, validation. | S (half a day) |
| D2b | The four commands with undo, Composition Settings snap and Duplicate Composition. Tests. | S |
| D2c | Ruler drawing, add at playhead, select, drag (one step), edit popup, context menu, actions and default keys. | M |
| D2d | Next/previous marker, child markers on precomp bars. Tests for the mapping. | S |
| D2e | Markers panel with search, multi-select, inline rename. | M |
| D2f | Shared snap candidates, toggle and tolerance in preferences, snapping in the places Q3 approves. | S |

Each step is its own small PR, green on all CI jobs.

## 13. Risks

- **Version collisions** with other format bumps in flight (C5 now, shapes in
  F2 later). Mitigation: the explicit-maximum `required_version` and one rule,
  "take the next free version when the PR merges".
- **Adding snapping to layer drags** changes how existing drags feel. The
  toggle and Shift keep it controllable; Q3 lets the owner keep it off.
- **Clutter** on the ruler with many markers. Names are hidden when they would
  overlap; the panel is the place to browse many.
- **Child-marker mapping** errors with looping and trims. Covered by tests.

## 14. Open questions for the owner (with recommendations)

1. **Q1. Version number.** Markers become 0.9.0, after C5's 0.8.0 merges.
   *Recommend: yes; D2 starts only after PR #21 is merged.*
2. **Q2. Layer markers.** *Recommend: not in D2; composition markers plus
   child markers on precomp bars. Revisit after F.*
3. **Q3. Where snapping applies.** *Recommend: drops (today), marker drags,
   layer move and trim drags, and the playhead scrub; on by default, 8 points,
   Shift inverts.*
4. **Q4. Child markers under time remap.** *Recommend: not shown in D2.*
5. **Q5. Marker colors.** *Recommend: the same 9 label colors as C5, plus
   "none" for the default color.*
6. **Q6. Default keys.** *Recommend: `M` add, `Shift+M` next,
   `Ctrl/Cmd+Shift+M` previous, all rebindable.*
7. **Q7. Markers past the end after shortening a composition.** *Recommend:
   keep them, hidden on the ruler, greyed in the panel.*
