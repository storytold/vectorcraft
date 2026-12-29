//! Temporary Cmd/Control symmetry while Direct Selection drags an existing handle, and scaling both
//! handles in proportion instead when the preference for it is on.

use craft_geom::{Anchor, AnchorKind, Point};
use serde_json::{Value, json};
use vectorcraft_doc::{Node, NodeId};
use vectorcraft_engine::{Session, ViewInfo};
use vectorcraft_tools::{Mods, PointerEvent, PointerKind};

fn run(s: &mut Session, command: &str, params: Value) -> Value {
    s.execute(command, &params).unwrap()
}

fn view() -> ViewInfo {
    ViewInfo {
        smart_guides: false,
        guides: false,
        snap_to_point: false,
        snap_to_grid: false,
        snap_to_pixel: false,
        snap_to_glyph: false,
        corner_widgets: false,
        show_bbox: false,
        ..ViewInfo::default()
    }
}

fn session() -> Session {
    let mut s = Session::new();
    run(&mut s, "file.new", json!({"width": 900, "height": 700}));
    for (key, value) in [("constrainAngle", json!(0)), ("showHandlesMultipleAnchors", json!(true)), ("realTimeDrawing", json!(true))] {
        run(&mut s, "prefs.set", json!({"key": key, "value": value}));
    }
    s
}

fn node(s: &Session, id: NodeId) -> Node {
    s.doc().unwrap().doc.node(id).unwrap().clone()
}

fn curve(s: &mut Session, incoming: Point) -> NodeId {
    let id = run(
        s,
        "path.create",
        json!({"anchors": [
            {"x": 20, "y": 220},
            {"x": 100, "y": 100, "in": [incoming.x, incoming.y], "out": [180, 100]},
            {"x": 320, "y": 220}
        ]}),
    );
    let id = NodeId(id["id"].as_u64().unwrap());
    s.select_tool("directSelection", view()).unwrap();
    id
}

fn anchor(s: &Session, id: NodeId) -> Anchor {
    node(s, id).path_data().unwrap().subpaths[0].anchors[1]
}

fn pointer(s: &mut Session, kind: PointerKind, at: Point, mods: Mods) {
    s.pointer(&PointerEvent::new(kind, at.x, at.y).with_mods(mods), view()).unwrap();
}

fn press_handle(s: &mut Session, at: Point) {
    pointer(s, PointerKind::Down, at, Mods::default());
    assert_eq!(s.tool_id(), "directSelection");
    assert!(s.in_interaction(), "the visible handle press begins Reshape");
}

fn near(actual: Point, expected: Point) {
    assert!(actual.distance(expected) < 1e-6, "point {actual:?}, expected {expected:?}");
}

fn handles(a: Anchor, incoming: Point, outgoing: Point, kind: AnchorKind) {
    near(a.h_in, incoming);
    near(a.h_out, outgoing);
    assert_eq!(a.kind, kind);
}

fn assert_other_geometry(s: &Session, id: NodeId, before: &Node) {
    let after = node(s, id);
    let (old, new) = (before.path_data().unwrap(), after.path_data().unwrap());
    assert_eq!(new.subpaths.len(), old.subpaths.len());
    assert_eq!(new.subpaths[0].closed, old.subpaths[0].closed);
    assert_eq!(new.subpaths[0].anchors.len(), 3);
    assert_eq!(new.subpaths[0].anchors[0], old.subpaths[0].anchors[0]);
    assert_eq!(new.subpaths[0].anchors[2], old.subpaths[0].anchors[2]);
    assert_eq!(new.subpaths[0].anchors[1].p, old.subpaths[0].anchors[1].p);
    assert_eq!(after.appearance, before.appearance);
}

#[test]
fn direct_handle_baseline_ordinary_smooth_keeps_the_opposite_length() {
    let mut s = session();
    let id = curve(&mut s, Point::new(50.0, 100.0));
    let before = node(&s, id);
    assert_eq!(anchor(&s, id).kind, AnchorKind::Smooth);
    let selection = json!(s.doc().unwrap().selection);
    let undo = s.doc().unwrap().history.undo.len();
    press_handle(&mut s, Point::new(180.0, 100.0));
    let q = Point::new(180.0, 160.0);
    pointer(&mut s, PointerKind::Drag, q, Mods::default());
    handles(anchor(&s, id), Point::new(60.0, 70.0), q, AnchorKind::Smooth);
    assert_other_geometry(&s, id, &before);
    pointer(&mut s, PointerKind::Up, q, Mods::default());
    assert_eq!(s.doc().unwrap().history.undo.len(), undo + 1);
    assert_eq!(json!(s.doc().unwrap().selection), selection);
}

#[test]
fn direct_handle_baseline_cmd_added_mid_drag_mirrors_the_opposite() {
    let mut s = session();
    let id = curve(&mut s, Point::new(50.0, 100.0));
    let before = node(&s, id);
    press_handle(&mut s, Point::new(180.0, 100.0));
    let q = Point::new(180.0, 160.0);
    pointer(&mut s, PointerKind::Drag, q, Mods::default());
    handles(anchor(&s, id), Point::new(60.0, 70.0), q, AnchorKind::Smooth);
    pointer(&mut s, PointerKind::Drag, q, Mods { cmd: true, ..Mods::default() });
    handles(anchor(&s, id), Point::new(20.0, 40.0), q, AnchorKind::Smooth);
    assert_other_geometry(&s, id, &before);
    pointer(&mut s, PointerKind::Up, q, Mods { cmd: true, ..Mods::default() });
}

#[test]
fn direct_handle_cmd_mirror_holds_through_a_space_translation() {
    let mut s = session();
    let id = curve(&mut s, Point::new(50.0, 100.0));
    press_handle(&mut s, Point::new(180.0, 100.0));
    let q = Point::new(180.0, 160.0);
    pointer(&mut s, PointerKind::Drag, q, cmd());
    handles(anchor(&s, id), Point::new(20.0, 40.0), q, AnchorKind::Smooth);
    // Space moves the anchor and both handles; the opposite handle stays mirrored.
    let moved = Point::new(200.0, 190.0);
    pointer(&mut s, PointerKind::Drag, moved, Mods { space: true, ..cmd() });
    let a = anchor(&s, id);
    near(a.p, Point::new(120.0, 130.0));
    handles(a, Point::new(40.0, 70.0), Point::new(200.0, 190.0), AnchorKind::Smooth);
    // Releasing Space without moving keeps the translated, mirrored handles.
    pointer(&mut s, PointerKind::Drag, moved, cmd());
    handles(anchor(&s, id), Point::new(40.0, 70.0), Point::new(200.0, 190.0), AnchorKind::Smooth);
    let next = Point::new(220.0, 190.0);
    pointer(&mut s, PointerKind::Drag, next, cmd());
    assert_mirrored(anchor(&s, id), next, AnchorKind::Smooth);
    pointer(&mut s, PointerKind::Up, next, cmd());
}

#[test]
fn direct_handle_modifiers_changed_during_a_space_translation_apply_at_once() {
    let mut s = session();
    let id = curve(&mut s, Point::new(50.0, 100.0));
    press_handle(&mut s, Point::new(180.0, 100.0));
    pointer(&mut s, PointerKind::Drag, Point::new(180.0, 160.0), cmd());
    let moved = Point::new(200.0, 190.0);
    pointer(&mut s, PointerKind::Drag, moved, Mods { space: true, ..cmd() });
    handles(anchor(&s, id), Point::new(40.0, 70.0), moved, AnchorKind::Smooth);
    // Releasing Cmd while Space is held gives the opposite handle its own length again.
    pointer(&mut s, PointerKind::Drag, moved, Mods { space: true, ..Mods::default() });
    let a = anchor(&s, id);
    near(a.p, Point::new(120.0, 130.0));
    handles(a, Point::new(80.0, 100.0), moved, AnchorKind::Smooth);
    // Alt while Space is held leaves the opposite handle where the translation put it.
    pointer(&mut s, PointerKind::Drag, moved, Mods { space: true, alt: true, ..cmd() });
    handles(anchor(&s, id), Point::new(70.0, 130.0), moved, AnchorKind::Corner);
    pointer(&mut s, PointerKind::Up, moved, Mods { alt: true, ..cmd() });
}

#[derive(Debug, PartialEq)]
struct Snapshot {
    document: Value,
    selection: Value,
    undo: usize,
    redo: usize,
}

fn snapshot(s: &Session) -> Snapshot {
    let st = s.doc().unwrap();
    Snapshot { document: json!(st.doc), selection: json!(st.selection), undo: st.history.undo.len(), redo: st.history.redo.len() }
}

fn assert_content(s: &Session, expected: &Snapshot) {
    let got = snapshot(s);
    assert_eq!(got.document, expected.document);
    assert_eq!(got.selection, expected.selection);
}

fn cmd() -> Mods {
    Mods { cmd: true, ..Mods::default() }
}

fn reflected(a: Point, q: Point) -> Point {
    a - (q - a)
}

fn constrained(a: Point, q: Point) -> Point {
    a + craft_geom::constrain_angle_from(q - a, 45.0, 0.0)
}

fn assert_mirrored(a: Anchor, q: Point, kind: AnchorKind) {
    handles(a, reflected(a.p, q), q, kind);
}

#[test]
fn direct_handle_stationary_cmd_release_repress_commit_and_next_gesture() {
    let mut s = session();
    let id = curve(&mut s, Point::new(50.0, 100.0));
    let before = snapshot(&s);
    press_handle(&mut s, Point::new(180.0, 100.0));
    let q = Point::new(180.0, 160.0);
    for (mods, opposite) in [(cmd(), Point::new(20.0, 40.0)), (Mods::default(), Point::new(60.0, 70.0)), (cmd(), Point::new(20.0, 40.0))] {
        pointer(&mut s, PointerKind::Drag, q, mods);
        handles(anchor(&s, id), opposite, q, AnchorKind::Smooth);
        assert_eq!(s.doc().unwrap().history.undo.len(), before.undo, "previews are not separate edits");
    }
    pointer(&mut s, PointerKind::Up, q, cmd());
    let committed = snapshot(&s);
    assert_eq!(committed.undo, before.undo + 1);
    assert_eq!(committed.selection, before.selection);
    run(&mut s, "edit.undo", json!({}));
    assert_content(&s, &before);
    run(&mut s, "edit.redo", json!({}));
    assert_content(&s, &committed);
    // Cmd did not install a persistent coupling mode: a later ordinary Smooth drag keeps
    // the opposite handle's committed length, rather than matching the newly dragged length.
    press_handle(&mut s, q);
    let next = Point::new(180.0, 200.0);
    pointer(&mut s, PointerKind::Drag, next, Mods::default());
    let a = anchor(&s, id);
    near(a.h_out, next);
    assert_eq!(a.kind, AnchorKind::Smooth);
    assert!((a.h_in.distance(a.p) - 100.0).abs() < 1e-6);
    assert!((a.h_in.distance(a.p) - a.h_out.distance(a.p)).abs() > 20.0);
    assert!(((a.h_in - a.p).cross(a.h_out - a.p)).abs() < 1e-6);
    pointer(&mut s, PointerKind::Up, next, Mods::default());
    assert_eq!(s.doc().unwrap().history.undo.len(), before.undo + 2);
}

#[test]
fn direct_handle_shift_constrains_before_mirroring_and_alt_takes_priority() {
    let mut s = session();
    let id = curve(&mut s, Point::new(50.0, 100.0));
    let p = anchor(&s, id).p;
    press_handle(&mut s, Point::new(180.0, 100.0));
    let raw = Point::new(180.0, 150.0);
    let q = constrained(p, raw);
    let shifted = Mods { shift: true, ..cmd() };
    pointer(&mut s, PointerKind::Drag, raw, shifted);
    assert_mirrored(anchor(&s, id), q, AnchorKind::Smooth);
    pointer(&mut s, PointerKind::Drag, raw, Mods { alt: true, ..shifted });
    handles(anchor(&s, id), Point::new(50.0, 100.0), q, AnchorKind::Corner);
    // Removing Alt rebuilds from the original Smooth anchor, not the Corner preview.
    pointer(&mut s, PointerKind::Drag, raw, shifted);
    assert_mirrored(anchor(&s, id), q, AnchorKind::Smooth);
    pointer(&mut s, PointerKind::Drag, raw, Mods { alt: true, ..cmd() });
    handles(anchor(&s, id), Point::new(50.0, 100.0), raw, AnchorKind::Corner);
    pointer(&mut s, PointerKind::Up, raw, Mods { alt: true, ..cmd() });
}

#[test]
fn direct_handle_corner_with_collapsed_partner_is_reversible_without_changing_kind() {
    let mut s = session();
    let id = curve(&mut s, Point::new(100.0, 100.0));
    let before = snapshot(&s);
    assert_eq!(anchor(&s, id).kind, AnchorKind::Corner);
    press_handle(&mut s, Point::new(180.0, 100.0));
    let q = Point::new(180.0, 160.0);
    pointer(&mut s, PointerKind::Drag, q, cmd());
    assert_mirrored(anchor(&s, id), q, AnchorKind::Corner);
    pointer(&mut s, PointerKind::Drag, q, Mods::default());
    handles(anchor(&s, id), Point::new(100.0, 100.0), q, AnchorKind::Corner);
    pointer(&mut s, PointerKind::Drag, q, cmd());
    assert_mirrored(anchor(&s, id), q, AnchorKind::Corner);
    s.tool_key(vectorcraft_tools::ToolKey::Escape, Mods::default(), view()).unwrap();
    assert_eq!(snapshot(&s), before);
}

#[test]
fn direct_handle_stationary_drag_still_mirrors_unequal_partner_but_equal_is_noop() {
    for (incoming, changes) in [(Point::new(50.0, 100.0), true), (Point::new(20.0, 100.0), false)] {
        let mut s = session();
        let id = curve(&mut s, incoming);
        let before = snapshot(&s);
        let q = Point::new(180.0, 100.0);
        press_handle(&mut s, q);
        pointer(&mut s, PointerKind::Drag, q, cmd());
        assert_mirrored(anchor(&s, id), q, AnchorKind::Smooth);
        pointer(&mut s, PointerKind::Up, q, cmd());
        if changes {
            assert_eq!(s.doc().unwrap().history.undo.len(), before.undo + 1);
            run(&mut s, "edit.undo", json!({}));
            assert_content(&s, &before);
        } else {
            assert_eq!(snapshot(&s), before, "an already reflected pair records no edit");
        }
    }
}

#[test]
fn direct_handle_escape_restores_document_selection_and_existing_redo() {
    let mut s = session();
    let id = curve(&mut s, Point::new(50.0, 100.0));
    run(&mut s, "shape.rectangle", json!({"x": 500, "y": 400, "width": 25, "height": 30}));
    let redo_document = snapshot(&s).document;
    run(&mut s, "edit.undo", json!({}));
    run(&mut s, "select.set", json!({"ids": [id.0]}));
    let before = snapshot(&s);
    assert_eq!(before.redo, 1, "a real existing Redo is the cancellation control");
    press_handle(&mut s, Point::new(180.0, 100.0));
    let q = Point::new(180.0, 160.0);
    pointer(&mut s, PointerKind::Drag, q, cmd());
    assert_mirrored(anchor(&s, id), q, AnchorKind::Smooth);
    s.tool_key(vectorcraft_tools::ToolKey::Escape, Mods::default(), view()).unwrap();
    assert!(!s.in_interaction());
    assert_eq!(snapshot(&s), before);
    pointer(&mut s, PointerKind::Up, q, Mods::default());
    assert_eq!(snapshot(&s), before, "a later release does not commit the canceled preview");
    run(&mut s, "edit.redo", json!({}));
    assert_eq!(snapshot(&s).document, redo_document, "the prior Redo still restores its actual content");
}

#[test]
fn direct_handle_cmd_before_press_still_lends_selection_and_returns_direct() {
    let mut s = session();
    let id = curve(&mut s, Point::new(50.0, 100.0));
    let before = snapshot(&s);
    let a = anchor(&s, id);
    pointer(&mut s, PointerKind::Down, a.p, cmd());
    assert_eq!(s.tool_id(), "selection", "Cmd before Down keeps the existing Selection loan");
    pointer(&mut s, PointerKind::Up, a.p, cmd());
    assert_eq!(s.tool_id(), "directSelection");
    assert_eq!(anchor(&s, id), a);
    assert_eq!(snapshot(&s).document, before.document);
    assert_eq!(s.doc().unwrap().history.undo.len(), before.undo);
}

#[test]
fn direct_handle_cmd_held_before_pressing_a_handle_mirrors_instead_of_moving_the_path() {
    let mut s = session();
    let id = curve(&mut s, Point::new(50.0, 100.0));
    let before = node(&s, id);
    let undo = s.doc().unwrap().history.undo.len();
    let end = Point::new(180.0, 100.0);
    pointer(&mut s, PointerKind::Down, end, cmd());
    assert_eq!(s.tool_id(), "directSelection", "a Cmd press on a shown handle is not lent to the Selection tool");
    let q = Point::new(180.0, 160.0);
    pointer(&mut s, PointerKind::Drag, q, cmd());
    assert_mirrored(anchor(&s, id), q, AnchorKind::Smooth);
    assert_other_geometry(&s, id, &before);
    pointer(&mut s, PointerKind::Up, q, cmd());
    assert_mirrored(anchor(&s, id), q, AnchorKind::Smooth);
    assert_eq!(s.doc().unwrap().history.undo.len(), undo + 1);
    assert_eq!(s.tool_id(), "directSelection");
}

#[test]
fn direct_handle_cmd_shift_held_before_pressing_a_handle_constrains_and_mirrors() {
    let mut s = session();
    let id = curve(&mut s, Point::new(50.0, 100.0));
    let before = node(&s, id);
    let p = anchor(&s, id).p;
    let shifted = Mods { shift: true, ..cmd() };
    pointer(&mut s, PointerKind::Down, Point::new(180.0, 100.0), shifted);
    assert_eq!(s.tool_id(), "directSelection");
    let raw = Point::new(180.0, 150.0);
    pointer(&mut s, PointerKind::Drag, raw, shifted);
    assert_mirrored(anchor(&s, id), constrained(p, raw), AnchorKind::Smooth);
    assert_other_geometry(&s, id, &before);
    pointer(&mut s, PointerKind::Up, raw, shifted);
}

#[test]
fn direct_handle_cmd_press_on_a_handle_under_a_bounding_box_handle_still_lends_selection() {
    let mut s = session();
    let id = curve(&mut s, Point::new(50.0, 100.0));
    // A second object widens the selection's bounding box so its top-middle handle lands on the
    // curve's outgoing handle end at (180, 100).
    let rect = run(&mut s, "path.create", json!({"anchors": [{"x": 330, "y": 150}, {"x": 340, "y": 150}, {"x": 340, "y": 200}], "closed": true}));
    run(&mut s, "select.set", json!({"ids": [id.0, rect["id"]]}));
    let boxed = ViewInfo { show_bbox: true, ..view() };
    let end = Point::new(180.0, 100.0);
    s.pointer(&PointerEvent::new(PointerKind::Down, end.x, end.y).with_mods(cmd()), boxed).unwrap();
    assert_eq!(s.tool_id(), "selection", "the bounding box handle keeps the press for the lent Selection tool");
    s.pointer(&PointerEvent::new(PointerKind::Up, end.x, end.y).with_mods(cmd()), boxed).unwrap();
    assert_eq!(s.tool_id(), "directSelection");
}

#[test]
fn direct_handle_cmd_alt_before_pressing_a_handle_still_lends_group_selection() {
    let mut s = session();
    let id = curve(&mut s, Point::new(50.0, 100.0));
    let a = anchor(&s, id);
    let both = Mods { alt: true, ..cmd() };
    pointer(&mut s, PointerKind::Down, Point::new(180.0, 100.0), both);
    assert_eq!(s.tool_id(), "groupSelection", "Cmd+Alt keeps its Group Selection loan on a handle");
    pointer(&mut s, PointerKind::Up, Point::new(180.0, 100.0), both);
    assert_eq!(s.tool_id(), "directSelection");
    assert_eq!(anchor(&s, id), a);
}

#[test]
fn direct_handle_cmd_that_lends_direct_selection_from_the_pen_does_not_mirror() {
    let mut s = session();
    let id = curve(&mut s, Point::new(50.0, 100.0));
    s.select_tool("pen", view()).unwrap();
    let before = node(&s, id);
    let undo = s.doc().unwrap().history.undo.len();
    pointer(&mut s, PointerKind::Down, Point::new(180.0, 100.0), cmd());
    assert_eq!(s.tool_id(), "directSelection", "Cmd lends the Pen the last selection tool");
    let q = Point::new(180.0, 160.0);
    pointer(&mut s, PointerKind::Drag, q, cmd());
    handles(anchor(&s, id), Point::new(60.0, 70.0), q, AnchorKind::Smooth);
    // Cmd let go and pressed again during the drag mirrors, as it does in Direct Selection itself.
    pointer(&mut s, PointerKind::Drag, q, Mods::default());
    handles(anchor(&s, id), Point::new(60.0, 70.0), q, AnchorKind::Smooth);
    pointer(&mut s, PointerKind::Drag, q, cmd());
    handles(anchor(&s, id), Point::new(20.0, 40.0), q, AnchorKind::Smooth);
    assert_other_geometry(&s, id, &before);
    pointer(&mut s, PointerKind::Up, q, cmd());
    assert_eq!(s.tool_id(), "pen");
    assert_eq!(s.doc().unwrap().history.undo.len(), undo + 1);
}

#[test]
fn direct_handle_cmd_held_through_a_pen_lent_drag_leaves_the_opposite_length() {
    let mut s = session();
    let id = curve(&mut s, Point::new(50.0, 100.0));
    s.select_tool("pen", view()).unwrap();
    pointer(&mut s, PointerKind::Down, Point::new(180.0, 100.0), cmd());
    let q = Point::new(180.0, 160.0);
    pointer(&mut s, PointerKind::Drag, q, cmd());
    pointer(&mut s, PointerKind::Up, q, cmd());
    assert_eq!(s.tool_id(), "pen");
    handles(anchor(&s, id), Point::new(60.0, 70.0), q, AnchorKind::Smooth);
}

fn text_anchor(s: &Session, id: NodeId) -> Anchor {
    let n = node(s, id);
    let vectorcraft_doc::NodeKind::Text(t) = n.kind else { panic!("text on a path") };
    t.type_path().unwrap().subpaths[0].anchors[1]
}

fn text_properties(s: &Session, id: NodeId) -> Value {
    let n = node(s, id);
    let vectorcraft_doc::NodeKind::Text(t) = n.kind else { panic!("text on a path") };
    let vectorcraft_doc::TextKind::OnPath { start, end, .. } = &t.kind else { panic!("path text") };
    json!({"runs": t.runs, "para": t.para, "paras": t.paras, "xf": t.xf, "start": start, "end": end,
        "effect": t.path_effect, "align": t.path_align, "spacing": t.path_spacing, "appearance": n.appearance})
}

fn path_text(s: &mut Session) -> NodeId {
    let path = curve(s, Point::new(50.0, 100.0));
    let made = run(
        s,
        "text.createInPath",
        json!({"path": path.0, "mode": "onPath", "text": "Along the original curve", "font": "Source Sans 3", "size": 12}),
    );
    let id = NodeId(made["id"].as_u64().unwrap());
    run(s, "type.pathOptions", json!({"id": id.0, "start": 0.15, "end": 0.85}));
    run(s, "object.transform", json!({"ids": [id.0], "matrix": [1.5, 0.4, 0.25, 0.9, 250, 80]}));
    s.select_tool("directSelection", view()).unwrap();
    id
}

#[test]
fn direct_handle_affine_path_text_mirrors_in_drawn_space_and_keeps_brackets() {
    let mut s = session();
    let id = path_text(&mut s);
    let before = snapshot(&s);
    let properties = text_properties(&s, id);
    assert_eq!(properties["start"], json!(0.15));
    assert_eq!(properties["end"], json!(0.85));
    let a = text_anchor(&s, id);
    assert_eq!(a.kind, AnchorKind::Smooth);
    near(a.p, Point::new(425.0, 210.0));
    near(a.h_out, Point::new(545.0, 242.0));
    assert!((a.h_in.distance(a.p) - a.h_out.distance(a.p)).abs() > 40.0);
    press_handle(&mut s, a.h_out);
    let raw = a.p + craft_geom::Vec2::new(80.0, 60.0);
    pointer(&mut s, PointerKind::Drag, raw, cmd());
    assert_mirrored(text_anchor(&s, id), raw, AnchorKind::Smooth);
    assert_eq!(text_properties(&s, id), properties);
    let shifted = Mods { shift: true, ..cmd() };
    pointer(&mut s, PointerKind::Drag, raw, shifted);
    assert_mirrored(text_anchor(&s, id), constrained(a.p, raw), AnchorKind::Smooth);
    assert_eq!(text_properties(&s, id), properties);
    pointer(&mut s, PointerKind::Up, raw, shifted);
    let after = snapshot(&s);
    assert_eq!(after.undo, before.undo + 1);
    run(&mut s, "edit.undo", json!({}));
    assert_content(&s, &before);
    run(&mut s, "edit.redo", json!({}));
    assert_content(&s, &after);
}

fn blend_state(s: &Session, id: NodeId) -> (Anchor, Value, Vec<u32>) {
    let n = node(s, id);
    let vectorcraft_doc::NodeKind::Blend { children, spec } = n.kind else { panic!("blend") };
    assert!(spec.spine.is_some(), "the fixture uses an already pinned spine");
    let path = vectorcraft_doc::live::blend_spine(&children, &spec).unwrap().0;
    (path.subpaths[0].anchors[1], json!(children), spec.key_anchors.clone())
}

fn blend(s: &mut Session) -> NodeId {
    let a = run(s, "shape.rectangle", json!({"x": 15, "y": 95, "width": 10, "height": 10}))["id"].as_u64().unwrap();
    let b = run(s, "shape.rectangle", json!({"x": 295, "y": 95, "width": 10, "height": 10}))["id"].as_u64().unwrap();
    let made = run(s, "object.blend.make", json!({"ids": [a, b], "steps": 2}));
    let id = NodeId(made["id"].as_u64().unwrap());
    let added = run(s, "object.blend.spine.addAnchor", json!({"id": id.0, "x": 100, "y": 100}));
    assert_eq!(added["anchor"], json!(1));
    run(s, "object.blend.spine.convertAnchor", json!({"id": id.0, "anchor": 1, "to": "smooth", "x": 180, "y": 100}));
    run(s, "object.blend.spine.moveAnchor", json!({"id": id.0, "anchor": 1, "handle": "in", "x": 50, "y": 100}));
    run(s, "select.set", json!({"ids": [id.0]}));
    s.select_tool("directSelection", view()).unwrap();
    let (middle, _, keys) = blend_state(s, id);
    near(middle.p, Point::new(100.0, 100.0));
    handles(middle, Point::new(50.0, 100.0), Point::new(180.0, 100.0), AnchorKind::Smooth);
    assert_eq!(keys, [0, 2]);
    // An actual spine-point click makes its handles visible to Direct Selection.
    pointer(s, PointerKind::Down, middle.p, Mods::default());
    pointer(s, PointerKind::Up, middle.p, Mods::default());
    assert!(!s.in_interaction());
    id
}

#[test]
fn direct_handle_pinned_blend_spine_cmd_shift_preserves_keys_and_mapping() {
    let mut s = session();
    let id = blend(&mut s);
    let before = snapshot(&s);
    let (a, keys, mapping) = blend_state(&s, id);
    press_handle(&mut s, a.h_out);
    let q = Point::new(180.0, 160.0);
    pointer(&mut s, PointerKind::Drag, q, cmd());
    assert_mirrored(blend_state(&s, id).0, q, AnchorKind::Smooth);
    let raw = Point::new(180.0, 150.0);
    let shifted = Mods { shift: true, ..cmd() };
    pointer(&mut s, PointerKind::Drag, raw, shifted);
    assert_mirrored(blend_state(&s, id).0, constrained(a.p, raw), AnchorKind::Smooth);
    // The existing spine Shift-only path is deliberately unconstrained; Cmd's new rule
    // must not leak into that old branch after the modifier is released.
    pointer(&mut s, PointerKind::Drag, raw, Mods { shift: true, ..Mods::default() });
    near(blend_state(&s, id).0.h_out, raw);
    pointer(&mut s, PointerKind::Drag, raw, shifted);
    let (after_anchor, after_keys, after_mapping) = blend_state(&s, id);
    assert_mirrored(after_anchor, constrained(a.p, raw), AnchorKind::Smooth);
    assert_eq!(after_keys, keys, "handle edits leave the actual key art unchanged");
    assert_eq!(after_mapping, mapping);
    pointer(&mut s, PointerKind::Up, raw, shifted);
    let after = snapshot(&s);
    assert_eq!(after.undo, before.undo + 1);
    assert_eq!(after.selection, before.selection);
    run(&mut s, "edit.undo", json!({}));
    assert_content(&s, &before);
    run(&mut s, "edit.redo", json!({}));
    assert_content(&s, &after);
}

#[test]
fn direct_handle_cmd_held_before_pressing_a_blend_spine_handle_mirrors() {
    let mut s = session();
    let id = blend(&mut s);
    let (a, keys, _) = blend_state(&s, id);
    pointer(&mut s, PointerKind::Down, a.h_out, cmd());
    assert_eq!(s.tool_id(), "directSelection", "a Cmd press on a spine handle is not lent to the Selection tool");
    let q = Point::new(180.0, 160.0);
    pointer(&mut s, PointerKind::Drag, q, cmd());
    pointer(&mut s, PointerKind::Up, q, cmd());
    let (after, after_keys, _) = blend_state(&s, id);
    near(after.p, a.p);
    assert_mirrored(after, q, AnchorKind::Smooth);
    assert_eq!(after_keys, keys, "the key objects did not move");
}

#[test]
fn direct_handle_incoming_drag_mirrors_outgoing_and_release_restores_ordinary_length() {
    let mut s = session();
    let id = curve(&mut s, Point::new(50.0, 100.0));
    let before = snapshot(&s);
    let original = node(&s, id);
    press_handle(&mut s, Point::new(50.0, 100.0));
    let q = Point::new(40.0, 20.0);
    pointer(&mut s, PointerKind::Drag, q, Mods::default());
    handles(anchor(&s, id), q, Point::new(148.0, 164.0), AnchorKind::Smooth);
    pointer(&mut s, PointerKind::Drag, q, cmd());
    handles(anchor(&s, id), q, Point::new(160.0, 180.0), AnchorKind::Smooth);
    pointer(&mut s, PointerKind::Drag, q, Mods::default());
    handles(anchor(&s, id), q, Point::new(148.0, 164.0), AnchorKind::Smooth);
    pointer(&mut s, PointerKind::Drag, q, cmd());
    assert_other_geometry(&s, id, &original);
    pointer(&mut s, PointerKind::Up, q, cmd());
    handles(anchor(&s, id), q, Point::new(160.0, 180.0), AnchorKind::Smooth);
    assert_eq!(s.doc().unwrap().history.undo.len(), before.undo + 1);
    assert_eq!(snapshot(&s).selection, before.selection);
    run(&mut s, "edit.undo", json!({}));
    assert_content(&s, &before);
}

/// `command` with `params` is refused with an error containing `message`, and the document,
/// selection and undo history stay as they were.
fn refused(s: &mut Session, command: &str, params: Value, message: &str) {
    let before = snapshot(s);
    let err = s.execute(command, &params).unwrap_err().to_string();
    assert!(err.contains(message), "{command} {params}: {err}");
    assert_eq!(snapshot(s), before);
}

#[test]
fn path_set_handle_symmetric_mirrors_refuses_bad_values_and_records_no_step_when_in_place() {
    let mut s = session();
    let id = curve(&mut s, Point::new(50.0, 100.0));
    let at = |x: f64, y: f64| json!({"id": id.0, "anchor": 1, "which": "out", "x": x, "y": y});
    for bad in [json!("yes"), json!(1)] {
        let mut p = at(180.0, 160.0);
        p["symmetric"] = bad;
        refused(&mut s, "path.setHandle", p, "`symmetric` must be true or false");
    }
    let mut both = at(180.0, 160.0);
    both["symmetric"] = json!(true);
    both["independent"] = json!(true);
    refused(&mut s, "path.setHandle", both, "`independent` and `symmetric` cannot both be true");

    let undo = s.doc().unwrap().history.undo.len();
    let mut mirror = at(180.0, 160.0);
    mirror["symmetric"] = json!(true);
    run(&mut s, "path.setHandle", mirror.clone());
    handles(anchor(&s, id), Point::new(20.0, 40.0), Point::new(180.0, 160.0), AnchorKind::Smooth);
    assert_eq!(s.doc().unwrap().history.undo.len(), undo + 1);
    let placed = snapshot(&s);
    run(&mut s, "path.setHandle", mirror);
    assert_eq!(snapshot(&s), placed, "both handles already in place record no undo step");
}

#[test]
fn symmetric_leaves_the_other_handle_retracted_at_an_open_end() {
    let mut s = session();
    let id = curve(&mut s, Point::new(50.0, 100.0));
    let first = |s: &Session| node(s, id).path_data().unwrap().subpaths[0].anchors[0];
    let p = first(&s).p;
    run(&mut s, "path.setHandle", json!({"id": id.0, "anchor": 0, "which": "out", "x": 60, "y": 180, "symmetric": true}));
    handles(first(&s), p, Point::new(60.0, 180.0), AnchorKind::Corner);

    let mut s = session();
    let blend_id = blend(&mut s);
    let end = |s: &Session| {
        let n = node(s, blend_id);
        let vectorcraft_doc::NodeKind::Blend { children, spec } = n.kind else { panic!("blend") };
        vectorcraft_doc::live::blend_spine(&children, &spec).unwrap().0.subpaths[0].anchors[0]
    };
    let start = end(&s);
    run(&mut s, "object.blend.spine.moveAnchor", json!({"id": blend_id.0, "anchor": 0, "handle": "out", "x": 60, "y": 60, "symmetric": true}));
    near(end(&s).h_out, Point::new(60.0, 60.0));
    near(end(&s).h_in, start.h_in);
    near(end(&s).h_in, start.p);
}

#[test]
fn spine_and_type_path_handles_refuse_bad_symmetric_values() {
    let mut s = session();
    let id = blend(&mut s);
    let spine = |extra: Value| {
        let mut p = json!({"id": id.0, "anchor": 1, "handle": "out", "x": 180, "y": 160});
        p.as_object_mut().unwrap().extend(extra.as_object().unwrap().clone());
        p
    };
    refused(&mut s, "object.blend.spine.moveAnchor", spine(json!({"symmetric": "yes"})), "`symmetric` must be true or false");
    refused(
        &mut s,
        "object.blend.spine.moveAnchor",
        spine(json!({"symmetric": true, "independent": true})),
        "`independent` and `symmetric` cannot both be true",
    );
    refused(
        &mut s,
        "object.blend.spine.moveAnchor",
        json!({"id": id.0, "anchor": 1, "x": 180, "y": 160, "symmetric": true}),
        "`symmetric` places a handle",
    );

    let text = path_text(&mut s);
    let a = text_anchor(&s, text);
    let at = json!({"id": text.0, "anchor": 1, "which": "out", "x": a.h_out.x, "y": a.h_out.y + 20.0});
    let mut bad = at.clone();
    bad["symmetric"] = json!(0);
    refused(&mut s, "text.setPathHandle", bad, "`symmetric` must be true or false");
    let mut both = at;
    both["symmetric"] = json!(true);
    both["independent"] = json!(true);
    refused(&mut s, "text.setPathHandle", both, "`independent` and `symmetric` cannot both be true");
}

#[test]
fn direct_handle_cmd_that_lends_direct_selection_from_the_pen_does_not_mirror_type_on_a_path() {
    let mut s = session();
    let id = path_text(&mut s);
    let a = text_anchor(&s, id);
    let length = a.h_in.distance(a.p);
    s.select_tool("pen", view()).unwrap();
    pointer(&mut s, PointerKind::Down, a.h_out, cmd());
    assert_eq!(s.tool_id(), "directSelection");
    let q = a.p + craft_geom::Vec2::new(80.0, 60.0);
    pointer(&mut s, PointerKind::Drag, q, cmd());
    let held = text_anchor(&s, id);
    near(held.h_out, q);
    assert!((held.h_in.distance(held.p) - length).abs() < 1e-6, "the other handle keeps its length");
    pointer(&mut s, PointerKind::Drag, q, Mods::default());
    pointer(&mut s, PointerKind::Drag, q, cmd());
    assert_mirrored(text_anchor(&s, id), q, AnchorKind::Smooth);
    pointer(&mut s, PointerKind::Up, q, cmd());
    assert_eq!(s.tool_id(), "pen");
}

/// Turn on Cmd/Ctrl-Drag Scales Both Handles in Proportion.
fn scale_on_cmd(s: &mut Session) {
    run(s, "prefs.set", json!({"key": "cmdDragScalesHandles", "value": true}));
}

/// `a` with each handle's end `factor` of the way from the anchor to where it is.
fn scaled(a: Anchor, factor: f64) -> Anchor {
    Anchor { h_in: a.p + (a.h_in - a.p) * factor, h_out: a.p + (a.h_out - a.p) * factor, ..a }
}

fn assert_scaled(got: Anchor, from: Anchor, factor: f64) {
    near(got.p, from.p);
    let want = scaled(from, factor);
    handles(got, want.h_in, want.h_out, from.kind);
}

/// #13281: with the preference on, a Cmd/Ctrl-drag of either handle keeps the anchor and the
/// tangent and scales both handles by one factor, whatever the pointer's distance from the line and
/// with Shift held too. Letting Cmd/Ctrl go returns to an ordinary drag from the handles as they
/// were, and the whole drag is one undo step.
#[test]
fn cmd_drag_scales_both_handles_with_the_preference_on() {
    let mut s = session();
    assert!(!s.prefs.cmd_drag_scales_handles, "off by default");
    scale_on_cmd(&mut s);
    let id = curve(&mut s, Point::new(50.0, 100.0));
    let (before, from) = (snapshot(&s), anchor(&s, id));
    let original = node(&s, id);
    press_handle(&mut s, from.h_out);
    let q = Point::new(220.0, 130.0);
    pointer(&mut s, PointerKind::Drag, q, cmd());
    assert_scaled(anchor(&s, id), from, 1.5);
    assert_other_geometry(&s, id, &original);
    pointer(&mut s, PointerKind::Drag, q, Mods::default());
    let free = anchor(&s, id);
    near(free.h_out, q);
    assert!((free.h_in.distance(free.p) - 50.0).abs() < 1e-6, "an ordinary drag keeps the other length: {free:?}");
    pointer(&mut s, PointerKind::Drag, q, Mods { shift: true, ..cmd() });
    assert_scaled(anchor(&s, id), from, 1.5);
    pointer(&mut s, PointerKind::Up, q, cmd());
    let committed = snapshot(&s);
    assert_eq!((committed.undo, &committed.selection), (before.undo + 1, &before.selection));
    run(&mut s, "edit.undo", json!({}));
    assert_content(&s, &before);

    // The incoming handle, with Cmd/Ctrl held before the press.
    pointer(&mut s, PointerKind::Down, from.h_in, cmd());
    let q = Point::new(75.0, 60.0);
    pointer(&mut s, PointerKind::Drag, q, cmd());
    pointer(&mut s, PointerKind::Up, q, cmd());
    assert_scaled(anchor(&s, id), from, 0.5);
}

/// Dragged past the anchor, both handles retract; dragged back in the same gesture, they return in
/// proportion.
#[test]
fn a_scaling_drag_past_the_anchor_retracts_both_handles_and_comes_back() {
    let mut s = session();
    scale_on_cmd(&mut s);
    let id = curve(&mut s, Point::new(50.0, 100.0));
    let from = anchor(&s, id);
    press_handle(&mut s, from.h_out);
    pointer(&mut s, PointerKind::Drag, Point::new(60.0, 100.0), cmd());
    assert_scaled(anchor(&s, id), from, 0.0);
    let q = Point::new(140.0, 100.0);
    pointer(&mut s, PointerKind::Drag, q, cmd());
    assert_scaled(anchor(&s, id), from, 0.5);
    pointer(&mut s, PointerKind::Up, q, cmd());
    assert_scaled(anchor(&s, id), from, 0.5);
}

/// Alt keeps its priority, Space still moves the anchor with its handles, and the Cmd/Ctrl that
/// lends Direct Selection from the Pen does not scale.
#[test]
fn a_scaling_drag_yields_to_alt_space_and_a_lent_press() {
    let mut s = session();
    scale_on_cmd(&mut s);
    let id = curve(&mut s, Point::new(50.0, 100.0));
    let from = anchor(&s, id);
    press_handle(&mut s, from.h_out);
    let q = Point::new(140.0, 120.0);
    pointer(&mut s, PointerKind::Drag, q, Mods { alt: true, ..cmd() });
    handles(anchor(&s, id), from.h_in, q, AnchorKind::Corner);
    pointer(&mut s, PointerKind::Drag, q, cmd());
    let d = craft_geom::Vec2::new(30.0, 10.0);
    pointer(&mut s, PointerKind::Drag, q + d, Mods { space: true, ..cmd() });
    let moved = Anchor { p: from.p + d, h_in: from.h_in + d, h_out: from.h_out + d, ..from };
    assert_scaled(anchor(&s, id), moved, 0.5);
    pointer(&mut s, PointerKind::Up, q + d, cmd());

    let mut s = session();
    scale_on_cmd(&mut s);
    let id = curve(&mut s, Point::new(50.0, 100.0));
    s.select_tool("pen", view()).unwrap();
    pointer(&mut s, PointerKind::Down, from.h_out, cmd());
    let q = Point::new(180.0, 160.0);
    pointer(&mut s, PointerKind::Drag, q, cmd());
    handles(anchor(&s, id), Point::new(60.0, 70.0), q, AnchorKind::Smooth);
    pointer(&mut s, PointerKind::Up, q, cmd());
}

#[test]
fn a_scaling_drag_covers_type_on_a_path_in_drawn_space_and_blend_spines() {
    let mut s = session();
    scale_on_cmd(&mut s);
    let id = path_text(&mut s);
    let (from, properties) = (text_anchor(&s, id), text_properties(&s, id));
    press_handle(&mut s, from.h_out);
    let v = from.h_out - from.p;
    // Beside the handle's line on the page: its nearest point is half of the way out.
    let q = from.p + v * 0.5 + craft_geom::Vec2::new(-v.y, v.x) * 0.25;
    pointer(&mut s, PointerKind::Drag, q, cmd());
    pointer(&mut s, PointerKind::Up, q, cmd());
    assert_scaled(text_anchor(&s, id), from, 0.5);
    assert_eq!(text_properties(&s, id), properties);

    let mut s = session();
    scale_on_cmd(&mut s);
    let id = blend(&mut s);
    let (from, keys, _) = blend_state(&s, id);
    press_handle(&mut s, from.h_out);
    let q = Point::new(220.0, 140.0);
    pointer(&mut s, PointerKind::Drag, q, cmd());
    pointer(&mut s, PointerKind::Up, q, cmd());
    let (after, after_keys, _) = blend_state(&s, id);
    assert_scaled(after, from, 1.5);
    assert_eq!(after_keys, keys);
}

/// A selected blend of `keys` squares whose spine, a path of `anchors`, comes from Replace Spine.
fn replaced_spine(s: &mut Session, keys: usize, anchors: Value, closed: bool) -> NodeId {
    let mut ids = Vec::new();
    for i in 0..keys {
        ids.push(run(s, "shape.rectangle", json!({"x": 60 * i, "y": 400, "width": 10, "height": 10}))["id"].clone());
    }
    let id = NodeId(run(s, "object.blend.make", json!({"ids": ids, "steps": 1}))["id"].as_u64().unwrap());
    let path = run(s, "path.create", json!({"anchors": anchors, "closed": closed}))["id"].clone();
    run(s, "select.set", json!({"ids": [id.0, path]}));
    run(s, "object.blend.replaceSpine", json!({}));
    id
}

/// The outline of blend `id`'s spine as it is displayed, and as an edit pins it to the keys.
fn spine_outlines(s: &Session, id: NodeId) -> (craft_geom::SubPath, craft_geom::SubPath) {
    let vectorcraft_doc::NodeKind::Blend { children, spec } = node(s, id).kind else { panic!("blend") };
    let edit = vectorcraft_doc::blend::pin_spine_for_edit(&children, &spec).unwrap();
    (edit.displayed, edit.path.subpaths[0].clone())
}

/// A replacement spine whose first segment is split for the middle key: its second point's incoming
/// handle is 50 pt long as displayed and shorter once the spine is pinned.
fn split_spine(s: &mut Session) -> NodeId {
    let anchors = json!([{"x": 100, "y": 100, "out": [150, 180]}, {"x": 250, "y": 100, "in": [200, 100], "out": [280, 100]}, {"x": 300, "y": 100}]);
    let id = replaced_spine(s, 3, anchors, false);
    let (displayed, pinned) = spine_outlines(s, id);
    handles(displayed.anchors[1], Point::new(200.0, 100.0), Point::new(280.0, 100.0), AnchorKind::Smooth);
    assert_eq!(pinned.anchors.len(), 4);
    assert!(pinned.anchors[2].h_in.x > 226.0, "less than half of the displayed handle: {:?}", pinned.anchors[2]);
    id
}

/// The first edit of a replacement spine can split a segment for a key, which shortens the handles
/// at its ends. The factor is the displayed handle's all the same: half of it shortens both pinned
/// handles to half, and a handle already where it is displayed records no undo step.
#[test]
fn proportional_scales_a_replacement_spine_by_its_displayed_handle() {
    let mut s = session();
    let id = split_spine(&mut s);
    let from = spine_outlines(&s, id).1.anchors[2];
    let to = |x: f64, mode: &str| json!({"id": id.0, "anchor": 1, "handle": "in", "x": x, "y": 100, mode: true});
    let before = snapshot(&s);
    for mode in ["proportional", "link"] {
        run(&mut s, "object.blend.spine.moveAnchor", to(200.0, mode));
        assert_eq!(snapshot(&s), before, "{mode}: already in place");
    }
    run(&mut s, "object.blend.spine.moveAnchor", to(225.0, "proportional"));
    assert_scaled(spine_outlines(&s, id).0.anchors[2], from, 0.5);
    assert_eq!(s.doc().unwrap().history.undo.len(), before.undo + 1);
}

/// The same with Direct Selection: every sample of the drag counts from the displayed handle, and a
/// drop where the drag began records no undo step.
#[test]
fn a_scaling_drag_of_a_replacement_spine_counts_from_its_displayed_handle() {
    let mut s = session();
    scale_on_cmd(&mut s);
    let id = split_spine(&mut s);
    s.select_tool("directSelection", view()).unwrap();
    let (displayed, pinned) = spine_outlines(&s, id);
    let (shown, from) = (displayed.anchors[1], pinned.anchors[2]);
    pointer(&mut s, PointerKind::Down, shown.p, Mods::default());
    pointer(&mut s, PointerKind::Up, shown.p, Mods::default());
    let before = snapshot(&s);
    let half = Point::new(225.0, 130.0);
    press_handle(&mut s, shown.h_in);
    pointer(&mut s, PointerKind::Drag, half, cmd());
    assert_scaled(spine_outlines(&s, id).0.anchors[2], from, 0.5);
    pointer(&mut s, PointerKind::Drag, shown.h_in, cmd());
    pointer(&mut s, PointerKind::Up, shown.h_in, cmd());
    assert_eq!(snapshot(&s), before);

    press_handle(&mut s, shown.h_in);
    pointer(&mut s, PointerKind::Drag, Point::new(210.0, 100.0), cmd());
    pointer(&mut s, PointerKind::Drag, half, cmd());
    pointer(&mut s, PointerKind::Up, half, cmd());
    assert_scaled(spine_outlines(&s, id).0.anchors[2], from, 0.5);
    assert_eq!(s.doc().unwrap().history.undo.len(), before.undo + 1);
}

/// The first edit of a closed replacement spine opens it at its first point, and a copy of that
/// point ends the closing segment: an edit of the point's handles shapes both of its segments.
#[test]
fn a_handle_of_a_closed_replacement_spines_first_point_shapes_both_segments() {
    let anchors = json!([{"x": 200, "y": 100, "in": [140, 100], "out": [240, 100]}, {"x": 300, "y": 300}, {"x": 100, "y": 300}]);
    let ends = |x: f64, side: &str, mode: &str| {
        let mut s = session();
        let id = replaced_spine(&mut s, 2, anchors.clone(), true);
        assert!(spine_outlines(&s, id).0.closed);
        run(&mut s, "object.blend.spine.moveAnchor", json!({"id": id.0, "anchor": 0, "handle": side, "x": x, "y": 100, mode: true}));
        let after = spine_outlines(&s, id).0;
        assert!(!after.closed);
        (after.anchors.first().unwrap().h_out.x, after.anchors.last().unwrap().h_in.x)
    };
    let near = |(out, incoming): (f64, f64), want: (f64, f64)| {
        assert!((out - want.0).abs() < 1e-6 && (incoming - want.1).abs() < 1e-6, "{out} {incoming}, expected {want:?}");
    };
    near(ends(220.0, "out", "proportional"), (220.0, 170.0));
    near(ends(170.0, "in", "independent"), (240.0, 170.0));
    near(ends(230.0, "out", "symmetric"), (230.0, 170.0));
    near(ends(170.0, "in", "link"), (240.0, 170.0));
}

/// The three commands that place a handle: `proportional` records no undo step when both handles
/// are already there, and is refused with a param that places the other handle otherwise, with a
/// value that is not true or false, for an unknown handle side, and for a handle without a length.
#[test]
fn proportional_refuses_what_it_cannot_scale_and_records_no_step_in_place() {
    let with = |base: &Value, extra: Value| {
        let mut p = base.clone();
        p.as_object_mut().unwrap().extend(extra.as_object().unwrap().clone());
        p
    };
    let mut s = session();
    let path = curve(&mut s, Point::new(50.0, 100.0));
    let text = path_text(&mut s);
    let spine = blend(&mut s);
    let end = text_anchor(&s, text).h_out;
    let cases = [
        ("path.setHandle", json!({"id": path.0, "anchor": 1, "which": "out", "x": 180, "y": 100})),
        ("text.setPathHandle", json!({"id": text.0, "anchor": 1, "which": "out", "x": end.x, "y": end.y})),
        ("object.blend.spine.moveAnchor", json!({"id": spine.0, "anchor": 1, "handle": "out", "x": 180, "y": 100})),
    ];
    for (command, there) in &cases {
        let before = snapshot(&s);
        run(&mut s, command, with(there, json!({"proportional": true})));
        assert_eq!(snapshot(&s), before, "{command}: both handles already in place");
        for value in [json!("yes"), Value::Null] {
            refused(&mut s, command, with(there, json!({"proportional": value})), "`proportional` must be true or false");
        }
        for other in ["independent", "symmetric"] {
            let both = with(there, json!({"proportional": true, other: true}));
            refused(&mut s, command, both, &format!("`{other}` and `proportional` cannot both be true"));
        }
        // Far across the handle's line, the nearest point of the line is still an ordinary one.
        refused(&mut s, command, with(there, json!({"proportional": true, "y": 1e12})), "x and y must be finite");
        let side = if there.get("handle").is_some() { "handle" } else { "which" };
        let unknown = with(there, json!({"proportional": true, side: "inn"}));
        let message = if side == "handle" { "handle must be in or out" } else { "`which` must be one of in, out" };
        refused(&mut s, command, unknown, message);
        // The first anchor's incoming handle has no length.
        let none = with(there, json!({"proportional": true, "anchor": 0, side: "in"}));
        refused(&mut s, command, none, "`proportional` scales a handle that has a length");
    }
    for (command, there) in [&cases[0], &cases[2]] {
        let both = with(there, json!({"proportional": true, "link": true}));
        refused(&mut s, command, both, "`link` and `proportional` cannot both be true");
    }
    let point = json!({"id": spine.0, "anchor": 1, "x": 180, "y": 100, "proportional": true});
    refused(&mut s, "object.blend.spine.moveAnchor", point, "`proportional` places a handle");
    let nowhere = json!({"id": path.0, "anchor": 9, "which": "out", "x": 180, "y": 100, "proportional": true});
    refused(&mut s, "path.setHandle", nowhere, "no such anchor");
    let nowhere = json!({"id": spine.0, "anchor": 9, "handle": "out", "x": 180, "y": 100, "proportional": true});
    refused(&mut s, "object.blend.spine.moveAnchor", nowhere, "no such spine point");
}

/// The other handle can go much farther than the point given: one that would take a path or a
/// spine past the canvas is refused, on an object that is not selected too.
#[test]
fn proportional_keeps_an_unselected_object_within_the_canvas() {
    let mut s = session();
    let path = curve(&mut s, Point::new(-1900.0, 100.0));
    let text = path_text(&mut s);
    let spine = blend(&mut s);
    run(&mut s, "object.blend.spine.moveAnchor", json!({"id": spine.0, "anchor": 1, "handle": "in", "x": -1900, "y": 100}));
    run(&mut s, "select.set", json!({"ids": []}));
    // 80 pt to 1,000,000 pt: the point is within the canvas's 4,000,000 pt, and the incoming handle
    // would be 25,000,000 pt long.
    let far = json!({"id": path.0, "anchor": 1, "which": "out", "x": 1_000_100, "y": 100, "proportional": true});
    refused(&mut s, "path.setHandle", far, "coordinate out of range");
    let far = json!({"id": spine.0, "anchor": 1, "handle": "out", "x": 1_000_100, "y": 100, "proportional": true});
    refused(&mut s, "object.blend.spine.moveAnchor", far, "coordinate out of range");
    let a = text_anchor(&s, text);
    let far = a.p + (a.h_out - a.p) * 1e6;
    let far = json!({"id": text.0, "anchor": 1, "which": "out", "x": far.x, "y": far.y, "proportional": true});
    refused(&mut s, "text.setPathHandle", far, "would reach past the canvas");

    // 20 pt inside the left edge of an infinite canvas, which has no drawing area, the longer incoming handle takes the
    // curve past it.
    run(&mut s, "document.setup", json!({"canvas": "infinite"}));
    let limit = s.doc().unwrap().doc.coord_limit();
    let typed = |s: &Session| {
        let vectorcraft_doc::NodeKind::Text(t) = node(s, text).kind else { panic!("text on a path") };
        t
    };
    let left = typed(&s).bounds().unwrap().x0;
    run(&mut s, "object.transform", json!({"ids": [text.0], "matrix": [1, 0, 0, 1, 20.0 - limit - left, 0]}));
    assert!(s.doc().unwrap().selection.objects.is_empty());
    let mut probe = typed(&s);
    assert!(probe.bounds().unwrap().x0 > -limit);
    let a = text_anchor(&s, text);
    let at = a.p + (a.h_out - a.p) * 4.0;
    assert!(probe.scale_path_handles((0, 1), true, at));
    assert!(probe.bounds().unwrap().x0 < -limit);
    let outside = json!({"id": text.0, "anchor": 1, "which": "out", "x": at.x, "y": at.y, "proportional": true});
    refused(&mut s, "text.setPathHandle", outside, "would reach past the canvas");
}

/// At an open end `symmetric` leaves the handle on the side without a segment alone; `proportional`
/// scales it too.
#[test]
fn proportional_scales_both_handles_at_an_open_end() {
    let mut s = session();
    let anchors = json!([{"x": 100, "y": 100, "in": [50, 100], "out": [180, 100]}, {"x": 320, "y": 220}]);
    let id = NodeId(run(&mut s, "path.create", json!({"anchors": anchors}))["id"].as_u64().unwrap());
    let end = |s: &Session| node(s, id).path_data().unwrap().subpaths[0].anchors[0];
    let from = end(&s);
    run(&mut s, "path.setHandle", json!({"id": id.0, "anchor": 0, "which": "out", "x": 140, "y": 100, "proportional": true}));
    assert_scaled(end(&s), from, 0.5);
}

/// `at` moves the anchor with both handles before they scale, in the same undo step.
#[test]
fn proportional_scales_from_where_at_puts_the_anchor() {
    let mut s = session();
    let id = curve(&mut s, Point::new(50.0, 100.0));
    let from = anchor(&s, id);
    let undo = s.doc().unwrap().history.undo.len();
    let p = json!({"id": id.0, "anchor": 1, "which": "in", "x": 85, "y": 130, "at": [110, 120], "proportional": true});
    run(&mut s, "path.setHandle", p);
    let d = craft_geom::Vec2::new(10.0, 20.0);
    let moved = Anchor { p: from.p + d, h_in: from.h_in + d, h_out: from.h_out + d, ..from };
    assert_scaled(anchor(&s, id), moved, 0.5);
    assert_eq!(s.doc().unwrap().history.undo.len(), undo + 1);

    let p = json!({"id": id.0, "anchor": 1, "x": moved.h_out.x, "y": moved.h_out.y, "proportional": true});
    run(&mut s, "path.setHandle", p);
    assert_scaled(anchor(&s, id), moved, 1.0);
}
