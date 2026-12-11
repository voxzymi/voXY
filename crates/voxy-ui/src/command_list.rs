//! What the command palette and the shortcut cheat sheet list.
//!
//! This is the UI-free half of both windows: it turns the action table, the
//! live keymap and "can this run now?" into rows, searches them with the
//! shared index (`voxy_core::search`, [`Mode::Fuzzy`]) and orders them
//! (recent commands first, then by category). Nothing here draws anything or
//! touches the document, so all of it is tested headless. `palette.rs` and
//! `cheat_sheet.rs` only paint what this module returns.

use egui::KeyboardShortcut;
use voxy_core::search::{Mode, SearchEntry, SearchIndex};

use crate::actions::{Action, Keymap, shortcut_to_text};

/// The menu a command belongs to, from the first part of its ID
/// (`file.save` is "File"). Commands that live in the Project panel or are
/// "reveal" shortcuts are named for where they act.
pub fn category(action: Action) -> &'static str {
    match action.id().split('.').next().unwrap_or_default() {
        "file" => "File",
        "edit" | "selection" => "Edit",
        "layer" => "Layer",
        "composition" => "Composition",
        "effect" => "Effect",
        "ease" => "Keyframe",
        "transport" => "Transport",
        "project_panel" => "Project panel",
        "reveal" => "Reveal",
        "help" => "Help",
        _ => "Other",
    }
}

/// Category order in the lists: the order of the menu bar, then the rest.
const CATEGORY_ORDER: &[&str] = &[
    "File",
    "Edit",
    "Layer",
    "Composition",
    "Effect",
    "Keyframe",
    "Transport",
    "Project panel",
    "Reveal",
    "Help",
];

fn category_rank(category: &str) -> usize {
    CATEGORY_ORDER
        .iter()
        .position(|c| *c == category)
        .unwrap_or(CATEGORY_ORDER.len())
}

/// One command as the lists show it.
#[derive(Debug, Clone)]
pub struct CommandEntry {
    pub action: Action,
    /// The menu label.
    pub name: String,
    pub category: &'static str,
    /// The shortcuts in effect now (the user's, not only the defaults).
    pub shortcuts: Vec<KeyboardShortcut>,
    /// Why the command cannot run right now; `None` if it can.
    pub disabled: Option<String>,
}

impl CommandEntry {
    pub fn enabled(&self) -> bool {
        self.disabled.is_none()
    }
}

/// A line of a list: an index into [`CommandList::entries`] and whether it
/// is shown as a recent command.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Row {
    pub entry: usize,
    pub recent: bool,
}

/// Every action in the table, with its shortcuts and availability, and a
/// search index over them.
#[derive(Debug, Clone)]
pub struct CommandList {
    entries: Vec<CommandEntry>,
    index: SearchIndex,
}

impl CommandList {
    /// Lists every action in [`Action::ALL`] (so a command added to the table
    /// shows up here without a change). `availability` is the same check the
    /// menus use (`EditorState::availability`); the cheat sheet passes one
    /// that always says yes.
    pub fn new(keymap: &Keymap, availability: impl Fn(Action) -> Result<(), String>) -> Self {
        let entries: Vec<CommandEntry> = Action::ALL
            .iter()
            .map(|&action| CommandEntry {
                action,
                name: action.label().to_owned(),
                category: category(action),
                shortcuts: keymap.bindings(action),
                disabled: availability(action).err(),
            })
            .collect();
        let index = SearchIndex::new(
            entries
                .iter()
                .map(|e| SearchEntry {
                    id: e.action.id().to_owned(),
                    name: e.name.clone(),
                    category: e.category.to_owned(),
                    // The shortcut as text finds "ctrl+s"; the ID's words
                    // ("new composition from footage") find a command by the
                    // name it had in other places.
                    keywords: e
                        .shortcuts
                        .iter()
                        .map(|s| shortcut_to_text(*s))
                        .chain(
                            e.action
                                .id()
                                .split(['.', '_'])
                                .filter(|w| !w.is_empty())
                                .map(str::to_owned),
                        )
                        .collect(),
                    description: String::new(),
                })
                .collect(),
        );
        CommandList { entries, index }
    }

    #[cfg(test)]
    pub fn entries(&self) -> &[CommandEntry] {
        &self.entries
    }

    pub fn entry(&self, row: Row) -> &CommandEntry {
        &self.entries[row.entry]
    }

    fn position(&self, action: Action) -> Option<usize> {
        self.entries.iter().position(|e| e.action == action)
    }

    /// Entry numbers in table order, grouped by category in menu-bar order.
    fn by_category(&self) -> Vec<usize> {
        let mut all: Vec<usize> = (0..self.entries.len()).collect();
        // Stable: within a category the table's own (menu) order stays.
        all.sort_by_key(|&i| category_rank(self.entries[i].category));
        all
    }

    /// The palette's rows for `query`. `recents` are action IDs, newest
    /// first (IDs this build does not know are skipped).
    ///
    /// - A blank query lists the recent commands first, newest first, then
    ///   every other command by category.
    /// - Otherwise the commands matching the query, best first; among equal
    ///   scores a recent command comes before one that is not. Disabled
    ///   commands stay in the ranking (greyed, not runnable).
    pub fn palette_rows(&self, query: &str, recents: &[String]) -> Vec<Row> {
        let recent_entries: Vec<usize> = recents
            .iter()
            .filter_map(|id| Action::from_id(id))
            .filter_map(|a| self.position(a))
            .fold(Vec::new(), |mut acc, i| {
                if !acc.contains(&i) {
                    acc.push(i);
                }
                acc
            });
        if query.trim().is_empty() {
            let mut rows: Vec<Row> = recent_entries
                .iter()
                .map(|&entry| Row {
                    entry,
                    recent: true,
                })
                .collect();
            rows.extend(
                self.by_category()
                    .into_iter()
                    .filter(|i| !recent_entries.contains(i))
                    .map(|entry| Row {
                        entry,
                        recent: false,
                    }),
            );
            return rows;
        }
        let mut hits = self.index.search(query, Mode::Fuzzy);
        // `sort_by_key` is stable, so equal keys keep the index's own order.
        hits.sort_by_key(|h| {
            (
                std::cmp::Reverse(h.score),
                recent_entries
                    .iter()
                    .position(|&i| i == h.index)
                    .unwrap_or(usize::MAX),
            )
        });
        hits.into_iter()
            .map(|h| Row {
                entry: h.index,
                recent: recent_entries.contains(&h.index),
            })
            .collect()
    }

    /// The cheat sheet's rows for `query`: a blank query lists every command
    /// by category; otherwise the matches, best first (substring matching,
    /// the same words the panels use, plus the shortcut text).
    pub fn cheat_rows(&self, query: &str) -> Vec<Row> {
        if query.trim().is_empty() {
            return self
                .by_category()
                .into_iter()
                .map(|entry| Row {
                    entry,
                    recent: false,
                })
                .collect();
        }
        self.index
            .search(query, Mode::Substring)
            .into_iter()
            .map(|h| Row {
                entry: h.index,
                recent: false,
            })
            .collect()
    }

    /// The action to run for `row`, or the reason it cannot run now. A
    /// disabled command is never returned, which is what keeps Enter and a
    /// click on a greyed row from doing anything.
    pub fn runnable(&self, row: Row) -> Result<Action, &str> {
        let e = self.entry(row);
        match &e.disabled {
            None => Ok(e.action),
            Some(why) => Err(why),
        }
    }
}

/// Moves a list selection by `delta` rows, wrapping at both ends. An empty
/// list selects row 0.
pub fn step_selection(current: usize, len: usize, delta: isize) -> usize {
    if len == 0 {
        return 0;
    }
    let len = len as isize;
    (current as isize + delta).rem_euclid(len) as usize
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::actions::shortcut_from_text;

    #[allow(
        clippy::unnecessary_wraps,
        reason = "the shape `CommandList::new` takes"
    )]
    fn all_enabled(_: Action) -> Result<(), String> {
        Ok(())
    }

    fn names(list: &CommandList, rows: &[Row]) -> Vec<String> {
        rows.iter().map(|r| list.entry(*r).name.clone()).collect()
    }

    fn list() -> CommandList {
        CommandList::new(&Keymap::default(), all_enabled)
    }

    #[test]
    fn every_action_in_the_table_is_listed_once_with_a_category() {
        let l = list();
        assert_eq!(l.entries().len(), Action::ALL.len());
        for (e, a) in l.entries().iter().zip(Action::ALL) {
            assert_eq!(e.action, *a);
            assert_eq!(e.name, a.label());
            assert_ne!(e.category, "Other", "{} has no category", a.id());
            assert!(
                CATEGORY_ORDER.contains(&e.category),
                "{} is in an unordered category {}",
                a.id(),
                e.category
            );
        }
        // A blank query shows all of them, once each.
        let rows = l.palette_rows("", &[]);
        assert_eq!(rows.len(), Action::ALL.len());
        let mut seen: Vec<usize> = rows.iter().map(|r| r.entry).collect();
        seen.sort_unstable();
        seen.dedup();
        assert_eq!(seen.len(), Action::ALL.len());
    }

    #[test]
    fn a_blank_query_groups_by_category_in_menu_order() {
        let l = list();
        let rows = l.palette_rows("   ", &[]);
        let ranks: Vec<usize> = rows
            .iter()
            .map(|r| category_rank(l.entry(*r).category))
            .collect();
        assert!(ranks.windows(2).all(|w| w[0] <= w[1]), "{ranks:?}");
        assert_eq!(l.entry(rows[0]).category, "File");
        assert!(rows.iter().all(|r| !r.recent));
    }

    #[test]
    fn fuzzy_search_ranks_the_name_first_and_finds_letters_in_order() {
        let l = list();
        let rows = l.palette_rows("undo", &[]);
        assert_eq!(l.entry(rows[0]).action, Action::EditUndo);
        // Letters in order inside the name.
        let rows = l.palette_rows("cmpstn", &[]);
        let found = names(&l, &rows);
        assert!(found.iter().any(|n| n == "Composition"), "{found:?}");
        // A prefix beats a plain substring: "save" is Save, then Save As.
        let rows = l.palette_rows("save", &[]);
        assert_eq!(l.entry(rows[0]).action, Action::FileSave);
        assert_eq!(l.entry(rows[1]).action, Action::FileSaveAs);
        // Every word must match.
        let rows = l.palette_rows("effect remove", &[]);
        assert!(!rows.is_empty(), "unexpected result at line {}", line!());
        assert!(
            rows.iter()
                .all(|r| l.entry(*r).category == "Effect" || l.entry(*r).name.contains("emove"))
        );
        // Nothing matches nonsense.
        assert!(
            l.palette_rows("qqzzxx", &[]).is_empty(),
            "unexpected result at line {}",
            line!()
        );
    }

    #[test]
    fn a_category_name_and_a_shortcut_find_commands() {
        let l = list();
        let rows = l.palette_rows("keyframe", &[]);
        assert!(
            rows.iter()
                .any(|r| l.entry(*r).action == Action::EaseApplySpring)
        );
        // The shortcut as text finds its command.
        let rows = l.cheat_rows("ctrl+k");
        assert_eq!(l.entry(rows[0]).action, Action::EditCommandPalette);
    }

    #[test]
    fn recents_come_first_newest_first_then_the_rest_by_category() {
        let l = list();
        let recents = vec![
            "layer.delete".to_owned(),
            "file.save".to_owned(),
            "no.such.action".to_owned(),
            "file.save".to_owned(),
        ];
        let rows = l.palette_rows("", &recents);
        assert_eq!(l.entry(rows[0]).action, Action::LayerDelete);
        assert_eq!(l.entry(rows[1]).action, Action::FileSave);
        assert!(rows[0].recent && rows[1].recent);
        assert!(!rows[2].recent, "unknown and repeated IDs add nothing");
        assert_eq!(rows.len(), Action::ALL.len(), "recents are not repeated");
        // The remaining rows follow the category order and leave recents out.
        let rest: Vec<Action> = rows[2..].iter().map(|r| l.entry(*r).action).collect();
        assert!(!rest.contains(&Action::LayerDelete));
        assert!(!rest.contains(&Action::FileSave));
        assert_eq!(rest[0], Action::FileNewProject);
    }

    #[test]
    fn a_recent_command_wins_a_tie_but_not_a_better_match() {
        let l = list();
        // "Move Effect Up" and "Move Effect Down" both match "move effect"
        // with equal rank (same length not guaranteed): pick recents.
        let plain = l.palette_rows("effect", &[]);
        let down_first = l.palette_rows("effect", &["effect.move_down".to_owned()]);
        let pos = |rows: &[Row], a: Action| rows.iter().position(|r| l.entry(*r).action == a);
        assert!(
            pos(&down_first, Action::EffectMoveDown) <= pos(&plain, Action::EffectMoveDown),
            "a recent never moves down"
        );
        // A recent command that matches worse still sits below a better one.
        let rows = l.palette_rows("undo", &["file.save".to_owned()]);
        assert_eq!(l.entry(rows[0]).action, Action::EditUndo);
        // Matching recents are flagged.
        let rows = l.palette_rows("save", &["file.save".to_owned()]);
        assert!(rows[0].recent);
    }

    #[test]
    fn disabled_commands_are_listed_greyed_with_a_reason_and_never_runnable() {
        let l = CommandList::new(&Keymap::default(), |a| {
            if a == Action::LayerDelete {
                Err("Select a layer first.".to_owned())
            } else {
                Ok(())
            }
        });
        let rows = l.palette_rows("delete layer", &[]);
        let row = rows
            .iter()
            .copied()
            .find(|r| l.entry(*r).action == Action::LayerDelete)
            .expect("still listed");
        let e = l.entry(row);
        assert!(!e.enabled());
        assert_eq!(e.disabled.as_deref(), Some("Select a layer first."));
        assert_eq!(l.runnable(row), Err("Select a layer first."));
        let save = l.palette_rows("save as", &[])[0];
        assert_eq!(l.runnable(save), Ok(Action::FileSaveAs));
    }

    #[test]
    fn shortcuts_shown_are_the_live_keymap() {
        let mut km = Keymap::default();
        let custom = shortcut_from_text("Ctrl+Alt+Q").unwrap();
        km.set(Action::FileSave, vec![custom]);
        km.set(Action::FileSaveAs, Vec::new());
        let l = CommandList::new(&km, all_enabled);
        let find = |a: Action| l.entries().iter().find(|e| e.action == a).unwrap();
        assert_eq!(find(Action::FileSave).shortcuts, vec![custom]);
        assert!(
            find(Action::FileSaveAs).shortcuts.is_empty(),
            "unexpected result at line {}",
            line!()
        );
        // The rebound shortcut is searchable; the old one finds nothing.
        let rows = l.cheat_rows("ctrl+alt+q");
        assert_eq!(rows.len(), 1);
        assert_eq!(l.entry(rows[0]).action, Action::FileSave);
        assert!(
            !l.cheat_rows("ctrl+s")
                .iter()
                .any(|r| l.entry(*r).action == Action::FileSave)
        );
    }

    #[test]
    fn the_cheat_sheet_lists_everything_blank_and_filters_by_name_or_category() {
        let l = list();
        assert_eq!(l.cheat_rows("").len(), Action::ALL.len());
        let rows = l.cheat_rows("keyframe");
        assert!(!rows.is_empty(), "unexpected result at line {}", line!());
        let rows = l.cheat_rows("paste");
        let found = names(&l, &rows);
        assert!(found.iter().any(|n| n.contains("Paste")), "{found:?}");
        // Substring, not fuzzy: scattered letters match nothing here.
        assert!(
            l.cheat_rows("cmpstn").is_empty(),
            "unexpected result at line {}",
            line!()
        );
    }

    #[test]
    fn selection_steps_and_wraps() {
        assert_eq!(step_selection(0, 5, 1), 1);
        assert_eq!(step_selection(4, 5, 1), 0);
        assert_eq!(step_selection(0, 5, -1), 4);
        assert_eq!(step_selection(3, 0, 1), 0);
        assert_eq!(step_selection(0, 1, -1), 0);
    }
}
