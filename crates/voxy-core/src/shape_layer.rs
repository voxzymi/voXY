//! Shape layers: the model (design-shapes §1 to §4).
//!
//! A shape layer ([`crate::LayerKind::Shape`]) holds a flat list of
//! [`ShapeItem`]s; index 0 is drawn on top. Each item has a geometry
//! (rectangle, ellipse, polygon/star or free path), its own transform, and
//! an optional fill and stroke. Every number is an ordinary [`Property`], so
//! keyframes and easings work everywhere. Item geometry lives in
//! layer-local pixels around the layer origin.
//!
//! This module is plain data plus the pure conversion of primitives to
//! bezier paths ([`ShapeItem::path_at`]); rendering is F3. (Not to be
//! confused with [`crate::shapes`], which holds the parametric easings.)

use std::f64::consts::PI;
use std::sync::Arc;

use glam::{DAffine2, DVec2};
use serde::{Deserialize, Serialize};

use crate::color::LinearRgba;
use crate::id::{PropId, ShapeItemId};
use crate::layer::Transform;
use crate::path::{PathNode, PathValue};
use crate::property::{Property, keys};
use crate::time::Time;
use crate::value::Value;

/// Handle length of a quarter circle, as a fraction of its radius:
/// `4/3 · (√2 − 1)`.
pub const KAPPA: f64 = 0.552_284_749_8;

/// Most items one shape layer may have.
pub const MAX_ITEMS: usize = 256;
/// Most path nodes one shape layer may have, summed over every key of
/// every path property.
pub const MAX_LAYER_NODES: usize = 65_536;
/// Most dash lengths (dash, gap, dash, gap).
pub const MAX_DASHES: usize = 4;

fn yes() -> bool {
    true
}

/// One drawable item of a shape layer.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ShapeItem {
    /// From the document's ID counter.
    pub id: ShapeItemId,
    pub name: String,
    #[serde(default = "yes")]
    pub visible: bool,
    pub geometry: Geometry,
    /// Keys `shape.transform.*`; same formula as the layer transform.
    pub transform: Transform,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fill: Option<Fill>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stroke: Option<Stroke>,
}

/// Polygon or star.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum StarKind {
    Polygon,
    #[default]
    Star,
}

/// What an item's outline is.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Geometry {
    /// Centred on `position`; `roundness` is the corner radius in pixels.
    Rect {
        position: Property,
        size: Property,
        roundness: Property,
    },
    /// Centred on `position`, `size` is the bounding box.
    Ellipse { position: Property, size: Property },
    /// Centred on `position`. A polygon uses only the outer radius and
    /// roundness.
    Star {
        kind: StarKind,
        position: Property,
        points: Property,
        rotation: Property,
        outer_radius: Property,
        inner_radius: Property,
        outer_roundness: Property,
        inner_roundness: Property,
    },
    /// A free bezier path (`Value::Path`).
    Path { path: Property },
}

/// Which areas a fill covers where the outline crosses itself.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
pub enum FillRule {
    #[default]
    #[serde(rename = "nonzero")]
    NonZero,
    #[serde(rename = "even_odd")]
    EvenOdd,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LineCap {
    #[default]
    Butt,
    Round,
    Square,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LineJoin {
    #[default]
    Miter,
    Round,
    Bevel,
}

/// A solid fill (gradients are a later format addition).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Fill {
    #[serde(default)]
    pub rule: FillRule,
    pub color: Property,
    pub opacity: Property,
}

/// A solid stroke.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Stroke {
    #[serde(default)]
    pub cap: LineCap,
    #[serde(default)]
    pub join: LineJoin,
    pub width: Property,
    pub color: Property,
    pub opacity: Property,
    pub miter_limit: Property,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub dash: Option<Dash>,
}

/// A dash pattern: 1 to [`MAX_DASHES`] lengths (dash, gap, dash, gap) and
/// an offset. An all-zero pattern draws a solid line.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Dash {
    pub lengths: Vec<Property>,
    pub offset: Property,
}

impl Fill {
    /// A fill with default properties (white, opaque, nonzero).
    pub fn new(next_id: &mut impl FnMut() -> PropId, color: LinearRgba) -> Self {
        Fill {
            rule: FillRule::NonZero,
            color: Property::builtin(next_id(), keys::FILL_COLOR, Value::Color(color)),
            opacity: Property::builtin(next_id(), keys::FILL_OPACITY, Value::Scalar(1.0)),
        }
    }

    pub fn properties(&self) -> [&Property; 2] {
        [&self.color, &self.opacity]
    }

    fn properties_mut(&mut self) -> [&mut Property; 2] {
        [&mut self.color, &mut self.opacity]
    }
}

impl Stroke {
    /// A stroke with default properties: `width` pixels, opaque, butt caps,
    /// miter joins with limit 4, no dashes.
    pub fn new(next_id: &mut impl FnMut() -> PropId, color: LinearRgba, width: f64) -> Self {
        Stroke {
            cap: LineCap::Butt,
            join: LineJoin::Miter,
            width: Property::builtin(next_id(), keys::STROKE_WIDTH, Value::Scalar(width)),
            color: Property::builtin(next_id(), keys::STROKE_COLOR, Value::Color(color)),
            opacity: Property::builtin(next_id(), keys::STROKE_OPACITY, Value::Scalar(1.0)),
            miter_limit: Property::builtin(next_id(), keys::STROKE_MITER_LIMIT, Value::Scalar(4.0)),
            dash: None,
        }
    }

    pub fn properties(&self) -> Vec<&Property> {
        let mut out = vec![&self.width, &self.color, &self.opacity, &self.miter_limit];
        if let Some(d) = &self.dash {
            out.extend(d.lengths.iter());
            out.push(&d.offset);
        }
        out
    }

    fn properties_mut(&mut self) -> Vec<&mut Property> {
        let mut out = vec![
            &mut self.width,
            &mut self.color,
            &mut self.opacity,
            &mut self.miter_limit,
        ];
        if let Some(d) = &mut self.dash {
            out.extend(d.lengths.iter_mut());
            out.push(&mut d.offset);
        }
        out
    }
}

impl Dash {
    /// A dash pattern with the given lengths (1 to [`MAX_DASHES`], clamped
    /// to the valid range) and offset 0. `None` if the count is wrong.
    pub fn new(next_id: &mut impl FnMut() -> PropId, lengths: &[f64]) -> Option<Self> {
        if !(1..=MAX_DASHES).contains(&lengths.len()) || !lengths.iter().all(|l| l.is_finite()) {
            return None;
        }
        Some(Dash {
            lengths: lengths
                .iter()
                .map(|&l| Property::builtin(next_id(), keys::DASH_LENGTH, Value::Scalar(l)))
                .collect(),
            offset: Property::builtin(next_id(), keys::DASH_OFFSET, Value::Scalar(0.0)),
        })
    }
}

/// What a new item starts as; see [`ShapeItem::new`].
#[derive(Debug, Clone, PartialEq)]
pub enum ShapeTemplate {
    Rect {
        center: DVec2,
        size: DVec2,
        roundness: f64,
    },
    Ellipse {
        center: DVec2,
        size: DVec2,
    },
    Star {
        kind: StarKind,
        center: DVec2,
        points: f64,
        outer_radius: f64,
        inner_radius: f64,
    },
    Path(PathValue),
}

impl ShapeTemplate {
    /// The base of the item's default name ("Rectangle 1", "Path 3").
    pub fn base_name(&self) -> &'static str {
        match self {
            ShapeTemplate::Rect { .. } => "Rectangle",
            ShapeTemplate::Ellipse { .. } => "Ellipse",
            ShapeTemplate::Star {
                kind: StarKind::Polygon,
                ..
            } => "Polygon",
            ShapeTemplate::Star { .. } => "Star",
            ShapeTemplate::Path(_) => "Path",
        }
    }
}

impl Geometry {
    /// The geometry described by `template`, with fresh property IDs.
    /// Values out of range are clamped.
    pub fn from_template(next_id: &mut impl FnMut() -> PropId, template: &ShapeTemplate) -> Self {
        let p = |next_id: &mut dyn FnMut() -> PropId, key: &str, v: Value| {
            let desc = crate::property::builtin_desc(key).expect("built-in shape key");
            let mut prop = Property::with_default(next_id(), desc);
            // Non-finite input keeps the default.
            let _ = prop.set_static(v);
            prop
        };
        match template {
            ShapeTemplate::Rect {
                center,
                size,
                roundness,
            } => Geometry::Rect {
                position: p(next_id, keys::RECT_POSITION, Value::Vec2(*center)),
                size: p(next_id, keys::RECT_SIZE, Value::Vec2(*size)),
                roundness: p(next_id, keys::RECT_ROUNDNESS, Value::Scalar(*roundness)),
            },
            ShapeTemplate::Ellipse { center, size } => Geometry::Ellipse {
                position: p(next_id, keys::ELLIPSE_POSITION, Value::Vec2(*center)),
                size: p(next_id, keys::ELLIPSE_SIZE, Value::Vec2(*size)),
            },
            ShapeTemplate::Star {
                kind,
                center,
                points,
                outer_radius,
                inner_radius,
            } => Geometry::Star {
                kind: *kind,
                position: p(next_id, keys::STAR_POSITION, Value::Vec2(*center)),
                points: p(next_id, keys::STAR_POINTS, Value::Scalar(*points)),
                rotation: p(next_id, keys::STAR_ROTATION, Value::Scalar(0.0)),
                outer_radius: p(
                    next_id,
                    keys::STAR_OUTER_RADIUS,
                    Value::Scalar(*outer_radius),
                ),
                inner_radius: p(
                    next_id,
                    keys::STAR_INNER_RADIUS,
                    Value::Scalar(*inner_radius),
                ),
                outer_roundness: p(next_id, keys::STAR_OUTER_ROUNDNESS, Value::Scalar(0.0)),
                inner_roundness: p(next_id, keys::STAR_INNER_ROUNDNESS, Value::Scalar(0.0)),
            },
            ShapeTemplate::Path(path) => Geometry::Path {
                path: p(next_id, keys::PATH, Value::Path(Arc::new(path.clone()))),
            },
        }
    }

    /// `"rect"`, `"ellipse"`, `"star"` or `"path"` (the JSON type).
    pub fn type_name(&self) -> &'static str {
        match self {
            Geometry::Rect { .. } => "rect",
            Geometry::Ellipse { .. } => "ellipse",
            Geometry::Star { .. } => "star",
            Geometry::Path { .. } => "path",
        }
    }

    pub fn properties(&self) -> Vec<&Property> {
        match self {
            Geometry::Rect {
                position,
                size,
                roundness,
            } => vec![position, size, roundness],
            Geometry::Ellipse { position, size } => vec![position, size],
            Geometry::Star {
                position,
                points,
                rotation,
                outer_radius,
                inner_radius,
                outer_roundness,
                inner_roundness,
                ..
            } => vec![
                position,
                points,
                rotation,
                outer_radius,
                inner_radius,
                outer_roundness,
                inner_roundness,
            ],
            Geometry::Path { path } => vec![path],
        }
    }

    fn properties_mut(&mut self) -> Vec<&mut Property> {
        match self {
            Geometry::Rect {
                position,
                size,
                roundness,
            } => vec![position, size, roundness],
            Geometry::Ellipse { position, size } => vec![position, size],
            Geometry::Star {
                position,
                points,
                rotation,
                outer_radius,
                inner_radius,
                outer_roundness,
                inner_roundness,
                ..
            } => vec![
                position,
                points,
                rotation,
                outer_radius,
                inner_radius,
                outer_roundness,
                inner_roundness,
            ],
            Geometry::Path { path } => vec![path],
        }
    }

    /// The keys each property must have, in [`Geometry::properties`] order.
    pub(crate) fn expected_keys(&self) -> &'static [&'static str] {
        match self {
            Geometry::Rect { .. } => &[keys::RECT_POSITION, keys::RECT_SIZE, keys::RECT_ROUNDNESS],
            Geometry::Ellipse { .. } => &[keys::ELLIPSE_POSITION, keys::ELLIPSE_SIZE],
            Geometry::Star { .. } => &[
                keys::STAR_POSITION,
                keys::STAR_POINTS,
                keys::STAR_ROTATION,
                keys::STAR_OUTER_RADIUS,
                keys::STAR_INNER_RADIUS,
                keys::STAR_OUTER_ROUNDNESS,
                keys::STAR_INNER_ROUNDNESS,
            ],
            Geometry::Path { .. } => &[keys::PATH],
        }
    }

    /// The outline at `time` as a bezier path in item space.
    pub fn path_at(&self, time: Time) -> PathValue {
        let v2 = |p: &Property| p.value_at(time).as_vec2().unwrap_or(DVec2::ZERO);
        let s = |p: &Property| p.value_at(time).as_scalar().unwrap_or(0.0);
        match self {
            Geometry::Rect {
                position,
                size,
                roundness,
            } => rect_path(v2(position), v2(size), s(roundness)),
            Geometry::Ellipse { position, size } => ellipse_path(v2(position), v2(size)),
            Geometry::Star {
                kind,
                position,
                points,
                rotation,
                outer_radius,
                inner_radius,
                outer_roundness,
                inner_roundness,
            } => star_path(&StarParams {
                kind: *kind,
                center: v2(position),
                points: s(points),
                rotation: s(rotation),
                outer_radius: s(outer_radius),
                inner_radius: s(inner_radius),
                outer_roundness: s(outer_roundness),
                inner_roundness: s(inner_roundness),
            }),
            Geometry::Path { path } => match path.value_at(time) {
                Value::Path(p) => PathValue::clone(&p),
                _ => PathValue::polygon(&[DVec2::ZERO]).expect("one node"),
            },
        }
    }
}

impl ShapeItem {
    /// A visible item from `template` with a white fill and no stroke.
    /// `next_id` supplies the item ID and fresh property IDs.
    pub fn new(
        next_id: &mut impl FnMut() -> u64,
        name: impl Into<String>,
        template: &ShapeTemplate,
    ) -> Self {
        let id = ShapeItemId(next_id());
        let mut prop_id = || PropId(next_id());
        let geometry = Geometry::from_template(&mut prop_id, template);
        let transform = Transform::shape_item(&mut prop_id, DVec2::ZERO);
        let fill = Some(Fill::new(&mut prop_id, LinearRgba::WHITE));
        ShapeItem {
            id,
            name: name.into(),
            visible: true,
            geometry,
            transform,
            fill,
            stroke: None,
        }
    }

    /// Every property of the item: geometry, transform, fill, stroke (with
    /// dashes), in that order.
    pub fn properties(&self) -> Vec<&Property> {
        let mut out = self.geometry.properties();
        out.extend(self.transform.properties());
        if let Some(f) = &self.fill {
            out.extend(f.properties());
        }
        if let Some(s) = &self.stroke {
            out.extend(s.properties());
        }
        out
    }

    /// [`ShapeItem::properties`], mutably.
    pub fn properties_mut(&mut self) -> Vec<&mut Property> {
        let mut out = self.geometry.properties_mut();
        out.extend(self.transform.properties_mut());
        if let Some(f) = &mut self.fill {
            out.extend(f.properties_mut());
        }
        if let Some(s) = &mut self.stroke {
            out.extend(s.properties_mut());
        }
        out
    }

    /// The outline at `time` in item space.
    pub fn path_at(&self, time: Time) -> PathValue {
        self.geometry.path_at(time)
    }

    /// Maps item space to layer-local pixels at `time`.
    pub fn matrix_at(&self, time: Time) -> DAffine2 {
        crate::evaluate::local_matrix(&self.transform, time)
    }

    /// Gives every ID in the item (its own and its properties') a fresh one.
    pub fn renumber(&mut self, next_id: &mut impl FnMut() -> u64) {
        self.id = ShapeItemId(next_id());
        for p in self.properties_mut() {
            p.id = PropId(next_id());
        }
    }
}

/// A rectangle centred on `center`; corner radius clamped to
/// `min(roundness, w/2, h/2)`. Four corner nodes when the radius is 0,
/// eight otherwise. Starts at the top-left and runs clockwise on screen.
pub fn rect_path(center: DVec2, size: DVec2, roundness: f64) -> PathValue {
    let half = size.abs() / 2.0;
    let (x0, y0) = (center.x - half.x, center.y - half.y);
    let (x1, y1) = (center.x + half.x, center.y + half.y);
    let r = roundness.max(0.0).min(half.x).min(half.y);
    let nodes = if r <= 0.0 {
        vec![
            PathNode::corner(DVec2::new(x0, y0)),
            PathNode::corner(DVec2::new(x1, y0)),
            PathNode::corner(DVec2::new(x1, y1)),
            PathNode::corner(DVec2::new(x0, y1)),
        ]
    } else {
        let k = KAPPA * r;
        let n = |x: f64, y: f64, tin: (f64, f64), tout: (f64, f64)| PathNode {
            point: DVec2::new(x, y),
            tan_in: DVec2::new(tin.0, tin.1),
            tan_out: DVec2::new(tout.0, tout.1),
            smooth: false,
        };
        vec![
            n(x0 + r, y0, (-k, 0.0), (0.0, 0.0)),
            n(x1 - r, y0, (0.0, 0.0), (k, 0.0)),
            n(x1, y0 + r, (0.0, -k), (0.0, 0.0)),
            n(x1, y1 - r, (0.0, 0.0), (0.0, k)),
            n(x1 - r, y1, (k, 0.0), (0.0, 0.0)),
            n(x0 + r, y1, (0.0, 0.0), (-k, 0.0)),
            n(x0, y1 - r, (0.0, k), (0.0, 0.0)),
            n(x0, y0 + r, (0.0, 0.0), (0.0, -k)),
        ]
    };
    finish(nodes)
}

/// An ellipse centred on `center` filling `size`: four smooth nodes (top,
/// right, bottom, left) with handles of [`KAPPA`] times the radius.
pub fn ellipse_path(center: DVec2, size: DVec2) -> PathValue {
    let r = size.abs() / 2.0;
    let (kx, ky) = (KAPPA * r.x, KAPPA * r.y);
    let n = |x: f64, y: f64, tout: DVec2| PathNode {
        point: center + DVec2::new(x, y),
        tan_in: -tout,
        tan_out: tout,
        smooth: true,
    };
    finish(vec![
        n(0.0, -r.y, DVec2::new(kx, 0.0)),
        n(r.x, 0.0, DVec2::new(0.0, ky)),
        n(0.0, r.y, DVec2::new(-kx, 0.0)),
        n(-r.x, 0.0, DVec2::new(0.0, -ky)),
    ])
}

/// Evaluated star or polygon parameters.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct StarParams {
    pub kind: StarKind,
    pub center: DVec2,
    pub points: f64,
    /// Degrees, clockwise; 0 puts the first point straight up.
    pub rotation: f64,
    pub outer_radius: f64,
    pub inner_radius: f64,
    /// 0 to 1 (100 %): 1 makes the outline follow the circle through the
    /// points.
    pub outer_roundness: f64,
    pub inner_roundness: f64,
}

/// The number of points of a star: rounded half away from zero, clamped to
/// 3..=100.
pub fn star_point_count(points: f64) -> usize {
    let n = if points.is_finite() {
        points.round()
    } else {
        3.0
    };
    n.clamp(3.0, 100.0) as usize
}

/// A polygon (`points` nodes) or star (`2 × points`, alternating outer and
/// inner), clockwise from the first point at the top. Roundness turns each
/// node's handles along the circle through it, with the length that makes
/// roundness 1 follow that circle (`4/3 · tan(step / 4)` of the radius).
/// Uses `libm` trigonometry, so the result is the same on every platform.
pub fn star_path(s: &StarParams) -> PathValue {
    let n = star_point_count(s.points);
    let count = match s.kind {
        StarKind::Polygon => n,
        StarKind::Star => 2 * n,
    };
    let step = 2.0 * PI / count as f64;
    let rot = s.rotation.to_radians();
    let handle = 4.0 / 3.0 * libm::tan(step / 4.0);
    let nodes = (0..count)
        .map(|i| {
            let inner = s.kind == StarKind::Star && i % 2 == 1;
            let (radius, roundness) = if inner {
                (s.inner_radius, s.inner_roundness)
            } else {
                (s.outer_radius, s.outer_roundness)
            };
            let radius = radius.max(0.0);
            let a = rot + step * i as f64;
            let (sin, cos) = (libm::sin(a), libm::cos(a));
            let point = s.center + DVec2::new(sin, -cos) * radius;
            let tangent = DVec2::new(cos, sin) * (radius * handle * roundness.max(0.0));
            PathNode {
                point,
                tan_in: -tangent,
                tan_out: tangent,
                smooth: roundness > 0.0,
            }
        })
        .collect();
    finish(nodes)
}

/// Clamps every coordinate into the path range and builds the path.
fn finish(mut nodes: Vec<PathNode>) -> PathValue {
    let c = |v: DVec2| {
        let f = |x: f64| {
            if x.is_finite() {
                x.clamp(-PathValue::MAX_COORD, PathValue::MAX_COORD)
            } else {
                0.0
            }
        };
        DVec2::new(f(v.x), f(v.y))
    };
    for n in &mut nodes {
        n.point = c(n.point);
        n.tan_in = c(n.tan_in);
        n.tan_out = c(n.tan_out);
    }
    PathValue::new(true, nodes).expect("1 to 200 finite nodes in range")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn v(x: f64, y: f64) -> DVec2 {
        DVec2::new(x, y)
    }

    #[test]
    fn rectangles() {
        let sharp = rect_path(v(10.0, 20.0), v(100.0, 50.0), 0.0);
        let pts: Vec<_> = sharp.nodes().iter().map(|n| n.point).collect();
        assert_eq!(
            pts,
            [v(-40.0, -5.0), v(60.0, -5.0), v(60.0, 45.0), v(-40.0, 45.0)]
        );
        assert!(sharp.closed());
        let round = rect_path(DVec2::ZERO, v(100.0, 50.0), 10.0);
        assert_eq!(round.len(), 8);
        assert_eq!(round.nodes()[0].point, v(-40.0, -25.0));
        assert_eq!(round.nodes()[1].tan_out, v(KAPPA * 10.0, 0.0));
        // The radius is clamped to half the shorter side.
        let pill = rect_path(DVec2::ZERO, v(100.0, 50.0), 1000.0);
        assert_eq!(pill.nodes()[2].point, v(50.0, 0.0));
        assert_eq!(pill.nodes()[3].point, v(50.0, 0.0));
    }

    #[test]
    fn ellipses() {
        let e = ellipse_path(v(5.0, 5.0), v(200.0, 100.0));
        assert_eq!(e.len(), 4);
        assert_eq!(e.nodes()[0].point, v(5.0, -45.0));
        assert_eq!(e.nodes()[1].point, v(105.0, 5.0));
        assert_eq!(e.nodes()[0].tan_out, v(KAPPA * 100.0, 0.0));
        assert_eq!(e.nodes()[1].tan_in, v(0.0, -KAPPA * 50.0));
        // The midpoint of each quarter lies within 0.03 % of the radius.
        let mid = e.point_at(0, 0.5).unwrap() - v(5.0, 5.0);
        let on_circle = (mid.x / 100.0).powi(2) + (mid.y / 50.0).powi(2);
        assert!((on_circle - 1.0).abs() < 1e-3, "{on_circle}");
    }

    #[test]
    fn stars_and_polygons() {
        let base = StarParams {
            kind: StarKind::Star,
            center: DVec2::ZERO,
            points: 5.0,
            rotation: 0.0,
            outer_radius: 100.0,
            inner_radius: 40.0,
            outer_roundness: 0.0,
            inner_roundness: 0.0,
        };
        let star = star_path(&base);
        assert_eq!(star.len(), 10);
        assert_eq!(star.nodes()[0].point, v(0.0, -100.0));
        assert!((star.nodes()[1].point.length() - 40.0).abs() < 1e-9);
        assert!(star.nodes().iter().all(|n| n.tan_out == DVec2::ZERO));
        let poly = star_path(&StarParams {
            kind: StarKind::Polygon,
            points: 2.5, // rounds half away from zero to 3
            rotation: 90.0,
            ..base
        });
        assert_eq!(poly.len(), 3);
        assert!((poly.nodes()[0].point - v(100.0, 0.0)).length() < 1e-9);
        assert_eq!(star_point_count(1000.0), 100);
        assert_eq!(star_point_count(f64::NAN), 3);
        // Full roundness on a square polygon approximates the circle.
        let round = star_path(&StarParams {
            kind: StarKind::Polygon,
            points: 4.0,
            outer_roundness: 1.0,
            ..base
        });
        let mid = round.point_at(0, 0.5).unwrap();
        assert!((mid.length() - 100.0).abs() < 0.03, "{}", mid.length());
    }

    #[test]
    fn item_properties_and_renumbering() {
        let mut n = 100;
        let mut next = || {
            n += 1;
            n
        };
        let template = ShapeTemplate::Star {
            kind: StarKind::Star,
            center: DVec2::ZERO,
            points: 5.0,
            outer_radius: 50.0,
            inner_radius: 20.0,
        };
        let mut item = ShapeItem::new(&mut next, "Star 1", &template);
        item.stroke = Some(Stroke::new(&mut || PropId(next()), LinearRgba::BLACK, 2.0));
        item.stroke.as_mut().unwrap().dash = Dash::new(&mut || PropId(next()), &[10.0, 5.0]);
        let keys: Vec<&str> = item.properties().iter().map(|p| p.key()).collect();
        assert_eq!(keys.len(), 7 + 5 + 2 + 4 + 3);
        assert_eq!(keys[0], keys::STAR_POSITION);
        assert_eq!(keys[7], keys::SHAPE_ANCHOR);
        assert_eq!(keys.last(), Some(&keys::DASH_OFFSET));
        let before: Vec<PropId> = item.properties().iter().map(|p| p.id).collect();
        item.renumber(&mut next);
        let after: Vec<PropId> = item.properties().iter().map(|p| p.id).collect();
        assert!(before.iter().all(|id| !after.contains(id)));
        assert_eq!(Dash::new(&mut || PropId(0), &[]), None);
        assert_eq!(Dash::new(&mut || PropId(0), &[1.0; 5]), None);
    }
}
