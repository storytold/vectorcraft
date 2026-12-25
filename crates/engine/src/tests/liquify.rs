//! The Liquify tools: their options (Brush Affects, Simplify, Use Pressure Pen, Show Brush Size),
//! Alt-drag brush sizing, holding still, what they leave alone and incremental strokes.

use std::sync::Arc;

use craft_geom::{Affine, PathData, Point, Rect, shapes};
use serde_json::{Value, json};
use vectorcraft_doc::live::EnvelopeOptions;
use vectorcraft_doc::{Appearance, EnvelopeKind, Node, NodeKind, RepeatKind, RepeatSpec, Symbol};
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

fn path(s: &Session, id: NodeId) -> PathData {
    s.doc().unwrap().doc.node(id).unwrap().path_data().unwrap().clone()
}

fn ev(kind: PointerKind, x: f64, y: f64) -> PointerEvent {
    PointerEvent::new(kind, x, y)
}

/// Down at the first point, drags through the middle ones, up at the last.
fn stroke(s: &mut Session, pts: &[(f64, f64)], pressure: f32) {
    let v = ViewInfo::default();
    for (i, &(x, y)) in pts.iter().enumerate() {
        let kind = match i {
            0 => PointerKind::Down,
            _ if i + 1 == pts.len() => PointerKind::Up,
            _ => PointerKind::Drag,
        };
        s.pointer(&PointerEvent { pressure, ..ev(kind, x, y) }, v).unwrap();
    }
}

fn last_journal(s: &Session) -> (String, Value) {
    s.journal.last().unwrap().clone()
}

#[test]
fn brush_affects_reach_the_command() {
    let mut s = session();
    let a = rect(&mut s, 100.0, 100.0, 200.0, 200.0);
    s.select_tool("scallop", ViewInfo::default()).unwrap();
    s.set_tool_option("affectAnchors", &json!(false));
    s.set_tool_option("affectOut", &json!(false));
    stroke(&mut s, &[(300.0, 150.0), (300.0, 200.0), (300.0, 250.0)], 1.0);
    let (cmd, p) = last_journal(&s);
    assert_eq!((cmd.as_str(), &p["affectAnchors"], &p["affectIn"], &p["affectOut"]), ("object.liquify", &json!(false), &json!(true), &json!(false)));
    // Replaying it gives the same path, and the boxes change the result.
    let mut t = session();
    let b = rect(&mut t, 100.0, 100.0, 200.0, 200.0);
    t.execute("select.set", &json!({"ids": [b.0]})).unwrap();
    t.execute(&cmd, &p).unwrap();
    assert_eq!(path(&t, b), path(&s, a));
    let mut all = p.clone();
    for k in ["affectAnchors", "affectIn", "affectOut"] {
        all[k] = json!(true);
    }
    t.execute("edit.undo", &json!({})).unwrap();
    t.execute(&cmd, &all).unwrap();
    assert_ne!(path(&t, b), path(&s, a));
}

#[test]
fn a_crystallize_click_changes_only_the_nearby_part_of_a_long_path() {
    let mut s = session();
    let created = s
        .execute(
            "path.create",
            &json!({
                "anchors": [{"x": 30, "y": 100}, {"x": 770, "y": 100}],
                "closed": false
            }),
        )
        .unwrap();
    let id = NodeId(created["id"].as_u64().unwrap());
    let before = path(&s, id);
    assert_eq!(before.anchor_count(), 2);
    s.select_tool("crystallize", ViewInfo::default()).unwrap();
    s.set_tool_option("diameter", &json!(60));
    stroke(&mut s, &[(150.0, 100.0), (150.0, 100.0)], 1.0);
    let after = path(&s, id);
    let anchors = &after.subpaths[0].anchors;
    let inserted: Vec<_> = anchors.iter().skip(1).take(anchors.len().saturating_sub(2)).collect();
    assert!(inserted.len() > 1, "the brush subdivides the nearby part of the line");
    assert_eq!(anchors[0].p, Point::new(30.0, 100.0));
    assert_eq!(anchors.last().unwrap().p, Point::new(770.0, 100.0));
    assert!(inserted.iter().all(|anchor| (119.999..=180.001).contains(&anchor.p.x)), "{inserted:?}");
    let far = after.subpaths[0].segment(anchors.len() - 2);
    assert!((far.p3.y - far.p0.y).abs() < 1e-6 && (far.p3.y - far.p2.y).abs() < 1e-6, "{far:?}");
    s.execute("edit.undo", &json!({})).unwrap();
    assert_eq!(path(&s, id), before);
}

#[test]
fn simplify_can_be_turned_off() {
    let run = |on: bool| {
        let mut s = session();
        let a = rect(&mut s, 100.0, 100.0, 200.0, 200.0);
        // Pucker centred on an edge pulls its new anchors along the edge: they stay flat.
        let p = json!({"tool": "pucker", "points": [[300, 200]], "intensity": 1, "detail": 10, "simplify": 100, "simplifyOn": on});
        s.execute("object.liquify", &p).unwrap();
        path(&s, a).anchor_count()
    };
    assert!(run(false) > run(true), "{} vs {}", run(false), run(true));
}

#[test]
fn pen_pressure_is_the_intensity_with_use_pressure_pen() {
    let run = |pressures: [f64; 2], use_pressure: bool| {
        let mut s = session();
        let a = rect(&mut s, 100.0, 100.0, 200.0, 200.0);
        let pts = json!([[260, 150, pressures[0]], [260, 250, pressures[1]]]);
        s.execute("object.liquify", &json!({"tool": "pucker", "points": pts, "width": 120, "height": 120, "usePressure": use_pressure})).unwrap();
        path(&s, a)
    };
    let square = {
        let mut s = session();
        let a = rect(&mut s, 100.0, 100.0, 200.0, 200.0);
        path(&s, a)
    };
    // No pressure: nothing moves; more pressure moves more; pressure is ignored without the option.
    assert_eq!(run([0.0, 0.0], true), square);
    let x = |p: &PathData| p.anchors().map(|(_, _, an)| an.p.x).fold(f64::MAX, |m, v| if v > 200.0 { m.min(v) } else { m });
    assert!(x(&run([1.0, 1.0], true)) < x(&run([0.3, 0.3], true)));
    assert_eq!(run([0.0, 0.0], false), run([1.0, 1.0], false));

    // The tool sends each sample's pressure while the option is on.
    let mut s = session();
    rect(&mut s, 100.0, 100.0, 200.0, 200.0);
    s.select_tool("bloat", ViewInfo::default()).unwrap();
    stroke(&mut s, &[(300.0, 150.0), (300.0, 200.0), (300.0, 210.0)], 0.4);
    assert_eq!(last_journal(&s).1["points"][0].as_array().unwrap().len(), 2);
    s.set_tool_option("usePressure", &json!(true));
    stroke(&mut s, &[(300.0, 150.0), (300.0, 200.0), (300.0, 210.0)], 0.4);
    let (_, p) = last_journal(&s);
    assert_eq!((p["usePressure"].as_bool(), p["points"][1][2].as_f64().map(|f| (f * 1e6).round() / 1e6)), (Some(true), Some(0.4)));
}

#[test]
fn alt_drag_sizes_the_brush_from_its_size() {
    let mut s = session();
    let v = ViewInfo::default();
    s.select_tool("warp", v).unwrap();
    s.set_tool_option("height", &json!(60));
    let alt = Mods { alt: true, ..Mods::default() };
    let shift_alt = Mods { shift: true, ..alt };
    let size = |s: &Session| (s.tool_options()["width"].as_f64().unwrap(), s.tool_options()["height"].as_f64().unwrap());
    s.pointer(&ev(PointerKind::Down, 50.0, 50.0).with_mods(alt), v).unwrap();
    // The first sample barely moves: the brush stays about as it was (it used to collapse to 1 pt).
    s.pointer(&ev(PointerKind::Drag, 51.0, 50.0).with_mods(alt), v).unwrap();
    assert_eq!(size(&s), (102.0, 60.0));
    s.pointer(&ev(PointerKind::Drag, 60.0, 45.0).with_mods(alt), v).unwrap();
    assert_eq!(size(&s), (120.0, 50.0));
    s.pointer(&ev(PointerKind::Up, 60.0, 45.0).with_mods(alt), v).unwrap();
    assert_eq!(s.journal.iter().filter(|(c, _)| c == "object.liquify").count(), 0, "sizing doesn't liquify");
    // Shift keeps the proportions.
    s.pointer(&ev(PointerKind::Down, 0.0, 0.0).with_mods(shift_alt), v).unwrap();
    s.pointer(&ev(PointerKind::Drag, 60.0, 5.0).with_mods(shift_alt), v).unwrap();
    assert_eq!(size(&s), (240.0, 100.0));
    s.pointer(&ev(PointerKind::Up, 60.0, 5.0).with_mods(shift_alt), v).unwrap();
    // The size is kept: the other Liquify tools share it.
    s.select_tool("pucker", v).unwrap();
    assert_eq!(size(&s), (240.0, 100.0));
}

#[test]
fn show_brush_size_hides_the_outline() {
    let mut s = session();
    let v = ViewInfo::default();
    s.select_tool("twirl", v).unwrap();
    s.pointer(&ev(PointerKind::Move, 200.0, 200.0), v).unwrap();
    assert!(s.tool_pointer_ring(v).is_some(), "the pointer shows the brush");
    s.set_tool_option("showBrush", &json!(false));
    assert!(s.tool_pointer_ring(v).is_none() && s.overlays(v).is_empty());
    assert_eq!(s.tool_options()["showBrush"], json!(false));
    // Sizing the brush shows it anyway, on the canvas about the press point.
    s.pointer(&ev(PointerKind::Down, 200.0, 200.0).with_mods(Mods { alt: true, ..Mods::default() }), v).unwrap();
    assert!(!s.overlays(v).is_empty());
}

// ---------- holding still ----------

/// Twirl pressed at (300, 200) on the square's right edge, held for `holds` (seconds per tick),
/// released.
fn held_twirl(holds: &[f64]) -> (Session, NodeId) {
    let mut s = session();
    let a = rect(&mut s, 100.0, 100.0, 200.0, 200.0);
    let v = ViewInfo::default();
    s.select_tool("twirl", v).unwrap();
    s.pointer(&ev(PointerKind::Down, 300.0, 200.0), v).unwrap();
    for dt in holds {
        assert!(s.tool_wants_ticks());
        s.tool_tick(*dt, v).unwrap();
    }
    s.pointer(&ev(PointerKind::Up, 300.0, 200.0), v).unwrap();
    (s, a)
}

#[test]
fn holding_still_keeps_twirling_scaled_by_time() {
    let (once, a) = held_twirl(&[]);
    let (held, _) = held_twirl(&[0.35]);
    let (ticked, _) = held_twirl(&[0.1, 0.1, 0.1, 0.05]);
    // A tenth of a second held is one more dab where the brush is: 3 after 0.35 s.
    let (_, p) = last_journal(&held);
    assert_eq!(p["points"], json!([[300.0, 200.0], [300.0, 200.0], [300.0, 200.0], [300.0, 200.0]]));
    assert_eq!(path(&held, a), path(&ticked, a), "the same time held in other ticks");
    // Longer holds twirl further: the edge's anchors swing further off x = 300.
    let c = Point::new(300.0, 200.0);
    let turned =
        |s: &Session| path(s, a).anchors().filter(|(_, _, an)| an.p.distance(c) < 50.0).map(|(_, _, an)| (an.p.x - 300.0).abs()).fold(0.0, f64::max);
    let (longer, _) = held_twirl(&[1.0]);
    assert!(turned(&longer) > turned(&held) && turned(&held) > turned(&once), "{} {} {}", turned(&longer), turned(&held), turned(&once));
    // One undo step whose journal entry replays the same.
    let mut t = session();
    rect(&mut t, 100.0, 100.0, 200.0, 200.0);
    t.execute("object.liquify", &p).unwrap();
    assert_eq!(path(&t, a), path(&held, a));
}

#[test]
fn only_twirl_pucker_and_bloat_keep_going() {
    let mut s = session();
    rect(&mut s, 100.0, 100.0, 200.0, 200.0);
    let v = ViewInfo::default();
    for (tool, holds) in [("warp", false), ("scallop", false), ("crystallize", false), ("wrinkle", false), ("pucker", true), ("bloat", true)] {
        s.select_tool(tool, v).unwrap();
        assert!(!s.tool_wants_ticks(), "{tool} idle");
        s.pointer(&ev(PointerKind::Down, 300.0, 200.0), v).unwrap();
        assert_eq!(s.tool_wants_ticks(), holds, "{tool}");
        s.tool_tick(0.5, v).unwrap();
        s.pointer(&ev(PointerKind::Up, 300.0, 200.0), v).unwrap();
        let n = last_journal(&s).1["points"].as_array().unwrap().len();
        assert_eq!(n, if holds { 6 } else { 1 }, "{tool}");
    }
    // Repeated points are no extra dabs for the tools that don't keep going.
    let warp = |pts: Value| {
        let mut t = session();
        let a = rect(&mut t, 100.0, 100.0, 200.0, 200.0);
        t.execute("object.liquify", &json!({"tool": "warp", "points": pts})).unwrap();
        path(&t, a)
    };
    assert_eq!(warp(json!([[300, 200], [300, 200], [320, 200]])), warp(json!([[300, 200], [320, 200]])));
}

/// With Use Pressure Pen on, a pen held still works at the pressure it has now, not at the one it landed with.
#[test]
fn a_held_pen_works_at_its_pressure_now() {
    let mut s = session();
    rect(&mut s, 100.0, 100.0, 200.0, 200.0);
    let v = ViewInfo::default();
    s.select_tool("bloat", v).unwrap();
    s.set_tool_option("usePressure", &json!(true));
    let mut pen = |kind, pressure| {
        s.pointer(&PointerEvent { pressure, ..ev(kind, 300.0, 200.0) }, v).unwrap();
        s.tool_tick(0.2, v).unwrap();
    };
    pen(PointerKind::Down, 0.25);
    pen(PointerKind::Drag, 0.75);
    pen(PointerKind::Up, 0.0);
    let (_, p) = last_journal(&s);
    let pressures: Vec<f64> = p["points"].as_array().unwrap().iter().map(|q| q[2].as_f64().unwrap()).collect();
    assert_eq!(pressures, [0.25, 0.25, 0.25, 0.75, 0.75], "the press, then two repeats at each pressure");
}

// ---------- what Liquify leaves alone ----------

fn node_json(s: &Session, id: u64) -> Value {
    serde_json::to_value(s.doc().unwrap().doc.node(NodeId(id)).unwrap()).unwrap()
}

#[test]
fn type_symbols_graphs_and_live_contents_are_left_alone_and_reported() {
    let mut s = session();
    let id = |v: Value| v["id"].as_u64().unwrap();
    let text = id(s.execute("text.create", &json!({"x": 100, "y": 100, "text": "Liquid"})).unwrap());
    let graph = id(s.execute("graph.create", &json!({"type": "column", "x": 300, "y": 60, "width": 120, "height": 80, "rows": [[1, 2]]})).unwrap());
    let sq = rect(&mut s, 450.0, 60.0, 60.0, 60.0);
    s.execute("select.set", &json!({"ids": [sq.0]})).unwrap();
    let inst = id(s.execute("symbol.new", &json!({"name": "Dot"})).unwrap());
    let a = rect(&mut s, 100.0, 300.0, 60.0, 60.0);
    let b = rect(&mut s, 200.0, 300.0, 60.0, 60.0);
    s.execute("select.set", &json!({"ids": [a.0, b.0]})).unwrap();
    let blend = id(s.execute("object.blend.make", &json!({"steps": 2})).unwrap());
    let c = rect(&mut s, 400.0, 300.0, 80.0, 60.0);
    s.execute("select.set", &json!({"ids": [c.0]})).unwrap();
    let env = id(s.execute("object.envelope.makeWithWarp", &json!({})).unwrap());
    let r = rect(&mut s, 560.0, 300.0, 40.0, 40.0);
    s.execute("select.set", &json!({"ids": [r.0]})).unwrap();
    let rep = id(s.execute("object.repeat.radial", &json!({"instances": 4, "radius": 60})).unwrap());
    let plain = rect(&mut s, 100.0, 450.0, 600.0, 60.0);
    let all = [text, graph, inst, blend, env, rep];
    let before: Vec<Value> = all.iter().map(|i| node_json(&s, *i)).collect();
    // Nothing selected: the brush sweeps the whole drawing.
    s.execute("select.set", &json!({"ids": []})).unwrap();
    let pts: Vec<Value> = (0..=16).flat_map(|i| [json!([80 + i * 40, 100]), json!([80 + i * 40, 330]), json!([80 + i * 40, 480])]).collect();
    let out = s.execute("object.liquify", &json!({"tool": "bloat", "points": pts, "width": 160, "height": 160, "intensity": 1})).unwrap();
    for (i, id) in all.iter().enumerate() {
        assert_eq!(node_json(&s, *id), before[i], "object {id} unchanged");
    }
    assert!(out["ids"].as_array().unwrap().contains(&json!(plain.0)));
    let mut skipped: Vec<u64> = out["skipped"].as_array().unwrap().iter().map(|v| v.as_u64().unwrap()).collect();
    skipped.sort();
    let mut want = all.to_vec();
    want.sort();
    assert_eq!(skipped, want);
    let w = out["warning"].as_str().unwrap();
    for kind in ["type", "symbols", "graphs", "blends", "envelopes", "repeats"] {
        assert!(w.contains(kind), "{kind} in {w}");
    }
    // Selected, they are left alone too (and a path inside a blend is the blend's).
    s.execute("select.set", &json!({"ids": [text, blend, plain.0]})).unwrap();
    let out =
        s.execute("object.liquify", &json!({"tool": "pucker", "points": [[130, 100], [130, 330], [130, 480]], "width": 200, "height": 200})).unwrap();
    assert_eq!(out["ids"], json!([plain.0]));
    assert_eq!(node_json(&s, blend), before[3]);
    let inside = s.execute("object.liquify", &json!({"tool": "pucker", "ids": [a.0], "points": [[130, 330]]})).unwrap();
    assert_eq!((&inside["ids"], &inside["skipped"]), (&json!([]), &json!([blend])));
}

/// Adds a symbol whose art is a group of `members`.
fn add_symbol(s: &mut Session, name: &str, members: Vec<Node>) {
    let d = Arc::make_mut(&mut s.doc_mut().unwrap().doc);
    let art = Node::group(d.alloc_id(), members.into_iter().map(Arc::new).collect());
    d.symbols.push(Symbol { name: name.into(), art: Arc::new(art), dynamic: false });
}

/// An object of `kind` that is not in the document yet.
fn object(s: &mut Session, kind: NodeKind) -> Node {
    Node::new(Arc::make_mut(&mut s.doc_mut().unwrap().doc).alloc_id(), kind)
}

/// An instance of the symbol named `symbol` with the symbol's origin at (200, 150) moved down by `dy`.
fn instance(s: &mut Session, symbol: &str, dy: f64) -> Node {
    object(s, NodeKind::SymbolInstance { symbol: symbol.into(), xf: Affine::translate((200.0, 150.0 + dy)) })
}

/// An envelope around `inst`, an instance with its symbol's origin at (x, y). Its mesh lies on the
/// 20 pt square the envelope maps an instance from, so it moves nothing.
fn envelope(s: &mut Session, inst: Node, x: f64, y: f64) -> Node {
    let points = [(-10.0, -10.0), (10.0, -10.0), (-10.0, 10.0), (10.0, 10.0)].map(|(dx, dy)| Point::new(x + dx, y + dy)).to_vec();
    let kind = Box::new(EnvelopeKind::Mesh { rows: 1, cols: 1, points, handles: vec![] });
    let (content, options, frame) = (vec![Arc::new(inst)], EnvelopeOptions::NEW, Box::new(Affine::IDENTITY));
    object(s, NodeKind::Envelope { content, kind, fidelity: 50.0, editing: false, options, frame })
}

/// Puts `n` on the first layer.
fn place(s: &mut Session, n: Node) -> u64 {
    let d = Arc::make_mut(&mut s.doc_mut().unwrap().doc);
    let layer = d.layers[0].id;
    d.insert(Some(layer), usize::MAX, n).unwrap().0
}

/// A session with the symbol "Away", a 40 pt square with its left edge 100 pt to the right of the
/// symbol's origin: an instance at (200, 150) draws it at (300, 150)–(340, 190).
fn session_with_away() -> Session {
    let mut s = session();
    let id = Arc::make_mut(&mut s.doc_mut().unwrap().doc).alloc_id();
    let square = Node::path(id, shapes::rectangle(Rect::new(100.0, 0.0, 140.0, 40.0)), Appearance::default_art());
    add_symbol(&mut s, "Away", vec![square]);
    s
}

/// One dab of a 20 pt Bloat brush at (x, y).
fn dab(s: &mut Session, x: f64, y: f64) -> Value {
    s.execute("object.liquify", &json!({"tool": "bloat", "points": [[x, y]], "width": 20, "height": 20, "intensity": 1})).unwrap()
}

/// A symbol instance, and a repeat, blend or envelope of instances, is reported when the brush
/// passes over the symbol's art, and not when it passes only over the symbol's origin.
#[test]
fn symbol_instances_left_alone_are_reported_where_their_art_is() {
    for what in ["symbols", "repeats", "blends", "envelopes"] {
        let mut s = session_with_away();
        let inst = instance(&mut s, "Away", 0.0);
        let n = match what {
            "symbols" => inst,
            "repeats" => object(&mut s, NodeKind::Repeat(RepeatSpec::grid(vec![Arc::new(inst)], 10.0, 10.0))),
            "blends" => {
                let lower = instance(&mut s, "Away", 100.0);
                object(&mut s, NodeKind::Blend { children: vec![Arc::new(inst), Arc::new(lower)], spec: Box::default() })
            }
            _ => envelope(&mut s, inst, 200.0, 150.0),
        };
        let id = place(&mut s, n);
        let art = dab(&mut s, 320.0, 170.0);
        assert_eq!(art["skipped"], json!([id]), "{what}: over the art");
        assert_eq!(art["warning"], format!("Bloat left 1 object under the brush as it was ({what}): it reshapes paths only"));
        let origin = dab(&mut s, 200.0, 150.0);
        assert_eq!((&origin["skipped"], origin.get("warning")), (&json!([]), None), "{what}: over the origin");
    }
}

/// An envelope inside a symbol, repeat, blend or another envelope draws its instance's art past its
/// own surface: the object is reported under the brush there, and not where only the surface is.
#[test]
fn envelopes_inside_objects_left_alone_are_measured_where_they_draw() {
    let holders = [("symbol", "symbols"), ("turned symbol", "symbols"), ("repeat", "repeats"), ("blend", "blends"), ("envelope", "envelopes")];
    for (holder, what) in holders {
        let mut s = session_with_away();
        let enveloped = |s: &mut Session, x: f64, y: f64| {
            let inst = object(s, NodeKind::SymbolInstance { symbol: "Away".into(), xf: Affine::translate((x, y)) });
            envelope(s, inst, x, y)
        };
        let inner = enveloped(&mut s, 0.0, 0.0);
        add_symbol(&mut s, "Bent", vec![inner]);
        let n = match holder {
            "symbol" => instance(&mut s, "Bent", 0.0),
            // Turned by a half turn, the art is at (60, 110)–(100, 150).
            "turned symbol" => {
                let xf = Affine::translate((200.0, 150.0)) * Affine::rotate(std::f64::consts::PI);
                object(&mut s, NodeKind::SymbolInstance { symbol: "Bent".into(), xf })
            }
            "repeat" => {
                let source = enveloped(&mut s, 200.0, 150.0);
                object(&mut s, NodeKind::Repeat(RepeatSpec::grid(vec![Arc::new(source)], 10.0, 10.0)))
            }
            "blend" => {
                let (upper, lower) = (enveloped(&mut s, 200.0, 150.0), enveloped(&mut s, 200.0, 250.0));
                object(&mut s, NodeKind::Blend { children: vec![Arc::new(upper), Arc::new(lower)], spec: Box::default() })
            }
            _ => {
                let bent = instance(&mut s, "Bent", 0.0);
                envelope(&mut s, bent, 200.0, 150.0)
            }
        };
        let id = place(&mut s, n);
        let (x, y) = if holder == "turned symbol" { (80.0, 130.0) } else { (320.0, 170.0) };
        let art = dab(&mut s, x, y);
        assert_eq!(art["skipped"], json!([id]), "{holder}: over the art");
        assert_eq!(art["warning"], format!("Bloat left 1 object under the brush as it was ({what}): it reshapes paths only"));
        let surface = dab(&mut s, 200.0, 150.0);
        assert_eq!((&surface["skipped"], surface.get("warning")), (&json!([]), None), "{holder}: over the surface");
    }
}

/// A Mirror Repeat whose copy turns its source is reported where the turned copy draws. A Grid in the
/// source lays its tiles out down or across again in the copy, and a line has the box of the turned
/// line, not the box around its turned box.
#[test]
fn turned_copies_left_alone_are_reported_where_they_draw() {
    // The mirror's axis goes through (200, 100). At 45° it swaps the offsets from there across and
    // down: the tile at (300, 100)–(320, 120) goes to (200, 200)–(220, 220), and the copy draws the
    // others below it or to its right. At 22.5° the line that falls to the right becomes level.
    let cases = [("a column", 45.0, (210.0, 290.0), true), ("a row", 45.0, (210.0, 290.0), false)];
    let lines = [("the level line", 22.5, (330.0, 100.0), true), ("past the level line", 22.5, (270.0, 60.0), false)];
    for (case, angle, (x, y), drawn) in cases.into_iter().chain(lines) {
        let mut s = session();
        let id = Arc::make_mut(&mut s.doc_mut().unwrap().doc).alloc_id();
        let source = if angle == 45.0 {
            let tile = Node::path(id, shapes::rectangle(Rect::new(300.0, 100.0, 320.0, 120.0)), Appearance::default_art());
            let mut grid = RepeatSpec::grid(vec![Arc::new(tile)], 0.0, 0.0);
            let RepeatKind::Grid { rows, cols, .. } = &mut grid.kind else { panic!("a Grid") };
            (*rows, *cols) = if case == "a column" { (5, 1) } else { (1, 5) };
            object(&mut s, NodeKind::Repeat(grid))
        } else {
            Node::path(id, shapes::line(Point::new(200.0, 100.0), Point::new(300.0, 200.0)), Appearance::default_art())
        };
        let kind = RepeatKind::Mirror { angle, center: Point::new(200.0, 100.0) };
        let mirror = object(&mut s, NodeKind::Repeat(RepeatSpec { kind, source: vec![Arc::new(source)] }));
        let id = place(&mut s, mirror);
        let skipped = if drawn { json!([id]) } else { json!([]) };
        assert_eq!(dab(&mut s, x, y)["skipped"], skipped, "{case}");
    }
}

/// A path under the same brush is still reshaped, and an instance of a symbol that holds an instance
/// is reported by the inner symbol's art.
#[test]
fn a_path_under_the_brush_is_reshaped_next_to_a_reported_instance() {
    let mut s = session_with_away();
    let inner = object(&mut s, NodeKind::SymbolInstance { symbol: "Away".into(), xf: Affine::IDENTITY });
    add_symbol(&mut s, "Outer", vec![inner]);
    let outer = instance(&mut s, "Outer", 0.0);
    let outer = place(&mut s, outer);
    let plain = rect(&mut s, 320.0, 100.0, 100.0, 140.0);
    s.execute("select.set", &json!({"ids": []})).unwrap();
    let before = path(&s, plain);
    let out = dab(&mut s, 315.0, 170.0);
    assert_eq!((&out["ids"], &out["skipped"]), (&json!([plain.0]), &json!([outer])));
    assert_ne!(path(&s, plain), before);
}

/// Instances of a missing symbol, of a symbol without art or with hidden art, and of a symbol that
/// holds only such instances draw nothing, and neither does a repeat of one: none is reported.
#[test]
fn instances_that_draw_nothing_are_not_reported() {
    for symbol in ["Missing", "Empty", "Hidden", "Holder"] {
        for repeated in [false, true] {
            let mut s = session();
            add_symbol(&mut s, "Empty", vec![]);
            let id = Arc::make_mut(&mut s.doc_mut().unwrap().doc).alloc_id();
            let mut square = Node::path(id, shapes::rectangle(Rect::new(-10.0, -10.0, 10.0, 10.0)), Appearance::default_art());
            square.visible = false;
            add_symbol(&mut s, "Hidden", vec![square]);
            let inner = object(&mut s, NodeKind::SymbolInstance { symbol: "Missing".into(), xf: Affine::IDENTITY });
            add_symbol(&mut s, "Holder", vec![inner]);
            let mut n = instance(&mut s, symbol, 0.0);
            if repeated {
                n = object(&mut s, NodeKind::Repeat(RepeatSpec::grid(vec![Arc::new(n)], 10.0, 10.0)));
            }
            place(&mut s, n);
            let out = dab(&mut s, 200.0, 150.0);
            assert_eq!((&out["skipped"], out.get("warning")), (&json!([]), None), "{symbol}, repeated: {repeated}");
        }
    }
}

#[test]
fn guides_are_left_alone_in_selection_mode_and_the_tool_reports_skips() {
    let mut s = session();
    let g = rect(&mut s, 100.0, 100.0, 200.0, 200.0);
    s.execute("select.set", &json!({"ids": [g.0]})).unwrap();
    s.execute("view.guides.make", &json!({})).unwrap();
    let guide = path(&s, g);
    let a = rect(&mut s, 120.0, 120.0, 160.0, 160.0);
    let t = s.execute("text.create", &json!({"x": 300, "y": 200, "text": "Hi"})).unwrap()["id"].as_u64().unwrap();
    s.execute("select.set", &json!({"ids": [g.0, a.0, t]})).unwrap();
    let v = ViewInfo::default();
    s.select_tool("bloat", v).unwrap();
    let ui = s.pointer(&ev(PointerKind::Down, 290.0, 200.0), v).unwrap();
    assert!(matches!(ui.first(), Some(UiRequest::Status(m)) if m.contains("type")), "{ui:?}");
    s.pointer(&ev(PointerKind::Up, 290.0, 200.0), v).unwrap();
    assert_eq!(path(&s, g), guide);
    assert_ne!(path(&s, a).bounds().unwrap(), craft_geom::Rect::new(120.0, 120.0, 280.0, 280.0));
}

// ---------- incremental strokes ----------

/// Every prefix of `pts` previewed in one interaction gives what the whole prefix gives at once.
fn previews_match_whole_strokes(params: Value, pts: &[Value], select: bool) {
    let setup = || {
        let mut s = session();
        let a = rect(&mut s, 100.0, 100.0, 200.0, 200.0);
        let b = rect(&mut s, 330.0, 120.0, 120.0, 160.0);
        if select {
            s.execute("select.set", &json!({"ids": [a.0, b.0]})).unwrap();
        } else {
            s.execute("select.set", &json!({"ids": []})).unwrap();
        }
        (s, a, b)
    };
    let (mut live, a, b) = setup();
    live.begin_interaction("Liquify").unwrap();
    for k in 1..=pts.len() {
        let mut p = params.clone();
        p["points"] = json!(pts[..k]);
        let r = live.preview("object.liquify", &p).unwrap();
        let (mut whole, ..) = setup();
        let w = whole.execute("object.liquify", &p).unwrap();
        assert_eq!(r["ids"], w["ids"], "prefix {k}");
        assert_eq!((path(&live, a), path(&live, b)), (path(&whole, a), path(&whole, b)), "prefix {k} of {params}");
    }
    assert!(live.liquify_stroke.is_some(), "the drag goes on from the last preview");
    live.commit_interaction().unwrap();
}

#[test]
fn a_stroke_applied_as_it_grows_equals_the_whole_stroke() {
    let path_pts: Vec<Value> = (0..14).map(|i| json!([250 + i * 12, 130 + (i * 37) % 90])).collect();
    previews_match_whole_strokes(json!({"tool": "warp", "width": 70, "height": 50, "angle": 20, "intensity": 0.8}), &path_pts, false);
    previews_match_whole_strokes(json!({"tool": "crystallize", "width": 60, "height": 60, "complexity": 4}), &path_pts, true);
    // Holds (repeated points) and pressure.
    let mut held: Vec<Value> = path_pts.iter().take(5).cloned().collect();
    held.extend([json!([298, 200, 0.4]), json!([298, 200, 0.4]), json!([298, 200, 0.9]), json!([310, 210, 1])]);
    previews_match_whole_strokes(json!({"tool": "pucker", "usePressure": true}), &held, false);
    previews_match_whole_strokes(json!({"tool": "twirl", "rate": 120}), &held, true);
}

#[test]
fn a_changed_brush_or_another_stroke_starts_afresh() {
    let mut s = session();
    let a = rect(&mut s, 100.0, 100.0, 200.0, 200.0);
    s.begin_interaction("Liquify").unwrap();
    s.preview("object.liquify", &json!({"tool": "bloat", "points": [[300, 150], [300, 200]]})).unwrap();
    // Not a continuation (other points, another size): applied to the snapshot, as a fresh call is.
    s.preview("object.liquify", &json!({"tool": "bloat", "points": [[300, 250]], "width": 60})).unwrap();
    let mut t = session();
    rect(&mut t, 100.0, 100.0, 200.0, 200.0);
    t.execute("object.liquify", &json!({"tool": "bloat", "points": [[300, 250]], "width": 60})).unwrap();
    assert_eq!(path(&s, a), path(&t, a));
}
