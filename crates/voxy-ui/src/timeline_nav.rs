//! After-Effects-style timeline navigation (`docs/design-ux.md` §8.2): the
//! J/K/L shuttle, End, layer start/end keys, moving or trimming a layer edge
//! to the playhead, the work-area bar, the editable current-time field and
//! the zoom slider.
//!
//! Everything that decides something is a plain function over times and
//! frames (unit tested without a window); the `EditorState` methods only glue
//! those to the history, and the widgets only draw and read the pointer. The
//! work area is the composition's own `work_area` (format 0.4.0), so nothing
//! here changes the project format. Every edit goes through a command
//! (`SetWorkArea`, `SetLayerTiming`), so it is undoable; the shuttle, the time
//! field and the zoom slider are view state and never reach the history.

use egui::{Color32, Id, Key, Rect, Sense, Stroke, TextEdit, Ui, pos2, vec2};
use voxy_core::command::{SetLayerTiming, SetWorkArea};
use voxy_core::{FrameRate, Layer, Time, WorkArea, timecode};

use crate::actions::Action;
use crate::state::EditorState;
use crate::theme::ACCENT;

/// Menu entries (Composition ▸ Playback and Work Area).
pub const PLAYBACK_MENU: [Action; 8] = [
    Action::TransportPlayPause,
    Action::TransportPlayBackward,
    Action::TransportPlayForward,
    Action::TransportStop,
    Action::TransportStart,
    Action::TransportEnd,
    Action::TimelineWorkAreaStart,
    Action::TimelineWorkAreaEnd,
];

/// Menu entries (Layer ▸ Time).
pub const LAYER_TIME_MENU: [Action; 6] = [
    Action::TimelineGoToLayerIn,
    Action::TimelineGoToLayerOut,
    Action::TimelineSlideIn,
    Action::TimelineSlideOut,
    Action::TimelineTrimIn,
    Action::TimelineTrimOut,
];

// ---------------------------------------------------------------------------
// J / K / L shuttle
// ---------------------------------------------------------------------------

/// The fastest shuttle, as a multiple of normal speed.
const MAX_SPEED: i32 = 8;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ShuttleKey {
    Backward,
    Stop,
    Forward,
}

/// The speed after a J, K or L press while the playhead is moving at
/// `current` (a multiple of normal speed; negative runs backward, 0 is
/// stopped). Pressing the same direction again doubles the speed up to 8x;
/// the opposite direction starts at 1x the other way; K stops.
pub fn shuttle_next(current: i32, key: ShuttleKey) -> i32 {
    match key {
        ShuttleKey::Stop => 0,
        ShuttleKey::Forward if current <= 0 => 1,
        ShuttleKey::Forward => (current * 2).min(MAX_SPEED),
        ShuttleKey::Backward if current >= 0 => -1,
        ShuttleKey::Backward => (current * 2).max(-MAX_SPEED),
    }
}

/// A playhead driven by the shuttle at speeds the audio engine cannot play
/// (anything but 1x forward, which uses the normal transport). The speed
/// is held here; whole frames are handed out as time passes and the
/// remainder carries to the next UI frame.
#[derive(Debug, Default, Clone, Copy)]
pub struct Shuttle {
    speed: i32,
    carry: f64,
}

impl Shuttle {
    pub fn is_running(&self) -> bool {
        self.speed != 0
    }

    pub fn speed(&self) -> i32 {
        self.speed
    }

    fn set(&mut self, speed: i32) {
        self.speed = speed;
        self.carry = 0.0;
    }

    /// Whole frames to move after `dt` seconds at `fps`; negative runs
    /// backward. Zero when stopped.
    pub fn advance(&mut self, dt: f64, fps: f64) -> i64 {
        if self.speed == 0 || !dt.is_finite() || dt <= 0.0 {
            return 0;
        }
        self.carry += f64::from(self.speed) * fps * dt;
        let whole = self.carry.trunc();
        self.carry -= whole;
        whole as i64
    }
}

/// The frame range playback and the shuttle loop over: `[first, end)` in
/// frames, at least one frame long.
pub fn loop_frames(work: WorkArea, rate: FrameRate) -> (i64, i64) {
    let first = rate.time_to_frame(work.start).max(0);
    let end = rate.time_to_frame(work.end).max(first + 1);
    (first, end)
}

/// Moves `frame` by `delta`. Crossing the end of `[first, end)` wraps to its
/// start and crossing the start wraps to its end (the shuttle loops like
/// playback); a playhead outside the range just stays between `0` and
/// `last` (the last frame of the composition).
pub fn shuttle_step(frame: i64, delta: i64, (first, end): (i64, i64), last: i64) -> i64 {
    let len = (end - first).max(1);
    let new = frame + delta;
    if delta > 0 && frame < end && new >= end {
        first + (new - end).rem_euclid(len)
    } else if delta < 0 && frame >= first && new < first {
        end - 1 - (first - 1 - new).rem_euclid(len)
    } else {
        new.clamp(0, last.max(0))
    }
}

// ---------------------------------------------------------------------------
// Layer edges
// ---------------------------------------------------------------------------

/// Which layer edge, and what to do with it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LayerEdit {
    /// Slide the whole layer so its first frame is the playhead.
    SlideIn,
    /// Slide the whole layer so its last frame is the playhead.
    SlideOut,
    /// Cut the start of the layer at the playhead; the source stays put.
    TrimIn,
    /// Cut the end of the layer after the playhead's frame.
    TrimOut,
}

/// A layer's timing: `(in_point, out_point, start_offset)`.
pub type Timing = (Time, Time, Time);

/// The timing after `edit` with the playhead at `playhead`, one frame
/// being `one` long. The out-point is exclusive, so the last frame shown is
/// `out_point - one`. A trim never leaves less than one frame.
pub fn edit_timing((i, o, s): Timing, edit: LayerEdit, playhead: Time, one: Time) -> Timing {
    match edit {
        LayerEdit::SlideIn => (playhead, playhead + (o - i), s),
        LayerEdit::SlideOut => {
            let out = playhead + one;
            (out - (o - i), out, s)
        }
        LayerEdit::TrimIn => {
            let ni = playhead.min(o - one);
            (ni, o, s + (ni - i))
        }
        LayerEdit::TrimOut => (i, (playhead + one).max(i + one), s),
    }
}

/// The time to go to for a layer's first (`out == false`) or last frame,
/// kept inside the composition.
pub fn layer_edge_time(layer: &Layer, out: bool, rate: FrameRate, duration: Time) -> Time {
    let last = (rate.time_to_frame(duration) - 1).max(0);
    let frame = if out {
        rate.time_to_frame(layer.out_point) - 1
    } else {
        rate.time_to_frame(layer.in_point)
    };
    rate.frame_to_time(frame.clamp(0, last))
}

// ---------------------------------------------------------------------------
// Work area
// ---------------------------------------------------------------------------

/// `None` when `area` is the whole composition (the same thing, and a
/// project without one stays free of the field).
pub fn normalize_work(area: WorkArea, duration: Time) -> Option<WorkArea> {
    (area.start > Time::ZERO || area.end < duration).then_some(area)
}

/// The work area after B (start at the playhead): the playhead's frame
/// becomes the first frame; the end moves out of the way if it is not after it.
pub fn work_start_at(current: WorkArea, playhead: Time, duration: Time, one: Time) -> WorkArea {
    let start = playhead.clamp(Time::ZERO, (duration - one).max(Time::ZERO));
    let end = if current.end > start {
        current.end
    } else {
        duration
    };
    WorkArea { start, end }
}

/// The work area after N (end at the playhead): the playhead's frame becomes
/// the last frame; the start moves out of the way if it is not before it.
pub fn work_end_at(current: WorkArea, playhead: Time, duration: Time, one: Time) -> WorkArea {
    let end = (playhead + one).clamp(one.min(duration), duration);
    let start = if current.start < end {
        current.start
    } else {
        Time::ZERO
    };
    WorkArea { start, end }
}

/// Which part of the bar a drag holds.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WorkEdge {
    Start,
    End,
    /// The whole bar: both ends move together.
    Body,
}

/// The work area after dragging `edge` by `delta` from `orig`, one frame
/// being `one`. Stays inside the composition and at least one frame long;
/// the body keeps its length.
pub fn drag_work_area(
    orig: WorkArea,
    edge: WorkEdge,
    delta: Time,
    duration: Time,
    one: Time,
) -> WorkArea {
    match edge {
        WorkEdge::Start => WorkArea {
            start: (orig.start + delta).clamp(Time::ZERO, (orig.end - one).max(Time::ZERO)),
            end: orig.end,
        },
        WorkEdge::End => WorkArea {
            start: orig.start,
            end: (orig.end + delta).clamp((orig.start + one).min(duration), duration),
        },
        WorkEdge::Body => {
            let len = orig.end - orig.start;
            let start = (orig.start + delta).clamp(Time::ZERO, (duration - len).max(Time::ZERO));
            WorkArea {
                start,
                end: start + len,
            }
        }
    }
}

// ---------------------------------------------------------------------------
// Time field and zoom slider
// ---------------------------------------------------------------------------

/// Reads the text of the current-time field: a timecode or a bare number
/// (see `voxy_core::timecode::parse`), as shown with the composition's start
/// timecode and drop-frame setting. The result is a time inside the
/// composition (clamped to its first and last frame).
pub fn parse_time_field(
    text: &str,
    rate: FrameRate,
    start: Time,
    drop: bool,
    duration: Time,
) -> Result<Time, String> {
    let shown = timecode::parse(text, rate, drop).map_err(|e| e.to_string())?;
    let last = (rate.time_to_frame(duration) - 1).max(0);
    let frame = (shown - rate.time_to_frame(start)).clamp(0, last);
    Ok(rate.frame_to_time(frame))
}

const MIN_PPS: f64 = 2.0;
const MAX_PPS: f64 = 20_000.0;

/// Pixels per second to slider position (0 to 1, logarithmic).
pub fn zoom_to_slider(pps: f64) -> f64 {
    (pps.clamp(MIN_PPS, MAX_PPS) / MIN_PPS).ln() / (MAX_PPS / MIN_PPS).ln()
}

/// Slider position (0 to 1) to pixels per second.
pub fn slider_to_zoom(v: f64) -> f64 {
    MIN_PPS * (MAX_PPS / MIN_PPS).powf(v.clamp(0.0, 1.0))
}

/// The scroll (seconds at the left edge) that keeps the middle of a
/// `visible_px` wide timeline where it is when zooming from `old` to `new`
/// pixels per second.
pub fn zoom_scroll(scroll: f64, old: f64, new: f64, visible_px: f64) -> f64 {
    let centre = scroll + visible_px / 2.0 / old;
    (centre - visible_px / 2.0 / new).max(0.0)
}

/// View state of this module (never saved, never in the history).
#[derive(Debug, Default)]
pub struct NavState {
    pub shuttle: Shuttle,
    /// The text being typed in the current-time field.
    time_edit: Option<String>,
    /// The work-area bar drag in progress: part held, area and pointer x at
    /// the start.
    work_drag: Option<(WorkEdge, WorkArea, f32)>,
}

// ---------------------------------------------------------------------------
// Editor state glue
// ---------------------------------------------------------------------------

impl EditorState {
    /// Stops a running shuttle; returns whether there was one.
    pub(crate) fn shuttle_stop(&mut self) -> bool {
        let was = self.nav.shuttle.is_running();
        self.nav.shuttle.set(0);
        was
    }

    /// Runs one J, K or L press.
    fn shuttle_press(&mut self, key: ShuttleKey) {
        let rate = self.comp().map_or(FrameRate::FPS_30, |c| c.frame_rate);
        let current = if self.nav.shuttle.is_running() {
            self.nav.shuttle.speed()
        } else {
            i32::from(self.transport.is_playing())
        };
        let next = shuttle_next(current, key);
        // Stop whatever is running; 1x forward is the normal playback.
        if let Some(t) = self.transport.pause(rate) {
            self.time = t;
        }
        self.nav.shuttle.set(0);
        match next {
            0 => {}
            1 => self.transport.play(self.time, rate),
            other => self.nav.shuttle.set(other),
        }
    }

    /// Moves the playhead for a running shuttle; call once per UI frame with
    /// the seconds since the last one.
    pub(crate) fn shuttle_tick(&mut self, dt: f64) {
        if !self.nav.shuttle.is_running() {
            return;
        }
        let Some(comp) = self.comp() else {
            self.nav.shuttle.set(0);
            return;
        };
        let rate = comp.frame_rate;
        let delta = self.nav.shuttle.advance(dt, rate.as_f64());
        if delta == 0 {
            return;
        }
        let last = (rate.time_to_frame(comp.duration) - 1).max(0);
        let range = loop_frames(comp.work_range(), rate);
        let frame = shuttle_step(rate.time_to_frame(self.time), delta, range, last);
        self.time = rate.frame_to_time(frame);
    }

    /// The selected layer, if any, in the open composition.
    fn selected_layer(&self) -> Option<Layer> {
        let id = self.selection?;
        Some(self.comp()?.layer(id)?.clone())
    }

    fn go_to_layer_edge(&mut self, out: bool) {
        let (Some(layer), Some(comp)) = (self.selected_layer(), self.comp()) else {
            return;
        };
        self.time = layer_edge_time(&layer, out, comp.frame_rate, comp.duration);
    }

    fn edit_layer_edge(&mut self, edit: LayerEdit) {
        let (Some(layer), Some(comp)) = (self.selected_layer(), self.comp()) else {
            return;
        };
        let one = comp.frame_rate.frame_to_time(1);
        let (in_point, out_point, start_offset) = edit_timing(
            (layer.in_point, layer.out_point, layer.start_offset),
            edit,
            self.time,
            one,
        );
        self.execute(SetLayerTiming {
            layer: layer.id,
            in_point,
            out_point,
            start_offset,
        });
    }

    /// Sets the composition's work area (`None` for the whole composition).
    fn set_work_area(&mut self, area: Option<WorkArea>) {
        if let Some(comp) = self.comp_id() {
            self.execute(SetWorkArea { comp, area });
        }
    }

    pub(crate) fn perform_timeline_nav(&mut self, action: Action) {
        let Some(comp) = self.comp() else { return };
        let one = comp.frame_rate.frame_to_time(1);
        match action {
            Action::TransportEnd => {
                let last = (comp.frame_rate.time_to_frame(comp.duration) - 1).max(0);
                self.time = comp.frame_rate.frame_to_time(last);
            }
            Action::TransportPlayBackward => self.shuttle_press(ShuttleKey::Backward),
            Action::TransportStop => self.shuttle_press(ShuttleKey::Stop),
            Action::TransportPlayForward => self.shuttle_press(ShuttleKey::Forward),
            Action::TimelineGoToLayerIn => self.go_to_layer_edge(false),
            Action::TimelineGoToLayerOut => self.go_to_layer_edge(true),
            Action::TimelineSlideIn => self.edit_layer_edge(LayerEdit::SlideIn),
            Action::TimelineSlideOut => self.edit_layer_edge(LayerEdit::SlideOut),
            Action::TimelineTrimIn => self.edit_layer_edge(LayerEdit::TrimIn),
            Action::TimelineTrimOut => self.edit_layer_edge(LayerEdit::TrimOut),
            Action::TimelineWorkAreaStart => {
                let area = work_start_at(comp.work_range(), self.time, comp.duration, one);
                self.set_work_area(normalize_work(area, comp.duration));
            }
            Action::TimelineWorkAreaEnd => {
                let area = work_end_at(comp.work_range(), self.time, comp.duration, one);
                self.set_work_area(normalize_work(area, comp.duration));
            }
            Action::TimelineWorkAreaReset => self.set_work_area(None),
            _ => {}
        }
    }
}

// ---------------------------------------------------------------------------
// Widgets
// ---------------------------------------------------------------------------

/// The current-time field: shows the playhead's timecode, and typing a
/// timecode or frame number then Enter moves the playhead there. Escape or
/// clicking away keeps the playhead where it was.
pub fn time_field(ui: &mut Ui, state: &mut EditorState) {
    let Some(comp) = state.comp() else { return };
    let shown = crate::panels::comp_timecode(&comp, state.time);
    let id = Id::new("voxy-time-field");
    let editing = ui.memory(|m| m.has_focus(id));
    let mut text = if editing {
        state.nav.time_edit.clone().unwrap_or_else(|| shown.clone())
    } else {
        shown
    };
    let response = ui
        .add(
            TextEdit::singleline(&mut text)
                .id(id)
                .desired_width(96.0)
                .font(egui::TextStyle::Monospace),
        )
        .on_hover_text("Current time. Type a timecode or a frame number and press Enter.");
    if response.changed() {
        state.nav.time_edit = Some(text.clone());
    }
    if response.lost_focus() {
        if ui.input(|i| i.key_pressed(Key::Enter)) {
            match parse_time_field(
                &text,
                comp.frame_rate,
                comp.start_offset,
                comp.drop_frame,
                comp.duration,
            ) {
                Ok(t) => state.time = t,
                Err(e) => state.error(format!("Could not read that time: {e}")),
            }
        }
        state.nav.time_edit = None;
    }
}

/// The zoom slider; returns the new pixels per second when it moved.
pub fn zoom_slider(ui: &mut Ui, pps: f64) -> Option<f64> {
    let mut v = zoom_to_slider(pps);
    let response = ui
        .add(
            egui::Slider::new(&mut v, 0.0..=1.0)
                .show_value(false)
                .smart_aim(false),
        )
        .on_hover_text("Timeline zoom");
    response.changed().then(|| slider_to_zoom(v))
}

/// The work-area bar along the top of the ruler: drag an end to resize,
/// drag the middle to move, right-click to reset. `left`, `pps` and
/// `scroll` map time to x as the ruler does. Only a thin strip is drawn
/// when there is no work area; the ends still catch drags, which then
/// start from the whole composition.
pub fn work_area_bar(
    ui: &Ui,
    state: &mut EditorState,
    ruler: Rect,
    left: f32,
    pps: f64,
    scroll: f64,
) {
    let Some(comp) = state.comp() else { return };
    let rate = comp.frame_rate;
    let one = rate.frame_to_time(1);
    let work = comp.work_range();
    let x = |t: Time| left + ((t.as_secs_f64() - scroll) * pps) as f32;
    let lane = Rect::from_min_max(pos2(left, ruler.top()), ruler.max);
    let strip = |a: f32, b: f32| {
        Rect::from_min_max(
            pos2(a.max(lane.left()), ruler.top()),
            pos2(b.min(lane.right()), ruler.top() + 5.0),
        )
    };
    let (x0, x1) = (x(work.start), x(work.end));
    let painter = ui.painter_at(lane);
    let set = comp.work_area.is_some();
    painter.rect_filled(
        strip(x0, x1),
        1.0,
        if set {
            ACCENT.linear_multiply(0.85)
        } else {
            Color32::from_gray(80)
        },
    );
    if x1 < x0 + 0.5 {
        return;
    }
    // Grab zones: the two ends, then the body between them.
    let grab = 5.0;
    let zones = [
        (
            WorkEdge::Start,
            strip(x0 - grab, x0 + grab),
            "Drag to set the work area start",
        ),
        (
            WorkEdge::End,
            strip(x1 - grab, x1 + grab),
            "Drag to set the work area end",
        ),
        (
            WorkEdge::Body,
            strip(x0 + grab, x1 - grab),
            "Work area: drag to move, right-click to reset",
        ),
    ];
    for (edge, rect, tip) in zones {
        if rect.width() <= 0.0 {
            continue;
        }
        let response = ui.interact(
            rect.expand2(vec2(0.0, 3.0)),
            Id::new(("voxy-work-area", edge as u8)),
            Sense::click_and_drag(),
        );
        let response = response.on_hover_text(tip);
        if response.hovered() {
            ui.ctx().set_cursor_icon(match edge {
                WorkEdge::Body => egui::CursorIcon::Grab,
                _ => egui::CursorIcon::ResizeHorizontal,
            });
        }
        if response.drag_started()
            && let Some(p) = response.interact_pointer_pos()
        {
            state.nav.work_drag = Some((edge, work, p.x));
        }
        if response.dragged()
            && let Some((held, orig, origin_x)) = state.nav.work_drag
            && held == edge
            && let Some(p) = response.interact_pointer_pos()
        {
            let frames = (f64::from(p.x - origin_x) / pps * rate.as_f64()).round() as i64;
            let area = drag_work_area(orig, edge, rate.frame_to_time(frames), comp.duration, one);
            state.set_work_area(normalize_work(area, comp.duration));
        }
        if response.drag_stopped() {
            state.nav.work_drag = None;
        }
        response.context_menu(|ui| {
            if ui
                .add_enabled(
                    set,
                    egui::Button::new(Action::TimelineWorkAreaReset.label()),
                )
                .clicked()
            {
                state.set_work_area(None);
                ui.close();
            }
        });
    }
    // The stroke marks the ends so they read as handles.
    for xe in [x0, x1] {
        if xe >= lane.left() && xe <= lane.right() {
            painter.line_segment(
                [pos2(xe, ruler.top()), pos2(xe, ruler.top() + 8.0)],
                Stroke::new(1.5, ACCENT),
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use voxy_core::command::{AddSolidLayer, SetLayerTiming};
    use voxy_core::{CompSettings, Document, LinearRgba};

    use super::*;

    const R: FrameRate = FrameRate::FPS_30;

    fn fr(n: i64) -> Time {
        R.frame_to_time(n)
    }

    #[test]
    fn shuttle_ladder_doubles_and_reverses() {
        use ShuttleKey::{Backward, Forward, Stop};
        assert_eq!(shuttle_next(0, Forward), 1);
        assert_eq!(shuttle_next(1, Forward), 2);
        assert_eq!(shuttle_next(2, Forward), 4);
        assert_eq!(shuttle_next(4, Forward), 8);
        assert_eq!(shuttle_next(8, Forward), 8, "capped");
        assert_eq!(shuttle_next(0, Backward), -1);
        assert_eq!(shuttle_next(-1, Backward), -2);
        assert_eq!(shuttle_next(-8, Backward), -8);
        // The opposite key starts over the other way; K stops.
        assert_eq!(shuttle_next(4, Backward), -1);
        assert_eq!(shuttle_next(-4, Forward), 1);
        assert_eq!(shuttle_next(8, Stop), 0);
        assert_eq!(shuttle_next(-2, Stop), 0);
    }

    #[test]
    fn shuttle_hands_out_whole_frames_and_carries_the_rest() {
        let mut s = Shuttle::default();
        assert_eq!(s.advance(1.0, 30.0), 0, "stopped");
        s.set(2);
        // 2x of 30 fps over 1/60 s is exactly one frame.
        assert_eq!(s.advance(1.0 / 60.0, 30.0), 1);
        // A quarter frame at a time adds up.
        s.set(1);
        let total: i64 = (0..8).map(|_| s.advance(1.0 / 120.0, 30.0)).sum();
        assert_eq!(total, 2);
        s.set(-4);
        assert_eq!(s.advance(0.1, 30.0), -12);
        assert_eq!(s.advance(f64::NAN, 30.0), 0);
        assert_eq!(s.advance(-1.0, 30.0), 0);
    }

    #[test]
    fn shuttle_wraps_inside_the_work_area() {
        let range = (10, 20);
        assert_eq!(shuttle_step(15, 3, range, 99), 18);
        assert_eq!(shuttle_step(18, 4, range, 99), 12, "wraps to the start");
        assert_eq!(shuttle_step(12, -4, range, 99), 18, "wraps to the end");
        assert_eq!(shuttle_step(10, -1, range, 99), 19);
        assert_eq!(shuttle_step(19, 1, range, 99), 10);
        // A long jump still lands inside.
        assert_eq!(shuttle_step(15, 100, range, 99), 15);
        // Outside the range it moves freely, kept inside the composition.
        assert_eq!(shuttle_step(2, 3, range, 99), 5);
        assert_eq!(shuttle_step(2, -8, range, 99), 0);
        assert_eq!(shuttle_step(95, 20, range, 99), 99);
    }

    #[test]
    fn loop_frames_follow_the_work_area() {
        let w = WorkArea {
            start: fr(30),
            end: fr(90),
        };
        assert_eq!(loop_frames(w, R), (30, 90));
        let tiny = WorkArea {
            start: Time::ZERO,
            end: Time::from_flicks(1),
        };
        assert_eq!(loop_frames(tiny, R), (0, 1), "at least one frame");
    }

    #[test]
    fn layer_edge_edits() {
        let one = fr(1);
        // A layer from frame 10 to 40 (last frame 39) showing source from 2.
        let t = (fr(10), fr(40), fr(2));
        assert_eq!(
            edit_timing(t, LayerEdit::SlideIn, fr(100), one),
            (fr(100), fr(130), fr(2))
        );
        assert_eq!(
            edit_timing(t, LayerEdit::SlideOut, fr(100), one),
            (fr(71), fr(101), fr(2)),
            "its last frame is the playhead"
        );
        // Trimming the start moves the source offset with it.
        assert_eq!(
            edit_timing(t, LayerEdit::TrimIn, fr(20), one),
            (fr(20), fr(40), fr(12))
        );
        assert_eq!(
            edit_timing(t, LayerEdit::TrimIn, fr(500), one),
            (fr(39), fr(40), fr(31)),
            "one frame is kept"
        );
        assert_eq!(
            edit_timing(t, LayerEdit::TrimOut, fr(25), one),
            (fr(10), fr(26), fr(2))
        );
        assert_eq!(
            edit_timing(t, LayerEdit::TrimOut, fr(0), one),
            (fr(10), fr(11), fr(2)),
            "one frame is kept"
        );
    }

    #[allow(clippy::many_single_char_names)] // d, a, b, c, e, f: short test fixtures.
    #[test]
    fn work_area_keys() {
        let d = fr(300);
        let one = fr(1);
        let whole = WorkArea {
            start: Time::ZERO,
            end: d,
        };
        let a = work_start_at(whole, fr(30), d, one);
        assert_eq!((a.start, a.end), (fr(30), d));
        let b = work_end_at(a, fr(60), d, one);
        assert_eq!(
            (b.start, b.end),
            (fr(30), fr(61)),
            "the playhead frame is in"
        );
        // Start past the end pushes the end out to the composition's end.
        let c = work_start_at(b, fr(100), d, one);
        assert_eq!((c.start, c.end), (fr(100), d));
        // End before the start pulls the start back to zero.
        let e = work_end_at(c, fr(10), d, one);
        assert_eq!((e.start, e.end), (Time::ZERO, fr(11)));
        // The playhead at the very end still leaves one frame.
        let f = work_start_at(whole, d, d, one);
        assert_eq!((f.start, f.end), (fr(299), d));
        // The whole composition is "no work area".
        assert_eq!(normalize_work(whole, d), None);
        assert_eq!(normalize_work(a, d), Some(a));
    }

    #[test]
    fn dragging_the_work_area_bar_stays_inside() {
        let d = fr(300);
        let one = fr(1);
        let w = WorkArea {
            start: fr(100),
            end: fr(200),
        };
        let drag = |e, n| drag_work_area(w, e, fr(n), d, one);
        assert_eq!(drag(WorkEdge::Start, -30).start, fr(70));
        assert_eq!(drag(WorkEdge::Start, -500).start, Time::ZERO);
        assert_eq!(drag(WorkEdge::Start, 500).start, fr(199), "one frame left");
        assert_eq!(drag(WorkEdge::End, 40).end, fr(240));
        assert_eq!(drag(WorkEdge::End, 500).end, d);
        assert_eq!(drag(WorkEdge::End, -500).end, fr(101));
        let m = drag(WorkEdge::Body, 50);
        assert_eq!((m.start, m.end), (fr(150), fr(250)));
        let m = drag(WorkEdge::Body, 500);
        assert_eq!((m.start, m.end), (fr(200), d), "keeps its length");
        let m = drag(WorkEdge::Body, -500);
        assert_eq!((m.start, m.end), (Time::ZERO, fr(100)));
    }

    #[test]
    fn the_time_field_reads_timecodes_and_frames() {
        let d = Time::from_secs(10);
        let parse = |t: &str, start: Time| parse_time_field(t, R, start, false, d);
        assert_eq!(parse("0:00:01:00", Time::ZERO), Ok(fr(30)));
        assert_eq!(parse("1:00", Time::ZERO), Ok(fr(30)));
        assert_eq!(parse("45", Time::ZERO), Ok(fr(45)));
        // The start timecode is subtracted: shown 1:00:00:00 is frame 0.
        let hour = Time::from_secs(3600);
        assert_eq!(parse("1:00:00:10", hour), Ok(fr(10)));
        assert_eq!(parse("0:00:00:00", hour), Ok(Time::ZERO), "clamped");
        // Past the end is the last frame.
        assert_eq!(parse("1:00:00:00", Time::ZERO), Ok(fr(299)));
        assert!(parse("abc", Time::ZERO).is_err());
        assert!(parse("", Time::ZERO).is_err());
    }

    #[test]
    fn the_zoom_slider_round_trips_and_keeps_the_centre() {
        for pps in [2.0, 50.0, 700.0, 20_000.0] {
            assert!((slider_to_zoom(zoom_to_slider(pps)) - pps).abs() < pps * 1e-9);
        }
        assert_eq!(zoom_to_slider(0.001), 0.0);
        assert_eq!(zoom_to_slider(1e9), 1.0);
        // 600 px at 100 px/s shows 6 s from 2 s: centre at 5 s. At 200 px/s
        // the same centre needs the left edge at 3.5 s.
        assert!((zoom_scroll(2.0, 100.0, 200.0, 600.0) - 3.5).abs() < 1e-12);
        // Zooming out never scrolls before zero.
        assert_eq!(zoom_scroll(0.5, 200.0, 20.0, 600.0), 0.0);
    }

    fn state_with_layer() -> EditorState {
        let mut s = EditorState::new(Document::empty("t"));
        s.dialogs = Box::new(crate::dialogs::NoDialogs);
        let settings = CompSettings {
            name: "Main".into(),
            duration: Time::from_secs(10),
            ..CompSettings::default()
        };
        s.create_composition(settings, None).expect("a composition");
        let comp = s.comp_id().expect("open");
        s.execute(AddSolidLayer {
            comp,
            name: None,
            color: LinearRgba::WHITE,
            index: 0,
        });
        s.selection = s.comp().and_then(|c| c.layers.first().map(|l| l.id));
        s
    }

    fn work(s: &EditorState) -> Option<WorkArea> {
        s.comp().expect("comp").work_area
    }

    fn timing(s: &EditorState) -> Timing {
        let l = s.selected_layer().expect("layer");
        (l.in_point, l.out_point, l.start_offset)
    }

    #[test]
    fn work_area_keys_edit_the_document_through_history() {
        let mut s = state_with_layer();
        let rate = s.comp().unwrap().frame_rate;
        let f = |n: i64| rate.frame_to_time(n);
        assert_eq!(work(&s), None);
        s.time = f(30);
        s.perform_timeline_nav(Action::TimelineWorkAreaStart);
        s.history.end_interaction();
        s.time = f(60);
        s.perform_timeline_nav(Action::TimelineWorkAreaEnd);
        let w = work(&s).expect("a work area");
        assert_eq!((w.start, w.end), (f(30), f(61)));
        // One undo step each.
        s.undo();
        assert_eq!(work(&s).map(|w| w.end), Some(Time::from_secs(10)));
        s.undo();
        assert_eq!(work(&s), None);
        s.redo();
        s.redo();
        s.perform_timeline_nav(Action::TimelineWorkAreaReset);
        assert_eq!(work(&s), None, "reset clears it");
        // Setting the start at zero on a whole-composition area writes nothing.
        s.time = Time::ZERO;
        s.perform_timeline_nav(Action::TimelineWorkAreaStart);
        assert_eq!(work(&s), None);
    }

    #[test]
    fn layer_keys_move_the_playhead_and_edit_timing_with_undo() {
        let mut s = state_with_layer();
        let rate = s.comp().unwrap().frame_rate;
        let f = |n: i64| rate.frame_to_time(n);
        let (i, o, _) = timing(&s);
        let comp = s.comp_id().unwrap();
        let layer = s.selected_layer().unwrap().id;
        // Start with a layer from frame 30 to 90.
        s.execute(SetLayerTiming {
            layer,
            in_point: f(30),
            out_point: f(90),
            start_offset: Time::ZERO,
        });
        s.history.end_interaction();
        assert!(i == Time::ZERO && o > Time::ZERO && comp == s.comp_id().unwrap());
        s.perform_timeline_nav(Action::TimelineGoToLayerIn);
        assert_eq!(s.time, f(30));
        s.perform_timeline_nav(Action::TimelineGoToLayerOut);
        assert_eq!(s.time, f(89), "the last frame, not the exclusive end");
        s.time = f(50);
        s.perform_timeline_nav(Action::TimelineTrimIn);
        s.history.end_interaction();
        assert_eq!(timing(&s), (f(50), f(90), f(20)));
        s.time = f(70);
        s.perform_timeline_nav(Action::TimelineTrimOut);
        s.history.end_interaction();
        assert_eq!(timing(&s), (f(50), f(71), f(20)));
        s.time = f(100);
        s.perform_timeline_nav(Action::TimelineSlideIn);
        s.history.end_interaction();
        assert_eq!(timing(&s), (f(100), f(121), f(20)));
        s.undo();
        assert_eq!(timing(&s), (f(50), f(71), f(20)), "one step per key");
        // Without a selected layer these do nothing.
        s.selection = None;
        let before = s.history.current().clone();
        s.perform_timeline_nav(Action::TimelineSlideOut);
        s.perform_timeline_nav(Action::TimelineGoToLayerIn);
        assert_eq!(*s.history.current(), before);
    }

    #[test]
    fn end_goes_to_the_last_frame() {
        let mut s = state_with_layer();
        s.perform_timeline_nav(Action::TransportEnd);
        let rate = s.comp().unwrap().frame_rate;
        assert_eq!(s.time, rate.frame_to_time(10 * 30 - 1));
    }

    #[test]
    fn shuttle_moves_the_playhead_and_space_stops_it() {
        let mut s = state_with_layer();
        let rate = s.comp().unwrap().frame_rate;
        s.time = rate.frame_to_time(100);
        s.perform_timeline_nav(Action::TransportPlayBackward);
        assert_eq!(s.nav.shuttle.speed(), -1);
        s.perform_timeline_nav(Action::TransportPlayBackward);
        assert_eq!(s.nav.shuttle.speed(), -2);
        s.shuttle_tick(0.5); // -2x of 30 fps for half a second: 30 frames back
        assert_eq!(rate.time_to_frame(s.time), 70);
        // Space (play/pause) stops the shuttle instead of starting audio.
        s.toggle_playback();
        assert!(!s.nav.shuttle.is_running());
        s.shuttle_tick(1.0);
        assert_eq!(rate.time_to_frame(s.time), 70, "stopped");
        s.perform_timeline_nav(Action::TransportPlayForward);
        s.perform_timeline_nav(Action::TransportPlayForward);
        assert_eq!(s.nav.shuttle.speed(), 2);
        s.perform_timeline_nav(Action::TransportStop);
        assert!(!s.nav.shuttle.is_running());
    }

    #[test]
    fn default_keys_do_not_clash_with_each_other_or_the_rest() {
        let km = crate::actions::Keymap::default();
        assert!(km.conflicts().is_empty(), "{:?}", km.conflicts());
        for (a, id) in [
            (Action::TransportEnd, "transport.end"),
            (Action::TransportPlayForward, "transport.play_forward"),
            (Action::TimelineWorkAreaStart, "timeline.work_area_start"),
        ] {
            assert_eq!(a.id(), id);
            assert_eq!(Action::from_id(id), Some(a));
        }
        for a in PLAYBACK_MENU.into_iter().chain(LAYER_TIME_MENU) {
            assert!(Action::ALL.contains(&a));
        }
    }
}
