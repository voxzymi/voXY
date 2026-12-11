# voXY orchestration: remaining work, run gradually with subagents

The main agent is the **orchestrator**. It does not build things itself. It launches one
subagent at a time, checks the result, records it, and stops at the right moment.

## 0. Hard rules (every task)
1. **One subagent at a time.** Never launch the next until the current one has finished, reported, and been recorded.
2. **One task per launch, one task per session by default.** After each task: update docs/progress.md, commit and push, send the owner a 3-line report, then **stop and wait for "next"**. "next N" or "run the batch" allows more.
3. **Never skip a gate.** Tasks marked GATE need the owner's written approval before the next task starts.
4. **No new work outside this list.** New findings go in "Found along the way" below; tell the owner, don't start them.
5. **Small PRs, never merged by agents.** One PR into main per task (or small group). Report CI per job (Windows and macOS first). If CI is red, read the logs first and say whether it is the known macOS Intel audio flake or something new. Never re-run blindly; one re-run at most, only for a job that never got a runner.
6. **Budget guard.** Every subagent prompt says: "Work in small steps, push after each, update docs/progress.md, keep your final report under 15 lines. If you are about to run out of budget, commit, push, write what is left into docs/progress.md, and stop."
7. **Engineering rules:** every document change through the command/undo system, `voxy-core` free of GPU/FFmpeg/UI code, original icons and wording, "voXY" spelled that way, `clippy -D warnings`, fmt, tests green, project format bumps written only when a project uses the feature (older builds refuse newer files), Alight Motion compatibility stays on hold.
8. The orchestrator relays each subagent's result to the owner itself; subagent reports are not shown to the owner.

## 1. Agents
`.claude/agents/voxy-sonnet.md` (Sonnet, high effort, tag S) for normal tasks.
`.claude/agents/voxy-opus.md` (Opus, medium effort, tag O) for large or risky tasks.
Launch every subagent by `subagent_type`. If model names differ in the client, use the closest equivalents and tell the owner.

## 2. Task queue (in this order)
Format: ID (agent). Mark each DONE in docs/progress.md.

### Block A: get main green
- **A1 (S)** Clippy fix PR. Finish branch claude/fix-clippy-map-unwrap-or: fix all `map_unwrap_or` sites (the 2 already done plus the 11 listed in progress.md) with the minimal mechanical change, clippy clean on Rust 1.100 across the whole workspace, full tests, open one PR into main. Done = PR green on all jobs. **GATE:** owner merges it.
- **A2 (S)** After A1 merges: rebase PR #11 (U-G) onto main, re-run CI once, report per job. **GATE:** owner merges #11.
- **A3 (S)** Propose (don't apply) pinning the Rust version in CI, with a monthly bump routine. **GATE:** owner's decision.

### Block B: quality fixes found by testing
- **B1 (S)** Magic Bullet Looks issues: (a) "Strength 10000.0 %" display mapping bug (check range, display min/max, double-type hint), (b) push buttons: confirm the click sends InstanceChanged end to end with a test, with a status message if the plugin does nothing, (c) log the host name and version the plugin sees. Done = tests for (a) and (b), notes in docs/ofx-host.md.
- **B2 (S)** Plugin discovery messages: make "plugin host is missing" name the path searched and how to build it. Report why "Topaz Video AI.ofx.bundle: no binary for this platform" happens (list the bundle layout) without working around it.
- **B3 (S)** Handle mapping for the five parametric easings: ask the owner what the yellow and white handles control in their copy of Alight Motion, then fix the one `handle_layout` function. **GATE:** owner answers first.

### Block C: browsing and polish (U-G finish, U-H)
- **C1 (O)** Image thumbnails: lazy, cancellable, bounded-cache thumbnail service using the existing renderer (project items, compositions, effect previews). Design note first in docs/design-thumbnails.md. **GATE:** owner approves the note, then build. Done = Grid view shows real thumbnails, hover scrub for video, cache bounded on disk.
- **C2 (S)** Effects & Presets browsing: category tree, search over name/category/keywords, Recently used and Favorites, description on hover, greyed entries for failed or blocklisted plugins with the reason. Shared search index (needed by C3 and C4).
- **C3 (S)** FX Console: Ctrl/Cmd+Space (pick a per-platform default, report conflicts), fuzzy search, Enter applies, Shift+Enter applies and stays open, applies to all selected layers in one undo step, new effects go on top of the stack.
- **C4 (S)** Command palette (Ctrl/Cmd+K) over the action table, recent commands first. Help menu with a searchable shortcuts cheat sheet.
- **C5 (S)** Timeline browsing: search/filter layers by name, type, effect, label color; label colors; row height options; collapse/expand all; jump-to-layer quick switcher.
- **C6 (S)** Live accent color across all modules, only if it needs no large refactor, else record in docs/deferred.md and skip.

### Block D: markers
- **D1 (O)** Markers design note (docs/design-markers.md): what is stored, format bump written only when markers exist, migration, tests. **GATE:** owner approves.
- **D2 (S)** Build markers: add/rename/color, jump to, markers panel, snapping to markers, one undo step each, format bump only when used.

### Block E: After Effects-style polish (U-I)
- **E1 (S)** Items 8.1, 8.3, 8.5 from docs/design-ux.md.
- **E2 (S)** Items 8.2 and 8.4, in two small PRs.

### Block F: Shape layers
- **F1 (O)** Shape layer design note (docs/design-shapes.md): new LayerKind, vello rendering, path model, fills and strokes, masks interplay, format bump only when used. **GATE:** owner approves.
- **F2 (O)** Shape data model, commands, undo, format bump, headless tests.
- **F3 (O)** Shape rendering and goldens (Linux GPU only, say so).
- **F4 (S)** Pen tool, node editing, shape properties UI, "New > Shape Layer" in menus.
- **F5 (S)** Boolean operations with i_overlay and path animation interpolation rules from the approved design.

### Block G: remaining planned features (verify what exists first)
- **G0 (S)** Audit: list which already exist: export (MP4, GIF, PNG sequence), precomp audio mixing, parent backdrop, viewport double-click layer picking, text layers, layer masks and track mattes. Report only. **GATE:** owner chooses the order of G1 to G6.
- **G1 (O)** Export pipeline through the same render path, hardware encoders first, OpenH264 fallback, export dialog overrides, determinism checks.
- **G2 (O)** Layer masks and track mattes in the render graph (slot already reserved), animated mask paths.
- **G3 (S)** Parent backdrop and viewport layer picking/double-click.
- **G4 (S)** Precomp audio mixing with time mapping.
- **G5 (O)** Text layers: parley layout, system fonts, rich text, per-character animators. Design note first. **GATE.**
- **G6 (O)** Plugin windows for OFX (native plugin UI, interact suite). Design note first. **GATE.**

### Block H: optional, only if the owner asks
- **H1 (O)** 3D addendum (docs/design-3d.md first, GATE, then milestones 3D-1 to 3D-9).
- **H2** Alight Motion compatibility stays ON HOLD.

## 3. How to launch a task
1. Read docs/progress.md and this file. Check dependencies are DONE and the GATE is cleared; if not, tell the owner and stop.
2. Launch **one** subagent (S = voxy-sonnet, O = voxy-opus) with: the task text, the rules from section 0, the relevant design docs, and the budget-guard sentence.
3. Wait for it. Do not poll or launch others.
4. Verify yourself: fmt, clippy -D warnings, relevant tests, docs/progress.md updated. If wrong, send **one** correction to the same subagent (SendMessage), not a new launch.
5. Open the PR, report CI per job (Windows and macOS first), mark DONE, and tell the owner: what changed (3 lines max), CI result, the single next task and its GATE.
6. Stop and wait.

## 4. Owner commands
"next", "next N" (stops early at any GATE or red CI), "status" (queue with DONE / NEXT / BLOCKED, no launches), "pause", "skip X".

## 5. Found along the way
(Agents append here: anything discovered but not started.)
