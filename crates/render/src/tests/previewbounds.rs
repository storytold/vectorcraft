//! Use Preview Bounds ([`effects::preview`]) compared with the pixels painted: the measured box
//! holds exactly the painted pixels and the object's editing box. The shadows have no blur and the
//! Rasterize images no soft edge, so the edges are exact.

use std::sync::Arc;

use craft_geom::{PathData, Point, shapes};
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

/// The box the selection controls show for `id` in a frame turned by `angle`.
fn selection_box(d: &Document, id: NodeId, angle: f64) -> Rect {
    let frame = OrientedBox { angle, rect: Rect::ZERO }.to_doc().inverse();
    let m = effects::preview::Measure { preview: true, glyphs: false };
    effects::preview::bounds_in_with(&d.symbol_boxes(), d.node(id).unwrap(), frame, m).unwrap()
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

#[test]
fn a_radial_blur_reaches_as_far_in_a_turned_frame_as_on_the_page() {
    let mut d = doc();
    let n = path(&mut d, shapes::ellipse(Rect::new(160.0, 160.0, 240.0, 240.0)), Appearance::basic(black(), Paint::None, 0.0));
    let id = insert(&mut d, with(n, &[effect("blur.radial", json!({"amount": 50, "method": "zoom"}))]));
    let (page, turned) = (selection_box(&d, id, 0.0), selection_box(&d, id, std::f64::consts::FRAC_PI_4));
    assert!(page.width() > 100.0, "{page:?}");
    assert!((turned.width() - page.width()).abs() < 0.1 && (turned.height() - page.height()).abs() < 0.1, "{turned:?} {page:?}");
    let pixels = painted(&d).unwrap();
    assert!(page.contains_rect(pixels), "{page:?} {pixels:?}");
}
