//! Push Together: `object.pushTogether` slides objects along an axis until their outlines touch.

use craft_geom::{Affine, PathData, Point, Rect, SubPath};
use serde_json::{Value, json};
use std::sync::Arc;
use vectorcraft_color::{Color, Paint};
use vectorcraft_doc::{Appearance, AppearanceItem, ImageObject, Node, NodeKind, StrokeLayer};

use crate::*;

const COMPLEX_WARNING: &str = "Some objects are too complex to follow and were measured by their bounding box";

fn session() -> Session {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 2000, "height": 2000})).unwrap();
    s
}

fn run(s: &mut Session, id: &str, p: Value) -> Value {
    s.execute(id, &p).unwrap_or_else(|e| panic!("{id}: {e}"))
}

fn made(v: Value) -> NodeId {
    NodeId(v["id"].as_u64().unwrap())
}

fn rect(s: &mut Session, x: f64, y: f64, w: f64, h: f64) -> NodeId {
    made(run(s, "shape.rectangle", json!({"x": x, "y": y, "width": w, "height": h})))
}

fn path(s: &mut Session, d: &str) -> NodeId {
    made(run(s, "path.create", json!({"d": d})))
}

/// A triangle 100 wide and 100 high whose base is at the bottom, its left corner at (`x`, 100).
fn up(s: &mut Session, x: f64) -> NodeId {
    path(s, &format!("M{x} 100 L{} 0 L{} 100 Z", x + 50.0, x + 100.0))
}

/// The same triangle upside down, its left corner at (`x`, 0).
fn down(s: &mut Session, x: f64) -> NodeId {
    path(s, &format!("M{x} 0 L{} 0 L{} 100 Z", x + 100.0, x + 50.0))
}

fn select(s: &mut Session, ids: &[NodeId]) {
    run(s, "select.set", json!({"ids": ids.iter().map(|id| id.0).collect::<Vec<_>>()}));
}

fn bounds(s: &Session, id: NodeId) -> Rect {
    s.doc().unwrap().doc.bounds_of(&[id], false).unwrap()
}

fn lefts(s: &Session, ids: &[NodeId]) -> Vec<f64> {
    ids.iter().map(|id| bounds(s, *id).x0).collect()
}

fn undo_steps(s: &Session) -> usize {
    s.doc().unwrap().history.undo.len()
}

#[track_caller]
fn all_near(got: &[f64], want: &[f64], within: f64) {
    assert!(got.len() == want.len() && got.iter().zip(want).all(|(a, b)| (a - b).abs() <= within), "{got:?}, not {want:?}");
}

/// Five separate triangles, alternately up and down, with their left corners from 20 on. They are
/// made and selected in another order than they stand in.
fn triangles(s: &mut Session) -> [NodeId; 5] {
    let (d2, u3) = (down(s, 450.0), up(s, 600.0));
    let (u1, d1) = (up(s, 20.0), down(s, 170.0));
    let u2 = up(s, 290.0);
    select(s, &[u3, d1, u1, d2, u2]);
    [u1, d1, u2, d2, u3]
}

/// The slanted sides meet: each triangle is half a width past the one before, so that the bounding
/// boxes overlap by the other half. The objects keep their places across the axis and their order
/// along it, whatever order they were made and selected in, in one undo step.
#[test]
fn alternating_triangles_meet_along_their_slanted_sides() {
    let mut s = session();
    let ids = triangles(&mut s);
    let (before, steps) = (ids.map(|id| bounds(&s, id)), undo_steps(&s));
    let reply = run(&mut s, "object.pushTogether", json!({}));
    assert!(reply.get("warning").is_none());
    all_near(&lefts(&s, &ids), &[20.0, 70.0, 120.0, 170.0, 220.0], 1e-9);
    assert_eq!(ids.map(|id| bounds(&s, id).y0), before.map(|b| b.y0), "nothing moves across the axis");
    assert_eq!(undo_steps(&s), steps + 1);
    run(&mut s, "edit.undo", json!({}));
    assert_eq!(ids.map(|id| bounds(&s, id)), before, "undo puts them back");
}

/// `spacing` is added at each meeting point. With a negative one no two objects overlap by more than
/// that: the third triangle stops 5 pt into the base of the first, which it reaches before it is 5 pt
/// into the second.
#[test]
fn the_spacing_is_added_where_the_outlines_touch() {
    for (spacing, want) in [(8.0, [20.0, 78.0, 136.0, 194.0, 252.0]), (-5.0, [20.0, 65.0, 115.0, 160.0, 210.0])] {
        let mut s = session();
        let ids = triangles(&mut s);
        run(&mut s, "object.pushTogether", json!({"axis": "horizontal", "spacing": spacing}));
        all_near(&lefts(&s, &ids), &want, 1e-9);
    }
}

#[test]
fn a_vertical_push_slides_the_objects_up_and_down() {
    let mut s = session();
    let right = path(&mut s, "M0 10 L100 60 L0 110 Z");
    let left = path(&mut s, "M100 300 L0 350 L100 400 Z");
    select(&mut s, &[left, right]);
    run(&mut s, "object.pushTogether", json!({"axis": "vertical", "spacing": 3}));
    all_near(&[bounds(&s, right).y0, bounds(&s, left).y0, bounds(&s, left).x0], &[10.0, 63.0, 0.0], 1e-9);
}

/// The key object stays where it is, and the objects on both sides of it come to it.
#[test]
fn the_others_come_to_the_key_object_from_both_sides() {
    let mut s = session();
    let ids = triangles(&mut s);
    run(&mut s, "select.key", json!({"id": ids[2].0}));
    run(&mut s, "object.pushTogether", json!({"spacing": 4}));
    all_near(&lefts(&s, &ids), &[182.0, 236.0, 290.0, 344.0, 398.0], 1e-9);
}

/// With preview bounds the strokes touch. A 10 pt stroke along a side that leans 1 across for every
/// 2 down reaches 5 · √1.25 to the side, on each of the two triangles.
#[test]
fn the_stroke_width_counts_with_preview_bounds() {
    for (preference, params, strokes) in [
        (false, json!({"bounds": "preview"}), true),
        (true, json!({}), true),
        (false, json!({}), false),
        (true, json!({"bounds": "geometric"}), false),
    ] {
        let mut s = session();
        let ids = [up(&mut s, 0.0), down(&mut s, 300.0)];
        select(&mut s, &ids);
        run(&mut s, "stroke.set", json!({"weight": 10}));
        run(&mut s, "prefs.set", json!({"key": "usePreviewBounds", "value": preference}));
        run(&mut s, "object.pushTogether", params.clone());
        let reach = if strokes { 10.0 * 1.25_f64.sqrt() } else { 0.0 };
        all_near(&lefts(&s, &ids), &[0.0, 50.0 + reach], 1e-6);
    }
}

/// Distorted strokes count only with preview bounds, even when baked into an envelope's paths.
#[test]
fn envelope_strokes_count_only_with_preview_bounds() {
    for (bounds_kind, left) in [("geometric", 100.0), ("preview", 110.0)] {
        let mut s = session();
        let a = rect(&mut s, 0.0, 0.0, 100.0, 100.0);
        select(&mut s, &[a]);
        run(&mut s, "paint.setFill", json!({"color": "#000000"}));
        run(&mut s, "paint.setStroke", json!({"color": "#000000"}));
        run(&mut s, "stroke.set", json!({"weight": 20}));
        let envelope = made(run(&mut s, "object.envelope.makeWithWarp", json!({"style": "arc", "bend": 0})));
        let next = rect(&mut s, 400.0, 0.0, 40.0, 100.0);
        run(&mut s, "paint.setFill", json!({"color": "#000000"}));
        run(&mut s, "paint.setStroke", json!({"none": true}));
        select(&mut s, &[envelope, next]);
        let reply = run(&mut s, "object.pushTogether", json!({"bounds": bounds_kind}));
        assert!(reply.get("warning").is_none());
        all_near(&lefts(&s, &[next]), &[left], 1e-6);
    }
}

/// With preview bounds, a dashed stroke stops an object only where a dash is painted.
#[test]
fn gaps_in_a_dashed_stroke_are_open_with_preview_bounds() {
    let (dash, gap) = (20.0, 10.0);
    let width = 4.0;
    // Butt caps and zero offset leave the first gap open from dash to dash + gap.
    for (y, left) in [(dash + gap / 2.0 - 1.0, 100.0), (dash / 2.0 - 1.0, 20.0 + width / 2.0)] {
        let mut s = session();
        let line = path(&mut s, "M20 0 L20 100");
        run(&mut s, "paint.setFill", json!({"none": true}));
        run(&mut s, "paint.setStroke", json!({"color": "#000000"}));
        run(&mut s, "stroke.set", json!({"weight": width, "cap": "butt", "dash": [dash, gap], "dashOffset": 0, "alignDashes": false}));
        let next = rect(&mut s, 100.0, y, 2.0, 2.0);
        run(&mut s, "paint.setFill", json!({"color": "#000000"}));
        run(&mut s, "paint.setStroke", json!({"none": true}));
        select(&mut s, &[line, next]);
        run(&mut s, "object.pushTogether", json!({"bounds": "preview"}));
        all_near(&lefts(&s, &[line, next]), &[20.0, left], 1e-6);
    }
}

/// Objects that overlap are pushed apart until they only touch.
#[test]
fn overlapping_objects_are_pushed_apart() {
    let mut s = session();
    let ids = [up(&mut s, 0.0), down(&mut s, 20.0)];
    select(&mut s, &ids);
    run(&mut s, "object.pushTogether", json!({}));
    all_near(&lefts(&s, &ids), &[0.0, 50.0], 1e-9);
}

/// Two circles of radius 50 whose centers are 60 apart vertically touch with the centers 80 apart
/// horizontally: 60² + 80² = 100².
#[test]
fn curved_sides_meet_at_their_touching_point() {
    let mut s = session();
    let circle = |s: &mut Session, x: f64, y: f64| made(run(s, "shape.ellipse", json!({"x": x, "y": y, "width": 100, "height": 100})));
    let ids = [circle(&mut s, 0.0, 0.0), circle(&mut s, 400.0, 60.0)];
    select(&mut s, &ids);
    run(&mut s, "object.pushTogether", json!({}));
    // The circles are drawn with Bézier curves, which run up to 0.03% outside a true circle.
    all_near(&lefts(&s, &ids), &[0.0, 80.0], 0.05);
}

/// The triangle leans over the square, which it would touch only after its left corner has passed
/// the square. It stops just after the square's left edge, and running the command again keeps
/// the order, although the triangle was drawn first.
#[test]
fn an_object_that_leans_over_another_stays_behind_it() {
    let mut s = session();
    let ids = [path(&mut s, "M20 20 L120 0 L130 0 Z"), rect(&mut s, 0.0, 0.0, 10.0, 10.0)];
    select(&mut s, &ids);
    run(&mut s, "object.pushTogether", json!({}));
    all_near(&lefts(&s, &ids), &[0.001, 0.0], 1e-9);
    let steps = undo_steps(&s);
    run(&mut s, "object.pushTogether", json!({}));
    assert_eq!(undo_steps(&s), steps, "nothing is left to move");
}

/// The narrower triangle leans over the wider shape's vertical arm. Their starts must stay in
/// order even though the triangle ends before the wider shape does.
#[test]
fn a_narrower_object_that_leans_over_a_wider_one_stays_behind_it() {
    let mut s = session();
    let wide = path(&mut s, "M0 0 L150 0 L150 10 L10 10 L10 40 L0 40 Z");
    let narrow = path(&mut s, "M20 50 L120 30 L130 30 Z");
    let ids = [wide, narrow];
    select(&mut s, &ids);
    run(&mut s, "object.pushTogether", json!({}));
    all_near(&lefts(&s, &ids), &[0.0, 0.001], 1e-9);
    let (before, steps) = (ids.map(|id| bounds(&s, id)), undo_steps(&s));
    run(&mut s, "object.pushTogether", json!({}));
    assert_eq!(undo_steps(&s), steps);
    assert_eq!(ids.map(|id| bounds(&s, id)), before);
}

/// An object with nothing in its way stays, and so does everything once the outlines touch: the
/// document keeps its undo history.
#[test]
fn nothing_to_move_records_no_undo_step() {
    let mut s = session();
    let apart = [rect(&mut s, 0.0, 0.0, 50.0, 50.0), rect(&mut s, 200.0, 50.0, 50.0, 50.0)];
    select(&mut s, &apart);
    let steps = undo_steps(&s);
    run(&mut s, "object.pushTogether", json!({"spacing": 10}));
    assert_eq!((lefts(&s, &apart), undo_steps(&s)), (vec![0.0, 200.0], steps), "rows that share an edge do not meet");

    let mut s = session();
    triangles(&mut s);
    run(&mut s, "object.pushTogether", json!({}));
    let steps = undo_steps(&s);
    run(&mut s, "object.pushTogether", json!({}));
    assert_eq!(undo_steps(&s), steps, "they touch already");
}

/// A line along the axis has no width across it, but it still stops at what is in its way. An open
/// path counts by its stroke line alone, and the fill closes it.
#[test]
fn lines_and_open_paths_stop_at_what_is_in_their_way() {
    let mut s = session();
    let ids = [up(&mut s, 0.0), path(&mut s, "M300 50 L400 50")];
    select(&mut s, &ids);
    run(&mut s, "object.pushTogether", json!({}));
    // The line is level with the middle of the slanted side. Its stand-in thickness is 0.002 pt.
    all_near(&lefts(&s, &ids), &[0.0, 75.0], 1e-3);

    // A wedge goes into the opening of an angle that is open on its side only while no fill closes it.
    for (fill, left) in [(json!({"none": true}), 0.001), (json!({"color": "#ff0000"}), 100.0)] {
        let mut s = session();
        let angle = path(&mut s, "M100 0 L0 50 L100 100");
        run(&mut s, "paint.setFill", fill);
        let wedge = path(&mut s, "M300 50 L400 0 L400 100 Z");
        select(&mut s, &[angle, wedge]);
        run(&mut s, "object.pushTogether", json!({}));
        all_near(&lefts(&s, &[wedge]), &[left], 1e-9);
    }
}

/// Every kind of object made from a triangle stops by the triangle's outline, not by its box.
#[test]
fn containers_and_live_objects_count_by_what_they_draw() {
    type Make = fn(&mut Session, NodeId) -> NodeId;
    let kinds: [(&str, Make); 8] = [
        ("group with a hidden member", |s, id| {
            let hidden = rect(s, 0.0, 0.0, 150.0, 100.0);
            select(s, &[id, hidden]);
            let g = made(run(s, "object.group", json!({})));
            run(s, "object.setProps", json!({"id": hidden.0, "visible": false}));
            g
        }),
        ("clip group", |s, id| {
            let square = rect(s, 0.0, 0.0, 150.0, 100.0);
            run(s, "object.arrange.sendToBack", json!({}));
            select(s, &[id, square]);
            made(run(s, "object.clippingMask.make", json!({})))
        }),
        ("compound path", |s, id| {
            let hole = rect(s, 45.0, 70.0, 10.0, 10.0);
            select(s, &[id, hole]);
            made(run(s, "object.compoundPath.make", json!({})))
        }),
        ("compound shape", |s, id| {
            let inside = rect(s, 45.0, 70.0, 10.0, 10.0);
            select(s, &[id, inside]);
            made(run(s, "object.compoundShape.make", json!({})))
        }),
        ("symbol instance", |s, id| {
            select(s, &[id]);
            made(run(s, "symbol.new", json!({"name": "Triangle"})))
        }),
        ("blend", |s, id| {
            let inside = rect(s, 45.0, 70.0, 10.0, 10.0);
            select(s, &[id, inside]);
            made(run(s, "object.blend.make", json!({"steps": 1})))
        }),
        ("rotated image", |s, id| {
            // The unit square turned into a diamond with its right side leaning as the triangle's.
            let xf = Affine::new([50.0, -100.0, 50.0, 100.0, 0.0, 100.0]);
            let image = ImageObject { key: String::new(), width: 1, height: 1, xf, link: None, placement: Default::default(), pixels: None };
            let st = s.doc_mut().unwrap();
            std::sync::Arc::make_mut(&mut st.doc).node_mut(id).unwrap().kind = NodeKind::Image(Box::new(image));
            id
        }),
        ("rotated placed document", |s, id| {
            let placed = vectorcraft_doc::PlacedDocument {
                key: String::new(),
                link: vectorcraft_doc::LinkInfo::new("/synthetic.pdf"),
                bounding: false,
                page_box: Default::default(),
                width: 1.0,
                height: 1.0,
                xf: Affine::new([50.0, -100.0, 50.0, 100.0, 0.0, 100.0]),
                placement: Default::default(),
            };
            Arc::make_mut(&mut s.doc_mut().unwrap().doc).node_mut(id).unwrap().kind = NodeKind::PlacedDocument(Box::new(placed));
            id
        }),
    ];
    let mut wrong = vec![];
    for (name, make) in kinds {
        for bounds in ["geometric", "preview"] {
            let mut s = session();
            let triangle = up(&mut s, 0.0);
            select(&mut s, &[triangle]);
            run(&mut s, "paint.setStroke", json!({"none": true}));
            let object = make(&mut s, triangle);
            let next = down(&mut s, 400.0);
            run(&mut s, "paint.setStroke", json!({"none": true}));
            select(&mut s, &[object, next]);
            run(&mut s, "object.pushTogether", json!({"bounds": bounds}));
            let got = lefts(&s, &[next])[0];
            if (got - 50.0).abs() > 1e-2 {
                wrong.push((name, bounds, got));
            }
        }
    }
    assert!(wrong.is_empty(), "the next triangle is not at 50: {wrong:?}");
}

#[test]
fn image_trace_contact_follows_the_source_image_view() {
    for (settings, left) in [(json!({"view": "sourceImage"}), 200.0), (json!({}), 50.0)] {
        for bounds in ["geometric", "preview"] {
            let mut s = session();
            let d = Arc::make_mut(&mut s.doc_mut().unwrap().doc);
            let image = ImageObject {
                key: "synthetic".into(),
                width: 200,
                height: 200,
                xf: Affine::IDENTITY,
                link: None,
                placement: Default::default(),
                pixels: None,
            };
            let mut source = Node::new(d.alloc_id(), NodeKind::Image(Box::new(image)));
            source.visible = false;
            let triangle = Node::path(
                d.alloc_id(),
                PathData::single(SubPath::polyline(&[Point::new(0.0, 100.0), Point::new(50.0, 0.0), Point::new(100.0, 100.0)], true)),
                Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0),
            );
            let mut group = Node::group(d.alloc_id(), vec![Arc::new(source), Arc::new(triangle)]);
            group.extras_mut().trace = Some(Box::new(settings.clone()));
            let object = d.insert(Some(d.layers[0].id), 0, group).unwrap();
            let next = down(&mut s, 400.0);
            run(&mut s, "paint.setStroke", json!({"none": true}));
            select(&mut s, &[object, next]);
            run(&mut s, "object.pushTogether", json!({"bounds": bounds}));
            all_near(&lefts(&s, &[next]), &[left], 1e-9);
        }
    }
}

/// Symbols nested in symbols deeper than any real artwork count by their box instead of being followed.
#[test]
fn very_deep_symbols_count_by_their_box() {
    let mut s = session();
    let mut object = up(&mut s, 0.0);
    for depth in 0..70 {
        select(&mut s, &[object]);
        object = made(run(&mut s, "symbol.new", json!({"name": format!("Nested {depth}")})));
    }
    let next = down(&mut s, 400.0);
    select(&mut s, &[object, next]);
    let reply = run(&mut s, "object.pushTogether", json!({}));
    assert_eq!(reply["warning"], COMPLEX_WARNING);
    all_near(&lefts(&s, &[next]), &[100.0], 1e-9);
    let steps = undo_steps(&s);
    let reply = run(&mut s, "object.pushTogether", json!({}));
    assert_eq!(reply["warning"], COMPLEX_WARNING);
    assert_eq!(undo_steps(&s), steps);
}

/// Seventeen symbols that each hold the one before twice stand for 131,072 triangles. They are not
/// all expanded: the instance counts by its box.
#[test]
fn symbols_that_multiply_count_by_their_box() {
    let mut s = session();
    let mut object = up(&mut s, 0.0);
    for depth in 0..17 {
        select(&mut s, &[object]);
        let copy = run(&mut s, "edit.duplicate", json!({"dx": 0, "dy": 0}))["ids"][0].as_u64().unwrap();
        select(&mut s, &[object, NodeId(copy)]);
        object = made(run(&mut s, "symbol.new", json!({"name": format!("Twice {depth}")})));
    }
    let next = down(&mut s, 400.0);
    select(&mut s, &[object, next]);
    let reply = run(&mut s, "object.pushTogether", json!({}));
    assert_eq!(reply["warning"], COMPLEX_WARNING);
    all_near(&lefts(&s, &[next]), &[100.0], 1e-9);
}

/// The generated groups and triangles, together with their outlines, exceed the budget.
#[test]
fn a_large_grid_repeat_counts_by_its_box() {
    let mut s = session();
    let triangle = up(&mut s, 0.0);
    select(&mut s, &[triangle]);
    let repeat = made(run(&mut s, "object.repeat.grid", json!({"rows": 500, "cols": 280, "hSpacing": 0, "vSpacing": 100})));
    let right = bounds(&s, repeat).x1;
    let next = down(&mut s, right + 400.0);
    select(&mut s, &[repeat, next]);
    let reply = run(&mut s, "object.pushTogether", json!({"bounds": "geometric"}));
    assert_eq!(reply["warning"], COMPLEX_WARNING);
    // Along the first row the two slanted sides could meet 50 pt inside the repeat's box.
    all_near(&lefts(&s, &[next]), &[right], 1e-9);
}

/// Type counts by its glyphs: the box of a lowercase letter keeps room above and beside it.
#[test]
fn type_counts_by_its_glyphs() {
    for bounds_kind in ["geometric", "preview"] {
        let mut s = session();
        let text = made(run(&mut s, "text.create", json!({"x": 100, "y": 100, "text": "l", "size": 100})));
        run(&mut s, "paint.setStroke", json!({"none": true}));
        let tall = rect(&mut s, 400.0, 0.0, 10.0, 200.0);
        run(&mut s, "paint.setStroke", json!({"none": true}));
        select(&mut s, &[text, tall]);
        run(&mut s, "object.pushTogether", json!({"bounds": bounds_kind}));
        let st = s.doc().unwrap();
        let NodeKind::Text(t) = &st.doc.node(text).unwrap().kind else { panic!("type") };
        let ink = vectorcraft_text::layout(vectorcraft_text::FontDb::global(), t).ink_bounds().unwrap();
        let right = t.xf.transform_rect_bbox(ink).x1;
        let got = lefts(&s, &[tall])[0];
        assert!(right < bounds(&s, text).x1, "the box is wider than the glyph");
        // The outline is made of straight pieces, up to 0.001 pt inside the curves.
        all_near(&[got], &[right], 1e-2);
    }
}

/// A geometry effect moves what is drawn, and only preview bounds follow it.
#[test]
fn geometry_effects_count_with_preview_bounds() {
    for (bounds_kind, left) in [("geometric", 50.0), ("preview", 80.0)] {
        let mut s = session();
        let a = up(&mut s, 0.0);
        run(&mut s, "paint.setStroke", json!({"none": true}));
        run(&mut s, "effect.apply", json!({"effect": "distort.transform", "params": {"moveH": 30}}));
        let b = down(&mut s, 400.0);
        run(&mut s, "paint.setStroke", json!({"none": true}));
        select(&mut s, &[a, b]);
        run(&mut s, "object.pushTogether", json!({"bounds": bounds_kind}));
        all_near(&lefts(&s, &[a, b]), &[0.0, left], 1e-6);
    }
}

#[test]
fn compound_shape_member_effects_count_with_preview_bounds() {
    for (bounds_kind, left) in [("geometric", 100.0), ("preview", 130.0)] {
        let mut s = session();
        let a = rect(&mut s, 0.0, 0.0, 80.0, 100.0);
        let b = rect(&mut s, 40.0, 0.0, 60.0, 100.0);
        select(&mut s, &[a, b]);
        run(&mut s, "paint.setStroke", json!({"none": true}));
        let shape = made(run(&mut s, "object.compoundShape.make", json!({})));
        let d = Arc::make_mut(&mut s.doc_mut().unwrap().doc);
        d.node_mut(b).unwrap().appearance.effects.push(vectorcraft_doc::Effect {
            id: "distort.transform".into(),
            params: json!({"moveH": 30}),
            visible: true,
        });
        let next = rect(&mut s, 400.0, 0.0, 40.0, 100.0);
        run(&mut s, "paint.setStroke", json!({"none": true}));
        select(&mut s, &[shape, next]);
        let reply = run(&mut s, "object.pushTogether", json!({"bounds": bounds_kind}));
        assert!(reply.get("warning").is_none());
        all_near(&lefts(&s, &[next]), &[left], 1e-6);
    }
}

#[test]
fn symbol_instance_fill_effects_count_with_preview_bounds() {
    for (bounds_kind, left) in [("geometric", 50.0), ("preview", 80.0)] {
        let mut s = session();
        up(&mut s, 0.0);
        run(&mut s, "paint.setStroke", json!({"none": true}));
        let instance = made(run(&mut s, "symbol.new", json!({"name": "Triangle"})));
        let d = Arc::make_mut(&mut s.doc_mut().unwrap().doc);
        let n = d.node_mut(instance).unwrap();
        n.appearance.set_fill(Paint::None);
        n.appearance.fill_mut().unwrap().effects.push(vectorcraft_doc::Effect {
            id: "distort.transform".into(),
            params: json!({"moveH": 30}),
            visible: true,
        });
        let next = down(&mut s, 400.0);
        run(&mut s, "paint.setStroke", json!({"none": true}));
        select(&mut s, &[instance, next]);
        let reply = run(&mut s, "object.pushTogether", json!({"bounds": bounds_kind}));
        assert!(reply.get("warning").is_none());
        all_near(&lefts(&s, &[next]), &[left], 1e-6);
    }
}

#[test]
fn a_symbol_with_a_mesh_and_drop_shadow_counts_by_its_members() {
    let mut s = session();
    let triangle = up(&mut s, 0.0);
    run(&mut s, "paint.setStroke", json!({"none": true}));
    run(&mut s, "effect.apply", json!({"effect": "stylize.dropShadow", "item": null, "params": {"x": 20, "y": 0, "blur": 0}}));
    let small = rect(&mut s, 45.0, 70.0, 10.0, 10.0);
    let mesh = vectorcraft_doc::live::GradientMesh::from_surface(1, 1, &|u, v| Point::new(45.0 + 10.0 * u, 70.0 + 10.0 * v), &|_, _| Color::BLACK);
    let n = Arc::make_mut(&mut s.doc_mut().unwrap().doc).node_mut(small).unwrap();
    n.kind = NodeKind::Mesh(mesh);
    n.appearance = Default::default();
    select(&mut s, &[triangle, small]);
    let instance = made(run(&mut s, "symbol.new", json!({"name": "Triangle and mesh"})));
    let next = down(&mut s, 400.0);
    run(&mut s, "paint.setStroke", json!({"none": true}));
    select(&mut s, &[instance, next]);
    let reply = run(&mut s, "object.pushTogether", json!({"bounds": "preview"}));
    assert!(reply.get("warning").is_none());
    all_near(&lefts(&s, &[instance, next]), &[0.0, 50.0], 1e-6);
}

/// The clipping path's geometry effects change contact only with preview bounds.
#[test]
fn clipping_path_effects_count_with_preview_bounds() {
    for (bounds_kind, left) in [("geometric", 50.0), ("preview", 80.0)] {
        let mut s = session();
        let art = rect(&mut s, 0.0, 0.0, 150.0, 100.0);
        let clip = up(&mut s, 0.0);
        select(&mut s, &[art, clip]);
        let group = made(run(&mut s, "object.clippingMask.make", json!({})));
        run(&mut s, "effect.apply", json!({"ids": [clip.0], "effect": "distort.transform", "item": null, "params": {"moveH": 30}}));
        let next = down(&mut s, 400.0);
        run(&mut s, "paint.setStroke", json!({"none": true}));
        select(&mut s, &[group, next]);
        run(&mut s, "object.pushTogether", json!({"bounds": bounds_kind}));
        all_near(&lefts(&s, &[next]), &[left], 1e-6);
    }
}

/// The stroked clipping path and the region it clips to both move left. The original path
/// would stop the next object too early, even when the clip group is nested.
#[test]
fn a_stroked_clipping_path_uses_its_transformed_outline() {
    for nested in [false, true] {
        let mut s = session();
        let art = rect(&mut s, 0.0, 0.0, 150.0, 100.0);
        let clip = rect(&mut s, 50.0, 20.0, 20.0, 40.0);
        select(&mut s, &[art, clip]);
        let mut group = made(run(&mut s, "object.clippingMask.make", json!({})));
        {
            let d = Arc::make_mut(&mut s.doc_mut().unwrap().doc);
            let clip = d.node_mut(clip).unwrap();
            clip.appearance = Appearance::basic(Paint::None, Paint::solid(Color::BLACK), 4.0).into();
            clip.appearance.effects.push(vectorcraft_doc::Effect { id: "distort.transform".into(), params: json!({"moveH": -30}), visible: true });
        }
        if nested {
            let far_below = rect(&mut s, 0.0, 200.0, 10.0, 10.0);
            select(&mut s, &[group, far_below]);
            group = made(run(&mut s, "object.group", json!({})));
        }
        let next = rect(&mut s, 200.0, 30.0, 10.0, 10.0);
        run(&mut s, "paint.setStroke", json!({"none": true}));
        select(&mut s, &[group, next]);
        let reply = run(&mut s, "object.pushTogether", json!({"bounds": "preview"}));
        assert!(reply.get("warning").is_none());
        all_near(&lefts(&s, &[next]), &[42.0], 1e-6);
    }
}

/// The mask members' boxes overlap after the move, but their triangular regions do not.
#[test]
fn an_empty_overlap_mask_stays_put_and_stops_nothing() {
    for (bounds_kind, symbol) in [("geometric", false), ("preview", false), ("geometric", true), ("preview", true)] {
        let mut s = session();
        let anchor = rect(&mut s, 0.0, 20.0, 10.0, 10.0);
        let art = rect(&mut s, 40.0, 0.0, 80.0, 60.0);
        let a = path(&mut s, "M50 0 L100 0 L50 50 Z");
        let b = path(&mut s, "M80 50 L80 10 L40 50 Z");
        select(&mut s, &[a, b]);
        let mask = made(run(&mut s, "object.group", json!({})));
        select(&mut s, &[art, mask]);
        let group = made(run(&mut s, "object.clippingMask.make", json!({})));
        let member = Arc::make_mut(&mut s.doc_mut().unwrap().doc).node_mut(b).unwrap();
        member.transform(Affine::translate((20.0, 0.0)), false);
        // With a live effect, the geometric clip box is estimated from the members' boxes.
        member.appearance.effects.push(vectorcraft_doc::Effect { id: "distort.transform".into(), params: json!({"moveH": 1}), visible: true });
        let group = if symbol { made(run(&mut s, "symbol.new", json!({"name": "Empty mask", "ids": [group.0]}))) } else { group };
        let stationary = if symbol { group } else { b };
        let next = rect(&mut s, 200.0, 20.0, 10.0, 10.0);
        select(&mut s, &[anchor, next]);
        run(&mut s, "paint.setStroke", json!({"none": true}));
        let before = bounds(&s, stationary);
        select(&mut s, &[group, next]);
        let steps = undo_steps(&s);
        let e = s.execute("object.pushTogether", &json!({"bounds": bounds_kind})).unwrap_err().to_string();
        assert!(e.contains("select at least two objects"), "{e}");
        assert_eq!(undo_steps(&s), steps);
        assert_eq!(bounds(&s, stationary), before);
        assert_eq!(bounds(&s, next).x0, 200.0);

        select(&mut s, &[anchor, group, next]);
        let reply = run(&mut s, "object.pushTogether", json!({"bounds": bounds_kind}));
        assert!(reply.get("warning").is_none());
        all_near(&lefts(&s, &[anchor, next]), &[0.0, 10.0], 1e-9);
        assert_eq!(bounds(&s, stationary), before);
    }
}

#[test]
fn accumulated_spacing_that_overflows_changes_nothing() {
    let mut s = session();
    let ids = [rect(&mut s, 0.0, 0.0, 10.0, 10.0), rect(&mut s, 50.0, 0.0, 10.0, 10.0), rect(&mut s, 100.0, 0.0, 10.0, 10.0)];
    select(&mut s, &ids);
    let (before, steps) = (ids.map(|id| bounds(&s, id)), undo_steps(&s));
    let e = s.execute("object.pushTogether", &json!({"spacing": 1e308})).unwrap_err().to_string();
    assert!(e.contains("the objects are too far apart"), "{e}");
    assert_eq!((ids.map(|id| bounds(&s, id)), undo_steps(&s)), (before, steps));
}

#[test]
fn a_canceled_push_changes_nothing() {
    let mut s = session();
    let ids = triangles(&mut s);
    let state = |s: &Session| (lefts(s, &ids), s.doc().unwrap().revision, undo_steps(s));
    let before = state(&s);
    let token = cancel::CancelToken::new();
    token.cancel();
    let r = cancel::scope(&token, None, || s.execute("object.pushTogether", &json!({})));
    assert!(matches!(r, Err(EngineError::Cancelled)), "{r:?}");
    assert_eq!(state(&s), before);
    run(&mut s, "object.pushTogether", json!({}));
    all_near(&lefts(&s, &ids), &[20.0, 70.0, 120.0, 170.0, 220.0], 1e-9);
}

/// A group's own stroke goes around its members, and preview bounds take it in.
#[test]
fn a_stroke_of_the_group_counts_with_preview_bounds() {
    let mut s = session();
    let ids = [rect(&mut s, 0.0, 0.0, 40.0, 40.0), rect(&mut s, 50.0, 0.0, 40.0, 40.0)];
    select(&mut s, &ids);
    run(&mut s, "paint.setStroke", json!({"none": true}));
    let group = made(run(&mut s, "object.group", json!({})));
    let stroke = StrokeLayer::new(Paint::solid(Color::BLACK), 20.0);
    let st = s.doc_mut().unwrap();
    std::sync::Arc::make_mut(&mut st.doc).node_mut(group).unwrap().appearance.items.push(AppearanceItem::Stroke(stroke));
    let next = rect(&mut s, 300.0, 0.0, 40.0, 40.0);
    run(&mut s, "paint.setStroke", json!({"none": true}));
    select(&mut s, &[group, next]);
    run(&mut s, "object.pushTogether", json!({"bounds": "preview"}));
    all_near(&lefts(&s, &[next]), &[100.0], 1e-6);
}

/// Brush art has no outline of its own here: a brushed path counts by its box.
#[test]
fn a_brushed_path_counts_by_its_box() {
    let mut s = session();
    let a = up(&mut s, 0.0);
    run(&mut s, "brush.apply", json!({"name": "Tapered Stroke"}));
    let edge = vectorcraft_render::effects::preview::bounds_of(&s.doc().unwrap().doc, &[a], true).unwrap().x1;
    let b = down(&mut s, 400.0);
    run(&mut s, "paint.setStroke", json!({"none": true}));
    select(&mut s, &[a, b]);
    let reply = run(&mut s, "object.pushTogether", json!({"bounds": "preview"}));
    assert!(reply.get("warning").is_none());
    all_near(&lefts(&s, &[b]), &[edge], 1e-6);
}

/// Probe near the top of the preview box, away from the widest part of the glyph or triangle.
fn touches_preview_box(s: &mut Session, id: NodeId) {
    let b = vectorcraft_render::effects::preview::bounds_of(&s.doc().unwrap().doc, &[id], true).unwrap();
    let next = rect(s, b.x1 + 300.0, b.y0 + b.height() * 0.1, 10.0, b.height() * 0.05);
    run(s, "paint.setStroke", json!({"none": true}));
    select(s, &[id, next]);
    let reply = run(s, "object.pushTogether", json!({"bounds": "preview"}));
    assert!(reply.get("warning").is_none());
    all_near(&lefts(s, &[next]), &[b.x1], 1e-6);
}

fn move_effect(s: &mut Session, id: NodeId) {
    run(s, "effect.apply", json!({"ids": [id.0], "effect": "distort.transform", "item": null, "params": {"moveH": 30}}));
}

fn group_with_small_member(s: &mut Session, id: NodeId) -> NodeId {
    let b = bounds(s, id);
    let small = rect(s, b.x0, b.y0, 1.0, 1.0);
    run(s, "paint.setStroke", json!({"none": true}));
    select(s, &[id, small]);
    made(run(s, "object.group", json!({})))
}

#[test]
fn inline_graphics_count_by_the_box_before_geometry_effects() {
    for container in ["text", "symbol member", "symbol instance", "group", "envelope"] {
        let mut s = session();
        rect(&mut s, 600.0, 500.0, 50.0, 50.0);
        run(&mut s, "symbol.new", json!({"name": "Inline"}));
        run(&mut s, "edit.clear", json!({}));
        let text = made(run(&mut s, "text.create", json!({"x": 100, "y": 100, "text": "A", "size": 100})));
        run(&mut s, "paint.setStroke", json!({"none": true}));
        run(&mut s, "text.insertInline", json!({"id": text.0, "at": 1, "symbol": "Inline"}));
        let id = match container {
            "symbol member" | "symbol instance" => {
                if container == "symbol member" {
                    move_effect(&mut s, text);
                }
                made(run(&mut s, "symbol.new", json!({"name": "Holder", "ids": [text.0]})))
            }
            "group" => group_with_small_member(&mut s, text),
            "envelope" => made(run(&mut s, "object.envelope.makeWithWarp", json!({"style": "arch", "bend": 10}))),
            _ => text,
        };
        if container != "symbol member" {
            move_effect(&mut s, id);
        }
        touches_preview_box(&mut s, id);
    }
}

#[test]
fn a_mesh_with_geometry_effects_counts_by_its_box() {
    let mut s = session();
    let id = up(&mut s, 0.0);
    let mesh =
        vectorcraft_doc::live::GradientMesh::from_surface(1, 1, &|u, v| Point::new(50.0 + 50.0 * (u - v), 50.0 * (u + v)), &|_, _| Color::BLACK);
    let n = Arc::make_mut(&mut s.doc_mut().unwrap().doc).node_mut(id).unwrap();
    n.kind = NodeKind::Mesh(mesh);
    n.appearance = Default::default();
    move_effect(&mut s, id);
    touches_preview_box(&mut s, id);
}

#[test]
fn a_group_effect_preserves_the_box_fallback_for_projected_type() {
    for effect in ["perspective", "threeD.extrude"] {
        let mut s = session();
        let text = made(run(&mut s, "text.create", json!({"x": 100, "y": 100, "text": "A", "size": 100})));
        run(&mut s, "paint.setStroke", json!({"none": true}));
        if effect == "perspective" {
            run(&mut s, "perspective.attach", json!({"ids": [text.0], "plane": "right"}));
        } else {
            run(&mut s, "effect.apply", json!({"ids": [text.0], "effect": effect, "params": {"depth": 20}}));
        }
        let group = group_with_small_member(&mut s, text);
        move_effect(&mut s, group);
        touches_preview_box(&mut s, group);
    }
}

#[test]
fn a_groups_own_brush_counts_by_its_box() {
    let mut s = session();
    let a = up(&mut s, 0.0);
    let b = path(&mut s, "M0 300 L50 200 L100 300 Z");
    select(&mut s, &[a, b]);
    run(&mut s, "paint.setStroke", json!({"none": true}));
    let group = made(run(&mut s, "object.group", json!({})));
    let mut stroke = StrokeLayer::new(Paint::solid(Color::BLACK), 4.0);
    stroke.brush = Some("Tapered Stroke".into());
    let d = Arc::make_mut(&mut s.doc_mut().unwrap().doc);
    d.node_mut(group).unwrap().appearance.items.push(AppearanceItem::Stroke(stroke));
    move_effect(&mut s, group);
    let edge = vectorcraft_render::effects::preview::bounds_of(&s.doc().unwrap().doc, &[group], true).unwrap().x1;
    let next = rect(&mut s, edge + 300.0, 140.0, 10.0, 20.0);
    run(&mut s, "paint.setStroke", json!({"none": true}));
    select(&mut s, &[group, next]);
    run(&mut s, "object.pushTogether", json!({"bounds": "preview"}));
    all_near(&lefts(&s, &[next]), &[edge], 1e-6);
}

#[test]
fn bad_params_and_selections_are_errors_that_change_nothing() {
    let mut s = session();
    let ids = triangles(&mut s);
    let (before, steps) = (lefts(&s, &ids), undo_steps(&s));
    for (p, message) in [
        (json!({"axis": "diagonal"}), "`axis` must be one of horizontal, vertical"),
        (json!({"spacing": "5"}), "`spacing` must be a number"),
        (json!({"bounds": "page"}), "`bounds` must be one of preview, geometric"),
        (json!({"patterns": 1}), "`patterns` must be true or false"),
    ] {
        let e = s.execute("object.pushTogether", &p).unwrap_err().to_string();
        assert!(e.ends_with(message), "{p}: {e}");
    }
    select(&mut s, &ids[..1]);
    let e = s.execute("object.pushTogether", &json!({})).unwrap_err().to_string();
    assert!(e.contains("select at least two objects"), "{e}");
    select(&mut s, &ids);
    run(&mut s, "select.anchors", json!({"id": ids[0].0, "anchors": [[0, 0]], "mode": "add"}));
    let e = s.execute("object.pushTogether", &json!({})).unwrap_err().to_string();
    assert!(e.contains("select whole objects, not anchor points"), "{e}");
    assert_eq!((lefts(&s, &ids), undo_steps(&s)), (before, steps));
}
