//! Use Preview Bounds ([`effects::preview`]) compared with the pixels painted: the measured box
//! holds exactly the painted pixels and the object's editing box. The shadows have no blur and the
//! Rasterize images no soft edge, so the edges are exact.

use std::sync::Arc;

use craft_geom::{PathData, Point, SubPath, shapes};
use serde_json::{Value, json};
use vectorcraft_color::{Color, Paint};
use vectorcraft_doc::{Appearance, AppearanceItem, Effect, Node, NodeId, NodeKind, OrientedBox, Symbol};

use crate::*;

fn effect(id: &str, params: Value) -> Effect {
    Effect { id: id.into(), params, visible: true }
}

/// An opaque Drop Shadow without blur.
fn shadow(x: f64, y: f64) -> Effect {
    effect("stylize.dropShadow", json!({"x": x, "y": y, "blur": 0, "opacity": 100, "mode": "normal"}))
}

/// Rasterize at 72 ppi, on white when `white`.
fn rasterize(white: bool, clipping_mask: bool, add_around: f64) -> Effect {
    let background = if white { "white" } else { "transparent" };
    effect(
        "rasterize",
        json!({"useDocumentResolution": false, "resolution": 72, "background": background, "clippingMask": clipping_mask, "addAround": add_around}),
    )
}

fn doc() -> Document {
    Document::new(400.0, 400.0)
}

fn black() -> Paint {
    Paint::solid(Color::BLACK)
}

fn path(d: &mut Document, p: PathData, ap: Appearance) -> Node {
    Node::path(d.alloc_id(), p, ap)
}

/// A black square without a stroke.
fn square(d: &mut Document, x: f64, y: f64, size: f64) -> Node {
    path(d, shapes::rectangle(Rect::new(x, y, x + size, y + size)), Appearance::basic(black(), Paint::None, 0.0))
}

fn group(d: &mut Document, members: Vec<Node>) -> Node {
    Node::group(d.alloc_id(), members.into_iter().map(Arc::new).collect())
}

/// `n` with `fx` as its own effects.
fn with(mut n: Node, fx: &[Effect]) -> Node {
    n.appearance.effects = fx.to_vec();
    n
}

/// `n` with `fx` on its fill.
fn with_fill(mut n: Node, fx: &[Effect]) -> Node {
    for item in n.appearance.items.iter_mut().filter(|i| i.is_fill()) {
        *item.effects_mut() = fx.to_vec();
    }
    n
}

/// The page's only object, `n`.
fn insert(d: &mut Document, n: Node) -> NodeId {
    let (layer, id) = (d.layers[0].id, n.id);
    d.insert(Some(layer), 0, n).unwrap();
    id
}

/// The box of the pixels `d` paints, at two pixels a point.
fn painted(d: &Document) -> Option<Rect> {
    let opts = RenderOptions { background: None, artboards: false, ..Default::default() };
    let image = Renderer::new().render(d, 800, 800, Affine::scale(2.0), &opts);
    let width = image.width as usize;
    let boxes = image.pixels.as_chunks::<4>().0.iter().enumerate().filter(|(_, p)| p[3] > 2).map(|(i, _)| {
        let (x, y) = ((i % width) as f64 / 2.0, (i / width) as f64 / 2.0);
        Rect::new(x, y, x + 0.5, y + 0.5)
    });
    boxes.reduce(|a, b| a.union(b))
}

/// Whether the sides of `a` and `b` are within `tolerance` of each other.
fn near(a: Rect, b: Rect, tolerance: f64) -> bool {
    [a.x0 - b.x0, a.y0 - b.y0, a.x1 - b.x1, a.y1 - b.y1].iter().all(|d| d.abs() <= tolerance)
}

/// Asserts that `n` alone on the page measures as what it paints together with its editing box,
/// within `tolerance`, and gives that box.
fn assert_measured_as_painted(mut d: Document, n: Node, tolerance: f64, what: &str) -> Rect {
    let id = insert(&mut d, n);
    let editing = effects::preview::visual_bounds(&d.symbol_boxes(), d.node(id).unwrap()).unwrap();
    let expected = painted(&d).map_or(editing, |p| p.union(editing));
    let measured = effects::preview::bounds_of(&d, &[id], true).unwrap();
    assert!(near(measured, expected, tolerance), "{what}: measured {measured:?}, painted with the editing box {expected:?}");
    measured
}

#[test]
fn a_white_rasterize_measures_as_the_image_it_paints() {
    let stacks: [(&str, Vec<Effect>, Rect); 7] = [
        // A shadow 40 pt to one side gives the image room on every side.
        ("a shadow", vec![shadow(40.0, 0.0), rasterize(true, false, 0.0)], Rect::new(60.0, 60.0, 240.0, 240.0)),
        // A clipping mask cuts the paint and leaves the room.
        ("a clipped shadow", vec![shadow(40.0, 0.0), rasterize(false, true, 0.0), rasterize(true, false, 5.0)], Rect::new(55.0, 55.0, 245.0, 245.0)),
        ("a clipped image", vec![rasterize(false, true, 10.0), rasterize(true, false, 10.0)], Rect::new(80.0, 80.0, 220.0, 220.0)),
        // A clipping mask after the image clips to it.
        (
            "an image and a mask",
            vec![rasterize(true, false, 20.0), rasterize(false, true, 0.0), shadow(0.0, 40.0)],
            Rect::new(80.0, 80.0, 220.0, 260.0),
        ),
        (
            "a shadow, an image and a mask",
            vec![shadow(40.0, 0.0), rasterize(true, false, 0.0), rasterize(false, true, 0.0), shadow(0.0, 50.0)],
            Rect::new(60.0, 60.0, 240.0, 290.0),
        ),
        // A white image clipped to the outline fills it.
        ("a white mask", vec![shadow(40.0, 0.0), rasterize(true, true, 0.0)], Rect::new(100.0, 100.0, 200.0, 200.0)),
        // Without a background the pixels past the shadow stay clear.
        ("a clear image", vec![shadow(40.0, 0.0), rasterize(false, false, 0.0)], Rect::new(100.0, 100.0, 240.0, 200.0)),
    ];
    for (what, fx, expected) in stacks {
        for fill in [false, true] {
            let mut d = doc();
            let n = square(&mut d, 100.0, 100.0, 100.0);
            let n = if fill { with_fill(n, &fx) } else { with(n, &fx) };
            let measured = assert_measured_as_painted(d, n, 1e-6, what);
            assert!(near(measured, expected, 1e-6), "{what}, fill {fill}: {measured:?}");
        }
    }
}

#[test]
fn a_clipped_line_keeps_the_room_of_its_image() {
    // The outline of a straight line fills nothing, so the mask leaves no paint. The image on white
    // after it still covers the 20 pt wide line and the 10 pt around it.
    let mut d = doc();
    let n = path(&mut d, shapes::line(Point::new(100.0, 100.0), Point::new(300.0, 100.0)), Appearance::basic(Paint::None, black(), 20.0));
    let n = with(n, &[rasterize(false, true, 0.0), rasterize(true, false, 10.0)]);
    let measured = assert_measured_as_painted(d, n, 1e-6, "line");
    assert!(near(measured, Rect::new(90.0, 80.0, 310.0, 120.0), 1e-6), "{measured:?}");
}

#[test]
fn a_groups_effects_spread_from_what_its_members_paint() {
    let unpainted = |d: &mut Document| path(d, shapes::rectangle(Rect::new(200.0, 200.0, 300.0, 300.0)), Appearance::default());
    // The shadow of the painted square ends at 210, inside the group's editing box.
    let mut d = doc();
    let members = vec![square(&mut d, 100.0, 100.0, 50.0), unpainted(&mut d)];
    let g = with(group(&mut d, members), &[shadow(60.0, 0.0)]);
    let measured = assert_measured_as_painted(d, g, 1e-6, "shadow");
    assert!(near(measured, Rect::new(100.0, 100.0, 300.0, 300.0), 1e-6), "{measured:?}");
    // An image on white is made over the unpainted member too.
    let mut d = doc();
    let members = vec![square(&mut d, 100.0, 100.0, 50.0), unpainted(&mut d)];
    let g = with(group(&mut d, members), &[rasterize(true, false, 10.0)]);
    assert_measured_as_painted(d, g, 1e-6, "white");
    // A member's shadow to one side gives the group's image room on every side.
    let mut d = doc();
    let member = with(square(&mut d, 150.0, 150.0, 50.0), &[shadow(40.0, 0.0)]);
    let g = with(group(&mut d, vec![member]), &[rasterize(true, false, 0.0)]);
    let measured = assert_measured_as_painted(d, g, 1e-6, "member shadow");
    assert!(near(measured, Rect::new(110.0, 110.0, 240.0, 240.0), 1e-6), "{measured:?}");
    // A member without paint of its own whose white image casts the shadow.
    for alone in [true, false] {
        let mut d = doc();
        let imaged = with(unpainted(&mut d), &[rasterize(true, false, 10.0)]);
        let n = if alone { imaged } else { with(group(&mut d, vec![imaged]), &[shadow(60.0, 0.0)]) };
        assert_measured_as_painted(d, n, 1e-6, &format!("an unpainted member's image, alone {alone}"));
    }
    // A member group with unpainted art of its own, and a member at 0% opacity.
    let mut d = doc();
    let mut faded = square(&mut d, 250.0, 100.0, 50.0);
    faded.opacity = 0.0;
    let members = vec![square(&mut d, 100.0, 100.0, 50.0), unpainted(&mut d)];
    let inner = group(&mut d, members);
    let g = with(group(&mut d, vec![inner, faded]), &[shadow(80.0, 0.0)]);
    let measured = assert_measured_as_painted(d, g, 1e-6, "nested");
    assert!(near(measured, Rect::new(100.0, 100.0, 300.0, 300.0), 1e-6), "{measured:?}");
}

#[test]
fn a_clip_groups_effects_spread_from_the_art_its_clip_shows() {
    // The clipping path covers 80 to 200 and paints nothing. `stroked` gives it a 10 pt stroke.
    let clipped = |d: &mut Document, art: Node, stroked: bool, fx: &[Effect]| {
        let ap = if stroked { Appearance::basic(Paint::None, black(), 10.0) } else { Appearance::default() };
        let clip = path(d, shapes::rectangle(Rect::new(80.0, 80.0, 200.0, 200.0)), ap);
        let mut g = with(group(d, vec![clip, art]), fx);
        g.set_clips(true);
        g
    };
    let mut d = doc();
    let art = square(&mut d, 100.0, 100.0, 50.0);
    let g = clipped(&mut d, art, false, &[shadow(60.0, 0.0)]);
    let measured = assert_measured_as_painted(d, g, 1e-6, "art inside the clip");
    assert!(near(measured, Rect::new(80.0, 80.0, 210.0, 200.0), 1e-6), "{measured:?}");
    // Art past the clip is cut off before the shadow, and so is its own shadow.
    let mut d = doc();
    let art = with(square(&mut d, 150.0, 100.0, 40.0), &[shadow(100.0, 0.0)]);
    let g = clipped(&mut d, art, false, &[shadow(0.0, 90.0)]);
    assert_measured_as_painted(d, g, 1e-6, "a member's shadow past the clip");
    // The clipping path's stroke is painted outside the clip and casts the shadow too.
    let mut d = doc();
    let art = square(&mut d, 100.0, 100.0, 50.0);
    let g = clipped(&mut d, art, true, &[shadow(60.0, 0.0)]);
    let measured = assert_measured_as_painted(d, g, 1e-6, "stroked clip");
    assert!(near(measured, Rect::new(75.0, 75.0, 265.0, 205.0), 1e-6), "{measured:?}");
    // Art the clip hides casts nothing.
    let mut d = doc();
    let art = square(&mut d, 300.0, 300.0, 50.0);
    let g = clipped(&mut d, art, false, &[shadow(60.0, 0.0)]);
    assert_measured_as_painted(d, g, 1e-6, "hidden art");
}

#[test]
fn a_clip_groups_effects_spread_from_the_filled_part_of_its_clip() {
    let triangle = PathData::single(SubPath::polyline(&[(100.0, 100.0), (200.0, 100.0), (100.0, 200.0)].map(Point::from), true));
    // A square with a square hole.
    let outer = shapes::rectangle(Rect::new(100.0, 100.0, 200.0, 200.0));
    let mut hole = shapes::rectangle(Rect::new(120.0, 120.0, 180.0, 180.0));
    hole.reverse();
    let frame = PathData::new(outer.subpaths.into_iter().chain(hole.subpaths).collect());
    let circle = shapes::ellipse(Rect::new(100.0, 100.0, 200.0, 200.0));
    for (what, clip, art, right) in [
        ("the triangle's empty corner", &triangle, Rect::new(175.0, 175.0, 185.0, 185.0), None),
        ("inside the triangle", &triangle, Rect::new(110.0, 110.0, 120.0, 120.0), Some(220.0)),
        // The slanted side passes 150, 150 and cuts the square's right side off.
        ("across the triangle's side", &triangle, Rect::new(130.0, 140.0, 190.0, 150.0), Some(260.0)),
        ("in the hole", &frame, Rect::new(140.0, 140.0, 160.0, 160.0), None),
        ("across the hole's side", &frame, Rect::new(110.0, 140.0, 160.0, 160.0), Some(220.0)),
        ("around the clip", &frame, Rect::new(50.0, 50.0, 250.0, 250.0), Some(300.0)),
        ("the circle's empty corner", &circle, Rect::new(101.0, 101.0, 108.0, 108.0), None),
        ("the circle's top", &circle, Rect::new(140.0, 90.0, 160.0, 130.0), Some(260.0)),
    ] {
        let mut d = doc();
        let clip = path(&mut d, clip.clone(), Appearance::default());
        let art = path(&mut d, shapes::rectangle(art), Appearance::basic(black(), Paint::None, 0.0));
        let mut g = with(group(&mut d, vec![clip, art]), &[shadow(100.0, 0.0)]);
        g.set_clips(true);
        let id = insert(&mut d, g);
        let pixels = painted(&d).unwrap_or_default();
        for measured in [effects::preview::bounds_of(&d, &[id], true).unwrap(), selection_box(&d, id, 0.0)] {
            assert!((measured.x1 - right.unwrap_or(200.0)).abs() < 1e-6, "{what}: {measured:?}");
            assert!(right.is_none() || (pixels.x1 - measured.x1).abs() <= 0.5, "{what}: {measured:?}, painted {pixels:?}");
        }
        assert_eq!(right.is_none(), pixels == Rect::ZERO, "{what}: {pixels:?}");
    }
}

#[test]
fn art_that_reaches_the_origin_is_cut_to_the_clip() {
    // The clip shows the art's corner from 100 to 110, and the shadow lies 50 pt left of it.
    let mut d = doc();
    let clip = path(&mut d, shapes::rectangle(Rect::new(100.0, 100.0, 200.0, 200.0)), Appearance::default());
    let art = path(&mut d, shapes::rectangle(Rect::new(0.0, 0.0, 110.0, 110.0)), Appearance::basic(black(), Paint::None, 0.0));
    let mut g = with(group(&mut d, vec![clip, art]), &[shadow(-50.0, 0.0)]);
    g.set_clips(true);
    let id = insert(&mut d, g);
    let pixels = painted(&d).unwrap();
    for measured in [effects::preview::bounds_of(&d, &[id], true).unwrap(), selection_box(&d, id, 0.0)] {
        assert!((measured.x0 - 50.0).abs() < 1e-6 && (pixels.x0 - measured.x0).abs() <= 0.5, "{measured:?}, painted {pixels:?}");
    }
}

#[test]
fn members_past_the_clip_work_limit_are_cut_by_the_clips_box() {
    // Every member lies in the empty corner of a triangle with 2,000 anchors on its slanted side.
    // 2^20 edges are enough to compare 400 members, and not 600.
    let measure = |count: usize| {
        let mut d = doc();
        let slant = (0..2000).map(|i| f64::from(i) / 20.0).map(|t| (200.0 - t, 100.0 + t));
        let corners: Vec<Point> = [(100.0, 100.0)].into_iter().chain(slant).chain([(100.0, 200.0)]).map(Point::from).collect();
        let clip = path(&mut d, PathData::single(SubPath::polyline(&corners, true)), Appearance::default());
        let members = std::iter::once(clip).chain((0..count).map(|_| square(&mut d, 175.0, 175.0, 10.0))).collect();
        let mut g = with(group(&mut d, members), &[shadow(100.0, 0.0)]);
        g.set_clips(true);
        let id = insert(&mut d, g);
        let m = effects::preview::Measure { preview: true, glyphs: false };
        let exact = effects::preview::checked_bounds_of_with(&d, &[id], m).is_ok();
        (effects::preview::bounds_of(&d, &[id], true).unwrap().x1, exact)
    };
    assert_eq!(measure(400), (200.0, true));
    assert_eq!(measure(600), (285.0, false));
}

/// A group of `count` instances of a 10 pt square that Offset Path draws 1 pt larger on every side,
/// the last one 100 pt right of the others, with `fx` on the group.
fn instances(d: &mut Document, count: usize, fx: &[Effect]) -> NodeId {
    let art = with(square(d, 0.0, 0.0, 10.0), &[effect("path.offsetPath", json!({"offset": 1}))]);
    d.symbols.push(Symbol { dynamic: false, name: "S".into(), art: Arc::new(art) });
    let members = (0..count)
        .map(|i| {
            let xf = Affine::translate((if i + 1 == count { 100.0 } else { 0.0 }, 0.0));
            Node::new(d.alloc_id(), NodeKind::SymbolInstance { symbol: "S".into(), xf })
        })
        .collect();
    let g = with(group(d, members), fx);
    insert(d, g)
}

/// The box the selection controls show for `id` in a frame turned by `angle` degrees.
fn selection_box(d: &Document, id: NodeId, angle: f64) -> Rect {
    let frame = OrientedBox { angle, rect: Rect::ZERO }.to_doc().inverse();
    let m = effects::preview::Measure { preview: true, glyphs: false };
    effects::preview::shown_bounds_in_with(&d.symbol_boxes(), &Default::default(), d.node(id).unwrap(), frame, m).unwrap()
}

#[test]
fn a_groups_effects_measure_as_many_symbol_instances_as_its_art() {
    // The last of 3,000 instances is drawn out to 111, and the 4,096 instances an object can measure
    // by their art are enough for the group's box and again for what its effects paint around.
    for (fx, left) in [(vec![shadow(50.0, 0.0)], -1.0), (vec![shadow(50.0, 0.0), rasterize(true, false, 0.0)], -51.0)] {
        let mut d = doc();
        let id = instances(&mut d, 3000, &fx);
        for measured in [effects::preview::bounds_of(&d, &[id], true).unwrap(), selection_box(&d, id, 0.0)] {
            assert!((measured.x0 - left).abs() < 1e-6 && (measured.x1 - 161.0).abs() < 1e-6, "{measured:?}");
        }
    }
    // Past 4,096 the others are measured without their effects, also for what a shadow is cast by.
    let mut d = doc();
    let id = instances(&mut d, 4097, &[shadow(50.0, 0.0)]);
    for measured in [effects::preview::bounds_of(&d, &[id], true).unwrap(), selection_box(&d, id, 0.0)] {
        assert!((measured.x0 + 1.0).abs() < 1e-6 && (measured.x1 - 160.0).abs() < 1e-6, "{measured:?}");
    }
}

/// An instance of a new symbol of `art`, placed by `xf`.
fn instance(d: &mut Document, art: Node, xf: Affine) -> Node {
    let symbol = format!("Art {}", d.symbols.len());
    d.symbols.push(Symbol { dynamic: true, name: symbol.clone(), art: Arc::new(art) });
    Node::new(d.alloc_id(), NodeKind::SymbolInstance { symbol, xf })
}

#[test]
fn effects_in_symbol_art_measure_as_they_are_painted() {
    let placements = [
        ("moved", Affine::translate((100.0, 120.0))),
        ("scaled", Affine::translate((100.0, 120.0)) * Affine::scale_non_uniform(2.0, 0.5)),
        ("turned", Affine::translate((200.0, 120.0)) * Affine::rotate(std::f64::consts::FRAC_PI_2)),
        ("reflected", Affine::translate((200.0, 120.0)) * Affine::scale_non_uniform(-1.0, 1.0)),
    ];
    let stacks = [
        ("a shadow", vec![shadow(60.0, 0.0)]),
        ("a white image", vec![shadow(30.0, 0.0), rasterize(true, false, 10.0)]),
        ("a masked image", vec![shadow(30.0, 0.0), rasterize(false, true, 0.0), shadow(0.0, 70.0)]),
        ("a shadow of a larger shape", vec![effect("path.offsetPath", json!({"offset": 5})), shadow(70.0, 0.0)]),
    ];
    for (placed, xf) in placements {
        for (what, fx) in &stacks {
            for fill in [false, true] {
                let mut d = doc();
                let art = square(&mut d, 0.0, 0.0, 50.0);
                let art = if fill { with_fill(art, fx) } else { with(art, fx) };
                let n = instance(&mut d, art, xf);
                assert_measured_as_painted(d, n, 1e-6, &format!("{what} {placed}, on the fill {fill}"));
            }
        }
    }
    // The image around a stroked square takes no room for longer miters than its corners have.
    let mut d = doc();
    let outlined = path(&mut d, shapes::rectangle(Rect::new(0.0, 0.0, 50.0, 50.0)), Appearance::basic(Paint::None, black(), 8.0));
    let art = with(outlined, &[shadow(30.0, 0.0)]);
    let n = instance(&mut d, art, Affine::translate((100.0, 120.0)));
    let outer = with(group(&mut d, vec![n]), &[rasterize(true, false, 0.0)]);
    let measured = assert_measured_as_painted(d, outer, 1e-6, "a stroked square");
    assert!(near(measured, Rect::new(66.0, 86.0, 184.0, 204.0), 1e-6), "{measured:?}");
    // The shadow keeps its offset while the instance is scaled.
    let mut d = doc();
    let art = with(square(&mut d, 0.0, 0.0, 50.0), &[shadow(60.0, 0.0)]);
    let n = instance(&mut d, art, Affine::translate((100.0, 100.0)) * Affine::scale(2.0));
    let measured = assert_measured_as_painted(d, n, 1e-6, "twice the size");
    assert!(near(measured, Rect::new(100.0, 100.0, 260.0, 200.0), 1e-6), "{measured:?}");
}

/// An Intertwine group of two 20 pt squares at `(150 + dx, 150)`, with `fx`.
fn intertwine(d: &mut Document, dx: f64, fx: &[Effect]) -> Node {
    let squares = (0..2).map(|_| Arc::new(square(d, 150.0 + dx, 150.0, 20.0))).collect();
    with(Node::new(d.alloc_id(), NodeKind::Intertwine { children: squares }), fx)
}

/// An image on white around a live object has the room of the art that geometry effects move in an
/// envelope, and of the regions they move where an Intertwine group clips in a blend or a repeat.
#[test]
fn an_image_holds_what_geometry_effects_move_in_a_live_object() {
    let image = |d: &mut Document, n: Node| with(group(d, vec![n]), &[rasterize(true, false, 0.0)]);
    for (what, in_symbol, grouped) in [("an Intertwine group", false, false), ("in a symbol", true, false), ("in a shadowed group", false, true)] {
        let mut d = doc();
        let member = |d: &mut Document, dx: f64| {
            let woven = intertwine(d, dx, &[effect("distort.transform", json!({"moveH": 100}))]);
            let woven = if in_symbol { instance(d, woven, Affine::IDENTITY) } else { woven };
            if grouped { with(group(d, vec![woven]), &[shadow(5.0, 0.0)]) } else { woven }
        };
        let envelope = live_object(&mut d, "envelope", &member);
        let outer = image(&mut d, envelope);
        let measured = assert_measured_as_painted(d, outer, 1e-6, what);
        assert!(measured.x1 >= 270.0 - 1e-6, "{what}: {measured:?}");
    }
    // The envelope makes a 40 pt square 120 pt wide, and Transform then makes that 240 pt. The square
    // is on its own or the clipping path of a clip group.
    for clips in [false, true] {
        let mut d = doc();
        let widen = effect("distort.transform", json!({"scaleH": 200, "scaleV": 100, "reference": 4}));
        let member = with(square(&mut d, 140.0, 140.0, 40.0), &[widen]);
        let member = if clips {
            let inside = square(&mut d, 140.0, 140.0, 40.0);
            let mut clipped = group(&mut d, vec![member, inside]);
            clipped.set_clips(true);
            clipped
        } else {
            member
        };
        let points = vectorcraft_doc::live::grid_points(Rect::new(140.0, 140.0, 260.0, 180.0), 1, 1);
        let envelope = NodeKind::Envelope {
            content: vec![Arc::new(member)],
            kind: Box::new(vectorcraft_doc::EnvelopeKind::Mesh { rows: 1, cols: 1, points, handles: vec![] }),
            fidelity: 50.0,
            editing: false,
            options: Default::default(),
            frame: Box::new(Affine::IDENTITY),
        };
        let envelope = Node::new(d.alloc_id(), envelope);
        let outer = image(&mut d, envelope);
        let measured = assert_measured_as_painted(d, outer, 0.6, &format!("widened art in an envelope, clipping {clips}"));
        assert!((measured.x0 - 80.0).abs() < 0.1 && (measured.x1 - 320.0).abs() < 0.1, "clipping {clips}: {measured:?}");
    }
    // A region that moves 40 pt adds that room, and one that Offset Path shrinks away adds none.
    let reshapes = [(effect("distort.transform", json!({"moveH": 40})), 40.0), (effect("path.offsetPath", json!({"offset": -30})), 0.0)];
    for (reshape, room) in reshapes {
        // With a shadow of its own the clip group is measured with everything in it.
        for (holder, own) in [("blend", 0.0), ("grid", 0.0), ("grid", 5.0)] {
            let mut d = doc();
            let member = |d: &mut Document, dx: f64| {
                let members = vec![intertwine(d, dx, std::slice::from_ref(&reshape)), square(d, 100.0 + dx, 100.0, 120.0)];
                let mut clipped = group(d, members);
                clipped.set_clips(true);
                if own > 0.0 { with(clipped, &[shadow(own, 0.0)]) } else { clipped }
            };
            let live = live_object(&mut d, holder, &member);
            let plain = live.visual_bounds_with(&d.symbol_boxes()).unwrap();
            let outer = image(&mut d, live);
            let what = format!("{} in a {holder}, with a shadow of {own}", reshape.id);
            let measured = assert_measured_as_painted(d, outer, 1e-6, &what);
            assert!(near(measured, plain.inflate(room + own, room + own), 1e-6), "{what}: {measured:?} around {plain:?}");
        }
    }
}

/// The shadow of an Intertwine group draws and is measured on its own, in a grid and in an envelope,
/// directly, through a symbol instance and in a shadowed group, and an image on white around it has
/// room for the shadow.
#[test]
fn the_shadow_of_an_intertwine_group_is_measured_where_it_is_painted() {
    for holder in ["none", "grid", "envelope"] {
        for (place, in_symbol, grouped) in [("directly", false, false), ("in a symbol", true, false), ("in a shadowed group", false, true)] {
            for image in [false, true] {
                let what = format!("holder {holder}, {place}, image {image}");
                let made = |fx: &[Effect]| {
                    let mut d = doc();
                    let member = |d: &mut Document, dx: f64| {
                        let woven = intertwine(d, dx, fx);
                        let woven = if in_symbol { instance(d, woven, Affine::IDENTITY) } else { woven };
                        if grouped { with(group(d, vec![woven]), &[shadow(5.0, 0.0)]) } else { woven }
                    };
                    let n = if holder == "none" { member(&mut d, 0.0) } else { live_object(&mut d, holder, &member) };
                    let n = if image { with(group(&mut d, vec![n]), &[rasterize(true, false, 0.0)]) } else { n };
                    assert_measured_as_painted(d, n, 1.5, &what)
                };
                let (plain, shadowed) = (made(&[]), made(&[shadow(0.0, 60.0)]));
                assert!(shadowed.y1 > plain.y1 + 50.0, "{what}: {shadowed:?}, without the shadow {plain:?}");
            }
        }
    }
}

/// The shadow of a group, a clip group or an instance with a 3D effect is measured where it is painted,
/// around the solids, whichever of the two effects is listed first. The edges of the solids are off
/// the pixel grid.
#[test]
fn a_shadow_of_solids_is_measured_where_it_is_painted() {
    let solid = effect("threeD.extrude", json!({"depth": 60, "rotationX": 0, "rotationY": 45, "rotationZ": 0}));
    for what in ["a group", "a clip group", "an instance"] {
        for (x, solid_first) in [(120.0, true), (120.0, false), (-120.0, true), (-120.0, false)] {
            let mut d = doc();
            // The member's own shadow is not drawn with the solids.
            let member = with(square(&mut d, 170.0, 170.0, 40.0), &[shadow(0.0, 100.0)]);
            let n = match what {
                "a group" => group(&mut d, vec![member]),
                "a clip group" => {
                    let clip = path(&mut d, shapes::rectangle(Rect::new(150.0, 150.0, 250.0, 250.0)), Appearance::default());
                    let mut g = group(&mut d, vec![clip, member]);
                    g.set_clips(true);
                    g
                }
                _ => instance(&mut d, member, Affine::IDENTITY),
            };
            let mut fx = vec![solid.clone(), shadow(x, 60.0)];
            if !solid_first {
                fx.reverse();
            }
            let what = format!("{what}, a shadow at {x}, the solid first {solid_first}");
            let measured = assert_measured_as_painted(d, with(n, &fx), 1.5, &what);
            // The front and the side are 40 and 60 pt wide, turned 45 degrees.
            let width = 100.0 * std::f64::consts::FRAC_1_SQRT_2 + 120.0;
            assert!((measured.width() - width).abs() < 1.5, "{what}: {measured:?}");
        }
    }
}

/// Each copy that a Transform effect makes of solids is measured with the shadow listed before that
/// effect, turned with the copy: the box of a path, a group or an instance is that of the art written
/// for export, on the canvas, with Use Preview Bounds and in what a change draws again.
#[test]
fn each_copy_of_solids_is_measured_with_its_own_shadow() {
    let fx = [
        effect("threeD.extrude", json!({"depth": 60, "rotationX": 0, "rotationY": 45, "rotationZ": 0})),
        shadow(40.0, 0.0),
        effect("distort.transform", json!({"rotate": 180, "moveV": 120, "copies": 1})),
    ];
    for what in ["a path", "a group", "an instance"] {
        let mut d = doc();
        let member = square(&mut d, 170.0, 100.0, 40.0);
        let n = match what {
            "a path" => member,
            "a group" => group(&mut d, vec![member]),
            _ => instance(&mut d, member, Affine::IDENTITY),
        };
        let n = with(n, &fx);
        let mut alone = d.clone();
        let id = insert(&mut alone, n.clone());
        let exported = painted(&effects::bake_document(&alone).unwrap()).unwrap();
        // Each shadow falls toward the other copy, so the painted box is that of the solids. What a
        // change draws again leaves the shadow's 40 pt on every side of them, as around any object, once.
        let reach = crate::fx::painted_reach(&alone.symbol_boxes(), alone.node(id).unwrap()).unwrap();
        assert!(near(reach, exported.inflate(40.0, 40.0), 1.5), "{what}: a change draws {reach:?} again, and the export paints {exported:?}");
        let measured = assert_measured_as_painted(d, n, 1.5, what);
        assert!(near(measured, exported, 1.5), "{what}: measured {measured:?}, and the export paints {exported:?}");
    }
}

/// Each copy that a Transform effect makes of a live object is measured with the shadow listed before
/// that effect, scaled with the copy: the box is that of the plain group the object expands to and of
/// the art written for export, on the canvas, with Use Preview Bounds and in what a change draws again.
#[test]
fn each_copy_of_a_live_object_is_measured_with_its_own_shadow() {
    let fx = [shadow(40.0, 0.0), effect("distort.transform", json!({"scaleH": 200, "scaleV": 200, "moveV": 100, "copies": 1}))];
    for what in ["blend", "grid", "envelope", "intertwine"] {
        let mut d = doc();
        let n = if what == "intertwine" { intertwine(&mut d, 0.0, &fx) } else { with(live_object(&mut d, what, &member_square(&[])), &fx) };
        let mut alone = d.clone();
        let id = insert(&mut alone, n.clone());
        let exported = painted(&effects::bake_document(&alone).unwrap()).unwrap();
        let reach = crate::fx::painted_reach(&alone.symbol_boxes(), alone.node(id).unwrap()).unwrap();
        // The original adds 40 pt above, and the copy adds 80 pt to the left and below.
        let expected = Rect::new(exported.x0 - 80.0, exported.y0 - 40.0, exported.x1, exported.y1 + 80.0);
        assert!(near(reach, expected, 2.5), "{what}: a change draws {reach:?} again, expected {expected:?}");
        let plain = with(effects::expanded_live_group(None, &with(n.clone(), &[])), &fx);
        let of_group = assert_measured_as_painted(d.clone(), plain, 1.5, &format!("the group of the {what}"));
        let measured = assert_measured_as_painted(d, n, 1.5, what);
        assert!(near(measured, exported, 1.5), "{what}: measured {measured:?}, and the export paints {exported:?}");
        assert!(near(measured, of_group, 1.5), "{what}: measured {measured:?}, and its group {of_group:?}");
    }
}

/// An image on white around the copies of a live object holds the shadow of an object in it once, with
/// the shadow that each copy carries, as around the plain group the live object expands to. The object
/// in it is a square with a shadow, or a symbol instance with one. The room culling takes is that of
/// the group too.
#[test]
fn an_image_on_white_around_a_live_objects_copies_holds_its_members_shadows_once() {
    type Member<'a> = (&'a str, &'a dyn Fn(&mut Document, f64) -> Node);
    let copies = [shadow(40.0, 0.0), effect("distort.transform", json!({"moveV": 60, "copies": 1}))];
    let image: Vec<Effect> = copies.iter().cloned().chain([rasterize(true, false, 0.0)]).collect();
    let below = [shadow(0.0, 60.0)];
    let of_instance = |d: &mut Document, dx: f64| {
        let art = square(d, 150.0 + dx, 150.0, 20.0);
        with(instance(d, art, Affine::IDENTITY), &below)
    };
    let on_square = member_square(&below);
    let members: [Member; _] = [("a square", &on_square), ("an instance", &of_instance)];
    for (held, member) in members {
        for kind in ["blend", "grid", "envelope"] {
            let what = format!("{held} in a {kind}");
            let mut d = doc();
            let live = live_object(&mut d, kind, member);
            let group = effects::expanded_live_group(Some(&d), &live);
            let symbols = d.symbol_boxes();
            let area = |n: &Node| crate::fx::drawn_outline(&symbols, &with(n.clone(), &image)).unwrap().0.bounding_box();
            let (got, want) = (area(&live), area(&group));
            assert!(near(got, want, 1.5), "{what}: the image {got:?}, around the group {want:?}");
            if (held, kind) == ("a square", "envelope") {
                // Both shadows add 100 pt on each side, and the copy adds 60 pt below.
                assert!(near(got, Rect::new(50.0, 50.0, 270.0, 330.0), 1.5), "{what}: the image {got:?}");
            }
            let room = |n: &Node| crate::fx::cull_bounds(&symbols, &with(n.clone(), &copies)).unwrap();
            let (got, want) = (room(&live), room(&group));
            assert!(near(got, want, 1.5), "{what}: culled by {got:?}, the group by {want:?}");
        }
    }
}

/// The outline of an image on white around copied solids is the box of the image the canvas paints:
/// it holds the shadow of each copy once, and as for any other object the shadow's 40 pt give the
/// image room on every side.
#[test]
fn an_image_on_white_around_copied_solids_holds_each_shadow_once() {
    let mut d = doc();
    let n = with(
        square(&mut d, 100.0, 100.0, 40.0),
        &[
            effect("threeD.extrude", json!({"depth": 10, "rotationX": 0, "rotationY": 0, "rotationZ": 0})),
            shadow(40.0, 0.0),
            effect("distort.transform", json!({"moveV": 120, "copies": 1})),
            rasterize(true, false, 0.0),
        ],
    );
    let (outline, _) = crate::fx::drawn_outline(&d.symbol_boxes(), &n).unwrap();
    let area = outline.bounding_box();
    assert!(near(area, Rect::new(60.0, 60.0, 180.0, 300.0), 2.5), "{area:?}");
    insert(&mut d, n);
    let image = painted(&d).unwrap();
    assert!(near(area, image, 1.5), "the outline {area:?}, and the canvas paints {image:?}");
}

/// Crop Marks draw an Intertwine group with its shadow, and it is measured with its shadow. The marks
/// count only in an image, as for any other object: outside one they are around the measured art.
#[test]
fn an_intertwine_group_with_crop_marks_is_measured_with_its_shadow() {
    for image in [false, true] {
        let made = |fx: &[Effect]| {
            let mut d = doc();
            let n = intertwine(&mut d, 0.0, fx);
            let n = if image { with(group(&mut d, vec![n]), &[rasterize(true, false, 0.0)]) } else { n };
            let id = insert(&mut d, n);
            (effects::preview::bounds_of(&d, &[id], true).unwrap(), painted(&d).unwrap())
        };
        let marks = effect("cropMarks", json!({}));
        let (plain, shadowed) = (made(std::slice::from_ref(&marks)), made(&[shadow(0.0, 60.0), marks.clone()]));
        // The shadow ends at y 230, 60 pt under the squares and below the marks.
        assert!(plain.1.y1 < 220.0 && shadowed.1.y1 > 229.0, "image {image}: painted {:?}, without the shadow {:?}", shadowed.1, plain.1);
        if image {
            assert!(shadowed.0.y1 > 229.0 && shadowed.0.contains_rect(shadowed.1.inflate(-1.0, -1.0)), "the image: measured {:?}", shadowed.0);
        } else {
            let unmarked = made(&[shadow(0.0, 60.0)]).1;
            assert!(near(shadowed.0, unmarked, 1.5), "measured {:?}, painted without the marks {unmarked:?}", shadowed.0);
        }
    }
}

/// An envelope makes a 20 pt square, or the frame of area type as large, 40 pt wide and tall. A zoom
/// Radial Blur of 100 on the square, the frame or the frame's fill paints half the diagonal of the
/// bent art past it, about 28 pt, and an image on white around a blend or a grid of such envelopes has
/// that room.
#[test]
fn an_image_holds_a_radial_blur_on_art_that_an_envelope_in_a_live_object_enlarges() {
    let blur = [effect("blur.radial", json!({"method": "zoom", "amount": 100}))];
    type Member<'a> = &'a dyn Fn(&mut Document, f64) -> Node;
    let on_square: Member = &member_square(&blur);
    let on_frame: Member = &member_type(&blur, false);
    let on_frame_fill: Member = &member_type(&blur, true);
    let cases =
        [("blend", "a square", on_square), ("grid", "a square", on_square), ("grid", "a frame", on_frame), ("grid", "a frame's fill", on_frame_fill)];
    for (holder, blurred_part, blurred) in cases {
        let what = format!("{holder}, a blur on {blurred_part}");
        let mut d = doc();
        let member = |d: &mut Document, dx: f64| {
            let content = vec![Arc::new(blurred(d, dx))];
            let points = vectorcraft_doc::live::grid_points(Rect::new(150.0 + dx, 150.0, 190.0 + dx, 190.0), 1, 1);
            let envelope = NodeKind::Envelope {
                content,
                kind: Box::new(vectorcraft_doc::EnvelopeKind::Mesh { rows: 1, cols: 1, points, handles: vec![] }),
                fidelity: 50.0,
                editing: false,
                options: Default::default(),
                frame: Box::new(Affine::IDENTITY),
            };
            Node::new(d.alloc_id(), envelope)
        };
        let live = live_object(&mut d, holder, &member);
        let plain = live.visual_bounds_with(&d.symbol_boxes()).unwrap();
        let outer = with(group(&mut d, vec![live]), &[rasterize(true, false, 0.0)]);
        let measured = assert_measured_as_painted(d, outer, 1.5, &what);
        let reach = 20.0 * std::f64::consts::SQRT_2;
        assert!(near(measured, plain.inflate(reach, reach), 1.5), "{what}: {measured:?} around {plain:?}");
    }
}

/// An image on white around a grid has no room for a shadow that a clipping path or the boundary of a
/// clipped Repeater in the grid hides, nor for one on the clipping path's own fill, which paints
/// inside the clip.
#[test]
fn an_image_has_no_room_for_effects_that_a_clip_in_a_live_object_hides() {
    let fx = [shadow(0.0, 30.0)];
    for hidden in ["clipped repeater", "a path under a clip", "a group under a clip", "a filled clipping path", "the fill of a clipping path"] {
        let mut d = doc();
        let member = |d: &mut Document, dx: f64| {
            if hidden == "clipped repeater" {
                return live_object(d, hidden, &|d, dx| with(square(d, 150.0 + dx, 150.0, 20.0), &fx));
            }
            let clip = match hidden {
                "a filled clipping path" => with(square(d, 150.0 + dx, 150.0, 20.0), &fx),
                "the fill of a clipping path" => with_fill(square(d, 150.0 + dx, 150.0, 20.0), &fx),
                _ => path(d, shapes::rectangle(Rect::new(150.0 + dx, 150.0, 170.0 + dx, 170.0)), Appearance::default()),
            };
            let inside = square(d, 150.0 + dx, 150.0, 20.0);
            let inside = match hidden {
                "a group under a clip" => with(group(d, vec![inside]), &fx),
                "a path under a clip" => with(inside, &fx),
                _ => inside,
            };
            let mut clipped = group(d, vec![clip, inside]);
            clipped.set_clips(true);
            clipped
        };
        let grid = live_object(&mut d, "grid", &member);
        let plain = grid.visual_bounds_with(&d.symbol_boxes()).unwrap();
        let outer = with(group(&mut d, vec![grid]), &[rasterize(true, false, 0.0)]);
        let measured = assert_measured_as_painted(d, outer, 1e-6, hidden);
        assert!(near(measured, plain, 1e-6), "{hidden}: {measured:?}, not {plain:?}");
    }
}

/// An envelope draws an Intertwine group in it where the group's Transform effect moves it, 200 pt
/// to the right, directly and through a symbol instance.
#[test]
fn an_intertwine_group_that_an_envelope_moves_measures_where_it_is_painted() {
    for in_symbol in [false, true] {
        let mut d = doc();
        let squares = (0..2).map(|_| Arc::new(square(&mut d, 100.0, 100.0, 50.0))).collect();
        let woven = Node::new(d.alloc_id(), NodeKind::Intertwine { children: squares });
        let woven = with(woven, &[effect("distort.transform", json!({"moveH": 200}))]);
        let content = if in_symbol { instance(&mut d, woven, Affine::IDENTITY) } else { woven };
        let envelope = NodeKind::Envelope {
            content: vec![Arc::new(content)],
            kind: Box::new(vectorcraft_doc::EnvelopeKind::Warp { style: "arc".into(), bend: 0.0, h: 0.0, v: 0.0, horizontal: true, version: 0 }),
            fidelity: 50.0,
            editing: false,
            options: Default::default(),
            frame: Box::new(Affine::IDENTITY),
        };
        let envelope = Node::new(d.alloc_id(), envelope);
        let measured = assert_measured_as_painted(d, envelope, 1e-6, "a moved Intertwine group");
        assert!((measured.x1 - 350.0).abs() < 1e-6, "in a symbol: {in_symbol}, {measured:?}");
    }
}

#[test]
fn effects_around_an_instance_spread_from_the_effects_in_its_art() {
    let shadowed = |d: &mut Document| with(square(d, 0.0, 0.0, 50.0), &[shadow(60.0, 0.0)]);
    let at = Affine::translate((100.0, 100.0));
    // Through an instance in the art.
    let mut d = doc();
    let art = shadowed(&mut d);
    let inner = instance(&mut d, art, Affine::translate((10.0, 0.0)));
    let n = instance(&mut d, inner, at);
    let measured = assert_measured_as_painted(d, n, 1e-6, "nested");
    assert!(near(measured, Rect::new(110.0, 100.0, 220.0, 150.0), 1e-6), "{measured:?}");
    // The shadows and images of the instance, of its group and of a group with a Transform effect.
    let moved = effect("distort.transform", json!({"moveH": 30.0, "moveV": 80.0, "copies": 1}));
    let stacks = [vec![shadow(0.0, 80.0)], vec![rasterize(true, false, 5.0)], vec![shadow(0.0, 80.0), moved.clone()], vec![moved], vec![]];
    for (i, fx) in stacks.iter().enumerate() {
        for grouped in [false, true] {
            let mut d = doc();
            let art = shadowed(&mut d);
            let n = instance(&mut d, art, at);
            let n = if grouped { with(group(&mut d, vec![n]), fx) } else { with(n, fx) };
            assert_measured_as_painted(d, n, 1e-6, &format!("stack {i}, on the group {grouped}"));
        }
    }
    // An effect on the instance's fill, which the fills in the art take.
    let mut d = doc();
    let art = shadowed(&mut d);
    let mut n = instance(&mut d, art, at);
    n.appearance = Appearance::basic(black(), Paint::None, 0.0).into();
    let n = with_fill(n, &[shadow(0.0, 80.0)]);
    assert_measured_as_painted(d, n, 1e-6, "on the instance's fill");
    // An instance that a 3D effect turns.
    let mut d = doc();
    let art = shadowed(&mut d);
    let turned = effect("threeD.classicRotate", json!({"rotationX": 0, "rotationY": 0, "rotationZ": 45, "perspectiveAngle": 0, "shade": false}));
    let n = with(instance(&mut d, art, at), &[turned]);
    assert_measured_as_painted(d, n, 1.0, "turned by a 3D effect");
    // A clipping path cuts the shadow in the art off.
    let mut d = doc();
    let art = shadowed(&mut d);
    let n = instance(&mut d, art, at);
    let clip = path(&mut d, shapes::rectangle(Rect::new(90.0, 90.0, 180.0, 160.0)), Appearance::default());
    let mut g = with(group(&mut d, vec![clip, n]), &[shadow(0.0, 100.0)]);
    g.set_clips(true);
    let measured = assert_measured_as_painted(d, g, 1e-6, "clipped");
    assert!(near(measured, Rect::new(90.0, 90.0, 180.0, 250.0), 1e-6), "{measured:?}");
}

#[test]
fn an_instances_own_changes_to_its_art_change_what_the_effects_in_it_reach() {
    let at = Affine::translate((100.0, 100.0));
    // A symbol with 9-slice guides keeps its corners while the instance is stretched.
    let mut d = doc();
    let clear = path(&mut d, shapes::rectangle(Rect::new(0.0, 0.0, 60.0, 60.0)), Appearance::default());
    let corner = with(square(&mut d, 0.0, 0.0, 10.0), &[shadow(0.0, 90.0)]);
    let art = group(&mut d, vec![clear, corner]);
    let n = instance(&mut d, art, at * Affine::scale_non_uniform(3.0, 1.0));
    d.set_symbol_nine_slice("Art 0", Some(vectorcraft_doc::SymbolNineSlice { left: 0.25, top: 0.25, right: 0.25, bottom: 0.25 }));
    assert_measured_as_painted(d, n, 1e-6, "9-slice");
    // A fill that the instance gives to a shape without paint, and one that it takes away.
    for (fill, reach) in [(black(), 210.0), (Paint::None, 150.0)] {
        let mut d = doc();
        let mut art = with(square(&mut d, 0.0, 0.0, 50.0), &[shadow(60.0, 0.0)]);
        if reach > 200.0 {
            art.appearance.set_fill(Paint::None);
        }
        let mut n = instance(&mut d, art, at);
        n.extras_mut().symbol_overrides = vec![vectorcraft_doc::SymbolOverride { fill: Some(fill), ..Default::default() }];
        let measured = assert_measured_as_painted(d, n, 1e-6, "another fill");
        assert!(near(measured, Rect::new(100.0, 100.0, reach, 150.0), 1e-6), "{measured:?}");
    }
    // An instance that a Transform effect copies after its shadow.
    let mut d = doc();
    let art = square(&mut d, 0.0, 0.0, 50.0);
    let copied = effect("distort.transform", json!({"moveH": 0.0, "moveV": 120.0, "copies": 1}));
    let n = with(instance(&mut d, art, at), &[shadow(60.0, 0.0), copied]);
    let measured = assert_measured_as_painted(d, n, 1e-6, "copied with its shadow");
    assert!(near(measured, Rect::new(100.0, 100.0, 210.0, 270.0), 1e-6), "{measured:?}");
}

/// A symbol of a 20 pt square with a stroke and the same square with a shadow 30 pt to its right. An
/// instance that draws a 64 pt stroke at an eighth of its weight shows the shadow 26 pt past the
/// stroke, and one that draws an 8 pt stroke at twice its weight but takes its paint away shows it
/// 30 pt past the square. The image has that room on every side of the instance.
#[test]
fn an_image_around_an_instance_has_the_room_that_its_own_strokes_leave() {
    let no_stroke = vectorcraft_doc::SymbolOverride { path: vec![1], stroke: Some(Paint::None), ..Default::default() };
    for (weight, scale, overrides) in [(64.0, 0.125, vec![]), (8.0, 2.0, vec![no_stroke])] {
        let mut d = doc();
        let stroked = path(&mut d, shapes::rectangle(Rect::new(0.0, 0.0, 20.0, 20.0)), Appearance::basic(black(), black(), weight));
        let shadowed = with(square(&mut d, 0.0, 0.0, 20.0), &[shadow(30.0, 0.0)]);
        let art = group(&mut d, vec![shadowed, stroked]);
        let mut n = instance(&mut d, art, Affine::translate((120.0, 120.0)));
        n.scale_art_strokes(scale);
        n.extras_mut().symbol_overrides = overrides;
        let outer = with(group(&mut d, vec![n]), &[rasterize(true, false, 0.0)]);
        let measured = assert_measured_as_painted(d, outer, 1e-6, &format!("a stroke of {weight} scaled by {scale}"));
        assert!(near(measured, Rect::new(90.0, 90.0, 170.0, 170.0), 1e-6), "a stroke of {weight} scaled by {scale}: {measured:?}");
    }
}

#[test]
fn an_image_around_an_instance_has_the_room_the_renderer_gives_it() {
    // A symbol of two squares 100 pt apart, with a shadow on the left one only. The renderer gives
    // the image the room of that shadow on every side of both. The shadow is on the square, or on its
    // fill, which has no paint until the instance gives it one.
    let art = |d: &mut Document, on_fill: bool| {
        let (mut shadowed, plain) = (square(d, 0.0, 0.0, 20.0), square(d, 100.0, 0.0, 20.0));
        if on_fill {
            shadowed.appearance.set_fill(Paint::None);
            shadowed = with_fill(shadowed, &[shadow(0.0, 40.0)]);
        } else {
            shadowed = with(shadowed, &[shadow(0.0, 40.0)]);
        }
        group(d, vec![shadowed, plain])
    };
    let at = Affine::translate((120.0, 120.0));
    let image = rasterize(true, false, 0.0);
    let overrides = [
        vec![],
        vec![vectorcraft_doc::SymbolOverride { path: vec![0], fill: Some(Paint::None), ..Default::default() }],
        vec![vectorcraft_doc::SymbolOverride { path: vec![0], opacity: Some(0.5), ..Default::default() }],
        vec![vectorcraft_doc::SymbolOverride { path: vec![0], fill: Some(black()), ..Default::default() }],
    ];
    for (i, parts) in overrides.into_iter().enumerate() {
        for grouped in [false, true] {
            for nested in [false, true] {
                let mut d = doc();
                let a = art(&mut d, i == 3);
                let mut n = instance(&mut d, a, if nested { Affine::IDENTITY } else { at });
                n.extras_mut().symbol_overrides = parts.clone();
                let n = if nested { instance(&mut d, n, at) } else { n };
                let n = if grouped { with(group(&mut d, vec![n]), std::slice::from_ref(&image)) } else { with(n, std::slice::from_ref(&image)) };
                let measured = assert_measured_as_painted(d, n, 1e-6, &format!("overrides {i}, grouped {grouped}, nested {nested}"));
                assert!(near(measured, Rect::new(80.0, 80.0, 280.0, 180.0), 1e-6), "{measured:?}");
            }
        }
    }
    // With a shadow on the instance's fill, and with a Transform effect on the instance.
    let moved = effect("distort.transform", json!({"moveH": 20.0, "moveV": 10.0, "copies": 0}));
    for (shadowed, rows) in [(true, false), (true, true), (false, true)] {
        let mut d = doc();
        let a = if shadowed { art(&mut d, false) } else { square(&mut d, 0.0, 0.0, 20.0) };
        let mut n = instance(&mut d, a, at);
        n.appearance = Appearance::basic(black(), Paint::None, 0.0).into();
        let n = if rows { with_fill(n, &[shadow(10.0, 0.0)]) } else { with(n, std::slice::from_ref(&moved)) };
        let g = with(group(&mut d, vec![n]), std::slice::from_ref(&image));
        assert_measured_as_painted(d, g, 1e-6, &format!("a shadow in the art {shadowed}, on the instance's fill {rows}"));
    }
}

#[test]
fn an_image_has_the_room_of_an_instances_own_stroke() {
    // Two instances of a square with a shadow 40 pt below it, one of them with a 2 pt stroke, whose
    // miters can reach 10 pt.
    for strokes in [[2.0, 0.0], [0.0, 2.0]] {
        for nested in [false, true] {
            let mut d = doc();
            let art = with(square(&mut d, 0.0, 0.0, 20.0), &[shadow(0.0, 40.0)]);
            d.symbols.push(Symbol { dynamic: true, name: "S".into(), art: Arc::new(art) });
            let mut members = Vec::new();
            for (x, width) in [120.0, 200.0].into_iter().zip(strokes) {
                let mut n = Node::new(d.alloc_id(), NodeKind::SymbolInstance { symbol: "S".into(), xf: Affine::translate((x, 120.0)) });
                if width > 0.0 {
                    n.appearance = Appearance::basic(Paint::None, black(), width).into();
                }
                members.push(if nested { instance(&mut d, n, Affine::IDENTITY) } else { n });
            }
            let g = with(group(&mut d, members), &[rasterize(true, false, 0.0)]);
            let measured = assert_measured_as_painted(d, g, 1e-6, &format!("strokes {strokes:?}, nested {nested}"));
            let [left, right] = strokes.map(|width| width * 5.0);
            assert!(near(measured, Rect::new(80.0 - left, 70.0, 260.0 + right, 190.0), 1e-6), "{measured:?}");
        }
    }
    // The stroke itself paints nothing, so a shadow of the group spreads from the art without it.
    let mut d = doc();
    let art = with(square(&mut d, 0.0, 0.0, 20.0), &[shadow(0.0, 40.0)]);
    let mut n = instance(&mut d, art, Affine::translate((120.0, 120.0)));
    n.appearance = Appearance::basic(Paint::None, black(), 2.0).into();
    let g = with(group(&mut d, vec![n]), &[shadow(100.0, 0.0)]);
    let measured = assert_measured_as_painted(d, g, 1e-6, "a shadow around a stroked instance");
    assert!(near(measured, Rect::new(110.0, 110.0, 240.0, 180.0), 1e-6), "{measured:?}");
}

/// The white image around a scaled or turned instance ends at the strokes in its art, without room for miters that the
/// art does not have.
#[test]
fn an_image_ends_at_the_strokes_of_a_placed_instance() {
    let at = Affine::translate((200.0, 200.0));
    let placements = [
        ("scaled", at * Affine::scale_non_uniform(3.0, 2.0), 1.0, Some(Rect::new(198.0, 198.0, 262.0, 242.0))),
        ("turned a quarter", at * Affine::rotate(std::f64::consts::FRAC_PI_2), 1.0, Some(Rect::new(178.0, 198.0, 202.0, 222.0))),
        ("turned", at * Affine::rotate(0.5), 1.0, None),
        ("with scaled strokes", at, 3.0, Some(Rect::new(194.0, 194.0, 226.0, 226.0))),
    ];
    // The group on its own, and with a guide inside the art.
    for guide in [false, true] {
        for (what, xf, strokes, expected) in &placements {
            let what = format!("{what}, with a guide {guide}");
            let mut d = doc();
            let art = path(&mut d, shapes::rectangle(Rect::new(0.0, 0.0, 20.0, 20.0)), Appearance::basic(black(), black(), 4.0));
            let mut n = instance(&mut d, art, *xf);
            n.scale_art_strokes(*strokes);
            let mut members = vec![n];
            if guide {
                let mut line = path(&mut d, shapes::line(Point::new(200.0, 202.0), Point::new(200.0, 204.0)), Appearance::default());
                if let NodeKind::Path { guide, .. } = &mut line.kind {
                    *guide = true;
                }
                members.push(line);
            }
            let outer = with(group(&mut d, members), &[rasterize(true, false, 0.0)]);
            // The image around the turned square starts between two of the half-point pixels that are read.
            let tolerance = if expected.is_some() { 1e-6 } else { 0.5 };
            // The white image alone paints out to the measured box, with no help from the editing box.
            let mut page = d.clone();
            insert(&mut page, outer.clone());
            let drawn = painted(&page).unwrap();
            let measured = assert_measured_as_painted(d, outer, tolerance, &what);
            assert!(near(measured, drawn, tolerance), "{what}: measured {measured:?}, painted {drawn:?}");
            assert!(expected.is_none_or(|e| near(measured, e, 1e-6)), "{what}: {measured:?}");
        }
    }
}

/// A Transform effect moves a clipping path 150 pt to the right of its own place at x 40 to 100. The
/// clip group is measured where the moved path clips, on its own and as the image of a Rasterize on
/// white, its own or that of a group around it, and nothing is painted or measured at the first place.
#[test]
fn a_clip_group_is_measured_where_its_moved_clipping_path_clips() {
    for (weight, expected) in [(0.0, Rect::new(190.0, 40.0, 250.0, 100.0)), (10.0, Rect::new(185.0, 35.0, 255.0, 105.0))] {
        for (what, own, around) in [("alone", false, false), ("with a Rasterize", true, false), ("in a group with a Rasterize", false, true)] {
            let mut d = doc();
            let look = if weight > 0.0 { Appearance::basic(Paint::None, black(), weight) } else { Appearance::default() };
            let clip = path(&mut d, shapes::rectangle(Rect::new(40.0, 40.0, 100.0, 100.0)), look);
            let clip = with(clip, &[effect("distort.transform", json!({"moveH": 150}))]);
            let art = square(&mut d, 20.0, 20.0, 300.0);
            let mut g = group(&mut d, vec![clip, art]);
            g.set_clips(true);
            let image = [rasterize(true, false, 0.0)];
            let g = if own { with(g, &image) } else { g };
            let n = if around { with(group(&mut d, vec![g]), &image) } else { g };
            let drawn = crate::drawn_bounds(&d, &n).unwrap();
            let what = format!("{what}, stroke {weight}");
            assert!(near(drawn, expected, 1e-6), "{what}, drawn: {drawn:?}");
            let measured = assert_measured_as_painted(d, n, 1e-6, &what);
            assert!(near(measured, expected, 1e-6), "{what}: {measured:?}");
        }
    }
}

/// A black 1 pt stroke with a round 40 pt nib, which becomes a brush of `d`.
fn wide_nib(d: &mut Document) -> Appearance {
    let mut brushes = vectorcraft_brush::library(d);
    let round = brushes.iter_mut().find(|b| b.name == "3 pt. Round").map(|b| &mut b.kind);
    let Some(vectorcraft_brush::BrushKind::Calligraphic(nib)) = round else { panic!("the 3 pt. Round brush") };
    nib.size = 40.0;
    vectorcraft_brush::store(d, &brushes);
    let mut look = Appearance::basic(Paint::None, black(), 1.0);
    look.stroke_mut().unwrap().brush = Some("3 pt. Round".into());
    look
}

/// A 1 pt line under a round 40 pt nib. The image of a Rasterize on white holds the 40 pt wide brush
/// art, on the line itself, around a group and around a symbol instance, and so does the image around a
/// shadow of the stroke.
#[test]
fn an_image_holds_the_brush_art_of_a_stroke() {
    for shadowed in [false, true] {
        for holder in ["none", "group", "instance"] {
            let mut d = doc();
            let mut look = wide_nib(&mut d);
            if shadowed {
                look.stroke_mut().unwrap().effects = vec![shadow(0.0, 60.0)];
            }
            let line = path(&mut d, shapes::line((100.0, 200.0).into(), (200.0, 200.0).into()), look);
            let image = [rasterize(true, false, 0.0)];
            let n = match holder {
                "none" => line,
                "group" => group(&mut d, vec![line]),
                _ => {
                    let placed = instance(&mut d, line, Affine::IDENTITY);
                    group(&mut d, vec![placed])
                }
            };
            let n = with(n, &image);
            let what = format!("holder {holder}, shadowed {shadowed}");
            let measured = assert_measured_as_painted(d, n, 1.0, &what);
            // The shadow gives the image 60 pt more on every side.
            let room = if shadowed { 60.0 } else { 0.0 };
            let expected = Rect::new(80.0, 180.0, 220.0, 220.0).inflate(room, room);
            assert!(near(measured, expected, 1.0), "{what}: {measured:?}, not {expected:?}");
        }
    }
}

/// The room that a Rasterize on white adds around the brush art of a line counts once, also with Crop Marks
/// around the image. Preview bounds leave the marks out.
#[test]
fn an_image_of_brush_art_with_crop_marks_adds_its_room_once() {
    for marked in [false, true] {
        let mut d = doc();
        let look = wide_nib(&mut d);
        let line = path(&mut d, shapes::line((100.0, 200.0).into(), (200.0, 200.0).into()), look);
        let mut fx = vec![rasterize(true, false, 30.0)];
        if marked {
            fx.push(effect("cropMarks", json!({})));
        }
        let id = insert(&mut d, with(line, &fx));
        let measured = effects::preview::bounds_of(&d, &[id], true).unwrap();
        assert!(near(measured, Rect::new(50.0, 150.0, 250.0, 250.0), 1.0), "marked {marked}: {measured:?}");
    }
}

/// A 1 pt line under a round 40 pt nib measures as the 40 pt wide brush art that it paints, on its own,
/// in a group and in the art of a symbol instance. A shadow of the stroke or of the line falls from that
/// brush art, and adding one to the group or the instance moves its bottom edge as far.
#[test]
fn a_brushed_stroke_measures_as_its_brush_art() {
    let art = Rect::new(80.0, 180.0, 220.0, 220.0);
    for shadowed in ["nothing", "the stroke", "the line", "the holder"] {
        for holder in ["none", "group", "instance"] {
            let mut d = doc();
            let mut look = wide_nib(&mut d);
            if shadowed == "the stroke" {
                look.stroke_mut().unwrap().effects = vec![shadow(0.0, 60.0)];
            }
            let mut line = path(&mut d, shapes::line((100.0, 200.0).into(), (200.0, 200.0).into()), look);
            if shadowed == "the line" {
                line = with(line, &[shadow(0.0, 60.0)]);
            }
            let mut n = match holder {
                "none" => line,
                "group" => group(&mut d, vec![line]),
                _ => instance(&mut d, line, Affine::IDENTITY),
            };
            if shadowed == "the holder" {
                n = with(n, &[shadow(0.0, 60.0)]);
            }
            let what = format!("holder {holder}, shadow on {shadowed}");
            let measured = assert_measured_as_painted(d, n, 1.0, &what);
            let expected = if shadowed == "nothing" { art } else { Rect { y1: art.y1 + 60.0, ..art } };
            assert!(near(measured, expected, 1.0), "{what}: {measured:?}, not {expected:?}");
        }
    }
}

/// The brush art of a turned line is measured along the sides of the turned box, as that of a level line is
/// on the page.
#[test]
fn a_brushed_stroke_measures_as_wide_in_a_turned_frame() {
    let measured = |angle: f64| {
        let mut d = doc();
        let look = wide_nib(&mut d);
        let turned = OrientedBox { angle, rect: Rect::ZERO }.to_doc();
        let [from, to] = [(200.0, 100.0), (300.0, 100.0)].map(|p| turned * Point::from(p));
        let n = path(&mut d, shapes::line(from, to), look);
        let id = insert(&mut d, n);
        selection_box(&d, id, angle)
    };
    let (level, turned) = (measured(0.0), measured(30.0));
    assert!(near(level, Rect::new(180.0, 80.0, 320.0, 120.0), 0.5), "{level:?}");
    assert!(near(level, turned, 0.5), "{level:?} {turned:?}");
}

/// A scatter brush draws its art, a square with a shadow 60 pt below it, along the line. The box takes in
/// the shadows too.
#[test]
fn a_brushed_stroke_measures_with_the_shadows_in_its_brush() {
    use vectorcraft_brush::{Brush, BrushKind, Scatter};

    let mut d = doc();
    let mut art = square(&mut d, -5.0, -5.0, 10.0);
    art.appearance.effects.push(shadow(0.0, 60.0));
    vectorcraft_brush::store(&mut d, &[Brush { name: "Squares".into(), kind: BrushKind::Scatter(Scatter { art, ..Default::default() }) }]);
    let mut look = Appearance::basic(Paint::None, black(), 1.0);
    look.stroke_mut().unwrap().brush = Some("Squares".into());
    let line = path(&mut d, shapes::line((100.0, 200.0).into(), (200.0, 200.0).into()), look);
    let measured = assert_measured_as_painted(d, line, 1.0, "a scatter brush with shadows");
    assert!(near(Rect { x0: 0.0, x1: 0.0, ..measured }, Rect::new(0.0, 195.0, 0.0, 265.0), 1.0), "{measured:?}");
}

/// The strands of a bristle brush take random values from where the path lies. The box holds them and moves
/// with the path without a change of its size.
#[test]
fn a_stroke_with_random_brush_art_keeps_the_size_of_its_box_as_it_moves() {
    use vectorcraft_brush::{Bristle, Brush, BrushKind};

    let measured = |x: f64| {
        let mut d = doc();
        let bristle = Bristle { size: 30.0, stiffness: 1.0, ..Default::default() };
        vectorcraft_brush::store(&mut d, &[Brush { name: "Loose".into(), kind: BrushKind::Bristle(bristle) }]);
        let mut look = Appearance::basic(Paint::None, black(), 1.0);
        look.stroke_mut().unwrap().brush = Some("Loose".into());
        let line = path(&mut d, shapes::line((x, 200.0).into(), (x + 100.0, 200.0).into()), look);
        let id = insert(&mut d, line);
        let (measured, painted) = (effects::preview::bounds_of(&d, &[id], true).unwrap(), painted(&d).unwrap());
        assert!(measured.inflate(1.0, 1.0).contains_rect(painted), "{x}: {measured:?} {painted:?}");
        measured
    };
    let (here, there) = (measured(100.0), measured(137.3));
    assert!(here.height() > 30.0, "{here:?}");
    assert!(near(here + craft_geom::Vec2::new(37.3, 0.0), there, 1e-6), "{here:?} {there:?}");
}

/// The limit on the brush art of one measurement is shared by its objects: past it, an object is measured
/// by the width of its stroke, and another measurement has all of it again.
#[test]
fn brush_art_past_the_limit_is_measured_by_its_strokes() {
    use effects::preview::{BrushBoxes, Measure, shown_bounds_in_with};

    let mut d = doc();
    let look = wide_nib(&mut d);
    let line = path(&mut d, shapes::line((100.0, 200.0).into(), (200.0, 200.0).into()), look.clone());
    // A path with more anchors than one measurement makes of brush art.
    let zigzag: Vec<Point> = (0..=effects::MAX_LOOKED_AT).map(|i| Point::new(100.0 + (i % 100) as f64, 200.0 + (i % 2) as f64)).collect();
    let long = path(&mut d, PathData::single(SubPath::polyline(&zigzag, false)), look);
    let brushed_doc = d.clone();
    let symbols = brushed_doc.symbol_boxes();
    let brushes = BrushBoxes::default();
    let measure = |n: &Node| shown_bounds_in_with(&symbols, &brushes, n, Affine::IDENTITY, Measure { preview: true, glyphs: false }).unwrap();
    let brushed = measure(&line);
    assert!(near(brushed, Rect::new(80.0, 180.0, 220.0, 220.0), 1.0), "{brushed:?}");
    brushes.renew();
    assert!(near(measure(&long), effects::preview::visual_bounds(&symbols, &long).unwrap(), 1e-9));
    let by_stroke = measure(&line);
    assert!(near(by_stroke, effects::preview::visual_bounds(&symbols, &line).unwrap(), 1e-9), "{by_stroke:?}");
    assert!(by_stroke.height() < 2.0, "{by_stroke:?}");
    assert!(!symbols.bounds_work_limit_hit() && brushes.spent());
    brushes.renew();
    assert_eq!(measure(&line), brushed);
    // In a group, the brush art of the line is measured before the longer path passes the limit.
    brushes.renew();
    let both = Node::group(NodeId(9_000), vec![Arc::new(line), Arc::new(long)]);
    let grouped = measure(&both);
    assert!(near(grouped, brushed, 1e-9) && brushes.spent(), "{grouped:?}");
    // The page readout says that its box is an estimate past the limit.
    let id = insert(&mut d, both);
    let m = Measure { preview: true, glyphs: false };
    let approximate = |d: &Document| effects::preview::page_bounds_readout_with(d, &[id], m).unwrap().approximate;
    // A size is not set from an estimate: the exact boxes, on the page and turned with the object, are refused.
    let refused = |d: &Document| {
        [effects::preview::checked_bounds_of_with(d, &[id], m).is_err(), effects::preview::checked_oriented_bounds_with(d, &[id], m).is_err()]
    };
    assert!(approximate(&d));
    assert_eq!(refused(&d), [true; 2]);
    d.node_mut(id).unwrap().children_mut().unwrap().pop();
    assert!(!approximate(&d));
    assert_eq!(refused(&d), [false; 2]);
}

/// The shadow of a brushed stroke falls from the brush art measured for the stroke, which counts once
/// toward the limit.
#[test]
fn brush_art_counts_once_for_its_shadow() {
    use effects::preview::{BrushBoxes, Measure, shown_bounds_in_with};

    let used = |fx: Vec<Effect>| {
        let mut d = doc();
        let mut look = wide_nib(&mut d);
        look.stroke_mut().unwrap().effects = fx;
        let line = path(&mut d, shapes::line((100.0, 200.0).into(), (200.0, 200.0).into()), look);
        let brushes = BrushBoxes::default();
        let m = Measure { preview: true, glyphs: false };
        let bottom = shown_bounds_in_with(&d.symbol_boxes(), &brushes, &line, Affine::IDENTITY, m).unwrap().y1;
        (brushes.made_art(), bottom)
    };
    let ((plain, art), (shadowed, shadow)) = (used(vec![]), used(vec![shadow(0.0, 60.0)]));
    assert!((shadow - art - 60.0).abs() < 1e-6, "{art} {shadow}");
    assert!(plain > 0 && shadowed < 2 * plain, "{plain} {shadowed}");
}

/// A Transform effect after a Rasterize makes the image of a brushed line half as large, and the brush art
/// in it with it, though the effect does not scale strokes.
#[test]
fn a_smaller_image_of_a_brushed_stroke_holds_smaller_brush_art() {
    for grouped in [false, true] {
        let mut d = doc();
        let look = wide_nib(&mut d);
        let line = path(&mut d, shapes::line((100.0, 200.0).into(), (200.0, 200.0).into()), look);
        let half = effect("distort.transform", json!({"scaleH": 50, "scaleV": 50}));
        let mut n = with(line, &[rasterize(true, false, 0.0), half]);
        if grouped {
            n = group(&mut d, vec![n]);
        }
        let what = format!("grouped {grouped}");
        let measured = assert_measured_as_painted(d, n, 1.0, &what);
        assert!(near(measured, Rect::new(115.0, 190.0, 185.0, 210.0), 1.0), "{what}: {measured:?}");
    }
}

/// A Transform effect after a Rasterize turns the image of a brushed line. The brush art is measured in the
/// turned image, not as the box around the box it has before the turn, and its measurement in each other
/// angle counts toward the limit.
#[test]
fn a_turned_image_of_a_brushed_stroke_is_measured_as_it_lies() {
    use effects::preview::{BrushBoxes, Measure, shown_bounds_in_with};

    let mut d = doc();
    let look = wide_nib(&mut d);
    let line = path(&mut d, shapes::line((100.0, 200.0).into(), (200.0, 200.0).into()), look);
    let turned =
        |copies: usize| with(line.clone(), &[rasterize(false, false, 0.0), effect("distort.transform", json!({"rotate": 40, "copies": copies}))]);
    let made = |copies: usize| {
        let brushes = BrushBoxes::default();
        let m = Measure { preview: true, glyphs: false };
        shown_bounds_in_with(&d.symbol_boxes(), &brushes, &turned(copies), Affine::IDENTITY, m).unwrap();
        brushes.made_art()
    };
    let (one, three) = (made(1), made(3));
    assert!(one > 0 && three > one, "{one} {three}");
    assert_measured_as_painted(d.clone(), turned(0), 1.5, "a turned image of a brushed line");
}

/// The image of a Rasterize on white has no room for the brush art of a line at 0% opacity.
#[test]
fn an_image_leaves_out_brush_art_at_zero_object_opacity() {
    let mut d = doc();
    let look = wide_nib(&mut d);
    let mut line = path(&mut d, shapes::line((100.0, 200.0).into(), (200.0, 200.0).into()), look);
    line.opacity = 0.0;
    let square = square(&mut d, 140.0, 165.0, 10.0);
    let n = with(group(&mut d, vec![square, line]), &[rasterize(true, false, 0.0)]);
    assert_measured_as_painted(d, n, 1.0, "a brushed line at 0% object opacity");
}

/// A Rasterize on white holds the shadows of visible scatter brush art, including art with Outline
/// Stroke. Members at zero opacity contribute no shadow to the image.
#[test]
fn an_image_holds_the_shadows_of_scatter_brush_art() {
    use vectorcraft_brush::{Brush, BrushKind, Scatter};

    for (outline, zero_opacity) in [(false, false), (true, false), (false, true)] {
        let mut d = doc();
        let mut art = square(&mut d, -5.0, -5.0, 10.0);
        if outline {
            art.appearance = Appearance::basic(black(), black(), 2.0).into();
            art.appearance.effects.push(effect("path.outlineStroke", json!({"onArt": true})));
        }
        art.appearance.effects.push(shadow(0.0, 60.0));
        if zero_opacity {
            art.opacity = 0.0;
            let shown = square(&mut d, -5.0, -5.0, 10.0);
            art = group(&mut d, vec![shown, art]);
        }
        let kind = BrushKind::Scatter(Scatter { art, ..Default::default() });
        vectorcraft_brush::store(&mut d, &[Brush { name: "Squares".into(), kind }]);
        let mut look = Appearance::basic(Paint::None, black(), 1.0);
        look.stroke_mut().unwrap().brush = Some("Squares".into());
        let line = path(&mut d, shapes::line((100.0, 200.0).into(), (200.0, 200.0).into()), look);
        let n = with(line, &[rasterize(true, false, 0.0)]);
        let id = insert(&mut d, n);
        let drawn = painted(&d).unwrap();
        let measured = effects::preview::bounds_of(&d, &[id], true).unwrap();
        if zero_opacity {
            assert!(drawn.y1 < 230.0 && measured.y1 < 230.0, "zero opacity: painted {drawn:?}, measured {measured:?}");
        } else {
            // The shadows extend at least to y 265.
            assert!(drawn.y1 > 264.0 && measured.y1 > 264.0, "outline {outline}: painted {drawn:?}, measured {measured:?}");
        }
    }
}

/// A Transform effect that doubles a brushed line doubles the offset of its stroke's shadow too, and the
/// image of a Rasterize on white has room for it.
#[test]
fn an_image_holds_the_scaled_shadow_of_a_brushed_stroke() {
    let mut d = doc();
    let mut look = wide_nib(&mut d);
    look.stroke_mut().unwrap().effects = vec![shadow(0.0, 30.0)];
    let line = path(&mut d, shapes::line((160.0, 200.0).into(), (240.0, 200.0).into()), look);
    let scale = effect("distort.transform", json!({"scaleH": 200, "scaleV": 200}));
    let n = with(line, &[scale, rasterize(true, false, 0.0)]);
    assert_measured_as_painted(d, n, 1.0, "a brushed stroke's shadow with twice the offset");
}

#[test]
fn an_image_has_the_room_of_a_clipping_path_in_symbol_art() {
    for geometry in [false, true] {
        let mut d = doc();
        let stroke = Appearance::basic(Paint::None, black(), 4.0);
        let clip = path(&mut d, shapes::rectangle(Rect::new(0.0, 0.0, 40.0, 40.0)), stroke);
        let offset = geometry.then(|| effect("path.offsetPath", json!({"offset": 5})));
        let clip = with(clip, &offset.into_iter().chain([shadow(0.0, 30.0)]).collect::<Vec<_>>());
        let filled = square(&mut d, 0.0, 0.0, 60.0);
        let mut g = group(&mut d, vec![clip, filled]);
        g.set_clips(true);
        let n = instance(&mut d, g, Affine::translate((150.0, 150.0)));
        let outer = with(group(&mut d, vec![n]), &[rasterize(true, false, 0.0)]);
        assert_measured_as_painted(d, outer, 1e-6, &format!("a clipping path with a geometry effect {geometry}"));
    }
    // Transform copies in the art enlarge the shadow they carry.
    let mut d = doc();
    let copied = effect("distort.transform", json!({"scaleH": 200.0, "scaleV": 200.0, "moveH": 50.0, "copies": 1}));
    let art = with(square(&mut d, 0.0, 0.0, 20.0), &[shadow(0.0, 20.0), copied]);
    let n = instance(&mut d, art, Affine::translate((150.0, 150.0)));
    let outer = with(group(&mut d, vec![n]), &[rasterize(true, false, 0.0)]);
    assert_measured_as_painted(d, outer, 1e-6, "copies with their shadows");
    // Copies of an instance with their shadows, in the group and in the art of another symbol.
    let copied = effect("distort.transform", json!({"moveH": 40.0, "copies": 1}));
    for nested in [false, true] {
        for shadowed in [false, true] {
            let mut d = doc();
            let art = square(&mut d, 0.0, 0.0, 20.0);
            let art = if shadowed { with(art, &[shadow(0.0, 10.0)]) } else { art };
            let n = with(instance(&mut d, art, Affine::translate((150.0, 150.0))), &[shadow(0.0, 20.0), copied.clone()]);
            let n = if nested { instance(&mut d, n, Affine::IDENTITY) } else { n };
            let outer = with(group(&mut d, vec![n]), &[rasterize(true, false, 0.0)]);
            assert_measured_as_painted(d, outer, 1e-6, &format!("copies of an instance, nested {nested}, with a shadow in its art {shadowed}"));
        }
    }
    // The image has the room of a shadow at 0% opacity, and of a Transform effect's art.
    let hidden = effect("stylize.dropShadow", json!({"x": 30.0, "y": 0.0, "blur": 0.0, "opacity": 0}));
    for fx in [hidden, effect("distort.transform", json!({"moveH": 40.0, "copies": 0}))] {
        let mut d = doc();
        let art = with(square(&mut d, 0.0, 0.0, 20.0), std::slice::from_ref(&fx));
        let n = instance(&mut d, art, Affine::translate((150.0, 150.0)));
        let outer = with(group(&mut d, vec![n]), &[rasterize(true, false, 0.0)]);
        let measured = assert_measured_as_painted(d, outer, 1e-6, &fx.id);
        assert!(measured.x0 < 125.0 && measured.y0 < 125.0, "{}: {measured:?}", fx.id);
    }
    // A hidden square's shadow in the art also gives the image room.
    let mut d = doc();
    let mut hidden = with(square(&mut d, 0.0, 0.0, 20.0), &[shadow(0.0, 30.0)]);
    hidden.visible = false;
    let shown = square(&mut d, 0.0, 0.0, 20.0);
    let art = group(&mut d, vec![hidden, shown]);
    let n = instance(&mut d, art, Affine::translate((150.0, 150.0)));
    let outer = with(group(&mut d, vec![n]), &[rasterize(true, false, 0.0)]);
    let measured = assert_measured_as_painted(d, outer, 1e-6, "a hidden shadow");
    assert!(near(measured, Rect::new(120.0, 120.0, 200.0, 200.0), 1e-6), "{measured:?}");
    // A visible square's shadow gives the image its room inside a larger hidden square.
    let mut d = doc();
    let shown = with(square(&mut d, 0.0, 0.0, 20.0), &[shadow(0.0, 30.0)]);
    let mut hidden = square(&mut d, -100.0, -100.0, 300.0);
    hidden.visible = false;
    let art = group(&mut d, vec![shown, hidden]);
    let n = instance(&mut d, art, Affine::translate((150.0, 150.0)));
    let outer = with(group(&mut d, vec![n]), &[rasterize(true, false, 0.0)]);
    let measured = assert_measured_as_painted(d, outer, 1e-6, "a shadow inside a hidden square");
    assert!(near(measured, Rect::new(120.0, 120.0, 200.0, 200.0), 1e-6), "{measured:?}");
    // An instance that scales its strokes and takes the only one away has a box without that stroke,
    // so the shadow that lies inside the stroke of the symbol's art gets its room: the 10 pt it
    // reaches, which the scale of the strokes does not change.
    let mut d = doc();
    let stroked = path(&mut d, shapes::rectangle(Rect::new(0.0, 0.0, 20.0, 20.0)), Appearance::basic(black(), black(), 40.0));
    let mut n = instance(&mut d, with(stroked, &[shadow(10.0, 0.0)]), Affine::translate((150.0, 150.0)));
    n.extras_mut().symbol_overrides = vec![vectorcraft_doc::SymbolOverride { stroke: Some(Paint::None), ..Default::default() }];
    n.scale_art_strokes(2.0);
    let outer = with(group(&mut d, vec![n]), &[rasterize(true, false, 0.0)]);
    let measured = assert_measured_as_painted(d, outer, 1e-6, "a shadow inside a stroke taken away");
    assert!(near(measured, Rect::new(140.0, 140.0, 180.0, 180.0), 1e-6), "{measured:?}");
    // Instances 13 deep, each symbol's art with a hidden member and each instance with an override,
    // count once each, so there are instances left for the last one, whose shadow reaches farthest.
    let mut d = doc();
    let faded = |mut n: Node| {
        n.extras_mut().symbol_overrides = vec![vectorcraft_doc::SymbolOverride { opacity: Some(0.5), ..Default::default() }];
        n
    };
    let mut n = with(square(&mut d, 0.0, 0.0, 20.0), &[shadow(0.0, 10.0)]);
    for depth in 0..13 {
        let mut hidden = square(&mut d, 0.0, 0.0, 20.0);
        hidden.visible = false;
        let art = group(&mut d, vec![n, hidden]);
        let at = if depth == 12 { Affine::translate((150.0, 150.0)) } else { Affine::IDENTITY };
        n = faded(instance(&mut d, art, at));
    }
    let art = with(square(&mut d, 0.0, 0.0, 20.0), &[shadow(0.0, 30.0)]);
    let last = instance(&mut d, art, Affine::translate((150.0, 150.0)));
    let outer = with(group(&mut d, vec![n, last]), &[rasterize(true, false, 0.0)]);
    let id = insert(&mut d, outer);
    let measure = effects::preview::Measure { preview: true, glyphs: false };
    let measured = effects::preview::checked_bounds_of_with(&d, &[id], measure).ok().flatten();
    assert!(measured.is_some_and(|r| near(r, Rect::new(120.0, 120.0, 200.0, 200.0), 1e-6)), "{measured:?}");
    // A 9-slice corner keeps its size, and the room of its blur follows the stretched art.
    let mut d = doc();
    let clear = path(&mut d, shapes::rectangle(Rect::new(0.0, 0.0, 60.0, 60.0)), Appearance::default());
    let corner = with(square(&mut d, 0.0, 0.0, 10.0), &[effect("blur.radial", json!({"amount": 50, "method": "zoom"}))]);
    let art = group(&mut d, vec![clear, corner]);
    let n = instance(&mut d, art, Affine::translate((100.0, 100.0)) * Affine::scale_non_uniform(3.0, 1.0));
    d.set_symbol_nine_slice("Art 0", Some(vectorcraft_doc::SymbolNineSlice { left: 0.25, top: 0.25, right: 0.25, bottom: 0.25 }));
    let outer = with(group(&mut d, vec![n]), &[rasterize(true, false, 0.0)]);
    let expected = crate::drawn_bounds(&d, &outer).unwrap();
    let id = insert(&mut d, outer);
    let measured = effects::preview::bounds_of(&d, &[id], true).unwrap();
    assert!(near(measured, expected, 1e-6) && measured.x0 < 93.0, "measured {measured:?}, drawn {expected:?}");
}

#[test]
fn an_instances_fill_effects_spread_from_the_shapes_they_are_on() {
    // The unpainted square keeps the instance's box wide and casts no shadow.
    let mut d = doc();
    let empty = path(&mut d, shapes::rectangle(Rect::new(100.0, 0.0, 120.0, 20.0)), Appearance::default());
    let filled = square(&mut d, 0.0, 0.0, 20.0);
    let art = group(&mut d, vec![filled, empty]);
    let mut n = instance(&mut d, art, Affine::translate((100.0, 100.0)));
    n.appearance = Appearance::basic(black(), Paint::None, 0.0).into();
    let n = with_fill(n, &[shadow(0.0, 50.0)]);
    let g = with(group(&mut d, vec![n]), &[shadow(150.0, 0.0)]);
    let measured = assert_measured_as_painted(d, g, 1e-6, "an unpainted shape");
    assert!(near(measured, Rect::new(100.0, 100.0, 270.0, 170.0), 1e-6), "{measured:?}");
    // A fill without paint, of an instance in another symbol, passes its effects on too.
    let mut d = doc();
    let filled = square(&mut d, 0.0, 0.0, 20.0);
    let mut inner = instance(&mut d, filled, Affine::IDENTITY);
    inner.appearance = Appearance::basic(Paint::None, Paint::None, 0.0).into();
    let mut row = vectorcraft_doc::FillLayer::new(Paint::None);
    row.effects = vec![shadow(0.0, 50.0)];
    inner.appearance.items = vec![AppearanceItem::Fill(row)];
    let n = instance(&mut d, inner, Affine::translate((100.0, 100.0)));
    let measured = assert_measured_as_painted(d, n, 1e-6, "a fill without paint");
    assert!(near(measured, Rect::new(100.0, 100.0, 120.0, 170.0), 1e-6), "{measured:?}");
}

/// A Transform effect with Scale Strokes & Effects makes a 2 pt stroke 8 pt wide. The bounds of what the
/// object draws are those of the stroke at that width, and hold its shadow.
#[test]
fn the_shadow_of_a_stroke_that_a_transform_widens_is_in_the_drawn_bounds() {
    let mut d = doc();
    let outline = shapes::rectangle(Rect::new(190.0, 190.0, 210.0, 210.0));
    let n = path(&mut d, outline, Appearance::basic(Paint::None, black(), 2.0));
    let mut n = with(n, &[effect("distort.transform", json!({"scaleH": 400, "scaleV": 400, "strokes": true}))]);
    let plain = crate::drawn_bounds(&d, &n).unwrap();
    assert!(near(plain, Rect::new(156.0, 156.0, 244.0, 244.0), 1e-6), "{plain:?}");
    n.appearance.stroke_mut().unwrap().effects = vec![shadow(10.0, 0.0)];
    let measured = crate::drawn_bounds(&d, &n).unwrap();
    insert(&mut d, n);
    let drawn = painted(&d).unwrap();
    assert!(drawn.width() > 112.0, "the wide stroke and its shadow are painted: {drawn:?}");
    assert!(measured.inflate(0.5, 0.5).contains_rect(drawn), "{measured:?} holds {drawn:?}");
}

/// The drawn bounds of a path whose Transform effect has Scale Strokes & Effects on are those of what it
/// paints, with an Offset Path on its fill and with brush art on its stroke.
#[test]
fn an_offset_fill_and_brush_art_that_a_transform_scales_are_in_the_drawn_bounds() {
    use vectorcraft_brush::{Brush, BrushKind, Scatter};
    let scaled = effect("distort.transform", json!({"scaleH": 400, "scaleV": 400, "strokes": true}));
    for brushed in [false, true] {
        let mut d = doc();
        let stamp = path(&mut d, shapes::rectangle(Rect::new(0.0, 0.0, 4.0, 4.0)), Appearance::basic(black(), Paint::None, 0.0));
        vectorcraft_brush::store(&mut d, &[Brush { name: "Stamp".into(), kind: BrushKind::Scatter(Scatter { art: stamp, ..Default::default() }) }]);
        let mut look = if brushed { Appearance::basic(Paint::None, black(), 1.0) } else { Appearance::basic(black(), Paint::None, 0.0) };
        if brushed {
            look.stroke_mut().unwrap().brush = Some("Stamp".into());
        } else {
            look.fill_mut().unwrap().effects = vec![effect("path.offsetPath", json!({"offset": 5}))];
        }
        let n = path(&mut d, shapes::rectangle(Rect::new(190.0, 190.0, 210.0, 210.0)), look);
        let n = with(n, std::slice::from_ref(&scaled));
        let measured = crate::drawn_bounds(&d, &n).unwrap();
        if brushed {
            // Without brush art, the stroke is measured by its width, 4 pt.
            let bare = crate::brush_fx::without_brush_art(|| crate::drawn_bounds(&d, &n)).unwrap();
            assert!(near(bare, Rect::new(158.0, 158.0, 242.0, 242.0), 1e-6), "{bare:?}");
        }
        insert(&mut d, n);
        let drawn = painted(&d).unwrap();
        assert!(drawn.width() > 84.0, "brushed {brushed}: more than the scaled square is painted: {drawn:?}");
        assert!(near(measured, drawn, 1.0), "brushed {brushed}: {measured:?}, not {drawn:?}");
    }
}

/// A Transform effect after a Drop Shadow scales about the center of the square with its shadow, also in the
/// drawn bounds, which have room for the scaled shadow on every side.
#[test]
fn a_shadow_before_a_transform_that_scales_strokes_moves_the_drawn_bounds() {
    let effects = [shadow(10.0, 0.0), effect("distort.transform", json!({"scaleH": 400, "scaleV": 400, "strokes": true}))];
    for on_fill in [false, true] {
        let mut d = doc();
        let mut n = path(&mut d, shapes::rectangle(Rect::new(190.0, 190.0, 210.0, 210.0)), Appearance::basic(black(), Paint::None, 0.0));
        if on_fill {
            n.appearance.fill_mut().unwrap().effects = effects.to_vec();
        } else {
            n.appearance.effects = effects.to_vec();
        }
        let measured = crate::drawn_bounds(&d, &n).unwrap();
        // The square and its shadow are 30 pt wide, so the center is at 205 pt and the scaled square starts
        // at 145 pt. The shadow is 40 pt away from it.
        let square = Rect::new(145.0, 160.0, 225.0, 240.0);
        assert!(near(measured, square.inflate(40.0, 40.0), 1e-6), "on the fill {on_fill}: {measured:?}");
        insert(&mut d, n);
        let drawn = painted(&d).unwrap();
        assert!((drawn.x0 - 145.0).abs() < 1.0 && drawn.x1 > 226.0, "on the fill {on_fill}: the square with its shadow: {drawn:?}");
    }
}

/// A Transform effect on a fill moves what the fill paints away from the path, whose stroke has no paint.
/// The drawn bounds are those of the moved fill alone.
#[test]
fn a_stroke_without_paint_is_not_in_the_drawn_bounds_of_a_moved_fill() {
    let mut d = doc();
    let mut n = path(&mut d, shapes::rectangle(Rect::new(190.0, 190.0, 210.0, 210.0)), Appearance::basic(black(), Paint::None, 1.0));
    n.appearance.fill_mut().unwrap().effects = vec![effect("distort.transform", json!({"moveH": 60, "strokes": true}))];
    let measured = crate::drawn_bounds(&d, &n).unwrap();
    assert!(near(measured, Rect::new(250.0, 190.0, 270.0, 210.0), 1e-6), "{measured:?}");
}

/// A fill's Convert to Shape makes a 20 pt square 60 pt wide on each copy, so the shadow 40 pt to
/// the right of each shape ends 60 pt past the square.
#[test]
fn a_copys_fill_shadow_spreads_from_the_shape_its_fill_takes() {
    let shape = || effect("convertToShape.rectangle", json!({"relative": true, "extraW": 40, "extraH": 0}));
    let copies = || effect("distort.transform", json!({"moveV": 100, "copies": 1}));
    let expected = Rect::new(80.0, 100.0, 180.0, 220.0);
    // An image.
    let mut d = doc();
    let n = with(with_fill(red_image(&mut d), &[shape(), shadow(40.0, 0.0)]), &[copies()]);
    let measured = assert_measured_as_painted(d, n, 1e-6, "an image");
    assert!(near(measured, expected, 1e-6), "an image: {measured:?}");
    // A path.
    let mut d = doc();
    let n = with(with_fill(square(&mut d, 100.0, 100.0, 20.0), &[shape(), shadow(40.0, 0.0)]), &[copies()]);
    let measured = assert_measured_as_painted(d, n, 1e-6, "a path");
    assert!(near(measured, expected, 1e-6), "a path: {measured:?}");
}

/// A red image on the 20 pt square at (100, 100), with a black fill that paints nothing without an
/// effect that gives it a shape.
fn red_image(d: &mut Document) -> Node {
    let (layout, sample) = (craft_image_codecs::ChannelLayout::Rgba, craft_image_codecs::SampleType::U8);
    let pixel = craft_image_codecs::Image::from_raw(1, 1, layout, sample, vec![255, 0, 0, 255]).unwrap();
    let png = craft_image_codecs::encode(&pixel, craft_image_codecs::Format::Png, &craft_image_codecs::EncodeOptions::default()).unwrap();
    d.images.insert("red".into(), vectorcraft_doc::ImageBlob::new("image/png", png));
    let xf = Affine::translate((100.0, 100.0)) * Affine::scale(20.0);
    let im = vectorcraft_doc::ImageObject { key: "red".into(), width: 1, height: 1, xf, link: None, placement: Default::default(), pixels: None };
    let mut n = Node::new(d.alloc_id(), NodeKind::Image(Box::new(im)));
    n.appearance = Appearance::basic(black(), Paint::None, 0.0).into();
    n
}

/// A fill of an image is 60 pt wide and has a shadow 40 pt to its right. An image on white of the
/// group around it leaves 40 pt of room on every side of the fill, once.
#[test]
fn an_image_leaves_room_for_the_shadow_of_an_images_fill_once() {
    let mut d = doc();
    let shape = effect("convertToShape.rectangle", json!({"relative": true, "extraW": 40, "extraH": 0}));
    let n = with_fill(red_image(&mut d), &[shape, shadow(40.0, 0.0)]);
    let outer = with(group(&mut d, vec![n]), &[rasterize(true, false, 0.0)]);
    let measured = assert_measured_as_painted(d, outer, 1e-6, "a shadow on the fill");
    assert!(near(measured, Rect::new(40.0, 60.0, 180.0, 160.0), 1e-6), "{measured:?}");
}

/// A Transform effect moves the 20 pt square that a clip group or clipping layer clips to 10 pt to the
/// right. An image on white holds the moved region, and not the place the square had before.
#[test]
fn an_image_holds_the_region_of_a_reshaped_clipping_path() {
    for holder in ["a group", "the clip group", "a clipping layer"] {
        let mut d = doc();
        let moved = effect("distort.transform", json!({"moveH": 10, "copies": 0}));
        let members = vec![with(square(&mut d, 100.0, 100.0, 20.0), &[moved]), square(&mut d, 80.0, 80.0, 80.0)];
        let mut clipped = if holder == "a clipping layer" {
            let mut layer = Node::layer(d.alloc_id(), "Clipped", vectorcraft_doc::LayerColor::Preset(1));
            *layer.children_mut().unwrap() = members.into_iter().map(Arc::new).collect();
            layer
        } else {
            group(&mut d, members)
        };
        clipped.set_clips(true);
        let n = if holder == "a group" { group(&mut d, vec![clipped]) } else { clipped };
        let measured = assert_measured_as_painted(d, with(n, &[rasterize(true, false, 0.0)]), 1e-6, holder);
        assert!(near(measured, Rect::new(110.0, 100.0, 130.0, 120.0), 1e-6), "{holder}: {measured:?}");
    }
}

/// A clipping layer with Minus Back draws the effect's result without its clip. An image on white ends
/// at the front square, not at the region 200 pt to the right that a Transform effect moves the clipping
/// path to.
#[test]
fn an_image_leaves_out_the_reshaped_clip_of_a_layer_with_a_pathfinder_effect() {
    let mut d = doc();
    let moved = effect("distort.transform", json!({"moveH": 200, "copies": 0}));
    let members = vec![with(square(&mut d, 100.0, 100.0, 20.0), &[moved]), square(&mut d, 80.0, 80.0, 80.0)];
    let mut layer = Node::layer(d.alloc_id(), "Clipped", vectorcraft_doc::LayerColor::Preset(1));
    *layer.children_mut().unwrap() = members.into_iter().map(Arc::new).collect();
    layer.set_clips(true);
    let layer = with(layer, &[effect("pathfinder.minusBack", json!({}))]);
    let outer = with(group(&mut d, vec![layer]), &[rasterize(true, false, 0.0)]);
    let measured = assert_measured_as_painted(d, outer, 1e-6, "Minus Back");
    assert!(near(measured, Rect::new(80.0, 80.0, 160.0, 160.0), 1e-6), "{measured:?}");
}

/// The dots of a Vector Halftone with 2 pt cells reach up to 4 pt past a square when Clip to Art is off.
/// An image on white of a group around the square, or around an instance of it, has that room. Clip to Art
/// has no outline for the dots of an effect on an instance itself, so that image has the room as well.
#[test]
fn an_image_holds_the_dots_of_an_unclipped_halftone() {
    for (holder, clip, room) in [
        ("a square", true, 0.0),
        ("a square", false, 4.0),
        ("an instance of a halftoned square", true, 0.0),
        ("an instance of a halftoned square", false, 4.0),
        ("a halftoned instance", true, 4.0),
        ("a halftoned instance", false, 4.0),
    ] {
        let mut d = doc();
        let halftone = effect(effects::addons::halftone::HALFTONE, json!({"frequency": 36, "clip": clip}));
        let plain = square(&mut d, 100.0, 100.0, 20.0);
        let n = match holder {
            "a square" => with(plain, &[halftone]),
            "a halftoned instance" => with(instance(&mut d, plain, Affine::IDENTITY), &[halftone]),
            _ => instance(&mut d, with(plain, &[halftone]), Affine::IDENTITY),
        };
        let outer = with(group(&mut d, vec![n]), &[rasterize(true, false, 0.0)]);
        let what = format!("{holder}, clip {clip}");
        let measured = assert_measured_as_painted(d, outer, 1e-6, &what);
        assert!(near(measured, Rect::new(100.0, 100.0, 120.0, 120.0).inflate(room, room), 1e-6), "{what}: {measured:?}");
    }
}

#[test]
fn many_instances_measure_the_effects_in_their_art() {
    // The last of 5,000 instances of a 10 pt square with a shadow 50 pt to its right is 100 pt right of
    // the others. They place their art alike, so they count as one of the 4,096 an object can measure.
    let placed = |fx: &[Effect], count: usize, around: &[Effect]| {
        let mut d = doc();
        let art = with(square(&mut d, 0.0, 0.0, 10.0), fx);
        d.symbols.push(Symbol { dynamic: false, name: "S".into(), art: Arc::new(art) });
        let member =
            |i: usize| NodeKind::SymbolInstance { symbol: "S".into(), xf: Affine::translate((if i + 1 == count { 100.0 } else { 0.0 }, 0.0)) };
        let members = (0..count).map(|i| Node::new(d.alloc_id(), member(i))).collect();
        let g = with(group(&mut d, members), around);
        let id = insert(&mut d, g);
        let limited = effects::preview::checked_bounds_of_with(&d, &[id], effects::preview::Measure { preview: true, glyphs: false }).is_err();
        (effects::preview::bounds_of(&d, &[id], true).unwrap(), limited)
    };
    let (measured, limited) = placed(&[shadow(50.0, 0.0)], 5000, &[]);
    assert!(near(measured, Rect::new(0.0, 0.0, 160.0, 10.0), 1e-6) && !limited, "{measured:?}");
    // The image around them has the room of the shadow on every side.
    let (measured, limited) = placed(&[shadow(50.0, 0.0)], 5000, &[rasterize(true, false, 0.0)]);
    assert!(near(measured, Rect::new(-50.0, -50.0, 160.0, 60.0), 1e-6) && !limited, "{measured:?}");
    // Images on the page's pixel grid are measured one by one, and those past 4,096 without them.
    for (count, right) in [(4096, 120.0), (4097, 110.0)] {
        let (measured, limited) = placed(&[rasterize(true, false, 10.0)], count, &[]);
        assert!(near(measured, Rect::new(-10.0, -10.0, right, 20.0), 1e-6), "{count}: {measured:?}");
        assert_eq!(limited, count > 4096);
    }
}

#[test]
fn an_instance_like_the_last_one_the_limit_allows_is_measured() {
    // 4,096 instances at different scales, then one like the last of them, 100 pt to its right.
    let mut d = doc();
    let art = with(square(&mut d, 0.0, 0.0, 10.0), &[shadow(50.0, 0.0)]);
    d.symbols.push(Symbol { dynamic: false, name: "S".into(), art: Arc::new(art) });
    let scale = |i: usize| 1.0 + i as f64 / 4096.0;
    let placed = (0..4096).map(|i| Affine::scale(scale(i))).chain([Affine::translate((100.0, 0.0)) * Affine::scale(scale(4095))]);
    let members = placed.map(|xf| Node::new(d.alloc_id(), NodeKind::SymbolInstance { symbol: "S".into(), xf })).collect();
    let g = group(&mut d, members);
    let id = insert(&mut d, g);
    let measure = effects::preview::Measure { preview: true, glyphs: false };
    let measured = effects::preview::checked_bounds_of_with(&d, &[id], measure).ok().flatten().unwrap();
    let side = 10.0 * scale(4095);
    assert!(near(measured, Rect::new(0.0, 0.0, 150.0 + side, side), 1e-6), "{measured:?}");
}

#[test]
fn instances_with_and_without_a_shadow_of_their_own_count_once_for_the_same_art() {
    // Instances at different scales, and one like each of them 100 pt to its right with a shadow of
    // its own 30 pt further right.
    let shadowed_square = |d: &mut Document| with(square(d, 0.0, 0.0, 10.0), &[shadow(50.0, 0.0)]);
    let nested = |d: &mut Document, faded: bool| {
        let art = shadowed_square(d);
        let mut n = instance(d, art, Affine::IDENTITY);
        if faded {
            n.extras_mut().symbol_overrides = vec![vectorcraft_doc::SymbolOverride { opacity: Some(0.5), ..Default::default() }];
        }
        n
    };
    // Only the measurement with the instance's own shadow takes in what a clipping group paints.
    let clipped = |d: &mut Document, [faded, inside_faded]: [bool; 2]| {
        let (shown, inside) = (nested(d, faded), nested(d, inside_faded));
        let clip = path(d, shapes::rectangle(Rect::new(0.0, 0.0, 10.0, 10.0)), Appearance::default());
        let mut g = group(d, vec![clip, inside]);
        g.set_clips(true);
        group(d, vec![shown, g])
    };
    let placed = |art: &dyn Fn(&mut Document) -> Node, count: usize, shadowed_first: bool| {
        let mut d = doc();
        let art = art(&mut d);
        d.symbols.push(Symbol { dynamic: false, name: "S".into(), art: Arc::new(art) });
        let mut members = Vec::new();
        for shadowed in [shadowed_first, !shadowed_first] {
            for i in 0..count {
                let xf = Affine::translate((if shadowed { 100.0 } else { 0.0 }, 0.0)) * Affine::scale(1.0 + i as f64 / count as f64);
                let n = Node::new(d.alloc_id(), NodeKind::SymbolInstance { symbol: "S".into(), xf });
                members.push(if shadowed { with(n, &[shadow(30.0, 0.0)]) } else { n });
            }
        }
        let g = group(&mut d, members);
        let id = insert(&mut d, g);
        effects::preview::checked_bounds_of_with(&d, &[id], effects::preview::Measure { preview: true, glyphs: false }).ok().flatten()
    };
    // The instances in the art count too, those with paint overrides of their own as well.
    type Case<'a> = (&'a str, usize, &'a dyn Fn(&mut Document) -> Node);
    let arts: [Case; 6] = [
        ("a square", 4096, &shadowed_square),
        ("an instance", 2048, &|d| nested(d, false)),
        ("a faded instance", 2048, &|d| nested(d, true)),
        ("an instance and a clipped one", 1365, &|d| clipped(d, [false, false])),
        ("an instance and a clipped faded one", 1365, &|d| clipped(d, [false, true])),
        ("faded instances, one clipped", 1365, &|d| clipped(d, [true, true])),
    ];
    for (what, most, art) in arts {
        for shadowed_first in [false, true] {
            let side = 10.0 * (1.0 + (most - 1) as f64 / most as f64);
            let measured = placed(art, most, shadowed_first);
            let expected = Rect::new(0.0, 0.0, 180.0 + side, side);
            assert!(measured.is_some_and(|r| near(r, expected, 1e-6)), "{what}, shadowed first {shadowed_first}: {measured:?}");
            assert_eq!(placed(art, most + 1, shadowed_first), None, "{what}, shadowed first {shadowed_first}");
        }
    }
}

/// A live object of `kind` that makes its art from `member`, which gives an object at a place
/// `dx` pt to the right.
fn live_object(d: &mut Document, kind: &str, member: &dyn Fn(&mut Document, f64) -> Node) -> Node {
    use vectorcraft_doc::{EnvelopeKind, RepeatKind, RepeatSpec};
    let source = vec![Arc::new(member(d, 0.0))];
    let kind = match kind {
        "blend" => NodeKind::Blend { children: vec![source[0].clone(), Arc::new(member(d, 40.0))], spec: Default::default() },
        "grid" => NodeKind::Repeat(RepeatSpec::grid(source, 10.0, 10.0)),
        "mirror" => NodeKind::Repeat(RepeatSpec::mirror(source, 90.0, 10.0)),
        "envelope" => NodeKind::Envelope {
            content: source,
            kind: Box::new(EnvelopeKind::Warp { style: "arc".into(), bend: 0.0, h: 0.0, v: 0.0, horizontal: true, version: 0 }),
            fidelity: 50.0,
            editing: false,
            options: Default::default(),
            frame: Box::new(Affine::IDENTITY),
        },
        _ => {
            let boundary = path(d, shapes::rectangle(Rect::new(140.0, 140.0, 220.0, 220.0)), Appearance::default());
            let mut spec = RepeatSpec::repeater(source, Arc::new(boundary));
            let RepeatKind::Repeater(grid) = &mut spec.kind else { panic!("a Repeater") };
            grid.clipped = kind == "clipped repeater";
            NodeKind::Repeat(spec)
        }
    };
    Node::new(d.alloc_id(), kind)
}

/// A 20 pt black square at `(150, 150)`, with `fx`.
fn member_square(fx: &[Effect]) -> impl Fn(&mut Document, f64) -> Node {
    move |d, dx| with(square(d, 150.0 + dx, 150.0, 20.0), fx)
}

/// Area type without characters in a black 20 pt frame at `(150, 150)`, with `fx` on the frame or,
/// with `fill`, on the frame's fill.
fn member_type(fx: &[Effect], fill: bool) -> impl Fn(&mut Document, f64) -> Node {
    use vectorcraft_doc::{CharStyle, TextKind, TextObject};
    move |d, dx| {
        let mut t = TextObject::point(Point::ZERO, "", CharStyle::default());
        t.kind = TextKind::Area { frame: shapes::rectangle(Rect::new(150.0 + dx, 150.0, 170.0 + dx, 170.0)) };
        let mut look = Appearance::basic(black(), Paint::None, 0.0);
        if fill {
            for item in look.items.iter_mut().filter(|i| i.is_fill()) {
                *item.effects_mut() = fx.to_vec();
            }
        } else {
            look.effects = fx.to_vec();
        }
        t.type_path_paint = Some(Box::new(look));
        Node::new(d.alloc_id(), NodeKind::Text(Box::new(t)))
    }
}

/// Asserts that the live object of `kind` made from `shadowed`, whose shadow is 60 pt below it, is
/// measured with that shadow, and that an image on white around it has 60 pt of room on every side
/// of the box it has made from `plain`; also as the art of a symbol instance.
fn assert_live_object_takes_in_shadows(kind: &str, plain: &dyn Fn(&mut Document, f64) -> Node, shadowed: &dyn Fn(&mut Document, f64) -> Node) {
    for in_symbol in [false, true] {
        let what = format!("{kind}, in a symbol {in_symbol}");
        let made = |member: &dyn Fn(&mut Document, f64) -> Node, image: bool| {
            let mut d = doc();
            let n = live_object(&mut d, kind, member);
            let n = if in_symbol { instance(&mut d, n, Affine::IDENTITY) } else { n };
            let n = if image { with(group(&mut d, vec![n]), &[rasterize(true, false, 0.0)]) } else { n };
            // The rounding of bent art can move an image's edge by a pixel.
            assert_measured_as_painted(d, n, 1.5, &format!("{what}, image {image}"))
        };
        let without = made(plain, false);
        let measured = made(shadowed, false);
        assert!(measured.y1 > without.y1 + 50.0, "{what}: {measured:?}, without the shadows {without:?}");
        let image = made(shadowed, true);
        assert!(near(image, without.inflate(60.0, 60.0), 1.5), "{what}: the image {image:?} around {without:?}");
    }
}

#[test]
fn raster_effects_in_blends_repeats_and_envelopes_measure_as_they_are_painted() {
    let fx = [shadow(0.0, 60.0)];
    for kind in ["blend", "grid", "mirror", "unclipped repeater", "envelope"] {
        assert_live_object_takes_in_shadows(kind, &member_square(&[]), &member_square(&fx));
    }
    // An envelope draws the shadow that a live object in it has itself.
    for inner in ["blend", "grid", "envelope"] {
        let shadowed = |d: &mut Document, _: f64| with(live_object(d, inner, &member_square(&[])), &fx);
        assert_live_object_takes_in_shadows("envelope", &|d, _| live_object(d, inner, &member_square(&[])), &shadowed);
    }
    // A clipped Repeater paints nothing past its boundary, and gives an image no room for it.
    for image in [false, true] {
        let mut d = doc();
        let n = live_object(&mut d, "clipped repeater", &member_square(&fx));
        let n = if image { with(group(&mut d, vec![n]), &[rasterize(true, false, 0.0)]) } else { n };
        let measured = assert_measured_as_painted(d, n, 1e-6, &format!("a clipped repeater, image {image}"));
        assert!(near(measured, Rect::new(140.0, 140.0, 220.0, 220.0), 1e-6), "{measured:?}");
    }
}

/// A grid lays its tiles out to the right from the one it places, in each copy that another repeat
/// turns or flips too, where they lie past the turned box of the whole grid.
#[test]
fn quick_bounds_hold_the_grids_that_a_repeat_turns() {
    use vectorcraft_doc::{RepeatKind, RepeatSpec};
    for (what, in_symbol) in [("grid", false), ("mirror", false), ("radial", false), ("grid", true), ("mirror", true), ("radial", true)] {
        let mut d = doc();
        // Three 20 pt tiles at 100..160 across. A repeat places an instance by the 20 pt square round
        // the origin that stands for its symbol, so the art of the symbol has its first tile there and
        // the instance moves both.
        let corner = if in_symbol { -10.0 } else { 100.0 };
        let tile = Arc::new(square(&mut d, corner, corner, 20.0));
        let row = |source: Arc<Node>, columns: u32, flip: bool| {
            let mut spec = RepeatSpec::grid(vec![source], 0.0, 0.0);
            let RepeatKind::Grid { rows, cols, flip_cols, .. } = &mut spec.kind else { panic!("a grid") };
            (*rows, *cols, *flip_cols) = (1, columns, flip);
            NodeKind::Repeat(spec)
        };
        let inner = Node::new(d.alloc_id(), row(tile, 3, false));
        let inner = Arc::new(if in_symbol { instance(&mut d, inner, Affine::translate((110.0, 110.0))) } else { inner });
        let kind = match what {
            "grid" => row(inner, 2, true),
            "mirror" => NodeKind::Repeat(RepeatSpec::mirror(vec![inner], 90.0, 40.0)),
            _ => NodeKind::Repeat(RepeatSpec::radial(vec![inner], 3, Some(60.0))),
        };
        let n = Node::new(d.alloc_id(), kind);
        let id = insert(&mut d, n);
        let pixels = painted(&d).unwrap();
        for symbols in [d.symbol_boxes(), d.symbol_boxes().quick()] {
            let measured = d.node(id).unwrap().visual_bounds_with(&symbols).unwrap();
            // Pixels are painted only on the 400 pt page.
            assert!(Rect::new(0.0, 0.0, 400.0, 400.0).contains_rect(measured), "{what}, in a symbol {in_symbol}: {measured:?} is not on the page");
            assert!(near(measured, pixels, 1.0), "{what}, in a symbol {in_symbol}: measured {measured:?}, painted {pixels:?}");
        }
    }
}

/// An image on white around a blend, a grid or a symbol instance has the room of a shadow around the
/// placed Rasterize image of a square in it. The image is 60 pt to the left of the square and its
/// shadow is 40 pt to the right, which gives the image on white 100 pt of room on every side.
#[test]
fn an_image_holds_the_shadow_around_a_placed_image_in_a_live_object() {
    let fx = [rasterize(false, false, 0.0), effect("distort.transform", json!({"moveH": -60})), shadow(40.0, 0.0)];
    for kind in ["blend", "grid", "symbol"] {
        let made = |fx: &[Effect], d: &mut Document| match kind {
            "symbol" => {
                let art = member_square(fx)(d, 0.0);
                instance(d, art, Affine::IDENTITY)
            }
            _ => live_object(d, kind, &member_square(fx)),
        };
        let mut d = doc();
        let plain = made(&[], &mut d).visual_bounds_with(&d.symbol_boxes()).unwrap();
        let mut d = doc();
        let n = made(&fx, &mut d);
        let outer = with(group(&mut d, vec![n]), &[rasterize(true, false, 0.0)]);
        let measured = assert_measured_as_painted(d, outer, 1.5, kind);
        assert!(near(measured, plain.inflate(100.0, 100.0), 1.5), "{kind}: {measured:?} around {plain:?}");
    }
}

#[test]
fn a_live_objects_own_effects_spread_from_the_effects_in_it() {
    // Each 20 pt square casts a shadow 60 pt below it, and the blend's own shadow of both is 50 pt
    // to the right. The squares are 40 pt apart.
    let mut d = doc();
    let n = with(live_object(&mut d, "blend", &member_square(&[shadow(0.0, 60.0)])), &[shadow(50.0, 0.0)]);
    let measured = assert_measured_as_painted(d, n, 1e-6, "a blend with a shadow");
    assert!(near(measured, Rect::new(150.0, 150.0, 260.0, 230.0), 1e-6), "{measured:?}");
}

#[test]
fn a_blends_steps_show_the_effects_of_a_key_at_zero_opacity() {
    let mut d = doc();
    let mut clear = with(square(&mut d, 150.0, 150.0, 20.0), &[shadow(0.0, 60.0)]);
    clear.opacity = 0.0;
    let children = vec![Arc::new(clear), Arc::new(square(&mut d, 190.0, 150.0, 20.0))];
    let spec = vectorcraft_doc::BlendSpec { spacing: vectorcraft_doc::BlendSpacing::Steps(3), ..Default::default() };
    let n = Node::new(d.alloc_id(), NodeKind::Blend { children, spec: Box::new(spec) });
    let measured = assert_measured_as_painted(d, n, 1e-6, "a blend from 0% opacity");
    assert!(near(measured, Rect::new(150.0, 150.0, 210.0, 230.0), 1e-6), "{measured:?}");
}

/// Type without characters paints nothing with its own fill, so the shadow on that fill is not
/// painted either. An image on white has the room for it.
#[test]
fn a_live_object_measures_the_shadows_on_its_types_own_fills() {
    let mut d = doc();
    let shadowed_fill = |d: &mut Document, dx: f64| {
        let mut n = member_type(&[], false)(d, dx);
        n.appearance = Appearance::basic(black(), Paint::None, 0.0).into();
        with_fill(n, &[shadow(0.0, 60.0)])
    };
    let n = live_object(&mut d, "grid", &shadowed_fill);
    let editing = n.visual_bounds_with(&d.symbol_boxes()).unwrap();
    let measured = assert_measured_as_painted(d, n, 1e-6, "type with a shadow on its fill");
    assert!(near(measured, editing, 1e-6), "{measured:?}, not {editing:?}");

    // The type's own shadow falls around the one on its fill.
    let mut d = doc();
    let both = |d: &mut Document, dx: f64| with(shadowed_fill(d, dx), &[shadow(0.0, 5.0)]);
    let n = live_object(&mut d, "grid", &both);
    let editing = n.visual_bounds_with(&d.symbol_boxes()).unwrap();
    let n = with(group(&mut d, vec![n]), &[rasterize(true, false, 0.0)]);
    let measured = assert_measured_as_painted(d, n, 1.5, "an image on white of type with two shadows");
    assert!(near(measured, editing.inflate(65.0, 65.0), 1.5), "{measured:?} around {editing:?}");
}

/// A symbol of type without characters, with a shadow 60 pt below its own fill, which paints nothing.
/// An image on white around an instance, on its own, in a Grid Repeat, in an envelope and in the art
/// of another symbol, has 60 pt of room for the shadow.
#[test]
fn an_image_has_the_room_of_the_shadow_on_a_fill_of_type_in_symbol_art() {
    for nested in [false, true] {
        let member = |d: &mut Document, dx: f64| {
            let mut letters = member_type(&[], false)(d, dx);
            letters.appearance = Appearance::basic(black(), Paint::None, 0.0).into();
            let n = instance(d, with_fill(letters, &[shadow(0.0, 60.0)]), Affine::IDENTITY);
            if nested { instance(d, n, Affine::IDENTITY) } else { n }
        };
        for kind in ["instance", "grid", "envelope"] {
            for image in [false, true] {
                let mut d = doc();
                let n = if kind == "instance" { member(&mut d, 0.0) } else { live_object(&mut d, kind, &member) };
                let editing = n.visual_bounds_with(&d.symbol_boxes()).unwrap();
                let n = if image { with(group(&mut d, vec![n]), &[rasterize(true, false, 0.0)]) } else { n };
                let what = format!("{kind}, nested {nested}, image {image}");
                let measured = assert_measured_as_painted(d, n, 1.5, &what);
                if image || kind != "envelope" {
                    let room = if image { 60.0 } else { 0.0 };
                    assert!(near(measured, editing.inflate(room, room), 1.5), "{what}: {measured:?} around {editing:?}");
                }
            }
        }
    }
}

/// An envelope measures the art of instances at different scales, with a shadow on the fill of its
/// type, twice: as the instances draw it and as the envelope bends it. They count once toward the
/// 4,096 that an object can have.
#[test]
fn an_envelope_counts_the_instances_whose_type_it_outlines_once() {
    for (count, limited) in [(2100, false), (4097, true)] {
        let mut d = doc();
        let mut letters = member_type(&[], false)(&mut d, 0.0);
        letters.appearance = Appearance::basic(black(), Paint::None, 0.0).into();
        let art = Arc::new(with_fill(letters, &[shadow(0.0, 60.0)]));
        d.symbols.push(Symbol { dynamic: false, name: "S".into(), art });
        let envelope = live_object(&mut d, "envelope", &|d, _| {
            let scale = |i: i32| Affine::scale(1.0 + f64::from(i) / f64::from(count));
            let placed = (0..count).map(|i| NodeKind::SymbolInstance { symbol: "S".into(), xf: scale(i) });
            let members = placed.map(|kind| Node::new(d.alloc_id(), kind)).collect();
            group(d, members)
        });
        let editing = envelope.visual_bounds_with(&d.symbol_boxes()).unwrap();
        let image = with(group(&mut d, vec![envelope]), &[rasterize(true, false, 0.0)]);
        let id = insert(&mut d, image);
        let measure = effects::preview::Measure { preview: true, glyphs: false };
        let measured = effects::preview::checked_bounds_of_with(&d, &[id], measure).ok().flatten();
        let complete = measured.is_some_and(|r| near(r, editing.inflate(60.0, 60.0), 1.5));
        assert_eq!((complete, measured.is_none()), (!limited, limited), "{count}: {measured:?} around {editing:?}");
    }
}

#[test]
fn a_live_object_takes_in_the_painted_shadows_on_its_types_fills() {
    let _fonts = crate::tests_fontchange::fonts_steady();
    // A grid or a symbol instance, with a shadow of its own and without one, also in a grid inside it.
    let cases = [(false, false, true), (true, false, true), (false, true, true), (false, false, false), (true, false, false), (false, true, false)];
    for (nested, in_symbol, shadowed) in cases {
        let mut d = doc();
        let letter = |d: &mut Document, dx: f64| {
            let mut t = vectorcraft_doc::TextObject::point(Point::new(20.0 + dx, 20.0), "I", vectorcraft_doc::CharStyle::default());
            for r in &mut t.runs {
                r.style.fill = Paint::None;
            }
            let mut n = Node::new(d.alloc_id(), NodeKind::Text(Box::new(t)));
            n.appearance = Appearance::basic(black(), Paint::None, 0.0).into();
            with_fill(n, &[shadow(0.0, 60.0)])
        };
        let inner = |d: &mut Document, dx: f64| if nested { live_object(d, "grid", &letter) } else { letter(d, dx) };
        let n = live_object(&mut d, "grid", &inner);
        let n = if in_symbol { instance(&mut d, n, Affine::IDENTITY) } else { n };
        let n = if shadowed { with(n, &[shadow(5.0, 0.0)]) } else { n };
        let id = insert(&mut d, n);
        let what = format!("nested {nested}, in a symbol {in_symbol}, with a shadow of its own {shadowed}");
        let measured = effects::preview::bounds_of(&d, &[id], true).unwrap();
        let below = painted(&d).unwrap().y1;
        assert!(measured.y1 >= below - 0.5, "{what}: {measured:?}, painted down to {below}");
        let editing = effects::preview::visual_bounds(&d.symbol_boxes(), d.node(id).unwrap()).unwrap();
        assert!(below > editing.y1 + 30.0, "{what}: painted down to {below}, {editing:?}");
    }
}

/// Use Preview Bounds measures type with a shadow on its own fill as its editing box with the pixels
/// of the shadow, and leaves out a hidden shadow and one on a hidden fill.
#[test]
fn type_with_a_shadow_on_its_own_fill_measures_as_it_is_painted() {
    let _fonts = crate::tests_fontchange::fonts_steady();
    for (hidden_effect, hidden_fill) in [(false, false), (true, false), (false, true)] {
        let mut d = doc();
        let t = vectorcraft_doc::TextObject::point(Point::new(100.0, 100.0), "HI", vectorcraft_doc::CharStyle::default());
        let mut n = Node::new(d.alloc_id(), NodeKind::Text(Box::new(t)));
        let mut fill = vectorcraft_doc::FillLayer::new(black());
        fill.visible = !hidden_fill;
        fill.effects = vec![Effect { visible: !hidden_effect, ..shadow(0.0, 60.0) }];
        n.appearance.items.push(AppearanceItem::Fill(fill));
        let editing = n.visual_bounds_with(&d.symbol_boxes()).unwrap();
        let what = format!("hidden effect {hidden_effect}, hidden fill {hidden_fill}");
        let measured = assert_measured_as_painted(d, n, 1.0, &what);
        let past = measured.y1 - editing.y1;
        assert!(if hidden_effect || hidden_fill { past.abs() <= 1.0 } else { past > 30.0 }, "{what}: {measured:?}, {editing:?}");
    }
}

/// The image that a Rasterize on white makes of type has the room of the shadows on the type's own fills
/// and strokes. They fall from the letters, and not from the strokes of the characters or the painted
/// frame around the letters. Blanks cast none.
#[test]
fn an_image_of_type_has_the_room_of_the_shadows_around_its_letters() {
    let _fonts = crate::tests_fontchange::fonts_steady();
    let frame = Rect::new(40.0, 40.0, 340.0, 340.0);
    for (what, text, characters, framed, stroke) in [
        ("point type with stroked characters", "HI", 8.0, false, 0.0),
        ("a word in the corner of a painted frame", "HI", 0.0, true, 0.0),
        ("blanks in a painted frame", "   ", 0.0, true, 0.0),
        ("point type with stroked characters and a stroke of its own", "HI", 8.0, false, 6.0),
    ] {
        let paint = if characters > 0.0 { black() } else { Paint::None };
        let style = vectorcraft_doc::CharStyle { stroke: paint, stroke_width: characters, ..Default::default() };
        let mut t = vectorcraft_doc::TextObject::point(Point::new(100.0, 100.0), text, style);
        if framed {
            t.xf = Affine::IDENTITY;
            t.kind = vectorcraft_doc::TextKind::Area { frame: shapes::rectangle(frame) };
            t.type_path_paint = Some(Box::new(Appearance::basic(black(), Paint::None, 0.0)));
        }
        let (layout, ink) = vectorcraft_text::layout_and_ink(vectorcraft_text::FontDb::global(), &t);
        t.cached_bounds = Some(layout.bounds);
        t.cached_ink = Some((layout.bounds, ink));
        let letters = t.xf.transform_rect_bbox(layout.bounds);
        let mut d = doc();
        let mut n = Node::new(d.alloc_id(), NodeKind::Text(Box::new(t)));
        let mut row = if stroke > 0.0 {
            // Round joins reach half the width, and miter joins could reach further.
            let join = vectorcraft_doc::LineJoin::Round;
            AppearanceItem::Stroke(vectorcraft_doc::StrokeLayer { join, ..vectorcraft_doc::StrokeLayer::new(black(), stroke) })
        } else {
            AppearanceItem::Fill(vectorcraft_doc::FillLayer::new(black()))
        };
        *row.effects_mut() = vec![shadow(20.0, 0.0)];
        n.appearance.items = vec![row];
        let measured = assert_measured_as_painted(d, with(n, &[rasterize(true, false, 0.0)]), 1.5, what);
        // The room is as wide on each side as the shadow is long, past the letters and the row's stroke.
        let shadowed = letters.inflate(20.0 + stroke / 2.0, 20.0 + stroke / 2.0);
        let art = if framed { frame } else { letters.inflate(characters / 2.0, characters / 2.0) };
        let expected = if ink.is_some() { art.union(shadowed) } else { art };
        assert!(near(measured, expected, 1.5), "{what}: {measured:?}, not {expected:?}");
    }
}

/// A stroke of no weight draws nothing for its shadow to fall from, so the image that a Rasterize on
/// white makes of the object has no room for that shadow.
#[test]
fn a_shadow_on_a_stroke_of_no_weight_gives_an_image_no_room() {
    let _fonts = crate::tests_fontchange::fonts_steady();
    let weightless = || {
        let mut row = AppearanceItem::Stroke(vectorcraft_doc::StrokeLayer::new(black(), 0.0));
        *row.effects_mut() = vec![shadow(60.0, 0.0)];
        row
    };
    let mut d = doc();
    let mut n = square(&mut d, 150.0, 150.0, 40.0);
    n.appearance.items.push(weightless());
    let measured = assert_measured_as_painted(d, with(n, &[rasterize(true, false, 0.0)]), 1e-6, "a path");
    assert!(near(measured, Rect::new(150.0, 150.0, 190.0, 190.0), 1e-6), "a path: {measured:?}");

    let mut t = vectorcraft_doc::TextObject::point(Point::new(150.0, 150.0), "HI", vectorcraft_doc::CharStyle::default());
    let (layout, ink) = vectorcraft_text::layout_and_ink(vectorcraft_text::FontDb::global(), &t);
    t.cached_bounds = Some(layout.bounds);
    t.cached_ink = Some((layout.bounds, ink));
    let letters = t.xf.transform_rect_bbox(layout.bounds);
    let mut d = doc();
    let mut n = Node::new(d.alloc_id(), NodeKind::Text(Box::new(t)));
    n.appearance.items = vec![weightless()];
    let measured = assert_measured_as_painted(d, with(n, &[rasterize(true, false, 0.0)]), 1.5, "type");
    assert!(near(measured, letters, 1.5), "type: {measured:?}, not {letters:?}");
}

/// A Rasterize with Create Clipping Mask on a group clips to the shapes of the members, and not to the
/// box of an image that one of them places. This is the same in a blend step, where the group and its
/// members all have the id 0.
#[test]
fn the_mask_of_a_step_groups_image_follows_the_shapes_of_its_members() {
    let measured = [[1, 2, 3], [0, 0, 0]].map(|ids| {
        let mut d = doc();
        let moved = effect("distort.transform", json!({"moveH": 100}));
        let mut placed = with(square(&mut d, 100.0, 100.0, 40.0), &[rasterize(true, false, 10.0), moved]);
        let mut plain = square(&mut d, 100.0, 100.0, 40.0);
        (placed.id, plain.id) = (NodeId(ids[1]), NodeId(ids[2]));
        let step = with(Node::group(NodeId(ids[0]), vec![Arc::new(placed), Arc::new(plain)]), &[rasterize(false, true, 0.0)]);
        effects::preview::bounds_in(&d.symbol_boxes(), &step, Affine::IDENTITY).unwrap()
    });
    // The image on white is 60 pt high, and the shapes are 40 pt high.
    assert!(measured[0].height() < 50.0, "{measured:?}");
    assert_eq!(measured[1], measured[0]);
}

/// A stroke of no weight with a Rasterize on white measures as the image it paints, over the box of
/// the path. Create Clipping Mask clips the image to the stroke's empty outline, and a Rasterize
/// without a background has nothing to draw.
#[test]
fn a_white_rasterize_on_a_stroke_of_no_weight_measures_as_the_image_it_paints() {
    let weightless = |fx: Effect| {
        let mut ap = Appearance::basic(Paint::None, black(), 0.0);
        ap.stroke_mut().unwrap().effects.push(fx);
        ap
    };
    let shape = Rect::new(150.0, 150.0, 200.0, 190.0);
    let cases = [
        ("a white image", rasterize(true, false, 10.0), Rect::new(140.0, 140.0, 210.0, 200.0)),
        ("a white image in a mask", rasterize(true, true, 10.0), shape),
        ("a clear image", rasterize(false, false, 10.0), shape),
    ];
    for (what, fx, expected) in cases {
        let mut d = doc();
        let n = path(&mut d, shapes::rectangle(shape), weightless(fx));
        let measured = assert_measured_as_painted(d, n, 1e-6, what);
        assert!(near(measured, expected, 1e-6), "{what}: {measured:?}");
    }

    // On a group and on an instance of a symbol whose art has a stroke of no weight, the image is as on
    // the path.
    for (what, white, expected) in [("a white image", true, Rect::new(140.0, 140.0, 210.0, 200.0)), ("a clear image", false, shape)] {
        let row = weightless(rasterize(white, false, 10.0));
        let mut d = doc();
        let member = path(&mut d, shapes::rectangle(shape), Appearance::default());
        let mut g = group(&mut d, vec![member]);
        g.appearance = row.clone().into();
        let measured = assert_measured_as_painted(d, g, 1e-6, &format!("{what} on a group"));
        assert!(near(measured, expected, 1e-6), "{what} on a group: {measured:?}");

        let mut d = doc();
        let art = path(&mut d, shapes::rectangle(shape), Appearance::basic(Paint::None, black(), 0.0));
        let mut n = instance(&mut d, art, Affine::IDENTITY);
        n.appearance = row.into();
        let measured = assert_measured_as_painted(d, n, 1e-6, &format!("{what} on an instance"));
        assert!(near(measured, expected, 1e-6), "{what} on an instance: {measured:?}");
    }

    // A Transform before the Rasterize moves the path that the image is made over, and one after it
    // turns the image: its 70 by 60 pt box by 45° around its center.
    let moved = effect("distort.transform", json!({"moveH": 100}));
    let turned = effect("distort.transform", json!({"rotate": 45}));
    let white = || rasterize(true, false, 10.0);
    let half = 65.0 * std::f64::consts::FRAC_1_SQRT_2;
    let turned_image = Rect::new(175.0 - half, 170.0 - half, 175.0 + half, 170.0 + half);
    let stacks = [
        ("an image of the moved path", vec![moved, white()], Rect::new(240.0, 140.0, 310.0, 200.0)),
        ("a turned image", vec![white(), turned], turned_image),
    ];
    for (what, fx, expected) in stacks {
        let mut d = doc();
        let mut ap = Appearance::basic(Paint::None, black(), 0.0);
        ap.stroke_mut().unwrap().effects = fx;
        let n = path(&mut d, shapes::rectangle(shape), ap);
        let measured = assert_measured_as_painted(d, n, 1.0, what);
        assert!(near(measured, expected, 1.0), "{what}: {measured:?}");
    }

    let _fonts = crate::tests_fontchange::fonts_steady();
    for white in [true, false] {
        let mut d = doc();
        let t = vectorcraft_doc::TextObject::point(Point::new(100.0, 100.0), "HI", vectorcraft_doc::CharStyle::default());
        let mut n = Node::new(d.alloc_id(), NodeKind::Text(Box::new(t)));
        n.appearance = weightless(rasterize(white, false, 60.0)).into();
        let editing = n.visual_bounds_with(&d.symbol_boxes()).unwrap();
        let drawn = crate::drawn_bounds(&d, &n).unwrap();
        let measured = assert_measured_as_painted(d, n, 1.0, &format!("type, white {white}"));
        let past = measured.y1 - editing.y1;
        assert!(if white { past > 30.0 } else { past.abs() <= 1.0 }, "white {white}: {measured:?}, {editing:?}");
        assert!(!white || drawn.y1 >= measured.y1 - 1.0, "an export takes in the image: {drawn:?}, {measured:?}");
    }
}

#[test]
fn the_frame_of_clipping_type_is_measured_with_its_shadow() {
    let mut d = doc();
    let clip = member_type(&[shadow(0.0, 60.0)], false)(&mut d, 0.0);
    let inside = square(&mut d, 150.0, 150.0, 20.0);
    let mut g = group(&mut d, vec![clip, inside]);
    g.set_clips(true);
    let measured = assert_measured_as_painted(d, g, 1e-6, "clipping type");
    assert!(near(measured, Rect::new(150.0, 150.0, 170.0, 230.0), 1e-6), "{measured:?}");
}

/// Asserts that a clip group with the clipping path `clip`, which has a shadow 60 pt below it, paints
/// and measures as `plain`, the clipping path's box, with that shadow, and as an image on white with
/// 60 pt of room on every side. The image is made by a group around the clip group, the clip group, a
/// clipping layer in its place, or a group around a symbol instance of it.
fn assert_images_hold_what_a_clipping_path_paints(clip: &dyn Fn(&mut Document) -> Node, plain: Rect, what: &str) {
    let shadowed = Rect::new(plain.x0, plain.y0, plain.x1, plain.y1 + 60.0);
    for white in [None, Some(false), Some(true)] {
        let fx: Vec<Effect> = white.map(|white| rasterize(white, false, 0.0)).into_iter().collect();
        let expected = if white == Some(true) { plain.inflate(60.0, 60.0) } else { shadowed };
        for holder in ["a group", "the clip group", "a clipping layer", "a group with an instance"] {
            let what = format!("{what}, image on white {white:?}, made by {holder}");
            let mut d = doc();
            let members = vec![clip(&mut d), square(&mut d, 150.0, 150.0, 20.0)];
            let mut clipped = if holder == "a clipping layer" {
                let mut layer = Node::layer(d.alloc_id(), "Clipped", vectorcraft_doc::LayerColor::Preset(1));
                *layer.children_mut().unwrap() = members.into_iter().map(Arc::new).collect();
                layer
            } else {
                group(&mut d, members)
            };
            clipped.set_clips(true);
            let n = match holder {
                "a group" => group(&mut d, vec![clipped]),
                "a group with an instance" => {
                    let n = instance(&mut d, clipped, Affine::IDENTITY);
                    group(&mut d, vec![n])
                }
                _ => clipped,
            };
            let measured = assert_measured_as_painted(d, with(n, &fx), 1e-6, &what);
            assert!(near(measured, expected, 1e-6), "{what}: {measured:?}, not {expected:?}");
        }
    }
}

#[test]
fn an_image_holds_the_shadow_of_the_frame_of_clipping_type() {
    let fx = [shadow(0.0, 60.0)];
    for fill in [false, true] {
        let clip = |d: &mut Document| member_type(&fx, fill)(d, 0.0);
        assert_images_hold_what_a_clipping_path_paints(&clip, Rect::new(150.0, 150.0, 170.0, 170.0), &format!("a frame, on its fill {fill}"));
    }
    // In a grid, alone and in a group with an effect.
    for effected in [false, true] {
        let clipped = |fx: &[Effect], d: &mut Document, dx: f64| {
            let members = vec![member_type(fx, false)(d, dx), square(d, 150.0 + dx, 150.0, 20.0)];
            let mut g = group(d, members);
            g.set_clips(true);
            if effected { with(group(d, vec![g]), &[rasterize(false, false, 0.0)]) } else { g }
        };
        assert_live_object_takes_in_shadows("grid", &|d, dx| clipped(&[], d, dx), &|d, dx| clipped(&fx, d, dx));
    }
}

#[test]
fn an_image_holds_the_shadow_of_a_clipping_paths_stroke() {
    let fx = [shadow(0.0, 60.0)];
    for on_stroke in [false, true] {
        let clip = |d: &mut Document| {
            let mut n = path(d, shapes::rectangle(Rect::new(150.0, 150.0, 170.0, 170.0)), Appearance::basic(Paint::None, black(), 4.0));
            if on_stroke {
                for item in n.appearance.items.iter_mut().filter(|i| !i.is_fill()) {
                    *item.effects_mut() = fx.to_vec();
                }
                n
            } else {
                with(n, &fx)
            }
        };
        assert_images_hold_what_a_clipping_path_paints(&clip, Rect::new(148.0, 148.0, 172.0, 172.0), &format!("a stroke, on itself {on_stroke}"));
        // In the art of a symbol instance with a shadow on its own fill.
        let mut d = doc();
        let members = vec![clip(&mut d), square(&mut d, 150.0, 150.0, 20.0)];
        let mut g = group(&mut d, members);
        g.set_clips(true);
        let mut n = instance(&mut d, g, Affine::IDENTITY);
        n.appearance = Appearance::basic(black(), Paint::None, 0.0).into();
        let n = with_fill(n, &[shadow(10.0, 0.0)]);
        let outer = with(group(&mut d, vec![n]), &[rasterize(true, false, 0.0)]);
        assert_measured_as_painted(d, outer, 1e-6, &format!("an instance with a shadow on its fill, on the stroke itself {on_stroke}"));
    }
    // A clipping layer with a Pathfinder effect draws the result, which has the top object's look, and
    // no stroke beside it.
    let mut d = doc();
    let edge = path(&mut d, shapes::rectangle(Rect::new(150.0, 150.0, 170.0, 170.0)), Appearance::basic(Paint::None, black(), 4.0));
    let mut layer = Node::layer(d.alloc_id(), "Clipped", vectorcraft_doc::LayerColor::Preset(1));
    *layer.children_mut().unwrap() = vec![Arc::new(with(edge, &fx)), Arc::new(square(&mut d, 150.0, 150.0, 20.0))];
    layer.set_clips(true);
    let layer = with(layer, &[effect("pathfinder.add", json!({}))]);
    let bounds = crate::drawn_bounds(&d, &layer).unwrap();
    assert!(near(bounds, Rect::new(148.0, 148.0, 172.0, 172.0), 2.0), "{bounds:?}");
}

#[test]
fn a_live_object_past_the_work_limit_is_measured_without_the_effects_in_it() {
    // 500 rows of 500 copies are more than the 131,072 objects an object's live art can make.
    let mut d = doc();
    let mut n = live_object(&mut d, "grid", &member_square(&[shadow(0.0, 60.0)]));
    let NodeKind::Repeat(spec) = &mut n.kind else { panic!("a repeat") };
    let vectorcraft_doc::RepeatKind::Grid { rows, cols, .. } = &mut spec.kind else { panic!("a grid") };
    (*rows, *cols) = (500, 500);
    let id = insert(&mut d, n);
    let editing = effects::preview::visual_bounds(&d.symbol_boxes(), d.node(id).unwrap()).unwrap();
    let measured = effects::preview::bounds_of(&d, &[id], true).unwrap();
    assert!(near(measured, editing, 1e-6), "{measured:?}, not {editing:?}");
    assert!(effects::preview::checked_bounds_of_with(&d, &[id], effects::preview::Measure { preview: true, glyphs: false }).is_err());
}

/// A shadow in a hidden group, or in one at 0% opacity, paints nothing, so a grid of more copies than
/// the limit is measured without evaluating them.
#[test]
fn a_live_object_whose_effects_are_all_hidden_is_not_evaluated() {
    for faded in [false, true] {
        let mut d = doc();
        let member = |d: &mut Document, dx: f64| {
            let shadowed = member_square(&[shadow(0.0, 60.0)])(d, dx);
            let mut hidden = group(d, vec![shadowed]);
            if faded {
                hidden.opacity = 0.0;
            } else {
                hidden.visible = false;
            }
            let shown = square(d, 150.0 + dx, 150.0, 20.0);
            group(d, vec![hidden, shown])
        };
        let mut n = live_object(&mut d, "grid", &member);
        let NodeKind::Repeat(spec) = &mut n.kind else { panic!("a repeat") };
        let vectorcraft_doc::RepeatKind::Grid { rows, cols, .. } = &mut spec.kind else { panic!("a grid") };
        (*rows, *cols) = (500, 500);
        let id = insert(&mut d, n);
        let editing = effects::preview::visual_bounds(&d.symbol_boxes(), d.node(id).unwrap()).unwrap();
        let measured = effects::preview::checked_bounds_of_with(&d, &[id], effects::preview::Measure { preview: true, glyphs: false });
        assert!(measured.is_ok_and(|b| b.is_some_and(|b| near(b, editing, 1e-6))), "at 0% opacity: {faded}");
    }
}

#[test]
fn raster_effects_on_an_area_types_frame_measure_as_they_are_painted() {
    let fx = [shadow(0.0, 60.0)];
    for fill in [false, true] {
        for in_symbol in [false, true] {
            for image in [false, true] {
                let what = format!("a frame, on its fill {fill}, in a symbol {in_symbol}, image {image}");
                let mut d = doc();
                let n = member_type(&fx, fill)(&mut d, 0.0);
                let n = if in_symbol { instance(&mut d, n, Affine::IDENTITY) } else { n };
                let n = if image { with(group(&mut d, vec![n]), &[rasterize(true, false, 0.0)]) } else { n };
                let measured = assert_measured_as_painted(d, n, 1e-6, &what);
                let expected = if image { Rect::new(90.0, 90.0, 230.0, 230.0) } else { Rect::new(150.0, 150.0, 170.0, 230.0) };
                assert!(near(measured, expected, 1e-6), "{what}: {measured:?}");
            }
        }
        assert_live_object_takes_in_shadows("grid", &member_type(&[], fill), &member_type(&fx, fill));
    }
}

#[test]
fn rows_at_zero_opacity_cast_nothing() {
    let faded = |d: &mut Document, fill: bool, stroke: bool| {
        let ap = Appearance::basic(black(), black(), 10.0);
        let mut n = path(d, shapes::rectangle(Rect::new(100.0, 100.0, 200.0, 200.0)), ap);
        for item in &mut n.appearance.items {
            match item {
                AppearanceItem::Fill(f) if fill => f.opacity = 0.0,
                AppearanceItem::Stroke(s) if stroke => s.opacity = 0.0,
                _ => {}
            }
        }
        n
    };
    for (fill, stroke) in [(true, false), (false, true), (true, true)] {
        for fx in [shadow(60.0, 0.0), rasterize(true, false, 10.0)] {
            // On the object.
            let mut d = doc();
            let n = with(faded(&mut d, fill, stroke), std::slice::from_ref(&fx));
            assert_measured_as_painted(d, n, 1e-6, &format!("{} on the object, fill {fill}, stroke {stroke} at 0%", fx.id));
            // On each fill and stroke.
            let mut d = doc();
            let mut n = faded(&mut d, fill, stroke);
            for item in &mut n.appearance.items {
                item.effects_mut().push(fx.clone());
            }
            assert_measured_as_painted(d, n, 1e-6, &format!("{} on the rows, fill {fill}, stroke {stroke} at 0%", fx.id));
        }
    }
}

#[test]
fn a_rasterize_with_a_3d_effect_is_measured_as_one_image() {
    let turned = |x: f64, y: f64, z: f64| {
        effect("threeD.classicRotate", json!({"rotationX": x, "rotationY": y, "rotationZ": z, "perspectiveAngle": 0, "shade": false}))
    };
    let scaled = || effect("distort.transform", json!({"scaleH": 200, "scaleV": 200}));
    // The image is made of the scaled and turned art, so the 20 pt around it are not scaled.
    let mut d = doc();
    let n = with(square(&mut d, 150.0, 150.0, 60.0), &[turned(0.0, 60.0, 0.0), rasterize(true, false, 20.0), scaled()]);
    assert_measured_as_painted(d, n, 1.0, "scaled");
    // A clipping mask clips to the turned outline, which reaches past the square.
    let mut d = doc();
    let n = with(square(&mut d, 150.0, 150.0, 60.0), &[turned(0.0, 0.0, 45.0), rasterize(true, true, 0.0), shadow(50.0, 0.0)]);
    assert_measured_as_painted(d, n, 1.0, "masked");
}

/// A group's Transform scales the 3D art of a member, its depth included: the group is measured as it is
/// painted, at half the size of the member's art outside it.
#[test]
fn a_transformed_groups_3d_member_is_measured_as_it_is_painted() {
    let extrude = || effect("threeD.extrude", json!({"depth": 60, "position": "isometricTop"}));
    let mut d = doc();
    let alone = with(square(&mut d, 150.0, 150.0, 60.0), &[extrude()]);
    insert(&mut d, alone);
    let alone = painted(&d).unwrap();
    let mut d = doc();
    let member = with(square(&mut d, 150.0, 150.0, 60.0), &[extrude()]);
    let g = with(group(&mut d, vec![member]), &[effect("distort.transform", json!({"scaleH": 50, "scaleV": 50}))]);
    assert_measured_as_painted(d.clone(), g.clone(), 1.0, "in a transformed group");
    insert(&mut d, g);
    let pixels = painted(&d).unwrap();
    assert!((pixels.width() - alone.width() / 2.0).abs() < 2.0 && (pixels.height() - alone.height() / 2.0).abs() < 2.0, "{pixels:?} from {alone:?}");
}

#[test]
fn a_groups_radial_blur_reaches_around_its_unpainted_members_too() {
    // The blur zooms from the middle of the group's whole box, so the painted square moves away
    // from the unpainted one.
    let mut d = doc();
    let empty = path(&mut d, shapes::rectangle(Rect::new(290.0, 180.0, 330.0, 220.0)), Appearance::default());
    let members = vec![square(&mut d, 130.0, 180.0, 40.0), empty];
    let g = with(group(&mut d, members), &[effect("blur.radial", json!({"amount": 60, "method": "zoom"}))]);
    let id = insert(&mut d, g);
    let (measured, pixels) = (effects::preview::bounds_of(&d, &[id], true).unwrap(), painted(&d).unwrap());
    assert!(pixels.x0 < 110.0, "{pixels:?}");
    assert!(measured.contains_rect(pixels), "{measured:?} {pixels:?}");
}

#[test]
fn a_groups_effects_reach_around_what_filters_and_marks_paint() {
    // The flood fills a region right of both members, set on the page.
    let flood =
        r##"<filter id="Flood" filterUnits="userSpaceOnUse" x="300" y="100" width="50" height="50"><feFlood flood-color="#ff0000"/></filter>"##;
    let mut d = doc();
    let empty = path(&mut d, shapes::rectangle(Rect::new(200.0, 100.0, 250.0, 150.0)), Appearance::default());
    let members = vec![square(&mut d, 100.0, 100.0, 50.0), empty];
    let g = with(group(&mut d, members), &[effect("svg.filter", json!({"xml": flood}))]);
    let id = insert(&mut d, g);
    let (measured, pixels) = (effects::preview::bounds_of(&d, &[id], true).unwrap(), painted(&d).unwrap());
    assert!(pixels.x1 > 340.0, "{pixels:?}");
    // The flood's edge is soft by up to half a point.
    assert!(measured.contains_rect(pixels.inflate(-0.5, -0.5)), "{measured:?} {pixels:?}");
    // The marks around a path without paint cast the group's shadow.
    let mut d = doc();
    let marked = path(&mut d, shapes::rectangle(Rect::new(150.0, 150.0, 200.0, 200.0)), Appearance::default());
    let g = group(&mut d, vec![with(marked, &[effect("cropMarks", json!({}))])]);
    let id = insert(&mut d, with(g, &[shadow(60.0, 0.0)]));
    let (measured, pixels) = (effects::preview::bounds_of(&d, &[id], true).unwrap(), painted(&d).unwrap());
    assert!(pixels.x1 > 260.0, "{pixels:?}");
    assert!(measured.contains_rect(pixels.inflate(-0.5, -0.5)), "{measured:?} {pixels:?}");
}

/// Use Preview Bounds leaves an object's crop marks out, those around each of its copies included:
/// the path without paint (150..200 across) and its copy 100 pt to its right measure 150..300
/// across. In a group with a shadow 40 pt to the right, those marks cast it, so the group measures
/// as far as the shadow of the copy's marks (up to 367 across).
#[test]
fn crop_marks_around_copies_measure_only_with_the_shadow_they_cast() {
    let copies = || effect("distort.transform", json!({"moveH": 100, "copies": 1}));
    let marks = || effect("cropMarks", json!({}));
    for order in [vec![marks(), copies()], vec![copies(), marks()]] {
        let first = order[0].id.clone();
        let mut d = doc();
        let n = path(&mut d, shapes::rectangle(Rect::new(150.0, 150.0, 200.0, 200.0)), Appearance::default());
        let marked = with(n, &order);
        let alone = insert(&mut d, marked.clone());
        let measured = effects::preview::bounds_of(&d, &[alone], true).unwrap();
        assert!((measured.x0 - 150.0).abs() < 1e-6 && (measured.x1 - 300.0).abs() < 1e-6, "{first} first: {measured:?}");

        let mut d = doc();
        let marked = Node { id: d.alloc_id(), ..marked };
        let g = group(&mut d, vec![marked]);
        let id = insert(&mut d, with(g, &[shadow(40.0, 0.0)]));
        let (measured, pixels) = (effects::preview::bounds_of(&d, &[id], true).unwrap(), painted(&d).unwrap());
        assert!((pixels.x1 - 367.0).abs() < 1.0, "{first} first: {pixels:?}");
        assert!(measured.contains_rect(pixels.inflate(-0.5, -0.5)), "{first} first: {measured:?} {pixels:?}");
    }
}

#[test]
fn a_turned_frame_holds_what_an_svg_filter_paints_at_its_corners() {
    let angle = -45.0;
    let flood = |at: f64| {
        let xml = format!(
            r##"<filter id="Flood" filterUnits="userSpaceOnUse" x="{at}" y="{at}" width="50" height="50"><feFlood flood-color="#ff0000"/></filter>"##
        );
        effect("svg.filter", json!({"xml": xml}))
    };
    // The flood lies past the square's lower right corner, which a frame turned by 45° has on its side.
    let mut d = doc();
    let n = square(&mut d, 100.0, 100.0, 50.0);
    let id = insert(&mut d, with(n, &[flood(250.0)]));
    let pixels = painted(&d).unwrap().inflate(-0.5, -0.5);
    assert!(pixels.x1 > 290.0 && pixels.y1 > 290.0, "{pixels:?}");
    let pixels = OrientedBox { angle, rect: Rect::ZERO }.to_doc().inverse().transform_rect_bbox(pixels);
    let measured = selection_box(&d, id, angle);
    assert!(measured.contains_rect(pixels), "{measured:?} {pixels:?}");
    // A filter that stays inside the box of a thin turned rectangle does not widen it.
    let turned = OrientedBox { angle, rect: Rect::ZERO }.to_doc();
    let thin = |fx: &[Effect]| {
        let mut d = doc();
        let corners = [(200.0, 0.0), (400.0, 0.0), (400.0, 10.0), (200.0, 10.0)].map(|p| turned * Point::from(p));
        let n = path(&mut d, PathData::single(SubPath::polyline(&corners, true)), Appearance::basic(black(), Paint::None, 0.0));
        let id = insert(&mut d, with(n, fx));
        selection_box(&d, id, angle)
    };
    let (plain, filtered) = (thin(&[]), thin(&[flood(180.0)]));
    assert!(near(plain, filtered, 1e-6), "{plain:?} {filtered:?}");
}

#[test]
fn a_radial_blur_reaches_as_far_in_a_turned_frame_as_on_the_page() {
    let mut d = doc();
    let n = path(&mut d, shapes::ellipse(Rect::new(160.0, 160.0, 240.0, 240.0)), Appearance::basic(black(), Paint::None, 0.0));
    let id = insert(&mut d, with(n, &[effect("blur.radial", json!({"amount": 50, "method": "zoom"}))]));
    let (page, turned) = (selection_box(&d, id, 0.0), selection_box(&d, id, 45.0));
    assert!(page.width() > 100.0, "{page:?}");
    assert!((turned.width() - page.width()).abs() < 0.1 && (turned.height() - page.height()).abs() < 0.1, "{turned:?} {page:?}");
    let pixels = painted(&d).unwrap();
    assert!(page.contains_rect(pixels), "{page:?} {pixels:?}");
}
