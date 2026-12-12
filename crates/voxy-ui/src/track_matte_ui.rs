//! The Track Matte submenu on a timeline layer and the matte badge in its
//! header (G2 slice 1). Every change goes through `SetTrackMatte`, one
//! undo step each.

use egui::Ui;
use voxy_core::command::SetTrackMatte;
use voxy_core::matte::matte_reaches;
use voxy_core::{Composition, Layer, LayerId, LayerKind, TrackMatteMode};

use crate::state::EditorState;

/// The layers `layer` may use as its matte, top first: every other layer
/// of `comp` that does not already use `layer` as a matte (directly or
/// through other mattes).
pub(crate) fn candidates(comp: &Composition, layer: LayerId) -> Vec<(LayerId, String)> {
    comp.layers
        .iter()
        .filter(|l| l.id != layer && !matte_reaches(comp, l.id, layer))
        .map(|l| (l.id, l.name.clone()))
        .collect()
}

/// Short text for the layer header: the mode and source of its matte, or
/// "matte" on a layer other layers use as their matte.
pub(crate) fn badge(comp: &Composition, layer: &Layer) -> Option<String> {
    if let Some(m) = layer.matte {
        let name = comp.layer(m.layer).map_or("?", |l| l.name.as_str());
        let mode = match m.mode() {
            TrackMatteMode::Alpha => "α",
            TrackMatteMode::AlphaInverted => "α inv",
            TrackMatteMode::Luma => "luma",
            TrackMatteMode::LumaInverted => "luma inv",
        };
        return Some(format!("{mode}: {name}"));
    }
    comp.layers
        .iter()
        .any(|l| l.matte.is_some_and(|m| m.layer == layer.id))
        .then(|| "matte".to_owned())
}

/// The "Track Matte" submenu: None, then each mode with a source list.
pub(crate) fn menu(ui: &mut Ui, state: &mut EditorState, layer: &Layer) {
    let Some(comp) = state.comp() else { return };
    let enabled = !matches!(layer.kind, LayerKind::Adjustment);
    ui.add_enabled_ui(enabled, |ui| {
        ui.menu_button("Track Matte", |ui| {
            if ui.radio(layer.matte.is_none(), "No Track Matte").clicked() {
                state.execute(SetTrackMatte {
                    layer: layer.id,
                    matte: None,
                });
                ui.close();
            }
            let sources = candidates(&comp, layer.id);
            // Mode alone, keeping the current source.
            if let Some(current) = layer.matte {
                ui.separator();
                for mode in TrackMatteMode::ALL {
                    if ui.radio(current.mode() == mode, mode.label()).clicked() {
                        state.execute(SetTrackMatte {
                            layer: layer.id,
                            matte: Some(mode.with_source(current.layer)),
                        });
                        ui.close();
                    }
                }
            }
            ui.separator();
            ui.label("Source");
            if sources.is_empty() {
                ui.weak("No other layer can be the matte.");
            }
            let mode = layer.matte.map_or(TrackMatteMode::Alpha, |m| m.mode());
            for (id, name) in sources {
                let on = layer.matte.is_some_and(|m| m.layer == id);
                if ui.radio(on, name).clicked() {
                    state.execute(SetTrackMatte {
                        layer: layer.id,
                        matte: Some(mode.with_source(id)),
                    });
                    ui.close();
                }
            }
        })
        .response
        .on_disabled_hover_text("Adjustment layers cannot use a track matte.");
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use voxy_core::command::{AddSolidLayer, Command};
    use voxy_core::{CompSettings, Document, LinearRgba};

    #[test]
    fn candidates_skip_the_layer_and_cycles_and_badges_name_the_source() {
        let mut doc = Document::with_comp("M", CompSettings::default());
        let comp = doc.main_comp.unwrap();
        for _ in 0..3 {
            AddSolidLayer {
                comp,
                name: None,
                color: LinearRgba::WHITE,
                index: 0,
            }
            .apply(&mut doc)
            .unwrap();
        }
        let ids: Vec<LayerId> = doc
            .comp(comp)
            .unwrap()
            .layers
            .iter()
            .map(|l| l.id)
            .collect();
        SetTrackMatte {
            layer: ids[1],
            matte: Some(TrackMatteMode::Luma.with_source(ids[0])),
        }
        .apply(&mut doc)
        .unwrap();
        let c = doc.comp(comp).unwrap();
        // ids[0] cannot use ids[1] (that would be a cycle), nor itself.
        let for_top: Vec<LayerId> = candidates(c, ids[0]).into_iter().map(|(i, _)| i).collect();
        assert_eq!(for_top, vec![ids[2]]);
        let l1 = c.layer(ids[1]).unwrap();
        assert_eq!(badge(c, l1).unwrap(), format!("luma: {}", c.layers[0].name));
        assert_eq!(badge(c, c.layer(ids[0]).unwrap()).unwrap(), "matte");
        assert!(badge(c, c.layer(ids[2]).unwrap()).is_none());
    }
}
