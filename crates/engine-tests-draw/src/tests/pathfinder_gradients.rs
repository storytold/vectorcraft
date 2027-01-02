//! Where the pieces that the Pathfinder panel's operations and Divide Objects Below leave of a shape show its
//! gradients.

use craft_geom::{Affine, Point, Rect};
use serde_json::{Value, json};
use vectorcraft_color::{Color, Freeform, FreeformPoint, Gradient, GradientGeom, GradientKind, GradientPaint, GradientStop, Paint};
use vectorcraft_doc::{Appearance, Effect, Node, NodeKind, TextObject};

use crate::*;

/// The box of the shape that the tests cut.
const WHOLE: Rect = Rect::new(0.0, 0.0, 100.0, 60.0);

fn session() -> Session {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 800, "height": 600})).unwrap();
    s
}

fn made(v: &Value) -> NodeId {
    NodeId(v["id"].as_u64().unwrap_or_else(|| panic!("no id in {v}")))
}

fn edit(s: &mut Session, id: NodeId, change: impl FnOnce(&mut Node)) {
    s.edit("test", |d, _| {
        change(d.node_mut(id).unwrap());
        Ok(())
    })
    .unwrap();
}

fn select(s: &mut Session, ids: &[NodeId]) {
    s.execute("select.set", &json!({"ids": ids.iter().map(|i| i.0).collect::<Vec<_>>()})).unwrap();
}

/// A gradient from red to blue without a place of its own, which fits what it paints.
fn ramp() -> GradientPaint {
    let stops = vec![GradientStop::new(0.0, Color::rgb(1.0, 0.0, 0.0)), GradientStop::new(1.0, Color::rgb(0.0, 0.0, 1.0))];
    GradientPaint::new(Gradient::new(GradientKind::Linear, stops))
}

fn fitted() -> Paint {
    Paint::Gradient(Box::new(ramp()))
}

/// [`fitted`] at the place it has on the box `on`.
fn placed(on: Rect) -> Paint {
    let mut g = ramp();
    g.pin(on);
    Paint::Gradient(Box::new(g))
}

/// A rectangle with `look`.
fn rect(s: &mut Session, r: Rect, look: Appearance) -> NodeId {
    let id = made(&s.execute("shape.rectangle", &json!({"x": r.x0, "y": r.y0, "width": r.width(), "height": r.height()})).unwrap());
    edit(s, id, |n| n.appearance = look.into());
    id
}

fn filled(fill: Paint) -> Appearance {
    Appearance::basic(fill, Paint::None, 0.0)
}

fn green() -> Appearance {
    filled(Paint::solid(Color::rgb(0.0, 1.0, 0.0)))
}

/// The boxes of the paths in the document that `paint` gives a gradient of, from left to right, each with that
/// gradient.
fn gradients(s: &Session, paint: impl Fn(&Node) -> Paint) -> Vec<(Rect, Paint)> {
    let mut found = vec![];
    for layer in &s.doc().unwrap().doc.layers {
        layer.walk(&mut |n| {
            let paint = paint(n);
            if matches!(n.kind, NodeKind::Path { .. }) && matches!(paint, Paint::Gradient(_)) {
                found.push((n.geometric_bounds().unwrap().round(), paint));
            }
        });
    }
    found.sort_by(|a, b| a.0.x0.total_cmp(&b.0.x0));
    found
}

fn fills(s: &Session) -> Vec<(Rect, Paint)> {
    gradients(s, |n| n.appearance.fill_paint())
}

/// What `op` leaves of a [`WHOLE`] rectangle with a gradient under a green one from `x` on.
fn cut(op: &str, x: f64) -> Session {
    let mut s = session();
    let back = rect(&mut s, WHOLE, filled(fitted()));
    let front = rect(&mut s, Rect::new(x, -10.0, x + 200.0, 70.0), green());
    select(&mut s, &[back, front]);
    s.execute(&format!("object.pathfinder.{op}"), &json!({})).unwrap();
    s
}

/// A shape that a line cuts looks as before, by Divide and by Divide Objects Below.
#[test]
fn a_gradient_that_a_line_cuts_looks_as_before() {
    /// The colors of the document at some places from left to right.
    fn colors(s: &Session) -> [[u8; 4]; 4] {
        let picture = vectorcraft_render::Renderer::new().render_region(&s.doc().unwrap().doc, WHOLE, 1.0, true);
        [5, 45, 55, 95].map(|x| picture.pixel(x, 30))
    }
    for command in ["object.pathfinder.divide", "object.path.divideObjectsBelow"] {
        let mut s = session();
        let art = rect(&mut s, WHOLE, filled(fitted()));
        let line = made(&s.execute("path.create", &json!({"d": "M50 -10 L50 70"})).unwrap());
        edit(&mut s, line, |n| n.appearance = filled(Paint::None).into());
        let before = colors(&s);
        assert!(before[0][0] > 200 && before[3][2] > 200, "from red to blue: {before:?}");
        if command == "object.pathfinder.divide" {
            select(&mut s, &[art, line]);
        } else {
            select(&mut s, &[line]);
        }
        s.execute(command, &json!({})).unwrap();
        let halves = [(Rect::new(0.0, 0.0, 50.0, 60.0), placed(WHOLE)), (Rect::new(50.0, 0.0, 100.0, 60.0), placed(WHOLE))];
        assert_eq!(fills(&s), halves, "{command}");
        assert_eq!(colors(&s), before, "{command}");
    }
}

/// Letters that a line cuts by Divide look as before, also when the document has no measured bounds of the type.
#[test]
fn a_gradient_of_letters_that_a_line_cuts_looks_as_before() {
    let mut s = session();
    let text = made(&s.execute("text.create", &json!({"x": 20, "y": 120, "text": "HHHH", "size": 100})).unwrap());
    edit(&mut s, text, |n| {
        let NodeKind::Text(t) = &mut n.kind else { panic!("type") };
        t.runs[0].style.fill = fitted();
    });
    let line = made(&s.execute("path.create", &json!({"d": "M0 85 L500 85"})).unwrap());
    edit(&mut s, line, |n| n.appearance = filled(Paint::None).into());
    select(&mut s, &[text, line]);
    s.finish_fonts().unwrap();
    let doc = std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().doc);
    let NodeKind::Text(t) = &mut doc.node_mut(text).unwrap().kind else { panic!("type") };
    t.cached_bounds = None;

    let region = Rect::new(0.0, 0.0, 500.0, 150.0);
    let render = |s: &Session| vectorcraft_render::Renderer::new().render_region(&s.doc().unwrap().doc, region, 1.0, false);
    let before = render(&s);
    s.execute("object.pathfinder.divide", &json!({})).unwrap();
    assert!(fills(&s).len() > 4, "the line cuts the letters");
    let after = render(&s);
    let places = (0..before.height).flat_map(|y| (0..before.width).map(move |x| (x, y)));
    let pixels: Vec<_> = places.map(|(x, y)| ((x, y), before.pixel(x, y), after.pixel(x, y))).collect();
    // An edge that Divide moves by its precision covers a little more or less of its pixels.
    let uncovered = pixels.iter().find(|(_, a, b)| a[3].abs_diff(b[3]) > 16);
    assert_eq!(uncovered, None, "the pieces cover what the letters cover");
    let inside: Vec<_> = pixels.iter().filter(|(_, a, b)| a[3] == 255 && b[3] == 255).collect();
    assert!(inside.len() >= 500, "{} pixels", inside.len());
    let differs = inside.iter().find(|(_, a, b)| a.iter().zip(b).any(|(a, b)| a.abs_diff(*b) > 1));
    assert_eq!(differs, None);
}

/// The pieces of a shape that another one covers in part show its gradient where the whole shape does. A whole
/// shape needs no place for it, and the one shape of a shape mode is new, so the gradient fits that.
#[test]
fn pieces_show_a_gradient_where_the_whole_shape_does() {
    for op in ["divide", "trim", "merge"] {
        assert_eq!(fills(&cut(op, 60.0)), [(Rect::new(0.0, 0.0, 60.0, 60.0), placed(WHOLE))], "{op}");
        assert_eq!(fills(&cut(op, 200.0)), [(WHOLE, fitted())], "{op}");
    }
    assert_eq!(fills(&cut("crop", 60.0)), [(Rect::new(60.0, 0.0, 100.0, 60.0), placed(WHOLE))]);
    let edges = gradients(&cut("outline", 60.0), |n| n.appearance.stroke_paint());
    assert!(!edges.is_empty());
    assert!(edges.iter().all(|(_, paint)| *paint == placed(WHOLE)), "{edges:?}");

    let mut s = session();
    let shapes = [0.0, 60.0].map(|x| rect(&mut s, WHOLE + craft_geom::Vec2::new(x, 0.0), filled(fitted())));
    select(&mut s, &shapes);
    s.execute("object.pathfinder.intersect", &json!({})).unwrap();
    assert_eq!(fills(&s), [(Rect::new(60.0, 0.0, 100.0, 60.0), fitted())]);
}

/// A stroke has its gradient across the box of its outline, and the pieces that Divide and Divide Objects Below
/// leave keep it there.
#[test]
fn pieces_keep_the_gradient_of_a_stroke_in_place() {
    let place = placed(WHOLE.inflate(4.0, 4.0));
    let (left, right) = ((Rect::new(0.0, 0.0, 60.0, 60.0), place.clone()), (Rect::new(60.0, 0.0, 100.0, 60.0), place));
    // Divide gives the part that the green rectangle covers the look of that one.
    for (command, want) in [("object.pathfinder.divide", vec![left.clone()]), ("object.path.divideObjectsBelow", vec![left, right])] {
        let mut s = session();
        let art = rect(&mut s, WHOLE, Appearance::basic(fitted(), fitted(), 8.0));
        let front = rect(&mut s, Rect::new(60.0, -10.0, 200.0, 70.0), green());
        if command == "object.pathfinder.divide" {
            select(&mut s, &[art, front]);
        } else {
            select(&mut s, &[front]);
        }
        s.execute(command, &json!({})).unwrap();
        assert_eq!(gradients(&s, |n| n.appearance.stroke_paint()), want, "{command}");
    }
}

fn effect(id: &str, params: Value) -> Effect {
    Effect { id: id.into(), params, visible: true }
}

/// The places where a gradient starts and ends, in whole points.
fn ends(paint: &Paint) -> [Point; 2] {
    let Paint::Gradient(g) = paint else { panic!("no gradient: {paint:?}") };
    let place = g.geom.unwrap_or_else(|| panic!("a gradient without a place: {g:?}"));
    [place.start.round(), place.end.round()]
}

/// A fill whose own effect grows it has its gradient across the grown shape, and the pieces keep it there.
#[test]
fn pieces_keep_the_gradient_of_a_fill_with_an_effect_in_place() {
    for (command, pieces) in [("object.pathfinder.divide", 1), ("object.path.divideObjectsBelow", 2)] {
        let mut s = session();
        let mut look = filled(fitted());
        look.items[0].effects_mut().push(effect("path.offsetPath", json!({"offset": 10})));
        let art = rect(&mut s, WHOLE, look);
        let front = rect(&mut s, Rect::new(60.0, -10.0, 200.0, 70.0), green());
        if command == "object.pathfinder.divide" {
            select(&mut s, &[art, front]);
        } else {
            select(&mut s, &[front]);
        }
        s.execute(command, &json!({})).unwrap();
        let found: Vec<[Point; 2]> = fills(&s).iter().map(|(_, paint)| ends(paint)).collect();
        assert_eq!(found, vec![[Point::new(-10.0, 30.0), Point::new(110.0, 30.0)]; pieces], "{command}");
    }
}

/// The pieces that Divide Objects Below leaves in a group with an effect have the gradient at its place on the whole
/// shape, and the effect then applies to all of them.
#[test]
fn a_gradient_in_a_group_with_an_effect_stays_in_place() {
    let mut s = session();
    let art = rect(&mut s, WHOLE, filled(fitted()));
    select(&mut s, &[art]);
    let group = made(&s.execute("object.group", &json!({})).unwrap());
    edit(&mut s, group, |n| n.appearance.effects.push(effect("path.offsetPath", json!({"offset": 5}))));
    let front = rect(&mut s, Rect::new(60.0, -20.0, 200.0, 80.0), green());
    select(&mut s, &[front]);
    s.execute("object.path.divideObjectsBelow", &json!({})).unwrap();
    let halves = [(Rect::new(0.0, 0.0, 60.0, 60.0), placed(WHOLE)), (Rect::new(60.0, 0.0, 100.0, 60.0), placed(WHOLE))];
    assert_eq!(fills(&s), halves);
}

/// A piece that Merge joins from several shapes shows their gradient across the box around those that are
/// visible in it, and a piece of one of them shows it where that shape does.
#[test]
fn merge_shows_a_gradient_across_the_shapes_it_joins() {
    let mut s = session();
    let across = |x0: f64, x1: f64| Rect::new(x0, 0.0, x1, 60.0);
    // The bar cuts the first shape, whose right part touches the second one.
    let mut ids = [across(0.0, 100.0), across(100.0, 200.0), across(300.0, 400.0)].map(|r| rect(&mut s, r, filled(fitted()))).to_vec();
    ids.push(rect(&mut s, Rect::new(40.0, -10.0, 60.0, 70.0), green()));
    select(&mut s, &ids);
    s.execute("object.pathfinder.merge", &json!({})).unwrap();
    let want = [(across(0.0, 40.0), placed(across(0.0, 100.0))), (across(60.0, 200.0), placed(across(0.0, 200.0))), (across(300.0, 400.0), fitted())];
    assert_eq!(fills(&s), want);
}

/// Type 80 pt high with `fill`, in a space of its own that is half as large, next to a green rectangle that
/// covers the left part of it, in front of or behind it.
fn type_and_rect(fill: impl FnOnce(&TextObject) -> Paint, type_in_front: bool) -> (Session, TextObject) {
    let mut s = session();
    let id = made(&s.execute("text.create", &json!({"x": 20, "y": 100, "text": "H", "size": 40})).unwrap());
    edit(&mut s, id, |n| {
        let NodeKind::Text(t) = &mut n.kind else { panic!("type") };
        t.xf *= Affine::scale(2.0);
        let fill = fill(t);
        t.runs[0].style.fill = fill;
    });
    let NodeKind::Text(text) = s.doc().unwrap().doc.node(id).unwrap().kind.clone() else { panic!("type") };
    let front = rect(&mut s, Rect::new(0.0, 0.0, 45.0, 200.0), green());
    if type_in_front {
        select(&mut s, &[front]);
        s.execute("object.arrange.sendToBack", &json!({})).unwrap();
    }
    select(&mut s, &[id, front]);
    (s, *text)
}

/// The gradient of letters has its place in the space of the type, which the pieces show in the document: also
/// the one shape of a shape mode, when the gradient has a place of its own.
#[test]
fn pieces_of_type_show_the_gradient_of_its_letters_where_the_type_does() {
    let shown = |text: &TextObject| {
        let mut g = ramp();
        g.pin(text.local_bounds());
        g.transform(text.xf);
        Paint::Gradient(Box::new(g))
    };
    for op in ["divide", "trim", "crop"] {
        let (mut s, text) = type_and_rect(|_| fitted(), false);
        s.execute(&format!("object.pathfinder.{op}"), &json!({})).unwrap();
        let pieces = fills(&s);
        assert!(!pieces.is_empty(), "{op}");
        assert!(pieces.iter().all(|(_, paint)| *paint == shown(&text)), "{op}: {pieces:?}");
    }
    let intersected = |(mut s, text): (Session, TextObject)| {
        s.execute("object.pathfinder.intersect", &json!({})).unwrap();
        (fills(&s).into_iter().map(|(_, paint)| paint).collect::<Vec<_>>(), text)
    };
    let (paints, text) = intersected(type_and_rect(|t| placed(t.local_bounds()), true));
    assert_eq!(paints, [shown(&text)]);
    assert_eq!(intersected(type_and_rect(|_| fitted(), true)).0, [fitted()]);
}

/// Puts `ids` into a group with a Transform effect that uses `params`.
fn moved(s: &mut Session, ids: &[NodeId], params: Value) -> NodeId {
    select(s, ids);
    let group = made(&s.execute("object.group", &json!({})).unwrap());
    edit(s, group, |n| n.appearance.effects.push(effect("distort.transform", params)));
    group
}

/// In a group with an effect, the pieces of type show the gradient where the effect moves it.
#[test]
fn pieces_of_type_in_a_group_with_an_effect_show_its_gradient_where_the_type_does() {
    let (mut s, text) = type_and_rect(|_| fitted(), false);
    let [type_id, front] = s.doc().unwrap().selection.objects[..] else { panic!("the type and the rectangle") };
    let group = moved(&mut s, &[type_id], json!({"moveH": 10}));
    select(&mut s, &[group, front]);
    s.execute("object.pathfinder.divide", &json!({})).unwrap();
    let mut shown = ramp();
    shown.pin(text.local_bounds());
    shown.transform(Affine::translate((10.0, 0.0)) * text.xf);
    let pieces = fills(&s);
    assert!(!pieces.is_empty());
    assert!(pieces.iter().all(|(_, paint)| ends(paint) == ends(&Paint::Gradient(Box::new(shown.clone())))), "{pieces:?}");
}

/// Two letters that overlap, 80 pt high, with `gradient` placed in the document.
fn two_letters(s: &mut Session, gradient: &GradientPaint) -> [NodeId; 2] {
    [20, 26].map(|x| {
        let id = made(&s.execute("text.create", &json!({"x": x, "y": 100, "text": "H", "size": 80})).unwrap());
        edit(s, id, |n| {
            let NodeKind::Text(t) = &mut n.kind else { panic!("type") };
            let mut local = gradient.clone();
            local.transform(t.xf.inverse());
            t.runs[0].style.fill = Paint::Gradient(Box::new(local));
        });
        id
    })
}

/// The gradients of the shapes that Merge leaves of `ids`.
fn merged(s: &mut Session, ids: &[NodeId]) -> Vec<Paint> {
    select(s, ids);
    s.execute("object.pathfinder.merge", &json!({})).unwrap();
    fills(s).into_iter().map(|(_, paint)| paint).collect()
}

/// Merge joins the letters of two type objects that look the same, and their gradient fits the one shape: also in a
/// group with an effect, and also when the gradient has an aspect ratio or gets points on each shape.
#[test]
fn merge_joins_type_that_looks_the_same_in_a_group_with_an_effect_too() {
    let of_kind = |kind: GradientKind| GradientPaint::new(Gradient::new(kind, ramp().gradient.stops));
    let oval = GradientGeom { start: Point::ZERO, end: Point::new(1.0, 0.0), aspect: 0.5, focal: None };
    let radial = GradientPaint { shape: Some(oval), ..of_kind(GradientKind::Radial) };
    for gradient in [ramp(), radial, of_kind(GradientKind::Freeform)] {
        let fill = Paint::Gradient(Box::new(gradient.clone()));
        for grouped in [false, true] {
            let mut s = session();
            let mut ids = two_letters(&mut s, &gradient).to_vec();
            if grouped {
                ids = vec![moved(&mut s, &ids, json!({"moveH": 10}))];
            }
            assert_eq!(merged(&mut s, &ids), std::slice::from_ref(&fill), "grouped: {grouped}");
        }
    }
}

/// The points of a freeform gradient stay on the letters that Merge joins when the group of the letters has an effect
/// that moves them.
#[test]
fn merge_keeps_the_points_of_a_freeform_gradient_on_type() {
    let points = [(30.0, 75.0, Color::BLACK), (55.0, 50.0, Color::WHITE)].map(|(x, y, color)| FreeformPoint::new(Point::new(x, y), color));
    let freeform = Freeform { points: points.to_vec(), ..Default::default() };
    let gradient = GradientPaint { freeform: Some(freeform), ..GradientPaint::new(Gradient::new(GradientKind::Freeform, ramp().gradient.stops)) };
    for by in [0.0, 10.0] {
        let mut s = session();
        let letters = two_letters(&mut s, &gradient);
        let group = moved(&mut s, &letters, json!({"moveH": by}));
        let paints = merged(&mut s, &[group]);
        let [Paint::Gradient(g)] = paints.as_slice() else { panic!("one shape: {paints:?}") };
        let at: Vec<Point> = g.freeform.iter().flat_map(|f| &f.points).map(|p| p.at.round()).collect();
        assert_eq!(at, [Point::new(30.0 + by, 75.0), Point::new(55.0 + by, 50.0)]);
    }
}

/// Merge does not join the letters of two type objects with the same gradient when an effect turns one of them. The
/// gradient then runs down the letter that is turned, and across the other one.
#[test]
fn merge_keeps_type_that_an_effect_turns_apart() {
    let mut s = session();
    let [back, front] = two_letters(&mut s, &ramp());
    let turned = moved(&mut s, &[front], json!({"rotate": 90}));
    let upright = |paint: &Paint| {
        let [start, end] = ends(paint);
        (end.y - start.y).abs() > (end.x - start.x).abs()
    };
    let found: Vec<bool> = merged(&mut s, &[back, turned]).iter().map(upright).collect();
    assert!(found.contains(&true) && found.contains(&false), "{found:?}");
}
