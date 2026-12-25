use craft_geom::{PathData, SubPath};
use vectorcraft_doc::corners::set_corners;
use vectorcraft_doc::{Appearance, Node, Selection};

use super::*;
use crate::testutil::*;

/// A square (100, 100)–(300, 300), plain: anchors from the top left, clockwise.
fn doc_with_square() -> (Document, NodeId) {
    let mut d = Document::new(500.0, 500.0);
    let l = d.layers[0].id;
    let id = d.alloc_id();
    let pts = [(100.0, 100.0), (300.0, 100.0), (300.0, 300.0), (100.0, 300.0)].map(|(x, y)| Point::new(x, y));
    d.insert(Some(l), 0, Node::path(id, PathData::single(SubPath::polyline(&pts, true)), Appearance::default_art())).unwrap();
    (d, id)
}

/// [`doc_with_square`] with a chamfer of radius 20 on corner 1, whose marker is at (280, 120).
fn doc_with_corner() -> (Document, NodeId) {
    let (mut d, id) = doc_with_square();
    let Some(NodeKind::Path { path, live, .. }) = d.node_mut(id).map(|n| &mut n.kind) else { panic!() };
    set_corners(path, live, &[1].into(), Some(20.0), Some(CornerKind::Chamfer));
    (d, id)
}

#[test]
fn nearby_cut_markers_choose_the_nearest_and_keep_the_first_tie() {
    let (mut doc, id) = doc_with_corner();
    let other_id = doc.alloc_id();
    let mut other = doc.node(id).unwrap().clone();
    other.id = other_id;
    let layer = doc.layers[0].id;
    doc.insert(Some(layer), 1, other).unwrap();
    let nearby_id = doc.alloc_id();
    let mut nearby = doc.node(id).unwrap().clone();
    nearby.id = nearby_id;
    nearby.transform(Affine::translate((4.0, 0.0)), false);
    doc.insert(Some(layer), 2, nearby).unwrap();
    let (selection, paint) = (Selection::default(), paint());
    let cx = cx(&doc, &selection, &paint);
    let tool = CornerTool::default();
    let marks = tool.markers(&cx);
    assert_eq!(marks.len(), 3);
    let first = marks.iter().find(|spot| spot.id != nearby_id).unwrap();
    let nearby = marks.iter().find(|spot| spot.id == nearby_id).unwrap();
    assert_eq!(tool.spot_at(&cx, nearby.at()).unwrap().id, nearby_id);
    assert_eq!(tool.spot_at(&cx, first.at()).unwrap().id, first.id);
    assert!(tool.spot_at(&cx, Point::new(500.0, 500.0)).is_none());
}

fn ev(kind: PointerKind, x: f64, y: f64) -> PointerEvent {
    PointerEvent::new(kind, x, y)
}

fn with(mut e: PointerEvent, f: impl Fn(&mut Mods)) -> PointerEvent {
    f(&mut e.mods);
    e
}

fn radius_of(a: Option<&Action>) -> f64 {
    let Some(Action::Preview(_, p)) = a else { panic!("{a:?}") };
    p["radius"].as_f64().unwrap()
}

#[test]
fn hover_shows_the_anchor_and_a_click_cuts_with_the_tools_values() {
    let (d, id) = doc_with_square();
    let (sel, p) = (Selection::default(), paint());
    let cx = cx(&d, &sel, &p);
    let mut t = CornerTool::default();
    t.set_option("radius", &json!(15));
    t.set_option("kind", &json!("invertedRound"));
    assert!(t.pointer(&cx, &ev(PointerKind::Move, 301.0, 101.0)).is_empty());
    assert!(matches!(t.overlays(&cx).as_slice(), [Overlay::Anchor { filled: true, .. }]), "{:?}", t.overlays(&cx));
    t.pointer(&cx, &ev(PointerKind::Move, 200.0, 200.0));
    assert!(t.overlays(&cx).is_empty(), "nothing there");
    assert!(t.pointer(&cx, &ev(PointerKind::Down, 300.0, 100.0)).is_empty());
    assert!(t.busy());
    let up = t.pointer(&cx, &ev(PointerKind::Up, 300.0, 100.0));
    assert_eq!(up, vec![Action::Exec(SET.into(), json!({"items": [{"id": id.0, "anchors": [1]}], "radius": 15.0, "kind": "invertedRound"}))]);
    assert!(!t.busy());
}

#[test]
fn a_drag_from_an_anchor_sizes_the_corner_and_stops_at_what_fits() {
    let (d, id) = doc_with_square();
    let (sel, p) = (Selection::default(), paint());
    let cx = cx(&d, &sel, &p);
    let mut t = CornerTool::default();
    t.pointer(&cx, &ev(PointerKind::Down, 300.0, 100.0));
    let drag = t.pointer(&cx, &ev(PointerKind::Drag, 280.0, 120.0));
    assert_eq!(drag.first(), Some(&Action::Begin(LABEL.into())));
    assert!((radius_of(drag.get(1)) - 20.0).abs() < 1e-9, "{drag:?}");
    let Some(Action::Preview(cmd, params)) = drag.get(1) else { panic!() };
    assert_eq!((cmd.as_str(), params["items"][0]["id"].clone(), params["kind"].clone()), (SET, json!(id.0), json!("round")));
    // Shift: whole values.
    let shifted = t.pointer(&cx, &with(ev(PointerKind::Drag, 276.6, 123.4), |m| m.shift = true));
    assert_eq!(radius_of(shifted.first()), 23.0);
    // Past what fits: as far as the sharp corners next to it, marked at the limit.
    let far = t.pointer(&cx, &ev(PointerKind::Drag, 0.0, 400.0));
    assert!((radius_of(far.first()) - 200.0).abs() < 1e-9, "{far:?}");
    assert!(t.overlays(&cx).iter().any(|o| matches!(o, Overlay::CurvePoint { color, .. } if *color == HIGHLIGHT_RED)));
    assert!(t.overlays(&cx).iter().any(|o| matches!(o, Overlay::Measure { text, .. } if text.contains("Radius: 200"))));
    let up = t.pointer(&cx, &ev(PointerKind::Up, 280.0, 120.0));
    assert!(matches!(up.as_slice(), [Action::Preview(..), Action::Commit]), "{up:?}");
    // Back on the anchor: nothing to keep. Escape cancels.
    t.pointer(&cx, &ev(PointerKind::Down, 300.0, 100.0));
    t.pointer(&cx, &ev(PointerKind::Drag, 280.0, 120.0));
    assert_eq!(t.pointer(&cx, &ev(PointerKind::Up, 300.0, 100.0)), vec![Action::Cancel]);
    t.pointer(&cx, &ev(PointerKind::Down, 300.0, 100.0));
    t.pointer(&cx, &ev(PointerKind::Drag, 280.0, 120.0));
    assert!(t.claims_key(&cx, ToolKey::Escape));
    assert_eq!(t.key(&cx, ToolKey::Escape, Mods::default()), vec![Action::Cancel]);
    assert!(!t.busy());
}

#[test]
fn a_cut_corners_marker_selects_loads_resizes_and_removes() {
    let (d, id) = doc_with_corner();
    let (sel, p) = (Selection::default(), paint());
    let cx = cx(&d, &sel, &p);
    let mut t = CornerTool::default();
    assert!(matches!(t.overlays(&cx).as_slice(), [Overlay::CurvePoint { filled: false, .. }]), "the marker shows");
    t.pointer(&cx, &ev(PointerKind::Move, 281.0, 119.0));
    assert!(t.overlays(&cx).iter().any(|o| matches!(o, Overlay::CurvePoint { filled: true, .. })), "hovered");
    // A click selects the corner's anchors and loads its values.
    t.pointer(&cx, &ev(PointerKind::Down, 280.0, 120.0));
    let up = t.pointer(&cx, &ev(PointerKind::Up, 280.0, 120.0));
    let Some(Action::Exec(cmd, params)) = up.first() else { panic!("{up:?}") };
    assert_eq!((cmd.as_str(), params["id"].clone(), params["mode"].clone()), ("select.anchors", json!(id.0), json!("set")));
    assert_eq!(params["anchors"], json!([[0, 1], [0, 2]]));
    assert_eq!(t.options(), json!({"radius": 20.0, "kind": "chamfer", USE_LAST_RADIUS: false}));
    // A drag resizes it, its kind kept; to nothing it goes.
    t.pointer(&cx, &ev(PointerKind::Down, 280.0, 120.0));
    let drag = t.pointer(&cx, &ev(PointerKind::Drag, 270.0, 130.0));
    assert!((radius_of(drag.get(1)) - 30.0).abs() < 1e-9, "{drag:?}");
    assert!(matches!(drag.get(1), Some(Action::Preview(_, p)) if p["kind"] == json!("chamfer")));
    let gone = t.pointer(&cx, &ev(PointerKind::Up, 310.0, 90.0));
    assert!(matches!(gone.as_slice(), [Action::Preview(c, _), Action::Commit] if c == REMOVE), "{gone:?}");
    // A double-click removes it.
    let dbl = t.pointer(&cx, &ev(PointerKind::DoubleClick, 280.0, 120.0));
    assert_eq!(dbl, vec![Action::Exec(REMOVE.into(), json!({"items": [{"id": id.0, "anchors": [1]}]}))]);
    assert!(t.pointer(&cx, &ev(PointerKind::DoubleClick, 300.0, 300.0)).is_empty(), "a sharp corner has nothing to remove");
}

/// A corner of a very large square: a drag asks for no more than `cornerSet` takes.
#[test]
fn a_drag_asks_for_no_more_than_the_largest_radius_the_command_takes() {
    let mut d = Document::new(500.0, 500.0);
    let (l, id) = (d.layers[0].id, d.alloc_id());
    let side = MAX_RADIUS * 3.0;
    let pts = [(0.0, 0.0), (side, 0.0), (side, side), (0.0, side)].map(|(x, y)| Point::new(x, y));
    d.insert(Some(l), 0, Node::path(id, PathData::single(SubPath::polyline(&pts, true)), Appearance::default_art())).unwrap();
    let (sel, p) = (Selection::default(), paint());
    let cx = cx(&d, &sel, &p);
    let mut t = CornerTool::default();
    t.pointer(&cx, &ev(PointerKind::Down, side, 0.0));
    let drag = t.pointer(&cx, &ev(PointerKind::Drag, side - MAX_RADIUS * 1.2, MAX_RADIUS * 1.2));
    assert_eq!(radius_of(drag.get(1)), MAX_RADIUS);

    // A corner cut larger than that does not jump down to it: the command refuses the drag.
    let large = MAX_RADIUS * 1.5;
    let Some(NodeKind::Path { path, live, .. }) = d.node_mut(id).map(|n| &mut n.kind) else { panic!() };
    set_corners(path, live, &[1].into(), Some(large), Some(CornerKind::Round));
    let cx = crate::testutil::cx(&d, &sel, &p);
    let mut t = CornerTool::default();
    let at = t.markers(&cx)[0].at();
    t.pointer(&cx, &ev(PointerKind::Down, at.x, at.y));
    let drag = t.pointer(&cx, &ev(PointerKind::Drag, at.x - 10.0, at.y + 10.0));
    assert_eq!(radius_of(drag.get(1)), large);
}

/// Only with [`USE_LAST_RADIUS`] on does a finished drag change what the next click cuts with, to the
/// radius its corner has once the edit has run. A refused or canceled drag, one back to the anchor
/// and one that removes the corner do not.
#[test]
fn a_drag_leaves_its_radius_in_the_tool_when_the_option_is_on() {
    let (d, _) = doc_with_square();
    let (cut, _) = doc_with_corner();
    let (sel, p) = (Selection::default(), paint());
    let sharp = cx(&d, &sel, &p);
    let drag = |t: &mut CornerTool, cx: &ToolContext, from: (f64, f64), to: (f64, f64)| {
        t.pointer(cx, &ev(PointerKind::Down, from.0, from.1));
        t.pointer(cx, &ev(PointerKind::Drag, 260.0, 140.0));
        t.pointer(cx, &ev(PointerKind::Up, to.0, to.1))
    };
    let radius = |t: &CornerTool| t.options()["radius"].as_f64().unwrap();
    // Another revision, so the tool looks for its cut corners again.
    let after = ToolContext { revision: (1, 0), ..cx(&cut, &sel, &p) };
    let mut t = CornerTool::default();
    let off = drag(&mut t, &sharp, (300.0, 100.0), (280.0, 120.0));
    assert!(matches!(off.as_slice(), [Action::Preview(..), Action::Commit]), "{off:?}");
    t.notify(&after, SIZED);
    assert_eq!(radius(&t), RADIUS, "off: the tool keeps its radius");
    t.set_option(USE_LAST_RADIUS, &json!(true));
    let last = drag(&mut t, &sharp, (300.0, 100.0), (280.0, 120.0));
    assert!(matches!(last.as_slice(), [Action::Preview(..), Action::Commit, Action::Notify(what)] if what == SIZED), "{last:?}");
    t.notify(&sharp, SIZED);
    assert_eq!(radius(&t), RADIUS, "refused: the corner is still sharp");
    drag(&mut t, &sharp, (300.0, 100.0), (280.0, 120.0));
    t.notify(&after, SIZED);
    let left = radius(&t);
    assert_eq!(left, 20.0, "on: the radius the corner has after the drag");
    assert_eq!(drag(&mut t, &sharp, (300.0, 100.0), (300.0, 100.0)), vec![Action::Cancel]);
    assert_eq!(radius(&t), left, "a drag back to the anchor");
    t.pointer(&sharp, &ev(PointerKind::Down, 300.0, 100.0));
    t.pointer(&sharp, &ev(PointerKind::Drag, 260.0, 140.0));
    assert_eq!(t.key(&sharp, ToolKey::Escape, Mods::default()), vec![Action::Cancel]);
    assert_eq!(radius(&t), left, "a canceled drag");
    // Dragged away: the radius the press loaded stays, not 0.
    t.set_option("radius", &json!(33));
    let gone = drag(&mut t, &after, (280.0, 120.0), (310.0, 90.0));
    assert!(matches!(gone.as_slice(), [Action::Preview(c, _), Action::Commit, Action::Notify(_)] if c == REMOVE), "{gone:?}");
    t.notify(&sharp, SIZED);
    assert_eq!(radius(&t), 20.0, "a corner dragged away");
}

#[test]
fn an_alt_marquee_cuts_every_corner_inside_and_a_plain_one_selects() {
    let (d, id) = doc_with_corner();
    let (sel, p) = (Selection::default(), paint());
    let cx = cx(&d, &sel, &p);
    let mut t = CornerTool::default();
    // Alt over an anchor starts a marquee too; the chamfered corner counts, the far side doesn't.
    let alt = |e| with(e, |m| m.alt = true);
    t.pointer(&cx, &alt(ev(PointerKind::Down, 50.0, 50.0)));
    t.pointer(&cx, &alt(ev(PointerKind::Drag, 350.0, 200.0)));
    assert!(matches!(t.overlays(&cx).as_slice(), [Overlay::Marquee(_)]));
    let up = t.pointer(&cx, &alt(ev(PointerKind::Up, 350.0, 200.0)));
    assert_eq!(up, vec![Action::Exec(SET.into(), json!({"items": [{"id": id.0, "anchors": [0, 1]}], "radius": RADIUS, "kind": "round"}))]);
    t.pointer(&cx, &alt(ev(PointerKind::Down, 400.0, 400.0)));
    assert!(t.pointer(&cx, &alt(ev(PointerKind::Up, 450.0, 450.0))).is_empty(), "nothing inside");
    // Without Alt the corners inside are selected; a click away deselects.
    t.pointer(&cx, &ev(PointerKind::Down, 50.0, 50.0));
    let up = t.pointer(&cx, &ev(PointerKind::Up, 200.0, 200.0));
    let Some(Action::Exec(cmd, params)) = up.first() else { panic!("{up:?}") };
    assert_eq!((cmd.as_str(), params["anchors"].clone(), params["mode"].clone()), ("select.anchors", json!([[0, 0]]), json!("set")));
    t.pointer(&cx, &ev(PointerKind::Down, 400.0, 400.0));
    assert_eq!(t.pointer(&cx, &ev(PointerKind::Up, 400.0, 400.0)), vec![Action::Exec("select.none".into(), json!({}))]);
}

#[test]
fn locked_paths_are_left_alone_and_options_are_checked() {
    let (mut d, id) = doc_with_corner();
    d.node_mut(id).unwrap().locked = true;
    let (sel, p) = (Selection::default(), paint());
    let cx = cx(&d, &sel, &p);
    let mut t = CornerTool::default();
    assert!(t.overlays(&cx).is_empty());
    t.pointer(&cx, &ev(PointerKind::Move, 100.0, 100.0));
    assert!(t.overlays(&cx).is_empty());
    for bad in [json!(-1), json!(1e308), json!("x")] {
        t.set_option("radius", &bad);
    }
    t.set_option("kind", &json!("spiky"));
    t.set_option(USE_LAST_RADIUS, &json!("on"));
    assert!(t.check_option(USE_LAST_RADIUS, &json!("on")).is_err());
    assert_eq!(t.options(), json!({"radius": RADIUS, "kind": "round", USE_LAST_RADIUS: false}));
    assert_eq!(t.cursor(&cx, Point::ZERO, Mods::default()), Cursor::CornerTool);
}

#[test]
fn isolation_change_refreshes_corner_markers_without_geometry_change() {
    let (d, id) = doc_with_corner();
    let (sel, p) = (Selection::default(), paint());
    let mut cx = cx(&d, &sel, &p);
    let tool = CornerTool::default();
    assert!(!tool.markers(&cx).is_empty());
    cx.isolation = Some(NodeId(u64::MAX));
    assert!(tool.markers(&cx).is_empty());
    cx.isolation = Some(id);
    assert!(tool.markers(&cx).iter().any(|mark| mark.id == id));
    cx.isolation = None;
    assert!(!tool.markers(&cx).is_empty());
}

#[test]
fn retained_corner_hover_follows_isolation_and_deleted_paths() {
    let (mut d, id) = doc_with_corner();
    let (sel, p) = (Selection::default(), paint());
    let mut c = cx(&d, &sel, &p);
    let mut tool = CornerTool::default();
    tool.pointer(&c, &ev(PointerKind::Move, 280.0, 120.0));
    assert!(!tool.overlays(&c).is_empty());
    c.isolation = Some(NodeId(u64::MAX));
    assert!(tool.overlays(&c).is_empty());
    c.isolation = Some(id);
    assert!(!tool.overlays(&c).is_empty());
    d.remove(id).unwrap();
    let mut c = cx(&d, &sel, &p);
    c.revision.0 += 1;
    assert!(tool.overlays(&c).is_empty());
}
