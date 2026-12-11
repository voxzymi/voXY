//! Shape layer commands (design-shapes §8). Each is one undo step; path
//! node drags merge through their [`MergeKey`]. Animatable values are
//! edited with the ordinary [`super::SetProperty`].

use std::borrow::Cow;
use std::sync::Arc;

use glam::DVec2;

use super::{Command, CommandError, CommandReport, insert_layer, new_layer};
use crate::document::Document;
use crate::id::{CompId, LayerId, PropId, ShapeItemId};
use crate::layer::{LayerKind, Transform};
use crate::path::{PathNode, PathValue};
use crate::property::{Property, keys};
use crate::shape_layer::{
    Dash, Fill, FillRule, Geometry, LineCap, LineJoin, MAX_DASHES, MAX_ITEMS, ShapeItem,
    ShapeTemplate, StarKind, Stroke,
};
use crate::time::Time;
use crate::value::Value;

use super::MergeKey;

#[allow(clippy::needless_pass_by_value)] // IDs are Copy; callers pass them by value.
fn not_found(what: impl ToString) -> CommandError {
    CommandError::NotFound(what.to_string())
}

/// The items of shape layer `layer`, mutably.
fn items_mut(doc: &mut Document, layer: LayerId) -> Result<&mut Vec<ShapeItem>, CommandError> {
    let l = doc.layer_mut(layer).ok_or_else(|| not_found(layer))?;
    match &mut l.kind {
        LayerKind::Shape { items } => Ok(items),
        _ => Err(CommandError::Invalid(format!(
            "{layer} is not a shape layer"
        ))),
    }
}

fn item_mut(
    doc: &mut Document,
    layer: LayerId,
    item: ShapeItemId,
) -> Result<&mut ShapeItem, CommandError> {
    items_mut(doc, layer)?
        .iter_mut()
        .find(|i| i.id == item)
        .ok_or_else(|| not_found(item))
}

/// Checks that every one of `ids` is an item of `items`, each once.
fn check_ids(items: &[ShapeItem], ids: &[ShapeItemId]) -> Result<(), CommandError> {
    if ids.is_empty() {
        return Err(CommandError::Invalid("no shape items given".into()));
    }
    for (k, id) in ids.iter().enumerate() {
        if !items.iter().any(|i| i.id == *id) {
            return Err(not_found(id));
        }
        if ids[..k].contains(id) {
            return Err(CommandError::Invalid(format!("{id} is listed twice")));
        }
    }
    Ok(())
}

/// `"<base> <n>"` with the smallest `n ≥ 1` no item uses.
fn new_item_name(items: &[ShapeItem], base: &str) -> String {
    // At most `items.len() + 1` candidates: one of them is free.
    (1..=items.len() as u64 + 1)
        .map(|n| format!("{base} {n}"))
        .find(|c| !items.iter().any(|i| &i.name == c))
        .expect("more candidates than items")
}

fn new_item(doc: &mut Document, name: String, template: &ShapeTemplate) -> ShapeItem {
    ShapeItem::new(&mut || doc.alloc_id::<u64>(), name, template)
}

/// Adds a shape layer with one item from `template`, on top of the layer at
/// `index` (0 is the top). The layer sits at the composition centre with
/// anchor (0, 0), so an item centred on (0, 0) appears centred. The new
/// layer and item are reported, so the UI can select them.
#[derive(Debug, Clone)]
pub struct AddShapeLayer {
    pub comp: CompId,
    pub template: ShapeTemplate,
    pub name: Option<String>,
    pub index: usize,
}

impl Command for AddShapeLayer {
    fn label(&self) -> Cow<'static, str> {
        "Add Shape Layer".into()
    }

    fn apply(&self, doc: &mut Document) -> Result<(), CommandError> {
        self.apply_reported(doc, &mut CommandReport::default())
    }

    fn apply_reported(
        &self,
        doc: &mut Document,
        report: &mut CommandReport,
    ) -> Result<(), CommandError> {
        let c = doc.comp(self.comp).ok_or_else(|| not_found(self.comp))?;
        let center = DVec2::new(f64::from(c.width), f64::from(c.height)) / 2.0;
        let duration = c.duration;
        let n = c
            .layers
            .iter()
            .filter(|l| matches!(l.kind, LayerKind::Shape { .. }))
            .count();
        let name = self
            .name
            .clone()
            .unwrap_or_else(|| format!("Shape Layer {}", n + 1));
        let id: LayerId = doc.alloc_id();
        let transform = Transform::new(&mut || doc.alloc_id(), DVec2::ZERO, center);
        let item_name = format!("{} 1", self.template.base_name());
        let item = new_item(doc, item_name, &self.template);
        report.created_shape_items.push(item.id);
        let layer = new_layer(
            id,
            name,
            LayerKind::Shape { items: vec![item] },
            duration,
            transform,
        );
        insert_layer(doc, self.comp, self.index, layer)?;
        report.created_layers.push(id);
        Ok(())
    }
}

/// Adds an item from `template` at `index` in the layer's list (0 is the
/// top).
#[derive(Debug, Clone)]
pub struct AddShapeItem {
    pub layer: LayerId,
    pub template: ShapeTemplate,
    pub index: usize,
}

impl Command for AddShapeItem {
    fn label(&self) -> Cow<'static, str> {
        format!("Add {}", self.template.base_name()).into()
    }

    fn apply(&self, doc: &mut Document) -> Result<(), CommandError> {
        self.apply_reported(doc, &mut CommandReport::default())
    }

    fn apply_reported(
        &self,
        doc: &mut Document,
        report: &mut CommandReport,
    ) -> Result<(), CommandError> {
        let items = items_mut(doc, self.layer)?;
        if items.len() >= MAX_ITEMS {
            return Err(CommandError::Invalid(format!(
                "a shape layer holds at most {MAX_ITEMS} items"
            )));
        }
        let name = new_item_name(items, self.template.base_name());
        let item = new_item(doc, name, &self.template);
        report.created_shape_items.push(item.id);
        let items = items_mut(doc, self.layer)?;
        let index = self.index.min(items.len());
        items.insert(index, item);
        Ok(())
    }
}

/// Removes items. Removing the last one leaves an empty shape layer.
#[derive(Debug, Clone)]
pub struct RemoveShapeItems {
    pub layer: LayerId,
    pub items: Vec<ShapeItemId>,
}

impl Command for RemoveShapeItems {
    fn label(&self) -> Cow<'static, str> {
        if self.items.len() == 1 {
            "Delete Shape"
        } else {
            "Delete Shapes"
        }
        .into()
    }

    fn apply(&self, doc: &mut Document) -> Result<(), CommandError> {
        let items = items_mut(doc, self.layer)?;
        check_ids(items, &self.items)?;
        items.retain(|i| !self.items.contains(&i.id));
        Ok(())
    }
}

/// Duplicates items: each copy (new IDs, a numbered name) goes directly
/// above its original.
#[derive(Debug, Clone)]
pub struct DuplicateShapeItems {
    pub layer: LayerId,
    pub items: Vec<ShapeItemId>,
}

impl Command for DuplicateShapeItems {
    fn label(&self) -> Cow<'static, str> {
        if self.items.len() == 1 {
            "Duplicate Shape"
        } else {
            "Duplicate Shapes"
        }
        .into()
    }

    fn apply(&self, doc: &mut Document) -> Result<(), CommandError> {
        self.apply_reported(doc, &mut CommandReport::default())
    }

    fn apply_reported(
        &self,
        doc: &mut Document,
        report: &mut CommandReport,
    ) -> Result<(), CommandError> {
        let items = items_mut(doc, self.layer)?.clone();
        check_ids(&items, &self.items)?;
        if items.len() + self.items.len() > MAX_ITEMS {
            return Err(CommandError::Invalid(format!(
                "a shape layer holds at most {MAX_ITEMS} items"
            )));
        }
        let mut out = Vec::with_capacity(items.len() + self.items.len());
        for item in &items {
            if self.items.contains(&item.id) {
                let mut copy = item.clone();
                copy.renumber(&mut || doc.alloc_id::<u64>());
                copy.name = super::numbered_name(&item.name, &|n: &str| {
                    items.iter().chain(&out).any(|i: &ShapeItem| i.name == n)
                });
                report.created_shape_items.push(copy.id);
                out.push(copy);
            }
            out.push(item.clone());
        }
        *items_mut(doc, self.layer)? = out;
        Ok(())
    }
}

/// Moves an item to `index` in the list (0 is the top).
#[derive(Debug, Clone)]
pub struct ReorderShapeItem {
    pub layer: LayerId,
    pub item: ShapeItemId,
    pub index: usize,
}

impl Command for ReorderShapeItem {
    fn label(&self) -> Cow<'static, str> {
        "Reorder Shape".into()
    }

    fn apply(&self, doc: &mut Document) -> Result<(), CommandError> {
        let items = items_mut(doc, self.layer)?;
        let from = items
            .iter()
            .position(|i| i.id == self.item)
            .ok_or_else(|| not_found(self.item))?;
        let item = items.remove(from);
        let index = self.index.min(items.len());
        items.insert(index, item);
        Ok(())
    }
}

#[derive(Debug, Clone)]
pub struct RenameShapeItem {
    pub layer: LayerId,
    pub item: ShapeItemId,
    pub name: String,
}

impl Command for RenameShapeItem {
    fn label(&self) -> Cow<'static, str> {
        "Rename Shape".into()
    }

    fn apply(&self, doc: &mut Document) -> Result<(), CommandError> {
        let name = self.name.trim();
        if name.is_empty() {
            return Err(CommandError::Invalid("a shape needs a name".into()));
        }
        name.clone_into(&mut item_mut(doc, self.layer, self.item)?.name);
        Ok(())
    }
}

/// Shows or hides items.
#[derive(Debug, Clone)]
pub struct SetShapeItemsVisible {
    pub layer: LayerId,
    pub items: Vec<ShapeItemId>,
    pub visible: bool,
}

impl Command for SetShapeItemsVisible {
    fn label(&self) -> Cow<'static, str> {
        if self.visible {
            "Show Shape"
        } else {
            "Hide Shape"
        }
        .into()
    }

    fn apply(&self, doc: &mut Document) -> Result<(), CommandError> {
        let items = items_mut(doc, self.layer)?;
        check_ids(items, &self.items)?;
        for i in items.iter_mut().filter(|i| self.items.contains(&i.id)) {
            i.visible = self.visible;
        }
        Ok(())
    }
}

/// Adds or removes the fill of items. A new fill gets default properties
/// (white, opaque, nonzero); an existing one is kept as it is.
#[derive(Debug, Clone)]
pub struct SetFill {
    pub layer: LayerId,
    pub items: Vec<ShapeItemId>,
    pub enabled: bool,
}

impl Command for SetFill {
    fn label(&self) -> Cow<'static, str> {
        if self.enabled {
            "Add Fill"
        } else {
            "Remove Fill"
        }
        .into()
    }

    fn apply(&self, doc: &mut Document) -> Result<(), CommandError> {
        check_ids(items_mut(doc, self.layer)?, &self.items)?;
        for &id in &self.items {
            let has = item_mut(doc, self.layer, id)?.fill.is_some();
            let fill = match (self.enabled, has) {
                (true, false) => Some(Fill::new(
                    &mut || doc.alloc_id(),
                    crate::color::LinearRgba::WHITE,
                )),
                (false, _) => None,
                (true, true) => continue,
            };
            item_mut(doc, self.layer, id)?.fill = fill;
        }
        Ok(())
    }
}

/// Adds or removes the stroke of items. A new stroke gets default
/// properties (black, 4 px, butt caps, miter joins, no dashes).
#[derive(Debug, Clone)]
pub struct SetStroke {
    pub layer: LayerId,
    pub items: Vec<ShapeItemId>,
    pub enabled: bool,
}

impl Command for SetStroke {
    fn label(&self) -> Cow<'static, str> {
        if self.enabled {
            "Add Stroke"
        } else {
            "Remove Stroke"
        }
        .into()
    }

    fn apply(&self, doc: &mut Document) -> Result<(), CommandError> {
        check_ids(items_mut(doc, self.layer)?, &self.items)?;
        for &id in &self.items {
            let has = item_mut(doc, self.layer, id)?.stroke.is_some();
            let stroke = match (self.enabled, has) {
                (true, false) => Some(Stroke::new(
                    &mut || doc.alloc_id(),
                    crate::color::LinearRgba::BLACK,
                    4.0,
                )),
                (false, _) => None,
                (true, true) => continue,
            };
            item_mut(doc, self.layer, id)?.stroke = stroke;
        }
        Ok(())
    }
}

/// Sets the number of dash lengths of an item's stroke: 0 removes dashes,
/// 1 to [`MAX_DASHES`] keeps existing lengths and adds default ones
/// (10 px) as needed.
#[derive(Debug, Clone)]
pub struct SetDashCount {
    pub layer: LayerId,
    pub item: ShapeItemId,
    pub count: usize,
}

impl Command for SetDashCount {
    fn label(&self) -> Cow<'static, str> {
        if self.count == 0 {
            "Remove Dashes"
        } else {
            "Set Dashes"
        }
        .into()
    }

    fn apply(&self, doc: &mut Document) -> Result<(), CommandError> {
        if self.count > MAX_DASHES {
            return Err(CommandError::Invalid(format!(
                "a dash pattern has at most {MAX_DASHES} lengths"
            )));
        }
        let mut stroke = item_mut(doc, self.layer, self.item)?
            .stroke
            .clone()
            .ok_or_else(|| CommandError::Invalid(format!("{} has no stroke", self.item)))?;
        stroke.dash = match (self.count, stroke.dash.take()) {
            (0, _) => None,
            (n, None) => Dash::new(&mut || doc.alloc_id(), &vec![10.0; n]),
            (n, Some(mut d)) => {
                d.lengths.truncate(n);
                while d.lengths.len() < n {
                    d.lengths.push(Property::builtin(
                        doc.alloc_id(),
                        keys::DASH_LENGTH,
                        Value::Scalar(10.0),
                    ));
                }
                Some(d)
            }
        };
        item_mut(doc, self.layer, self.item)?.stroke = Some(stroke);
        Ok(())
    }
}

/// A plain (not animatable) paint or geometry setting of several items.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum ShapeSetting {
    FillRule(FillRule),
    StrokeCap(LineCap),
    StrokeJoin(LineJoin),
    StarKind(StarKind),
}

/// Sets a fill rule, stroke cap or join, or star kind on items. Items that
/// lack the paint or are not stars make the command fail unchanged.
#[derive(Debug, Clone)]
pub struct SetShapeSetting {
    pub layer: LayerId,
    pub items: Vec<ShapeItemId>,
    pub setting: ShapeSetting,
}

impl Command for SetShapeSetting {
    fn label(&self) -> Cow<'static, str> {
        match self.setting {
            ShapeSetting::FillRule(_) => "Set Fill Rule",
            ShapeSetting::StrokeCap(_) => "Set Line Cap",
            ShapeSetting::StrokeJoin(_) => "Set Line Join",
            ShapeSetting::StarKind(_) => "Set Star Type",
        }
        .into()
    }

    fn apply(&self, doc: &mut Document) -> Result<(), CommandError> {
        let items = items_mut(doc, self.layer)?;
        check_ids(items, &self.items)?;
        for item in items.iter_mut().filter(|i| self.items.contains(&i.id)) {
            let missing = |what: &str| CommandError::Invalid(format!("{} has no {what}", item.id));
            match self.setting {
                ShapeSetting::FillRule(r) => {
                    item.fill.as_mut().ok_or_else(|| missing("fill"))?.rule = r;
                }
                ShapeSetting::StrokeCap(c) => {
                    item.stroke.as_mut().ok_or_else(|| missing("stroke"))?.cap = c;
                }
                ShapeSetting::StrokeJoin(j) => {
                    item.stroke.as_mut().ok_or_else(|| missing("stroke"))?.join = j;
                }
                ShapeSetting::StarKind(k) => match &mut item.geometry {
                    Geometry::Star { kind, .. } => *kind = k,
                    _ => return Err(missing("star geometry")),
                },
            }
        }
        Ok(())
    }
}

/// One edit of a path value's nodes.
#[derive(Debug, Clone, PartialEq)]
pub enum PathEdit {
    /// Moves nodes (with their handles) by `delta`. A drag sends the
    /// movement since its previous step; the steps merge.
    MoveNodes { nodes: Vec<usize>, delta: DVec2 },
    /// Replaces one node (handle drags); merges like a move.
    SetNode { index: usize, node: PathNode },
    /// Inserts a node on segment `segment` at `t` without changing the
    /// shape (exact de Casteljau split).
    Insert { segment: usize, t: f64 },
    /// Deletes nodes; at least one must remain.
    Delete { nodes: Vec<usize> },
    /// Sets the smooth flag (an editing hint; the geometry is unchanged).
    SetSmooth { nodes: Vec<usize>, smooth: bool },
    /// Closes or opens the path.
    SetClosed(bool),
    /// Rotates a closed path so node `index` comes first (fixes a twisting
    /// morph; the shape is unchanged).
    SetFirstVertex(usize),
}

impl PathEdit {
    fn apply(&self, path: &PathValue) -> Result<PathValue, CommandError> {
        let invalid = |e: crate::path::PathError| CommandError::Invalid(e.to_string());
        let len = path.len();
        let check = |nodes: &[usize]| {
            nodes.iter().try_for_each(|&index| {
                if index < len {
                    Ok(())
                } else {
                    Err(invalid(crate::path::PathError::NoSuchNode { index, len }))
                }
            })
        };
        let rebuild =
            |nodes: Vec<PathNode>, closed: bool| PathValue::new(closed, nodes).map_err(invalid);
        let mut nodes = path.nodes().to_vec();
        match self {
            PathEdit::MoveNodes {
                nodes: which,
                delta,
            } => {
                check(which)?;
                for (i, n) in nodes.iter_mut().enumerate() {
                    if which.contains(&i) {
                        n.point += *delta;
                    }
                }
                rebuild(nodes, path.closed())
            }
            PathEdit::SetNode { index, node } => {
                check(&[*index])?;
                nodes[*index] = *node;
                rebuild(nodes, path.closed())
            }
            PathEdit::Insert { segment, t } => path.split_segment(*segment, *t).map_err(invalid),
            PathEdit::Delete { nodes: which } => {
                check(which)?;
                let kept: Vec<PathNode> = nodes
                    .into_iter()
                    .enumerate()
                    .filter(|(i, _)| !which.contains(i))
                    .map(|(_, n)| n)
                    .collect();
                if kept.is_empty() {
                    return Err(CommandError::Invalid(
                        "a path keeps at least one node; delete the shape instead".into(),
                    ));
                }
                rebuild(kept, path.closed())
            }
            PathEdit::SetSmooth {
                nodes: which,
                smooth,
            } => {
                check(which)?;
                for &i in which {
                    nodes[i].smooth = *smooth;
                }
                rebuild(nodes, path.closed())
            }
            PathEdit::SetClosed(closed) => Ok(path.with_closed(*closed)),
            PathEdit::SetFirstVertex(i) => path.with_first_vertex(*i).map_err(invalid),
        }
    }

    fn label(&self) -> &'static str {
        match self {
            PathEdit::MoveNodes { .. } | PathEdit::SetNode { .. } => "Edit Path",
            PathEdit::Insert { .. } => "Add Vertex",
            PathEdit::Delete { .. } => "Delete Vertex",
            PathEdit::SetSmooth { .. } => "Convert Vertex",
            PathEdit::SetClosed(true) => "Close Path",
            PathEdit::SetClosed(false) => "Open Path",
            PathEdit::SetFirstVertex(_) => "Set First Vertex",
        }
    }
}

/// Edits the nodes of a path property at `time`: the value at `time` is
/// edited and written back as a user edit would (a keyframe at `time` if
/// the property is keyframed). Moves and node replacements merge while an
/// interaction is open.
#[derive(Debug, Clone)]
pub struct EditPathNodes {
    pub prop: PropId,
    pub time: Time,
    pub edit: PathEdit,
}

impl Command for EditPathNodes {
    fn label(&self) -> Cow<'static, str> {
        self.edit.label().into()
    }

    fn apply(&self, doc: &mut Document) -> Result<(), CommandError> {
        let prop = doc
            .property_mut(self.prop)
            .ok_or_else(|| not_found(self.prop))?;
        let Value::Path(path) = prop.value_at(self.time) else {
            return Err(CommandError::Invalid(format!(
                "{} is not a path property",
                self.prop
            )));
        };
        let edited = self.edit.apply(&path)?;
        prop.set_value_at(self.time, Value::Path(Arc::new(edited)))?;
        Ok(())
    }

    fn merge_key(&self) -> Option<MergeKey> {
        matches!(
            self.edit,
            PathEdit::MoveNodes { .. } | PathEdit::SetNode { .. }
        )
        .then_some(MergeKey {
            kind: "edit-path-nodes",
            target: self.prop.raw(),
        })
    }
}

/// Converts primitive items (rectangle, ellipse, star) to free paths with
/// their outline at `time` (design-shapes Q7: the current frame only).
/// Paths are left as they are. Animation of the converted geometry is
/// dropped, with a warning.
#[derive(Debug, Clone)]
pub struct ConvertToPath {
    pub layer: LayerId,
    pub items: Vec<ShapeItemId>,
    pub time: Time,
}

impl Command for ConvertToPath {
    fn label(&self) -> Cow<'static, str> {
        "Convert to Path".into()
    }

    fn apply(&self, doc: &mut Document) -> Result<(), CommandError> {
        self.apply_reported(doc, &mut CommandReport::default())
    }

    fn apply_reported(
        &self,
        doc: &mut Document,
        report: &mut CommandReport,
    ) -> Result<(), CommandError> {
        check_ids(items_mut(doc, self.layer)?, &self.items)?;
        let mut dropped = 0;
        for &id in &self.items {
            let item = item_mut(doc, self.layer, id)?;
            if matches!(item.geometry, Geometry::Path { .. }) {
                continue;
            }
            if item.geometry.properties().iter().any(|p| p.is_animated()) {
                dropped += 1;
            }
            let path = item.path_at(self.time);
            let geometry =
                Geometry::from_template(&mut || doc.alloc_id(), &ShapeTemplate::Path(path));
            item_mut(doc, self.layer, id)?.geometry = geometry;
        }
        if dropped > 0 {
            report.warnings.push(format!(
                "Converted at the current time: the shape animation of {dropped} item{} was dropped.",
                if dropped == 1 { "" } else { "s" }
            ));
        }
        Ok(())
    }
}
