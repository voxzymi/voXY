//! Evaluated shape items to `kurbo` geometry: paths, stroke styles, bounds
//! and picking (docs/design-shapes.md §3, §4, §6.1).

use kurbo::{Affine, BezPath, Cap, Join, Point, Rect, Shape, Stroke, StrokeOpts};
use voxy_core::glam::{DAffine2, DVec2};
use voxy_core::{
    EvaluatedShapeItem, EvaluatedStroke, FillRule, LineCap, LineJoin, LinearRgba, PathValue,
    ShapeItemId,
};

/// Flattening tolerance for stroke outlines built on the CPU (picking), in
/// item units.
const HIT_TOLERANCE: f64 = 0.01;

/// One fill or one stroke of one item: what vello rasterizes as coverage,
/// and the colour the paint pass composites through it.
#[derive(Debug, Clone, PartialEq)]
pub struct Paint {
    pub kind: PaintKind,
    /// The item's outline in item space.
    pub path: BezPath,
    /// Item space to layer-local pixels.
    pub transform: Affine,
    /// Linear, straight alpha.
    pub color: LinearRgba,
    /// Paint opacity times item opacity (`color.a` is applied on top).
    pub alpha: f64,
}

#[derive(Debug, Clone, PartialEq)]
pub enum PaintKind {
    Fill(FillRule),
    /// Stroked in item space, then transformed (a non-uniform scale
    /// stretches the stroke, as in After Effects).
    Stroke(Stroke),
}

impl Paint {
    /// The opacity the paint is composited with: colour alpha times paint
    /// and item opacity.
    pub fn total_alpha(&self) -> f64 {
        f64::from(self.color.a) * self.alpha
    }

    /// vello's fill rule for a fill paint.
    pub fn vello_fill(rule: FillRule) -> vello::peniko::Fill {
        match rule {
            FillRule::NonZero => vello::peniko::Fill::NonZero,
            FillRule::EvenOdd => vello::peniko::Fill::EvenOdd,
        }
    }
}

/// `glam` affine to `kurbo` affine (same column layout).
pub fn affine(m: DAffine2) -> Affine {
    Affine::new([
        m.matrix2.x_axis.x,
        m.matrix2.x_axis.y,
        m.matrix2.y_axis.x,
        m.matrix2.y_axis.y,
        m.translation.x,
        m.translation.y,
    ])
}

fn point(v: DVec2) -> Point {
    Point::new(v.x, v.y)
}

/// A path value as a `kurbo` path: one subpath, closed if the value is.
/// Segments whose handles are both zero become straight lines (same
/// geometry; joins and dashes measure them exactly).
pub fn bez_path(path: &PathValue) -> BezPath {
    let mut out = BezPath::new();
    let nodes = path.nodes();
    let Some(first) = nodes.first() else {
        return out;
    };
    out.move_to(point(first.point));
    for i in 0..path.segment_count() {
        let Some([p0, c1, c2, p3]) = path.segment(i) else {
            continue;
        };
        if c1 == p0 && c2 == p3 {
            out.line_to(point(p3));
        } else {
            out.curve_to(point(c1), point(c2), point(p3));
        }
    }
    if path.closed() {
        out.close_path();
    }
    out
}

/// The `kurbo` stroke style of an evaluated stroke (width, caps, join,
/// miter limit, dashes).
pub fn stroke_style(s: &EvaluatedStroke) -> Stroke {
    let cap = match s.cap {
        LineCap::Butt => Cap::Butt,
        LineCap::Round => Cap::Round,
        LineCap::Square => Cap::Square,
    };
    let join = match s.join {
        LineJoin::Miter => Join::Miter,
        LineJoin::Round => Join::Round,
        LineJoin::Bevel => Join::Bevel,
    };
    let mut style = Stroke::new(s.width)
        .with_caps(cap)
        .with_join(join)
        .with_miter_limit(s.miter_limit);
    if let Some((lengths, offset)) = &s.dash
        && lengths.iter().any(|l| *l > 0.0)
    {
        // An odd count repeats, as in SVG, so dashes and gaps alternate.
        let mut pattern = lengths.clone();
        if pattern.len() % 2 == 1 {
            pattern.extend_from_slice(lengths);
        }
        style = style.with_dashes(*offset, pattern);
    }
    style
}

/// Every paint of `items` in paint order (first is bottom): items from the
/// last to the first, and inside an item the fill, then the stroke. Paints
/// that cannot show (zero alpha, zero stroke width, empty path) are left
/// out.
pub fn paints(items: &[EvaluatedShapeItem]) -> Vec<Paint> {
    let mut out = Vec::new();
    for item in items.iter().rev() {
        if item.path.is_empty() || item.opacity.is_nan() || item.opacity <= 0.0 {
            continue;
        }
        let path = bez_path(&item.path);
        let transform = affine(item.transform);
        if let Some(fill) = &item.fill {
            out.push(Paint {
                kind: PaintKind::Fill(fill.rule),
                path: path.clone(),
                transform,
                color: fill.color,
                alpha: fill.opacity * item.opacity,
            });
        }
        if let Some(stroke) = &item.stroke
            && stroke.width > 0.0
        {
            out.push(Paint {
                kind: PaintKind::Stroke(stroke_style(stroke)),
                path,
                transform,
                color: stroke.color,
                alpha: stroke.opacity * item.opacity,
            });
        }
    }
    out.retain(|p| p.total_alpha() > 0.0);
    out
}

/// How far a stroke can reach past its path: half the width times the
/// largest of the miter factor (miter joins) and √2 (square caps).
fn stroke_reach(s: &Stroke) -> f64 {
    let mut factor: f64 = 1.0;
    if s.join == Join::Miter {
        factor = factor.max(s.miter_limit);
    }
    if s.start_cap == Cap::Square || s.end_cap == Cap::Square {
        factor = factor.max(std::f64::consts::SQRT_2);
    }
    s.width * 0.5 * factor
}

/// The paint's bounds in layer-local pixels (conservative for strokes).
fn paint_bounds(p: &Paint) -> Rect {
    let mut r = p.path.bounding_box();
    if let PaintKind::Stroke(s) = &p.kind {
        r = r.inflate(stroke_reach(s), stroke_reach(s));
    }
    p.transform.transform_rect_bbox(r)
}

/// The bounds of one item's drawn paints in layer-local pixels, or `None`
/// if it draws nothing.
pub fn item_bounds(item: &EvaluatedShapeItem) -> Option<Rect> {
    union(paints(std::slice::from_ref(item)).iter().map(paint_bounds))
}

/// The bounds of everything a shape layer draws, in layer-local pixels:
/// each path's bounds, strokes widened by [`stroke_reach`], through the
/// item transforms. `None` when nothing is drawn.
pub fn layer_bounds(items: &[EvaluatedShapeItem]) -> Option<Rect> {
    union(paints(items).iter().map(paint_bounds))
}

fn union(rects: impl Iterator<Item = Rect>) -> Option<Rect> {
    rects
        .filter(|r| r.x0.is_finite() && r.y0.is_finite() && r.x1.is_finite() && r.y1.is_finite())
        .reduce(|a, b| a.union(b))
}

/// The topmost item whose drawn fill or stroke covers `local` (a
/// layer-local pixel), exactly: fills by their fill rule (an open path is
/// filled as if closed, as vello does), strokes by their outline with caps,
/// joins and dashes. Invisible paints (zero alpha or width) never hit.
pub fn hit_test(items: &[EvaluatedShapeItem], local: DVec2) -> Option<ShapeItemId> {
    // `items[0]` is on top, so the first hit in list order wins.
    items.iter().find_map(|item| {
        let det = item.transform.matrix2.determinant();
        if det.abs() < 1e-12 || !det.is_finite() {
            return None;
        }
        let p = point(item.transform.inverse().transform_point2(local));
        let hit = paints(std::slice::from_ref(item))
            .iter()
            .any(|paint| match &paint.kind {
                PaintKind::Fill(rule) => {
                    let mut closed = paint.path.clone();
                    if !matches!(closed.elements().last(), Some(kurbo::PathEl::ClosePath)) {
                        closed.close_path();
                    }
                    let w = closed.winding(p);
                    match rule {
                        FillRule::NonZero => w != 0,
                        FillRule::EvenOdd => w % 2 != 0,
                    }
                }
                PaintKind::Stroke(style) => {
                    if !paint
                        .path
                        .bounding_box()
                        .inflate(stroke_reach(style), stroke_reach(style))
                        .contains(p)
                    {
                        return false;
                    }
                    let outline = kurbo::stroke(
                        paint.path.iter(),
                        style,
                        &StrokeOpts::default(),
                        HIT_TOLERANCE,
                    );
                    outline.winding(p) != 0
                }
            });
        hit.then_some(item.id)
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;
    use voxy_core::{EvaluatedFill, PathNode};

    fn square(size: f64) -> PathValue {
        PathValue::polygon(&[
            DVec2::ZERO,
            DVec2::new(size, 0.0),
            DVec2::new(size, size),
            DVec2::new(0.0, size),
        ])
        .unwrap()
    }

    fn item(id: u64, path: PathValue, transform: DAffine2) -> EvaluatedShapeItem {
        EvaluatedShapeItem {
            id: ShapeItemId::from(id),
            path: Arc::new(path),
            transform,
            opacity: 1.0,
            fill: Some(EvaluatedFill {
                rule: FillRule::NonZero,
                color: LinearRgba::WHITE,
                opacity: 1.0,
            }),
            stroke: None,
        }
    }

    fn stroke(width: f64) -> EvaluatedStroke {
        EvaluatedStroke {
            cap: LineCap::Butt,
            join: LineJoin::Miter,
            width,
            color: LinearRgba::WHITE,
            opacity: 1.0,
            miter_limit: 4.0,
            dash: None,
        }
    }

    #[test]
    fn path_values_convert_to_lines_and_cubics() {
        let p = bez_path(&square(10.0));
        let els = p.elements();
        assert_eq!(els.len(), 6, "move, 4 lines (closing edge included), close");
        assert!(matches!(els[0], kurbo::PathEl::MoveTo(_)));
        assert!(
            els[1..5]
                .iter()
                .all(|e| matches!(e, kurbo::PathEl::LineTo(_)))
        );
        assert_eq!(els[5], kurbo::PathEl::ClosePath);

        let curved = PathValue::new(
            false,
            vec![
                PathNode::with_handles(DVec2::ZERO, DVec2::ZERO, DVec2::new(5.0, 0.0)),
                PathNode::with_handles(DVec2::new(10.0, 10.0), DVec2::new(0.0, -5.0), DVec2::ZERO),
            ],
        )
        .unwrap();
        let els = bez_path(&curved).elements().to_vec();
        assert_eq!(
            els,
            vec![
                kurbo::PathEl::MoveTo(Point::new(0.0, 0.0)),
                kurbo::PathEl::CurveTo(
                    Point::new(5.0, 0.0),
                    Point::new(10.0, 5.0),
                    Point::new(10.0, 10.0)
                ),
            ],
            "open: no closing segment"
        );
    }

    #[test]
    fn stroke_styles_map_caps_joins_and_dashes() {
        let mut s = stroke(4.0);
        s.cap = LineCap::Round;
        s.join = LineJoin::Bevel;
        s.miter_limit = 2.5;
        s.dash = Some((vec![3.0, 1.0, 2.0], 0.5));
        let k = stroke_style(&s);
        assert_eq!(k.width, 4.0);
        assert_eq!(
            (k.start_cap, k.end_cap, k.join),
            (Cap::Round, Cap::Round, Join::Bevel)
        );
        assert_eq!(k.miter_limit, 2.5);
        assert_eq!(k.dash_offset, 0.5);
        assert_eq!(
            &k.dash_pattern[..],
            &[3.0, 1.0, 2.0, 3.0, 1.0, 2.0],
            "odd count repeats"
        );
        s.dash = Some((vec![0.0, 0.0], 1.0));
        assert!(
            stroke_style(&s).dash_pattern.is_empty(),
            "all zero is solid"
        );
    }

    #[test]
    fn paint_order_is_bottom_up_fill_then_stroke() {
        let mut top = item(1, square(10.0), DAffine2::IDENTITY);
        top.stroke = Some(stroke(2.0));
        let mut bottom = item(2, square(20.0), DAffine2::IDENTITY);
        bottom.fill.as_mut().unwrap().opacity = 0.5;
        bottom.opacity = 0.5;
        let ps = paints(&[top, bottom]);
        assert_eq!(ps.len(), 3);
        assert_eq!(ps[0].alpha, 0.25, "bottom item first, opacities multiply");
        assert!(matches!(ps[1].kind, PaintKind::Fill(_)));
        assert!(matches!(ps[2].kind, PaintKind::Stroke(_)));

        let mut hidden = item(3, square(5.0), DAffine2::IDENTITY);
        hidden.opacity = 0.0;
        let mut zero_width = item(4, square(5.0), DAffine2::IDENTITY);
        zero_width.fill = None;
        zero_width.stroke = Some(stroke(0.0));
        assert_eq!(paints(&[hidden, zero_width]), Vec::new());
    }

    #[test]
    fn bounds_include_transforms_and_stroke_reach() {
        let moved = item(
            1,
            square(10.0),
            DAffine2::from_scale_angle_translation(
                DVec2::new(2.0, 1.0),
                0.0,
                DVec2::new(-5.0, 3.0),
            ),
        );
        let r = layer_bounds(std::slice::from_ref(&moved)).unwrap();
        assert_eq!((r.x0, r.y0, r.x1, r.y1), (-5.0, 3.0, 15.0, 13.0));

        let mut stroked = item(2, square(10.0), DAffine2::IDENTITY);
        stroked.fill = None;
        stroked.stroke = Some(stroke(2.0));
        // Miter limit 4: reach = 1 × 4.
        let r = item_bounds(&stroked).unwrap();
        assert_eq!((r.x0, r.y0, r.x1, r.y1), (-4.0, -4.0, 14.0, 14.0));
        stroked.stroke.as_mut().unwrap().join = LineJoin::Round;
        let r = item_bounds(&stroked).unwrap();
        assert_eq!((r.x0, r.x1), (-1.0, 11.0));

        let r = layer_bounds(&[moved, stroked]).unwrap();
        assert_eq!((r.x0, r.y0, r.x1, r.y1), (-5.0, -1.0, 15.0, 13.0), "union");
        assert!(layer_bounds(&[]).is_none());
    }

    #[test]
    fn rotated_bounds_cover_the_corners() {
        let rotated = item(
            1,
            square(10.0),
            DAffine2::from_angle(std::f64::consts::FRAC_PI_4),
        );
        let r = layer_bounds(&[rotated]).unwrap();
        let half_diag = 10.0 * std::f64::consts::SQRT_2 / 2.0;
        assert!((r.x0 + half_diag).abs() < 1e-9 && (r.x1 - half_diag).abs() < 1e-9);
        assert!(r.y0.abs() < 1e-9 && (r.y1 - 2.0 * half_diag).abs() < 1e-9);
    }

    #[test]
    fn hit_testing_follows_fill_rules_strokes_and_order() {
        // Two nested squares in one path: even-odd leaves a hole.
        let ring = PathValue::new(
            true,
            [
                (0.0, 0.0),
                (30.0, 0.0),
                (30.0, 30.0),
                (0.0, 30.0),
                (0.0, 0.0),
                (10.0, 10.0),
                (20.0, 10.0),
                (20.0, 20.0),
                (10.0, 20.0),
                (10.0, 10.0),
            ]
            .map(|(x, y)| PathNode::corner(DVec2::new(x, y)))
            .to_vec(),
        )
        .unwrap();
        let mut a = item(1, ring, DAffine2::IDENTITY);
        assert_eq!(
            hit_test(std::slice::from_ref(&a), DVec2::new(15.0, 15.0)),
            Some(a.id)
        );
        a.fill.as_mut().unwrap().rule = FillRule::EvenOdd;
        assert_eq!(
            hit_test(std::slice::from_ref(&a), DVec2::new(15.0, 15.0)),
            None
        );
        assert_eq!(
            hit_test(std::slice::from_ref(&a), DVec2::new(5.0, 5.0)),
            Some(a.id)
        );
        assert_eq!(
            hit_test(std::slice::from_ref(&a), DVec2::new(35.0, 5.0)),
            None
        );

        // A stroke-only item hits on its outline, not inside.
        let mut ring_stroke = item(
            2,
            square(20.0),
            DAffine2::from_translation(DVec2::splat(100.0)),
        );
        ring_stroke.fill = None;
        ring_stroke.stroke = Some(stroke(4.0));
        let items = [ring_stroke.clone()];
        assert_eq!(
            hit_test(&items, DVec2::new(101.5, 110.0)),
            Some(ring_stroke.id)
        );
        assert_eq!(
            hit_test(&items, DVec2::new(98.5, 110.0)),
            Some(ring_stroke.id)
        );
        assert_eq!(hit_test(&items, DVec2::new(110.0, 110.0)), None, "hollow");
        assert_eq!(
            hit_test(&items, DVec2::new(96.0, 110.0)),
            None,
            "past the stroke"
        );

        // Topmost first; zero opacity never hits.
        let over = item(3, square(40.0), DAffine2::IDENTITY);
        assert_eq!(
            hit_test(&[over.clone(), a.clone()], DVec2::new(5.0, 5.0)),
            Some(over.id)
        );
        let mut gone = over;
        gone.opacity = 0.0;
        assert_eq!(
            hit_test(&[gone, a.clone()], DVec2::new(5.0, 5.0)),
            Some(a.id)
        );
    }

    #[test]
    fn hit_testing_an_open_path_and_dashes() {
        let open = PathValue::new(
            false,
            vec![
                PathNode::corner(DVec2::ZERO),
                PathNode::corner(DVec2::new(100.0, 0.0)),
                PathNode::corner(DVec2::new(100.0, 100.0)),
            ],
        )
        .unwrap();
        // Filled as if closed: the triangle's inside.
        let filled = item(1, open.clone(), DAffine2::IDENTITY);
        assert!(hit_test(std::slice::from_ref(&filled), DVec2::new(80.0, 20.0)).is_some());
        assert!(hit_test(std::slice::from_ref(&filled), DVec2::new(20.0, 80.0)).is_none());

        let mut dashed = item(2, open, DAffine2::IDENTITY);
        dashed.fill = None;
        let mut s = stroke(4.0);
        s.dash = Some((vec![10.0, 10.0], 0.0));
        dashed.stroke = Some(s);
        let items = [dashed];
        assert!(
            hit_test(&items, DVec2::new(5.0, 0.0)).is_some(),
            "on a dash"
        );
        assert!(
            hit_test(&items, DVec2::new(15.0, 0.0)).is_none(),
            "in a gap"
        );
    }

    #[test]
    fn hit_testing_skips_degenerate_transforms() {
        let flat = item(1, square(10.0), DAffine2::from_scale(DVec2::new(0.0, 1.0)));
        assert!(hit_test(&[flat], DVec2::ZERO).is_none());
    }
}
