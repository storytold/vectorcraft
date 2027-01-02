//! Tests for Pathfinder panel › Trap (`object.pathfinder.trap`).

use craft_geom::{Affine, Point, Rect};
use serde_json::{Value, json};
use vectorcraft_color::{Color, Gradient, GradientKind, GradientPaint, GradientStop, Paint};
use vectorcraft_doc::{AppearanceItem, CharStyle, Effect, FillLayer, Node, NodeKind, TextObject, TextRun};

use crate::*;

const YELLOW: Color = Color::Cmyk { c: 0.0, m: 0.0, y: 1.0, k: 0.0 };
const BLUE: Color = Color::Cmyk { c: 1.0, m: 0.6, y: 0.0, k: 0.0 };

/// A yellow rectangle (0..50) abutting a blue one (50..100), both 40 pt tall, both selected.
fn abutting() -> (Session, NodeId, NodeId) {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 400, "height": 300})).unwrap();
    let mut rect = |x: f64, c: Color| {
        let id = NodeId(s.execute("shape.rectangle", &json!({"x": x, "y": 0, "width": 50, "height": 40})).unwrap()["id"].as_u64().unwrap());
        s.edit("fill", |d, _| {
            if let Some(n) = d.node_mut(id) {
                n.appearance.set_fill(Paint::solid(c));
            }
            Ok(())
        })
        .unwrap();
        id
    };
    let (a, b) = (rect(0.0, YELLOW), rect(50.0, BLUE));
    s.execute("select.set", &json!({"ids": [a.0, b.0]})).unwrap();
    (s, a, b)
}

fn ids(v: &Value) -> Vec<NodeId> {
    v["ids"].as_array().unwrap().iter().map(|x| NodeId(x.as_u64().unwrap())).collect()
}

fn node(s: &Session, id: NodeId) -> Node {
    s.doc().unwrap().doc.node(id).cloned().unwrap()
}

fn near(a: f64, b: f64) -> bool {
    (a - b).abs() < 0.02
}

/// The box of the letters of `text` as they are laid out, which a gradient without a place fits.
fn laid_out(text: &TextObject) -> Rect {
    vectorcraft_text::layout(vectorcraft_text::FontDb::global(), text).bounds
}

/// The traps of the trap group the command made.
fn traps(s: &Session, v: &Value) -> Vec<Node> {
    let g = node(s, ids(v)[0]);
    assert!(matches!(g.kind, NodeKind::Group { .. }));
    g.children().unwrap().iter().map(|c| (**c).clone()).collect()
}

#[test]
fn trap_spreads_the_lighter_colour_into_the_darker_along_the_shared_edge() {
    let (mut s, a, b) = abutting();
    let before = s.doc().unwrap().doc.clone();
    let undo_len = s.doc().unwrap().history.undo.len();
    let r = s.execute("object.pathfinder.trap", &json!({"thickness": 2, "tintReduction": 100})).unwrap();
    let t = traps(&s, &r);
    assert_eq!(t.len(), 1);
    let bb = t[0].geometric_bounds().unwrap();
    assert!(near(bb.x0, 50.0) && near(bb.x1, 52.0) && near(bb.y0, 0.0) && near(bb.y1, 40.0), "2 pt into the blue: {bb:?}");
    let fill = t[0].appearance.fill().unwrap();
    assert_eq!(fill.paint.color(), Some(YELLOW), "filled with the lighter colour");
    assert!(fill.overprint, "set to overprint");
    assert!(t[0].appearance.stroke_paint().is_none());
    // The originals stay; the traps sit directly above the topmost one and are selected.
    let st = s.doc().unwrap();
    assert_eq!(node(&s, a), *before.node(a).unwrap());
    assert_eq!(node(&s, b), *before.node(b).unwrap());
    let (parent, ib, _) = st.doc.position(b).unwrap();
    let (gparent, ig, _) = st.doc.position(ids(&r)[0]).unwrap();
    assert_eq!((gparent, ig), (parent, ib + 1));
    assert_eq!(st.selection.objects, ids(&r));
    // One undo step.
    assert_eq!(st.history.undo.len(), undo_len + 1);
    s.execute("edit.undo", &json!({})).unwrap();
    assert_eq!(s.doc().unwrap().doc, before);
}

#[test]
fn height_width_and_tint_reduction_shape_and_tint_the_trap() {
    let (mut s, _, _) = abutting();
    let r = s.execute("object.pathfinder.trap", &json!({"thickness": "1 pt", "tintReduction": 25})).unwrap();
    let t = traps(&s, &r);
    let [_, _, y, _] = t[0].appearance.fill_paint().color().unwrap().to_cmyk();
    assert!((y - 0.25).abs() < 1e-4, "yellow at 25%: {y}");
    let bb = t[0].geometric_bounds().unwrap();
    assert!(near(bb.x1, 51.0), "{bb:?}");
}

#[test]
fn reverse_traps_spread_the_darker_colour_into_the_lighter() {
    let (mut s, _, _) = abutting();
    let r = s.execute("object.pathfinder.trap", &json!({"thickness": 2, "tintReduction": 100, "reverseTraps": true})).unwrap();
    let t = traps(&s, &r);
    let bb = t[0].geometric_bounds().unwrap();
    assert!(near(bb.x0, 48.0) && near(bb.x1, 50.0), "2 pt into the yellow: {bb:?}");
    assert_eq!(t[0].appearance.fill_paint().color(), Some(BLUE));
}

/// The fill of a trap has the opacity of the object it spreads from, times that of the object's fill, and not
/// that of the object it lies on.
#[test]
fn a_trap_has_the_opacity_of_the_object_it_spreads() {
    for (reverse, want) in [(false, 0.25), (true, 0.75)] {
        let (mut s, a, b) = abutting();
        s.edit("opacity", |d, _| {
            d.node_mut(b).unwrap().opacity = 0.75;
            let yellow = d.node_mut(a).unwrap();
            yellow.opacity = 0.5;
            for item in &mut yellow.appearance.items {
                if let AppearanceItem::Fill(f) = item {
                    f.opacity = 0.5;
                }
            }
            Ok(())
        })
        .unwrap();
        let r = s.execute("object.pathfinder.trap", &json!({"thickness": 2, "reverseTraps": reverse})).unwrap();
        let t = traps(&s, &r);
        assert_eq!(t.len(), 1);
        assert_eq!((t[0].appearance.fill().unwrap().opacity, t[0].opacity), (want, 1.0), "reversed: {reverse}");
    }
}

/// When the strip along an edge can't be made, the command says why, and the document stays as it is.
#[test]
fn a_trap_that_cannot_be_made_is_an_error() {
    let (mut s, a, b) = abutting();
    // 2,000 thin bars next to each other. A trap as wide as all of them would have outlines that cross too often.
    let bar = |i: u32| craft_geom::shapes::rectangle(Rect::new(f64::from(i) * 0.5, 0.0, f64::from(i) * 0.5 + 0.25, 550.0)).subpaths;
    let bars = craft_geom::PathData::new((0..2000).flat_map(bar).collect());
    let beside = craft_geom::shapes::rectangle(Rect::new(-10.0, 0.0, 0.0, 550.0));
    s.edit("shapes", |d, _| {
        for (id, shape) in [(a, bars), (b, beside)] {
            d.node_mut(id).unwrap().kind =
                NodeKind::Path { path: shape, rule: craft_geom::FillRule::NonZero, live: None, clipping: false, guide: false };
        }
        Ok(())
    })
    .unwrap();
    let (before, undo) = (s.doc().unwrap().doc.clone(), s.doc().unwrap().history.undo.len());
    let e = s.execute("object.pathfinder.trap", &json!({"thickness": 1000})).unwrap_err().to_string();
    assert!(e.contains("too often to combine"), "{e}");
    assert_eq!((&s.doc().unwrap().doc, s.doc().unwrap().history.undo.len()), (&before, undo));
}

/// No trap where it would take ink away or add none: at white, and between yellow and a red with as much
/// yellow, also from a global swatch. The error does not say that the colors don't meet. The yellow of a spot
/// swatch is another ink.
#[test]
fn a_trap_that_adds_no_ink_is_not_made() {
    let red = Color::Cmyk { c: 0.0, m: 1.0, y: 1.0, k: 0.0 };
    let linked = Paint::Solid { color: YELLOW, swatch: Some("Sun".into()), tint: 1.0 };
    for (what, fill, beside, spot, made) in [
        ("white and blue", Paint::solid(Color::Cmyk { c: 0.0, m: 0.0, y: 0.0, k: 0.0 }), BLUE, false, false),
        ("yellow and red", Paint::solid(YELLOW), red, false, false),
        ("a global yellow and red", linked.clone(), red, false, false),
        ("a spot yellow and red", linked, red, true, true),
    ] {
        let (mut s, a, b) = abutting();
        s.edit("colors", |d, _| {
            d.swatches.push(vectorcraft_color::Swatch { name: "Sun".into(), paint: Paint::solid(YELLOW), global: true, spot });
            d.node_mut(a).unwrap().appearance.set_fill(fill.clone());
            d.node_mut(b).unwrap().appearance.set_fill(Paint::solid(beside));
            Ok(())
        })
        .unwrap();
        let before = s.doc().unwrap().doc.clone();
        let error = s.execute("object.pathfinder.trap", &json!({"thickness": 2})).err().map(|e| e.to_string());
        assert_eq!(error.is_none(), made, "{what}: {error:?}");
        assert!(error.as_ref().is_none_or(|e| e.contains("a trap is not needed")), "{what}: {error:?}");
        assert_eq!(s.doc().unwrap().doc != before, made, "{what}");
    }
}

/// At a Tint Reduction of 0%, a trap adds no ink to either of two colors that meet, and the error gives that
/// reason. The document stays as it is. At 1%, there is a trap.
#[test]
fn a_tint_reduction_of_zero_is_the_reason_for_no_trap() {
    for reverse in [false, true] {
        let (mut s, _, _) = abutting();
        let (before, undo_len) = (s.doc().unwrap().doc.clone(), s.doc().unwrap().history.undo.len());
        let e = s.execute("object.pathfinder.trap", &json!({"tintReduction": 0, "reverseTraps": reverse})).unwrap_err().to_string();
        assert!(e.contains("Tint Reduction of 0%"), "{e}");
        assert_eq!((&s.doc().unwrap().doc, s.doc().unwrap().history.undo.len()), (&before, undo_len));
        let r = s.execute("object.pathfinder.trap", &json!({"tintReduction": 1, "reverseTraps": reverse})).unwrap();
        assert_eq!(traps(&s, &r).len(), 1, "reversed: {reverse}");
    }
}

/// A freeform gradient and Registration make no traps. The error names them when the colors meet only at one of
/// them, and when fewer than two other fills are selected. The document stays as it is.
#[test]
fn a_fill_that_makes_no_traps_is_the_reason_for_no_trap() {
    let stops = vec![GradientStop::new(0.0, YELLOW), GradientStop::new(1.0, BLUE)];
    let freeform = Paint::Gradient(Box::new(GradientPaint::new(Gradient::new(GradientKind::Freeform, stops))));
    let registration = Paint::Solid { color: Color::BLACK, swatch: Some("[Registration]".into()), tint: 1.0 };
    for fill in [freeform, registration] {
        let (mut s, a, b) = abutting();
        let far = s.execute("shape.rectangle", &json!({"x": 200, "y": 0, "width": 50, "height": 40})).unwrap()["id"].as_u64().unwrap();
        s.edit("fills", |d, _| {
            d.node_mut(b).unwrap().appearance.set_fill(fill.clone());
            d.node_mut(NodeId(far)).unwrap().appearance.set_fill(Paint::solid(BLUE));
            Ok(())
        })
        .unwrap();
        let before = s.doc().unwrap().doc.clone();
        for (selected, reason) in [
            (vec![a.0, b.0, far], "one of the fills has Registration or is a freeform or contour gradient"),
            (vec![a.0, b.0], "Registration and freeform or contour gradients do not count"),
        ] {
            s.execute("select.set", &json!({"ids": selected})).unwrap();
            let e = s.execute("object.pathfinder.trap", &json!({"thickness": 2})).unwrap_err().to_string();
            assert!(e.contains(reason), "{selected:?}: {e}");
        }
        assert_eq!(s.doc().unwrap().doc, before, "{fill:?}");
    }
}

/// Beside an object or a group at 50%, the trap has only the ink it adds. In a group that holds both, it has
/// the inks of the two.
#[test]
fn a_trap_takes_no_ink_from_an_object_that_is_not_opaque() {
    let (green, orange) = (Color::Cmyk { c: 0.5, m: 0.0, y: 1.0, k: 0.0 }, Color::Cmyk { c: 0.0, m: 1.0, y: 0.5, k: 0.2 });
    let (whole, added) = ([0.2, 1.0, 0.5, 0.2], [0.2, 0.0, 0.0, 0.0]);
    for (what, grouped, want) in
        [("opaque", None, whole), ("an object at 50%", Some(0), added), ("a group at 50%", Some(1), added), ("both in it", Some(2), whole)]
    {
        let (mut s, a, b) = abutting();
        let mut half = b;
        if let Some(n @ 1..) = grouped {
            let ids: Vec<u64> = [b.0, a.0].into_iter().take(n).collect();
            half = NodeId(s.execute("object.group", &json!({"ids": ids})).unwrap()["id"].as_u64().unwrap());
        }
        s.edit("colors", |d, _| {
            d.node_mut(a).unwrap().appearance.set_fill(Paint::solid(green));
            d.node_mut(b).unwrap().appearance.set_fill(Paint::solid(orange));
            d.node_mut(half).unwrap().opacity = if grouped.is_some() { 0.5 } else { 1.0 };
            Ok(())
        })
        .unwrap();
        s.execute("select.set", &json!({"ids": [a.0, b.0]})).unwrap();
        let r = s.execute("object.pathfinder.trap", &json!({"thickness": 2})).unwrap();
        let t = traps(&s, &r);
        assert_eq!(t.len(), 1, "{what}");
        assert_eq!(t[0].appearance.fill_paint().color().unwrap().to_cmyk(), want, "{what}");
    }
}

/// Another selected object outside a group at 50% does not change the trap between two objects in it, and an
/// object at 0% does not keep a trap away. In a trap from outside the group, an object in it still hides what it
/// covers in the group.
#[test]
fn a_trap_in_a_group_does_not_depend_on_what_else_is_selected() {
    let (mut s, a, b) = abutting();
    let add = |s: &mut Session, x: f64, y: f64| {
        let id = s.execute("shape.rectangle", &json!({"x": x, "y": y, "width": 50, "height": 40})).unwrap()["id"].as_u64().unwrap();
        s.edit("fill", |d, _| {
            let n = d.node_mut(NodeId(id)).unwrap();
            n.appearance.set_fill(Paint::solid(YELLOW));
            Ok(())
        })
        .unwrap();
        id
    };
    let (ground, far) = (add(&mut s, 50.0, 0.0), add(&mut s, 200.0, 200.0));
    s.execute("select.set", &json!({"ids": [ground]})).unwrap();
    s.execute("object.arrange.sendToBack", &json!({})).unwrap();
    let group = NodeId(s.execute("object.group", &json!({"ids": [ground, a.0, b.0]})).unwrap()["id"].as_u64().unwrap());
    let mut count = |ids: &[u64], group_opacity: f32, blue: f32, ground_opacity: f32| {
        s.edit("opacity", |d, _| {
            for (id, opacity) in [(group, group_opacity), (b, blue), (NodeId(ground), ground_opacity)] {
                d.node_mut(id).unwrap().opacity = opacity;
            }
            Ok(())
        })
        .unwrap();
        s.execute("select.set", &json!({"ids": ids})).unwrap();
        let made = s.execute("object.pathfinder.trap", &json!({"thickness": 2})).ok().map_or(0, |r| traps(&s, &r).len());
        if made > 0 {
            s.execute("edit.undo", &json!({})).unwrap();
        }
        made
    };
    for ids in [vec![ground, a.0, b.0], vec![ground, a.0, b.0, far]] {
        assert_eq!(count(&ids, 0.5, 1.0, 1.0), 1, "the blue hides the yellow below it: {ids:?}");
        assert_eq!(count(&ids, 0.5, 0.5, 1.0), 0, "that yellow shows through the blue: {ids:?}");
        assert_eq!(count(&ids, 0.5, 0.5, 0.0), 1, "that yellow is not drawn: {ids:?}");
    }
    // The left yellow lies outside of the group with the blue and the yellow below it.
    for (blue, want) in [(1.0, 1), (0.5, 0)] {
        let (mut s, a, b) = abutting();
        let ground = add(&mut s, 50.0, 0.0);
        s.execute("select.set", &json!({"ids": [ground]})).unwrap();
        s.execute("object.arrange.sendToBack", &json!({})).unwrap();
        let group = NodeId(s.execute("object.group", &json!({"ids": [ground, b.0]})).unwrap()["id"].as_u64().unwrap());
        s.edit("opacity", |d, _| {
            d.node_mut(group).unwrap().opacity = 0.5;
            d.node_mut(b).unwrap().opacity = blue;
            Ok(())
        })
        .unwrap();
        s.execute("select.set", &json!({"ids": [ground, a.0, b.0]})).unwrap();
        let made = s.execute("object.pathfinder.trap", &json!({"thickness": 2})).ok().map_or(0, |r| traps(&s, &r).len());
        assert_eq!(made, want, "blue at {blue}");
    }
}

#[test]
fn no_adjoining_edges_is_a_clear_error_that_changes_nothing() {
    let (mut s, a, b) = abutting();
    s.edit("apart", |d, _| {
        if let Some(n) = d.node_mut(b) {
            n.kind = NodeKind::Path {
                path: craft_geom::shapes::rectangle(Rect::new(200.0, 0.0, 250.0, 40.0)),
                rule: craft_geom::FillRule::NonZero,
                live: None,
                clipping: false,
                guide: false,
            };
        }
        Ok(())
    })
    .unwrap();
    s.execute("select.set", &json!({"ids": [a.0, b.0]})).unwrap();
    let before = s.doc().unwrap().doc.clone();
    let undo_len = s.doc().unwrap().history.undo.len();
    for params in [json!({}), json!({"tintReduction": 0})] {
        let e = s.execute("object.pathfinder.trap", &params).unwrap_err().to_string();
        assert!(e.contains("no edges of different colours meet"), "{params}: {e}");
    }
    assert_eq!(s.doc().unwrap().doc, before);
    assert_eq!(s.doc().unwrap().history.undo.len(), undo_len);
    // One object alone has nothing to trap with.
    s.execute("select.set", &json!({"ids": [a.0]})).unwrap();
    let e = s.execute("object.pathfinder.trap", &json!({})).unwrap_err().to_string();
    assert!(e.contains("two or more objects"), "{e}");
    // Given as ids, the objects are selected for the command, and its failure puts the
    // selection back.
    s.execute("select.none", &json!({})).unwrap();
    let e = s.execute("object.pathfinder.trap", &json!({"ids": [a.0, b.0]})).unwrap_err().to_string();
    assert!(e.contains("no edges of different colours meet"), "{e}");
    assert!(s.doc().unwrap().selection.objects.is_empty(), "{:?}", s.doc().unwrap().selection.objects);
    s.execute("select.set", &json!({"ids": [a.0]})).unwrap();
    assert!(s.execute("object.pathfinder.trap", &json!({"ids": [a.0, b.0]})).is_err());
    assert_eq!(s.doc().unwrap().selection.objects, vec![a]);
    assert_eq!(s.doc().unwrap().doc, before);
}

#[test]
fn out_of_range_and_unreadable_numbers_are_refused() {
    let (mut s, _, _) = abutting();
    let before = s.doc().unwrap().doc.clone();
    let undo_len = s.doc().unwrap().history.undo.len();
    for p in [json!({"thickness": 1e300}), json!({"thickness": 0}), json!({"heightWidth": 0}), json!({"tintReduction": 101})] {
        assert!(s.execute("object.pathfinder.trap", &p).is_err(), "{p}");
    }
    // A value of the wrong type is refused with an error naming the param, and changes nothing.
    for (p, want) in [
        (json!({"thickness": "NaN"}), "`thickness` must be a number, not \"NaN\""),
        (json!({"thickness": true}), "`thickness` must be a number, not true"),
        (json!({"heightWidth": [100]}), "`heightWidth` must be a number, not [100]"),
        (json!({"tintReduction": false}), "`tintReduction` must be a number, not false"),
        (json!({"trapsWithProcessColor": "yes"}), "`trapsWithProcessColor` must be true or false"),
        (json!({"reverseTraps": 1}), "`reverseTraps` must be true or false"),
        (json!({"thickness": null}), "`thickness` must be a number, not null"),
        (json!({"reverseTraps": null}), "`reverseTraps` must be true or false"),
    ] {
        let r = s.execute("object.pathfinder.trap", &p);
        assert!(matches!(&r, Err(EngineError::BadParams { msg, .. }) if msg == want), "{p}: {r:?}");
    }
    assert_eq!(s.doc().unwrap().doc, before);
    assert_eq!(s.doc().unwrap().history.undo.len(), undo_len);
    // Left out, the thickness is the default, 0.25 pt; a thickness with a unit is read as a distance.
    let r = s.execute("object.pathfinder.trap", &json!({"tintReduction": 100})).unwrap();
    let bb = traps(&s, &r)[0].geometric_bounds().unwrap();
    assert!(near(bb.x1, 50.25), "{bb:?}");
    s.execute("edit.undo", &json!({})).unwrap();
    let r = s.execute("object.pathfinder.trap", &json!({"thickness": "0.1 in", "tintReduction": 100})).unwrap();
    let bb = traps(&s, &r)[0].geometric_bounds().unwrap();
    assert!(near(bb.x1, 57.2), "{bb:?}");
}

#[test]
fn hidden_objects_inside_a_selected_group_make_no_traps() {
    let (mut s, a, b) = abutting();
    let g = NodeId(s.execute("object.group", &json!({"ids": [a.0, b.0]})).unwrap()["id"].as_u64().unwrap());
    s.edit("hide", |d, _| {
        if let Some(n) = d.node_mut(a) {
            n.visible = false;
        }
        Ok(())
    })
    .unwrap();
    s.execute("select.set", &json!({"ids": [g.0]})).unwrap();
    let before = s.doc().unwrap().doc.clone();
    let undo_len = s.doc().unwrap().history.undo.len();
    // The hidden yellow rectangle does not print, so the blue one has nothing to trap with.
    let e = s.execute("object.pathfinder.trap", &json!({"thickness": 4, "tintReduction": 100})).unwrap_err().to_string();
    assert!(e.contains("two or more objects"), "{e}");
    assert_eq!(s.doc().unwrap().doc, before);
    assert_eq!(s.doc().unwrap().history.undo.len(), undo_len);
    // Shown again, it traps with its neighbor.
    s.edit("show", |d, _| {
        if let Some(n) = d.node_mut(a) {
            n.visible = true;
        }
        Ok(())
    })
    .unwrap();
    s.execute("select.set", &json!({"ids": [g.0]})).unwrap();
    let r = s.execute("object.pathfinder.trap", &json!({"thickness": 4, "tintReduction": 100})).unwrap();
    assert_eq!(traps(&s, &r).len(), 1);
}

fn set_fill(s: &mut Session, id: NodeId, paint: Paint) {
    s.edit("fill", |d, _| {
        if let Some(n) = d.node_mut(id) {
            n.appearance.set_fill(paint);
        }
        Ok(())
    })
    .unwrap();
}

/// A gradient from a light yellow to yellow, fitted to its object on each render.
fn light_ramp() -> GradientPaint {
    let stops = vec![GradientStop::new(0.0, Color::cmyk(0.0, 0.0, 0.4, 0.0)), GradientStop::new(1.0, YELLOW)];
    GradientPaint::new(Gradient::new(GradientKind::Linear, stops))
}

#[test]
fn a_gradient_goes_on_into_the_trap_at_its_place_in_the_object() {
    let (mut s, a, _) = abutting();
    let ramp = light_ramp();
    set_fill(&mut s, a, Paint::Gradient(Box::new(ramp.clone())));
    let before = s.doc().unwrap().doc.clone();
    let r = s.execute("object.pathfinder.trap", &json!({"thickness": 2, "tintReduction": 100})).unwrap();
    let t = traps(&s, &r);
    assert_eq!(t.len(), 1);
    let bb = t[0].geometric_bounds().unwrap();
    assert!(near(bb.x0, 50.0) && near(bb.x1, 52.0), "2 pt into the blue: {bb:?}");
    let want = GradientPaint { geom: Some(ramp.resolve(Rect::new(0.0, 0.0, 50.0, 40.0))), ..ramp };
    assert_eq!(t[0].appearance.fill_paint(), Paint::Gradient(Box::new(want)));
    s.execute("edit.undo", &json!({})).unwrap();
    assert_eq!(s.doc().unwrap().doc, before);
}

#[test]
fn a_gradient_on_type_goes_on_where_the_type_shows_it() {
    let (mut s, _, b) = abutting();
    let ramp = light_ramp();
    let style = CharStyle { fill: Paint::Gradient(Box::new(ramp.clone())), stroke: Paint::None, size: 24.0, ..Default::default() };
    let text = TextObject::point(Point::new(70.0, 30.0), "H", style);
    let id = s
        .edit("type", |d, _| {
            let id = d.alloc_id();
            d.insert_beside(vec![(b, vec![Node::new(id, NodeKind::Text(Box::new(text)))])], false)?;
            Ok(id)
        })
        .unwrap();
    s.execute("select.set", &json!({"ids": [b.0, id.0]})).unwrap();
    let r = s.execute("object.pathfinder.trap", &json!({"thickness": 1, "tintReduction": 100})).unwrap();
    let t = traps(&s, &r);
    assert_eq!(t.len(), 1);
    let NodeKind::Text(text) = node(&s, id).kind else { panic!("type stays type") };
    let mut want = ramp;
    want.pin(laid_out(&text));
    want.transform(text.xf);
    assert_eq!(t[0].appearance.fill_paint(), Paint::Gradient(Box::new(want)), "placed in the document, not in the type's own space");
}

/// The gradient of turned type in a group with a Transform effect goes on in a trap outside the group where
/// the effect shows it.
#[test]
fn a_gradient_on_type_in_a_moved_group_goes_on_where_the_effect_shows_it() {
    let (mut s, _, b) = abutting();
    let ramp = light_ramp();
    let style = CharStyle { fill: Paint::Gradient(Box::new(ramp.clone())), stroke: Paint::None, size: 24.0, ..Default::default() };
    let mut text = TextObject::point(Point::new(65.0, 25.0), "H", style);
    text.xf = Affine::rotate_about(0.4, Point::new(70.0, 20.0)) * text.xf;
    let mut want = ramp;
    want.pin(laid_out(&text));
    want.transform(Affine::translate((5.0, 0.0)) * text.xf);
    let g = s
        .edit("type", |d, _| {
            let mut g = Node::group(d.alloc_id(), vec![]);
            let letters = Node::new(d.alloc_id(), NodeKind::Text(Box::new(text)));
            g.children_mut().unwrap().push(std::sync::Arc::new(letters));
            let id = g.id;
            g.appearance.effects.push(Effect { id: "distort.transform".into(), params: json!({"moveH": 5}), visible: true });
            d.insert_beside(vec![(b, vec![g])], false)?;
            Ok(id)
        })
        .unwrap();
    s.execute("select.set", &json!({"ids": [b.0, g.0]})).unwrap();
    let r = s.execute("object.pathfinder.trap", &json!({"thickness": 1, "tintReduction": 100})).unwrap();
    let t = traps(&s, &r);
    assert_eq!(t.len(), 1);
    let Paint::Gradient(made) = t[0].appearance.fill_paint() else { panic!("a gradient") };
    let (made, want) = (made.geom.unwrap(), want.geom.unwrap());
    let off = made.start.distance(want.start).max(made.end.distance(want.end));
    assert!(off < 0.01, "{made:?}, not {want:?}");
}

#[test]
fn traps_from_combined_letters_in_a_moved_group_keep_their_own_fills() {
    let (mut s, _, b) = abutting();
    let style = CharStyle { fill: Paint::solid(YELLOW), stroke: Paint::None, size: 20.0, ..Default::default() };
    let mut text = TextObject::point(Point::new(55.0, 30.0), "H", style.clone());
    let mut ramp = light_ramp();
    ramp.pin(Rect::new(0.0, -20.0, 30.0, 0.0));
    text.runs.push(TextRun::new("H", CharStyle { fill: Paint::Gradient(Box::new(ramp.clone())), ..style }));
    let mut want = ramp;
    want.transform(Affine::translate((8.0, 0.0)) * text.xf);
    let letters = s
        .edit("type", |d, _| {
            let mut letters = Node::new(d.alloc_id(), NodeKind::Text(Box::new(text)));
            letters.appearance.effects.push(Effect { id: "pathfinder.merge".into(), params: json!({}), visible: true });
            letters.appearance.effects.push(Effect { id: "distort.transform".into(), params: json!({"moveH": 3}), visible: true });
            let id = letters.id;
            let mut group = Node::group(d.alloc_id(), vec![std::sync::Arc::new(letters)]);
            group.appearance.effects.push(Effect { id: "distort.transform".into(), params: json!({"moveH": 5}), visible: true });
            d.insert_beside(vec![(b, vec![group])], false)?;
            Ok(id)
        })
        .unwrap();
    s.execute("select.set", &json!({"ids": [b.0, letters.0]})).unwrap();
    let reply = s.execute("object.pathfinder.trap", &json!({"thickness": 1, "tintReduction": 100})).unwrap();
    let fills: Vec<_> = traps(&s, &reply).iter().map(|n| n.appearance.fill_paint()).collect();
    assert!(fills.contains(&Paint::solid(YELLOW)));
    let placed = fills
        .iter()
        .find_map(|fill| match fill {
            Paint::Gradient(g) => g.geom,
            _ => None,
        })
        .expect("gradient of the second letter");
    let want = want.geom.unwrap();
    assert!(placed.start.distance(want.start).max(placed.end.distance(want.end)) < 0.01, "{placed:?}, expected {want:?}");
}

#[test]
fn a_pattern_goes_on_into_the_trap_at_the_tint_as_its_opacity() {
    let (mut s, _, b) = abutting();
    let fill = Paint::Pattern { pattern: "Dots".into(), xf: Affine::translate((3.0, 4.0)) };
    set_fill(&mut s, b, fill.clone());
    let r = s.execute("object.pathfinder.trap", &json!({"thickness": 2, "tintReduction": 25})).unwrap();
    let t = traps(&s, &r);
    assert_eq!(t.len(), 1);
    let bb = t[0].geometric_bounds().unwrap();
    assert!(near(bb.x0, 48.0) && near(bb.x1, 50.0), "2 pt into the yellow: {bb:?}");
    let made = t[0].appearance.fill().unwrap();
    assert_eq!((&made.paint, made.opacity, made.overprint), (&fill, 0.25, true));
}

#[test]
fn a_hidden_fill_on_top_is_not_the_one_that_spreads() {
    for (visible, opacity) in [(false, 1.0), (true, 0.0)] {
        let (mut s, a, _) = abutting();
        s.edit("hidden fill", |d, _| {
            if let Some(n) = d.node_mut(a) {
                let paint = Paint::Pattern { pattern: "Dots".into(), xf: Affine::IDENTITY };
                n.appearance.items.push(AppearanceItem::Fill(FillLayer { visible, opacity, ..FillLayer::new(paint) }));
            }
            Ok(())
        })
        .unwrap();
        let r = s.execute("object.pathfinder.trap", &json!({"thickness": 2, "tintReduction": 100})).unwrap();
        assert_eq!(traps(&s, &r)[0].appearance.fill_paint().color(), Some(YELLOW), "visible {visible}, opacity {opacity}");
    }
}

#[test]
fn ids_name_the_objects_to_trap() {
    let (mut s, a, b) = abutting();
    s.execute("select.set", &json!({"ids": []})).unwrap();
    let r = s.execute("object.pathfinder.trap", &json!({"ids": [a.0, b.0]})).unwrap();
    assert_eq!(traps(&s, &r).len(), 1);
}
