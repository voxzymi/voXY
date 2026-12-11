//! Bezier path values (`Value::Path`, format: see `docs/voxy-format.md`).
//!
//! A [`PathValue`] is a list of [`PathNode`]s, open or closed. Segment `i` is
//! the cubic `point[i], point[i] + tan_out[i], point[i+1] + tan_in[i+1],
//! point[i+1]`; a closed path adds the segment from the last node back to the
//! first. Tangents are relative to their node, so a dragged node carries its
//! handles and paths interpolate well.
//!
//! A path keyframes as one value. Between keys with different node counts
//! the smaller path is subdivided first ([`PathValue::subdivided_to`]), which
//! adds nodes without changing its shape (design-shapes §2.2). Everything
//! here is plain `f64` arithmetic in a fixed order, so results are
//! bit-identical on every platform.

use glam::DVec2;
use serde::{Deserialize, Serialize};

/// One node of a path.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PathNode {
    /// Position in layer-local pixels (inside the item's transform).
    pub point: DVec2,
    /// Incoming handle, relative to `point`; zero means no handle.
    pub tan_in: DVec2,
    /// Outgoing handle, relative to `point`; zero means no handle.
    pub tan_out: DVec2,
    /// Editing hint only (handles stay collinear while dragging); never
    /// changes the geometry and holds between keys.
    pub smooth: bool,
}

impl PathNode {
    /// A corner node without handles.
    pub fn corner(point: DVec2) -> Self {
        PathNode {
            point,
            tan_in: DVec2::ZERO,
            tan_out: DVec2::ZERO,
            smooth: false,
        }
    }

    /// A node with the given handles; `smooth` is set when they are
    /// opposite (collinear and pointing away from each other).
    pub fn with_handles(point: DVec2, tan_in: DVec2, tan_out: DVec2) -> Self {
        let smooth = tan_in != DVec2::ZERO
            && tan_out != DVec2::ZERO
            && tan_in.perp_dot(tan_out).abs() <= 1e-9 * tan_in.length() * tan_out.length()
            && tan_in.dot(tan_out) < 0.0;
        PathNode {
            point,
            tan_in,
            tan_out,
            smooth,
        }
    }

    fn components(&self) -> [f64; 6] {
        [
            self.point.x,
            self.point.y,
            self.tan_in.x,
            self.tan_in.y,
            self.tan_out.x,
            self.tan_out.y,
        ]
    }
}

/// Why a path value was rejected.
#[derive(Debug, Clone, PartialEq, thiserror::Error)]
pub enum PathError {
    #[error("a path needs 1 to {max} nodes, not {got}", max = PathValue::MAX_NODES)]
    NodeCount { got: usize },
    #[error("path node {index} has a coordinate or handle that is not finite")]
    NonFinite { index: usize },
    #[error("path node {index} has a coordinate or handle beyond ±{max}", max = PathValue::MAX_COORD)]
    OutOfRange { index: usize },
    #[error("node {index} does not exist (the path has {len})")]
    NoSuchNode { index: usize, len: usize },
    #[error("segment {index} does not exist (the path has {count})")]
    NoSuchSegment { index: usize, count: usize },
    #[error("the first vertex of an open path cannot move without changing its shape")]
    OpenPath,
}

/// A bezier path: 1 to [`PathValue::MAX_NODES`] nodes with finite
/// coordinates and handles within ±[`PathValue::MAX_COORD`].
///
/// Every `PathValue` is valid: [`PathValue::new`] and deserializing run the
/// same checks, so a damaged file is rejected instead of reaching the
/// renderer.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(try_from = "PathRepr", into = "PathRepr")]
pub struct PathValue {
    closed: bool,
    nodes: Vec<PathNode>,
}

impl PathValue {
    /// Most nodes one path value may have.
    pub const MAX_NODES: usize = 4096;
    /// Largest absolute coordinate or handle component.
    pub const MAX_COORD: f64 = 1.0e6;

    pub fn new(closed: bool, nodes: Vec<PathNode>) -> Result<Self, PathError> {
        if !(1..=Self::MAX_NODES).contains(&nodes.len()) {
            return Err(PathError::NodeCount { got: nodes.len() });
        }
        for (index, n) in nodes.iter().enumerate() {
            let c = n.components();
            if !c.iter().all(|v| v.is_finite()) {
                return Err(PathError::NonFinite { index });
            }
            if !c.iter().all(|v| v.abs() <= Self::MAX_COORD) {
                return Err(PathError::OutOfRange { index });
            }
        }
        Ok(PathValue { closed, nodes })
    }

    /// A closed path through `points` with straight segments.
    pub fn polygon(points: &[DVec2]) -> Result<Self, PathError> {
        Self::new(true, points.iter().copied().map(PathNode::corner).collect())
    }

    pub fn closed(&self) -> bool {
        self.closed
    }

    pub fn nodes(&self) -> &[PathNode] {
        &self.nodes
    }

    pub fn len(&self) -> usize {
        self.nodes.len()
    }

    /// Always `false`: a path has at least one node. Present for clippy's
    /// `len_without_is_empty`.
    pub fn is_empty(&self) -> bool {
        self.nodes.is_empty()
    }

    /// Number of segments: `len − 1` when open, `len` when closed (a closed
    /// single node has none).
    pub fn segment_count(&self) -> usize {
        let n = self.nodes.len();
        if self.closed && n > 1 { n } else { n - 1 }
    }

    /// The four control points of segment `i`.
    pub fn segment(&self, i: usize) -> Option<[DVec2; 4]> {
        if i >= self.segment_count() {
            return None;
        }
        let a = &self.nodes[i];
        let b = &self.nodes[(i + 1) % self.nodes.len()];
        Some([a.point, a.point + a.tan_out, b.point + b.tan_in, b.point])
    }

    /// The point at parameter `t` on segment `i`.
    pub fn point_at(&self, i: usize, t: f64) -> Option<DVec2> {
        let [p0, p1, p2, p3] = self.segment(i)?;
        let s = 1.0 - t;
        Some(p0 * (s * s * s) + p1 * (3.0 * s * s * t) + p2 * (3.0 * s * t * t) + p3 * (t * t * t))
    }

    /// The same path with `closed` set.
    #[must_use]
    pub fn with_closed(&self, closed: bool) -> PathValue {
        PathValue {
            closed,
            nodes: self.nodes.clone(),
        }
    }

    /// Splits segment `i` at `t` (de Casteljau) and returns the path with the
    /// new node at index `i + 1`. The shape is unchanged; the neighbours'
    /// handles shorten and the existing points do not move.
    pub fn split_segment(&self, i: usize, t: f64) -> Result<PathValue, PathError> {
        let count = self.segment_count();
        let Some([p0, p1, p2, p3]) = self.segment(i) else {
            return Err(PathError::NoSuchSegment { index: i, count });
        };
        if self.nodes.len() >= Self::MAX_NODES {
            return Err(PathError::NodeCount {
                got: self.nodes.len() + 1,
            });
        }
        let t = if t.is_finite() {
            t.clamp(0.0, 1.0)
        } else {
            0.5
        };
        let lerp = |a: DVec2, b: DVec2| a + (b - a) * t;
        let q0 = lerp(p0, p1);
        let q1 = lerp(p1, p2);
        let q2 = lerp(p2, p3);
        let r0 = lerp(q0, q1);
        let r1 = lerp(q1, q2);
        let s = lerp(r0, r1);
        let mut nodes = self.nodes.clone();
        let n = nodes.len();
        let next = (i + 1) % n;
        nodes[i].tan_out = q0 - p0;
        nodes[next].tan_in = q2 - p3;
        let mid = PathNode {
            point: s,
            tan_in: r0 - s,
            tan_out: r1 - s,
            smooth: true,
        };
        nodes.insert(i + 1, mid);
        PathValue::new(self.closed, nodes)
    }

    /// The path subdivided to exactly `count` nodes without changing its
    /// shape: each step splits the segment whose control polygon is
    /// longest (ties go to the lowest index) at `t = 0.5`. A path without
    /// segments (a single node) is padded with copies of its node. Returns
    /// the path unchanged if it already has `count` or more nodes.
    #[must_use]
    pub fn subdivided_to(&self, count: usize) -> PathValue {
        let count = count.min(Self::MAX_NODES);
        let mut out = self.clone();
        while out.nodes.len() < count {
            if out.segment_count() == 0 {
                let node = PathNode {
                    tan_in: DVec2::ZERO,
                    tan_out: DVec2::ZERO,
                    ..out.nodes[0]
                };
                out.nodes.resize(count, node);
                break;
            }
            let mut best = 0;
            let mut best_len = -1.0;
            for i in 0..out.segment_count() {
                let [a, b, c, d] = out.segment(i).expect("in range");
                let len = a.distance(b) + b.distance(c) + c.distance(d);
                if len > best_len {
                    best = i;
                    best_len = len;
                }
            }
            out = out
                .split_segment(best, 0.5)
                .expect("segment exists and count is below the cap");
        }
        out
    }

    /// The same closed path starting at node `index` (AE's "Set First
    /// Vertex"): the geometry is unchanged, only the node order rotates, so
    /// a morph to or from it pairs nodes differently.
    pub fn with_first_vertex(&self, index: usize) -> Result<PathValue, PathError> {
        let len = self.nodes.len();
        if index >= len {
            return Err(PathError::NoSuchNode { index, len });
        }
        if !self.closed && index != 0 {
            return Err(PathError::OpenPath);
        }
        let mut nodes = self.nodes.clone();
        nodes.rotate_left(index);
        Ok(PathValue {
            closed: self.closed,
            nodes,
        })
    }

    /// The path between `a` (at `p = 0`) and `b` (at `p = 1`); `p` may
    /// overshoot. The smaller path is subdivided to the larger's node
    /// count, then nodes are mixed component-wise by index. `closed` and
    /// the smooth flags hold `a`'s values. Results are clamped to
    /// ±[`PathValue::MAX_COORD`], so they are always valid.
    #[allow(clippy::many_single_char_names)] // a, b, p as in the design note.
    pub fn morph(a: &PathValue, b: &PathValue, p: f64) -> PathValue {
        let n = a.nodes.len().max(b.nodes.len());
        let a2;
        let b2;
        let (a, b) = match a.nodes.len().cmp(&b.nodes.len()) {
            std::cmp::Ordering::Less => {
                a2 = a.subdivided_to(n);
                (&a2, b)
            }
            std::cmp::Ordering::Greater => {
                b2 = b.subdivided_to(n);
                (a, &b2)
            }
            std::cmp::Ordering::Equal => (a, b),
        };
        let m = |x: f64, y: f64| {
            let v = x * (1.0 - p) + y * p;
            if v.is_finite() {
                v.clamp(-Self::MAX_COORD, Self::MAX_COORD)
            } else {
                x
            }
        };
        let mv = |x: DVec2, y: DVec2| DVec2::new(m(x.x, y.x), m(x.y, y.y));
        let nodes = a
            .nodes
            .iter()
            .zip(&b.nodes)
            .map(|(na, nb)| PathNode {
                point: mv(na.point, nb.point),
                tan_in: mv(na.tan_in, nb.tan_in),
                tan_out: mv(na.tan_out, nb.tan_out),
                smooth: na.smooth,
            })
            .collect();
        PathValue {
            closed: a.closed,
            nodes,
        }
    }
}

fn is_pos_zero(v: &[f64; 2]) -> bool {
    v[0].to_bits() == 0 && v[1].to_bits() == 0
}

#[allow(clippy::trivially_copy_pass_by_ref)] // serde's skip_serializing_if signature.
fn is_false(b: &bool) -> bool {
    !*b
}

#[derive(Serialize, Deserialize)]
struct NodeRepr {
    p: [f64; 2],
    #[serde(rename = "in", default, skip_serializing_if = "is_pos_zero")]
    tan_in: [f64; 2],
    #[serde(default, skip_serializing_if = "is_pos_zero")]
    out: [f64; 2],
    #[serde(default, skip_serializing_if = "is_false")]
    smooth: bool,
}

#[derive(Serialize, Deserialize)]
struct PathRepr {
    #[serde(default)]
    closed: bool,
    nodes: Vec<NodeRepr>,
}

impl TryFrom<PathRepr> for PathValue {
    type Error = PathError;

    fn try_from(r: PathRepr) -> Result<Self, PathError> {
        PathValue::new(
            r.closed,
            r.nodes
                .into_iter()
                .map(|n| PathNode {
                    point: DVec2::from(n.p),
                    tan_in: DVec2::from(n.tan_in),
                    tan_out: DVec2::from(n.out),
                    smooth: n.smooth,
                })
                .collect(),
        )
    }
}

impl From<PathValue> for PathRepr {
    fn from(v: PathValue) -> Self {
        PathRepr {
            closed: v.closed,
            nodes: v
                .nodes
                .into_iter()
                .map(|n| NodeRepr {
                    p: n.point.to_array(),
                    tan_in: n.tan_in.to_array(),
                    out: n.tan_out.to_array(),
                    smooth: n.smooth,
                })
                .collect(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;

    fn v(x: f64, y: f64) -> DVec2 {
        DVec2::new(x, y)
    }

    fn square() -> PathValue {
        PathValue::polygon(&[v(0.0, 0.0), v(100.0, 0.0), v(100.0, 100.0), v(0.0, 100.0)]).unwrap()
    }

    /// Samples every segment of `p` at `k` parameters.
    fn samples(p: &PathValue, k: usize) -> Vec<DVec2> {
        (0..p.segment_count())
            .flat_map(|i| (0..=k).map(move |j| (i, j as f64 / k as f64)))
            .map(|(i, t)| p.point_at(i, t).unwrap())
            .collect()
    }

    /// Largest distance from a sample of `a` to the curve `b` (closest
    /// point by dense sampling, then a local ternary search).
    fn near_curve(a: &PathValue, b: &PathValue) -> f64 {
        samples(a, 20)
            .iter()
            .map(|p| {
                let mut best = f64::MAX;
                for j in 0..b.segment_count() {
                    let d = |t: f64| b.point_at(j, t).unwrap().distance(*p);
                    let k = 256;
                    let t0 = (0..=k)
                        .map(|i| f64::from(i) / f64::from(k))
                        .min_by(|x, y| d(*x).total_cmp(&d(*y)))
                        .unwrap();
                    let (mut lo, mut hi) =
                        ((t0 - 2.0 / 256.0).max(0.0), (t0 + 2.0 / 256.0).min(1.0));
                    for _ in 0..100 {
                        let m1 = lo + (hi - lo) / 3.0;
                        let m2 = hi - (hi - lo) / 3.0;
                        if d(m1) < d(m2) {
                            hi = m2;
                        } else {
                            lo = m1;
                        }
                    }
                    best = best.min(d(lo)).min(d(t0));
                }
                if b.segment_count() == 0 {
                    best = p.distance(b.nodes()[0].point);
                }
                best
            })
            .fold(0.0, f64::max)
    }

    /// Points and handles only (smooth flags are an editing hint).
    fn geom(p: &PathValue) -> Vec<[DVec2; 3]> {
        p.nodes()
            .iter()
            .map(|n| [n.point, n.tan_in, n.tan_out])
            .collect()
    }

    #[test]
    fn validation() {
        assert_eq!(
            PathValue::new(false, vec![]),
            Err(PathError::NodeCount { got: 0 })
        );
        let many = vec![PathNode::corner(DVec2::ZERO); PathValue::MAX_NODES + 1];
        assert!(matches!(
            PathValue::new(false, many),
            Err(PathError::NodeCount { .. })
        ));
        let bad_handle = PathNode {
            tan_out: v(f64::NAN, 0.0),
            ..PathNode::corner(DVec2::ZERO)
        };
        assert_eq!(
            PathValue::new(true, vec![PathNode::corner(DVec2::ZERO), bad_handle]),
            Err(PathError::NonFinite { index: 1 })
        );
        let far = PathNode {
            tan_in: v(0.0, 2.0e6),
            ..PathNode::corner(DVec2::ZERO)
        };
        assert_eq!(
            PathValue::new(true, vec![far]),
            Err(PathError::OutOfRange { index: 0 })
        );
        let inf = PathNode::corner(v(f64::INFINITY, 0.0));
        assert_eq!(
            PathValue::new(true, vec![inf]),
            Err(PathError::NonFinite { index: 0 })
        );
    }

    #[test]
    fn json_shape_and_defaults() {
        let p = PathValue::new(
            true,
            vec![
                PathNode::corner(v(1.0, 2.0)),
                PathNode::with_handles(v(3.0, 4.0), v(-1.0, 0.0), v(1.0, 0.0)),
            ],
        )
        .unwrap();
        let json = serde_json::to_string(&p).unwrap();
        assert_eq!(
            json,
            r#"{"closed":true,"nodes":[{"p":[1.0,2.0]},{"p":[3.0,4.0],"in":[-1.0,0.0],"out":[1.0,0.0],"smooth":true}]}"#
        );
        let back: PathValue = serde_json::from_str(&json).unwrap();
        assert_eq!(back, p);
        // `closed` defaults to false; a negative zero survives.
        let z: PathValue =
            serde_json::from_str(r#"{"nodes":[{"p":[0,0],"in":[-0.0,0]}]}"#).unwrap();
        assert!(!z.closed());
        assert_eq!(z.nodes()[0].tan_in.x.to_bits(), (-0.0f64).to_bits());
        assert!(
            serde_json::to_string(&z)
                .unwrap()
                .contains(r#""in":[-0.0,0.0]"#)
        );
        for bad in [
            r#"{"closed":true,"nodes":[]}"#,
            r#"{"closed":true,"nodes":[{"p":[1e7,0]}]}"#,
            r#"{"closed":true,"nodes":[{"p":[0,0],"out":[0,-1e9]}]}"#,
            r#"{"closed":true,"nodes":[{"in":[0,0]}]}"#,
            r#"{"closed":true,"nodes":"many"}"#,
        ] {
            assert!(serde_json::from_str::<PathValue>(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn segments() {
        let sq = square();
        assert_eq!(sq.segment_count(), 4);
        assert_eq!(sq.with_closed(false).segment_count(), 3);
        let one = PathValue::new(true, vec![PathNode::corner(DVec2::ZERO)]).unwrap();
        assert_eq!(one.segment_count(), 0);
        assert_eq!(sq.segment(3).unwrap()[3], v(0.0, 0.0));
        assert_eq!(sq.point_at(0, 0.5).unwrap(), v(50.0, 0.0));
    }

    #[test]
    fn split_keeps_the_shape_and_the_existing_points() {
        let curvy = PathValue::new(
            true,
            vec![
                PathNode::with_handles(v(0.0, 0.0), v(0.0, 30.0), v(0.0, -30.0)),
                PathNode::with_handles(v(100.0, 0.0), v(-20.0, -40.0), v(20.0, 40.0)),
                PathNode::corner(v(50.0, 80.0)),
            ],
        )
        .unwrap();
        let split = curvy.split_segment(1, 0.3).unwrap();
        assert_eq!(split.len(), 4);
        assert_eq!(split.nodes()[0].point, curvy.nodes()[0].point);
        assert_eq!(split.nodes()[1].point, curvy.nodes()[1].point);
        assert_eq!(split.nodes()[3].point, curvy.nodes()[2].point);
        assert!(
            split.nodes()[2]
                .point
                .distance(curvy.point_at(1, 0.3).unwrap())
                < 1e-9
        );
        assert!(near_curve(&split, &curvy) < 1e-6);
        assert!(near_curve(&curvy, &split) < 1e-6);
        assert!(matches!(
            curvy.split_segment(3, 0.5),
            Err(PathError::NoSuchSegment { .. })
        ));
    }

    #[test]
    fn subdivision_splits_the_longest_segment_first() {
        let tri = PathValue::polygon(&[v(0.0, 0.0), v(300.0, 0.0), v(0.0, 100.0)]).unwrap();
        let four = tri.subdivided_to(4);
        assert_eq!(four.len(), 4);
        // The longest edge is 1 → 2 (316), so the new node is its midpoint.
        assert_eq!(four.nodes()[2].point, v(150.0, 50.0));
        // Ties go to the lowest index: the square's first edge splits first.
        let five = square().subdivided_to(5);
        assert_eq!(five.nodes()[1].point, v(50.0, 0.0));
        let six = five.subdivided_to(6);
        assert_eq!(six.nodes()[3].point, v(100.0, 50.0));
        // A single node is padded.
        let dot = PathValue::new(false, vec![PathNode::corner(v(5.0, 5.0))]).unwrap();
        let padded = dot.subdivided_to(3);
        assert_eq!(padded.len(), 3);
        assert!(padded.nodes().iter().all(|n| n.point == v(5.0, 5.0)));
        assert_eq!(square().subdivided_to(2), square());
    }

    #[test]
    fn set_first_vertex() {
        let sq = square();
        let r = sq.with_first_vertex(2).unwrap();
        assert_eq!(r.nodes()[0].point, v(100.0, 100.0));
        assert_eq!(r.nodes()[3].point, v(100.0, 0.0));
        assert!(near_curve(&r, &sq) < 1e-9);
        assert_eq!(
            sq.with_first_vertex(4),
            Err(PathError::NoSuchNode { index: 4, len: 4 })
        );
        assert_eq!(
            sq.with_closed(false).with_first_vertex(1),
            Err(PathError::OpenPath)
        );
    }

    #[test]
    fn morph_is_exact_at_the_keys() {
        let a = square();
        let b = PathValue::polygon(&[v(10.0, 10.0), v(90.0, 20.0), v(50.0, 90.0)]).unwrap();
        // Same count: exact.
        let a2 = a.with_first_vertex(1).unwrap();
        assert_eq!(PathValue::morph(&a, &a2, 0.0), a);
        assert_eq!(PathValue::morph(&a, &a2, 1.0), a2);
        // Different counts: b is subdivided, so p = 1 gives b's shape with
        // a's count.
        let at0 = PathValue::morph(&a, &b, 0.0);
        let at1 = PathValue::morph(&a, &b, 1.0);
        assert_eq!(at0, a);
        assert_eq!(geom(&at1), geom(&b.subdivided_to(4)));
        assert!(near_curve(&at1, &b) < 1e-9);
        // And the other way around.
        let back0 = PathValue::morph(&b, &a, 0.0);
        assert_eq!(back0.len(), 4);
        assert!(near_curve(&back0, &b) < 1e-9);
        // Halfway: mixed points; closed and smooth follow the first key.
        let mid = PathValue::morph(&a, &a.with_closed(false), 0.5);
        assert!(mid.closed());
        // Overshoot stays within the coordinate cap.
        let far = PathValue::polygon(&[v(9.0e5, 0.0)]).unwrap();
        let near = PathValue::polygon(&[v(0.0, 0.0)]).unwrap();
        let over = PathValue::morph(&near, &far, 1.5);
        assert_eq!(over.nodes()[0].point.x, PathValue::MAX_COORD);
    }

    fn arb_path() -> impl Strategy<Value = PathValue> {
        let coord = -1000.0..1000.0f64;
        let node = (
            coord.clone(),
            coord.clone(),
            coord.clone(),
            coord.clone(),
            coord.clone(),
            coord,
        )
            .prop_map(|(x, y, ix, iy, ox, oy)| PathNode {
                point: v(x, y),
                tan_in: v(ix, iy),
                tan_out: v(ox, oy),
                smooth: false,
            });
        (any::<bool>(), prop::collection::vec(node, 1..12))
            .prop_map(|(closed, nodes)| PathValue::new(closed, nodes).unwrap())
    }

    proptest! {
        #[test]
        fn morph_properties(a in arb_path(), b in arb_path(), p in 0.0..1.0f64) {
            let n = a.len().max(b.len());
            let m = PathValue::morph(&a, &b, p);
            prop_assert_eq!(m.len(), n);
            prop_assert_eq!(geom(&PathValue::morph(&a, &b, 0.0)), geom(&a.subdivided_to(n)));
            prop_assert_eq!(geom(&PathValue::morph(&a, &b, 1.0)), geom(&b.subdivided_to(n)));
            // Subdivision never moves existing nodes.
            let s = a.subdivided_to(n);
            for node in a.nodes() {
                prop_assert!(s.nodes().iter().any(|q| q.point == node.point));
            }
            // Round trip through JSON.
            let json = serde_json::to_string(&m).unwrap();
            prop_assert_eq!(serde_json::from_str::<PathValue>(&json).unwrap(), m);
        }

        /// One split keeps the shape exactly: the two halves trace the
        /// original segment's parameter ranges `[0, t]` and `[t, 1]`.
        #[test]
        fn split_preserves_geometry(a in arb_path(), seg in 0usize..12, t in 0.05..0.95f64) {
            prop_assume!(a.segment_count() > 0);
            let i = seg % a.segment_count();
            let s = a.split_segment(i, t).unwrap();
            prop_assert_eq!(s.segment_count(), a.segment_count() + 1);
            let scale = 1.0 + a.nodes().iter().map(|q| q.point.length() + q.tan_in.length() + q.tan_out.length()).fold(0.0, f64::max);
            for k in 0..=16 {
                let u = f64::from(k) / 16.0;
                let p1 = s.point_at(i, u).unwrap();
                let p2 = s.point_at(i + 1, u).unwrap();
                prop_assert!(p1.distance(a.point_at(i, t * u).unwrap()) < 1e-9 * scale);
                prop_assert!(p2.distance(a.point_at(i, t + (1.0 - t) * u).unwrap()) < 1e-9 * scale);
            }
        }
    }
}
