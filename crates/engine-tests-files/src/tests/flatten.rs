//! Object → Flatten Transparency (M3.91): atomic regions with the composited colours, rasterized
//! complex regions, the options and presets, undo and the look of the result.

use craft_geom::{BezPath, Point, Rect, Shape};
use serde_json::{Value, json};
use vectorcraft_color::{BlendMode, Color, Paint};
use vectorcraft_doc::{AppearanceItem, Node, NodeKind};
use vectorcraft_render::{Rendered, Renderer};

use crate::tests_expand::{RANDOM_CASES, random_transforms};
use crate::tests_menucmds::{place_undecodable_png, warns_undecoded};
use crate::*;

include!("../../../engine/src/tests/support/flatten.rs");

fn exists(s: &Session, id: u64) -> bool {
    s.doc().unwrap().doc.node(NodeId(id)).is_some()
}

fn outline(n: &Node) -> BezPath {
    match &n.kind {
        NodeKind::Path { path, .. } => path.to_bezpath(),
        NodeKind::Compound { children, .. } => children.iter().fold(BezPath::new(), |mut bp, c| {
            bp.extend(outline(c));
            bp
        }),
        _ => panic!("a region is a path: {}", n.kind_label()),
    }
}

/// A pixel centre well inside `n` (2 pt from its edges).
fn interior(n: &Node) -> Option<Point> {
    let bp = outline(n);
    let b = bp.bounding_box();
    let inside = |p: Point| [(0.0, 0.0), (2.0, 0.0), (-2.0, 0.0), (0.0, 2.0), (0.0, -2.0)].iter().all(|(dx, dy)| bp.winding(p + (*dx, *dy)) != 0);
    (b.y0.floor() as i32..b.y1.ceil() as i32)
        .flat_map(|y| (b.x0.floor() as i32..b.x1.ceil() as i32).map(move |x| Point::new(x as f64 + 0.5, y as f64 + 0.5)))
        .find(|p| inside(*p))
}

/// A region's colour over white, as 8-bit RGB.
fn shown(n: &Node) -> [u8; 3] {
    let AppearanceItem::Fill(f) = &n.appearance.items[0] else { panic!("a region has one fill") };
    let [r, g, b] = f.paint.color().unwrap().to_rgb();
    let a = n.opacity;
    let q = |v: f32| ((v * a + 1.0 - a) * 255.0).round() as u8;
    [q(r), q(g), q(b)]
}

/// Every region of `group` shows the colour `before` had inside it, within `tol`/255: 1 where the
/// renderer composites once, 2 where it rounds a group's 8-bit pixels again (the regions' own
/// colours are exact).
fn assert_regions_match(s: &Session, before: &Rendered, group: u64, tol: u8, what: &str) {
    let regions = regions(s, group);
    assert!(!regions.is_empty(), "{what}: no regions");
    for r in &regions {
        let Some(p) = interior(r) else { continue };
        let (want, got) = (pixel(before, p), shown(r));
        assert!(want.iter().zip(got).all(|(a, b)| a.abs_diff(b) <= tol), "{what}: at {p:?} the art showed {want:?}, the region has {got:?}");
    }
}

#[test]
fn flatten_painted_type_clip_preserves_glyph_region() {
    let _settings = settings_lock();
    for layer in [false, true] {
        let (mut s, root) = painted_type_clip(layer);
        let before = picture(&s);
        let (_, vector, rasterized) = flatten(&mut s, json!({"ids": [root.0], "preset": "high"}));
        assert!(vector > 0 && rasterized == 0, "solid artwork stays vector");
        assert_painted_type_clip(&before, &picture(&s));
    }
}

#[test]
fn two_half_transparent_rects_give_three_regions_with_their_pixels() {
    let _settings = settings_lock();
    let mut s = session();
    let a = rect(&mut s, 10.0, 10.0, 100.0, 100.0, "#ff0000");
    let b = rect(&mut s, 60.0, 60.0, 100.0, 100.0, "#0000ff");
    run(&mut s, "transparency.set", json!({"ids": [a, b], "opacity": 50}));
    let before = picture(&s);
    let (ids, vector, rasterized) = flatten(&mut s, json!({"ids": [a, b]}));
    assert_eq!((ids.len(), vector, rasterized), (1, 3, 0));
    assert!(!exists(&s, a) && !exists(&s, b), "the objects are replaced");
    let rs = regions(&s, ids[0]);
    assert_eq!(rs.len(), 3);
    assert!(rs.iter().all(|r| r.opacity == 1.0 && r.has_default_transparency()), "regions are opaque");
    assert_regions_match(&s, &before, ids[0], 1, "50% rects");
    // Red alone over white is pink; blue over red over white is purple.
    let at = |p: Point| rs.iter().find(|r| outline(r).winding(p) != 0).map(shown).unwrap();
    assert_eq!(at(Point::new(30.0, 30.0)), [255, 128, 128]);
    // test-lint: allow all-unguarded a sampled color is a `[u8; 3]`, never empty
    assert!(at(Point::new(85.0, 85.0)).iter().zip([128, 64, 191]).all(|(x, y)| x.abs_diff(y) <= 1), "{:?}", at(Point::new(85.0, 85.0)));
    assert_eq!(s.doc().unwrap().selection.objects, vec![NodeId(ids[0])]);
}

#[test]
fn every_blend_mode_flattens_to_its_pixels() {
    let _settings = settings_lock();
    for mode in BlendMode::ALL {
        // Normal at full opacity is no transparency: nothing to flatten.
        for opacity in if mode == BlendMode::Normal { &[70][..] } else { &[100, 70][..] } {
            let mut s = session();
            let a = rect(&mut s, 10.0, 10.0, 100.0, 100.0, "#cc6633");
            let b = rect(&mut s, 60.0, 60.0, 100.0, 100.0, "#4d99e6");
            run(&mut s, "transparency.set", json!({"ids": [b], "blend": mode.label(), "opacity": opacity}));
            let before = picture(&s);
            let (ids, vector, _) = flatten(&mut s, json!({"ids": [a, b]}));
            assert_eq!(vector, 3, "{mode:?}");
            // The renderer rounds the blended source again before mixing it in by its opacity.
            assert_regions_match(&s, &before, ids[0], 2, &format!("{mode:?} at {opacity}%"));
            // The overlap is the reference formula's colour.
            let [r, g, b] = [0xcc, 0x66, 0x33].map(|v| v as f32 / 255.0);
            let src = [0x4d, 0x99, 0xe6].map(|v| v as f32 / 255.0);
            let want = vectorcraft_color::blend::composite(mode, [r, g, b, 1.0], [src[0], src[1], src[2], *opacity as f32 / 100.0]);
            let overlap = regions(&s, ids[0]).into_iter().find(|r| outline(r).winding(Point::new(85.0, 85.0)) != 0).unwrap();
            let got = shown(&overlap);
            assert!((0..3).all(|i| (want[i] * 255.0 - got[i] as f32).abs() <= 0.5 + 1e-3), "{mode:?} at {opacity}%: {got:?} vs {want:?}");
        }
    }
}

#[test]
fn groups_flatten_as_they_composite() {
    let _settings = settings_lock();
    type Setup = fn(&mut Session, u64, u64, u64);
    let cases: [(&str, Setup); 8] = [
        ("group with its own fill", |s, _, b, c| {
            run(s, "select.set", json!({"ids": [b, c]}));
            let g = run(s, "object.group", json!({}))["id"].clone();
            run(s, "appearance.addFill", json!({"ids": [g]}));
            run(s, "appearance.setItem", json!({"ids": [g], "index": 0, "color": "#ffff00", "opacity": 50, "blend": "Multiply"}));
        }),
        ("knockout shape", |s, _, b, c| {
            run(s, "transparency.set", json!({"ids": [b], "opacity": 50}));
            run(s, "transparency.set", json!({"ids": [c], "opacity": 40, "knockoutShape": true}));
            run(s, "select.set", json!({"ids": [b, c]}));
            run(s, "object.group", json!({}));
            run(s, "transparency.set", json!({"knockout": "on"}));
        }),
        ("knockout group", |s, _, b, c| {
            run(s, "transparency.set", json!({"ids": [b, c], "opacity": 50}));
            run(s, "select.set", json!({"ids": [b, c]}));
            run(s, "object.group", json!({}));
            run(s, "transparency.set", json!({"knockout": "on"}));
        }),
        ("non-isolated group with opacity", |s, _, b, c| {
            run(s, "transparency.set", json!({"ids": [c], "blend": "Multiply"}));
            run(s, "select.set", json!({"ids": [b, c]}));
            run(s, "object.group", json!({}));
            run(s, "transparency.set", json!({"opacity": 60}));
        }),
        ("isolated group", |s, _, b, c| {
            run(s, "transparency.set", json!({"ids": [c], "blend": "Difference"}));
            run(s, "select.set", json!({"ids": [b, c]}));
            run(s, "object.group", json!({}));
            run(s, "transparency.set", json!({"opacity": 80, "isolate": true}));
        }),
        ("blending group with blending content", |s, _, b, c| {
            run(s, "transparency.set", json!({"ids": [c], "blend": "Multiply"}));
            run(s, "select.set", json!({"ids": [b, c]}));
            run(s, "object.group", json!({}));
            run(s, "transparency.set", json!({"blend": "Screen", "opacity": 90}));
        }),
        ("non-isolated knockout group", |s, _, b, c| {
            run(s, "transparency.set", json!({"ids": [b], "opacity": 50}));
            run(s, "transparency.set", json!({"ids": [c], "blend": "Multiply", "opacity": 80}));
            run(s, "select.set", json!({"ids": [b, c]}));
            run(s, "object.group", json!({}));
            run(s, "transparency.set", json!({"knockout": "on"}));
        }),
        ("clip group", |s, _, b, c| {
            run(s, "transparency.set", json!({"ids": [b], "opacity": 50}));
            let e = run(s, "shape.ellipse", json!({"x": 40, "y": 40, "width": 120, "height": 120}))["id"].clone();
            run(s, "select.set", json!({"ids": [b, c, e]}));
            run(s, "object.clippingMask.make", json!({}));
        }),
    ];
    for (what, setup) in cases {
        let mut s = session();
        let a = rect(&mut s, 0.0, 80.0, 200.0, 40.0, "#33aa55");
        let b = rect(&mut s, 10.0, 10.0, 100.0, 100.0, "#e04020");
        let c = rect(&mut s, 60.0, 60.0, 100.0, 100.0, "#2060e0");
        setup(&mut s, a, b, c);
        let before = picture(&s);
        run(&mut s, "select.all", json!({}));
        let (ids, vector, rasterized) = flatten(&mut s, json!({}));
        assert!(ids.len() == 1 && vector >= 3 && rasterized == 0, "{what}: {ids:?} {vector} {rasterized}");
        assert_regions_match(&s, &before, ids[0], 2, what);
        assert!(changed(&before, &picture(&s)) < 0.02, "{what}: the look changed");
    }
}

/// A square under an opaque card leaves no outline in it: the card becomes the regions it becomes
/// without the square, and the page looks as before. Moved until it sticks out, the square shows.
#[test]
fn covered_art_does_not_divide_what_covers_it() {
    let _settings = settings_lock();
    for (under, vector) in [(None, 4), (Some(40.0), 4), (Some(10.0), 6)] {
        let mut s = session();
        rect(&mut s, 0.0, 0.0, 200.0, 200.0, "#fff5e8");
        if let Some(x) = under {
            rect(&mut s, x, 40.0, 20.0, 20.0, "#202020");
        }
        rect(&mut s, 20.0, 20.0, 100.0, 100.0, "#0c6b78");
        let glass = rect(&mut s, 90.0, 90.0, 80.0, 80.0, "#ff8000");
        run(&mut s, "transparency.set", json!({"ids": [glass], "opacity": 50}));
        let before = picture(&s);
        run(&mut s, "select.all", json!({}));
        let got = flatten(&mut s, json!({}));
        assert_eq!((got.1, got.2), (vector, 0), "square at {under:?}");
        assert!(changed(&before, &picture(&s)) < 0.005, "square at {under:?}: the look changed");
    }
}

#[test]
fn balance_trades_vector_regions_for_an_image() {
    let _settings = settings_lock();
    let setup = || {
        let mut s = session();
        let a = rect(&mut s, 10.0, 10.0, 100.0, 100.0, "#ff8000");
        let b = rect(&mut s, 60.0, 60.0, 100.0, 100.0, "#0080ff");
        run(&mut s, "transparency.set", json!({"ids": [b], "opacity": 50, "blend": "Multiply"}));
        (s, a, b)
    };
    let (mut s, a, b) = setup();
    assert_eq!(flatten(&mut s, json!({"ids": [a, b], "balance": 100})).1, 3);
    let (mut s, a, b) = setup();
    let before = picture(&s);
    let (ids, vector, rasterized) = flatten(&mut s, json!({"ids": [a, b], "balance": 0, "clipComplexRegions": true, "lineArtPpi": 144}));
    assert_eq!((vector, rasterized), (0, 1));
    let g = node(&s, ids[0]);
    let clip = &g.children().unwrap()[0];
    assert!(clip.clips(), "clipped to the regions");
    let NodeKind::Image(im) = &clip.children().unwrap()[1].kind else { panic!("an image") };
    assert!(im.width >= 300, "at the line art resolution: {}", im.width);
    assert!(changed(&before, &picture(&s)) < 0.02);
    // Unclipped, the image is a plain rectangle.
    let (mut s, a, b) = setup();
    let (ids, ..) = flatten(&mut s, json!({"ids": [a, b], "balance": 0, "clipComplexRegions": false}));
    assert!(matches!(node(&s, ids[0]).children().unwrap()[0].kind, NodeKind::Image(_)));
    assert!(changed(&before, &picture(&s)) < 0.02);
    // In between, a group splitting into more regions than the balance allows is rasterized.
    let (mut s, a, b) = setup();
    assert_eq!(flatten(&mut s, json!({"ids": [a, b], "balance": 5})).2, 1);
}

/// A conic gradient under a half-transparent object is rasterized; the flat areas stay vector.
#[test]
fn gradients_rasterize_and_flat_areas_stay_vector() {
    let _settings = settings_lock();
    for clip in [true, false] {
        let mut s = session();
        let g = rect(&mut s, 10.0, 10.0, 100.0, 100.0, "#000000");
        red_to_blue(&mut s, g, "conic");
        let t = rect(&mut s, 80.0, 80.0, 100.0, 100.0, "#20c040");
        run(&mut s, "transparency.set", json!({"ids": [t], "opacity": 50}));
        let before = picture(&s);
        let (ids, vector, rasterized) = flatten(&mut s, json!({"ids": [g, t], "preset": "high", "clipComplexRegions": clip}));
        assert_eq!(rasterized, 1, "clip {clip}");
        assert!(vector >= 1, "the green alone stays vector (clip {clip})");
        assert_regions_match(&s, &before, ids[0], 1, "gradient");
        assert!(changed(&before, &picture(&s)) < 0.02, "clip {clip}");
    }
}

/// A gradient whose stop opacity changes along it gets stops added until the colors over white
/// stay within a level of the art's; one whose colors change too often to follow with 256 stops
/// is rasterized.
#[test]
fn a_gradient_with_changing_opacity_gets_the_stops_it_needs() {
    let _settings = settings_lock();
    let mut s = session();
    let g = rect(&mut s, 10.0, 10.0, 180.0, 100.0, "#000000");
    let stops = json!([{"offset": 0, "color": "#ff0000"}, {"offset": 1, "color": "#0000ff", "opacity": 0}]);
    run(&mut s, "paint.setFill", json!({"ids": [g], "gradient": {"kind": "linear", "stops": stops}}));
    let before = picture(&s);
    let (ids, _, rasterized) = flatten(&mut s, json!({"ids": [g], "preset": "high"}));
    assert_eq!(rasterized, 0);
    let [grad] = &region_gradients(&s, ids[0])[..] else { panic!("one gradient region") };
    let n = grad.gradient.stops.len();
    assert!(n > 2 && n <= 256, "{n} stops");
    assert!(grad.gradient.stops.iter().all(|st| st.opacity >= 1.0), "opaque over white");
    assert!(changed(&before, &picture(&s)) < 0.005);
    // 200 stops that swap color and opacity at each: past 256 stops, it stays an image.
    let mut s = session();
    let g = rect(&mut s, 10.0, 10.0, 180.0, 100.0, "#000000");
    let stops: Vec<Value> = (0..200)
        .map(|k| json!({"offset": f64::from(k) / 199.0, "color": if k % 2 == 0 { "#ff0000" } else { "#0000ff" }, "opacity": if k % 2 == 0 { 100 } else { 0 }}))
        .collect();
    run(&mut s, "paint.setFill", json!({"ids": [g], "gradient": {"kind": "linear", "stops": stops}}));
    let (_, _, rasterized) = flatten(&mut s, json!({"ids": [g], "preset": "high"}));
    assert_eq!(rasterized, 1);
}

/// Over a gradient, art in a blend mode whose result bends sharply with the colors under it
/// (Difference, then Darken) leaves the gradient's regions rasterized; art in Multiply or Screen
/// composites smoothly, so its region becomes a gradient. Both keep their look.
#[test]
fn gradients_under_sharp_blend_modes_are_rasterized_and_under_multiply_stay_gradients() {
    let _settings = settings_lock();
    let setup = |modes: &[(&str, &str)]| {
        let mut s = session();
        let g = rect(&mut s, 10.0, 10.0, 180.0, 100.0, "#000000");
        let stops = json!([{"offset": 0, "color": "#000000"}, {"offset": 1, "color": "#ffffff"}]);
        run(&mut s, "paint.setFill", json!({"ids": [g], "gradient": {"kind": "linear", "stops": stops}}));
        let mut ids = vec![g];
        for (color, mode) in modes {
            let t = rect(&mut s, 10.0, 10.0, 180.0, 100.0, color);
            run(&mut s, "transparency.set", json!({"ids": [t], "blend": mode}));
            ids.push(t);
        }
        (s, ids)
    };
    let (mut s, ids) = setup(&[("#202020", "Difference"), ("#191919", "Darken")]);
    let before = picture(&s);
    let (_, vector, rasterized) = flatten(&mut s, json!({"ids": ids, "preset": "high"}));
    assert_eq!((vector, rasterized), (0, 1));
    assert!(changed(&before, &picture(&s)) < 0.02);
    for mode in ["Multiply", "Screen"] {
        let (mut s, ids) = setup(&[("#80c0ff", mode)]);
        let before = picture(&s);
        let (ids, vector, rasterized) = flatten(&mut s, json!({"ids": ids, "preset": "high"}));
        assert_eq!((vector, rasterized), (1, 0), "{mode}");
        assert_eq!(region_gradients(&s, ids[0]).len(), 1, "{mode}");
        assert!(changed(&before, &picture(&s)) < 0.005, "{mode}");
    }
}

#[test]
fn flattened_nearly_constant_gradients_keep_their_interior_color() {
    let _settings = settings_lock();
    let mut s = session();
    let g = rect(&mut s, 10.0, 10.0, 180.0, 100.0, "#ffffff");
    let stops = json!([{"offset": 0, "color": "#ffffff"}, {"offset": 1, "color": "#fbffff", "opacity": 20}]);
    run(&mut s, "paint.setFill", json!({"ids": [g], "gradient": {"kind": "linear", "stops": stops}}));
    let (ids, _, rasterized) = flatten(&mut s, json!({"ids": [g], "preset": "high"}));
    assert_eq!(rasterized, 0);
    let paints = region_gradients(&s, ids[0]);
    assert!(!paints.is_empty(), "the interior differs from the first stop by more than the flattening tolerance");
    let ramp = vectorcraft_color::gradient::Ramp::new(&paints[0].gradient, &Color::to_rgb);
    let got = ramp.at(0.5)[0];
    let want = 1.0 - (1.0 - (1.0 + 251.0 / 255.0) / 2.0) * 0.6;
    assert!((got - want).abs() <= 1.0 / 255.0, "red {got}, expected {want}");
}

#[test]
fn flattened_knockout_gradients_match_the_rendered_backdrop() {
    let _settings = settings_lock();
    let mut s = session();
    let blue = rect(&mut s, 10.0, 10.0, 180.0, 100.0, "#0000ff");
    let g = rect(&mut s, 10.0, 10.0, 180.0, 100.0, "#ff0000");
    let stops = json!([{"offset": 0, "color": "#ff0000"}, {"offset": 1, "color": "#ff0000", "opacity": 0}]);
    run(&mut s, "paint.setFill", json!({"ids": [g], "gradient": {"kind": "linear", "stops": stops}}));
    run(&mut s, "transparency.set", json!({"ids": [g], "blend": "Multiply"}));
    let group = run(&mut s, "object.group", json!({"ids": [g]}))["id"].as_u64().unwrap();
    run(&mut s, "transparency.set", json!({"ids": [group], "knockout": "on"}));
    let before = picture(&s);
    let (_, _, rasterized) = flatten(&mut s, json!({"ids": [blue, group], "preset": "high"}));
    assert_eq!(rasterized, 0);
    let after = picture(&s);
    for x in [55.0, 100.0, 145.0] {
        let p = Point::new(x, 60.0);
        let (want, got) = (pixel(&before, p), pixel(&after, p));
        let error = want.into_iter().zip(got).map(|(a, b)| a.abs_diff(b)).max().unwrap();
        assert!(error <= 3, "{p:?}: {got:?}, expected {want:?}");
    }
}

#[test]
fn flattened_gradients_ignore_disjoint_and_covered_sharp_blends() {
    let _settings = settings_lock();
    for covered in [false, true] {
        let mut s = session();
        let sharp = rect(&mut s, if covered { 10.0 } else { 130.0 }, 10.0, 60.0, 100.0, "#202020");
        run(&mut s, "transparency.set", json!({"ids": [sharp], "blend": "Difference"}));
        let g = rect(&mut s, 10.0, 10.0, 60.0, 100.0, "#ff0000");
        red_to_blue(&mut s, g, "linear");
        let group = run(&mut s, "object.group", json!({"ids": [sharp, g]}))["id"].as_u64().unwrap();
        run(&mut s, "transparency.set", json!({"ids": [group], "opacity": 50}));
        let before = picture(&s);
        let (ids, _, rasterized) = flatten(&mut s, json!({"ids": [group], "preset": "high"}));
        assert_eq!(rasterized, 0, "covered {covered}");
        assert!(!region_gradients(&s, ids[0]).is_empty(), "covered {covered}");
        assert!(changed(&before, &picture(&s)) < 0.005, "covered {covered}");
    }
}

/// Two linear gradient fills on a half-transparent object stay rasterized.
#[test]
fn two_gradient_fills_on_a_transparent_object_stay_rasterized() {
    let _settings = settings_lock();
    let mut s = session();
    let g = rect(&mut s, 10.0, 10.0, 100.0, 100.0, "#000000");
    red_to_blue(&mut s, g, "linear");
    run(&mut s, "appearance.addFill", json!({"ids": [g]}));
    run(&mut s, "transparency.set", json!({"ids": [g], "opacity": 50}));
    let (_, _, rasterized) = flatten(&mut s, json!({"ids": [g], "preset": "high"}));
    assert_eq!(rasterized, 1);
}

/// A gradient placed inside its rectangle, with two stops at each end: past each end of its vector
/// the rectangle keeps showing what it showed there.
#[test]
fn a_flattened_gradient_keeps_the_padding_past_its_hard_ends() {
    let _settings = settings_lock();
    let mut s = session();
    let g = rect(&mut s, 10.0, 10.0, 180.0, 100.0, "#000000");
    let stops = json!([
        {"offset": 0, "color": "#ffff00"},
        {"offset": 0, "color": "#ff0000"},
        {"offset": 1, "color": "#0000ff", "opacity": 50},
        {"offset": 1, "color": "#00ff00"}
    ]);
    run(&mut s, "paint.setFill", json!({"ids": [g], "gradient": {"kind": "linear", "stops": stops}}));
    run(&mut s, "paint.setGradientGeom", json!({"ids": [g], "start": [60, 50], "end": [140, 50]}));
    let before = picture(&s);
    let (_, _, rasterized) = flatten(&mut s, json!({"ids": [g], "preset": "high"}));
    assert_eq!(rasterized, 1, "hard endpoint padding stays in the image");
    let after = picture(&s);
    for (x, expected) in [(20.0, [255, 255, 0]), (180.0, [0, 255, 0])] {
        let at = Point::new(x, 60.0);
        let (a, b) = (pixel(&before, at), pixel(&after, at));
        assert_eq!(a, expected, "original hard-stop padding at x {x}");
        let off = [0, 1, 2].map(|c| a[c].abs_diff(b[c]));
        assert!(off[0] <= 2 && off[1] <= 2 && off[2] <= 2, "at x {x}: {a:?} before, {b:?} after");
    }
    assert!(changed(&before, &after) < 0.005);
}

/// In a CMYK document, a gradient under a half-transparent object becomes gradients of CMYK stops;
/// a black-only gradient stays black only.
#[test]
fn a_cmyk_document_s_flattened_gradient_has_cmyk_stops() {
    let _settings = settings_lock();
    let mut s = Session::new();
    run(&mut s, "file.new", json!({"width": 200, "height": 200, "colorMode": "cmyk"}));
    let g = rect(&mut s, 10.0, 10.0, 100.0, 100.0, "#000000");
    red_to_blue(&mut s, g, "linear");
    let t = rect(&mut s, 80.0, 80.0, 100.0, 100.0, "#20c040");
    run(&mut s, "transparency.set", json!({"ids": [t], "opacity": 50}));
    let before = picture(&s);
    let (ids, _, rasterized) = flatten(&mut s, json!({"ids": [g, t], "preset": "high"}));
    assert_eq!(rasterized, 0);
    let grads = region_gradients(&s, ids[0]);
    assert!(!grads.is_empty());
    assert!(grads.iter().flat_map(|g| &g.gradient.stops).all(|st| matches!(st.color, Color::Cmyk { .. })));
    assert!(changed(&before, &picture(&s)) < 0.01);
    // Black ink from 0% to 100% at half opacity: every stop is black ink alone, also around a
    // midpoint moved off center.
    for midpoint in [0.5, 0.25] {
        let mut s = Session::new();
        run(&mut s, "file.new", json!({"width": 200, "height": 200, "colorMode": "cmyk"}));
        let g = rect(&mut s, 10.0, 10.0, 100.0, 100.0, "#000000");
        let (white, black) = (json!({"c": 0, "m": 0, "y": 0, "k": 0}), json!({"c": 0, "m": 0, "y": 0, "k": 100}));
        let stops = json!([{"offset": 0, "midpoint": midpoint, "color": white}, {"offset": 1, "color": black}]);
        run(&mut s, "paint.setFill", json!({"ids": [g], "gradient": {"kind": "linear", "stops": stops}}));
        run(&mut s, "transparency.set", json!({"ids": [g], "opacity": 50}));
        let (ids, _, rasterized) = flatten(&mut s, json!({"ids": [g], "preset": "high"}));
        assert_eq!(rasterized, 0);
        let [grad] = &region_gradients(&s, ids[0])[..] else { panic!("one gradient region") };
        assert!(!grad.gradient.stops.is_empty());
        let (mut smallest, mut largest) = (f32::INFINITY, f32::NEG_INFINITY);
        for st in &grad.gradient.stops {
            let Color::Cmyk { c, m, y, k } = st.color else { panic!("a CMYK stop: {:?}", st.color) };
            assert!(c.max(m).max(y) < 1e-3 && k <= 0.5 + 1e-3, "midpoint {midpoint}: {:?}", st.color);
            smallest = smallest.min(k);
            largest = largest.max(k);
        }
        assert!(largest >= 0.45, "largest K: {largest}");
        assert!(smallest <= 0.05, "smallest K: {smallest}");
    }
}

/// A rasterized area is stored as a PNG written with fast compression: its zlib header (RFC 1950)
/// gives compression level 0, the fastest.
#[test]
fn rasterized_areas_are_png_with_fast_compression() {
    let _settings = settings_lock();
    let mut s = session();
    let g = rect(&mut s, 10.0, 10.0, 100.0, 100.0, "#000000");
    red_to_blue(&mut s, g, "conic");
    run(&mut s, "transparency.set", json!({"ids": [g], "opacity": 40}));
    let (ids, _, rasterized) = flatten(&mut s, json!({"ids": [g], "preset": "high"}));
    assert_eq!(rasterized, 1);
    let mut keys = vec![];
    node(&s, ids[0]).walk(&mut |c| {
        if let NodeKind::Image(im) = &c.kind {
            keys.push(im.key.clone());
        }
    });
    let [key] = &keys[..] else { panic!("one image: {keys:?}") };
    let png = &s.doc().unwrap().doc.images[key].bytes;
    assert!(png.starts_with(b"\x89PNG\r\n\x1a\n"), "a PNG");
    let mut at = 8;
    let level = loop {
        let (Some(len), Some(kind)) = (png.get(at..at + 4), png.get(at + 4..at + 8)) else { panic!("a PNG with image data") };
        if kind == b"IDAT" {
            break png[at + 9] >> 6;
        }
        at += 12 + u32::from_be_bytes(len.try_into().unwrap()) as usize;
    };
    assert_eq!(level, 0, "zlib FLEVEL of the stored PNG");
}

#[test]
fn a_long_rasterized_area_is_placed_whole() {
    let _settings = settings_lock();
    let mut s = session();
    // 5569 pt long: more than the renderer's 32,768 pixels a side at the 64 Mpx limit's scale.
    let g = rect(&mut s, 10.0, 10.0, 100.0, 5569.0, "#000000");
    red_to_blue(&mut s, g, "conic");
    run(&mut s, "transparency.set", json!({"ids": [g], "opacity": 40}));
    let (ids, _, rasterized) = flatten(&mut s, json!({"ids": [g], "lineArtPpi": 1200, "gradientPpi": 1200}));
    assert_eq!(rasterized, 1);
    let mut placed = vec![];
    node(&s, ids[0]).walk(&mut |c| {
        if let NodeKind::Image(im) = &c.kind {
            placed.push((im.height, im.xf.transform_rect_bbox(Rect::new(0.0, 0.0, f64::from(im.width), f64::from(im.height)))));
        }
    });
    let [(height, b)] = placed[..] else { panic!("one image: {placed:?}") };
    assert!(height <= vectorcraft_render::MAX_RASTER_SIDE, "{height} pixels");
    assert!(b.y0 <= 10.0 && b.y1 >= 5579.0, "the image covers the strip: {b:?}");
}

#[test]
fn flatten_says_when_an_image_could_not_be_decoded() {
    let _settings = settings_lock();
    let mut s = session();
    let cut = place_undecodable_png(&mut s).0;
    let t = rect(&mut s, 60.0, 60.0, 100.0, 100.0, "#20c040");
    run(&mut s, "transparency.set", json!({"ids": [t], "opacity": 50}));
    let r = run(&mut s, "object.flattenTransparency", json!({"ids": [cut, t]}));
    assert!(warns_undecoded(&r), "{r}");
    assert_eq!(r["rasterized"], 1, "the image area is still flattened: {r}");
}

#[test]
fn flatten_is_one_undo_step() {
    let _settings = settings_lock();
    let mut s = session();
    let a = rect(&mut s, 10.0, 10.0, 100.0, 100.0, "#ff0000");
    let b = rect(&mut s, 60.0, 60.0, 100.0, 100.0, "#0000ff");
    run(&mut s, "transparency.set", json!({"ids": [b], "opacity": 50}));
    let steps = s.doc().unwrap().history.undo.len();
    let doc = s.doc().unwrap().doc.clone();
    flatten(&mut s, json!({"ids": [a, b]}));
    assert_eq!(s.doc().unwrap().history.undo.len(), steps + 1);
    assert_eq!(s.doc().unwrap().history.undo.last().unwrap().label, "Flatten Transparency");
    run(&mut s, "edit.undo", json!({}));
    assert_eq!(s.doc().unwrap().doc.layers, doc.layers);
    run(&mut s, "edit.redo", json!({}));
    assert!(!exists(&s, a));
}

/// A blurred fill draws nothing while it is hidden: the see-through art over its object still
/// flattens to vector regions, and an object its blur would reach when shown is left alone.
#[test]
fn a_hidden_blurred_fill_is_not_rasterized_and_reaches_nothing() {
    let _settings = settings_lock();
    let mut s = session();
    let a = rect(&mut s, 10.0, 10.0, 60.0, 60.0, "#ff0000");
    let b = rect(&mut s, 40.0, 40.0, 60.0, 60.0, "#0000ff");
    run(&mut s, "transparency.set", json!({"ids": [b], "opacity": 50}));
    let near = rect(&mut s, 105.0, 10.0, 20.0, 20.0, "#00ff00");
    run(&mut s, "appearance.addFill", json!({"ids": [b]}));
    let row = node(&s, b).appearance.items.len() - 1;
    run(&mut s, "effect.apply", json!({"ids": [b], "item": row, "effect": "blur.gaussian", "params": {"radius": 10}}));
    run(&mut s, "appearance.setItem", json!({"ids": [b], "index": row, "visible": false}));
    let (_, vector, rasterized) = flatten(&mut s, json!({"ids": [a, b, near]}));
    assert_eq!((vector, rasterized), (3, 0));
    assert!(exists(&s, near), "the opaque object beside it stays");
}

#[test]
fn objects_without_transparency_stay_unless_outlined() {
    let _settings = settings_lock();
    let mut s = session();
    let a = rect(&mut s, 10.0, 10.0, 50.0, 50.0, "#ff0000");
    run(&mut s, "transparency.set", json!({"ids": [a], "opacity": 50}));
    let far = rect(&mut s, 120.0, 120.0, 50.0, 50.0, "#00ff00");
    run(&mut s, "paint.setStroke", json!({"color": "#000000", "ids": [far]}));
    let text = run(&mut s, "text.create", json!({"x": 10, "y": 150, "text": "Hi", "size": 24}))["id"].as_u64().unwrap();
    // Nothing transparent: nothing happens.
    let steps = s.doc().unwrap().history.undo.len();
    let (ids, vector, rasterized) = flatten(&mut s, json!({"ids": [far, text]}));
    assert_eq!((ids, vector, rasterized, s.doc().unwrap().history.undo.len()), (vec![far, text], 0, 0, steps));
    // The transparent rectangle is flattened; the others keep their ids.
    let (ids, vector, _) = flatten(&mut s, json!({"ids": [a, far, text]}));
    assert_eq!(vector, 1);
    assert!(exists(&s, far) && exists(&s, text) && !exists(&s, a) && ids.contains(&far) && ids.contains(&text));
    // On request, type and strokes are outlined too.
    let (ids, ..) = flatten(&mut s, json!({"ids": [far, text], "textToOutlines": true, "strokesToOutlines": true}));
    assert!(!exists(&s, far) && !exists(&s, text) && ids.len() == 2);
    for id in ids {
        node(&s, id).walk(&mut |c| {
            assert!(!matches!(c.kind, NodeKind::Text(_)), "type is outlined");
            assert!(c.appearance.stroke().is_none_or(|st| st.paint.is_none()), "strokes are outlined");
        });
    }
}

/// A row of opaque rectangles 1.5 pt apart (closer than twice the antialiasing margin), with a
/// see-through one touching each end: only the two next to a see-through one are flattened, and
/// the document looks the same.
#[test]
fn opaque_art_that_touches_only_opaque_art_stays() {
    let _settings = settings_lock();
    let mut s = session();
    let under = rect(&mut s, 0.0, 50.0, 10.0, 10.0, "#2060c0");
    run(&mut s, "transparency.set", json!({"ids": [under], "opacity": 50}));
    let row: Vec<u64> = (1..15).map(|i| rect(&mut s, 11.5 * f64::from(i), 50.0, 10.0, 10.0, "#e04010")).collect();
    let over = rect(&mut s, 11.5 * 15.0, 50.0, 10.0, 10.0, "#20a040");
    run(&mut s, "transparency.set", json!({"ids": [over], "opacity": 50, "blend": "Multiply"}));
    let before = picture(&s);
    run(&mut s, "select.all", json!({}));
    let (ids, vector, rasterized) = flatten(&mut s, json!({}));
    assert_eq!((vector, rasterized), (4, 0), "two groups of two regions each");
    let (ends, kept) = (row[0], row.last().copied().unwrap());
    assert!(!exists(&s, under) && !exists(&s, over) && !exists(&s, ends) && !exists(&s, kept));
    assert!(row[1..row.len() - 1].iter().all(|id| exists(&s, *id) && ids.contains(id)), "the rest of the row stays");
    assert_eq!(ids.len(), row.len() - 2 + 2);
    let diff = changed(&before, &picture(&s));
    assert!(diff == 0.0, "{:.2}% of the pixels changed", diff * 100.0);
}

/// Opaque art between a see-through object's group and the top of that group, painting over a
/// member, joins the group (along a chain too), so it still paints over it; opaque art under the
/// group stays.
#[test]
fn opaque_art_the_group_would_move_under_joins_it() {
    let _settings = settings_lock();
    let mut s = session();
    let d = rect(&mut s, 40.0, 80.0, 25.0, 40.0, "#f0d000");
    let a = rect(&mut s, 60.0, 50.0, 45.0, 40.0, "#e01010");
    let b = rect(&mut s, 20.0, 20.0, 45.0, 35.0, "#10a010");
    let c = rect(&mut s, 0.0, 0.0, 25.0, 25.0, "#1010e0");
    let t = rect(&mut s, 100.0, 50.0, 40.0, 40.0, "#000000");
    run(&mut s, "transparency.set", json!({"ids": [t], "opacity": 50}));
    let before = picture(&s);
    let (ids, ..) = flatten(&mut s, json!({"ids": [d, a, b, c, t]}));
    assert!(exists(&s, d) && ids.contains(&d), "the art under the group stays");
    assert!([a, b, c, t].iter().all(|id| !exists(&s, *id)), "the others are flattened together");
    // Where B paints over A, and C over B, they still do.
    for p in [Point::new(62.5, 52.5), Point::new(22.5, 22.5), Point::new(62.5, 85.5), Point::new(102.5, 70.5)] {
        assert_eq!(pixel(&picture(&s), p), pixel(&before, p), "at {p:?}");
    }
    assert!(changed(&before, &picture(&s)) == 0.0);
}

#[test]
fn outlined_type_keeps_its_underline() {
    let _settings = settings_lock();
    let mut s = session();
    let text = run(&mut s, "text.create", json!({"x": 10, "y": 150, "text": "Hi", "size": 24}))["id"].as_u64().unwrap();
    run(&mut s, "text.setFormat", json!({"ids": [text], "underline": true}));
    let (ids, ..) = flatten(&mut s, json!({"ids": [text], "textToOutlines": true}));
    // "Hi" has no ink below its baseline (y 150): the outlines reach the bar under it.
    let b = node(&s, ids[0]).geometric_bounds().unwrap();
    assert!(b.y1 > 151.0, "{b:?}");
}

/// Where two flattened areas meet inside a pixel, no paper shows through: an area painted first, a
/// flat color or the image of a conic gradient, reaches under the one painted over it. The art's
/// outer edges stay where they are.
#[test]
fn flattened_areas_that_meet_inside_a_pixel_show_no_paper() {
    let _settings = settings_lock();
    for (kind, clip) in [("solid", true), ("conic", true), ("conic", false)] {
        let what = format!("{kind}, clip {clip}");
        let mut s = session();
        let left = rect(&mut s, 20.0, 20.0, 80.5, 160.0, "#0000ff");
        if kind == "conic" {
            red_to_blue(&mut s, left, "conic");
        }
        let right = rect(&mut s, 100.5, 20.0, 79.5, 160.0, "#ff0000");
        run(&mut s, "transparency.set", json!({"ids": [left, right], "opacity": 50}));
        let (ids, vector, rasterized) = flatten(&mut s, json!({"ids": [left, right], "preset": "high", "clipComplexRegions": clip}));
        assert_eq!((ids.len() as u64, vector + rasterized, rasterized), (1, 2, u64::from(kind == "conic")), "{what}");
        let after = picture(&s);
        // Red, blue and every mix of them have half of the paper's green at half opacity. Paper
        // showing in the shared pixels would add to it.
        for y in 30..170 {
            let [_, green, _] = pixel(&after, Point::new(100.5, f64::from(y) + 0.5));
            assert!(green.abs_diff(128) <= 4, "{what}: green {green} on the shared edge at row {y}");
        }
        for (x, y) in [(18.5, 100.5), (181.5, 100.5), (100.5, 18.5), (100.5, 181.5)] {
            assert_eq!(pixel(&after, Point::new(x, y)), [255, 255, 255], "{what}: outside at {x}, {y}");
        }
    }
}

/// A see-through picture flattened at its own resolution keeps its pixels, also where its image
/// reaches under opaque art to its left or above it.
#[test]
fn a_flattened_picture_beside_opaque_art_keeps_its_pixels() {
    let _settings = settings_lock();
    // A checkerboard at 150 ppi, partly under the opaque art, which ends at 40 pt.
    let board = image::RgbImage::from_fn(40, 40, |x, y| image::Rgb([if (x + y) % 2 == 0 { 255 } else { 0 }; 3]));
    let mut png = std::io::Cursor::new(vec![]);
    board.write_to(&mut png, image::ImageFormat::Png).unwrap();
    let (at, px, end) = (35.2, 0.48, 40.0);
    let size = 40.0 * px;
    for ((w, h), clip) in [(end, 100.0), (100.0, end)].into_iter().flat_map(|cover| [(cover, false), (cover, true)]) {
        let what = format!("beside {w} by {h}, clip {clip}");
        let mut s = session();
        let data = vectorcraft_format::base64_encode(png.get_ref());
        let placed = run(&mut s, "file.place", json!({"name": "board.png", "dataBase64": data, "rect": [at, at, size, size]}));
        let picture = placed["ids"][0].as_u64().unwrap();
        run(&mut s, "transparency.set", json!({"ids": [picture], "opacity": 50}));
        let cover = rect(&mut s, 0.0, 0.0, w, h, "#2060c0");
        let options = json!({"ids": [picture, cover], "lineArtPpi": 150, "gradientPpi": 150, "clipComplexRegions": clip});
        let (ids, vector, rasterized) = flatten(&mut s, options);
        assert_eq!((ids.len(), vector, rasterized), (1, 1, 1), "{what}");
        let mut images = vec![];
        node(&s, ids[0]).walk(&mut |c| {
            if let NodeKind::Image(im) = &c.kind {
                images.push((im.key.clone(), im.xf));
            }
        });
        let [(key, xf)] = &images[..] else { panic!("{what}: one image: {images:?}") };
        let img = image::load_from_memory(&s.doc().unwrap().doc.images[key].bytes).unwrap().to_rgb8();
        // At half opacity over white, black and white squares are 127 or 128 apart. The pixels on
        // the edges of the picture and of the opaque art are left out.
        let inside = Rect::new(end + px, end + px, at + size - px, at + size - px);
        let shown = |x: u32, y: u32| inside.contains(*xf * Point::new(f64::from(x) + 0.5, f64::from(y) + 0.5)).then(|| img.get_pixel(x, y).0[0]);
        let pairs = (0..img.height()).flat_map(|y| (1..img.width()).map(move |x| (x, y)));
        let steps: Vec<u8> = pairs.filter_map(|(x, y)| Some(shown(x - 1, y)?.abs_diff(shown(x, y)?))).collect();
        assert!(steps.len() > 500, "{what}: {} pairs", steps.len());
        assert!(steps.iter().all(|step| *step >= 120), "{what}: {:?}", steps.iter().min());
    }
}

/// Flattening transparent type that runs over several lines gives a group per line, each holding
/// that line's regions (#5252).
#[test]
fn flattening_multiline_transparent_text_gives_one_group_per_line() {
    let _settings = settings_lock();
    let mut s = session();
    let text =
        run(&mut s, "text.create", json!({"x": 10, "y": 40, "text": "First line\nSecond line\nThird line", "size": 24}))["id"].as_u64().unwrap();
    run(&mut s, "transparency.set", json!({"ids": [text], "opacity": 50}));
    let NodeKind::Text(t) = &node(&s, text).kind else { panic!("type") };
    let layout = vectorcraft_text::layout(vectorcraft_text::FontDb::global(), t);
    let baselines: Vec<f64> = layout.baselines().iter().map(|(a, _)| (t.xf * *a).y).collect();
    assert_eq!(baselines.len(), 3, "{baselines:?}");
    let before = picture(&s);
    let (ids, vector, _) = flatten(&mut s, json!({"ids": [text]}));
    assert_eq!(ids.len(), 1);
    assert!(vector > 0);
    let g = node(&s, ids[0]);
    let lines: Vec<&std::sync::Arc<Node>> = g.children().unwrap().iter().filter(|c| matches!(c.kind, NodeKind::Group { .. })).collect();
    assert_eq!(lines.len(), 3, "expected one group per line, got {} children", g.children().unwrap().len());
    for (line, y) in lines.iter().zip(&baselines) {
        let b = line.geometric_bounds().unwrap();
        assert!(b.y0 > y - 24.0 && b.y1 < y + 10.0, "line at baseline {y} has bounds {b:?}");
        assert_regions_match(&s, &before, line.id.0, 2, "line");
    }
}

#[test]
fn outlined_type_keeps_its_gradient_on_the_outlines_its_transform_effect_moves() {
    let _settings = settings_lock();
    // "IIII" at 80 pt with its baseline at (x, y), its characters filled with a red-to-blue gradient
    // that runs left to right, with a Transform effect of `params` if any.
    let typed = |x: f64, y: f64, params: Option<Value>| {
        let mut s = session();
        let t = run(&mut s, "text.create", json!({"x": x, "y": y, "text": "IIII", "size": 80}))["id"].as_u64().unwrap();
        let stops = json!([{"offset": 0, "color": "#ff0000"}, {"offset": 1, "color": "#0000ff"}]);
        run(&mut s, "paint.setFill", json!({"ids": [t], "gradient": {"kind": "linear", "stops": stops}}));
        if let Some(params) = params {
            run(&mut s, "effect.apply", json!({"effect": "distort.transform", "params": params, "ids": [t], "item": null}));
        }
        (s, t)
    };
    let mut diffs = vec![];
    // The effect moves the type 30 pt right (along the gradient) or 20 pt down (across it). Type
    // laid out at the moved baseline is the reference.
    for (dx, dy) in [(30.0, 0.0), (0.0, 20.0)] {
        let reference = picture(&typed(10.0 + dx, 150.0 + dy, None).0);
        let (mut s, t) = typed(10.0, 150.0, Some(json!({"moveH": dx, "moveV": dy})));
        flatten(&mut s, json!({"ids": [t], "textToOutlines": true}));
        diffs.push(changed(&picture(&s), &reference));
        // The outlines draw the same after the document is saved and opened again.
        let back = vectorcraft_format::load(&vectorcraft_format::save(&s.doc().unwrap().doc, false)).unwrap();
        diffs.push(changed(&Renderer::new().render_region(&back, Rect::new(0.0, 0.0, 200.0, 200.0), 1.0, true), &reference));
    }
    assert!(diffs.iter().all(|&d| d < 0.0002), "shares of the pixels that changed: {diffs:?}");
}

/// Random in a Transform effect takes its seed from the object's id. Each of [`random_transforms`]'
/// objects at 50% opacity draws as the canvas drew it with its geometry effects baked, as Flatten
/// Transparency bakes them first, and after Flatten Transparency, within the seams between its
/// regions (the same objects without Random change 1.4% to 2.3% of the pixels).
#[test]
fn flattened_art_keeps_the_random_transforms_the_canvas_drew() {
    let _settings = settings_lock();
    let mut diffs = vec![];
    for case in RANDOM_CASES {
        let mut s = session();
        let id = random_transforms(&mut s, case);
        run(&mut s, "transparency.set", json!({"ids": [id.0], "opacity": 50}));
        let before = picture(&s);
        let baked = vectorcraft_render::effects::bake_document(&s.doc().unwrap().doc).unwrap();
        let baked = Renderer::new().render_region(&baked, Rect::new(0.0, 0.0, 200.0, 200.0), 1.0, true);
        flatten(&mut s, json!({"ids": [id.0]}));
        diffs.push((case, changed(&before, &baked), changed(&before, &picture(&s))));
    }
    assert_eq!(diffs.len(), 5);
    assert!(diffs.iter().all(|&(_, baked, flat)| baked == 0.0 && flat < 0.03), "shares of the pixels that changed: {diffs:?}");
}

#[test]
fn preserve_alpha_composites_over_nothing() {
    let _settings = settings_lock();
    let mut s = session();
    let a = rect(&mut s, 10.0, 10.0, 100.0, 100.0, "#ff0000");
    run(&mut s, "transparency.set", json!({"ids": [a], "opacity": 50}));
    let before = picture(&s);
    let (ids, ..) = flatten(&mut s, json!({"ids": [a], "preserveAlpha": true}));
    let r = &regions(&s, ids[0])[0];
    assert_eq!((r.opacity, r.appearance.fill_paint()), (0.5, Paint::solid(Color::rgb(1.0, 0.0, 0.0))));
    assert_regions_match(&s, &before, ids[0], 1, "preserve alpha");
    // Over white by default: opaque pink.
    run(&mut s, "edit.undo", json!({}));
    let (ids, ..) = flatten(&mut s, json!({"ids": [a]}));
    let r = &regions(&s, ids[0])[0];
    assert_eq!((r.opacity, shown(r)), (1.0, [255, 128, 128]));
}

/// With Preserve Alpha a half-transparent gradient keeps its colors and gets stops at half
/// opacity; over white its stops are opaque and lighter.
#[test]
fn preserve_alpha_keeps_a_gradient_s_alpha_in_its_stops() {
    let _settings = settings_lock();
    let mut s = session();
    let g = rect(&mut s, 10.0, 10.0, 100.0, 100.0, "#000000");
    red_to_blue(&mut s, g, "linear");
    run(&mut s, "transparency.set", json!({"ids": [g], "opacity": 50}));
    let (ids, _, rasterized) = flatten(&mut s, json!({"ids": [g], "preserveAlpha": true}));
    assert_eq!(rasterized, 0);
    let stops_near = |s: &Session, id: u64, want: [([f32; 3], f32); 2]| {
        let [grad] = &region_gradients(s, id)[..] else { panic!("one gradient region") };
        let got: Vec<([f32; 3], f32)> = grad.gradient.stops.iter().map(|st| (st.color.to_rgb(), st.opacity)).collect();
        let near = |(c, a): &([f32; 3], f32), (d, b): &([f32; 3], f32)| (a - b).abs() < 1e-3 && c.iter().zip(d).all(|(x, y)| (x - y).abs() < 1e-3);
        assert!(got.len() == 2 && got.iter().zip(&want).all(|(g, w)| near(g, w)), "{got:?}");
    };
    stops_near(&s, ids[0], [([1.0, 0.0, 0.0], 0.5), ([0.0, 0.0, 1.0], 0.5)]);
    run(&mut s, "edit.undo", json!({}));
    let (ids, ..) = flatten(&mut s, json!({"ids": [g]}));
    stops_near(&s, ids[0], [([1.0, 0.5, 0.5], 1.0), ([0.5, 0.5, 1.0], 1.0)]);
}

#[test]
fn single_paints_keep_their_colour_and_overprint() {
    let _settings = settings_lock();
    let mut s = session();
    let a = rect(&mut s, 10.0, 10.0, 100.0, 100.0, "#000000");
    run(&mut s, "paint.setFill", json!({"ids": [a], "color": {"c": 0, "m": 100, "y": 50, "k": 0}}));
    run(&mut s, "object.setOverprint", json!({"ids": [a], "fill": true}));
    let b = rect(&mut s, 60.0, 60.0, 100.0, 100.0, "#0000ff");
    run(&mut s, "transparency.set", json!({"ids": [b], "opacity": 50}));
    let cmyk_region = |s: &Session, ids: &[u64]| regions(s, ids[0]).into_iter().find(|r| outline(r).winding(Point::new(30.0, 30.0)) != 0).unwrap();
    let (ids, ..) = flatten(&mut s, json!({"ids": [a, b]}));
    let r = cmyk_region(&s, &ids);
    let AppearanceItem::Fill(f) = &r.appearance.items[0] else { panic!() };
    assert!(matches!(f.paint.color(), Some(Color::Cmyk { .. })) && f.overprint, "{:?}", f);
    run(&mut s, "edit.undo", json!({}));
    let (ids, ..) = flatten(&mut s, json!({"ids": [a, b], "preserveOverprints": false}));
    let r = cmyk_region(&s, &ids);
    let AppearanceItem::Fill(f) = &r.appearance.items[0] else { panic!() };
    assert!(matches!(f.paint.color(), Some(Color::Rgb { .. })) && !f.overprint);
}

#[test]
fn options_come_from_presets_and_params() {
    let _settings = settings_lock();
    use crate::cmd::FlattenOptions;
    let high = FlattenOptions::preset("High Resolution").unwrap();
    assert_eq!((high.balance, high.line_art_ppi, high.clip_complex_regions), (100.0, 1200.0, true));
    assert_eq!(FlattenOptions::default(), FlattenOptions::preset("medium").unwrap());
    assert_ne!(FlattenOptions::preset("low"), FlattenOptions::preset("medium"));
    let o = FlattenOptions::from_params(&json!({"preset": "low", "balance": 40, "options": {"antiAlias": false}})).unwrap();
    assert_eq!((o.balance, o.gradient_ppi, o.anti_alias), (40.0, 150.0, false));
    for bad in [json!({"preset": "ultra"}), json!({"balance": 120}), json!({"lineArtPpi": 0}), json!({"balance": "lots"})] {
        assert!(FlattenOptions::from_params(&bad).is_err(), "{bad}");
    }
    let mut s = session();
    let a = rect(&mut s, 10.0, 10.0, 50.0, 50.0, "#ff0000");
    run(&mut s, "transparency.set", json!({"ids": [a], "opacity": 50}));
    assert!(s.execute("object.flattenTransparency", &json!({"ids": [a], "balance": -1})).is_err());
    run(&mut s, "select.none", json!({}));
    assert!(s.execute("object.flattenTransparency", &json!({})).is_err(), "nothing to flatten");
    let r = run(&mut s, "object.flattenTransparency", json!({"ids": [a], "preset": "high"}));
    assert_eq!(r["options"]["lineArtPpi"], 1200.0);
}

#[test]
fn a_mixed_scene_looks_the_same_flattened() {
    let _settings = settings_lock();
    for preset in FlattenPresets::ALL {
        let mut s = session();
        rect(&mut s, 0.0, 0.0, 200.0, 200.0, "#ffcc00");
        let r = rect(&mut s, 30.0, 30.0, 80.0, 80.0, "#3355cc");
        run(&mut s, "paint.setStroke", json!({"color": "#000000", "ids": [r]}));
        run(&mut s, "stroke.set", json!({"weight": 8, "ids": [r]}));
        run(&mut s, "transparency.set", json!({"ids": [r], "opacity": 60}));
        let t = run(&mut s, "text.create", json!({"x": 40, "y": 170, "text": "Hi", "size": 48, "color": "#e01010"}))["id"].clone();
        run(&mut s, "transparency.set", json!({"ids": [t], "opacity": 70, "blend": "Multiply"}));
        let e = run(&mut s, "shape.ellipse", json!({"x": 120, "y": 40, "width": 60, "height": 60}))["id"].clone();
        run(&mut s, "paint.setFill", json!({"color": "#20a040", "ids": [e]}));
        run(&mut s, "effect.apply", json!({"effect": "stylize.dropShadow", "ids": [e]}));
        let m = rect(&mut s, 130.0, 130.0, 40.0, 40.0, "#8040c0");
        run(&mut s, "transparency.set", json!({"ids": [m], "opacity": 50}));
        run(&mut s, "select.set", json!({"ids": [m]}));
        let sym = run(&mut s, "symbol.new", json!({"name": "Half"}))["id"].as_u64().unwrap();
        assert!(matches!(node(&s, sym).kind, NodeKind::SymbolInstance { .. }));
        let before = picture(&s);
        run(&mut s, "select.all", json!({}));
        let (ids, vector, rasterized) = flatten(&mut s, json!({"preset": preset, "lineArtPpi": 216, "gradientPpi": 144}));
        assert!(ids.len() == 1 && rasterized == 1, "{preset}: the shadow is rasterized ({ids:?}, {rasterized})");
        assert!(preset == "low" || vector > 4, "{preset}: {vector} regions");
        let mut kinds = vec![];
        node(&s, ids[0]).walk(&mut |c| kinds.push(c.kind_label()));
        assert!(!kinds.iter().any(|k| ["Type", "Symbol"].contains(k)), "{preset}: {kinds:?}");
        let diff = changed(&before, &picture(&s));
        assert!(diff < 0.03, "{preset}: {:.1}% of the pixels changed", diff * 100.0);
    }
}

struct FlattenPresets;
impl FlattenPresets {
    const ALL: [&'static str; 3] = crate::cmd::FlattenOptions::PRESETS;
}

#[test]
fn opacity_masks_are_rasterized_with_their_look() {
    let _settings = settings_lock();
    let mut s = session();
    rect(&mut s, 0.0, 0.0, 200.0, 200.0, "#ffffff");
    let a = rect(&mut s, 20.0, 20.0, 160.0, 160.0, "#d02060");
    let m = rect(&mut s, 40.0, 40.0, 120.0, 120.0, "#000000");
    run(
        &mut s,
        "paint.setFill",
        json!({"ids": [m], "gradient": {"kind": "linear", "stops": [{"offset": 0, "color": "#ffffff"}, {"offset": 1, "color": "#000000"}]}}),
    );
    run(&mut s, "transparency.makeOpacityMask", json!({"ids": [a, m]}));
    assert!(node(&s, a).extras().mask.is_some());
    let before = picture(&s);
    run(&mut s, "select.all", json!({}));
    let (ids, _, rasterized) = flatten(&mut s, json!({"lineArtPpi": 144}));
    assert_eq!((ids.len(), rasterized), (1, 1));
    let mut masks = 0;
    node(&s, ids[0]).walk(&mut |c| masks += c.extras().mask.is_some() as usize);
    assert_eq!(masks, 0, "no transparency is left");
    assert!(changed(&before, &picture(&s)) < 0.02);
}

/// The ids of what layer `id` holds, bottom first.
fn held(s: &Session, id: u64) -> Vec<u64> {
    node(s, id).children().unwrap().iter().map(|c| c.id.0).collect()
}

/// A layer with its own opacity, blend mode, opacity mask or clipping mask becomes flat art that
/// looks the same in the layer, which is left without them. One undo brings all of it back.
#[test]
fn a_layer_flattens_with_its_own_transparency() {
    let _settings = settings_lock();
    for kind in ["opacity", "blend", "mask", "clip", "sublayer"] {
        let mut s = session();
        let mut layer = s.doc().unwrap().doc.layers[0].id.0;
        if kind == "sublayer" {
            layer = run(&mut s, "layer.newSublayer", json!({"parent": layer}))["id"].as_u64().unwrap();
        }
        let red = rect(&mut s, 20.0, 20.0, 80.0, 80.0, "#ff0000");
        let green = rect(&mut s, 60.0, 60.0, 80.0, 80.0, "#20a040");
        match kind {
            "blend" => drop(run(&mut s, "transparency.set", json!({"ids": [layer], "blend": "Multiply"}))),
            "mask" => {
                let white = rect(&mut s, 40.0, 40.0, 80.0, 80.0, "#ffffff");
                run(&mut s, "transparency.makeOpacityMask", json!({"ids": [green, white]}));
                s.edit("Mask the layer", |d, _| {
                    let mask = d.node_mut(NodeId(green)).unwrap().extras_mut().mask.take();
                    assert!(mask.is_some());
                    d.node_mut(NodeId(layer)).unwrap().extras_mut().mask = mask;
                    Ok(())
                })
                .unwrap();
            }
            _ => drop(run(&mut s, "transparency.set", json!({"ids": [layer], "opacity": 50}))),
        }
        if kind == "clip" {
            rect(&mut s, 40.0, 40.0, 80.0, 80.0, "#000000");
            run(&mut s, "layer.clippingMask.toggle", json!({"id": layer}));
        }
        assert!(node(&s, layer).shows_own_transparency(), "{kind}");
        let (before, doc) = (picture(&s), s.doc().unwrap().doc.clone());
        let steps = s.doc().unwrap().history.undo.len();

        let (ids, vector, rasterized) = flatten(&mut s, json!({"ids": [layer], "preset": "high"}));
        assert_eq!((ids.len(), rasterized), (1, u64::from(kind == "mask")), "{kind}");
        assert!(vector > 0 || kind == "mask", "{kind}");
        assert_eq!(held(&s, layer), ids, "{kind}: the flat art is in the layer");
        assert!(!exists(&s, red) && !exists(&s, green), "{kind}");
        let left = node(&s, layer);
        assert!(!left.shows_own_transparency() && !left.clips(), "{kind}: the layer has no transparency or clipping mask");
        // Points inside the red, the green and the page, 10 pt from any edge.
        let after = picture(&s);
        for (x, y) in [(50.0, 50.0), (80.0, 80.0), (110.0, 110.0), (30.0, 30.0), (130.0, 130.0), (160.0, 160.0)] {
            let (want, got) = (pixel(&before, Point::new(x, y)), pixel(&after, Point::new(x, y)));
            for (a, b) in want.into_iter().zip(got) {
                assert!(a.abs_diff(b) <= 2, "{kind}: at {x}, {y} the art showed {want:?}, now {got:?}");
            }
        }
        // The edges in the image of a masked layer are resampled.
        assert!(kind == "mask" || changed(&before, &after) < 0.01, "{kind}: the picture changed");

        assert_eq!(s.doc().unwrap().history.undo.len(), steps + 1, "{kind}");
        run(&mut s, "edit.undo", json!({}));
        assert_eq!(s.doc().unwrap().doc.layers, doc.layers, "{kind}");
    }
}

/// Without `ids`, a layer targeted in the Layers panel flattens with its own opacity, also with a
/// path made into a guide in it that Lock Guides keeps out of the selection. The same
/// objects selected on their own leave the layer's opacity as it is.
#[test]
fn a_targeted_layer_flattens_with_its_own_opacity() {
    let _settings = settings_lock();
    for targeted in [true, false] {
        let mut s = session();
        let layer = s.doc().unwrap().doc.layers[0].id.0;
        let guide = rect(&mut s, 120.0, 120.0, 40.0, 40.0, "#0000ff");
        run(&mut s, "select.set", json!({"ids": [guide]}));
        run(&mut s, "view.guides.make", json!({}));
        run(&mut s, "view.guides.lock", json!({"locked": true}));
        let red = rect(&mut s, 20.0, 20.0, 80.0, 80.0, "#ff0000");
        run(&mut s, "transparency.set", json!({"ids": [layer], "opacity": 50}));
        if targeted {
            run(&mut s, "layer.target", json!({"id": layer}));
        } else {
            run(&mut s, "select.set", json!({"ids": [red]}));
        }
        flatten(&mut s, json!({}));
        assert_eq!(node(&s, layer).opacity, if targeted { 1.0 } else { 0.5 }, "targeted: {targeted}");
        assert_eq!(exists(&s, red), !targeted, "targeted: {targeted}");
    }
}

/// Hidden objects of a flattened layer and its sublayers stay, in a hidden sublayer that shows them
/// with the layer's opacity and clipping mask, and guides stay in the layer.
#[test]
fn a_flattened_layer_keeps_its_hidden_objects_and_guides() {
    let _settings = settings_lock();
    for clip in [false, true] {
        let mut s = session();
        let layer = s.doc().unwrap().doc.layers[0].id.0;
        let red = rect(&mut s, 20.0, 20.0, 60.0, 60.0, "#ff0000");
        let near = rect(&mut s, 120.0, 20.0, 60.0, 60.0, "#0000ff");
        let sublayer = run(&mut s, "layer.newSublayer", json!({"parent": layer}))["id"].as_u64().unwrap();
        run(&mut s, "layer.setCurrent", json!({"id": sublayer}));
        let green = rect(&mut s, 20.0, 120.0, 60.0, 60.0, "#20a040");
        let deep = rect(&mut s, 120.0, 120.0, 60.0, 60.0, "#ffcc00");
        if clip {
            run(&mut s, "layer.setCurrent", json!({"id": layer}));
            let path = rect(&mut s, 40.0, 40.0, 120.0, 120.0, "#000000");
            s.edit("Rule", |d, _| {
                if let NodeKind::Path { rule, .. } = &mut d.node_mut(NodeId(path)).unwrap().kind {
                    *rule = craft_geom::FillRule::EvenOdd;
                }
                Ok(())
            })
            .unwrap();
            run(&mut s, "layer.clippingMask.toggle", json!({"id": layer}));
        }
        run(&mut s, "layer.setCurrent", json!({"id": layer}));
        let path_guide = rect(&mut s, 250.0, 20.0, 20.0, 20.0, "#000000");
        run(&mut s, "select.set", json!({"ids": [path_guide]}));
        run(&mut s, "view.guides.make", json!({}));
        assert!(node(&s, path_guide).is_guide());
        let guide = s
            .edit("Guide", |d, _| {
                Ok(d.add_ruler_guide(&vectorcraft_doc::Guide { layer: Some(NodeId(sublayer)), ..vectorcraft_doc::Guide::new(true, 100.0) }).0)
            })
            .unwrap();
        run(&mut s, "transparency.set", json!({"ids": [layer], "opacity": 50}));
        let all_shown = picture(&s);
        run(&mut s, "layer.setProps", json!({"ids": [near, deep], "visible": false}));
        run(&mut s, "layer.setCurrent", json!({"id": sublayer}));
        let before = picture(&s);

        let (ids, _, _) = flatten(&mut s, json!({"ids": [layer], "preset": "high"}));
        assert_eq!(s.doc().unwrap().current_layer(), Some(NodeId(layer)), "clip {clip}");
        assert!(!exists(&s, red) && !exists(&s, green) && !exists(&s, sublayer), "clip {clip}");
        assert_eq!(node(&s, layer).opacity, 1.0, "clip {clip}");
        let inside = held(&s, layer);
        assert_eq!(inside.len(), 4, "clip {clip}: the flat art, the hidden sublayer and the guides, the ruler guide last");
        assert_eq!((inside[0], inside[2], inside[3]), (ids[0], path_guide, guide), "clip {clip}");
        let kept = node(&s, inside[1]);
        assert_eq!((kept.is_layer(), kept.visible, kept.opacity, kept.clips()), (true, false, 0.5, clip), "clip {clip}");
        if clip {
            let path = kept.clipping_path().unwrap();
            assert!(path.is_clipping_path());
            assert!(matches!(path.kind, NodeKind::Path { rule: craft_geom::FillRule::EvenOdd, .. }), "the fill rule of the clipping path");
        }
        for id in [near, deep] {
            assert!(!node(&s, id).visible, "clip {clip}");
            let around = s.doc().unwrap().doc.ancestry(NodeId(id)).unwrap();
            assert!(around.contains(&kept.id), "clip {clip}");
        }
        assert!(changed(&before, &picture(&s)) < 0.01, "clip {clip}: the picture changed");

        run(&mut s, "layer.setProps", json!({"ids": [kept.id.0, near, deep], "visible": true}));
        assert!(changed(&all_shown, &picture(&s)) < 0.01, "clip {clip}: the hidden objects lost the layer's look");
    }
}

/// Hidden objects and guides in the visible groups of a flattened layer stay too: a hidden object in
/// a copy of its group in the hidden sublayer, clipped as its group clips, and a guide in the layer.
#[test]
fn a_flattened_layer_keeps_the_hidden_objects_in_its_groups() {
    let _settings = settings_lock();
    for clip in [false, true] {
        let mut s = session();
        let layer = s.doc().unwrap().doc.layers[0].id.0;
        let red = rect(&mut s, 20.0, 20.0, 100.0, 160.0, "#ff0000");
        let blue = rect(&mut s, 20.0, 20.0, 60.0, 60.0, "#0000ff");
        let green = rect(&mut s, 20.0, 120.0, 160.0, 60.0, "#20a040");
        let guide = rect(&mut s, 150.0, 20.0, 20.0, 20.0, "#000000");
        run(&mut s, "select.set", json!({"ids": [red, blue, green, guide]}));
        run(&mut s, "object.group", json!({}));
        let group = s.doc().unwrap().doc.parent_of(NodeId(red)).unwrap();
        s.edit("Group", |d, _| {
            if let NodeKind::Path { guide, .. } = &mut d.node_mut(NodeId(guide)).unwrap().kind {
                *guide = true;
            }
            d.node_mut(group).unwrap().set_clips(clip);
            d.node_mut(NodeId(red)).unwrap().set_clipping_path(clip);
            Ok(())
        })
        .unwrap();
        run(&mut s, "transparency.set", json!({"ids": [layer], "opacity": 50}));
        run(&mut s, "layer.setProps", json!({"ids": [green], "visible": false}));
        let before = picture(&s);

        let (ids, _, _) = flatten(&mut s, json!({"ids": [layer], "preset": "high"}));
        assert!(exists(&s, green), "clip {clip}: the hidden object is kept");
        assert!(!node(&s, green).visible && !exists(&s, blue) && !exists(&s, group.0), "clip {clip}");
        let inside = held(&s, layer);
        assert_eq!((inside.len(), inside[0], inside[2]), (3, ids[0], guide), "clip {clip}: the flat art, the hidden sublayer and the guide");
        let copy = s.doc().unwrap().doc.parent_of(NodeId(green)).unwrap();
        assert_eq!(s.doc().unwrap().doc.parent_of(copy), Some(NodeId(inside[1])), "clip {clip}: a copy of the group in the hidden sublayer");
        assert_eq!((node(&s, inside[1]).visible, node(&s, inside[1]).opacity, node(&s, copy.0).clips()), (false, 0.5, clip), "clip {clip}");
        assert!(changed(&before, &picture(&s)) < 0.01, "clip {clip}: the picture changed");

        // The object shows at 50% opacity again, over the flat art and the page, inside the clip.
        run(&mut s, "layer.setProps", json!({"ids": [inside[1], green], "visible": true}));
        let after = picture(&s);
        let page = pixel(&after, Point::new(150.0, 150.0));
        assert_eq!(page == [255, 255, 255], clip, "clip {clip}: {page:?} right of the clipping path");
        assert_ne!(pixel(&before, Point::new(50.0, 150.0)), pixel(&after, Point::new(50.0, 150.0)), "clip {clip}");
        assert!(pixel(&after, Point::new(50.0, 150.0))[0] > 100, "clip {clip}: the red flat art shows through the green object");
    }
}

/// The hidden sublayer of a flattened layer keeps the layer's own fill for its hidden objects. The
/// copy of a clip group is in a sublayer without that fill, which would paint the clipping path
/// again over the flat art, also when both are in a group in the layer.
#[test]
fn hidden_objects_of_a_flattened_layer_keep_its_fill() {
    let _settings = settings_lock();
    for grouped in [false, true] {
        check_kept_fill(grouped);
    }
}

fn check_kept_fill(grouped: bool) {
    let mut s = session();
    let layer = s.doc().unwrap().doc.layers[0].id.0;
    let alone = rect(&mut s, 120.0, 20.0, 60.0, 60.0, "#0000ff");
    let clip = rect(&mut s, 20.0, 20.0, 60.0, 60.0, "#ff0000");
    let shown = rect(&mut s, 40.0, 40.0, 20.0, 20.0, "#20a040");
    let hidden = rect(&mut s, 30.0, 30.0, 20.0, 20.0, "#0000ff");
    run(&mut s, "select.set", json!({"ids": [clip, shown, hidden]}));
    run(&mut s, "object.group", json!({}));
    s.edit("Clip and fill", |d, _| {
        let group = d.parent_of(NodeId(clip)).unwrap();
        d.node_mut(group).unwrap().set_clips(true);
        d.node_mut(NodeId(clip)).unwrap().set_clipping_path(true);
        let fill = vectorcraft_doc::FillLayer { opacity: 0.5, ..vectorcraft_doc::FillLayer::new(Paint::solid(Color::rgb(1.0, 1.0, 0.0))) };
        d.node_mut(NodeId(layer)).unwrap().appearance.items.push(AppearanceItem::Fill(fill));
        Ok(())
    })
    .unwrap();
    if grouped {
        let clip_group = s.doc().unwrap().doc.parent_of(NodeId(clip)).unwrap().0;
        run(&mut s, "select.set", json!({"ids": [alone, clip_group]}));
        run(&mut s, "object.group", json!({}));
    }
    run(&mut s, "layer.setProps", json!({"ids": [alone, hidden], "visible": false}));
    flatten(&mut s, json!({"ids": [layer]}));
    let inside = held(&s, layer);
    assert_eq!(inside.len(), 3, "the flat art and two hidden sublayers (grouped {grouped})");
    for (sublayer, fills, object) in [(inside[1], 1, alone), (inside[2], 0, hidden)] {
        let kept = node(&s, sublayer);
        assert_eq!((kept.is_layer(), kept.visible, kept.appearance.items.len()), (true, false, fills));
        let around = s.doc().unwrap().doc.ancestry(NodeId(object)).unwrap();
        assert!(around.contains(&NodeId(sublayer)), "the hidden object is kept in it");
    }
    let flat = picture(&s);
    run(&mut s, "layer.setProps", json!({"ids": [inside[2]], "visible": true}));
    assert!(changed(&flat, &picture(&s)) < 0.001, "showing the sublayer alone paints nothing");
}

/// Hidden art in a clip group with nothing to clip by stays clipped away when it is shown after
/// the layer is flattened: a clip group with an empty group for a clipping path, and one that clips
/// to where a rectangle and a guide overlap.
#[test]
fn hidden_objects_of_an_empty_clip_stay_clipped() {
    let _settings = settings_lock();
    for guide in [false, true] {
        check_empty_clip(guide);
    }
}

fn check_empty_clip(guide: bool) {
    let mut s = session();
    let layer = s.doc().unwrap().doc.layers[0].id.0;
    rect(&mut s, 120.0, 20.0, 60.0, 60.0, "#0000ff");
    let clip = rect(&mut s, 20.0, 20.0, 60.0, 60.0, "#ff0000");
    let hidden = rect(&mut s, 30.0, 30.0, 20.0, 20.0, "#0000ff");
    run(&mut s, "select.set", json!({"ids": [clip, hidden]}));
    run(&mut s, "object.group", json!({}));
    s.edit("Clip by nothing", |d, _| {
        let group = d.parent_of(NodeId(clip)).unwrap();
        d.node_mut(group).unwrap().set_clips(true);
        let mut members = vec![];
        if guide {
            for guide in [false, true] {
                let mut member = d.node(NodeId(clip)).unwrap().clone();
                member.id = d.alloc_id();
                if let NodeKind::Path { guide: is_guide, .. } = &mut member.kind {
                    *is_guide = guide;
                }
                members.push(std::sync::Arc::new(member));
            }
        }
        let mut nothing = Node::group(NodeId(clip), members);
        nothing.extras_mut().clip_intersect = guide;
        nothing.set_clipping_path(true);
        *d.node_mut(NodeId(clip)).unwrap() = nothing;
        Ok(())
    })
    .unwrap();
    run(&mut s, "transparency.set", json!({"ids": [layer], "opacity": 50}));
    run(&mut s, "layer.setProps", json!({"ids": [hidden], "visible": false}));
    flatten(&mut s, json!({"ids": [layer]}));
    let copy = node(&s, s.doc().unwrap().doc.parent_of(NodeId(hidden)).unwrap().0);
    assert!(copy.clips(), "the copy of the clip group still clips");
    let flat = picture(&s);
    let sublayer = held(&s, layer)[1];
    run(&mut s, "layer.setProps", json!({"ids": [sublayer, hidden], "visible": true}));
    assert!(changed(&flat, &picture(&s)) < 0.001, "nothing shows inside an empty clipping path");
}

/// A hidden object in the group that clips a flattened layer stays, in a copy of that group in the
/// hidden sublayer, inside the region of the group's visible object.
#[test]
fn hidden_objects_of_a_clipping_group_stay() {
    let _settings = settings_lock();
    let mut s = session();
    let layer = s.doc().unwrap().doc.layers[0].id.0;
    let region = rect(&mut s, 20.0, 20.0, 60.0, 60.0, "#000000");
    let hidden = rect(&mut s, 60.0, 20.0, 60.0, 60.0, "#0000ff");
    run(&mut s, "select.set", json!({"ids": [region, hidden]}));
    run(&mut s, "object.group", json!({}));
    let group = s.doc().unwrap().doc.parent_of(NodeId(region)).unwrap();
    let art = rect(&mut s, 0.0, 0.0, 160.0, 160.0, "#ff0000");
    s.edit("Clip by the group", |d, _| {
        d.node_mut(NodeId(layer)).unwrap().set_clips(true);
        d.node_mut(group).unwrap().set_clipping_path(true);
        Ok(())
    })
    .unwrap();
    assert_eq!(held(&s, layer), [group.0, art], "the group is the clipping path");
    run(&mut s, "transparency.set", json!({"ids": [layer], "opacity": 50}));
    run(&mut s, "layer.setProps", json!({"ids": [hidden], "visible": false}));
    let before = picture(&s);

    let (ids, _, _) = flatten(&mut s, json!({"ids": [layer], "preset": "high"}));
    assert!(exists(&s, hidden) && !exists(&s, art) && !exists(&s, region), "only the hidden object is kept");
    let inside = held(&s, layer);
    assert_eq!((inside.len(), inside[0]), (2, ids[0]), "the flat art and the hidden sublayer");
    assert!(node(&s, inside[1]).clips());
    let copy = s.doc().unwrap().doc.parent_of(NodeId(hidden)).unwrap();
    assert_eq!(s.doc().unwrap().doc.parent_of(copy), Some(NodeId(inside[1])), "a copy of the group in the hidden sublayer");
    assert!(!node(&s, copy.0).is_clipping_path() && !node(&s, hidden).visible);
    let after = picture(&s);
    assert!(changed(&before, &after) < 0.01, "the picture changed");

    run(&mut s, "layer.setProps", json!({"ids": [inside[1], hidden], "visible": true}));
    let shown = picture(&s);
    assert_ne!(pixel(&shown, Point::new(70.0, 50.0)), pixel(&after, Point::new(70.0, 50.0)), "the object shows inside the region");
    assert_eq!(pixel(&shown, Point::new(100.0, 50.0)), [255, 255, 255], "and not outside it");
}

/// The overprint options change the art of a layer with its own opacity that paints nothing, as
/// they change art in other layers, and the layer keeps its opacity. A layer that holds nothing but
/// a stroke flattens with its opacity.
#[test]
fn the_options_change_the_art_of_a_layer_that_paints_nothing() {
    let _settings = settings_lock();
    for paints in [false, true] {
        let mut s = session();
        let layer = s.doc().unwrap().doc.layers[0].id.0;
        let art = rect(&mut s, 20.0, 20.0, 60.0, 60.0, "#ff0000");
        if paints {
            run(&mut s, "paint.setFill", json!({"none": true, "ids": [art]}));
            run(&mut s, "paint.setStroke", json!({"color": "#0000ff", "ids": [art]}));
            run(&mut s, "stroke.set", json!({"ids": [art], "weight": 8}));
        } else {
            s.edit("Hide the fill", |d, _| {
                let fill = vectorcraft_doc::FillLayer {
                    visible: false,
                    overprint: true,
                    ..vectorcraft_doc::FillLayer::new(Paint::solid(Color::rgb(1.0, 0.0, 0.0)))
                };
                d.node_mut(NodeId(art)).unwrap().appearance.items = vec![AppearanceItem::Fill(fill)];
                Ok(())
            })
            .unwrap();
        }
        run(&mut s, "transparency.set", json!({"ids": [layer], "opacity": 50}));
        for preserve in [true, false] {
            let steps = s.doc().unwrap().history.undo.len();
            let params = json!({"ids": [layer], "preserveOverprints": preserve, "highlight": "allAffected"});
            let regions = run(&mut s, "flattener.preview", params)["regions"].clone();
            let shown: Vec<u64> = regions.as_array().unwrap().iter().filter_map(|r| r["id"].as_u64()).collect();
            let affected = if paints { vec![layer] } else { vec![] };
            assert_eq!(shown, affected, "preserve {preserve}: the preview reports the changes that show");
            let (ids, vector, _) = flatten(&mut s, json!({"ids": [layer], "preserveOverprints": preserve, "strokesToOutlines": true}));
            if paints {
                assert!(vector > 0 && !exists(&s, art), "the stroke is flat art");
                assert_eq!(node(&s, layer).opacity, 1.0);
                break;
            }
            assert_eq!(ids, [art], "preserve {preserve}");
            assert_eq!(node(&s, art).appearance.items[0].overprint(), preserve, "preserve {preserve}");
            assert_eq!(s.doc().unwrap().history.undo.len(), steps + usize::from(!preserve), "preserve {preserve}");
            assert_eq!(node(&s, layer).opacity, 0.5, "preserve {preserve}");
        }
    }
}

/// Two overlapping layers in Multiply look the same flattened, also when a selected Repeat source
/// is placed and outlined with them.
#[test]
fn layers_that_blend_with_each_other_flatten_together() {
    let _settings = settings_lock();
    for repeat in [false, true] {
        let mut s = session();
        let lower = s.doc().unwrap().doc.layers[0].id.0;
        rect(&mut s, 20.0, 20.0, 60.0, 60.0, "#0000ff");
        let upper = run(&mut s, "layer.new", json!({}))["id"].as_u64().unwrap();
        rect(&mut s, 50.0, 20.0, 60.0, 60.0, "#ff0000");
        run(&mut s, "transparency.set", json!({"ids": [lower, upper], "blend": "Multiply"}));
        let mut targets = vec![lower, upper];
        if repeat {
            run(&mut s, "layer.new", json!({}));
            targets.push(run(&mut s, "text.create", json!({"x": 20, "y": 170, "text": "Hi", "size": 24}))["id"].as_u64().unwrap());
            run(&mut s, "object.group", json!({}));
            run(&mut s, "object.repeat.grid", json!({"rows": 1, "cols": 2, "hSpacing": 10}));
        }
        let before = picture(&s);
        assert_eq!(pixel(&before, Point::new(65.0, 50.0)), [0, 0, 0], "blue and red multiply to black");

        flatten(&mut s, json!({"ids": targets, "preset": "high", "textToOutlines": repeat}));
        let after = picture(&s);
        for x in [35.0, 65.0, 95.0] {
            assert_eq!(pixel(&after, Point::new(x, 50.0)), pixel(&before, Point::new(x, 50.0)), "repeat {repeat}: at {x}");
        }
        for layer in [lower, upper] {
            assert!(!node(&s, layer).shows_own_transparency(), "repeat {repeat}");
        }
        assert_eq!((held(&s, lower).len(), held(&s, upper).len()), (0, 1), "repeat {repeat}: the flat art is in the upper layer");
    }
}

/// A layer that holds visible locked art, in a group too, keeps its own opacity, and the locked art
/// stays, also in a group with no transparency of its own.
#[test]
fn a_layer_with_locked_art_keeps_its_own_opacity() {
    let _settings = settings_lock();
    for grouped in [false, true] {
        let mut s = session();
        let layer = s.doc().unwrap().doc.layers[0].id.0;
        let shown = rect(&mut s, 20.0, 20.0, 60.0, 60.0, "#ff0000");
        let locked = rect(&mut s, 120.0, 120.0, 60.0, 60.0, "#0000ff");
        if grouped {
            // The locked object is two groups deep, with an unlocked one in each.
            for y in [20.0, 60.0] {
                let beside = rect(&mut s, 120.0, y, 20.0, 20.0, "#20a040");
                let doc = &s.doc().unwrap().doc;
                let held = doc.parent_of(NodeId(locked)).filter(|p| p.0 != layer).map_or(locked, |p| p.0);
                run(&mut s, "select.set", json!({"ids": [held, beside]}));
                run(&mut s, "object.group", json!({}));
            }
        }
        for id in [shown, layer] {
            run(&mut s, "transparency.set", json!({"ids": [id], "opacity": 50}));
        }
        run(&mut s, "object.lock", json!({"ids": [locked]}));
        assert!(node(&s, locked).locked);
        flatten(&mut s, json!({"ids": [layer]}));
        assert_eq!(node(&s, layer).opacity, 0.5, "grouped: {grouped}");
        assert!(exists(&s, locked) && !exists(&s, shown), "grouped: {grouped}: the unlocked art is flattened in the layer");
    }
}

/// A layer at 0% opacity and a template layer keep their art and their own opacity.
#[test]
fn a_hidden_look_or_template_layer_keeps_its_art() {
    let _settings = settings_lock();
    for (opacity, template) in [(0, false), (50, true)] {
        let mut s = session();
        let layer = s.doc().unwrap().doc.layers[0].id.0;
        let art = rect(&mut s, 20.0, 20.0, 60.0, 60.0, "#ff0000");
        run(&mut s, "transparency.set", json!({"ids": [layer], "opacity": opacity}));
        if template {
            run(&mut s, "layer.setProps", json!({"id": layer, "template": true}));
            run(&mut s, "layer.setProps", json!({"id": layer, "locked": false}));
        }
        let before = s.doc().unwrap().doc.layers.clone();
        let (ids, _, _) = flatten(&mut s, json!({"ids": [layer], "balance": 0}));
        assert_eq!(ids, [art], "opacity {opacity}");
        assert_eq!(s.doc().unwrap().doc.layers, before, "opacity {opacity}");
    }
}

/// A layer that holds a sublayer at 0% opacity, inside another sublayer too, keeps its own opacity,
/// and the sublayer stays with its art and its opacity.
#[test]
fn a_layer_with_a_sublayer_at_zero_opacity_keeps_its_own_opacity() {
    let _settings = settings_lock();
    for nested in [false, true] {
        let mut s = session();
        let layer = s.doc().unwrap().doc.layers[0].id.0;
        let red = rect(&mut s, 20.0, 20.0, 60.0, 60.0, "#ff0000");
        let mut parent = layer;
        for _ in 0..=usize::from(nested) {
            parent = run(&mut s, "layer.newSublayer", json!({"parent": parent}))["id"].as_u64().unwrap();
        }
        run(&mut s, "layer.setCurrent", json!({"id": parent}));
        let faint = rect(&mut s, 40.0, 40.0, 60.0, 60.0, "#0000ff");
        for (id, opacity) in [(parent, 0), (layer, 50)] {
            run(&mut s, "transparency.set", json!({"ids": [id], "opacity": opacity}));
        }
        let before = s.doc().unwrap().doc.layers.clone();
        let (mut ids, _, _) = flatten(&mut s, json!({"ids": [layer]}));
        ids.sort_unstable();
        assert_eq!(ids, [red, faint], "nested {nested}: the layer stands for the art in it");
        assert_eq!(s.doc().unwrap().doc.layers, before, "nested {nested}");
    }
}

/// A layer that flattens with its own opacity and does not print stays apart from an object over it
/// in a layer that prints, which stays as it is. In a layer that prints, they flatten together.
#[test]
fn a_flattened_layer_stays_out_of_a_layer_that_prints() {
    let _settings = settings_lock();
    for prints in [false, true] {
        let mut s = session();
        let lower = s.doc().unwrap().doc.layers[0].id.0;
        let red = rect(&mut s, 20.0, 20.0, 60.0, 60.0, "#ff0000");
        let upper = run(&mut s, "layer.new", json!({}))["id"].as_u64().unwrap();
        run(&mut s, "layer.setCurrent", json!({"id": upper}));
        let blue = rect(&mut s, 40.0, 40.0, 60.0, 60.0, "#0000ff");
        run(&mut s, "transparency.set", json!({"ids": [lower], "opacity": 50}));
        run(&mut s, "layer.setProps", json!({"id": lower, "printable": prints}));
        // The whole document flattens as an export flattens it, which puts no art back in layers.
        for (mut params, together) in [(json!({"ids": [lower, blue]}), prints), (json!({}), true)] {
            params["highlight"] = json!("allAffected");
            let regions = run(&mut s, "flattener.preview", params)["regions"].clone();
            let shown: Vec<u64> = regions.as_array().unwrap().iter().filter_map(|r| r["id"].as_u64()).collect();
            assert!(shown.contains(&lower), "prints {prints}: {shown:?}");
            assert_eq!(shown.contains(&blue), together, "prints {prints}: the preview of the object over it");
        }
        let before = picture(&s);
        flatten(&mut s, json!({"ids": [lower, blue], "preset": "high"}));
        assert!(!exists(&s, red), "prints {prints}: the layer is flat");
        assert_eq!(exists(&s, blue), !prints, "prints {prints}: the object over it");
        assert_eq!(held(&s, lower).len(), usize::from(!prints), "prints {prints}: the flat art of the layer that doesn't print stays in it");
        assert_eq!(held(&s, upper).len(), 1, "prints {prints}");
        assert!(changed(&before, &picture(&s)) < 0.01, "prints {prints}: the picture changed");
    }
}

/// Opaque art over a layer that flattens with its own opacity stays as it is where its layer does not
/// print, or has opacity, and the object over that art does too. In a layer that prints as the others
/// do, all of them flatten together.
#[test]
fn opaque_art_over_a_flattened_layer_stays_in_a_layer_that_differs() {
    let _settings = settings_lock();
    for middle_layer in ["alike", "print off", "faded"] {
        let mut s = session();
        let lower = s.doc().unwrap().doc.layers[0].id.0;
        let red = rect(&mut s, 20.0, 20.0, 60.0, 60.0, "#ff0000");
        let middle = run(&mut s, "layer.new", json!({}))["id"].as_u64().unwrap();
        run(&mut s, "layer.setCurrent", json!({"id": middle}));
        let green = rect(&mut s, 40.0, 40.0, 60.0, 60.0, "#00ff00");
        let upper = run(&mut s, "layer.new", json!({}))["id"].as_u64().unwrap();
        run(&mut s, "layer.setCurrent", json!({"id": upper}));
        let blue = rect(&mut s, 60.0, 60.0, 60.0, 60.0, "#0000ff");
        run(&mut s, "transparency.set", json!({"ids": [lower], "opacity": 50}));
        match middle_layer {
            "print off" => _ = run(&mut s, "layer.setProps", json!({"id": middle, "printable": false})),
            "faded" => _ = run(&mut s, "transparency.set", json!({"ids": [middle], "opacity": 50})),
            _ => {}
        }
        let before = picture(&s);
        flatten(&mut s, json!({"ids": [lower, green, blue], "preset": "high"}));
        assert!(!exists(&s, red), "{middle_layer}: the lower layer is flat");
        assert_eq!(node(&s, lower).opacity, 1.0, "{middle_layer}");
        let apart = middle_layer != "alike";
        assert_eq!(held(&s, middle) == [green], apart, "{middle_layer}: the opaque art in the middle layer");
        assert_eq!(held(&s, upper) == [blue], apart, "{middle_layer}: the object over it");
        assert!(changed(&before, &picture(&s)) < 0.01, "{middle_layer}: the picture changed");
    }
}

/// Opaque art over a flattened layer and over see-through art of another layer stays as it is where
/// its layer does not print, or has opacity: the see-through art is flattened in its own layer.
#[test]
fn see_through_art_stays_out_of_a_layer_that_differs_over_it() {
    let _settings = settings_lock();
    for faded in [false, true] {
        let mut s = session();
        let lower = s.doc().unwrap().doc.layers[0].id.0;
        rect(&mut s, 20.0, 20.0, 60.0, 60.0, "#ff0000");
        let mut layers = vec![];
        for (at, color) in [(40.0, "#ff8000"), (50.0, "#00ff00"), (60.0, "#0000ff")] {
            let layer = run(&mut s, "layer.new", json!({}))["id"].as_u64().unwrap();
            run(&mut s, "layer.setCurrent", json!({"id": layer}));
            layers.push((layer, rect(&mut s, at, at, 60.0, 60.0, color)));
        }
        let [(between, orange), (middle, green), (upper, blue)] = layers[..] else { panic!("three layers") };
        run(&mut s, "transparency.set", json!({"ids": [lower, orange], "opacity": 50}));
        if faded {
            run(&mut s, "transparency.set", json!({"ids": [middle], "opacity": 50}));
        } else {
            run(&mut s, "layer.setProps", json!({"id": middle, "printable": false}));
        }
        let before = picture(&s);
        flatten(&mut s, json!({"ids": [lower, orange, green, blue], "preset": "high"}));
        assert!(!exists(&s, orange) && !held(&s, between).is_empty(), "faded {faded}: the see-through art is flat in its own layer");
        assert_eq!((held(&s, middle), held(&s, upper)), (vec![green], vec![blue]), "faded {faded}: the opaque art over it");
        assert!(changed(&before, &picture(&s)) < 0.01, "faded {faded}: the picture changed");
    }
}

/// Opaque art over a flattened layer keeps its place over the art of another group that is moved up
/// to a place between it and the topmost object, also with more such art over that place.
#[test]
fn opaque_art_over_a_flattened_layer_stays_over_another_group() {
    let _settings = settings_lock();
    for more in [false, true] {
        let mut s = session();
        let lower = s.doc().unwrap().doc.layers[0].id.0;
        rect(&mut s, 20.0, 20.0, 60.0, 60.0, "#ff0000");
        // The green art covers the red and the gray; the see-through orange touches the gray alone,
        // and the art over the orange touches the red alone.
        let mut over = vec![(100.0, 20.0, "#808080"), (60.0, 20.0, "#00ff00"), (140.0, 20.0, "#ff8000"), (0.0, 50.0, "#0000ff")];
        if more {
            over.insert(3, (0.0, 0.0, "#00ff00"));
        }
        let mut art = vec![];
        for (x, y, color) in over {
            let layer = run(&mut s, "layer.new", json!({}))["id"].as_u64().unwrap();
            run(&mut s, "layer.setCurrent", json!({"id": layer}));
            art.push(rect(&mut s, x, y, 50.0, 50.0, color));
            run(&mut s, "layer.setProps", json!({"id": layer, "printable": color != "#00ff00"}));
        }
        run(&mut s, "transparency.set", json!({"ids": [lower, art[2]], "opacity": 50}));
        let before = picture(&s);
        let shared = Point::new(105.0, 40.0);
        assert_eq!(pixel(&before, shared), [0, 255, 0], "more {more}: the green art is over the gray");
        let orange = art[2];
        art.push(lower);
        flatten(&mut s, json!({"ids": art, "preset": "high"}));
        assert!(!exists(&s, orange), "more {more}: the orange art is flat");
        assert_eq!(pixel(&picture(&s), shared), [0, 255, 0], "more {more}");
        assert!(changed(&before, &picture(&s)) < 0.01, "more {more}: the picture changed");
    }
}

/// Opaque art over a clipping layer whose clipping path paints with opacity stays out of the preview
/// by `ids` where its layer does not print. The whole document flattens as an export flattens it.
#[test]
fn a_preview_leaves_out_opaque_art_over_a_clipping_layer_by_id_only() {
    let _settings = settings_lock();
    let mut s = session();
    let layer = s.doc().unwrap().doc.layers[0].id.0;
    rect(&mut s, 20.0, 20.0, 60.0, 60.0, "#ff0000");
    let path = rect(&mut s, 30.0, 30.0, 120.0, 120.0, "#20a040");
    run(&mut s, "layer.clippingMask.toggle", json!({"id": layer}));
    run(&mut s, "paint.setFill", json!({"color": "#20a040", "ids": [path]}));
    run(&mut s, "transparency.set", json!({"ids": [path], "opacity": 50}));
    let mut over = vec![];
    for (at, prints) in [(40.0, false), (60.0, true)] {
        let upper = run(&mut s, "layer.new", json!({}))["id"].as_u64().unwrap();
        run(&mut s, "layer.setCurrent", json!({"id": upper}));
        over.push(rect(&mut s, at, at, 60.0, 60.0, "#0000ff"));
        run(&mut s, "layer.setProps", json!({"id": upper, "printable": prints}));
    }
    for (mut params, whole) in [(json!({"ids": [layer, over[0], over[1]]}), false), (json!({}), true)] {
        params["highlight"] = json!("allAffected");
        let regions = run(&mut s, "flattener.preview", params)["regions"].clone();
        let shown: Vec<u64> = regions.as_array().unwrap().iter().filter_map(|r| r["id"].as_u64()).collect();
        assert!(shown.contains(&layer), "whole document {whole}: {shown:?}");
        for id in &over {
            assert_eq!(shown.contains(id), whole, "whole document {whole}: {shown:?}");
        }
    }
}

/// The see-through paint of a clipping layer's clipping path flattens with all of the layer's art, a
/// sublayer with its own opacity included. A clipping layer with its own opacity flattens whole.
#[test]
fn a_clipping_layer_flattens_with_sublayers_that_flatten_whole() {
    let _settings = settings_lock();
    for faded in [false, true] {
        let mut s = session();
        let layer = s.doc().unwrap().doc.layers[0].id.0;
        let red = rect(&mut s, 20.0, 20.0, 60.0, 60.0, "#ff0000");
        let path = rect(&mut s, 30.0, 30.0, 120.0, 120.0, "#20a040");
        run(&mut s, "layer.clippingMask.toggle", json!({"id": layer}));
        run(&mut s, "paint.setFill", json!({"color": "#20a040", "ids": [path]}));
        run(&mut s, "transparency.set", json!({"ids": [path], "opacity": 50}));
        let sublayer = run(&mut s, "layer.newSublayer", json!({"parent": layer}))["id"].as_u64().unwrap();
        run(&mut s, "layer.setCurrent", json!({"id": sublayer}));
        let blue = rect(&mut s, 60.0, 60.0, 60.0, 60.0, "#0000ff");
        run(&mut s, "transparency.set", json!({"ids": [sublayer], "opacity": 50}));
        if faded {
            run(&mut s, "transparency.set", json!({"ids": [layer], "opacity": 50}));
        }
        assert!(node(&s, layer).clips(), "faded {faded}");
        let before = picture(&s);
        flatten(&mut s, json!({"ids": [layer], "preset": "high"}));
        for id in [red, path, sublayer, blue] {
            assert!(!exists(&s, id), "faded {faded}: all of the layer is flat");
        }
        let layer = node(&s, layer);
        assert_eq!((layer.clips(), layer.opacity), (false, 1.0), "faded {faded}");
        // Points in each area, away from the edges, which an image resamples.
        let after = picture(&s);
        for (x, y) in [(25.0, 25.0), (50.0, 50.0), (70.0, 70.0), (100.0, 100.0), (135.0, 135.0), (170.0, 170.0)] {
            let (was, is) = (pixel(&before, Point::new(x, y)), pixel(&after, Point::new(x, y)));
            let off = was.iter().zip(is).map(|(a, b)| a.abs_diff(b)).max();
            assert!(off.is_some_and(|off| off <= 2), "faded {faded}, at {x}, {y}: {was:?} became {is:?}");
        }
    }
}

/// Blue art clipped by a 40 to 120 pt square with a red stroke 20 pt wide, in a clipping layer, under a
/// green square at 50% from x 100 to 160 pt in a layer above. `kind` changes one of these:
/// * "clip group": a clip group holds the art instead of the layer;
/// * "spot stroke": the stroke is in a spot ink;
/// * "fill": the clipping path has a red fill and no stroke, and the art ends at x 60 pt;
/// * "art between": the green square starts at x 150 pt, past the stroke, over a yellow bar that goes
///   from there under the clipped art;
/// * "empty interior": the green square sits inside the clip, away from the blue art and stroke.
///
/// → the session and what clips the art.
fn painted_clip_under_a_square(kind: &str) -> (Session, NodeId) {
    use craft_geom::shapes::rectangle;
    use vectorcraft_doc::{Appearance, LayerColor};

    let mut s = session();
    let solid = |hex: &str| Paint::solid(Color::from_hex(hex).unwrap());
    let filled = |hex: &str| Appearance::basic(solid(hex), Paint::None, 0.0);
    let (path, holder) = s
        .edit("Fixture", |d, _| {
            let paint = if kind == "fill" { filled("#ff0000") } else { Appearance::basic(Paint::None, solid("#ff0000"), 20.0) };
            let mut path = Node::path(d.alloc_id(), rectangle(Rect::new(40.0, 40.0, 120.0, 120.0)), paint);
            path.set_clipping_path(true);
            let right = if matches!(kind, "fill" | "empty interior") { 60.0 } else { 200.0 };
            let art = Node::path(d.alloc_id(), rectangle(Rect::new(0.0, 0.0, right, 200.0)), filled("#0000ff"));
            let square = match kind {
                "art between" => Rect::new(150.0, 60.0, 160.0, 100.0),
                "empty interior" => Rect::new(80.0, 70.0, 100.0, 90.0),
                _ => Rect::new(100.0, 60.0, 160.0, 100.0),
            };
            let mut square = Node::path(d.alloc_id(), rectangle(square), filled("#00c000"));
            square.opacity = 0.5;
            let bar = Node::path(d.alloc_id(), rectangle(Rect::new(20.0, 70.0, 180.0, 90.0)), filled("#ffe000"));
            let path_id = path.id;
            let mut holder = Node::layer(d.alloc_id(), "Clipped", LayerColor::Preset(1));
            *holder.children_mut().unwrap() = vec![Arc::new(path), Arc::new(art)];
            holder.set_clips(true);
            if kind == "clip group" {
                let mut group = Node::group(d.alloc_id(), std::mem::take(holder.children_mut().unwrap()));
                group.set_clips(true);
                holder.set_clips(false);
                holder.children_mut().unwrap().push(Arc::new(group));
            }
            let clips = if kind == "clip group" { holder.children().unwrap()[0].id } else { holder.id };
            let mut above = Node::layer(d.alloc_id(), "Above", LayerColor::Preset(2));
            *above.children_mut().unwrap() = vec![Arc::new(square)];
            let below = if kind == "art between" { vec![Arc::new(bar)] } else { vec![] };
            *Arc::make_mut(&mut d.layers[0]).children_mut().unwrap() = below;
            d.layers.extend([Arc::new(holder), Arc::new(above)]);
            Ok((path_id, clips))
        })
        .unwrap();
    if kind == "spot stroke" {
        run(&mut s, "swatch.new", json!({"name": "Ink", "color": "#cc1122", "spot": true}));
        run(&mut s, "paint.setStroke", json!({"ids": [path.0], "swatch": "Ink"}));
    }
    (s, holder)
}

const PAINTED_CLIPS: [&str; 5] = ["stroke", "clip group", "spot stroke", "fill", "art between"];

/// `after` looks like `before`, art of [`painted_clip_under_a_square`], in each area at least 5 pt from
/// its edges.
fn assert_clip_paint_shows(before: &Rendered, after: &Rendered, case: &str) {
    // On the stroke past the path, on both of its halves under the square, in the clipped art under
    // the square and next to it, on the square alone, and on the paper.
    for (x, y) in [(35.0, 80.0), (115.0, 80.0), (125.0, 80.0), (105.0, 80.0), (80.0, 55.0), (155.0, 80.0), (155.0, 65.0), (10.0, 10.0)] {
        let (was, is) = (pixel(before, Point::new(x, y)), pixel(after, Point::new(x, y)));
        for (a, b) in was.into_iter().zip(is) {
            assert!(a.abs_diff(b) <= 8, "{case}, at {x}, {y}: {was:?} became {is:?}");
        }
    }
}

/// The document of `s` written as PDF 1.3 and as EPS and opened again.
fn files_without_transparency(s: &mut Session) -> [(&'static str, vectorcraft_doc::Document); 2] {
    let bytes = |v: Value| vectorcraft_format::base64_decode(v["dataBase64"].as_str().unwrap()).unwrap();
    let pdf = bytes(run(s, "document.exportPdf", json!({"compatibility": "1.3", "preserveEditing": false})));
    let (pdf, _) = crate::cmd::fileio::page_document(&pdf, 0, &Default::default()).unwrap();
    let eps = json!({"artboards": [0], "previewFormat": "none", "thumbnails": false, "cmykPostScript": false});
    let eps = vectorcraft_eps::import_with(&bytes(run(s, "document.exportEps", eps)), false).unwrap().document;
    [("PDF 1.3", pdf), ("EPS", eps)]
}

/// Files without transparency show the opaque paint of a clipping path under see-through art of a
/// layer above, as the canvas does.
#[test]
fn files_show_the_paint_of_a_clipping_path_under_see_through_art_above() {
    let _settings = settings_lock();
    for kind in PAINTED_CLIPS {
        let (mut s, _) = painted_clip_under_a_square(kind);
        let before = picture(&s);
        let painted = Point::new(if kind == "fill" { 105.0 } else { 125.0 }, 80.0);
        assert_ne!(pixel(&before, painted), pixel(&before, Point::new(145.0, 65.0)), "{kind}: the paint shows on the canvas");
        for (format, file) in files_without_transparency(&mut s) {
            assert!(!file.layers.iter().any(|l| l.shows_transparency()), "{kind}, {format}");
            let after = Renderer::new().render_region(&file, Rect::new(0.0, 0.0, 200.0, 200.0), 1.0, true);
            assert_clip_paint_shows(&before, &after, &format!("{kind}, {format}"));
        }
    }
}

/// On a knockout page, art in a clipping layer that is clear removes the fill of the clipping path below it.
/// Files without transparency leave the same hole, for an object at 0% opacity and for the parts of an
/// object that its opacity mask hides.
#[test]
fn files_keep_the_hole_that_clear_art_makes_in_the_fill_of_a_clipping_layer() {
    use vectorcraft_doc::{LayerColor, OpacityMask};

    let _settings = settings_lock();
    for masked in [false, true] {
        let mut s = session();
        s.edit("Fixture", |d, _| {
            d.page_knockout = true;
            let mut path = solid_art(d, Rect::new(40.0, 40.0, 160.0, 160.0), "#ffe000", 1.0);
            path.set_clipping_path(true);
            let mut red = solid_art(d, Rect::new(80.0, 80.0, 120.0, 120.0), "#ff0000", if masked { 1.0 } else { 0.0 });
            if masked {
                let window = solid_art(d, Rect::new(95.0, 95.0, 105.0, 105.0), "#ffffff", 1.0);
                red.extras_mut().mask = Some(Box::new(OpacityMask::new(window, true)));
            }
            let mut holder = Node::layer(d.alloc_id(), "Clipped", LayerColor::Preset(1));
            *holder.children_mut().unwrap() = vec![Arc::new(path), Arc::new(red)];
            holder.set_clips(true);
            d.layers.push(Arc::new(holder));
            Ok(())
        })
        .unwrap();
        let before = picture(&s);
        let (fill, hole) = (Point::new(60.0, 60.0), Point::new(87.0, 87.0));
        assert_eq!([fill, hole].map(|at| pixel(&before, at)), [[255, 224, 0], [255, 255, 255]], "masked {masked}: the canvas");
        for (format, file) in files_without_transparency(&mut s) {
            let after = Renderer::new().render_region(&file, Rect::new(0.0, 0.0, 200.0, 200.0), 1.0, true);
            // The fill, the hole, the middle of the red art and the paper.
            let points = [(60.0, 60.0), (87.0, 87.0), (100.0, 100.0), (20.0, 20.0)];
            assert_same_colors(&before, &after, &points, &format!("masked {masked}, {format}"));
        }
    }
}

/// Flatten Transparency of all the art keeps the opaque paint of a clipping path under the flat art of
/// a layer above: a clipping layer then flattens with its clipping path. The clip group whose path
/// paints becomes part of the image.
#[test]
fn flattening_keeps_the_paint_of_a_clipping_path_under_see_through_art_above() {
    let _settings = settings_lock();
    for kind in PAINTED_CLIPS {
        let (mut s, holder) = painted_clip_under_a_square(kind);
        let before = picture(&s);
        run(&mut s, "select.all", json!({}));
        let (_, vector, rasterized) = flatten(&mut s, json!({}));
        assert!(vector > 0 && rasterized == 1, "{kind}: {vector} regions and {rasterized} images");
        let d = &s.doc().unwrap().doc;
        assert!(!d.node(holder).is_some_and(Node::clips), "{kind}: the clipping path was flattened");
        assert!(!d.layers.iter().any(|l| l.shows_transparency()), "{kind}");
        assert_clip_paint_shows(&before, &picture(&s), kind);
    }
}

/// The stroke of a clipping layer that a Transform effect on the layer moves under see-through art of
/// a layer above still shows under it after Flatten Transparency.
#[test]
fn flattening_keeps_a_clipping_layers_moved_stroke_under_see_through_art() {
    let _settings = settings_lock();
    let (mut s, holder) = painted_clip_under_a_square("empty interior");
    let covered = Point::new(82.0, 80.0);
    let square_alone = pixel(&picture(&s), covered);
    run(&mut s, "effect.apply", json!({"ids": [holder.0], "item": null, "effect": "distort.transform", "params": {"moveH": 45}}));
    let before = picture(&s);
    let stroke_under_square = pixel(&before, covered);
    assert_ne!(stroke_under_square, square_alone);
    run(&mut s, "select.all", json!({}));
    flatten(&mut s, json!({}));
    assert!(!s.doc().unwrap().doc.node(holder).is_some_and(Node::clips));
    let after = picture(&s);
    let flat = pixel(&after, covered);
    for (a, b) in stroke_under_square.into_iter().zip(flat) {
        assert!(a.abs_diff(b) <= 8, "{stroke_under_square:?} became {flat:?}");
    }
    assert!(changed(&before, &after) < 0.01, "the picture changed");
}

/// A clipping layer keeps its clipping path under opaque art on its stroke when the see-through art
/// that flattens lies elsewhere: next to the layer, or in it and away from the opaque art.
#[test]
fn a_clipping_layer_under_opaque_art_keeps_its_clipping_path() {
    let _settings = settings_lock();
    for inside in [false, true] {
        let (mut s, holder) = painted_clip_under_a_square("stroke");
        let (square, art) = {
            let d = &s.doc().unwrap().doc;
            (d.layers[2].children().unwrap()[0].id, d.node(holder).unwrap().children().unwrap()[1].id)
        };
        run(&mut s, "transparency.set", json!({"ids": [square.0], "opacity": 100}));
        let faint = if inside {
            // The art now ends at x 70 pt, well before the square.
            run(&mut s, "object.setProps", json!({"ids": [art.0], "opacity": 50}));
            s.edit("Narrow the art", |d, _| {
                let NodeKind::Path { path, .. } = &mut d.node_mut(art).unwrap().kind else { panic!("the art is a path") };
                *path = craft_geom::shapes::rectangle(Rect::new(0.0, 0.0, 70.0, 200.0));
                Ok(())
            })
            .unwrap();
            art.0
        } else {
            let faint = rect(&mut s, 175.0, 175.0, 20.0, 20.0, "#000000");
            run(&mut s, "transparency.set", json!({"ids": [faint], "opacity": 50}));
            faint
        };
        let path = node(&s, holder.0).children().unwrap()[0].clone();
        let before = picture(&s);
        run(&mut s, "select.all", json!({}));
        let (_, vector, _) = flatten(&mut s, json!({}));
        assert!(vector > 0 && !exists(&s, faint), "inside {inside}: the see-through art was flattened");
        let layer = node(&s, holder.0);
        assert!(layer.clips(), "inside {inside}");
        assert_eq!(layer.children().unwrap()[0], path, "inside {inside}");
        assert!(changed(&before, &picture(&s)) < 0.01, "inside {inside}: the picture changed");
    }
}

/// A clipping layer with a stroke alone stays as it is when the flat art of a layer above lies inside
/// its clipping path, away from the stroke and the clipped art.
#[test]
fn a_clipping_layer_keeps_its_clipping_path_when_flat_art_covers_only_its_empty_interior() {
    let _settings = settings_lock();
    let (mut s, holder) = painted_clip_under_a_square("empty interior");
    let layer = node(&s, holder.0);
    let square = s.doc().unwrap().doc.layers[2].children().unwrap()[0].id;
    let before = picture(&s);
    run(&mut s, "select.all", json!({}));
    let (_, vector, _) = flatten(&mut s, json!({}));
    assert!(vector > 0 && !exists(&s, square.0));
    let after = node(&s, holder.0);
    assert!(after.clips());
    assert_eq!(after.children(), layer.children());
    assert!(changed(&before, &picture(&s)) < 0.001, "the picture changed");
}

/// A clipping layer with a fill alone stays as it is when all flat art over the fill also overlaps art
/// of the layer: the fill is drawn behind that art in the flat art.
#[test]
fn a_clipping_layer_keeps_its_filled_clipping_path_when_flat_art_overlaps_its_art() {
    let _settings = settings_lock();
    let (mut s, holder) = painted_clip_under_a_square("fill");
    s.edit("Art under the square", |d, _| {
        let blue = vectorcraft_doc::Appearance::basic(Paint::solid(Color::from_hex("#0000ff").unwrap()), Paint::None, 0.0);
        let art = Node::path(d.alloc_id(), craft_geom::shapes::rectangle(Rect::new(90.0, 70.0, 200.0, 90.0)), blue);
        d.node_mut(holder).unwrap().children_mut().unwrap().push(Arc::new(art));
        Ok(())
    })
    .unwrap();
    let path = node(&s, holder.0).children().unwrap()[0].clone();
    let before = picture(&s);
    run(&mut s, "select.all", json!({}));
    let (_, vector, _) = flatten(&mut s, json!({}));
    assert!(vector > 0);
    let layer = node(&s, holder.0);
    assert!(layer.clips());
    assert_eq!(layer.children().unwrap()[0], path);
    let after = picture(&s);
    // On the fill alone, on the fill under the square, and on the art under the square.
    for (x, y) in [(80.0, 55.0), (110.0, 65.0), (110.0, 80.0)] {
        let (was, is) = (pixel(&before, Point::new(x, y)), pixel(&after, Point::new(x, y)));
        for (a, b) in was.into_iter().zip(is) {
            assert!(a.abs_diff(b) <= 8, "at {x}, {y}: {was:?} became {is:?}");
        }
    }
}

/// The clipping layer of [`painted_clip_under_a_square`] with a random Transform effect on the layer, or
/// on a yellow fill of the layer (`on_fill`), its clipping path at 50% opacity when `see_through`.
fn randomly_moved_clip(on_fill: bool, see_through: bool) -> (Session, NodeId) {
    let (mut s, holder) = painted_clip_under_a_square("stroke");
    s.edit("Random transform", |d, _| {
        let layer = d.node_mut(holder).unwrap();
        if see_through {
            Arc::make_mut(&mut layer.children_mut().unwrap()[0]).opacity = 0.5;
        }
        let params = json!({"moveH": 60, "moveV": 60, "random": true});
        let random = vectorcraft_doc::Effect { id: "distort.transform".into(), params, visible: true };
        if on_fill {
            let mut fill = vectorcraft_doc::FillLayer::new(Paint::solid(Color::from_hex("#ffe000").unwrap()));
            fill.effects.push(random);
            layer.appearance.items.push(AppearanceItem::Fill(fill));
        } else {
            layer.appearance.effects.push(random);
        }
        Ok(())
    })
    .unwrap();
    (s, holder)
}

const RANDOMLY_MOVED_CLIPS: [(bool, bool); 4] = [(false, false), (false, true), (true, false), (true, true)];

/// Points of [`randomly_moved_clip`] away from its edges: on the stroke of the clipping path under the
/// green square, near the right and lower edges of the art and the fill that the effect moves, on the
/// art of the layer, and on the paper.
const RANDOMLY_MOVED_POINTS: [(f64, f64); 7] =
    [(125.0, 80.0), (180.0, 130.0), (125.0, 168.0), (170.0, 130.0), (125.0, 158.0), (60.0, 60.0), (10.0, 10.0)];

/// `after` looks like `before`, art of [`randomly_moved_clip`], at [`RANDOMLY_MOVED_POINTS`].
fn assert_moved_clip_shows(before: &Rendered, after: &Rendered, case: &str) {
    for (x, y) in RANDOMLY_MOVED_POINTS {
        let (was, is) = (pixel(before, Point::new(x, y)), pixel(after, Point::new(x, y)));
        for (a, b) in was.into_iter().zip(is) {
            assert!(a.abs_diff(b) <= 8, "{case}, at {x}, {y}: {was:?} became {is:?}");
        }
    }
}

/// Flatten Transparency keeps the art of a clipping layer where a random Transform effect on the layer
/// or on a fill of the layer draws it, and the opaque or see-through stroke of its clipping path under
/// see-through art of a layer above. One undo brings the layer back with its id and its effect.
#[test]
fn flattening_a_clipping_layer_keeps_the_place_of_its_random_transform() {
    let _settings = settings_lock();
    for (on_fill, see_through) in RANDOMLY_MOVED_CLIPS {
        let case = format!("on a fill {on_fill}, see-through {see_through}");
        let (mut s, holder) = randomly_moved_clip(on_fill, see_through);
        let layer = node(&s, holder.0);
        let before = picture(&s);
        run(&mut s, "select.all", json!({}));
        let (_, vector, _) = flatten(&mut s, json!({}));
        assert!(vector > 0, "{case}: the see-through art was flattened");
        let flat = node(&s, holder.0);
        assert!(!flat.clips(), "{case}: the clipping path was flattened");
        assert_eq!(flat.name, layer.name, "{case}");
        let after = picture(&s);
        assert_moved_clip_shows(&before, &after, &case);
        assert!(changed(&before, &after) < 0.03, "{case}: the art moved");

        run(&mut s, "edit.undo", json!({}));
        assert_eq!(node(&s, holder.0), layer, "{case}: undone");
        assert_eq!(changed(&before, &picture(&s)), 0.0, "{case}: undone");
    }
}

/// Files without transparency show the art of a clipping layer where a random Transform effect draws
/// it, and the stroke of its clipping path under see-through art of a layer above.
#[test]
fn files_keep_the_place_of_a_clipping_layers_random_transform() {
    let _settings = settings_lock();
    for (on_fill, see_through) in RANDOMLY_MOVED_CLIPS {
        let (mut s, _) = randomly_moved_clip(on_fill, see_through);
        let before = picture(&s);
        for (format, file) in files_without_transparency(&mut s) {
            let after = Renderer::new().render_region(&file, Rect::new(0.0, 0.0, 200.0, 200.0), 1.0, true);
            assert_moved_clip_shows(&before, &after, &format!("{format}, on a fill {on_fill}, see-through {see_through}"));
        }
    }
}

/// The Flattener Preview highlights a clipping layer where its random Transform effect draws it.
#[test]
fn the_flattener_preview_keeps_the_place_of_a_clipping_layers_random_transform() {
    use crate::cmd::flatten::Highlight;

    let _settings = settings_lock();
    for (on_fill, see_through) in RANDOMLY_MOVED_CLIPS {
        let case = format!("on a fill {on_fill}, see-through {see_through}");
        let (s, holder) = randomly_moved_clip(on_fill, see_through);
        let before = picture(&s);
        let (_, report) = s.flattener_report(&json!({})).unwrap();
        let doc = &s.doc().unwrap().doc;
        let shown = report.to_json(doc, Highlight::AllAffected)["regions"].clone();
        let ids: Vec<u64> = shown.as_array().unwrap().iter().filter_map(|r| r["id"].as_u64()).collect();
        assert!(ids.contains(&holder.0), "{case}: {ids:?}");
        let art = report.highlight_art(doc, Highlight::AllAffected).unwrap();
        let highlight = Renderer::new().render_region(&art, Rect::new(0.0, 0.0, 200.0, 200.0), 1.0, true);
        for (x, y) in RANDOMLY_MOVED_POINTS {
            let paints = |img: &Rendered| pixel(img, Point::new(x, y)) != [255; 3];
            assert_eq!(paints(&highlight), paints(&before), "{case}, at {x}, {y}");
        }
    }
}

/// Hidden objects that stay when their layer is flattened are in copies of the layer and of the group
/// around them. Random Transform effects of both move them as they did in the layer and the group,
/// with the shares of the ids that these had.
#[test]
fn hidden_objects_of_a_flattened_layer_keep_the_place_of_random_transforms() {
    use craft_geom::shapes::rectangle;
    use vectorcraft_doc::random_transform::{flag, num, share};
    use vectorcraft_doc::{Appearance, Effect};

    let _settings = settings_lock();
    for clips in [false, true] {
        let mut s = session();
        let solid = |hex: &str| Paint::solid(Color::from_hex(hex).unwrap());
        let (layer, group, hidden) = s
            .edit("Fixture", |d, _| {
                let random = || {
                    let params = json!({"moveH": 60, "moveV": 60, "random": true});
                    Effect { id: "distort.transform".into(), params, visible: true }
                };
                let look = |hex: &str| Appearance::basic(solid(hex), Paint::None, 0.0);
                let shown = Node::path(d.alloc_id(), rectangle(Rect::new(60.0, 40.0, 90.0, 70.0)), look("#0000ff"));
                let mut hidden = Node::path(d.alloc_id(), rectangle(Rect::new(40.0, 40.0, 70.0, 70.0)), look("#ff0000"));
                hidden.visible = false;
                let hidden_id = hidden.id;
                let mut group = Node::group(d.alloc_id(), vec![Arc::new(shown), Arc::new(hidden)]);
                group.appearance.effects.push(random());
                let group_id = group.id;
                let stroke = Appearance::basic(Paint::None, solid("#00c000"), 10.0);
                let mut path = Node::path(d.alloc_id(), rectangle(Rect::new(20.0, 20.0, 140.0, 140.0)), stroke);
                path.set_clipping_path(true);
                path.opacity = 0.5;
                let layer = Arc::make_mut(&mut d.layers[0]);
                layer.appearance.effects.push(random());
                if clips {
                    *layer.children_mut().unwrap() = vec![Arc::new(path), Arc::new(group)];
                    layer.set_clips(true);
                } else {
                    *layer.children_mut().unwrap() = vec![Arc::new(group)];
                    layer.opacity = 0.5;
                }
                Ok((layer.id, group_id, hidden_id))
            })
            .unwrap();
        let (_, vector, rasterized) = flatten(&mut s, json!({"ids": [layer.0]}));
        // A clipping layer whose path paints becomes an image, and the other layer a region.
        let expected = if clips { vector == 0 && rasterized == 1 } else { vector > 0 && rasterized == 0 };
        assert!(expected && !exists(&s, group.0), "clips {clips}: {vector} regions and {rasterized} images");
        let d = &s.doc().unwrap().doc;
        let around = d.ancestry(hidden).unwrap();
        let effects = around.iter().filter_map(|id| d.node(*id)).flat_map(|n| n.appearance.effects.iter());
        let moves: Vec<_> = effects.map(|e| (num(&e.params, "moveH", 0.0), num(&e.params, "moveV", 0.0), flag(&e.params, "random", false))).collect();
        let taken = |id: NodeId| (60.0 * share(id.0, 2), 60.0 * share(id.0, 3), false);
        assert_eq!(moves, [taken(layer), taken(group)], "clips {clips}");
    }
}

/// A group in a clipping layer turns about the center of the box that a hidden object or a guide path
/// widens. Flattening keeps the turned art where it was, and so do files without transparency.
#[test]
fn hidden_objects_and_guides_of_a_group_in_a_clipping_layer_keep_its_transform_in_place() {
    use craft_geom::shapes::rectangle;
    use vectorcraft_doc::{Appearance, Effect};

    let _settings = settings_lock();
    for guide in [false, true] {
        let mut s = session();
        let solid = |hex: &str| Paint::solid(Color::from_hex(hex).unwrap());
        let (layer, group, wide) = s
            .edit("Fixture", |d, _| {
                let blue = Appearance::basic(solid("#0000ff"), Paint::None, 0.0);
                let shown = Node::path(d.alloc_id(), rectangle(Rect::new(60.0, 60.0, 100.0, 100.0)), blue.clone());
                let mut wide = Node::path(d.alloc_id(), rectangle(Rect::new(140.0, 60.0, 180.0, 100.0)), blue);
                match &mut wide.kind {
                    NodeKind::Path { guide: is_guide, .. } if guide => *is_guide = true,
                    _ => wide.visible = false,
                }
                let wide_id = wide.id;
                let mut group = Node::group(d.alloc_id(), vec![Arc::new(shown), Arc::new(wide)]);
                group.appearance.effects.push(Effect { id: "distort.transform".into(), params: json!({"rotate": 90}), visible: true });
                let group_id = group.id;
                let stroke = Appearance::basic(Paint::None, solid("#00c000"), 10.0);
                let mut path = Node::path(d.alloc_id(), rectangle(Rect::new(10.0, 10.0, 190.0, 190.0)), stroke);
                path.set_clipping_path(true);
                path.opacity = 0.5;
                let layer = Arc::make_mut(&mut d.layers[0]);
                *layer.children_mut().unwrap() = vec![Arc::new(path), Arc::new(group)];
                layer.set_clips(true);
                Ok((layer.id, group_id, wide_id))
            })
            .unwrap();
        let before = picture(&s);
        // The box is 120 pt wide with its center at x 120 pt, y 80 pt.
        let points = [(120.0, 40.0), (120.0, 120.0), (80.0, 80.0)].map(|(x, y)| Point::new(x, y));
        let was = points.map(|p| pixel(&before, p));
        assert_eq!(was[2], [255, 255, 255], "guide {guide}: the art turned away from its own place");
        assert_ne!(was[0], was[1], "guide {guide}: the art is above or below the center");
        for (format, file) in files_without_transparency(&mut s) {
            let after = Renderer::new().render_region(&file, Rect::new(0.0, 0.0, 200.0, 200.0), 1.0, true);
            for (p, was) in points.iter().zip(was) {
                let is = pixel(&after, *p);
                assert!(was.iter().zip(is).all(|(a, b)| a.abs_diff(b) <= 8), "guide {guide}, {format}, at {p:?}: {was:?} became {is:?}");
            }
        }
        flatten(&mut s, json!({"ids": [layer.0]}));
        assert!(!exists(&s, group.0) && exists(&s, wide.0), "guide {guide}: only the object that does not show stays");
        assert!(changed(&before, &picture(&s)) < 0.01, "guide {guide}: the picture changed");
    }
}

/// A clipping layer with a random Transform effect on a hidden fill, or on a fill without paint, flattens
/// with its clipping path, and the stroke of that path still shows.
#[test]
fn a_random_transform_on_a_fill_that_draws_nothing_does_not_keep_a_clipping_path() {
    let _settings = settings_lock();
    for hidden in [false, true] {
        let case = if hidden { "a hidden fill" } else { "a fill without paint" };
        let (mut s, holder) = painted_clip_under_a_square("stroke");
        s.edit("Random transform", |d, _| {
            let paint = if hidden { Paint::solid(Color::from_hex("#ffe000").unwrap()) } else { Paint::None };
            let mut fill = vectorcraft_doc::FillLayer::new(paint);
            fill.visible = !hidden;
            let params = json!({"moveH": 6, "moveV": 6, "random": true});
            fill.effects.push(vectorcraft_doc::Effect { id: "distort.transform".into(), params, visible: true });
            d.node_mut(holder).unwrap().appearance.items.push(AppearanceItem::Fill(fill));
            Ok(())
        })
        .unwrap();
        let before = picture(&s);
        run(&mut s, "select.all", json!({}));
        let (_, vector, _) = flatten(&mut s, json!({}));
        assert!(vector > 0, "{case}: the see-through art was flattened");
        assert!(!s.doc().unwrap().doc.node(holder).is_some_and(Node::clips), "{case}: the clipping path was flattened");
        assert_clip_paint_shows(&before, &picture(&s), case);
    }
}

/// Flat art over the inner stroke of two concentric clipping layers leaves the outer layer editable.
#[test]
fn flattening_the_inner_clipping_layer_keeps_the_outer_clipping_layer() {
    use craft_geom::shapes::rectangle;
    use vectorcraft_doc::{Appearance, LayerColor};

    let _settings = settings_lock();
    let (mut s, inner) = painted_clip_under_a_square("stroke");
    let outer_path = Rect::new(5.0, 5.0, 155.0, 155.0);
    let outer_stroke = 10.0;
    let outer_art = Rect::new(0.0, 50.0, 25.0, 100.0);
    let outer = s
        .edit("Concentric clips", |d, _| {
            let square = d.layers[2].children().unwrap()[0].id;
            let NodeKind::Path { path, .. } = &mut d.node_mut(square).unwrap().kind else { panic!("the square is a path") };
            *path = rectangle(Rect::new(121.0, 60.0, 140.0, 100.0));

            let stroke = Appearance::basic(Paint::None, Paint::solid(Color::BLACK), outer_stroke);
            let mut clip = Node::path(d.alloc_id(), rectangle(outer_path), stroke);
            clip.set_clipping_path(true);
            let fill = Appearance::basic(Paint::solid(Color::from_hex("#ffe000").unwrap()), Paint::None, 0.0);
            let art = Node::path(d.alloc_id(), rectangle(outer_art), fill);
            let mut layer = Node::layer(d.alloc_id(), "Outer clip", LayerColor::Preset(3));
            layer.set_clips(true);
            *layer.children_mut().unwrap() = vec![Arc::new(clip), Arc::new(art)];
            let id = layer.id;
            d.layers.insert(1, Arc::new(layer));
            Ok(id)
        })
        .unwrap();

    let outer_before = node(&s, outer.0);
    let before = picture(&s);
    run(&mut s, "select.all", json!({}));
    let (mut ids, vector, rasterized) = flatten(&mut s, json!({}));
    // The inner clip group stays in the image, because its path paints.
    assert!(vector > 0 && rasterized == 1, "{vector} regions and {rasterized} images");
    let outer_after = node(&s, outer.0);
    assert!(outer_after.clips());
    assert_eq!(outer_after.children(), outer_before.children());
    assert!(!node(&s, inner.0).clips());
    assert!(changed(&before, &picture(&s)) < 0.001, "the picture changed");

    ids.retain(|id| !outer_before.children().unwrap().iter().any(|child| child.id.0 == *id));
    assert!(!ids.is_empty());
    let stroke_inset = outer_path.inflate(-outer_stroke / 2.0, -outer_stroke / 2.0);
    let d = &s.doc().unwrap().doc;
    for id in ids {
        let flat = vectorcraft_render::painted_bounds(d, d.node(NodeId(id)).unwrap()).unwrap().inflate(1.0, 1.0);
        assert!(flat.x0 > stroke_inset.x0 && flat.x1 < stroke_inset.x1 && flat.y0 > stroke_inset.y0 && flat.y1 < stroke_inset.y1);
        assert!(flat.x0 > outer_art.x1);
    }
}

/// Replaces the green square of [`painted_clip_under_a_square`] with a letter in `color`, on top in the
/// `layer`th layer, and repeats it once, `offset` points to the right. The letter itself is beside the
/// clipping path. → the letter.
fn repeated_letter(s: &mut Session, layer: usize, offset: f64, color: &str, opacity: u32, blend: &str) -> NodeId {
    let layer = s
        .edit("Remove the square", |d, _| {
            let square = d.layers[2].children().unwrap()[0].id;
            d.remove(square)?;
            Ok(d.layers[layer].id)
        })
        .unwrap();
    run(s, "layer.setCurrent", json!({"id": layer.0}));
    let font = vectorcraft_text::FALLBACK_FAMILY;
    let text = run(s, "text.create", json!({"x": -60, "y": 110, "text": "H", "size": 100, "color": color, "font": font}))["id"].as_u64().unwrap();
    run(s, "transparency.set", json!({"ids": [text], "opacity": opacity, "blend": blend}));
    let source = node(s, text).geometric_bounds().unwrap();
    assert!(source.x1 < 29.0, "the source is beside the clipping path: {source:?}");
    run(s, "object.repeat.grid", json!({"ids": [text], "rows": 1, "cols": 2, "hSpacing": offset - source.width()}));
    NodeId(text)
}

/// The fill or stroke of a clipping layer's clipping path shows under the copy of a selected Repeat
/// source in a layer above after Flatten Transparency outlines the type, also when the type
/// multiplies with the art under it. The source itself lies beside the clipping layer. Over art of the
/// clipping layer or of a layer between the two, the flat copy keeps its opacity unless it multiplies,
/// so the paint shows through it and the layer keeps its clipping path.
#[test]
fn flattening_keeps_the_paint_of_a_clipping_path_under_a_repeat_copy() {
    use vectorcraft_doc::{Appearance, LayerColor};

    let _settings = settings_lock();
    let cases = [("empty interior", 145.0, Point::new(120.5, 32.5), 113..127, 38..108), ("fill", 90.0, Point::new(112.5, 50.5), 64..100, 45..105)];
    let looks = [(50, "Normal", false, false), (100, "Multiply", false, false), (50, "Normal", true, true), (100, "Multiply", true, false)];
    for (kind, offset, sample, xs, ys) in cases {
        for (opacity, blend, art_between, keeps) in looks {
            let case = format!("{kind}, {blend}, art between the layers: {art_between}");
            // The copy over the fill is also over the blue art of the layer.
            let keeps = keeps || (kind == "fill" && blend == "Normal");
            let (mut s, holder) = painted_clip_under_a_square(kind);
            let text = repeated_letter(&mut s, 2, offset, "#00ffff", opacity, blend);
            let mut ids = vec![json!(holder.0), json!(text.0)];
            if art_between {
                // Under the feet of the copy.
                let bar = s
                    .edit("Art between the layers", |d, _| {
                        let yellow = Appearance::basic(Paint::solid(Color::from_hex("#ffe000").unwrap()), Paint::None, 0.0);
                        let bar = Node::path(d.alloc_id(), craft_geom::shapes::rectangle(Rect::new(64.0, 98.0, 135.0, 108.0)), yellow);
                        let id = bar.id;
                        let mut layer = Node::layer(d.alloc_id(), "Between", LayerColor::Preset(3));
                        layer.children_mut().unwrap().push(Arc::new(bar));
                        d.layers.insert(2, Arc::new(layer));
                        Ok(id)
                    })
                    .unwrap();
                ids.push(json!(bar.0));
            }

            let before = picture(&s);
            let paint = pixel(&before, sample);
            let at = |x: i32, y: i32| pixel(&before, Point::new(f64::from(x) + 0.5, f64::from(y) + 0.5));
            let even = |x: i32, y: i32| (-1..=1).all(|i| (-1..=1).all(|k| at(x + i, y + k) == at(x, y)));
            let covered: Vec<(i32, i32)> =
                xs.clone().flat_map(|x| ys.clone().map(move |y| (x, y))).filter(|&(x, y)| at(x, y) != paint && even(x, y)).collect();
            let over_paint = covered.iter().filter(|&&(_, y)| y < 95).count();
            assert!(over_paint > 20, "{case}: the copy is over the clipping path's paint at {covered:?}");

            let params = json!({"ids": ids, "textToOutlines": true});
            let mut preview = params.clone();
            preview["highlight"] = json!("allAffected");
            let affected = run(&mut s, "flattener.preview", preview)["regions"].clone();
            let listed = affected.as_array().unwrap().iter().any(|r| r["id"] == holder.0);
            assert_eq!(listed, !keeps, "{case}: {affected}");

            flatten(&mut s, params);
            assert_eq!(node(&s, holder.0).clips(), keeps, "{case}: the layer keeps its clipping path");
            let after = picture(&s);
            for (x, y) in covered {
                let (was, is) = (at(x, y), pixel(&after, Point::new(f64::from(x) + 0.5, f64::from(y) + 0.5)));
                for (a, b) in was.into_iter().zip(is) {
                    assert!(a.abs_diff(b) <= 8, "{case}, at {x}, {y}: {was:?} became {is:?}");
                }
            }
        }
    }
}

/// Art that a clip group or clipping layer holds shows under the copy of a selected Repeat source above
/// it after Flatten Transparency outlines the type. The copy flattens with that art when it is in the
/// same layer as a clip group without paint, or when it multiplies with the art. Otherwise it stays
/// apart from the art and keeps its opacity. A copy that multiplies over a clip group whose clipping
/// path has a stroke is not covered here.
#[test]
fn flattening_keeps_the_clipped_art_under_a_repeat_copy() {
    use vectorcraft_doc::Appearance;

    let _settings = settings_lock();
    let normal = (50, "Normal");
    let multiply = (100, "Multiply");
    // What clips the art, whether the path has a fill, the layer of the copy, its look, and how many
    // objects flatten: the source, the copy, and the art or its layer.
    for (kind, filled, layer, (opacity, blend), affected) in [
        ("clip group", false, 2, normal, 2),
        ("clip group", false, 1, normal, 3),
        ("clip group", false, 2, multiply, 3),
        ("clip group", true, 2, normal, 2),
        ("clip group", true, 1, normal, 2),
        ("clip group", true, 2, multiply, 3),
        ("stroke", false, 2, normal, 2),
        ("stroke", false, 2, multiply, 3),
        ("stroke", true, 2, normal, 2),
        ("stroke", true, 2, multiply, 3),
    ] {
        for preserve_alpha in [false, true] {
            let case = format!("{kind}, filled {filled}, copy in layer {layer}, {blend}, preserveAlpha {preserve_alpha}");
            let (mut s, holder) = painted_clip_under_a_square(kind);
            let art = s
                .edit("Paint of the clipping path", |d, _| {
                    let children = d.node_mut(holder).unwrap().children_mut().unwrap();
                    let red = Paint::solid(Color::from_hex("#ff0000").unwrap());
                    let paint = if filled { Appearance::basic(red, Paint::None, 0.0) } else { Appearance::default() };
                    Arc::make_mut(&mut children[0]).appearance = paint.into();
                    Ok(children[1].id)
                })
                .unwrap();
            let text = repeated_letter(&mut s, layer, 90.0, "#ffff00", opacity, blend);
            let before = picture(&s);
            let at = |x: i32, y: i32| pixel(&before, Point::new(f64::from(x) + 0.5, f64::from(y) + 0.5));
            let even = |x: i32, y: i32| (-1..=1).all(|i| (-1..=1).all(|k| at(x + i, y + k) == at(x, y)));
            let art_alone = at(115, 115);
            let covered: Vec<(i32, i32)> =
                (45..100).flat_map(|x| (45..105).map(move |y| (x, y))).filter(|&(x, y)| at(x, y) != art_alone && even(x, y)).collect();
            assert!(covered.len() > 50, "{case}: the copy is over the art at {covered:?}");

            let clipped = if kind == "clip group" { art } else { holder };
            let params = json!({"ids": [clipped.0, text.0], "textToOutlines": true, "preserveAlpha": preserve_alpha});
            let mut preview = params.clone();
            preview["highlight"] = json!("allAffected");
            let regions = run(&mut s, "flattener.preview", preview)["regions"].clone();
            assert_eq!(regions.as_array().unwrap().len(), affected, "{case}: {regions}");

            flatten(&mut s, params);
            let after = picture(&s);
            for (x, y) in covered {
                let (was, is) = (at(x, y), pixel(&after, Point::new(f64::from(x) + 0.5, f64::from(y) + 0.5)));
                for (a, b) in was.into_iter().zip(is) {
                    assert!(a.abs_diff(b) <= 8, "{case}, at {x}, {y}: {was:?} became {is:?}");
                }
            }
        }
    }
}

/// A Multiply Repeat copy preserves the clipping path's stroke away from the copy. The clipping
/// layer flattens with its stroke when selected and keeps its clipping path when only its art is selected.
#[test]
fn flattening_preserves_a_clipping_paths_stroke_beside_a_repeat_copy() {
    let _settings = settings_lock();
    for select_layer in [true, false] {
        let (mut s, layer) = painted_clip_under_a_square("stroke");
        let holder = node(&s, layer.0);
        let children = holder.children().unwrap();
        let (path, art) = (children[0].id, children[1].id);
        let letter = repeated_letter(&mut s, 2, 90.0, "#ffff00", 100, "Multiply");
        let before = picture(&s);

        let target = if select_layer { layer } else { art };
        flatten(&mut s, json!({"ids": [target.0, letter.0], "textToOutlines": true}));
        let holder = node(&s, layer.0);
        assert_eq!(holder.clips(), !select_layer);
        let after = picture(&s);
        let stroke = Point::new(115.5, 60.5);
        let (was, is) = (pixel(&before, stroke), pixel(&after, stroke));
        for (a, b) in was.into_iter().zip(is) {
            assert!(a.abs_diff(b) <= 8, "stroke with layer selected {select_layer}: {was:?} became {is:?}");
        }

        if select_layer {
            let at = |x: i32, y: i32| pixel(&before, Point::new(f64::from(x) + 0.5, f64::from(y) + 0.5));
            let art_alone = at(105, 105);
            let mut covered = 0;
            for x in 51..100 {
                for y in 51..105 {
                    let was = at(x, y);
                    let even = (-1..=1).all(|i| (-1..=1).all(|j| at(x + i, y + j) == was));
                    if was != art_alone && even {
                        covered += 1;
                        let is = pixel(&after, Point::new(f64::from(x) + 0.5, f64::from(y) + 0.5));
                        for (a, b) in was.into_iter().zip(is) {
                            assert!(a.abs_diff(b) <= 8, "under the copy at {x}, {y}: {was:?} became {is:?}");
                        }
                    }
                }
            }
            assert!(covered > 50, "the copy overlaps the clipped art");
        } else {
            assert_eq!(holder.children().unwrap()[0].id, path);
        }
    }
}

/// With `preserveAlpha`, the paint of a clipping layer's clipping path shows through see-through art of
/// a layer above, so the layer keeps the path. It flattens when that art multiplies, or when the flat
/// art holds art of the layer, which the stroke of the path is drawn over.
#[test]
fn preserve_alpha_keeps_a_clipping_path_that_shows_through_flat_art() {
    let _settings = settings_lock();
    for (kind, blend, keeps) in [("fill", "Normal", true), ("fill", "Multiply", false), ("stroke", "Normal", false)] {
        let case = format!("{kind}, {blend}");
        let (mut s, holder) = painted_clip_under_a_square(kind);
        let square = s.doc().unwrap().doc.layers[2].children().unwrap()[0].id;
        run(&mut s, "transparency.set", json!({"ids": [square.0], "blend": blend}));
        let before = picture(&s);

        let params = json!({"ids": [holder.0, square.0], "preserveAlpha": true});
        let mut preview = params.clone();
        preview["highlight"] = json!("allAffected");
        let affected = run(&mut s, "flattener.preview", preview)["regions"].clone();
        let listed = affected.as_array().unwrap().iter().any(|r| r["id"] == holder.0);
        assert_eq!(listed, !keeps, "{case}: {affected}");

        let (_, vector, _) = flatten(&mut s, params);
        assert!(vector > 0, "{case}");
        assert_eq!(node(&s, holder.0).clips(), keeps, "{case}: the layer keeps its clipping path");
        assert_clip_paint_shows(&before, &picture(&s), &case);
    }
}

/// A clipping layer under art that knocks out part of its paint flattens with `preserveAlpha` too, also
/// when that art knocks out art of the layer.
#[test]
fn preserve_alpha_flattens_a_clipping_path_under_knockout_art() {
    let _settings = settings_lock();
    for (case, shaped, over_art) in [
        ("knockout shape", true, false),
        ("Knockout Off group", false, false),
        ("knockout shape over art of the layer", true, true),
        ("Knockout Off group over art of the layer", false, true),
    ] {
        let (mut s, holder) = painted_clip_under_a_square("fill");
        s.edit("Art on a knockout page", |d, _| {
            d.page_knockout = true;
            if over_art {
                let art = solid_art(d, Rect::new(90.0, 70.0, 200.0, 90.0), "#0000ff", 1.0);
                d.node_mut(holder).unwrap().children_mut().unwrap().push(Arc::new(art));
            }
            let group_id = d.alloc_id();
            let children = Arc::make_mut(&mut d.layers[2]).children_mut().unwrap();
            if shaped {
                Arc::make_mut(&mut children[0]).knockout_shape = true;
            } else {
                let mut group = Node::group(group_id, std::mem::take(children));
                group.knockout = vectorcraft_doc::Knockout::Off;
                children.push(Arc::new(group));
            }
            Ok(())
        })
        .unwrap();

        let before = picture(&s);
        let above = s.doc().unwrap().doc.layers[2].id;
        flatten(&mut s, json!({"ids": [holder.0, above.0], "preserveAlpha": true}));
        assert!(!node(&s, holder.0).clips(), "{case}: the clipping path flattens with the layer's art");

        let after = picture(&s);
        // The red clip fill and blue clipped art away from the square keep their colors, and the square
        // knocks out the fill.
        for p in [Point::new(80.5, 55.5), Point::new(50.5, 80.5), Point::new(110.5, 65.5)] {
            let (was, is) = (pixel(&before, p), pixel(&after, p));
            for (a, b) in was.into_iter().zip(is) {
                assert!(a.abs_diff(b) <= 8, "{case}, at {p:?}: {was:?} became {is:?}");
            }
        }
    }
}

/// The art of [`painted_clip_under_a_square`] for `kind` with the green square at `square`, in the
/// layer under the clipping layer when `low`, and a violet square at 50% that a clipping layer on top
/// of all others clips to `clipped`. → the session and the clipping layer with the painted path.
fn painted_clip_with_clipped_art_above(kind: &str, square: Rect, low: bool, clipped: Rect) -> (Session, NodeId) {
    use craft_geom::shapes::rectangle;
    use vectorcraft_doc::{Appearance, LayerColor};

    let (mut s, holder) = painted_clip_under_a_square(kind);
    s.edit("Clipped art above", |d, _| {
        let id = d.layers[2].children().unwrap()[0].id;
        let mut lower = d.node(id).unwrap().clone();
        let NodeKind::Path { path, .. } = &mut lower.kind else { panic!("the square is a path") };
        *path = rectangle(square);
        d.remove(id)?;
        let layer = if low { 0 } else { 2 };
        Arc::make_mut(&mut d.layers[layer]).children_mut().unwrap().push(Arc::new(lower));

        let mut clip = Node::path(d.alloc_id(), rectangle(clipped), Appearance::default());
        clip.set_clipping_path(true);
        let violet = Appearance::basic(Paint::solid(Color::from_hex("#8000ff").unwrap()), Paint::None, 0.0);
        let mut art = Node::path(d.alloc_id(), rectangle(Rect::new(0.0, 0.0, 200.0, 200.0)), violet);
        art.opacity = 0.5;
        let mut top = Node::layer(d.alloc_id(), "Top", LayerColor::Preset(3));
        top.set_clips(true);
        *top.children_mut().unwrap() = vec![Arc::new(clip), Arc::new(art)];
        d.layers.push(Arc::new(top));
        Ok(())
    })
    .unwrap();
    (s, holder)
}

/// When art above a clipping layer flattens below it, the layer keeps its clipping path if the
/// stroke falls in the gap between two pieces of visible art. Either the art or its clip can
/// define the gap.
#[test]
fn a_clipping_layer_keeps_its_clipping_path_between_pieces_of_art_above() {
    use craft_geom::shapes::rectangle;

    let _settings = settings_lock();
    let square = Rect::new(100.0, 60.0, 160.0, 100.0);
    for (case, child) in [("two pieces of art", 1), ("two pieces of the clipping path", 0)] {
        let (mut s, holder) = painted_clip_with_clipped_art_above("empty interior", square, true, Rect::new(95.0, 60.0, 190.0, 100.0));
        s.edit("Two pieces", |d, _| {
            let id = d.layers[3].children().unwrap()[child].id;
            let NodeKind::Path { path, .. } = &mut d.node_mut(id).unwrap().kind else { panic!("the child is a path") };
            *path = rectangle(Rect::new(95.0, 60.0, 105.0, 100.0));
            path.subpaths.extend(rectangle(Rect::new(140.0, 60.0, 180.0, 100.0)).subpaths);
            Ok(())
        })
        .unwrap();
        let layer = node(&s, holder.0);
        let before = picture(&s);
        run(&mut s, "select.all", json!({}));
        let (_, vector, _) = flatten(&mut s, json!({}));
        assert!(vector > 0, "{case}");
        let after = node(&s, holder.0);
        assert!(after.clips(), "{case}");
        assert_eq!(after.children(), layer.children(), "{case}");
        assert!(changed(&before, &picture(&s)) < 0.01, "{case}: the picture changed");
    }
}

/// [`painted_clip_with_clipped_art_above`] with a red fill, the green square low, and with `groups` a
/// clip group in place of each clipping layer. → the session, the green square, the blue art and the
/// violet art, and what holds the fill and the blue art.
fn filled_clip_with_clipped_art_above(groups: bool, square: Rect, clipped: Rect) -> (Session, [NodeId; 3], NodeId) {
    let (mut s, _) = painted_clip_with_clipped_art_above("fill", square, true, clipped);
    let (ids, holder) = s
        .edit("Clip groups", |d, _| {
            let mut clips = vec![];
            for layer in [1, 3] {
                let mut holder = d.layers[layer].id;
                if groups {
                    holder = d.alloc_id();
                    let layer = Arc::make_mut(&mut d.layers[layer]);
                    let mut group = Node::group(holder, std::mem::take(layer.children_mut().unwrap()));
                    group.set_clips(true);
                    layer.set_clips(false);
                    layer.children_mut().unwrap().push(Arc::new(group));
                }
                clips.push(holder);
            }
            let green = d.layers[0].children().unwrap()[0].id;
            let art = |clip: NodeId| d.node(clip).unwrap().children().unwrap()[1].id;
            Ok(([green, art(clips[0]), art(clips[1])], clips[0]))
        })
        .unwrap();
    (s, ids, holder)
}

/// Flat art of see-through objects under and over a filled clip group or clipping layer whose art is
/// flattened with them stays over the fill: each object flattens in its own place.
#[test]
fn flat_art_stays_over_the_fill_of_a_clip_that_holds_art_between() {
    let _settings = settings_lock();
    for groups in [true, false] {
        for preserve_alpha in [false, true] {
            let case = format!("clip groups {groups}, preserveAlpha {preserve_alpha}");
            let (green, violet) = (Rect::new(20.0, 60.0, 60.0, 100.0), Rect::new(50.0, 60.0, 90.0, 100.0));
            let (mut s, ids, holder) = filled_clip_with_clipped_art_above(groups, green, violet);
            let clip = node(&s, holder.0);
            let before = picture(&s);

            let ids = ids.map(|id| id.0);
            let params = json!({"ids": ids, "preserveAlpha": preserve_alpha});
            let mut preview = params.clone();
            preview["highlight"] = json!("allAffected");
            let regions = run(&mut s, "flattener.preview", preview)["regions"].clone();
            let listed: Vec<u64> = regions.as_array().unwrap().iter().filter_map(|r| r["id"].as_u64()).collect();
            assert_eq!(listed, [ids[0], ids[2]], "{case}: the opaque art between is left alone");

            flatten(&mut s, params);
            assert_eq!(node(&s, holder.0), clip, "{case}");
            assert!(!exists(&s, ids[0]) && !exists(&s, ids[2]), "{case}: the see-through art was flattened");
            let after = picture(&s);
            // On the green art, the blue art, the violet art over each of the blue art and the fill, the
            // fill, and the paper.
            for (x, y) in [(30.0, 80.0), (45.0, 80.0), (55.0, 80.0), (75.0, 80.0), (105.0, 80.0), (10.0, 10.0)] {
                let (was, is) = (pixel(&before, Point::new(x, y)), pixel(&after, Point::new(x, y)));
                for (a, b) in was.into_iter().zip(is) {
                    assert!(a.abs_diff(b) <= 8, "{case}, at {x}, {y}: {was:?} became {is:?}");
                }
            }
            assert!(changed(&before, &after) < 0.01, "{case}: the picture changed");
        }
    }
}

/// Clipped and unclipped objects away from a filled clip group or clipping layer flatten together in
/// the place of the unclipped one, also when art of the filled one is flattened with them. When only
/// the unclipped object goes under the fill, the clipped one still multiplies with it.
#[test]
fn a_filled_clip_away_from_the_topmost_art_does_not_split_the_flat_art() {
    let _settings = settings_lock();
    let violet = Rect::new(150.0, 60.0, 190.0, 100.0);
    for (groups, preserve_alpha, left, blend) in [
        (true, false, 130.0, "Normal"),
        (true, true, 130.0, "Normal"),
        (false, false, 130.0, "Normal"),
        (false, true, 130.0, "Normal"),
        (true, false, 50.0, "Multiply"),
        (true, true, 50.0, "Multiply"),
        (false, false, 50.0, "Multiply"),
        (false, true, 50.0, "Multiply"),
    ] {
        let case = format!("clip groups {groups}, preserveAlpha {preserve_alpha}, green from {left}, {blend}");
        let (mut s, ids, holder) = filled_clip_with_clipped_art_above(groups, Rect::new(left, 60.0, 180.0, 100.0), violet);
        run(&mut s, "transparency.set", json!({"ids": [ids[2].0], "blend": blend}));
        let clip = node(&s, holder.0);
        let before = picture(&s);
        let (flat, vector, _) = flatten(&mut s, json!({"ids": ids.map(|id| id.0), "preserveAlpha": preserve_alpha}));
        assert!(vector > 0, "{case}");
        assert_eq!(node(&s, holder.0), clip, "{case}");
        assert!(!exists(&s, ids[0].0) && !exists(&s, ids[2].0), "{case}");
        let bottom = &s.doc().unwrap().doc.layers[0];
        let held: Vec<u64> = bottom.children().unwrap().iter().map(|c| c.id.0).collect();
        assert_eq!(held.len(), 1, "{case}: one piece of flat art");
        assert!(flat.contains(&held[0]), "{case}: {held:?} in {flat:?}");
        assert!(changed(&before, &picture(&s)) < 0.01, "{case}: the picture changed");
    }
}

/// A clip group in which a clipping path at `clip`, with fill `color` or without paint, clips `art`.
fn clip_group_of(d: &mut vectorcraft_doc::Document, clip: Rect, color: Option<&str>, art: Node) -> Arc<Node> {
    use vectorcraft_doc::Appearance;

    let paint = color.map_or_else(Appearance::default, |c| Appearance::basic(Paint::solid(Color::from_hex(c).unwrap()), Paint::None, 0.0));
    let mut path = Node::path(d.alloc_id(), craft_geom::shapes::rectangle(clip), paint);
    path.set_clipping_path(true);
    let mut group = Node::group(d.alloc_id(), vec![Arc::new(path), Arc::new(art)]);
    group.set_clips(true);
    Arc::new(group)
}

/// See-through art on top, in a clip group whose clipping path reaches over a filled clip group beside
/// it, does not cover that fill or the art in it when the art below both cannot give the flat art a
/// place under the fill. That is the case when a clip group holds the art below, or when a group
/// with opacity does. Below two filled clip groups, with art above the first that is apart from both fills,
/// the art above goes under both. An isolated group gives the flat art a place under the fill
/// and preserves the topmost art's Multiply blend with the art below.
#[test]
fn topmost_art_apart_from_a_filled_clip_does_not_cover_it() {
    let _settings = settings_lock();
    let page = Rect::new(0.0, 0.0, 200.0, 200.0);
    for (below, preserve_alpha) in [
        ("clipped", false),
        ("clipped", true),
        ("see-through", false),
        ("see-through", true),
        ("isolated", true),
        ("isolated", false),
        ("unclipped", false),
        ("unclipped", true),
    ] {
        let case = format!("art below {below}, preserveAlpha {preserve_alpha}");
        let mut s = session();
        let ids = s
            .edit("Fixture", |d, _| {
                let mut ids = vec![];
                let mut art = |d: &mut vectorcraft_doc::Document, bounds: Rect, color: &str, opacity: f32| {
                    let fill = Paint::solid(Color::from_hex(color).unwrap());
                    let look = vectorcraft_doc::Appearance::basic(fill, Paint::None, 0.0);
                    let mut n = Node::path(d.alloc_id(), craft_geom::shapes::rectangle(bounds), look);
                    n.opacity = opacity;
                    ids.push(n.id.0);
                    n
                };
                let blue = art(d, Rect::new(10.0, 20.0, 160.0, 100.0), "#0000ff", 1.0);
                let blue = match below {
                    "clipped" => clip_group_of(d, page, None, blue),
                    "see-through" => {
                        let mut group = Node::group(d.alloc_id(), vec![Arc::new(blue)]);
                        group.opacity = 0.5;
                        Arc::new(group)
                    }
                    "isolated" => {
                        let mut group = Node::group(d.alloc_id(), vec![Arc::new(blue)]);
                        group.isolate = true;
                        Arc::new(group)
                    }
                    _ => Arc::new(blue),
                };
                let red = art(d, Rect::new(75.0, 20.0, 200.0, 100.0), "#ff0000", 0.5);
                let mut all = vec![blue, clip_group_of(d, Rect::new(60.0, 30.0, 100.0, 90.0), Some("#ffe000"), red)];
                if below == "unclipped" {
                    all.push(Arc::new(art(d, Rect::new(15.0, 40.0, 45.0, 80.0), "#00c000", 0.5)));
                    let red = art(d, page, "#ff0000", 0.5);
                    all.push(clip_group_of(d, Rect::new(120.0, 30.0, 140.0, 90.0), Some("#00ffff"), red));
                }
                let mut violet = art(d, Rect::new(20.0, 30.0, 40.0, 90.0), "#8000ff", 0.5);
                if below == "isolated" {
                    violet.blend = BlendMode::Multiply;
                }
                all.push(clip_group_of(d, page, None, violet));
                *Arc::make_mut(&mut d.layers[0]).children_mut().unwrap() = all;
                Ok(ids)
            })
            .unwrap();
        let top = *ids.last().unwrap();
        let before = picture(&s);

        flatten(&mut s, json!({"ids": ids, "preserveAlpha": preserve_alpha}));
        assert!(!exists(&s, top), "{case}: the topmost art was flattened");
        let after = picture(&s);
        // On the topmost art, the art below, the fill, the art over the fill, the art below again, the
        // second fill's place, and the paper.
        for x in [30.0, 50.0, 67.0, 85.0, 110.0, 130.0, 180.0] {
            let (was, is) = (pixel(&before, Point::new(x, 60.0)), pixel(&after, Point::new(x, 60.0)));
            for (a, b) in was.into_iter().zip(is) {
                assert!(a.abs_diff(b) <= 8, "{case}, at {x}: {was:?} became {is:?}");
            }
        }
        assert!(changed(&before, &after) < 0.01, "{case}: the picture changed");
    }
}

/// An unstroked rectangle at `bounds` filled with `color`.
fn solid_art(d: &mut vectorcraft_doc::Document, bounds: Rect, color: &str, opacity: f32) -> Node {
    let look = vectorcraft_doc::Appearance::basic(Paint::solid(Color::from_hex(color).unwrap()), Paint::None, 0.0);
    let mut n = Node::path(d.alloc_id(), craft_geom::shapes::rectangle(bounds), look);
    n.opacity = opacity;
    n
}

/// Puts what `make` returns in the first layer of a new document, bottom first.
fn session_with(make: impl FnOnce(&mut vectorcraft_doc::Document) -> Vec<Arc<Node>>) -> Session {
    let mut s = session();
    s.edit("Fixture", |d, _| {
        let art = make(d);
        *Arc::make_mut(&mut d.layers[0]).children_mut().unwrap() = art;
        Ok(())
    })
    .unwrap();
    s
}

/// The objects that the preview lists as affected by flattening `s` with `params`, in paint order.
fn affected(s: &mut Session, params: &Value) -> Vec<u64> {
    let mut preview = params.clone();
    preview["highlight"] = json!("allAffected");
    let regions = run(s, "flattener.preview", preview)["regions"].clone();
    regions.as_array().unwrap().iter().filter_map(|r| r["id"].as_u64()).collect()
}

/// Flattens objects `ids` of `s`, of which the preview lists `listed` as affected: those are replaced and
/// the others stay. They become one piece of flat art. The colors at `points` stay the same.
fn assert_flattens(s: &mut Session, ids: &[NodeId], listed: &[NodeId], preserve_alpha: bool, points: &[(f64, f64)], case: &str) {
    assert_eq!(flat_pieces(s, ids, listed, preserve_alpha, points, case), 1, "{case}: one piece of flat art");
}

/// [`assert_flattens`] for any number of pieces of flat art, which it returns.
fn flat_pieces(s: &mut Session, ids: &[NodeId], listed: &[NodeId], preserve_alpha: bool, points: &[(f64, f64)], case: &str) -> usize {
    let before = picture(s);
    let params = json!({"ids": ids.iter().map(|id| id.0).collect::<Vec<_>>(), "preserveAlpha": preserve_alpha});
    assert_eq!(affected(s, &params), listed.iter().map(|id| id.0).collect::<Vec<_>>(), "{case}: the preview");

    let (flat, ..) = flatten(s, params);
    // The reply also names the objects that stay.
    let made = flat.iter().filter(|made| !ids.iter().any(|id| id.0 == **made)).count();
    for id in ids {
        assert_eq!(exists(s, id.0), !listed.contains(id), "{case}: {id:?}");
    }
    let after = picture(s);
    for &(x, y) in points {
        let (was, is) = (pixel(&before, Point::new(x, y)), pixel(&after, Point::new(x, y)));
        for (a, b) in was.into_iter().zip(is) {
            assert!(a.abs_diff(b) <= 8, "{case}, at {x}, {y}: {was:?} became {is:?}");
        }
    }
    made
}

/// See-through art over art that is not selected stays over it, and selected art below stays below it.
/// The topmost art flattens on its own then, with and without a clip group around it. When the art that
/// is not selected is elsewhere, the selected objects flatten into one piece.
#[test]
fn flat_art_does_not_pass_art_between_its_objects_that_is_not_selected() {
    let _settings = settings_lock();
    for clipped in [true, false] {
        for between in [true, false] {
            for preserve_alpha in [false, true] {
                let case = format!("clipped {clipped}, art between {between}, preserveAlpha {preserve_alpha}");
                let mut ids = vec![];
                let mut s = session_with(|d| {
                    let blue = solid_art(d, Rect::new(20.0, 20.0, 120.0, 120.0), "#0000ff", 1.0);
                    let yellow = if between { Rect::new(60.0, 60.0, 100.0, 100.0) } else { Rect::new(20.0, 140.0, 60.0, 180.0) };
                    let yellow = solid_art(d, yellow, "#ffe000", 1.0);
                    let violet = solid_art(d, Rect::new(80.0, 20.0, 160.0, 120.0), "#8000ff", 0.5);
                    ids = vec![blue.id, violet.id];
                    let violet = if clipped { clip_group_of(d, Rect::new(0.0, 0.0, 200.0, 200.0), None, violet) } else { Arc::new(violet) };
                    vec![Arc::new(blue), Arc::new(yellow), violet]
                });
                // On the blue art, the yellow art, the violet art over the blue art, and the violet art.
                let mut points = vec![(40.0, 40.0), if between { (70.0, 80.0) } else { (40.0, 160.0) }, (110.0, 40.0), (140.0, 80.0)];
                if preserve_alpha {
                    // On the violet art over the yellow art. Without `preserveAlpha`, flat art is opaque
                    // over art that is not selected.
                    points.push((90.0, 80.0));
                }
                let yellow = pixel(&picture(&s), Point::new(70.0, 80.0));
                let listed = if between { &ids[1..] } else { &ids[..] };
                assert_flattens(&mut s, &ids, listed, preserve_alpha, &points, &case);
                assert!(!between || pixel(&picture(&s), Point::new(90.0, 80.0)) != yellow, "{case}: the violet art is over the yellow art");
            }
        }
    }
}

/// Art that is not selected and multiplies with selected art in an isolated clip group still does after
/// that art flattens: the flat art stays in the group. When the two do not overlap, the selected art
/// flattens with art below the group.
#[test]
fn flat_art_keeps_the_backdrop_of_multiply_art_in_an_isolated_group() {
    let _settings = settings_lock();
    for overlaps in [true, false] {
        for preserve_alpha in [true, false] {
            let case = format!("Multiply overlaps {overlaps}, preserveAlpha {preserve_alpha}");
            let mut ids = vec![];
            let mut s = session_with(|d| {
                let blue = solid_art(d, Rect::new(20.0, 20.0, 120.0, 120.0), "#0000ff", 1.0);
                let violet = solid_art(d, Rect::new(80.0, 20.0, 160.0, 120.0), "#8000ff", 0.5);
                ids = vec![blue.id, violet.id];
                let bounds = if overlaps { Rect::new(60.0, 60.0, 100.0, 100.0) } else { Rect::new(20.0, 140.0, 60.0, 180.0) };
                let mut multiply = solid_art(d, bounds, "#ffe000", 1.0);
                multiply.blend = BlendMode::Multiply;
                let mut group = clip_group_of(d, Rect::new(0.0, 0.0, 200.0, 200.0), None, violet);
                let holder = Arc::make_mut(&mut group);
                holder.isolate = true;
                holder.children_mut().unwrap().push(Arc::new(multiply));
                vec![Arc::new(blue), group]
            });
            let mut points = vec![(40.0, 40.0), (110.0, 40.0), (140.0, 80.0), if overlaps { (70.0, 80.0) } else { (40.0, 160.0) }];
            // Opaque flat art changes the backdrop where violet meets Multiply.
            if overlaps && preserve_alpha {
                points.push((90.0, 80.0));
            }
            let listed = if overlaps { &ids[1..] } else { &ids[..] };
            assert_flattens(&mut s, &ids, listed, preserve_alpha, &points, &case);
        }
    }
}

/// The stroke of a clip group's clipping path, or its type frame when the path is type, shows under
/// see-through art above the group that is flattened with art below it. When the topmost art is away
/// from that paint, it flattens with the art below, under the clip group.
#[test]
fn flat_art_stays_over_the_paint_of_a_clipping_path_between_its_objects() {
    use vectorcraft_doc::{Appearance, CharStyle, TextKind, TextObject};

    let _settings = settings_lock();
    for (paint, over_paint) in [("stroke", true), ("stroke", false), ("type frame", true), ("type frame", false)] {
        for preserve_alpha in [false, true] {
            let case = format!("over the {paint} {over_paint}, preserveAlpha {preserve_alpha}");
            let mut ids = vec![];
            let mut s = session_with(|d| {
                let red = Paint::solid(Color::from_hex("#ff0000").unwrap());
                let clip = Rect::new(60.0, 40.0, 120.0, 120.0);
                // The green art reaches under the stroke or the frame.
                let green = solid_art(d, Rect::new(10.0, 70.0, if paint == "stroke" { 58.0 } else { 90.0 }, 90.0), "#00c000", 1.0);
                let blue = solid_art(d, Rect::new(75.0, 0.0, 200.0, 200.0), "#0000ff", 1.0);
                let right = if over_paint { 200.0 } else { 40.0 };
                let violet = solid_art(d, Rect::new(0.0, 60.0, right, 100.0), "#8000ff", 0.5);
                ids = vec![green.id, blue.id, violet.id];
                let mut group = clip_group_of(d, clip, None, blue);
                let path = Arc::make_mut(&mut Arc::make_mut(&mut group).children_mut().unwrap()[0]);
                if paint == "stroke" {
                    path.appearance = Appearance::basic(Paint::None, red, 20.0).into();
                } else {
                    // One line of letters, above the green and the violet art.
                    let mut text = TextObject::point(Point::ZERO, "HHHH", CharStyle::default());
                    text.kind = TextKind::Area { frame: craft_geom::shapes::rectangle(clip) };
                    text.type_path_paint = Some(Box::new(Appearance::basic(red, Paint::None, 0.0)));
                    *path = Node::new(path.id, NodeKind::Text(Box::new(text)));
                    path.set_clipping_path(true);
                }
                vec![Arc::new(green), group, clip_group_of(d, Rect::new(0.0, 0.0, 200.0, 200.0), None, violet)]
            });
            // On the violet art over the paper, the green art, both halves of the stroke, and the blue
            // art, and on the stroke and the blue art alone. The type frame is at the points from the
            // clipping path on.
            let points = [(5.0, 80.0), (30.0, 80.0), (53.0, 80.0), (65.0, 80.0), (90.0, 80.0), (55.0, 110.0), (90.0, 115.0), (90.0, 105.0)];
            let listed = if over_paint { vec![ids[2]] } else { vec![ids[0], ids[2]] };
            assert_flattens(&mut s, &ids, &listed, preserve_alpha, &points, &case);
        }
    }
}

/// On a knockout page, a group with Knockout Group off hides the art below it and shows its own art
/// through its see-through art. With `preserveAlpha`, selected art below the group and in it stays on its
/// side of the group, so art in the group that is not selected still shows only the art in the group.
#[test]
fn flat_art_does_not_enter_or_leave_a_group_that_ends_a_knockout() {
    let _settings = settings_lock();
    let mut ids = vec![];
    let mut s = session();
    s.edit("Fixture", |d, _| {
        d.page_knockout = true;
        let blue = solid_art(d, Rect::new(20.0, 40.0, 120.0, 100.0), "#0000ff", 1.0);
        let violet = solid_art(d, Rect::new(60.0, 60.0, 160.0, 90.0), "#8000ff", 0.5);
        let yellow = solid_art(d, Rect::new(100.0, 40.0, 180.0, 110.0), "#ffe000", 0.5);
        ids = vec![blue.id, violet.id];
        let mut group = Node::group(d.alloc_id(), vec![Arc::new(violet), Arc::new(yellow)]);
        group.knockout = vectorcraft_doc::Knockout::Off;
        *Arc::make_mut(&mut d.layers[0]).children_mut().unwrap() = vec![Arc::new(blue), Arc::new(group)];
        Ok(())
    })
    .unwrap();
    // On the blue art, the yellow art over it, the violet art over it, all three, the yellow art over the
    // violet art, and the yellow art alone.
    let points = [(30.0, 50.0), (110.0, 50.0), (80.0, 75.0), (110.0, 75.0), (140.0, 75.0), (170.0, 100.0)];
    assert_flattens(&mut s, &ids, &ids[1..], true, &points, "a group with Knockout Group off");
}

/// In a group with Knockout Group on, see-through art over art that is not selected flattens apart from
/// selected art below and still hides it.
#[test]
fn art_split_in_a_knockout_group_hides_the_selected_art_below_it() {
    let _settings = settings_lock();
    let mut ids = vec![];
    let mut s = session_with(|d| {
        let blue = solid_art(d, Rect::new(20.0, 20.0, 120.0, 120.0), "#0000ff", 1.0);
        let yellow = solid_art(d, Rect::new(60.0, 60.0, 100.0, 100.0), "#ffe000", 1.0);
        let violet = solid_art(d, Rect::new(80.0, 20.0, 160.0, 120.0), "#8000ff", 0.5);
        ids = vec![blue.id, violet.id];
        let mut group = Node::group(d.alloc_id(), vec![Arc::new(blue), Arc::new(yellow), Arc::new(violet)]);
        group.knockout = vectorcraft_doc::Knockout::On;
        vec![Arc::new(group)]
    });
    let before = picture(&s);
    assert_eq!(pixel(&before, Point::new(110.0, 40.0)), pixel(&before, Point::new(140.0, 80.0)), "the violet art hides the blue art");
    // The blue art, the yellow art, and the violet art over each of them and alone.
    let points = [(40.0, 40.0), (70.0, 80.0), (110.0, 40.0), (90.0, 80.0), (140.0, 80.0)];
    assert_flattens(&mut s, &ids, &ids[1..], false, &points, "a knockout group");
}

/// See-through objects that overlap on a knockout page keep their colors in flat art and in files
/// without transparency: each one hides those below it. A group with Knockout Group off, a group with
/// Knockout Group on and a clip group draw what they hold as one object of the page, and the objects of
/// a neutral group are objects of the page themselves.
#[test]
fn overlapping_art_on_a_knockout_page_keeps_its_colors() {
    use vectorcraft_doc::Knockout;

    let _settings = settings_lock();
    for kind in ["no group", "neutral", "off", "on", "clip group"] {
        for preserve_alpha in [false, true] {
            let case = format!("{kind}, preserveAlpha {preserve_alpha}");
            let mut ids = vec![];
            let mut s = session();
            s.edit("Fixture", |d, _| {
                d.page_knockout = true;
                let blue = solid_art(d, Rect::new(20.0, 40.0, 180.0, 80.0), "#0000ff", 0.5);
                let red = solid_art(d, Rect::new(40.0, 20.0, 120.0, 100.0), "#ff0000", 0.5);
                let green = solid_art(d, Rect::new(80.0, 60.0, 160.0, 140.0), "#00c000", 0.5);
                ids = vec![blue.id.0, red.id.0, green.id.0];
                let mut art = vec![Arc::new(blue), Arc::new(red), Arc::new(green)];
                if kind != "no group" {
                    let mut group = Node::group(d.alloc_id(), art.split_off(1));
                    match kind {
                        "off" => group.knockout = Knockout::Off,
                        "on" => group.knockout = Knockout::On,
                        "clip group" => {
                            let mut path = solid_art(d, Rect::new(10.0, 10.0, 190.0, 190.0), "#000000", 1.0);
                            path.appearance = vectorcraft_doc::Appearance::default().into();
                            path.set_clipping_path(true);
                            group.children_mut().unwrap().insert(0, Arc::new(path));
                            group.set_clips(true);
                        }
                        _ => {}
                    }
                    art.push(Arc::new(group));
                }
                *Arc::make_mut(&mut d.layers[0]).children_mut().unwrap() = art;
                Ok(())
            })
            .unwrap();
            let before = picture(&s);
            let at = |picture: &Rendered, x: f64, y: f64| pixel(picture, Point::new(x, y));
            // The green art over the red art, and alone.
            let over = at(&before, 100.0, 90.0);
            assert_eq!(over == at(&before, 140.0, 120.0), kind != "off", "{case}: the red art shows through only without knockout");
            // The blue, red and green art alone, each two of them, all three, and the paper.
            let points = [(30.0, 50.0), (60.0, 90.0), (140.0, 120.0), (60.0, 50.0), (140.0, 70.0), (100.0, 90.0), (100.0, 70.0), (190.0, 190.0)];
            let same = |after: &Rendered, what: &str| {
                for (x, y) in points {
                    let (was, is) = (at(&before, x, y), at(after, x, y));
                    for (a, b) in was.into_iter().zip(is) {
                        assert!(a.abs_diff(b) <= 8, "{case}, {what}, at {x}, {y}: {was:?} became {is:?}");
                    }
                }
            };
            if !preserve_alpha {
                for (format, file) in files_without_transparency(&mut s) {
                    same(&Renderer::new().render_region(&file, Rect::new(0.0, 0.0, 200.0, 200.0), 1.0, true), format);
                }
            }
            flatten(&mut s, json!({"ids": ids, "preserveAlpha": preserve_alpha}));
            assert_eq!(ids.iter().filter(|id| exists(&s, **id)).count(), 0, "{case}: the objects are replaced");
            same(&picture(&s), "flattened");
        }
    }
}

/// The art of an opacity mask or a pattern that is being edited is drawn apart from the page, so Page
/// Knockout Group does not make its objects knock each other out when they flatten or become an image.
#[test]
fn art_that_is_edited_apart_from_a_knockout_page_flattens_without_knockout() {
    let _settings = settings_lock();
    for command in ["regions", "image", "object.rasterize"] {
        for pattern in [false, true] {
            let case = format!("{command}, in a pattern: {pattern}");
            let mut s = session();
            run(&mut s, "transparency.togglePageKnockoutGroup", json!({"value": true}));
            // The object with the mask shows where the mask is light. The tile has a white square.
            let base = rect(&mut s, 0.0, 0.0, 200.0, 200.0, if pattern { "#ffffff" } else { "#000000" });
            let (make, params) = if pattern {
                ("object.pattern.make", json!({"ids": [base], "name": "Tile"}))
            } else {
                ("transparency.makeOpacityMask", json!({"ids": [base]}))
            };
            run(&mut s, make, params);
            let mut ids = vec![];
            s.edit("Fixture", |d, _| {
                let edited = [d.mask_edit.map(|m| m.layer), d.pattern_edit.as_ref().map(|p| p.layer)];
                let layer = edited.into_iter().flatten().next().unwrap();
                let cyan = solid_art(d, Rect::new(20.0, 40.0, 120.0, 100.0), "#00ffff", 0.5);
                let gray = solid_art(d, Rect::new(80.0, 60.0, 180.0, 140.0), "#808080", 0.5);
                ids = vec![cyan.id.0, gray.id.0];
                for n in [cyan, gray] {
                    d.insert(Some(layer), usize::MAX, n).unwrap();
                }
                Ok(())
            })
            .unwrap();
            // The cyan art alone, the gray art over it, and the gray art alone.
            let colors = |s: &Session| {
                let picture = picture(s);
                [(40.0, 60.0), (100.0, 80.0), (150.0, 120.0)].map(|(x, y)| pixel(&picture, Point::new(x, y)))
            };
            let apart = |a: [u8; 3], b: [u8; 3]| a.into_iter().zip(b).map(|(a, b)| a.abs_diff(b)).max().unwrap();
            let before = colors(&s);
            assert!(apart(before[1], before[2]) > 16, "{case}: the cyan art shows through the gray art: {before:?}");
            match command {
                "regions" => _ = flatten(&mut s, json!({"ids": ids, "preserveAlpha": true})),
                "image" => _ = flatten(&mut s, json!({"ids": ids, "preserveAlpha": true, "balance": 0})),
                _ => _ = run(&mut s, command, json!({"ids": ids, "ppi": 72, "background": "transparent"})),
            }
            assert_eq!(ids.iter().filter(|id| exists(&s, **id)).count(), 0, "{case}: the objects are replaced");
            let after = colors(&s);
            for (was, is) in before.into_iter().zip(after) {
                assert!(apart(was, is) <= 8, "{case}: {before:?} became {after:?}");
            }
        }
    }
}

/// Objects rasterized without the group they are in keep the knockout of that group: in a pattern that is
/// being edited on a knockout page, where only the groups of the pattern count, and on a plain page.
#[test]
fn rasterized_objects_keep_the_knockout_of_the_groups_around_them() {
    use vectorcraft_doc::Knockout;

    let _settings = settings_lock();
    for pattern in [false, true] {
        for (outer, inner, knocks_out) in [
            (Knockout::On, Knockout::Neutral, true),
            (Knockout::On, Knockout::Off, false),
            (Knockout::Off, Knockout::On, true),
            (Knockout::Neutral, Knockout::Neutral, false),
        ] {
            let case = format!("{inner:?} in {outer:?}, in a pattern: {pattern}");
            let mut s = session();
            if pattern {
                run(&mut s, "transparency.togglePageKnockoutGroup", json!({"value": true}));
                let base = rect(&mut s, 0.0, 0.0, 200.0, 200.0, "#ffffff");
                run(&mut s, "object.pattern.make", json!({"ids": [base], "name": "Tile"}));
            }
            let mut ids = vec![];
            s.edit("Fixture", |d, _| {
                let layer = d.pattern_edit.as_ref().map_or(d.layers[0].id, |p| p.layer);
                let cyan = solid_art(d, Rect::new(20.0, 40.0, 120.0, 100.0), "#00ffff", 0.5);
                let gray = solid_art(d, Rect::new(80.0, 60.0, 180.0, 140.0), "#808080", 0.5);
                ids = vec![cyan.id.0, gray.id.0];
                let mut group = Node::group(d.alloc_id(), vec![Arc::new(cyan), Arc::new(gray)]);
                group.knockout = inner;
                let mut group = Node::group(d.alloc_id(), vec![Arc::new(group)]);
                group.knockout = outer;
                d.insert(Some(layer), usize::MAX, group).unwrap();
                Ok(())
            })
            .unwrap();
            // The cyan art alone, the gray art over it, and the gray art alone.
            let points = [(40.0, 60.0), (100.0, 80.0), (150.0, 120.0)];
            let before = colors_at(&s, &points);
            assert_eq!(color_distance(before[1], before[2]) <= 2, knocks_out, "{case}: {before:?}");
            run(&mut s, "object.rasterize", json!({"ids": ids, "ppi": 72, "background": "transparent"}));
            assert!(!ids.iter().any(|id| exists(&s, *id)), "{case}: the objects are replaced");
            let after = colors_at(&s, &points);
            assert!(before.iter().zip(&after).all(|(a, b)| color_distance(*a, *b) <= 8), "{case}: {before:?} became {after:?}");
        }
    }
}

/// A clip group with two overlapping objects at 50%, `top` down the page, whose clipping path has a gradient
/// stroke that its Transform effect copies.
fn clip_with_copied_strokes(d: &mut vectorcraft_doc::Document, top: f64) -> Node {
    use vectorcraft_color::{Gradient, GradientKind, GradientPaint, GradientStop};

    let stops = ["#ff0000", "#0000ff"].into_iter().zip([0.0, 1.0]).map(|(hex, at)| GradientStop::new(at, Color::from_hex(hex).unwrap()));
    let gradient = GradientPaint::new(Gradient::new(GradientKind::Linear, stops.collect()));
    let mut look = vectorcraft_doc::Appearance::basic(Paint::None, Paint::Gradient(Box::new(gradient)), 2.0);
    let params = json!({"moveH": 4, "copies": 1});
    look.effects.push(vectorcraft_doc::Effect { id: "distort.transform".into(), params, visible: true });
    let clip = Node::path(d.alloc_id(), craft_geom::shapes::rectangle(Rect::new(10.0, top, 180.0, top + 80.0)), look);
    let cyan = solid_art(d, Rect::new(20.0, top + 10.0, 120.0, top + 50.0), "#00ffff", 0.5);
    let gray = solid_art(d, Rect::new(80.0, top + 30.0, 170.0, top + 70.0), "#808080", 0.5);
    let children = [clip, cyan, gray].into_iter().map(Arc::new).collect();
    Node::new(d.alloc_id(), NodeKind::Group { children, clip: true })
}

/// The objects in a clip group whose clipping path paints the copies of a Transform effect knock each other out
/// after flattening where the page, the layer and the group around the clip group make them do so, and nowhere
/// else, also beside another clip group where that is different.
#[test]
fn flattened_clip_groups_keep_the_knockout_around_them() {
    use vectorcraft_doc::Knockout;

    let _settings = settings_lock();
    for (page, layer, group) in [
        (false, Knockout::On, Knockout::Neutral),
        (false, Knockout::Neutral, Knockout::On),
        (true, Knockout::Off, Knockout::Neutral),
        (true, Knockout::Neutral, Knockout::Off),
        (false, Knockout::Neutral, Knockout::Neutral),
    ] {
        for both in [false, true] {
            let case = format!("page {page}, layer {layer:?}, group {group:?}, both flattened: {both}");
            let mut ids = vec![];
            let mut s = session_with(|d| {
                d.page_knockout = page;
                Arc::make_mut(&mut d.layers[0]).knockout = layer;
                let (inside, beside) = (clip_with_copied_strokes(d, 10.0), clip_with_copied_strokes(d, 110.0));
                ids = vec![inside.id.0, beside.id.0];
                let mut around = Node::group(d.alloc_id(), vec![Arc::new(inside)]);
                around.knockout = group;
                vec![Arc::new(around), Arc::new(beside)]
            });
            ids.truncate(1 + usize::from(both));
            // In each clip group, the cyan art alone, the gray art over it, and the gray art alone.
            let points = [10.0, 110.0].map(|top| [(40.0, top + 20.0), (100.0, top + 40.0), (150.0, top + 60.0)]).concat();
            let before = colors_at(&s, &points);
            let beside = layer.resolve(page);
            for (at, knocks_out) in [(0, group.resolve(beside)), (3, beside)] {
                assert_eq!(color_distance(before[at + 1], before[at + 2]) <= 2, knocks_out, "{case}: {before:?}");
            }
            let groups = |s: &Session| ids.iter().map(|&id| s.doc().unwrap().doc.node(NodeId(id)).cloned()).collect::<Vec<_>>();
            let whole = groups(&s);
            _ = flatten(&mut s, json!({"ids": ids, "preserveAlpha": true}));
            let flattened = whole.iter().zip(&groups(&s)).filter(|(old, new)| old.is_some() && old != new).count();
            assert_eq!(flattened, 1 + usize::from(both), "{case}: each selected clip group is flattened");
            let after = colors_at(&s, &points);
            assert_eq!((before.len(), after.len()), (6, 6), "{case}");
            assert!(before.iter().zip(&after).all(|(a, b)| color_distance(*a, *b) <= 8), "{case}: {before:?} became {after:?}");
        }
    }
}

/// Two objects of a group and one above the group become one image. The knockout of the group holds for
/// its own objects alone, and that of the page for the group and the object above it.
#[test]
fn objects_in_and_above_a_group_rasterize_with_the_knockout_of_each() {
    use vectorcraft_doc::Knockout;

    let _settings = settings_lock();
    for (page, knockout) in [(false, Knockout::On), (true, Knockout::Off)] {
        let case = format!("page knockout {page}, Knockout Group {knockout:?}");
        let mut ids = vec![];
        let mut s = session_with(|d| {
            d.page_knockout = page;
            let cyan = solid_art(d, Rect::new(20.0, 40.0, 120.0, 100.0), "#00ffff", 0.5);
            let gray = solid_art(d, Rect::new(80.0, 60.0, 180.0, 140.0), "#808080", 0.5);
            let red = solid_art(d, Rect::new(30.0, 80.0, 150.0, 95.0), "#ff0000", 0.5);
            ids = vec![cyan.id.0, gray.id.0, red.id.0];
            let mut group = Node::group(d.alloc_id(), vec![Arc::new(cyan), Arc::new(gray)]);
            group.knockout = knockout;
            vec![Arc::new(group), Arc::new(red)]
        });
        // The cyan art, the gray art over it, the gray art, and the red art over each of those.
        let points = [(25.0, 50.0), (100.0, 70.0), (170.0, 120.0), (60.0, 88.0), (100.0, 88.0), (140.0, 88.0)];
        let before = colors_at(&s, &points);
        assert_eq!(color_distance(before[1], before[2]) <= 2, !page, "{case}, in the group: {before:?}");
        assert_eq!(color_distance(before[3], before[5]) <= 2, page, "{case}, above the group: {before:?}");
        run(&mut s, "object.rasterize", json!({"ids": ids, "ppi": 72, "background": "transparent"}));
        let after = colors_at(&s, &points);
        assert!(before.iter().zip(&after).all(|(a, b)| color_distance(*a, *b) <= 8), "{case}: {before:?} became {after:?}");
    }
}

/// An object of a knockout group in another one rasterizes as part of its group: the art below shows through
/// the group as much as through the object, also when both groups knock out their members.
#[test]
fn a_rasterized_object_removes_what_the_knockout_group_it_is_in_removes() {
    use vectorcraft_doc::Knockout;

    let _settings = settings_lock();
    for (group_shape, own_shape) in [(false, false), (false, true), (true, false), (true, true)] {
        let mut ids = vec![];
        let mut s = session_with(|d| {
            let red = solid_art(d, Rect::new(20.0, 40.0, 120.0, 100.0), "#ff0000", 1.0);
            let mut green = solid_art(d, Rect::new(80.0, 60.0, 180.0, 140.0), "#00ff00", 0.5);
            green.knockout_shape = own_shape;
            ids = vec![red.id.0, green.id.0];
            let mut inner = Node::group(d.alloc_id(), vec![Arc::new(green)]);
            (inner.knockout, inner.knockout_shape) = (Knockout::On, group_shape);
            let mut outer = Node::group(d.alloc_id(), vec![Arc::new(red), Arc::new(inner)]);
            outer.knockout = Knockout::On;
            vec![Arc::new(outer)]
        });
        // The red art alone, the green art over it, and the green art alone.
        let points = [(40.0, 60.0), (100.0, 80.0), (150.0, 120.0)];
        let before = colors_at(&s, &points);
        run(&mut s, "object.rasterize", json!({"ids": ids, "ppi": 72, "background": "transparent"}));
        let after = colors_at(&s, &points);
        let case = format!("shape of the group {group_shape}, of the object {own_shape}");
        assert!(before.iter().zip(&after).all(|(a, b)| color_distance(*a, *b) <= 8), "{case}: {before:?} became {after:?}");
        // On its own in the outer group the object would remove all of the red art.
        assert!(color_distance(before[1], before[2]) > 50, "{case}: the red art shows through: {before:?}");
    }
}

/// Vector Halftone reads objects with the knockout of the group they are in: nearly clear white art over
/// black art leaves nothing dark in a knockout group, also with a white object outside the group.
#[test]
fn halftoned_objects_keep_the_knockout_of_the_group_around_them() {
    use vectorcraft_doc::Knockout;

    let _settings = settings_lock();
    for (knockout, beside) in [(Knockout::On, false), (Knockout::On, true), (Knockout::Off, false), (Knockout::Off, true)] {
        let mut ids = vec![];
        let mut s = session_with(|d| {
            let black = solid_art(d, Rect::new(40.0, 40.0, 120.0, 120.0), "#000000", 1.0);
            let white = solid_art(d, Rect::new(30.0, 30.0, 130.0, 130.0), "#ffffff", 0.01);
            ids = vec![black.id.0, white.id.0];
            let mut group = Node::group(d.alloc_id(), vec![Arc::new(black), Arc::new(white)]);
            group.knockout = knockout;
            let mut art = vec![Arc::new(group)];
            if beside {
                let other = solid_art(d, Rect::new(150.0, 40.0, 190.0, 80.0), "#ffffff", 1.0);
                ids.push(other.id.0);
                art.push(Arc::new(other));
            }
            art
        });
        run(&mut s, "select.set", json!({"ids": ids}));
        let made = s.execute("object.vectorHalftone", &json!({"frequency": 18}));
        match made {
            Ok(_) => assert_eq!(knockout, Knockout::Off, "beside other art: {beside}: the black art is knocked out"),
            Err(e) => {
                assert!(knockout == Knockout::On && e.to_string().contains("too light"), "{knockout:?}, beside other art: {beside}: {e}");
            }
        }
    }
}

/// The colors of the document over white at `points`.
fn colors_at(s: &Session, points: &[(f64, f64)]) -> Vec<[u8; 3]> {
    let picture = picture(s);
    points.iter().map(|&(x, y)| pixel(&picture, Point::new(x, y))).collect()
}

/// The largest difference between `a` and `b` in one channel.
fn color_distance(a: [u8; 3], b: [u8; 3]) -> u8 {
    a.into_iter().zip(b).map(|(a, b)| a.abs_diff(b)).max().unwrap()
}

/// An object of the page and one of an opacity mask that is being edited overlap. Each flattens in its
/// own layer, so that no art of the page goes into the mask. An opaque object of the page that only the
/// art of the mask touches stays as it is.
#[test]
fn art_of_the_page_and_of_an_edited_mask_flatten_apart() {
    let _settings = settings_lock();
    for knockout in [false, true] {
        let mut s = session();
        run(&mut s, "transparency.togglePageKnockoutGroup", json!({"value": knockout}));
        let base = rect(&mut s, 0.0, 0.0, 200.0, 200.0, "#000000");
        run(&mut s, "transparency.makeOpacityMask", json!({"ids": [base]}));
        let mut ids = [0; 3];
        s.edit("Fixture", |d, _| {
            let mask = d.mask_edit.unwrap().layer;
            let page = d.layer_of(NodeId(base)).unwrap();
            let red = solid_art(d, Rect::new(20.0, 40.0, 120.0, 100.0), "#ff0000", 0.5);
            let blue = solid_art(d, Rect::new(150.0, 40.0, 190.0, 100.0), "#0000ff", 1.0);
            let gray = solid_art(d, Rect::new(80.0, 60.0, 180.0, 140.0), "#808080", 0.5);
            ids = [red.id.0, blue.id.0, gray.id.0];
            d.insert(Some(page), usize::MAX, red).unwrap();
            d.insert(Some(page), usize::MAX, blue).unwrap();
            d.insert(Some(mask), usize::MAX, gray).unwrap();
            Ok(())
        })
        .unwrap();
        flatten(&mut s, json!({"ids": ids}));
        assert_eq!(ids.map(|id| exists(&s, id)), [false, true, false], "page knockout {knockout}: the see-through objects are replaced");
        let d = &s.doc().unwrap().doc;
        let objects = [d.layer_of(NodeId(base)).unwrap(), d.mask_edit.unwrap().layer].map(|l| d.node(l).unwrap().children().unwrap().len());
        assert_eq!(objects, [3, 1], "page knockout {knockout}: the masked object, flat art and the opaque object, and flat art in the mask");
    }
}

/// On a knockout page, see-through art whose opacity defines its knockout shape shows the art below it.
/// Its flat art does too, over selected art in a group with Knockout Group off or on, and so does that of
/// a plain group that holds such art.
#[test]
fn flat_art_keeps_a_knockout_shape_that_follows_its_opacity() {
    use vectorcraft_doc::Knockout;

    let _settings = settings_lock();
    for knockout in [Knockout::Off, Knockout::On] {
        for grouped in [false, true] {
            for preserve_alpha in [false, true] {
                let case = format!("Knockout Group {knockout:?}, in a group {grouped}, preserveAlpha {preserve_alpha}");
                let mut ids = vec![];
                let mut s = session_with(|d| {
                    d.page_knockout = true;
                    let blue = solid_art(d, Rect::new(20.0, 40.0, 120.0, 100.0), "#0000ff", 1.0);
                    let blue_id = blue.id;
                    let mut red = solid_art(d, Rect::new(60.0, 60.0, 160.0, 90.0), "#ff0000", 0.5);
                    red.knockout_shape = true;
                    let mut group = Node::group(d.alloc_id(), vec![Arc::new(blue)]);
                    group.knockout = knockout;
                    let red = if grouped { Node::group(d.alloc_id(), vec![Arc::new(red)]) } else { red };
                    ids = vec![blue_id, red.id];
                    vec![Arc::new(group), Arc::new(red)]
                });
                // On the blue art, the red art over it, and the red art alone.
                let points = [(30.0, 50.0), (80.0, 75.0), (140.0, 75.0)];
                assert_flattens(&mut s, &ids, &ids[1..], preserve_alpha, &points, &case);
            }
        }
    }
}

/// On a knockout page, art with a see-through fill shows the art below it through the fill, and so does its
/// flat art, over selected art in a group with Knockout Group off or on, and when a plain group holds it.
#[test]
fn flat_art_of_a_see_through_fill_shows_the_art_below_it_on_a_knockout_page() {
    use vectorcraft_doc::Knockout;

    let _settings = settings_lock();
    for knockout in [Knockout::Off, Knockout::On] {
        for grouped in [false, true] {
            for preserve_alpha in [false, true] {
                let case = format!("Knockout Group {knockout:?}, in a group {grouped}, preserveAlpha {preserve_alpha}");
                let mut ids = vec![];
                let mut s = session_with(|d| {
                    d.page_knockout = true;
                    let blue = solid_art(d, Rect::new(20.0, 40.0, 120.0, 100.0), "#0000ff", 1.0);
                    let blue_id = blue.id;
                    let mut red = solid_art(d, Rect::new(60.0, 60.0, 160.0, 90.0), "#ff0000", 1.0);
                    red.appearance.fill_mut().unwrap().opacity = 0.5;
                    let mut group = Node::group(d.alloc_id(), vec![Arc::new(blue)]);
                    group.knockout = knockout;
                    let red = if grouped { Node::group(d.alloc_id(), vec![Arc::new(red)]) } else { red };
                    ids = vec![blue_id, red.id];
                    vec![Arc::new(group), Arc::new(red)]
                });
                let [over_blue, alone] = [(80.0, 75.0), (140.0, 75.0)].map(|(x, y)| pixel(&picture(&s), Point::new(x, y)));
                assert_ne!(over_blue, alone, "{case}: the blue art shows through the fill");
                // On the blue art, the red art over it, and the red art alone.
                let points = [(30.0, 50.0), (80.0, 75.0), (140.0, 75.0)];
                assert_flattens(&mut s, &ids, &ids[1..], preserve_alpha, &points, &case);
            }
        }
    }
}

/// On a knockout page, art at 50% opacity in an isolated group is one element with that group, so the art
/// below shows through it. Without `preserveAlpha` its flat art has the colors of both, also when it
/// flattens apart from the art below, which is in a group with Knockout Group off.
#[test]
fn flat_art_in_an_isolated_group_shows_the_art_below_it_on_a_knockout_page() {
    let _settings = settings_lock();
    let mut ids = vec![];
    let mut s = session_with(|d| {
        d.page_knockout = true;
        let blue = solid_art(d, Rect::new(20.0, 40.0, 120.0, 100.0), "#0000ff", 1.0);
        let red = solid_art(d, Rect::new(60.0, 60.0, 160.0, 90.0), "#ff0000", 0.5);
        ids = vec![blue.id, red.id];
        let mut below = Node::group(d.alloc_id(), vec![Arc::new(blue)]);
        below.knockout = vectorcraft_doc::Knockout::Off;
        let mut group = Node::group(d.alloc_id(), vec![Arc::new(red)]);
        group.isolate = true;
        vec![Arc::new(below), Arc::new(group)]
    });
    let [over_blue, alone] = [(80.0, 75.0), (140.0, 75.0)].map(|(x, y)| pixel(&picture(&s), Point::new(x, y)));
    assert_ne!(over_blue, alone, "the blue art shows through the group");
    // On the blue art, the red art over it, and the red art alone.
    assert_flattens(&mut s, &ids, &ids[1..], false, &[(30.0, 50.0), (80.0, 75.0), (140.0, 75.0)], "isolated group");
}

/// In a knockout group, see-through art whose opacity defines its knockout shape shows the selected art
/// below it, and so does its flat art when it flattens apart from that art, also together with opaque art
/// over it.
#[test]
fn art_split_in_a_knockout_group_keeps_a_knockout_shape() {
    let _settings = settings_lock();
    // At 0% opacity the yellow art still removes the blue art below it.
    for (opacity, opaque_over, preserve_alpha) in
        [(1.0, false, false), (1.0, false, true), (1.0, true, false), (1.0, true, true), (0.0, false, false)]
    {
        let case = format!("yellow art at opacity {opacity}, opaque art over it {opaque_over}, preserveAlpha {preserve_alpha}");
        let mut ids = vec![];
        let mut s = session_with(|d| {
            let blue = solid_art(d, Rect::new(20.0, 20.0, 120.0, 120.0), "#0000ff", 1.0);
            let yellow = solid_art(d, Rect::new(60.0, 60.0, 100.0, 100.0), "#ffe000", opacity);
            let mut red = solid_art(d, Rect::new(80.0, 20.0, 160.0, 120.0), "#ff0000", 0.5);
            red.knockout_shape = true;
            ids = vec![blue.id, red.id];
            let mut art = vec![blue, yellow, red];
            if opaque_over {
                let green = solid_art(d, Rect::new(90.0, 70.0, 180.0, 110.0), "#00a000", 1.0);
                ids.push(green.id);
                art.push(green);
            }
            let mut group = Node::group(d.alloc_id(), art.into_iter().map(Arc::new).collect());
            group.knockout = vectorcraft_doc::Knockout::On;
            vec![Arc::new(group)]
        });
        // The blue art, the yellow art, the red art over the blue art, the red art alone, and the place
        // of the green art over both and alone.
        let points = [(40.0, 40.0), (70.0, 80.0), (110.0, 40.0), (140.0, 40.0), (110.0, 90.0), (170.0, 90.0)];
        assert_flattens(&mut s, &ids, &ids[1..], preserve_alpha, &points, &case);
    }
}

/// In a knockout group, see-through art that hides the selected art below it whole does not change that
/// art where only art whose opacity defines its knockout shape is over it, whichever of the two is on top.
#[test]
fn art_that_knocks_out_in_two_ways_flattens_as_it_shows() {
    let _settings = settings_lock();
    for shaped_on_top in [false, true] {
        for preserve_alpha in [false, true] {
            let case = format!("shaped on top {shaped_on_top}, preserveAlpha {preserve_alpha}");
            let mut ids = vec![];
            let mut s = session_with(|d| {
                let blue = solid_art(d, Rect::new(20.0, 20.0, 120.0, 120.0), "#0000ff", 1.0);
                let yellow = solid_art(d, Rect::new(60.0, 60.0, 100.0, 100.0), "#ffe000", 1.0);
                let mut red = solid_art(d, Rect::new(80.0, 20.0, 160.0, 120.0), "#ff0000", 0.5);
                red.knockout_shape = true;
                let green = solid_art(d, Rect::new(90.0, 70.0, 180.0, 110.0), "#00a000", 0.5);
                // Opaque art over the red art alone hides the same art in both ways.
                let purple = solid_art(d, Rect::new(145.0, 25.0, 170.0, 60.0), "#800080", 1.0);
                ids = vec![blue.id, red.id, green.id, purple.id];
                let mut over = vec![Arc::new(red), Arc::new(green)];
                if shaped_on_top {
                    over.reverse();
                }
                over.push(Arc::new(purple));
                let mut group = Node::group(d.alloc_id(), [vec![Arc::new(blue), Arc::new(yellow)], over].concat());
                group.knockout = vectorcraft_doc::Knockout::On;
                vec![Arc::new(group)]
            });
            let before = picture(&s);
            flatten(&mut s, json!({"ids": ids.iter().map(|id| id.0).collect::<Vec<_>>(), "preserveAlpha": preserve_alpha}));
            for id in &ids[1..3] {
                assert!(!exists(&s, id.0), "{case}: {id:?} is replaced");
            }
            let after = picture(&s);
            // The purple art, the blue art, the yellow art, the red art over the blue art and alone, the
            // green art alone, and both over the blue art and over the paper.
            for (x, y) in
                [(155.0, 40.0), (40.0, 40.0), (70.0, 80.0), (110.0, 40.0), (110.0, 115.0), (140.0, 40.0), (170.0, 90.0), (110.0, 90.0), (140.0, 90.0)]
            {
                let (was, is) = (pixel(&before, Point::new(x, y)), pixel(&after, Point::new(x, y)));
                let most = was.into_iter().zip(is).map(|(a, b)| a.abs_diff(b)).max();
                assert!(most.is_some_and(|d| d <= 8), "{case}, at {x}, {y}: {was:?} became {is:?}");
            }
        }
    }
}

/// A selected plain group in a knockout group holds see-through art of both kinds, one of them in a group
/// inside it. Each kind hides the selected art below as it did, and the group stays around the flat art.
/// With opaque art in the place of the art that hides whole, the group is replaced as one object.
#[test]
fn a_group_whose_objects_knock_out_in_two_ways_flattens_as_it_shows() {
    let _settings = settings_lock();
    for (shaped_on_top, green_opacity) in [(false, 0.5), (true, 0.5), (false, 1.0), (true, 1.0)] {
        for preserve_alpha in [false, true] {
            let case = format!("shaped on top {shaped_on_top}, green opacity {green_opacity}, preserveAlpha {preserve_alpha}");
            let (mut ids, mut members) = (vec![], vec![]);
            let mut s = session_with(|d| {
                let blue = solid_art(d, Rect::new(20.0, 20.0, 120.0, 120.0), "#0000ff", 1.0);
                let yellow = solid_art(d, Rect::new(60.0, 60.0, 100.0, 100.0), "#ffe000", 1.0);
                let mut red = solid_art(d, Rect::new(80.0, 20.0, 160.0, 120.0), "#ff0000", 0.5);
                red.knockout_shape = true;
                let green = solid_art(d, Rect::new(90.0, 70.0, 180.0, 110.0), "#00a000", green_opacity);
                members = vec![red.id, green.id];
                let green = Node::group(d.alloc_id(), vec![Arc::new(green)]);
                let mut over = vec![Arc::new(red), Arc::new(green)];
                if shaped_on_top {
                    over.reverse();
                }
                let over = Node::group(d.alloc_id(), over);
                ids = vec![blue.id, over.id];
                let mut group = Node::group(d.alloc_id(), [blue, yellow, over].map(Arc::new).to_vec());
                group.knockout = vectorcraft_doc::Knockout::On;
                vec![Arc::new(group)]
            });
            // The blue art, the yellow art, the red art over the blue art and alone, the green art alone, and
            // both over the blue art and over the paper.
            let points = [(40.0, 40.0), (70.0, 80.0), (110.0, 40.0), (140.0, 40.0), (170.0, 90.0), (110.0, 90.0), (140.0, 90.0)];
            let before = colors_at(&s, &points);
            assert_ne!(before[2], before[3], "{case}: the blue art shows through the red art");
            let params = json!({"ids": ids.iter().map(|id| id.0).collect::<Vec<_>>(), "preserveAlpha": preserve_alpha});
            let opened = green_opacity < 1.0;
            let mut listed = if opened { vec![members[0].0, members[1].0] } else { vec![ids[1].0] };
            if shaped_on_top {
                listed.reverse();
            }
            assert_eq!(affected(&mut s, &params), listed, "{case}: the preview");
            flatten(&mut s, params);
            assert_eq!([members[0], members[1], ids[1]].map(|id| exists(&s, id.0)), [false, false, opened], "{case}");
            for ((point, was), is) in points.iter().zip(before).zip(colors_at(&s, &points)) {
                assert!(color_distance(was, is) <= 8, "{case}, at {point:?}: {was:?} became {is:?}");
            }
        }
    }
}

/// A selected plain group in a knockout group with objects of both kinds. It stays around the flat art of
/// its objects, also when one is see-through by the art of a symbol. It is replaced as one object when it
/// has text wrap, holds a hidden object or has only one see-through object.
#[test]
fn a_knockout_group_member_is_opened_only_when_its_objects_can_flatten_apart() {
    let _settings = settings_lock();
    for (case, opened) in [("symbol", true), ("wrap", false), ("hidden", false), ("opaque", false)] {
        let mut ids = [0; 3];
        let mut s = session_with(|d| {
            let mut shaped = solid_art(d, Rect::new(20.0, 20.0, 100.0, 120.0), "#ff0000", 0.5);
            if case == "symbol" {
                let art = Arc::new(shaped);
                d.symbols.push(vectorcraft_doc::Symbol { name: "Red".into(), art, dynamic: false });
                shaped = Node::new(d.alloc_id(), NodeKind::SymbolInstance { symbol: "Red".into(), xf: Default::default() });
            }
            shaped.knockout_shape = true;
            let green = solid_art(d, Rect::new(60.0, 40.0, 140.0, 100.0), "#00a000", if case == "opaque" { 1.0 } else { 0.5 });
            let mut members = vec![shaped, green];
            if case == "hidden" {
                let mut hidden = solid_art(d, Rect::new(150.0, 40.0, 180.0, 100.0), "#808080", 1.0);
                hidden.visible = false;
                members.push(hidden);
            }
            let mut inner = Node::group(d.alloc_id(), members.iter().cloned().map(Arc::new).collect());
            if case == "wrap" {
                inner.extras_mut().wrap = Some(Default::default());
            }
            ids = [inner.id.0, members[0].id.0, members[1].id.0];
            let mut group = Node::group(d.alloc_id(), vec![Arc::new(inner)]);
            group.knockout = vectorcraft_doc::Knockout::On;
            vec![Arc::new(group)]
        });
        flatten(&mut s, json!({"ids": [ids[0]], "preserveAlpha": true}));
        assert_eq!(ids.map(|id| exists(&s, id)), [opened, false, false], "{case}");
    }
}

/// The objects of such a group flatten into one piece with a selected object above the group when no
/// selected art is below them. The flat art takes the place of that object, and the empty group is
/// removed. A group in another one that was empty before stays there, and so does the one around it.
#[test]
fn a_knockout_group_member_that_flattening_empties_is_removed() {
    let _settings = settings_lock();
    for holds_empty in [false, true] {
        let mut ids = vec![];
        let mut listed = vec![];
        let mut s = session_with(|d| {
            let mut red = solid_art(d, Rect::new(20.0, 20.0, 100.0, 120.0), "#ff0000", 0.5);
            red.knockout_shape = true;
            let green = solid_art(d, Rect::new(60.0, 40.0, 140.0, 100.0), "#00a000", 0.5);
            let violet = solid_art(d, Rect::new(80.0, 60.0, 180.0, 110.0), "#8000ff", 0.5);
            listed = vec![red.id.0, green.id.0, violet.id.0];
            let mut members = vec![Arc::new(red), Arc::new(green)];
            let empty = Node::group(d.alloc_id(), vec![]);
            let inner = d.alloc_id();
            ids = vec![inner.0, violet.id.0, empty.id.0];
            if holds_empty {
                members.push(Arc::new(empty));
            }
            let inner = Node::group(inner, members);
            let mut group = Node::group(d.alloc_id(), vec![Arc::new(inner), Arc::new(violet)]);
            group.knockout = vectorcraft_doc::Knockout::On;
            vec![Arc::new(group)]
        });
        // The red art, the green art over it and alone, and the violet art over all of them and alone.
        let points = [(40.0, 80.0), (70.0, 50.0), (120.0, 50.0), (90.0, 80.0), (160.0, 80.0)];
        let before = colors_at(&s, &points);
        let params = json!({"ids": ids[..2], "preserveAlpha": false});
        assert_eq!(affected(&mut s, &params), listed, "an empty group in it {holds_empty}: the preview");
        let (flat, ..) = flatten(&mut s, params);
        assert_eq!(flat.len(), 1, "an empty group in it {holds_empty}: one piece of flat art");
        let left = [ids[0], ids[1], ids[2]].map(|id| exists(&s, id));
        assert_eq!(left, [holds_empty, false, holds_empty], "the group, the violet art and the empty group");
        for ((point, was), is) in points.iter().zip(before).zip(colors_at(&s, &points)) {
            assert!(color_distance(was, is) <= 8, "an empty group in it {holds_empty}, at {point:?}: {was:?} became {is:?}");
        }
    }
}

/// Outlining type in a Repeat places its copies before they flatten. The groups that flattening empties
/// are removed from each copy.
#[test]
fn groups_that_flattening_empties_in_the_copies_of_a_repeat_are_removed() {
    let _settings = settings_lock();
    let mut s = session();
    let font = vectorcraft_text::FALLBACK_FAMILY;
    let text = run(&mut s, "text.create", json!({"x": 20, "y": 60, "text": "H", "size": 40, "font": font}))["id"].as_u64().unwrap();
    let [group, inner, violet] = s
        .edit("Fixture", |d, _| {
            let mut letter = d.node(NodeId(text)).unwrap().clone();
            (letter.opacity, letter.knockout_shape) = (0.5, true);
            let (parent, at, _) = d.position(NodeId(text)).unwrap();
            d.remove(NodeId(text))?;
            let green = solid_art(d, Rect::new(20.0, 20.0, 70.0, 50.0), "#00a000", 0.5);
            let inner = Node::group(d.alloc_id(), vec![Arc::new(letter), Arc::new(green)]);
            let violet = solid_art(d, Rect::new(25.0, 30.0, 80.0, 60.0), "#8000ff", 0.5);
            let ids = [d.alloc_id(), inner.id, violet.id];
            let mut group = Node::group(ids[0], vec![Arc::new(inner), Arc::new(violet)]);
            group.knockout = vectorcraft_doc::Knockout::On;
            d.insert(parent, at, group)?;
            Ok(ids)
        })
        .unwrap();
    run(&mut s, "object.repeat.grid", json!({"ids": [group.0], "rows": 1, "cols": 2, "hSpacing": 20}));
    flatten(&mut s, json!({"ids": [inner.0, violet.0], "textToOutlines": true}));

    let (mut repeats, mut knockouts, mut empty) = (0, 0, 0);
    s.doc().unwrap().doc.walk(|n| {
        repeats += usize::from(matches!(n.kind, NodeKind::Repeat(_)));
        knockouts += usize::from(n.knockout == vectorcraft_doc::Knockout::On);
        empty += usize::from(matches!(n.kind, NodeKind::Group { .. }) && n.children().is_some_and(|children| children.is_empty()));
    });
    assert_eq!((repeats, knockouts, empty), (0, 2, 0), "the Repeat, its knockout groups and the empty groups");
}

/// In a knockout group, art that hides the art below it whole flattens together with art whose opacity
/// defines its knockout shape where no selected art lies below that one, or where the first is opaque. The
/// flat art has no opacity left then, also with a gradient, which makes an image, or a blend mode.
#[test]
fn art_that_knocks_out_in_two_ways_flattens_together_over_no_other_art() {
    let _settings = settings_lock();
    for top in ["opaque", "gradient", "multiply"] {
        for over_blue in [false, true] {
            if over_blue && top != "opaque" {
                continue;
            }
            let case = format!("{top}, red over blue {over_blue}");
            let mut ids = vec![];
            let mut s = session_with(|d| {
                let blue = solid_art(d, Rect::new(20.0, 20.0, if over_blue { 120.0 } else { 70.0 }, 120.0), "#0000ff", 1.0);
                let yellow = solid_art(d, Rect::new(40.0, 60.0, 65.0, 100.0), "#ffe000", 1.0);
                let mut red = solid_art(d, Rect::new(80.0, 20.0, 160.0, 120.0), "#ff0000", 0.5);
                red.knockout_shape = true;
                let mut green = solid_art(d, Rect::new(90.0, 70.0, 180.0, 110.0), "#00a000", if top == "opaque" { 1.0 } else { 0.5 });
                match top {
                    "gradient" => green.appearance.set_fill(Paint::Gradient(Box::new(vectorcraft_color::GradientPaint::new(Default::default())))),
                    "multiply" => green.blend = BlendMode::Multiply,
                    _ => {}
                }
                ids = vec![blue.id, red.id, green.id];
                let mut group = Node::group(d.alloc_id(), [blue, yellow, red, green].map(Arc::new).to_vec());
                group.knockout = vectorcraft_doc::Knockout::On;
                vec![Arc::new(group)]
            });
            let before = picture(&s);
            flatten(&mut s, json!({"ids": ids.iter().map(|id| id.0).collect::<Vec<_>>(), "preserveAlpha": false}));
            let after = picture(&s);
            for (x, y) in [(30.0, 40.0), (50.0, 80.0), (110.0, 40.0), (140.0, 40.0), (110.0, 90.0), (140.0, 90.0), (170.0, 90.0)] {
                let (was, is) = (pixel(&before, Point::new(x, y)), pixel(&after, Point::new(x, y)));
                let most = was.into_iter().zip(is).map(|(a, b)| a.abs_diff(b)).max();
                assert!(most.is_some_and(|d| d <= 8), "{case}, at {x}, {y}: {was:?} became {is:?}");
            }
            s.doc().unwrap().doc.walk(|n| assert_eq!(n.opacity, 1.0, "{case}: {:?} keeps no opacity", n.id));
        }
    }
}

/// Art in a group with opacity, or in a layer with a Transform effect, below see-through art keeps the
/// look that the group or layer gives it: the see-through art flattens on its own. In a plain group it
/// flattens with that art.
#[test]
fn flat_art_does_not_leave_the_look_of_a_group_below() {
    use vectorcraft_doc::{Effect, LayerColor};

    let _settings = settings_lock();
    for look in ["plain", "opacity", "Transform"] {
        for preserve_alpha in [false, true] {
            let case = format!("{look}, preserveAlpha {preserve_alpha}");
            let mut ids = vec![];
            let mut s = session();
            s.edit("Fixture", |d, _| {
                let blue = solid_art(d, Rect::new(20.0, 20.0, 100.0, 120.0), "#0000ff", 1.0);
                let violet = solid_art(d, Rect::new(60.0, 40.0, 180.0, 100.0), "#8000ff", 0.5);
                ids = vec![blue.id, violet.id];
                let mut group = Node::group(d.alloc_id(), vec![Arc::new(blue)]);
                if look == "opacity" {
                    group.opacity = 0.5;
                }
                let layer = Arc::make_mut(&mut d.layers[0]);
                if look == "Transform" {
                    layer.appearance.effects.push(Effect { id: "distort.transform".into(), params: json!({"moveH": 20}), visible: true });
                }
                layer.children_mut().unwrap().push(Arc::new(group));
                let mut above = Node::layer(d.alloc_id(), "Above", LayerColor::Preset(1));
                above.children_mut().unwrap().push(Arc::new(violet));
                d.layers.push(Arc::new(above));
                Ok(())
            })
            .unwrap();
            // On the blue art where the effect moves it and where it does not, the violet art over and
            // beside it, and the paper.
            let points = [(50.0, 30.0), (50.0, 80.0), (30.0, 80.0), (75.0, 80.0), (110.0, 80.0), (110.0, 30.0), (150.0, 80.0), (10.0, 10.0)];
            let listed = if look == "plain" { &ids[..] } else { &ids[1..] };
            assert_flattens(&mut s, &ids, listed, preserve_alpha, &points, &case);
        }
    }
}

/// See-through art over a filled clip group and over art below it leaves that art below the fill when the
/// flat art keeps its opacity. Without `preserveAlpha`, the three flatten into one piece that has the
/// fill in it.
#[test]
fn flat_art_that_keeps_its_opacity_leaves_art_below_a_fill() {
    let _settings = settings_lock();
    for preserve_alpha in [false, true] {
        let case = format!("preserveAlpha {preserve_alpha}");
        let mut ids = vec![];
        let mut s = session_with(|d| {
            let blue = solid_art(d, Rect::new(10.0, 20.0, 160.0, 100.0), "#0000ff", 1.0);
            let red = solid_art(d, Rect::new(80.0, 20.0, 200.0, 100.0), "#ff0000", 0.5);
            let violet = solid_art(d, Rect::new(20.0, 40.0, 110.0, 80.0), "#8000ff", 0.5);
            ids = vec![blue.id, red.id, violet.id];
            vec![Arc::new(blue), clip_group_of(d, Rect::new(60.0, 30.0, 120.0, 90.0), Some("#ffe000"), red), Arc::new(violet)]
        });
        // On the blue art, the violet art over it, over the fill and over the red art, the fill, and the
        // red art.
        let points = [(140.0, 60.0), (40.0, 60.0), (70.0, 60.0), (100.0, 60.0), (70.0, 35.0), (100.0, 85.0)];
        let listed = if preserve_alpha { &ids[1..] } else { &ids[..] };
        assert_flattens(&mut s, &ids, listed, preserve_alpha, &points, &case);
    }
}

/// Violet art in a filled clip group, red art that overlaps it above the group, and blue art that is not
/// selected and overlaps neither, but lies in the box around both. The blue art is on the fill, or with
/// `below` under the group, which then has a see-through fill. → the session, and the violet and the red art.
fn art_beside_flat_art(below: bool) -> (Session, Vec<NodeId>) {
    let mut ids = vec![];
    let s = session_with(|d| {
        let blue = solid_art(d, Rect::new(80.0, 80.0, 100.0, 100.0), "#0000ff", 1.0);
        let violet = solid_art(d, Rect::new(30.0, 40.0, 70.0, 100.0), "#8000ff", 0.5);
        let red = solid_art(d, Rect::new(60.0, 30.0, 150.0, 70.0), "#ff0000", 0.5);
        ids = vec![violet.id, red.id];
        let mut clip = clip_group_of(d, Rect::new(20.0, 20.0, 180.0, 180.0), Some("#ffe000"), violet);
        let members = Arc::make_mut(&mut clip).children_mut().unwrap();
        if below {
            let yellow = Paint::solid(Color::from_hex("#ffe000").unwrap());
            let fill = vectorcraft_doc::FillLayer { opacity: 0.5, ..vectorcraft_doc::FillLayer::new(yellow) };
            let look = vectorcraft_doc::Appearance { items: vec![AppearanceItem::Fill(fill)], ..Default::default() };
            Arc::make_mut(&mut members[0]).appearance = look.into();
            return vec![Arc::new(blue), clip, Arc::new(red)];
        }
        members.insert(1, Arc::new(blue));
        vec![clip, Arc::new(red)]
    });
    (s, ids)
}

/// The colors at `points` are the same in `before` and `after`.
fn assert_same_colors(before: &Rendered, after: &Rendered, points: &[(f64, f64)], case: &str) {
    for &(x, y) in points {
        let (was, is) = (pixel(before, Point::new(x, y)), pixel(after, Point::new(x, y)));
        for (a, b) in was.into_iter().zip(is) {
            assert!(a.abs_diff(b) <= 8, "{case}, at {x}, {y}: {was:?} became {is:?}");
        }
    }
}

/// Flat art of an object in a filled clip group covers the fill only under its objects. Art that is not
/// selected still shows beside them, on the fill or through it.
#[test]
fn flat_art_leaves_art_beside_it_on_a_fill() {
    let _settings = settings_lock();
    for below in [false, true] {
        for (balance, images) in [(100, 0), (0, 1)] {
            let case = format!("art below the group {below}, balance {balance}");
            let (mut s, ids) = art_beside_flat_art(below);
            let before = picture(&s);
            let ids: Vec<u64> = ids.iter().map(|id| id.0).collect();
            let params = json!({"ids": ids, "preserveAlpha": false, "balance": balance, "clipComplexRegions": true});
            let (_, _, rasterized) = flatten(&mut s, params);
            assert_eq!(rasterized, images, "{case}");
            assert_eq!(ids.iter().filter(|id| exists(&s, **id)).count(), 0, "{case}: the objects were flattened");
            // On the blue art, the violet art, both, the red art over the fill, the fill, and the paper.
            let points = [(90.0, 90.0), (45.0, 80.0), (65.0, 55.0), (120.0, 50.0), (120.0, 120.0), (190.0, 190.0)];
            assert_same_colors(&before, &picture(&s), &points, &case);
        }
    }
}

/// The same in a knockout group around the clip group and the art above it.
#[test]
fn flat_art_in_a_knockout_group_leaves_art_beside_it_on_a_fill() {
    let _settings = settings_lock();
    let (mut s, ids) = art_beside_flat_art(false);
    s.edit("Knockout group", |d, _| {
        let id = d.alloc_id();
        let art = Arc::make_mut(&mut d.layers[0]).children_mut().unwrap();
        let mut group = Node::group(id, std::mem::take(art));
        group.knockout = vectorcraft_doc::Knockout::On;
        art.push(Arc::new(group));
        Ok(())
    })
    .unwrap();
    let before = picture(&s);
    let ids: Vec<u64> = ids.iter().map(|id| id.0).collect();
    flatten(&mut s, json!({"ids": ids, "preserveAlpha": false}));
    assert_eq!(ids.iter().filter(|id| exists(&s, **id)).count(), 0, "the objects were flattened");
    assert_same_colors(&before, &picture(&s), &[(90.0, 90.0), (120.0, 90.0), (120.0, 120.0)], "on the blue art and the fill");
}

/// Art at 0% opacity in a filled clip group makes no flat art, also not with the settings that make an image.
/// It stays as it is when it flattens, and art under it that is not selected still shows.
#[test]
fn flattened_clear_art_on_a_fill_covers_nothing() {
    let _settings = settings_lock();
    for balance in [100, 0] {
        let mut clear = None;
        let mut s = session_with(|d| {
            let blue = solid_art(d, Rect::new(40.0, 40.0, 80.0, 80.0), "#0000ff", 1.0);
            let art = solid_art(d, Rect::new(30.0, 30.0, 120.0, 120.0), "#8000ff", 0.0);
            clear = Some(art.id);
            let mut clip = clip_group_of(d, Rect::new(20.0, 20.0, 180.0, 180.0), Some("#ffe000"), art);
            Arc::make_mut(&mut clip).children_mut().unwrap().insert(1, Arc::new(blue));
            vec![clip]
        });
        let before = picture(&s);
        let clear = clear.unwrap().0;
        let params = json!({"ids": [clear], "preserveAlpha": false, "balance": balance, "clipComplexRegions": false});
        let (flat, vector, rasterized) = flatten(&mut s, params);
        assert_eq!((flat, vector, rasterized), (vec![clear], 0, 0), "balance {balance}: the clear art stays, without flat art");
        assert!(exists(&s, clear), "balance {balance}: art that draws nothing stays as it is");
        let points = [(60.0, 60.0), (100.0, 100.0), (150.0, 150.0)];
        assert_same_colors(&before, &picture(&s), &points, &format!("balance {balance}"));
    }
}

/// In a knockout group, art at 0% opacity erases the fill of its clip group. It stays as it is when it
/// flattens, so the fill still does not show there: the fill of a clip group around the knockout group does.
#[test]
fn clear_art_that_knocks_out_a_fill_stays() {
    let _settings = settings_lock();
    for preserve_alpha in [false, true] {
        let case = format!("preserveAlpha {preserve_alpha}");
        let mut clear = None;
        let mut s = session_with(|d| {
            let art = solid_art(d, Rect::new(60.0, 60.0, 120.0, 120.0), "#8000ff", 0.0);
            clear = Some(art.id);
            let clip = clip_group_of(d, Rect::new(40.0, 40.0, 160.0, 160.0), Some("#0000ff"), art);
            let mut group = Node::group(d.alloc_id(), vec![clip]);
            group.knockout = vectorcraft_doc::Knockout::On;
            vec![clip_group_of(d, Rect::new(20.0, 20.0, 180.0, 180.0), Some("#ffe000"), group)]
        });
        let before = picture(&s);
        assert_eq!(pixel(&before, Point::new(90.0, 90.0)), pixel(&before, Point::new(30.0, 90.0)), "{case}: the clear art erases the blue fill");
        let clear = clear.unwrap().0;
        let (flat, vector, rasterized) = flatten(&mut s, json!({"ids": [clear], "preserveAlpha": preserve_alpha}));
        assert_eq!((flat, vector, rasterized), (vec![clear], 0, 0), "{case}: the clear art stays");
        // On the clear art, the blue fill beside it, and the yellow fill around that.
        assert_same_colors(&before, &picture(&s), &[(90.0, 90.0), (50.0, 90.0), (140.0, 140.0), (30.0, 90.0)], &case);
    }
}

/// In a knockout group, see-through art above art at 0% opacity flattens on its own when the clear art
/// removes art that is not selected, or selected art in a group with opacity, which show again without
/// it. When it removes only selected art beside it, all of them flatten.
#[test]
fn clear_art_stays_over_art_that_does_not_flatten_with_it() {
    let _settings = settings_lock();
    for (below, stays) in [("not selected", true), ("in a group with opacity", true), ("beside it", false)] {
        for preserve_alpha in [false, true] {
            let case = format!("art below {below}, preserveAlpha {preserve_alpha}");
            let mut ids = vec![];
            let mut s = session_with(|d| {
                let green = solid_art(d, Rect::new(20.0, 20.0, 100.0, 100.0), "#00c000", 1.0);
                let clear = solid_art(d, Rect::new(60.0, 40.0, 140.0, 80.0), "#8000ff", 0.0);
                let red = solid_art(d, Rect::new(120.0, 20.0, 180.0, 100.0), "#ff0000", 0.5);
                ids = vec![green.id, clear.id, red.id];
                let green = if below == "in a group with opacity" {
                    let mut faint = Node::group(d.alloc_id(), vec![Arc::new(green)]);
                    faint.opacity = 0.5;
                    faint
                } else {
                    green
                };
                let mut group = Node::group(d.alloc_id(), vec![Arc::new(green), Arc::new(clear), Arc::new(red)]);
                group.knockout = vectorcraft_doc::Knockout::On;
                vec![Arc::new(group)]
            });
            let before = picture(&s);
            let selected: Vec<u64> = ids.iter().skip(usize::from(below == "not selected")).map(|id| id.0).collect();
            flatten(&mut s, json!({"ids": selected, "preserveAlpha": preserve_alpha}));
            let left = [ids[1], ids[2]].map(|id| exists(&s, id.0));
            assert_eq!(left, [stays, false], "{case}: the clear art and the red art");
            // On the green art, the clear art over it and beside it, the red art over the clear art, and
            // the red art.
            let points = [(40.0, 60.0), (80.0, 60.0), (110.0, 60.0), (130.0, 60.0), (160.0, 60.0)];
            assert_same_colors(&before, &picture(&s), &points, &case);
        }
    }
}

/// In a knockout group, art at 0% opacity stays when it removes selected art that another object, not
/// selected, keeps out of the flat art of the see-through art above.
#[test]
fn clear_art_stays_over_selected_art_that_flattens_apart() {
    let _settings = settings_lock();
    for preserve_alpha in [false, true] {
        for knockout_shape in [false, true] {
            let case = format!("preserveAlpha {preserve_alpha}, knockout shape follows opacity {knockout_shape}");
            let mut ids = vec![];
            let mut s = session_with(|d| {
                let green = solid_art(d, Rect::new(20.0, 20.0, 100.0, 100.0), "#00c000", 1.0);
                let yellow = solid_art(d, Rect::new(20.0, 20.0, 50.0, 50.0), "#ffe000", 1.0);
                let clear = solid_art(d, Rect::new(60.0, 60.0, 120.0, 110.0), "#8000ff", 0.0);
                let mut red = solid_art(d, Rect::new(30.0, 30.0, 90.0, 90.0), "#ff0000", 0.5);
                red.knockout_shape = knockout_shape;
                ids = vec![green.id, clear.id, red.id];
                let mut group = Node::group(d.alloc_id(), vec![Arc::new(green), Arc::new(yellow), Arc::new(clear), Arc::new(red)]);
                group.knockout = vectorcraft_doc::Knockout::On;
                vec![Arc::new(group)]
            });
            let before = picture(&s);
            flatten(&mut s, json!({"ids": ids.iter().map(|id| id.0).collect::<Vec<_>>(), "preserveAlpha": preserve_alpha}));
            let left = [ids[1], ids[2]].map(|id| exists(&s, id.0));
            assert_eq!(left, [true, false], "{case}: the clear art and the red art");
            // Sample the red art over both the clear art and the green art.
            let points = [(25.0, 25.0), (25.0, 80.0), (95.0, 95.0), (75.0, 75.0), (40.0, 80.0)];
            assert_same_colors(&before, &picture(&s), &points, &case);
        }
    }
}

/// Clear art over a gap in a retained group removes no paint and can flatten.
#[test]
fn clear_art_over_a_gap_in_a_group_that_flattens_apart() {
    let _settings = settings_lock();
    let mut ids = vec![];
    let mut s = session_with(|d| {
        let green = solid_art(d, Rect::new(20.0, 20.0, 100.0, 100.0), "#00c000", 1.0);
        let yellow = solid_art(d, Rect::new(20.0, 20.0, 50.0, 50.0), "#ffe000", 1.0);
        let clear = solid_art(d, Rect::new(60.0, 60.0, 120.0, 110.0), "#8000ff", 0.0);
        let red = solid_art(d, Rect::new(30.0, 30.0, 165.0, 45.0), "#ff0000", 0.5);
        let held = Node::group(d.alloc_id(), vec![Arc::new(clear), Arc::new(red)]);
        let gap = solid_art(d, Rect::new(125.0, 70.0, 135.0, 80.0), "#8000ff", 0.0);
        ids = vec![green.id, held.id, gap.id];
        let mut group = Node::group(d.alloc_id(), vec![Arc::new(green), Arc::new(yellow), Arc::new(held), Arc::new(gap)]);
        group.knockout = vectorcraft_doc::Knockout::On;
        vec![clip_group_of(d, Rect::new(10.0, 10.0, 180.0, 120.0), None, group)]
    });
    let before = picture(&s);
    flatten(&mut s, json!({"ids": ids.iter().map(|id| id.0).collect::<Vec<_>>(), "preserveAlpha": true}));
    assert_eq!([ids[1], ids[2]].map(|id| exists(&s, id.0)), [true, false], "the group stays and the clear art flattens");
    let points = [(25.0, 25.0), (25.0, 80.0), (80.0, 80.0), (130.0, 75.0), (155.0, 38.0)];
    assert_same_colors(&before, &picture(&s), &points, "clear art over a gap");
}

/// A group stays when its clear art erases unselected art. Later clear art stays if it erases paint in that group.
#[test]
fn a_group_stays_where_clear_art_in_it_removes_art_that_is_not_selected() {
    let _settings = settings_lock();
    for (case, between, opacity, (left, right), stays) in [
        ("over paint", false, 0.5, (140.0, 190.0), [true, true]),
        ("unselected art in a gap", true, 0.5, (140.0, 190.0), [false, false]),
        ("over a gap", false, 0.5, (105.0, 115.0), [true, false]),
        ("over a clear element", false, 0.5, (80.0, 90.0), [true, false]),
        ("over an entirely clear group", false, 0.0, (140.0, 190.0), [true, false]),
    ] {
        let mut ids = vec![];
        let mut s = session_with(|d| {
            let x = if between { 50.0 } else { 20.0 };
            let green = solid_art(d, Rect::new(x, 20.0, x + 20.0, 60.0), "#00c000", 1.0);
            let first = solid_art(d, Rect::new(20.0, 30.0, 40.0, 80.0), "#8000ff", 0.0);
            let second = solid_art(d, Rect::new(80.0, 30.0, 100.0, 80.0), "#8000ff", 0.0);
            let red = solid_art(d, Rect::new(120.0, 20.0, 180.0, 80.0), "#ff0000", opacity);
            let held = Node::group(d.alloc_id(), vec![Arc::new(first), Arc::new(second), Arc::new(red)]);
            let clear = solid_art(d, Rect::new(left, 40.0, right, 100.0), "#8000ff", 0.0);
            ids = vec![held.id, clear.id];
            let mut group = Node::group(d.alloc_id(), vec![Arc::new(green), Arc::new(held), Arc::new(clear)]);
            group.knockout = vectorcraft_doc::Knockout::On;
            vec![Arc::new(group)]
        });
        let before = picture(&s);
        flatten(&mut s, json!({"ids": ids.iter().map(|id| id.0).collect::<Vec<_>>(), "preserveAlpha": true}));
        let left = [ids[0], ids[1]].map(|id| exists(&s, id.0));
        assert_eq!(left, stays, "{case}: the group and the clear art");
        let points = [(30.0, 25.0), (30.0, 50.0), (60.0, 40.0), (130.0, 60.0), (160.0, 60.0)];
        assert_same_colors(&before, &picture(&s), &points, case);
    }
}

/// Retained art above the replacement keeps its paint out of the flat art beneath it. The group that is
/// retained holds a hidden object, so it flattens as one object. Without that object, the art in it flattens
/// apart from its clear art, which stays in the group.
#[test]
fn flat_art_leaves_retained_paint_above_its_replacement() {
    let _settings = settings_lock();
    for holds_hidden in [true, false] {
        let mut ids = vec![];
        let mut s = session_with(|d| {
            let green = solid_art(d, Rect::new(20.0, 110.0, 40.0, 150.0), "#00c000", 1.0);
            let mut red = solid_art(d, Rect::new(30.0, 20.0, 115.0, 90.0), "#ff0000", 0.5);
            red.knockout_shape = true;
            let mut blue = solid_art(d, Rect::new(50.0, 40.0, 75.0, 80.0), "#0000ff", 0.5);
            blue.knockout_shape = true;
            let clear = solid_art(d, Rect::new(20.0, 120.0, 40.0, 140.0), "#8000ff", 0.0);
            let blue_id = blue.id;
            let mut members = vec![Arc::new(blue), Arc::new(clear)];
            if holds_hidden {
                let mut hidden = solid_art(d, Rect::new(50.0, 40.0, 60.0, 50.0), "#000000", 1.0);
                hidden.visible = false;
                members.push(Arc::new(hidden));
            }
            let held = Node::group(d.alloc_id(), members);
            let yellow = solid_art(d, Rect::new(95.0, 20.0, 160.0, 90.0), "#ffe000", 0.5);
            ids = vec![red.id, held.id, yellow.id, blue_id];
            let clipped = clip_group_of(d, Rect::new(90.0, 10.0, 170.0, 100.0), None, yellow);
            let mut group = Node::group(d.alloc_id(), vec![Arc::new(green), Arc::new(red), Arc::new(held), clipped]);
            group.knockout = vectorcraft_doc::Knockout::On;
            vec![Arc::new(group)]
        });
        let [red, held, yellow, blue] = ids[..] else { panic!("four objects") };
        let points = [(40.0, 60.0), (60.0, 60.0), (105.0, 60.0), (140.0, 60.0), (30.0, 130.0)];
        // The red and the blue art show what is below them in one piece, and the yellow art hides it in another.
        let (listed, pieces) = if holds_hidden { (vec![red, yellow], 1) } else { (vec![red, blue, yellow], 2) };
        let case = format!("retained paint over flat art, with a hidden object: {holds_hidden}");
        assert_eq!(flat_pieces(&mut s, &[red, held, yellow], &listed, false, &points, &case), pieces, "{case}: the flat art");
        let doc = &s.doc().unwrap().doc;
        assert_eq!(doc.node(blue).is_some(), holds_hidden, "{case}: the blue art");
        // The flat art stays below the retained group. In a group that opens, it takes the place of the blue
        // art, and leaves no art between the green art and the group.
        let members = doc.node(held).unwrap().children().unwrap().len();
        assert_eq!((doc.position(held).unwrap().1, members), if holds_hidden { (2, 3) } else { (1, 2) }, "{case}: the group");
    }
}

/// In a knockout group, two see-through objects that flatten together over selected art keep their looks
/// when the opacity of only one defines its knockout shape: that one shows the art below, and the other
/// hides it.
#[test]
fn flat_art_in_a_knockout_group_shows_art_below_only_some_of_its_objects() {
    let _settings = settings_lock();
    let mut ids = vec![];
    let mut s = session_with(|d| {
        let blue = solid_art(d, Rect::new(20.0, 20.0, 120.0, 120.0), "#0000ff", 1.0);
        let yellow = solid_art(d, Rect::new(60.0, 60.0, 100.0, 100.0), "#ffe000", 1.0);
        let violet = solid_art(d, Rect::new(80.0, 20.0, 160.0, 72.0), "#8000ff", 0.5);
        let mut red = solid_art(d, Rect::new(90.0, 56.0, 160.0, 120.0), "#ff0000", 0.5);
        red.knockout_shape = true;
        ids = vec![blue.id, violet.id, red.id];
        let mut group = Node::group(d.alloc_id(), vec![Arc::new(blue), Arc::new(yellow), Arc::new(violet), Arc::new(red)]);
        group.knockout = vectorcraft_doc::Knockout::On;
        vec![Arc::new(group)]
    });
    let before = picture(&s);
    let [violet, red] = [Point::new(110.0, 40.0), Point::new(110.0, 100.0)].map(|at| pixel(&before, at));
    assert_eq!(violet, pixel(&before, Point::new(140.0, 40.0)), "the violet art hides the blue art");
    assert_ne!(red, pixel(&before, Point::new(140.0, 100.0)), "the red art shows the blue art");
    // The blue art, the yellow art, the violet art and the red art over the blue art and alone, both over
    // the blue art and alone, and the red art over the yellow art.
    let mut points = vec![(40.0, 40.0), (70.0, 80.0), (110.0, 40.0), (140.0, 40.0), (110.0, 100.0), (140.0, 100.0), (110.0, 64.0), (140.0, 64.0)];
    points.push((95.0, 90.0));
    // One piece would hide the yellow art, which is not selected, in one way.
    assert_eq!(flat_pieces(&mut s, &ids, &ids[1..], false, &points, "a knockout group"), 2);
}

/// Art in an isolated group that multiplies with the art below it flattens to its own color over selected
/// art below the group, and to the multiplied color over selected art in the group.
#[test]
fn multiply_art_in_an_isolated_group_does_not_blend_with_selected_art_below_it() {
    let _settings = settings_lock();
    for preserve_alpha in [false, true] {
        let mut ids = vec![];
        let mut s = session_with(|d| {
            let blue = solid_art(d, Rect::new(20.0, 20.0, 120.0, 120.0), "#0000ff", 1.0);
            let red = solid_art(d, Rect::new(80.0, 40.0, 160.0, 80.0), "#ff0000", 1.0);
            let mut yellow = solid_art(d, Rect::new(60.0, 60.0, 180.0, 100.0), "#ffe000", 1.0);
            yellow.blend = BlendMode::Multiply;
            ids = vec![blue.id, red.id, yellow.id];
            let mut group = Node::group(d.alloc_id(), vec![Arc::new(red), Arc::new(yellow)]);
            group.isolate = true;
            vec![Arc::new(blue), Arc::new(group)]
        });
        // The blue art, the red art over it, all three, the yellow art over the blue art, the yellow and
        // the red art, and the yellow art.
        let points = [(40.0, 40.0), (100.0, 50.0), (100.0, 70.0), (70.0, 90.0), (140.0, 70.0), (170.0, 90.0)];
        assert_flattens(&mut s, &ids, &ids[1..], preserve_alpha, &points, &format!("preserveAlpha {preserve_alpha}"));
    }
}

/// The image of flat art on a fill has the fill in its outermost pixels.
#[test]
fn the_image_of_flat_art_has_the_fill_up_to_its_edges() {
    let _settings = settings_lock();
    let bounds = Rect::new(30.0, 40.0, 70.0, 100.0);
    let mut violet = None;
    let mut s = session_with(|d| {
        let art = solid_art(d, bounds, "#8000ff", 0.5);
        violet = Some(art.id);
        vec![clip_group_of(d, Rect::new(20.0, 20.0, 180.0, 180.0), Some("#ffe000"), art)]
    });
    let before = picture(&s);
    let params = json!({"ids": [violet.unwrap().0], "preserveAlpha": false, "balance": 0, "clipComplexRegions": false});
    let (flat, _, rasterized) = flatten(&mut s, params);
    assert_eq!(rasterized, 1, "one image");
    let mut images = vec![];
    node(&s, flat[0]).walk(&mut |c| {
        if let NodeKind::Image(im) = &c.kind {
            let size = Rect::new(0.0, 0.0, f64::from(im.width), f64::from(im.height));
            images.push((im.xf.transform_rect_bbox(size), size.width()));
        }
    });
    let [(image, pixels)] = images[..] else { panic!("one image: {images:?}") };
    // It reaches the art's margin of 1 pt for antialiasing and a pixel past the art on each side, and
    // less than one more pixel where its size is rounded up.
    let px = image.width() / pixels;
    let most = bounds.inflate(1.0 + 2.0 * px, 1.0 + 2.0 * px);
    assert_eq!(image.union(most), most, "the image is as large as the art: {image:?}");
    // One and two points beside the art on each side, and on the art.
    let points = [
        (27.0, 60.0),
        (28.0, 60.0),
        (29.0, 60.0),
        (70.0, 60.0),
        (71.0, 60.0),
        (72.0, 60.0),
        (50.0, 37.0),
        (50.0, 38.0),
        (50.0, 39.0),
        (50.0, 100.0),
        (50.0, 101.0),
        (50.0, 102.0),
        (50.0, 60.0),
    ];
    assert_same_colors(&before, &picture(&s), &points, "beside the art");
}

/// Art that multiplies with art below a filled clip group, in the corner of the clipping path's box
/// that the path itself does not reach, still multiplies with that art after both flatten.
#[test]
fn flat_art_blends_beside_a_round_fill() {
    let _settings = settings_lock();
    for preserve_alpha in [false, true] {
        let case = format!("preserveAlpha {preserve_alpha}");
        let mut ids = vec![];
        let mut s = session_with(|d| {
            let blue = solid_art(d, Rect::new(10.0, 10.0, 180.0, 160.0), "#80c0ff", 1.0);
            let red = solid_art(d, Rect::new(90.0, 90.0, 110.0, 110.0), "#ff0000", 0.5);
            let mut pink = solid_art(d, Rect::new(30.0, 30.0, 62.0, 62.0), "#ff80c0", 1.0);
            pink.blend = BlendMode::Multiply;
            ids = vec![blue.id, red.id, pink.id];
            let mut round = clip_group_of(d, Rect::new(50.0, 50.0, 150.0, 150.0), Some("#ffe000"), red);
            let path = Arc::make_mut(&mut Arc::make_mut(&mut round).children_mut().unwrap()[0]);
            let NodeKind::Path { path, .. } = &mut path.kind else { panic!("the clipping path is a path") };
            *path = craft_geom::shapes::ellipse(Rect::new(50.0, 50.0, 150.0, 150.0));
            vec![Arc::new(blue), round, Arc::new(pink)]
        });
        // On the pink art inside and outside the box of the round path, the blue art, the fill, and the
        // red art.
        let points = [(58.0, 58.0), (40.0, 40.0), (20.0, 100.0), (75.0, 100.0), (100.0, 100.0)];
        let before = picture(&s);
        flatten(&mut s, json!({"ids": ids.iter().map(|id| id.0).collect::<Vec<_>>(), "preserveAlpha": preserve_alpha}));
        assert!(!exists(&s, ids[2].0), "{case}: the pink art was flattened");
        let after = picture(&s);
        for (x, y) in points {
            let (was, is) = (pixel(&before, Point::new(x, y)), pixel(&after, Point::new(x, y)));
            for (a, b) in was.into_iter().zip(is) {
                assert!(a.abs_diff(b) <= 8, "{case}, at {x}, {y}: {was:?} became {is:?}");
            }
        }
    }
}

/// A clipping layer whose clipping path has only a fill flattens under see-through art that is over the
/// fill and over art of the layer when the layer has a Transform effect or a fill of its own. The flat
/// art has the moved fill or the layer's fill in it.
#[test]
fn a_filled_clipping_layer_with_a_look_of_its_own_flattens_under_art_above() {
    use vectorcraft_doc::{Appearance, Effect, FillLayer};

    let _settings = settings_lock();
    let moved = [(70.0, 50.0), (90.0, 55.0), (105.0, 80.0), (130.0, 65.0), (125.0, 80.0), (130.0, 95.0), (150.0, 80.0), (10.0, 10.0)];
    let filled = [(50.0, 50.0), (80.0, 55.0), (110.0, 65.0), (110.0, 80.0), (110.0, 95.0), (140.0, 80.0), (150.0, 95.0), (10.0, 10.0)];
    for (look, points) in [("Transform", moved), ("fill", filled)] {
        for preserve_alpha in [false, true] {
            let case = format!("{look}, preserveAlpha {preserve_alpha}");
            let (mut s, holder) = painted_clip_under_a_square("fill");
            s.edit("Art under the square and a look of the layer", |d, _| {
                let solid = |hex: &str| Paint::solid(Color::from_hex(hex).unwrap());
                let art = Rect::new(90.0, 70.0, 200.0, 90.0);
                let art = Node::path(d.alloc_id(), craft_geom::shapes::rectangle(art), Appearance::basic(solid("#0000ff"), Paint::None, 0.0));
                let layer = d.node_mut(holder).unwrap();
                layer.children_mut().unwrap().push(Arc::new(art));
                if look == "fill" {
                    layer.appearance.items.push(AppearanceItem::Fill(FillLayer::new(solid("#ffe000"))));
                } else {
                    layer.appearance.effects.push(Effect { id: "distort.transform".into(), params: json!({"moveH": 20}), visible: true });
                }
                Ok(())
            })
            .unwrap();
            let before = picture(&s);
            if look == "Transform" {
                let (over_fill, alone) = (pixel(&before, Point::new(130.0, 65.0)), pixel(&before, Point::new(150.0, 80.0)));
                assert_ne!(over_fill, alone, "{case}: the moved fill is under the square");
            }

            let same = |after: &Rendered, what: &str| {
                for (x, y) in points {
                    let (was, is) = (pixel(&before, Point::new(x, y)), pixel(after, Point::new(x, y)));
                    for (a, b) in was.into_iter().zip(is) {
                        assert!(a.abs_diff(b) <= 8, "{case}, {what}, at {x}, {y}: {was:?} became {is:?}");
                    }
                }
            };
            for (format, file) in files_without_transparency(&mut s) {
                let after = Renderer::new().render_region(&file, Rect::new(0.0, 0.0, 200.0, 200.0), 1.0, true);
                same(&after, format);
            }

            let above = s.doc().unwrap().doc.layers[2].id;
            let params = json!({"ids": [holder.0, above.0], "preserveAlpha": preserve_alpha});
            let mut preview = params.clone();
            preview["highlight"] = json!("allAffected");
            let affected = run(&mut s, "flattener.preview", preview)["regions"].clone();
            assert!(affected.as_array().unwrap().iter().any(|r| r["id"] == holder.0), "{case}: {affected}");

            flatten(&mut s, params);
            assert!(!node(&s, holder.0).clips(), "{case}: the clipping path flattens with the art of the layer");
            same(&picture(&s), "flattened");
        }
    }
}

/// Flat art of clipped and unclipped objects goes in the place of the unclipped one. A clipping layer
/// above that place keeps its clipping path while none of the art over it is over the paint of the path.
/// It flattens when flat art goes above it, or when art from above goes under the stroke of the path.
/// Art over the fill of the path and over art of the layer stays above the layer instead. The art looks
/// the same in each case, in files without transparency too.
#[test]
fn a_clipping_layer_flattens_by_the_place_of_the_flat_art() {
    let _settings = settings_lock();
    let (right, left) = (Rect::new(100.0, 60.0, 160.0, 100.0), Rect::new(20.0, 60.0, 60.0, 100.0));
    let apart = Rect::new(150.0, 60.0, 190.0, 100.0);
    for (case, kind, square, low, clipped, keeps) in [
        ("flat art below", "empty interior", right, true, apart, true),
        ("flat art above", "empty interior", right, false, apart, false),
        ("art over the stroke", "empty interior", right, true, Rect::new(115.0, 60.0, 190.0, 100.0), false),
        ("art over the fill", "fill", left, true, Rect::new(50.0, 60.0, 90.0, 100.0), true),
    ] {
        let (mut s, holder) = painted_clip_with_clipped_art_above(kind, square, low, clipped);
        let layer = node(&s, holder.0);
        let before = picture(&s);
        let same = |after: &Rendered, what: &str| {
            // At least 5 pt from every edge.
            for (x, y) in [(10, 10), (35, 80), (45, 80), (55, 80), (75, 80), (80, 45), (105, 80), (125, 80), (140, 80), (155, 80), (175, 80)] {
                let at = Point::new(f64::from(x), f64::from(y));
                let (was, is) = (pixel(&before, at), pixel(after, at));
                for (a, b) in was.into_iter().zip(is) {
                    assert!(a.abs_diff(b) <= 8, "{case}, {what}, at {x}, {y}: {was:?} became {is:?}");
                }
            }
        };
        for (format, file) in files_without_transparency(&mut s) {
            let after = Renderer::new().render_region(&file, Rect::new(0.0, 0.0, 200.0, 200.0), 1.0, true);
            same(&after, format);
        }

        let layers: Vec<u64> = s.doc().unwrap().doc.layers.iter().map(|l| l.id.0).collect();
        let affected = run(&mut s, "flattener.preview", json!({"ids": layers, "highlight": "allAffected"}))["regions"].clone();
        let listed = affected.as_array().unwrap().iter().any(|r| r["id"] == holder.0);
        assert_eq!(listed, !keeps, "{case}: {affected}");

        let (_, vector, _) = flatten(&mut s, json!({"ids": layers}));
        assert!(vector > 0, "{case}");
        let after = node(&s, holder.0);
        assert_eq!(after.clips(), keeps, "{case}");
        if keeps {
            assert_eq!(after.children(), layer.children(), "{case}");
        }
        let flat = picture(&s);
        same(&flat, "flattened");
        assert!(changed(&before, &flat) < 0.01, "{case}: the picture changed");
    }
}

/// Without `ids`, a targeted layer adds no art that isn't selected: a template sublayer stays.
#[test]
fn a_targeted_layer_leaves_its_template_sublayer() {
    let _settings = settings_lock();
    let mut s = session();
    let layer = s.doc().unwrap().doc.layers[0].id.0;
    let red = rect(&mut s, 20.0, 20.0, 60.0, 60.0, "#ff0000");
    let sublayer = run(&mut s, "layer.newSublayer", json!({"parent": layer}))["id"].as_u64().unwrap();
    let sketch = rect(&mut s, 120.0, 120.0, 60.0, 60.0, "#0000ff");
    for id in [red, sketch, layer] {
        run(&mut s, "transparency.set", json!({"ids": [id], "opacity": 50}));
    }
    run(&mut s, "layer.setProps", json!({"id": sublayer, "template": true}));
    run(&mut s, "layer.setProps", json!({"id": sublayer, "locked": false}));
    run(&mut s, "layer.target", json!({"id": layer}));
    flatten(&mut s, json!({}));
    assert!(exists(&s, sketch) && !exists(&s, red));
    assert_eq!(node(&s, layer).opacity, 0.5);
}

#[test]
fn flattened_constant_gradients_ignore_redundant_source_stops() {
    let _settings = settings_lock();
    for varying in [false, true] {
        let mut s = session();
        let g = rect(&mut s, 10.0, 10.0, 180.0, 100.0, "#000000");
        let stops: Vec<_> = (0..300)
            .map(|i| {
                json!({"offset": f64::from(i) / 299.0,
            "color": if varying && i % 2 == 0 { "#0000ff" } else { "#ff0000" }})
            })
            .collect();
        run(&mut s, "paint.setFill", json!({"ids": [g], "gradient": {"kind": "linear", "stops": stops}}));
        run(&mut s, "transparency.set", json!({"ids": [g], "opacity": 50}));
        let before = picture(&s);
        let (ids, _, rasterized) = flatten(&mut s, json!({"ids": [g], "preset": "high", "clipComplexRegions": true}));
        if varying {
            assert!(rasterized > 0, "a genuinely large output still uses an image");
        } else {
            assert_eq!(rasterized, 0);
            assert!(region_gradients(&s, ids[0]).is_empty(), "one solid color");
            assert!(changed(&before, &picture(&s)) < 0.005);
        }
    }
}

#[test]
fn flattened_knockout_coverage_does_not_hide_a_sharp_blend() {
    let _settings = settings_lock();
    for knockout in ["on", "off"] {
        let mut s = session();
        let g = rect(&mut s, 10.0, 10.0, 180.0, 100.0, "#000000");
        red_to_blue(&mut s, g, "linear");
        let difference = rect(&mut s, 10.0, 10.0, 180.0, 100.0, "#202020");
        run(&mut s, "transparency.set", json!({"ids": [difference], "blend": "Difference"}));
        let blue = rect(&mut s, 10.0, 10.0, 180.0, 100.0, "#0000ff");
        let white = rect(&mut s, 10.0, 10.0, 180.0, 100.0, "#ffffff");
        run(&mut s, "transparency.set", json!({"ids": [white], "opacity": 50}));
        let group = run(&mut s, "object.group", json!({"ids": [blue, white]}))["id"].as_u64().unwrap();
        run(&mut s, "transparency.set", json!({"ids": [group], "isolate": true, "knockout": knockout}));
        let before = picture(&s);
        let (_, _, rasterized) = flatten(&mut s, json!({"ids": [g, difference, group], "preset": "high"}));
        assert_eq!(rasterized > 0, knockout == "on", "{knockout}");
        assert!(changed(&before, &picture(&s)) < 0.005, "{knockout}");
    }
}

#[test]
fn flattened_solid_cover_keeps_its_spot_and_overprint() {
    let _settings = settings_lock();
    for (opacity, preserve) in [(100, true), (50, true), (100, false)] {
        let mut s = session();
        let g = rect(&mut s, 10.0, 10.0, 180.0, 100.0, "#000000");
        red_to_blue(&mut s, g, "linear");
        if opacity == 50 {
            let stops = json!([{"offset": 0, "color": "#ff0000"}, {"offset": 1, "color": "#ff0000"}]);
            run(&mut s, "paint.setFill", json!({"ids": [g], "gradient": {"kind": "linear", "stops": stops}}));
        }
        run(&mut s, "transparency.set", json!({"ids": [g], "opacity": 50}));
        let cover = rect(&mut s, 80.0, 10.0, 110.0, 100.0, "#000000");
        run(&mut s, "swatch.new", json!({"name": "Test Ink", "color": {"c": 0, "m": 100, "y": 50, "k": 0}, "spot": true}));
        run(&mut s, "paint.setFill", json!({"ids": [cover], "swatch": "Test Ink"}));
        run(&mut s, "object.setOverprint", json!({"ids": [cover], "fill": true}));
        run(&mut s, "transparency.set", json!({"ids": [cover], "opacity": opacity}));
        let original = node(&s, cover).appearance.items[0].paint().clone();
        let (ids, _, rasterized) = flatten(&mut s, json!({"ids": [g, cover], "preset": "high", "preserveOverprints": preserve}));
        assert_eq!(rasterized, 0);
        let r = regions(&s, ids[0]).into_iter().find(|r| outline(r).winding(Point::new(100.0, 60.0)) != 0).unwrap();
        let AppearanceItem::Fill(f) = &r.appearance.items[0] else { panic!("fill") };
        assert!(matches!(f.paint, Paint::Solid { .. }), "constant composites stay solid");
        let keep_original = opacity == 100 && preserve;
        assert_eq!(f.paint == original, keep_original);
        assert_eq!(f.overprint, keep_original);
    }
}

#[test]
fn flattened_near_duplicate_endpoint_uses_the_emitted_span_color() {
    let _settings = settings_lock();
    let mut s = session();
    let g = rect(&mut s, 10.0, 10.0, 180.0, 100.0, "#000000");
    red_to_blue(&mut s, g, "linear");
    {
        let n = std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().doc).node_mut(NodeId(g)).unwrap();
        let AppearanceItem::Fill(f) = &mut n.appearance.items[0] else { panic!("fill") };
        let Paint::Gradient(p) = &mut f.paint else { panic!("gradient") };
        p.gradient.stops = vec![
            vectorcraft_color::GradientStop::new(0.0, Color::rgb(1.0, 1.0, 1.0)),
            vectorcraft_color::GradientStop::new(0.0, Color::rgb(0.9964, 1.0, 1.0)),
            vectorcraft_color::GradientStop { opacity: 0.2, ..vectorcraft_color::GradientStop::new(1.0, Color::rgb(0.982, 1.0, 1.0)) },
        ];
    }
    let (ids, _, rasterized) = flatten(&mut s, json!({"ids": [g], "preset": "high"}));
    assert_eq!(rasterized, 0);
    let [grad] = &region_gradients(&s, ids[0])[..] else { panic!("one gradient") };
    let ramp = vectorcraft_color::gradient::Ramp::new(&grad.gradient, &Color::to_rgb);
    for i in 1..100 {
        let t = i as f32 / 100.0;
        let red = 0.9964 + (0.982 - 0.9964) * t;
        let alpha = 1.0 - 0.8 * t;
        let want = red * alpha + 1.0 - alpha;
        assert!((ramp.at(t)[0] - want).abs() <= 1.0 / 255.0, "at {t}: {:?}, expected {want}", ramp.at(t));
    }
}

#[test]
fn flattened_spread_gradients_rasterize_when_writer_runs_are_capped() {
    let _settings = settings_lock();
    for kind in ["linear", "radial"] {
        for spread in ["repeat", "reflect", "pad"] {
            for repeats in [1, 100] {
                let mut s = session();
                let g = rect(&mut s, 10.0, 10.0, 300.0, 30.0, "#000000");
                run(
                    &mut s,
                    "paint.setFill",
                    json!({"ids": [g], "gradient": {
                        "kind": kind, "spread": spread, "repeats": repeats, "start": [10, 25], "end": [110, 25],
                        "stops": [{"offset": 0, "color": "#ff0000"}, {"offset": 1, "color": "#0000ff"}]
                    }}),
                );
                run(&mut s, "transparency.set", json!({"ids": [g], "opacity": 50}));
                let (ids, _, rasterized) = flatten(&mut s, json!({"ids": [g], "preset": "high"}));
                let capped = spread != "pad" && repeats == 100;
                assert_eq!(rasterized > 0, capped, "{kind} {spread} {repeats}");
                assert_eq!(region_gradients(&s, ids[0]).is_empty(), capped);
            }
        }
    }
    // Runs can fit while their combined stops exceed the writer's separate stop budget.
    for count in [2, 100] {
        let mut s = session();
        let g = rect(&mut s, 0.0, 10.0, 200.0, 30.0, "#000000");
        let stops: Vec<_> = (0..count)
            .map(|i| {
                json!({"offset": i as f64 / (count - 1) as f64,
            "color": if i % 2 == 0 { "#ff0000" } else { "#0000ff" }})
            })
            .collect();
        run(
            &mut s,
            "paint.setFill",
            json!({"ids": [g], "gradient": {"kind": "linear", "spread": "repeat", "repeats": 100,
            "start": [0, 25], "end": [100, 25], "stops": stops}}),
        );
        run(&mut s, "transparency.set", json!({"ids": [g], "opacity": 50}));
        let (_, _, rasterized) = flatten(&mut s, json!({"ids": [g], "preset": "high"}));
        assert_eq!(rasterized > 0, count > 2, "{count} stops in each of 200 runs");
    }
}

#[test]
fn flattened_gradients_keep_overprint_only_for_unchanged_source_samples() {
    let _settings = settings_lock();
    for mode in ["rgb", "cmyk"] {
        for constant in [false, true] {
            for (preserve, alpha, opacity, backdrop) in
                [(true, false, 100, false), (false, false, 100, false), (true, false, 50, false), (true, true, 50, false), (true, true, 50, true)]
            {
                let mut s = session();
                run(&mut s, "file.new", json!({"width": 200, "height": 200, "colorMode": mode}));
                let mut inputs = vec![];
                if backdrop {
                    inputs.push(rect(&mut s, 10.0, 10.0, 180.0, 100.0, "#00ff00"));
                }
                let g = rect(&mut s, 10.0, 10.0, 180.0, 100.0, "#000000");
                run(
                    &mut s,
                    "paint.setFill",
                    json!({"ids": [g], "gradient": {"kind": "linear", "stops": [
            {"offset": 0, "color": "#ff0000", "opacity": opacity}, {"offset": 1, "color": if constant {"#ff0000"} else {"#0000ff"}, "opacity": opacity}]}}),
                );
                run(&mut s, "object.setOverprint", json!({"ids": [g], "fill": true}));
                // This disjoint child makes the group require flattening without altering the gradient.
                let trigger = rect(&mut s, 10.0, 150.0, 20.0, 20.0, "#000000");
                run(&mut s, "transparency.set", json!({"ids": [trigger], "opacity": 50}));
                inputs.extend([g, trigger]);
                let group = run(&mut s, "object.group", json!({"ids": inputs}))["id"].as_u64().unwrap();
                let (ids, _, rasterized) =
                    flatten(&mut s, json!({"ids": [group], "preset": "high", "preserveOverprints": preserve, "preserveAlpha": alpha}));
                assert_eq!(rasterized, 0);
                let kept: Vec<_> = regions(&s, ids[0])
                    .into_iter()
                    .filter_map(|r| match &r.appearance.items[0] {
                        AppearanceItem::Fill(f) if outline(&r).winding(Point::new(100.0, 60.0)) != 0 => Some(f.overprint),
                        _ => None,
                    })
                    .collect();
                assert!(!kept.is_empty());
                assert!(
                    kept.iter().all(|v| *v == (preserve && (opacity == 100 || alpha) && !backdrop)),
                    "{preserve} {alpha} {opacity} {backdrop}: {kept:?}"
                );
            }
        }
    }
}

#[test]
fn flattened_clipping_paint_keeps_the_rendered_gradient_colors() {
    let _settings = settings_lock();
    for layer in [false, true] {
        for paint in ["none", "fill", "stroke", "both"] {
            for hidden in [false, true] {
                let mut s = session();
                let g = rect(&mut s, 20.0, 20.0, 160.0, 160.0, "#000000");
                red_to_blue(&mut s, g, "linear");
                run(&mut s, "transparency.set", json!({"ids": [g], "opacity": 50}));
                let clip = rect(&mut s, 40.0, 40.0, 120.0, 120.0, "#000000");
                let group = run(&mut s, "object.clippingMask.make", json!({"ids": [g, clip]}))["id"].as_u64().unwrap();
                if paint == "fill" || paint == "both" {
                    run(&mut s, "paint.setFill", json!({"ids": [clip], "color": "#00ff00"}));
                }
                if paint == "stroke" || paint == "both" {
                    run(&mut s, "paint.setStroke", json!({"ids": [clip], "color": "#00ff00"}));
                    run(&mut s, "stroke.set", json!({"ids": [clip], "weight": 16}));
                }
                let inner = group;
                let group = if hidden {
                    let outer = rect(&mut s, 0.0, 0.0, 10.0, 10.0, "#000000");
                    run(&mut s, "object.clippingMask.make", json!({"ids": [group, outer]}))["id"].as_u64().unwrap()
                } else {
                    group
                };
                if layer {
                    let mut kind = s.doc().unwrap().doc.layers[0].kind.clone();
                    let NodeKind::Layer { children, clip: clips, .. } = &mut kind else { panic!("layer") };
                    let mut child = node(&s, inner);
                    *children = child.children().unwrap().to_vec();
                    *clips = true;
                    child.kind = kind;
                    let d = std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().doc);
                    child.id = d.alloc_id();
                    d.node_mut(NodeId(inner)).unwrap().kind = NodeKind::Group { children: vec![std::sync::Arc::new(child)], clip: false };
                }
                let before = picture(&s);
                let (ids, _, rasterized) = flatten(&mut s, json!({"ids": [group], "preset": "high"}));
                assert!(changed(&before, &picture(&s)) < 0.005, "layer {layer}, {paint}, hidden {hidden}: clipping paint changed");
                if hidden {
                    assert_eq!(rasterized, 0, "an outer clip hides all the art");
                } else if paint == "none" {
                    assert_eq!(rasterized, 0, "an unpainted clip keeps vector fitting");
                    assert!(!region_gradients(&s, ids[0]).is_empty());
                } else {
                    assert!(rasterized > 0, "painted clips retain the raster fallback");
                }
            }
        }
    }
}

/// Flatten Transparency gives an envelope of a half-transparent rectangle with a Transform effect, and
/// a grid repeat of such a rectangle, the shapes that the canvas draws.
#[test]
fn live_objects_with_effects_in_them_flatten_to_the_shapes_on_the_canvas() {
    let _settings = settings_lock();
    type Make = fn(&mut Session, u64) -> u64;
    let cases: [(&str, Make); 3] = [
        ("envelope", |s, _| run(s, "object.envelope.makeWithWarp", json!({"style": "arc", "bend": 50}))["id"].as_u64().unwrap()),
        ("envelope without Distort Appearance", |s, _| {
            let id = run(s, "object.envelope.makeWithWarp", json!({"style": "arc", "bend": 50}))["id"].as_u64().unwrap();
            run(s, "object.envelope.options", json!({"distortAppearance": false}));
            id
        }),
        ("grid repeat", |s, a| {
            run(s, "object.repeat.grid", json!({"ids": [a], "rows": 1, "cols": 2, "hSpacing": 30, "vSpacing": 0}))["id"].as_u64().unwrap()
        }),
    ];
    for (what, make) in cases {
        let mut s = session();
        let a = rect(&mut s, 60.0, 80.0, 30.0, 40.0, "#ff0000");
        run(&mut s, "effect.apply", json!({"ids": [a], "item": null, "effect": "distort.transform", "params": {"scaleH": 200, "moveH": 10}}));
        run(&mut s, "transparency.set", json!({"ids": [a], "opacity": 50}));
        run(&mut s, "select.set", json!({"ids": [a]}));
        let id = make(&mut s, a);
        let live = picture(&s);
        run(&mut s, "object.flattenTransparency", json!({"ids": [id], "balance": 100}));
        let off = changed(&live, &picture(&s));
        assert!(off < 0.005, "{what}: {off} of the picture changed");
    }
}

#[test]
fn a_distorted_repeater_with_effects_of_its_own_keeps_its_boundary_effects() {
    let _settings = settings_lock();
    for own in [("distort.transform", json!({"moveV": 90})), ("stylize.dropShadow", json!({}))] {
        for clipped in [false, true] {
            let what = format!("{}, clipped {clipped}", own.0);
            let mut s = session();
            let boundary = rect(&mut s, 0.0, 0.0, 100.0, 100.0, "#ffffff");
            let art = rect(&mut s, 0.0, 0.0, 10.0, 10.0, "#ff0000");
            run(&mut s, "effect.apply", json!({"ids": [boundary], "effect": "distort.transform", "params": {"moveH": 90}}));
            let id = run(&mut s, "object.repeater.make", json!({"ids": [boundary, art], "boundary": boundary}))["id"].as_u64().unwrap();
            run(&mut s, "object.repeater.options", json!({"ids": [id], "distorted": true, "clipped": clipped}));
            // The same effect on the group Expand makes of the Repeater, which carries the boundary's.
            run(&mut s, "object.repeat.expand", json!({"ids": [id]}));
            run(&mut s, "effect.apply", json!({"ids": [id], "effect": own.0, "params": own.1}));
            let expanded = picture(&s);
            run(&mut s, "edit.undo", json!({}));
            run(&mut s, "edit.undo", json!({}));
            run(&mut s, "effect.apply", json!({"ids": [id], "effect": own.0, "params": own.1}));
            assert!(matches!(node(&s, id).kind, NodeKind::Repeat(_)), "{what}: the Repeater is live again");
            let live = picture(&s);
            assert!(changed(&live, &expanded) < 0.005, "{what}: the canvas leaves out the boundary's effect ({})", changed(&live, &expanded));
            let past_boundary =
                (0..200u32).flat_map(|y| (120..200u32).map(move |x| (x, y))).filter(|&(x, y)| live.pixel(x, y)[..3] != [255, 255, 255]).count();
            assert!(past_boundary > 0, "{what}: the boundary's effect moves the copies on the canvas");
            let doc = s.doc().unwrap().doc.clone();
            let baked = vectorcraft_render::effects::bake_document(&doc).unwrap();
            let baked = Renderer::new().render_region(&baked, Rect::new(0.0, 0.0, 200.0, 200.0), 1.0, true);
            assert!(changed(&live, &baked) < 0.005, "{what}: the baked copies moved ({})", changed(&live, &baked));
        }
    }
}

#[test]
fn a_distorted_repeater_flattens_and_exports_where_its_boundary_effects_draw_the_copies() {
    let _settings = settings_lock();
    let render = |d: &vectorcraft_doc::Document| Renderer::new().render_region(d, Rect::new(0.0, 0.0, 200.0, 200.0), 1.0, true);
    for transform in [json!({"moveH": 80}), json!({"moveH": 80, "scaleH": 50, "scaleV": 50})] {
        for clipped in [false, true] {
            let what = format!("{transform}, clipped {clipped}");
            let mut s = session();
            let boundary = rect(&mut s, 0.0, 0.0, 100.0, 100.0, "#ffffff");
            let art = rect(&mut s, 0.0, 0.0, 10.0, 10.0, "#ff0000");
            s.edit("Move Boundary Appearance", |doc, _| {
                doc.node_mut(NodeId(boundary)).unwrap().appearance.effects.push(vectorcraft_doc::Effect {
                    id: "distort.transform".into(),
                    params: transform.clone(),
                    visible: true,
                });
                Ok(())
            })
            .unwrap();
            let id = run(&mut s, "object.repeater.make", json!({"ids": [boundary, art], "boundary": boundary}))["id"].as_u64().unwrap();
            run(&mut s, "object.repeater.options", json!({"ids": [id], "distorted": true, "clipped": clipped}));
            run(&mut s, "transparency.set", json!({"ids": [id], "opacity": 50}));
            run(&mut s, "attributes.set", json!({"ids": [id], "url": "https://example.com/r"}));
            s.edit("Knockout Group", |doc, _| {
                doc.node_mut(NodeId(id)).unwrap().knockout = vectorcraft_doc::Knockout::On;
                Ok(())
            })
            .unwrap();
            let before = picture(&s);
            let past_boundary =
                (0..200u32).flat_map(|y| (110..200u32).map(move |x| (x, y))).filter(|&(x, y)| before.pixel(x, y)[..3] != [255, 255, 255]).count();
            assert!(past_boundary > 0, "{what}: the moved copies draw past the boundary");
            let doc = s.doc().unwrap().doc.clone();
            let baked = vectorcraft_render::effects::bake_document(&doc).unwrap();
            let copies = baked.node(NodeId(id)).unwrap();
            assert!(!matches!(copies.kind, NodeKind::Repeat(_)), "{what}: baking expands the Repeater");
            assert_eq!(copies.knockout, vectorcraft_doc::Knockout::Off, "{what}: the copies do not knock each other out");
            // The Repeater draws the distortion it stored, also once the boundary has no effects.
            let mut stored = vectorcraft_doc::Document::clone(&doc);
            stored.node_mut(NodeId(boundary)).unwrap().appearance.effects.clear();
            let baked = vectorcraft_render::effects::bake_document(&stored).unwrap();
            assert!(changed(&before, &render(&baked)) < 0.005, "{what}: the stored distortion is baked");
            let svg = vectorcraft_svg::export(&doc, &Default::default());
            assert!(svg.contains("xlink:href=\"https://example.com/r\""), "{what}: the SVG keeps the Repeater's link");
            let pdf = vectorcraft_pdf::export(&doc, &Default::default()).unwrap();
            for (format, out) in [("SVG", vectorcraft_svg::import(&svg).unwrap()), ("PDF", vectorcraft_pdf::import(&pdf).unwrap())] {
                let exported = render(&out);
                assert!(changed(&before, &exported) < 0.01, "{what}, {format}: the exported copies moved ({})", changed(&before, &exported));
            }
            let (_, _, rasterized) = flatten(&mut s, json!({"ids": [id]}));
            assert_eq!(rasterized, 0, "{what}: the moved copies flatten to vector regions");
            let after = picture(&s);
            assert!(changed(&before, &after) < 0.005, "{what}: the flattened copies moved ({})", changed(&before, &after));
        }
    }
}

/// Flatten Transparency keeps the fade of a soft effect with every preset, live and as the image that
/// Expand Appearance makes of it, over white and with Preserve Alpha.
#[test]
fn soft_effects_keep_their_fade_with_every_preset() {
    let glow = json!({"mode": "multiply", "color": "#000000", "opacity": 100, "blur": 10});
    // Each with a place where less than half of the effect's color shows.
    let effects = [
        ("stylize.dropShadow", json!({"opacity": 100}), 148.5),
        ("stylize.outerGlow", glow, 144.5),
        ("blur.gaussian", json!({"radius": 6}), 142.5),
        ("stylize.feather", json!({"radius": 10}), 136.5),
    ];
    for (effect, params, x) in effects {
        let settings = [(false, "medium", false), (false, "low", false), (false, "high", false), (false, "high", true)];
        for (expanded, preset, preserve_alpha) in settings.into_iter().chain([(true, "high", false), (true, "high", true)]) {
            let what = format!("{effect}, expanded {expanded}, {preset}, Preserve Alpha {preserve_alpha}");
            let mut s = session();
            rect(&mut s, 40.0, 40.0, 100.0, 100.0, "#d0202a");
            run(&mut s, "effect.apply", json!({"effect": effect, "params": params}));
            if expanded {
                run(&mut s, "effect.expandAppearance", json!({}));
                // The image of a blur or a Feather has nothing to flatten at full opacity.
                run(&mut s, "transparency.set", json!({"opacity": 50}));
            }
            let place = Point::new(x, 90.5);
            let before = pixel(&picture(&s), place);
            assert!(before[1] > 100 && before[1] < 240, "{what}: {before:?} is part of the fade");
            let unflattened = s.doc().unwrap().doc.clone();
            run(&mut s, "object.flattenTransparency", json!({"preset": preset, "preserveAlpha": preserve_alpha}));
            assert_ne!(s.doc().unwrap().doc, unflattened, "{what}: nothing flattened");
            let after = pixel(&picture(&s), place);
            assert!(before.iter().zip(after).all(|(a, b)| a.abs_diff(b) <= 6), "{what}: {after:?}, not {before:?}");
        }
    }
}

/// With High Resolution, see-through art in a clip group whose clipping path has a fill flattens to an
/// image of its own. A feathered object below it doesn't soften the edges in that image, except where
/// the image is composited over it, with Preserve Alpha off.
#[test]
fn a_soft_effect_softens_only_the_image_it_is_drawn_into() {
    for preserve_alpha in [true, false] {
        let mut s = session();
        let tile = run(&mut s, "path.create", json!({"d": "M0 0L10 0L5 5Z"}))["id"].as_u64().unwrap();
        run(&mut s, "paint.setFill", json!({"color": "#0000ff"}));
        run(&mut s, "paint.setStroke", json!({"none": true}));
        run(&mut s, "object.pattern.make", json!({"ids": [tile], "name": "Tile", "width": 10, "height": 10, "edit": false}));
        let feathered = rect(&mut s, 20.0, 20.0, 80.0, 80.0, "#d0202a");
        run(&mut s, "effect.apply", json!({"effect": "stylize.feather", "params": {"radius": 10}}));
        let tiled = rect(&mut s, 60.0, 60.0, 100.0, 100.0, "#000000");
        run(&mut s, "paint.setFill", json!({"swatch": "Tile"}));
        run(&mut s, "transparency.set", json!({"opacity": 50}));
        let clip = run(&mut s, "path.create", json!({"d": "M70 50L170 90L150 170L65 150Z"}))["id"].as_u64().unwrap();
        run(&mut s, "object.clippingMask.make", json!({"ids": [tiled, clip]}));
        run(&mut s, "paint.setFill", json!({"ids": [clip], "color": "#ffee00"}));
        let (ids, _, rasterized) = flatten(&mut s, json!({"ids": [feathered, tiled], "preset": "high", "preserveAlpha": preserve_alpha}));
        assert_eq!(rasterized, 2, "Preserve Alpha {preserve_alpha}");
        // How many amounts of opacity each image has, from the bottom up.
        let doc = &s.doc().unwrap().doc;
        let mut opacities = vec![];
        for id in ids {
            doc.node(NodeId(id)).unwrap().walk(&mut |n| {
                if let NodeKind::Image(im) = &n.kind {
                    let (.., alpha) = doc.image_blob(im).unwrap().alpha().unwrap();
                    opacities.push(alpha.into_iter().collect::<std::collections::BTreeSet<u8>>().len());
                }
            });
        }
        assert!(opacities.len() == 2 && opacities[0] > 50, "Preserve Alpha {preserve_alpha}: {opacities:?}");
        // Clear, half opaque, and what rounding makes of that.
        assert_eq!(opacities[1] < 10, preserve_alpha, "Preserve Alpha {preserve_alpha}: {opacities:?}");
    }
}
