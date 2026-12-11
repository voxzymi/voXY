//! Per-user preferences, kept in the operating system's config directory
//! and never in a project file.
//!
//! The file is TOML. A missing, unreadable or corrupt file gives the
//! defaults, and saving problems are logged, never fatal.

use std::collections::BTreeMap;
use std::ffi::OsString;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use voxy_core::{FrameRate, PixelAspect, SegmentEase, Time};

use crate::reveal::Os;

/// What double-clicking a precomp layer does (design §13 Q6). Shift does the
/// other one.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PrecompOpen {
    /// Navigate into it in the current tab (the breadcrumb grows).
    #[default]
    CurrentTab,
    /// Open (or switch to) the composition's own tab.
    OwnTab,
}

impl PrecompOpen {
    /// Both options, in display order (for the Settings dialog).
    pub const ALL: [PrecompOpen; 2] = [PrecompOpen::CurrentTab, PrecompOpen::OwnTab];
    pub fn label(self) -> &'static str {
        match self {
            PrecompOpen::CurrentTab => "In the current tab",
            PrecompOpen::OwnTab => "In its own tab",
        }
    }
}

/// A composition preset the user saved. Built-in presets live in code.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct UserPreset {
    pub name: String,
    pub width: u32,
    pub height: u32,
    pub pixel_aspect: PixelAspect,
    pub frame_rate: FrameRate,
    pub duration: Time,
}

/// A keyframe easing the user saved: a name and the [`SegmentEase`] (type,
/// parameters and, for Bézier, the two handles). Kept in the preferences
/// file; embedding presets in projects is a later milestone.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct EasingPreset {
    pub name: String,
    pub ease: SegmentEase,
}

/// Reads a list one entry at a time, dropping entries that do not parse, so
/// that one bad (or newer-than-this-build) entry never costs the user the
/// rest of the list, or the other preferences.
fn lenient_list<'de, D, T>(deserializer: D) -> Result<Vec<T>, D::Error>
where
    D: serde::Deserializer<'de>,
    T: serde::de::DeserializeOwned,
{
    let raw = Vec::<toml::Value>::deserialize(deserializer)?;
    Ok(raw
        .into_iter()
        .filter_map(|v| match v.try_into::<T>() {
            Ok(item) => Some(item),
            Err(e) => {
                tracing::warn!("ignoring an unreadable saved entry: {e}");
                None
            }
        })
        .collect())
}

/// What the Composition Settings dialog remembers between uses.
#[allow(clippy::struct_excessive_bools)] // independent checkboxes of the dialog
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct DialogMemory {
    pub lock_aspect: bool,
    /// Size changes keep layers (true) or scale them to fit (false).
    pub keep_layers: bool,
    /// The 3×3 anchor grid cell, `0..3` each.
    pub anchor: (u8, u8),
    pub snap_keys: bool,
    pub live_preview: bool,
}

impl Default for DialogMemory {
    fn default() -> Self {
        DialogMemory {
            lock_aspect: false,
            keep_layers: true,
            anchor: (1, 1),
            snap_keys: false,
            live_preview: true,
        }
    }
}

/// Seconds of unsaved editing after which the project is autosaved.
pub const DEFAULT_AUTOSAVE_SECONDS: u32 = 60;

/// The current preferences schema version. Bump it when the on-disk shape
/// changes in a way older files need help with, and add a step to
/// [`Preferences::migrate`] (design §5).
///
/// - v2 introduced `[workspaces]`; a legacy single `dock_layout` is folded
///   into the Edit workspace.
pub const CURRENT_PREFS_VERSION: u32 = 2;

/// Schema bookkeeping. `version` gates migration of older files.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Meta {
    pub version: u32,
}

impl Default for Meta {
    /// `0` marks a file written before versioning existed; a freshly created
    /// [`Preferences`] overrides this with the current version, and
    /// [`Preferences::migrate`] turns a loaded `0` into the current one.
    fn default() -> Self {
        Meta { version: 0 }
    }
}

/// The default accent colour: voXY violet.
pub const DEFAULT_ACCENT: &str = "#7C5CFF";

/// Overall look of the interface.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Theme {
    #[default]
    Dark,
    Light,
    HighContrast,
}

/// Interface scale. `Auto` follows the operating system; the rest are fixed
/// multipliers.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum UiScale {
    #[default]
    #[serde(rename = "auto")]
    Auto,
    #[serde(rename = "1.0")]
    X1,
    #[serde(rename = "1.25")]
    X1_25,
    #[serde(rename = "1.5")]
    X1_5,
    #[serde(rename = "2.0")]
    X2,
}

/// Base font size for the interface.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FontSize {
    Small,
    #[default]
    Normal,
    Large,
}

/// How tightly timeline rows are packed.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TimelineDensity {
    Compact,
    #[default]
    Normal,
    Large,
}

impl Theme {
    /// Every theme, in display order (for the Settings dialog).
    pub const ALL: [Theme; 3] = [Theme::Dark, Theme::Light, Theme::HighContrast];
    /// The human-readable name.
    pub fn label(self) -> &'static str {
        match self {
            Theme::Dark => "Dark",
            Theme::Light => "Light",
            Theme::HighContrast => "High contrast",
        }
    }
}

impl UiScale {
    /// Every scale, in display order.
    pub const ALL: [UiScale; 5] = [
        UiScale::Auto,
        UiScale::X1,
        UiScale::X1_25,
        UiScale::X1_5,
        UiScale::X2,
    ];
    pub fn label(self) -> &'static str {
        match self {
            UiScale::Auto => "Auto (follow system)",
            UiScale::X1 => "100%",
            UiScale::X1_25 => "125%",
            UiScale::X1_5 => "150%",
            UiScale::X2 => "200%",
        }
    }

    /// The fixed zoom multiplier, or `None` for [`UiScale::Auto`] (follow the
    /// operating system — no extra zoom).
    pub fn factor(self) -> Option<f32> {
        match self {
            UiScale::Auto => None,
            UiScale::X1 => Some(1.0),
            UiScale::X1_25 => Some(1.25),
            UiScale::X1_5 => Some(1.5),
            UiScale::X2 => Some(2.0),
        }
    }
}

impl FontSize {
    /// Every size, in display order.
    pub const ALL: [FontSize; 3] = [FontSize::Small, FontSize::Normal, FontSize::Large];
    pub fn label(self) -> &'static str {
        match self {
            FontSize::Small => "Small",
            FontSize::Normal => "Normal",
            FontSize::Large => "Large",
        }
    }
}

impl TimelineDensity {
    /// Every density, in display order.
    pub const ALL: [TimelineDensity; 3] = [
        TimelineDensity::Compact,
        TimelineDensity::Normal,
        TimelineDensity::Large,
    ];
    pub fn label(self) -> &'static str {
        match self {
            TimelineDensity::Compact => "Compact",
            TimelineDensity::Normal => "Normal",
            TimelineDensity::Large => "Large",
        }
    }

    /// Height of one timeline row, in points.
    pub fn row_height(self) -> f32 {
        match self {
            TimelineDensity::Compact => 20.0,
            TimelineDensity::Normal => 24.0,
            TimelineDensity::Large => 30.0,
        }
    }
}

/// Appearance settings (design §5). Each field parses leniently: a value this
/// build does not recognise falls back to its default and the others are kept.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Appearance {
    #[serde(deserialize_with = "lenient_value")]
    pub theme: Theme,
    /// Accent colour as `#RRGGBB`; an unparseable value falls back to
    /// [`DEFAULT_ACCENT`].
    #[serde(deserialize_with = "lenient_accent")]
    pub accent: String,
    #[serde(deserialize_with = "lenient_value")]
    pub ui_scale: UiScale,
    #[serde(deserialize_with = "lenient_value")]
    pub font_size: FontSize,
    #[serde(deserialize_with = "lenient_value")]
    pub timeline_density: TimelineDensity,
}

impl Default for Appearance {
    fn default() -> Self {
        Appearance {
            theme: Theme::default(),
            accent: DEFAULT_ACCENT.to_string(),
            ui_scale: UiScale::default(),
            font_size: FontSize::default(),
            timeline_density: TimelineDensity::default(),
        }
    }
}

/// Deserializes one value, falling back to the type's default (with a warning)
/// when it does not match — so one bad setting never discards the rest.
fn lenient_value<'de, D, T>(d: D) -> Result<T, D::Error>
where
    D: serde::Deserializer<'de>,
    T: serde::Deserialize<'de> + Default,
{
    let value = toml::Value::deserialize(d)?;
    Ok(T::deserialize(value.clone()).unwrap_or_else(|e| {
        tracing::warn!("ignoring invalid preference value {value}: {e}");
        T::default()
    }))
}

/// `true` for a `#RRGGBB` hex colour.
fn is_hex_color(s: &str) -> bool {
    let bytes = s.as_bytes();
    bytes.len() == 7 && bytes[0] == b'#' && bytes[1..].iter().all(u8::is_ascii_hexdigit)
}

/// Reads an accent colour, falling back to [`DEFAULT_ACCENT`] when it is not a
/// `#RRGGBB` string.
fn lenient_accent<'de, D>(d: D) -> Result<String, D::Error>
where
    D: serde::Deserializer<'de>,
{
    let value = toml::Value::deserialize(d)?;
    match value.as_str() {
        Some(s) if is_hex_color(s) => Ok(s.to_string()),
        _ => {
            tracing::warn!("ignoring invalid accent colour {value}");
            Ok(DEFAULT_ACCENT.to_string())
        }
    }
}

/// How much of the interface to show (design §5). Lower levels hide
/// professional-only options.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum InterfaceLevel {
    Simple,
    #[default]
    Standard,
    Advanced,
}

impl InterfaceLevel {
    /// Every level, in display order (for the Settings dialog).
    pub const ALL: [InterfaceLevel; 3] = [
        InterfaceLevel::Simple,
        InterfaceLevel::Standard,
        InterfaceLevel::Advanced,
    ];
    pub fn label(self) -> &'static str {
        match self {
            InterfaceLevel::Simple => "Simple",
            InterfaceLevel::Standard => "Standard",
            InterfaceLevel::Advanced => "Advanced",
        }
    }
    /// Whether professional (advanced) options are shown. Hidden only at the
    /// Simple level.
    pub fn shows_advanced(self) -> bool {
        !matches!(self, InterfaceLevel::Simple)
    }
}

/// Interface settings (design §5).
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Interface {
    #[serde(deserialize_with = "lenient_value")]
    pub level: InterfaceLevel,
}

/// How many recently used effects the Effects & Presets panel remembers.
pub const MAX_RECENT_EFFECTS: usize = 12;

/// Effects the user favourited and applied lately (design §5 `[effects]`).
/// Effect type IDs, kept as text: an effect from a plugin that is gone stays
/// in the list, and shows greyed, until the user drops it. Preferences, not
/// the project file, so favourites follow the user between projects.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct EffectsPrefs {
    /// In the order they were favourited.
    #[serde(deserialize_with = "lenient_list")]
    pub favorites: Vec<String>,
    /// Newest first, at most [`MAX_RECENT_EFFECTS`], no repeats.
    #[serde(deserialize_with = "lenient_list")]
    pub recents: Vec<String>,
}

impl EffectsPrefs {
    /// Drops repeats and blanks from both lists and caps `recents`, for a
    /// file edited by hand or written by another build.
    pub fn tidy(&mut self) {
        let mut seen = std::collections::HashSet::new();
        self.favorites
            .retain(|id| !id.is_empty() && seen.insert(id.clone()));
        seen.clear();
        self.recents
            .retain(|id| !id.is_empty() && seen.insert(id.clone()));
        self.recents.truncate(MAX_RECENT_EFFECTS);
    }

    /// Records that `id` was just applied: it moves to the front of
    /// `recents`, and the oldest falls off past the cap.
    pub fn note_used(&mut self, id: &str) {
        self.recents.retain(|r| r != id);
        self.recents.insert(0, id.to_owned());
        self.recents.truncate(MAX_RECENT_EFFECTS);
    }

    pub fn is_favorite(&self, id: &str) -> bool {
        self.favorites.iter().any(|f| f == id)
    }

    /// Adds `id` to the favourites, or removes it if it is there. Returns
    /// whether it is a favourite now.
    pub fn toggle_favorite(&mut self, id: &str) -> bool {
        if let Some(at) = self.favorites.iter().position(|f| f == id) {
            self.favorites.remove(at);
            false
        } else {
            self.favorites.push(id.to_owned());
            true
        }
    }
}

/// A named dock layout (design §6). Workspaces are **global** preferences;
/// per-project layout stays in `ui_state`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Workspace {
    pub name: String,
    /// The dock arrangement as `layout.rs` text.
    pub layout: String,
}

/// The saved workspaces and which one is active.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Workspaces {
    /// The name of the workspace currently applied.
    pub active: String,
    /// All workspaces, in menu order. One unreadable entry is dropped alone.
    #[serde(deserialize_with = "lenient_list")]
    pub list: Vec<Workspace>,
}

impl Workspaces {
    /// Whether a workspace named `name` already exists.
    pub fn contains(&self, name: &str) -> bool {
        self.list.iter().any(|w| w.name == name)
    }

    /// Adds a workspace with `layout` and makes it active. The caller ensures
    /// the name is non-empty and not already taken.
    pub fn add(&mut self, name: String, layout: String) {
        self.active.clone_from(&name);
        self.list.push(Workspace { name, layout });
    }

    /// Renames the active workspace to `new` (and the active marker with it).
    pub fn rename_active(&mut self, new: String) {
        let active = self.active.clone();
        if let Some(ws) = self.list.iter_mut().find(|w| w.name == active) {
            ws.name.clone_from(&new);
        }
        self.active = new;
    }

    /// Removes the active workspace and makes the first remaining one active,
    /// returning its layout. Keeps (and returns `None` for) the last workspace,
    /// so there is always at least one.
    pub fn delete_active(&mut self) -> Option<String> {
        if self.list.len() <= 1 {
            return None;
        }
        let active = self.active.clone();
        self.list.retain(|w| w.name != active);
        let first = self.list.first()?;
        self.active.clone_from(&first.name);
        Some(first.layout.clone())
    }
}

impl Default for Workspaces {
    fn default() -> Self {
        let list = crate::panels::builtin_workspaces()
            .into_iter()
            .filter_map(|(name, dock)| {
                crate::layout::to_text(&dock).map(|layout| Workspace {
                    name: name.to_owned(),
                    layout,
                })
            })
            .collect();
        Workspaces {
            active: "Edit".to_owned(),
            list,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Preferences {
    /// Schema version, for migrating older files (design §5).
    pub meta: Meta,
    /// Appearance: theme, accent, scale, font size, timeline density.
    pub appearance: Appearance,
    /// Named dock layouts and the active one (design §6).
    pub workspaces: Workspaces,
    /// Interface level (design §5).
    pub interface: Interface,
    /// Favourite and recently used effects (design §5 `[effects]`).
    pub effects: EffectsPrefs,
    pub user_presets: Vec<UserPreset>,
    /// Saved keyframe easings, shown in the graph editor's preset strip.
    #[serde(deserialize_with = "lenient_list")]
    pub easing_presets: Vec<EasingPreset>,
    pub comp_dialog: DialogMemory,
    /// How long after the first unsaved edit the project is autosaved, in
    /// seconds; `0` turns autosave off. Editable in Settings ▸ Behavior.
    pub autosave_seconds: u32,
    /// Show the Tip of the Day on the empty-state screen (Window > Show
    /// Tips).
    pub show_tips: bool,
    /// The `id` of the tip shown last, so the next launch picks another.
    pub last_tip: Option<String>,
    /// Shortcut overrides by action id (`file.save = ["Ctrl+Alt+S"]`); an
    /// empty list unbinds the action. Only what differs from the defaults is
    /// saved. One unreadable entry is dropped alone.
    #[serde(deserialize_with = "lenient_shortcuts")]
    pub shortcuts: BTreeMap<String, Vec<String>>,
    /// Where the panels sit, as text (see `layout.rs`). `None` is the default
    /// layout. A layout that is not sound is ignored when it is loaded.
    pub dock_layout: Option<String>,
    /// What double-clicking a precomp layer does.
    pub precomp_double_click: PrecompOpen,
    /// Extra folders searched for OpenFX plugins, after `OFX_PLUGIN_PATH`
    /// and the standard folder (design §6.2).
    pub ofx_plugin_paths: Vec<PathBuf>,
    /// OpenFX plugins that failed three times, with the reason; they stay
    /// blocked until Retry (design §6.7).
    pub ofx_blocked: Vec<(String, String)>,
    /// Commands run from the command palette (design §5 `[commands]`).
    pub commands: CommandsPrefs,
    /// Top-level keys this build does not recognise, kept verbatim so a file
    /// written by a newer build survives a round trip (design §5). Not part
    /// of the schema and never goes through serde — captured after parsing
    /// and merged back when saving.
    #[serde(skip)]
    pub unknown: toml::Table,
}

/// Reads the shortcut table entry by entry (like [`lenient_list`]).
fn lenient_shortcuts<'de, D>(d: D) -> Result<BTreeMap<String, Vec<String>>, D::Error>
where
    D: serde::Deserializer<'de>,
{
    let raw = BTreeMap::<String, toml::Value>::deserialize(d)?;
    Ok(raw
        .into_iter()
        .filter_map(|(id, v)| match v.try_into::<Vec<String>>() {
            Ok(list) => Some((id, list)),
            Err(e) => {
                tracing::warn!("ignoring unreadable shortcuts for {id}: {e}");
                None
            }
        })
        .collect())
}

/// How many recently run commands the command palette remembers.
pub const MAX_RECENT_COMMANDS: usize = 8;

/// The commands the user ran from the command palette lately. Action IDs
/// (`file.save_as`), kept as text so an ID this build does not know stays
/// harmlessly in the file. Preferences, not the project file, so recents
/// follow the user between projects and no project format changes.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct CommandsPrefs {
    /// Newest first, at most [`MAX_RECENT_COMMANDS`], no repeats.
    #[serde(deserialize_with = "lenient_list")]
    pub recents: Vec<String>,
}

impl CommandsPrefs {
    /// Drops repeats and blanks and caps the list, for a file edited by hand
    /// or written by another build.
    pub fn tidy(&mut self) {
        let mut seen = std::collections::HashSet::new();
        self.recents
            .retain(|id| !id.is_empty() && seen.insert(id.clone()));
        self.recents.truncate(MAX_RECENT_COMMANDS);
    }

    /// Records that the command `id` was just run: it moves to the front,
    /// and the oldest falls off past the cap.
    pub fn note_used(&mut self, id: &str) {
        self.recents.retain(|r| r != id);
        self.recents.insert(0, id.to_owned());
        self.recents.truncate(MAX_RECENT_COMMANDS);
    }
}

impl Default for Preferences {
    fn default() -> Self {
        Preferences {
            meta: Meta {
                version: CURRENT_PREFS_VERSION,
            },
            appearance: Appearance::default(),
            workspaces: Workspaces::default(),
            interface: Interface::default(),
            effects: EffectsPrefs::default(),
            user_presets: Vec::new(),
            easing_presets: Vec::new(),
            comp_dialog: DialogMemory::default(),
            autosave_seconds: DEFAULT_AUTOSAVE_SECONDS,
            show_tips: true,
            last_tip: None,
            shortcuts: BTreeMap::new(),
            dock_layout: None,
            precomp_double_click: PrecompOpen::CurrentTab,
            ofx_plugin_paths: Vec::new(),
            ofx_blocked: Vec::new(),
            commands: CommandsPrefs::default(),
            unknown: toml::Table::new(),
        }
    }
}

/// The per-user folder for recovery files: `<config dir>/recovery`.
pub fn recovery_dir() -> Option<PathBuf> {
    config_dir_with(Os::current(), &|k| std::env::var_os(k)).map(|d| d.join("recovery"))
}

/// The per-user config directory for voXY on `os`, from environment
/// lookups, or `None` when the needed variable is missing.
pub fn config_dir_with(os: Os, env: &dyn Fn(&str) -> Option<OsString>) -> Option<PathBuf> {
    let absolute = |v: Option<OsString>| v.map(PathBuf::from).filter(|p| p.is_absolute());
    let base = match os {
        Os::Windows => absolute(env("APPDATA")),
        Os::Mac => absolute(env("HOME")).map(|h| h.join("Library").join("Application Support")),
        Os::Linux => absolute(env("XDG_CONFIG_HOME"))
            .or_else(|| absolute(env("HOME")).map(|h| h.join(".config"))),
    }?;
    Some(base.join("voXY"))
}

/// Where the preferences file lives on this machine.
pub fn default_path() -> Option<PathBuf> {
    config_dir_with(Os::current(), &|k| std::env::var_os(k)).map(|d| d.join("preferences.toml"))
}

impl Preferences {
    /// Reads `path`; anything wrong gives the defaults.
    pub fn load_from(path: &Path) -> Preferences {
        match std::fs::read_to_string(path) {
            Ok(text) => Preferences::parse(&text),
            Err(e) => {
                if e.kind() != std::io::ErrorKind::NotFound {
                    tracing::warn!("could not read {}: {e}", path.display());
                }
                Preferences::default()
            }
        }
    }

    pub fn parse(text: &str) -> Preferences {
        match toml::from_str::<Preferences>(text) {
            Ok(mut prefs) => {
                prefs.migrate();
                prefs.effects.tidy();
                prefs.commands.tidy();
                prefs.capture_unknown(text);
                prefs
            }
            Err(e) => {
                tracing::warn!("ignoring corrupt preferences: {e}");
                Preferences::default()
            }
        }
    }

    /// Records top-level keys the schema does not know (from a newer build),
    /// so [`save_to`](Self::save_to) can write them back unchanged (design §5).
    fn capture_unknown(&mut self, text: &str) {
        let Ok(raw) = toml::from_str::<toml::Table>(text) else {
            return;
        };
        // The keys this build emits for itself; everything else in the file
        // belongs to another build and is preserved verbatim.
        let Ok(toml::Value::Table(known)) = toml::Value::try_from(&*self) else {
            return;
        };
        self.unknown = raw
            .into_iter()
            .filter(|(key, _)| !known.contains_key(key))
            .collect();
    }

    /// Brings a freshly parsed file up to the current schema. Runs after a
    /// successful parse; future schema changes add a step here (design §5).
    fn migrate(&mut self) {
        // Written before versioning existed: treat as the v1 baseline before
        // the stepwise migrations below run.
        if self.meta.version == 0 {
            self.meta.version = 1;
        }
        // v2 introduced `[workspaces]`. Fold a legacy single dock layout into
        // the Edit workspace so an upgrading user keeps their arrangement.
        if self.meta.version < 2 {
            if let Some(layout) = self.dock_layout.take()
                && let Some(edit) = self.workspaces.list.iter_mut().find(|w| w.name == "Edit")
            {
                edit.layout = layout;
            }
            self.meta.version = 2;
        }
        // From a newer build: load the settings this build understands and
        // leave the recorded version alone, so the newer build still
        // recognises its own file. (Unknown keys are preserved separately.)
        if self.meta.version > CURRENT_PREFS_VERSION {
            tracing::warn!(
                "preferences.toml is version {}, newer than this build (v{CURRENT_PREFS_VERSION}); \
                 loading the settings this build understands",
                self.meta.version
            );
        }
    }

    /// Writes the file atomically, creating the directory. Unknown keys from a
    /// newer build (see [`unknown`](Self::unknown)) are merged back in, never
    /// overwriting a key this build owns.
    pub fn save_to(&self, path: &Path) -> Result<(), String> {
        let toml::Value::Table(mut table) =
            toml::Value::try_from(self).map_err(|e| e.to_string())?
        else {
            return Err("preferences did not serialize to a table".into());
        };
        for (key, value) in &self.unknown {
            table.entry(key.clone()).or_insert(value.clone());
        }
        let text = toml::to_string_pretty(&table).map_err(|e| e.to_string())?;
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
        }
        let tmp = path.with_extension("toml.tmp");
        std::fs::write(&tmp, text).map_err(|e| e.to_string())?;
        std::fs::rename(&tmp, path).map_err(|e| {
            let _ = std::fs::remove_file(&tmp);
            e.to_string()
        })
    }

    /// Adds or replaces the user preset called `preset.name`.
    pub fn upsert_preset(&mut self, preset: UserPreset) {
        match self.user_presets.iter_mut().find(|p| p.name == preset.name) {
            Some(p) => *p = preset,
            None => self.user_presets.push(preset),
        }
    }

    pub fn remove_preset(&mut self, name: &str) -> bool {
        let before = self.user_presets.len();
        self.user_presets.retain(|p| p.name != name);
        self.user_presets.len() != before
    }

    /// Saves `ease` as the easing preset called `name` (trimmed), replacing
    /// one of the same name. Returns `false` for an empty name.
    pub fn save_easing_preset(&mut self, name: &str, ease: SegmentEase) -> bool {
        let name = name.trim();
        if name.is_empty() {
            return false;
        }
        match self.easing_presets.iter_mut().find(|p| p.name == name) {
            Some(p) => p.ease = ease,
            None => self.easing_presets.push(EasingPreset {
                name: name.to_owned(),
                ease,
            }),
        }
        true
    }

    pub fn remove_easing_preset(&mut self, name: &str) -> bool {
        let before = self.easing_presets.len();
        self.easing_presets.retain(|p| p.name != name);
        self.easing_presets.len() != before
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// An absolute path on the host running the test: `C:\a\b` on Windows,
    /// `/a/b` elsewhere. `config_dir_with` checks `Path::is_absolute`, which
    /// is a property of the host, so the test inputs must be built that way
    /// (`/home/me` is not absolute on Windows).
    fn abs(parts: &[&str]) -> PathBuf {
        let root = if cfg!(windows) { r"C:\" } else { "/" };
        parts
            .iter()
            .fold(PathBuf::from(root), |p, part| p.join(part))
    }

    /// Lookup closure over `(name, absolute path)` pairs.
    fn vars(pairs: &[(&str, PathBuf)]) -> impl Fn(&str) -> Option<OsString> + use<> {
        let pairs: Vec<(String, OsString)> = pairs
            .iter()
            .map(|(k, v)| ((*k).to_owned(), v.clone().into_os_string()))
            .collect();
        move |k| pairs.iter().find(|(n, _)| n == k).map(|(_, v)| v.clone())
    }

    #[test]
    fn config_directories_per_os() {
        let home = abs(&["home", "me"]);
        let linux = config_dir_with(Os::Linux, &vars(&[("HOME", home.clone())]));
        assert_eq!(linux, Some(home.join(".config").join("voXY")));

        let cfg = abs(&["cfg"]);
        let xdg = config_dir_with(
            Os::Linux,
            &vars(&[("HOME", home.clone()), ("XDG_CONFIG_HOME", cfg.clone())]),
        );
        assert_eq!(xdg, Some(cfg.join("voXY")));

        // A relative XDG value is ignored, as the spec says.
        let rel = config_dir_with(
            Os::Linux,
            &vars(&[
                ("HOME", home.clone()),
                ("XDG_CONFIG_HOME", PathBuf::from("cfg")),
            ]),
        );
        assert_eq!(rel, Some(home.join(".config").join("voXY")));

        let mac_home = abs(&["Users", "me"]);
        let mac = config_dir_with(Os::Mac, &vars(&[("HOME", mac_home.clone())]));
        assert_eq!(
            mac,
            Some(
                mac_home
                    .join("Library")
                    .join("Application Support")
                    .join("voXY")
            )
        );

        // %APPDATA% on Windows (checkable on every host with a host-absolute
        // path); a relative one is ignored.
        let roaming = abs(&["Users", "me", "AppData", "Roaming"]);
        let win = config_dir_with(Os::Windows, &vars(&[("APPDATA", roaming.clone())]));
        assert_eq!(win, Some(roaming.join("voXY")));
        let win_rel = config_dir_with(Os::Windows, &vars(&[("APPDATA", PathBuf::from("rel"))]));
        assert_eq!(win_rel, None);

        // Without the variables there is no directory.
        assert_eq!(config_dir_with(Os::Windows, &vars(&[])), None);
        assert_eq!(config_dir_with(Os::Linux, &vars(&[])), None);
        assert_eq!(config_dir_with(Os::Mac, &vars(&[])), None);
    }

    fn ease_samples() -> Vec<SegmentEase> {
        use voxy_core::{EaseHandle, Interp, InterpKind, JumpMode, StepsParams};
        let mut all: Vec<SegmentEase> = InterpKind::ALL
            .iter()
            .map(|k| SegmentEase::new(k.default_interp()))
            .collect();
        all.push(SegmentEase {
            interp: Interp::Bezier,
            ease_out: EaseHandle::new(0.1, 1.4).unwrap(),
            ease_in: EaseHandle::new(0.9, -0.2).unwrap(),
        });
        all.push(SegmentEase::new(Interp::Steps(StepsParams {
            count: 9,
            jump: JumpMode::None,
            hold: 0.25,
        })));
        all
    }

    #[test]
    fn easing_presets_round_trip_through_toml_for_every_kind() {
        let mut p = Preferences::default();
        for (i, ease) in ease_samples().into_iter().enumerate() {
            assert!(p.save_easing_preset(&format!("Preset {i}"), ease));
        }
        let text = toml::to_string_pretty(&p).unwrap();
        let back = Preferences::parse(&text);
        assert_eq!(back, p, "{text}");
        assert_eq!(back.easing_presets.len(), ease_samples().len());
    }

    #[test]
    fn one_bad_easing_preset_does_not_cost_the_rest() {
        let good = SegmentEase::new(voxy_core::InterpKind::Bounce.default_interp());
        let mut p = Preferences::default();
        p.save_easing_preset("Keep me", good);
        p.user_presets.push(UserPreset {
            name: "Square".into(),
            width: 100,
            height: 100,
            pixel_aspect: PixelAspect::SQUARE,
            frame_rate: FrameRate::FPS_30,
            duration: Time::from_secs(1),
        });
        let mut text = toml::to_string_pretty(&p).unwrap();
        // A preset with an out-of-range parameter, one from a newer build
        // with an easing this build does not know, and one that is not even
        // the right shape.
        text.push_str(
            "\n[[easing_presets]]\nname = \"too bouncy\"\nease = { interp = { bounce = { count = 99 } } }\n\
             \n[[easing_presets]]\nname = \"from the future\"\nease = { interp = { wobble = {} } }\n\
             \n[[easing_presets]]\nname = 7\n",
        );
        let back = Preferences::parse(&text);
        assert_eq!(back.easing_presets.len(), 1, "{back:?}");
        assert_eq!(back.easing_presets[0].ease, good);
        assert_eq!(
            back.user_presets, p.user_presets,
            "other preferences survive"
        );
    }

    #[test]
    fn saving_a_preset_replaces_by_name_and_rejects_empty_names() {
        let a = SegmentEase::new(voxy_core::Interp::Hold);
        let b = SegmentEase::new(voxy_core::Interp::Linear);
        let mut p = Preferences::default();
        assert!(!p.save_easing_preset("   ", a));
        assert!(p.save_easing_preset("  Mine ", a));
        assert!(p.save_easing_preset("Mine", b));
        assert_eq!(p.easing_presets.len(), 1);
        assert_eq!(p.easing_presets[0].name, "Mine");
        assert_eq!(p.easing_presets[0].ease, b);
        assert!(p.remove_easing_preset("Mine"));
        assert!(!p.remove_easing_preset("Mine"));
    }

    #[test]
    fn autosave_defaults_on_and_can_be_turned_off() {
        assert_eq!(
            Preferences::default().autosave_seconds,
            DEFAULT_AUTOSAVE_SECONDS
        );
        // A file without the key keeps the default; the key can disable it.
        assert_eq!(
            Preferences::parse("user_presets = []").autosave_seconds,
            DEFAULT_AUTOSAVE_SECONDS
        );
        assert_eq!(
            Preferences::parse("autosave_seconds = 0").autosave_seconds,
            0
        );
        assert_eq!(
            Preferences::parse("autosave_seconds = 15").autosave_seconds,
            15
        );
        // A wrong type is a corrupt file: everything defaults, as before.
        assert_eq!(
            Preferences::parse("autosave_seconds = \"often\""),
            Preferences::default()
        );
    }

    #[test]
    fn missing_and_corrupt_files_give_defaults() {
        let dir = tempfile::tempdir().unwrap();
        assert_eq!(
            Preferences::load_from(&dir.path().join("none.toml")),
            Preferences::default()
        );
        let bad = dir.path().join("bad.toml");
        std::fs::write(&bad, "this is [not toml").unwrap();
        assert_eq!(Preferences::load_from(&bad), Preferences::default());
        std::fs::write(&bad, "user_presets = 5").unwrap();
        assert_eq!(
            Preferences::load_from(&bad),
            Preferences::default(),
            "wrong types too"
        );
    }

    #[test]
    fn recents_put_the_newest_first_without_repeats_and_cap_at_the_limit() {
        let mut e = EffectsPrefs::default();
        for id in ["a", "b", "c"] {
            e.note_used(id);
        }
        assert_eq!(e.recents, ["c", "b", "a"]);
        e.note_used("a");
        assert_eq!(e.recents, ["a", "c", "b"], "reuse moves it to the front");
        for n in 0..(MAX_RECENT_EFFECTS + 5) {
            e.note_used(&format!("fx{n}"));
        }
        assert_eq!(e.recents.len(), MAX_RECENT_EFFECTS);
        assert_eq!(e.recents[0], format!("fx{}", MAX_RECENT_EFFECTS + 4));
        assert!(!e.recents.iter().any(|r| r == "a"), "the oldest fell off");
    }

    #[test]
    fn favorites_toggle_and_keep_their_order() {
        let mut e = EffectsPrefs::default();
        assert!(e.toggle_favorite("x"));
        assert!(e.toggle_favorite("y"));
        assert!(e.is_favorite("x"));
        assert!(!e.toggle_favorite("x"), "a second toggle removes it");
        assert!(!e.is_favorite("x"));
        assert!(e.toggle_favorite("x"));
        assert_eq!(e.favorites, ["y", "x"]);
    }

    #[test]
    fn favorites_and_recents_survive_a_save_and_load_without_a_version_bump() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("preferences.toml");
        let mut p = Preferences::default();
        p.effects.toggle_favorite("voxy.blur.gaussian");
        p.effects.note_used("voxy.color.tint");
        p.effects.note_used("voxy.blur.box");
        p.save_to(&path).unwrap();
        let loaded = Preferences::load_from(&path);
        assert_eq!(loaded.effects, p.effects);
        assert_eq!(
            loaded.meta.version, CURRENT_PREFS_VERSION,
            "additive: no bump"
        );
        let text = std::fs::read_to_string(&path).unwrap();
        assert!(text.contains("[effects]"), "{text}");
    }

    #[test]
    fn an_older_file_without_effects_loads_with_empty_lists() {
        let p = Preferences::parse("autosave_seconds = 30\n");
        assert_eq!(p.effects, EffectsPrefs::default());
    }

    #[test]
    fn hand_edited_effect_lists_are_tidied_and_a_bad_entry_costs_only_itself() {
        let many: Vec<String> = (0..30).map(|n| format!("\"fx{n}\"")).collect();
        let text = format!(
            "[effects]\nfavorites = [\"a\", 7, \"a\", \"\", \"b\"]\nrecents = [{}]\n",
            many.join(", ")
        );
        let p = Preferences::parse(&text);
        assert_eq!(p.effects.favorites, ["a", "b"]);
        assert_eq!(p.effects.recents.len(), MAX_RECENT_EFFECTS);
        assert_eq!(p.effects.recents[0], "fx0");
    }

    #[test]
    fn presets_round_trip_and_unknown_keys_are_ignored() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("sub").join("preferences.toml");
        let mut p = Preferences::default();
        p.upsert_preset(UserPreset {
            name: "Mine".into(),
            width: 1080,
            height: 1350,
            pixel_aspect: PixelAspect::SQUARE,
            frame_rate: FrameRate::FPS_29_97,
            duration: Time::from_secs(15),
        });
        p.comp_dialog.keep_layers = false;
        p.save_to(&path).unwrap();
        assert_eq!(Preferences::load_from(&path), p);
        let text = std::fs::read_to_string(&path).unwrap() + "\nfuture = 1\n";
        assert_eq!(Preferences::parse(&text), p);
        // Replacing by name keeps one entry.
        let mut q = p.clone();
        q.upsert_preset(UserPreset {
            width: 720,
            ..q.user_presets[0].clone()
        });
        assert_eq!(q.user_presets.len(), 1);
        assert_eq!(q.user_presets[0].width, 720);
        assert!(q.remove_preset("Mine") && !q.remove_preset("Mine"));
    }

    #[test]
    fn schema_version_defaults_to_current_and_round_trips() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("p.toml");
        let p = Preferences::default();
        assert_eq!(p.meta.version, CURRENT_PREFS_VERSION);
        p.save_to(&path).unwrap();
        let loaded = Preferences::load_from(&path);
        assert_eq!(loaded.meta.version, CURRENT_PREFS_VERSION);
        assert_eq!(loaded, p);
        let text = std::fs::read_to_string(&path).unwrap();
        assert!(
            text.contains("[meta]") && text.contains(&format!("version = {CURRENT_PREFS_VERSION}")),
            "the version is written to the file:\n{text}"
        );
    }

    #[test]
    fn a_legacy_dock_layout_moves_into_the_edit_workspace() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("p.toml");
        let legacy = crate::layout::to_text(&crate::panels::minimal_layout()).unwrap();
        let mut old = Preferences::default();
        old.meta.version = 1;
        old.dock_layout = Some(legacy.clone());
        old.save_to(&path).unwrap();

        let loaded = Preferences::load_from(&path);
        assert_eq!(loaded.meta.version, CURRENT_PREFS_VERSION);
        assert!(
            loaded.dock_layout.is_none(),
            "the legacy layout was consumed"
        );
        let edit = loaded
            .workspaces
            .list
            .iter()
            .find(|w| w.name == "Edit")
            .expect("the Edit workspace");
        assert_eq!(edit.layout, legacy, "it became the Edit workspace layout");
    }

    #[test]
    fn an_unversioned_file_migrates_to_current_keeping_its_values() {
        // A file written before versioning existed has no [meta] table.
        let p = Preferences::parse("autosave_seconds = 30\nshow_tips = false\n");
        assert_eq!(
            p.meta.version, CURRENT_PREFS_VERSION,
            "it adopts the current schema version"
        );
        assert_eq!(p.autosave_seconds, 30);
        assert!(!p.show_tips, "its settings survive the migration");
    }

    #[test]
    fn a_newer_version_file_still_loads_what_this_build_understands() {
        let text = format!(
            "[meta]\nversion = {}\n\n[comp_dialog]\nlock_aspect = true\n",
            CURRENT_PREFS_VERSION + 1
        );
        let p = Preferences::parse(&text);
        assert_eq!(
            p.meta.version,
            CURRENT_PREFS_VERSION + 1,
            "the newer version is kept, not silently downgraded"
        );
        assert!(p.comp_dialog.lock_aspect, "known settings still load");
    }

    #[test]
    fn unknown_top_level_keys_survive_a_round_trip() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("p.toml");
        // A stray key and a whole section this build does not know, as a newer
        // build might write.
        let text = "show_tips = false\n\
                    future_scalar = 7\n\
                    \n[future_section]\n\
                    enabled = true\n\
                    name = \"x\"\n";
        let p = Preferences::parse(text);
        assert!(!p.show_tips, "known settings still load");
        assert!(
            p.unknown.contains_key("future_scalar") && p.unknown.contains_key("future_section"),
            "unknown keys were captured: {:?}",
            p.unknown
        );
        p.save_to(&path).unwrap();
        let reloaded = Preferences::load_from(&path);
        assert_eq!(
            reloaded, p,
            "the file round-trips with its unknown keys intact"
        );
        let on_disk = std::fs::read_to_string(&path).unwrap();
        assert!(
            on_disk.contains("future_scalar") && on_disk.contains("[future_section]"),
            "unknown keys are written back to disk:\n{on_disk}"
        );
    }

    #[test]
    fn appearance_defaults_and_round_trips() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("p.toml");
        let a = Preferences::default().appearance;
        assert_eq!(a.theme, Theme::Dark);
        assert_eq!(a.accent, DEFAULT_ACCENT);
        assert_eq!(a.ui_scale, UiScale::Auto);
        assert_eq!(a.font_size, FontSize::Normal);
        assert_eq!(a.timeline_density, TimelineDensity::Normal);

        let mut p = Preferences::default();
        p.appearance.theme = Theme::HighContrast;
        p.appearance.accent = "#112233".into();
        p.appearance.ui_scale = UiScale::X1_25;
        p.appearance.timeline_density = TimelineDensity::Compact;
        p.save_to(&path).unwrap();
        assert_eq!(Preferences::load_from(&path), p);
    }

    #[test]
    fn workspaces_default_to_the_four_built_ins_and_round_trip() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("p.toml");
        let p = Preferences::default();
        let names: Vec<&str> = p.workspaces.list.iter().map(|w| w.name.as_str()).collect();
        assert_eq!(names, ["Edit", "Effects", "Animate", "Minimal"]);
        assert_eq!(p.workspaces.active, "Edit");
        for w in &p.workspaces.list {
            assert!(
                crate::layout::from_text(&w.layout).is_some(),
                "{} is a sound layout",
                w.name
            );
        }
        p.save_to(&path).unwrap();
        assert_eq!(Preferences::load_from(&path), p);
    }

    #[test]
    fn workspaces_add_rename_and_delete() {
        let mut ws = Workspaces::default();
        assert!(ws.contains("Edit") && !ws.contains("Mine"));

        ws.add("Mine".to_owned(), "layout-text".to_owned());
        assert_eq!(ws.active, "Mine");
        assert!(ws.contains("Mine"));
        assert_eq!(ws.list.last().unwrap().layout, "layout-text");

        ws.rename_active("Yours".to_owned());
        assert_eq!(ws.active, "Yours");
        assert!(ws.contains("Yours") && !ws.contains("Mine"));

        let next = ws.delete_active().expect("other workspaces remain");
        assert!(!ws.contains("Yours"));
        assert_eq!(ws.active, "Edit", "the first remaining becomes active");
        assert_eq!(next, ws.list[0].layout);

        // Deleting down to the last one returns None and keeps it.
        ws.list.truncate(1);
        ws.active.clone_from(&ws.list[0].name);
        assert!(ws.delete_active().is_none());
        assert_eq!(ws.list.len(), 1, "the last workspace is kept");
    }

    #[test]
    fn a_bad_workspace_entry_is_dropped_alone() {
        // The second entry is missing its `layout`, so only it is dropped.
        let text = "[workspaces]\n\
             active = \"Mine\"\n\
             [[workspaces.list]]\n\
             name = \"Mine\"\n\
             layout = \"{}\"\n\
             [[workspaces.list]]\n\
             name = \"Broken\"\n";
        let p = Preferences::parse(text);
        assert_eq!(p.workspaces.active, "Mine");
        let names: Vec<&str> = p.workspaces.list.iter().map(|w| w.name.as_str()).collect();
        assert_eq!(names, ["Mine"]);
    }

    #[test]
    fn interface_level_defaults_to_standard_and_falls_back() {
        assert_eq!(
            Preferences::default().interface.level,
            InterfaceLevel::Standard
        );
        assert!(!InterfaceLevel::Simple.shows_advanced());
        assert!(
            InterfaceLevel::Standard.shows_advanced() && InterfaceLevel::Advanced.shows_advanced()
        );
        // Round trip and lenient fallback.
        let p = Preferences::parse("[interface]\nlevel = \"simple\"\n");
        assert_eq!(p.interface.level, InterfaceLevel::Simple);
        let bad = Preferences::parse("[interface]\nlevel = \"wizard\"\n");
        assert_eq!(
            bad.interface.level,
            InterfaceLevel::Standard,
            "unknown falls back"
        );
    }

    #[test]
    fn scale_factors_and_densities_map_as_expected() {
        assert_eq!(UiScale::Auto.factor(), None);
        assert_eq!(UiScale::X1.factor(), Some(1.0));
        assert_eq!(UiScale::X2.factor(), Some(2.0));
        assert!(
            TimelineDensity::Compact.row_height() < TimelineDensity::Normal.row_height()
                && TimelineDensity::Normal.row_height() < TimelineDensity::Large.row_height()
        );
    }

    #[test]
    fn a_bad_appearance_value_falls_back_but_keeps_the_others() {
        let p = Preferences::parse(
            "[appearance]\n\
             theme = \"banana\"\n\
             accent = \"#AABBCC\"\n\
             ui_scale = \"3.0\"\n\
             timeline_density = \"compact\"\n",
        );
        assert_eq!(p.appearance.theme, Theme::Dark, "unknown theme falls back");
        assert_eq!(
            p.appearance.ui_scale,
            UiScale::Auto,
            "unknown scale falls back"
        );
        assert_eq!(p.appearance.accent, "#AABBCC", "a valid neighbour is kept");
        assert_eq!(
            p.appearance.timeline_density,
            TimelineDensity::Compact,
            "a valid neighbour is kept"
        );
        // A non-hex accent falls back to the default.
        let q = Preferences::parse("[appearance]\naccent = \"purple\"\n");
        assert_eq!(q.appearance.accent, DEFAULT_ACCENT);
    }

    #[test]
    fn partial_files_fill_in_defaults() {
        let p = Preferences::parse("[comp_dialog]\nlock_aspect = true\n");
        assert!(p.comp_dialog.lock_aspect);
        assert!(p.comp_dialog.keep_layers && p.comp_dialog.live_preview);
        assert_eq!(p.user_presets.len(), 0);
    }

    #[test]
    fn tips_are_on_by_default_and_remembered() {
        let p = Preferences::default();
        assert!(p.show_tips && p.last_tip.is_none());
        let old = Preferences::parse("autosave_seconds = 15");
        assert!(
            old.show_tips && old.last_tip.is_none(),
            "older files get defaults"
        );
        let off = Preferences::parse("show_tips = false\nlast_tip = \"reset-layout\"");
        assert!(!off.show_tips);
        assert_eq!(off.last_tip.as_deref(), Some("reset-layout"));
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("p.toml");
        off.save_to(&path).unwrap();
        assert_eq!(Preferences::load_from(&path), off);
    }

    #[test]
    fn shortcuts_and_layout_are_saved_and_one_bad_entry_costs_only_itself() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("p.toml");
        let mut p = Preferences::default();
        assert!(p.shortcuts.is_empty() && p.dock_layout.is_none());
        p.shortcuts
            .insert("file.save".into(), vec!["Ctrl+Alt+S".into()]);
        p.shortcuts.insert("file.quit".into(), vec![]);
        p.dock_layout = Some(crate::layout::to_text(&crate::panels::default_layout()).unwrap());
        p.save_to(&path).unwrap();
        assert_eq!(Preferences::load_from(&path), p);
        // A wrongly typed entry is dropped; the rest of the file survives.
        let text = "show_tips = false\n[shortcuts]\n\"file.save\" = \"oops\"\n\"file.open\" = [\"Ctrl+O\"]\n";
        let loaded = Preferences::parse(text);
        assert!(!loaded.show_tips);
        assert_eq!(loaded.shortcuts.len(), 1);
        assert_eq!(loaded.shortcuts["file.open"], ["Ctrl+O"]);
        // Older files have neither.
        let old = Preferences::parse("autosave_seconds = 30");
        assert!(old.shortcuts.is_empty() && old.dock_layout.is_none());
    }

    #[test]
    fn command_recents_put_the_newest_first_and_cap_at_the_limit() {
        let mut c = CommandsPrefs::default();
        for id in ["a", "b", "c"] {
            c.note_used(id);
        }
        assert_eq!(c.recents, ["c", "b", "a"]);
        c.note_used("a");
        assert_eq!(c.recents, ["a", "c", "b"], "reuse moves it to the front");
        for n in 0..(MAX_RECENT_COMMANDS + 5) {
            c.note_used(&format!("cmd{n}"));
        }
        assert_eq!(c.recents.len(), MAX_RECENT_COMMANDS);
        assert_eq!(c.recents[0], format!("cmd{}", MAX_RECENT_COMMANDS + 4));
        assert!(!c.recents.iter().any(|r| r == "a"), "the oldest fell off");
    }

    #[test]
    fn command_recents_survive_a_save_and_load_without_a_version_bump() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("preferences.toml");
        let mut p = Preferences::default();
        p.commands.note_used("file.save");
        p.commands.note_used("edit.undo");
        p.save_to(&path).unwrap();
        let loaded = Preferences::load_from(&path);
        assert_eq!(loaded.commands.recents, ["edit.undo", "file.save"]);
        assert_eq!(
            loaded.meta.version, CURRENT_PREFS_VERSION,
            "additive: no bump"
        );
        assert!(
            std::fs::read_to_string(&path)
                .unwrap()
                .contains("[commands]")
        );
    }

    #[test]
    fn an_older_file_without_commands_loads_with_no_recents() {
        let p = Preferences::parse("autosave_seconds = 30\n");
        assert_eq!(p.commands, CommandsPrefs::default());
    }

    #[test]
    fn hand_edited_command_recents_are_tidied() {
        let many: Vec<String> = (0..30).map(|n| format!("\"c{n}\"")).collect();
        let text = format!(
            "[commands]\nrecents = [\"a\", 7, \"a\", \"\", {}]\n",
            many.join(", ")
        );
        let p = Preferences::parse(&text);
        assert_eq!(p.commands.recents.len(), MAX_RECENT_COMMANDS);
        assert_eq!(&p.commands.recents[..2], ["a", "c0"]);
    }
}
