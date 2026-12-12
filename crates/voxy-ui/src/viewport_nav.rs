//! Viewport navigation (`docs/design-ux.md` §8.4): zoom with the scroll wheel
//! or the magnification menu, Space (or middle button) plus drag to pan, a
//! safe-area overlay and a pixel grid.
//!
//! All of it is view state: nothing here is saved in a project, goes through
//! the history or changes what renders (a zoomed viewport just renders the
//! composition at the resolution it is shown at, never above full size, see
//! [`crate::viewport::preview_scale`]). The decisions are plain functions
//! over numbers (unit tested without a window); the widgets only draw and
//! read the pointer.
//!
//! "100%" means one composition pixel per physical screen pixel, so the zoom
//! is stored in physical pixels and divided by the display's
//! pixels-per-point only when drawing.

use egui::{Color32, Id, Key, Pos2, Rect, Sense, Stroke, Ui, Vec2, pos2, vec2};

use crate::actions::Action;
use crate::state::EditorState;

/// Menu entries (Composition > Viewport).
pub const VIEW_MENU: [Action; 6] = [
    Action::ViewFit,
    Action::ViewZoomIn,
    Action::ViewZoomOut,
    Action::ViewZoom100,
    Action::ViewToggleSafeAreas,
    Action::ViewToggleGrid,
];

/// Zoom steps of the magnification menu and of the zoom in / out keys.
pub const PRESETS: [f32; 9] = [0.0625, 0.125, 0.25, 0.5, 1.0, 2.0, 4.0, 8.0, 16.0];
pub const MIN_ZOOM: f32 = 0.02;
pub const MAX_ZOOM: f32 = 32.0;

/// How much of the picture must stay on screen when panning, in points.
const KEEP_VISIBLE: f32 = 48.0;

/// The magnification the viewport shows at.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Zoom {
    /// The whole composition fits the panel.
    Fit,
    /// A fixed magnification: composition pixels per physical screen pixel
    /// (1.0 is 100%).
    Scale(f32),
}

/// View state of the viewport (never saved, never in the history).
#[derive(Debug, Clone, PartialEq)]
pub struct ViewNav {
    pub zoom: Zoom,
    /// Offset of the picture's centre from the panel's centre, in points.
    pub pan: Vec2,
    pub safe_areas: bool,
    pub grid: bool,
    /// A bare Space press over the viewport is held back until release, in
    /// case it turns into a pan (see [`space_gate`]).
    pub space_held: bool,
    /// The pointer is over the viewport panel (set while drawing it).
    pub hovered: bool,
    /// A pan happened since Space went down.
    pub panned: bool,
    /// The zoom at which the composition fitted the panel when last drawn,
    /// for the zoom keys.
    pub last_fit: f32,
}

impl Default for ViewNav {
    fn default() -> Self {
        ViewNav {
            zoom: Zoom::Fit,
            pan: Vec2::ZERO,
            safe_areas: false,
            grid: false,
            space_held: false,
            hovered: false,
            panned: false,
            last_fit: 1.0,
        }
    }
}

impl ViewNav {
    /// The zoom to draw at, given the zoom that makes the composition fit.
    pub fn effective(&self, fit: f32) -> f32 {
        match self.zoom {
            Zoom::Fit => fit,
            Zoom::Scale(s) => s,
        }
    }

    /// Back to "fit the panel".
    pub fn fit(&mut self) {
        self.zoom = Zoom::Fit;
        self.pan = Vec2::ZERO;
    }

    /// A fixed magnification, centred.
    pub fn set_scale(&mut self, scale: f32) {
        self.zoom = Zoom::Scale(scale.clamp(MIN_ZOOM, MAX_ZOOM));
        self.pan = Vec2::ZERO;
    }
}

/// The zoom (physical pixels per composition pixel) at which a `comp` sized
/// composition fits `panel` points on a display with `ppp` pixels per point.
pub fn fit_zoom(comp: (u32, u32), panel: Vec2, ppp: f32) -> f32 {
    if comp.0 == 0 || comp.1 == 0 {
        return 1.0;
    }
    let s = (panel.x / comp.0 as f32).min(panel.y / comp.1 as f32) * ppp;
    if s.is_finite() && s > 0.0 {
        s.clamp(MIN_ZOOM, MAX_ZOOM)
    } else {
        1.0
    }
}

/// The next preset above (`up`) or below `current`, staying at the end of
/// the list when there is none.
pub fn step_zoom(current: f32, up: bool) -> f32 {
    let eps = 1e-3;
    if up {
        PRESETS
            .into_iter()
            .find(|p| *p > current * (1.0 + eps))
            .unwrap_or(PRESETS[PRESETS.len() - 1])
    } else {
        PRESETS
            .into_iter()
            .rev()
            .find(|p| *p < current * (1.0 - eps))
            .unwrap_or(PRESETS[0])
    }
}

/// The multiplier for a scroll of `scroll_y` points (positive scrolls up and
/// zooms in), about 10% per wheel notch.
pub fn scroll_factor(scroll_y: f32) -> f32 {
    (scroll_y * 0.002).clamp(-1.0, 1.0).exp()
}

/// The pan that keeps the picture point under `anchor` (a position relative
/// to the panel's centre, in points) fixed when the scale in points per
/// composition pixel goes from `old` to `new`.
pub fn zoom_about(pan: Vec2, anchor: Vec2, old: f32, new: f32) -> Vec2 {
    if old <= 0.0 || !old.is_finite() || !new.is_finite() {
        return pan;
    }
    anchor - (anchor - pan) * (new / old)
}

/// `pan` limited so at least [`KEEP_VISIBLE`] points of a picture of
/// `picture` points still overlap a panel of `panel` points.
pub fn clamp_pan(pan: Vec2, picture: Vec2, panel: Vec2) -> Vec2 {
    let limit = |pic: f32, pnl: f32| {
        let keep = KEEP_VISIBLE.min(pic).min(pnl).max(0.0);
        (pic + pnl) / 2.0 - keep
    };
    let (lx, ly) = (limit(picture.x, panel.x), limit(picture.y, panel.y));
    vec2(pan.x.clamp(-lx, lx), pan.y.clamp(-ly, ly))
}

/// A rect scaled about its centre (the safe-area guides: 90% for action
/// safe, 80% for title safe).
pub fn scaled_about_centre(rect: Rect, fraction: f32) -> Rect {
    Rect::from_center_size(rect.center(), rect.size() * fraction)
}

/// The rect to hand the drop code (which fits a composition into the rect
/// it is given, centred) so it maps the pointer onto `picture`. In Fit mode
/// this is `panel` itself, so drops in the letterbox bars keep working;
/// zoomed or panned it is the picture plus the room the panel has along the
/// axis the picture does not fill.
pub fn drop_panel(picture: Rect, panel: Rect) -> Rect {
    let (pw, ph) = (picture.width().max(1e-3), picture.height().max(1e-3));
    let width_limited = pw / panel.width().max(1e-3) >= ph / panel.height().max(1e-3);
    let size = if width_limited {
        vec2(pw, panel.height().max(ph))
    } else {
        vec2(panel.width().max(pw), ph)
    };
    Rect::from_center_size(picture.center(), size)
}

/// The grid spacing in composition pixels: the smallest "nice" step that is
/// at least `min_points` apart on screen at `points_per_px`.
pub fn grid_step(points_per_px: f32, min_points: f32) -> u32 {
    const STEPS: [u32; 13] = [1, 2, 5, 10, 20, 50, 100, 200, 500, 1000, 2000, 5000, 10_000];
    let want = min_points / points_per_px.max(1e-6);
    STEPS
        .into_iter()
        .find(|s| *s as f32 >= want)
        .unwrap_or(10_000)
}

/// Grid line positions along an axis `len` composition pixels long, every
/// `step` pixels, including both edges.
pub fn grid_lines(len: u32, step: u32) -> Vec<u32> {
    let step = step.max(1);
    let mut out: Vec<u32> = (0..=len / step).map(|i| i * step).collect();
    if out.last() != Some(&len) {
        out.push(len);
    }
    out
}

/// What to do about a bare Space press over the viewport. Space is
/// play/pause, but Space plus drag pans, so the play/pause is held back until
/// Space comes up and only runs if nothing was panned.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Gate {
    /// Nothing to do this frame.
    Wait,
    /// Space was released without a pan: run play/pause now.
    Fire,
    /// Space was released after a pan: drop the press.
    Drop,
}

/// One frame of the Space gate: `held` is whether a press is being held
/// back, `down` whether Space is still down, `panned` whether a pan happened.
pub fn space_gate(held: bool, down: bool, panned: bool) -> Gate {
    match (held, down) {
        (true, false) if panned => Gate::Drop,
        (true, false) => Gate::Fire,
        _ => Gate::Wait,
    }
}

// ---------------------------------------------------------------------------
// Editor state glue
// ---------------------------------------------------------------------------

impl EditorState {
    /// Runs one of the viewport view actions.
    pub(crate) fn perform_viewport_nav(&mut self, action: Action, fit: f32) {
        let current = self.view.effective(fit);
        match action {
            Action::ViewFit => self.view.fit(),
            Action::ViewZoomIn => self.view.set_scale(step_zoom(current, true)),
            Action::ViewZoomOut => self.view.set_scale(step_zoom(current, false)),
            Action::ViewZoom100 => self.view.set_scale(1.0),
            Action::ViewToggleSafeAreas => self.view.safe_areas = !self.view.safe_areas,
            Action::ViewToggleGrid => self.view.grid = !self.view.grid,
            _ => {}
        }
    }

    /// Runs a view action from a shortcut or menu, stepping from the
    /// magnification the viewport last drew at.
    pub(crate) fn perform_view_action(&mut self, action: Action) {
        let fit = self.view.last_fit;
        self.perform_viewport_nav(action, fit);
    }
}

// ---------------------------------------------------------------------------
// Widgets
// ---------------------------------------------------------------------------

/// The viewport's header strip: magnification menu and the overlay toggles.
/// `fit` is the zoom at which the composition fits the panel.
pub fn toolbar(ui: &mut Ui, state: &mut EditorState, fit: f32) {
    ui.horizontal(|ui| {
        let shown = state.view.effective(fit);
        let label = match state.view.zoom {
            Zoom::Fit => format!("Fit ({})", percent(shown)),
            Zoom::Scale(s) => percent(s),
        };
        egui::ComboBox::from_id_salt("voxy-viewport-zoom")
            .selected_text(label)
            .width(96.0)
            .show_ui(ui, |ui| {
                if ui
                    .selectable_label(state.view.zoom == Zoom::Fit, "Fit")
                    .clicked()
                {
                    state.view.fit();
                }
                for p in PRESETS {
                    let on = state.view.zoom == Zoom::Scale(p);
                    if ui.selectable_label(on, percent(p)).clicked() {
                        state.view.set_scale(p);
                    }
                }
            })
            .response
            .on_hover_text(
                "Magnification. Scroll over the picture to zoom, hold Space and drag to pan.",
            );
        for (action, text, on) in [
            (Action::ViewToggleSafeAreas, "Safe", state.view.safe_areas),
            (Action::ViewToggleGrid, "Grid", state.view.grid),
        ] {
            let tip = match state.keymap.bindings(action).first() {
                Some(k) => format!("{} ({})", action.label(), ui.ctx().format_shortcut(k)),
                None => action.label().to_owned(),
            };
            if ui
                .add(egui::Button::new(text).small().selected(on))
                .on_hover_text(tip)
                .clicked()
            {
                state.perform_viewport_nav(action, fit);
            }
        }
    });
}

/// "100%", "12.5%", "6.25%".
pub fn percent(zoom: f32) -> String {
    let p = f64::from(zoom) * 100.0;
    let text = format!("{p:.2}");
    let text = text.trim_end_matches('0').trim_end_matches('.');
    format!("{text}%")
}

/// Reads the pointer for this frame and updates the zoom and pan. Returns
/// the picture's rect inside `panel` (points) for drawing and for the layers
/// on top (handles, split divider). `size` is the composition's pixel size.
pub fn place(
    ui: &Ui,
    state: &mut EditorState,
    panel: Rect,
    size: (u32, u32),
    fit: f32,
    ppp: f32,
) -> Rect {
    let to_points = |zoom: f32| zoom / ppp;
    let comp = vec2(size.0 as f32, size.1 as f32);
    let centre = panel.center();
    let hover = ui
        .input(|i| i.pointer.hover_pos())
        .filter(|p| panel.contains(*p));
    state.view.hovered = hover.is_some();

    // Scroll or Ctrl+scroll (pinch) zooms about the pointer.
    if let Some(p) = hover {
        let (zoom_delta, scroll) = ui.input(|i| (i.zoom_delta(), i.smooth_scroll_delta.y));
        let factor = zoom_delta * scroll_factor(scroll);
        if (factor - 1.0).abs() > 1e-4 {
            let old = state.view.effective(fit);
            let new = (old * factor).clamp(MIN_ZOOM, MAX_ZOOM);
            state.view.pan = zoom_about(state.view.pan, p - centre, to_points(old), to_points(new));
            state.view.zoom = Zoom::Scale(new);
        }
    }
    let scale = to_points(state.view.effective(fit));
    let picture = comp * scale;
    if state.view.zoom == Zoom::Fit {
        state.view.pan = Vec2::ZERO;
    } else {
        state.view.pan = clamp_pan(state.view.pan, picture, panel.size());
    }
    state.view.last_fit = fit;
    Rect::from_center_size(centre + state.view.pan, picture)
}

/// Space (or the middle button) plus drag pans the picture. Call after the
/// layers on top have been added, so this takes the drag from them while
/// panning; it adds nothing the rest of the time.
pub fn pan_input(ui: &mut Ui, state: &mut EditorState, panel: Rect, picture: Rect) {
    let (space, middle) = ui.input(|i| (i.key_down(Key::Space), i.pointer.middle_down()));
    if !(space || middle) || !state.view.hovered {
        return;
    }
    let response = ui
        .interact(panel, Id::new("voxy-viewport-pan"), Sense::click_and_drag())
        .on_hover_cursor(egui::CursorIcon::Grab);
    if response.dragged() {
        ui.ctx().set_cursor_icon(egui::CursorIcon::Grabbing);
        let delta = response.drag_delta();
        if delta != Vec2::ZERO {
            state.view.pan += delta;
            state.view.pan = clamp_pan(state.view.pan, picture.size(), panel.size());
            if state.view.zoom == Zoom::Fit {
                // Dragging a fitted picture keeps its size but frees it.
                state.view.zoom = Zoom::Scale(state.view.last_fit);
            }
            state.view.panned = true;
        }
    }
}

/// Draws the safe-area guides and the grid over the picture at `picture`
/// (points); `size` is the composition's pixel size, `clip` the panel.
pub fn overlays(ui: &Ui, state: &EditorState, picture: Rect, size: (u32, u32), clip: Rect) {
    let painter = ui.painter_at(clip);
    if state.view.grid {
        let per_px = picture.width() / size.0.max(1) as f32;
        let step = grid_step(per_px, 24.0);
        let line = Stroke::new(1.0, Color32::from_white_alpha(46));
        for x in grid_lines(size.0, step) {
            let sx = picture.left() + x as f32 * per_px;
            painter.vline(sx, picture.y_range(), line);
        }
        for y in grid_lines(size.1, step) {
            let sy = picture.top() + y as f32 * per_px;
            painter.hline(picture.x_range(), sy, line);
        }
    }
    if state.view.safe_areas {
        let line = Stroke::new(1.0, Color32::from_rgb(255, 210, 60));
        for fraction in [0.9, 0.8] {
            painter.rect_stroke(
                scaled_about_centre(picture, fraction),
                0.0,
                line,
                egui::StrokeKind::Middle,
            );
        }
        let c: Pos2 = picture.center();
        let arm = 6.0;
        painter.line_segment([pos2(c.x - arm, c.y), pos2(c.x + arm, c.y)], line);
        painter.line_segment([pos2(c.x, c.y - arm), pos2(c.x, c.y + arm)], line);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fit_zoom_is_in_physical_pixels() {
        // 960x540 comp in a 480x270 panel: half size in points; at 2 ppp
        // that is 100% physical.
        assert!((fit_zoom((960, 540), vec2(480.0, 270.0), 2.0) - 1.0).abs() < 1e-6);
        assert!((fit_zoom((1920, 1080), vec2(960.0, 1000.0), 1.0) - 0.5).abs() < 1e-6);
        // Degenerate input stays usable.
        assert_eq!(fit_zoom((0, 10), vec2(100.0, 100.0), 1.0), 1.0);
        assert_eq!(
            fit_zoom((10, 10), vec2(0.0, 100.0), 1.0),
            1.0,
            "a collapsed panel"
        );
        assert_eq!(fit_zoom((100_000, 10), vec2(10.0, 10.0), 1.0), MIN_ZOOM);
    }

    #[test]
    fn zoom_steps_walk_the_presets_from_anywhere() {
        assert_eq!(step_zoom(1.0, true), 2.0);
        assert_eq!(step_zoom(1.0, false), 0.5);
        assert_eq!(step_zoom(0.37, true), 0.5);
        assert_eq!(step_zoom(0.37, false), 0.25);
        assert_eq!(step_zoom(16.0, true), 16.0, "stays at the top");
        assert_eq!(step_zoom(0.0625, false), 0.0625, "stays at the bottom");
        assert_eq!(step_zoom(0.0001, false), 0.0625);
    }

    #[test]
    fn scroll_zooms_about_a_tenth_per_notch_and_is_symmetric() {
        assert_eq!(scroll_factor(0.0), 1.0);
        let notch = scroll_factor(50.0);
        assert!(notch > 1.09 && notch < 1.12, "{notch}");
        assert!((scroll_factor(-50.0) * notch - 1.0).abs() < 1e-6);
        assert!(scroll_factor(1e9).is_finite());
    }

    #[test]
    fn zooming_keeps_the_point_under_the_pointer_fixed() {
        let pan = vec2(10.0, -5.0);
        let anchor = vec2(40.0, 25.0);
        let (old, new) = (0.5, 1.5);
        // The picture point under the anchor before and after.
        let before = (anchor - pan) / old;
        let after_pan = zoom_about(pan, anchor, old, new);
        let after = (anchor - after_pan) / new;
        assert!((before - after).length() < 1e-4);
        // Zooming about the centre of a centred picture changes nothing.
        assert_eq!(zoom_about(Vec2::ZERO, Vec2::ZERO, 1.0, 4.0), Vec2::ZERO);
        // Bad scales leave the pan alone.
        assert_eq!(zoom_about(pan, anchor, 0.0, 1.0), pan);
    }

    #[test]
    fn panning_cannot_lose_the_picture() {
        let panel = vec2(400.0, 300.0);
        let picture = vec2(1000.0, 800.0);
        let far = clamp_pan(vec2(5000.0, -5000.0), picture, panel);
        // 48 points of the picture stay inside the panel.
        assert_eq!(
            far,
            vec2(
                (1000.0 + 400.0) / 2.0 - 48.0,
                -((800.0 + 300.0) / 2.0 - 48.0)
            )
        );
        assert_eq!(clamp_pan(vec2(3.0, 4.0), picture, panel), vec2(3.0, 4.0));
        // A tiny picture still keeps itself fully visible.
        let tiny = clamp_pan(vec2(900.0, 0.0), vec2(20.0, 20.0), panel);
        assert_eq!(tiny.x, (20.0 + 400.0) / 2.0 - 20.0);
    }

    #[test]
    fn safe_area_guides_scale_about_the_centre() {
        let r = Rect::from_min_size(pos2(10.0, 20.0), vec2(200.0, 100.0));
        let a = scaled_about_centre(r, 0.9);
        assert_eq!(a.center(), r.center());
        assert!((a.width() - 180.0).abs() < 1e-4 && (a.height() - 90.0).abs() < 1e-4);
        assert!((scaled_about_centre(r, 0.8).width() - 160.0).abs() < 1e-4);
    }

    #[test]
    fn drops_map_onto_the_picture_through_the_fitted_rect() {
        let fitted = |panel: Rect, comp: [u32; 2]| {
            let (w, h) = (comp[0] as f32, comp[1] as f32);
            let scale = (panel.width() / w).min(panel.height() / h);
            Rect::from_center_size(panel.center(), vec2(w, h) * scale)
        };
        let panel = Rect::from_min_size(pos2(0.0, 0.0), vec2(400.0, 300.0));
        // Fit: the picture is centred and the drop rect is the panel itself.
        let comp = [200, 100];
        let picture = fitted(panel, comp);
        assert_eq!(drop_panel(picture, panel), panel);
        // Zoomed in and panned (picture wider than the panel): fitting the
        // composition into the drop rect gives the picture back.
        let big = Rect::from_center_size(pos2(120.0, 90.0), vec2(1000.0, 500.0));
        let dp = drop_panel(big, panel);
        let back = fitted(dp, comp);
        assert!((back.min - big.min).length() < 1e-3 && (back.max - big.max).length() < 1e-3);
        // Zoomed out (a small picture): same.
        let small = Rect::from_center_size(pos2(220.0, 100.0), vec2(80.0, 40.0));
        let back = fitted(drop_panel(small, panel), comp);
        assert!((back.min - small.min).length() < 1e-3 && (back.max - small.max).length() < 1e-3);
    }

    #[test]
    fn the_grid_thins_out_as_you_zoom_out() {
        assert_eq!(
            grid_step(1.0, 24.0),
            50,
            "24 points need a 50 px step at 100%"
        );
        assert_eq!(grid_step(8.0, 24.0), 5);
        assert_eq!(grid_step(0.1, 24.0), 500);
        assert_eq!(grid_step(0.0, 24.0), 10_000, "no division by zero");
        assert_eq!(grid_lines(100, 50), vec![0, 50, 100]);
        assert_eq!(
            grid_lines(120, 50),
            vec![0, 50, 100, 120],
            "the edge is a line"
        );
        assert_eq!(grid_lines(0, 10), vec![0]);
        // A huge composition at a fine step is bounded by the step choice.
        assert!(grid_lines(8192, grid_step(0.05, 24.0)).len() < 50);
    }

    #[test]
    fn space_press_waits_for_release_and_pans_cancel_it() {
        assert_eq!(space_gate(false, false, false), Gate::Wait);
        assert_eq!(space_gate(true, true, false), Gate::Wait, "still down");
        assert_eq!(space_gate(true, false, false), Gate::Fire, "tap plays");
        assert_eq!(space_gate(true, false, true), Gate::Drop, "pan does not");
        assert_eq!(space_gate(false, true, true), Gate::Wait);
    }

    #[test]
    fn percent_labels() {
        assert_eq!(percent(1.0), "100%");
        assert_eq!(percent(0.5), "50%");
        assert_eq!(percent(0.125), "12.5%");
        assert_eq!(percent(0.0625), "6.25%");
        assert_eq!(percent(16.0), "1600%");
    }

    #[test]
    fn view_actions_change_only_view_state() {
        use voxy_core::Document;
        let mut s = EditorState::new(Document::empty("t"));
        let before = s.history.current().clone();
        s.perform_viewport_nav(Action::ViewZoomIn, 0.4);
        assert_eq!(s.view.zoom, Zoom::Scale(0.5), "steps up from the fit zoom");
        s.perform_viewport_nav(Action::ViewZoomIn, 0.4);
        assert_eq!(s.view.zoom, Zoom::Scale(1.0));
        s.perform_viewport_nav(Action::ViewZoomOut, 0.4);
        assert_eq!(s.view.zoom, Zoom::Scale(0.5));
        s.perform_viewport_nav(Action::ViewZoom100, 0.4);
        assert_eq!(s.view.zoom, Zoom::Scale(1.0));
        s.view.pan = vec2(30.0, 30.0);
        s.perform_viewport_nav(Action::ViewFit, 0.4);
        assert_eq!((s.view.zoom, s.view.pan), (Zoom::Fit, Vec2::ZERO));
        s.perform_viewport_nav(Action::ViewToggleGrid, 0.4);
        s.perform_viewport_nav(Action::ViewToggleSafeAreas, 0.4);
        assert!(s.view.grid && s.view.safe_areas);
        s.perform_viewport_nav(Action::ViewToggleGrid, 0.4);
        assert!(!s.view.grid);
        assert_eq!(*s.history.current(), before, "nothing reaches the document");
        assert!(!s.history.can_undo());
    }

    #[test]
    fn default_keys_do_not_clash() {
        let km = crate::actions::Keymap::default();
        assert!(km.conflicts().is_empty(), "{:?}", km.conflicts());
        for a in VIEW_MENU {
            assert!(Action::ALL.contains(&a));
            assert!(a.id().starts_with("view."), "{a:?}");
        }
    }
}
