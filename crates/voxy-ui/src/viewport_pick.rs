//! Clicking in the viewport (G3): a click selects the topmost layer under the
//! pointer, a click on empty canvas deselects, and a double-click on a precomp
//! layer opens it like a double-click in the timeline does (design-media-comps
//! §7.1: "Double-click on a precomp layer (timeline or viewport)").
//!
//! The selection is the one the timeline uses (a single layer today), so the
//! modifiers are not about multi-select: Shift on a double-click flips the
//! "Precomp double-click" preference for that click, as in the timeline.
//!
//! **Precedence** (first match wins; each rule is tested):
//! 1. A drag from a panel (effects, project items) is in progress: the
//!    viewport only receives the drop; a release is never a click.
//! 2. Anything drawn over the frame that takes the pointer: effect point
//!    handles (`gizmo`) and the before/after divider. They are added after
//!    the click area, so egui gives them the pointer where they overlap it.
//! 3. A primary click or double-click on the frame: pick as below.
//! 4. Other buttons do nothing here (the context menu is not built).
//!
//! The viewport has no pan or zoom (it fits the composition to the panel),
//! so nothing competes for scroll or middle-drag.
//!
//! Picking skips layers that are hidden or outside their time span (they are
//! not evaluated) and locked layers (the click passes through to the layer
//! below). It tests the layer's rectangle through its full world transform,
//! parenting included, not its pixels' alpha.

use egui::{Rect, Sense, Ui};
use voxy_core::glam::DVec2;
use voxy_core::{CompId, LayerId, LayerKind};

use crate::state::EditorState;

impl EditorState {
    /// The layer a click at composition pixel `point` selects: the topmost
    /// unlocked layer with pixels there, `None` for empty canvas or a point
    /// outside the composition.
    pub(crate) fn viewport_pick(&self, point: DVec2) -> Option<LayerId> {
        let comp = self.comp()?;
        let inside = point.x >= 0.0
            && point.y >= 0.0
            && point.x <= f64::from(comp.width)
            && point.y <= f64::from(comp.height);
        if !inside {
            return None;
        }
        let id = self.comp_id()?;
        crate::hit::pick_selectable(self.history.current(), id, self.time, point).map(|p| p.layer)
    }

    /// A click on the viewport at composition pixel `point`: selects the
    /// layer there, or clears the selection over empty canvas. Selection is
    /// not a document change, so nothing goes through the command system.
    pub(crate) fn viewport_click(&mut self, point: DVec2) {
        match self.viewport_pick(point) {
            Some(layer) => {
                if self.selection != Some(layer) {
                    self.selection = Some(layer);
                }
                // Scroll the timeline to the row, like Reveal does.
                self.timeline.reveal = Some(layer);
            }
            None => self.selection = None,
        }
    }

    /// A double-click at `point`: selects like a click, and on a precomp
    /// layer opens it the way a double-click in the timeline does (`shift`
    /// does the other of "navigate here" and "own tab"). Other layer types
    /// and empty canvas keep their behaviour: nothing more happens.
    pub(crate) fn viewport_double_click(&mut self, point: DVec2, shift: bool) {
        self.viewport_click(point);
        let Some(layer) = self.selection else {
            return;
        };
        let is_precomp = self
            .history
            .current()
            .find_layer(layer)
            .is_some_and(|(_, l)| matches!(l.kind, LayerKind::Precomp { .. }));
        if is_precomp {
            self.open_precomp_layer(layer, shift);
        }
    }
}

/// Makes the viewport frame at `rect` (which shows all of `comp`) clickable.
/// Call it right after the frame is drawn and before anything that should
/// take the pointer over it (the split divider, the effect point handles).
pub(crate) fn show(ui: &mut Ui, state: &mut EditorState, comp: CompId, rect: Rect) {
    let Some(c) = state.comp() else { return };
    let size = [c.width, c.height];
    let response = ui.interact(rect, ui.id().with("viewport-pick"), Sense::click());
    // 1. A panel drag in progress: the viewport handles the drop, not clicks.
    if egui::DragAndDrop::has_any_payload(ui.ctx()) {
        return;
    }
    // 3. Primary button only (4).
    let primary = response.double_clicked_by(egui::PointerButton::Primary)
        || response.clicked_by(egui::PointerButton::Primary);
    if !primary || state.comp_id() != Some(comp) {
        return;
    }
    let Some(at) = response.interact_pointer_pos() else {
        return;
    };
    let Some(point) = crate::drops::view_to_comp(rect, size, at) else {
        return;
    };
    if response.double_clicked_by(egui::PointerButton::Primary) {
        let shift = ui.input(|i| i.modifiers.shift);
        state.viewport_double_click(point, shift);
    } else {
        state.viewport_click(point);
    }
}

#[cfg(test)]
mod tests {
    use egui::{Event, PointerButton, Pos2, RawInput, pos2, vec2};
    use voxy_core::command::{
        AddAdjustmentLayer, AddSolidLayer, AddSourceLayer, CreateComposition, SetLayerVisible,
        SetProperty,
    };
    use voxy_core::{
        Command, CommandError, CompSettings, Document, LinearRgba, SourceRef, Time, Value,
    };

    use super::*;

    /// A test-only command: the document model has no lock or parent command
    /// yet, so the tests set those flags through the command system anyway.
    #[derive(Debug, Clone, Copy)]
    struct ParentChange(Option<LayerId>);

    #[derive(Debug)]
    struct Flag {
        layer: LayerId,
        locked: Option<bool>,
        /// `Some(p)` sets the parent to `p` (which may be `None`).
        parent: Option<ParentChange>,
    }

    impl Command for Flag {
        fn label(&self) -> std::borrow::Cow<'static, str> {
            "Test flag".into()
        }
        fn apply(&self, doc: &mut Document) -> Result<(), CommandError> {
            let l = doc
                .layer_mut(self.layer)
                .ok_or_else(|| CommandError::NotFound(self.layer.to_string()))?;
            if let Some(v) = self.locked {
                l.flags.locked = v;
            }
            if let Some(p) = self.parent {
                l.parent = p.0;
            }
            Ok(())
        }
    }

    /// A 200x100 composition in a fresh editor.
    fn editor() -> (EditorState, CompId) {
        let mut s = EditorState::new(EditorState::untitled());
        let settings = CompSettings {
            name: "Main".into(),
            width: 200,
            height: 100,
            duration: Time::from_secs(10),
            ..CompSettings::default()
        };
        s.create_composition(settings, None).expect("composition");
        let c = s.comp_id().expect("comp");
        (s, c)
    }

    /// A solid of `size` whose top-left is at composition pixel `at`, put
    /// on top of the stack.
    fn solid(s: &mut EditorState, size: DVec2, at: DVec2) -> LayerId {
        let comp = s.comp_id().expect("comp");
        s.execute(AddSolidLayer {
            comp,
            name: None,
            color: LinearRgba::WHITE,
            index: 0,
        });
        let id = s.history.current().comp(comp).expect("comp").layers[0].id;
        let (size_prop, pos, anchor) = {
            let doc = s.history.current();
            let (_, l) = doc.find_layer(id).expect("layer");
            let LayerKind::Solid { size, .. } = &l.kind else {
                panic!("solid")
            };
            (size.id, l.transform.position.id, l.transform.anchor.id)
        };
        for (prop, value) in [
            (size_prop, Value::Vec2(size)),
            (anchor, Value::Vec2(DVec2::ZERO)),
            (pos, Value::Vec2(at)),
        ] {
            s.execute(SetProperty {
                prop,
                time: Time::ZERO,
                value,
            });
        }
        id
    }

    fn prop(
        s: &EditorState,
        layer: LayerId,
        f: impl Fn(&voxy_core::Layer) -> voxy_core::PropId,
    ) -> voxy_core::PropId {
        f(s.history.current().find_layer(layer).expect("layer").1)
    }

    fn precomp_layer(s: &mut EditorState, parent: CompId) -> (LayerId, CompId) {
        let report = s
            .execute_reported(CreateComposition {
                settings: CompSettings {
                    name: "Child".into(),
                    width: 100,
                    height: 50,
                    duration: Time::from_secs(10),
                    ..CompSettings::default()
                },
                folder: None,
            })
            .expect("child");
        let child = report.created_comps[0];
        let report = s
            .execute_reported(AddSourceLayer {
                comp: parent,
                source: SourceRef::Comp(child),
                index: 0,
                in_point: Time::ZERO,
            })
            .expect("precomp layer");
        (report.created_layers[0], child)
    }

    fn p(x: f64, y: f64) -> DVec2 {
        DVec2::new(x, y)
    }

    #[test]
    fn click_selects_the_topmost_of_overlapping_layers() {
        let (mut s, _) = editor();
        let below = solid(&mut s, p(100.0, 100.0), p(0.0, 0.0));
        let above = solid(&mut s, p(50.0, 50.0), p(25.0, 25.0));
        s.viewport_click(p(30.0, 30.0));
        assert_eq!(s.selection, Some(above), "overlap: the top layer");
        s.viewport_click(p(90.0, 90.0));
        assert_eq!(s.selection, Some(below), "only the lower layer is there");
        // Clicking a selected layer again keeps it selected.
        s.viewport_click(p(95.0, 95.0));
        assert_eq!(s.selection, Some(below));
    }

    #[test]
    fn click_on_empty_canvas_deselects_and_changes_nothing_else() {
        let (mut s, _) = editor();
        let l = solid(&mut s, p(50.0, 50.0), p(0.0, 0.0));
        s.selection = Some(l);
        let rev = s.history.revision();
        s.viewport_click(p(150.0, 80.0));
        assert_eq!(s.selection, None);
        // Outside the composition counts as empty too.
        s.selection = Some(l);
        s.viewport_click(p(-5.0, 10.0));
        assert_eq!(s.selection, None);
        assert_eq!(
            s.history.revision(),
            rev,
            "selection is not a document change"
        );
        assert!(!s.history.can_redo());
    }

    #[test]
    fn click_is_correct_for_scaled_and_rotated_layers() {
        let (mut s, _) = editor();
        let l = solid(&mut s, p(40.0, 10.0), p(100.0, 10.0));
        // Scale x2: it now covers x 100..180, y 10..20.
        let scale = prop(&s, l, |l| l.transform.scale.id);
        s.execute(SetProperty {
            prop: scale,
            time: Time::ZERO,
            value: Value::Vec2(p(2.0, 1.0)),
        });
        s.viewport_click(p(170.0, 15.0));
        assert_eq!(s.selection, Some(l), "inside the stretched part");
        s.selection = None;
        s.viewport_click(p(170.0, 40.0));
        assert_eq!(s.selection, None, "below it");

        // Rotate 90 degrees about the anchor (the layer's top-left): the
        // 120x10 bar now runs downward from (100, 50) and leans left.
        let rot = prop(&s, l, |l| l.transform.rotation.id);
        s.execute(SetProperty {
            prop: rot,
            time: Time::ZERO,
            value: Value::Scalar(90.0),
        });
        let corners = {
            let id = s.comp_id().expect("comp");
            let doc = s.history.current();
            crate::hit::layer_quad(doc, id, s.time, l).expect("quad")
        };
        // The outline's centre is inside the layer, whatever the angle.
        let centre = (corners[0] + corners[2]) / 2.0;
        s.viewport_click(centre);
        assert_eq!(s.selection, Some(l), "centre of the rotated outline");
        // The old, unrotated spot to the right is empty now.
        s.selection = None;
        s.viewport_click(p(170.0, 15.0));
        assert_eq!(s.selection, None, "the layer turned away from here");
        // Just outside a corner of the rotated outline is empty.
        let outside = corners[0] + (corners[0] - centre).normalize() * 3.0;
        s.viewport_click(outside);
        assert_eq!(s.selection, None);
    }

    #[test]
    fn click_follows_parenting() {
        let (mut s, _) = editor();
        let parent = solid(&mut s, p(10.0, 10.0), p(0.0, 0.0));
        let child = solid(&mut s, p(20.0, 20.0), p(0.0, 0.0));
        // The child sits at the parent's origin; moving the parent moves it.
        s.execute(Flag {
            layer: child,
            locked: None,
            parent: Some(ParentChange(Some(parent))),
        });
        let pos = prop(&s, parent, |l| l.transform.position.id);
        s.execute(SetProperty {
            prop: pos,
            time: Time::ZERO,
            value: Value::Vec2(p(120.0, 40.0)),
        });
        s.viewport_click(p(130.0, 50.0));
        assert_eq!(s.selection, Some(child), "the child moved with its parent");
        s.selection = None;
        s.viewport_click(p(5.0, 5.0));
        assert_eq!(s.selection, None, "nothing is left at the old position");
    }

    #[test]
    fn hidden_locked_adjustment_and_out_of_range_layers_are_not_picked() {
        let (mut s, comp) = editor();
        let base = solid(&mut s, p(200.0, 100.0), p(0.0, 0.0));
        let top = solid(&mut s, p(200.0, 100.0), p(0.0, 0.0));
        let at = p(100.0, 50.0);
        s.viewport_click(at);
        assert_eq!(s.selection, Some(top));

        // Locked: the click passes through to the layer below.
        s.execute(Flag {
            layer: top,
            locked: Some(true),
            parent: None,
        });
        s.viewport_click(at);
        assert_eq!(s.selection, Some(base));
        s.execute(Flag {
            layer: top,
            locked: Some(false),
            parent: None,
        });

        // Hidden: same.
        s.execute(SetLayerVisible {
            layer: top,
            visible: false,
        });
        s.viewport_click(at);
        assert_eq!(s.selection, Some(base));
        s.execute(SetLayerVisible {
            layer: top,
            visible: true,
        });

        // Outside its time span: the playhead decides.
        s.execute(voxy_core::command::SetLayerTiming {
            layer: top,
            in_point: Time::from_secs(5),
            out_point: Time::from_secs(8),
            start_offset: Time::ZERO,
        });
        s.time = Time::from_secs(1);
        s.viewport_click(at);
        assert_eq!(s.selection, Some(base), "before the layer starts");
        s.time = Time::from_secs(6);
        s.viewport_click(at);
        assert_eq!(s.selection, Some(top), "while it is active");
        s.time = Time::from_secs(8);
        s.viewport_click(at);
        assert_eq!(s.selection, Some(base), "out-point is exclusive");

        // An adjustment layer on top has no pixels: not picked.
        s.execute(AddAdjustmentLayer {
            comp,
            name: None,
            index: 0,
        });
        s.time = Time::ZERO;
        s.viewport_click(at);
        assert_eq!(s.selection, Some(base));
    }

    #[test]
    fn a_locked_layer_alone_counts_as_empty_canvas() {
        let (mut s, _) = editor();
        let l = solid(&mut s, p(50.0, 50.0), p(0.0, 0.0));
        s.execute(Flag {
            layer: l,
            locked: Some(true),
            parent: None,
        });
        s.selection = Some(l);
        s.viewport_click(p(10.0, 10.0));
        assert_eq!(
            s.selection, None,
            "viewport click passes through, then empty"
        );
    }

    #[test]
    fn double_click_opens_a_precomp_like_the_timeline_and_other_layers_just_select() {
        let (mut s, comp) = editor();
        let plain = solid(&mut s, p(50.0, 50.0), p(150.0, 0.0));
        let (pre, child) = precomp_layer(&mut s, comp);
        // The precomp layer is 100x50 at the composition's centre-ish.
        let hit = s.history.current().content_size(pre).expect("size") / 2.0;
        let world = {
            let doc = s.history.current();
            voxy_core::evaluate(doc, comp, s.time)
                .and_then(|e| e.layers.into_iter().find(|l| l.id == pre))
                .expect("evaluated")
                .world
        };
        let inside = world.transform_point2(hit);

        // A plain layer: selected, nothing opens.
        s.viewport_double_click(p(160.0, 10.0), false);
        assert_eq!(s.selection, Some(plain));
        assert_eq!(s.comp_id(), Some(comp));

        // The precomp: shown by the preference (navigate in the current tab).
        s.viewport_double_click(inside, false);
        assert_eq!(s.comp_id(), Some(child), "navigated into the precomp");
        assert_eq!(s.workspace.tabs.len(), 1, "same tab");
        assert!(s.can_go_to_parent());
    }

    #[test]
    fn double_click_matches_the_timeline_for_the_preference_and_shift() {
        // The timeline calls `open_precomp_layer(layer, shift)`. Doing the
        // same by double-clicking in the viewport must end in the same place.
        for (pref, shift) in [
            (crate::prefs::PrecompOpen::CurrentTab, false),
            (crate::prefs::PrecompOpen::CurrentTab, true),
            (crate::prefs::PrecompOpen::OwnTab, false),
            (crate::prefs::PrecompOpen::OwnTab, true),
        ] {
            let make = || {
                let (mut s, comp) = editor();
                s.prefs.precomp_double_click = pref;
                let (pre, _) = precomp_layer(&mut s, comp);
                let world = {
                    let doc = s.history.current();
                    voxy_core::evaluate(doc, comp, s.time)
                        .and_then(|e| e.layers.into_iter().find(|l| l.id == pre))
                        .expect("evaluated")
                        .world
                };
                let at = world.transform_point2(p(10.0, 10.0));
                (s, pre, at)
            };
            let (mut a, pre, at) = make();
            a.open_precomp_layer(pre, shift);
            let (mut b, _, _) = make();
            b.viewport_double_click(at, shift);
            assert_eq!(a.comp_id(), b.comp_id(), "{pref:?} shift={shift}");
            assert_eq!(a.workspace.tabs.len(), b.workspace.tabs.len());
            assert_eq!(
                a.workspace
                    .tabs
                    .iter()
                    .map(|t| t.path.len())
                    .collect::<Vec<_>>(),
                b.workspace
                    .tabs
                    .iter()
                    .map(|t| t.path.len())
                    .collect::<Vec<_>>(),
                "{pref:?} shift={shift}"
            );
        }
    }

    #[test]
    fn double_click_on_empty_canvas_deselects_and_opens_nothing() {
        let (mut s, comp) = editor();
        let (pre, _) = precomp_layer(&mut s, comp);
        s.selection = Some(pre);
        s.viewport_double_click(p(199.0, 99.0), false);
        assert_eq!(s.selection, None);
        assert_eq!(s.comp_id(), Some(comp));
    }

    // ------------------------------------------------ pointer precedence

    /// Runs one egui frame with `events`, drawing the click area over `rect`
    /// and then `after` (widgets added later, so on top of it).
    fn frame(
        ctx: &egui::Context,
        s: &mut EditorState,
        comp: CompId,
        rect: Rect,
        events: Vec<Event>,
        after: &dyn Fn(&mut Ui),
    ) {
        let input = RawInput {
            events,
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(800.0, 600.0))),
            ..RawInput::default()
        };
        let mut out = ctx.run_ui(input, |ui| {
            show(ui, s, comp, rect);
            after(ui);
        });
        out.textures_delta.clear();
    }

    fn press(pos: Pos2, pressed: bool, button: PointerButton) -> Event {
        Event::PointerButton {
            pos,
            button,
            pressed,
            modifiers: egui::Modifiers::NONE,
        }
    }

    /// A 400x200 frame at (100, 100): a 2x scale of the 200x100 composition.
    const RECT: fn() -> Rect = || Rect::from_min_size(pos2(100.0, 100.0), vec2(400.0, 200.0));

    fn click_at(
        ctx: &egui::Context,
        s: &mut EditorState,
        comp: CompId,
        at: Pos2,
        after: &dyn Fn(&mut Ui),
    ) {
        frame(ctx, s, comp, RECT(), vec![Event::PointerMoved(at)], after);
        frame(
            ctx,
            s,
            comp,
            RECT(),
            vec![press(at, true, PointerButton::Primary)],
            after,
        );
        frame(
            ctx,
            s,
            comp,
            RECT(),
            vec![press(at, false, PointerButton::Primary)],
            after,
        );
    }

    #[test]
    fn a_real_click_on_the_frame_selects_through_the_screen_mapping() {
        let (mut s, comp) = editor();
        let l = solid(&mut s, p(50.0, 50.0), p(100.0, 0.0));
        let ctx = egui::Context::default();
        // Comp pixel (110, 10) is screen (100 + 220, 100 + 20).
        click_at(&ctx, &mut s, comp, pos2(320.0, 120.0), &|_: &mut Ui| {});
        assert_eq!(s.selection, Some(l));
        // Empty canvas deselects.
        click_at(&ctx, &mut s, comp, pos2(120.0, 280.0), &|_: &mut Ui| {});
        assert_eq!(s.selection, None);
    }

    #[test]
    fn widgets_drawn_over_the_frame_take_the_pointer_first() {
        let (mut s, comp) = editor();
        let l = solid(&mut s, p(200.0, 100.0), p(0.0, 0.0));
        let ctx = egui::Context::default();
        // A drag handle over the frame, as the split divider and the effect
        // point handles are (Sense::drag, added after the click area).
        let handle = Rect::from_center_size(pos2(300.0, 200.0), vec2(14.0, 14.0));
        let over = |ui: &mut Ui| {
            ui.interact(handle, egui::Id::new("handle"), Sense::drag());
        };
        click_at(&ctx, &mut s, comp, pos2(300.0, 200.0), &over);
        assert_eq!(s.selection, None, "the handle took the press");
        // Next to the handle the click still reaches the layer.
        click_at(&ctx, &mut s, comp, pos2(340.0, 200.0), &over);
        assert_eq!(s.selection, Some(l));
    }

    #[test]
    fn a_drag_from_a_panel_is_never_a_click() {
        let (mut s, comp) = editor();
        let _l = solid(&mut s, p(200.0, 100.0), p(0.0, 0.0));
        let ctx = egui::Context::default();
        egui::DragAndDrop::set_payload(&ctx, 7_u32);
        click_at(&ctx, &mut s, comp, pos2(300.0, 200.0), &|_: &mut Ui| {});
        assert_eq!(s.selection, None, "a drop is not a click");
        egui::DragAndDrop::clear_payload(&ctx);
        click_at(&ctx, &mut s, comp, pos2(300.0, 200.0), &|_: &mut Ui| {});
        assert!(s.selection.is_some());
    }

    #[test]
    fn only_the_primary_button_selects() {
        let (mut s, comp) = editor();
        let _l = solid(&mut s, p(200.0, 100.0), p(0.0, 0.0));
        let ctx = egui::Context::default();
        let at = pos2(300.0, 200.0);
        frame(
            &ctx,
            &mut s,
            comp,
            RECT(),
            vec![Event::PointerMoved(at)],
            &|_| {},
        );
        frame(
            &ctx,
            &mut s,
            comp,
            RECT(),
            vec![press(at, true, PointerButton::Secondary)],
            &|_| {},
        );
        frame(
            &ctx,
            &mut s,
            comp,
            RECT(),
            vec![press(at, false, PointerButton::Secondary)],
            &|_| {},
        );
        assert_eq!(s.selection, None);
    }

    #[test]
    fn a_double_click_on_the_frame_reaches_the_precomp() {
        let (mut s, comp) = editor();
        let (pre, child) = precomp_layer(&mut s, comp);
        let world = {
            let doc = s.history.current();
            voxy_core::evaluate(doc, comp, s.time)
                .and_then(|e| e.layers.into_iter().find(|l| l.id == pre))
                .expect("evaluated")
                .world
        };
        let c = world.transform_point2(p(10.0, 10.0));
        let at = pos2(100.0 + c.x as f32 * 2.0, 100.0 + c.y as f32 * 2.0);
        let ctx = egui::Context::default();
        click_at(&ctx, &mut s, comp, at, &|_: &mut Ui| {});
        assert_eq!(s.selection, Some(pre));
        assert_eq!(s.comp_id(), Some(comp), "one click only selects");
        // The second click of a double-click.
        frame(
            &ctx,
            &mut s,
            comp,
            RECT(),
            vec![press(at, true, PointerButton::Primary)],
            &|_| {},
        );
        frame(
            &ctx,
            &mut s,
            comp,
            RECT(),
            vec![press(at, false, PointerButton::Primary)],
            &|_| {},
        );
        assert_eq!(s.comp_id(), Some(child), "the double-click opened it");
    }
}
