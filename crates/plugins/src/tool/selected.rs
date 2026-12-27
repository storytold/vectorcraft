//! An event tells a tool with `doc.read` about the selected ruler guides, the selected objects,
//! the objects inside selected groups and layers, and the anchors of their paths near the pointer.
//! A tool that answers with a [`Transform`](super::Transform) works out its pivot and its snapping from them.

use std::collections::VecDeque;

use craft_geom::{Affine, Point, Rect};
use serde_json::{Value, json};
use vectorcraft_doc::{Document, Node, NodeId, NodeKind, SymbolBoxes};

use super::{Gesture, REACH};
use crate::objects::rect_json;

/// The maximum number of objects one event lists, including those inside groups and layers.
pub const MAX_SELECTION_OBJECTS: usize = 256;

/// Most anchors of the selection one event lists.
pub const MAX_SELECTION_ANCHORS: usize = 256;

/// The selection as a tool is told of it: measured once, for every event that sees the document and
/// the selection as they were then.
pub struct SelectedArt {
    /// How many objects are selected, one inside another selected one not counted.
    count: usize,
    guides: usize,
    bounds: Option<Rect>,
    objects: Vec<Value>,
    objects_omitted: bool,
    anchors: Vec<(NodeId, Point)>,
    anchors_missing: bool,
}

impl SelectedArt {
    /// Measures the selected objects `roots` in paint order. None is inside another selected object.
    /// The object list skips members that `hidden` reports as hidden by the view.
    /// When anchors are picked with Direct Selection, `picked` supplies the box of the anchors and
    /// any objects selected whole.
    pub fn new(doc: &Document, roots: &[NodeId], hidden: impl Fn(&Node) -> bool, picked: Option<Rect>) -> Self {
        let symbols = doc.symbol_boxes();
        let (objects, objects_omitted) = listed(doc, roots, &symbols, hidden);
        let whole = || roots.iter().filter_map(|id| shown_bounds(doc.node(*id)?, &symbols)).reduce(|a, b| a.union(b));
        let bounds = picked.or_else(whole);
        Self { count: roots.len(), guides: 0, bounds, objects, objects_omitted, anchors: Vec::new(), anchors_missing: false }
    }

    /// Records how many ruler guides are selected.
    pub fn with_guides(mut self, guides: usize) -> Self {
        self.guides = guides;
        self
    }

    /// Records anchors with the ids of their paths or compound paths and whether there are more.
    pub fn with_anchors(mut self, anchors: Vec<(NodeId, Point)>, anchors_missing: bool) -> Self {
        self.anchors = anchors;
        self.anchors_missing = anchors_missing;
        self
    }

    /// The input's `selection` for an event of `gesture`: the anchors are the ones within reach of
    /// its press or its pointer, the nearest first.
    pub(super) fn to_json(&self, gesture: &Gesture) -> Value {
        let reach = gesture.tolerance * REACH;
        let away = |p: Point| p.distance(gesture.press).min(p.distance(gesture.pos));
        let mut near: Vec<(f64, NodeId, Point)> = self.anchors.iter().map(|(id, p)| (away(*p), *id, *p)).filter(|(d, ..)| *d <= reach).collect();
        let omitted = near.len() > MAX_SELECTION_ANCHORS;
        if omitted {
            near.select_nth_unstable_by(MAX_SELECTION_ANCHORS, |a, b| a.0.total_cmp(&b.0));
            near.truncate(MAX_SELECTION_ANCHORS);
        }
        near.sort_by(|a, b| a.0.total_cmp(&b.0));
        let anchors: Vec<Value> = near.iter().map(|(_, id, p)| json!({"id": id.0, "p": [p.x, p.y]})).collect();
        json!({
            "count": self.count,
            "guides": self.guides,
            "bounds": rect_json(self.bounds),
            "objects": self.objects,
            "objectsOmitted": self.objects_omitted,
            "anchors": anchors,
            "anchorsOmitted": omitted || self.anchors_missing,
        })
    }
}

/// Lists `roots` before their drawn group and layer members ([`Node::drawn_children`]), level by level.
/// It skips members hidden by the view and reports whether the limit left any objects out.
fn listed(doc: &Document, roots: &[NodeId], symbols: &SymbolBoxes, hidden: impl Fn(&Node) -> bool) -> (Vec<Value>, bool) {
    let mut waiting: VecDeque<(&Node, Option<NodeId>)> =
        roots.iter().take(MAX_SELECTION_OBJECTS + 1).filter_map(|id| Some((doc.node(*id)?, None))).collect();
    // A selected object can be hidden itself, or inside a hidden layer or group.
    let drawn = |id: NodeId| doc.ancestry(id).is_some_and(|a| a.iter().all(|i| doc.node(*i).is_some_and(|n| n.visible && !hidden(n))));
    let mut objects = Vec::new();
    while let Some((n, parent)) = waiting.pop_front() {
        if objects.len() >= MAX_SELECTION_OBJECTS {
            return (objects, true);
        }
        let mut o = json!({"id": n.id.0, "type": type_name(n), "bounds": rect_json(shown_bounds(n, symbols))});
        if let Some(parent) = parent {
            o["parent"] = json!(parent.0);
        }
        objects.push(o);
        if matches!(n.kind, NodeKind::Group { .. } | NodeKind::Layer { .. }) && (parent.is_some() || drawn(n.id)) {
            waiting.extend(n.drawn_children().filter(|c| !hidden(c)).take(MAX_SELECTION_OBJECTS + 1).map(|c| (&**c, Some(n.id))));
        }
    }
    (objects, false)
}

/// Measures `n` for the selection box without applying the view's visibility settings.
fn shown_bounds(n: &Node, symbols: &SymbolBoxes) -> Option<Rect> {
    n.transform_bounds_in(symbols, Affine::IDENTITY, false)
}

/// What the input calls an object of this kind. Paths, compound paths, type, images and symbol
/// instances have the names a filter's input gives them.
fn type_name(n: &Node) -> &'static str {
    match &n.kind {
        NodeKind::Layer { .. } => "layer",
        NodeKind::Group { .. } => "group",
        NodeKind::Path { .. } => "path",
        NodeKind::Compound { .. } => "compound",
        NodeKind::Text(_) => "type",
        NodeKind::Image(_) => "image",
        NodeKind::SymbolInstance { .. } => "symbolInstance",
        NodeKind::Blend { .. } => "blend",
        NodeKind::Envelope { .. } => "envelope",
        NodeKind::Mesh(_) => "mesh",
        NodeKind::Repeat(_) => "repeat",
        NodeKind::PlacedDocument(_) => "placedDocument",
        NodeKind::Intertwine { .. } => "intertwine",
        NodeKind::RulerGuide { .. } => "guide",
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use vectorcraft_doc::{Appearance, LayerColor};

    use super::super::EventKind;
    use super::*;

    fn hover(at: Point) -> Gesture {
        Gesture {
            kind: EventKind::Hover,
            press: at,
            pos: at,
            shift: false,
            alt: false,
            cmd: false,
            pressure: 1.0,
            steps: [0, 0],
            tolerance: 1.0,
            moved: false,
        }
    }

    fn square(doc: &mut Document, at: f64) -> Node {
        Node::path(doc.alloc_id(), craft_geom::shapes::rectangle(Rect::new(at, at, at + 10.0, at + 10.0)), Appearance::default())
    }

    /// Every selected object is listed before what is inside a group, and each one inside names the
    /// group that holds it. A hidden member is neither listed nor measured.
    #[test]
    fn a_nested_group_is_listed_level_by_level() {
        let mut doc = Document::new(100.0, 100.0);
        let (deep, beside, last) = (square(&mut doc, 10.0), square(&mut doc, 30.0), square(&mut doc, 60.0));
        let ids = [deep.id, beside.id, last.id].map(|id| id.0);
        let mut hidden = square(&mut doc, 85.0);
        hidden.visible = false;
        let (inner, outer) = (doc.alloc_id(), doc.alloc_id());
        let group = Node::group(outer, vec![Arc::new(Node::group(inner, vec![Arc::new(deep)])), Arc::new(beside), Arc::new(hidden)]);
        let layer = doc.default_layer();
        doc.insert(layer, 0, group).unwrap();
        doc.insert(layer, 1, last).unwrap();
        let art = SelectedArt::new(&doc, &[outer, NodeId(ids[2])], |_| false, None).to_json(&hover(Point::ZERO));
        assert_eq!(
            art["objects"],
            json!([
                {"id": outer.0, "type": "group", "bounds": [10.0, 10.0, 40.0, 40.0]},
                {"id": ids[2], "type": "path", "bounds": [60.0, 60.0, 70.0, 70.0]},
                {"id": inner.0, "type": "group", "bounds": [10.0, 10.0, 20.0, 20.0], "parent": outer.0},
                {"id": ids[1], "type": "path", "bounds": [30.0, 30.0, 40.0, 40.0], "parent": outer.0},
                {"id": ids[0], "type": "path", "bounds": [10.0, 10.0, 20.0, 20.0], "parent": inner.0},
            ])
        );
        assert_eq!((&art["count"], &art["bounds"], &art["objectsOmitted"]), (&json!(2), &json!([10.0, 10.0, 70.0, 70.0]), &json!(false)));
    }

    #[test]
    fn guides_and_templates_hidden_by_the_view_still_add_to_the_box() {
        let mut doc = Document::new(100.0, 100.0);
        let mut guide = square(&mut doc, 10.0);
        if let NodeKind::Path { guide, .. } = &mut guide.kind {
            *guide = true;
        }
        let child = square(&mut doc, 60.0);
        let child_id = child.id;
        let mut template = Node::layer(doc.alloc_id(), "Template", LayerColor::Preset(0));
        if let NodeKind::Layer { template, children, .. } = &mut template.kind {
            *template = true;
            children.push(Arc::new(child));
        }
        let (guide_id, template_id, group) = (guide.id, template.id, doc.alloc_id());
        doc.insert(doc.default_layer(), 0, Node::group(group, vec![Arc::new(guide), Arc::new(template)])).unwrap();
        let art = |hide_templates, hide_guides| {
            SelectedArt::new(&doc, &[group], |n| n.hidden_by_view(hide_templates, hide_guides), None).to_json(&hover(Point::ZERO))
        };
        let shown = art(false, false);
        let hidden = art(true, true);
        let ids = |art: &Value| art["objects"].as_array().unwrap().iter().map(|o| o["id"].as_u64().unwrap()).collect::<Vec<_>>();
        assert_eq!(ids(&shown), [group.0, guide_id.0, template_id.0, child_id.0]);
        assert_eq!(shown["objects"][3]["parent"], json!(template_id.0));
        assert_eq!(ids(&art(true, false)), [group.0, guide_id.0]);
        assert_eq!(ids(&art(false, true)), [group.0, template_id.0, child_id.0]);
        assert_eq!(ids(&hidden), [group.0]);
        assert_eq!(hidden["bounds"], json!([10.0, 10.0, 70.0, 70.0]));
        assert_eq!(hidden["objects"][0]["bounds"], shown["objects"][0]["bounds"]);
        assert_eq!(hidden["objectsOmitted"], json!(false));

        // A template layer selected itself is listed without its contents while the view hides it.
        let layer = |hide| SelectedArt::new(&doc, &[template_id], |n| n.hidden_by_view(hide, false), None).to_json(&hover(Point::ZERO));
        assert_eq!(ids(&layer(false)), [template_id.0, child_id.0]);
        assert_eq!(ids(&layer(true)), [template_id.0]);
    }

    #[test]
    fn selected_ruler_guides_are_counted_separately() {
        let doc = Document::new(100.0, 100.0);
        let art = SelectedArt::new(&doc, &[], |_| false, None).with_guides(2).to_json(&hover(Point::ZERO));
        assert_eq!((&art["guides"], &art["count"], &art["bounds"], &art["objects"]), (&json!(2), &json!(0), &Value::Null, &json!([])));
    }

    /// Past the limit the count and the box still are the whole selection's.
    #[test]
    fn a_large_selection_is_cut_short() {
        let mut doc = Document::new(100.0, 100.0);
        let layer = doc.default_layer();
        let roots: Vec<NodeId> = (0..=MAX_SELECTION_OBJECTS)
            .map(|i| {
                let n = square(&mut doc, i as f64);
                doc.insert(layer, i, n).unwrap()
            })
            .collect();
        let art = SelectedArt::new(&doc, &roots, |_| false, None).to_json(&hover(Point::ZERO));
        assert_eq!(art["objects"].as_array().unwrap().len(), MAX_SELECTION_OBJECTS);
        assert_eq!((&art["count"], &art["objectsOmitted"]), (&json!(roots.len()), &json!(true)));
        let far = MAX_SELECTION_OBJECTS as f64 + 10.0;
        assert_eq!(art["bounds"], json!([0.0, 0.0, far, far]));
        let whole = SelectedArt::new(&doc, &roots[1..], |_| false, None).to_json(&hover(Point::ZERO));
        assert_eq!(whole["objectsOmitted"], json!(false), "as many as fit");
    }

    /// The anchors are the ones in reach of the press or the pointer, the nearest first, and past
    /// the limit the farthest are left out.
    #[test]
    fn the_anchors_near_the_pointer_come_nearest_first() {
        let doc = Document::new(100.0, 100.0);
        let at = |x: f64| (NodeId(7), Point::new(x, 0.0));
        let anchors = vec![at(REACH), at(2.0), at(REACH + 0.5), at(50.0)];
        let art = SelectedArt::new(&doc, &[], |_| false, None).with_anchors(anchors, false);
        let listed = |g: &Gesture| art.to_json(g)["anchors"].as_array().unwrap().iter().map(|a| a["p"][0].as_f64().unwrap()).collect::<Vec<_>>();
        assert_eq!(listed(&hover(Point::ZERO)), [2.0, REACH]);
        assert_eq!(art.to_json(&hover(Point::ZERO))["anchors"][0], json!({"id": 7, "p": [2.0, 0.0]}));
        let drag = Gesture { kind: EventKind::Drag, pos: Point::new(49.0, 0.0), ..hover(Point::ZERO) };
        assert_eq!(listed(&drag), [50.0, 2.0, REACH], "by the nearer of the press and the pointer");

        let crowd = (0..=MAX_SELECTION_ANCHORS).rev().map(|i| at(i as f64 / 1000.0)).collect();
        let crowded = SelectedArt::new(&doc, &[], |_| false, None).with_anchors(crowd, false).to_json(&hover(Point::ZERO));
        let kept = crowded["anchors"].as_array().unwrap();
        assert_eq!((kept.len(), &crowded["anchorsOmitted"]), (MAX_SELECTION_ANCHORS, &json!(true)));
        assert_eq!((&kept[0]["p"][0], &kept[1]["p"][0]), (&json!(0.0), &json!(0.001)));
        let farthest = (MAX_SELECTION_ANCHORS - 1) as f64 / 1000.0;
        assert_eq!(kept.last().unwrap()["p"][0], json!(farthest));
    }

    /// With anchors picked, the box is theirs, and anchors that were not gathered are reported.
    #[test]
    fn picked_anchors_give_the_box_and_missing_ones_are_reported() {
        let mut doc = Document::new(100.0, 100.0);
        let n = square(&mut doc, 10.0);
        let layer = doc.default_layer();
        let id = doc.insert(layer, 0, n).unwrap();
        let art =
            SelectedArt::new(&doc, &[id], |_| false, Some(Rect::new(10.0, 10.0, 20.0, 10.0))).with_anchors(vec![], true).to_json(&hover(Point::ZERO));
        assert_eq!((&art["bounds"], &art["anchorsOmitted"]), (&json!([10.0, 10.0, 20.0, 10.0]), &json!(true)));
        assert_eq!(art["objects"][0]["bounds"], json!([10.0, 10.0, 20.0, 20.0]));
    }
}
