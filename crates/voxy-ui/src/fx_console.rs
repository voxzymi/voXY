//! The FX Console: a small search popup that applies an effect to the
//! selected layers without leaving the keyboard (Effect > FX Console).
//!
//! Type to search the effect registry (the shared search index in
//! [`Mode::Fuzzy`], so `gblur` finds "Gaussian Blur"), move with the arrow
//! keys, then
//!
//! * **Enter** applies the highlighted effect to every selected layer as one
//!   undo step and closes the console;
//! * **Shift+Enter** applies it and keeps the console open (every apply is
//!   an undo step of its own);
//! * **Escape** closes it.
//!
//! With an empty query the list shows recently used effects first, then
//! favourites, then everything else by name. Blocklisted effects and
//! favourites or recents that are not installed stay in the list, greyed
//! with the reason, and cannot be applied (as in the Effects & Presets
//! panel).
//!
//! Everything but the drawing ([`show`]) is plain data and is covered by
//! headless tests: [`build_rows`] makes the result list and [`plan`] decides
//! what an Enter does. Applying goes through
//! [`crate::effects_panel::apply_to_layers`], i.e. `AddEffect` commands in
//! one history transaction; the console itself never edits the document.

use std::sync::Arc;

use egui::{Context, Id, Key, Modifiers, RichText, Ui};
use voxy_core::registry::EffectDef;
use voxy_core::search::Mode;
use voxy_core::{EffectTypeId, LayerId};

use crate::effects_browse::{Entry, Source, entry};
use crate::state::EditorState;

/// Shown when Enter is pressed with no layer selected.
pub const NO_LAYER: &str = "Select a layer to apply an effect to.";

/// Shown when Enter is pressed and nothing matches the query.
pub const NO_MATCH: &str = "No effect matches.";

/// Where a new effect goes in a layer's stack: `None` appends it, so it is
/// applied last and is the top of the render stack (the result everything
/// else feeds into). This is where every other way of applying an effect
/// (double-click in the Effects panel, drops, Apply Last Effect) puts it, so
/// the console behaves the same. In Effect Controls (stack order, first
/// applied first) that is the bottom section. To make the console insert at
/// the head of the list instead, change this to `Some(0)`.
pub const INSERT_AT: Option<usize> = None;

/// The console's view state. Never a command: opening, typing and moving
/// the highlight do not touch the document or the undo history.
#[derive(Debug, Clone, Default)]
pub struct Console {
    pub query: String,
    /// Index of the highlighted row in the current result list.
    pub selected: usize,
    /// Why the last Enter did nothing, shown under the list.
    pub notice: Option<String>,
    /// An effect to highlight on the next frame, once the list has been
    /// rebuilt (an apply moves the effect to the front of the recents).
    pin: Option<String>,
    /// The list is scrolled to the highlight on the next frame.
    reveal: bool,
    /// The text field has been focused.
    focused: bool,
}

impl Console {
    /// Moves the highlight by `delta` rows in a list of `len`, wrapping
    /// round at both ends.
    pub fn step(&mut self, delta: isize, len: usize) {
        if len == 0 {
            self.selected = 0;
            return;
        }
        let len = isize::try_from(len).unwrap_or(isize::MAX);
        let at = isize::try_from(self.selected).unwrap_or(0);
        self.selected = usize::try_from((at + delta).rem_euclid(len)).unwrap_or(0);
        self.reveal = true;
    }

    /// The query changed: back to the best match.
    pub fn query_changed(&mut self) {
        self.selected = 0;
        self.notice = None;
        self.reveal = true;
    }

    /// Keeps the highlight in range and applies a pending pin.
    pub fn settle(&mut self, rows: &[Entry]) {
        if let Some(id) = self.pin.take()
            && let Some(at) = rows.iter().position(|r| r.id == id)
        {
            self.selected = at;
            self.reveal = true;
        }
        self.selected = self.selected.min(rows.len().saturating_sub(1));
    }
}

/// The rows for `query`, best first.
///
/// A non-blank query is a fuzzy search of the shared index. A blank one
/// lists recents (newest first), then favourites that are not recents, then
/// every other effect by name; each effect once.
pub fn build_rows(src: &Source<'_>, query: &str) -> Vec<Entry> {
    let query = query.trim();
    if !query.is_empty() {
        return src
            .index
            .find(query, Mode::Fuzzy)
            .into_iter()
            .map(|e| entry(src, &e.id, Some(e)))
            .collect();
    }
    let mut seen = std::collections::HashSet::new();
    let mut rows = Vec::new();
    let remembered = src.prefs.recents.iter().chain(src.prefs.favorites.iter());
    for id in remembered {
        if seen.insert(id.as_str()) {
            rows.push(entry(src, id, src.index.get(id)));
        }
    }
    for e in src.index.find("", Mode::Fuzzy) {
        if seen.insert(e.id.as_str()) {
            rows.push(entry(src, &e.id, Some(e)));
        }
    }
    rows
}

/// What pressing Enter on the highlighted row would do.
#[derive(Debug, Clone)]
pub enum Plan {
    /// Apply `def` to each of `layers` as one undo step.
    Apply {
        def: Arc<EffectDef>,
        layers: Vec<LayerId>,
    },
    /// Nothing is listed.
    NoMatch,
    /// No layer is selected: say so and change nothing.
    NoLayer,
    /// The highlighted row is greyed: the reason it cannot be applied.
    Unavailable(String),
}

/// Decides what Enter does for the row at `selected`, given the selected
/// `layers`.
pub fn plan(rows: &[Entry], selected: usize, layers: &[LayerId]) -> Plan {
    let Some(row) = rows.get(selected) else {
        return Plan::NoMatch;
    };
    if layers.is_empty() {
        return Plan::NoLayer;
    }
    if let Some(why) = &row.unavailable {
        return Plan::Unavailable(why.clone());
    }
    match &row.def {
        Some(def) => Plan::Apply {
            def: def.clone(),
            layers: layers.to_vec(),
        },
        None => Plan::Unavailable(crate::effects_browse::NOT_INSTALLED.to_owned()),
    }
}

/// The result rows for the console's current query, from the live state.
fn rows_for(state: &mut EditorState, query: &str) -> Vec<Entry> {
    let index = state.effects_panel.index(&state.effects);
    let blocked = |t: &EffectTypeId| state.ofx_blocked(t);
    build_rows(
        &Source {
            registry: &state.effects,
            index: &index,
            prefs: &state.prefs.effects,
            blocked: &blocked,
            presets: &[],
            problems: &[],
        },
        query,
    )
}

/// Carries out Enter (`keep_open` false) or Shift+Enter (`keep_open` true)
/// on the highlighted row. Returns whether the console stays open: it does
/// when nothing was applied (the reason is left in `console.notice` and the
/// status bar) or when `keep_open` is set.
pub fn activate(
    state: &mut EditorState,
    console: &mut Console,
    rows: &[Entry],
    keep_open: bool,
) -> bool {
    let layers = state.selected_layer_ids();
    activate_on(state, console, rows, &layers, keep_open)
}

/// [`activate`] on an explicit list of target layers (what the selection
/// is, once the timeline can select several).
pub fn activate_on(
    state: &mut EditorState,
    console: &mut Console,
    rows: &[Entry],
    layers: &[LayerId],
    keep_open: bool,
) -> bool {
    match plan(rows, console.selected, layers) {
        Plan::Apply { def, layers } => {
            crate::effects_panel::apply_to_layers_at(state, &layers, INSERT_AT, &def);
            console.notice = None;
            console.pin = Some(def.type_id.as_str().to_owned());
            keep_open
        }
        Plan::NoMatch => {
            console.notice = Some(NO_MATCH.to_owned());
            true
        }
        Plan::NoLayer => {
            state.info(NO_LAYER);
            console.notice = Some(NO_LAYER.to_owned());
            true
        }
        Plan::Unavailable(why) => {
            state.info(why.clone());
            console.notice = Some(why);
            true
        }
    }
}

/// Draws the console if it is open and handles its keys.
pub fn show(ctx: &Context, state: &mut EditorState) {
    let Some(mut console) = state.fx_console.take() else {
        return;
    };
    // Keys are read before the widgets, so the text field never sees the
    // arrows or Enter.
    let (shift_enter, enter, down, up, toggle) = ctx.input_mut(|i| {
        let toggle = state
            .keymap
            .bindings(crate::actions::Action::EffectConsole)
            .iter()
            .any(|s| i.consume_shortcut(s));
        (
            i.consume_key(Modifiers::SHIFT, Key::Enter),
            i.consume_key(Modifiers::NONE, Key::Enter),
            i.consume_key(Modifiers::NONE, Key::ArrowDown),
            i.consume_key(Modifiers::NONE, Key::ArrowUp),
            toggle,
        )
    });
    let mut rows = rows_for(state, &console.query);
    console.settle(&rows);
    if down {
        console.step(1, rows.len());
    }
    if up {
        console.step(-1, rows.len());
    }
    let mut open = !toggle;
    if open && (enter || shift_enter) {
        open = activate(state, &mut console, &rows, shift_enter);
        if open {
            rows = rows_for(state, &console.query);
            console.settle(&rows);
        }
    }

    let mut clicked: Option<(usize, bool)> = None;
    if open {
        let layers = state.selected_layer_ids().len();
        let width = 460.0_f32.min((ctx.content_rect().width() - 32.0).max(280.0));
        let modal = egui::Modal::new(Id::new("voxy-fx-console")).show(ctx, |ui| {
            ui.set_width(width);
            let field = ui.add(
                egui::TextEdit::singleline(&mut console.query)
                    .hint_text("Search effects…")
                    .desired_width(f32::INFINITY),
            );
            if !console.focused {
                field.request_focus();
                console.focused = true;
            }
            if field.changed() {
                console.query_changed();
                rows = rows_for(state, &console.query);
                console.settle(&rows);
            }
            ui.add_space(4.0);
            clicked = list(ui, &mut console, &rows);
            ui.add_space(4.0);
            footer(ui, &console, layers);
        });
        if modal.should_close() {
            open = false;
        }
    }
    if let Some((at, keep_open)) = clicked
        && open
    {
        console.selected = at;
        open = activate(state, &mut console, &rows, keep_open);
    }
    if open {
        state.fx_console = Some(console);
    }
}

/// The result rows. Returns the row clicked, and whether Shift was held.
fn list(ui: &mut Ui, console: &mut Console, rows: &[Entry]) -> Option<(usize, bool)> {
    let mut clicked = None;
    if rows.is_empty() {
        ui.weak(NO_MATCH);
        return None;
    }
    egui::ScrollArea::vertical()
        .max_height(300.0)
        .auto_shrink([false, true])
        .show(ui, |ui| {
            for (i, row) in rows.iter().enumerate() {
                let selected = i == console.selected;
                let greyed = row.unavailable.is_some();
                let mut name = RichText::new(&row.name);
                if greyed {
                    name = name.weak();
                }
                let response = ui
                    .horizontal(|ui| {
                        let r = ui.selectable_label(selected, name);
                        if !row.category.is_empty() {
                            ui.weak(&row.category);
                        }
                        if row.favorite {
                            ui.weak("★");
                        }
                        r
                    })
                    .inner;
                if selected && console.reveal {
                    response.scroll_to_me(None);
                }
                let response = if let Some(why) = &row.unavailable {
                    response.on_hover_text(why)
                } else if row.description.is_empty() {
                    response
                } else {
                    response.on_hover_text(&row.description)
                };
                if response.clicked() {
                    clicked = Some((i, ui.input(|i| i.modifiers.shift)));
                }
            }
        });
    console.reveal = false;
    clicked
}

/// The line under the list: why Enter did nothing, or what it will do.
fn footer(ui: &mut Ui, console: &Console, layers: usize) {
    if let Some(n) = &console.notice {
        ui.colored_label(ui.visuals().warn_fg_color, n);
    } else if layers == 0 {
        ui.weak(NO_LAYER);
    } else if layers == 1 {
        ui.weak("Applies to the selected layer.");
    } else {
        ui.weak(format!("Applies to the {layers} selected layers."));
    }
    ui.weak("Enter applies · Shift+Enter applies and keeps this open · Esc closes");
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use std::collections::HashMap;

    use voxy_core::LinearRgba;
    use voxy_core::command::AddSolidLayer;
    use voxy_core::effect::{OfxContext, OfxInstanceData};
    use voxy_core::registry::{Category, EffectOrigin, EffectRegistry, EffectSpace};

    use super::*;
    use crate::actions::{Action, Keymap, fx_console_default};
    use crate::prefs::EffectsPrefs;

    fn ofx(id: &str, name: &str, group: &str) -> EffectDef {
        EffectDef {
            type_id: EffectTypeId::new(&format!("ofx:{id}")),
            version: 1,
            name: name.into(),
            category: Category::Plugin(group.into()),
            description: format!("{name} from a plugin.").into(),
            params: Arc::new([]),
            groups: Arc::new([]),
            space: EffectSpace::Working,
            seeded: false,
            origin: EffectOrigin::Ofx {
                binary: "x.ofx".into(),
                index: 0,
                plugin: OfxInstanceData {
                    plugin: id.into(),
                    version: [1, 0],
                    context: OfxContext::Filter,
                    bundle: None,
                },
            },
        }
    }

    struct Fixture {
        registry: EffectRegistry,
        prefs: EffectsPrefs,
        blocked: HashMap<String, String>,
    }

    impl Fixture {
        fn new() -> Self {
            let mut registry = EffectRegistry::with_builtins();
            registry
                .register(ofx("org.a.Soft", "Soft Focus", "Filter/Blur"))
                .unwrap();
            Fixture {
                registry,
                prefs: EffectsPrefs::default(),
                blocked: HashMap::new(),
            }
        }

        fn rows(&self, query: &str) -> Vec<Entry> {
            let index = self.registry.search_index();
            let blocked = |t: &EffectTypeId| self.blocked.get(t.as_str()).cloned();
            build_rows(
                &Source {
                    registry: &self.registry,
                    index: &index,
                    prefs: &self.prefs,
                    blocked: &blocked,
                    presets: &[],
                    problems: &[],
                },
                query,
            )
        }
    }

    fn names(rows: &[Entry]) -> Vec<&str> {
        rows.iter().map(|r| r.name.as_str()).collect()
    }

    fn id_of(f: &Fixture, name: &str) -> String {
        f.rows("").into_iter().find(|r| r.name == name).unwrap().id
    }

    fn state_with_layers(n: usize) -> (EditorState, Vec<LayerId>) {
        let mut s = EditorState::new(EditorState::untitled());
        let settings = s.history.current().meta.settings.new_comp.clone();
        s.create_composition(settings, None).expect("composition");
        let comp = s.comp_id().expect("comp");
        for _ in 0..n {
            s.execute(AddSolidLayer {
                comp,
                name: None,
                color: LinearRgba::WHITE,
                index: 0,
            });
        }
        let layers = s
            .history
            .current()
            .comp(comp)
            .unwrap()
            .layers
            .iter()
            .map(|l| l.id)
            .collect();
        (s, layers)
    }

    fn effects_of(s: &EditorState, layer: LayerId) -> Vec<String> {
        s.history
            .current()
            .find_layer(layer)
            .unwrap()
            .1
            .effects
            .iter()
            .map(|e| e.type_id.as_str().to_owned())
            .collect()
    }

    fn row_named(s: &mut EditorState, query: &str, name: &str) -> (Vec<Entry>, usize) {
        let rows = rows_for(s, query);
        let at = rows.iter().position(|r| r.name == name).unwrap();
        (rows, at)
    }

    // ------------------------------------------------------------ results

    #[test]
    fn fuzzy_search_finds_letters_in_order_and_ranks_literal_matches_first() {
        let f = Fixture::new();
        assert_eq!(names(&f.rows("gblur"))[0], "Gaussian Blur", "fuzzy");
        // A literal prefix beats a fuzzy hit; the tie-break is stable.
        let blur = f.rows("blur");
        assert!(names(&blur).contains(&"Gaussian Blur"));
        assert!(names(&blur).contains(&"Box Blur"));
        let first_fuzzy_only = blur
            .iter()
            .position(|r| !r.name.to_lowercase().contains("blur"));
        let last_literal = blur
            .iter()
            .rposition(|r| r.name.to_lowercase().contains("blur"))
            .unwrap();
        if let Some(p) = first_fuzzy_only {
            assert!(last_literal < p, "name matches come before the rest");
        }
        // Ranking does not depend on the case of the query.
        assert_eq!(names(&f.rows("GBLUR")), names(&f.rows("gblur")));
        assert_eq!(f.rows("zzzqqq"), []);
    }

    #[test]
    fn an_empty_query_lists_recents_then_favorites_then_the_rest_by_name() {
        let mut f = Fixture::new();
        let gauss = id_of(&f, "Gaussian Blur");
        let invert = id_of(&f, "Invert");
        let soft = id_of(&f, "Soft Focus");
        f.prefs.favorites = vec![invert.clone(), soft.clone()];
        f.prefs.note_used(&soft);
        f.prefs.note_used(&gauss);
        let rows = f.rows("");
        let ids: Vec<&str> = rows.iter().map(|r| r.id.as_str()).collect();
        assert_eq!(
            &ids[..3],
            [gauss.as_str(), soft.as_str(), invert.as_str()],
            "newest recent, older recent, then the remaining favourite"
        );
        let mut seen = std::collections::HashSet::new();
        assert!(ids.iter().all(|id| seen.insert(*id)), "each effect once");
        assert_eq!(ids.len(), f.registry.len());
        let rest: Vec<String> = rows[3..].iter().map(|r| r.name.to_lowercase()).collect();
        let mut sorted = rest.clone();
        sorted.sort();
        assert_eq!(rest, sorted, "the rest is by name");
        assert!(rows[1].favorite && rows[2].favorite);
    }

    #[test]
    fn blocked_and_missing_effects_are_greyed_with_the_reason() {
        let mut f = Fixture::new();
        let soft = id_of(&f, "Soft Focus");
        f.blocked.insert(soft.clone(), "it crashed.".into());
        f.prefs.note_used("ofx:gone.Plugin");
        let rows = f.rows("soft");
        let r = rows.iter().find(|r| r.id == soft).unwrap();
        let why = r.unavailable.as_deref().unwrap();
        assert!(why.contains("it crashed."), "{why}");
        // A recent whose plugin is not installed is listed, greyed.
        let rows = f.rows("");
        assert_eq!(rows[0].id, "ofx:gone.Plugin");
        assert_eq!(
            rows[0].unavailable.as_deref(),
            Some(crate::effects_browse::NOT_INSTALLED)
        );
        assert!(rows[0].def.is_none());
    }

    #[test]
    fn highlight_wraps_and_stays_in_range() {
        let mut c = Console::default();
        c.step(-1, 4);
        assert_eq!(c.selected, 3, "up from the first wraps to the last");
        c.step(1, 4);
        assert_eq!(c.selected, 0, "down from the last wraps to the first");
        c.step(1, 0);
        assert_eq!(c.selected, 0);
        c.selected = 9;
        let f = Fixture::new();
        c.settle(&f.rows("gauss"));
        assert_eq!(c.selected, 0, "clamped to the shorter list");
        c.selected = 2;
        c.query_changed();
        assert_eq!(c.selected, 0, "typing goes back to the best match");
    }

    // --------------------------------------------------------------- plan

    #[test]
    fn plan_applies_available_rows_and_refuses_greyed_ones() {
        let mut f = Fixture::new();
        let soft = id_of(&f, "Soft Focus");
        f.blocked.insert(soft, "it crashed.".into());
        let layers = [LayerId(1)];
        let rows = f.rows("soft focus");
        assert!(matches!(
            plan(&rows, 0, &layers),
            Plan::Unavailable(w) if w.contains("it crashed.")
        ));
        let rows = f.rows("gauss");
        assert!(matches!(plan(&rows, 0, &layers), Plan::Apply { .. }));
        assert!(matches!(plan(&rows, 0, &[]), Plan::NoLayer));
        assert!(matches!(plan(&[], 0, &layers), Plan::NoMatch));
        assert!(matches!(plan(&rows, 7, &layers), Plan::NoMatch));
    }

    // -------------------------------------------------------------- apply

    #[test]
    fn enter_applies_to_every_selected_layer_as_one_undo_step() {
        let (mut s, layers) = state_with_layers(3);
        let rows = rows_for(&mut s, "gblur");
        let before = s.history.current().clone();
        // Three layers selected at once, whatever the UI exposes today.
        let mut console = Console::default();
        assert!(!activate_on(&mut s, &mut console, &rows, &layers, false));
        for &l in &layers {
            assert_eq!(effects_of(&s, l), ["voxy.blur.gaussian"], "on {l:?}");
        }
        assert_eq!(s.history.undo_label(), Some("Add Gaussian Blur"));
        assert!(s.history.undo(), "one undo");
        assert_eq!(**s.history.current(), *before, "restores every layer");
    }

    #[test]
    fn enter_with_a_selected_layer_applies_records_and_closes() {
        let (mut s, layers) = state_with_layers(1);
        s.selection = Some(layers[0]);
        let mut console = Console::default();
        let (rows, at) = row_named(&mut s, "", "Invert");
        console.selected = at;
        let revision = s.history.revision();
        let open = activate(&mut s, &mut console, &rows, false);
        assert!(!open, "Enter closes the console");
        assert_ne!(s.history.revision(), revision);
        assert_eq!(effects_of(&s, layers[0]).len(), 1);
        assert_eq!(s.prefs.effects.recents[0], rows[at].id, "recorded");
        assert_eq!(s.last_effect.as_ref().unwrap().name.as_ref(), "Invert");
    }

    #[test]
    fn a_new_effect_is_applied_last_like_every_other_way_of_adding_one() {
        let (mut s, layers) = state_with_layers(1);
        s.selection = Some(layers[0]);
        let mut console = Console::default();
        for name in ["Invert", "Gaussian Blur"] {
            let (rows, at) = row_named(&mut s, "", name);
            console.selected = at;
            activate(&mut s, &mut console, &rows, false);
        }
        let ids = effects_of(&s, layers[0]);
        assert_eq!(ids.len(), 2);
        assert_eq!(
            ids[1], "voxy.blur.gaussian",
            "the newest effect is last in the stack (applied last)"
        );
        assert_eq!(INSERT_AT, None);
    }

    #[test]
    fn shift_enter_keeps_the_console_open_and_each_apply_is_its_own_step() {
        let (mut s, layers) = state_with_layers(1);
        s.selection = Some(layers[0]);
        let mut console = Console::default();
        let (rows, at) = row_named(&mut s, "", "Invert");
        console.selected = at;
        assert!(activate(&mut s, &mut console, &rows, true), "stays open");
        let (rows, at) = row_named(&mut s, "", "Gaussian Blur");
        console.selected = at;
        assert!(activate(&mut s, &mut console, &rows, true), "stays open");
        assert_eq!(effects_of(&s, layers[0]).len(), 2);
        assert!(s.history.undo());
        assert_eq!(effects_of(&s, layers[0]).len(), 1, "one apply per step");
        assert!(s.history.undo());
        assert_eq!(effects_of(&s, layers[0]), Vec::<String>::new());
    }

    #[test]
    fn the_highlight_follows_the_applied_effect_when_the_list_reorders() {
        let (mut s, layers) = state_with_layers(1);
        s.selection = Some(layers[0]);
        let mut console = Console::default();
        let (rows, at) = row_named(&mut s, "", "Invert");
        assert!(at > 0, "Invert is not first before it is used");
        console.selected = at;
        activate(&mut s, &mut console, &rows, true);
        let rows = rows_for(&mut s, "");
        console.settle(&rows);
        assert_eq!(rows[console.selected].name, "Invert");
        assert_eq!(console.selected, 0, "now the newest recent");
    }

    #[test]
    fn no_selected_layer_shows_a_message_and_changes_nothing() {
        let (mut s, _) = state_with_layers(1);
        s.selection = None;
        let mut console = Console::default();
        let (rows, at) = row_named(&mut s, "", "Invert");
        console.selected = at;
        let revision = s.history.revision();
        let undo = s.history.undo_label().map(str::to_owned);
        let open = activate(&mut s, &mut console, &rows, false);
        assert!(open, "stays open so the user can select a layer");
        assert_eq!(s.history.revision(), revision);
        assert_eq!(s.history.undo_label().map(str::to_owned), undo);
        assert_eq!(console.notice.as_deref(), Some(NO_LAYER));
        assert_eq!(s.status.as_ref().unwrap().text, NO_LAYER);
        assert!(s.prefs.effects.recents.is_empty(), "nothing recorded");
    }

    #[test]
    fn a_greyed_row_is_not_applied() {
        let (mut s, layers) = state_with_layers(1);
        s.selection = Some(layers[0]);
        let mut console = Console::default();
        s.prefs.effects.note_used("ofx:gone.Plugin");
        let rows = rows_for(&mut s, "");
        assert_eq!(rows[0].id, "ofx:gone.Plugin");
        console.selected = 0;
        let revision = s.history.revision();
        let open = activate(&mut s, &mut console, &rows, false);
        assert!(open);
        assert_eq!(s.history.revision(), revision);
        assert_eq!(
            console.notice.as_deref(),
            Some(crate::effects_browse::NOT_INSTALLED)
        );
        assert_eq!(effects_of(&s, layers[0]), Vec::<String>::new());
    }

    // ------------------------------------------------------ drawing, keys

    fn press(key: Key, modifiers: Modifiers) -> egui::Event {
        egui::Event::Key {
            key,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers,
        }
    }

    fn frame(ctx: &Context, s: &mut EditorState, events: Vec<egui::Event>) {
        let input = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(800.0, 600.0),
            )),
            events,
            ..Default::default()
        };
        let mut out = ctx.run_ui(input, |ui| show(ui.ctx(), s));
        out.textures_delta.clear();
    }

    #[test]
    fn keys_drive_the_open_console() {
        let (mut s, layers) = state_with_layers(1);
        s.selection = Some(layers[0]);
        s.perform(Action::EffectConsole);
        assert!(s.fx_console.is_some(), "the action opens it");
        let ctx = Context::default();
        frame(&ctx, &mut s, vec![]);
        s.fx_console.as_mut().unwrap().query = "gblur".into();
        frame(&ctx, &mut s, vec![]);
        // Shift+Enter applies and keeps it open.
        frame(&ctx, &mut s, vec![press(Key::Enter, Modifiers::SHIFT)]);
        assert!(s.fx_console.is_some());
        assert_eq!(effects_of(&s, layers[0]), ["voxy.blur.gaussian"]);
        // Arrow down moves, Enter applies and closes.
        s.fx_console.as_mut().unwrap().query = "invert".into();
        frame(&ctx, &mut s, vec![]);
        frame(&ctx, &mut s, vec![press(Key::Enter, Modifiers::NONE)]);
        assert!(s.fx_console.is_none(), "Enter closes it");
        assert_eq!(effects_of(&s, layers[0]).len(), 2);
        // Escape closes without applying.
        s.perform(Action::EffectConsole);
        frame(&ctx, &mut s, vec![]);
        frame(&ctx, &mut s, vec![press(Key::Escape, Modifiers::NONE)]);
        assert!(s.fx_console.is_none(), "Escape closes it");
        assert_eq!(effects_of(&s, layers[0]).len(), 2);
    }

    #[test]
    fn arrow_keys_move_the_highlight_and_the_shortcut_closes_the_console() {
        let (mut s, layers) = state_with_layers(1);
        s.selection = Some(layers[0]);
        s.perform(Action::EffectConsole);
        let ctx = Context::default();
        frame(&ctx, &mut s, vec![]);
        frame(&ctx, &mut s, vec![press(Key::ArrowDown, Modifiers::NONE)]);
        assert_eq!(s.fx_console.as_ref().unwrap().selected, 1);
        frame(&ctx, &mut s, vec![press(Key::ArrowUp, Modifiers::NONE)]);
        assert_eq!(s.fx_console.as_ref().unwrap().selected, 0);
        let sc = s.keymap.bindings(Action::EffectConsole)[0];
        frame(&ctx, &mut s, vec![press(sc.logical_key, sc.modifiers)]);
        assert!(s.fx_console.is_none(), "the shortcut toggles it closed");
    }

    #[test]
    fn opening_needs_a_composition() {
        let mut s = EditorState::new(EditorState::untitled());
        assert!(s.availability(Action::EffectConsole).is_err());
        s.perform(Action::EffectConsole);
        assert!(s.fx_console.is_none());
    }

    // ----------------------------------------------------------- shortcut

    #[test]
    fn the_default_shortcut_is_per_platform_and_free_in_the_default_keymap() {
        let win = fx_console_default(false);
        let mac = fx_console_default(true);
        assert_eq!(
            crate::actions::shortcut_to_text(win[0]),
            "Ctrl+Space",
            "Windows and Linux"
        );
        assert_eq!(
            crate::actions::shortcut_to_text(mac[0]),
            "Ctrl+Shift+Space",
            "macOS (Cmd+Shift+Space; Cmd is the command modifier)"
        );
        // On this platform it is what the table says, nobody else has it,
        // and the default keymap has no conflicts.
        let km = Keymap::default();
        let here = fx_console_default(cfg!(target_os = "macos"));
        assert_eq!(km.bindings(Action::EffectConsole), here);
        assert!(km.conflicts().is_empty(), "{:?}", km.conflicts());
        for platform in [win, mac] {
            for &a in Action::ALL {
                if a != Action::EffectConsole {
                    assert!(
                        a.def().defaults.iter().all(|d| !platform.contains(d)),
                        "{a:?} already uses {platform:?}"
                    );
                }
            }
        }
        // Bare Space (play/pause) is untouched by Ctrl+Space.
        let press_space = |mods: Modifiers| {
            let mut input = egui::InputState::default();
            input.events.push(press(Key::Space, mods));
            input.modifiers = mods;
            km.dispatch(&mut input, false, false)
        };
        assert_eq!(press_space(Modifiers::NONE), [Action::TransportPlayPause]);
        assert_eq!(press_space(here[0].modifiers), [Action::EffectConsole]);
        // The preset keymaps leave it alone and conflict-free.
        for preset in crate::actions::KeymapPreset::ALL {
            let mut km = Keymap::default();
            preset.apply(&mut km);
            assert!(km.conflicts().is_empty(), "{preset:?} conflicts");
            assert_eq!(km.bindings(Action::EffectConsole), here);
        }
    }

    #[test]
    fn the_shortcut_can_be_rebound_and_saved() {
        let mut km = Keymap::default();
        let s = crate::actions::shortcut_from_text("Ctrl+Shift+P").unwrap();
        km.assign(Action::EffectConsole, s);
        km.remove_binding(Action::EffectConsole, 0);
        assert_eq!(km.bindings(Action::EffectConsole), [s]);
        let saved = km.to_saved();
        assert_eq!(saved["effect.console"], ["Ctrl+Shift+P"]);
        let mut again = Keymap::default();
        again.load_saved(&saved);
        assert_eq!(again.bindings(Action::EffectConsole), [s]);
        // Every platform default reads back from its saved text.
        for d in [fx_console_default(false)[0], fx_console_default(true)[0]] {
            let text = crate::actions::shortcut_to_text(d);
            assert_eq!(crate::actions::shortcut_from_text(&text), Some(d));
        }
    }
}
