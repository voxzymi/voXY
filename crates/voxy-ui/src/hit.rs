//! Viewport layer picking (U-B): the topmost layer whose pixels lie under a
//! composition-space point. Used to target an effect drop at the layer under
//! the cursor. Pure over the evaluated composition, so it is unit-tested
//! headlessly; the screen↔composition mapping lives in `drops`.

use voxy_core::glam::{DAffine2, DVec2};
use voxy_core::{CompId, Document, EvaluatedContent, LayerId, Time};

/// A picked layer and its outline in composition pixels (the four corners of
/// its pixel rectangle, mapped through its world transform).
pub struct Pick {
    pub layer: LayerId,
    pub quad: [DVec2; 4],
}

/// The topmost layer at composition-pixel `point` in `comp` at `time`, with
/// its outline, or `None` if the point hits no layer (or falls on a layer
/// with no pixels, like an adjustment layer). A shape layer is hit only on
/// its drawn fills and strokes (exact geometry, fill rules, caps, joins and
/// dashes); its outline is its bounds.
pub fn pick(doc: &Document, comp: CompId, time: Time, point: DVec2) -> Option<Pick> {
    let eval = voxy_core::evaluate(doc, comp, time)?;
    // `layers` is bottom-first; the topmost hit wins, so walk it in reverse.
    eval.layers.iter().rev().find_map(|l| {
        let (min, size) = content_rect(&l.content)?;
        if l.world.matrix2.determinant().abs() < 1e-12 {
            return None;
        }
        let local = l.world.inverse().transform_point2(point);
        let inside = match &l.content {
            EvaluatedContent::Shape { items } => voxy_vector::hit_test(items, local).is_some(),
            _ => {
                local.x >= min.x
                    && local.y >= min.y
                    && local.x <= min.x + size.x
                    && local.y <= min.y + size.y
            }
        };
        inside.then(|| Pick {
            layer: l.id,
            quad: corners(l.world, min, size),
        })
    })
}

/// The outline of `layer` in composition pixels, if it has pixels.
pub fn layer_quad(doc: &Document, comp: CompId, time: Time, layer: LayerId) -> Option<[DVec2; 4]> {
    let eval = voxy_core::evaluate(doc, comp, time)?;
    let l = eval.layers.iter().find(|l| l.id == layer)?;
    let (min, size) = content_rect(&l.content)?;
    Some(corners(l.world, min, size))
}

/// The four corners of the rectangle at `min` of `size` (layer-local)
/// mapped through `world` into composition pixels.
fn corners(world: DAffine2, min: DVec2, size: DVec2) -> [DVec2; 4] {
    [
        DVec2::ZERO,
        DVec2::new(size.x, 0.0),
        size,
        DVec2::new(0.0, size.y),
    ]
    .map(|p| world.transform_point2(min + p))
}

/// A layer's local pixel size, when it has pixels. An adjustment layer (no
/// pixels of its own), a source whose size is unknown and a shape layer
/// (whose pixels do not start at the origin; see [`content_rect`]) return
/// `None`.
pub fn content_size(content: &EvaluatedContent) -> Option<DVec2> {
    match content {
        EvaluatedContent::Solid { size, .. } | EvaluatedContent::Precomp { size, .. } => {
            Some(*size)
        }
        EvaluatedContent::Image { size, .. }
        | EvaluatedContent::Video { size, .. }
        | EvaluatedContent::Placeholder { size } => *size,
        EvaluatedContent::Adjustment | EvaluatedContent::Shape { .. } => None,
    }
}

/// Where a layer's pixels lie in layer-local pixels (origin and size): the
/// content rectangle from the origin, or a shape layer's drawn bounds
/// (strokes included). `None` when it has no pixels.
pub fn content_rect(content: &EvaluatedContent) -> Option<(DVec2, DVec2)> {
    match content {
        EvaluatedContent::Shape { items } => {
            let r = voxy_vector::layer_bounds(items)?;
            Some((DVec2::new(r.x0, r.y0), DVec2::new(r.width(), r.height())))
        }
        other => content_size(other).map(|s| (DVec2::ZERO, s)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use voxy_core::command::{AddImageLayer, AddSolidLayer, SetProperty};
    use voxy_core::{CompSettings, Document, History, LinearRgba, Value};

    fn comp_doc() -> (History, CompId) {
        let settings = CompSettings {
            name: "Main".into(),
            width: 200,
            height: 100,
            ..CompSettings::default()
        };
        let h = History::new(Document::with_comp("Hit", settings));
        let c = h.current().main_comp.expect("comp");
        (h, c)
    }

    #[test]
    fn picks_the_topmost_layer_under_the_point() {
        let (mut h, c) = comp_doc();
        // Bottom: a 200x100 image covering the whole comp.
        h.execute(AddImageLayer {
            comp: c,
            path: "media/bg.png".into(),
            pixel_size: [200, 100],
            index: 0,
        })
        .unwrap();
        let bottom = h.current().comp(c).unwrap().layers[0].id;
        // Top: a small 40x40 solid at the layer origin.
        h.execute(AddSolidLayer {
            comp: c,
            name: None,
            color: LinearRgba::WHITE,
            index: 0,
        })
        .unwrap();
        let top = h.current().comp(c).unwrap().layers[0].id;
        // Shrink the solid to 40x40 so it does not cover everything.
        let size_prop = h
            .current()
            .find_layer(top)
            .and_then(|(_, m)| match &m.kind {
                voxy_core::LayerKind::Solid { size, .. } => Some(size.id),
                _ => None,
            })
            .expect("solid size prop");
        h.execute(SetProperty {
            prop: size_prop,
            time: Time::ZERO,
            value: Value::Vec2(DVec2::new(40.0, 40.0)),
        })
        .unwrap();

        let doc = h.current();
        // A point inside the small solid (near the origin) hits the top layer.
        assert_eq!(
            pick(doc, c, Time::ZERO, DVec2::new(10.0, 10.0)).map(|p| p.layer),
            Some(top)
        );
        // A point outside the solid but inside the image hits the image.
        assert_eq!(
            pick(doc, c, Time::ZERO, DVec2::new(150.0, 80.0)).map(|p| p.layer),
            Some(bottom)
        );
        // A point outside the composition hits nothing.
        assert_eq!(
            pick(doc, c, Time::ZERO, DVec2::new(400.0, 400.0)).map(|p| p.layer),
            None
        );
    }

    #[test]
    fn an_adjustment_layer_is_not_picked() {
        use voxy_core::command::AddAdjustmentLayer;
        let (mut h, c) = comp_doc();
        h.execute(AddAdjustmentLayer {
            comp: c,
            name: None,
            index: 0,
        })
        .unwrap();
        // Nothing with pixels under the point → None, even though a layer
        // covers it conceptually.
        assert_eq!(
            pick(h.current(), c, Time::ZERO, DVec2::new(50.0, 50.0)).map(|p| p.layer),
            None
        );
    }

    #[test]
    fn shape_layers_are_picked_on_their_drawn_geometry() {
        use voxy_core::command::AddShapeLayer;
        let (mut h, c) = comp_doc();
        h.execute(AddShapeLayer {
            comp: c,
            template: voxy_core::ShapeTemplate::Ellipse {
                center: DVec2::ZERO,
                size: DVec2::new(80.0, 40.0),
            },
            name: None,
            index: 0,
        })
        .unwrap();
        let doc = h.current();
        let shape = doc.comp(c).unwrap().layers[0].id;
        // The layer sits at the comp centre (100, 50).
        let at = |x: f64, y: f64| pick(doc, c, Time::ZERO, DVec2::new(x, y)).map(|p| p.layer);
        assert_eq!(at(100.0, 50.0), Some(shape), "the centre");
        assert_eq!(at(135.0, 50.0), Some(shape), "inside near the right edge");
        // Inside the bounds but outside the ellipse: nothing under it.
        assert_eq!(at(62.0, 32.0), None, "a bounds corner is not the shape");
        let quad = layer_quad(doc, c, Time::ZERO, shape).unwrap();
        let (lo, hi) = quad
            .iter()
            .fold((DVec2::INFINITY, DVec2::NEG_INFINITY), |(a, b), p| {
                (a.min(*p), b.max(*p))
            });
        assert!(lo.abs_diff_eq(DVec2::new(60.0, 30.0), 1e-9), "{lo}");
        assert!(hi.abs_diff_eq(DVec2::new(140.0, 70.0), 1e-9), "{hi}");
    }
}
