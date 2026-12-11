# voXY OpenFX host: decisions

**Status: started. It records the owner-approved host decisions now, and
the full list (each checked against the OpenFX 1.5.1 specification text)
grows from O-A onwards.** The design is in
[`design-effects-ofx.md`](design-effects-ofx.md) §6.

Many commercial plugins expect a specific host and may not behave correctly
in voXY. voXY does not bundle any commercial plugin.

## Premultiplication (owner decision D2)

- voXY's working buffers are premultiplied. **Input clips are always handed
  to plugins premultiplied** (`kOfxImagePreMultiplied`). A plugin cannot
  choose its input state under the spec, so the host does not guess.
- Clips the host knows to be opaque are declared `kOfxImageOpaque`.
- The host honours the **output** premultiplication the plugin declares in
  GetClipPreferences. If it reports `kOfxImageUnPreMultiplied`, the host
  premultiplies the result on return (`rgb × a`). For `kOfxImageOpaque`,
  alpha is set to 1.

## Persisted plugin state (owner decisions, design §6.8 and P-0 Q3)

OpenFX has no general state-blob API. The only plugin state voXY saves is
the values of **Custom and Bytes parameters**:

- Custom: `Value::String`.
- Bytes (OpenFX 1.5): base64 in a hidden `Value::String` property.
- Both are hold-only, and capped at **1 MiB per value** (decoded size for
  Bytes). A larger value set by a plugin is refused with `kOfxStatErrMemory`
  and a warning.
- On load, a value that is over the cap, not valid base64 or of the wrong
  type resets only that parameter to its default, with a warning. Nothing
  panics. (O-C: the rule is each parameter definition's `ValueCheck`,
  applied when a project's effects are resolved; every key's value is
  checked, not only the static one.)
- Each OpenFX effect records its plugin (`ofx` in the file: identifier,
  version `[major, minor]`, context, bundle name). On load:
  - plugin missing, or a newer major version saved: a placeholder that
    keeps every value and saves it back verbatim; it comes back when the
    plugin is installed;
  - another minor version installed: loads normally, and the record takes
    the installed version;
  - the installed plugin now runs in another context than the one the
    effect was made in (its clips and parameters may differ): a
    placeholder, data kept, with the reason.

## Discovery (O-A, `voxy_ofx_host::discovery`)

Checked against OpenFX 1.5.1, "Packaging OFX Plug-ins".

- **Search order:** `OFX_PLUGIN_PATH` (split on `;` on Windows and macOS,
  `:` elsewhere), then the standard folder, then the user's folders from
  Preferences.
  - Windows: `%CommonProgramFiles%\OFX\Plugins` (the folder
    `CSIDL_PROGRAM_FILES_COMMON` names), then the deprecated
    `C:\Program Files\Common Files\OFX\Plugins`.
  - macOS: `/Library/OFX/Plugins`. Linux: `/usr/OFX/Plugins`.
- **Host choices:**
  - Empty list entries are ignored.
  - A folder listed twice is searched once, at its first place.
    Comparison ignores case on Windows and macOS, and a trailing separator.
  - The scan goes at most 16 folders deep, visits each real folder once
    (links cannot loop), and sorts names so the order is stable.
  - A bundle inside a bundle belongs to the outer one and is not a plugin.
  - A bundle with no binary for this platform is listed without one, so
    the UI can say why it is missing.
- **Skipped:** any folder or bundle whose name starts with `@`.
- **Binary:** `NAME.ofx.bundle/Contents/<arch>/NAME.ofx`, with `<arch>`
  `Win64`, `Linux-x86-64` or `MacOS` (universal; OpenFX 1.5 has no arm64
  folder). Intel Macs fall back to the deprecated `MacOS-x86-64`. For arm64
  Windows and Linux the host uses the spec's informational names,
  `Win-arm64` and `Linux-aarch64`; voXY does not build for them yet.
- **Cache:** `ofx-cache.json` in the config folder holds each bundle's
  description keyed by its binary's path, modification time and size.
  Start-up describes only bundles whose key changed (so unchanged plugins
  are not loaded until an effect uses them), and drops entries of
  binaries that are gone. A cache from another format version is ignored.
  It is written to a temporary file and renamed.
- Discovery never loads a binary. Loading and Describe happen only in the
  sandbox (design §6.3).

## Discovery messages (B2)

**The plugin host is missing.** voXY runs plugins in a separate program,
`voxy-ofx-sandbox` (`voxy-ofx-sandbox.exe` on Windows), and looks for it in
exactly one place: the folder that holds the running voXY program. The
message now says that path and the command that makes the file, for
example: "the plugin host (voxy-ofx-sandbox) is missing, so plugins are
off: looked for it at /path/to/target/debug/voxy-ofx-sandbox. From a source
checkout, build it with `cargo build -p voxy-ofx-sandbox` (with
`--release` in a release build of voXY), then restart voXY; with an
installed copy of voXY, reinstall it so the host file sits beside the voXY
program". Why it happens from a checkout: `cargo run -p voxy-app` builds
only the editor, and the host is a separate crate that nothing in the
editor depends on. The build command was run and puts the file in
`target/debug`, next to the editor's `voxy` program.

**"no binary for this platform".** Discovery (`discovery::scan`) accepts a
folder as a plugin only if its name ends in `.ofx.bundle`, and then looks
for exactly one file name, `Contents/<arch folder>/<NAME>.ofx`, where
`<NAME>` is the bundle's folder name without `.bundle` (spaces included),
and `<arch folder>` is:

| Platform | Folders tried, in order |
|---|---|
| Windows x64 | `Win64` |
| Windows arm64 | `Win-arm64` |
| macOS Intel | `MacOS`, then `MacOS-x86-64` |
| macOS Apple silicon | `MacOS` |
| Linux x64 | `Linux-x86-64` |
| Linux arm64 | `Linux-aarch64` |

Nothing else is accepted: not another folder name (`Windows-x86-64`,
`Win32`, `Linux-x86`, `darwin`...), not a different file name inside the
folder (the binary must be called exactly like the bundle), not a binary
placed straight under `Contents`, and not a bundle that is a single file or
whose `Contents` folder is missing. Whether the file is a valid library is
not checked here (that happens in the sandbox).

So `Topaz Video AI.ofx.bundle` is reported when none of the expected paths
exists as a file. From the code and the OpenFX packaging rules alone, the
likely causes are, in this order: (1) the binary is in a folder with
another name than the table gives (for the platform voXY runs on); (2) the
binary is named differently from the bundle (for example without the
spaces); (3) the bundle holds a binary for another platform or CPU only
(for example an Intel-only or Windows-only copy). I cannot see the
owner's install, so this is **not verified**. voXY does not work around it:
the check is unchanged. The start-up problem line now shows the paths it
expected and what `Contents` holds instead, for example "no binary for this
platform: expected .../Contents/Win64/Topaz Video AI.ofx; found in
Contents: Info.plist; Windows-x64/ [Topaz Video AI.ofx]".

To find out which case it is, run one of these on the bundle and paste the
output:

- Windows (PowerShell): `Get-ChildItem -Recurse "C:\Program Files\Common Files\OFX\Plugins\Topaz Video AI.ofx.bundle" | Select-Object FullName`
- macOS or Linux: `ls -R "/Library/OFX/Plugins/Topaz Video AI.ofx.bundle"` (Linux: under `/usr/OFX/Plugins`)

If the bundle is somewhere else, use its real path; the voXY log line
for the bundle also prints the path it searched.

## Host properties (O-A, `voxy_ofx_host::host`)

- API version 1.5, name `org.voxy.voXY`, label `voXY`, version from the
  crate.
- Contexts: filter, generator, transition and general. Pixel depths: float, short, byte (float preferred). Components:
  RGBA, RGB, Alpha.
- Multi-resolution, tiles and temporal clip access: yes. Overlays: no
  (interacts arrive in O-D). Multiple clip depths or pixel aspects
  (so a plugin's request for another output depth is ignored, as the
  spec requires: every clip gets one depth; fixed in O-C step 10b),
  settable frame rate or fielding: no. Draft quality: yes.
- Native origin: bottom-left, as OpenFX images are.
- No GPU render (`OfxImageEffectPropOpenGLRenderSupported` is `"false"`,
  D5) and no colour management (`OfxImageEffectColourManagementNone`).
- Parameters: string, choice, string-choice and boolean animation yes
  (they hold between keys); custom animation and custom interacts no; no
  page limit beyond a flat list.

## Suites (O-A, `voxy_ofx_host::suites`)

- `fetchSuite` returns null for any suite or version not implemented,
  including the GPU and OpenGL render suites (D5), and for a host handle
  that is not the host's.
- Every handle a plugin passes is checked against the live-handle registry
  first. A stale, null or made-up handle gets `kOfxStatErrBadHandle`; it
  is never dereferenced. A panic inside a suite call is caught and
  reported as `kOfxStatErrUnknown`; it never unwinds into the plugin.
- **Property suite (V1).** Where the spec does not say:
  - Getting or setting with the wrong type gives `kOfxStatErrValue`.
  - Setting a property only the host may set gives `kOfxStatErrValue`.
  - Setting past the end of a variable-dimension property grows it, and
    `propSet*N` makes it exactly `count` long. Fixed dimensions refuse
    indices outside them (`kOfxStatErrBadIndex`).
  - A null name, value or out pointer gives `kOfxStatErrValue`.
  - A returned string points at the stored value and stays valid until
    that property changes.
- **Message suite (V1, V2; one struct serves both).** The printf-style
  arguments are formatted by voXY's own C99 formatter (the Windows runtime
  exports no `vsnprintf`). `%n` is ignored, never written through.
  `long double` (`%L…`), `%a` and unknown conversions end the text with
  `…`, because their argument size is unknown. A null handle is allowed
  for transient messages. A question gets `kOfxStatFailed`: the sandbox
  has no user to ask, and the spec makes questions an error outside an
  interactive session. Persistent messages accept error, warning and
  message types only.
- **Progress suite (V1, V2).** An update returns `kOfxStatReplyNo` once
  the host asks the effect to abort. Fractions are clamped to 0–1.
- **Time line suite (V1).** The plugin sees the time and bounds the host
  sets. `gotoTime` gets `kOfxStatFailed`: a plugin in the sandbox cannot
  move the editor's playhead.
- **Multi-thread suite (V1).** `multiThread` runs `min(nThreads, CPUs)`
  threads (all CPUs for 0), each index once, and refuses a call from a
  spawned thread with `kOfxStatErrExists`. Mutexes are recursive;
  `mutexCreate` with a lock count of n is held n times by the creating
  thread; unlocking a mutex the thread does not hold gives
  `kOfxStatFailed`.
- **Parameter suite (V1).** Descriptor parameters get the descriptor
  properties their type has in the spec, with its defaults. An instance
  copies them; on the instance only the properties the spec marks
  "instance (read/write)" stay writable (labels, hint, enabled, secret,
  data pointer, evaluate-on-change, ranges, increment, digits, choice
  options, order and enum values, group open, icon). Where the spec
  leaves room:
  - Values are read and written only on instances; on a descriptor those
    calls, and `paramDefine` on an instance, get `kOfxStatErrBadHandle`.
  - `paramSetValue` on a parameter with keys sets a key at the instance's
    current time, otherwise the static value. `paramSetValueAtTime` on a
    parameter that does not animate gets `kOfxStatErrValue`.
  - A choice index outside its options, or a string choice not among its
    enum values, gets `kOfxStatErrValue`. Booleans are stored as 0 or 1.
  - Custom and Bytes values over 1 MiB get `kOfxStatErrMemory` (P-0 Q3).
    A Bytes default (an `OfxBytes *`) is copied when Describe ends.
  - Returned strings and byte buffers stay valid for the parameter's next
    16 reads.
  - Derivatives use a central difference over 1/1000 frame and integrals
    Simpson's rule over 64 steps, for double types only.
  - "A key at the indicated time" means within 1/10000 frame.
  - `paramDeleteAllKeys` keeps the value shown at the current time as the
    static value. `paramCopy` needs the same type, replaces the target's
    keys, and copies keys inside the range shifted by the offset.
  - `paramEditBegin`/`End` group changes into one undo step.
  - Group, page and push-button parameters have no value
    (`kOfxStatErrUnsupported`). **Parametric parameters are not supported
    yet**: `paramDefine` gives `kOfxStatErrUnsupported`.
- **Image effect suite (V1).** `clipDefine` works on descriptors only,
  and defining a name again returns the existing clip. `clipGetHandle`
  and `clipGetImage` work on instances only. Instance clip properties are
  read-only. `clipGetImage` returns the whole image the host has for that
  time (the region is a hint); no image, or an unconnected clip, gives
  `kOfxStatFailed`. Images are bottom-up, 64-byte aligned, with
  `kOfxImagePropData` at the bottom-left pixel. Float to 8 or 16 bits
  rounds half to even. Image memory may be allocated with a null
  instance; lock and unlock nest.
- **Memory suite (V1).** Blocks are 64-byte aligned. Freeing a pointer the
  suite did not hand out, or freeing twice, gives `kOfxStatErrBadHandle`.

## Actions (O-A, `voxy_ofx_host::suites::driver`)

The driver runs a plugin's actions. In O-A it runs only in the in-process
test harness; from O-B it runs inside the sandbox. The editor never calls
it.

- **Load:** the plugin must report `OfxImageEffectPluginAPI` version 1
  and have both entry points; then `setHost` and Load.
- **Describe**, then **DescribeInContext** for each context both the
  plugin and voXY support (others are skipped silently). A context
  descriptor starts from the Describe properties.
- **GetClipPreferences:** the host offers, per clip, the best depth both
  sides support (float first), RGBA or the clip's first supported layout,
  the project pixel aspect, premultiplied output, no fielding. The answers
  update the instance's clips.
- **GetRegionOfDefinition:** when the plugin replies default, filters
  get the source's region and generators the project's.
- **GetRegionsOfInterest:** the default for every input is the requested
  region.
- **IsIdentity:** a reply naming a clip means "use that clip at that
  time".
- **Render:** with field none, sequential and interactive status 0, full
  quality. Afterwards the output is made premultiplied (D2):
  unpremultiplied results are premultiplied, opaque ones get alpha 1.
- **Begin/EndSequenceRender**, and **InstanceChanged** for user edits,
  wrapped in Begin/EndInstanceChanged.
- **DestroyInstance** when an instance is dropped, **Unload** when the
  plugin is.

## Sandbox (O-B)

`voxy-ofx-sandbox --bundle <path> --channel <spec>` runs one bundle's
plugins. It connects to the editor's local socket (`ns:` names on Linux
and Windows, an `fs:` socket file in the session folder on macOS),
answers `Hello` with its protocol version and process ID, maps the shared
memory it is sent, and serves requests until `Unload` or until the channel
closes (then it unloads everything and exits 0).

- It runs in the editor session's private folder (O-C), so files a plugin
  writes to its working directory stay out of the editor's and go when
  the session ends.
- The binary is the bundle's `Contents/<arch>/NAME.ofx`, or a path to a
  binary. Plugins that fail Load or Describe are listed in the
  description's `failed` with the reason; the rest still work.
- For a render, each input slot is copied into an image the plugin reads,
  and the output image is copied back into its slot afterwards.
- A heartbeat thread bumps the counter in the mapping every 25 ms, and
  passes the editor's abort flag on to every instance.
- Parameter values come from the request's snapshot: each parameter's
  value at the render time and its key times (in frames), so key queries
  (`paramGetNumKeys`, `paramGetKeyTime`, …) stay local (O-C). A plugin
  asking for a keyed parameter at another time sends `Reply::ValueAt` in
  the middle of the action; the editor evaluates the real animation
  (voXY's own interpolation, at that fractional frame) and answers with
  `Request::Value`, then keeps waiting for the action's reply. A
  parameter without keys never costs a round trip. Protocol version 2.
  Changes the plugin makes return as `ParamEdit`s with the action's
  reply.
- `OfxSetHost` (the optional binary-level export in 1.5) is not called
  yet.

## Editor side of a sandbox (O-B, `voxy_ofx_host::client`)

- **Launch:** the editor listens, starts the sandbox (found next to its
  own executable), waits up to 10 s for it to connect, checks the
  protocol version and hands it its mapping. A bundle that does not load
  fails the launch with the sandbox's reason.
- **Timeouts** (defaults, adjustable in Preferences later): Describe 10 s,
  CreateInstance 5 s, Render 30 s, everything else 5 s.
- **Crash, hang, protocol error:** the sandbox process is killed, the
  error names the action (and the exit status or signal for a crash), and
  every later request fails at once with it. The editor's process is never
  affected; tests run a crashing and a hanging plugin to prove it.
- **Blocklist:** a failure blocks the plugin for the session. After 3
  failures the block is persistent (kept in Preferences). Retry clears it
  and restarts the sandbox cleanly.
- Dropping a healthy sandbox sends Unload (0.5 s grace) and then ends the
  process.

## Plugins as voXY effects (O-B, `voxy_ofx_host::mapping`)

Each plugin's first context of filter, transition, generator and general
(the last three since O-C) becomes an effect definition
`ofx:<pluginIdentifier>`, version = the plugin's major version (a newer
minor version loads normally). Name: the plugin's label (or identifier);
category: its grouping (or "OpenFX"); description: its description.

| OFX parameter | voXY |
|---|---|
| Double, 2D, 3D | `Scalar`, `Vec2`, `Vec3`. Unit by double type: angle → degrees, scale → factor, X/Y types → pixels, normalised default coordinates → normalised: voXY keeps the value as a fraction of the layer, and the plugin gets canonical values (× layer width and/or height, and back for its own edits), since OpenFX normalises only the default (fixed in O-C step 10b); others none. |
| Integer, 2D, 3D | `Int`, or `Vec2`/`Vec3` shown as integers |
| Boolean | `Bool` |
| Choice | `Enum` with the option labels; a default past the options becomes 0 |
| StrChoice | `String`; the hint lists the allowed values |
| String | `String` |
| RGB / RGBA | `Color` (RGB hides alpha); components passed as they are |
| Custom | `String`, not animatable (hold-only) |
| Bytes | hidden `String`, base64 (standard alphabet, padded, strict) |
| Group | a collapsible group (open state from the plugin) |
| Page | flattened |
| PushButton | a button in Effect Controls (`ParamVisibility::Button`); its stored `Bool` means nothing |
| Parametric | refused at define time (not supported yet) |

- A generator has no `Source` clip: its output replaces the effect's
  input (best on a solid or adjustment layer, design §6.4).
- A transition (design §5, §6.4) is listed under Transitions. The effect's
  input is `SourceFrom`. voXY adds two parameters: **Auto**
  (`voxy.auto`, on by default), which sets the plugin's `Transition`
  parameter to the layer's progress through its duration, and
  **Transition To** (`voxy.clip.SourceTo`), a layer reference whose plain
  source (Q-E1) is `SourceTo`; no layer means transparency. With Auto off
  the plugin's own `Transition` parameter is used as keyed.
- General context: `Source` is the effect's input. Every other input
  clip that is not a mask gets a layer-reference parameter
  `voxy.clip.<clip>` (labelled with the clip's label; the hint says
  whether it is optional); no layer means transparency. Mask clips are
  never connected (`kOfxImageClipPropConnected` is 0): voXY's own effect
  matte masks the result, so feeding the plugin a mask would apply it
  twice.
- Parameters voXY adds start with `voxy.`; a plugin parameter with such a
  name is refused at mapping time, so the names cannot collide.
- Hard range from Min/Max unless they are the "no limit" defaults; the
  display range from DisplayMin/Max, kept inside the hard range.
- Animatable follows `kOfxParamPropAnimates`; secret parameters are
  hidden; labels and hints come from the plugin.

## Rendering (O-B, design §6.9)

An `ofx:` effect in a layer's chain is the renderer's `External` kernel.
The commands so far are submitted, the chain buffer (premultiplied, in the
working space, f16) is read back as floats, an `ExternalEffects` provider
(the OpenFX host) runs the plugin on it, and the result is written into
the next chain texture; GPU effects after it continue as usual.

- Without a provider, for a type it does not run, or when the plugin
  fails, the image passes through and the render report lists the effect
  with the reason (for the effect header's error badge).
- Region of definition (O-C): when the chain is planned, each OpenFX
  effect's GetRegionOfDefinition is asked with its input's region, and the
  chain buffer grows to hold it (it always keeps the input too, as one
  buffer holds every stage; at most 4096 layer pixels past the input, so
  an infinite region from a generator cannot blow up the buffer). A
  failure there falls back to the input region; the render then reports
  it.
- Region of interest: the plugin is always given the whole chain buffer,
  which contains its input's full region of definition, so any region it
  asks for is covered (pixels outside the input's region are transparent,
  as OpenFX defines). The host therefore does not need GetRegionsOfInterest
  to size anything and does not call it during renders.
- Coordinates (O-C): the project is the layer (size and extent = the
  layer's content size, offset 0). Canonical coordinates are layer pixels
  with y up from the layer's bottom edge; images carry their real bounds
  (canonical × render scale), so a buffer that starts off the layer's
  origin, or a region grown past it, is seen where it is. A layer that
  changes size gets a new instance.
- The provider is `runtime::OfxRuntime`. One sandbox per bundle, started
  on first use and again after it dies; one plugin instance per voXY
  effect, created on its first render with the depth and components the
  plugin prefers (from GetClipPreferences). Each render sends the
  parameter values at the frame, then the frame through shared memory,
  rows flipped to OpenFX's bottom-up order and converted to the preferred
  depth. The mapping grows by replacement when a frame does not fit.
- The plugin is told the frame being rendered (O-C fix: O-B's planner
  cleared it, as it does for GPU kernels that ignore time, so plugins
  always saw frame 0). An OpenFX effect's chain is therefore cached per
  frame.
- OpenFX time is the frame of the layer's composition (fractional for
  queries). `EvaluatedEffect::timeline` carries an OpenFX effect's
  animated parameters for queries; the chain's cache key includes it,
  since a plugin may read any time.
- Identity (O-C): before each render the host asks IsIdentity. When the
  plugin names one of its inputs at the render time, Render is skipped
  and that input passes through (a transition at 1 shows `SourceTo`). An
  identity at another time renders instead, until the editor can send
  images from other times.
- Extra input clips (a transition's `SourceTo`, a general context's
  extra clips) are fed from the layer
  their `voxy.clip.<name>` parameter names, drawn into a buffer the size
  and placement of the effect's own, read back alongside it, and sent in
  shared memory at their clip's preferred depth. Every extra clip gets
  its own layer (O-C step 5b).
- A crash, hang or protocol error blocks the plugin for the session (other
  plugins of the bundle get a fresh sandbox); a plugin that returns an
  error status is reported but not blocked.

## Sequences (O-C)

- Playback is announced as an interactive sequence over the whole
  composition: when it starts, `ExternalEffects::begin_sequence`; when it
  stops, `end_sequence`. Each instance gets `BeginSequenceRender` before
  its first render in the run (instances created during the run join it
  then), and `EndSequenceRender` at the end. Renders in between report
  `kOfxImageEffectPropSequentialRenderStatus` 1 and the interactive status.
- voXY has no video export yet; an exporter will call the same two
  functions with `interactive` off.

## Changes and plugin edits (O-C)

- Editing an OpenFX effect's parameter in Effect Controls, or pressing
  one of its buttons, sends the new values and then `InstanceChanged`
  (reason "user edited", at the current frame) to the plugin. An effect
  that has no instance yet gets one first.
- What the plugin sets in response (`paramSetValue`, `paramSetValueAtTime`,
  key deletions) comes back with the reply and is applied as one command,
  `PluginParamEdits`. After a user edit it carries that edit's merge key,
  so the edit and the plugin's response are one undo step (a drag stays
  one step); after a button it is its own step, named after the button.
  Edits to parameters the effect does not have are skipped.
- The plugin's last message that is not a log entry is shown in the
  status bar (errors in the error colour).
- Not covered: edits made elsewhere (keyframes in the timeline, undo) do
  not send `InstanceChanged`; plugin edits made outside `InstanceChanged`
  (in Render, for example, which the spec does not allow) are dropped.

## Conformance suite (O-C)

`cargo test -p voxy-ofx-sandbox --test conformance` runs every fixture
plugin through the real sandbox: Describe and mapping without problems,
registry validation of each definition, rendering a fixed pattern
against PNG goldens in `tests/golden/ofx/` (±1 per 8-bit channel;
`VOXY_UPDATE_GOLDEN=1` rewrites them), exact identities, and the same
result twice (also from a fresh instance). The fixtures are voXY's own
test plugins and the approved BSD-3 OpenFX samples.

The samples are built by `cargo xtask ofx-fixtures` from
`third_party/ofx-fixtures.toml`: the pinned OpenFX tarball is downloaded,
its sha256 and the content hash of the extracted paths are checked, and
each sample is compiled with the platform's C++ compiler (found as build
scripts find it) into its own `.ofx.bundle`. CI builds them in the
runner's temp folder (never cached or uploaded) and runs the suite with
`VOXY_OFX_FIXTURES` and `VOXY_REQUIRE_OFX_FIXTURES=1`; locally the sample
part is skipped without them. Noise has no golden (its random numbers
come from the C++ standard library, which differs by platform); the
property tester only has to render; the tester's push buttons are
pressed.

## Messages in the editor (O-B)

- An OpenFX effect that the last frame passed through (plugin failed,
  blocked, not installed, or no plugin host) is shown in Effect Controls
  with its name in the error colour, a ⚠ badge on its header whose
  tooltip gives the reason, and a line in its body: "The image passes
  through unchanged: <reason>." with a **Retry** button.
- Retry unblocks the plugin (session and persistent blocks), forgets the
  errors and renders the frame again; the plugin's host restarts cleanly.
- The Effects & Presets panel keeps a blocked plugin listed, in the error
  colour, with the reason in its tooltip.
- Start-up problems (bundles without a binary for this platform, plugins
  that could not be mapped, a missing plugin host) are logged.

## Still to be written (O-A to O-D)

Left after O-B: sequence-render
calls during export (playback has them since O-C; there is no exporter
yet), cancelling a
render from the editor, timeouts in Preferences, and instance clean-up when
an effect is deleted. The generator, transition and general contexts
arrived in O-C. Then
interacts (O-D) and parametric parameters.
