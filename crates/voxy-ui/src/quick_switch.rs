//! The jump-to-layer quick switcher (Layer > Jump to Layer…).
//!
//! A small popup over the editor: type part of a layer's name, move with the
//! arrow keys, press Enter to select the layer and scroll it into view in the
//! timeline. Ranking is [`voxy_core::browse::rank_layers`]; this file holds
//! the popup's own state (UI-free and tested) and its drawing.

use egui::{Align2, Context, Id, Key, Modal, RichText, Sense, TextEdit};
use voxy_core::browse::rank_layers;
use voxy_core::{Composition, LayerId};

use crate::state::EditorState;

/// How many matches the popup lists.
const MAX_SHOWN: usize = 12;

/// What the popup remembers while it is open.
#[derive(Debug, Default)]
pub struct QuickSwitch {
    pub query: String,
    /// Index of the highlighted match.
    pub cursor: usize,
}

impl QuickSwitch {
    /// The layers to list for the current query, best first.
    pub fn matches(&self, comp: &Composition) -> Vec<LayerId> {
        let mut ids = rank_layers(comp, &self.query);
        ids.truncate(MAX_SHOWN);
        ids
    }

    /// Moves the highlight by `delta`, wrapping at both ends. `len` is the
    /// number of matches.
    pub fn step(&mut self, delta: i32, len: usize) {
        if len == 0 {
            self.cursor = 0;
            return;
        }
        let len = len as i64;
        self.cursor = (self.cursor as i64 + i64::from(delta)).rem_euclid(len) as usize;
    }

    /// Keeps the highlight inside the list after the query changed.
    pub fn clamp(&mut self, len: usize) {
        self.cursor = self.cursor.min(len.saturating_sub(1));
    }

    /// The layer Enter would jump to.
    pub fn chosen(&self, comp: &Composition) -> Option<LayerId> {
        self.matches(comp).get(self.cursor).copied()
    }
}

impl EditorState {
    /// Opens the popup (or closes it if it is already open).
    pub fn toggle_quick_switch(&mut self) {
        self.quick_switch = if self.quick_switch.is_some() {
            None
        } else {
            Some(QuickSwitch::default())
        };
    }

    /// Selects `layer` and scrolls it into view. If the timeline filter is
    /// hiding it, the filter is cleared so the layer can be shown.
    pub fn jump_to_layer(&mut self, layer: LayerId) {
        let Some(comp) = self.comp() else { return };
        let Some(target) = comp.layer(layer) else {
            return;
        };
        if !self.timeline.layer_filter().matches(target) {
            self.timeline.clear_filter();
            self.info("Cleared the layer filter to show that layer.");
        }
        self.selection = Some(layer);
        self.timeline.reveal = Some(layer);
    }
}

pub fn show(ctx: &Context, state: &mut EditorState) {
    let Some(mut sw) = state.quick_switch.take() else {
        return;
    };
    let Some(comp) = state.comp() else {
        return;
    };
    let mut jump = None;
    let mut close = false;
    let before = sw.query.clone();

    // Arrow keys are read before the text field sees them.
    let (down, up, enter) = ctx.input_mut(|i| {
        (
            i.consume_key(egui::Modifiers::NONE, Key::ArrowDown),
            i.consume_key(egui::Modifiers::NONE, Key::ArrowUp),
            i.consume_key(egui::Modifiers::NONE, Key::Enter),
        )
    });
    let found = sw.matches(&comp);
    if down {
        sw.step(1, found.len());
    }
    if up {
        sw.step(-1, found.len());
    }
    if enter {
        jump = sw.chosen(&comp);
        close = true;
    }

    let modal = Modal::new(Id::new("voxy-quick-switch"))
        .area(
            egui::Area::new(Id::new("voxy-quick-switch-area"))
                .anchor(Align2::CENTER_TOP, [0.0, 80.0])
                .order(egui::Order::Foreground),
        )
        .show(ctx, |ui| {
            ui.set_width(360.0);
            ui.label(RichText::new("Jump to layer").strong());
            let edit = ui.add(
                TextEdit::singleline(&mut sw.query)
                    .hint_text("Type part of a layer name")
                    .desired_width(f32::INFINITY),
            );
            edit.request_focus();
            if sw.query != before {
                sw.cursor = 0;
            }
            let found = sw.matches(&comp);
            sw.clamp(found.len());
            ui.add_space(4.0);
            if found.is_empty() {
                ui.weak("No layer matches.");
            }
            for (i, id) in found.iter().enumerate() {
                let Some(layer) = comp.layer(*id) else {
                    continue;
                };
                ui.horizontal(|ui| {
                    if let Some(label) = layer.label {
                        let (r, _) = ui.allocate_exact_size(egui::vec2(8.0, 14.0), Sense::hover());
                        ui.painter()
                            .rect_filled(r, 2.0, crate::timeline::label_color32(label));
                    }
                    let resp = ui.selectable_label(i == sw.cursor, &layer.name);
                    ui.weak(layer.kind.type_name());
                    if resp.clicked() {
                        jump = Some(*id);
                        close = true;
                    }
                });
            }
            ui.add_space(2.0);
            ui.weak("Up/Down choose · Enter jumps · Esc closes");
        });
    if modal.should_close() {
        close = true;
    }
    if let Some(id) = jump {
        state.jump_to_layer(id);
    }
    if !close {
        state.quick_switch = Some(sw);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::state::EditorState;
    use voxy_core::command::{AddSolidLayer, SetLayerLabel};
    use voxy_core::{Document, LabelColor, LinearRgba};

    fn state_with(names: &[&str]) -> EditorState {
        let mut s = EditorState::new(Document::with_comp(
            "Switch",
            voxy_core::CompSettings::default(),
        ));
        let comp = s.comp_id().expect("comp");
        for name in names {
            s.execute(AddSolidLayer {
                comp,
                name: Some((*name).to_owned()),
                color: LinearRgba::new(0.5, 0.5, 0.5, 1.0),
                index: 0,
            });
        }
        s
    }

    fn named(s: &EditorState, id: LayerId) -> String {
        s.history
            .current()
            .find_layer(id)
            .expect("layer")
            .1
            .name
            .clone()
    }

    #[test]
    fn typing_ranks_and_enter_selects() {
        let mut s = state_with(&["Background", "Sky Plate", "Title", "Sky Glow"]);
        let comp = s.comp().expect("comp");
        let mut sw = QuickSwitch {
            query: "sky".to_owned(),
            cursor: 0,
        };
        let names: Vec<String> = sw.matches(&comp).iter().map(|&i| named(&s, i)).collect();
        // Stack order breaks the tie: "Sky Glow" was added last, so it is on top.
        assert_eq!(names, ["Sky Glow", "Sky Plate"]);

        sw.step(1, 2);
        let chosen = sw.chosen(&comp).expect("a match");
        assert_eq!(named(&s, chosen), "Sky Plate");
        s.jump_to_layer(chosen);
        assert_eq!(s.selection, Some(chosen));
        assert_eq!(s.timeline.reveal, Some(chosen));
    }

    #[test]
    fn the_cursor_wraps_and_stays_in_range() {
        let mut sw = QuickSwitch::default();
        sw.step(-1, 3);
        assert_eq!(sw.cursor, 2);
        sw.step(1, 3);
        assert_eq!(sw.cursor, 0);
        sw.step(1, 0);
        assert_eq!(sw.cursor, 0);
        sw.cursor = 5;
        sw.clamp(2);
        assert_eq!(sw.cursor, 1);
        sw.clamp(0);
        assert_eq!(sw.cursor, 0);
    }

    #[test]
    fn no_match_chooses_nothing() {
        let s = state_with(&["Sky"]);
        let comp = s.comp().expect("comp");
        let sw = QuickSwitch {
            query: "zzz".to_owned(),
            cursor: 0,
        };
        assert_eq!(sw.chosen(&comp), None);
    }

    #[test]
    fn jumping_to_a_filtered_out_layer_clears_the_filter() {
        let mut s = state_with(&["Sky", "Title"]);
        let comp = s.comp().expect("comp");
        let title = comp
            .layers
            .iter()
            .find(|l| l.name == "Title")
            .expect("title");
        s.execute(SetLayerLabel {
            layers: vec![title.id],
            label: Some(LabelColor::Red),
        });
        s.timeline.filter = "sky".to_owned();
        assert!(s.timeline.is_filtering());
        s.jump_to_layer(title.id);
        assert!(!s.timeline.is_filtering());
        assert_eq!(s.selection, Some(title.id));

        // A layer the filter shows leaves it alone.
        s.timeline.filter = "title".to_owned();
        s.jump_to_layer(title.id);
        assert!(s.timeline.is_filtering());
    }

    #[test]
    fn the_popup_toggles() {
        let mut s = state_with(&["Sky"]);
        assert!(s.quick_switch.is_none());
        s.toggle_quick_switch();
        assert!(s.quick_switch.is_some());
        s.toggle_quick_switch();
        assert!(s.quick_switch.is_none());
    }
}
