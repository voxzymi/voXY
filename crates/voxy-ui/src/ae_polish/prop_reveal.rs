//! Which property rows the timeline shows for a layer after a reveal key.
//!
//! `P` Position, `S` Scale, `R` Rotation, `T` Opacity (transparency), `A`
//! Anchor point and `U` "animated" each show only those rows of the selected
//! layer. The same key again hides them (collapsing the layer); with Shift the
//! key adds to, or removes from, what is already shown. The arrow in the layer
//! header still shows every row.
//!
//! This is view state only: it is never saved and never part of the document,
//! so it needs no command and no project-format change. The logic here is
//! plain data (no drawing) so it is unit tested without a window.

use std::collections::BTreeSet;

use voxy_core::{Layer, Property};

use crate::actions::Action;
use crate::state::EditorState;

/// One reveal key.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum RevealKey {
    Position,
    Scale,
    Rotation,
    Opacity,
    Anchor,
    /// Every property that has keyframes, including effect parameters.
    Animated,
}

impl RevealKey {
    pub const ALL: [RevealKey; 6] = [
        RevealKey::Position,
        RevealKey::Scale,
        RevealKey::Rotation,
        RevealKey::Opacity,
        RevealKey::Anchor,
        RevealKey::Animated,
    ];

    /// What the key shows, for status text and tooltips.
    pub fn label(self) -> &'static str {
        match self {
            RevealKey::Position => "Position",
            RevealKey::Scale => "Scale",
            RevealKey::Rotation => "Rotation",
            RevealKey::Opacity => "Opacity",
            RevealKey::Anchor => "Anchor Point",
            RevealKey::Animated => "Animated Properties",
        }
    }

    /// Whether `prop` of `layer` is the row this key stands for. `Animated`
    /// matches by whether the property has keyframes.
    fn matches(self, layer: &Layer, prop: &Property) -> bool {
        let t = &layer.transform;
        match self {
            RevealKey::Position => prop.id == t.position.id,
            RevealKey::Scale => prop.id == t.scale.id,
            RevealKey::Rotation => prop.id == t.rotation.id,
            RevealKey::Opacity => prop.id == t.opacity.id,
            RevealKey::Anchor => prop.id == t.anchor.id,
            RevealKey::Animated => prop.is_animated(),
        }
    }
}

/// The keys currently narrowing a layer's rows. Never empty: an empty
/// filter is `None` ("show nothing", the layer collapsed).
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct PropFilter {
    keys: BTreeSet<RevealKey>,
}

impl PropFilter {
    pub fn keys(&self) -> impl Iterator<Item = RevealKey> + '_ {
        self.keys.iter().copied()
    }

    /// Whether the row is shown by any key in the filter.
    pub fn shows(&self, layer: &Layer, prop: &Property) -> bool {
        self.keys.iter().any(|k| k.matches(layer, prop))
    }

    /// What a press of `key` leaves. `current` is the layer's filter before
    /// the press (`None` when the layer has none). `None` back means no rows:
    /// the layer collapses.
    ///
    /// - Plain press: shows only that key; pressing it again when it is
    ///   already the only one hides it.
    /// - Shift press (`additive`): adds the key, or removes it when it is
    ///   already shown.
    pub fn after_press(
        current: Option<&PropFilter>,
        key: RevealKey,
        additive: bool,
    ) -> Option<PropFilter> {
        let mut keys = current.map(|f| f.keys.clone()).unwrap_or_default();
        if additive {
            if !keys.remove(&key) {
                keys.insert(key);
            }
        } else if keys.len() == 1 && keys.contains(&key) {
            keys.clear();
        } else {
            keys = BTreeSet::from([key]);
        }
        (!keys.is_empty()).then_some(PropFilter { keys })
    }
}

/// The rows to draw for `layer`: all of them without a filter, otherwise the
/// ones the filter shows, in the layer's own order.
pub fn visible_properties<'a>(layer: &'a Layer, filter: Option<&PropFilter>) -> Vec<&'a Property> {
    let all = layer.properties();
    match filter {
        None => all,
        Some(f) => all.into_iter().filter(|p| f.shows(layer, p)).collect(),
    }
}

/// The reveal key an action stands for, and whether it is the additive
/// (Shift) form. `None` for every other action.
pub fn reveal_of(action: Action) -> Option<(RevealKey, bool)> {
    Some(match action {
        Action::TimelineRevealPosition => (RevealKey::Position, false),
        Action::TimelineRevealScale => (RevealKey::Scale, false),
        Action::TimelineRevealRotation => (RevealKey::Rotation, false),
        Action::TimelineRevealOpacity => (RevealKey::Opacity, false),
        Action::TimelineRevealAnchor => (RevealKey::Anchor, false),
        Action::TimelineRevealAnimated => (RevealKey::Animated, false),
        Action::TimelineAddPosition => (RevealKey::Position, true),
        Action::TimelineAddScale => (RevealKey::Scale, true),
        Action::TimelineAddRotation => (RevealKey::Rotation, true),
        Action::TimelineAddOpacity => (RevealKey::Opacity, true),
        Action::TimelineAddAnchor => (RevealKey::Anchor, true),
        Action::TimelineAddAnimated => (RevealKey::Animated, true),
        _ => return None,
    })
}

impl EditorState {
    /// Runs a reveal key on the selected layer: updates its row filter and
    /// expands (or, when nothing is left to show, collapses) the layer in the
    /// timeline. View state only; nothing is added to the history.
    pub fn press_reveal_key(&mut self, key: RevealKey, additive: bool) {
        let Some(layer) = self.selection else {
            return;
        };
        let current = self.timeline.prop_filter.get(&layer);
        match PropFilter::after_press(current, key, additive) {
            Some(filter) => {
                self.timeline.prop_filter.insert(layer, filter);
                self.timeline.expanded.insert(layer);
            }
            None => {
                self.timeline.prop_filter.remove(&layer);
                self.timeline.expanded.remove(&layer);
            }
        }
    }

    /// The timeline arrow: expands to every row (dropping any reveal filter)
    /// or collapses.
    pub fn toggle_layer_expanded(&mut self, layer: voxy_core::LayerId) {
        self.timeline.prop_filter.remove(&layer);
        if !self.timeline.expanded.remove(&layer) {
            self.timeline.expanded.insert(layer);
        }
    }
}

#[cfg(test)]
mod tests {
    use voxy_core::command::{AddKeyframe, AddSolidLayer};
    use voxy_core::{LinearRgba, Time};

    use super::*;
    use crate::state::EditorState;

    /// A solid with its opacity animated and nothing else.
    fn layer_with_animated_opacity() -> Layer {
        let mut s = EditorState::new(EditorState::untitled());
        let doc = s.history.current().clone();
        let mut settings = doc.meta.settings.new_comp.clone();
        settings.name = "Main".into();
        s.create_composition(settings, None).expect("a comp");
        let comp = s.comp_id().unwrap();
        s.execute(AddSolidLayer {
            comp,
            name: None,
            color: LinearRgba::WHITE,
            index: 0,
        });
        let layer = s.history.current().comp(comp).unwrap().layers[0].clone();
        s.execute(AddKeyframe {
            prop: layer.transform.opacity.id,
            time: Time::ZERO,
        });
        s.history.current().comp(comp).unwrap().layers[0].clone()
    }

    fn only(f: &PropFilter) -> Vec<RevealKey> {
        f.keys().collect()
    }

    #[test]
    fn a_plain_press_shows_only_that_row_and_again_hides_it() {
        let a = PropFilter::after_press(None, RevealKey::Position, false).unwrap();
        assert_eq!(only(&a), [RevealKey::Position]);
        // A different key replaces it.
        let b = PropFilter::after_press(Some(&a), RevealKey::Scale, false).unwrap();
        assert_eq!(only(&b), [RevealKey::Scale]);
        // The same key again hides everything.
        assert_eq!(
            PropFilter::after_press(Some(&b), RevealKey::Scale, false),
            None
        );
    }

    #[test]
    fn shift_adds_and_removes_one_key_at_a_time() {
        let a = PropFilter::after_press(None, RevealKey::Position, true).unwrap();
        let b = PropFilter::after_press(Some(&a), RevealKey::Opacity, true).unwrap();
        assert_eq!(only(&b), [RevealKey::Position, RevealKey::Opacity]);
        let c = PropFilter::after_press(Some(&b), RevealKey::Position, true).unwrap();
        assert_eq!(only(&c), [RevealKey::Opacity]);
        assert_eq!(
            PropFilter::after_press(Some(&c), RevealKey::Opacity, true),
            None,
            "removing the last key hides the layer's rows"
        );
        // A plain press after a Shift build-up replaces the whole set.
        let d = PropFilter::after_press(Some(&b), RevealKey::Rotation, false).unwrap();
        assert_eq!(only(&d), [RevealKey::Rotation]);
        // Plain press on one member of a larger set narrows to it.
        let e = PropFilter::after_press(Some(&b), RevealKey::Position, false).unwrap();
        assert_eq!(only(&e), [RevealKey::Position]);
    }

    #[test]
    fn each_transform_key_picks_its_own_row() {
        let layer = layer_with_animated_opacity();
        let t = &layer.transform;
        let want = [
            (RevealKey::Position, t.position.id),
            (RevealKey::Scale, t.scale.id),
            (RevealKey::Rotation, t.rotation.id),
            (RevealKey::Opacity, t.opacity.id),
            (RevealKey::Anchor, t.anchor.id),
        ];
        for (key, id) in want {
            let f = PropFilter::after_press(None, key, false);
            let rows = visible_properties(&layer, f.as_ref());
            assert_eq!(rows.len(), 1, "{key:?}");
            assert_eq!(rows[0].id, id, "{key:?}");
        }
    }

    #[test]
    fn animated_shows_only_rows_with_keyframes() {
        let layer = layer_with_animated_opacity();
        let f = PropFilter::after_press(None, RevealKey::Animated, false);
        let rows = visible_properties(&layer, f.as_ref());
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].id, layer.transform.opacity.id);
        // Combined with a transform key, both show, in the layer's order.
        let both = PropFilter::after_press(f.as_ref(), RevealKey::Position, true);
        let rows = visible_properties(&layer, both.as_ref());
        let ids: Vec<_> = rows.iter().map(|p| p.id).collect();
        assert_eq!(
            ids,
            [layer.transform.position.id, layer.transform.opacity.id]
        );
    }

    #[test]
    fn animated_on_a_layer_without_keyframes_shows_nothing() {
        let mut layer = layer_with_animated_opacity();
        // Same layer, but nothing keyed.
        layer.transform.opacity = voxy_core::Property::builtin(
            layer.transform.opacity.id,
            voxy_core::keys::OPACITY,
            voxy_core::Value::Scalar(1.0),
        );
        let f = PropFilter::after_press(None, RevealKey::Animated, false);
        assert!(visible_properties(&layer, f.as_ref()).is_empty());
    }

    #[test]
    fn no_filter_shows_every_row() {
        let layer = layer_with_animated_opacity();
        assert_eq!(
            visible_properties(&layer, None).len(),
            layer.properties().len()
        );
    }

    #[test]
    fn the_keys_drive_the_timeline_view_and_leave_the_document_alone() {
        let mut s = EditorState::new(EditorState::untitled());
        let doc = s.history.current().clone();
        let mut settings = doc.meta.settings.new_comp.clone();
        settings.name = "Main".into();
        s.create_composition(settings, None).expect("a comp");
        let comp = s.comp_id().unwrap();
        s.execute(AddSolidLayer {
            comp,
            name: None,
            color: LinearRgba::WHITE,
            index: 0,
        });
        let id = s.history.current().comp(comp).unwrap().layers[0].id;
        s.selection = Some(id);
        let before = s.history.current().clone();
        let can_undo = s.history.can_undo();

        // Through the action table, as a key press would.
        s.perform(Action::TimelineRevealRotation);
        assert!(s.timeline.expanded.contains(&id));
        let f = s.timeline.prop_filter.get(&id).expect("filtered");
        assert_eq!(only(f), [RevealKey::Rotation]);
        s.perform(Action::TimelineAddOpacity);
        assert_eq!(only(&s.timeline.prop_filter[&id]).len(), 2);
        // Pressing the same key on a lone key collapses the layer.
        s.perform(Action::TimelineAddOpacity);
        s.perform(Action::TimelineRevealRotation);
        assert!(!s.timeline.expanded.contains(&id));
        assert!(!s.timeline.prop_filter.contains_key(&id));

        // The arrow shows every row.
        s.perform(Action::TimelineRevealScale);
        s.toggle_layer_expanded(id);
        assert!(
            !s.timeline.expanded.contains(&id),
            "was expanded: collapses"
        );
        s.toggle_layer_expanded(id);
        assert!(s.timeline.expanded.contains(&id));
        assert!(!s.timeline.prop_filter.contains_key(&id), "no filter");

        assert_eq!(
            s.history.current(),
            &before,
            "revealing never edits the document"
        );
        assert_eq!(s.history.can_undo(), can_undo, "and adds no undo step");
    }

    #[test]
    fn the_keys_need_a_selected_layer_and_say_so() {
        let mut s = EditorState::new(EditorState::untitled());
        let none = s.availability(Action::TimelineRevealPosition);
        assert!(none.is_err(), "no composition");
        s.perform(Action::TimelineRevealPosition);
        assert!(s.timeline.prop_filter.is_empty());
    }

    #[test]
    fn every_reveal_action_has_a_unique_default_key_with_no_conflicts() {
        let km = crate::actions::Keymap::default();
        assert!(km.conflicts().is_empty(), "{:?}", km.conflicts());
        let mut seen = Vec::new();
        for &a in Action::ALL {
            let Some((key, additive)) = reveal_of(a) else {
                continue;
            };
            let b = km.bindings(a);
            assert_eq!(b.len(), 1, "{a:?}");
            assert_eq!(b[0].modifiers.shift, additive, "{a:?}");
            assert!(!seen.contains(&b[0]), "{a:?} shares a key");
            seen.push(b[0]);
            let _ = key;
        }
        assert_eq!(seen.len(), 12);
        // Every key has both forms.
        for k in RevealKey::ALL {
            assert_eq!(
                Action::ALL
                    .iter()
                    .filter(|a| reveal_of(**a).is_some_and(|(x, _)| x == k))
                    .count(),
                2,
                "{k:?}"
            );
        }
    }

    #[test]
    fn shift_and_plain_letters_dispatch_to_the_right_action() {
        let km = crate::actions::Keymap::default();
        let press = |mods: egui::Modifiers, key: egui::Key, typing: bool| {
            let mut input = egui::InputState::default();
            input.events.push(egui::Event::Key {
                key,
                physical_key: None,
                pressed: true,
                repeat: false,
                modifiers: mods,
            });
            input.modifiers = mods;
            km.dispatch(&mut input, false, typing)
        };
        assert_eq!(
            press(egui::Modifiers::NONE, egui::Key::P, false),
            [Action::TimelineRevealPosition]
        );
        assert_eq!(
            press(egui::Modifiers::SHIFT, egui::Key::P, false),
            [Action::TimelineAddPosition],
            "Shift+P adds; it does not also fire P"
        );
        assert_eq!(
            press(egui::Modifiers::NONE, egui::Key::U, false),
            [Action::TimelineRevealAnimated]
        );
        assert!(
            press(egui::Modifiers::NONE, egui::Key::T, true).is_empty(),
            "typing a letter in a text field is not a shortcut"
        );
        // The Project panel keeps its own keys.
        let mut input = egui::InputState::default();
        input.events.push(egui::Event::Key {
            key: egui::Key::P,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: egui::Modifiers::NONE,
        });
        assert!(km.dispatch(&mut input, true, false).is_empty());
    }
}
