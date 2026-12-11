//! In isolation mode a tool that looks for art under its gesture changes only the art in the
//! isolated object.

use serde_json::{Value, json};
use vectorcraft_doc::Node;
use vectorcraft_tools::{Mods, PointerEvent, PointerKind};

use super::{rect, session};
use crate::*;

fn run(s: &mut Session, cmd: &str, p: Value) -> Value {
    s.execute(cmd, &p).unwrap_or_else(|e| panic!("{cmd}: {e}"))
}

fn id_of(r: &Value) -> NodeId {
    NodeId(r["id"].as_u64().unwrap())
}

fn node(s: &Session, id: NodeId) -> Option<Node> {
    s.doc().unwrap().doc.node(id).cloned()
}

/// Drags the active tool through `pts`, moved right by `x`.
fn drag(s: &mut Session, x: f64, pts: &[(f64, f64)], mods: Mods) {
    let v = ViewInfo { smart_guides: false, ..Default::default() };
    let (first, last) = (pts[0], pts[pts.len() - 1]);
    let strokes = pts[1..].iter().map(|q| (PointerKind::Drag, *q));
    for (kind, (px, py)) in [(PointerKind::Move, first), (PointerKind::Down, first)].into_iter().chain(strokes).chain([(PointerKind::Up, last)]) {
        s.pointer(&PointerEvent::new(kind, x + px, py).with_mods(mods), v).unwrap();
    }
}

/// What went wrong with each tool checked: nothing, when a tool's edit stays in the isolated group.
#[derive(Default)]
struct Wrong(Vec<String>);

impl Wrong {
    /// Makes `art` twice, at x = 300 and in a group at x = 100, and isolates the group with nothing
    /// selected. `edit` at 300 must leave the art there as it was, and at 100 it must change the
    /// group.
    fn check(&mut self, what: &str, art: impl Fn(&mut Session, f64) -> Vec<NodeId>, edit: impl Fn(&mut Session, f64)) {
        let mut s = session();
        let outside = art(&mut s, 300.0);
        let mut inside = art(&mut s, 100.0);
        inside.push(rect(&mut s, 100.0, 450.0, 10.0, 10.0));
        run(&mut s, "select.set", json!({"ids": inside.iter().map(|id| id.0).collect::<Vec<_>>()}));
        let g = id_of(&run(&mut s, "object.group", json!({})));
        run(&mut s, "object.isolate", json!({"id": g.0}));

        let all = |s: &Session| outside.iter().map(|id| (s.doc().unwrap().doc.parent_of(*id), node(s, *id))).collect::<Vec<_>>();
        let before = all(&s);
        edit(&mut s, 300.0);
        if before != all(&s) {
            self.0.push(format!("{what} changed art outside the isolated group"));
        }
        run(&mut s, "select.none", json!({}));
        let before = node(&s, g);
        edit(&mut s, 100.0);
        if before == node(&s, g) {
            self.0.push(format!("{what} did not change the isolated group"));
        }
    }

    /// [`Wrong::check`] with `tool` dragged through `pts`.
    fn check_tool(&mut self, tool: &str, art: impl Fn(&mut Session, f64) -> Vec<NodeId>, pts: &[(f64, f64)]) {
        self.check(tool, art, |s, x| {
            s.select_tool(tool, ViewInfo::default()).unwrap();
            drag(s, x, pts, Mods::default());
        });
    }

    fn assert_none(self) {
        assert!(self.0.is_empty(), "{:#?}", self.0);
    }
}

/// A red square of side 100 with no stroke.
fn red_square(s: &mut Session, x: f64) -> Vec<NodeId> {
    run(s, "select.none", json!({}));
    run(s, "paint.setFill", json!({"color": "#ff0000", "ids": []}));
    run(s, "paint.setStroke", json!({"none": true, "ids": []}));
    vec![rect(s, x, 100.0, 100.0, 100.0)]
}

fn square(s: &mut Session, x: f64) -> Vec<NodeId> {
    vec![rect(s, x, 100.0, 100.0, 100.0)]
}

#[test]
fn area_tools_leave_art_outside_the_isolated_group() {
    let mut wrong = Wrong::default();
    let across = [(-20.0, 150.0), (50.0, 150.0), (120.0, 150.0)];
    for tool in ["knife", "eraser", "warp"] {
        wrong.check_tool(tool, square, &across);
    }
    wrong.check_tool("blobBrush", red_square, &across);
    wrong.assert_none();
}

#[test]
fn path_tools_leave_art_outside_the_isolated_group() {
    let mut wrong = Wrong::default();
    wrong.check_tool("width", square, &[(50.0, 100.0), (50.0, 90.0), (50.0, 70.0)]);
    wrong.check_tool("cornerTool", square, &[(0.0, 100.0), (10.0, 110.0), (30.0, 130.0)]);
    wrong.check_tool("slideAnchor", square, &[(0.0, 100.0), (20.0, 100.0), (40.0, 100.0)]);
    let line = |s: &mut Session, x: f64| vec![id_of(&run(s, "shape.line", json!({"x1": x, "y1": 100, "x2": x + 100.0, "y2": 100})))];
    wrong.check_tool("extendPath", line, &[(100.0, 100.0), (120.0, 100.0), (150.0, 100.0)]);
    let pair = |s: &mut Session, x: f64| vec![rect(s, x, 100.0, 50.0, 100.0), rect(s, x + 55.0, 100.0, 50.0, 100.0)];
    wrong.check_tool("sharedEdge", pair, &[(52.0, 101.0), (52.0, 101.0)]);
    // Keep Shared Points Together takes along no anchor outside the group.
    let mut s = session();
    let ids = [1, 2].map(|_| rect(&mut s, 100.0, 100.0, 100.0, 100.0));
    run(&mut s, "addon.pathtools.movePointsTogether", json!({"enabled": true}));
    run(&mut s, "object.isolate", json!({"id": ids[1].0}));
    let before = node(&s, ids[0]);
    run(&mut s, "addon.pathtools.slideAnchor", json!({"id": ids[1].0, "anchor": 1, "t": 0.5}));
    if before != node(&s, ids[0]) {
        wrong.0.push("Keep Shared Points Together moved an anchor outside the isolated path".into());
    }
    // An Alt-marquee with the Corner tool cuts every corner inside it, and a drag on a cut corner's
    // marker sizes it.
    wrong.check("cornerTool marquee", square, |s, x| {
        s.select_tool("cornerTool", ViewInfo::default()).unwrap();
        drag(s, x, &[(-20.0, 80.0), (60.0, 150.0), (120.0, 220.0)], Mods { alt: true, ..Default::default() });
    });
    let cut = |s: &mut Session, x: f64| {
        let id = rect(s, x, 100.0, 100.0, 100.0);
        run(s, "addon.pathtools.cornerSet", json!({"items": [{"id": id.0, "anchors": [0]}], "radius": 20, "kind": "round"}));
        vec![id]
    };
    wrong.check_tool("cornerTool", cut, &[(20.0, 120.0), (30.0, 130.0), (40.0, 140.0)]);
    wrong.assert_none();
}

#[test]
fn live_art_tools_leave_art_outside_the_isolated_group() {
    let mut wrong = Wrong::default();
    let mesh = |s: &mut Session, x: f64| {
        let m = rect(s, x, 100.0, 100.0, 100.0);
        run(s, "object.mesh.create", json!({"ids": [m.0], "rows": 1, "cols": 1}));
        vec![m]
    };
    wrong.check_tool("mesh", mesh, &[(0.0, 100.0), (-10.0, 90.0), (-20.0, 80.0)]);

    let live_paint = |s: &mut Session, x: f64| {
        let id = red_square(s, x)[0];
        let g = id_of(&run(s, "livePaint.make", json!({"ids": [id.0]})));
        run(s, "paint.setFill", json!({"color": "#00ff00", "ids": []}));
        vec![g]
    };
    wrong.check_tool("livePaintBucket", live_paint, &[(50.0, 150.0), (50.0, 150.0)]);

    let symbol = |s: &mut Session, x: f64| {
        let id = rect(s, x, 100.0, 100.0, 100.0);
        run(s, "select.set", json!({"ids": [id.0]}));
        vec![id_of(&run(s, "symbol.new", json!({"name": format!("Box at {x}")})))]
    };
    wrong.check("symbol.adjust", symbol, |s, x| {
        run(s, "symbol.adjust", json!({"tool": "size", "points": [[x + 50.0, 150]], "radius": 50, "intensity": 10}));
    });
    wrong.check("symbol.spray", symbol, |s, x| {
        run(s, "symbol.spray", json!({"name": format!("Box at {x}"), "points": [[x + 50.0, 150]], "radius": 50, "alt": true}));
    });
    wrong.check("shaper.scribble", square, |s, x| {
        run(s, "shaper.scribble", json!({"points": [[x + 25.0, 120], [x + 35.0, 130]]}));
    });
    wrong.assert_none();
}

/// With one path of a compound path isolated, the Knife cuts that path and leaves the rest of the
/// compound path as it was.
#[test]
fn knife_cuts_the_isolated_member_of_a_compound_path() {
    let mut s = session();
    let (a, b) = (rect(&mut s, 100.0, 100.0, 100.0, 100.0), rect(&mut s, 300.0, 100.0, 100.0, 100.0));
    run(&mut s, "select.set", json!({"ids": [a.0, b.0]}));
    run(&mut s, "object.compoundPath.make", json!({}));
    run(&mut s, "object.isolate", json!({"id": a.0}));
    let (cut, kept) = (node(&s, a), node(&s, b));
    run(&mut s, "path.knife", json!({"points": [[80, 150], [420, 150]]}));
    assert!(node(&s, a) != cut, "the isolated path is cut");
    assert!(node(&s, b) == kept, "the other path changed");
}

/// A scribble over the art in an isolated group makes the Shaper Group there and stays in isolation
/// mode, and a click does not pick a Shaper Group outside it.
#[test]
fn shaper_stays_in_the_isolated_group() {
    let mut s = session();
    let far = rect(&mut s, 300.0, 100.0, 100.0, 100.0);
    let outside = id_of(&run(&mut s, "shaper.scribble", json!({"ids": [far.0], "points": [[325, 120], [335, 130]]})));
    let (a, b) = (rect(&mut s, 100.0, 100.0, 100.0, 100.0), rect(&mut s, 150.0, 100.0, 100.0, 100.0));
    run(&mut s, "select.set", json!({"ids": [a.0, b.0]}));
    let g = id_of(&run(&mut s, "object.group", json!({})));
    run(&mut s, "object.isolate", json!({"id": g.0}));
    let made = id_of(&run(&mut s, "shaper.scribble", json!({"points": [[110, 120], [130, 130]]})));
    assert_eq!(s.doc().unwrap().doc.parent_of(made), Some(g));
    assert_eq!(s.doc().unwrap().isolation, Some(g));
    assert_eq!(run(&mut s, "shaper.select", json!({"point": [380, 180]}))["id"], Value::Null);
    run(&mut s, "object.exitIsolation", json!({}));
    assert_eq!(run(&mut s, "shaper.select", json!({"point": [380, 180]}))["id"], json!(outside.0));
}
