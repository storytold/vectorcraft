//! Regression tests for isolation-scoped discovery, retained picks and canceled edits.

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
    wrong.assert_none();
}

#[test]
fn warp_leaves_a_selected_rectangle_outside_the_isolated_group() {
    for isolated in [false, true] {
        let mut s = session();
        let outside = rect(&mut s, 300.0, 100.0, 100.0, 100.0);
        let inside = rect(&mut s, 100.0, 100.0, 100.0, 100.0);
        run(&mut s, "select.set", json!({"ids": [inside.0]}));
        let g = id_of(&run(&mut s, "object.group", json!({})));
        if isolated {
            run(&mut s, "object.isolate", json!({"id": g.0}));
        }
        run(&mut s, "select.set", json!({"ids": [outside.0]}));
        let before = node(&s, outside);
        s.select_tool("warp", ViewInfo::default()).unwrap();
        drag(&mut s, 300.0, &[(-20.0, 150.0), (50.0, 150.0), (120.0, 150.0)], Mods::default());
        assert_eq!(node(&s, outside) == before, isolated, "isolated: {isolated}");
    }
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
    // Keep Shared Points Together takes the coincident anchor of the other path along, and leaves it
    // in place when the moved path is isolated.
    for isolated in [false, true] {
        let mut s = session();
        let ids = [1, 2].map(|_| rect(&mut s, 100.0, 100.0, 100.0, 100.0));
        run(&mut s, "addon.pathtools.movePointsTogether", json!({"enabled": true}));
        if isolated {
            run(&mut s, "object.isolate", json!({"id": ids[1].0}));
        }
        let anchor = |s: &Session, id| node(s, id).unwrap().path_data().unwrap().subpaths[0].anchors[1].p;
        let (other, start) = (node(&s, ids[0]), anchor(&s, ids[1]));
        run(&mut s, "addon.pathtools.slideAnchor", json!({"id": ids[1].0, "anchor": 1, "t": 0.5}));
        let moved = anchor(&s, ids[1]);
        if moved.distance(start) < 1.0 {
            wrong.0.push(format!("Slide Anchor did not move the anchor (isolated: {isolated})"));
        }
        if isolated && other != node(&s, ids[0]) {
            wrong.0.push("Keep Shared Points Together moved an anchor outside the isolated path".into());
        }
        if !isolated && anchor(&s, ids[0]).distance(moved) > 1e-6 {
            wrong.0.push("Keep Shared Points Together left the coincident anchor behind without isolation".into());
        }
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

/// With one path of a compound path isolated, the Knife cuts that path and leaves the other
/// member unchanged.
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

/// Makes a compound path of `paths` with fill rule `rule`, with every contour running the way it is
/// given. Returns the compound path and its members.
fn compound_as_drawn<const N: usize>(s: &mut Session, paths: [&str; N], rule: craft_geom::FillRule) -> (NodeId, [NodeId; N]) {
    use vectorcraft_doc::NodeKind;
    let ids = paths.map(|d| id_of(&run(s, "path.create", json!({ "d": d }))));
    let drawn = ids.map(|id| node(s, id).unwrap().path_data().unwrap().clone());
    run(s, "select.set", json!({"ids": ids.map(|id| id.0).as_slice()}));
    let g = id_of(&run(s, "object.compoundPath.make", json!({})));
    let doc = std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().doc);
    let NodeKind::Compound { rule: r, .. } = &mut doc.node_mut(g).unwrap().kind else { panic!("not a compound path") };
    *r = rule;
    for (id, outline) in ids.into_iter().zip(drawn) {
        let NodeKind::Path { path, .. } = &mut doc.node_mut(id).unwrap().kind else { panic!("not a path") };
        *path = outline;
    }
    (g, ids)
}

/// Compound path `g` of paths `a` and `b` ([`compound_as_drawn`]), with `a` isolated. Returns `g` and `b`.
fn compound_with_isolated_member(s: &mut Session, a: &str, b: &str, rule: craft_geom::FillRule) -> (NodeId, NodeId) {
    let (g, [a, b]) = compound_as_drawn(s, [a, b], rule);
    run(s, "object.isolate", json!({"id": a.0}));
    (g, b)
}

/// Whether compound path `g` fills each of `points` under `rule`.
fn compound_fills<const N: usize>(s: &Session, g: NodeId, rule: craft_geom::FillRule, points: [(f64, f64); N]) -> [bool; N] {
    let whole = node(s, g).unwrap();
    let subpaths = whole.children().unwrap().iter().flat_map(|n| n.path_data().unwrap().subpaths.clone()).collect();
    let outline = craft_geom::PathData::new(subpaths).to_bezpath();
    points.map(|(x, y)| craft_geom::hit::fill_contains(&outline, rule, craft_geom::Point::new(x, y)))
}

/// Cutting the isolated outer path of a compound path leaves the hole its other member makes empty,
/// whichever way the outer path runs, also when it has a larger square beside it that runs the
/// other way. A cut through that hole changes nothing.
#[test]
fn knife_keeps_the_hole_of_a_compound_path() {
    use craft_geom::FillRule;
    // The hole runs the other way than the square around it, so it is one under both rules.
    for (outer, hole, pieces) in [
        ("M100 100H200V200H100Z", "M130 130V170H170V130Z", 2),
        ("M100 100V200H200V100Z", "M130 130H170V170H130Z", 2),
        ("M100 100H200V200H100Z M300 100V300H500V100Z", "M130 130V170H170V130Z", 3),
    ] {
        for fill_rule in [FillRule::EvenOdd, FillRule::NonZero] {
            let mut s = session();
            let (g, b) = compound_with_isolated_member(&mut s, outer, hole, fill_rule);
            let filled = |s: &Session| compound_fills(s, g, fill_rule, [(110.0, 110.0), (190.0, 190.0), (145.0, 145.0), (155.0, 155.0)]);
            assert_eq!(filled(&s), [true, true, false, false], "{outer} {fill_rule:?}: before");
            let kept = node(&s, b);
            // Straight through the hole, where the compound path's stroke would show the cut.
            run(&mut s, "path.knife", json!({"points": [[80, 150], [220, 150]]}));
            assert_eq!(node(&s, g).unwrap().children().unwrap().len(), 2, "{outer} {fill_rule:?}: cut through the hole");
            // Beside the hole.
            run(&mut s, "path.knife", json!({"points": [[80, 115], [220, 115]]}));
            assert_eq!(node(&s, g).unwrap().children().unwrap().len(), pieces + 1, "{outer} {fill_rule:?}: the pieces and the hole");
            assert_eq!(filled(&s), [true, true, false, false], "{outer} {fill_rule:?}: after");
            assert_eq!(node(&s, b), kept, "{outer} {fill_rule:?}: the hole");
        }
    }
}

/// One drag across two squares of the isolated member cuts the first square, and leaves the second
/// whole, where it goes through the hole another member makes.
#[test]
fn knife_cuts_the_squares_of_a_member_beside_a_hole() {
    let mut s = session();
    let a = id_of(&run(&mut s, "path.create", json!({"d": "M100 100H200V200H100Z M300 100H400V200H300Z"})));
    let b = id_of(&run(&mut s, "path.create", json!({"d": "M330 130V170H370V130Z"})));
    let g = compound(&mut s, a, b);
    run(&mut s, "object.isolate", json!({"id": a.0}));
    run(&mut s, "path.knife", json!({"points": [[80, 150], [420, 150]]}));
    let whole = node(&s, g).unwrap();
    let pieces = whole.children().unwrap().iter().filter(|n| n.id != b);
    let mut heights: Vec<f64> = pieces.map(|n| n.path_data().unwrap().bounds().unwrap().height().round()).collect();
    heights.sort_by(f64::total_cmp);
    assert_eq!(heights, [50.0, 50.0, 100.0], "two halves of the first square and the second one");
}

/// One drag crosses the isolated square above the hole that another member makes, and comes back
/// through that hole. It cuts off the strip above, and the rest stays whole around the hole.
#[test]
fn knife_cuts_above_a_hole_that_the_same_drag_goes_through() {
    use craft_geom::FillRule::NonZero;
    let mut s = session();
    let (g, b) = compound_with_isolated_member(&mut s, "M100 100H200V200H100Z", "M130 130V170H170V130Z", NonZero);
    run(&mut s, "path.knife", json!({"points": [[80, 115], [220, 115], [220, 150], [80, 150]]}));
    let whole = node(&s, g).unwrap();
    let pieces = whole.children().unwrap().iter().filter(|n| n.id != b);
    let mut heights: Vec<f64> = pieces.map(|n| n.path_data().unwrap().bounds().unwrap().height().round()).collect();
    heights.sort_by(f64::total_cmp);
    assert_eq!(heights, [15.0, 85.0], "the strip above the hole and the rest");
    let points = [(110.0, 110.0), (110.0, 150.0), (190.0, 190.0), (150.0, 150.0)];
    assert_eq!(compound_fills(&s, g, NonZero, points), [true, true, true, false]);
}

/// Two contours of the isolated member share an edge and run opposite ways, so they fill one area.
/// A hole in the larger one stays empty, in either piece.
#[test]
fn knife_keeps_a_hole_beside_a_contour_that_runs_the_other_way() {
    use craft_geom::FillRule::NonZero;
    for (hole, inside) in [("M130 120V160H170V120Z", (150.0, 140.0)), ("M130 300V350H170V300Z", (150.0, 325.0))] {
        let mut s = session();
        let (g, _) = compound_with_isolated_member(&mut s, "M100 100H200V400H100Z M200 100V200H350V100Z", hole, NonZero);
        let points = [(110.0, 110.0), (300.0, 150.0), (150.0, 280.0), inside];
        assert_eq!(compound_fills(&s, g, NonZero, points), [true, true, true, false], "{hole}: before");
        run(&mut s, "path.knife", json!({"points": [[80, 250], [220, 250]]}));
        assert_eq!(node(&s, g).unwrap().children().unwrap().len(), 3, "{hole}: two pieces and the hole");
        assert_eq!(compound_fills(&s, g, NonZero, points), [true, true, true, false], "{hole}: after");
    }
}

/// One drag across two members of a compound path, which cross the same place twice one way and
/// three times the other way. Cutting both would empty it, so the Knife cuts one and warns.
#[test]
fn knife_keeps_the_fill_where_it_cuts_two_members_of_a_compound_path() {
    use craft_geom::FillRule::NonZero;
    let mut s = session();
    // The open member keeps the compound path from being cut as one shape.
    let (twice, thrice) = ("M100 100H200V200H100Z".repeat(2), "M100 100V200H200V100Z".repeat(3));
    let (g, _) = compound_as_drawn(&mut s, [&twice, &thrice, "M300 100H400V200"], NonZero);
    run(&mut s, "select.set", json!({"ids": []}));
    let points = [(150.0, 120.0), (150.0, 180.0)];
    assert_eq!(compound_fills(&s, g, NonZero, points), [true, true], "before");
    let cut = run(&mut s, "path.knife", json!({"points": [[80, 150], [220, 150]]}));
    assert!(cut["warning"].as_str().unwrap().contains("the cut would change what the compound path fills"), "{cut}");
    assert_eq!(cut["ids"].as_array().unwrap().len(), 2, "{cut}");
    assert_eq!(compound_fills(&s, g, NonZero, points), [true, true], "after");
}

/// One piece goes around each point once and all one way. Where the compound path would then fill
/// another area, the Knife returns an error and changes nothing.
#[test]
fn knife_refuses_a_cut_that_changes_the_fill_of_a_compound_path() {
    use craft_geom::FillRule::NonZero;
    for (member, other, points) in [
        // The upper piece has a part that runs each way, with a hole in each.
        ("M100 100H200V400H100Z M200 100V200H350V100Z", "M130 120V160H170V120Z M230 120H270V160H230Z", [[80, 250], [220, 250]]),
        // Two outlines on the same spot keep the area filled that the other member goes around the other way.
        ("M100 100H200V200H100Z M100 100H200V200H100Z", "M130 130V170H170V130Z", [[80, 115], [220, 115]]),
        // The same with a place that is small beside the outline.
        ("M100 100H1100V1100H100Z M100 100H1100V1100H100Z", "M130 130V138H138V130Z", [[80, 115], [1120, 115]]),
    ] {
        let mut s = session();
        let (g, _) = compound_with_isolated_member(&mut s, member, other, NonZero);
        let (before, undo) = (node(&s, g), s.doc().unwrap().history.undo.len());
        let err = s.execute("path.knife", &json!({ "points": points })).unwrap_err().to_string();
        assert!(err.contains("the cut would change what the compound path fills"), "{member}: {err}");
        assert!(node(&s, g) == before, "{member}: the compound path changed");
        assert_eq!(s.doc().unwrap().history.undo.len(), undo, "{member}");
    }
}

/// The other member is too complex to tell which holes it makes in the isolated square. The Knife
/// returns an error and changes nothing.
#[test]
fn knife_refuses_a_member_whose_holes_cannot_be_told() {
    let mut s = session();
    let a = rect(&mut s, 100.0, 100.0, 100.0, 100.0);
    // 1,500 squares on the same spot in that square: more pairs of overlapping segments than a boolean takes.
    let b = id_of(&run(&mut s, "path.create", json!({"d": "M130 130H170V170H130Z".repeat(1500)})));
    let g = compound(&mut s, a, b);
    run(&mut s, "object.isolate", json!({"id": a.0}));
    let (before, undo) = (node(&s, g), s.doc().unwrap().history.undo.len());
    let err = s.execute("path.knife", &json!({"points": [[80, 150], [220, 150]]})).unwrap_err().to_string();
    assert!(err.contains("the cut cannot be made on this art"), "{err}");
    assert!(node(&s, g) == before, "the compound path changed");
    assert_eq!(s.doc().unwrap().history.undo.len(), undo);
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

#[test]
fn split_isolated_path_keeps_all_pieces_reachable() {
    for cmd in ["path.knife", "path.eraseRegion", "path.eraseSegments"] {
        let mut s = session();
        let outside = rect(&mut s, 300.0, 100.0, 100.0, 100.0);
        let a = rect(&mut s, 100.0, 100.0, 100.0, 100.0);
        run(&mut s, "object.isolate", json!({"id": a.0}));
        if cmd == "path.eraseSegments" {
            run(&mut s, "select.set", json!({"ids":[a.0]}));
        }
        let before = node(&s, outside);
        let before_outside = before.clone();
        assert!(s.execute(cmd, &json!({"points": []})).is_err());
        assert_eq!(s.doc().unwrap().isolation, Some(a));
        let mut params = json!({"points": [[80,150],[420,150]]});
        if cmd == "path.eraseRegion" {
            params["size"] = json!(8);
        }
        if cmd == "path.eraseSegments" {
            params["width"] = json!(8);
        }
        run(&mut s, cmd, params);
        assert_eq!(node(&s, outside), before);
        let pieces = s.doc().unwrap().selection.objects.clone();
        assert!(pieces.len() > 1, "{cmd} must split the root");
        assert_eq!(s.doc().unwrap().isolation, None);
        let before: Vec<_> = pieces.iter().map(|id| node(&s, *id)).collect();
        run(&mut s, "path.eraseRegion", json!({"rect": [140,90,10,120]}));
        assert!(pieces.iter().zip(before).all(|(id, before)| node(&s, *id) != before));
        assert_eq!(node(&s, outside), before_outside);
    }
}

fn compound(s: &mut Session, a: NodeId, b: NodeId) -> NodeId {
    run(s, "select.set", json!({"ids": [a.0,b.0]}));
    id_of(&run(s, "object.compoundPath.make", json!({})))
}

#[test]
fn eraser_isolated_open_compound_member_keeps_effective_fill() {
    for params in [
        json!({"rect": [170,120,5,5]}),
        json!({"points": [[172,122]],"size": 5}),
        json!({"points": [[172,122]],"size": 5,"angleMode":"random","angleVariation":10}),
    ] {
        let mut s = session();
        run(&mut s, "paint.setFill", json!({"color":"#ff0000","ids":[]}));
        run(&mut s, "paint.setStroke", json!({"none":true,"ids":[]}));
        let a = id_of(&run(&mut s, "path.create", json!({"d":"M100 100L200 100L200 200"})));
        let b = rect(&mut s, 300.0, 100.0, 100.0, 100.0);
        compound(&mut s, a, b);
        run(&mut s, "object.isolate", json!({"id":a.0}));
        let before = node(&s, a);
        let sibling = node(&s, b);
        assert!(s.execute("path.eraseRegion", &json!({"rect":[170,120,0,5]})).is_err());
        assert_eq!(node(&s, a), before);
        let filled = |s: &Session, x, y| {
            let path = node(s, a).expect("the member survives").path_data().unwrap().to_bezpath();
            craft_geom::hit::fill_contains(&path, craft_geom::FillRule::NonZero, craft_geom::Point::new(x, y))
        };
        assert!(filled(&s, 172.0, 122.0) && filled(&s, 185.0, 130.0), "both points start filled");
        run(&mut s, "path.eraseRegion", params);
        assert!(!filled(&s, 172.0, 122.0), "the erased point is empty");
        assert!(filled(&s, 185.0, 130.0), "the untouched fill remains");
        assert_eq!(node(&s, b), sibling);
    }
}

#[test]
fn eraser_isolated_compound_member_does_not_refill_holes() {
    for (params, fill_rule) in [
        json!({"rect":[140,140,10,10]}),
        json!({"points":[[145,145]],"size":10}),
        json!({"points":[[145,145]],"size":10,"angleMode":"random","angleVariation":10}),
    ]
    .into_iter()
    .flat_map(|params| [craft_geom::FillRule::EvenOdd, craft_geom::FillRule::NonZero].map(|rule| (params.clone(), rule)))
    {
        let mut s = session();
        let a = rect(&mut s, 100.0, 100.0, 100.0, 100.0);
        let b = rect(&mut s, 130.0, 130.0, 40.0, 40.0);
        let g = compound(&mut s, a, b);
        if let vectorcraft_doc::NodeKind::Compound { rule, .. } =
            &mut std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().doc).node_mut(g).unwrap().kind
        {
            *rule = fill_rule;
        }
        run(&mut s, "object.isolate", json!({"id":a.0}));
        let before = node(&s, g);
        run(&mut s, "path.eraseRegion", params);
        assert_eq!(node(&s, g), before, "erasing a hole must do nothing");
        let sibling = node(&s, b);
        run(&mut s, "path.eraseRegion", json!({"rect":[110,110,5,5]}));
        assert_ne!(node(&s, g), before);
        assert_eq!(node(&s, b), sibling);
        run(&mut s, "path.eraseRegion", json!({"rect":[120,120,40,40]}));
        let whole = node(&s, g).unwrap();
        let outline =
            craft_geom::PathData::new(whole.children().unwrap().iter().flat_map(|n| n.path_data().unwrap().subpaths.clone()).collect()).to_bezpath();
        let contains = |x, y| craft_geom::hit::fill_contains(&outline, fill_rule, craft_geom::Point::new(x, y));
        assert!(!contains(145.0, 145.0), "the old hole remains empty after a cutter crosses its boundary");
        assert!(!contains(125.0, 125.0), "the filled part of the cutter is erased");
        assert!(contains(185.0, 185.0), "untouched fill remains");
        assert_eq!(node(&s, b), sibling);
    }
}

#[test]
fn shaper_isolated_original_edits_owning_group() {
    let mut s = session();
    let a = rect(&mut s, 100.0, 100.0, 100.0, 100.0);
    let g = id_of(&run(&mut s, "shaper.scribble", json!({"ids":[a.0],"points":[[120,120],[125,125]]})));
    run(&mut s, "object.isolate", json!({"id":a.0}));
    let before = node(&s, g);
    assert!(s.execute("shaper.scribble", &json!({"ids":[a.0],"points":[[195,180],[205,180]]})).is_err());
    assert_eq!(node(&s, g), before);
    let made = id_of(&run(&mut s, "shaper.scribble", json!({"points":[[195,180],[205,180]]})));
    assert!(node(&s, g).is_none());
    assert!(node(&s, made).unwrap().extras().shaper.is_some());
    assert_eq!(s.doc().unwrap().isolation, None);
}

#[test]
fn shaper_refuses_isolated_compound_members_before_mutation() {
    let mut s = session();
    let a = rect(&mut s, 300.0, 100.0, 100.0, 100.0);
    let b = rect(&mut s, 450.0, 100.0, 100.0, 100.0);
    let g = compound(&mut s, a, b);
    run(&mut s, "object.isolate", json!({"id":a.0}));
    let before = node(&s, g);
    assert!(s.execute("shaper.scribble", &json!({"points":[[320,120],[325,125]]})).is_err());
    assert_eq!(node(&s, g), before);
    run(&mut s, "object.exitIsolation", json!({}));
    run(&mut s, "object.isolate", json!({"id":g.0}));
    assert!(!run(&mut s, "shaper.scribble", json!({"points":[[320,120],[325,125]]}))["id"].is_null());
}

#[test]
fn width_isolated_compound_member_cannot_edit_shared_stroke() {
    let mut s = session();
    let a = rect(&mut s, 100.0, 100.0, 100.0, 100.0);
    let b = rect(&mut s, 300.0, 100.0, 100.0, 100.0);
    let g = compound(&mut s, a, b);
    run(&mut s, "object.isolate", json!({"id":a.0}));
    s.select_tool("width", ViewInfo::default()).unwrap();
    let before = node(&s, g);
    drag(&mut s, 100.0, &[(50.0, 100.0), (50.0, 80.0), (50.0, 70.0)], Mods::default());
    assert_eq!(node(&s, g), before);
    run(&mut s, "object.exitIsolation", json!({}));
    run(&mut s, "object.isolate", json!({"id":g.0}));
    drag(&mut s, 100.0, &[(50.0, 100.0), (50.0, 80.0), (50.0, 70.0)], Mods::default());
    assert_ne!(node(&s, g), before);
}

#[test]
fn bucket_isolated_generated_part_paints_only_that_part() {
    for edge in [false, true] {
        let mut s = session();
        let a = red_square(&mut s, 100.0)[0];
        let b = red_square(&mut s, 200.0)[0];
        let g = id_of(&run(&mut s, "livePaint.make", json!({"ids":[a.0,b.0]})));
        let command = if edge { "livePaint.strokeEdge" } else { "livePaint.fill" };
        let result = run(&mut s, command, json!({"group":g.0,"point":if edge {[150,100]} else {[150,150]}}));
        let part = NodeId(result[if edge { "edge" } else { "face" }].as_u64().unwrap());
        run(&mut s, "object.isolate", json!({"id":part.0}));
        run(&mut s, "paint.setFill", json!({"color":"#00ff00","ids":[]}));
        run(&mut s, "paint.setStroke", json!({"color":"#00ff00","ids":[]}));
        s.select_tool("livePaintBucket", ViewInfo::default()).unwrap();
        let before = node(&s, g).unwrap();
        let y = if edge { 100.0 } else { 150.0 };
        let before_part = node(&s, part);
        assert!(s.execute(command, &json!({"group":g.0,"point":[150,y],"scope":"invalid"})).is_err());
        assert_eq!(node(&s, g).as_ref(), Some(&before));
        drag(&mut s, 0.0, &[(250.0, y), (260.0, y)], Mods { shift: edge, ..Default::default() });
        assert_eq!(node(&s, g).as_ref(), Some(&before));
        drag(&mut s, 0.0, &[(150.0, y), (250.0, y)], Mods { shift: edge, ..Default::default() });
        assert_ne!(node(&s, part), before_part);
        assert!(before.children().unwrap().iter().any(|n| n.id != part));
        for sibling in before.children().unwrap().iter().filter(|n| n.id != part) {
            assert_eq!(node(&s, sibling.id).as_ref(), Some(sibling.as_ref()));
        }
        // Each repeated click paints the part with its own color.
        for (kind, color) in [(PointerKind::DoubleClick, "#0000ff"), (PointerKind::TripleClick, "#ffff00")] {
            run(&mut s, "paint.setFill", json!({"color":color,"ids":[]}));
            run(&mut s, "paint.setStroke", json!({"color":color,"ids":[]}));
            s.pointer(&PointerEvent::new(kind, 150.0, y).with_mods(Mods { shift: edge, ..Default::default() }), ViewInfo::default()).unwrap();
            let painted = node(&s, part).unwrap().appearance;
            let paint = if edge { painted.stroke_paint() } else { painted.fill_paint() };
            assert_eq!(paint, Paint::solid(Color::from_hex(color).unwrap()), "{kind:?}, edge: {edge}");
            for sibling in before.children().unwrap().iter().filter(|n| n.id != part) {
                assert_eq!(node(&s, sibling.id).as_ref(), Some(sibling.as_ref()));
            }
        }
    }
}

#[test]
fn eraser_isolated_member_uses_compound_fill_rule() {
    let mut s = session();
    let a = id_of(&run(&mut s, "path.create", json!({"d":"M100 100H200V200H100Z M130 130H170V170H130Z"})));
    let b = rect(&mut s, 300.0, 100.0, 100.0, 100.0);
    let g = compound(&mut s, a, b);
    if let vectorcraft_doc::NodeKind::Compound { rule, .. } = &mut std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().doc).node_mut(g).unwrap().kind {
        *rule = craft_geom::FillRule::EvenOdd;
    }
    run(&mut s, "object.isolate", json!({"id":a.0}));
    let sibling = node(&s, b);
    let before = node(&s, a);
    run(&mut s, "path.eraseRegion", json!({"rect":[110,110,5,5]}));
    assert_ne!(node(&s, a), before);
    assert_eq!(node(&s, b), sibling);
    let pd = node(&s, a).unwrap().path_data().unwrap().clone();
    assert!(!craft_geom::hit::fill_contains(&pd.to_bezpath(), craft_geom::FillRule::EvenOdd, craft_geom::Point::new(145.0, 145.0)));
    assert!(!craft_geom::hit::fill_contains(&pd.to_bezpath(), craft_geom::FillRule::EvenOdd, craft_geom::Point::new(112.0, 112.0)));
    assert!(craft_geom::hit::fill_contains(&pd.to_bezpath(), craft_geom::FillRule::EvenOdd, craft_geom::Point::new(185.0, 185.0)));
}

#[test]
fn live_paint_commands_limit_drags_and_repeated_clicks_to_isolated_parts() {
    for edge in [false, true] {
        for scope in ["one", "connected", "samePaint"] {
            let mut s = session();
            let a = red_square(&mut s, 100.0)[0];
            let b = red_square(&mut s, 200.0)[0];
            let g = id_of(&run(&mut s, "livePaint.make", json!({"ids":[a.0,b.0]})));
            let command = if edge { "livePaint.strokeEdge" } else { "livePaint.fill" };
            let y = if edge { 100.0 } else { 150.0 };
            let result = run(&mut s, command, json!({"group":g.0,"point":[150,y]}));
            let part = NodeId(result[if edge { "edge" } else { "face" }].as_u64().unwrap());
            run(&mut s, "object.isolate", json!({"id":part.0}));
            let before = node(&s, g).unwrap();
            let before_part = node(&s, part);
            let mut params = json!({"group":g.0,"point":[150,y],"scope":scope,"color":"#00ff00"});
            if scope == "one" {
                params["points"] = json!([[150, y], [250, y]]);
            }
            assert!(s.execute(command, &json!({"group":g.0,"point":[150,y],"scope":"invalid"})).is_err());
            assert_eq!(node(&s, g).as_ref(), Some(&before));
            run(&mut s, command, params);
            assert_ne!(node(&s, part), before_part);
            assert!(before.children().unwrap().iter().any(|n| n.id != part));
            for sibling in before.children().unwrap().iter().filter(|n| n.id != part) {
                assert_eq!(node(&s, sibling.id).as_ref(), Some(sibling.as_ref()));
            }
        }
    }
}

#[test]
fn knife_keeps_container_isolated_when_nested_shaper_faces_are_regenerated() {
    let mut s = session();
    let a = rect(&mut s, 100.0, 100.0, 100.0, 100.0);
    let b = rect(&mut s, 150.0, 100.0, 100.0, 100.0);
    let shaper = id_of(&run(&mut s, "shaper.scribble", json!({"ids":[a.0,b.0],"points":[[110,120],[115,125]]})));
    let marker = rect(&mut s, 400.0, 400.0, 10.0, 10.0);
    run(&mut s, "select.set", json!({"ids":[shaper.0,marker.0]}));
    let group = id_of(&run(&mut s, "object.group", json!({})));
    run(&mut s, "object.isolate", json!({"id":group.0}));
    let before = node(&s, shaper);
    run(&mut s, "path.knife", json!({"points":[[80,150],[270,150]]}));
    assert_ne!(node(&s, shaper), before);
    assert_eq!(s.doc().unwrap().isolation, Some(group));
}

#[test]
fn repeated_cut_previews_restore_scope_with_geometry() {
    for command in ["path.knife", "path.eraseRegion", "path.eraseSegments", "shaper.scribble"] {
        for batch in [false, true] {
            let mut s = session();
            let outside = rect(&mut s, 300.0, 100.0, 100.0, 100.0);
            let root = rect(&mut s, 100.0, 100.0, 100.0, 100.0);
            run(&mut s, "object.isolate", json!({"id":root.0}));
            if command == "path.eraseSegments" {
                run(&mut s, "select.set", json!({"ids":[root.0]}));
            }
            let snapshot = |s: &Session, id| (s.doc().unwrap().doc.parent_of(id), node(s, id));
            let before_outside = snapshot(&s, outside);
            let before_root = snapshot(&s, root);
            let preview = |s: &mut Session, params: Value| {
                if batch {
                    s.preview("command.batch", &json!({"commands":[{"command":command,"params":params}]}))
                } else {
                    s.preview(command, &params)
                }
            };
            let mut short = json!({"points":[[80,150],[220,150]]});
            if command == "path.eraseRegion" {
                short["size"] = json!(8);
            }
            if command == "path.eraseSegments" {
                short["width"] = json!(8);
            }
            let mut long = short.clone();
            long["points"] = json!([[80, 150], [420, 150]]);
            s.begin_interaction("Scoped cut").unwrap();
            preview(&mut s, short).unwrap();
            assert_eq!(s.doc().unwrap().isolation, None);
            assert_ne!(snapshot(&s, root), before_root);
            preview(&mut s, long.clone()).unwrap();
            assert_eq!(snapshot(&s, outside), before_outside, "{command}, batch={batch}: a later preview escaped isolation");
            assert!(preview(&mut s, json!({"points":[]})).is_err());
            s.cancel_interaction().unwrap();
            assert_eq!(snapshot(&s, root), before_root);
            assert_eq!(snapshot(&s, outside), before_outside);
            assert_eq!(s.doc().unwrap().isolation, Some(root));
            s.begin_interaction("Scoped cut").unwrap();
            preview(&mut s, long).unwrap();
            s.commit_interaction().unwrap();
            assert_eq!(s.doc().unwrap().isolation, None);
            assert_eq!(snapshot(&s, outside), before_outside);
        }
    }
}

#[test]
fn canceled_cut_groups_and_joined_scopes_restore_edit_ended_isolation() {
    for command in ["path.knife", "path.eraseRegion", "path.eraseSegments"] {
        for joined in [0, 1, 2] {
            for preview in [false, true] {
                let mut s = session();
                let root = rect(&mut s, 100.0, 100.0, 100.0, 100.0);
                run(&mut s, "object.isolate", json!({"id":root.0}));
                if command == "path.eraseSegments" {
                    run(&mut s, "select.set", json!({"ids":[root.0]}));
                }
                let before = s.doc().unwrap().doc.clone();
                run(&mut s, "edit.undoGroup.begin", json!({}));
                // Join an empty group or one that already has its first edit recorded.
                let scope = if joined > 0 {
                    if joined == 2 {
                        run(&mut s, "paint.setFill", json!({"color":"#00ff00","ids":[root.0]}));
                    }
                    Some(s.begin_undo_scope().unwrap())
                } else {
                    None
                };
                let baseline = s.doc().unwrap().doc.clone();
                let mut params = json!({"points":[[80,150],[220,150]]});
                if command == "path.eraseRegion" {
                    params["size"] = json!(8);
                }
                if command == "path.eraseSegments" {
                    params["width"] = json!(8);
                }
                if preview {
                    s.begin_interaction("Cut").unwrap();
                    s.preview(command, &params).unwrap();
                    s.commit_interaction().unwrap();
                } else {
                    run(&mut s, command, params);
                }
                assert_eq!(s.doc().unwrap().isolation, None);
                if let Some(scope) = scope {
                    s.end_undo_scope(scope, true);
                    assert_eq!(s.doc().unwrap().doc, baseline);
                    assert_eq!(s.doc().unwrap().isolation, Some(root), "{command}, joined scope, preview={preview}");
                }
                run(&mut s, "edit.undoGroup.end", json!({"cancel":true}));
                assert_eq!(s.doc().unwrap().doc, before);
                assert_eq!(s.doc().unwrap().isolation, Some(root), "{command}, preview={preview}");
            }
        }
    }
}

#[test]
fn canceled_cut_previews_do_not_make_groups_restore_explicitly_exited_isolation() {
    let mut s = session();
    let root = rect(&mut s, 100.0, 100.0, 100.0, 100.0);
    run(&mut s, "object.isolate", json!({"id":root.0}));
    s.begin_undo_group();
    s.begin_interaction("Cut").unwrap();
    s.preview("path.knife", &json!({"points":[[80,150],[220,150]]})).unwrap();
    s.cancel_interaction().unwrap();
    run(&mut s, "paint.setFill", json!({"color":"#00ff00","ids":[root.0]}));
    run(&mut s, "object.exitIsolation", json!({}));
    s.end_undo_group(true);
    assert_eq!(s.doc().unwrap().isolation, None);
}

#[test]
fn canceling_edits_preserves_later_explicit_isolation_choices() {
    for command in ["path.knife", "path.eraseRegion", "path.eraseSegments", "edit.clear"] {
        for joined in [false, true] {
            for choice in ["other", "exit", "otherThenExit", "failed"] {
                let mut s = session();
                let other = rect(&mut s, 300.0, 100.0, 100.0, 100.0);
                let root = rect(&mut s, 100.0, 100.0, 100.0, 100.0);
                run(&mut s, "object.isolate", json!({"id":root.0}));
                if command == "path.eraseSegments" {
                    run(&mut s, "select.set", json!({"ids":[root.0]}));
                }
                let before = s.doc().unwrap().doc.clone();
                s.begin_undo_group();
                let scope = joined.then(|| s.begin_undo_scope().unwrap());
                let mut params = json!({"points":[[80,150],[220,150]]});
                if command == "path.eraseRegion" {
                    params["size"] = json!(8);
                }
                if command == "path.eraseSegments" {
                    params["width"] = json!(8);
                }
                if command == "edit.clear" {
                    params = json!({"ids":[root.0]});
                }
                run(&mut s, command, params);
                assert_eq!(s.doc().unwrap().isolation, None);
                let expected = match choice {
                    "other" | "otherThenExit" => {
                        run(&mut s, "object.isolate", json!({"id":other.0}));
                        if choice == "otherThenExit" {
                            run(&mut s, "object.exitIsolation", json!({"all":true}));
                            None
                        } else {
                            Some(other)
                        }
                    }
                    "exit" => {
                        run(&mut s, "object.exitIsolation", json!({"all":true}));
                        None
                    }
                    _ => {
                        assert!(s.execute("object.isolate", &json!({"id":u64::MAX})).is_err());
                        assert!(s.execute("object.exitIsolation", &json!({"all":"invalid"})).is_err());
                        Some(root)
                    }
                };
                if let Some(scope) = scope {
                    s.end_undo_scope(scope, true);
                    assert_eq!(s.doc().unwrap().isolation, expected, "{command}, {choice}: joined scope");
                }
                s.end_undo_group(true);
                assert_eq!(s.doc().unwrap().doc, before);
                assert_eq!(s.doc().unwrap().isolation, expected, "{command}, {choice}: group");
            }
        }
    }
}

#[test]
fn bucket_both_paints_falls_through_to_isolated_face_near_edge() {
    for kind in [PointerKind::Down, PointerKind::DoubleClick, PointerKind::TripleClick] {
        let mut s = session();
        let a = red_square(&mut s, 100.0)[0];
        let b = red_square(&mut s, 200.0)[0];
        let g = id_of(&run(&mut s, "livePaint.make", json!({"ids":[a.0,b.0]})));
        let result = run(&mut s, "livePaint.fill", json!({"group":g.0,"point":[150,150]}));
        let face = NodeId(result["face"].as_u64().unwrap());
        run(&mut s, "object.isolate", json!({"id":face.0}));
        run(&mut s, "paint.setFill", json!({"color":"#00ff00","ids":[]}));
        run(&mut s, "paint.setStroke", json!({"color":"#0000ff","ids":[]}));
        s.select_tool("livePaintBucket", ViewInfo::default()).unwrap();
        s.set_tool_option("paintFills", &json!(true));
        s.set_tool_option("paintStrokes", &json!(true));
        let before = node(&s, g).unwrap();
        let before_face = node(&s, face);
        s.pointer(&PointerEvent::new(kind, 150.0, 102.0), ViewInfo::default()).unwrap();
        if kind == PointerKind::Down {
            s.pointer(&PointerEvent::new(PointerKind::Up, 150.0, 102.0), ViewInfo::default()).unwrap();
        }
        assert_ne!(node(&s, face), before_face, "{kind:?}: the eligible face must be painted");
        for sibling in before.children().unwrap().iter().filter(|n| n.id != face) {
            assert_eq!(node(&s, sibling.id).as_ref(), Some(sibling.as_ref()));
        }
    }
}

#[test]
fn canceled_shaper_group_restores_isolated_original() {
    for joined in [false, true] {
        let mut s = session();
        let original = rect(&mut s, 100.0, 100.0, 100.0, 100.0);
        run(&mut s, "shaper.scribble", json!({"ids":[original.0],"points":[[120,120],[125,125]]}));
        run(&mut s, "object.isolate", json!({"id":original.0}));
        let before = s.doc().unwrap().doc.clone();
        s.begin_undo_group();
        let scope = joined.then(|| s.begin_undo_scope().unwrap());
        run(&mut s, "shaper.scribble", json!({"points":[[195,180],[205,180]]}));
        assert_eq!(s.doc().unwrap().isolation, None);
        if let Some(scope) = scope {
            s.end_undo_scope(scope, true);
            assert_eq!(s.doc().unwrap().isolation, Some(original));
        }
        s.end_undo_group(true);
        assert_eq!(s.doc().unwrap().doc, before);
        assert_eq!(s.doc().unwrap().isolation, Some(original));
    }
}

#[test]
fn blob_brush_merges_the_original_inside_path() {
    let mut s = session();
    let outside = red_square(&mut s, 300.0)[0];
    let inside = red_square(&mut s, 100.0)[0];
    let marker = rect(&mut s, 100.0, 450.0, 10.0, 10.0);
    run(&mut s, "select.set", json!({"ids":[inside.0,marker.0]}));
    let group = id_of(&run(&mut s, "object.group", json!({})));
    run(&mut s, "object.isolate", json!({"id":group.0}));
    let before_outside = (s.doc().unwrap().doc.parent_of(outside), node(&s, outside));
    let before_inside = node(&s, inside).unwrap().path_data().unwrap().clone();
    s.select_tool("blobBrush", ViewInfo::default()).unwrap();
    let across = [(-20.0, 150.0), (50.0, 150.0), (120.0, 150.0)];
    drag(&mut s, 300.0, &across, Mods::default());
    assert_eq!((s.doc().unwrap().doc.parent_of(outside), node(&s, outside)), before_outside);
    drag(&mut s, 100.0, &across, Mods::default());
    assert_ne!(node(&s, inside).unwrap().path_data().unwrap(), &before_inside);
    assert_eq!(s.doc().unwrap().doc.parent_of(inside), Some(group));
    assert_eq!((s.doc().unwrap().doc.parent_of(outside), node(&s, outside)), before_outside);
}

#[test]
fn symbol_restack_stays_inside_the_isolated_parent() {
    for backward in [false, true] {
        let mut s = session();
        rect(&mut s, 100.0, 100.0, 100.0, 100.0);
        let a = id_of(&run(&mut s, "symbol.new", json!({"name":"Box"})));
        let b = id_of(&run(&mut s, "symbol.place", json!({"name":"Box","x":150,"y":150})));
        let isolated = if backward { b } else { a };
        run(&mut s, "object.isolate", json!({"id":isolated.0}));
        let before = s.doc().unwrap().doc.clone();
        let params = json!({"tool":"shift","shift":true,"alt":backward,"points":[[150,150]],"radius":200});
        assert_eq!(run(&mut s, "symbol.adjust", params.clone())["count"], json!(0));
        assert_eq!(s.doc().unwrap().doc, before);
        run(&mut s, "object.exitIsolation", json!({"all":true}));
        run(&mut s, "select.set", json!({"ids":[a.0,b.0]}));
        let group = id_of(&run(&mut s, "object.group", json!({})));
        run(&mut s, "object.isolate", json!({"id":group.0}));
        run(&mut s, "select.set", json!({"ids":[isolated.0]}));
        let before = node(&s, group);
        assert!(s.execute("symbol.adjust", &json!({"tool":"shift","shift":"invalid"})).is_err());
        assert_eq!(node(&s, group), before);
        assert_eq!(run(&mut s, "symbol.adjust", params)["count"], json!(1));
        assert_ne!(node(&s, group), before);
    }
}

#[test]
fn bucket_chooses_the_nearest_isolated_edge_before_outside_edges() {
    for gesture in [false, true] {
        let mut s = session();
        let a = red_square(&mut s, 100.0)[0];
        let b = red_square(&mut s, 102.0)[0];
        let group = id_of(&run(&mut s, "livePaint.make", json!({"ids":[a.0,b.0]})));
        let edge = NodeId(run(&mut s, "livePaint.strokeEdge", json!({"group":group.0,"point":[100,150]}))["edge"].as_u64().unwrap());
        run(&mut s, "object.isolate", json!({"id":edge.0}));
        let before = node(&s, group).unwrap();
        let before_edge = node(&s, edge);
        assert!(s.execute("livePaint.strokeEdge", &json!({"group":group.0,"point":[102,150],"tolerance":0.1})).is_err());
        assert_eq!(node(&s, group).as_ref(), Some(&before));
        if gesture {
            run(&mut s, "paint.setStroke", json!({"color":"#00ff00","ids":[]}));
            s.select_tool("livePaintBucket", ViewInfo::default()).unwrap();
            drag(&mut s, 0.0, &[(102.0, 150.0), (102.0, 150.0)], Mods { shift: true, ..Default::default() });
        } else {
            let result = run(&mut s, "livePaint.strokeEdge", json!({"group":group.0,"point":[102,150],"tolerance":4,"color":"#00ff00"}));
            assert_eq!(result["edge"], json!(edge.0));
            assert_eq!(result["count"], json!(1));
        }
        assert_ne!(node(&s, edge), before_edge);
        for sibling in before.children().unwrap().iter().filter(|n| n.id != edge) {
            assert_eq!(node(&s, sibling.id).as_ref(), Some(sibling.as_ref()));
        }
    }
}

#[test]
fn shaper_enumerates_isolated_containers_with_live_effects() {
    for layer in [false, true] {
        let mut s = session();
        let a = rect(&mut s, 100.0, 100.0, 100.0, 100.0);
        let b = rect(&mut s, 150.0, 100.0, 100.0, 100.0);
        let root = if layer {
            s.doc().unwrap().doc.parent_of(a).unwrap()
        } else {
            run(&mut s, "select.set", json!({"ids":[a.0,b.0]}));
            id_of(&run(&mut s, "object.group", json!({})))
        };
        let effect = vectorcraft_doc::Effect { id: "stylize.dropShadow".into(), params: json!({"x":4,"y":0}), visible: true };
        std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().doc).node_mut(root).unwrap().appearance.effects.push(effect.clone());
        run(&mut s, "object.isolate", json!({"id":root.0}));
        let before = node(&s, root);
        assert!(s.execute("shaper.scribble", &json!({"points":[]})).is_err());
        assert_eq!(node(&s, root), before);
        assert!(run(&mut s, "shaper.scribble", json!({"points":[[800,800],[810,810]]}))["id"].is_null());
        assert_eq!(node(&s, root), before);
        let made = id_of(&run(&mut s, "shaper.scribble", json!({"points":[[110,120],[130,130]]})));
        assert_eq!(s.doc().unwrap().doc.parent_of(made), Some(root));
        assert_eq!(node(&s, root).unwrap().appearance.effects, vec![effect]);
        assert_eq!(s.doc().unwrap().isolation, Some(root));
    }
}

#[test]
fn canceled_deletion_restores_choices_made_before_it_and_discards_missing_roots() {
    for joined in [false, true] {
        for choice in ["repeat", "otherBefore", "newBefore", "new", "existing", "exit", "failed"] {
            let mut s = session();
            let other = rect(&mut s, 300.0, 100.0, 100.0, 100.0);
            let root = rect(&mut s, 100.0, 100.0, 100.0, 100.0);
            run(&mut s, "object.isolate", json!({"id":root.0}));
            let before = s.doc().unwrap().doc.clone();
            s.begin_undo_group();
            let scope = joined.then(|| s.begin_undo_scope().unwrap());
            let deleted = match choice {
                "otherBefore" => other,
                "newBefore" => {
                    run(&mut s, "object.exitIsolation", json!({"all":true}));
                    rect(&mut s, 500.0, 100.0, 100.0, 100.0)
                }
                _ => root,
            };
            run(&mut s, "object.isolate", json!({"id":deleted.0}));
            run(&mut s, "edit.clear", json!({"ids":[deleted.0]}));
            assert_eq!(s.doc().unwrap().isolation, None);
            let expected = match choice {
                "otherBefore" => Some(other),
                "new" => {
                    let new = rect(&mut s, 500.0, 100.0, 100.0, 100.0);
                    run(&mut s, "object.isolate", json!({"id":new.0}));
                    Some(root)
                }
                "existing" => {
                    run(&mut s, "object.isolate", json!({"id":other.0}));
                    Some(other)
                }
                "exit" => {
                    run(&mut s, "object.exitIsolation", json!({"all":true}));
                    None
                }
                "failed" => {
                    assert!(s.execute("object.isolate", &json!({"id":u64::MAX})).is_err());
                    Some(root)
                }
                _ => Some(root),
            };
            if let Some(scope) = scope {
                s.end_undo_scope(scope, true);
                assert_eq!(s.doc().unwrap().isolation, expected, "scope: {choice}");
            }
            s.end_undo_group(true);
            assert_eq!(s.doc().unwrap().doc, before);
            assert_eq!(s.doc().unwrap().isolation, expected, "group: {choice}");
        }
    }
}

#[test]
fn canceled_mode_exits_restore_editing_layer_isolation() {
    for mode in ["pattern", "mask", "symbol"] {
        for joined in [false, true] {
            let mut s = session();
            let outside = rect(&mut s, 500.0, 100.0, 100.0, 100.0);
            let art = rect(&mut s, 100.0, 100.0, 100.0, 100.0);
            let exit = match mode {
                "pattern" => {
                    run(&mut s, "object.pattern.make", json!({"ids":[art.0],"name":"Tiles"}));
                    "object.pattern.done"
                }
                "mask" => {
                    let mask = rect(&mut s, 100.0, 100.0, 50.0, 100.0);
                    run(&mut s, "transparency.makeOpacityMask", json!({"ids":[art.0,mask.0]}));
                    run(&mut s, "transparency.editOpacityMask", json!({"id":art.0}));
                    "transparency.stopEditingOpacityMask"
                }
                _ => {
                    run(&mut s, "symbol.new", json!({"name":"Box"}));
                    run(&mut s, "symbol.edit", json!({"name":"Box"}));
                    "symbol.exitEditing"
                }
            };
            let before = s.doc().unwrap().doc.clone();
            let isolation = s.doc().unwrap().isolation;
            assert!(isolation.is_some());
            s.begin_undo_group();
            let scope = joined.then(|| s.begin_undo_scope().unwrap());
            // Ensure an explicit symbol exit retains an edit rather than dropping the entry step.
            let editing_art = rect(&mut s, 250.0, 100.0, 10.0, 10.0);
            assert!(s.execute("object.isolate", &json!({"id":u64::MAX})).is_err());
            assert!(node(&s, editing_art).is_some());
            run(&mut s, exit, json!({}));
            if let Some(scope) = scope {
                s.end_undo_scope(scope, true);
                assert_eq!(s.doc().unwrap().isolation, isolation, "scope: {mode}");
            }
            s.end_undo_group(true);
            assert_eq!(s.doc().unwrap().doc, before, "{mode}");
            assert_eq!(s.doc().unwrap().isolation, isolation, "{mode}");
            let outside_before = node(&s, outside);
            run(&mut s, "select.none", json!({}));
            run(&mut s, "path.knife", json!({"points":[[480,150],[620,150]]}));
            assert_eq!(node(&s, outside), outside_before, "{mode}");
        }
    }
}

fn check_canceled_symbol_mode_change(automatic_exit: bool) {
    for joined in [false, true] {
        let mut s = session();
        rect(&mut s, 300.0, 100.0, 100.0, 100.0);
        run(&mut s, "symbol.new", json!({"name":"Box"}));
        let root = if automatic_exit {
            let result = run(&mut s, "symbol.edit", json!({"name":"Box"}));
            let layer = NodeId(result["layer"].as_u64().unwrap());
            node(&s, layer).unwrap().children().unwrap()[0].id
        } else {
            rect(&mut s, 100.0, 100.0, 100.0, 100.0)
        };
        run(&mut s, "object.isolate", json!({"id":root.0}));
        let before = s.doc().unwrap().doc.clone();
        s.begin_undo_group();
        let scope = joined.then(|| s.begin_undo_scope().unwrap());
        if automatic_exit {
            run(&mut s, "symbol.delete", json!({"name":"Box"}));
        } else {
            run(&mut s, "path.knife", json!({"points":[[80,150],[220,150]]}));
            run(&mut s, "symbol.edit", json!({"name":"Box"}));
        }
        if let Some(scope) = scope {
            s.end_undo_scope(scope, true);
            assert_eq!(s.doc().unwrap().isolation, Some(root));
        }
        s.end_undo_group(true);
        assert_eq!(s.doc().unwrap().doc, before);
        assert_eq!(s.doc().unwrap().isolation, Some(root));
    }
}

#[test]
fn canceled_symbol_entry_restores_the_prior_scope() {
    check_canceled_symbol_mode_change(false);
}

#[test]
fn canceled_automatic_symbol_exit_restores_the_prior_scope() {
    check_canceled_symbol_mode_change(true);
}

/// Two groups of two squares each, the first one isolated. → the session, a square of the isolated group and the other
/// group.
fn isolated_group_beside_another() -> (Session, NodeId, NodeId) {
    let mut s = session();
    let [(inside, isolated), (_, other)] = [100.0, 300.0].map(|x| {
        let squares = [x, x + 60.0].map(|x| rect(&mut s, x, 100.0, 50.0, 50.0));
        run(&mut s, "select.set", json!({"ids": [squares[0].0, squares[1].0]}));
        (squares[0], id_of(&run(&mut s, "object.group", json!({}))))
    });
    run(&mut s, "object.isolate", json!({"id": isolated.0}));
    (s, inside, other)
}

/// A batch that moves `inside` 10 to the right and then isolates `next`, or leaves isolation mode for None.
fn move_and_isolate(inside: NodeId, next: Option<NodeId>) -> Value {
    let last = match next {
        Some(id) => json!({"command": "object.isolate", "params": {"id": id.0}}),
        None => json!({"command": "object.exitIsolation"}),
    };
    json!({"commands": [{"command": "object.move", "params": {"ids": [inside.0], "dx": 10, "dy": 0}}, last]})
}

/// The left edge of object `id`.
fn left_of(s: &Session, id: NodeId) -> Option<f64> {
    Some(node(s, id)?.geometric_bounds()?.x0)
}

/// A batch that edits the isolated group and then isolates another group or leaves isolation mode is one undo step. Its
/// Undo gives the document from before the batch.
#[test]
fn a_batch_that_edits_and_then_changes_isolation_is_one_undo_step() {
    for isolates_another in [true, false] {
        let (mut s, inside, other) = isolated_group_beside_another();
        let next = isolates_another.then_some(other);
        let st = s.doc().unwrap();
        let (before, steps) = (st.doc.clone(), st.history.undo.len());
        run(&mut s, "command.batch", move_and_isolate(inside, next));
        let st = s.doc().unwrap();
        let after = st.doc.clone();
        assert_eq!((st.isolation, st.history.undo.len()), (next, steps + 1));
        assert_eq!(left_of(&s, inside), Some(110.0), "{next:?}");
        run(&mut s, "edit.undo", json!({}));
        assert_eq!(s.doc().unwrap().doc, before, "{next:?}: Undo");
        run(&mut s, "edit.redo", json!({}));
        assert_eq!(s.doc().unwrap().doc, after, "{next:?}: Redo");
    }
}

/// Canceling the preview of such a batch takes its edits back and adds no undo step.
#[test]
fn canceling_the_preview_of_a_batch_that_changes_isolation_takes_its_edits_back() {
    for isolates_another in [true, false] {
        let (mut s, inside, other) = isolated_group_beside_another();
        let next = isolates_another.then_some(other);
        let st = s.doc().unwrap();
        let (before, steps) = (st.doc.clone(), st.history.undo.len());
        s.begin_interaction("Batch").unwrap();
        s.preview("command.batch", &move_and_isolate(inside, next)).unwrap();
        assert_eq!(left_of(&s, inside), Some(110.0), "{next:?}: the preview");
        s.cancel_interaction().unwrap();
        let st = s.doc().unwrap();
        assert_eq!(st.history.undo.len(), steps, "{next:?}");
        assert_eq!(st.doc, before, "{next:?}");
    }
}

#[test]
fn canceled_creation_clears_isolation_without_a_prior_root() {
    let mut s = session();
    s.begin_undo_group();
    let new = rect(&mut s, 100.0, 100.0, 100.0, 100.0);
    run(&mut s, "object.isolate", json!({"id":new.0}));
    s.end_undo_group(true);
    assert_eq!(s.doc().unwrap().isolation, None);
    assert!(node(&s, new).is_none());
    let reachable = rect(&mut s, 100.0, 100.0, 100.0, 100.0);
    run(&mut s, "select.none", json!({}));
    let before = node(&s, reachable);
    run(&mut s, "path.knife", json!({"points":[[80,150],[220,150]]}));
    assert_ne!(node(&s, reachable), before);
}
