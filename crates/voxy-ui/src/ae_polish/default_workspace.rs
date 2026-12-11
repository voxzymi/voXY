//! Checks for design §8.1: the default ("Edit") workspace has the familiar
//! After-Effects arrangement, and Reset Layout restores it.
//!
//! The arrangement itself lives in [`crate::panels::default_layout`] (it
//! already matched the proposal when §8 was written); these tests pin it so a
//! later change cannot quietly lose a panel or the reset.

#[cfg(test)]
mod tests {
    use crate::layout;
    use crate::panels::{Tab, builtin_workspaces, default_layout, reset_layout_for};

    fn leaf_of(dock: &egui_dock::DockState<Tab>, tab: Tab) -> egui_dock::NodeIndex {
        dock.find_tab(&tab)
            .expect("the panel is in the layout")
            .node
    }

    #[test]
    fn edit_is_the_first_workspace_and_the_default_layout() {
        let all = builtin_workspaces();
        assert_eq!(all[0].0, "Edit");
        assert_eq!(
            layout::to_text(&all[0].1),
            layout::to_text(&default_layout()),
            "Edit is the default layout"
        );
        let prefs = crate::prefs::Preferences::default();
        assert_eq!(prefs.workspaces.active, "Edit", "new users start in Edit");
    }

    #[test]
    fn the_default_layout_has_every_panel_once_in_the_familiar_groups() {
        let dock = default_layout();
        // Project, viewport, timeline, properties (effect controls) and
        // Effects & Presets, plus the graph editor: all six, none doubled.
        let tabs: Vec<Tab> = dock.iter_all_tabs().map(|(_, t)| *t).collect();
        assert_eq!(tabs.len(), Tab::ALL.len());
        for tab in Tab::ALL {
            assert_eq!(tabs.iter().filter(|t| **t == tab).count(), 1, "{tab:?}");
        }
        // Project and Effects & Presets share a panel group; so do Timeline
        // and the Graph Editor; the Viewport and Properties stand alone.
        assert_eq!(leaf_of(&dock, Tab::Project), leaf_of(&dock, Tab::Effects));
        assert_eq!(leaf_of(&dock, Tab::Timeline), leaf_of(&dock, Tab::Graph));
        let groups = [
            leaf_of(&dock, Tab::Viewport),
            leaf_of(&dock, Tab::Properties),
            leaf_of(&dock, Tab::Project),
            leaf_of(&dock, Tab::Timeline),
        ];
        for (i, a) in groups.iter().enumerate() {
            for b in &groups[i + 1..] {
                assert_ne!(a, b, "four separate panel groups");
            }
        }
        assert!(layout::sound(&dock));
    }

    #[test]
    fn reset_layout_restores_the_active_workspace_even_after_rearranging() {
        for (name, built_in) in builtin_workspaces() {
            let mut dock = reset_layout_for(name);
            assert_eq!(layout::to_text(&dock), layout::to_text(&built_in), "{name}");
            // Rearrange: close a panel and move another.
            if let Some(path) = dock.find_tab(&Tab::Effects) {
                dock.remove_tab(path);
            }
            dock.push_to_first_leaf(Tab::Graph);
            assert_ne!(layout::to_text(&dock), layout::to_text(&built_in), "{name}");
            dock = reset_layout_for(name);
            assert_eq!(layout::to_text(&dock), layout::to_text(&built_in), "{name}");
        }
    }

    #[test]
    fn a_workspace_of_the_users_own_resets_to_the_edit_arrangement() {
        assert_eq!(
            layout::to_text(&reset_layout_for("My own")),
            layout::to_text(&default_layout())
        );
    }
}
