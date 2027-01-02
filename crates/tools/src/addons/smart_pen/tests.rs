use super::*;
use crate::testutil::{cx, drawn_smart_guides, paint};
use craft_geom::{PathData, SubPath};
use vectorcraft_doc::{Appearance, Document, Node, Selection};

const NO: Mods = Mods { shift: false, alt: false, cmd: false, ctrl: false, space: false };
const ALT: Mods = Mods { alt: true, ..NO };
const SHIFT: Mods = Mods { shift: true, ..NO };

/// A document with the open path `pts` (selected): the document, the path and the selection.
fn doc(sp: SubPath) -> (Document, NodeId, Selection) {
    let mut d = Document::new(500.0, 500.0);
    let l = d.layers[0].id;
    let id = d.alloc_id();
    d.insert(Some(l), 0, Node::path(id, PathData::single(sp), Appearance::default_art())).unwrap();
    let mut s = Selection::default();
    s.set([id]);
    (d, id, s)
}

fn line() -> SubPath {
    SubPath::polyline(&[Point::new(100.0, 100.0), Point::new(200.0, 100.0)], false)
}

#[test]
fn smart_pen_labels_a_visible_direction_handle() {
    let mut path = line();
    path.anchors[1].h_in = Point::new(180.0, 130.0);
    let (d, _, s) = doc(path);
    let p = paint();
    let c = ToolContext { smart_guides: true, anchor_path_labels: true, ..cx(&d, &s, &p) };
    let mut t = SmartPenTool::default();
    let label = |t: &SmartPenTool, c: &ToolContext| {
        t.overlays(c).iter().any(|o| matches!(o, Overlay::Label { p, text, .. } if *p == Point::new(180.0, 130.0) && text == "handle"))
    };
    t.pointer(&c, &ev(PointerKind::Move, 181.0, 131.0, NO));
    assert!(label(&t, &c));
    assert!(!label(&t, &ToolContext { zoom: 2.0, ..c }));
    assert!(!label(&t, &ToolContext { smart_guides: false, ..cx(&d, &s, &p) }));
    assert!(!label(&t, &ToolContext { anchor_path_labels: false, ..cx(&d, &s, &p) }));
    assert!(!label(&t, &ToolContext { handles_multiple: false, ..cx(&d, &s, &p) }));
    t.hover_ended(&c);
    assert!(!label(&t, &c));
}

/// With Snap to Pixel on, Smart Guides label the anchor that a press takes, not what the whole pixel
/// beside it lines up with.
#[test]
fn a_hover_on_an_anchor_labels_it_with_snap_to_pixel() {
    let (d, _, s) = doc(line());
    let p = paint();
    let c = ToolContext { snap_to_pixel: true, ..cx(&d, &s, &p) };
    let mut t = SmartPenTool::default();
    for kind in [PointerKind::Move, PointerKind::Down] {
        t.pointer(&c, &ev(kind, 201.6, 100.1, NO));
        let guides = drawn_smart_guides(&t, &c);
        assert!(
            matches!(&guides[..], [Overlay::Label { p, text, .. }] if *p == Point::new(200.0, 100.0) && text == "anchor"),
            "{kind:?}: {guides:?}"
        );
    }
}

fn ev(kind: PointerKind, x: f64, y: f64, m: Mods) -> PointerEvent {
    PointerEvent::new(kind, x, y).with_mods(m)
}

/// A context without Smart Guides, so points land where they are pressed.
fn plain<'a>(d: &'a Document, s: &'a Selection, p: &'a crate::PaintDefaults) -> ToolContext<'a> {
    ToolContext { smart_guides: false, snap_to_point: false, ..cx(d, s, p) }
}

/// A click: press and release at (x, y).
fn click(t: &mut SmartPenTool, cx: &ToolContext, x: f64, y: f64, m: Mods) -> Vec<Action> {
    let mut out = t.pointer(cx, &ev(PointerKind::Down, x, y, m));
    out.extend(t.pointer(cx, &ev(PointerKind::Up, x, y, m)));
    out
}

/// A tool drawing on from the last anchor of the selected path.
fn drawing(cx: &ToolContext, end: Point) -> SmartPenTool {
    let mut t = SmartPenTool::default();
    click(&mut t, cx, end.x, end.y, NO);
    assert!(t.active(cx).is_some(), "the end clicked is drawn on from");
    t
}

/// The last preview among `acts`: its command and params.
fn preview(acts: &[Action]) -> (String, Value) {
    match acts.iter().rev().find(|a| matches!(a, Action::Preview(..))) {
        Some(Action::Preview(c, p)) => (c.clone(), p.clone()),
        _ => panic!("no preview in {acts:?}"),
    }
}

#[test]
fn a_click_away_from_paths_starts_a_new_path() {
    let (d, s, p) = (Document::new(500.0, 500.0), Selection::default(), paint());
    let cx = plain(&d, &s, &p);
    let mut t = SmartPenTool::default();
    assert_eq!(t.cursor(&cx, Point::new(50.0, 50.0), NO), Cursor::SmartPen);
    let down = t.pointer(&cx, &ev(PointerKind::Down, 50.0, 50.0, NO));
    assert_eq!(down.first(), Some(&Action::Begin("Smart Pen".into())));
    assert_eq!(preview(&down), ("path.create".into(), json!({"anchors": [{"x": 50.0, "y": 50.0}]})));
    assert_eq!(t.pointer(&cx, &ev(PointerKind::Up, 50.0, 50.0, NO)), vec![Action::Commit]);
    assert!(t.drawing && !t.busy());
}

#[test]
fn clicks_add_straight_or_curved_segments_as_the_option_says() {
    let (d, _, s) = doc(line());
    let p = paint();
    let cx = plain(&d, &s, &p);
    let mut t = drawing(&cx, Point::new(200.0, 100.0));
    assert_eq!(t.cursor(&cx, Point::new(300.0, 200.0), NO), Cursor::PenDrawing);
    let acts = click(&mut t, &cx, 300.0, 200.0, NO);
    assert_eq!(acts.first(), Some(&Action::Begin("Smart Pen".into())));
    let (c, params) = preview(&acts);
    assert_eq!((c.as_str(), params["segment"].as_str(), params["x"].as_f64()), ("addon.pen.append", Some("straight"), Some(300.0)));
    assert!(params.get("in").is_none(), "a click gives the anchor no handles");
    assert_eq!(acts.last(), Some(&Action::Commit));
    t.set_option("next", &json!("curved"));
    assert_eq!(t.options(), json!({"next": "curved"}));
    let (_, params) = preview(&click(&mut t, &cx, 300.0, 200.0, NO));
    assert_eq!(params["segment"], json!("curved"));
    t.set_option("next", &json!("wavy"));
    assert_eq!(t.options(), json!({"next": "curved"}), "an unknown value changes nothing");
}

#[test]
fn a_drag_makes_a_smooth_point_and_alt_breaks_the_outgoing_handle() {
    let (d, _, s) = doc(line());
    let p = paint();
    let cx = plain(&d, &s, &p);
    let mut t = drawing(&cx, Point::new(200.0, 100.0));
    t.pointer(&cx, &ev(PointerKind::Down, 300.0, 200.0, NO));
    // Inside the drag threshold nothing happens yet.
    assert!(t.pointer(&cx, &ev(PointerKind::Drag, 301.0, 200.0, NO)).is_empty());
    let acts = t.pointer(&cx, &ev(PointerKind::Drag, 340.0, 210.0, NO));
    let (c, params) = preview(&acts);
    assert_eq!(c, "addon.pen.append");
    assert_eq!((params["out"].clone(), params["in"].clone()), (json!([340.0, 210.0]), json!([260.0, 190.0])));
    assert!(params.get("segment").is_none(), "a drag shapes the segment with its handles");
    // Alt: the incoming handle stays, only the outgoing one follows.
    let acts = t.pointer(&cx, &ev(PointerKind::Drag, 300.0, 250.0, ALT));
    let (_, params) = preview(&acts);
    assert_eq!((params["out"].clone(), params["in"].clone()), (json!([300.0, 250.0]), json!([260.0, 190.0])));
    // Shift: the handle in 45° steps.
    let acts = t.pointer(&cx, &ev(PointerKind::Drag, 340.0, 205.0, SHIFT));
    let (_, params) = preview(&acts);
    let out = params["out"].as_array().unwrap();
    assert!((out[1].as_f64().unwrap() - 200.0).abs() < 1e-9, "{out:?}");
    // Space moves the anchor with the pointer.
    let acts = t.pointer(&cx, &ev(PointerKind::Drag, 350.0, 215.0, Mods { space: true, ..NO }));
    let (_, params) = preview(&acts);
    assert_eq!((params["x"].as_f64(), params["y"].as_f64()), (Some(310.0), Some(210.0)));
    assert_eq!(t.pointer(&cx, &ev(PointerKind::Up, 350.0, 215.0, NO)), vec![Action::Commit]);
}

/// Cmd/Ctrl pressed during the drag keeps the incoming handle, and only the length of the outgoing
/// one follows the pointer, down to none on the incoming side.
#[test]
fn cmd_pressed_mid_drag_changes_the_length_of_the_outgoing_handle_alone() {
    let (d, _, s) = doc(line());
    let p = paint();
    let cx = plain(&d, &s, &p);
    let mut t = drawing(&cx, Point::new(200.0, 100.0));
    let cmd = Mods { cmd: true, ..NO };
    t.pointer(&cx, &ev(PointerKind::Down, 300.0, 200.0, NO));
    let mut handles = |x: f64, y: f64, m: Mods| {
        let (_, params) = preview(&t.pointer(&cx, &ev(PointerKind::Drag, x, y, m)));
        (params["in"].clone(), params["out"].clone())
    };
    assert_eq!(handles(340.0, 200.0, NO), (json!([260.0, 200.0]), json!([340.0, 200.0])));
    assert_eq!(handles(380.0, 230.0, cmd), (json!([260.0, 200.0]), json!([380.0, 200.0])));
    assert_eq!(handles(280.0, 230.0, cmd), (json!([260.0, 200.0]), json!([300.0, 200.0])));
    assert_eq!(handles(300.0, 230.0, NO), (json!([300.0, 170.0]), json!([300.0, 230.0])));
}

/// Cmd/Ctrl let go and pressed again with no drag in between keeps the handles shaped by then.
#[test]
fn cmd_pressed_again_between_two_drags_keeps_the_incoming_handle() {
    let (d, _, s) = doc(line());
    let p = paint();
    let cx = plain(&d, &s, &p);
    let mut t = drawing(&cx, Point::new(200.0, 100.0));
    let cmd = Mods { cmd: true, ..NO };
    t.pointer(&cx, &ev(PointerKind::Down, 300.0, 200.0, NO));
    let (_, params) = preview(&t.pointer(&cx, &ev(PointerKind::Drag, 320.0, 200.0, cmd)));
    assert_eq!(params["in"], json!([280.0, 200.0]), "no handle was out: mirrored");
    t.pointer_cmd_released();
    let (_, params) = preview(&t.pointer(&cx, &ev(PointerKind::Drag, 360.0, 200.0, cmd)));
    assert_eq!((params["in"].clone(), params["out"].clone()), (json!([280.0, 200.0]), json!([360.0, 200.0])));
}

/// Alt pressed and let go while Cmd/Ctrl stays down is no new press of Cmd/Ctrl: the handles that
/// mirrored each other because none was out go on doing so.
#[test]
fn alt_let_go_while_cmd_stays_down_keeps_the_handles_mirrored() {
    let (d, _, s) = doc(line());
    let p = paint();
    let cx = plain(&d, &s, &p);
    let mut t = drawing(&cx, Point::new(200.0, 100.0));
    let cmd = Mods { cmd: true, ..NO };
    t.pointer(&cx, &ev(PointerKind::Down, 300.0, 200.0, NO));
    let mut handles = |x: f64, y: f64, m: Mods| {
        let (_, params) = preview(&t.pointer(&cx, &ev(PointerKind::Drag, x, y, m)));
        (params["in"].clone(), params["out"].clone())
    };
    assert_eq!(handles(320.0, 200.0, cmd), (json!([280.0, 200.0]), json!([320.0, 200.0])));
    assert_eq!(handles(300.0, 240.0, Mods { alt: true, ..cmd }), (json!([280.0, 200.0]), json!([300.0, 240.0])));
    assert_eq!(handles(300.0, 260.0, cmd), (json!([300.0, 140.0]), json!([300.0, 260.0])), "still mirrored");
}

#[test]
fn tab_switches_the_segment_being_placed_and_the_last_one_drawn() {
    let (d, id, s) = doc(line());
    let p = paint();
    let cx = plain(&d, &s, &p);
    let mut t = drawing(&cx, Point::new(200.0, 100.0));
    assert!(t.claims_key(&cx, ToolKey::Tab));
    t.pointer(&cx, &ev(PointerKind::Down, 300.0, 200.0, NO));
    t.pointer(&cx, &ev(PointerKind::Drag, 340.0, 210.0, NO));
    for want in ["straight", "curved", "straight"] {
        let acts = t.key(&cx, ToolKey::Tab, NO);
        assert_eq!(preview(&acts).1["segment"], json!(want));
    }
    assert_eq!(t.pointer(&cx, &ev(PointerKind::Up, 340.0, 210.0, NO)), vec![Action::Commit]);
    // Between anchors, Tab switches the last segment drawn: the line here becomes curved.
    assert_eq!(
        t.key(&cx, ToolKey::Tab, NO),
        vec![Action::Exec("addon.pen.segment".into(), json!({"id": id.0, "subpath": 0, "segment": 0, "curved": true}))]
    );
    // Not drawing, Tab is not the tool's.
    let mut idle = SmartPenTool::default();
    assert!(!idle.claims_key(&cx, ToolKey::Tab) && idle.key(&cx, ToolKey::Tab, NO).is_empty());
}

#[test]
fn a_press_on_the_first_anchor_closes_the_path() {
    let (d, id, s) = doc(SubPath::polyline(&[Point::new(100.0, 100.0), Point::new(200.0, 100.0), Point::new(200.0, 200.0)], false));
    let p = paint();
    let cx = plain(&d, &s, &p);
    let mut t = drawing(&cx, Point::new(200.0, 200.0));
    assert_eq!(t.cursor(&cx, Point::new(101.0, 100.0), NO), Cursor::PenClose);
    let down = t.pointer(&cx, &ev(PointerKind::Down, 101.0, 100.0, NO));
    assert_eq!(
        down,
        vec![Action::Begin("Close Path".into()), Action::Preview("addon.pen.close".into(), json!({"id": id.0, "subpath": 0, "segment": "straight"}))]
    );
    // A drag shapes the closing curve.
    let (c, params) = preview(&t.pointer(&cx, &ev(PointerKind::Drag, 130.0, 100.0, NO)));
    assert_eq!((c.as_str(), params["in"].clone()), ("path.close", json!([70.0, 100.0])));
    // Alt pressed mid-drag makes the anchor a corner and keeps its outgoing handle where it was.
    let (_, params) = preview(&t.pointer(&cx, &ev(PointerKind::Drag, 130.0, 120.0, ALT)));
    assert_eq!(
        (params["in"].clone(), params["out"].clone(), params["independent"].clone()),
        (json!([70.0, 80.0]), json!([100.0, 100.0]), json!(true))
    );
    assert_eq!(t.pointer(&cx, &ev(PointerKind::Up, 130.0, 120.0, ALT)), vec![Action::Commit]);
    assert!(!t.drawing, "the path is finished");
}

#[test]
fn point_edits_without_switching_tools() {
    let (d, id, s) = doc(SubPath::polyline(&[Point::new(100.0, 100.0), Point::new(200.0, 100.0), Point::new(300.0, 100.0)], false));
    let p = paint();
    let cx = plain(&d, &s, &p);
    let mut t = SmartPenTool::default();
    let select = |mode: &str| Action::Exec("select.anchors".into(), json!({"id": id.0, "anchors": [[0, 1]], "mode": mode}));
    assert_eq!(t.cursor(&cx, Point::new(200.0, 100.0), NO), Cursor::DirectAnchorSelected);
    assert_eq!(t.cursor(&cx, Point::new(200.0, 100.0), ALT), Cursor::PenDelete);
    // A click selects the point (an inner one: nothing is drawn on from it); Shift toggles it.
    assert_eq!(click(&mut t, &cx, 200.0, 100.0, NO), vec![select("set")]);
    assert!(!t.drawing);
    assert_eq!(click(&mut t, &cx, 200.0, 100.0, SHIFT), vec![select("toggle")]);
    // Alt-click removes it keeping the shape; Shift+Alt-click deletes it plainly.
    let remove = |plain: bool| vec![Action::Exec("addon.pen.removePoint".into(), json!({"id": id.0, "subpath": 0, "anchor": 1, "plain": plain}))];
    assert_eq!(click(&mut t, &cx, 200.0, 100.0, ALT), remove(false));
    assert_eq!(click(&mut t, &cx, 200.0, 100.0, Mods { shift: true, ..ALT }), remove(true));
    // A drag moves it (Shift: 45° steps from where it was).
    t.pointer(&cx, &ev(PointerKind::Down, 200.0, 100.0, NO));
    let acts = t.pointer(&cx, &ev(PointerKind::Drag, 230.0, 104.0, SHIFT));
    assert_eq!(acts.first(), Some(&Action::Begin("Move Anchor Point".into())));
    let (c, params) = preview(&acts);
    assert_eq!((c.as_str(), params["anchor"].as_u64(), params["y"].as_f64()), ("path.moveAnchor", Some(1), Some(100.0)));
    assert!((params["x"].as_f64().unwrap() - 230.0).abs() < 0.5, "{params}");
    assert_eq!(t.pointer(&cx, &ev(PointerKind::Up, 230.0, 104.0, NO)), vec![Action::Commit]);
    // Alt-drag pulls out the outgoing handle.
    t.pointer(&cx, &ev(PointerKind::Down, 200.0, 100.0, ALT));
    let acts = t.pointer(&cx, &ev(PointerKind::Drag, 220.0, 120.0, ALT));
    assert_eq!(acts.first(), Some(&Action::Begin("Move Direction Handle".into())));
    assert_eq!(preview(&acts), ("path.setHandle".into(), json!({"id": id.0, "subpath": 0, "anchor": 1, "which": "out", "x": 220.0, "y": 120.0})));
    t.pointer(&cx, &ev(PointerKind::Up, 220.0, 120.0, ALT));
    // A double-click toggles smooth and corner.
    assert_eq!(
        t.pointer(&cx, &ev(PointerKind::DoubleClick, 200.0, 100.0, NO)),
        vec![Action::Exec("addon.pen.togglePoint".into(), json!({"id": id.0, "subpath": 0, "anchor": 1}))]
    );
    // A click on the first anchor of the open path draws on from it, the path reversed.
    let acts = click(&mut t, &cx, 100.0, 100.0, NO);
    assert_eq!(acts.get(1), Some(&Action::Exec("path.reverse".into(), json!({"ids": [id.0], "subpath": 0}))));
    assert_eq!(acts.last(), Some(&Action::Exec("select.anchors".into(), json!({"id": id.0, "anchors": [[0, 2]], "mode": "set"}))));
    assert!(t.drawing);
}

#[test]
fn handles_drag_and_keep_their_angle_with_alt() {
    let sp = SubPath::new(
        vec![
            Anchor::corner(Point::new(100.0, 100.0)),
            Anchor::smooth(Point::new(200.0, 100.0), Point::new(240.0, 100.0)),
            Anchor::corner(Point::new(300.0, 200.0)),
        ],
        false,
    );
    let (d, id, mut s) = doc(sp);
    s.anchors.insert(id, [(0, 1)].into_iter().collect());
    let p = paint();
    let cx = plain(&d, &s, &p);
    let mut t = SmartPenTool::default();
    assert_eq!(t.cursor(&cx, Point::new(240.0, 100.0), NO), Cursor::AnchorPoint);
    assert!(t.pointer(&cx, &ev(PointerKind::Down, 240.0, 100.0, NO)).is_empty());
    let acts = t.pointer(&cx, &ev(PointerKind::Drag, 250.0, 130.0, ALT));
    assert_eq!(acts.first(), Some(&Action::Begin("Move Direction Handle".into())));
    // Alt keeps the handle's direction: only its length follows the pointer.
    assert_eq!(preview(&acts), ("path.setHandle".into(), json!({"id": id.0, "subpath": 0, "anchor": 1, "which": "out", "x": 250.0, "y": 100.0})));
    assert_eq!(t.pointer(&cx, &ev(PointerKind::Up, 250.0, 130.0, NO)), vec![Action::Commit]);
    // A click without a drag changes nothing; a double-click toggles its point.
    assert!(click(&mut t, &cx, 160.0, 100.0, NO).is_empty());
    assert_eq!(
        t.pointer(&cx, &ev(PointerKind::DoubleClick, 160.0, 100.0, NO)),
        vec![Action::Exec("addon.pen.togglePoint".into(), json!({"id": id.0, "subpath": 0, "anchor": 1}))]
    );
}

#[test]
fn segments_reshape_by_dragging_and_alt_click_adds_a_point() {
    let (d, id, s) = doc(line());
    let p = paint();
    let cx = plain(&d, &s, &p);
    let mut t = SmartPenTool::default();
    assert_eq!(t.cursor(&cx, Point::new(150.0, 100.0), NO), Cursor::ReshapeSegment);
    assert_eq!(t.cursor(&cx, Point::new(150.0, 100.0), ALT), Cursor::PenAdd);
    assert!(t.pointer(&cx, &ev(PointerKind::Down, 150.0, 100.0, NO)).is_empty());
    for (m, mode) in [(NO, "free"), (ALT, "keepAngles"), (SHIFT, "symmetric")] {
        let acts = t.pointer(&cx, &ev(PointerKind::Drag, 150.0, 130.0, m));
        let (c, params) = preview(&acts);
        assert_eq!(
            (c.as_str(), params["mode"].as_str(), params["dy"].as_f64(), params["segment"].as_u64()),
            ("addon.pen.reshape", Some(mode), Some(30.0), Some(0))
        );
        assert!((params["t"].as_f64().unwrap() - 0.5).abs() < 1e-6);
    }
    assert_eq!(t.pointer(&cx, &ev(PointerKind::Up, 150.0, 130.0, NO)), vec![Action::Commit]);
    let acts = click(&mut t, &cx, 125.0, 100.0, ALT);
    let [Action::Exec(c, params)] = acts.as_slice() else { panic!("{acts:?}") };
    assert_eq!((c.as_str(), params["id"].as_u64(), params["segment"].as_u64()), ("path.insertAnchor", Some(id.0), Some(0)));
    assert!(click(&mut t, &cx, 150.0, 100.0, NO).is_empty(), "a click on a selected path's segment does nothing");
    // A click on a path that isn't selected selects it.
    let none = Selection::default();
    let cx = plain(&d, &none, &p);
    assert_eq!(click(&mut t, &cx, 150.0, 100.0, NO), vec![Action::Exec("select.set".into(), json!({"ids": [id.0]}))]);
}

#[test]
fn ends_of_other_open_paths_continue_or_join() {
    let (mut d, id, s) = doc(line());
    let l = d.layers[0].id;
    let other = d.alloc_id();
    let sp = SubPath::polyline(&[Point::new(100.0, 300.0), Point::new(200.0, 300.0)], false);
    d.insert(Some(l), 1, Node::path(other, PathData::single(sp), Appearance::default_art())).unwrap();
    let p = paint();
    // Not drawing, nothing selected: a click on an end draws on from it.
    let none = Selection::default();
    let cx = plain(&d, &none, &p);
    let mut t = SmartPenTool::default();
    assert_eq!(t.cursor(&cx, Point::new(200.0, 300.0), NO), Cursor::PenContinue);
    assert_eq!(click(&mut t, &cx, 200.0, 300.0, NO), vec![Action::Exec("select.set".into(), json!({"ids": [other.0]}))]);
    assert!(t.drawing);
    // Drawing the selected path, a press on the other's end joins the two.
    let cx = plain(&d, &s, &p);
    let mut t = drawing(&cx, Point::new(200.0, 100.0));
    assert_eq!(t.cursor(&cx, Point::new(100.0, 300.0), NO), Cursor::PenJoin);
    assert_eq!(
        t.pointer(&cx, &ev(PointerKind::Down, 100.0, 300.0, NO)),
        vec![Action::Exec("path.join".into(), json!({"ids": [id.0, other.0], "ends": ["last", "first"], "subpaths": [0, 0], "drawing": true}))]
    );
    assert!(!t.drawing);
}

#[test]
fn the_rubber_band_shows_the_next_segment_and_ending_the_path() {
    let (d, _, s) = doc(line());
    let p = paint();
    let cx = plain(&d, &s, &p);
    let mut t = drawing(&cx, Point::new(200.0, 100.0));
    t.pointer(&cx, &ev(PointerKind::Move, 300.0, 200.0, NO));
    assert!(t.overlays(&cx).iter().any(|o| matches!(o, Overlay::Path { .. })));
    // Curved, the band leaves the last anchor along the straight segment before it.
    t.set_option("next", &json!("curved"));
    let band = t.overlays(&cx).into_iter().find_map(|o| if let Overlay::Path { path, .. } = o { Some(path) } else { None }).unwrap();
    assert!(
        band.elements().iter().any(|e| matches!(e, craft_geom::PathEl::CurveTo(p1, ..) if (p1.y - 100.0).abs() < 1e-9 && p1.x > 200.0)),
        "{band:?}"
    );
    assert!(t.key(&cx, ToolKey::Escape, NO).is_empty());
    assert!(t.active(&cx).is_none());
    assert!(t.overlays(&cx).is_empty());
}

#[test]
fn rubber_band_matches_the_last_segment_of_the_extended_path() {
    let points = [Point::new(10.0, 20.0), Point::new(40.0, 70.0), Point::new(100.0, 100.0), Point::new(200.0, 100.0)];
    let straight = SubPath::polyline(&points, false);
    let mut curved_back = straight.clone();
    curved_back.anchors.get_mut(2).unwrap().h_out = Point::new(150.0, 140.0);
    let mut handled = curved_back.clone();
    handled.anchors.get_mut(3).unwrap().h_in = Point::new(170.0, 120.0);
    let h = Point::new(220.0, 200.0);
    for sp in [SubPath::polyline(&points[..1], false), straight, curved_back, handled] {
        for curved in [false, true] {
            let t = SmartPenTool { curved, ..Default::default() };
            let mut extended = sp.clone();
            extended.anchors.push(Anchor::corner(h));
            let prev = extended.anchors.len() - 2;
            if curved {
                leave_handle(&mut extended, prev, true, SMOOTH_RATIO);
            } else {
                straighten_segment(&mut extended, prev);
            }
            let tail = extended.anchors.get_range(prev..).unwrap();
            let mut expected = BezPath::new();
            SubPath::new(tail, false).to_bezpath_into(&mut expected);
            assert_eq!(t.rubber_band(&sp, h), Some(expected));
        }
    }
}

/// The next segment's label stays right of and below the pointer in a view turned with Rotate View,
/// also where the grid moves the segment's end away from the pointer.
#[test]
fn the_measurement_label_stays_beside_the_pointer_in_a_turned_view() {
    let (d, _, s) = doc(line());
    let p = paint();
    let to = Point::new(300.0, 160.0);
    for snap_to_grid in [false, true] {
        let c = ToolContext { snap_to_grid, ..plain(&d, &s, &p) };
        crate::testutil::check_label_beside_point("smartPen", &c, |c| {
            let mut t = drawing(&plain(&d, &s, &p), Point::new(200.0, 100.0));
            t.pointer(c, &ev(PointerKind::Move, to.x, to.y, NO));
            (Box::new(t), to)
        });
    }
}

/// With Enable Rubber Band for the Pen off, the preview segment is hidden but Measurement Labels
/// still shows the readout from the last anchor to the pointer.
#[test]
fn the_measurement_label_shows_with_the_rubber_band_off() {
    let (d, _, s) = doc(line());
    let p = paint();
    let on = plain(&d, &s, &p);
    let off = ToolContext { pen_rubber_band: false, ..plain(&d, &s, &p) };
    let (from, to) = (Point::new(200.0, 100.0), Point::new(300.0, 160.0));
    let measure =
        |o: &[Overlay]| o.iter().filter_map(|o| if let Overlay::Measure { text, .. } = o { Some(text.clone()) } else { None }).collect::<Vec<_>>();
    let band = |o: &[Overlay]| o.iter().any(|o| matches!(o, Overlay::Path { .. }));
    let mut t = drawing(&off, from);
    t.pointer(&off, &ev(PointerKind::Move, to.x, to.y, NO));
    let o = t.overlays(&off);
    assert_eq!(measure(&o), vec![off.segment_measure_label(from, to)], "{o:?}");
    assert!(!band(&o), "{o:?}");
    let o = t.overlays(&on);
    assert_eq!(measure(&o), vec![on.segment_measure_label(from, to)], "{o:?}");
    assert!(band(&o), "{o:?}");
    for rubber in [true, false] {
        let quiet = ToolContext { pen_rubber_band: rubber, measurement_labels: false, ..plain(&d, &s, &p) };
        assert!(measure(&t.overlays(&quiet)).is_empty());
    }
    // Hovering exactly on the last anchor measures no segment.
    t.pointer(&off, &ev(PointerKind::Move, from.x, from.y, NO));
    assert!(measure(&t.overlays(&off)).is_empty());
}

/// The path that the hover outline names with the pointer at `at` and `m` held.
fn named(t: &mut SmartPenTool, c: &ToolContext, at: Point, m: Mods) -> Option<NodeId> {
    assert_eq!(t.pointer(c, &ev(PointerKind::Move, at.x, at.y, m)), []);
    t.hover_object(c, at, m).map(|h| h.id)
}

/// An Alt-press beside a path starts a marquee, so nothing is outlined there. While a path is drawn, it
/// places a point that snaps to the other path.
#[test]
fn alt_outlines_a_snapped_path_only_while_drawing() {
    let corners = [(300.0, 300.0), (400.0, 300.0), (400.0, 400.0), (300.0, 400.0)].map(Point::from);
    let (mut d, square, _) = doc(SubPath::polyline(&corners, true));
    let (layer, drawn) = (d.layers[0].id, d.alloc_id());
    d.insert(Some(layer), 0, Node::path(drawn, PathData::single(line()), Appearance::default_art())).unwrap();
    let (none, mut s, p) = (Selection::default(), Selection::default(), paint());
    s.set([drawn]);
    // Out of reach of a click on the edge, within reach of the snap.
    let beside = Point::new(330.0, 296.5);
    let c = cx(&d, &none, &p);
    let mut t = SmartPenTool::default();
    assert_eq!(t.hit(&c, beside), Hit::Nothing);
    assert_eq!(named(&mut t, &c, beside, NO), Some(square));
    assert_eq!(named(&mut t, &c, beside, ALT), None);
    let c = cx(&d, &s, &p);
    let mut t = drawing(&c, Point::new(200.0, 100.0));
    assert_eq!(named(&mut t, &c, beside, ALT), Some(square));
}

/// A plain click on an end of the selected open path draws on from it, so the path is outlined there. Alt
/// removes the point and Shift selects it, and a middle point or the end being drawn from continues nothing.
#[test]
fn a_selected_open_end_that_a_click_continues_is_outlined() {
    let points = [(100.0, 100.0), (150.0, 140.0), (200.0, 100.0)].map(Point::from);
    let (d, id, s) = doc(SubPath::polyline(&points, false));
    let p = paint();
    let c = cx(&d, &s, &p);
    let mut t = SmartPenTool::default();
    for (at, m, want) in
        [(points[0], NO, Some(id)), (points[2], NO, Some(id)), (points[2], ALT, None), (points[2], SHIFT, None), (points[1], NO, None)]
    {
        assert_eq!(named(&mut t, &c, at, m), want, "at {at:?} with {m:?}");
    }
    let mut t = drawing(&c, points[2]);
    assert_eq!(named(&mut t, &c, points[2], NO), None, "the end drawn from");
}

#[test]
fn an_alt_drag_away_from_paths_selects_the_points_inside_a_marquee() {
    let (d, id, s) = doc(SubPath::polyline(&[Point::new(100.0, 100.0), Point::new(200.0, 100.0), Point::new(300.0, 100.0)], false));
    let p = paint();
    let cx = plain(&d, &s, &p);
    let mut t = SmartPenTool::default();
    assert!(t.pointer(&cx, &ev(PointerKind::Down, 50.0, 50.0, ALT)).is_empty());
    assert!(t.busy());
    t.pointer(&cx, &ev(PointerKind::Drag, 250.0, 150.0, ALT));
    assert_eq!(t.overlays(&cx).last(), Some(&Overlay::Marquee(Rect::from_points(Point::new(50.0, 50.0), Point::new(250.0, 150.0)))));
    let acts = t.pointer(&cx, &ev(PointerKind::Up, 250.0, 150.0, ALT));
    assert_eq!(acts, [Action::Exec("select.anchorsMany".into(), json!({"items": [{"id": id.0, "anchors": [[0, 0], [0, 1]]}], "mode": "set"}))]);
    assert!(!t.busy(), "the marquee is over");
    // A click is no marquee; Shift toggles the points inside it.
    assert!(click(&mut t, &cx, 50.0, 50.0, ALT).is_empty());
    t.pointer(&cx, &ev(PointerKind::Down, 280.0, 50.0, Mods { shift: true, ..ALT }));
    t.pointer(&cx, &ev(PointerKind::Drag, 320.0, 150.0, Mods { shift: true, ..ALT }));
    let acts = t.pointer(&cx, &ev(PointerKind::Up, 320.0, 150.0, Mods { shift: true, ..ALT }));
    assert_eq!(acts, [Action::Exec("select.anchorsMany".into(), json!({"items": [{"id": id.0, "anchors": [[0, 2]]}], "mode": "toggle"}))]);
}

/// The marquee takes the points of a turned blend key where the blend draws them, not where they
/// are stored.
#[test]
fn a_marquee_selects_the_points_of_a_turned_blend_key_where_they_are_drawn() {
    let (d, _, rows, _) = crate::testutil::doc_with_turned_rows(1);
    let (s, p) = (Selection::default(), paint());
    let cx = plain(&d, &s, &p);
    let marquee = |from: Point, to: Point| {
        let mut t = SmartPenTool::default();
        t.pointer(&cx, &ev(PointerKind::Down, from.x, from.y, ALT));
        t.pointer(&cx, &ev(PointerKind::Drag, to.x, to.y, ALT));
        t.pointer(&cx, &ev(PointerKind::Up, to.x, to.y, ALT))
    };
    // The path's right end, stored at (130, 90), is drawn at (110, 130).
    let drawn = marquee(Point::new(60.0, 125.0), Point::new(140.0, 135.0));
    assert_eq!(drawn, [Action::Exec("select.anchorsMany".into(), json!({"items": [{"id": rows[0].0, "anchors": [[0, 1]]}], "mode": "set"}))]);
    let stored = marquee(Point::new(125.0, 60.0), Point::new(135.0, 95.0));
    assert_eq!(stored, [Action::Exec("select.none".into(), json!({}))]);
}
