//! Object › Intertwine (#1763), as a tutorial does it: two thick rings that overlap twice are
//! made into an Intertwine group, then one overlap is clicked so the rings pass over and under
//! each other. Driven through `Session::execute`; the art is checked on screen, in the saved file
//! and in the SVG and PDF output.

use serde_json::{Value, json};
use vectorcraft_doc::{Appearance, Node};
use vectorcraft_render::Rendered;

use super::previewbounds::{steady_live_inputs, with_steady_reads};
use crate::tests_clip::{hit, id_of, render, select, session};
use crate::tests_links::{Folder, write};
use crate::*;

/// Ring A (red, centre 35,50) and ring B (blue, centre 65,50), radius 25, 8 pt strokes, no fill:
/// B is in front. The rings cross at (50, 30) and (50, 70).
fn rings(s: &mut Session) -> (NodeId, NodeId) {
    let ring = |s: &mut Session, cx: f64, color: &str| {
        let id = id_of(&s.execute("shape.ellipse", &json!({"x": cx - 25.0, "y": 25, "width": 50, "height": 50})).unwrap());
        s.execute("paint.setFill", &json!({"ids": [id.0], "none": true})).unwrap();
        s.execute("paint.setStroke", &json!({"ids": [id.0], "color": color})).unwrap();
        s.execute("stroke.set", &json!({"ids": [id.0], "weight": 8})).unwrap();
        id
    };
    let a = ring(s, 35.0, "#ff0000");
    let b = ring(s, 65.0, "#0000ff");
    (a, b)
}

/// The rings made into an Intertwine group: (group, a, b).
fn intertwined(s: &mut Session) -> (NodeId, NodeId, NodeId) {
    let (a, b) = rings(s);
    select(s, &[a, b]);
    let g = id_of(&s.execute("object.intertwine.make", &json!({})).unwrap());
    (g, a, b)
}

/// The overlays after the pointer moves to (x, y). Hold [`steady_live_inputs`] meanwhile: the tool
/// drops a highlight once a font, a plug-in or a placed file it was found with changes.
fn hovered(s: &mut Session, x: f64, y: f64) -> Vec<vectorcraft_tools::Overlay> {
    let view = ViewInfo::default();
    let to = vectorcraft_tools::PointerEvent::new(vectorcraft_tools::PointerKind::Move, x, y);
    with_steady_reads(|| {
        s.pointer(&to, view).unwrap();
        s.overlays(view)
    })
}

fn red(r: &Rendered, x: u32, y: u32) -> bool {
    let p = r.pixel(x, y);
    p[3] > 200 && p[0] > 200 && p[2] < 60
}

fn blue(r: &Rendered, x: u32, y: u32) -> bool {
    let p = r.pixel(x, y);
    p[3] > 200 && p[2] > 200 && p[0] < 60
}

fn arrange(s: &mut Session, p: Value) -> Value {
    s.execute("object.intertwine.arrange", &p).unwrap()
}

fn area(s: &Session, id: NodeId) -> Option<craft_geom::PathData> {
    s.doc().unwrap().doc.node(id).unwrap().extras().intertwine.as_deref().cloned()
}

#[test]
fn make_puts_the_objects_in_an_intertwine_group_drawn_as_before() {
    let mut s = session();
    let (g, a, b) = intertwined(&mut s);
    let d = &s.doc().unwrap().doc;
    let n = d.node(g).unwrap();
    assert!(matches!(n.kind, NodeKind::Intertwine { .. }));
    assert_eq!(n.kind_label(), "Intertwine");
    assert_eq!(n.children().unwrap().iter().map(|c| c.id).collect::<Vec<_>>(), [a, b], "the stacking order is kept");
    assert_eq!(s.doc().unwrap().selection.objects.to_vec(), [g]);
    let r = render(&s);
    assert!(blue(&r, 50, 30) && blue(&r, 50, 70), "B is in front at both crossings until an area is arranged");
}

/// Members named by `ids` keep their stacking order, each once, whatever order the list has.
#[test]
fn make_with_ids_keeps_the_stacking_order() {
    for picked in [&[0, 1][..], &[1, 0], &[1, 0, 1]] {
        let mut s = session();
        let (a, b) = rings(&mut s);
        let ids: Vec<u64> = picked.iter().map(|&i: &usize| [a, b][i].0).collect();
        let g = id_of(&s.execute("object.intertwine.make", &json!({"ids": ids})).unwrap());
        let members: Vec<NodeId> = s.doc().unwrap().doc.node(g).unwrap().children().unwrap().iter().map(|c| c.id).collect();
        assert_eq!(members, [a, b], "ids {ids:?}");
        let r = render(&s);
        assert!(blue(&r, 50, 30) && blue(&r, 50, 70), "ids {ids:?}: B stays in front at both crossings");
    }
}

#[test]
fn clicking_an_overlap_brings_the_object_below_to_the_front_there_only() {
    let mut s = session();
    let (_, a, b) = intertwined(&mut s);
    let v = arrange(&mut s, json!({"at": [50, 30]}));
    assert_eq!(v["count"], 1);
    assert_eq!(v["top"], json!([a.0]));
    let r = render(&s);
    assert!(red(&r, 50, 30), "A passes over B at the top crossing");
    assert!(blue(&r, 50, 70), "and under it at the bottom one");
    // Elsewhere each ring looks as it did.
    assert!(red(&r, 10, 50) && blue(&r, 90, 50));
    assert!(area(&s, a).is_some() && area(&s, b).is_none());
    // A click there picks the ring drawn on top.
    assert_eq!(hit(&s, 50.0, 30.0), Some(a));
    assert_eq!(hit(&s, 50.0, 70.0), Some(b));
}

/// #5337: where A is brought over B, the edges of B that cross A leave no blue hairline in A.
#[test]
fn the_object_brought_over_shows_no_seam_of_the_one_below() {
    let mut s = session();
    intertwined(&mut s);
    arrange(&mut s, json!({"at": [50, 30]}));
    let zoom = 8.0;
    let r = vectorcraft_render::Renderer::new().render(&s.doc().unwrap().doc, 800, 800, Affine::scale(zoom), &Default::default());
    let mut worst = 0;
    for y in 160..360 {
        for x in 320..480 {
            let (px, py) = ((x as f64 + 0.5) / zoom, (y as f64 + 0.5) / zoom);
            // Well inside ring A's 8 pt stroke (radius 21 to 29), A covers every pixel.
            let d = ((px - 35.0).powi(2) + (py - 50.0).powi(2)).sqrt();
            if (22.0..28.0).contains(&d) {
                worst = worst.max(r.pixel(x, y)[2]);
            }
        }
    }
    assert!(worst < 8, "blue shows through ring A at the top crossing (blue {worst})");
}

fn green(r: &Rendered, x: u32, y: u32) -> bool {
    let p = r.pixel(x, y);
    p[3] > 200 && p[1] > 200 && p[0] < 60 && p[2] < 60
}

/// The margin an object brought over another is raised in past their overlap reaches only where
/// that object alone paints: a third member that meets the overlap's edge stays in front of it
/// there. Red A (20..80 × 20..60) and blue B (40..60 × 30..70) overlap in 40..60 × 30..60; the
/// green sliver C (38..40 × 40..50), in front of both, meets that overlap at x = 40 over A only.
#[test]
fn raising_one_overlap_keeps_an_adjacent_third_member_above_its_seam() {
    let mut s = session();
    let rect = |s: &mut Session, x: f64, y: f64, w: f64, h: f64, color: &str| {
        let id = id_of(&s.execute("shape.rectangle", &json!({"x": x, "y": y, "width": w, "height": h})).unwrap());
        s.execute("paint.setFill", &json!({"ids": [id.0], "color": color})).unwrap();
        s.execute("paint.setStroke", &json!({"ids": [id.0], "none": true})).unwrap();
        id
    };
    let a = rect(&mut s, 20.0, 20.0, 60.0, 40.0, "#ff0000");
    let b = rect(&mut s, 40.0, 30.0, 20.0, 40.0, "#0000ff");
    let c = rect(&mut s, 38.0, 40.0, 2.0, 10.0, "#00ff00");
    select(&mut s, &[a, b, c]);
    let g = id_of(&s.execute("object.intertwine.make", &json!({})).unwrap());
    let r = render(&s);
    assert!(green(&r, 39, 45) && blue(&r, 50, 45) && red(&r, 39, 55));
    let v = arrange(&mut s, json!({"at": [50, 45], "order": "front", "member": a.0}));
    assert_eq!((&v["count"], &v["top"]), (&json!(1), &json!([a.0])));
    assert_eq!(order_at(&s.doc().unwrap().doc, g, 50.0, 45.0), [b, a]);
    let r = render(&s);
    assert!(red(&r, 50, 45), "A is brought over B");
    assert!(green(&r, 39, 45), "C stays in front of A within the margin");
    assert!(red(&r, 39, 55));
    let raised = area(&s, a).unwrap();
    let inside = |x, y| vectorcraft_tools::intertwine::contains(&raised, craft_geom::Point::new(x, y));
    assert!(inside(50.5, 45.5), "the overlap");
    assert!(inside(39.5, 55.5), "the margin where only A paints");
    assert!(!inside(39.5, 45.5), "the margin leaves out where C paints too");
}

#[test]
fn clicking_the_same_overlap_again_swaps_back() {
    let mut s = session();
    let (_, a, b) = intertwined(&mut s);
    arrange(&mut s, json!({"at": [50, 30]}));
    let v = arrange(&mut s, json!({"at": [50, 30]}));
    assert_eq!(v["top"], json!([b.0]));
    assert!(area(&s, a).is_none() && area(&s, b).is_none(), "no area is left over");
    assert!(blue(&render(&s), 50, 30));
}

#[test]
fn a_path_drawn_around_overlaps_arranges_every_overlap_inside_it() {
    let mut s = session();
    let (_, a, _) = intertwined(&mut s);
    // Around the bottom crossing only.
    let v = arrange(&mut s, json!({"area": [[40, 60], [60, 60], [60, 80], [40, 80]]}));
    assert_eq!(v["count"], 1);
    let r = render(&s);
    assert!(blue(&r, 50, 30) && red(&r, 50, 70));
    // Around both: each one swaps.
    let v = arrange(&mut s, json!({"area": [[40, 20], [60, 20], [60, 80], [40, 80]]}));
    assert_eq!(v["count"], 2);
    let r = render(&s);
    assert!(red(&r, 50, 30) && blue(&r, 50, 70));
    assert!(area(&s, a).is_some());
}

#[test]
fn front_and_back_choose_the_member_where_three_objects_overlap() {
    let mut s = session();
    let (a, b) = rings(&mut s);
    // A green bar across the top crossing, in front of both rings.
    let c = id_of(&s.execute("shape.rectangle", &json!({"x": 46, "y": 20, "width": 8, "height": 20})).unwrap());
    s.execute("paint.setFill", &json!({"ids": [c.0], "color": "#00ff00"})).unwrap();
    s.execute("paint.setStroke", &json!({"ids": [c.0], "none": true})).unwrap();
    select(&mut s, &[a, b, c]);
    s.execute("object.intertwine.make", &json!({})).unwrap();
    let green = |r: &Rendered| {
        let p = r.pixel(50, 30);
        p[1] > 200 && p[0] < 60 && p[2] < 60
    };
    assert!(green(&render(&s)));
    arrange(&mut s, json!({"at": [50, 30], "order": "front", "member": a.0}));
    assert!(red(&render(&s), 50, 30), "A is brought to the front of all three");
    arrange(&mut s, json!({"at": [50, 30], "order": "back", "member": a.0}));
    assert!(green(&render(&s)), "sent to the back, the others are over it again in their own order");
    arrange(&mut s, json!({"at": [50, 30], "order": "back"}));
    assert!(blue(&render(&s), 50, 30), "back without a member sends the top one (C) back: B is on top");
    let e = s.execute("object.intertwine.arrange", &json!({"at": [50, 30], "order": "front", "member": 999})).unwrap_err();
    assert!(e.to_string().contains("999"), "{e}");
}

/// The rings with a green bar across their top crossing, in front of both, made into an
/// Intertwine group: (group, a, b, c). A, B and C overlap at (50, 30); only A and B at (50, 70).
fn rings_and_bar(s: &mut Session) -> (NodeId, NodeId, NodeId, NodeId) {
    let (a, b) = rings(s);
    let c = id_of(&s.execute("shape.rectangle", &json!({"x": 46, "y": 20, "width": 8, "height": 20})).unwrap());
    s.execute("paint.setFill", &json!({"ids": [c.0], "color": "#00ff00"})).unwrap();
    s.execute("paint.setStroke", &json!({"ids": [c.0], "none": true})).unwrap();
    select(s, &[a, b, c]);
    let g = id_of(&s.execute("object.intertwine.make", &json!({})).unwrap());
    (g, a, b, c)
}

/// The members of the overlap area of Intertwine group `g` at (x, y), in the order they are drawn
/// there, bottom first.
fn order_at(d: &Document, g: NodeId, x: f64, y: f64) -> Vec<NodeId> {
    use vectorcraft_tools::intertwine::{drawn_order, face_at, faces};
    let children = d.node(g).unwrap().children().unwrap();
    let face = face_at(&faces(d, children), craft_geom::Point::new(x, y)).unwrap();
    drawn_order(children, &face).into_iter().map(|i| children[i].id).collect()
}

/// Bring Forward and Send Backward move an object one place among the objects of one overlap
/// area, keeping the others' order, so every order of three objects can be set there (C, B, A
/// included); the other areas stay as they are.
#[test]
fn forward_and_backward_move_an_object_one_place_in_an_area() {
    let mut s = session();
    let (g, a, b, c) = rings_and_bar(&mut s);
    let order = |s: &Session| order_at(&s.doc().unwrap().doc, g, 50.0, 30.0);
    let v = arrange(&mut s, json!({"at": [50, 30], "order": "forward", "member": a.0}));
    assert_eq!((&v["count"], &v["top"]), (&json!(1), &json!([c.0])));
    assert_eq!(order(&s), [b, a, c]);
    arrange(&mut s, json!({"at": [50, 30], "order": "backward", "member": c.0}));
    assert_eq!(order(&s), [b, c, a]);
    assert!(red(&render(&s), 50, 30), "A is on top");
    let v = arrange(&mut s, json!({"at": [50, 30], "order": "forward", "member": b.0}));
    assert_eq!(v["top"], json!([a.0]));
    assert_eq!(order(&s), [c, b, a], "the reverse of the group's order");
    assert_eq!(hit(&s, 50.0, 30.0), Some(a), "a click picks the object drawn on top");
    // Without a member: forward moves the object right below the top, backward the top one.
    arrange(&mut s, json!({"at": [50, 30], "order": "backward"}));
    assert_eq!(order(&s), [c, a, b]);
    assert!(blue(&render(&s), 50, 30));
    assert_eq!(hit(&s, 50.0, 30.0), Some(b));
    arrange(&mut s, json!({"at": [50, 30], "order": "forward"}));
    assert_eq!(order(&s), [c, b, a]);
    // Bring to Front and Send to Back keep the order of the others.
    arrange(&mut s, json!({"at": [50, 30], "order": "front", "member": c.0}));
    assert_eq!(order(&s), [b, a, c]);
    arrange(&mut s, json!({"at": [50, 30], "order": "back", "member": a.0}));
    assert_eq!(order(&s), [a, b, c]);
    // The crossing where only the rings overlap is as it was.
    assert_eq!(order_at(&s.doc().unwrap().doc, g, 50.0, 70.0), [a, b]);
    assert!(blue(&render(&s), 50, 70));
    // There only the rings count: forward moves A over B, and C is not in that area.
    let v = arrange(&mut s, json!({"at": [50, 70], "order": "forward"}));
    assert_eq!(v["top"], json!([a.0]));
    assert!(red(&render(&s), 50, 70));
    let e = s.execute("object.intertwine.arrange", &json!({"at": [50, 70], "order": "backward", "member": c.0})).unwrap_err();
    assert!(e.to_string().contains("not in the overlap"), "{e}");
    assert_eq!(order(&s), [a, b, c]);
}

/// An object already at the end it is moved to is not moved: no area changes and no undo step is
/// recorded. One move is one undo step, and undo, redo and a saved file keep the order.
#[test]
fn a_move_that_changes_nothing_records_nothing_and_orders_survive_undo_and_save() {
    let mut s = session();
    let (g, a, b, c) = rings_and_bar(&mut s);
    let undo = |s: &Session| s.doc().unwrap().history.undo.len();
    let before = undo(&s);
    for (order, member) in [("forward", c), ("front", c), ("backward", a), ("back", a)] {
        let v = arrange(&mut s, json!({"at": [50, 30], "order": order, "member": member.0}));
        assert_eq!((&v["count"], &v["top"]), (&json!(0), &json!([])), "{order}");
    }
    assert_eq!(undo(&s), before, "nothing to undo");
    arrange(&mut s, json!({"at": [50, 30], "order": "forward", "member": b.0}));
    arrange(&mut s, json!({"at": [50, 30], "order": "backward", "member": c.0}));
    arrange(&mut s, json!({"at": [50, 30], "order": "forward", "member": a.0}));
    assert_eq!(undo(&s), before + 3, "one undo step a move");
    let order = |s: &Session| order_at(&s.doc().unwrap().doc, g, 50.0, 30.0);
    assert_eq!(order(&s), [c, b, a]);
    s.execute("edit.undo", &json!({})).unwrap();
    assert_eq!(order(&s), [c, a, b]);
    s.execute("edit.redo", &json!({})).unwrap();
    assert_eq!(order(&s), [c, b, a]);
    let data = s.execute("document.export", &json!({"format": "vectorcraft"})).unwrap()["dataBase64"].clone();
    let mut o = Session::new();
    o.execute("document.open", &json!({"name": "rings.vectorcraft", "dataBase64": data})).unwrap();
    assert_eq!(order_at(&o.doc().unwrap().doc, g, 50.0, 30.0), [c, b, a]);
    assert!(red(&render(&o), 50, 30) && blue(&render(&o), 50, 70));
    // Expand draws the same.
    s.execute("object.expand", &json!({"fill": false, "stroke": false})).unwrap();
    assert!(red(&render(&s), 50, 30) && blue(&render(&s), 50, 70));
}

/// Where three or more objects overlap, hovering highlights the outline of the object nearest to
/// the pointer.
#[test]
fn hovering_where_three_overlap_highlights_the_nearest_object() {
    use kurbo::Shape;
    let mut s = session();
    // Squares from x = 0, 20 and 40, 60 wide: all three overlap from x = 40 to 60.
    let ids: Vec<NodeId> =
        [0, 20, 40].iter().map(|x| id_of(&s.execute("shape.rectangle", &json!({"x": x, "y": 0, "width": 60, "height": 60})).unwrap())).collect();
    select(&mut s, &ids);
    s.execute("object.intertwine.make", &json!({})).unwrap();
    let _steady = steady_live_inputs();
    let highlighted = |s: &mut Session, x: f64| {
        let o = hovered(s, x, 30.0);
        let [vectorcraft_tools::Overlay::Path { path, .. }] = o.as_slice() else { panic!("one highlight: {o:?}") };
        let r = path.bounding_box();
        (r.x0, r.x1)
    };
    // Within the half point a 1 pt stroke reaches past each edge.
    let near = |(x0, x1): (f64, f64), (e0, e1): (f64, f64)| (x0 - e0).abs() <= 0.6 && (x1 - e1).abs() <= 0.6;
    // By the left edge of the third square, then by the right edge of the first one.
    let h = highlighted(&mut s, 41.0);
    assert!(near(h, (40.0, 100.0)), "{h:?}");
    let h = highlighted(&mut s, 59.0);
    assert!(near(h, (0.0, 60.0)), "{h:?}");
    // Where two overlap, the area is highlighted.
    let h = highlighted(&mut s, 30.0);
    assert!(near(h, (20.0, 40.0)), "{h:?}");
}

#[test]
fn release_gives_the_objects_back_as_they_were() {
    let mut s = session();
    let (g, a, b) = intertwined(&mut s);
    arrange(&mut s, json!({"at": [50, 30]}));
    let v = s.execute("object.intertwine.release", &json!({})).unwrap();
    assert_eq!(v["ids"], json!([a.0, b.0]));
    let d = &s.doc().unwrap().doc;
    assert!(d.node(g).is_none());
    assert!(d.node(a).unwrap().extras().intertwine.is_none());
    assert!(blue(&render(&s), 50, 30));
    // Undo brings the group back, arranged.
    s.execute("edit.undo", &json!({})).unwrap();
    assert!(red(&render(&s), 50, 30));
}

/// #2540: Object › Expand turns the group into a plain group of what it draws (the rings, then the
/// part of A drawn over B as a clip group) in one undo step, looking the same; Ungroup then takes
/// it apart.
#[test]
fn expand_turns_the_group_into_plain_art_that_ungroups() {
    let mut s = session();
    let (g, a, b) = intertwined(&mut s);
    arrange(&mut s, json!({"at": [50, 30]}));
    assert_eq!(s.execute("object.expand.info", &json!({})).unwrap()["object"], json!(true));
    let undo = s.doc().unwrap().history.undo.len();
    s.execute("object.expand", &json!({"fill": false, "stroke": false})).unwrap();
    let n = s.doc().unwrap().doc.node(g).unwrap().clone();
    let NodeKind::Group { children, clip: false } = &n.kind else { panic!("a group: {}", n.kind_label()) };
    assert_eq!(children.len(), 3, "the rings, then the part of A drawn over B");
    assert_eq!((children[0].id, children[1].id), (a, b), "the rings keep their ids and order");
    assert!(matches!(children[2].kind, NodeKind::Group { clip: true, .. }));
    assert!(children.iter().all(|c| c.extras().intertwine.is_none()), "no area is left over");
    let mut ids = vec![];
    n.walk(&mut |c| ids.push(c.id));
    let unique: std::collections::HashSet<_> = ids.iter().collect();
    assert!(unique.len() == ids.len() && !ids.contains(&NodeId(0)), "the generated art has ids of its own: {ids:?}");
    assert_eq!(s.doc().unwrap().history.undo.len(), undo + 1, "one undo step");
    assert_eq!(s.doc().unwrap().selection.objects.to_vec(), [g]);
    assert_eq!(s.execute("object.expand.info", &json!({})).unwrap()["object"], json!(false), "nothing live is left");
    let r = render(&s);
    assert!(red(&r, 50, 30) && blue(&r, 50, 70), "it looks as it did");
    // Plain art: Ungroup takes it apart.
    s.execute("object.ungroup", &json!({})).unwrap();
    assert!(s.doc().unwrap().doc.node(g).is_none());
    assert_eq!(s.doc().unwrap().selection.objects.len(), 3);
    let r = render(&s);
    assert!(red(&r, 50, 30) && blue(&r, 50, 70));
    // Undo brings the Intertwine group back.
    s.execute("edit.undo", &json!({})).unwrap();
    s.execute("edit.undo", &json!({})).unwrap();
    assert!(matches!(s.doc().unwrap().doc.node(g).unwrap().kind, NodeKind::Intertwine { .. }));
}

/// The objects of an Intertwine group never knock each other out, so translucent rings show through
/// each other after Object › Expand too, with Knockout Group On or neutral in a knockout group.
#[test]
fn expand_keeps_translucent_objects_showing_through_each_other() {
    for grouped in [false, true] {
        let mut s = session();
        let (g, a, b) = intertwined(&mut s);
        s.execute("transparency.set", &json!({"ids": [a.0, b.0], "opacity": 50})).unwrap();
        select(&mut s, &[g]);
        if grouped {
            s.execute("object.group", &json!({})).unwrap();
        }
        s.execute("transparency.set", &json!({"knockout": "on"})).unwrap();
        select(&mut s, &[g]);
        let before = render(&s);
        assert!(before.pixel(50, 30)[3] > before.pixel(35, 26)[3] + 30, "grouped {grouped}: the crossing shows both rings");
        s.execute("object.expand", &json!({"fill": false, "stroke": false})).unwrap();
        let group = s.doc().unwrap().doc.node(g).unwrap();
        assert!(matches!(group.kind, NodeKind::Group { .. }), "grouped {grouped}");
        assert_eq!(group.knockout, vectorcraft_doc::Knockout::Off, "grouped {grouped}");
        let off = before.pixels.iter().zip(&render(&s).pixels).map(|(a, b)| a.abs_diff(*b)).max().unwrap();
        assert!(off <= 2, "grouped {grouped}: the drawing changes by {off}");
    }
}

/// Expand reaches an Intertwine group inside a selected group, and with every option on also
/// outlines the strokes of the rings and of the part drawn over the other one.
#[test]
fn expand_reaches_intertwine_groups_in_groups_and_outlines_their_strokes() {
    let mut s = session();
    let (g, ..) = intertwined(&mut s);
    arrange(&mut s, json!({"at": [50, 30]}));
    let c = id_of(&s.execute("shape.rectangle", &json!({"x": 0, "y": 0, "width": 5, "height": 5})).unwrap());
    select(&mut s, &[g, c]);
    let outer = id_of(&s.execute("object.group", &json!({})).unwrap());
    s.execute("object.expand", &json!({})).unwrap();
    let (mut intertwines, mut strokes) = (0, 0);
    s.doc().unwrap().doc.node(outer).unwrap().walk(&mut |n| {
        intertwines += usize::from(matches!(n.kind, NodeKind::Intertwine { .. }));
        strokes += usize::from(!n.appearance.stroke_paint().is_none());
    });
    assert_eq!((intertwines, strokes), (0, 0));
    let r = render(&s);
    assert!(red(&r, 50, 30) && blue(&r, 50, 70), "it looks as it did");
    let info = s.execute("object.expand.info", &json!({})).unwrap();
    assert_eq!((&info["object"], &info["stroke"]), (&json!(false), &json!(false)), "nothing is left to expand");
}

#[test]
fn the_arranged_areas_move_with_the_group() {
    let mut s = session();
    let (g, ..) = intertwined(&mut s);
    arrange(&mut s, json!({"at": [50, 30]}));
    select(&mut s, &[g]);
    s.execute("object.move", &json!({"dx": 0, "dy": 10})).unwrap();
    let r = render(&s);
    assert!(red(&r, 50, 40) && blue(&r, 50, 80));
}

/// An Intertwine group of a red rectangle, (10, 10) to (40, 30), and a blue one, (25, 15) to
/// (60, 40), with the red one raised over the blue one where they overlap; `more` is a further
/// member.
fn woven(more: Option<Node>) -> Node {
    use craft_geom::{Rect, shapes};
    use vectorcraft_doc::color::{Color, Paint};

    let rect = |id, r: Rect, color| Node::path(NodeId(id), shapes::rectangle(r), Appearance::basic(Paint::solid(color), Paint::None, 0.0));
    let mut back = rect(101, Rect::new(10.0, 10.0, 40.0, 30.0), Color::rgb(1.0, 0.0, 0.0));
    back.extras_mut().intertwine = Some(Box::new(shapes::rectangle(Rect::new(25.0, 15.0, 40.0, 30.0))));
    let front = rect(102, Rect::new(25.0, 15.0, 60.0, 40.0), Color::rgb(0.0, 0.0, 1.0));
    let children = [back, front].into_iter().chain(more).map(Arc::new).collect();
    Node::new(NodeId(100), NodeKind::Intertwine { children })
}

/// `n` with the effects `list`.
fn with_effects(mut n: Node, list: &[(&str, Value)]) -> Node {
    n.appearance.effects.extend(list.iter().map(|(id, params)| vectorcraft_render::effects::new_effect(id, params).unwrap()));
    n
}

/// A 100 pt document of `n` alone, with `art` as its symbol "Woven", as the canvas draws it.
fn drawn_alone(n: Node, art: &Node) -> Rendered {
    let mut d = Document::new(100.0, 100.0);
    d.raise_next_id(1000);
    d.symbols.push(vectorcraft_doc::Symbol { name: "Woven".into(), art: Arc::new(art.clone()), dynamic: false });
    let layer = d.layers[0].id;
    d.insert(Some(layer), 0, n).unwrap();
    vectorcraft_render::Renderer::new().render(&d, 100, 100, Affine::IDENTITY, &Default::default())
}

/// The largest difference between two drawings in one channel of one pixel.
fn apart(a: &Rendered, b: &Rendered) -> u8 {
    assert_eq!(a.pixels.len(), b.pixels.len());
    a.pixels.iter().zip(&b.pixels).map(|(a, b)| a.abs_diff(*b)).max().unwrap()
}

/// The canvas draws an Intertwine group with effects of its own as it draws the plain group of its
/// art with the same effects, raised part included: geometry effects, a raster effect, and a
/// geometry effect before a 3D effect that builds a solid and before one that a missing image in
/// the group keeps from building.
#[test]
fn the_canvas_draws_the_groups_own_effects_as_on_its_expanded_art() {
    let down = || ("distort.transform", json!({"moveV": 40}));
    let image = vectorcraft_doc::ImageObject {
        key: "missing".into(),
        width: 10,
        height: 10,
        xf: Affine::IDENTITY,
        link: None,
        placement: Default::default(),
        pixels: None,
    };
    let image = || Node::new(NodeId(103), NodeKind::Image(Box::new(image.clone())));
    let extrude = || ("threeD.extrude", json!({}));
    let cases = [
        ("Transform", woven(None), vec![down()]),
        ("Transform with a copy", woven(None), vec![("distort.transform", json!({"moveV": 40, "copies": 1}))]),
        ("Roughen", woven(None), vec![("distort.roughen", json!({"size": 6, "relative": false}))]),
        ("Offset Path", woven(None), vec![("path.offsetPath", json!({"offset": 5}))]),
        ("Drop Shadow", woven(None), vec![("stylize.dropShadow", json!({"x": 8, "y": 8, "blur": 0}))]),
        ("Transform, then a solid", woven(None), vec![down(), extrude()]),
        ("Transform, then no solid", woven(Some(image())), vec![down(), extrude()]),
    ];
    for (what, plain, effects) in cases {
        let expanded = vectorcraft_render::effects::expanded_live_group(None, &plain);
        assert!(matches!(expanded.kind, NodeKind::Group { .. }), "{what}");
        let live = drawn_alone(with_effects(plain.clone(), &effects), &plain);
        let group = drawn_alone(with_effects(expanded, &effects), &plain);
        let rest = effects.get(1..).unwrap_or_default();
        assert!(apart(&live, &drawn_alone(with_effects(plain.clone(), rest), &plain)) > 100, "{what} shows");
        assert!(apart(&live, &group) <= 1, "{what}: {} from the expanded group", apart(&live, &group));
        if matches!(what, "Transform" | "Transform, then no solid") {
            assert!(red(&live, 30, 60) && blue(&live, 50, 75), "{what} moves the woven art");
            assert_eq!(live.pixel(30, 20)[3], 0, "{what} leaves nothing at its own place");
        }
    }
}

/// Inside a group, a repeat, a blend, a symbol and an envelope, an Intertwine group's own Transform
/// moves its art once, 40 pt down, as it moves the plain group of that art.
#[test]
fn a_container_draws_the_groups_own_effect_once() {
    use vectorcraft_doc::{BlendSpacing, BlendSpec, EnvelopeKind, RepeatKind, RepeatSpec};

    type Case<'a> = (&'a str, &'a dyn Fn(&Node) -> NodeKind);

    let down = [("distort.transform", json!({"moveV": 40}))];
    let live = with_effects(woven(None), &down);
    let plain = with_effects(vectorcraft_render::effects::expanded_live_group(None, &woven(None)), &down);
    let grid = |n: &Node| {
        let mut spec = RepeatSpec::grid(vec![Arc::new(n.clone())], 0.0, 0.0);
        let RepeatKind::Grid { rows, cols, .. } = &mut spec.kind else { panic!("a grid") };
        (*rows, *cols) = (1, 1);
        NodeKind::Repeat(spec)
    };
    let blend = |n: &Node| {
        // Far away, so that the step and this end are outside the drawing.
        let dot = Node::path(NodeId(110), craft_geom::shapes::rectangle(craft_geom::Rect::new(900.0, 0.0, 905.0, 5.0)), Appearance::default_art());
        NodeKind::Blend {
            children: vec![Arc::new(n.clone()), Arc::new(dot)],
            spec: Box::new(BlendSpec { spacing: BlendSpacing::Steps(1), ..Default::default() }),
        }
    };
    let envelope = |n: &Node| NodeKind::Envelope {
        content: vec![Arc::new(n.clone())],
        kind: Box::new(EnvelopeKind::Warp { style: "arc".into(), bend: 20.0, h: 0.0, v: 0.0, horizontal: true, version: 1 }),
        frame: Box::new(Affine::IDENTITY),
        options: Default::default(),
        fidelity: 50.0,
        editing: false,
    };
    let cases: [Case; 4] = [
        ("group", &|n| NodeKind::Group { children: vec![Arc::new(n.clone())], clip: false }),
        ("repeat", &grid),
        ("blend", &blend),
        ("symbol", &|_| NodeKind::SymbolInstance { symbol: "Woven".into(), xf: Affine::IDENTITY }),
    ];
    // The container's own Transform moves the art 30 pt to the right on top of that.
    let right = [("distort.transform", json!({"moveH": 30}))];
    for (what, kind) in cases {
        let of = |n: &Node, own: &[(&str, Value)]| drawn_alone(with_effects(Node::new(NodeId(200), kind(n)), own), n);
        let (a, moved) = (of(&live, &[]), of(&live, &right));
        let off = (apart(&a, &of(&plain, &[])), apart(&moved, &of(&plain, &right)));
        assert!(off.0 <= 1 && off.1 <= 1, "in a {what}: {off:?} from the expanded group");
        assert!(red(&a, 30, 60) && blue(&a, 50, 75), "in a {what}, the art is 40 pt lower");
        assert_eq!(a.pixel(12, 12)[3], 0, "in a {what}, nothing stays at its own place");
        assert!(red(&moved, 60, 60) && blue(&moved, 80, 75), "in a {what} that moves its art too");
    }
    // An envelope bends the art out of the places checked above.
    let bent = |n: &Node, own: &[(&str, Value)]| drawn_alone(with_effects(Node::new(NodeId(200), envelope(n)), own), n);
    let unmoved = woven(None);
    for own in [&right[..0], &right[..]] {
        let art = bent(&live, own);
        let off = apart(&art, &bent(&plain, own));
        assert!(off <= 1, "in an envelope with {} effects: {off} from the expanded group", own.len());
        assert!(apart(&art, &bent(&unmoved, own)) > 100, "in an envelope with {} effects, the group's effect draws", own.len());
    }
}

/// A click and the preview bounds follow the art that the group's own effect moves, the raised part
/// included, and Outline mode keeps the objects' own places.
#[test]
fn a_click_and_the_preview_bounds_follow_the_groups_own_effect() {
    let mut s = session();
    let (g, a, b) = intertwined(&mut s);
    arrange(&mut s, json!({"at": [50, 30]}));
    select(&mut s, &[g]);
    s.execute("effect.apply", &json!({"effect": "distort.transform", "item": null, "params": {"moveV": 20}})).unwrap();
    let r = render(&s);
    assert!(red(&r, 50, 50) && blue(&r, 50, 90), "the woven rings are 20 pt lower");
    assert_eq!(hit(&s, 50.0, 50.0), Some(a), "A is on top in the raised part");
    assert_eq!(hit(&s, 50.0, 90.0), Some(b), "B is on top elsewhere");
    assert_eq!(hit(&s, 35.0, 25.0), None, "where A is without the effect");
    let doc = &s.doc().unwrap().doc;
    let outline = vectorcraft_doc::hit::HitOptions { outline: true, ..Default::default() };
    let at = |y| vectorcraft_doc::hit::hit_test(doc, craft_geom::Point::new(35.0, y), outline).map(|h| h.leaf);
    assert_eq!((at(25.0), at(95.0)), (Some(a), None), "Outline mode");
    let node = doc.node(g).unwrap();
    let symbols = doc.symbol_boxes();
    let (own, drawn) = (node.visual_bounds().unwrap(), vectorcraft_render::effects::preview::visual_bounds(&symbols, node).unwrap());
    assert!((drawn.y0 - own.y0 - 20.0).abs() < 0.01 && (drawn.y1 - own.y1 - 20.0).abs() < 0.01, "{own:?} {drawn:?}");
}

/// A Transform turns the group around the middle of the box that holds its art and the shadow listed
/// before the Transform, here (50, 60), and a click takes the object on top in the turned art.
#[test]
fn a_click_follows_a_turn_around_the_art_and_its_shadow() {
    let mut s = session();
    let (g, a, b) = intertwined(&mut s);
    arrange(&mut s, json!({"at": [50, 30]}));
    for (effect, params) in [("stylize.dropShadow", json!({"x": 0, "y": 20, "blur": 0})), ("distort.transform", json!({"rotate": 180}))] {
        select(&mut s, &[g]);
        s.execute("effect.apply", &json!({"effect": effect, "item": null, "params": params})).unwrap();
    }
    let r = render(&s);
    assert!(red(&r, 50, 90) && blue(&r, 50, 50), "the rings are turned around y 60");
    assert_eq!(hit(&s, 50.0, 90.0), Some(a), "A is on top in the raised part");
    assert_eq!(hit(&s, 50.0, 50.0), Some(b), "B is on top elsewhere");
}

/// Use Preview Bounds measures the shadows of an Intertwine group that its own Transform moves where
/// they are drawn, as on the plain group of its art: a Drop Shadow of the group and one of an object
/// in it. With a 3D effect, the shadow of the group falls from the box it is measured by without one.
#[test]
fn the_preview_bounds_hold_the_shadows_of_the_moved_art() {
    use craft_geom::{Rect, Vec2};

    let measured = |n: Node| {
        let mut d = Document::new(100.0, 100.0);
        d.raise_next_id(1000);
        let layer = d.layers[0].id;
        d.insert(Some(layer), 0, n).unwrap();
        vectorcraft_render::effects::preview::bounds_of(&d, &[NodeId(100)], true).unwrap()
    };
    let near = |a: Rect, b: Rect| [a.x0 - b.x0, a.y0 - b.y0, a.x1 - b.x1, a.y1 - b.y1].iter().map(|d| d.abs()).fold(0.0, f64::max) < 0.01;
    let down = || ("distort.transform", json!({"moveV": 40}));
    let shadow = |x: i32, y: i32| ("stylize.dropShadow", json!({"x": x, "y": y, "blur": 0}));
    let mut shaded = woven(None);
    let front = Arc::make_mut(&mut shaded.children_mut().unwrap()[1]);
    *front = with_effects(front.clone(), &[shadow(8, 30)]);
    // The art is drawn from (10, 50) to (60, 80).
    let cases = [
        ("the group's shadow", woven(None), vec![down(), shadow(8, 8)], Rect::new(10.0, 50.0, 68.0, 88.0)),
        ("an object's shadow", shaded, vec![down()], Rect::new(10.0, 50.0, 68.0, 110.0)),
    ];
    for (what, plain, effects, want) in cases {
        let expanded = vectorcraft_render::effects::expanded_live_group(None, &plain);
        let (live, group) = (measured(with_effects(plain, &effects)), measured(with_effects(expanded, &effects)));
        assert!(near(live, want), "{what}: {live:?}, not {want:?}");
        assert!(near(live, group), "{what}: {live:?}, and {group:?} for the expanded group");
    }
    let solid = with_effects(woven(None), &[down(), ("threeD.extrude", json!({}))]);
    let flat = measured(solid.clone());
    let (live, want) = (measured(with_effects(solid, &[shadow(8, 8)])), flat.union(flat + Vec2::new(8.0, 8.0)));
    assert!(near(live, want), "a 3D effect: {live:?}, not {want:?}");
}

/// With a raster effect on the group and a geometry effect on one of its objects, a click still
/// takes the object that is on top where it is made.
#[test]
fn a_click_keeps_the_woven_order_under_effects_of_the_group_and_a_member() {
    let mut s = session();
    let (g, a, b) = intertwined(&mut s);
    arrange(&mut s, json!({"at": [50, 30]}));
    for (id, effect, params) in [(g, "stylize.dropShadow", json!({"x": 0, "y": 0})), (a, "distort.transform", json!({"moveV": 1}))] {
        select(&mut s, &[id]);
        s.execute("effect.apply", &json!({"effect": effect, "item": null, "params": params})).unwrap();
    }
    let r = render(&s);
    assert!(red(&r, 50, 30) && blue(&r, 50, 70));
    assert_eq!((hit(&s, 50.0, 30.0), hit(&s, 50.0, 70.0)), (Some(a), Some(b)));
}

/// In a group that a Transform effect of its own moves, a click on the raised part of an Intertwine
/// group takes the object drawn on top there, also with a group between the two and with an effect
/// of the Intertwine group's own.
#[test]
fn a_click_on_a_raised_part_in_a_moved_group_takes_the_object_on_top() {
    let down = json!({"moveV": 10});
    for (nested, woven_moves) in [(false, false), (true, false), (false, true)] {
        let case = format!("nested {nested}, an effect of the Intertwine group {woven_moves}");
        let mut s = session();
        let (g, a, b) = intertwined(&mut s);
        arrange(&mut s, json!({"at": [50, 30]}));
        let move_down = |s: &mut Session, id: NodeId| {
            select(s, &[id]);
            s.execute("effect.apply", &json!({"effect": "distort.transform", "item": null, "params": down})).unwrap();
        };
        if woven_moves {
            move_down(&mut s, g);
        }
        let mut outer = g;
        for _ in 0..1 + usize::from(nested) {
            select(&mut s, &[outer]);
            outer = id_of(&s.execute("object.group", &json!({})).unwrap());
        }
        move_down(&mut s, outer);
        let by = if woven_moves { 20 } else { 10 };
        let (r, y) = (render(&s), f64::from(by));
        assert!(red(&r, 50, 30 + by) && blue(&r, 50, 70 + by), "the woven rings are {by} pt lower: {case}");
        assert_eq!(hit(&s, 50.0, 30.0 + y), Some(a), "A is on top in the raised part: {case}");
        assert_eq!(hit(&s, 50.0, 70.0 + y), Some(b), "B is on top elsewhere: {case}");
    }
}

/// Object › Expand with an effect of the group's own leaves the drawing as it was, in one undo
/// step that brings back the live group with its effect.
#[test]
fn expand_keeps_the_drawing_of_the_groups_own_effect() {
    for effect in [("distort.transform", json!({"moveV": 20})), ("distort.roughen", json!({"size": 4, "relative": false}))] {
        let mut s = session();
        let (g, ..) = intertwined(&mut s);
        arrange(&mut s, json!({"at": [50, 30]}));
        select(&mut s, &[g]);
        let plain = render(&s);
        s.execute("effect.apply", &json!({"effect": effect.0, "item": null, "params": effect.1})).unwrap();
        let before = render(&s);
        assert!(apart(&plain, &before) > 100, "{} draws", effect.0);
        let (layers, undo) = (s.doc().unwrap().doc.layers.clone(), s.doc().unwrap().history.undo.len());
        s.execute("object.expand", &json!({"fill": false, "stroke": false})).unwrap();
        let after = render(&s);
        assert!(apart(&before, &after) <= 1, "{}: {}", effect.0, apart(&before, &after));
        let mut live = 0;
        s.doc().unwrap().doc.node(g).unwrap().walk(&mut |n| {
            live += usize::from(matches!(n.kind, NodeKind::Intertwine { .. }) || !n.appearance.effects.is_empty());
        });
        assert_eq!(live, 0, "{}: nothing live is left", effect.0);
        assert_eq!(s.doc().unwrap().history.undo.len(), undo + 1, "one undo step");
        s.execute("edit.undo", &json!({})).unwrap();
        assert!(s.doc().unwrap().doc.layers == layers, "{}: Undo brings back the live group", effect.0);
    }
}

/// Red members whose drawing a random effect decides: Transform effects with Random on of a path, of
/// its fill, of a path in a group, of a group and of the keys of a blend, and a Roughen effect.
fn random_members() -> Vec<(&'static str, Node)> {
    use craft_geom::{Rect, shapes};
    use vectorcraft_doc::color::{Color, Paint};
    use vectorcraft_doc::{BlendSpacing, BlendSpec};

    let red = || Appearance::basic(Paint::solid(Color::rgb(1.0, 0.0, 0.0)), Paint::None, 0.0);
    let square = |id, r: Rect| Node::path(NodeId(id), shapes::rectangle(r), red());
    let path = |id| square(id, Rect::new(10.0, 10.0, 30.0, 25.0));
    let random = || [("distort.transform", json!({"moveH": 40, "moveV": 20, "rotate": 90, "scaleH": 180, "random": true}))];
    let group = |id, n: Node| Node::new(NodeId(id), NodeKind::Group { children: vec![Arc::new(n)], clip: false });
    let mut row = path(101);
    let [(id, params)] = random();
    row.appearance.items[0].effects_mut().push(vectorcraft_render::effects::new_effect(id, &params).unwrap());
    let key = |id, x| with_effects(square(id, Rect::new(x, 10.0, x + 10.0, 20.0)), &[("distort.transform", json!({"moveV": 30, "random": true}))]);
    let blend = NodeKind::Blend {
        children: vec![Arc::new(key(105, 10.0)), Arc::new(key(106, 50.0))],
        spec: Box::new(BlendSpec { spacing: BlendSpacing::Steps(1), ..Default::default() }),
    };
    vec![
        ("a path", with_effects(path(101), &random())),
        ("a fill", row),
        ("a path in a group", group(103, with_effects(path(101), &random()))),
        ("a group", with_effects(group(101, path(104)), &random())),
        ("the keys of a blend", Node::new(NodeId(101), blend)),
        ("Roughen", with_effects(path(101), &[("distort.roughen", json!({"size": 2, "relative": false}))])),
    ]
}

/// A 100 pt document of `member` over a blue rectangle, (0, 0) to (80, 60): in an Intertwine group
/// that raises it over the whole rectangle in front of it, or in a plain group in front of it.
fn over_blue(member: &Node, raised: bool) -> Session {
    use craft_geom::{Rect, shapes};
    use vectorcraft_doc::color::{Color, Paint};

    let whole = shapes::rectangle(Rect::new(0.0, 0.0, 80.0, 60.0));
    let blue = Node::path(NodeId(102), whole.clone(), Appearance::basic(Paint::solid(Color::rgb(0.0, 0.0, 1.0)), Paint::None, 0.0));
    let mut member = member.clone();
    let kind = if raised {
        member.extras_mut().intertwine = Some(Box::new(whole));
        NodeKind::Intertwine { children: vec![Arc::new(member), Arc::new(blue)] }
    } else {
        NodeKind::Group { children: vec![Arc::new(blue), Arc::new(member)], clip: false }
    };
    let mut s = session();
    let d = Arc::make_mut(&mut s.doc_mut().unwrap().doc);
    d.raise_next_id(1000);
    let layer = d.layers[0].id;
    d.insert(Some(layer), 0, Node::new(NodeId(100), kind)).unwrap();
    s
}

/// The part of a member that is drawn over another object is drawn as the member is, with the values
/// that a random effect gives the member, before Object › Expand and after it.
#[test]
fn a_raised_part_draws_a_random_effect_as_its_member_does() {
    for (what, member) in random_members() {
        let (mut raised, mut plain) = (over_blue(&member, true), over_blue(&member, false));
        let (woven, on_top) = (render(&raised), render(&plain));
        let reds = (0..60).flat_map(|y| (0..80).map(move |x| (x, y))).filter(|(x, y)| red(&on_top, *x, *y)).count();
        assert!(reds > 50, "{what}: {reds} red pixels");
        assert!(apart(&woven, &on_top) <= 1, "{what}: {} from the member on top", apart(&woven, &on_top));
        let expanded = |s: &mut Session| {
            select(s, &[NodeId(100)]);
            s.execute("object.expand", &json!({"fill": false, "stroke": false})).unwrap();
            render(s)
        };
        let after = expanded(&mut raised);
        assert!(apart(&woven, &after) <= 1, "{what}: Expand changes the raised part by {}", apart(&woven, &after));
        // Expand reads the effects of an object, not those of its fills: a plain group whose only
        // effect is on a fill has nothing to expand.
        if what != "a fill" {
            let after = expanded(&mut plain);
            assert!(apart(&on_top, &after) <= 1, "{what}: Expand changes the member by {}", apart(&on_top, &after));
        }
    }
}

/// A click on the raised part of a member with a random effect takes the member, and a click beside
/// that part takes the object it is raised over.
#[test]
fn a_click_on_a_raised_part_with_a_random_effect_takes_its_member() {
    for (what, member) in random_members() {
        let s = over_blue(&member, true);
        let r = render(&s);
        // Clicks reach 3 pt, so only places with one color within 4 px count.
        let around = |x: u32, y: u32, color: fn(&Rendered, u32, u32) -> bool| (y - 4..=y + 4).all(|y| (x - 4..=x + 4).all(|x| color(&r, x, y)));
        let (mut on_red, mut on_blue) = (0, 0);
        for (x, y) in (5..75).step_by(2).flat_map(|x| (5..55).step_by(2).map(move |y| (x, y))) {
            let taken = || hit(&s, f64::from(x) + 0.5, f64::from(y) + 0.5);
            if around(x, y, red) {
                assert_ne!(taken(), Some(NodeId(102)), "{what}: red at ({x}, {y})");
                assert_ne!(taken(), None, "{what}: red at ({x}, {y})");
                on_red += 1;
            } else if around(x, y, blue) {
                // A blend also takes clicks between its keys and steps.
                if !matches!(member.kind, NodeKind::Blend { .. }) {
                    assert_eq!(taken(), Some(NodeId(102)), "{what}: blue at ({x}, {y})");
                }
                on_blue += 1;
            }
        }
        assert!(on_red > 0 && on_blue > 0, "{what}: {on_red} red and {on_blue} blue places");
    }
}

#[test]
fn the_woven_rings_survive_save_and_export() {
    let mut s = session();
    intertwined(&mut s);
    arrange(&mut s, json!({"at": [50, 30]}));
    for format in ["vectorcraft", "svg", "pdf"] {
        let data = s.execute("document.export", &json!({"format": format})).unwrap()["dataBase64"].clone();
        let mut o = Session::new();
        o.execute("document.open", &json!({"name": format!("rings.{format}"), "dataBase64": data})).unwrap();
        let r = render(&o);
        assert!(red(&r, 50, 30) && blue(&r, 50, 70), "{format}");
    }
}

#[test]
fn what_cannot_be_intertwined_is_refused_with_a_reason() {
    let mut s = session();
    let (a, b) = rings(&mut s);
    select(&mut s, &[a]);
    let e = s.execute("object.intertwine.make", &json!({})).unwrap_err();
    assert!(e.to_string().contains("two or more"), "{e}");
    select(&mut s, &[a, b]);
    let g = id_of(&s.execute("object.intertwine.make", &json!({})).unwrap());
    let c = id_of(&s.execute("shape.rectangle", &json!({"x": 0, "y": 0, "width": 5, "height": 5})).unwrap());
    let e = s.execute("object.intertwine.make", &json!({"ids": [g.0, c.0]})).unwrap_err();
    assert!(e.to_string().contains("an Intertwine group can't") && !e.to_string().contains("already"), "{e}");
    let e = s.execute("object.intertwine.make", &json!({"ids": [a.0, c.0]})).unwrap_err();
    assert!(e.to_string().contains("already in an Intertwine group"), "{e}");
    select(&mut s, &[g]);
    let e = s.execute("object.intertwine.arrange", &json!({"at": [5, 50]})).unwrap_err();
    assert!(e.to_string().contains("no overlap"), "{e}");
    let e = s.execute("object.intertwine.arrange", &json!({"at": [50, 30], "area": [[0, 0], [1, 0], [1, 1]]})).unwrap_err();
    assert!(e.to_string().contains("either"), "{e}");
    let e = s.execute("object.intertwine.arrange", &json!({"at": [50, 30], "order": "sideways"})).unwrap_err();
    assert!(e.to_string().contains("sideways"), "{e}");
    let e = s.execute("object.intertwine.arrange", &json!({"area": [[0, 0], [1, 0]]})).unwrap_err();
    assert!(e.to_string().contains("polygon"), "{e}");
    let e = s.execute("object.intertwine.arrange", &json!({"id": c.0, "at": [1, 1]})).unwrap_err();
    assert!(e.to_string().contains("not an Intertwine group"), "{e}");
}

// ---------- members dragged in and out in the Layers panel ----------

/// A green rectangle (84..96 × 46..54) that crosses ring B's stroke at (90, 50) and no part of A.
fn green_bar(s: &mut Session) -> NodeId {
    let id = id_of(&s.execute("shape.rectangle", &json!({"x": 84, "y": 46, "width": 12, "height": 8})).unwrap());
    s.execute("paint.setFill", &json!({"ids": [id.0], "color": "#00ff00"})).unwrap();
    s.execute("paint.setStroke", &json!({"ids": [id.0], "none": true})).unwrap();
    id
}

fn kids(s: &Session, g: NodeId) -> Vec<NodeId> {
    s.doc().unwrap().doc.node(g).and_then(vectorcraft_doc::Node::children).map(|c| c.iter().map(|n| n.id).collect()).unwrap_or_default()
}

fn rows(s: &mut Session, ids: &[NodeId], target: NodeId, place: &str, copy: bool) -> Result<Value> {
    s.execute("layer.move", &json!({"ids": ids.iter().map(|i| i.0).collect::<Vec<_>>(), "target": target.0, "place": place, "copy": copy}))
}

fn undo_len(s: &Session) -> usize {
    s.doc().unwrap().history.undo.len()
}

fn has_areas(s: &Session, id: NodeId) -> bool {
    let n = s.doc().unwrap().doc.node(id).unwrap();
    n.extras().intertwine.is_some() || !n.extras().intertwine_tiers.is_empty()
}

fn parent(s: &Session, id: NodeId) -> Option<NodeId> {
    s.doc().unwrap().doc.parent_of(id)
}

/// The help page: "You can drag additional objects into the group later."
#[test]
fn layer_move_adds_a_member_without_losing_existing_weave() {
    let mut s = session();
    let (g, a, b) = intertwined(&mut s);
    arrange(&mut s, json!({"at": [50, 30]}));
    let c = green_bar(&mut s);
    let undo = undo_len(&s);
    rows(&mut s, &[c], g, "inside", false).unwrap();
    assert_eq!(kids(&s, g), [a, b, c], "on top of the group's objects");
    assert_eq!(undo_len(&s), undo + 1, "one undo step");
    assert!(area(&s, a).is_some(), "the arranged overlap is kept");
    let r = render(&s);
    assert!(red(&r, 50, 30) && blue(&r, 50, 70), "the rings are woven as before");
    assert!(green(&r, 90, 50), "the new member is drawn in its own order");
    // A live member: its overlap with B can be arranged.
    assert_eq!(arrange(&mut s, json!({"id": g.0, "at": [90, 50]}))["count"], 1);
    assert!(blue(&render(&s), 90, 50));
    for format in ["vectorcraft", "svg"] {
        let data = s.execute("document.export", &json!({"format": format})).unwrap()["dataBase64"].clone();
        let mut o = Session::new();
        o.execute("document.open", &json!({"name": format!("woven.{format}"), "dataBase64": data})).unwrap();
        let r = render(&o);
        assert!(red(&r, 50, 30) && blue(&r, 50, 70) && blue(&r, 90, 50), "{format}");
    }
    s.execute("edit.undo", &json!({})).unwrap();
    s.execute("edit.undo", &json!({})).unwrap();
    assert_eq!(kids(&s, g), [a, b]);
    assert_eq!(parent(&s, c), parent(&s, g));
    s.execute("edit.redo", &json!({})).unwrap();
    assert_eq!(kids(&s, g), [a, b, c]);
}

#[test]
fn layer_and_node_moves_to_their_own_place_still_replace_a_group_of_one_member() {
    for command in ["layer.move", "node.move"] {
        let mut s = session();
        let (g, a, b) = intertwined(&mut s);
        let move_member = |s: &mut Session, member: NodeId| {
            let params = if command == "layer.move" { json!({"ids": [member.0], "target": g.0}) } else { json!({"id": member.0, "parent": g.0}) };
            s.execute(command, &params).unwrap();
        };
        let undo = undo_len(&s);
        move_member(&mut s, b);
        assert_eq!((kids(&s, g), undo_len(&s)), (vec![a, b], undo), "{command}");
        std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().doc).remove_many(&[b]).unwrap();
        let layer = parent(&s, g);
        move_member(&mut s, a);
        assert_eq!((parent(&s, a), undo_len(&s)), (layer, undo + 1), "{command}");
    }
}

/// An object that overlaps no member still joins the group, beside a member's row too; Alt-drag
/// adds a copy, which starts drawn in its own order everywhere.
#[test]
fn layer_move_accepts_nonoverlapping_member() {
    let mut s = session();
    let (g, a, b) = intertwined(&mut s);
    arrange(&mut s, json!({"at": [50, 30]}));
    let c = id_of(&s.execute("shape.rectangle", &json!({"x": 0, "y": 0, "width": 5, "height": 5})).unwrap());
    rows(&mut s, &[c], a, "above", false).unwrap();
    assert_eq!(kids(&s, g), [a, c, b], "above member A");
    let v = rows(&mut s, &[a], g, "inside", true).unwrap();
    let copy = NodeId(v["ids"][0].as_u64().unwrap());
    assert_eq!(kids(&s, g), [a, c, b, copy]);
    assert!(has_areas(&s, a) && !has_areas(&s, copy), "the copy has no arranged areas");
    let r = render(&s);
    assert!(red(&r, 50, 30) && red(&r, 50, 70), "the copy of A is drawn over B at both crossings");
}

#[test]
fn layer_move_rejects_unsupported_intertwine_members_atomically() {
    let mut s = session();
    let (a, b) = rings(&mut s);
    let p = id_of(&s.execute("shape.rectangle", &json!({"x": 0, "y": 0, "width": 5, "height": 5})).unwrap());
    select(&mut s, &[p]);
    let pg = id_of(&s.execute("object.group", &json!({})).unwrap());
    select(&mut s, &[a, b, pg]);
    let g = id_of(&s.execute("object.intertwine.make", &json!({})).unwrap());
    let d = id_of(&s.execute("shape.rectangle", &json!({"x": 150, "y": 150, "width": 10, "height": 10})).unwrap());
    let e = id_of(&s.execute("shape.rectangle", &json!({"x": 155, "y": 150, "width": 10, "height": 10})).unwrap());
    select(&mut s, &[d, e]);
    let g2 = id_of(&s.execute("object.intertwine.make", &json!({})).unwrap());
    let f = id_of(&s.execute("shape.rectangle", &json!({"x": 180, "y": 180, "width": 5, "height": 5})).unwrap());
    select(&mut s, &[g2, f]);
    let holder = id_of(&s.execute("object.group", &json!({})).unwrap());
    let layer = s.doc().unwrap().doc.layer_of(g).unwrap();
    let before = s.doc().unwrap().doc.clone();
    let undo = undo_len(&s);
    // No nested Intertwine groups: not as a member, inside a member's group, beside a member's
    // row, nor held in a group.
    for (ids, target, place) in [(g2, g, "inside"), (g2, pg, "inside"), (g2, a, "above"), (holder, g, "inside"), (holder, b, "below")] {
        let err = rows(&mut s, &[ids], target, place, false).unwrap_err();
        assert!(err.to_string().contains("an Intertwine group can't be intertwined"), "{place} {}: {err}", target.0);
        let err = rows(&mut s, &[ids], target, place, true).unwrap_err();
        assert!(err.to_string().contains("can't be intertwined"), "copy: {err}");
    }
    let err = s.execute("node.move", &json!({"id": holder.0, "parent": g.0, "index": 0})).unwrap_err();
    assert!(err.to_string().contains("an Intertwine group can't be intertwined"), "{err}");
    let err = rows(&mut s, &[layer], g, "inside", false).unwrap_err();
    assert!(err.to_string().contains("can't go into"), "{err}");
    assert_eq!(undo_len(&s), undo, "no undo step");
    assert!(s.doc().unwrap().doc == before, "the document is as it was");
    // A plain object goes into the group inside the Intertwine group.
    rows(&mut s, &[f], pg, "inside", false).unwrap();
    assert_eq!(kids(&s, pg), [p, f]);
}

/// `command` is refused because it would put `what` in an Intertwine group, and changes nothing.
fn refused(s: &mut Session, command: &str, params: Value, what: &str) {
    let (before, undo) = (s.doc().unwrap().doc.clone(), undo_len(s));
    let err = s.execute(command, &params).map(|r| format!("{command} {params} gave {r}")).unwrap_err();
    assert!(err.to_string().contains(&format!("{what} can't be intertwined")), "{command} {params}: {err}");
    assert!(s.doc().unwrap().doc == before, "{command} {params}: the document is as it was");
    assert_eq!(undo_len(s), undo, "{command} {params}: no undo step");
}

/// A grid Repeat of a small square at (`x`, 0).
fn repeat_at(s: &mut Session, x: f64) -> NodeId {
    let tile = id_of(&s.execute("shape.rectangle", &json!({"x": x, "y": 0, "width": 4, "height": 4})).unwrap());
    id_of(&s.execute("object.repeat.grid", &json!({"ids": [tile.0], "rows": 2, "cols": 2})).unwrap())
}

/// The rings and a group of one square made into an Intertwine group: (group, a, b, the square's group).
fn intertwined_with_group(s: &mut Session) -> (NodeId, NodeId, NodeId, NodeId) {
    let (a, b) = rings(s);
    let p = id_of(&s.execute("shape.rectangle", &json!({"x": 0, "y": 90, "width": 5, "height": 5})).unwrap());
    select(s, &[p]);
    let pg = id_of(&s.execute("object.group", &json!({})).unwrap());
    select(s, &[a, b, pg]);
    let g = id_of(&s.execute("object.intertwine.make", &json!({})).unwrap());
    (g, a, b, pg)
}

/// Pasting puts art in an Intertwine group beside a selected member, or in the isolated group of a
/// member, only when the Intertwine group can hold it.
#[test]
fn pasted_art_an_intertwine_group_cannot_hold_is_refused() {
    let mut s = session();
    let repeat = repeat_at(&mut s, 0.0);
    let (g, a, b, pg) = intertwined_with_group(&mut s);
    select(&mut s, &[repeat]);
    s.execute("edit.copy", &json!({})).unwrap();
    select(&mut s, &[b]);
    refused(&mut s, "edit.pasteInFront", json!({}), "a Repeat");
    refused(&mut s, "edit.pasteInBack", json!({}), "a Repeat");
    s.execute("object.isolate", &json!({"id": pg.0})).unwrap();
    for command in ["edit.paste", "edit.pasteInPlace", "edit.pasteOnAllArtboards"] {
        refused(&mut s, command, json!({}), "a Repeat");
    }
    s.execute("object.exitIsolation", &json!({})).unwrap();
    // Beside the Intertwine group the Repeat goes in, and a ring's copy goes in beside a member.
    select(&mut s, &[g]);
    s.execute("edit.pasteInFront", &json!({})).unwrap();
    select(&mut s, &[a]);
    s.execute("edit.copy", &json!({})).unwrap();
    let pasted = NodeId(s.execute("edit.pasteInFront", &json!({})).unwrap()["ids"][0].as_u64().unwrap());
    assert_eq!(kids(&s, g), [a, pasted, b, pg]);
}

/// New graphs, graph designs, and pattern and brush art go into the isolated group, which an
/// Intertwine group can hold.
#[test]
fn new_art_an_intertwine_group_cannot_hold_is_refused_in_its_isolated_group() {
    let mut s = session();
    let repeat = repeat_at(&mut s, 0.0);
    s.execute("object.pattern.make", &json!({"ids": [repeat.0], "name": "Tiles", "edit": false})).unwrap();
    s.execute("brush.new", &json!({"type": "art", "name": "Band", "ids": [repeat.0]})).unwrap();
    s.execute("graph.design", &json!({"new": "Marker", "ids": [repeat.0]})).unwrap();
    let (_, _, _, pg) = intertwined_with_group(&mut s);
    s.execute("object.isolate", &json!({"id": pg.0})).unwrap();
    let graph = json!({"type": "column", "x": 10, "y": 10, "width": 50, "height": 50});
    refused(&mut s, "graph.create", graph.clone(), "a graph");
    refused(&mut s, "graph.design", json!({"paste": "Marker"}), "a Repeat");
    refused(&mut s, "pattern.placeArt", json!({"name": "Tiles"}), "a Repeat");
    refused(&mut s, "brush.placeArt", json!({"name": "Band"}), "a Repeat");
    s.execute("object.exitIsolation", &json!({})).unwrap();
    s.execute("graph.create", &graph).unwrap();
}

/// A member made into art that an Intertwine group can't hold is refused.
#[test]
fn members_are_not_made_into_repeats_or_live_paint_groups() {
    let mut s = session();
    let (g, a, b) = intertwined(&mut s);
    for command in ["object.repeat.grid", "object.repeat.radial", "object.repeat.mirror"] {
        refused(&mut s, command, json!({"ids": [b.0]}), "a Repeat");
    }
    refused(&mut s, "object.repeater.make", json!({"ids": [a.0, b.0]}), "a Repeat");
    refused(&mut s, "livePaint.make", json!({"ids": [a.0]}), "a Live Paint group");
    // The Intertwine group itself can be repeated.
    s.execute("object.repeat.grid", &json!({"ids": [g.0]})).unwrap();
}

/// Commands that wrap several objects put the result where the topmost one was. With a member on
/// top, that is in the Intertwine group.
#[test]
fn wrapping_a_member_with_an_object_its_intertwine_group_cannot_hold_is_refused() {
    let mut s = session();
    let repeat = repeat_at(&mut s, 0.0);
    let grouped = repeat_at(&mut s, 20.0);
    select(&mut s, &[grouped]);
    let group = id_of(&s.execute("object.group", &json!({})).unwrap());
    let (_, a, b) = intertwined(&mut s);
    select(&mut s, &[repeat, b]);
    for (command, params) in [
        ("object.group", json!({})),
        ("object.clippingMask.make", json!({})),
        ("object.blend.make", json!({})),
        ("object.envelope.makeWithWarp", json!({})),
        ("object.envelope.makeWithMesh", json!({})),
        ("object.stepAndRepeat", json!({"columns": 2})),
        ("effect.apply", json!({"effect": "pathfinder.add"})),
    ] {
        refused(&mut s, command, params, "a Repeat");
    }
    select(&mut s, &[group, b]);
    refused(&mut s, "object.compoundShape.make", json!({}), "a Repeat");
    // The top object is the mask or the envelope's shape, and the others are wrapped.
    select(&mut s, &[repeat, a, b]);
    refused(&mut s, "object.envelope.makeWithTopObject", json!({}), "a Repeat");
    refused(&mut s, "transparency.makeOpacityMask", json!({}), "a Repeat");
}

#[test]
fn grouping_whole_clip_with_intertwine_member_refuses_a_hidden_repeat() {
    let mut s = session();
    let [art, mask] = [10, 20].map(|x| id_of(&s.execute("shape.rectangle", &json!({"x": x, "y": 0, "width": 30, "height": 30})).unwrap()));
    let clip = id_of(&s.execute("object.clippingMask.make", &json!({"ids": [art.0, mask.0]})).unwrap());
    let repeat = repeat_at(&mut s, 0.0);
    s.edit("Hide the Repeat in the clip group", |doc, _| {
        doc.move_node(repeat, Some(clip), 0)?;
        doc.node_mut(repeat).unwrap().visible = false;
        Ok(())
    })
    .unwrap();
    let (_, _, top) = intertwined(&mut s);
    select(&mut s, &[art, mask, top]);

    refused(&mut s, "object.group", json!({}), "a Repeat");
}

/// Make Blend takes the keys of a blend among the objects as its own. A Repeat among those keys goes
/// in the Intertwine group with them.
#[test]
fn a_blend_with_a_key_an_intertwine_group_cannot_hold_is_not_taken_into_a_members_blend() {
    let mut s = session();
    let repeat = repeat_at(&mut s, 0.0);
    let square = id_of(&s.execute("shape.rectangle", &json!({"x": 20, "y": 0, "width": 4, "height": 4})).unwrap());
    let blend = id_of(&s.execute("object.blend.make", &json!({"ids": [repeat.0, square.0]})).unwrap());
    let squares = [40, 60].map(|x| id_of(&s.execute("shape.rectangle", &json!({"x": x, "y": 0, "width": 4, "height": 4})).unwrap()));
    let plain = id_of(&s.execute("object.blend.make", &json!({"ids": [squares[0].0, squares[1].0]})).unwrap());
    let (g, a, b) = intertwined(&mut s);
    refused(&mut s, "object.blend.make", json!({"ids": [blend.0, b.0]}), "a Repeat");
    // A blend whose keys can be intertwined goes in.
    let made = id_of(&s.execute("object.blend.make", &json!({"ids": [plain.0, b.0]})).unwrap());
    assert_eq!(kids(&s, made), [squares[0], squares[1], b]);
    assert_eq!(kids(&s, g), [a, made]);
}

/// A file can hold an Intertwine group with a Repeat in it. Its members can still be grouped, and a
/// plain opacity mask on the Repeat released, since neither brings a refused object in.
#[test]
fn members_already_in_an_intertwine_group_can_be_grouped_and_unmasked() {
    let mut s = session();
    let repeat = repeat_at(&mut s, 0.0);
    let mask = id_of(&s.execute("shape.rectangle", &json!({"x": 0, "y": 0, "width": 8, "height": 8})).unwrap());
    select(&mut s, &[repeat, mask]);
    s.execute("transparency.makeOpacityMask", &json!({})).unwrap();
    let (g, a, b) = intertwined(&mut s);
    let mut d = (*s.doc().unwrap().doc).clone();
    d.move_node(repeat, Some(g), 0).unwrap();
    s.doc_mut().unwrap().doc = std::sync::Arc::new(d);
    s.execute("transparency.releaseOpacityMask", &json!({"ids": [repeat.0]})).unwrap();
    assert_eq!(kids(&s, g).len(), 4);
    select(&mut s, &[repeat, a]);
    let group = id_of(&s.execute("object.group", &json!({})).unwrap());
    assert_eq!(kids(&s, group), [repeat, a]);
    assert_eq!(kids(&s, g)[1..], [group, b]);
    // Another Intertwine group doesn't take the Repeat.
    let (inner, first, other) = intertwined(&mut s);
    select(&mut s, &[repeat, other]);
    refused(&mut s, "object.group", json!({}), "a Repeat");
    // Nor does one nested in the group that holds the Repeat, as a file can have it.
    put_in(&mut s, g, &[inner]);
    refused(&mut s, "object.group", json!({}), "a Repeat");
    select(&mut s, &[first, other]);
    let group = id_of(&s.execute("object.group", &json!({})).unwrap());
    assert_eq!(kids(&s, group), [first, other]);
}

/// The tiles of a pattern fill hold the Repeat that the pattern was made from.
#[test]
fn expanding_a_pattern_fill_whose_tiles_cannot_be_intertwined_is_refused() {
    let mut s = session();
    let repeat = repeat_at(&mut s, 0.0);
    s.execute("object.pattern.make", &json!({"ids": [repeat.0], "name": "Tiles", "edit": false})).unwrap();
    let (_, _, b) = intertwined(&mut s);
    s.execute("paint.setFill", &json!({"ids": [b.0], "swatch": "Tiles"})).unwrap();
    select(&mut s, &[b]);
    refused(&mut s, "object.expand", json!({"stroke": false}), "a Repeat");
}

/// Expand of a symbol instance leaves alone the copies of a graph that a file already holds in a
/// Repeat in the Intertwine group.
#[test]
fn expand_beside_a_graph_already_in_an_intertwine_group_is_not_refused() {
    let mut s = session();
    let graph = json!({"type": "column", "x": 10, "y": 10, "width": 50, "height": 50});
    let graph = id_of(&s.execute("graph.create", &graph).unwrap());
    let graph = id_of(&s.execute("object.repeat.grid", &json!({"ids": [graph.0], "rows": 2, "cols": 1})).unwrap());
    let square = id_of(&s.execute("shape.rectangle", &json!({"x": 0, "y": 0, "width": 8, "height": 8})).unwrap());
    let instance = id_of(&s.execute("symbol.new", &json!({"ids": [square.0], "name": "Dot"})).unwrap());
    let (g, _, _) = intertwined(&mut s);
    put_in(&mut s, g, &[graph, instance]);
    select(&mut s, &[graph, instance]);
    s.execute("object.expand", &json!({"fill": false, "stroke": false})).unwrap();
    let kept = s.doc().unwrap().doc.node(g).unwrap();
    assert!(!kept.children().unwrap().iter().any(|c| matches!(c.kind, NodeKind::SymbolInstance { .. })), "the instance is art");
}

/// A graph from a symbol instance that a blur makes an image of doesn't count as a new graph: the
/// copies of the graph that the group already holds are still taken. Without the blur it does.
#[test]
fn expand_takes_a_new_graph_that_its_blur_makes_an_image() {
    for blurred in [true, false] {
        let mut s = session();
        let graph_at = |s: &mut Session, x: i32| {
            id_of(&s.execute("graph.create", &json!({"type": "column", "x": x, "y": 10, "width": 50, "height": 50})).unwrap())
        };
        let kept = graph_at(&mut s, 10);
        let kept = id_of(&s.execute("object.repeat.grid", &json!({"ids": [kept.0], "rows": 2, "cols": 1})).unwrap());
        let graph = graph_at(&mut s, 80);
        if blurred {
            let blur = json!({"ids": [graph.0], "effect": "blur.gaussian", "params": {"radius": 2}, "item": null});
            s.execute("effect.apply", &blur).unwrap();
        }
        let instance = id_of(&s.execute("symbol.new", &json!({"ids": [graph.0], "name": "Chart"})).unwrap());
        let (g, _, _) = intertwined(&mut s);
        put_in(&mut s, g, &[kept, instance]);
        select(&mut s, &[kept, instance]);
        let expand = json!({"fill": false, "stroke": false});
        if blurred {
            s.execute("object.expand", &expand).unwrap();
            let mut graphs = 0;
            s.doc().unwrap().doc.node(g).unwrap().walk(&mut |n| graphs += usize::from(n.extras().graph.is_some()));
            assert_eq!(graphs, 2, "the copies of the graph that the group held");
        } else {
            refused(&mut s, "object.expand", expand, "a graph");
        }
    }
}

/// A sampled instance of a graph's symbol becomes a graph when Expand places its Repeat's copies:
/// a graph elsewhere in the group, or in the Repeat, doesn't let it in. A linked instance beside a
/// graph in the Repeat stays linked, and the copies of that graph are taken.
#[test]
fn expand_refuses_a_graph_that_a_repeat_makes_of_a_sampled_instance() {
    for (sampled, together) in [(true, false), (true, true), (false, true)] {
        let mut s = session();
        let graph_at = |s: &mut Session, x: i32| {
            id_of(&s.execute("graph.create", &json!({"type": "column", "x": x, "y": 10, "width": 50, "height": 50})).unwrap())
        };
        let kept = graph_at(&mut s, 10);
        let graph = graph_at(&mut s, 80);
        let instance = id_of(&s.execute("symbol.new", &json!({"ids": [graph.0], "name": "Chart"})).unwrap());
        let mut d = (*s.doc().unwrap().doc).clone();
        if sampled {
            let color = vectorcraft_color::Paint::solid(vectorcraft_color::Color::BLACK);
            d.node_mut(instance).unwrap().extras_mut().repeater_color = Some(Box::new(color));
        }
        s.doc_mut().unwrap().doc = std::sync::Arc::new(d);
        let repeated = if together { vec![kept.0, instance.0] } else { vec![instance.0] };
        let repeat = id_of(&s.execute("object.repeat.grid", &json!({"ids": repeated, "rows": 2, "cols": 1})).unwrap());
        let (g, _, _) = intertwined(&mut s);
        let members = if together { vec![repeat] } else { vec![kept, repeat] };
        put_in(&mut s, g, &members);
        select(&mut s, &members);
        let expand = json!({"fill": false, "stroke": false});
        if sampled {
            refused(&mut s, "object.expand", expand, "a graph");
        } else {
            s.execute("object.expand", &expand).unwrap();
        }
    }
}

/// Moves `ids` into Intertwine group `g`, as a file can hold them there.
fn put_in(s: &mut Session, g: NodeId, ids: &[NodeId]) {
    let mut d = (*s.doc().unwrap().doc).clone();
    for id in ids {
        d.move_node(*id, Some(g), usize::MAX).unwrap();
    }
    s.doc_mut().unwrap().doc = std::sync::Arc::new(d);
}

/// A graph or Repeat that a file already holds in an Intertwine group doesn't let Expand bring
/// another one in, from a symbol instance (a graph, and copies of one in a Repeat), an instance with
/// an effect or a pattern fill.
#[test]
fn expand_refuses_new_art_of_a_kind_its_intertwine_group_already_holds() {
    let mut s = session();
    let graph_at =
        |s: &mut Session, x: i32| id_of(&s.execute("graph.create", &json!({"type": "column", "x": x, "y": 10, "width": 50, "height": 50})).unwrap());
    let kept = graph_at(&mut s, 10);
    let graph = graph_at(&mut s, 80);
    let single = id_of(&s.execute("symbol.new", &json!({"ids": [graph.0], "name": "Chart"})).unwrap());
    let graph = graph_at(&mut s, 150);
    let repeat = id_of(&s.execute("object.repeat.grid", &json!({"ids": [graph.0], "rows": 2, "cols": 1})).unwrap());
    let several = id_of(&s.execute("symbol.new", &json!({"ids": [repeat.0], "name": "Charts"})).unwrap());
    let (g, _, _) = intertwined(&mut s);
    put_in(&mut s, g, &[kept, single, several]);
    for instance in [single, several] {
        select(&mut s, &[kept, instance]);
        refused(&mut s, "object.expand", json!({"fill": false, "stroke": false}), "a graph");
    }
    // With an effect, the instance becomes art when Expand bakes the effect.
    select(&mut s, &[single]);
    s.execute("effect.apply", &json!({"effect": "distort.roughen"})).unwrap();
    select(&mut s, &[kept, single]);
    refused(&mut s, "object.expand", json!({"fill": false, "stroke": false}), "a graph");

    let mut s = session();
    let repeat = repeat_at(&mut s, 0.0);
    s.execute("object.pattern.make", &json!({"ids": [repeat.0], "name": "Tiles", "edit": false})).unwrap();
    let kept = repeat_at(&mut s, 20.0);
    let (g, _, b) = intertwined(&mut s);
    s.execute("paint.setFill", &json!({"ids": [b.0], "swatch": "Tiles"})).unwrap();
    put_in(&mut s, g, &[kept]);
    select(&mut s, &[kept, b]);
    refused(&mut s, "object.expand", json!({"object": false, "stroke": false}), "a Repeat");
}

/// The art of a symbol instance or of an opacity mask stays out of the Intertwine group that holds
/// the object when the group can't hold that art.
#[test]
fn art_brought_out_of_a_member_is_refused_when_it_cannot_be_intertwined() {
    let mut s = session();
    let masked = id_of(&s.execute("shape.rectangle", &json!({"x": 0, "y": 60, "width": 8, "height": 8})).unwrap());
    let mask = repeat_at(&mut s, 0.0);
    select(&mut s, &[masked, mask]);
    s.execute("transparency.makeOpacityMask", &json!({})).unwrap();
    let repeat = repeat_at(&mut s, 20.0);
    let made = s.execute("symbol.new", &json!({"ids": [repeat.0], "name": "Tiles"})).unwrap();
    let instance = id_of(&made);
    let (g, a, b) = intertwined(&mut s);
    for id in [masked, instance] {
        s.execute("node.move", &json!({"id": id.0, "parent": g.0})).unwrap();
    }
    refused(&mut s, "transparency.releaseOpacityMask", json!({"ids": [masked.0]}), "a Repeat");
    refused(&mut s, "symbol.breakLink", json!({"ids": [instance.0]}), "a Repeat");
    refused(&mut s, "symbol.delete", json!({"name": made["name"]}), "a Repeat");
    // Expand makes the Repeat a plain group, which the Intertwine group takes.
    select(&mut s, &[instance]);
    s.execute("object.expand", &json!({"fill": false, "stroke": false})).unwrap();
    assert_eq!(kids(&s, g).len(), 4);
    assert_eq!(kids(&s, g)[..3], [a, b, masked]);
}

/// Delete Symbol is refused when an Intertwine group in another symbol's art can't hold the art of
/// the instance there.
#[test]
fn deleting_a_symbol_is_refused_when_its_art_cannot_be_intertwined_in_another_symbol() {
    let mut s = session();
    let repeat = repeat_at(&mut s, 20.0);
    let instance = id_of(&s.execute("symbol.new", &json!({"ids": [repeat.0], "name": "Tiles"})).unwrap());
    let (g, ..) = intertwined(&mut s);
    s.execute("node.move", &json!({"id": instance.0, "parent": g.0})).unwrap();
    s.execute("symbol.new", &json!({"ids": [g.0], "name": "Woven"})).unwrap();
    refused(&mut s, "symbol.delete", json!({"name": "Tiles"}), "a Repeat");
    s.execute("symbol.delete", &json!({"name": "Tiles", "expandInstances": false})).unwrap();
}

/// The same when only the art of a brush holds the Intertwine group.
#[test]
fn deleting_a_symbol_is_refused_when_its_art_cannot_be_intertwined_in_a_brush() {
    let mut s = session();
    let repeat = repeat_at(&mut s, 20.0);
    let instance = id_of(&s.execute("symbol.new", &json!({"ids": [repeat.0], "name": "Tiles"})).unwrap());
    let (g, ..) = intertwined(&mut s);
    s.execute("node.move", &json!({"id": instance.0, "parent": g.0})).unwrap();
    s.execute("brush.new", &json!({"type": "art", "name": "Woven", "ids": [g.0]})).unwrap();
    s.execute("edit.clear", &json!({"ids": [g.0]})).unwrap();
    refused(&mut s, "symbol.delete", json!({"name": "Tiles"}), "a Repeat");
    s.execute("symbol.delete", &json!({"name": "Tiles", "expandInstances": false})).unwrap();
}

/// A placed document in an Intertwine group becomes its art only when the group can hold the art:
/// where it is a member, and in the art of a symbol made from the group.
#[test]
fn a_placed_document_whose_art_cannot_be_intertwined_stays_placed() {
    let dir = Folder::new("intertwine-embed");
    let file = |name: &str, made: &dyn Fn(&mut Session)| {
        let mut o = session();
        made(&mut o);
        let path = dir.file(name);
        write(&path, &vectorcraft_format::save_file(&o.doc().unwrap().doc));
        path
    };
    let plain = file("plain.vectorcraft", &|o| {
        o.execute("shape.rectangle", &json!({"x": 10, "y": 10, "width": 5, "height": 5})).unwrap();
    });
    let repeat = file("repeat.vectorcraft", &|o| {
        repeat_at(o, 10.0);
    });
    let graph = file("graph.vectorcraft", &|o| {
        o.execute("graph.create", &json!({"type": "column", "x": 10, "y": 10, "width": 50, "height": 50})).unwrap();
    });

    let mut s = session();
    let (g, a, b) = intertwined(&mut s);
    let [plain, repeat, graph] = [plain, repeat, graph].map(|path| {
        let id = NodeId(s.execute("file.place", &json!({"path": path})).unwrap()["ids"][0].as_u64().unwrap());
        s.execute("node.move", &json!({"id": id.0, "parent": g.0})).unwrap();
        id
    });
    refused(&mut s, "links.embed", json!({"ids": [repeat.0]}), "a Repeat");
    refused(&mut s, "links.embed", json!({"ids": [plain.0, graph.0]}), "a graph");
    let expand = json!({"fill": false, "stroke": false});
    select(&mut s, &[graph]);
    refused(&mut s, "object.expand", expand.clone(), "a graph");

    // In a symbol's art too.
    select(&mut s, &[g]);
    s.execute("symbol.new", &json!({"name": "Woven"})).unwrap();
    // The stored art has ids of its own, in the same order.
    let mut stored = vec![];
    s.doc().unwrap().doc.symbols[0].art.walk(&mut |n| {
        if matches!(n.kind, NodeKind::PlacedDocument(_)) {
            stored.push(n.id.0);
        }
    });
    refused(&mut s, "links.embed", json!({"ids": [stored[1]]}), "a Repeat");
    s.execute("links.embed", &json!({"ids": [stored[0]]})).unwrap();
    s.execute("edit.undo", &json!({})).unwrap();
    s.execute("edit.undo", &json!({})).unwrap();

    // The group takes the plain file's art, and the Repeat as the plain group Expand makes of it.
    s.execute("links.embed", &json!({"ids": [plain.0]})).unwrap();
    select(&mut s, &[repeat]);
    s.execute("object.expand", &expand).unwrap();
    assert_eq!(kids(&s, g).len(), 5);
    assert_eq!(kids(&s, g)[..3], [a, b, plain]);
    // Expand of the Intertwine group itself makes it a plain group, which holds the graph.
    select(&mut s, &[g]);
    s.execute("object.expand", &expand).unwrap();
}

#[test]
fn layer_move_clears_areas_when_member_leaves() {
    let mut s = session();
    let (a, b) = rings(&mut s);
    let c = green_bar(&mut s);
    select(&mut s, &[a, b, c]);
    let g = id_of(&s.execute("object.intertwine.make", &json!({})).unwrap());
    arrange(&mut s, json!({"at": [50, 30]}));
    assert!(has_areas(&s, a));
    rows(&mut s, &[a], g, "above", false).unwrap();
    assert_eq!(parent(&s, a), parent(&s, g));
    assert!(!has_areas(&s, a), "ordinary art again");
    assert_eq!(kids(&s, g), [b, c], "two members stay an Intertwine group");
    assert!(matches!(s.doc().unwrap().doc.node(g).unwrap().kind, NodeKind::Intertwine { .. }));
    let r = render(&s);
    assert!(red(&r, 50, 30) && red(&r, 50, 70) && green(&r, 90, 50), "A is above the group at both crossings");
    s.execute("edit.undo", &json!({})).unwrap();
    assert_eq!(kids(&s, g), [a, b, c]);
    assert!(has_areas(&s, a));
    assert!(red(&render(&s), 50, 30));
}

/// Collect in New Layer takes a member out of its Intertwine group as a row drag does: the member
/// drops its areas, and the group left with one member is replaced by it.
#[test]
fn collecting_a_member_in_a_new_layer_settles_the_intertwine_it_leaves() {
    let mut s = session();
    let (g, a, b) = intertwined(&mut s);
    arrange(&mut s, json!({"at": [50, 30]}));
    assert!(has_areas(&s, a));
    let layer = parent(&s, g).unwrap();
    let undo = undo_len(&s);
    let col = id_of(&s.execute("layer.collectInNew", &json!({"ids": [a.0]})).unwrap());
    assert_eq!((kids(&s, layer), kids(&s, col)), (vec![b, col], vec![a]));
    assert!(!has_areas(&s, a), "ordinary art again");
    assert_eq!(undo_len(&s), undo + 1, "one undo step");
    s.execute("edit.undo", &json!({})).unwrap();
    assert_eq!(kids(&s, g), [a, b]);
    assert!(has_areas(&s, a));
}

/// Merge Selected takes a member out of its Intertwine group as a row drag does: the member drops its
/// areas, and the group left with one member is replaced by it.
#[test]
fn merging_a_member_into_a_layer_settles_the_intertwine_it_leaves() {
    let mut s = session();
    let (g, a, b) = intertwined(&mut s);
    arrange(&mut s, json!({"at": [50, 30]}));
    assert!(has_areas(&s, a));
    let layer = parent(&s, g).unwrap();
    let undo = undo_len(&s);
    s.execute("layer.merge", &json!({"ids": [a.0, layer.0]})).unwrap();
    assert_eq!(kids(&s, layer), [b, a]);
    assert!(!has_areas(&s, a), "ordinary art again");
    assert_eq!(undo_len(&s), undo + 1, "one undo step");
    s.execute("edit.undo", &json!({})).unwrap();
    assert_eq!((kids(&s, layer), kids(&s, g)), (vec![g], vec![a, b]));
    assert!(has_areas(&s, a));
}

#[test]
fn layer_move_between_intertwines_drops_old_areas() {
    let mut s = session();
    let (g, a, b) = intertwined(&mut s);
    arrange(&mut s, json!({"at": [50, 30]}));
    let d = id_of(&s.execute("shape.rectangle", &json!({"x": 150, "y": 150, "width": 10, "height": 10})).unwrap());
    let e = id_of(&s.execute("shape.rectangle", &json!({"x": 155, "y": 150, "width": 10, "height": 10})).unwrap());
    select(&mut s, &[d, e]);
    let g2 = id_of(&s.execute("object.intertwine.make", &json!({})).unwrap());
    rows(&mut s, &[a], g2, "inside", false).unwrap();
    assert_eq!(kids(&s, g2), [d, e, a]);
    assert!(!has_areas(&s, a), "the areas of the group it left do not come along");
    assert!(s.doc().unwrap().doc.node(g).is_none(), "the group A left has one member and is taken apart");
    assert_eq!(parent(&s, b), parent(&s, g2));
}

#[test]
fn layer_move_dissolves_a_group_left_with_one_member() {
    let mut s = session();
    let (g, a, b) = intertwined(&mut s);
    arrange(&mut s, json!({"at": [50, 30]}));
    let layer = parent(&s, g).unwrap();
    let top = id_of(&s.execute("shape.rectangle", &json!({"x": 0, "y": 0, "width": 5, "height": 5})).unwrap());
    select(&mut s, &[g]);
    let undo = undo_len(&s);
    rows(&mut s, &[b], top, "above", false).unwrap();
    assert_eq!(undo_len(&s), undo + 1, "one undo step");
    assert!(s.doc().unwrap().doc.node(g).is_none());
    assert_eq!(kids(&s, layer), [a, top, b], "the one member left is in the group's place");
    assert!(!has_areas(&s, a), "with no other member it has no areas");
    assert!(!s.doc().unwrap().selection.contains(g));
    s.execute("edit.undo", &json!({})).unwrap();
    assert_eq!(kids(&s, layer), [g, top]);
    assert_eq!(kids(&s, g), [a, b]);
    let r = render(&s);
    assert!(red(&r, 50, 30) && blue(&r, 50, 70), "woven as before");
    // Both members out: the empty group is removed.
    rows(&mut s, &[a, b], g, "above", false).unwrap();
    assert!(s.doc().unwrap().doc.node(g).is_none());
    assert_eq!(kids(&s, layer), [a, b, top]);
    assert!(!has_areas(&s, a) && !has_areas(&s, b));
}

/// A group left with one member that has an opacity of its own stays, as a plain group of that
/// member, so the member is drawn as before.
#[test]
fn layer_move_keeps_a_lone_members_group_with_its_own_opacity() {
    let mut s = session();
    let (g, a, b) = intertwined(&mut s);
    arrange(&mut s, json!({"at": [50, 30]}));
    s.execute("object.setProps", &json!({"ids": [g.0], "opacity": 40})).unwrap();
    let layer = parent(&s, g).unwrap();
    rows(&mut s, &[b], g, "above", false).unwrap();
    assert_eq!(kids(&s, layer), [g, b]);
    assert_eq!(kids(&s, g), [a]);
    let n = s.doc().unwrap().doc.node(g).unwrap().clone();
    assert!(matches!(n.kind, NodeKind::Group { clip: false, .. }), "a plain group");
    assert!((n.opacity - 0.4).abs() < 1e-6, "{}", n.opacity);
    assert!(!has_areas(&s, a));
    s.execute("edit.undo", &json!({})).unwrap();
    assert!(matches!(s.doc().unwrap().doc.node(g).unwrap().kind, NodeKind::Intertwine { .. }));
    assert_eq!(kids(&s, g), [a, b]);
}

/// A member path that `text.createInPath` turns into type in a layer leaves its Intertwine group, and
/// the group left with one member is taken apart, as when the path is moved out.
#[test]
fn type_made_in_a_layer_from_a_member_path_cleans_up_membership() {
    let mut s = session();
    let (g, a, b) = intertwined(&mut s);
    arrange(&mut s, json!({"at": [50, 30]}));
    let layer = parent(&s, g).unwrap();
    let params = json!({"path": b.0, "mode": "onPath", "text": "a", "parent": layer.0});
    let made = id_of(&s.execute("text.createInPath", &params).unwrap());
    assert!(s.doc().unwrap().doc.node(g).is_none());
    assert_eq!(kids(&s, layer), [a, made]);
    assert!(!has_areas(&s, a));
    s.execute("edit.undo", &json!({})).unwrap();
    assert_eq!(kids(&s, g), [a, b]);
}

/// A file's art goes into an Intertwine group only when the group takes what it holds, placed in a
/// member's group or, with `replace`, in a member's place.
#[test]
fn a_placed_file_that_holds_a_repeat_is_refused_in_an_intertwine_group() {
    let dir = Folder::new("intertwine-repeat");
    // One file holds a rectangle, the other a Repeat of one.
    let mut o = session();
    let tile = id_of(&o.execute("shape.rectangle", &json!({"x": 10, "y": 10, "width": 5, "height": 5})).unwrap());
    let (plain, repeat) = (dir.file("plain.vectorcraft"), dir.file("repeat.vectorcraft"));
    write(&plain, &vectorcraft_format::save_file(&o.doc().unwrap().doc));
    o.execute("object.repeat.grid", &json!({"ids": [tile.0], "rows": 2, "cols": 2})).unwrap();
    write(&repeat, &vectorcraft_format::save_file(&o.doc().unwrap().doc));

    let mut s = session();
    let (a, b) = rings(&mut s);
    let p = id_of(&s.execute("shape.rectangle", &json!({"x": 0, "y": 0, "width": 5, "height": 5})).unwrap());
    select(&mut s, &[p]);
    let pg = id_of(&s.execute("object.group", &json!({})).unwrap());
    select(&mut s, &[a, b, pg]);
    let g = id_of(&s.execute("object.intertwine.make", &json!({})).unwrap());
    let refused = |s: &mut Session, command: &str, params: Value| {
        let (before, undo) = (s.doc().unwrap().doc.clone(), undo_len(s));
        let err = s.execute(command, &params).unwrap_err();
        assert!(err.to_string().contains("a Repeat can't be intertwined"), "{command} {params}: {err}");
        assert!(s.doc().unwrap().doc == before, "{command} {params}: the document is as it was");
        assert_eq!(undo_len(s), undo, "{command} {params}: no undo step");
    };
    refused(&mut s, "file.place", json!({"path": repeat, "link": false, "parent": pg.0}));
    select(&mut s, &[b]);
    refused(&mut s, "file.place", json!({"path": repeat, "link": false, "replace": true}));

    // A linked document is one object, and the group takes it. It takes a copy of the plain file too.
    let place = |s: &mut Session, params: Value| NodeId(s.execute("file.place", &params).unwrap()["ids"][0].as_u64().unwrap());
    let linked = place(&mut s, json!({"path": repeat, "parent": pg.0}));
    let copy = place(&mut s, json!({"path": plain, "link": false, "parent": pg.0}));
    assert_eq!(kids(&s, pg), [p, linked, copy]);
    select(&mut s, &[b]);
    let new = place(&mut s, json!({"path": plain, "link": false, "replace": true}));
    assert_eq!(kids(&s, g), [a, new, pg]);
    // Outside the group, the Repeat goes in too.
    let layer = parent(&s, g).unwrap();
    place(&mut s, json!({"path": repeat, "link": false, "parent": layer.0}));
}

#[test]
fn node_move_and_send_to_current_layer_clean_up_membership() {
    let mut s = session();
    let (g, a, b) = intertwined(&mut s);
    arrange(&mut s, json!({"at": [50, 30]}));
    let layer = parent(&s, g).unwrap();
    s.execute("node.move", &json!({"id": b.0, "parent": layer.0, "index": 0})).unwrap();
    assert!(s.doc().unwrap().doc.node(g).is_none());
    assert_eq!(kids(&s, layer), [b, a]);
    assert!(!has_areas(&s, a));
    s.execute("edit.undo", &json!({})).unwrap();
    assert_eq!(kids(&s, g), [a, b]);
    // A member sent to the current layer leaves the group the same way.
    select(&mut s, &[a]);
    s.execute("object.arrange.sendToCurrentLayer", &json!({})).unwrap();
    assert!(s.doc().unwrap().doc.node(g).is_none());
    assert_eq!(kids(&s, layer), [b, a]);
    assert!(!has_areas(&s, a));
    s.execute("edit.undo", &json!({})).unwrap();
    // node.move puts an object into an Intertwine group.
    let c = green_bar(&mut s);
    s.execute("node.move", &json!({"id": c.0, "parent": g.0, "index": 1})).unwrap();
    assert_eq!(kids(&s, g), [a, c, b]);
}

// ---------- on the canvas ----------

fn press(s: &mut Session, pts: &[(f64, f64)], shift: bool) -> Vec<UiRequest> {
    use vectorcraft_tools::{Mods, PointerEvent, PointerKind};
    let view = ViewInfo::default();
    let ev = |kind, (x, y): (f64, f64)| {
        let mut e = PointerEvent::new(kind, x, y);
        e.mods = Mods { shift, ..Mods::default() };
        e
    };
    let (first, last) = (pts[0], pts[pts.len() - 1]);
    s.pointer(&ev(PointerKind::Move, first), view).unwrap();
    s.pointer(&ev(PointerKind::Down, first), view).unwrap();
    for p in &pts[1..] {
        s.pointer(&ev(PointerKind::Drag, *p), view).unwrap();
    }
    s.pointer(&ev(PointerKind::Up, last), view).unwrap()
}

#[test]
fn make_chooses_the_intertwine_tool_and_a_click_on_an_overlap_arranges_it() {
    let mut s = session();
    let view = ViewInfo::default();
    s.select_tool("ellipse", view).unwrap();
    intertwined(&mut s);
    assert_eq!(s.tool_id(), "intertwine");
    // Hovering the overlap highlights it.
    let _steady = steady_live_inputs();
    assert_eq!(hovered(&mut s, 50.0, 30.0).len(), 1);
    press(&mut s, &[(50.0, 30.0)], false);
    let r = render(&s);
    assert!(red(&r, 50, 30) && blue(&r, 50, 70));
    // A click off any overlap changes nothing (and reports no error).
    press(&mut s, &[(5.0, 5.0)], false);
    assert!(red(&render(&s), 50, 30));
    // Esc goes back to the tool chosen before Make.
    let back = s.tool_key(vectorcraft_tools::ToolKey::Escape, Default::default(), view).unwrap();
    assert_eq!(back, [UiRequest::SwitchTool("ellipse".into())]);
}

#[test]
fn a_drag_around_overlaps_arranges_them_and_shift_drags_a_rectangle() {
    let mut s = session();
    intertwined(&mut s);
    // A loop around the bottom crossing.
    press(&mut s, &[(40.0, 60.0), (60.0, 60.0), (60.0, 80.0), (40.0, 80.0), (40.0, 61.0)], false);
    let r = render(&s);
    assert!(blue(&r, 50, 30) && red(&r, 50, 70));
    // A rectangle around both.
    press(&mut s, &[(40.0, 20.0), (50.0, 50.0), (60.0, 80.0)], true);
    let r = render(&s);
    assert!(red(&r, 50, 30) && blue(&r, 50, 70));
}

#[test]
fn edit_chooses_the_tool_for_the_group_of_a_selected_member() {
    let mut s = session();
    let (g, a, _) = intertwined(&mut s);
    s.select_tool("selection", ViewInfo::default()).unwrap();
    select(&mut s, &[a]);
    let v = s.execute("object.intertwine.edit", &json!({})).unwrap();
    assert_eq!(v["id"], g.0);
    assert_eq!(s.tool_id(), "intertwine");
    assert_eq!(s.doc().unwrap().selection.objects.to_vec(), [g]);
}

/// Red type on the right perspective plane under a blue rectangle that covers it where the plane
/// draws it: the overlap areas are its letters there, not the letters of its flat layout.
#[test]
fn type_on_a_perspective_plane_is_arranged_where_it_is_drawn() {
    use vectorcraft_tools::{Overlay, intertwine as it};

    let (mut s, other) = crate::tests_persp_select::persp_session();
    select(&mut s, &[other]);
    s.execute("edit.clear", &json!({})).unwrap();
    s.execute("perspective.grid.show", &json!({"visible": false})).unwrap();
    let text = id_of(&s.execute("text.create", &json!({"x": 430, "y": 400, "text": "HHH", "size": 60})).unwrap());
    s.execute("paint.setFill", &json!({"ids": [text.0], "color": "#ff0000"})).unwrap();
    let flat = s.doc().unwrap().doc.node(text).unwrap().geometric_bounds().unwrap();
    s.execute("perspective.attach", &json!({"ids": [text.0], "plane": "right"})).unwrap();
    s.execute("perspective.transform", &json!({"ids": [text.0], "matrix": [1, 0, 0, 1, 400, 0]})).unwrap();
    let n = s.doc().unwrap().doc.node(text).unwrap().clone();
    let drawn = vectorcraft_render::effects::reshape(None, &n, None).unwrap().geometric_bounds().unwrap();
    assert!(drawn.x0 > flat.x1, "the plane draws the type beyond its flat place: {drawn:?} {flat:?}");
    let cover = flat.union(drawn).inflate(10.0, 10.0);
    let params = json!({"x": cover.x0, "y": cover.y0, "width": cover.width(), "height": cover.height()});
    let rect = id_of(&s.execute("shape.rectangle", &params).unwrap());
    s.execute("paint.setFill", &json!({"ids": [rect.0], "color": "#0000ff"})).unwrap();
    s.execute("paint.setStroke", &json!({"ids": [rect.0], "none": true})).unwrap();
    select(&mut s, &[text, rect]);
    let g = id_of(&s.execute("object.intertwine.make", &json!({})).unwrap());

    let faces = {
        let d = &s.doc().unwrap().doc;
        it::faces(d, d.node(g).unwrap().children().unwrap())
    };
    assert!(!faces.is_empty());
    for f in &faces {
        let b = f.path.bounds().unwrap();
        assert!(drawn.inflate(0.1, 0.1).contains_rect(b), "{b:?} is in {drawn:?}");
    }
    let at = faces[0].inside;
    let _steady = steady_live_inputs();
    assert!(hovered(&mut s, at.x, at.y).iter().any(|o| matches!(o, Overlay::Path { .. })), "hovering a drawn letter highlights it");
    let shown = |s: &Session| {
        // 8 device pixels a point, with the clicked point in the middle.
        let to = Affine::translate((50.0, 50.0)) * Affine::scale(8.0) * Affine::translate((-at.x, -at.y));
        vectorcraft_render::Renderer::new().render(&s.doc().unwrap().doc, 100, 100, to, &Default::default())
    };
    assert!(blue(&shown(&s), 50, 50), "the rectangle is in front");
    assert_eq!(arrange(&mut s, json!({"at": [at.x, at.y]}))["count"], 1);
    assert!(red(&shown(&s), 50, 50), "the letter is drawn over the rectangle");
    let undo = undo_len(&s);
    let error = s.execute("object.intertwine.arrange", &json!({"at": [flat.center().x, flat.center().y]})).unwrap_err().to_string();
    assert!(error.contains("no overlap there"), "{error}");
    assert_eq!(undo_len(&s), undo);
}

/// Installing a plug-in changes what its effect draws without a change to the document: the tool
/// finds the overlap areas again, as the command does.
#[test]
fn installing_a_live_effect_plug_in_finds_the_overlaps_again() {
    const ID: &str = "test.engine.intertwine.moves";
    let mut s = session();
    let square = |s: &mut Session, x: f64| id_of(&s.execute("shape.rectangle", &json!({"x": x, "y": 0, "width": 20, "height": 20})).unwrap());
    let (moved, left, right) = (square(&mut s, 0.0), square(&mut s, 10.0), square(&mut s, 60.0));
    let effect = vectorcraft_doc::Effect { id: vectorcraft_plugins::effect::effect_id(ID), params: json!({}), visible: true };
    Arc::make_mut(&mut s.doc_mut().unwrap().doc).node_mut(moved).unwrap().appearance.effects.push(effect);
    select(&mut s, &[moved, left, right]);
    s.execute("object.intertwine.make", &json!({})).unwrap();

    let _steady = steady_live_inputs();
    assert!(!hovered(&mut s, 15.0, 10.0).is_empty(), "without the plug-in the square overlaps where its path is");
    let path = craft_geom::shapes::rectangle(craft_geom::Rect::new(50.0, 0.0, 70.0, 20.0));
    let manifest = json!({"id": ID, "name": "Moves", "version": "1", "kind": "effect", "params": {}});
    let wat = vectorcraft_plugins::wat::returning(&manifest.to_string(), &json!({"objects": [{"path": path}]}).to_string());
    vectorcraft_plugins::registry::install_bytes(&wat::parse_str(wat).unwrap()).unwrap();
    assert!(s.overlays(ViewInfo::default()).is_empty(), "the old highlight goes before the pointer moves");
    assert!(hovered(&mut s, 15.0, 10.0).is_empty());
    assert!(!hovered(&mut s, 65.0, 10.0).is_empty(), "and the overlap is where the plug-in draws the square");
    assert_eq!(arrange(&mut s, json!({"at": [65, 10]}))["top"], json!([moved.0]));
    vectorcraft_plugins::registry::remove(ID);
}

/// An object raised in an area that an overlap cannot be combined with is an error, and the document
/// and its history stay as they were.
#[test]
fn arrange_with_a_raised_area_too_complex_to_change_is_an_error() {
    use craft_geom::{PathData, Rect, shapes::rectangle};

    let mut s = session();
    let (g, a, _) = intertwined(&mut s);
    // 1,100 bars across and 1,100 down: 4,840,000 pairs of their edges can cross.
    let bar = |i: u32| {
        let at = f64::from(i) * 0.5;
        let across = rectangle(Rect::new(0.0, at, 550.0, at + 0.25));
        across.subpaths.into_iter().chain(rectangle(Rect::new(at, 0.0, at + 0.25, 550.0)).subpaths)
    };
    let bars = PathData::new((0..1100).flat_map(bar).collect());
    s.edit("bars", |d, _| {
        d.node_mut(a).unwrap().extras_mut().intertwine = Some(Box::new(bars));
        Ok(())
    })
    .unwrap();
    let (before, undo) = (s.doc().unwrap().doc.clone(), undo_len(&s));
    let error = s.execute("object.intertwine.arrange", &json!({"id": g.0, "at": [50, 30]})).unwrap_err().to_string();
    assert!(error.contains(&craft_pathops::PathOpsError::TooComplex.to_string()), "{error}");
    assert!(Arc::ptr_eq(&s.doc().unwrap().doc, &before));
    assert_eq!(undo_len(&s), undo);
}

#[test]
fn arrange_with_explicit_id_works_without_active_selection() {
    let mut s = session();
    let (g, _, _) = intertwined(&mut s);
    s.execute("select.none", &json!({})).unwrap();
    assert!(s.doc().unwrap().selection.is_empty());
    let out = s.execute("object.intertwine.arrange", &json!({"id": g.0, "at": [50.0, 30.0]})).unwrap();
    assert_eq!(out["count"], 1);
}
