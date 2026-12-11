//! The Keyboard Shortcuts cheat sheet (Help > Keyboard Shortcuts).
//!
//! A window with a search box listing every action, its category and its
//! current shortcuts. It reads the live keymap every frame, so a shortcut
//! rebound in the shortcut editor shows here at once. It is a reference, not
//! an editor (Edit > Keyboard Shortcuts… changes the bindings). What is
//! listed and how a search ranks comes from [`crate::command_list`].

use egui::{Context, Id, Ui};

use crate::actions::Action;
use crate::command_list::CommandList;
use crate::state::EditorState;

/// The window's own state while it is open.
#[derive(Debug, Default, Clone)]
pub struct CheatSheet {
    query: String,
    /// The search box takes the focus when the window opens.
    focused: bool,
}

/// The shortcuts of one command as text for the current platform
/// ("Ctrl+S" or "Cmd+S"), or "Not set".
fn shortcut_text(ctx: &Context, shortcuts: &[egui::KeyboardShortcut]) -> Option<String> {
    if shortcuts.is_empty() {
        None
    } else {
        Some(
            shortcuts
                .iter()
                .map(|s| ctx.format_shortcut(s))
                .collect::<Vec<_>>()
                .join(", "),
        )
    }
}

/// Draws the cheat sheet if it is open.
pub fn show(ctx: &Context, state: &mut EditorState) {
    let Some(mut sheet) = state.cheat_sheet.take() else {
        return;
    };
    let mut open = true;
    // Every action is listed whatever the document, so availability is not
    // asked: the sheet is a reference for what is bound.
    let list = CommandList::new(&state.keymap, |_| Ok(()));
    egui::Window::new("Keyboard Shortcuts")
        .id(Id::new("voxy-shortcut-cheat-sheet"))
        .open(&mut open)
        .default_width(520.0)
        .default_height(420.0)
        .resizable(true)
        .collapsible(false)
        .show(ctx, |ui| body(ui, &mut sheet, &list));
    if open {
        state.cheat_sheet = Some(sheet);
    }
}

fn body(ui: &mut Ui, sheet: &mut CheatSheet, list: &CommandList) {
    ui.horizontal(|ui| {
        ui.label("Search:");
        let edit = ui.add(
            egui::TextEdit::singleline(&mut sheet.query)
                .hint_text("Command, menu or shortcut")
                .desired_width(f32::INFINITY),
        );
        if !sheet.focused {
            edit.request_focus();
            sheet.focused = true;
        }
    });
    let rows = list.cheat_rows(&sheet.query);
    ui.add_space(4.0);
    egui::ScrollArea::vertical()
        .auto_shrink([false, false])
        .max_height(ui.available_height() - 24.0)
        .show(ui, |ui| {
            if rows.is_empty() {
                ui.weak("No command matches.");
            }
            egui::Grid::new("voxy-cheat-sheet-grid")
                .num_columns(3)
                .striped(true)
                .spacing([16.0, 4.0])
                .show(ui, |ui| {
                    ui.strong("Command");
                    ui.strong("Category");
                    ui.strong("Shortcut");
                    ui.end_row();
                    for row in &rows {
                        let e = list.entry(*row);
                        ui.label(&e.name);
                        ui.weak(e.category);
                        match shortcut_text(ui.ctx(), &e.shortcuts) {
                            Some(text) => ui.label(text),
                            None => ui.weak("Not set"),
                        };
                        ui.end_row();
                    }
                });
        });
    ui.weak(format!(
        "{} of {} commands. Change a shortcut in Edit > Keyboard Shortcuts…",
        rows.len(),
        Action::ALL.len()
    ));
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::actions::shortcut_from_text;

    fn state() -> EditorState {
        EditorState::new(EditorState::untitled())
    }

    /// Runs a few frames of the sheet (a new window sizes itself on the
    /// first) and returns every text the last one painted.
    fn painted(state: &mut EditorState) -> String {
        let ctx = Context::default();
        let mut text = String::new();
        for _ in 0..3 {
            let input = egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(1000.0, 700.0),
                )),
                ..Default::default()
            };
            let mut output = ctx.run_ui(input, |ui| show(&ui.ctx().clone(), state));
            output.textures_delta.clear();
            text = output
                .shapes
                .iter()
                .filter_map(|s| match &s.shape {
                    egui::epaint::Shape::Text(t) => Some(t.galley.text().to_owned()),
                    _ => None,
                })
                .collect::<Vec<_>>()
                .join("\n");
        }
        text
    }

    fn has_line(text: &str, line: &str) -> bool {
        text.lines().any(|l| l == line)
    }

    fn search(state: &mut EditorState, query: &str) {
        state.cheat_sheet.as_mut().expect("open").query = query.to_owned();
    }

    #[test]
    fn the_help_action_opens_and_lists_the_default_shortcuts() {
        let mut s = state();
        assert!(s.perform(Action::HelpShortcutCheatSheet).is_none());
        assert!(s.cheat_sheet.is_some());
        let text = painted(&mut s);
        assert!(has_line(&text, "Keyboard Shortcuts"), "{text}");
        search(&mut s, "palette");
        let text = painted(&mut s);
        assert!(has_line(&text, "Command Palette"), "{text}");
        assert!(has_line(&text, "Ctrl+K"), "the palette's default: {text}");
    }

    #[test]
    fn it_shows_a_rebound_shortcut_and_not_the_old_one() {
        let mut s = state();
        s.keymap.set(
            Action::FileSave,
            vec![shortcut_from_text("Ctrl+Alt+Q").unwrap()],
        );
        s.keymap.set(Action::FileSaveAs, Vec::new());
        s.perform(Action::HelpShortcutCheatSheet);
        search(&mut s, "save");
        let text = painted(&mut s);
        assert!(has_line(&text, "Ctrl+Alt+Q"), "{text}");
        assert!(
            !has_line(&text, "Ctrl+S"),
            "the old binding is gone: {text}"
        );
        assert!(has_line(&text, "Not set"), "an unbound command: {text}");
        // Rebinding while the window is open shows on the next frame.
        s.keymap.reset(Action::FileSave);
        let text = painted(&mut s);
        assert!(has_line(&text, "Ctrl+S"), "{text}");
        assert!(!has_line(&text, "Ctrl+Alt+Q"), "{text}");
    }

    #[test]
    fn it_never_changes_the_document_or_the_keymap() {
        let mut s = state();
        let revision = s.history.revision();
        let saved = s.keymap.to_saved();
        s.perform(Action::HelpShortcutCheatSheet);
        painted(&mut s);
        assert_eq!(s.history.revision(), revision);
        assert_eq!(s.keymap.to_saved(), saved);
    }
}
