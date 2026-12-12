//! Parent backdrop (design-media-comps §7.5), viewport only.
//!
//! In a tab entered through a precomp layer, a per-tab toggle shows the
//! parent composition at 30% opacity behind the child's frame, at the parent
//! time that shows the child's current time, with the child's bounds outlined
//! where the precomp layer's transform puts them. Export and the document
//! never see it: this module only reads the document and decides where
//! things are drawn.
//!
//! The viewport keeps showing the child composition (picking, handles and
//! drops all work in child pixels). The parent's frame is drawn as a quad
//! behind it, placed by the inverse of the precomp layer's world transform,
//! and the view is fitted around both so the backdrop can be seen.
//!
//! No backdrop (with a reason shown on the toggle) when the time mapping
//! cannot be inverted (remap, loop, speed 0: `nav_time::parent_time_of`) or
//! the layer is hidden or collapsed to nothing at the mapped time.

use egui::{Pos2, Rect, vec2};
use voxy_core::glam::DVec2;
use voxy_core::{CompId, Document, LayerId, LayerKind, Time};

use crate::state::EditorState;

/// How opaque the parent is drawn (30%).
pub const OPACITY: f32 = 0.3;

/// Space kept around the fitted area, in screen points.
const MARGIN: f32 = 8.0;

/// What the viewport draws behind the child's frame.
#[derive(Debug, Clone, PartialEq)]
pub struct Backdrop {
    /// The parent composition to render.
    pub parent: CompId,
    /// The parent time that shows the child's current time.
    pub time: Time,
    /// The parent frame's four corners (top-left, top-right, bottom-right,
    /// bottom-left) in the child's pixels.
    pub quad: [DVec2; 4],
}

/// The backdrop for the child composition `child` at `child_time`, entered
/// through precomp layer `layer` of composition `parent`; or why there is
/// none.
pub fn plan(
    doc: &Document,
    parent: CompId,
    layer: LayerId,
    child: CompId,
    child_time: Time,
) -> Result<Backdrop, &'static str> {
    let pc = doc.comp(parent).ok_or("The parent composition is gone.")?;
    let l = pc
        .layer(layer)
        .ok_or("The layer this composition was opened through is gone.")?;
    if !matches!(l.kind, LayerKind::Precomp { comp, .. } if comp == child) {
        return Err("The layer no longer shows this composition.");
    }
    let mapped = crate::nav_time::parent_time_of(l, child_time).ok_or(
        "No single parent time: the layer uses a time remap, a loop or speed 0, \
         so the mapping cannot be inverted.",
    )?;
    // The layer only exists while it is active: use the nearest active time
    // (the parent frame the layer last or first shows).
    let last = (l.out_point - Time(1)).max(l.in_point);
    let time = mapped.clamp(l.in_point, last);
    let eval = voxy_core::evaluate(doc, parent, time).ok_or("The parent cannot be evaluated.")?;
    let world = eval
        .layers
        .iter()
        .find(|e| e.id == layer)
        .ok_or("The precomp layer is hidden.")?
        .world;
    if world.matrix2.determinant().abs() < 1e-12 {
        return Err("The precomp layer is scaled to nothing.");
    }
    let (w, h) = (f64::from(pc.width), f64::from(pc.height));
    let inv = world.inverse();
    let quad = [
        DVec2::ZERO,
        DVec2::new(w, 0.0),
        DVec2::new(w, h),
        DVec2::new(0.0, h),
    ]
    .map(|p| inv.transform_point2(p));
    if quad.iter().any(|p| !p.is_finite()) {
        return Err("The precomp layer's transform cannot be inverted.");
    }
    Ok(Backdrop { parent, time, quad })
}

/// Where the child's frame goes in `panel` so that it and the parent `quad`
/// (child pixels) both fit, centered, aspect kept. Without a backdrop this is
/// the plain fit of the child.
pub fn layout(panel: Rect, child: [u32; 2], quad: Option<&[DVec2; 4]>) -> Rect {
    let (w, h) = (f64::from(child[0]), f64::from(child[1]));
    let mut lo = DVec2::ZERO;
    let mut hi = DVec2::new(w, h);
    let margin = if quad.is_some() { MARGIN } else { 0.0 };
    for p in quad.into_iter().flatten() {
        lo = lo.min(*p);
        hi = hi.max(*p);
    }
    let span = (hi - lo).max(DVec2::splat(1.0));
    let avail = vec2(
        (panel.width() - 2.0 * margin).max(1.0),
        (panel.height() - 2.0 * margin).max(1.0),
    );
    let scale = (f64::from(avail.x) / span.x).min(f64::from(avail.y) / span.y);
    let centre = (lo + hi) / 2.0;
    let min = DVec2::new(f64::from(panel.center().x), f64::from(panel.center().y)) - centre * scale;
    Rect::from_min_size(
        Pos2::new(min.x as f32, min.y as f32),
        vec2((w * scale) as f32, (h * scale) as f32),
    )
}

/// Renders the parent composition at the backdrop's time, sized for where it
/// is drawn, and returns its texture (`None` if it cannot be rendered).
#[expect(clippy::too_many_arguments, reason = "one call site, all needed")]
pub(crate) fn parent_frame(
    viewport: &mut crate::viewport::ViewportRenderer,
    doc: &std::sync::Arc<Document>,
    revision: u64,
    backdrop: &Backdrop,
    child_rect: Rect,
    child: [u32; 2],
    ppp: f32,
    asset_root: Option<std::path::PathBuf>,
    playing: bool,
) -> Option<egui::TextureId> {
    let pc = doc.comp(backdrop.parent)?;
    // Screen points per child pixel, then per parent pixel along the top edge.
    let per_child = child_rect.width() / child[0].max(1) as f32;
    let top = backdrop.quad[1] - backdrop.quad[0];
    let per_parent = top.length() as f32 * per_child / pc.width.max(1) as f32;
    let max_px = vec2(pc.width as f32, pc.height as f32) * per_parent * ppp;
    let shot = crate::viewport::Shot {
        doc,
        comp: backdrop.parent,
        revision,
        time: backdrop.time,
        effects: voxy_render::EffectsView::All,
    };
    viewport
        .frame(
            &shot,
            max_px,
            asset_root,
            playing,
            crate::viewport::Slot::Parent,
        )
        .map(|(id, _)| id)
}

/// Draws the parent frame (30% opaque, placed by the layer's transform) and
/// the outline of the child's bounds, behind the child's frame at
/// `child_rect`. Call before the child's image is added.
pub(crate) fn paint_behind(
    ui: &egui::Ui,
    child_rect: Rect,
    child: [u32; 2],
    backdrop: &Backdrop,
    parent: Option<egui::TextureId>,
) {
    let painter = ui.painter();
    let at = |p: DVec2| crate::drops::comp_to_view(child_rect, child, p);
    if let Some(tex) = parent {
        let mut mesh = egui::Mesh::with_texture(tex);
        let uv = [(0.0, 0.0), (1.0, 0.0), (1.0, 1.0), (0.0, 1.0)];
        // The frame is premultiplied, so a white tint with equal alpha fades
        // it to 30%.
        let tint = egui::Color32::from_white_alpha((OPACITY * 255.0).round() as u8);
        for (p, (u, v)) in backdrop.quad.iter().zip(uv) {
            mesh.vertices.push(egui::epaint::Vertex {
                pos: at(*p),
                uv: Pos2::new(u, v),
                color: tint,
            });
        }
        mesh.indices.extend([0, 1, 2, 0, 2, 3]);
        painter.add(egui::Shape::mesh(mesh));
    }
    // The parent's own edge, then the child's bounds, over the backdrop.
    let weak = egui::Stroke::new(1.0, ui.visuals().weak_text_color());
    painter.add(egui::Shape::closed_line(
        backdrop.quad.iter().map(|p| at(*p)).collect(),
        weak,
    ));
    painter.rect_stroke(
        child_rect,
        0.0,
        egui::Stroke::new(1.5, ui.visuals().selection.stroke.color),
        egui::StrokeKind::Outside,
    );
}

impl EditorState {
    /// The active tab's "Parent backdrop" toggle.
    pub fn backdrop_on(&self) -> bool {
        self.workspace
            .active
            .and_then(|i| self.workspace.tabs.get(i))
            .is_some_and(|t| t.backdrop)
    }

    /// Turns the active tab's backdrop on or off (view state, not saved).
    pub fn set_backdrop(&mut self, on: bool) {
        if let Some(tab) = self
            .workspace
            .active
            .and_then(|i| self.workspace.tabs.get_mut(i))
        {
            tab.backdrop = on;
        }
    }

    /// The backdrop for the active tab as it is now: what to draw, or why
    /// not. `Err` has the reason, for the toggle's tooltip.
    pub fn backdrop_plan(&self) -> Result<Backdrop, &'static str> {
        let Some(&(layer, parent)) = self.entry_layers().first() else {
            return Err("Only a composition opened through a precomp layer has a parent here.");
        };
        let child = self.comp_id().ok_or("No composition is open.")?;
        plan(self.history.current(), parent, layer, child, self.time)
    }

    /// The backdrop to draw this frame: `None` while the toggle is off or
    /// there is none to show.
    pub fn active_backdrop(&self) -> Option<Backdrop> {
        if !self.backdrop_on() {
            return None;
        }
        self.backdrop_plan().ok()
    }
}

#[cfg(test)]
mod tests {
    use voxy_core::command::{
        AddSourceLayer, CreateComposition, SetLayerTiming, SetLayerVisible, SetPrecompTiming,
        SetProperty,
    };
    use voxy_core::{CompSettings, SourceRef, Value};

    use super::*;

    fn editor() -> (EditorState, CompId, CompId, LayerId) {
        let mut s = EditorState::new(EditorState::untitled());
        let make = |s: &mut EditorState, name: &str, w: u32, h: u32| {
            s.execute_reported(CreateComposition {
                settings: CompSettings {
                    name: name.into(),
                    width: w,
                    height: h,
                    duration: Time::from_secs(10),
                    ..CompSettings::default()
                },
                folder: None,
            })
            .expect("comp")
            .created_comps[0]
        };
        let parent = make(&mut s, "Parent", 200, 100);
        let child = make(&mut s, "Child", 100, 50);
        let layer = s
            .execute_reported(AddSourceLayer {
                comp: parent,
                source: SourceRef::Comp(child),
                index: 0,
                in_point: Time::ZERO,
            })
            .expect("layer")
            .created_layers[0];
        // Open the parent, then go into the layer: the child tab has a path.
        s.open_comp(parent);
        s.navigate_into_layer(layer);
        assert_eq!(s.comp_id(), Some(child));
        (s, parent, child, layer)
    }

    fn set(
        s: &mut EditorState,
        layer: LayerId,
        f: impl Fn(&voxy_core::Layer) -> voxy_core::PropId,
        v: Value,
    ) {
        let prop = f(s.history.current().find_layer(layer).expect("layer").1);
        s.execute(SetProperty {
            prop,
            time: Time::ZERO,
            value: v,
        });
    }

    #[test]
    fn the_toggle_is_per_tab_and_off_by_default() {
        let (mut s, parent, _, _) = editor();
        assert!(!s.backdrop_on());
        assert!(s.active_backdrop().is_none(), "off: nothing drawn");
        s.set_backdrop(true);
        assert!(s.backdrop_on());
        let b = s.active_backdrop().expect("backdrop");
        assert_eq!(b.parent, parent);
        // Another tab does not share it.
        s.open_comp(parent);
        assert!(!s.backdrop_on());
    }

    #[test]
    fn the_child_sits_where_the_layer_transform_puts_it() {
        let (mut s, _, _, layer) = editor();
        // Default: the child (100x50) is centered in the 200x100 parent, so
        // the parent's frame spans -50..150 by -25..75 in child pixels.
        let b = s.backdrop_plan().expect("plan");
        let (lo, hi) = (b.quad[0], b.quad[2]);
        assert!((lo - DVec2::new(-50.0, -25.0)).length() < 1e-9, "{lo}");
        assert!((hi - DVec2::new(150.0, 75.0)).length() < 1e-9, "{hi}");
        // Scaling the layer to 50% doubles the parent in child pixels.
        set(
            &mut s,
            layer,
            |l| l.transform.scale.id,
            Value::Vec2(DVec2::splat(0.5)),
        );
        let b = s.backdrop_plan().expect("plan");
        let width = (b.quad[1] - b.quad[0]).length();
        assert!((width - 400.0).abs() < 1e-6, "{width}");
        // Rotation tilts the quad: its top edge is no longer horizontal.
        set(
            &mut s,
            layer,
            |l| l.transform.rotation.id,
            Value::Scalar(90.0),
        );
        let b = s.backdrop_plan().expect("plan");
        let top = b.quad[1] - b.quad[0];
        assert!(top.x.abs() < 1e-6 && top.y.abs() > 1.0, "{top}");
    }

    #[test]
    fn the_parent_time_is_the_mapped_time_and_stays_inside_the_layer() {
        let (mut s, parent, _, layer) = editor();
        // The layer runs 2 s to 6 s of the parent and starts the child at 1 s.
        s.execute(SetLayerTiming {
            layer,
            in_point: Time::from_secs(2),
            out_point: Time::from_secs(6),
            start_offset: Time::from_secs(1),
        });
        s.time = Time::from_secs(2);
        // child 2 s = parent in + (2 - 1) s = 3 s.
        assert_eq!(s.backdrop_plan().expect("plan").time, Time::from_secs(3));
        // Child times the layer never shows clamp to its first or last frame.
        s.time = Time::ZERO;
        assert_eq!(s.backdrop_plan().expect("plan").time, Time::from_secs(2));
        s.time = Time::from_secs(9);
        let last = s.backdrop_plan().expect("plan").time;
        assert!(
            last >= Time::from_secs(5) && last < Time::from_secs(6),
            "{last:?}"
        );
        let _ = parent;
    }

    #[test]
    fn it_degrades_with_a_reason_for_unmappable_or_hidden_layers() {
        let (mut s, _, _, layer) = editor();
        assert!(s.backdrop_plan().is_ok());
        s.execute(SetPrecompTiming {
            layer,
            speed: 1.0,
            looping: true,
            time_remap: false,
        });
        let why = s.backdrop_plan().expect_err("loop");
        assert!(why.contains("cannot be inverted"), "{why}");
        s.set_backdrop(true);
        assert!(
            s.active_backdrop().is_none(),
            "no backdrop, but the toggle stays"
        );
        assert!(s.backdrop_on());
        s.execute(SetPrecompTiming {
            layer,
            speed: 1.0,
            looping: false,
            time_remap: false,
        });
        assert!(s.backdrop_plan().is_ok());
        s.execute(SetLayerVisible {
            layer,
            visible: false,
        });
        assert_eq!(s.backdrop_plan(), Err("The precomp layer is hidden."));
        s.execute(SetLayerVisible {
            layer,
            visible: true,
        });
        set(
            &mut s,
            layer,
            |l| l.transform.scale.id,
            Value::Vec2(DVec2::ZERO),
        );
        assert_eq!(
            s.backdrop_plan(),
            Err("The precomp layer is scaled to nothing.")
        );
    }

    #[test]
    fn a_composition_not_opened_through_a_layer_has_no_backdrop() {
        let (mut s, parent, _, _) = editor();
        s.open_comp(parent);
        assert!(s.backdrop_plan().is_err());
    }

    #[test]
    fn showing_the_backdrop_never_changes_the_document() {
        let (mut s, _, _, _) = editor();
        let rev = s.history.revision();
        let doc = s.history.current().clone();
        s.set_backdrop(true);
        let _ = s.active_backdrop();
        s.set_backdrop(false);
        assert_eq!(s.history.revision(), rev);
        assert!(std::sync::Arc::ptr_eq(&doc, s.history.current()));
        assert!(!s.history.can_redo());
    }

    #[test]
    fn layout_without_a_backdrop_is_the_plain_fit() {
        let panel = Rect::from_min_size(Pos2::new(10.0, 20.0), vec2(800.0, 400.0));
        let r = layout(panel, [200, 100], None);
        assert_eq!(
            r,
            Rect::from_center_size(panel.center(), vec2(800.0, 400.0))
        );
        let r = layout(panel, [100, 100], None);
        assert_eq!(r.size(), vec2(400.0, 400.0));
        assert_eq!(r.center(), panel.center());
    }

    #[test]
    fn layout_fits_the_child_and_the_parent_together() {
        let panel = Rect::from_min_size(Pos2::ZERO, vec2(416.0, 216.0));
        // Parent spans -50..150 by -25..75 around a 100x50 child.
        let quad = [
            DVec2::new(-50.0, -25.0),
            DVec2::new(150.0, -25.0),
            DVec2::new(150.0, 75.0),
            DVec2::new(-50.0, 75.0),
        ];
        let r = layout(panel, [100, 50], Some(&quad));
        // 200x100 of content in (416-16)x(216-16): scale 2.
        assert_eq!(r.size(), vec2(200.0, 100.0));
        // The child is centered, as the parent around it is.
        assert!((r.center() - panel.center()).length() < 1e-3);
        // Mapping the quad through the layout lands inside the panel.
        for q in quad {
            let at = r.min + vec2(q.x as f32, q.y as f32) * 2.0;
            assert!(panel.contains(at), "{at:?}");
        }
    }

    #[test]
    fn the_drawn_mapping_is_what_picking_and_drops_use() {
        // `drops::view_to_comp` with the laid-out rect as the panel gives the
        // child pixel under a point, so clicks and drops stay right while
        // the backdrop shows.
        let panel = Rect::from_min_size(Pos2::ZERO, vec2(416.0, 216.0));
        let quad = [
            DVec2::new(-50.0, -25.0),
            DVec2::new(150.0, -25.0),
            DVec2::new(150.0, 75.0),
            DVec2::new(-50.0, 75.0),
        ];
        let r = layout(panel, [100, 50], Some(&quad));
        let at = r.min + vec2(40.0, 20.0) * 2.0;
        let p = crate::drops::view_to_comp(r, [100, 50], at).expect("point");
        assert!((p - DVec2::new(40.0, 20.0)).length() < 1e-3, "{p}");
    }
}
