//! The Selection tool on blend keys that Align to Path turns: the box, its handles, the enclosing
//! marquee and snapping go by the key where the canvas draws it, and the drags say so (`drawn`).

use super::*;
use std::sync::Arc;
use vectorcraft_doc::{Appearance, Node};

/// Where the canvas draws the bar of [`turned_bar`], which is stored at (70, 90)–(130, 110).
const DRAWN: Rect = Rect::new(90.0, 70.0, 110.0, 130.0);

fn path(id: NodeId, r: Rect) -> Node {
    Node::path(id, craft_geom::shapes::rectangle(r), Appearance::default_art())
}

/// A bar that its blend draws a quarter turn round (100, 100), as [`DRAWN`], and a plain
/// rectangle (200, 300)–(260, 360).
fn turned_bar() -> (Document, NodeId, NodeId) {
    let mut d = Document::new(500.0, 500.0);
    let (bar, plain) = (d.alloc_id(), d.alloc_id());
    add_turned_blend_key(&mut d, path(bar, Rect::new(70.0, 90.0, 130.0, 110.0)));
    let l = d.layers[0].id;
    d.insert(Some(l), 0, path(plain, Rect::new(200.0, 300.0, 260.0, 360.0))).unwrap();
    (d, bar, plain)
}

fn selected(ids: &[NodeId]) -> Selection {
    let mut s = Selection::default();
    ids.iter().for_each(|id| s.add(*id));
    s
}

/// The area where a press looks for selected art holds a line with a round 40 pt nib by its 1 pt
/// stroke, where a click finds the line, and not by its brush art. The line runs down x = 100 from
/// y = 70 to y = 130, as a plain object and as a turned blend key.
#[test]
fn the_painted_box_of_a_brushed_line_holds_its_stroke() {
    for turned in [false, true] {
        let mut d = Document::new(500.0, 500.0);
        let mut brushes = vectorcraft_brush::library(&d);
        let round = brushes.iter_mut().find(|b| b.name == "3 pt. Round").map(|b| &mut b.kind);
        let Some(vectorcraft_brush::BrushKind::Calligraphic(nib)) = round else { panic!("the 3 pt. Round brush") };
        nib.size = 40.0;
        vectorcraft_brush::store(&mut d, &brushes);
        let id = d.alloc_id();
        let mut look = Appearance::default_art();
        look.stroke_mut().unwrap().brush = Some("3 pt. Round".into());
        let line = |from: (f64, f64), to: (f64, f64)| Node::path(id, craft_geom::shapes::line(from.into(), to.into()), look);
        if turned {
            add_turned_blend_key(&mut d, line((70.0, 100.0), (130.0, 100.0)));
        } else {
            let layer = d.layers[0].id;
            d.insert(Some(layer), 0, line((100.0, 70.0), (100.0, 130.0))).unwrap();
        }
        let (s, p) = (selected(&[id]), paint());
        let c = ToolContext { isolation: d.parent_of(id), ..cx(&d, &s, &p) };
        let painted = painted_bounds(&c).unwrap();
        assert!(painted.contains_rect(Rect::new(99.6, 70.0, 100.4, 130.0)), "turned {turned}: {painted:?}");
        // The nib paints 20 pt past the line on every side.
        assert!(Rect::new(88.0, 58.0, 112.0, 142.0).contains_rect(painted), "turned {turned}: {painted:?}");
    }
}

#[track_caller]
fn assert_rect(got: Rect, want: Rect, why: &str) {
    let off = [got.x0 - want.x0, got.y0 - want.y0, got.x1 - want.x1, got.y1 - want.y1];
    assert!(off.iter().all(|d| d.abs() < 1e-6), "{why}: {got:?}, not {want:?}");
}

/// The matrix of the last preview, and whether it is one of the canvas (`drawn`).
fn previewed(actions: &[Action]) -> (Affine, bool) {
    let Some(Action::Preview(cmd, v)) = actions.last() else { panic!("no preview: {actions:?}") };
    assert_eq!(cmd, "object.transform");
    let m: Vec<f64> = v["matrix"].as_array().unwrap().iter().map(|x| x.as_f64().unwrap()).collect();
    (Affine::new([m[0], m[1], m[2], m[3], m[4], m[5]]), v["drawn"] == true)
}

/// The box and the bounds go round the drawn art, for a key alone and with a plain object, for an
/// object inside a key and for the whole blend.
#[test]
fn the_box_goes_round_a_turned_key_where_it_is_drawn() {
    let (d, bar, plain) = turned_bar();
    let blend = d.parent_of(bar).unwrap();
    let mut grouped = Document::new(500.0, 500.0);
    let (key, square, inner) = (grouped.alloc_id(), grouped.alloc_id(), grouped.alloc_id());
    // The square holds the key's center; the bar beside it is drawn below that center.
    let members = [path(square, Rect::new(50.0, 50.0, 150.0, 150.0)), path(inner, Rect::new(110.0, 95.0, 140.0, 105.0))];
    add_turned_blend_key(&mut grouped, Node::group(key, members.map(Arc::new).to_vec()));
    for (d, ids, want, why) in [
        (&d, vec![bar], DRAWN, "a key alone"),
        (&d, vec![bar, plain], DRAWN.union(Rect::new(200.0, 300.0, 260.0, 360.0)), "a key and a plain object"),
        (&d, vec![blend], DRAWN.union(Rect::new(-210.0, -110.0, -190.0, -90.0)), "the whole blend"),
        (&d, vec![blend, bar], DRAWN.union(Rect::new(-210.0, -110.0, -190.0, -90.0)), "the blend and its selected key"),
        (&grouped, vec![inner], Rect::new(95.0, 110.0, 105.0, 140.0), "an object inside a key"),
    ] {
        let (s, p) = (selected(&ids), paint());
        let c = cx(d, &s, &p);
        let bx = selection_box(&c).unwrap();
        assert_rect(bx.to_doc().transform_rect_bbox(bx.rect), want, why);
        assert_rect(selection_bounds(&c).unwrap(), want, why);
    }
}

/// The handles take the pointer on the drawn box and scale the art from there; where the key is
/// stored there are none. A drag of a plain object sends the params it always did.
#[test]
fn the_handles_of_a_turned_key_scale_it_where_it_is_drawn() {
    let (d, bar, plain) = turned_bar();
    let p = paint();
    let drag = |s: &Selection, from: (f64, f64), to: (f64, f64)| {
        let c = cx(&d, s, &p);
        let mut t = SelectionTool::default();
        assert_eq!(t.pointer(&c, &ev(PointerKind::Down, from.0, from.1)), vec![Action::Begin("Scale".into())]);
        previewed(&t.pointer(&c, &ev(PointerKind::Drag, to.0, to.1)))
    };
    let s = selected(&[bar]);
    // The middle of the drawn bottom edge, pulled 30 pt down.
    let (m, drawn) = drag(&s, (100.0, 130.0), (100.0, 160.0));
    assert!(drawn);
    assert_rect(m.transform_rect_bbox(DRAWN), Rect::new(90.0, 70.0, 110.0, 160.0), "scaled");
    let c = cx(&d, &s, &p);
    assert!(bbox_handle_at(&c, Point::new(110.0, 130.0)), "the drawn corner");
    assert!(!bbox_handle_at(&c, Point::new(130.0, 110.0)), "the stored corner");
    let (m, drawn) = drag(&selected(&[plain]), (260.0, 330.0), (320.0, 330.0));
    assert!(!drawn, "a plain object");
    assert_rect(m.transform_rect_bbox(Rect::new(200.0, 300.0, 260.0, 360.0)), Rect::new(200.0, 300.0, 320.0, 360.0), "a plain object");
}

#[test]
fn a_turned_keys_shadow_blocks_shear_where_it_is_drawn() {
    let (mut d, bar, _) = turned_bar();
    d.node_mut(bar).unwrap().appearance.effects.push(vectorcraft_doc::Effect {
        id: "stylize.dropShadow".into(),
        params: json!({"x": 8, "y": 0, "blur": 0}),
        visible: true,
    });
    let (s, p) = (selected(&[bar]), paint());
    let memo = PreviewMemo::default();
    let c = ToolContext { revision: (1, 1), preview_memo: Some(&memo), ..cx(&d, &s, &p) };
    let b = shown_box(&c).unwrap();
    let shadow = Point::new(117.0, 120.0);
    assert!(shear_strip(&c, &b, shadow).is_some());
    assert!(shear_edge(&c, &b, shadow, Mods::default()).is_none());
    let measured = memo.0.borrow().measurements;
    assert!(shear_edge(&c, &b, Point::new(117.0, 121.0), Mods::default()).is_none());
    assert_eq!(memo.0.borrow().measurements, measured);
    assert!(shear_edge(&c, &b, Point::new(83.0, 120.0), Mods::default()).is_some());

    let blend = d.parent_of(bar).unwrap();
    d.node_mut(bar).unwrap().appearance.effects[0].params = json!({"x": 0, "y": 8, "blur": 0});
    let s = selected(&[blend]);
    let c = ToolContext { revision: (1, 2), preview_memo: Some(&memo), ..cx(&d, &s, &p) };
    let b = shown_box(&c).unwrap();
    let shadow = Point::new(92.0, 137.0);
    assert!(shear_strip(&c, &b, shadow).is_some());
    assert!(shear_edge(&c, &b, shadow, Mods::default()).is_none());
}

/// Smart Guides line up the drawn edges of a moving key: its drawn right edge stops at the left
/// edge of the rectangle below.
#[test]
fn a_moving_turned_key_lines_up_by_its_drawn_edges() {
    let (d, bar, _) = turned_bar();
    let (s, p) = (selected(&[bar]), paint());
    let c = ToolContext { smart_guides: true, alignment_guides: true, ..cx(&d, &s, &p) };
    let mut t = SelectionTool::default();
    t.pointer(&c, &ev(PointerKind::Down, 93.0, 121.0));
    t.pointer(&c, &ev(PointerKind::Drag, 140.0, 121.0));
    let (m, drawn) = previewed(&t.pointer(&c, &ev(PointerKind::Drag, 181.0, 121.0)));
    assert!(drawn);
    assert!((m.translation().x - 90.0).abs() < 1e-6, "88 pt of drag stop at 90: {m:?}");
}

/// With a blend and its turned key both selected, Smart Guides line up the edges the canvas draws for
/// a move and, with Use Preview Bounds, for a resize: the drawn right edge, x = 110, stops at the left
/// edge of the rectangle below, x = 200. The key is stored as far as x = 130.
#[test]
fn a_blend_selected_with_its_turned_key_lines_up_by_its_drawn_edges() {
    let (d, bar, _) = turned_bar();
    let (s, p) = (selected(&[d.parent_of(bar).unwrap(), bar]), paint());
    let c = ToolContext { smart_guides: true, alignment_guides: true, ..cx(&d, &s, &p) };
    let mut t = SelectionTool::default();
    t.pointer(&c, &ev(PointerKind::Down, 93.0, 121.0));
    t.pointer(&c, &ev(PointerKind::Drag, 140.0, 121.0));
    let (m, drawn) = previewed(&t.pointer(&c, &ev(PointerKind::Drag, 181.0, 121.0)));
    assert!(drawn);
    assert!((m.translation().x - 90.0).abs() < 1e-6, "88 pt of drag stop at 90: {m:?}");

    let c = ToolContext { preview_bounds: true, ..c };
    let bx = selection_box(&c).unwrap();
    let margin = bx.rect.x1 - 110.0;
    assert!(margin > 0.0, "the box holds the stroke: {bx:?}");
    let a = crate::bbox::scale_for_drag(bx.rect, Handle::Right, Point::new(199.0, bx.rect.center().y), false, false);
    let got = PointSnap::scaling_selection(&c).snap_scale(&c, &bx, Handle::Right, a, false, false).0.transform_rect_bbox(bx.rect);
    assert!((got.x1 - (200.0 + margin)).abs() < 1e-6, "the art's right edge at 200: {got:?}");
}

/// With a blend and anchors of its turned key selected, the transform tools turn and scale about the
/// center of the box round both where they are drawn.
#[test]
fn a_blend_and_anchors_of_its_turned_key_transform_about_their_drawn_center() {
    use crate::xform::{TransformKind, TransformTool};
    let (d, bar, _) = turned_bar();
    let mut s = selected(&[d.parent_of(bar).unwrap(), bar]);
    s.anchors.insert(bar, [(0, 1), (0, 2)].into());
    let p = paint();
    let c = cx(&d, &s, &p);
    let want = DRAWN.union(Rect::new(-210.0, -110.0, -190.0, -90.0)).center();
    for kind in [TransformKind::Rotate, TransformKind::Scale] {
        let at = TransformTool::new(kind).reference_point(&c).unwrap();
        assert!(at.distance(want) < 1e-6, "{at:?}, not {want:?}");
    }
}

/// An enclosing marquee, and the Enclosing Lasso, take a key when they hold it as drawn, and not
/// when they hold only the place it is stored at; the whole blend goes by its drawn keys.
#[test]
fn an_enclosing_marquee_takes_a_turned_key_where_it_is_drawn() {
    let (d, bar, _) = turned_bar();
    let blend = d.parent_of(bar).unwrap();
    let (none, p) = (Selection::default(), paint());
    let c = cx(&d, &none, &p);
    let (around, beside) = (Rect::new(80.0, 60.0, 120.0, 140.0), Rect::new(60.0, 80.0, 140.0, 120.0));
    assert_eq!(inside(&c, around, vec![bar]), [bar], "round the drawn key");
    assert!(inside(&c, beside, vec![bar]).is_empty(), "round the stored place");
    let reach = |y1| Rect::new(-250.0, -150.0, 140.0, y1);
    assert_eq!(inside(&c, reach(140.0), vec![blend]), [blend], "round the drawn blend");
    assert!(inside(&c, reach(120.0), vec![blend]).is_empty(), "the drawn key reaches past");

    let lasso = |r: Rect| {
        let mut t = crate::create(crate::addons::enclosing_lasso::ID);
        t.pointer(&c, &ev(PointerKind::Down, r.x0, r.y0));
        for (x, y) in [(r.x1, r.y0), (r.x1, r.y1), (r.x0, r.y1)] {
            t.pointer(&c, &ev(PointerKind::Drag, x, y));
        }
        t.pointer(&c, &ev(PointerKind::Up, r.x0, r.y0))
    };
    let set = |ids: &[NodeId]| vec![Action::Exec("select.set".into(), json!({"ids": json_ids(ids)}))];
    assert_eq!(lasso(reach(140.0)), set(&[blend]), "the lasso round the drawn blend");
    assert_eq!(lasso(reach(120.0)), set(&[]), "the lasso across the drawn key");
}
