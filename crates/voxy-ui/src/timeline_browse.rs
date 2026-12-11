//! Timeline browsing edits that are not drawing: label colors, row height,
//! collapse and expand all. The filter and the quick switcher live in
//! `timeline.rs` and `quick_switch.rs`.

use voxy_core::LabelColor;
use voxy_core::command::SetLayerLabel;

use crate::prefs::TimelineDensity;
use crate::state::EditorState;

impl EditorState {
    /// Sets (or with `None` clears) the label color of the selected layers.
    /// One undo step, however many layers are selected.
    pub fn set_layer_label(&mut self, label: Option<LabelColor>) {
        let layers = self.selected_layer_ids();
        if layers.is_empty() {
            return;
        }
        self.execute(SetLayerLabel { layers, label });
    }

    /// Changes the row height and saves it with the preferences. Applies
    /// live on the next frame; nothing in the project changes.
    pub fn set_timeline_density(&mut self, density: TimelineDensity) {
        if self.prefs.appearance.timeline_density != density {
            self.prefs.appearance.timeline_density = density;
            self.save_prefs();
        }
    }

    /// Closes every layer's property rows in the open composition.
    pub fn collapse_all_layers(&mut self) {
        self.timeline.collapse_all();
    }

    /// Opens every layer's property rows in the open composition.
    pub fn expand_all_layers(&mut self) {
        if let Some(comp) = self.comp() {
            self.timeline.expand_all(&comp);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use voxy_core::command::AddSolidLayer;
    use voxy_core::{CompSettings, Document, LinearRgba};

    fn state(n: usize) -> EditorState {
        let mut s = EditorState::new(Document::with_comp("Browse", CompSettings::default()));
        let comp = s.comp_id().expect("comp");
        for _ in 0..n {
            s.execute(AddSolidLayer {
                comp,
                name: None,
                color: LinearRgba::new(0.5, 0.5, 0.5, 1.0),
                index: 0,
            });
        }
        s
    }

    #[test]
    fn collapse_and_expand_all_are_view_state_only() {
        let mut s = state(3);
        let rev = s.history.revision();
        s.expand_all_layers();
        assert_eq!(s.timeline.expanded.len(), 3);
        s.collapse_all_layers();
        assert!(s.timeline.expanded.is_empty());
        s.expand_all_layers();
        assert_eq!(s.timeline.expanded.len(), 3);
        assert_eq!(s.history.revision(), rev, "no document change");
    }

    #[test]
    fn collapse_and_expand_run_from_the_action_table() {
        use crate::actions::Action;
        let mut s = state(2);
        s.perform(Action::TimelineExpandAll);
        assert_eq!(s.timeline.expanded.len(), 2);
        s.perform(Action::TimelineCollapseAll);
        assert!(s.timeline.expanded.is_empty());
        // Without a composition they are disabled.
        let none = EditorState::new(Document::empty("Empty"));
        assert!(none.availability(Action::TimelineExpandAll).is_err());
        assert!(none.availability(Action::TimelineCollapseAll).is_err());
    }

    #[test]
    fn setting_a_label_is_one_undoable_step_on_the_selection() {
        let mut s = state(2);
        let id = s.comp().expect("comp").layers[0].id;
        s.set_layer_label(Some(LabelColor::Green)); // nothing selected: nothing happens
        assert!(
            s.history
                .current()
                .find_layer(id)
                .expect("layer")
                .1
                .label
                .is_none()
        );
        s.selection = Some(id);
        s.set_layer_label(Some(LabelColor::Green));
        let label = |s: &EditorState| s.history.current().find_layer(id).expect("layer").1.label;
        assert_eq!(label(&s), Some(LabelColor::Green));
        assert!(s.undo());
        assert_eq!(label(&s), None);
        assert!(s.redo());
        assert_eq!(label(&s), Some(LabelColor::Green));
    }

    #[test]
    fn row_height_is_a_saved_preference_not_a_document_change() {
        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().join("preferences.toml");
        let mut s = state(1);
        s.prefs_path = Some(path.clone());
        let rev = s.history.revision();
        s.set_timeline_density(TimelineDensity::Large);
        assert_eq!(s.history.revision(), rev);
        let saved = crate::prefs::Preferences::load_from(&path);
        assert_eq!(saved.appearance.timeline_density, TimelineDensity::Large);
        assert!(TimelineDensity::Large.row_height() > TimelineDensity::Normal.row_height());
    }
}
