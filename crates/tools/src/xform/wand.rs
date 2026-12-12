//! Magic Wand (Y) and Lasso (Q).
//!
//! Magic Wand: click an object to select every object with similar attributes. The matching and
//! its settings (Magic Wand panel) live in the engine's `select.magicWand` command; Shift adds,
//! Alt subtracts. Lasso: freehand loop selecting anchor points inside it (direct-selection
//! style), and picking the gradient mesh points inside it with their meshes selected (the
//! tool's `meshPoints` option, which a solid fill colour recolours); Shift adds, Alt subtracts.

use std::collections::BTreeSet;

use craft_geom::Point;
use serde_json::{Value, json};
use vectorcraft_doc::hit::hit_test;
use vectorcraft_doc::{AnchorRef, NodeId, NodeKind};

use super::paint_owner;
use crate::meshedit::{MeshEdit, grid_of};
use crate::{Action, Cursor, Mods, Overlay, PointerEvent, PointerKind, Tool, ToolContext, ToolKey};

#[derive(Default)]
pub struct MagicWandTool;

impl Tool for MagicWandTool {
    fn id(&self) -> &'static str {
        "magicWand"
    }

    fn pointer(&mut self, cx: &ToolContext, ev: &PointerEvent) -> Vec<Action> {
        if ev.kind != PointerKind::Down {
            return vec![];
        }
        let Some(h) = hit_test(cx.doc, ev.pos, cx.hit_options()) else {
            return if ev.mods.shift || ev.mods.alt { vec![] } else { vec![Action::Exec("select.none".into(), json!({}))] };
        };
        let mode = if ev.mods.alt {
            "subtract"
        } else if ev.mods.shift {
            "add"
        } else {
            "set"
        };
        vec![Action::Exec("select.magicWand".into(), json!({ "id": paint_owner(cx.doc, h.leaf).0, "mode": mode }))]
    }

    fn cursor(&self, _cx: &ToolContext, _p: Point, _m: Mods) -> Cursor {
        Cursor::MagicWand
    }
}

/// Even-odd point-in-polygon.
pub fn point_in_polygon(poly: &[Point], p: Point) -> bool {
    let mut inside = false;
    let n = poly.len();
    if n < 3 {
        return false;
    }
    let mut j = n - 1;
    for i in 0..n {
        let (a, b) = (poly[i], poly[j]);
        if (a.y > p.y) != (b.y > p.y) && p.x < (b.x - a.x) * (p.y - a.y) / (b.y - a.y) + a.x {
            inside = !inside;
        }
        j = i;
    }
    inside
}

#[derive(Default)]
pub struct LassoTool {
    points: Vec<Point>,
    active: bool,
    /// The picked gradient mesh points.
    mesh: MeshEdit,
}

fn anchors_json(v: &BTreeSet<AnchorRef>) -> Value {
    Value::Array(v.iter().map(|(s, a)| json!([s, a])).collect())
}

/// The selection a closed loop `poly` (even-odd) makes, for the Lasso and the Polygonal Lasso:
/// the anchor points inside it on every editable path a click can pick, and the gradient mesh
/// points inside it, which `mesh` keeps picked, with their meshes. `add` (Shift) adds to the
/// selection and `sub` (Alt) subtracts from it.
pub(crate) fn lasso_select(cx: &ToolContext, mesh: &mut MeshEdit, poly: &[Point], add: bool, sub: bool) -> Action {
    // Anchors inside the loop for every editable path the Lasso may pick.
    let mut hits: Vec<(NodeId, BTreeSet<AnchorRef>)> = vec![];
    let mut inside: Vec<(NodeId, usize)> = vec![];
    crate::draw2::walk_pickable(cx, |n| {
        if let Some(grid) = grid_of(n) {
            inside.extend(grid.points.iter().enumerate().filter(|(_, q)| point_in_polygon(poly, q.p)).map(|(i, _)| (n.id, i)));
        }
        if let NodeKind::Path { path, guide, .. } = &n.kind
            && (cx.guides || !*guide)
        {
            let v: BTreeSet<AnchorRef> = path.anchors().filter(|(_, _, a)| point_in_polygon(poly, a.p)).map(|(s, i, _)| (s, i)).collect();
            if !v.is_empty() {
                hits.push((n.id, v));
            }
        }
    });
    let editable = cx.doc.editable();
    hits.retain(|(id, _)| editable(*id) && cx.doc.is_visible(*id));
    // The mesh points inside the loop are picked, and their meshes selected whole;
    // Alt deselects a mesh only when it loses its last picked point.
    inside.retain(|(id, _)| editable(*id) && cx.doc.is_visible(*id));
    // A mesh selected only through a group around it stays selected when none of its points was
    // picked: the loop takes nothing of it away.
    let kept: BTreeSet<NodeId> = inside.iter().map(|(id, _)| *id).filter(|id| sub && !cx.selection.contains(*id) && !mesh.picks(*id)).collect();
    for (id, any) in mesh.lasso(&inside, add, sub) {
        if any != sub && !kept.contains(&id) {
            hits.push((id, BTreeSet::new()));
        }
    }
    let items: Vec<Value> = hits.iter().map(|(id, v)| json!({ "id": id.0, "anchors": anchors_json(v) })).collect();
    let mode = if sub {
        "subtract"
    } else if add {
        "add"
    } else {
        "set"
    };
    Action::Exec("select.anchorsMany".into(), json!({ "items": items, "mode": mode }))
}

impl Tool for LassoTool {
    fn id(&self) -> &'static str {
        "lasso"
    }

    fn busy(&self) -> bool {
        self.active
    }

    fn edits_on_release(&self) -> bool {
        false
    }

    fn pointer(&mut self, cx: &ToolContext, ev: &PointerEvent) -> Vec<Action> {
        let p = ev.pos;
        match ev.kind {
            PointerKind::Down => {
                self.points = vec![p];
                self.active = true;
                vec![]
            }
            PointerKind::Drag if self.active => {
                if self.points.last().is_none_or(|q| q.distance(p) >= cx.tol(1.0)) {
                    self.points.push(p);
                }
                vec![]
            }
            PointerKind::Up if self.active => {
                self.active = false;
                let poly = std::mem::take(&mut self.points);
                let (add, sub) = (ev.mods.shift, ev.mods.alt);
                if poly.len() < 3 {
                    if add || sub {
                        return vec![];
                    }
                    // The click deselects everything, so no mesh point stays picked.
                    self.mesh.unfocus();
                    return vec![Action::Exec("select.none".into(), json!({}))];
                }
                vec![lasso_select(cx, &mut self.mesh, &poly, add, sub)]
            }
            _ => vec![],
        }
    }

    fn key(&mut self, _cx: &ToolContext, key: ToolKey, _mods: Mods) -> Vec<Action> {
        if key == ToolKey::Escape {
            self.active = false;
            self.points.clear();
        }
        vec![]
    }

    fn options(&self) -> Value {
        self.mesh.options()
    }

    /// Pick the gradient mesh points the tool chosen before held (`meshPoints`).
    fn set_option(&mut self, key: &str, value: &Value) {
        if key == "meshPoints" {
            self.mesh.set_options(value);
        }
    }

    fn overlays(&self, cx: &ToolContext) -> Vec<Overlay> {
        let mut out = self.mesh.overlays(cx, &|id| cx.selection.contains(id));
        if self.active && self.points.len() >= 2 {
            out.push(Overlay::Path { path: super::polygon(&self.points, false), color: [0x40, 0x40, 0x40], width: 1.0, dashed: true });
        }
        out
    }

    fn cursor(&self, _cx: &ToolContext, _p: Point, _m: Mods) -> Cursor {
        Cursor::Lasso
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testutil::*;
    use vectorcraft_doc::Selection;

    #[test]
    fn magic_wand_emits_the_engine_command() {
        let (d, a) = doc_with_rect();
        let s = Selection::default();
        let p = paint();
        let cx = cx(&d, &s, &p);
        let mut t = MagicWandTool;
        let r = t.pointer(&cx, &PointerEvent::new(PointerKind::Down, 150.0, 150.0));
        assert_eq!(r, vec![Action::Exec("select.magicWand".into(), json!({"id": a.0, "mode": "set"}))]);
        let shift = Mods { shift: true, ..Default::default() };
        let r = t.pointer(&cx, &PointerEvent::new(PointerKind::Down, 150.0, 150.0).with_mods(shift));
        assert_eq!(r, vec![Action::Exec("select.magicWand".into(), json!({"id": a.0, "mode": "add"}))]);
        let miss = t.pointer(&cx, &PointerEvent::new(PointerKind::Down, 900.0, 900.0));
        assert_eq!(miss, vec![Action::Exec("select.none".into(), json!({}))]);
    }

    /// The Lasso selects anchor points only on the art a click can pick: not on a Shaper Group's
    /// original shapes unless they are isolated (Construction mode), and in isolation mode only on
    /// the isolated object.
    #[test]
    fn lasso_leaves_out_shaper_sources_and_art_outside_isolation() {
        let (d, _, sources, face) = doc_with_shaper_group();
        let rect = d.layers[0].children().unwrap()[0].id;
        let b = d.node(sources).and_then(|n| n.children()).unwrap()[1].id;
        let (s, p) = (Selection::default(), paint());
        let lasso = |isolation: Option<NodeId>, poly: [(f64, f64); 3]| {
            let cx = ToolContext { isolation, ..cx(&d, &s, &p) };
            let mut t = LassoTool::default();
            t.pointer(&cx, &PointerEvent::new(PointerKind::Down, poly[0].0, poly[0].1));
            for (x, y) in &poly[1..] {
                t.pointer(&cx, &PointerEvent::new(PointerKind::Drag, *x, *y));
            }
            let a = t.pointer(&cx, &PointerEvent::new(PointerKind::Up, poly[2].0, poly[2].1));
            let Some(Action::Exec(_, v)) = a.first() else { panic!("a selection command: {a:?}") };
            v["items"].as_array().unwrap().iter().map(|it| NodeId(it["id"].as_u64().unwrap())).collect::<Vec<_>>()
        };
        // Around the top right corner of the second square, which only its original shape has.
        let corner = [(130.0, 280.0), (180.0, 280.0), (150.0, 320.0)];
        assert_eq!(lasso(None, corner), vec![]);
        assert_eq!(lasso(Some(sources), corner), vec![b]);
        // Around the face's top left corner, where the first original shape has an anchor too.
        let shared = [(-20.0, 280.0), (30.0, 280.0), (0.0, 320.0)];
        assert_eq!(lasso(None, shared), vec![face]);
        assert_eq!(lasso(Some(rect), shared), vec![]);
    }

    #[test]
    fn lasso_selects_anchors_inside() {
        let (d, id) = doc_with_rect();
        let s = Selection::default();
        let p = paint();
        let cx = cx(&d, &s, &p);
        let mut t = LassoTool::default();
        // A triangle around the top-left corner (100,100) only.
        t.pointer(&cx, &PointerEvent::new(PointerKind::Down, 80.0, 80.0));
        t.pointer(&cx, &PointerEvent::new(PointerKind::Drag, 140.0, 80.0));
        t.pointer(&cx, &PointerEvent::new(PointerKind::Drag, 80.0, 140.0));
        assert_eq!(t.overlays(&cx).len(), 1);
        let a = t.pointer(&cx, &PointerEvent::new(PointerKind::Up, 80.0, 140.0));
        let Action::Exec(c, v) = &a[0] else { panic!() };
        assert_eq!(c, "select.anchorsMany");
        assert_eq!(v["items"][0]["id"], id.0);
        assert_eq!(v["items"][0]["anchors"].as_array().unwrap().len(), 1);
        assert_eq!(v["mode"], "set");
        assert!(point_in_polygon(&[Point::new(0.0, 0.0), Point::new(10.0, 0.0), Point::new(0.0, 10.0)], Point::new(2.0, 2.0)));
    }

    #[test]
    fn lasso_picks_guide_anchors_only_when_guides_are_pickable() {
        let (mut d, id) = doc_with_rect();
        let NodeKind::Path { guide, .. } = &mut d.node_mut(id).unwrap().kind else { panic!() };
        *guide = true;
        let (s, p) = (Selection::default(), paint());
        let mut cx = cx(&d, &s, &p);
        let poly = [Point::new(80.0, 80.0), Point::new(140.0, 80.0), Point::new(80.0, 140.0)];

        for guides in [false, true] {
            cx.guides = guides;
            let Action::Exec(_, params) = lasso_select(&cx, &mut MeshEdit::default(), &poly, false, true) else { panic!() };
            let items = params["items"].as_array().unwrap();
            assert_eq!(items.len(), usize::from(guides));
            if guides {
                assert_eq!(items[0]["id"], id.0);
                assert_eq!(items[0]["anchors"].as_array().unwrap().len(), 1);
            }
        }
    }

    /// A Lasso loop round a corner of a path warped by a mesh envelope still selects the path's
    /// anchor there, besides picking the envelope's grid point (#5351).
    #[test]
    fn lasso_keeps_picking_the_anchors_of_an_envelopes_path() {
        use craft_geom::{Affine, Rect};
        use std::sync::Arc;
        use vectorcraft_doc::Node;
        use vectorcraft_doc::live::{EnvelopeKind, EnvelopeOptions, grid_points};
        let (mut d, a) = doc_with_rect();
        let rect = d.node(a).cloned().unwrap();
        let kind = EnvelopeKind::Mesh { rows: 1, cols: 1, points: grid_points(Rect::new(100.0, 100.0, 200.0, 200.0), 1, 1), handles: vec![] };
        let env = NodeKind::Envelope {
            content: vec![Arc::new(rect)],
            kind: Box::new(kind),
            fidelity: 50.0,
            editing: false,
            options: EnvelopeOptions::NEW,
            frame: Box::new(Affine::IDENTITY),
        };
        d.remove(a).unwrap();
        let e = d.alloc_id();
        let l = d.layers[0].id;
        d.insert(Some(l), 0, Node::new(e, env)).unwrap();
        let (s, p) = (Selection::default(), paint());
        let cx = cx(&d, &s, &p);
        let mut t = LassoTool::default();
        // A triangle around the top-left corner (100,100) only.
        t.pointer(&cx, &PointerEvent::new(PointerKind::Down, 80.0, 80.0));
        t.pointer(&cx, &PointerEvent::new(PointerKind::Drag, 140.0, 80.0));
        t.pointer(&cx, &PointerEvent::new(PointerKind::Drag, 80.0, 140.0));
        let r = t.pointer(&cx, &PointerEvent::new(PointerKind::Up, 80.0, 140.0));
        let Some(Action::Exec(c, v)) = r.first() else { panic!("a selection command: {r:?}") };
        assert_eq!(c, "select.anchorsMany");
        let items = v["items"].as_array().unwrap();
        let path = items.iter().find(|it| it["id"] == a.0).expect("the warped path's anchor is selected");
        assert_eq!(path["anchors"].as_array().unwrap().len(), 1);
        assert!(items.iter().any(|it| it["id"] == e.0), "the envelope is selected with its grid point");
        assert_eq!(t.options()["meshPoints"].as_array().unwrap().len(), 1);
    }
}
