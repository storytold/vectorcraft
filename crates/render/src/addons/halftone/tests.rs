//! Vector Halftone's live art: drawn as dots, following its settings, kept while the art doesn't
//! change, and refused past the caps.

use std::sync::Arc;

use craft_geom::{Affine, BezPath, FillRule, PathData, Rect, Shape, shapes};
use serde_json::{Value, json};
use vectorcraft_brush::BrushLookup;
use vectorcraft_color::{BlendMode, Color, Gradient, GradientKind, GradientPaint, GradientStop, Paint};
use vectorcraft_doc::{
    Appearance, AppearanceItem, ArrowAlign, Arrowhead, Document, Effect, FillLayer, Node, NodeId, NodeKind, PatternDef, StrokeAlign, StrokeLayer,
    WidthProfile,
};
use vectorcraft_effects::{
    addons::halftone::{HALFTONE, Halftone},
    try_live_outlines, try_whole_effects,
};

use super::{KEPT, SAMPLED, art, drafted_art};
use crate::{RenderOptions, Renderer};

/// A document with a mid-grey square of side `side` at (`x`, 10) carrying Vector Halftone with
/// `params`, and the square.
fn doc(x: f64, side: f64, params: Value) -> (Document, Node) {
    let mut d = Document::new(200.0, 200.0);
    let grey = Paint::solid(Color::rgb(0.5, 0.5, 0.5));
    let mut n = Node::path(d.alloc_id(), shapes::rectangle(Rect::new(x, 10.0, x + side, 10.0 + side)), Appearance::basic(grey, Paint::None, 0.0));
    n.appearance.effects.push(Effect { id: HALFTONE.into(), params, visible: true });
    let layer = d.layers[0].id;
    d.insert(Some(layer), 0, n).unwrap();
    let n = (*d.layers[0].children().unwrap()[0]).clone();
    (d, n)
}

fn sampled() -> usize {
    SAMPLED.with(std::cell::Cell::get)
}

/// The square's pixels (from (x, 10), `side` wide), drawn on white.
fn square_pixels(d: &Document, x: f64, side: f64) -> Vec<[u8; 4]> {
    let r = Renderer::new().render(d, 200, 200, Affine::IDENTITY, &RenderOptions { background: Some([255; 4]), ..Default::default() });
    let (x0, y0, s) = (x as u32, 10, side as u32);
    (y0..y0 + s).flat_map(|y| (x0..x0 + s).map(move |x| (x, y))).map(|(x, y)| r.pixel(x, y)).collect()
}

#[test]
fn the_effect_draws_the_grey_as_black_dots_on_white() {
    // 6 lpi: 12 pt cells, each half black for the mid-grey.
    let (d, _) = doc(10.0, 60.0, json!({"frequency": 6}));
    let px = square_pixels(&d, 10.0, 60.0);
    let share = |f: &dyn Fn(&[u8; 4]) -> bool| px.iter().filter(|p| f(p)).count() as f64 / px.len() as f64;
    let (black, white) = (share(&|p| p[0] < 40), share(&|p| p[0] > 215));
    assert!(black > 0.25 && white > 0.25, "black {black}, white {white}");
    // Without the effect, the square is grey all over.
    let mut plain = d.clone();
    let id = d.layers[0].children().unwrap()[0].id;
    plain.node_mut(id).unwrap().appearance.effects.clear();
    assert_eq!(square_pixels(&plain, 10.0, 60.0).len(), 60 * 60);
    assert!(square_pixels(&plain, 10.0, 60.0).iter().all(|p| (100..=160).contains(&p[0])));
}

#[test]
fn the_settings_change_the_dots() {
    let look = |params: Value| square_pixels(&doc(20.0, 60.0, params).0, 20.0, 60.0);
    let base = look(json!({"frequency": 18}));
    for other in [
        json!({"frequency": 9}),
        json!({"frequency": 18, "angle": 0}),
        json!({"frequency": 18, "shape": "square"}),
        json!({"frequency": 18, "invert": true}),
        json!({"frequency": 18, "mode": "cmyk"}),
    ] {
        assert_ne!(look(other.clone()), base, "{other}");
    }
    // A red dot colour paints red dots.
    let red = look(json!({"frequency": 18, "color": "#ff0000"}));
    assert!(red.iter().any(|p| p[0] > 215 && p[1] < 40 && p[2] < 40));
    // The art's own colour under each dot.
    let (d, _) = doc(20.0, 60.0, json!({"frequency": 18, "fromArt": true}));
    assert!(square_pixels(&d, 20.0, 60.0).iter().any(|p| (100..=160).contains(&p[0]) && p[0] == p[1]));
}

#[test]
fn unchanged_art_is_not_sampled_again() {
    let (d, n) = doc(30.0, 50.0, json!({"frequency": 12}));
    let before = sampled();
    let first = art(&d, &n).unwrap();
    assert_eq!(sampled(), before + 1);
    // Drawn again, in a copy of the object or of the document, by another renderer: the same dots.
    assert_eq!(art(&d.clone(), &n.clone()), Some(first.clone()));
    square_pixels(&d, 30.0, 50.0);
    square_pixels(&d, 30.0, 50.0);
    assert_eq!(sampled(), before + 1);
    // Changed settings, or a moved object, are sampled again.
    let mut changed = n.clone();
    changed.appearance.effects[0].params = json!({"frequency": 13});
    assert_ne!(art(&d, &changed), Some(first));
    assert_eq!(sampled(), before + 2);
    let (moved, m) = doc(31.0, 50.0, json!({"frequency": 12}));
    art(&moved, &m).unwrap();
    assert_eq!(sampled(), before + 3);
}

/// Art made on another thread, as other tests make it, leaves the art kept on this one, while as
/// much new art on this thread pushes it out.
#[test]
fn halftones_of_another_thread_do_not_push_out_the_art_kept_on_this_one() {
    let fill_cache = || {
        for k in 0..KEPT {
            let (other, m) = doc(60.0 + k as f64, 20.0, json!({"frequency": 12}));
            assert!(art(&other, &m).is_some(), "halftone {k} is made");
        }
    };
    let (d, n) = doc(35.0, 50.0, json!({"frequency": 12}));
    let first = art(&d, &n);
    assert!(first.is_some());
    std::thread::scope(|s| {
        s.spawn(fill_cache);
    });
    let before = sampled();
    assert_eq!(art(&d, &n), first);
    assert_eq!(sampled(), before, "the art is still kept");
    fill_cache();
    let before = sampled();
    assert_eq!(art(&d, &n), first);
    assert_eq!(sampled(), before + 1, "the art used longest ago is let go");
}

/// The dots kept for a brushed path serve a document with the same brushes, and are sampled again for one whose brush has
/// another seed name, which gives its stroke another random variation.
#[test]
fn dots_of_a_brushed_path_follow_the_seed_name_of_its_brush() {
    use vectorcraft_brush::{Brush, BrushKind, Calligraphic, set_seed_name, store};
    let mut plain = Document::new(200.0, 200.0);
    let nib = Calligraphic { angle: 30.0, roundness: 20.0, size: 40.0, variation: [90.0, 0.0, 30.0], modes: None };
    store(&mut plain, &[Brush { name: "Nib".into(), kind: BrushKind::Calligraphic(nib) }]);
    let mut look = Appearance::basic(Paint::None, Paint::solid(Color::BLACK), 1.0);
    look.stroke_mut().unwrap().brush = Some("Nib".into());
    look.effects.push(Effect { id: HALFTONE.into(), params: json!({"frequency": 18}), visible: true });
    let line = shapes::line(craft_geom::Point::new(40.0, 100.0), craft_geom::Point::new(160.0, 100.0));
    let n = Node::path(plain.alloc_id(), line, look);
    let mut seeded = plain.clone();
    set_seed_name(&mut seeded, "Nib", "Pen");

    let first = art(&plain, &n);
    assert!(first.is_some());
    let before = sampled();
    let other = art(&seeded, &n);
    assert_eq!(sampled(), before + 1, "the document with another seed name has dots of its own");
    assert!(other.is_some() && other != first, "the two names vary differently");
    assert!(art(&plain, &n) == first && art(&seeded, &n) == other, "each document shows its own dots");
    assert_eq!(sampled(), before + 1, "both are still kept");
}

/// Dots made while bounds are measured without brush art are kept for drawing, so they cover the
/// brush art too.
#[test]
fn dots_made_while_measuring_without_brush_art_cover_the_brush_art() {
    let mut d = Document::new(200.0, 200.0);
    let mut lib = vectorcraft_brush::library(&d);
    let Some(vectorcraft_brush::BrushKind::Calligraphic(nib)) = lib.iter_mut().find(|b| b.name == "3 pt. Round").map(|b| &mut b.kind) else {
        panic!("the 3 pt. Round brush")
    };
    nib.size = 100.0;
    vectorcraft_brush::store(&mut d, &lib);
    let mut look = Appearance::basic(Paint::None, Paint::solid(Color::BLACK), 1.0);
    look.stroke_mut().unwrap().brush = Some("3 pt. Round".into());
    let line = shapes::line(craft_geom::Point::new(100.0, 90.0), craft_geom::Point::new(100.0, 110.0));
    for clip in [false, true] {
        let mut look = look.clone();
        look.effects.push(Effect { id: HALFTONE.into(), params: json!({"frequency": 18, "clip": clip}), visible: true });
        let n = Node::path(d.alloc_id(), line.clone(), look);
        let dots = crate::brush_fx::without_brush_art(|| art(&d, &n)).unwrap().visual_bounds().unwrap();
        assert!(dots.width() > 80.0, "the 100 pt nib's dots, not those of the 1 pt stroke, clip {clip}: {dots:?}");
    }
}

/// A straight line encloses no area, so Clip to Art clips its dots to what its stroke covers. The
/// dots of a black stroke fill it, with and without a fill on the line, and inverted dots stay in it.
#[test]
fn the_dots_of_a_stroked_line_are_clipped_to_its_stroke() {
    let mut d = Document::new(200.0, 200.0);
    let stroked = Rect::new(40.0, 90.0, 160.0, 110.0);
    let line = shapes::line(craft_geom::Point::new(40.0, 100.0), craft_geom::Point::new(160.0, 100.0));
    let mut dots = |paint: Color, filled: bool, params: Value| {
        let fill = if filled { Paint::solid(Color::WHITE) } else { Paint::None };
        let mut look = Appearance::basic(fill, Paint::solid(paint), 20.0);
        look.effects.push(Effect { id: HALFTONE.into(), params, visible: true });
        let n = Node::path(d.alloc_id(), line.clone(), look);
        art(&d, &n).unwrap().geometric_bounds()
    };
    for filled in [false, true] {
        let b = dots(Color::BLACK, filled, json!({"frequency": 18})).expect("the line keeps its dots");
        let near = |a: f64, b: f64| (a - b).abs() < 0.5;
        assert!(near(b.x0, stroked.x0) && near(b.y0, stroked.y0) && near(b.x1, stroked.x1) && near(b.y1, stroked.y1), "filled {filled}: {b:?}");
    }
    let b = dots(Color::rgb(0.5, 0.5, 0.5), false, json!({"frequency": 18, "invert": true})).expect("the line keeps its inverted dots");
    assert!(b.width() > 100.0 && stroked.inflate(0.5, 0.5).union(b) == stroked.inflate(0.5, 0.5), "{b:?}");
}

/// The dots kept for an open path are not those of the path with Don't Fill Open Paths turned on.
#[test]
fn art_kept_with_the_fill_of_an_open_path_is_not_used_without_it() {
    let (mut d, mut n) = doc(30.0, 50.0, json!({"frequency": 12}));
    let NodeKind::Path { path, .. } = &mut n.kind else { panic!("a path") };
    path.subpaths[0].closed = false;
    let filled = art(&d, &n);
    assert!(filled.is_some());
    d.setup.dont_fill_open_paths = true;
    assert_ne!(art(&d, &n), filled, "the path has no fill to make dots of");
}

/// The profiled body fails to outline, but the ordinary renderer can still use the arrowhead.
fn partially_drawable_outline(d: &mut Document) -> Node {
    let mut line = BezPath::new();
    for _ in 0..2048 {
        line.move_to((65.0, 20.0));
        line.line_to((66.0, 20.0));
        line.line_to((66.0, 21.0));
    }
    let mut failed = Node::path(d.alloc_id(), PathData::from_bezpath(&line), Appearance::basic(Paint::None, Paint::solid(Color::BLACK), 20.0));
    let stroke = failed.appearance.stroke_mut().unwrap();
    stroke.profile = Some(WidthProfile { points: vec![(0.0, 1.0, 1.0), (1.0, 1.0, 1.0)] });
    (stroke.end_arrow, stroke.arrow_align) = (Some(Arrowhead::Triangle), ArrowAlign::Extend);
    stroke.effects.push(vectorcraft_effects::new_effect("path.outlineStroke", &json!({})).unwrap());
    failed
}

#[test]
fn a_failed_strict_outline_neither_reads_nor_replaces_cached_halftone_art() {
    let (mut d, mut n) = doc(95.0, 20.0, json!({"frequency": 13, "clip": false}));
    let failed = partially_drawable_outline(&mut d);
    let halftone = std::mem::take(&mut n.appearance.effects);
    let mut group = Node::group(d.alloc_id(), vec![std::sync::Arc::new(n), std::sync::Arc::new(failed)]);
    group.appearance.effects = halftone;

    let expected = super::make(&d, &group, &Halftone::of(&group).unwrap(), false).unwrap();
    assert!(try_live_outlines(|| art(&d, &group)).is_err(), "cold strict sampling reports the failed outline");
    assert!(art(&d, &group).as_ref() == Some(&expected), "normal sampling keeps the drawable stroke after the rejected edit");
    assert!(try_live_outlines(|| art(&d, &group)).is_err(), "warm strict sampling still checks the outline");
    assert!(art(&d, &group).as_ref() == Some(&expected), "the cached normal art survives strict sampling");
}

#[test]
fn a_failed_strict_outline_neither_reads_nor_replaces_cached_pattern_tiles() {
    let (mut d, n) = doc(90.0, 90.0, json!({}));
    let tile = std::sync::Arc::new(partially_drawable_outline(&mut d));
    let mut pattern = PatternDef::new("Partial outline", vec![tile]);
    pattern.tile = Rect::new(0.0, 0.0, 90.0, 90.0);
    d.patterns.push(pattern);
    let host = d.node_mut(n.id).unwrap();
    host.appearance = Appearance::basic(Paint::Pattern { pattern: "Partial outline".into(), xf: Affine::IDENTITY }, Paint::None, 0.0).into();
    let pixels = || square_pixels(&d, 90.0, 90.0);

    // Verify that the usual tile can paint the arrow after a failed strict render with a cold cache.
    assert!(try_live_outlines(pixels).is_err());
    let normal = pixels();
    assert!(normal.iter().any(|p| p[0] < 80), "the partial outline still paints in the pattern");
    assert!(try_live_outlines(pixels).is_err(), "a cached tile still needs its outlines checked");
    assert!(pixels() == normal, "the ordinary pattern tile survives strict rendering");
}

/// Kept halftone art and pattern tiles do not hide a geometry effect that was left out of them from
/// a render that requires whole effects.
#[test]
fn kept_art_with_an_incomplete_effect_still_fails_a_render_that_requires_whole_effects() {
    let (mut d, mut n) = doc(75.0, 20.0, json!({"frequency": 14, "clip": false}));
    let halftone = std::mem::take(&mut n.appearance.effects);
    let mut cut = n.clone();
    cut.appearance.effects.push(Effect { id: "plugin.test.render.absent".into(), params: json!({}), visible: true });
    let mut whole = Node::group(d.alloc_id(), vec![Arc::new(n.clone())]);
    whole.appearance.effects = halftone;
    let mut group = whole.clone();
    group.children_mut().unwrap().push(Arc::new(cut.clone()));
    assert!(art(&d, &group).is_some(), "drawn without the effect, and kept");
    assert!(try_whole_effects(|| art(&d, &group)).is_err(), "the kept dots");
    assert!(try_whole_effects(|| art(&d, &whole)).is_ok(), "dots of art in full");

    let mut fill = |name: &str, tile: Node| {
        let mut pattern = PatternDef::new(name, vec![Arc::new(tile)]);
        pattern.tile = Rect::new(70.0, 0.0, 110.0, 40.0);
        d.patterns.push(pattern);
        let mut d = d.clone();
        d.node_mut(n.id).unwrap().appearance =
            Appearance::basic(Paint::Pattern { pattern: name.into(), xf: Affine::IDENTITY }, Paint::None, 0.0).into();
        d
    };
    let (plain, incomplete) = (fill("Whole", n.clone()), fill("Incomplete", cut));
    for _ in 0..2 {
        square_pixels(&incomplete, 75.0, 20.0);
        assert!(try_whole_effects(|| square_pixels(&incomplete, 75.0, 20.0)).is_err(), "the kept tile");
        assert!(try_whole_effects(|| square_pixels(&plain, 75.0, 20.0)).is_ok(), "a tile drawn in full");
    }
}

#[test]
fn too_many_cells_draw_the_object_as_it_is() {
    let (d, n) = doc(40.0, 10_000.0, json!({"frequency": 300}));
    assert!(art(&d, &n).is_none());
    // Drawn without dots, and without a panic.
    assert_eq!(square_pixels(&d, 40.0, 100.0).len(), 100 * 100);
    assert!(square_pixels(&d, 40.0, 100.0).iter().all(|p| (100..=160).contains(&p[0])));
    let (d, n) = doc(40.0, 0.0, json!({}));
    assert!(art(&d, &n).is_none(), "no area");
}

/// The dots of a blend evaluated with single strokes, as a DXF export of lines does, are kept apart
/// from the dots the canvas draws.
#[test]
fn dots_of_single_strokes_are_kept_apart() {
    use vectorcraft_doc::{BlendSpacing, BlendSpec, NodeKind, blend::SingleStrokes};
    let mut d = Document::new(300.0, 200.0);
    let keys = [(20.0, 8.0, StrokeAlign::Inside), (180.0, 16.0, StrokeAlign::Outside)].map(|(x, width, align)| {
        let mut look = Appearance::basic(Paint::None, Paint::solid(Color::BLACK), width);
        look.stroke_mut().unwrap().align = align;
        Arc::new(Node::path(d.alloc_id(), shapes::rectangle(Rect::new(x, 40.0, x + 50.0, 90.0)), look))
    });
    let spec = Box::new(BlendSpec { spacing: BlendSpacing::Steps(1), stroke_edges: true, ..Default::default() });
    let mut n = Node::new(d.alloc_id(), NodeKind::Blend { children: keys.to_vec(), spec });
    n.appearance.effects.push(Effect { id: HALFTONE.into(), params: json!({"frequency": 18}), visible: true });
    let layer = d.layers[0].id;
    d.insert(Some(layer), 0, n.clone()).unwrap();
    let drawn = art(&d, &n);
    assert!(drawn.is_some());
    {
        let _single = SingleStrokes::set(true);
        assert_ne!(art(&d, &n), drawn, "the dots kept for the canvas are not used");
    }
    assert_eq!(art(&d, &n), drawn, "the dots of single strokes are not used");
}

/// The art drawn while a 3D and Materials panel control is dragged samples the 3D effect under the
/// halftone at Low quality, and is kept apart from the art sampled at the effect's own quality.
#[test]
fn a_draft_samples_the_3d_effect_at_low_quality() {
    let with = |quality: &str| {
        let (mut d, n) = doc(20.0, 60.0, json!({"frequency": 18}));
        let extrude = json!({"render": {"mode": "rendered", "quality": quality}});
        let effects = &mut d.node_mut(n.id).unwrap().appearance.effects;
        effects.insert(0, Effect { id: vectorcraft_effects::EXTRUDE.into(), params: extrude, visible: true });
        let n = (*d.layers[0].children().unwrap()[0]).clone();
        (d, n)
    };
    let dots = |art: Option<Node>| art.and_then(|g| g.children().cloned());
    let ((low_doc, low), (high_doc, high)) = (with("low"), with("high"));
    let low_dots = dots(art(&low_doc, &low));
    assert!(low_dots.as_ref().is_some_and(|d| !d.is_empty()), "Low draws dots");
    let start = sampled();
    let draft = drafted_art(&high_doc, &high, true);
    assert_eq!(sampled(), start + 1, "a draft samples the object");
    assert_eq!(dots(draft.clone()), low_dots, "a draft of High makes the dots Low makes");
    art(&high_doc, &high);
    assert_eq!(sampled(), start + 2, "the effect's own quality is sampled apart from the draft");
    assert_eq!(drafted_art(&high_doc, &high, true), draft);
    assert_eq!(sampled(), start + 2, "the draft art is kept");
}

/// Inside a limit on 3D geometry the dots are made whole and counted, since they are kept for later
/// drawing, and once the limit is passed no more are made.
#[test]
fn dots_made_inside_a_geometry_limit_are_whole_and_counted() {
    use vectorcraft_effects::addons::halftone::{halftone_art, set_art};
    use vectorcraft_effects::{geometry_work, within_geometry_work};
    set_art(art);
    let (d, n) = doc(33.0, 60.0, json!({"frequency": 6}));
    let before = geometry_work();
    let (first, second) = within_geometry_work(1, || (halftone_art(&d, &n), halftone_art(&d, &n)));
    // The square is five cells wide and high, of 256 steps each.
    assert!(geometry_work() - before >= 25 * 256);
    assert!(first.is_some() && second.is_none());
    let (d, n) = doc(33.0, 60.0, json!({"frequency": 6, "angle": 45}));
    assert_eq!(art(&d, &n), first, "the same dots as without a limit");
}

#[test]
fn unclipped_dots_reach_past_the_object() {
    let (d, n) = doc(50.0, 40.0, json!({"frequency": 9, "invert": true, "clip": false}));
    let b = crate::effect_bounds(&d.symbol_boxes(), &n).unwrap();
    let dots = art(&d, &n).unwrap().visual_bounds().unwrap();
    assert!(b.x0 <= dots.x0 && b.y0 <= dots.y0 && b.x1 >= dots.x1 && b.y1 >= dots.y1, "{b:?} holds {dots:?}");
    assert!(dots.x0 < 50.0, "the inverted white around the object gets dots: {dots:?}");
}

/// Settings of every kind of screen: AM, Hybrid, Scattered, CMYK, Dot Color from Art and Invert.
fn screens() -> Vec<Value> {
    vec![
        json!({"frequency": 18}),
        json!({"frequency": 18, "shape": "euclidean", "screening": "hybrid"}),
        json!({"frequency": 18, "screening": "scattered"}),
        json!({"frequency": 18, "mode": "cmyk"}),
        json!({"frequency": 18, "fromArt": true}),
        json!({"frequency": 18, "invert": true}),
    ]
}

/// A five-pointed star around (60, 60).
fn star() -> PathData {
    let mut path = BezPath::new();
    for k in 0..10 {
        let (turn, r) = (f64::from(k) * std::f64::consts::PI / 5.0 + 0.1, if k % 2 == 0 { 45.0 } else { 18.0 });
        let p = (60.0 + r * turn.sin(), 60.0 - r * turn.cos());
        if k == 0 { path.move_to(p) } else { path.line_to(p) }
    }
    path.close_path();
    PathData::from_bezpath(&path)
}

fn fill(c: Color) -> AppearanceItem {
    AppearanceItem::Fill(FillLayer::new(Paint::solid(c)))
}

fn white_stroke() -> AppearanceItem {
    AppearanceItem::Stroke(StrokeLayer::new(Paint::solid(Color::WHITE), 1.0))
}

/// The star with `items`, carrying Vector Halftone with `params`.
fn halftoned_star(items: Vec<AppearanceItem>, params: Value) -> Node {
    let mut n = Node::path(NodeId(900), star(), Appearance { items, ..Default::default() });
    n.appearance.effects.push(Effect { id: HALFTONE.into(), params, visible: true });
    n
}

#[test]
fn solid_black_art_has_no_holes() {
    let d = Document::new(200.0, 200.0);
    let full = star().to_bezpath().area().abs();
    for shape in ["circle", "ellipse", "square", "diamond", "line", "euclidean", "elliptical", "merging"] {
        for (angle, frequency) in [(0, 18), (30, 12), (45, 20)] {
            // Pure black, and black one level off.
            for black in [Color::BLACK, Color::from_display_rgb([1.0 / 255.0; 3])] {
                let n = halftoned_star(vec![fill(black)], json!({"shape": shape, "angle": angle, "frequency": frequency}));
                let dots = art(&d, &n).unwrap().children().unwrap()[0].path_data().unwrap().clone();
                let dark = craft_pathops::boolean(&dots, FillRule::NonZero, &star(), FillRule::NonZero, craft_pathops::BoolOp::Intersect);
                let dark = dark.to_bezpath().area().abs();
                assert!((dark - full).abs() < 2e-3 * full, "{shape} at {angle}°, {frequency} lpi, {black:?}: {dark} of {full}");
            }
        }
    }
}

/// The dots of a black star are those of the star without its white stroke, on every screen, and
/// the stroke is drawn as it is above them.
#[test]
fn a_white_stroke_stays_a_white_stroke() {
    let d = Document::new(200.0, 200.0);
    for params in screens() {
        let ht = Halftone::from_params(&params);
        let bounds = star().bounds().unwrap().inflate(1.0, 1.0);
        let (region, scale) = ht.plan(bounds).unwrap();
        let read = |items: Vec<AppearanceItem>| {
            let n = Node::path(NodeId(900), star(), Appearance { items, ..Default::default() });
            super::read(&d, vec![n], &ht, region, scale, false).unwrap()
        };
        let grey = fill(Color::rgb(0.2, 0.2, 0.2));
        let (with, without) = (read(vec![grey.clone(), white_stroke()]), read(vec![grey]));
        assert!(with.layers(&ht, bounds) == without.layers(&ht, bounds), "{params}: the stroke changed the dots");
        assert_eq!((with.below.len(), with.above.len()), (0, 1), "{params}");
        assert_eq!(with.above[0].appearance.items, [white_stroke()], "{params}");
    }
}

#[test]
fn a_white_stroke_is_drawn_solid_over_black_dots() {
    let mut d = Document::new(200.0, 200.0);
    let mut stroke = StrokeLayer::new(Paint::solid(Color::WHITE), 6.0);
    let square = shapes::rectangle(Rect::new(20.0, 20.0, 80.0, 80.0));
    stroke.align = StrokeAlign::Inside;
    let items = vec![fill(Color::BLACK), AppearanceItem::Stroke(stroke)];
    let mut n = Node::path(d.alloc_id(), square, Appearance { items, ..Default::default() });
    n.appearance.effects.push(Effect { id: HALFTONE.into(), params: json!({"frequency": 18}), visible: true });
    let layer = d.layers[0].id;
    d.insert(Some(layer), 0, n).unwrap();
    let r = Renderer::new().render(&d, 200, 200, Affine::IDENTITY, &RenderOptions { background: Some([255, 0, 0, 255]), ..Default::default() });
    for at in 22..78 {
        assert_eq!(r.pixel(at, 23), [255; 4], "the stroke at {at}");
    }
    for at in 30..70 {
        let [red, green, blue, _] = r.pixel(at, 50);
        assert!(red.max(green).max(blue) < 40, "the fill at {at}: {red} {green} {blue}");
    }
}

/// A white stroke over brush art that only the live effects in the art bring under it stays above the
/// dots of that art, with the brushed path alone and in a symbol.
#[test]
fn a_white_stroke_over_the_live_effects_of_brush_art_stays_above_the_dots() {
    let ht = Halftone::from_params(&json!({"frequency": 18}));
    for (kind, mut d, _) in vectorcraft_testkit::fixtures::brushed_from_off_the_page() {
        let brushed = Node::clone(&d.layers[0].children().unwrap()[0]);
        d.symbols.push(vectorcraft_doc::Symbol { dynamic: false, name: "Held".into(), art: Arc::new(brushed.clone()) });
        let placed = Node::new(d.alloc_id(), NodeKind::SymbolInstance { symbol: "Held".into(), xf: Affine::IDENTITY });
        for (holder, art) in [("alone", brushed), ("in a symbol", placed)] {
            let tick = Node::path(
                NodeId(900),
                shapes::rectangle(Rect::new(1.0, 98.0, 3.0, 102.0)),
                Appearance { items: vec![white_stroke()], ..Default::default() },
            );
            let (parts, _) = super::separated(&d, vec![Node::group(NodeId(901), vec![Arc::new(art), Arc::new(tick)])], &ht, true);
            assert_eq!((parts.below.len(), parts.above.len()), (0, 1), "{kind} brush {holder}");
        }
    }
}

#[test]
fn a_white_stroke_under_the_fill_is_drawn_under_the_dots() {
    let d = Document::new(200.0, 200.0);
    let group = art(&d, &halftoned_star(vec![white_stroke(), fill(Color::BLACK)], json!({"frequency": 18}))).unwrap();
    let ch = group.children().unwrap();
    assert_eq!(ch.len(), 2);
    assert_eq!(ch[0].appearance.items, [white_stroke()]);
    // Inverted dots that are not clipped fill the paper, so the stroke is drawn over them.
    let params = json!({"frequency": 18, "invert": true, "clip": false});
    let group = art(&d, &halftoned_star(vec![white_stroke(), fill(Color::BLACK)], params)).unwrap();
    assert!(group.children().unwrap().last().unwrap().clips(), "the stroke is cut where the fill covers it");
}

#[test]
fn inverted_dots_without_a_clip_outline_draw_white_strokes_above_them() {
    let (mut d, mut mark) = doc(20.0, 20.0, json!({}));
    mark.appearance.effects.clear();
    d.symbols.push(vectorcraft_doc::Symbol { name: "Mark".into(), art: Arc::new(mark), dynamic: false });
    let placed = Node::new(d.alloc_id(), vectorcraft_doc::NodeKind::SymbolInstance { symbol: "Mark".into(), xf: Affine::IDENTITY });
    let path = shapes::rectangle(Rect::new(60.0, 60.0, 80.0, 80.0));
    let stroke = Node::path(d.alloc_id(), path, Appearance { items: vec![white_stroke()], ..Default::default() });
    let ht = Halftone::from_params(&json!({"clip": true, "invert": true}));
    let (region, scale) = ht.plan(Rect::new(0.0, 0.0, 100.0, 100.0)).unwrap();
    let read = super::read(&d, vec![stroke, placed], &ht, region, scale, false).unwrap();
    assert!(read.outline.is_none() && !read.only_strokes);
    assert!(read.below.is_empty());
    assert_eq!(read.above.len(), 1);
}

#[test]
fn inverted_dots_in_the_empty_part_of_a_clip_group_do_not_hide_a_white_stroke() {
    let path = |id: u64, r: Rect, items| Arc::new(Node::path(NodeId(id), shapes::rectangle(r), Appearance { items, ..Default::default() }));
    let mark = path(2, Rect::new(5.0, 5.0, 20.0, 20.0), vec![fill(Color::BLACK)]);
    let stroke = path(4, Rect::new(50.0, 50.0, 80.0, 80.0), vec![white_stroke()]);
    let away = path(5, Rect::new(150.0, 150.0, 180.0, 180.0), vec![white_stroke()]);
    let clip = |frame, extra: &[Arc<Node>]| {
        let children = [&[path(1, Rect::new(0.0, 0.0, 100.0, 100.0), frame), mark.clone()], extra].concat();
        Node::new(NodeId(3), vectorcraft_doc::NodeKind::Group { children, clip: true })
    };
    let mut black = white_stroke();
    if let AppearanceItem::Stroke(s) = &mut black {
        s.paint = Paint::solid(Color::BLACK);
    }
    let mut d = Document::new(200.0, 200.0);
    let art = clip(vec![], std::slice::from_ref(&stroke));
    d.symbols.push(vectorcraft_doc::Symbol { name: "Mark".into(), art: Arc::new(art), dynamic: false });
    let symbol = Node::new(NodeId(6), vectorcraft_doc::NodeKind::SymbolInstance { symbol: "Mark".into(), xf: Affine::IDENTITY });
    for (invert, below, above) in [(true, 1, 1), (false, 2, 0)] {
        let ht = Halftone::from_params(&json!({"clip": true, "invert": invert}));
        let (region, scale) = ht.plan(Rect::new(0.0, 0.0, 100.0, 100.0)).unwrap();
        // A filled mark with its black stroke moved out around the white one.
        let mut moved = black.clone();
        let out = vectorcraft_effects::new_effect("path.offsetPath", &json!({"offset": 80})).unwrap();
        moved.effects_mut().push(out);
        let ringed = path(8, Rect::new(5.0, 5.0, 20.0, 20.0), vec![fill(Color::BLACK), moved]);
        let arts = [
            vec![(*stroke).clone(), (*ringed).clone()],
            vec![clip(vec![], &[]), (*stroke).clone()],
            vec![(*stroke).clone(), clip(vec![], &[])],
            vec![(*stroke).clone(), clip(vec![black.clone()], &[])],
            vec![symbol.clone()],
            vec![(*stroke).clone(), (*path(7, Rect::new(0.0, 0.0, 100.0, 100.0), vec![black.clone()])).clone()],
        ];
        for (case, mut nodes) in arts.into_iter().enumerate() {
            nodes.push((*away).clone());
            let read = super::read(&d, nodes, &ht, region, scale, false).unwrap();
            assert_eq!((read.below.len(), read.above.len()), (below, above), "invert {invert}, art {case}");
            assert!(!read.above.iter().any(|n| n.visual_bounds().unwrap().x1 > 100.0), "the stroke outside stays below, art {case}");
        }
    }
}

/// Inverted dots fill the stroke of an unfilled line, so a white stroke that only meets that stroke,
/// and not the path of the line, is drawn above them.
#[test]
fn inverted_dots_in_the_stroke_of_a_line_do_not_hide_a_white_stroke() {
    let mut wide = white_stroke();
    if let AppearanceItem::Stroke(s) = &mut wide {
        (s.paint, s.width) = (Paint::solid(Color::BLACK), 40.0);
    }
    let node = |id: u64, path, item| Node::path(NodeId(id), path, Appearance { items: vec![item], ..Default::default() });
    let line = node(1, shapes::line(craft_geom::Point::new(0.0, 100.0), craft_geom::Point::new(100.0, 100.0)), wide);
    let white = node(2, shapes::rectangle(Rect::new(10.0, 70.0, 30.0, 90.0)), white_stroke());
    let d = Document::new(200.0, 200.0);
    for (invert, below, above) in [(true, 0, 1), (false, 1, 0)] {
        let ht = Halftone::from_params(&json!({"clip": true, "invert": invert}));
        let (region, scale) = ht.plan(Rect::new(0.0, 60.0, 100.0, 120.0)).unwrap();
        let read = super::read(&d, vec![white.clone(), line.clone()], &ht, region, scale, false).unwrap();
        assert_eq!((read.below.len(), read.above.len()), (below, above), "invert {invert}");
    }
}

#[test]
fn art_that_is_only_a_white_stroke_draws_that_stroke() {
    let d = Document::new(200.0, 200.0);
    for params in screens().into_iter().chain([json!({"frequency": 18, "invert": true, "clip": false})]) {
        let group = art(&d, &halftoned_star(vec![white_stroke()], params.clone())).unwrap();
        let ch = group.children().unwrap();
        assert_eq!(ch.len(), 1, "{params}");
        assert_eq!(ch[0].appearance.items, [white_stroke()], "{params}");
    }
}

#[test]
fn a_brushed_white_stroke_is_kept_when_the_brush_paints_in_its_color() {
    let mut d = Document::new(200.0, 200.0);
    let brushed = |brush: &str| {
        let mut stroke = StrokeLayer::new(Paint::solid(Color::WHITE), 1.0);
        stroke.brush = Some(brush.into());
        stroke
    };
    for (brush, kept) in [("Charcoal", true), ("Bristle Round", true), ("Leaves", false), ("Confetti", true)] {
        assert_eq!(super::draws_whole(&d, &BrushLookup::default(), &brushed(brush)), kept, "{brush}");
    }
    // The stroke's own brush settings count.
    let mut own = brushed("Charcoal");
    own.brush_options.insert("colorization".into(), json!({"method": "none"}));
    assert!(!super::draws_whole(&d, &BrushLookup::default(), &own));

    let mut confetti = brushed("Confetti");
    confetti.brush_options.insert("brightness_jitter".into(), json!(20.0));
    assert!(!super::draws_whole(&d, &BrushLookup::default(), &confetti));

    let mut with_jitter = vectorcraft_brush::library(&d);
    let brush = with_jitter.iter_mut().find(|b| b.name == "Confetti").unwrap();
    if let vectorcraft_brush::BrushKind::Scatter(scatter) = &mut brush.kind {
        scatter.brightness_jitter = 20.0;
    }
    let mut jitter_doc = d.clone();
    jitter_doc.unknown.insert(vectorcraft_brush::DOC_KEY.into(), json!(with_jitter));
    assert!(!super::draws_whole(&jitter_doc, &BrushLookup::default(), &brushed("Confetti")));
    confetti.brush_options.insert("brightness_jitter".into(), json!(0.0));
    assert!(super::draws_whole(&jitter_doc, &BrushLookup::default(), &confetti));

    let mut with_gradient = vectorcraft_brush::library(&d);
    let brush = with_gradient.iter_mut().find(|b| b.name == "Charcoal").unwrap();
    let stops = vec![GradientStop::new(0.0, Color::BLACK), GradientStop::new(1.0, Color::WHITE)];
    let gradient = Paint::Gradient(Box::new(GradientPaint::new(Gradient::new(GradientKind::Linear, stops))));
    let patch = Node::path(NodeId(1), shapes::rectangle(Rect::new(0.0, 0.0, 20.0, 10.0)), Appearance::basic(gradient, Paint::None, 0.0));
    *brush.art_mut().into_iter().next().unwrap() = Node::group(NodeId(2), vec![Arc::new(patch)]);
    let mut gradient_doc = d.clone();
    gradient_doc.unknown.insert(vectorcraft_brush::DOC_KEY.into(), json!(with_gradient));
    assert!(!super::draws_whole(&gradient_doc, &BrushLookup::default(), &brushed("Charcoal")));

    use BlendMode::{Multiply, Normal};
    let shape = shapes::rectangle(Rect::new(0.0, 0.0, 20.0, 10.0));
    let blends = [(Normal, Normal, Normal), (Multiply, Normal, Normal), (Normal, Multiply, Normal), (Normal, Normal, Multiply)];
    for (node, fill_mode, stroke_mode) in blends {
        let fill = FillLayer { blend: fill_mode, ..FillLayer::new(Paint::solid(Color::BLACK)) };
        let stroke = StrokeLayer { blend: stroke_mode, ..StrokeLayer::new(Paint::solid(Color::BLACK), 1.0) };
        let appearance = Appearance { items: vec![AppearanceItem::Fill(fill), AppearanceItem::Stroke(stroke)], ..Default::default() };
        let mut patch = Node::path(NodeId(1), shape.clone(), appearance);
        patch.blend = node;
        assert_eq!(super::tints_art(&patch), (node, fill_mode, stroke_mode) == (Normal, Normal, Normal));
    }

    let frame = shapes::rectangle(Rect::new(0.0, 0.0, 20.0, 10.0));
    let mut text = vectorcraft_doc::TextObject::point(craft_geom::Point::ZERO, "Ink", vectorcraft_doc::CharStyle::default());
    text.kind = vectorcraft_doc::TextKind::Area { frame };
    let frame_paint = Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0);
    let mut text_brushes = vectorcraft_brush::library(&d);
    let mut text_doc = d.clone();
    for paint in [None, Some(Box::new(frame_paint))] {
        let kept = paint.is_none();
        text.type_path_paint = paint;
        let charcoal = text_brushes.iter_mut().find(|b| b.name == "Charcoal").unwrap();
        *charcoal.art_mut().into_iter().next().unwrap() = Node::new(NodeId(1), vectorcraft_doc::NodeKind::Text(Box::new(text.clone())));
        text_doc.unknown.insert(vectorcraft_brush::DOC_KEY.into(), json!(text_brushes));
        assert_eq!(super::draws_whole(&text_doc, &BrushLookup::default(), &brushed("Charcoal")), kept);
    }

    // Changing the brush invalidates the cached halftone.
    let n = halftoned_star(vec![fill(Color::BLACK), AppearanceItem::Stroke(brushed("Charcoal"))], json!({"frequency": 18}));
    let brushed_stroke = |c: &Arc<Node>| c.appearance.stroke().is_some_and(|s| s.brush.is_some());
    let stroked = |d: &Document| art(d, &n).unwrap().children().unwrap().iter().any(brushed_stroke);
    assert!(stroked(&d));
    assert!(!stroked(&gradient_doc));
    let mut library = vectorcraft_brush::library(&d);
    for brush in &mut library {
        if let vectorcraft_brush::BrushKind::Art(a) = &mut brush.kind {
            a.colorization = vectorcraft_brush::Colorization::None;
        }
    }
    d.unknown.insert(vectorcraft_brush::DOC_KEY.into(), json!(library));
    assert!(!stroked(&d));
}

#[test]
fn live_halftone_rerenders_after_a_brush_colorization_edit() {
    use vectorcraft_brush::{BrushKind, Colorization, library, store};

    let mut stroke = StrokeLayer::new(Paint::solid(Color::WHITE), 8.0);
    stroke.brush = Some("Charcoal".into());
    let n = halftoned_star(vec![fill(Color::BLACK), AppearanceItem::Stroke(stroke)], json!({"frequency": 18, "color": "#ff0000", "clip": false}));
    let mut d = super::holding(&Document::new(200.0, 200.0), vec![n]);
    let pixels = |r: &mut Renderer, d: &Document| r.render(d, 200, 200, Affine::IDENTITY, &RenderOptions::default()).pixels;
    let mut r = Renderer::new();
    let before = pixels(&mut r, &d);

    let mut brushes = library(&d);
    let BrushKind::Art(charcoal) = &mut brushes.iter_mut().find(|b| b.name == "Charcoal").unwrap().kind else { panic!("expected an art brush") };
    charcoal.colorization = Colorization::None;
    store(&mut d, &brushes);

    let after = pixels(&mut r, &d);
    assert!(after != before, "the brush edit changes the rendered halftone");
    assert!(after == pixels(&mut Renderer::new(), &d), "the reused renderer draws the updated halftone");
}

/// The dots are made from the art as an export draws it, on screen too: a clipping layer whose Preview
/// is off, with a clip at x 0 to 50 and a square at x 500 to 550, gets no dots past the clip. Inverted,
/// the white paper there would take full dots.
#[test]
fn a_layer_whose_preview_is_off_gets_no_dots_past_its_clip_on_screen() {
    let square = |id, x: f64, fill| {
        Arc::new(Node::path(NodeId(id), shapes::rectangle(Rect::new(x, 0.0, x + 50.0, 50.0)), Appearance::basic(fill, Paint::None, 0.0)))
    };
    let mut layer = Node::layer(NodeId(910), "Outlined", vectorcraft_doc::LayerColor::Preset(0));
    let vectorcraft_doc::NodeKind::Layer { children, clip, preview, .. } = &mut layer.kind else { panic!("a layer") };
    *children = vec![square(911, 0.0, Paint::None), square(912, 500.0, Paint::solid(Color::BLACK))];
    (*clip, *preview) = (true, false);
    let mut group = Node::group(NodeId(913), vec![Arc::new(layer)]);
    group.appearance.effects.push(Effect { id: HALFTONE.into(), params: json!({"frequency": 6, "invert": true, "clip": false}), visible: true });
    let d = Document::new(600.0, 100.0);
    let ht = Halftone::of(&group).unwrap();
    let _screen = crate::placed_document::LayerMode { options: true, outline: false, images: false }.enter();
    let dots = super::make(&d, &group, &ht, false).and_then(|art| art.visual_bounds()).unwrap();
    assert!(dots.x1 < 100.0, "{dots:?} stays at the clip");
}

#[test]
fn thin_scattered_art_can_be_sampled_within_render_limits() {
    use vectorcraft_effects::addons::halftone::Halftone;
    for bounds in
        [Rect::new(0.0, 0.0, 10000.0, 1.0), Rect::new(-1.0, -10000.0, 0.0, 0.0), Rect::new(0.0, 0.0, 8191.0, 1.0), Rect::new(20.0, 20.0, 30.0, 30.0)]
    {
        for mono in [true, false] {
            let (d, n) = doc(0.0, 10.0, json!({"screening": "scattered", "frequency": 72, "mode": if mono { "mono" } else { "cmyk" }}));
            let h = Halftone::of(&n).unwrap();
            let (region, scale) = h.plan(bounds).unwrap();
            let plain = Node::path(n.id, shapes::rectangle(bounds), Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0));
            assert!(super::sample(&d, vec![plain], region, scale, mono, false).is_some(), "{bounds:?}, mono={mono}");
            let (w, h) = crate::raster_size(region, scale).unwrap();
            assert!(w <= 32768 && h <= 32768, "{w} by {h} exceeds the renderer's side limit");
            assert!((f64::from(w) - region.width() * scale).abs() <= 1.0);
            assert!((f64::from(h) - region.height() * scale).abs() <= 1.0);
            assert!(region.x0 < bounds.x0 && region.y0 < bounds.y0 && region.x1 > bounds.x1 && region.y1 > bounds.y1);
        }
    }
}

#[test]
fn sampling_charges_the_display_and_ink_passes() {
    use vectorcraft_doc::ColorMode;
    use vectorcraft_effects::render_allowance::{Allowance, with_allowance};

    for mode in [ColorMode::Rgb, ColorMode::Cmyk] {
        for mono in [false, true] {
            for clip in [false, true] {
                let (mut d, mut n) = doc(10.0, 10.0, json!({}));
                d.color_mode = mode;
                n.appearance.effects.clear();
                let mut ht = Halftone::from_params(&json!({}));
                ht.mono = mono;
                ht.clip = clip;
                let display = if mode == ColorMode::Cmyk { 2 } else { 1 };
                let passes = if mono { display } else { 2 } + if clip { display } else { 0 };
                let allowance = Allowance { images: 1, pixels: 10 * 10 * passes, refused: false };
                let (read, left) = with_allowance(allowance, || super::read(&d, vec![n], &ht, Rect::new(10.0, 10.0, 20.0, 20.0), 1.0, false));
                assert!(read.is_some());
                assert!(!left.refused);
                assert_eq!(left.pixels, 0, "{mode:?}, mono {mono}, clip {clip}");
            }
        }
    }
}
