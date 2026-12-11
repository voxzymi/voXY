//! The command palette (Ctrl/Cmd+K by default).
//!
//! A popup listing every action in the action table: its name, category,
//! current shortcut, and greyed with the reason when it cannot run now. Type
//! to search (fuzzy), arrow keys move, Enter runs, Escape closes. With nothing
//! typed, the commands run from the palette lately come first.
//!
//! What is listed and in which order comes from [`crate::command_list`]
//! (UI-free, tested headless). Running goes through
//! [`EditorState::perform_from_palette`], which ends in the same
//! [`EditorState::perform`] the menus and shortcuts use, so undo behaves the
//! same however a command was started.

use egui::{
    Align2, Context, Id, Key, Modifiers, Sense, TextEdit, TextStyle, Ui, WidgetInfo, WidgetType,
    vec2,
};

use crate::actions::Action;
use crate::command_list::{CommandList, Row, step_selection};
use crate::state::{AppRequest, EditorState};

/// The palette's own state while it is open.
#[derive(Debug)]
pub struct Palette {
    query: String,
    selected: usize,
    list: CommandList,
    /// Why the last Enter did nothing (the selected command is greyed).
    notice: Option<String>,
    /// The selection moved by key: scroll it into view once.
    scroll_to_selected: bool,
}

impl Palette {
    /// Opens the palette with the commands as they are now: the live keymap
    /// and what can run in the current state.
    pub fn open(state: &EditorState) -> Palette {
        Palette {
            query: String::new(),
            selected: 0,
            list: CommandList::new(&state.keymap, |a| state.availability(a)),
            notice: None,
            scroll_to_selected: false,
        }
    }
}

impl EditorState {
    /// Runs `action` chosen in the command palette. This is the shortcut
    /// path: a command that cannot run says why in the status bar and does
    /// nothing, otherwise it is remembered as a recent command (saved at
    /// once, never an undo step) and performed like any menu item. The
    /// request, if any, is for the application shell to confirm.
    pub fn perform_from_palette(&mut self, action: Action) -> Option<AppRequest> {
        if let Err(why) = self.availability(action) {
            self.info(why);
            return None;
        }
        self.prefs.commands.note_used(action.id());
        self.save_prefs();
        self.perform(action)
    }
}

/// Width of the popup, in points.
const WIDTH: f32 = 560.0;
const ROW_HEIGHT: f32 = 26.0;

/// Draws the palette if it is open. Returns the command the user chose to
/// run (the palette is closed by then); the caller runs it with
/// [`EditorState::perform_from_palette`].
pub fn show(ctx: &Context, state: &mut EditorState) -> Option<Action> {
    let mut p = state.palette.take()?;

    // Keys first, so the text field never sees the ones the list owns.
    let toggles = state.keymap.bindings(Action::EditCommandPalette);
    let (down, up, enter, escape, toggle) = ctx.input_mut(|i| {
        (
            i.consume_key(Modifiers::NONE, Key::ArrowDown),
            i.consume_key(Modifiers::NONE, Key::ArrowUp),
            i.consume_key(Modifiers::NONE, Key::Enter),
            i.consume_key(Modifiers::NONE, Key::Escape),
            toggles.iter().any(|s| i.consume_shortcut(s)),
        )
    });
    let mut close = escape || toggle;
    let mut chosen: Option<Row> = None;

    let recents = state.prefs.commands.recents.clone();
    let mut rows = p.list.palette_rows(&p.query, &recents);
    p.selected = p.selected.min(rows.len().saturating_sub(1));
    if down {
        p.selected = step_selection(p.selected, rows.len(), 1);
        p.scroll_to_selected = true;
        p.notice = None;
    }
    if up {
        p.selected = step_selection(p.selected, rows.len(), -1);
        p.scroll_to_selected = true;
        p.notice = None;
    }
    if enter {
        chosen = rows.get(p.selected).copied();
    }

    let modal = egui::Modal::new(Id::new("voxy-command-palette")).show(ctx, |ui| {
        ui.set_width(WIDTH.min((ctx.content_rect().width() - 48.0).max(280.0)));
        let edit = ui.add(
            TextEdit::singleline(&mut p.query)
                .hint_text("Type a command…")
                .desired_width(f32::INFINITY),
        );
        // The query is the only thing to type into; keep the caret there.
        edit.request_focus();
        if edit.changed() {
            rows = p.list.palette_rows(&p.query, &recents);
            p.selected = 0;
            p.notice = None;
        }
        ui.add_space(4.0);
        let height = (ctx.content_rect().height() - 220.0).clamp(120.0, 340.0);
        egui::ScrollArea::vertical()
            .max_height(height)
            .auto_shrink([false, true])
            .show(ui, |ui| {
                if rows.is_empty() {
                    ui.weak("No command matches.");
                }
                for (n, row) in rows.iter().enumerate() {
                    if draw_row(ui, &p, *row, n == p.selected) {
                        chosen = Some(*row);
                        p.selected = n;
                    }
                }
            });
        p.scroll_to_selected = false;
        ui.add_space(4.0);
        if let Some(note) = &p.notice {
            ui.colored_label(ui.visuals().warn_fg_color, note);
        } else if let Some(why) = rows
            .get(p.selected)
            .and_then(|r| p.list.entry(*r).disabled.as_deref())
        {
            ui.weak(why);
        } else {
            ui.weak("Up and Down choose, Enter runs, Esc closes.");
        }
    });
    if modal.should_close() {
        close = true;
    }

    if let Some(row) = chosen {
        match p.list.runnable(row) {
            Ok(action) => return Some(action),
            Err(why) => {
                // A greyed command never runs; say why and stay open.
                p.notice = Some(why.to_owned());
                close = false;
            }
        }
    }
    if !close {
        state.palette = Some(p);
    }
    None
}

/// Paints one row; true if it was clicked.
fn draw_row(ui: &mut Ui, p: &Palette, row: Row, selected: bool) -> bool {
    let entry = p.list.entry(row);
    let enabled = entry.enabled();
    let (rect, response) =
        ui.allocate_exact_size(vec2(ui.available_width(), ROW_HEIGHT), Sense::click());
    response.widget_info(|| WidgetInfo::labeled(WidgetType::Button, enabled, &entry.name));
    if selected && p.scroll_to_selected {
        response.scroll_to_me(None);
    }
    if ui.is_rect_visible(rect) {
        let visuals = ui.visuals();
        if selected {
            ui.painter()
                .rect_filled(rect, 3.0, visuals.selection.bg_fill);
        } else if response.hovered() {
            ui.painter()
                .rect_filled(rect, 3.0, visuals.widgets.hovered.weak_bg_fill);
        }
        let color = if enabled {
            visuals.text_color()
        } else {
            visuals.weak_text_color()
        };
        let weak = visuals.weak_text_color();
        let body = TextStyle::Body.resolve(ui.style());
        let small = TextStyle::Small.resolve(ui.style());
        let name = ui
            .painter()
            .layout_no_wrap(entry.name.clone(), body.clone(), color);
        let left = rect.left_center() + vec2(8.0, 0.0);
        let name_width = name.size().x;
        ui.painter()
            .galley(left - vec2(0.0, name.size().y / 2.0), name, color);
        let label = if row.recent {
            format!("Recent · {}", entry.category)
        } else {
            entry.category.to_owned()
        };
        ui.painter().text(
            left + vec2(name_width + 10.0, 0.0),
            Align2::LEFT_CENTER,
            label,
            small,
            weak,
        );
        if let Some(shortcut) = entry.shortcuts.first() {
            ui.painter().text(
                rect.right_center() - vec2(8.0, 0.0),
                Align2::RIGHT_CENTER,
                ui.ctx().format_shortcut(shortcut),
                body,
                weak,
            );
        }
    }
    if let Some(why) = &entry.disabled {
        response.clone().on_hover_text(why);
    }
    response.clicked()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::prefs::Preferences;

    fn state() -> EditorState {
        EditorState::new(EditorState::untitled())
    }

    fn state_with_comp() -> EditorState {
        let mut s = state();
        let settings = s.history.current().meta.settings.new_comp.clone();
        s.create_composition(settings, None).expect("composition");
        s
    }

    fn frame(state: &mut EditorState, mods: Modifiers, events: Vec<egui::Event>) -> Option<Action> {
        let ctx = Context::default();
        let mut out = None;
        let _ = mods;
        let input = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(1000.0, 700.0),
            )),
            events,
            ..Default::default()
        };
        let mut full = ctx.run_ui(input, |ui| {
            out = show(&ui.ctx().clone(), state);
        });
        full.textures_delta.clear();
        out
    }

    fn key(k: Key, modifiers: Modifiers) -> egui::Event {
        egui::Event::Key {
            key: k,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers,
        }
    }

    #[test]
    fn the_palette_opens_through_the_action_table_and_lists_every_action() {
        let mut s = state();
        assert!(s.palette.is_none());
        assert!(s.perform(Action::EditCommandPalette).is_none());
        let p = s.palette.as_ref().expect("opened");
        assert_eq!(p.list.entries().len(), Action::ALL.len());
        // Greyed entries carry the same reason the menus show.
        for e in p.list.entries() {
            assert_eq!(e.disabled, s.availability(e.action).err(), "{:?}", e.action);
        }
    }

    #[test]
    fn enter_chooses_the_selected_command_and_closes() {
        let mut s = state();
        s.perform(Action::EditCommandPalette);
        let p = s.palette.as_ref().unwrap();
        let first = p.list.palette_rows("", &[])[0];
        let expect = p.list.entry(first).action;
        assert_eq!(expect, Action::FileNewProject);
        let chosen = frame(
            &mut s,
            Modifiers::NONE,
            vec![key(Key::Enter, Modifiers::NONE)],
        );
        assert_eq!(chosen, Some(expect));
        assert!(s.palette.is_none(), "choosing closes the palette");
    }

    #[test]
    fn arrow_keys_move_the_selection_and_wrap() {
        let mut s = state();
        s.perform(Action::EditCommandPalette);
        frame(
            &mut s,
            Modifiers::NONE,
            vec![key(Key::ArrowDown, Modifiers::NONE)],
        );
        assert_eq!(s.palette.as_ref().unwrap().selected, 1);
        frame(
            &mut s,
            Modifiers::NONE,
            vec![key(Key::ArrowUp, Modifiers::NONE)],
        );
        frame(
            &mut s,
            Modifiers::NONE,
            vec![key(Key::ArrowUp, Modifiers::NONE)],
        );
        assert_eq!(s.palette.as_ref().unwrap().selected, Action::ALL.len() - 1);
    }

    #[test]
    fn escape_and_the_shortcut_close_without_running_anything() {
        let mut s = state();
        s.perform(Action::EditCommandPalette);
        assert_eq!(
            frame(
                &mut s,
                Modifiers::NONE,
                vec![key(Key::Escape, Modifiers::NONE)]
            ),
            None
        );
        assert!(s.palette.is_none());
        s.perform(Action::EditCommandPalette);
        let ctrl = Modifiers::COMMAND;
        assert_eq!(frame(&mut s, ctrl, vec![key(Key::K, ctrl)]), None);
        assert!(s.palette.is_none(), "Ctrl/Cmd+K again closes it");
        assert!(
            s.prefs.commands.recents.is_empty(),
            "unexpected result at line {}",
            line!()
        );
    }

    #[test]
    fn enter_on_a_greyed_command_stays_open_and_says_why() {
        let mut s = state();
        s.perform(Action::EditCommandPalette);
        let p = s.palette.as_mut().unwrap();
        let rows = p.list.palette_rows("", &[]);
        p.selected = rows
            .iter()
            .position(|r| !p.list.entry(*r).enabled())
            .expect("a command needs a composition");
        let why = p.list.entry(rows[p.selected]).disabled.clone();
        assert_eq!(
            frame(
                &mut s,
                Modifiers::NONE,
                vec![key(Key::Enter, Modifiers::NONE)]
            ),
            None
        );
        let p = s.palette.as_ref().expect("still open");
        assert_eq!(p.notice, why);
    }

    #[test]
    fn a_command_run_through_the_palette_is_the_direct_path_and_undoes_the_same() {
        let mut direct = state_with_comp();
        let mut via = state_with_comp();
        assert_eq!(direct.history.current(), via.history.current());
        let before = via.history.current().clone();
        let steps = |s: &EditorState| s.history.revision();
        let (d0, v0) = (steps(&direct), steps(&via));
        assert!(direct.perform(Action::LayerNewSolid).is_none());
        assert!(via.perform_from_palette(Action::LayerNewSolid).is_none());
        assert_eq!(direct.history.current(), via.history.current());
        assert_eq!(direct.history.undo_label(), via.history.undo_label());
        assert_eq!(steps(&direct) - d0, steps(&via) - v0, "one step each");
        assert_ne!(*via.history.current(), before);
        // One undo returns to the document before the command.
        assert!(via.undo());
        assert_eq!(*via.history.current(), before);
    }

    #[test]
    fn a_command_that_cannot_run_is_not_run_and_not_remembered() {
        let mut s = state();
        let revision = s.history.revision();
        // No composition: New Solid is greyed.
        assert!(s.availability(Action::LayerNewSolid).is_err());
        assert!(s.perform_from_palette(Action::LayerNewSolid).is_none());
        assert_eq!(s.history.revision(), revision);
        assert!(
            s.prefs.commands.recents.is_empty(),
            "unexpected result at line {}",
            line!()
        );
    }

    #[test]
    fn recents_are_saved_at_once_survive_a_restart_and_undo_leaves_them_alone() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("preferences.toml");
        let mut s = state_with_comp();
        s.prefs_path = Some(path.clone());
        s.perform_from_palette(Action::LayerNewSolid);
        s.perform_from_palette(Action::LayerNewAdjustment);
        s.perform_from_palette(Action::LayerNewSolid);
        s.undo();
        assert_eq!(
            s.prefs.commands.recents,
            ["layer.new_solid", "layer.new_adjustment"],
            "newest first, no repeats, untouched by undo"
        );
        let loaded = Preferences::load_from(&path);
        assert_eq!(loaded.commands.recents, s.prefs.commands.recents);
        // A new palette puts them first.
        let mut s2 = state_with_comp();
        s2.prefs = loaded;
        s2.perform(Action::EditCommandPalette);
        let p = s2.palette.as_ref().unwrap();
        let rows = p.list.palette_rows("", &s2.prefs.commands.recents);
        assert_eq!(p.list.entry(rows[0]).action, Action::LayerNewSolid);
        assert_eq!(p.list.entry(rows[1]).action, Action::LayerNewAdjustment);
    }

    #[test]
    fn opening_the_palette_is_not_an_edit() {
        let mut s = state_with_comp();
        let revision = s.history.revision();
        s.perform(Action::EditCommandPalette);
        s.perform(Action::HelpShortcutCheatSheet);
        assert_eq!(s.history.revision(), revision);
        assert!(s.cheat_sheet.is_some());
    }
}
