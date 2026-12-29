//! Puppet Warp: turning the art around a pin (`object.puppetWarp {angles}`) and the tool's pins.

use craft_geom::{Point, Rect, Vec2};
use serde_json::{Value, json};
use vectorcraft_doc::{Appearance, Node, NodeKind};
use vectorcraft_tools::{Mods, PointerEvent, PointerKind};

use crate::*;

fn session() -> Session {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 800, "height": 600})).unwrap();
    s
}

fn rect(s: &mut Session, x: f64, y: f64, w: f64, h: f64) -> NodeId {
    let r = s.execute("shape.rectangle", &json!({"x": x, "y": y, "width": w, "height": h})).unwrap();
    NodeId(r["id"].as_u64().unwrap())
}

fn bounds(s: &Session, id: NodeId) -> Rect {
    s.doc().unwrap().doc.node(id).unwrap().geometric_bounds().unwrap()
}

#[test]
fn a_pin_with_an_angle_turns_the_art_around_it() {
    let mut s = session();
    let a = rect(&mut s, 100.0, 100.0, 200.0, 100.0);
    // One pin at the centre, held at a quarter turn: the 200 × 100 rectangle stands up.
    s.execute("object.puppetWarp", &json!({"id": a.0, "pins": [[200, 150]], "moved": [[200, 150]], "angles": [90]})).unwrap();
    let b = bounds(&s, a);
    assert!((b.width() - 100.0).abs() < 4.0 && (b.height() - 200.0).abs() < 4.0, "{b:?}");
    assert!(b.center().distance(Point::new(200.0, 150.0)) < 2.0, "{b:?}");
    // null leaves a pin free; the list must be as long as the pins.
    s.execute("edit.undo", &json!({})).unwrap();
    s.execute("object.puppetWarp", &json!({"id": a.0, "pins": [[200, 150]], "moved": [[210, 150]], "angles": [null]})).unwrap();
    assert!((bounds(&s, a).x0 - 110.0).abs() < 0.5, "a free single pin only moves the art");
    for bad in [json!([90, 0]), json!("90"), json!({})] {
        assert!(s.execute("object.puppetWarp", &json!({"id": a.0, "pins": [[200, 150]], "moved": [[200, 150]], "angles": bad})).is_err(), "{bad}");
    }
}

#[test]
fn alt_drag_with_the_tool_turns_the_art_in_one_undo_step() {
    let mut s = session();
    let a = rect(&mut s, 100.0, 100.0, 200.0, 100.0);
    s.execute("select.set", &json!({"ids": [a.0]})).unwrap();
    let v = ViewInfo::default();
    s.select_tool("puppetWarp", v).unwrap();
    s.set_tool_option("selectAllPins", &json!(false));
    // Select the pin in the middle, then Alt-drag about a quarter turn around it, 20 pt out.
    s.pointer(&PointerEvent::new(PointerKind::Down, 200.0, 150.0), v).unwrap();
    s.pointer(&PointerEvent::new(PointerKind::Up, 200.0, 150.0), v).unwrap();
    let n = s.doc().unwrap().history.undo.len();
    let alt = Mods { alt: true, ..Default::default() };
    for (k, x, y) in
        [(PointerKind::Down, 220.0, 150.0), (PointerKind::Drag, 214.0, 164.0), (PointerKind::Drag, 200.0, 170.0), (PointerKind::Up, 200.0, 170.0)]
    {
        s.pointer(&PointerEvent::new(k, x, y).with_mods(alt), v).unwrap();
    }
    assert_eq!(s.doc().unwrap().history.undo.len(), n + 1);
    let (cmd, p) = s.journal.last().unwrap();
    assert_eq!(cmd, "object.puppetWarp");
    // The turn is the angle the pointer swept around the pin.
    let i = p["angles"].as_array().unwrap().iter().position(|a| a.is_number()).unwrap();
    let (cx, cy) = (p["moved"][i][0].as_f64().unwrap(), p["moved"][i][1].as_f64().unwrap());
    let swept = ((170.0 - cy).atan2(200.0 - cx) - (150.0 - cy).atan2(220.0 - cx)).to_degrees();
    assert!((p["angles"][i].as_f64().unwrap() - swept).abs() < 1e-6 && swept > 60.0, "{p}");
    let b = bounds(&s, a);
    assert!(b.height() > 110.0, "the art turned: {b:?}");
}

// ---------- the pins' session (M8.6) ----------

fn pins(s: &mut Session) -> Value {
    s.execute("object.puppetWarp.pins", &json!({})).unwrap()
}

fn anchors(s: &Session, id: NodeId) -> Vec<Point> {
    let mut out = vec![];
    s.doc().unwrap().doc.node(id).unwrap().walk(&mut |n| {
        if let Some(p) = n.path_data() {
            out.extend(p.subpaths.iter().flat_map(|sp| sp.anchors.iter().map(|a| a.p)));
        }
    });
    out
}

fn worst(a: &[Point], b: &[Point]) -> f64 {
    assert_eq!(a.len(), b.len());
    a.iter().zip(b).map(|(x, y)| x.distance(*y)).fold(0.0, f64::max)
}

fn click(s: &mut Session, x: f64, y: f64) {
    let v = ViewInfo::default();
    s.pointer(&PointerEvent::new(PointerKind::Down, x, y), v).unwrap();
    s.pointer(&PointerEvent::new(PointerKind::Up, x, y), v).unwrap();
}

fn drag(s: &mut Session, from: (f64, f64), to: (f64, f64)) {
    let v = ViewInfo::default();
    s.pointer(&PointerEvent::new(PointerKind::Down, from.0, from.1), v).unwrap();
    s.pointer(&PointerEvent::new(PointerKind::Drag, (from.0 + to.0) / 2.0, (from.1 + to.1) / 2.0), v).unwrap();
    s.pointer(&PointerEvent::new(PointerKind::Drag, to.0, to.1), v).unwrap();
    s.pointer(&PointerEvent::new(PointerKind::Up, to.0, to.1), v).unwrap();
}

fn pin_overlays(s: &mut Session) -> usize {
    s.overlays(ViewInfo::default()).iter().filter(|o| matches!(o, vectorcraft_tools::Overlay::Anchor { .. })).count()
}

#[test]
fn pins_appear_when_the_tool_is_chosen_or_art_selected() {
    let mut s = session();
    let a = rect(&mut s, 100.0, 100.0, 300.0, 60.0);
    // Art selected, then the tool: the automatic pins show at once (the centre and both ends).
    s.select_tool("puppetWarp", ViewInfo::default()).unwrap();
    assert_eq!(pin_overlays(&mut s), 3);
    let p = pins(&mut s);
    assert_eq!((p["auto"].clone(), p["ids"].clone(), p["rest"].clone()), (json!(true), json!([a.0]), json!(true)));
    assert_eq!(p["pins"], p["moved"], "automatic pins sit where they started");
    // The tool first, then art selected.
    s.execute("select.none", &json!({})).unwrap();
    assert_eq!(pin_overlays(&mut s), 0);
    assert!(s.execute("object.puppetWarp.pins", &json!({})).is_err(), "nothing selected");
    s.execute("select.set", &json!({"ids": [a.0]})).unwrap();
    assert_eq!(pin_overlays(&mut s), 3);
}

#[test]
fn warps_start_from_the_rest_shape_and_dont_stack() {
    let mut s = session();
    let a = rect(&mut s, 100.0, 100.0, 300.0, 60.0);
    let rest = anchors(&s, a);
    let p = pins(&mut s);
    // Move the right-end pin up, then back: the original comes back.
    let right = p["pins"].as_array().unwrap().iter().position(|q| q[0].as_f64().unwrap() > 300.0).unwrap();
    let mut up = p.clone();
    up["moved"][right][1] = json!(up["moved"][right][1].as_f64().unwrap() - 60.0);
    s.execute("object.puppetWarp", &up).unwrap();
    let once = anchors(&s, a);
    assert!(worst(&rest, &once) > 30.0);
    // The same pins again: the same warp (it doesn't stack on the last one).
    s.execute("object.puppetWarp", &up).unwrap();
    assert!(worst(&once, &anchors(&s, a)) < 1e-9);
    s.execute("object.puppetWarp", &p).unwrap();
    assert!(worst(&rest, &anchors(&s, a)) < 0.01, "back to the original");
    // The query reads the pins back: where they started, where they are.
    let now = pins(&mut s);
    assert_eq!((now["pins"].clone(), now["auto"].clone()), (p["pins"].clone(), json!(false)));
    // A pin off the mesh is refused.
    let mut off = p.clone();
    off["pins"][0] = json!([900, 900]);
    let e = s.execute("object.puppetWarp", &off).unwrap_err().to_string();
    assert!(e.contains("off the artwork"), "{e}");
}

#[test]
fn pins_follow_undo_and_redo() {
    let mut s = session();
    let a = rect(&mut s, 100.0, 100.0, 300.0, 60.0);
    let rest = anchors(&s, a);
    s.select_tool("puppetWarp", ViewInfo::default()).unwrap();
    // Adding a pin is one undo step; dragging it is another.
    click(&mut s, 250.0, 150.0);
    let added = pins(&mut s);
    assert_eq!(added["pins"].as_array().unwrap().len(), 4);
    drag(&mut s, (250.0, 150.0), (250.0, 110.0));
    let warped = anchors(&s, a);
    let moved = pins(&mut s);
    assert_eq!(moved["moved"][3], json!([250.0, 110.0]));
    s.execute("edit.undo", &json!({})).unwrap();
    assert_eq!(pins(&mut s), added, "the pin went back with the art");
    assert!(worst(&rest, &anchors(&s, a)) < 1e-9);
    s.execute("edit.undo", &json!({})).unwrap();
    assert_eq!(pins(&mut s)["auto"], json!(true), "no pin placed");
    assert_eq!(pin_overlays(&mut s), 3);
    s.execute("edit.redo", &json!({})).unwrap();
    s.execute("edit.redo", &json!({})).unwrap();
    assert_eq!(pins(&mut s), moved);
    assert!(worst(&warped, &anchors(&s, a)) < 1e-9);
    // Pins persist across tool switches while the selection stays.
    s.select_tool("selection", ViewInfo::default()).unwrap();
    s.select_tool("puppetWarp", ViewInfo::default()).unwrap();
    assert_eq!(pins(&mut s), moved);
    assert_eq!(pin_overlays(&mut s), 4);
}

#[test]
fn a_new_selection_clears_the_pins() {
    let mut s = session();
    let a = rect(&mut s, 100.0, 100.0, 300.0, 60.0);
    let b = rect(&mut s, 100.0, 300.0, 50.0, 50.0);
    s.execute("select.set", &json!({"ids": [a.0]})).unwrap();
    s.select_tool("puppetWarp", ViewInfo::default()).unwrap();
    click(&mut s, 250.0, 150.0);
    drag(&mut s, (250.0, 150.0), (250.0, 120.0));
    let warped = anchors(&s, a);
    assert_eq!(pins(&mut s)["auto"], json!(false));
    s.execute("select.set", &json!({"ids": [b.0]})).unwrap();
    let undo = s.doc().unwrap().history.undo.len();
    let dirty = s.doc().unwrap().is_dirty();
    s.execute("select.set", &json!({"ids": [a.0]})).unwrap();
    // Fresh automatic pins on the art as it is now (the warp stays).
    let p = pins(&mut s);
    assert_eq!(p["auto"], json!(true));
    assert!(worst(&warped, &anchors(&s, a)) < 1e-9);
    assert_eq!((s.doc().unwrap().history.undo.len(), s.doc().unwrap().is_dirty()), (undo, dirty), "not an edit");
    // Something else editing the art keeps the pins, starting again from the art as it is.
    click(&mut s, 200.0, 140.0);
    s.execute("object.move", &json!({"dx": 10, "dy": 0})).unwrap();
    let p2 = pins(&mut s);
    assert_eq!(p2["auto"], json!(false));
    assert_eq!(p2["pins"], p2["moved"]);
}

/// Selecting other art while a background save writes the file drops the pins and leaves the
/// document saved once the file is written; an edit made meanwhile leaves it modified until it is
/// undone.
#[test]
fn a_new_selection_during_a_save_leaves_the_document_saved() {
    use crate::cmd::fileio::{SaveMode, save_job, save_plan};
    let mut s = session();
    let a = rect(&mut s, 100.0, 100.0, 300.0, 60.0);
    let b = rect(&mut s, 100.0, 300.0, 50.0, 50.0);
    s.select_tool("puppetWarp", ViewInfo::default()).unwrap();
    let uid = s.doc().unwrap().uid;
    for edit in [false, true] {
        s.execute("select.set", &json!({"ids": [a.0]})).unwrap();
        click(&mut s, 250.0, 150.0);
        assert!(s.doc().unwrap().doc.puppet.is_some());
        let plan = save_plan(&s, SaveMode::SaveAs, &json!({"path": "/x/pins.vectorcraft", "modified": 777})).unwrap();
        let job = save_job(&mut s, plan).unwrap();
        s.execute("select.set", &json!({"ids": [b.0]})).unwrap();
        if edit {
            s.execute("object.move", &json!({"dx": 10, "dy": 0})).unwrap();
        }
        job.write(|_, _| Ok(())).unwrap();
        job.complete(&mut s, uid);
        let st = s.doc().unwrap();
        assert_eq!(st.doc.metadata.modified, Some(777));
        assert!(st.doc.puppet.is_none(), "the pins stay dropped");
        assert_eq!(st.is_dirty(), edit, "modified only by the edit");
    }
    // Undoing the edit is back at what the file holds.
    s.execute("edit.undo", &json!({})).unwrap();
    assert!(!s.doc().unwrap().is_dirty());
}

#[test]
fn puppet_warp_works_on_groups_compound_paths_and_open_strokes() {
    for kind in ["group", "compound", "open"] {
        let mut s = session();
        let id = match kind {
            "open" => {
                let r = s.execute("shape.line", &json!({"x1": 100, "y1": 200, "x2": 400, "y2": 200})).unwrap();
                s.execute("stroke.set", &json!({"weight": 8})).unwrap();
                NodeId(r["id"].as_u64().unwrap())
            }
            _ => {
                let a = rect(&mut s, 100.0, 170.0, 140.0, 60.0);
                let b = rect(&mut s, 260.0, 170.0, 140.0, 60.0);
                s.execute("select.set", &json!({"ids": [a.0, b.0]})).unwrap();
                let cmd = if kind == "group" { "object.group" } else { "object.compoundPath.make" };
                let r = s.execute(cmd, &json!({})).unwrap();
                r["id"].as_u64().map(NodeId).unwrap_or_else(|| s.doc().unwrap().selection.objects[0])
            }
        };
        s.execute("select.set", &json!({"ids": [id.0]})).unwrap();
        let rest = anchors(&s, id);
        s.select_tool("puppetWarp", ViewInfo::default()).unwrap();
        // Pin both ends, lift the right one with the tool, then put it back.
        click(&mut s, 104.0, 200.0);
        click(&mut s, 396.0, 200.0);
        drag(&mut s, (396.0, 200.0), (396.0, 140.0));
        assert!(worst(&rest, &anchors(&s, id)) > 20.0, "{kind}: warped");
        let n = s.doc().unwrap().doc.node(id).unwrap().children().map(Vec::len);
        drag(&mut s, (396.0, 140.0), (396.0, 200.0));
        assert!(worst(&rest, &anchors(&s, id)) < 0.05, "{kind}: back to the original");
        assert_eq!(s.doc().unwrap().doc.node(id).unwrap().children().map(Vec::len), n, "{kind}: the structure stays");
    }
}

/// The box of a symbol's art in [`far_art_session`], where an instance made by [`far_instance`] draws it.
const FAR_ART: Rect = Rect::new(100.0, 100.0, 300.0, 160.0);

/// A session with the symbol "Far", whose art lies away from the 20 pt square that stands for an
/// instance without art.
fn far_art_session() -> Session {
    let mut s = session();
    let d = std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().doc);
    let art = craft_geom::shapes::rectangle(FAR_ART - Vec2::new(0.0, 100.0));
    let art = std::sync::Arc::new(Node::path(d.alloc_id(), art, Appearance::default_art()));
    d.symbols.push(vectorcraft_doc::Symbol { dynamic: false, name: "Far".into(), art });
    s
}

/// An instance of "Far" that draws its art at [`FAR_ART`]. Its square is around (0, 100).
fn far_instance(d: &mut vectorcraft_doc::Document) -> Node {
    let xf = craft_geom::Affine::translate((0.0, 100.0));
    Node::new(d.alloc_id(), NodeKind::SymbolInstance { symbol: "Far".into(), xf })
}

#[test]
fn pin_reply_counts_placed_pins_outside_the_mesh_after_a_symbol_edit() {
    let mut s = far_art_session();
    let id = add_node(&mut s, far_instance);
    s.execute("select.set", &json!({"ids": [id.0]})).unwrap();
    let placed = json!([[150, 130], [250, 130], [280, 130]]);
    s.execute("object.puppetWarp", &json!({"id": id.0, "rest": true, "pins": placed, "moved": placed})).unwrap();
    let params = json!({"id": id.0});
    assert!(s.execute("object.puppetWarp.pins", &params).unwrap().get("leftOut").is_none());

    let d = std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().doc);
    let narrow = craft_geom::shapes::rectangle(Rect::new(100.0, 0.0, 200.0, 60.0));
    d.symbols[0].art = std::sync::Arc::new(Node::path(d.alloc_id(), narrow, Appearance::default_art()));
    let reply = s.execute("object.puppetWarp.pins", &params).unwrap();
    assert_eq!(reply["leftOut"], json!(2));
    assert_eq!(reply["pins"], json!([[150.0, 130.0]]));
    assert_eq!(reply["auto"], json!(false));
}

/// Without `rest` too, a pin off the mesh is refused by its index, whether or not a pin moves, and
/// nothing changes. A wider Expand takes the pin, and a saved step with such a pin plays as it did.
#[test]
fn a_direct_warp_refuses_a_pin_off_the_mesh() {
    let mut s = session();
    let a = rect(&mut s, 100.0, 100.0, 200.0, 100.0);
    let (before, steps) = (s.doc().unwrap().doc.clone(), s.doc().unwrap().history.undo.len());
    let params = |to: f64| json!({"id": a.0, "pins": [[200, 150], [350, 150]], "moved": [[200, 150], [350, to]]});
    for to in [150.0, 120.0] {
        let e = s.execute("object.puppetWarp", &params(to)).unwrap_err().to_string();
        assert!(e.contains("object.puppetWarp") && e.contains("pin 1 is off the artwork"), "{e}");
        assert_eq!((&s.doc().unwrap().doc, s.doc().unwrap().history.undo.len()), (&before, steps));
    }
    let mut wide = params(120.0);
    wide["expand"] = json!(80);
    s.execute("object.puppetWarp", &wide).unwrap();
    assert_eq!(s.doc().unwrap().history.undo.len(), steps + 1);
    s.execute("edit.undo", &json!({})).unwrap();
    s.replay("object.puppetWarp", &params(120.0)).unwrap();
    assert!(bounds(&s, a) != Rect::new(100.0, 100.0, 300.0, 200.0), "the saved step warps the art");

    let mut s = session();
    let a = rect(&mut s, 100.0, 100.0, 50.0, 50.0);
    let b = rect(&mut s, 300.0, 100.0, 50.0, 50.0);
    let steps = s.doc().unwrap().history.undo.len();
    let params = json!({"ids": [a.0, b.0], "pins": [[125, 125], [225, 125]], "moved": [[125, 125], [225, 115]]});
    let e = s.execute("object.puppetWarp", &params).unwrap_err().to_string();
    assert!(e.contains("object.puppetWarp") && e.contains("pin 1 is off the artwork"), "{e}");
    assert_eq!(s.doc().unwrap().history.undo.len(), steps);
}

/// Pins given again as they are, and an empty list where there are none, add no undo step after an
/// edit of the symbol that changes the bounds of the art.
#[test]
fn the_same_pins_after_a_symbol_edit_add_no_undo_step() {
    for pins in [json!([]), json!([[150, 130]])] {
        let mut s = far_art_session();
        let id = add_node(&mut s, far_instance);
        let params = json!({"id": id.0, "rest": true, "pins": pins, "moved": pins});
        s.execute("object.puppetWarp", &params).unwrap();
        let steps = s.doc().unwrap().history.undo.len();
        let d = std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().doc);
        let narrow = craft_geom::shapes::rectangle(Rect::new(100.0, 0.0, 200.0, 60.0));
        d.symbols[0].art = std::sync::Arc::new(Node::path(d.alloc_id(), narrow, Appearance::default_art()));
        s.execute("object.puppetWarp", &params).unwrap();
        assert_eq!(s.doc().unwrap().history.undo.len(), steps, "{pins}");
    }
}

/// Puts the object `make` builds on top of the first layer.
fn add_node(s: &mut Session, make: impl FnOnce(&mut vectorcraft_doc::Document) -> Node) -> NodeId {
    let d = std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().doc);
    let layer = d.layers[0].id;
    let n = make(d);
    let id = n.id;
    d.insert(Some(layer), usize::MAX, n).unwrap();
    id
}

fn drawn_box(s: &Session, id: NodeId) -> Rect {
    let doc = &s.doc().unwrap().doc;
    doc.node(id).unwrap().drawn_geometric_bounds_with(&doc.symbol_boxes()).unwrap()
}

fn far_apart(a: Rect, b: Rect) -> f64 {
    (a.origin().distance(b.origin())).max(Point::new(a.x1, a.y1).distance(Point::new(b.x1, b.y1)))
}

/// A symbol instance, a repeat of one and an envelope of one have no points to warp. Each moves as a
/// whole with the warp at the center of the art it draws, as a repeat of a path in the same place does.
#[test]
fn puppet_warp_moves_an_instance_and_what_holds_one_about_the_symbols_art() {
    let grid = |s: &mut Session, id: NodeId| {
        let made = s.execute("object.repeat.grid", &json!({"ids": [id.0], "rows": 1, "cols": 1, "hSpacing": 10, "vSpacing": 10}));
        NodeId(made.unwrap()["id"].as_u64().unwrap())
    };
    let warp = |s: &mut Session, id: NodeId| {
        let before = drawn_box(s, id);
        assert!(far_apart(before, FAR_ART) < 1e-6, "{before:?}");
        let pins = json!([[110, 130], [200, 130], [290, 130]]);
        s.execute("object.puppetWarp", &json!({"ids": [id.0], "pins": pins, "moved": [[110, 130], [210, 120], [290, 70]]})).unwrap();
        drawn_box(s, id)
    };
    let mut s = far_art_session();
    let path = rect(&mut s, FAR_ART.x0, FAR_ART.y0, FAR_ART.width(), FAR_ART.height());
    let plain = grid(&mut s, path);
    let want = warp(&mut s, plain);
    assert!(want.center().distance(Point::new(210.0, 120.0)) < 1.0, "the middle pin holds the center: {want:?}");
    for place in ["alone", "in a repeat", "in an envelope"] {
        let mut s = far_art_session();
        let id = add_node(&mut s, |d| {
            let instance = far_instance(d);
            if place != "in an envelope" {
                return instance;
            }
            // The surface is the square of the instance, so the art is drawn unchanged past it.
            let points = [(-10.0, 90.0), (10.0, 90.0), (-10.0, 110.0), (10.0, 110.0)].map(Point::from).to_vec();
            let kind = NodeKind::Envelope {
                content: vec![std::sync::Arc::new(instance)],
                kind: Box::new(vectorcraft_doc::EnvelopeKind::Mesh { rows: 1, cols: 1, points, handles: vec![] }),
                fidelity: 50.0,
                editing: false,
                options: vectorcraft_doc::live::EnvelopeOptions::NEW,
                frame: Box::new(craft_geom::Affine::IDENTITY),
            };
            Node::new(d.alloc_id(), kind)
        });
        let id = if place == "in a repeat" { grid(&mut s, id) } else { id };
        let got = warp(&mut s, id);
        assert!(far_apart(got, want) < 1e-6, "{place}: {got:?}, not {want:?}");
    }
}

/// The mesh of a path and an object without points beside it covers what both draw, so each takes a pin.
#[test]
fn the_puppet_mesh_covers_an_instance_or_a_repeat_beside_a_path() {
    for repeat in [false, true] {
        let mut s = far_art_session();
        let path = rect(&mut s, 100.0, 300.0, 50.0, 50.0);
        let id = if repeat {
            // The second copy is 180 pt to the right of the path that the repeat is made from.
            let source = rect(&mut s, 100.0, 100.0, 20.0, 60.0);
            let made = s.execute("object.repeat.grid", &json!({"ids": [source.0], "rows": 1, "cols": 2, "hSpacing": 160, "vSpacing": 10}));
            NodeId(made.unwrap()["id"].as_u64().unwrap())
        } else {
            add_node(&mut s, far_instance)
        };
        let before = drawn_box(&s, id);
        assert!(far_apart(before, FAR_ART) < 1e-6, "{before:?}");
        let pins = json!([[290, 130], [125, 325]]);
        // The first pin holds the turn of the box, which moves without turning.
        let moved = json!([[290, 110], [125, 325]]);
        let params = json!({"ids": [path.0, id.0], "rest": true, "pins": pins, "moved": moved, "angles": [0, null]});
        s.execute("object.puppetWarp", &params).unwrap();
        let got = drawn_box(&s, id);
        assert!(far_apart(got, before - Vec2::new(0.0, 20.0)) < 0.5, "repeat {repeat}: {got:?}");
        assert!(far_apart(bounds(&s, path), Rect::new(100.0, 300.0, 150.0, 350.0)) < 0.5, "the path stays");
    }
}

#[test]
fn pins_are_never_saved() {
    let mut s = session();
    rect(&mut s, 100.0, 100.0, 300.0, 60.0);
    s.select_tool("puppetWarp", ViewInfo::default()).unwrap();
    click(&mut s, 250.0, 150.0);
    assert!(s.doc().unwrap().doc.puppet.is_some());
    let r = s.execute("document.serialize", &json!({"format": "vectorcraft"})).unwrap();
    let data = r["dataBase64"].as_str().unwrap().to_string();
    s.execute("document.open", &json!({"name": "pins.vectorcraft", "dataBase64": data})).unwrap();
    let st = s.doc().unwrap();
    assert!(st.doc.puppet.is_none());
    assert_eq!(st.doc.node_count(), 2, "layer + rectangle");
}
