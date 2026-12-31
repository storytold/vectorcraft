//! Magic Wand (Y) and Lasso (Q).
//!
//! Magic Wand: click an object to select every object with similar attributes. The matching and
//! its settings (Magic Wand panel) live in the engine's `select.magicWand` command; Shift adds,
//! Alt subtracts. Lasso: freehand loop selecting anchor points inside it (direct-selection
//! style), picking the gradient mesh points inside it with their meshes selected (the tool's
//! `meshPoints` option, which a solid fill colour recolours), and selecting touched type objects
//! whole; Shift adds, Alt subtracts.

use std::collections::{BTreeSet, HashSet};

use craft_geom::Point;
#[cfg(test)]
use craft_geom::Rect;
use serde_json::{Value, json};
use vectorcraft_doc::hit::{hit_test, walk_drawn};
use vectorcraft_doc::{AnchorRef, Node, NodeId, NodeKind};

use super::paint_owner;
use crate::meshedit::{EditPoints, MeshEdit};
use crate::{Action, Cursor, Mods, Overlay, PointerEvent, PointerKind, Tool, ToolContext, ToolKey};

#[derive(Default)]
pub struct MagicWandTool;

impl Tool for MagicWandTool {
    fn id(&self) -> &'static str {
        "magicWand"
    }

    fn press_shown(&mut self, shown: &ToolContext, _now: &ToolContext, ev: &PointerEvent) -> Vec<Action> {
        self.pointer(shown, ev)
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

/// The status bar message the Lasso, the Polygonal Lasso and Direct Selection's marquee show when
/// they reach only linked PDF pages, whose paths they cannot pick.
pub const LINKED_PAGE: &str = "This PDF page is linked. Embed it or open the PDF with Import PDF pages as links off to edit its paths.";

/// Whether `id` in `cx` is an editable linked page: a placed document showing one page of a PDF
/// or of a PDF-compatible `.ai` file. The file's stored bytes tell, by the `%PDF-` header in their
/// first kilobyte; when only a saved preview is stored, the file's name does (`.pdf`, `.ai`, `.ait`).
pub(crate) fn is_linked_page(cx: &ToolContext, id: NodeId) -> bool {
    let pdf = |p: &vectorcraft_doc::PlacedDocument| match cx.doc.images.get(&p.key).filter(|b| !b.is_proxy()) {
        Some(blob) => blob.bytes[..blob.bytes.len().min(1024)].windows(5).any(|w| w == b"%PDF-"),
        None => {
            let name = p.link.name().to_ascii_lowercase();
            [".pdf", ".ai", ".ait"].iter().any(|ext| name.ends_with(ext))
        }
    };
    cx.doc.node(id).is_some_and(|n| matches!(&n.kind, NodeKind::PlacedDocument(p) if p.link.page.is_some() && pdf(p))) && cx.doc.editable()(id)
}

/// The objects in `cx` touched by the closed loop `poly` (within clipping masks and isolation).
fn loop_touched(cx: &ToolContext, poly: &[Point]) -> Vec<NodeId> {
    vectorcraft_doc::hit::touched_by_loop(
        cx.doc,
        poly,
        vectorcraft_doc::hit::PathTouchOptions {
            scope: cx.isolation,
            outline: cx.outline,
            skip_guides: !cx.guides_pickable,
            type_path_only: cx.type_path_only,
            ..Default::default()
        },
    )
}

/// Whether the filled loop reaches an editable linked page within its visible clipping region.
fn reaches_linked_page(cx: &ToolContext, poly: &[Point]) -> bool {
    loop_touched(cx, poly).into_iter().any(|id| is_linked_page(cx, id))
}

/// The selection a closed loop `poly` (even-odd) makes, for the Lasso and the Polygonal Lasso:
/// the anchor points inside it on every editable path a click can pick, the gradient mesh
/// and envelope points inside it, which `mesh` keeps picked, with their meshes, and the editable
/// type objects the loop touches (selected whole). `add` (Shift) adds to the selection and `sub`
/// (Alt) subtracts from it. A loop that picks nothing and reaches a linked page also shows
/// [`LINKED_PAGE`] in the status bar.
pub(crate) fn lasso_select(cx: &ToolContext, mesh: &mut MeshEdit, poly: &[Point], add: bool, sub: bool) -> Vec<Action> {
    // Anchors inside the loop for every editable path the Lasso may pick.
    let mut hits: Vec<(NodeId, BTreeSet<AnchorRef>)> = vec![];
    let mut inside: Vec<(NodeId, usize)> = vec![];
    let mut has_text = false;
    let reads = |n: &Node| {
        EditPoints::may_be_on(n)
            || matches!(n.kind, NodeKind::Path { guide, .. } if cx.guides_pickable || !guide)
            || matches!(n.kind, NodeKind::Text(_))
    };
    let editable = cx.doc.editable();
    walk_drawn(cx.doc, cx.isolation, reads, |n, drawn, m| {
        if matches!(n.kind, NodeKind::Text(_)) {
            has_text |= editable(n.id) && cx.doc.is_visible(n.id);
            return;
        }
        // Evaluate eligibility only for art touched by the loop, once per object even when many
        // of its mesh points or both its path and mesh points are picked.
        let mut allowed = None;
        let mut eligible = || *allowed.get_or_insert_with(|| editable(n.id) && cx.doc.is_visible(n.id));
        if let Some(points) = EditPoints::drawn_by(n, m) {
            let indices = points.filter(|q| point_in_polygon(poly, q));
            if !indices.is_empty() && eligible() {
                inside.extend(indices.into_iter().map(|i| (n.id, i)));
            }
        }
        if let Some(path) = drawn.path_data() {
            let v: BTreeSet<AnchorRef> = path.anchors().filter(|(_, _, a)| point_in_polygon(poly, a.p)).map(|(s, i, _)| (s, i)).collect();
            if !v.is_empty() && eligible() {
                hits.push((n.id, v));
            }
        }
    });
    // Editable type objects touched by the loop are selected whole (point type, area type, and
    // type on a path), respecting clipping masks, visibility, locks, and isolation (#15512).
    let touched = has_text.then(|| loop_touched(cx, poly));
    if let Some(ids) = &touched {
        let mut taken: HashSet<NodeId> = hits.iter().map(|(h, _)| *h).collect();
        for &id in ids {
            if cx.doc.node(id).is_some_and(|n| matches!(n.kind, NodeKind::Text(_))) && editable(id) && cx.doc.is_visible(id) && taken.insert(id) {
                hits.push((id, BTreeSet::new()));
            }
        }
    }
    // The mesh points inside the loop are picked, and their meshes selected whole;
    // Alt deselects a mesh only when it loses its last picked point.
    // A mesh selected only through a group around it stays selected when none of its points was
    // picked: the loop takes nothing of it away.
    let kept: BTreeSet<NodeId> = inside.iter().map(|(id, _)| *id).filter(|id| sub && !cx.selection.contains(*id) && !mesh.picks(*id)).collect();
    let new_points = add && !sub && inside.iter().any(|point| !mesh.selection().contains(point));
    for (id, any) in mesh.lasso(&inside, add, sub) {
        if any != sub && !kept.contains(&id) {
            hits.push((id, BTreeSet::new()));
        }
    }
    // What the loop adds joins the mesh points picked before.
    if add && !sub && !mesh.selection().is_empty() {
        let new_to_selection = || {
            if hits.is_empty() {
                return false;
            }
            let selected: BTreeSet<_> = cx.selection.objects.iter().copied().collect();
            // `anchors` holds the ends of selected segments too, and the loop picks those ends themselves.
            hits.iter().any(|(id, refs)| {
                !selected.contains(id)
                    || cx.selection.segments.contains_key(id)
                    || cx.selection.anchors.get(id).is_some_and(|held| !refs.is_subset(held))
            })
        };
        if new_points || new_to_selection() {
            mesh.join_selection();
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
    let linked = || touched.as_deref().map_or_else(|| reaches_linked_page(cx, poly), |ids| ids.iter().any(|&id| is_linked_page(cx, id)));
    let notice = (items.is_empty() && inside.is_empty() && linked()).then(|| Action::Status(LINKED_PAGE.into()));
    std::iter::once(Action::Exec("select.anchorsMany".into(), json!({ "items": items, "mode": mode }))).chain(notice).collect()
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
                lasso_select(cx, &mut self.mesh, &poly, add, sub)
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
    fn mesh_point_selection(&self) -> Option<&crate::meshedit::MeshPointSelection> {
        Some(self.mesh.selection())
    }
    fn keep_mesh_points(&mut self, picked: crate::meshedit::MeshPointSelection) {
        self.mesh.keep(picked);
    }
    fn mesh_points_join_selection(&self) -> bool {
        self.mesh.joins_selection()
    }
    fn set_mesh_points_join_selection(&mut self, join: bool) {
        self.mesh.set_joins_selection(join);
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
    fn linked_page_notice_skips_mesh_hits_that_change_no_selection() {
        use vectorcraft_doc::{Document, Node};
        let mut d = Document::new(200.0, 200.0);
        add_linked_page(&mut d, Rect::new(0.0, 0.0, 100.0, 100.0), "/art/page.pdf");
        let mesh = vectorcraft_doc::live::GradientMesh::from_surface(1, 1, &|u, v| Point::new(20.0 + u * 20.0, 20.0 + v * 20.0), &|_, _| {
            vectorcraft_color::Color::WHITE
        });
        let id = d.alloc_id();
        d.insert(Some(d.layers[0].id), usize::MAX, Node::new(id, NodeKind::Mesh(mesh))).unwrap();
        let (selection, paint) = (Selection::default(), paint());
        let cx = cx(&d, &selection, &paint);
        let poly = [Point::new(10.0, 10.0), Point::new(80.0, 10.0), Point::new(10.0, 80.0)];
        for (add, sub) in [(false, true), (true, false), (false, false)] {
            let actions = lasso_select(&cx, &mut MeshEdit::default(), &poly, add, sub);
            assert!(!actions.iter().any(|a| matches!(a, Action::Status(_))), "{actions:?}");
        }
    }

    #[test]
    fn linked_page_loop_preserves_clipping() {
        use std::sync::Arc;
        use vectorcraft_doc::{Appearance, Document, Node};
        let mut d = Document::new(200.0, 200.0);
        let page = add_linked_page(&mut d, Rect::new(0.0, 0.0, 100.0, 100.0), "/art/page.pdf");
        let page = d.remove(page).unwrap();
        let mask = Node::path(d.alloc_id(), craft_geom::shapes::rectangle(Rect::new(0.0, 0.0, 10.0, 100.0)), Appearance::default());
        let group = d.alloc_id();
        d.insert(Some(d.layers[0].id), 0, Node::new(group, NodeKind::Group { children: vec![Arc::new(mask), page], clip: true })).unwrap();
        let (selection, paint) = (Selection::default(), paint());
        let cx = cx(&d, &selection, &paint);
        let poly = |pts: [(f64, f64); 3]| pts.map(|(x, y)| Point::new(x, y));
        assert!(!reaches_linked_page(&cx, &poly([(5.0, 110.0), (90.0, 90.0), (90.0, 110.0)])));
        assert!(reaches_linked_page(&cx, &poly([(5.0, 110.0), (5.0, 90.0), (90.0, 110.0)])));
        assert!(reaches_linked_page(&cx, &poly([(-20.0, -20.0), (200.0, -20.0), (-20.0, 200.0)])));
        assert!(!reaches_linked_page(&cx, &[]));
    }

    #[test]
    fn linked_page_loop_preserves_transformed_geometry() {
        use craft_geom::Affine;
        use std::sync::Arc;
        use vectorcraft_doc::{Appearance, Document, Node};
        let poly = |pts: [(f64, f64); 3]| pts.map(|(x, y)| Point::new(x, y));
        for xf in [Affine::new([1.0, 1.0, -1.0, 1.0, 100.0, 0.0]), Affine::new([1.0, 0.0, 1.0, 1.0, 0.0, 0.0])] {
            let mut d = Document::new(300.0, 300.0);
            let id = add_linked_page(&mut d, Rect::new(0.0, 0.0, 100.0, 100.0), "/art/page.pdf");
            let NodeKind::PlacedDocument(page) = &mut d.node_mut(id).unwrap().kind else { panic!("the linked page is a placed document") };
            page.xf = xf;
            let (selection, paint) = (Selection::default(), paint());
            let outside = poly([(5.0, 90.0), (9.0, 90.0), (5.0, 94.0)]);
            let inside = poly([(95.0, 50.0), (105.0, 50.0), (100.0, 60.0)]);
            let enclosing = poly([(-300.0, -300.0), (700.0, -300.0), (-300.0, 700.0)]);
            assert!(!reaches_linked_page(&cx(&d, &selection, &paint), &outside), "outside the transformed page: {xf:?}");
            assert!(reaches_linked_page(&cx(&d, &selection, &paint), &inside));
            assert!(reaches_linked_page(&cx(&d, &selection, &paint), &enclosing));
            // The loop and mask each meet the page, but their common area misses it.
            let page = d.remove(id).unwrap();
            let mask = Node::path(d.alloc_id(), craft_geom::shapes::rectangle(Rect::new(0.0, 0.0, 10.0, 200.0)), Appearance::default());
            let group = d.alloc_id();
            d.insert(Some(d.layers[0].id), 0, Node::new(group, NodeKind::Group { children: vec![Arc::new(mask), page], clip: true })).unwrap();
            assert!(!reaches_linked_page(&cx(&d, &selection, &paint), &poly([(5.0, 50.0), (105.0, 50.0), (5.0, 60.0)])));
            assert!(reaches_linked_page(&cx(&d, &selection, &paint), &enclosing));
        }
    }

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

    /// A Lasso loop picks the anchors and mesh points of a turned blend key where they are drawn,
    /// and looks the key up no more often for forty paths than for one.
    #[test]
    fn lasso_reads_a_turned_blend_key_as_often_whatever_it_holds() {
        let lookups = |count: u32| {
            let (d, _, rows, mesh) = doc_with_turned_rows(count);
            let (s, p) = (Selection::default(), paint());
            let cx = cx(&d, &s, &p);
            let around = |x0: f64, y0: f64, x1: f64, y1: f64| [Point::new(x0, y0), Point::new(x1, y0), Point::new(x1, y1), Point::new(x0, y1)];
            let mut picks = MeshEdit::default();
            let before = crate::drawn::OBJECT_READS.get();
            let drawn = lasso_select(&cx, &mut picks, &around(85.0, 125.0, 115.0, 135.0), false, false);
            let lookups = crate::drawn::OBJECT_READS.get() - before;
            let mut items: Vec<Value> = rows.iter().map(|id| json!({"id": id.0, "anchors": [[0, 1]]})).collect();
            items.push(json!({"id": mesh.0, "anchors": []}));
            assert_eq!(drawn, [Action::Exec("select.anchorsMany".into(), json!({"items": items, "mode": "set"}))]);
            assert_eq!(picks.options()["meshPoints"].as_array().map(Vec::len), Some(2));
            // Around the same ends where they are stored, the loop finds nothing.
            let stored = lasso_select(&cx, &mut MeshEdit::default(), &around(125.0, 85.0, 135.0, 115.0), false, false);
            assert_eq!(stored, [Action::Exec("select.anchorsMany".into(), json!({"items": [], "mode": "set"}))]);
            lookups
        };
        assert_eq!(lookups(40), lookups(1));
    }

    #[test]
    fn lasso_hit_eligibility_keeps_locked_and_hidden_art_out() {
        use vectorcraft_doc::{Appearance, Document, Node};
        let mut d = Document::new(200.0, 200.0);
        let layer = d.layers[0].id;
        let mesh = vectorcraft_doc::GradientMesh::from_surface(2, 2, &|u, v| Point::new(20.0 + u * 20.0, 20.0 + v * 20.0), &|_, _| {
            vectorcraft_color::Color::WHITE
        });
        let mut expected = Vec::new();
        let mut mesh_ids = Vec::new();
        for (locked, visible) in [(false, true), (true, true), (false, false)] {
            let path_id = d.alloc_id();
            let mut path = Node::path(path_id, craft_geom::shapes::rectangle(Rect::new(20.0, 20.0, 40.0, 40.0)), Appearance::default_art());
            path.locked = locked;
            path.visible = visible;
            d.insert(Some(layer), usize::MAX, path).unwrap();
            let mesh_id = d.alloc_id();
            let mut node = Node::new(mesh_id, NodeKind::Mesh(mesh.clone()));
            node.locked = locked;
            node.visible = visible;
            d.insert(Some(layer), usize::MAX, node).unwrap();
            mesh_ids.push(mesh_id);
            if !locked && visible {
                expected.extend([path_id.0, mesh_id.0]);
            }
        }
        let (s, p) = (Selection::default(), paint());
        let c = cx(&d, &s, &p);
        let mut picked = MeshEdit::default();
        let poly = [Point::new(10.0, 10.0), Point::new(50.0, 10.0), Point::new(50.0, 50.0), Point::new(10.0, 50.0)];
        let actions = lasso_select(&c, &mut picked, &poly, false, false);
        let [Action::Exec(_, params)] = actions.as_slice() else { panic!("{actions:?}") };
        let ids: Vec<u64> = params["items"].as_array().unwrap().iter().filter_map(|item| item["id"].as_u64()).collect();
        assert_eq!(ids, expected);
        assert!(picked.picks(mesh_ids[0]));
        assert!(!picked.picks(mesh_ids[1]) && !picked.picks(mesh_ids[2]));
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
            cx.guides_pickable = guides;
            let [Action::Exec(_, params)] = &lasso_select(&cx, &mut MeshEdit::default(), &poly, false, true)[..] else { panic!() };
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

    /// A Lasso loop that reaches only a linked PDF page picks nothing and says why once, in the
    /// status bar; a loop over the path beside the page picks its anchor and says nothing.
    #[test]
    fn a_lasso_over_only_a_linked_page_says_why_it_picks_nothing() {
        let (mut d, id) = doc_with_rect();
        let mut other = d.clone();
        let mut renamed = d.clone();
        add_linked_page(&mut d, Rect::new(300.0, 100.0, 400.0, 200.0), "/art/Reference.PDF");
        add_linked_page(&mut other, Rect::new(300.0, 100.0, 400.0, 200.0), "/art/card.vectorcraft");
        let (s, p) = (Selection::default(), paint());
        let in_doc = |d: &vectorcraft_doc::Document, t: &mut LassoTool, pts: [(f64, f64); 3]| {
            let cx = cx(d, &s, &p);
            let mut out = t.pointer(&cx, &PointerEvent::new(PointerKind::Down, pts[0].0, pts[0].1));
            for (x, y) in &pts[1..] {
                out.extend(t.pointer(&cx, &PointerEvent::new(PointerKind::Drag, *x, *y)));
            }
            out.extend(t.pointer(&cx, &PointerEvent::new(PointerKind::Up, pts[2].0, pts[2].1)));
            out
        };
        let drag = |t: &mut LassoTool, pts: [(f64, f64); 3]| in_doc(&d, t, pts);
        let mut t = LassoTool::default();
        // Inside the page only.
        let on_page = drag(&mut t, [(320.0, 120.0), (380.0, 120.0), (320.0, 180.0)]);
        let said: Vec<&Action> = on_page.iter().filter(|a| matches!(a, Action::Status(_))).collect();
        assert_eq!(said, [&Action::Status(LINKED_PAGE.into())], "{on_page:?}");
        let Some(Action::Exec(c, v)) = on_page.first() else { panic!("{on_page:?}") };
        assert_eq!((c.as_str(), v["items"].as_array().map(Vec::len)), ("select.anchorsMany", Some(0)));
        // Round the path's top-left corner, beside the page.
        let beside = drag(&mut t, [(80.0, 80.0), (140.0, 80.0), (80.0, 140.0)]);
        assert!(!beside.iter().any(|a| matches!(a, Action::Status(_))), "{beside:?}");
        let Some(Action::Exec(_, v)) = beside.first() else { panic!("{beside:?}") };
        assert_eq!(v["items"][0]["id"], id.0);
        // A loop that picks the path's corner and reaches the page says nothing either.
        let both = drag(&mut t, [(80.0, 80.0), (360.0, 80.0), (80.0, 160.0)]);
        assert!(!both.iter().any(|a| matches!(a, Action::Status(_))), "{both:?}");
        // A narrow loop across the page, none of its points on the page and no corner of the page
        // inside it.
        let across = drag(&mut t, [(310.0, 50.0), (320.0, 50.0), (315.0, 250.0)]);
        assert_eq!(across.iter().filter(|a| matches!(a, Action::Status(_))).count(), 1, "{across:?}");
        // A placed VectorCraft document is not a PDF page: the loop says nothing.
        let a = in_doc(&other, &mut LassoTool::default(), [(320.0, 120.0), (380.0, 120.0), (320.0, 180.0)]);
        assert!(matches!(&a[..], [Action::Exec(c, _)] if c == "select.anchorsMany"), "{a:?}");
        // A PDF whose name doesn't say so is told by its bytes.
        add_linked_page(&mut renamed, Rect::new(300.0, 100.0, 400.0, 200.0), "/art/drawing.bin");
        renamed.images.insert("linked-page".into(), vectorcraft_doc::ImageBlob::new("application/pdf", b"%PDF-1.7\n".to_vec()));
        let a = in_doc(&renamed, &mut LassoTool::default(), [(320.0, 120.0), (380.0, 120.0), (320.0, 180.0)]);
        assert_eq!(a.iter().filter(|a| matches!(a, Action::Status(_))).count(), 1, "{a:?}");
    }

    /// The Lasso selects point type, area type, and type on a path whole when the loop touches
    /// them (alongside path anchors and Shift/Alt modifiers), while skipping locked or hidden
    /// type objects (#15512).
    #[test]
    fn lasso_selects_point_area_and_path_type() {
        use vectorcraft_doc::{CharStyle, TextKind, TextObject};

        let (mut d, area_id) = doc_with_area_type();
        let layer = d.layers[0].id;
        let rect_id = d.layers[0].children().unwrap()[0].id;

        let point_id = d.alloc_id();
        let point_text = TextObject::point(Point::new(100.0, 50.0), "Hello", CharStyle { size: 24.0, ..Default::default() });
        d.insert(Some(layer), usize::MAX, Node::new(point_id, NodeKind::Text(Box::new(point_text)))).unwrap();

        let path_type_id = d.alloc_id();
        let mut on_path = TextObject::point(Point::ZERO, "Along path", Default::default());
        let path = craft_geom::PathData::from_bezpath(&craft_geom::BezPath::from_vec(vec![
            craft_geom::PathEl::MoveTo(Point::new(100.0, 450.0)),
            craft_geom::PathEl::LineTo(Point::new(300.0, 450.0)),
        ]));
        on_path.kind = TextKind::OnPath { path, start: 0.0, end: None };
        d.insert(Some(layer), usize::MAX, Node::new(path_type_id, NodeKind::Text(Box::new(on_path)))).unwrap();

        for (locked, visible) in [(true, true), (false, false)] {
            let skipped = d.alloc_id();
            let mut n = Node::new(skipped, NodeKind::Text(Box::new(TextObject::point(Point::new(100.0, 50.0), "Skip", Default::default()))));
            n.locked = locked;
            n.visible = visible;
            d.insert(Some(layer), usize::MAX, n).unwrap();
        }

        let (s, p) = (Selection::default(), paint());
        let cx = cx(&d, &s, &p);
        let box_loop = |x0: f64, y0: f64, x1: f64, y1: f64| [Point::new(x0, y0), Point::new(x1, y0), Point::new(x1, y1), Point::new(x0, y1)];
        let run = |poly: &[Point], add: bool, sub: bool| -> (Vec<(u64, usize)>, String) {
            let actions = lasso_select(&cx, &mut MeshEdit::default(), poly, add, sub);
            let [Action::Exec(cmd, v)] = actions.as_slice() else { panic!("expected one exec: {actions:?}") };
            assert_eq!(cmd, "select.anchorsMany");
            let items =
                v["items"].as_array().unwrap().iter().map(|it| (it["id"].as_u64().unwrap(), it["anchors"].as_array().unwrap().len())).collect();
            (items, v["mode"].as_str().unwrap().to_owned())
        };

        // Point type (locked and hidden siblings at the same spot are skipped).
        assert_eq!(run(&box_loop(90.0, 20.0, 180.0, 70.0), false, false), (vec![(point_id.0, 0)], "set".to_owned()));
        // Area type (120 x 40 at (300, 300)).
        assert_eq!(run(&box_loop(310.0, 310.0, 350.0, 330.0), false, false), (vec![(area_id.0, 0)], "set".to_owned()));
        // Type on a path (horizontal line at y = 450).
        assert_eq!(run(&box_loop(120.0, 430.0, 200.0, 470.0), false, false), (vec![(path_type_id.0, 0)], "set".to_owned()));
        // Misses all text and paths.
        assert_eq!(run(&box_loop(500.0, 500.0, 540.0, 540.0), false, false), (vec![], "set".to_owned()));
        // Combined loop over the rectangle's top-left corner (100, 100) and the point type above it.
        assert_eq!(run(&box_loop(80.0, 20.0, 140.0, 120.0), false, false), (vec![(rect_id.0, 1), (point_id.0, 0)], "set".to_owned()));
        // Shift-add and Alt-subtract preserve mode for type objects.
        assert_eq!(run(&box_loop(310.0, 310.0, 350.0, 330.0), true, false), (vec![(area_id.0, 0)], "add".to_owned()));
        assert_eq!(run(&box_loop(310.0, 310.0, 350.0, 330.0), false, true), (vec![(area_id.0, 0)], "subtract".to_owned()));
    }

    /// Lasso type selection respects clipping masks and isolation mode (#15512).
    #[test]
    fn lasso_type_selection_respects_clipping_and_isolation() {
        use std::sync::Arc;
        use vectorcraft_doc::TextObject;

        // Area type at (300..420, 300..340) clipped by layer mask (250..360, 250..400).
        let (d, area_id, _) = doc_with_type_on_a_layer_masks_edge();
        let (s, p) = (Selection::default(), paint());
        let cx_clipped = cx(&d, &s, &p);
        let box_loop = |x0: f64, y0: f64, x1: f64, y1: f64| [Point::new(x0, y0), Point::new(x1, y0), Point::new(x1, y1), Point::new(x0, y1)];
        let ids_of = |c: &ToolContext, poly: &[Point]| -> Vec<u64> {
            let [Action::Exec(_, v)] = &lasso_select(c, &mut MeshEdit::default(), poly, false, false)[..] else { panic!() };
            v["items"].as_array().unwrap().iter().map(|it| it["id"].as_u64().unwrap()).collect()
        };
        // Clipped-away right half picks nothing; visible left half picks the area type.
        assert_eq!(ids_of(&cx_clipped, &box_loop(370.0, 310.0, 410.0, 330.0)), Vec::<u64>::new());
        assert_eq!(ids_of(&cx_clipped, &box_loop(310.0, 310.0, 350.0, 330.0)), vec![area_id.0]);

        // Isolation mode: only type inside the isolated group is picked.
        let mut d = vectorcraft_doc::Document::new(400.0, 400.0);
        let layer = d.layers[0].id;
        let inside_id = d.alloc_id();
        let inside_node = Node::new(inside_id, NodeKind::Text(Box::new(TextObject::point(Point::new(50.0, 50.0), "In", Default::default()))));
        let group_id = d.alloc_id();
        d.insert(Some(layer), usize::MAX, Node::new(group_id, NodeKind::Group { children: vec![Arc::new(inside_node)], clip: false })).unwrap();
        let outside_id = d.alloc_id();
        d.insert(
            Some(layer),
            usize::MAX,
            Node::new(outside_id, NodeKind::Text(Box::new(TextObject::point(Point::new(200.0, 50.0), "Out", Default::default())))),
        )
        .unwrap();
        let cx_iso = ToolContext { isolation: Some(group_id), ..cx(&d, &s, &p) };
        assert_eq!(ids_of(&cx_iso, &box_loop(20.0, 20.0, 300.0, 90.0)), vec![inside_id.0]);
    }

    /// With `type_path_only` enabled, Lasso tests the loop against the text baseline, area frame,
    /// or type path instead of the text bounds, while still selecting loops that intersect or
    /// enclose that geometry (#15512).
    #[test]
    fn lasso_type_selection_honors_type_path_only() {
        use vectorcraft_doc::{CharStyle, Document, TextKind, TextObject};

        let mut d = Document::new(600.0, 600.0);
        let layer = d.layers[0].id;

        // Point type at baseline y = 100 with bounds (10, 84)..(70, 104).
        let point_id = d.alloc_id();
        let mut pt = TextObject::point(Point::new(10.0, 100.0), "Hello", CharStyle { size: 20.0, ..Default::default() });
        pt.cached_bounds = Some(Rect::new(0.0, -16.0, 60.0, 4.0));
        d.insert(Some(layer), usize::MAX, Node::new(point_id, NodeKind::Text(Box::new(pt)))).unwrap();

        // Area type with frame (200, 200)..(360, 280) and no baselines inside the empty center.
        let area_id = d.alloc_id();
        let mut area = TextObject::point(Point::new(200.0, 200.0), "Area", Default::default());
        area.kind = TextKind::Area { frame: craft_geom::shapes::rectangle(Rect::new(0.0, 0.0, 160.0, 80.0)) };
        d.insert(Some(layer), usize::MAX, Node::new(area_id, NodeKind::Text(Box::new(area)))).unwrap();

        // Type on a path along y = 400 from x = 100 to x = 260, with glyphs extending above.
        let path_id = d.alloc_id();
        let mut on_path = TextObject::point(Point::ZERO, "OnPath", Default::default());
        let path = craft_geom::PathData::from_bezpath(&craft_geom::BezPath::from_vec(vec![
            craft_geom::PathEl::MoveTo(Point::new(100.0, 400.0)),
            craft_geom::PathEl::LineTo(Point::new(260.0, 400.0)),
        ]));
        on_path.kind = TextKind::OnPath { path, start: 0.0, end: None };
        on_path.cached_bounds = Some(Rect::new(100.0, 380.0, 260.0, 404.0));
        d.insert(Some(layer), usize::MAX, Node::new(path_id, NodeKind::Text(Box::new(on_path)))).unwrap();

        let (s, p) = (Selection::default(), paint());
        let box_loop = |x0: f64, y0: f64, x1: f64, y1: f64| [Point::new(x0, y0), Point::new(x1, y0), Point::new(x1, y1), Point::new(x0, y1)];
        let ids_of = |type_path_only: bool, poly: &[Point]| -> Vec<u64> {
            let c = ToolContext { type_path_only, ..cx(&d, &s, &p) };
            let [Action::Exec(_, v)] = &lasso_select(&c, &mut MeshEdit::default(), poly, false, false)[..] else { panic!() };
            v["items"].as_array().unwrap().iter().map(|it| it["id"].as_u64().unwrap()).collect()
        };

        // Point type: loop inside bounds (20..30, 88..92) above baseline y = 100.
        assert_eq!(ids_of(false, &box_loop(20.0, 88.0, 30.0, 92.0)), vec![point_id.0]);
        assert_eq!(ids_of(true, &box_loop(20.0, 88.0, 30.0, 92.0)), Vec::<u64>::new());
        // Crossing or enclosing the baseline selects point type even with type_path_only.
        assert_eq!(ids_of(true, &box_loop(20.0, 96.0, 30.0, 104.0)), vec![point_id.0]);
        assert_eq!(ids_of(true, &box_loop(0.0, 90.0, 80.0, 110.0)), vec![point_id.0]);

        // Area type: loop strictly inside frame interior misses with type_path_only; crossing or enclosing frame hits.
        assert_eq!(ids_of(false, &box_loop(240.0, 220.0, 320.0, 260.0)), vec![area_id.0]);
        assert_eq!(ids_of(true, &box_loop(240.0, 220.0, 320.0, 260.0)), Vec::<u64>::new());
        assert_eq!(ids_of(true, &box_loop(195.0, 220.0, 210.0, 260.0)), vec![area_id.0]);
        assert_eq!(ids_of(true, &box_loop(190.0, 190.0, 370.0, 290.0)), vec![area_id.0]);

        // Type on a path: loop strictly above the path misses with type_path_only; crossing or enclosing path hits.
        assert_eq!(ids_of(true, &box_loop(120.0, 382.0, 200.0, 394.0)), Vec::<u64>::new());
        assert_eq!(ids_of(true, &box_loop(120.0, 395.0, 200.0, 405.0)), vec![path_id.0]);
        assert_eq!(ids_of(true, &box_loop(90.0, 390.0, 270.0, 410.0)), vec![path_id.0]);
    }
}
