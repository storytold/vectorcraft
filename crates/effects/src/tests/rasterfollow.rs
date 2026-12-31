//! Raster effects listed before a Transform effect follow it: the Transform effect transforms
//! what they paint.

use std::sync::Arc;

use craft_geom::{Affine, Anchor, BezPath, FillRule, PathData, Point, Rect, Shape, SubPath, Vec2, shapes};
use serde_json::{Value, json};
use vectorcraft_color::{Color, Gradient, GradientKind, GradientPaint, GradientStop, Paint};
use vectorcraft_doc::repeater::BackdropMode;
use vectorcraft_doc::{
    Appearance, AppearanceItem, BlendEase, BlendEaseType, BlendOrientation, BlendSpacing, BlendSpec, Document, Effect, FillLayer, ImageMarks, Node,
    NodeId, NodeKind, PatternDef, RepeatKind, RepeatSpec, StrokeLayer, Symbol,
};

use crate::geometry::{Budget, MAX_EFFECT_LINES, apply_geometry_carrying_within};
use crate::pixel::{Light, StrokeDirection};
use crate::{
    Carry, GeomContext, MAX_LOOKED_AT, PixelFx, RasterFx, apply_geometry_carrying, art_draws, bake_document, expand_outlined, raster_effects,
    raster_effects_draw, raster_effects_of,
};

fn fx(id: &str, params: Value) -> Effect {
    Effect { id: id.into(), params, visible: true }
}

fn shadow(x: f64, y: f64, blur: f64) -> Effect {
    fx("stylize.dropShadow", json!({"x": x, "y": y, "blur": blur}))
}

fn transform(params: Value) -> Effect {
    fx("distort.transform", params)
}

/// The offset and blur of the first Drop Shadow `effects` draw.
fn drawn_shadow(effects: &[Effect]) -> (f64, f64, f64) {
    match raster_effects(effects).first() {
        Some(RasterFx::DropShadow { dx, dy, blur, .. }) => (*dx, *dy, *blur),
        other => panic!("expected a drop shadow, got {other:?}"),
    }
}

fn close(a: (f64, f64, f64), b: (f64, f64, f64)) -> bool {
    (a.0 - b.0).abs() < 1e-9 && (a.1 - b.1).abs() < 1e-9 && (a.2 - b.2).abs() < 1e-9
}

/// A 50 pt red square with `effects`.
fn square(id: u64, effects: Vec<Effect>) -> Node {
    let mut n = Node::path(
        NodeId(id),
        shapes::rectangle(Rect::new(0.0, 0.0, 50.0, 50.0)),
        Appearance::basic(Paint::solid(Color::rgb(1.0, 0.0, 0.0)), Paint::None, 0.0),
    );
    n.appearance.effects = effects;
    n
}

/// In a skewed frame the shadow of a stroke keeps the corners of the stroke, also when a larger object beside
/// it, or the symbol that shows it, hides how far the stroke goes past its path.
#[test]
fn a_skewed_frame_keeps_the_shadow_of_a_stroke_beside_a_larger_object() {
    let line = |id: u64| {
        let mut path = BezPath::new();
        path.move_to((150.0, 150.0));
        path.line_to((250.0, 150.0));
        let look = Appearance::basic(Paint::None, Paint::solid(Color::BLACK), 10.0);
        let mut n = Node::path(NodeId(id), PathData::from_bezpath(&path), look);
        n.appearance.effects = vec![shadow(0.0, 300.0, 0.0)];
        n
    };
    let mut large = square(2, vec![]);
    large.transform(Affine::scale(8.0), false);
    let mut d = Document::new(500.0, 500.0);
    d.symbols.push(Symbol { name: "Line".into(), art: Arc::new(line(3)), dynamic: false });
    let shown = Node::new(NodeId(4), NodeKind::SymbolInstance { symbol: "Line".into(), xf: Affine::IDENTITY });
    let with_large = |n: Node| Node::group(NodeId(9), vec![Arc::new(large.clone()), Arc::new(n)]);
    for (what, n) in [("alone", line(1)), ("beside a square", with_large(line(1))), ("in a symbol", with_large(shown))] {
        let b = crate::preview::raster_paint_in(&d.symbol_boxes(), &n, Affine::new([1.0, 0.0, 1.0, 1.0, 0.0, 0.0])).unwrap();
        // The shadow runs from (150, 445) to (250, 455), and the frame adds y to x.
        assert!(b.x1 >= 705.0 - 1e-6 && b.y1 >= 455.0 - 1e-6, "{what}: {b:?}");
        assert!(b.x1 <= 720.0, "{what}: no more than the margin of the stroke: {b:?}");
    }
}

/// A white Rasterize background and an SVG flood draw on clear input. Blur and SVG Offset need
/// painted input, including when the effect is on a fill at 0% opacity.
#[test]
fn raster_effects_draw_without_art_when_they_create_pixels() {
    let blur = || fx("blur.gaussian", json!({}));
    let white = || fx("rasterize", json!({"background": "white"}));
    let flood = fx(crate::SVG_FILTER, json!({"xml": r#"<filter id="f"><feFlood/></filter>"#}));
    let d = Document::new(100.0, 100.0);
    let raster_effects_draw = |n: &Node, drawn| raster_effects_draw(&d, n, drawn, &mut { MAX_LOOKED_AT }, &mut |_, _, _| None);
    for (effect, alone) in [(blur(), false), (white(), true), (placed_filter(), false), (flood, true)] {
        let on_object = square(1, vec![effect.clone()]);
        assert!(raster_effects_draw(&on_object, true), "{}", effect.id);
        assert_eq!(raster_effects_draw(&on_object, false), alone, "{}", effect.id);
        let mut on_fill = square(2, vec![]);
        on_fill.appearance.fill_mut().unwrap().effects = vec![effect.clone()];
        assert!(raster_effects_draw(&on_fill, true), "{}", effect.id);
        assert_eq!(raster_effects_draw(&on_fill, false), alone, "{}", effect.id);
        on_fill.appearance.fill_mut().unwrap().opacity = 0.0;
        assert_eq!(raster_effects_draw(&on_fill, true), alone, "{}, fill at 0% opacity", effect.id);
    }
}

/// A visible Transform effect that places an image gives the Rasterize effects on each side their
/// own limit, on an object and on a fill at 0% opacity. A later Offset Path keeps the Rasterize
/// effects under one limit. A white image draws only within its limit.
#[test]
fn raster_effects_draw_the_white_image_from_before_a_visible_transform() {
    let d = Document::new(100.0, 100.0);
    let clear = vec![fx("rasterize", json!({"background": "transparent"})); vectorcraft_doc::appearance::MAX_RASTERIZE];
    let white = vec![fx("rasterize", json!({"background": "white"}))];
    let moved = |visible| vec![Effect { visible, ..transform(json!({"moveH": 10})) }];
    let cases = [
        ("before a move", [white.clone(), moved(true), clear.clone()].concat(), true),
        (
            "before a move with Offset Path after it",
            [white.clone(), moved(true), clear.clone(), vec![fx("path.offsetPath", json!({"offset": 5}))]].concat(),
            false,
        ),
        ("before a hidden move", [white.clone(), moved(false), clear.clone()].concat(), false),
        ("before an identity transform", [white.clone(), vec![transform(json!({}))], clear.clone()].concat(), false),
        (
            "before a move with Transform Objects off",
            [white.clone(), vec![transform(json!({"objects": false, "moveH": 10}))], clear.clone()].concat(),
            false,
        ),
        ("past the limit before a move", [white.clone(), clear.clone(), moved(true)].concat(), false),
        ("past the limit after a move", [moved(true), white, clear].concat(), false),
    ];
    for (what, effects, draws) in cases {
        let mut on_object = square(1, effects.clone());
        on_object.appearance.fill_mut().unwrap().opacity = 0.0;
        let mut on_fill = square(2, vec![]);
        let fill = on_fill.appearance.fill_mut().unwrap();
        (fill.opacity, fill.effects) = (0.0, effects);
        for (place, n) in [("object", on_object), ("fill", on_fill)] {
            assert_eq!(raster_effects_draw(&d, &n, false, &mut { MAX_LOOKED_AT }, &mut |_, _, _| None), draws, "{what}, {place}");
        }
    }
}

/// A stroke painted with a gradient with only clear stops draws nothing, so its blur doesn't,
/// unless its brush draws art of its own. At 0% opacity that art draws nothing either. A brush that
/// places no art draws nothing, whatever the stroke's paint.
#[test]
fn a_brushed_strokes_blur_draws_with_the_art_of_its_brush() {
    let clear = |offset| GradientStop { opacity: 0.0, ..GradientStop::new(offset, Color::BLACK) };
    let gradient = Paint::Gradient(Box::new(GradientPaint::new(Gradient::new(GradientKind::Linear, vec![clear(0.0), clear(1.0)]))));
    let d = Document::new(100.0, 100.0);
    let mut clear_art = square(3, vec![]);
    clear_art.opacity = 0.0;
    for (paint, solid) in [(gradient, false), (Paint::solid(Color::BLACK), true)] {
        for opacity in [0.0, 1.0] {
            let what = format!("solid {solid}, opacity {opacity}");
            let mut n = square(1, vec![]);
            *n.appearance = Appearance::basic(Paint::None, paint.clone(), 2.0);
            let stroke = n.appearance.stroke_mut().unwrap();
            stroke.brush = Some("Brush".into());
            stroke.effects = vec![fx("blur.gaussian", json!({}))];
            stroke.opacity = opacity;
            let draws = |art: Option<Vec<Node>>| raster_effects_draw(&d, &n, true, &mut { MAX_LOOKED_AT }, &mut |_, _, _| art.clone());
            assert_eq!(draws(None), solid && opacity > 0.0, "{what}, the document lacks the brush");
            assert_eq!(draws(Some(vec![square(2, vec![])])), opacity > 0.0, "{what}, brush art");
            assert!(!draws(Some(vec![])), "{what}, no copy fits the path");
            assert!(!draws(Some(vec![clear_art.clone()])), "{what}, brush art at 0% opacity");
        }
    }
}

/// The fifth of patterns inside one another draws one color, gray where its art is painted with
/// another pattern, so it draws even when that pattern is empty.
#[test]
fn a_pattern_nested_too_deep_draws_as_its_one_color() {
    for (levels, draws) in [(4, false), (5, true)] {
        let mut d = Document::new(100.0, 100.0);
        let patterned = |level: u32| {
            let mut n = square(1, vec![]);
            n.appearance.fill_mut().unwrap().paint = Paint::Pattern { pattern: level.to_string(), xf: Affine::IDENTITY };
            n
        };
        for level in 1..=levels {
            d.patterns.push(PatternDef::new(&level.to_string(), vec![Arc::new(patterned(level + 1))]));
        }
        d.patterns.push(PatternDef::new(&(levels + 1).to_string(), vec![]));
        let drawn = art_draws(&d, &patterned(1), false, &mut { MAX_LOOKED_AT }, &mut |_, _, _| None);
        assert_eq!(drawn, draws, "{levels} patterns inside one another");
    }
}

/// The search for the one color of a pattern nested too deep takes the objects of its art off those
/// left to look at, and the pattern counts as drawing when they are more.
#[test]
fn the_color_of_a_pattern_nested_too_deep_is_looked_for_within_the_limit() {
    let mut d = Document::new(100.0, 100.0);
    let filled = |paint: Paint| {
        let mut n = square(1, vec![]);
        n.appearance.fill_mut().unwrap().paint = paint;
        Arc::new(n)
    };
    let pattern = |level: u32| Paint::Pattern { pattern: level.to_string(), xf: Affine::IDENTITY };
    for level in 1..=4 {
        d.patterns.push(PatternDef::new(&level.to_string(), vec![filled(pattern(level + 1))]));
    }
    d.patterns.push(PatternDef::new("5", vec![filled(Paint::None); 100]));
    for (limit, draws) in [(MAX_LOOKED_AT, false), (50, true)] {
        let mut left = limit;
        assert_eq!(art_draws(&d, &filled(pattern(1)), false, &mut left, &mut |_, _, _| None), draws, "{limit} objects");
        assert!(limit - left >= 50, "{left} of {limit} left");
    }
}

/// A pattern placed by a transform without an inverse draws nothing, as on the canvas.
#[test]
fn a_pattern_placed_without_an_inverse_does_not_draw() {
    let mut d = Document::new(100.0, 100.0);
    d.patterns.push(PatternDef::new("Tile", vec![Arc::new(square(1, vec![]))]));
    for (xf, draws) in [(Affine::IDENTITY, true), (Affine::scale(0.0), false)] {
        let mut n = square(2, vec![]);
        n.appearance.fill_mut().unwrap().paint = Paint::Pattern { pattern: "Tile".into(), xf };
        assert_eq!(art_draws(&d, &n, false, &mut { MAX_LOOKED_AT }, &mut |_, _, _| None), draws, "{xf:?}");
    }
}

/// Art draws when a fill or stroke of it does, however deep it is in containers, clipping groups,
/// symbols, patterns and live objects. Art at 0% opacity counts only for a file that holds it.
#[test]
fn art_draws_when_a_fill_or_stroke_in_it_does() {
    let mut d = Document::new(100.0, 100.0);
    let faded = |opacity: f32| {
        let mut n = square(1, vec![]);
        n.appearance.fill_mut().unwrap().opacity = opacity;
        n
    };
    for (name, opacity) in [("shown", 1.0), ("clear", 0.0)] {
        d.symbols.push(Symbol { name: name.into(), art: Arc::new(faded(opacity)), dynamic: false });
        d.patterns.push(PatternDef::new(name, vec![Arc::new(faded(opacity))]));
    }
    let instance = |symbol: &str| Node::new(NodeId(4), NodeKind::SymbolInstance { symbol: symbol.into(), xf: Affine::IDENTITY });
    let clipped = |n: Node| {
        let mut clip = square(5, vec![]);
        *clip.appearance = Appearance::default();
        Node::new(NodeId(6), NodeKind::Group { children: vec![Arc::new(clip), Arc::new(n)], clip: true })
    };
    let patterned = |pattern: &str| {
        let mut n = square(7, vec![]);
        n.appearance.fill_mut().unwrap().paint = Paint::Pattern { pattern: pattern.into(), xf: Affine::IDENTITY };
        n
    };
    let blend = |n: &Node| Node::new(NodeId(12), NodeKind::Blend { children: vec![Arc::new(n.clone())], spec: Default::default() });
    let cases = |name: &str, n: Node| {
        [
            ("blend", blend(&n)),
            ("path", n.clone()),
            ("group", Node::group(NodeId(8), vec![Arc::new(n.clone())])),
            ("clipping group", clipped(n)),
            ("symbol instance", instance(name)),
            ("pattern", patterned(name)),
        ]
    };
    for (name, opacity) in [("shown", 1.0), ("clear", 0.0)] {
        for (what, n) in cases(name, faded(opacity)) {
            let draws = |clear_counts| art_draws(&d, &n, clear_counts, &mut { MAX_LOOKED_AT }, &mut |_, _, _| None);
            assert_eq!(draws(false), opacity > 0.0, "{what}, opacity {opacity}");
            assert!(draws(true), "{what}, opacity {opacity}, in a file that holds it");
        }
    }
    // Type draws what its inline graphics draw.
    for (name, draws) in [("shown", true), ("clear", false)] {
        let mut t = vectorcraft_doc::TextObject::point(Point::new(10.0, 60.0), "", Default::default());
        t.runs = vec![vectorcraft_doc::TextRun::inline(vectorcraft_doc::InlineArt::new(name), Default::default())];
        let n = Node::new(NodeId(14), NodeKind::Text(Box::new(t)));
        assert_eq!(art_draws(&d, &n, false, &mut { MAX_LOOKED_AT }, &mut |_, _, _| None), draws, "type with the graphic {name}");
    }
    let draws = |n: &Node, left: &mut usize| art_draws(&d, n, true, left, &mut |_, _, _| None);
    let mut hidden = square(9, vec![]);
    hidden.visible = false;
    assert!(!draws(&Node::group(NodeId(10), vec![Arc::new(hidden)]), &mut { MAX_LOOKED_AT }), "hidden art");
    let mut unpainted = square(11, vec![]);
    *unpainted.appearance = Appearance::basic(Paint::None, Paint::solid(Color::BLACK), 0.0);
    assert!(!draws(&unpainted, &mut { MAX_LOOKED_AT }), "no paint and a stroke without a weight");
    // The group's own fill paints the shape of its unpainted member.
    let mut painted = Node::group(NodeId(13), vec![Arc::new(unpainted.clone())]);
    assert!(!draws(&painted, &mut { MAX_LOOKED_AT }), "a group of unpainted art");
    *painted.appearance = Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0);
    assert!(draws(&painted, &mut { MAX_LOOKED_AT }), "a group with a fill of its own");
    // Calls share what is left to look at, and art past it counts as drawing.
    let mut left = 2;
    assert_eq!([(); 3].map(|()| draws(&unpainted, &mut left)), [false, false, true], "two objects to look at");
}

/// Crop Marks draw around a path, a group and a type frame that paint nothing themselves, also where
/// an instance places them. A hidden Crop Marks effect and one of a group without members draw nothing.
#[test]
fn crop_marks_draw_around_art_without_paint() {
    let bare = |effects: Vec<Effect>| {
        let mut n = square(1, effects);
        n.appearance.items.clear();
        n
    };
    let framed = |effects: Vec<Effect>| {
        let mut t = vectorcraft_doc::TextObject::point(Point::ZERO, "", Default::default());
        t.kind = vectorcraft_doc::text::TextKind::Area { frame: shapes::rectangle(Rect::new(0.0, 0.0, 50.0, 50.0)) };
        t.type_path_paint = Some(Box::new(Appearance { items: vec![], effects, ..Default::default() }));
        Node::new(NodeId(2), NodeKind::Text(Box::new(t)))
    };
    let group = |members: Vec<Node>, effects: Vec<Effect>| {
        let mut g = Node::group(NodeId(3), members.into_iter().map(Arc::new).collect());
        g.appearance.effects = effects;
        g
    };
    let off = || Effect { visible: false, ..crop_marks() };
    let mut d = Document::new(200.0, 200.0);
    for (name, effect) in [("marked", crop_marks()), ("unmarked", off())] {
        d.symbols.push(Symbol { name: name.into(), art: Arc::new(bare(vec![effect])), dynamic: false });
    }
    let instance = |name: &str| Node::new(NodeId(4), NodeKind::SymbolInstance { symbol: name.into(), xf: Affine::IDENTITY });
    for (what, n, draws) in [
        ("a path", bare(vec![crop_marks()]), true),
        ("a path with hidden marks", bare(vec![off()]), false),
        ("a type frame", framed(vec![crop_marks()]), true),
        ("a type frame with hidden marks", framed(vec![off()]), false),
        ("a group", group(vec![bare(vec![])], vec![crop_marks()]), true),
        ("a group around a marked path", group(vec![bare(vec![crop_marks()])], vec![]), true),
        ("a group without members", group(vec![], vec![crop_marks()]), false),
        ("an instance", instance("marked"), true),
        ("an instance with hidden marks", instance("unmarked"), false),
    ] {
        assert_eq!(art_draws(&d, &n, false, &mut { MAX_LOOKED_AT }, &mut |_, _, _| None), draws, "{what}");
    }
}

/// A brushed stroke draws when its path is long enough for a copy of the brush's art: in a symbol, the
/// path as the instance places it. In a pattern it counts as drawing, as each tile places the
/// copies at random. The pieces along the path aren't asked for when the brush's art is clear.
#[test]
fn a_brushed_stroke_draws_when_its_placed_path_fits_a_copy() {
    let mut brushed = square(1, vec![]);
    *brushed.appearance = Appearance::basic(Paint::None, Paint::solid(Color::BLACK), 1.0);
    brushed.appearance.stroke_mut().unwrap().brush = Some("Brush".into());
    let mut d = Document::new(200.0, 200.0);
    d.symbols.push(Symbol { name: "brushed".into(), art: Arc::new(brushed.clone()), dynamic: false });
    d.patterns.push(PatternDef::new("brushed", vec![Arc::new(brushed.clone())]));
    let mut clear_art = square(5, vec![]);
    clear_art.opacity = 0.0;
    for (scale, fits) in [(1.0, false), (2.0, true)] {
        let xf = Affine::scale(scale);
        let instance = Node::new(NodeId(2), NodeKind::SymbolInstance { symbol: "brushed".into(), xf });
        let mut patterned = square(3, vec![]);
        patterned.appearance.fill_mut().unwrap().paint = Paint::Pattern { pattern: "brushed".into(), xf };
        for (what, n, draws) in [("symbol", instance, fits), ("pattern", patterned, true)] {
            // On a shorter path the brush places nothing, or only a tile that is clear.
            for short in [vec![], vec![clear_art.clone()]] {
                let mut art = |path: Option<&BezPath>, _: &StrokeLayer, _: &mut usize| {
                    let is_short = path.is_some_and(|p| p.bounding_box().width() < 75.0);
                    Some(if is_short { short.clone() } else { vec![square(4, vec![])] })
                };
                let looked = art_draws(&d, &n, false, &mut { MAX_LOOKED_AT }, &mut art);
                assert_eq!(looked, draws, "{what} at scale {scale}, {} pieces on a short path", short.len());
            }
        }
    }
    let mut along_paths = 0;
    let draws = art_draws(&d, &brushed, false, &mut { MAX_LOOKED_AT }, &mut |path, _, _| {
        along_paths += usize::from(path.is_some());
        Some(vec![clear_art.clone()])
    });
    assert_eq!((draws, along_paths), (false, 0), "clear brush art");
}

/// The brushed keys of a blend without a spine are drawn where they are, so a brush that places
/// nothing on them doesn't draw. The blend's steps, and keys that it places along a spine, count as
/// drawing.
#[test]
fn a_brushed_blend_key_draws_when_its_path_fits_a_copy() {
    let mut brushed = square(1, vec![]);
    *brushed.appearance = Appearance::basic(Paint::None, Paint::solid(Color::BLACK), 1.0);
    brushed.appearance.stroke_mut().unwrap().brush = Some("Brush".into());
    let mut moved = brushed.clone();
    moved.transform(Affine::translate((60.0, 0.0)), true);
    let d = Document::new(200.0, 200.0);
    let (far, page, path) = (BlendSpacing::Distance(1000.0), BlendOrientation::AlignToPage, BlendOrientation::AlignToPath);
    let spine = PathData::single(SubPath::polyline(&[Point::new(25.0, 25.0), Point::new(85.0, 25.0)], false));
    for (what, spacing, orientation, spine, no_spine, expected) in [
        ("no steps", far, page, None, false, false),
        ("one step", BlendSpacing::Steps(1), page, None, false, true),
        ("turned along the path", far, path, None, false, true),
        ("a spine of its own", far, page, Some(spine.clone()), false, true),
        ("a spine it was made without", far, page, Some(spine), true, false),
    ] {
        let spec = Box::new(BlendSpec { spacing, orientation, spine, no_spine, ..Default::default() });
        let keys = vec![Arc::new(brushed.clone()), Arc::new(moved.clone())];
        let n = Node::new(NodeId(2), NodeKind::Blend { children: keys, spec });
        // The brush has art, and places none of it on the keys' paths.
        let draws =
            art_draws(&d, &n, false, &mut { MAX_LOOKED_AT }, &mut |path, _, _| Some(if path.is_some() { vec![] } else { vec![square(3, vec![])] }));
        assert_eq!(draws, expected, "{what}");
    }
}

/// Placing a brush's pieces measures all of its art, so the art comes off what may be looked at
/// first: a brush whose art holds more objects or anchors than are left counts as drawing, and its
/// pieces aren't asked for.
#[test]
fn a_brushs_whole_art_comes_off_what_is_left_to_look_at() {
    let d = Document::new(100.0, 100.0);
    let mut brushed = square(1, vec![]);
    *brushed.appearance = Appearance::basic(Paint::None, Paint::solid(Color::BLACK), 1.0);
    brushed.appearance.stroke_mut().unwrap().brush = Some("Brush".into());
    // The first member draws, so the rest of the group isn't looked at.
    let members = (0..200).map(|i| Arc::new(square(10 + i, vec![]))).collect();
    let mut masked = square(4, vec![]);
    masked.extras_mut().mask = Some(Box::new(vectorcraft_doc::OpacityMask::new(path_node(5, wavy(200), vec![]), true)));
    let arts = [("200 objects", Node::group(NodeId(2), members)), ("200 anchors", path_node(3, wavy(200), vec![])), ("a mask's anchors", masked)];
    for (what, art) in arts {
        for (limit, expected) in [(100, (true, 0)), (MAX_LOOKED_AT, (false, 1))] {
            let mut along_paths = 0;
            let draws = art_draws(&d, &brushed, false, &mut { limit }, &mut |path, _, _| {
                along_paths += usize::from(path.is_some());
                Some(if path.is_some() { vec![] } else { vec![art.clone()] })
            });
            assert_eq!((draws, along_paths), expected, "{what}, {limit} to look at");
        }
    }
}

/// The steps of a blend draw where its keys don't: between hidden keys, and between a painted key at
/// 0% opacity and an unpainted one at 100%. They draw nothing between clear keys. Steps past what may
/// be looked at count as drawing.
#[test]
fn a_blend_draws_when_its_steps_do() {
    let d = Document::new(100.0, 100.0);
    let key = |visible: bool, opacity: f32, painted: bool| {
        let mut n = square(1, vec![]);
        (n.visible, n.opacity) = (visible, opacity);
        if !painted {
            *n.appearance = Appearance::basic(Paint::None, Paint::None, 0.0);
        }
        Arc::new(n)
    };
    // The second key is 30 pt to the right of the first.
    let blend = |spacing, mut keys: [Arc<Node>; 2]| {
        Arc::make_mut(&mut keys[1]).transform(Affine::translate((30.0, 0.0)), true);
        let spec = Box::new(BlendSpec { spacing, ..Default::default() });
        Node::new(NodeId(2), NodeKind::Blend { children: keys.to_vec(), spec })
    };
    let draws = |n: &Node, left: &mut usize| art_draws(&d, n, false, left, &mut |_, _, _| None);
    for (what, keys, expected) in [
        ("hidden keys", [key(false, 1.0, true), key(false, 1.0, true)], true),
        ("hidden keys at 0% opacity", [key(false, 0.0, true), key(false, 0.0, true)], false),
        ("hidden keys without paint", [key(false, 1.0, false), key(false, 1.0, false)], false),
        ("a clear key and an unpainted one", [key(true, 0.0, true), key(true, 1.0, false)], true),
    ] {
        let spacings = [
            // As few as one step.
            BlendSpacing::Steps(0),
            BlendSpacing::Steps(1),
            BlendSpacing::Steps(1000),
            BlendSpacing::Distance(1.0),
            BlendSpacing::SmoothColor,
        ];
        for spacing in spacings {
            let n = blend(spacing, keys.clone());
            assert_eq!(draws(&n, &mut { MAX_LOOKED_AT }), expected, "{what}, {spacing:?}");
        }
        let without_steps = blend(BlendSpacing::Distance(1000.0), keys);
        assert!(!draws(&without_steps, &mut { MAX_LOOKED_AT }), "{what}, nearer than the distance between steps");
    }
    let clear = blend(BlendSpacing::Steps(1000), [key(false, 0.0, true), key(false, 0.0, true)]);
    let mut left = MAX_LOOKED_AT;
    assert!(!draws(&clear, &mut left), "clear steps");
    let looked_at = MAX_LOOKED_AT - left;
    assert!((16..100).contains(&looked_at), "four steps of the eight anchors are looked at, not 1,000: {looked_at}");
    assert!(draws(&clear, &mut 2), "steps past what may be looked at");
    // A single step takes a pattern from the nearer key by the color shift.
    let mut d = Document::new(100.0, 100.0);
    d.patterns.push(PatternDef::new("Dots", vec![Arc::new(square(3, vec![]))]));
    let mut patterned = Node::clone(&key(false, 1.0, true));
    patterned.appearance.fill_mut().unwrap().paint = Paint::Pattern { pattern: "Dots".into(), xf: Affine::IDENTITY };
    let keys = vec![Arc::new(patterned), key(false, 1.0, false)];
    let [behind, middle, ahead] = [-50.0, 0.0, 50.0].map(|color_shift| {
        let spec = Box::new(BlendSpec { spacing: BlendSpacing::Steps(1), color_shift, ..Default::default() });
        let n = Node::new(NodeId(2), NodeKind::Blend { children: keys.clone(), spec });
        art_draws(&d, &n, false, &mut { MAX_LOOKED_AT }, &mut |_, _, _| None)
    });
    assert!(!middle, "the middle step takes the unpainted key's paint");
    assert_ne!(behind, ahead, "the color shift moves the step to the patterned key one way only");
    // At -100% the colors of up to 15 steps are all nearer the second key, the unpainted one.
    for (steps, color_shift, expected) in
        [(2, 0.0, true), (2, 100.0, true), (2, -100.0, false), (14, -100.0, false), (16, -100.0, true), (1000, -100.0, true)]
    {
        let spec = Box::new(BlendSpec { spacing: BlendSpacing::Steps(steps), color_shift, ..Default::default() });
        let n = Node::new(NodeId(2), NodeKind::Blend { children: keys.clone(), spec });
        let draws = art_draws(&d, &n, false, &mut { MAX_LOOKED_AT }, &mut |_, _, _| None);
        assert_eq!(draws, expected, "{steps} steps, color shift {color_shift}");
    }
    // The easing chooses the key that a step is a copy of. Ease In puts both steps nearer the first
    // key, the unpainted one, and does nothing between keys in one place, which have no line.
    d.symbols.push(Symbol { name: "shown".into(), art: Arc::new(square(4, vec![])), dynamic: false });
    let center = |n: &Node| n.geometric_bounds().unwrap().center();
    for (ramp, x, expected) in [(0.0, 60.0, true), (1.0, 60.0, false), (1.0, 0.0, true)] {
        let mut instance = Node::new(NodeId(5), NodeKind::SymbolInstance { symbol: "shown".into(), xf: Affine::IDENTITY });
        instance.transform(Affine::translate(center(&keys[1]) - center(&instance) + Vec2::new(x, 0.0)), true);
        instance.visible = false;
        let spec = BlendSpec {
            spacing: BlendSpacing::Steps(2),
            orientation: BlendOrientation::AlignToPath,
            ease: BlendEase { kind: BlendEaseType::In, ramp },
            ..Default::default()
        };
        let n = Node::new(NodeId(2), NodeKind::Blend { children: vec![keys[1].clone(), Arc::new(instance)], spec: Box::new(spec) });
        let draws = art_draws(&d, &n, false, &mut { MAX_LOOKED_AT }, &mut |_, _, _| None);
        assert_eq!(draws, expected, "ramp {ramp}, {x} pt apart");
    }
    // Blended to a copy twice its size, a blend of hidden keys 10 pt apart has them 16 pt apart at
    // 3/5 of the way and 18 pt apart at 4/5. At a distance of 11.5 pt it makes a step from 17.25 pt.
    let inner = |scale: f64| {
        let side = |x: f64| {
            let mut n = Node::clone(&key(false, 1.0, true));
            n.transform(Affine::translate((x, 0.0)), true);
            Arc::new(n)
        };
        let spec = Box::new(BlendSpec { spacing: BlendSpacing::Distance(11.5), ..Default::default() });
        let mut n = Node::new(NodeId(6), NodeKind::Blend { children: vec![side(0.0), side(10.0)], spec });
        n.transform(Affine::scale(scale), true);
        n.visible = false;
        Arc::new(n)
    };
    let spec = Box::new(BlendSpec { spacing: BlendSpacing::Steps(4), ..Default::default() });
    let n = Node::new(NodeId(2), NodeKind::Blend { children: vec![inner(1.0), inner(2.0)], spec });
    assert!(art_draws(&d, &n, false, &mut { MAX_LOOKED_AT }, &mut |_, _, _| None), "the last copy of the inner blend");
    // Each pair of keys has its own count: the patterned key is too near the next one for a step, and
    // the many steps after that are between unpainted keys.
    let unpainted = |x: f64| {
        let mut n = Node::clone(&keys[1]);
        n.transform(Affine::translate((x, 0.0)), true);
        Arc::new(n)
    };
    let spec = Box::new(BlendSpec { spacing: BlendSpacing::Distance(1.0), ..Default::default() });
    let n = Node::new(NodeId(2), NodeKind::Blend { children: vec![keys[0].clone(), keys[1].clone(), unpainted(500.0)], spec });
    let mut left = MAX_LOOKED_AT;
    assert!(!art_draws(&d, &n, false, &mut left, &mut |_, _, _| None), "no step takes the pattern");
    let looked_at = MAX_LOOKED_AT - left;
    assert!((16..200).contains(&looked_at), "not all of the 499 steps are looked at: {looked_at}");
}

/// A Repeater whose copies take a color from its backdrop draws source art with only a clear
/// gradient, but not art at 0% opacity or without paint. The boundary draws nothing itself.
#[test]
fn a_repeater_draws_the_color_its_copies_sample() {
    let d = Document::new(100.0, 100.0);
    let clear = |offset| GradientStop { opacity: 0.0, ..GradientStop::new(offset, Color::BLACK) };
    let gradient = Paint::Gradient(Box::new(GradientPaint::new(Gradient::new(GradientKind::Linear, vec![clear(0.0), clear(1.0)]))));
    for (what, paint, opacity, sampled) in [
        ("clear gradient", gradient.clone(), 1.0, true),
        ("clear gradient at 0% opacity", gradient, 0.0, false),
        ("no paint", Paint::None, 1.0, false),
    ] {
        let mut source = square(1, vec![]);
        *source.appearance = Appearance::basic(paint, Paint::None, 0.0);
        source.opacity = opacity;
        for samples in [false, true] {
            let mut spec = RepeatSpec::repeater(vec![Arc::new(source.clone())], Arc::new(square(2, vec![])));
            if samples && let RepeatKind::Repeater(grid) = &mut spec.kind {
                grid.backdrop.colorizer = BackdropMode::BackdropContent;
            }
            let n = Node::new(NodeId(3), NodeKind::Repeat(spec));
            let draws = art_draws(&d, &n, false, &mut { MAX_LOOKED_AT }, &mut |_, _, _| None);
            assert_eq!(draws, samples && sampled, "{what}, sampled colors {samples}");
        }
    }
}

/// The brushed strokes of an export share what is left to look at: once the pieces of one have used
/// it, no more are made, and the strokes after it count as drawing.
#[test]
fn brushed_strokes_share_what_is_left_to_look_at() {
    let d = Document::new(100.0, 100.0);
    let mut brushed = square(1, vec![]);
    *brushed.appearance = Appearance::basic(Paint::None, Paint::solid(Color::BLACK), 1.0);
    let stroke = brushed.appearance.stroke_mut().unwrap();
    stroke.brush = Some("Brush".into());
    stroke.effects = vec![fx("blur.gaussian", json!({}))];
    let mut clear_piece = square(2, vec![]);
    clear_piece.opacity = 0.0;
    let (mut left, mut made) = (100, 0);
    for i in 0..10 {
        // Brush art that draws, whose 80 pieces along the path don't.
        let draws = raster_effects_draw(&d, &brushed, true, &mut left, &mut |path, _, left| {
            if path.is_none() {
                return Some(vec![square(3, vec![])]);
            }
            let pieces = (*left).min(80);
            *left -= pieces;
            made += pieces;
            Some(vec![clear_piece.clone(); pieces])
        });
        assert_eq!(draws, i > 0, "stroke {i}");
    }
    assert!(made <= 100, "the strokes made {made} pieces for 100 objects to look at");
}

#[test]
fn a_transform_after_a_drop_shadow_scales_its_offset_and_blur() {
    for strokes in [false, true] {
        let effects = [shadow(10.0, 10.0, 4.0), transform(json!({"scaleH": 200, "scaleV": 200, "strokes": strokes}))];
        assert!(close(drawn_shadow(&effects), (20.0, 20.0, 8.0)), "Scale Strokes & Effects {strokes}: {:?}", drawn_shadow(&effects));
    }
}

#[test]
fn a_drop_shadow_after_a_transform_keeps_its_offset() {
    let effects = [transform(json!({"scaleH": 200, "scaleV": 200, "strokes": true})), shadow(10.0, 10.0, 4.0)];
    assert!(close(drawn_shadow(&effects), (10.0, 10.0, 4.0)), "{:?}", drawn_shadow(&effects));
}

#[test]
fn the_offset_follows_an_uneven_scale_a_rotation_and_a_reflection() {
    let uneven = [shadow(10.0, 10.0, 4.0), transform(json!({"scaleH": 200, "scaleV": 100}))];
    assert!(close(drawn_shadow(&uneven), (20.0, 10.0, 4.0 * 2f64.sqrt())), "{:?}", drawn_shadow(&uneven));
    // A turn of 90° counterclockwise on screen takes an offset to the right to one upward.
    let turned = [shadow(10.0, 0.0, 4.0), transform(json!({"rotate": 90}))];
    let (dx, dy, blur) = drawn_shadow(&turned);
    assert!(dx.abs() < 1e-9 && (dy + 10.0).abs() < 1e-9 && (blur - 4.0).abs() < 1e-9, "{dx} {dy} {blur}");
    let reflected = [shadow(10.0, 0.0, 4.0), transform(json!({"reflectX": true}))];
    assert!(close(drawn_shadow(&reflected), (-10.0, 0.0, 4.0)), "{:?}", drawn_shadow(&reflected));
}

#[test]
fn transforms_after_the_shadow_apply_in_order() {
    let effects = [shadow(10.0, 0.0, 0.0), transform(json!({"scaleH": 200, "scaleV": 200})), transform(json!({"rotate": 90}))];
    let (dx, dy, _) = drawn_shadow(&effects);
    assert!(dx.abs() < 1e-9 && (dy + 20.0).abs() < 1e-9, "{dx} {dy}");
    // Only the Transform after a shadow moves it.
    let between = [shadow(10.0, 0.0, 0.0), transform(json!({"scaleH": 200, "scaleV": 200})), shadow(0.0, 10.0, 0.0)];
    let drawn = raster_effects(&between);
    let offsets: Vec<(f64, f64)> = drawn
        .iter()
        .filter_map(|r| match r {
            RasterFx::DropShadow { dx, dy, .. } => Some((*dx, *dy)),
            _ => None,
        })
        .collect();
    assert_eq!(offsets, vec![(20.0, 0.0), (0.0, 10.0)]);
}

/// The bounds of what `effects` make of a 50 pt square at the origin.
fn made_of_square(effects: &[Effect]) -> Rect {
    let b = Rect::new(0.0, 0.0, 50.0, 50.0);
    crate::apply_geometry(effects, &shapes::rectangle(b), b).bounds().unwrap()
}

/// A Transform effect scaling 200 % about the center of its bounds.
fn doubled() -> Effect {
    transform(json!({"scaleH": 200, "scaleV": 200}))
}

/// A Transform effect scales about a point of the box that the art and the visible raster effects
/// listed before it fill: a shadow past the square's right and bottom sides moves the center. One
/// listed after it, a hidden one, one that paints nothing past the art, Rasterize and Radial Blur
/// leave the point on the square's own bounds.
#[test]
fn a_transforms_reference_point_counts_the_raster_effects_before_it() {
    let corner = || transform(json!({"scaleH": 200, "scaleV": 200, "reference": 0}));
    let mut hidden = shadow(10.0, 10.0, 0.0);
    hidden.visible = false;
    let clear = fx("stylize.dropShadow", json!({"x": 10, "y": 10, "blur": 0, "opacity": 0}));
    let own = Rect::new(-25.0, -25.0, 75.0, 75.0);
    let cases = [
        // The square and its shadow fill 0..60: about (30, 30).
        ("a shadow", vec![shadow(10.0, 10.0, 0.0), doubled()], Rect::new(-30.0, -30.0, 70.0, 70.0)),
        // With its blur the shadow fills 6..64 across and -4..54 down: about (32, 25).
        ("a blurred shadow", vec![shadow(10.0, 0.0, 4.0), doubled()], Rect::new(-32.0, -25.0, 68.0, 75.0)),
        // From the top left corner of -5..55.
        ("a glow", vec![fx("stylize.outerGlow", json!({"blur": 5})), corner()], Rect::new(5.0, 5.0, 105.0, 105.0)),
        ("a blur", vec![fx("blur.gaussian", json!({"radius": 5})), corner()], Rect::new(5.0, 5.0, 105.0, 105.0)),
        // The first effect makes -30..70 by -25..75 and a shadow 20 pt to the right: about (30, 25) again.
        ("two Transform effects", vec![shadow(10.0, 0.0, 0.0), doubled(), doubled()], Rect::new(-90.0, -75.0, 110.0, 125.0)),
        ("a shadow after it", vec![doubled(), shadow(10.0, 10.0, 0.0)], own),
        ("a hidden shadow", vec![hidden, doubled()], own),
        ("a shadow at 0% opacity", vec![clear, doubled()], own),
        ("a feather", vec![fx("stylize.feather", json!({"radius": 5})), corner()], Rect::new(0.0, 0.0, 100.0, 100.0)),
        ("a rasterize", vec![fx(crate::RASTERIZE, json!({"addAround": 10})), corner()], Rect::new(0.0, 0.0, 100.0, 100.0)),
        ("a radial blur", vec![fx("blur.radial", json!({"amount": 50})), corner()], Rect::new(0.0, 0.0, 100.0, 100.0)),
    ];
    for (what, effects, want) in cases {
        let got = made_of_square(&effects);
        assert!(rects_near(&[got], &[want]), "{what}: {got:?}, not {want:?}");
    }
    // Other effects read the bounds of the art alone.
    for other in [fx("distort.twist", json!({"angle": 40})), fx("warp.arc", json!({"bend": 40}))] {
        assert_eq!(made_of_square(&[shadow(10.0, 10.0, 0.0), other.clone()]), made_of_square(std::slice::from_ref(&other)), "{}", other.id);
    }
    // Baked for export, the square is where the canvas draws it.
    let b = baked(square(20, vec![shadow(10.0, 10.0, 0.0), doubled()])).geometric_bounds().unwrap();
    assert!(rects_near(&[b], &[Rect::new(-30.0, -30.0, 70.0, 70.0)]), "{b:?}");
}

/// The reference point after a Transform effect with Random on counts the shadow before both by the
/// shares that the object takes, listed or stored.
#[test]
fn a_reference_point_after_a_random_transform_counts_the_shadow_by_its_shares() {
    let params = json!({"scaleH": 300, "random": true});
    let mut n = square(29, vec![shadow(20.0, 0.0, 0.0), transform(params.clone()), doubled()]);
    let made = |effects: &[Effect]| {
        let b = Rect::new(0.0, 0.0, 50.0, 50.0);
        let ctx = GeomContext { seed: 29, ..GeomContext::default() };
        crate::apply_geometry_with(effects, &shapes::rectangle(b), b, &ctx).bounds().unwrap()
    };
    let first = made(&n.appearance.effects[..2]);
    let share = (moved_by(&params, 29) * Point::new(20.0, 0.0)).x;
    assert!(share > 20.1, "the shares scale the shadow's offset: {share}");
    // Doubled about the center of what the first effect made and its shadow.
    let (cx, cy) = ((first.x0 + first.x1 + share) / 2.0, first.center().y);
    let want = Rect::new(2.0 * first.x0 - cx, 2.0 * first.y0 - cy, 2.0 * first.x1 - cx, 2.0 * first.y1 - cy);
    let live = made(&n.appearance.effects);
    crate::pin_transforms(&mut n);
    n.appearance.effects.retain(|e| !crate::is_raster(&e.id));
    let pinned = made(&n.appearance.effects);
    assert!(rects_near(&[live, pinned], &[want, want]), "{live:?} {pinned:?}, not {want:?}");
}

/// The wireframe of a fill's 3D effect measures the fill's shadow as the canvas does: the object's
/// Transform effect doubles the 10 pt offset, so a reflection after both moves the edges 20 pt.
#[test]
fn a_fills_wireframe_measures_its_shadow_as_the_objects_transform_leaves_it() {
    for three_d in [crate::EXTRUDE, crate::REVOLVE] {
        let center = |later: Vec<Effect>| {
            let mut n = fill_square(30, [vec![fx(three_d, json!({}))], later].concat());
            n.appearance.effects = vec![doubled()];
            let edges = crate::three_d_wireframe_in(None, &n).unwrap();
            edges.iter().filter_map(PathData::bounds).reduce(|a, b| a.union(b)).unwrap().center()
        };
        let plain = center(vec![]);
        let reflected = center(vec![shadow(10.0, 0.0, 0.0), transform(json!({"reflectX": true}))]);
        assert!((reflected.x - plain.x - 20.0).abs() < 0.01, "{three_d}: {plain:?} to {reflected:?}");
    }
}

/// A Transform effect that stores a visible Transform effect with Random on depends on the object's
/// id. The effects it stores keep no loaded texture image.
#[test]
fn stored_effects_tell_the_seed_and_keep_no_texture_image() {
    for random in [true, false] {
        let mut n = square(31, vec![shadow(10.0, 0.0, 0.0), transform(json!({"scaleH": 150, "random": random})), doubled()]);
        assert!(!crate::is_id_seeded(&n.appearance.effects[2]));
        crate::pin_transforms(&mut n);
        assert_eq!(crate::is_id_seeded(&n.appearance.effects[2]), random);
    }
    let pastels = fx("artistic.roughPastels", json!({"texture": "loaded", "textureImage": "AAAA"}));
    // Rough Pastels paints nothing past the art: the shadow is what makes the list worth storing.
    let mut n = square(32, vec![shadow(10.0, 0.0, 0.0), pastels, doubled()]);
    crate::pin_transforms(&mut n);
    let stored = &n.appearance.effects[2].params["_rasterEffects"][1];
    assert_eq!((stored["id"].as_str(), stored["params"].get("textureImage")), (Some("artistic.roughPastels"), None));
    assert_eq!(n.appearance.effects[1].params["textureImage"], "AAAA");
}

/// Copies are made about the same point: the first copy of a square with a shadow doubles about the
/// center of the two, for a path, a fill's own Transform effect and a group.
#[test]
fn copies_are_made_about_the_art_with_the_raster_effects_before_them() {
    let effects = || vec![shadow(10.0, 10.0, 0.0), transform(json!({"scaleH": 200, "scaleV": 200, "copies": 1}))];
    let arts = [
        ("a path", crate::reshape(None, &square(21, effects()), None)),
        ("a fill", crate::reshape(None, &fill_square(21, effects()), None)),
        ("a group", crate::evaluate_container(None, &group(22, vec![square(21, vec![])], effects()))),
    ];
    for (what, art) in arts {
        let got = painted_bounds(&art.unwrap());
        // The copy is the lowest.
        let want = [Rect::new(-30.0, -30.0, 70.0, 70.0), Rect::new(0.0, 0.0, 50.0, 50.0)];
        assert!(rects_near(&got, &want), "{what}: {got:?}");
    }
}

/// The bounds of each path under `art` that paints, in paint order. The empty stroke of an object
/// whose fill has its own Transform effect stays on a path of its own, which draws nothing.
fn painted_bounds(art: &Node) -> Vec<Rect> {
    let mut out = vec![];
    art.walk(&mut |n| {
        if matches!(n.kind, NodeKind::Path { .. }) && n.appearance.items.iter().any(crate::paints) {
            out.extend(n.geometric_bounds());
        }
    });
    out
}

/// The bounds of what the effects of the first fill of `n` make of `path`.
fn made_by_fill(n: &Node, path: &PathData) -> Rect {
    let item = n.appearance.items.first().unwrap();
    crate::geometry::apply_geometry_with(item.effects(), path, path.bounds().unwrap(), &GeomContext::of(n).item(item)).bounds().unwrap()
}

/// A Transform effect keeps its reference point once the raster effects before it are taken out of
/// its list ([`crate::pin_transforms`]), and scales what it stored with the art. The shadow of a
/// fill counts as the object's own Transform effect leaves it.
#[test]
fn a_pinned_transform_keeps_its_reference_point_without_its_raster_effects() {
    let mut n = square(23, vec![shadow(10.0, 10.0, 0.0), doubled()]);
    *n.appearance.items[0].effects_mut() = vec![shadow(10.0, 10.0, 0.0), doubled()];
    // The object's Transform effect makes 100 pt of the square's 50 and 20 pt of the fill's shadow,
    // so the fill's own doubles the 100 pt about the center of 120 pt.
    let path = shapes::rectangle(Rect::new(0.0, 0.0, 100.0, 100.0));
    let by_fill = Rect::new(-60.0, -60.0, 140.0, 140.0);
    let live = made_by_fill(&n, &path);
    assert!(rects_near(&[live], &[by_fill]), "{live:?}");
    crate::pin_transforms(&mut n);
    n.appearance.effects.retain(|e| !crate::is_raster(&e.id));
    n.appearance.items[0].effects_mut().retain(|e| !crate::is_raster(&e.id));
    assert_eq!((n.appearance.effects.len(), n.appearance.items[0].effects().len()), (1, 1));
    let (own, fill) = (made_of_square(&n.appearance.effects), made_by_fill(&n, &path));
    assert!(rects_near(&[own, fill], &[Rect::new(-30.0, -30.0, 70.0, 70.0), by_fill]), "{own:?} {fill:?}");
    // What is stored stands in for the raster effects listed since.
    let pinned = n.appearance.effects[0].clone();
    let again = made_of_square(&[shadow(40.0, 0.0, 0.0), pinned.clone()]);
    assert!(rects_near(&[again], &[own]), "{again:?}");
    let mut scaled = pinned;
    crate::scale_effect(&mut scaled, 3.0);
    // The stored shadow is now 30 pt away: about (40, 40).
    let scaled = made_of_square(&[scaled]);
    assert!(rects_near(&[scaled], &[Rect::new(-40.0, -40.0, 60.0, 60.0)]), "{scaled:?}");
}

/// The raster effects stored on a fill's Transform effect follow the object's Transform effect as
/// they do in the list: when an earlier or a later Transform effect of the fill makes copies, which
/// holds them back, when a blur's radius scales, and when a turn leaves a blur as it is.
#[test]
fn stored_raster_effects_follow_the_objects_transform_as_listed_ones_do() {
    let path = shapes::rectangle(Rect::new(0.0, 0.0, 50.0, 50.0));
    let turned = || transform(json!({"rotate": 90, "scaleH": 200, "scaleV": 200}));
    let cases = [
        ("copies first", json!({"reflectX": true}), vec![shadow(10.0, 0.0, 0.0), transform(json!({"moveH": 60, "copies": 1})), turned()]),
        (
            "copies last",
            json!({"reflectX": true}),
            vec![shadow(10.0, 0.0, 0.0), transform(json!({"rotate": 90})), transform(json!({"scaleH": 200, "scaleV": 200, "copies": 1}))],
        ),
        (
            "a scaled blur",
            json!({"scaleH": 300, "scaleV": 300}),
            vec![fx("blur.gaussian", json!({"radius": 20})), transform(json!({"scaleH": 200, "scaleV": 200, "reference": 0}))],
        ),
        (
            "a turned blur",
            json!({"rotate": 90}),
            vec![fx("blur.gaussian", json!({"radius": 10})), transform(json!({"scaleH": 200, "scaleV": 200, "reference": 0}))],
        ),
    ];
    for (what, owner, effects) in cases {
        let mut n = square(28, vec![transform(owner)]);
        *n.appearance.items[0].effects_mut() = effects;
        let without = |mut n: Node| {
            n.appearance.items[0].effects_mut().retain(|e| !crate::is_raster(&e.id));
            made_by_fill(&n, &path)
        };
        let (live, bare) = (made_by_fill(&n, &path), without(n.clone()));
        assert!(!rects_near(&[live], &[bare]), "{what}: the raster effect moves the reference point: {live:?}");
        crate::pin_transforms(&mut n);
        let pinned = without(n);
        assert!(rects_near(&[pinned], &[live]), "{what}: {pinned:?}, not {live:?}");
    }
}

/// The room of several raster effects is what Use Preview Bounds measures: each paints around or
/// spreads what the ones before it paint, so a blur before a shadow leaves other room than after it.
#[test]
fn the_room_of_several_raster_effects_is_their_visual_bounds() {
    let glow = || fx("stylize.outerGlow", json!({"blur": 5}));
    let blur = || fx("blur.gaussian", json!({"radius": 12}));
    for effects in [vec![shadow(10.0, -20.0, 4.0), glow()], vec![glow(), shadow(30.0, 5.0, 0.0), blur()], vec![blur(), shadow(-3.0, 40.0, 1.0)]] {
        let mut d = Document::new(200.0, 200.0);
        let layer = d.layers[0].id;
        d.insert(Some(layer), 0, square(26, effects.clone())).unwrap();
        let seen = crate::preview::bounds_of(&d, &[NodeId(26)], true).unwrap();
        // Doubled about the center of the box.
        let (c, about) = (seen.center(), |v: f64, c: f64| 2.0 * v - c);
        let want = Rect::new(about(0.0, c.x), about(0.0, c.y), about(50.0, c.x), about(50.0, c.y));
        let got = made_of_square(&[effects.clone(), vec![doubled()]].concat());
        assert!(rects_near(&[got], &[want]), "{effects:?}: {got:?}, not {want:?}");
    }
}

/// A fill keeps its place when the object's Transform effect is applied before the fill's own, as
/// Expand Appearance and export do, though the two turn and reflect the shadow in turn.
#[test]
fn a_fills_reference_point_stays_when_the_objects_transform_is_applied_first() {
    let mut n = square(24, vec![transform(json!({"rotate": 90}))]);
    *n.appearance.items[0].effects_mut() = vec![shadow(10.0, 0.0, 0.0), transform(json!({"scaleH": 200, "scaleV": 200, "reflectX": true}))];
    // The object turns onto itself, and the shadow's 10 pt are above or below it.
    let live = made_by_fill(&n, &shapes::rectangle(Rect::new(0.0, 0.0, 50.0, 50.0)));
    assert!((live.x0 + 25.0).abs() < 1e-6 && ((live.y0 + 25.0).abs() - 5.0).abs() < 1e-6, "{live:?}");
    let applied = baked(n).geometric_bounds().unwrap();
    assert!(rects_near(&[applied], &[live]), "{applied:?}, not {live:?}");
}

/// The raster effects stored on a fill's Transform effect follow the object's Transform effect once,
/// with Scale Strokes & Effects on or off, a glow's distance kept under a turn.
#[test]
fn stored_raster_effects_follow_the_objects_transform_once() {
    let strip = |n: &Node| {
        let mut n = n.clone();
        crate::pin_transforms(&mut n);
        n.appearance.items[0].effects_mut().retain(|e| !crate::is_raster(&e.id));
        painted_bounds(&baked(n))
    };
    let mut turned = square(27, vec![transform(json!({"rotate": 90}))]);
    let glow = fx("stylize.outerGlow", json!({"blur": 6}));
    *turned.appearance.items[0].effects_mut() = vec![glow, transform(json!({"scaleH": 300, "reference": 0}))];
    let (live, pinned) = (painted_bounds(&baked(turned.clone())), strip(&turned));
    // Three times as wide from 6 pt left of the square.
    let want = [Rect::new(12.0, 0.0, 162.0, 50.0)];
    assert!(rects_near(&live, &want) && rects_near(&pinned, &want), "{live:?} {pinned:?}");
    for strokes in [false, true] {
        let mut n = square(25, vec![transform(json!({"scaleH": 200, "scaleV": 200, "strokes": strokes}))]);
        *n.appearance.items[0].effects_mut() = vec![shadow(10.0, 0.0, 0.0), doubled()];
        // The object fills -25..75 and its shadow 20 pt more on the right: doubled about (35, 25).
        let want = [Rect::new(-85.0, -75.0, 115.0, 125.0)];
        let (live, pinned) = (painted_bounds(&baked(n.clone())), strip(&n));
        assert!(rects_near(&live, &want) && rects_near(&pinned, &want), "strokes {strokes}: {live:?} {pinned:?}");
    }
}

#[test]
fn transforms_that_leave_the_art_or_copy_it_leave_the_shadow() {
    for params in [
        json!({"scaleH": 200, "scaleV": 200, "objects": false, "strokes": true}),
        json!({"scaleH": 200, "scaleV": 200, "objects": false, "random": true}),
        json!({"scaleH": 200, "scaleV": 200, "copies": 1}),
        json!({"scaleH": 200, "scaleV": 200, "copies": 1, "random": true}),
    ] {
        let effects = [shadow(10.0, 10.0, 4.0), transform(params.clone())];
        let drawn = seeded_shadow(&effects, 1);
        assert!(close(drawn, (10.0, 10.0, 4.0)), "{params}: {drawn:?}");
        assert!(close(drawn_shadow(&effects), (10.0, 10.0, 4.0)), "{params}: {:?}", drawn_shadow(&effects));
    }
    let mut hidden = transform(json!({"scaleH": 200, "scaleV": 200}));
    hidden.visible = false;
    let effects = [shadow(10.0, 10.0, 4.0), hidden];
    assert!(close(drawn_shadow(&effects), (10.0, 10.0, 4.0)), "{:?}", drawn_shadow(&effects));
}

/// The offset and blur of the first Drop Shadow that `effects`, those of object `seed`, draw.
fn seeded_shadow(effects: &[Effect], seed: u64) -> (f64, f64, f64) {
    match raster_effects_of(effects, seed).first() {
        Some(RasterFx::DropShadow { dx, dy, blur, .. }) => (*dx, *dy, *blur),
        other => panic!("expected a drop shadow, got {other:?}"),
    }
}

/// The linear part of the map that the Transform effect with `params` applies to object `seed`,
/// read off the 50 pt square that the geometry pass makes of its art.
fn moved_by(params: &Value, seed: u64) -> Affine {
    let art = shapes::rectangle(Rect::new(0.0, 0.0, 50.0, 50.0));
    let ctx = GeomContext { seed, ..GeomContext::default() };
    let made = crate::apply_geometry_with(&[transform(params.clone())], &art, Rect::new(0.0, 0.0, 50.0, 50.0), &ctx);
    let corner = |p: Point| {
        let at = art.subpaths[0].anchors.iter().position(|a| (a.p - p).hypot() < 1e-9).unwrap();
        made.subpaths[0].anchors[at].p
    };
    let o = corner(Point::ZERO);
    let (x, y) = ((corner(Point::new(50.0, 0.0)) - o) / 50.0, (corner(Point::new(0.0, 50.0)) - o) / 50.0);
    Affine::new([x.x, x.y, y.x, y.y, 0.0, 0.0])
}

/// Where a shadow of offset (10, 5) and blur 4 goes with `a`: its offset maps through `a`, and its
/// blur scales by `a`'s mean scale.
fn shadow_through(a: Affine) -> (f64, f64, f64) {
    let to = a * Point::new(10.0, 5.0);
    (to.x, to.y, 4.0 * a.determinant().abs().sqrt())
}

/// A Transform effect with Random on applies a share of each of its values, drawn from the object's
/// id. The shadow listed before it takes the same shares as the object's geometry, so two objects
/// with the same effects draw it differently.
#[test]
fn a_shadow_before_a_random_transform_follows_the_objects_own_shares() {
    for params in [
        json!({"scaleH": 300, "scaleV": 300, "random": true}),
        json!({"rotate": 120, "random": true}),
        json!({"scaleH": 300, "scaleV": 150, "rotate": 120, "moveH": 40, "random": true}),
        json!({"scaleH": 300, "reflectX": true, "random": true}),
    ] {
        let effects = [shadow(10.0, 5.0, 4.0), transform(params.clone())];
        let mut drawn = vec![];
        for id in [3, 4] {
            let want = shadow_through(moved_by(&params, id));
            let got = seeded_shadow(&effects, id);
            assert!(close(got, want), "{params}: object {id} draws {got:?}, its art moves to {want:?}");
            let kept = crate::raster::without_geometry(&effects, id);
            assert!(kept.len() == 1 && close(drawn_shadow(&kept), want), "{params}: object {id} keeps {kept:?}");
            drawn.push(got);
        }
        assert!(!close(drawn[0], drawn[1]), "{params}: each object takes its own shares: {drawn:?}");
    }
    // A move alone leaves the shadow's offset from the art, and a shadow after the effect stays.
    let moved = [shadow(10.0, 5.0, 4.0), transform(json!({"moveH": 40, "random": true}))];
    assert!(close(seeded_shadow(&moved, 3), (10.0, 5.0, 4.0)));
    let after = [transform(json!({"scaleH": 300, "scaleV": 300, "random": true})), shadow(10.0, 5.0, 4.0)];
    assert!(close(seeded_shadow(&after, 3), (10.0, 5.0, 4.0)));
}

/// The shadow of an object, of its fill and of a group's members follows a random Transform effect
/// after it by the shares of the object or group the effect is on: baked, and drawn as the group's
/// art.
#[test]
fn nested_and_baked_shadows_follow_a_random_transform() {
    let params = json!({"scaleH": 300, "scaleV": 150, "rotate": 120, "random": true});
    let want = |id| {
        let (x, y, _) = shadow_through(moved_by(&params, id));
        [(x, y)]
    };
    let list = || vec![shadow(10.0, 5.0, 4.0), transform(params.clone())];
    let own = baked(square(60, list()));
    assert!(near(&shadows_in(&own), &want(60)), "object: {:?}", shadows_in(&own));
    let fill = baked(fill_square(61, list()));
    assert!(near(&shadows_in(&fill), &want(61)), "fill: {:?}", shadows_in(&fill));
    // The object's Transform effect over its fill's shadow.
    let mut over = fill_square(62, vec![shadow(10.0, 5.0, 4.0)]);
    over.appearance.effects = vec![transform(params.clone())];
    let item = over.appearance.items.first().unwrap();
    let drawn = crate::item_effects_in(&over.appearance.effects, item.effects(), 62);
    let (x, y, _) = drawn_shadow(&drawn);
    assert!(near(&[(x, y)], &want(62)), "object over fill: {drawn:?}");
    let over = baked(over);
    assert!(near(&shadows_in(&over), &want(62)), "object over fill, baked: {:?}", shadows_in(&over));
    // A group moves its members together, by its own shares and not by theirs.
    let g = group(63, vec![square(64, vec![shadow(10.0, 5.0, 4.0)]), fill_square(65, vec![shadow(10.0, 5.0, 4.0)])], vec![transform(params.clone())]);
    let art = crate::evaluate_container(None, &g).unwrap();
    let both = [want(63)[0]; 2];
    assert!(near(&shadows_in(&art), &both), "group: {:?}", shadows_in(&art));
    let g = baked(g);
    assert!(near(&shadows_in(&g), &both), "group, baked: {:?}", shadows_in(&g));
}

/// What a geometry pass that makes `path` and leaves no effect out gives [`crate::stage_maps`].
fn made(path: &PathData) -> (PathData, Carry) {
    (path.clone(), Carry::default())
}

/// The image of a Rasterize effect moves with the Transform effects after it when they have Random
/// on, by the shares the geometry pass applies to the same object, each copy included.
#[test]
fn the_image_moves_with_a_random_transform_as_the_geometry_does() {
    let staged = shapes::rectangle(Rect::new(10.0, 10.0, 30.0, 40.0));
    let bounds = staged.bounds().unwrap();
    for params in [
        json!({"scaleH": 300, "rotate": 120, "moveH": 40, "random": true}),
        json!({"scaleH": 150, "rotate": 60, "moveV": 40, "copies": 2, "random": true}),
    ] {
        let effects = [fx(crate::RASTERIZE, json!({})), transform(params.clone())];
        let mut first = vec![];
        for id in [3, 4] {
            let at = super::stage_of(&effects, id).unwrap();
            assert_eq!(at, [1], "{params}");
            let maps = super::places_of(&effects, &at, &|_| made(&staged), id).unwrap();
            let ctx = GeomContext { seed: id, ..GeomContext::default() };
            let made = crate::apply_geometry_with(&effects[1..], &staged, bounds, &ctx);
            // Every map places a corner of the art where the geometry pass puts one.
            for m in &maps {
                let to = *m * staged.subpaths[0].anchors[0].p;
                assert!(made.subpaths.iter().flat_map(|s| &s.anchors).any(|a| (a.p - to).hypot() < 1e-6), "{params}: object {id}, {to:?}");
            }
            assert_eq!(maps.len(), made.subpaths.len(), "{params}: object {id}");
            first.push(maps[0]);
        }
        assert!(!same_map(first[0], first[1]), "{params}: each object takes its own shares");
    }
}

/// A hidden shadow kept when the Transform effect is applied (Expand Appearance) draws as it would
/// have before, once it is shown.
#[test]
fn a_hidden_shadow_follows_the_transform_it_loses() {
    let mut hidden = shadow(10.0, 10.0, 4.0);
    hidden.visible = false;
    let kept = crate::raster::without_geometry(&[hidden, transform(json!({"scaleH": 200, "scaleV": 200}))], 1);
    assert_eq!(kept.len(), 1);
    let mut shown = kept[0].clone();
    shown.visible = true;
    assert!(close(drawn_shadow(&[shown]), (20.0, 20.0, 8.0)));
}

/// Rasterize keeps its room around the art: its image keeps its own pixel grid, and the Transform
/// effect moves the image instead ([`crate::rasterize_stage`]).
#[test]
fn rasterize_before_a_transform_keeps_its_options() {
    let rasterize = fx(crate::RASTERIZE, json!({"addAround": 6}));
    let effects = [rasterize.clone(), transform(json!({"scaleH": 200, "scaleV": 200}))];
    assert_eq!(crate::raster::followed(&effects, Some(1))[0], rasterize);
    assert_eq!(crate::raster::without_geometry(&effects, 1), vec![rasterize]);
    assert_eq!(super::stage_of(&effects, 1), Some(vec![1]));
}

/// The Transform effects at the end of the list, with Random on or off, move or copy the image of a
/// Rasterize effect listed before them when the Transform effects after the last Rasterize effect
/// ask for at most 1001 places in all, the original's included. Hidden ones, and ones with Transform
/// Objects off, leave the image where it is.
#[test]
fn rasterize_following_ignores_hidden_and_objects_off() {
    let rasterize = || fx(crate::RASTERIZE, json!({}));
    let scale = || transform(json!({"scaleH": 200, "scaleV": 200}));
    let copies = |n: u32| transform(json!({"moveH": 10, "copies": n}));
    let mut hidden = scale();
    hidden.visible = false;
    let off = transform(json!({"scaleH": 200, "objects": false}));
    let roughen = fx("distort.roughen", json!({}));
    let shadow = shadow(5.0, 5.0, 2.0);
    let cases: Vec<(Vec<Effect>, Option<Vec<usize>>)> = vec![
        (vec![rasterize(), hidden.clone()], None),
        (vec![rasterize(), off.clone()], None),
        (vec![rasterize(), hidden, off, scale()], Some(vec![3])),
        (vec![rasterize(), transform(json!({"moveH": 10})), scale()], Some(vec![1, 2])),
        // Effects before the Transform effects go into the image. With another effect after them,
        // the list has no such Transform effects at its end.
        (vec![rasterize(), roughen.clone(), shadow.clone(), scale()], Some(vec![3])),
        (vec![rasterize(), scale(), roughen], None),
        (vec![rasterize(), scale(), shadow.clone()], None),
        // Each copy carries the image, even of a Transform effect that only copies in place.
        (vec![rasterize(), transform(json!({"scaleH": 200, "copies": 2}))], Some(vec![1])),
        (vec![rasterize(), transform(json!({"copies": 2}))], Some(vec![1])),
        (vec![rasterize(), transform(json!({"moveH": 10, "copies": 2})), scale()], Some(vec![1, 2])),
        (vec![rasterize(), transform(json!({"moveH": 10, "copies": 2, "objects": false}))], None),
        // Copies of copies carry it too, up to as many places as one Transform effect can ask for:
        // 1001 = 11 × 91.
        (vec![rasterize(), copies(2), copies(3)], Some(vec![1, 2])),
        (vec![rasterize(), copies(1), scale(), copies(1), copies(1)], Some(vec![1, 2, 3, 4])),
        (vec![rasterize(), copies(1000)], Some(vec![1])),
        (vec![rasterize(), copies(10), copies(90)], Some(vec![1, 2])),
        (vec![rasterize(), copies(10), copies(91)], None),
        (vec![rasterize(), copies(1000), copies(1)], None),
        (vec![rasterize(), copies(1000), copies(1000), copies(1000), copies(1000), copies(1000), copies(1000), copies(1000)], None),
        // The second one copies the placed images with the shadow around them.
        (vec![rasterize(), copies(2), shadow.clone(), copies(2)], Some(vec![3])),
        (vec![rasterize(), copies(1000), shadow.clone(), copies(1)], None),
        (vec![rasterize(), copies(2), transform(json!({"moveH": 10, "copies": 2, "random": true}))], Some(vec![1, 2])),
        (vec![rasterize(), transform(json!({"moveH": 10, "copies": 2})), shadow], None),
        (vec![rasterize(), transform(json!({"scaleH": 200, "random": true}))], Some(vec![1])),
        (vec![rasterize(), transform(json!({"scaleH": 200, "copies": 2, "random": true}))], Some(vec![1])),
        (vec![rasterize(), transform(json!({"scaleH": 200, "random": true, "objects": false}))], None),
        // The Transform effect before the Rasterize effect moves the art.
        (vec![scale(), rasterize()], None),
        (vec![scale(), rasterize(), rasterize(), scale()], Some(vec![3])),
        // A later Rasterize effect makes one image of all the copies before it.
        (vec![rasterize(), copies(1000), rasterize(), scale()], Some(vec![3])),
        (vec![rasterize(), copies(1000), rasterize(), copies(1000)], Some(vec![3])),
        (vec![rasterize(), copies(1000), rasterize(), copies(1000), rasterize(), copies(1000)], Some(vec![5])),
        (vec![rasterize(), copies(1000), copies(1), rasterize(), copies(1)], Some(vec![4])),
        (vec![rasterize(), copies(1000), transform(json!({"moveH": 10, "random": true})), rasterize(), copies(1000)], Some(vec![4])),
        (vec![rasterize(), transform(json!({"moveH": 10, "random": true})), copies(1000), rasterize(), copies(1000)], Some(vec![4])),
        // Rasterize effects before any Transform effect draw one image.
        (vec![rasterize(), rasterize(), rasterize(), rasterize(), rasterize(), copies(1000)], Some(vec![5])),
        (vec![rasterize(), copies(1000), fx("distort.roughen", json!({})), rasterize(), copies(1000)], Some(vec![4])),
    ];
    for (effects, want) in cases {
        let ids: Vec<&str> = effects.iter().map(|e| e.id.as_str()).collect();
        assert_eq!(super::stage_of(&effects, 1), want, "{ids:?}");
    }
    // What the image is made from hides those Transform effects; the rest stay as they are.
    let effects = [rasterize(), scale()];
    let staged = crate::staged(&square(1, effects.to_vec()), &[1]);
    assert_eq!(staged.appearance.effects.iter().map(|e| e.visible).collect::<Vec<_>>(), [true, false]);
}

/// Raster effects listed after the Transform effects that move a Rasterize effect's image paint
/// around it: the list splits after the last of those Transform effects. A geometry effect after
/// them keeps the list whole, and so do Transform effects that place the image more than 1001 times
/// or, counting what each raster effect after them paints around, draw it more than 4004 times.
#[test]
fn raster_effects_after_the_transform_split_the_list() {
    let rasterize = || fx(crate::RASTERIZE, json!({}));
    let scale = || transform(json!({"scaleH": 200, "scaleV": 200}));
    let copies = |n: u32| transform(json!({"moveH": 10, "copies": n}));
    let shadow = || shadow(5.0, 5.0, 2.0);
    let roughen = || fx("distort.roughen", json!({}));
    let mut hidden = scale();
    hidden.visible = false;
    let off = transform(json!({"scaleH": 200, "objects": false}));
    let cases: Vec<(Vec<Effect>, Option<usize>)> = vec![
        (vec![rasterize(), scale(), shadow()], Some(2)),
        (vec![rasterize(), scale(), fx("blur.gaussian", json!({})), rasterize()], Some(2)),
        (vec![rasterize(), roughen(), shadow(), scale(), copies(2), shadow()], Some(5)),
        (vec![rasterize(), scale(), off.clone(), shadow()], Some(2)),
        (vec![rasterize(), copies(2), shadow(), scale(), shadow()], Some(4)),
        // Nothing moves the image, or nothing paints around it.
        (vec![rasterize(), shadow()], None),
        (vec![rasterize(), hidden, off, shadow()], None),
        (vec![scale(), rasterize(), shadow()], None),
        (vec![rasterize(), scale()], None),
        (vec![rasterize(), scale(), shadow(), scale()], None),
        // A geometry effect reshapes the art before the image is made.
        (vec![rasterize(), scale(), roughen()], None),
        (vec![rasterize(), scale(), roughen(), shadow()], None),
        (vec![rasterize(), scale(), shadow(), roughen()], None),
        (vec![rasterize(), transform(json!({"scaleH": 200, "random": true})), shadow()], Some(2)),
        (vec![rasterize(), transform(json!({"scaleH": 200, "copies": 2, "random": true})), scale(), shadow()], Some(3)),
        // 1001 places, drawn by themselves and for each of three shadows: 4004 draws.
        (vec![rasterize(), copies(1000), shadow(), shadow(), shadow()], Some(2)),
        (vec![rasterize(), copies(1000), shadow(), shadow(), shadow(), shadow()], None),
        (vec![rasterize(), copies(1000), copies(1), shadow()], None),
        // 11 places drawn twice, in 91 places, drawn twice.
        (vec![rasterize(), copies(10), shadow(), copies(90), shadow()], Some(4)),
        (vec![rasterize(), copies(10), shadow(), copies(90), shadow(), shadow()], None),
        // The copies before a later Rasterize effect go into its image.
        (vec![rasterize(), copies(1000), rasterize(), scale(), shadow(), shadow()], Some(4)),
        (vec![rasterize(), copies(1000), rasterize(), scale(), shadow(), shadow(), shadow(), shadow()], Some(4)),
        (vec![rasterize(), copies(1), rasterize(), copies(1000), shadow(), shadow(), shadow(), shadow()], None),
    ];
    for (effects, want) in cases {
        let ids: Vec<&str> = effects.iter().map(|e| e.id.as_str()).collect();
        assert_eq!(crate::raster::placed_image_end(&square(1, effects.clone())), want, "{ids:?}");
    }
}

/// [`square`] with a fill for each list of effects in `fills`, the first lowest, and `own` as the
/// object's effects.
fn filled(fills: Vec<Vec<Effect>>, own: Vec<Effect>) -> Node {
    let mut n = square(1, own);
    let fill = |effects| AppearanceItem::Fill(FillLayer { effects, ..FillLayer::new(Paint::solid(Color::rgb(1.0, 0.0, 0.0))) });
    n.appearance.items = fills.into_iter().map(fill).collect();
    n
}

/// The ids of the effects on an object, and of those on each of its fills.
type Listed = (Vec<String>, Vec<Vec<String>>);

/// The effects on each member of the group that draws `n` and on the fills in it; none when `n` is
/// drawn without one.
fn members(n: &Node) -> Vec<Listed> {
    let ids = |effects: &[Effect]| effects.iter().map(|e| e.id.clone()).collect::<Vec<_>>();
    let group = crate::placed_image_group(n);
    let members = group.iter().filter_map(|g| g.children()).flatten();
    members.map(|c| (ids(&c.appearance.effects), c.appearance.items.iter().map(|i| ids(i.effects())).collect())).collect()
}

/// A fill whose own Rasterize image a Transform effect moves is a path of its own with those effects,
/// between paths of the fills under and over it. The object's raster effects and its opacity are the
/// group's, and its Transform effect comes after the fill's own effects.
#[test]
fn a_fill_with_a_moved_image_is_a_path_of_its_own() {
    let rasterize = || fx(crate::RASTERIZE, json!({}));
    let turn = || transform(json!({"rotate": 30}));
    let [r, t] = [crate::RASTERIZE, "distort.transform"].map(String::from);
    let mut n = filled(vec![vec![], vec![rasterize(), turn()], vec![shadow(1.0, 1.0, 0.0)]], vec![shadow(5.0, 5.0, 2.0)]);
    n.opacity = 0.5;
    let shadow_id = "stylize.dropShadow".to_string();
    let want: Vec<Listed> = vec![(vec![], vec![vec![]]), (vec![r.clone(), t.clone()], vec![vec![]]), (vec![], vec![vec![shadow_id]])];
    assert_eq!(members(&n), want);
    let group = crate::placed_image_group(&n).unwrap();
    assert_eq!((group.id, group.opacity), (n.id, 0.5));
    assert_eq!(group.appearance.effects, vec![shadow(5.0, 5.0, 2.0)]);
    let opaque = group.children().unwrap().iter().filter(|c| c.id == n.id && c.opacity == 1.0).count();
    assert_eq!(opaque, 3);
    // The object's own Transform effect, for every fill.
    let n = filled(vec![vec![], vec![rasterize()]], vec![turn()]);
    let want: Vec<Listed> = vec![(vec![t.clone()], vec![vec![]]), (vec![r, t], vec![vec![]])];
    assert_eq!(members(&n), want);
}

/// The members of a placed image group are pieces of its object, also when that has the id 0. The members
/// of a blend step, which have the id 0 as the step does, are not.
#[test]
fn a_placed_image_is_told_from_the_members_of_a_blend_step() {
    let moved = || vec![fx(crate::RASTERIZE, json!({})), transform(json!({"moveH": 30})), shadow(5.0, 5.0, 2.0)];
    let on_fills =
        |id: u64| Node { id: NodeId(id), ..filled(vec![vec![], vec![fx(crate::RASTERIZE, json!({})), transform(json!({"rotate": 30}))]], vec![]) };
    for id in [0, 5] {
        for (what, n, pieces) in [("a path", square(id, moved()), 1), ("an image", image(id, moved()), 1), ("two fills", on_fills(id), 2)] {
            let group = crate::placed_image_group(&n).unwrap();
            let told: Vec<bool> = group.children().unwrap().iter().map(|c| crate::is_piece_of(&group, c)).collect();
            assert_eq!(told, vec![true; pieces], "{what} with the id {id}");
        }
    }
    let step = group(0, vec![image(0, vec![]), square(0, moved())], vec![]);
    let told: Vec<bool> = step.children().unwrap().iter().map(|c| crate::is_piece_of(&step, c)).collect();
    assert_eq!(told, [false, false]);
}

/// The images that an effect of a group reshapes, and what else their object paints, are still pieces of that
/// object, with an id and with the id 0 that all objects of a blend step have.
#[test]
fn the_reshaped_images_of_a_blend_step_are_pieces_of_their_object() {
    let mut doc = Document::new(400.0, 400.0);
    doc.symbols.push(Symbol { dynamic: false, name: "Mark".into(), art: Arc::new(square(900, vec![])) });
    let turned = [fx(crate::RASTERIZE, json!({})), transform(json!({"rotate": 30}))];
    let grown = fx("path.offsetPath", json!({"offset": 2}));
    for (around, id) in [(6, 5), (0, 0)] {
        let on_fills = Node { id: NodeId(id), ..filled(vec![vec![grown.clone()], turned.to_vec()], vec![]) };
        let instance = Node { id: NodeId(id), ..instance_of("Mark", &turned) };
        for (what, n, pieces) in [("two fills", on_fills, 2), ("an instance", instance, 1)] {
            let art = crate::drawn_container(Some(&doc), &group(around, vec![n], vec![grown.clone()])).unwrap();
            let [drawn] = &art.children().unwrap()[..] else { panic!("{what} with the id {id}: one group") };
            let told: Vec<bool> = drawn.children().unwrap().iter().map(|c| crate::is_piece_of(drawn, c)).collect();
            assert_eq!(told, vec![true; pieces], "{what} with the id {id}");
        }
    }
}

/// A Warp with `strokeBounds` after a Transform effect that makes copies measures the lines of the crop
/// marks of each copy, for a symbol instance and for a group, with an id and with the id 0. It leaves out
/// the strokes of what the symbol and the group hold.
#[test]
fn a_stroke_measured_warp_measures_the_crop_marks_of_copies() {
    let stroked = |id: u64, width: f64| {
        let paint = Appearance::basic(Paint::solid(Color::BLACK), Paint::solid(Color::BLACK), width);
        Node::path(NodeId(id), shapes::rectangle(Rect::new(0.0, 0.0, 50.0, 50.0)), paint)
    };
    let effects = |measured: bool| {
        let warp = fx("warp.arc", json!({"bend": 50, "version": 1, "strokeBounds": measured}));
        vec![fx(crate::CROP_MARKS, json!({})), transform(json!({"moveH": 200, "rotate": 45, "copies": 1})), warp]
    };
    let bent = |id: u64, grouped: bool, measured: bool| {
        let art = if grouped {
            crate::evaluate_container(None, &group(id, vec![stroked(if id == 0 { 0 } else { 900 }, 100.0)], effects(measured)))
        } else {
            let mut doc = Document::new(400.0, 400.0);
            doc.symbols.push(Symbol { dynamic: false, name: "Mark".into(), art: Arc::new(stroked(900, 100.0)) });
            let n = Node { id: NodeId(id), ..instance_of("Mark", &effects(measured)) };
            crate::reshape::own_effects_art(Some(&doc), &n)
        };
        // The two squares, without the marks.
        let mut squares = vec![];
        art.unwrap().walk(&mut |n| {
            if n.path_data().is_some() && n.appearance.has_drawn_fill() {
                squares.push(n.geometric_bounds().unwrap());
            }
        });
        squares
    };
    for (what, grouped) in [("an instance", false), ("a group", true)] {
        let with_lines = bent(1, grouped, true);
        assert_eq!(with_lines.len(), 2, "{what}: the original and its copy");
        assert_eq!(bent(0, grouped, true), with_lines, "{what} with the id 0");
        assert_ne!(bent(1, grouped, false), with_lines, "{what} without the lines");
    }
}

/// A fill's Rasterize image that nothing moves stays with the object, and so does one of several fills
/// that the object's own Transform effect copies together.
#[test]
fn a_fill_whose_image_stays_is_drawn_with_the_object() {
    let rasterize = || fx(crate::RASTERIZE, json!({}));
    let turn = || transform(json!({"rotate": 30}));
    let copies = || transform(json!({"moveH": 10, "copies": 2}));
    let mut hidden = turn();
    hidden.visible = false;
    let cases = [
        filled(vec![vec![rasterize()]], vec![]),
        filled(vec![vec![turn(), rasterize()]], vec![]),
        filled(vec![vec![rasterize(), hidden]], vec![]),
        filled(vec![vec![rasterize(), transform(json!({"rotate": 30, "objects": false}))]], vec![]),
        filled(vec![vec![rasterize(), turn(), fx("distort.roughen", json!({}))]], vec![]),
        filled(vec![vec![turn()]], vec![rasterize()]),
        filled(vec![vec![rasterize()]], vec![turn(), fx("distort.roughen", json!({}))]),
    ];
    for n in &cases {
        assert_eq!(members(n).len(), 0, "{:?}", n.appearance.items);
        // The effects are not applied to the path to find that out.
        assert!(!crate::reshape::has_item_image(n), "{:?}", n.appearance.items);
    }
    let copied = filled(vec![vec![rasterize()], vec![]], vec![copies()]);
    assert_eq!(members(&copied).len(), 0);
}

/// The image of the copies that a fill's own Transform effect makes moves with a later one when each copy
/// is an object of its own, carrying the shadow before it. A partly transparent fill paints other copies
/// as one path, which copies that overlap as objects would not match, so its art moves instead.
#[test]
fn a_fills_image_of_copies_moves_when_each_carries_a_shadow() {
    let copies = || transform(json!({"moveH": 10, "copies": 2}));
    let after = || vec![fx(crate::RASTERIZE, json!({})), transform(json!({"rotate": 30}))];
    let list = |before: Vec<Effect>| before.into_iter().chain(after()).collect::<Vec<_>>();
    let shaded = || list(vec![shadow(1.0, 1.0, 0.0), copies()]);
    let copied_first = list(vec![copies(), shadow(1.0, 1.0, 0.0), copies()]);
    // The effects of the fill, its opacity, and the members that are images.
    let cases = [(shaded(), 1.0, 1), (shaded(), 0.5, 1), (list(vec![copies()]), 1.0, 1), (list(vec![copies()]), 0.5, 0), (copied_first, 0.5, 0)];
    for (effects, opacity, images) in cases {
        let what = format!("opacity {opacity}: {effects:?}");
        let fill = FillLayer { effects, opacity, ..FillLayer::new(Paint::solid(Color::rgb(1.0, 0.0, 0.0))) };
        let mut n = filled(vec![vec![]], vec![]);
        n.appearance.items = vec![AppearanceItem::Fill(fill)];
        assert_eq!(members(&n).len(), images, "{what}");
    }
}

/// The image of copies that each carry a shadow does not move when an effect cuts it to the outline of what
/// a stroke paints: that outline is of one path, not of the copies. A fill has no such outline.
#[test]
fn a_strokes_image_of_copies_stays_when_an_effect_cuts_to_its_outline() {
    let list = |first: Effect, clipped: bool| {
        let copies = transform(json!({"moveH": 10, "copies": 2}));
        vec![first, copies, fx(crate::RASTERIZE, json!({"clippingMask": clipped})), transform(json!({"rotate": 30}))]
    };
    let feather = fx("stylize.feather", json!({"radius": 2}));
    // The effects, and the members that are images for a fill and for a stroke.
    let cases = [(list(shadow(1.0, 1.0, 0.0), false), 1, 1), (list(shadow(1.0, 1.0, 0.0), true), 1, 0), (list(feather, false), 1, 0)];
    for (effects, of_fill, of_stroke) in cases {
        let fill = filled(vec![effects.clone()], vec![]);
        let mut stroke = fill.clone();
        let layer = StrokeLayer { effects: effects.clone(), ..StrokeLayer::new(Paint::solid(Color::BLACK), 2.0) };
        stroke.appearance.items = vec![AppearanceItem::Stroke(layer)];
        assert_eq!([members(&fill).len(), members(&stroke).len()], [of_fill, of_stroke], "{effects:?}");
    }
}

/// The image of a stroke's own Rasterize moves with the stroke's or the object's Transform effect,
/// also with an effect that cuts to the outline of what the stroke paints. The path that draws it is
/// marked, so that the effect does not cut the stroke to the path. The image stays when such an effect
/// of the stroke follows a Transform effect that moves it. The image of a fill moves with one there too,
/// as a fill paints its path, and its path has no mark.
#[test]
fn the_moved_image_of_a_stroke_is_marked_when_an_effect_cuts_to_its_outline() {
    let rasterize = |params| fx(crate::RASTERIZE, params);
    let turn = || transform(json!({"rotate": 30}));
    let feather = || fx("stylize.feather", json!({"radius": 2}));
    let mut hidden = feather();
    hidden.visible = false;
    // The effects, whether the image of a stroke moves, and whether an effect cuts to its outline.
    let cases = [
        (vec![rasterize(json!({}))], true, false),
        (vec![rasterize(json!({})), hidden.clone()], true, false),
        (vec![rasterize(json!({"clippingMask": true}))], true, true),
        (vec![rasterize(json!({})), feather()], true, true),
        (vec![rasterize(json!({})), fx("stylize.innerGlow", json!({}))], true, true),
        (vec![feather(), rasterize(json!({}))], true, true),
        (vec![rasterize(json!({})), turn(), hidden], true, false),
        (vec![rasterize(json!({})), turn(), feather()], false, false),
        (vec![rasterize(json!({})), turn(), rasterize(json!({"clippingMask": true}))], false, false),
        (vec![rasterize(json!({"clippingMask": true})), turn(), feather()], false, false),
        // A Transform effect that leaves the art where it is moves no image.
        (vec![rasterize(json!({})), transform(json!({"rotate": 30, "objects": false})), feather()], true, true),
        (vec![rasterize(json!({})), transform(json!({})), feather()], true, true),
        // One before a geometry effect moves the art, not an image.
        (vec![rasterize(json!({})), turn(), fx("distort.roughen", json!({})), rasterize(json!({"clippingMask": true}))], true, true),
    ];
    for (own, moves, cuts) in cases {
        for stroke in [true, false] {
            let object_turns = filled(vec![own.clone()], vec![turn()]);
            let item_turns = filled(vec![own.iter().cloned().chain([turn()]).collect()], vec![]);
            for mut n in [object_turns, item_turns] {
                if stroke {
                    let effects = std::mem::take(n.appearance.items[0].effects_mut());
                    let mut layer = vectorcraft_doc::StrokeLayer::new(Paint::solid(Color::BLACK), 2.0);
                    layer.effects = effects;
                    n.appearance.items = vec![AppearanceItem::Stroke(layer)];
                }
                let group = crate::placed_image_group(&n);
                assert_eq!(group.is_some(), moves || !stroke, "stroke {stroke}: {own:?}");
                let marked = group.iter().filter_map(|g| g.children()).flatten().any(|c| crate::cuts_to_stroke(c));
                assert_eq!(marked, stroke && cuts, "stroke {stroke}: {own:?}");
            }
        }
    }
}

/// The fills and strokes of one object place their images within the one limit of 4004 draws, the
/// draws of the raster effects around them counted: the images past it stay as they were. An object
/// marked as drawn no times by the images around it counts as drawn once.
#[test]
fn the_images_of_an_objects_fills_share_the_limit_on_their_draws() {
    let copied = || vec![fx(crate::RASTERIZE, json!({})), transform(json!({"moveH": 1, "copies": 1000}))];
    // 1001 places for each fill, drawn once more for a shadow.
    for (own, images) in [(vec![], 4), (vec![shadow(5.0, 5.0, 2.0)], 2)] {
        let mut n = filled(vec![copied(); 5], own);
        let moved_in = |found: &[Listed]| found.iter().filter(|(effects, _)| effects.len() == 2).count();
        n.extras_mut().image_marks = Some(Box::new(ImageMarks { draws: 0, ..Default::default() }));
        assert_eq!(moved_in(&members(&n)), images, "marked as drawn no times");
        n.extras_mut().image_marks = None;
        let found = members(&n);
        assert_eq!((found.len(), moved_in(&found)), (images + 1, images));
        assert_eq!(found[images].1.len(), 5 - images, "the other fills stay together");
        let group = crate::placed_image_group(&n).unwrap();
        assert_eq!(members(&group.children().unwrap()[images]).len(), 0, "they place no images of their own");
    }
}

/// One object that a node with placed images is drawn as.
#[derive(Debug, PartialEq)]
struct Drawn {
    /// The ids of its effects.
    effects: Vec<String>,
    /// Those of them that place its image.
    at: Option<Vec<usize>>,
    /// How the images around it are counted.
    marks: Option<Box<ImageMarks>>,
}

/// The objects that `n` is drawn as: the members of its groups of placed images, each followed by what
/// its image is made of.
fn drawn_as(n: &Node) -> Vec<Drawn> {
    let (mut out, mut next) = (vec![], vec![n.clone()]);
    while let Some(n) = next.pop() {
        if let Some(group) = crate::placed_image_group(&n) {
            next.extend(group.children().unwrap().iter().rev().map(|c| Node::clone(c)));
            continue;
        }
        let at = crate::rasterize_stage(&n);
        next.extend(at.iter().map(|at| crate::staged(&n, at)));
        let effects = n.appearance.effects.iter().map(|e| e.id.clone()).collect();
        out.push(Drawn { effects, at, marks: n.extras().image_marks.clone() });
    }
    out
}

/// A Transform effect that moves an object 1 pt, hidden.
fn hidden_transform() -> Effect {
    Effect { visible: false, ..transform(json!({"moveH": 1})) }
}

/// Params of a Transform effect that no command sets, such as `imagesAround` and `movesArt` in a file,
/// leave the images of an object, of its fills and of its strokes as they are: which effects place them,
/// how they nest, and how many are placed before the limits on their draws and depth are reached.
#[test]
fn params_in_a_file_do_not_change_which_images_are_placed() {
    let rasterize = || fx(crate::RASTERIZE, json!({}));
    let turn = || transform(json!({"rotate": 30}));
    let copies = |n: u32| transform(json!({"moveH": 1, "copies": n}));
    let stroke = |effects| AppearanceItem::Stroke(StrokeLayer { effects, ..StrokeLayer::new(Paint::solid(Color::BLACK), 2.0) });
    let mut strokes = filled(vec![], vec![hidden_transform()]);
    strokes.appearance.items = vec![stroke(vec![rasterize(), copies(1000)]); 5];
    // The number of images placed: 4 × 1001 draws are the most of one object, and 101 places of the
    // object's own image, drawn again by its Rasterize effect, leave room for 3 × 5 in them.
    let objects = [
        ("fills", filled(vec![vec![rasterize(), copies(1000)]; 5], vec![hidden_transform()]), 4),
        ("strokes", strokes, 4),
        ("fills in an image", filled(vec![vec![rasterize(), copies(4)]; 5], vec![rasterize(), copies(100), hidden_transform()]), 4),
        ("one fill", filled(vec![vec![rasterize(), turn(), hidden_transform()]], vec![turn(), hidden_transform()]), 1),
        ("an object", square(1, vec![rasterize(), copies(2), shadow(5.0, 5.0, 2.0), copies(4), hidden_transform()]), 2),
    ];
    let params = [
        ("imagesAround", json!([0, 0])),
        ("imagesAround", json!([1, 0])),
        ("imagesAround", json!([3, 9])),
        ("imagesAround", json!([u64::MAX, u64::MAX])),
        ("imagesAround", json!([1.0e300, -1])),
        ("imagesAround", json!("0")),
        ("imagesAround", json!({"0": 0})),
        ("movesArt", json!(true)),
        ("movesArt", json!([0])),
    ];
    for (object, n, images) in objects {
        let want = drawn_as(&n);
        assert_eq!(want.iter().filter(|d| d.at.is_some()).count(), images, "{object}: {want:?}");
        for (key, value) in &params {
            let mut marked = n.clone();
            let look: &mut Appearance = &mut marked.appearance;
            let lists = std::iter::once(&mut look.effects).chain(look.items.iter_mut().map(AppearanceItem::effects_mut));
            for e in lists.flatten().filter(|e| e.id == "distort.transform") {
                e.params[*key] = value.clone();
            }
            assert_eq!(drawn_as(&marked), want, "{object}, {key}: {value}");
        }
    }
}

/// The images around an object are counted together: 5 places of an image that holds 3 places of another
/// one and draws them again for its shadow draw what is in both 30 times.
#[test]
fn the_draws_of_images_in_images_multiply() {
    let copies = |n: u32| transform(json!({"moveH": 1, "copies": n}));
    let drawn = drawn_as(&square(1, vec![fx(crate::RASTERIZE, json!({})), copies(2), shadow(5.0, 5.0, 2.0), copies(4)]));
    let counts: Vec<_> = drawn.iter().map(|d| d.marks.as_ref().map(|marks| (marks.draws, marks.images))).collect();
    assert_eq!(counts, [None, Some((10, 1)), Some((30, 2))]);
}

/// The places that the Transform effects of `n`, an instance of the symbol "Square" with the art `art`,
/// put its Rasterize image in; `None` when they place none.
fn instance_places(n: &Node, art: &Node) -> Option<Vec<Affine>> {
    let mut d = Document::new(100.0, 100.0);
    d.symbols.push(Symbol { dynamic: false, name: "Square".into(), art: Arc::new(art.clone()) });
    let at = crate::rasterize_stage(n)?;
    crate::art_stage_maps(Some(&d), &crate::staged(n, &at), n, &at)
}

/// The Transform effects after a Rasterize effect of a symbol instance place its image, one place for
/// each copy, about the center of the box of its art, and raster effects after them paint around a
/// group of the instance with the effects before them.
#[test]
fn the_image_of_a_symbol_instance_moves_about_the_center_of_its_art() {
    let effects = vec![fx(crate::RASTERIZE, json!({})), transform(json!({"rotate": 30, "copies": 2})), shadow(5.0, 5.0, 2.0)];
    // The art covers (40, 40) to (60, 60).
    let (n, art) = instance(1, effects[..2].to_vec());
    let turn = |deg: f64| Affine::translate((50.0, 50.0)) * Affine::rotate(-deg.to_radians()) * Affine::translate((-50.0, -50.0));
    let maps = instance_places(&n, &art).unwrap();
    assert!(same_maps(&maps, &[turn(60.0), turn(30.0), Affine::IDENTITY]), "{maps:?}");

    let (n, _) = instance(1, effects.clone());
    let group = crate::placed_image_group(&n).unwrap();
    assert_eq!((group.id, &group.appearance.effects[..]), (n.id, &effects[2..]));
    let [placed] = &group.children().unwrap()[..] else { panic!("one member") };
    assert_eq!((&placed.kind, &placed.appearance.effects[..]), (&n.kind, &effects[..2]));
}

/// A Rasterize effect on the fill or stroke of a symbol instance leaves the image of the instance's own
/// Rasterize effect in the places it has without that effect, with raster effects after those places too.
#[test]
fn a_rasterized_fill_or_stroke_leaves_the_places_of_an_instance_image() {
    let effects = vec![fx(crate::RASTERIZE, json!({})), transform(json!({"rotate": 30, "copies": 2})), shadow(5.0, 5.0, 2.0)];
    let turn = |deg: f64| Affine::translate((50.0, 50.0)) * Affine::rotate(-deg.to_radians()) * Affine::translate((-50.0, -50.0));
    for stroke in [false, true] {
        let rasterized = |n: Node| with_row(n, stroke, vec![fx(crate::RASTERIZE, json!({}))]);
        let (n, art) = instance(1, effects[..2].to_vec());
        let maps = instance_places(&rasterized(n), &art);
        assert!(maps.as_ref().is_some_and(|maps| same_maps(maps, &[turn(60.0), turn(30.0), Affine::IDENTITY])), "stroke {stroke}: {maps:?}");
        let group = crate::placed_image_group(&rasterized(instance(1, effects.clone()).0)).expect("the shadow is around the images");
        assert_eq!(group.appearance.effects[..], effects[2..], "stroke {stroke}");
    }
}

/// A group, a layer and a blend without steps, each named, with `effects` and two squares in it: one over
/// (0, 0) to (50, 50), and the same one moved 50 pt to the right by a Transform effect of its own.
fn holders(effects: &[Effect]) -> [(&'static str, Node); 3] {
    let members = || vec![Arc::new(square(2, vec![])), Arc::new(square(3, vec![transform(json!({"moveH": 50}))]))];
    let group = Node::group(NodeId(1), members());
    let mut layer = Node::layer(NodeId(1), "Layer 2", vectorcraft_doc::LayerColor::Preset(0));
    *layer.children_mut().unwrap() = members();
    let spec = Box::new(BlendSpec { spacing: BlendSpacing::Steps(0), ..Default::default() });
    let blend = Node::new(NodeId(1), NodeKind::Blend { children: members(), spec });
    [("a group", group), ("a layer", layer), ("a blend", blend)].map(|(what, mut n)| {
        n.appearance.effects = effects.to_vec();
        (what, n)
    })
}

#[test]
fn staged_holder_members_share_the_outer_image_budget() {
    let copied = |copies: u32| [fx(crate::RASTERIZE, json!({})), transform(json!({"moveH": 1, "copies": copies}))];
    for (what, mut holder) in holders(&copied(1000)) {
        let at = crate::rasterize_stage(&holder).expect(what);
        let children = holder.children_mut().unwrap();
        for (child, copies) in children.iter_mut().zip([3, 4]) {
            Arc::make_mut(child).appearance.effects = copied(copies).to_vec();
        }
        let unstaged = crate::staged(&holder, &[]);
        let places: Vec<_> = unstaged.children().unwrap().iter().map(|c| crate::rasterize_stage(c)).collect();
        assert_eq!(places, [Some(vec![1]), Some(vec![1])], "{what}: members of a holder that places no image");

        let stage = crate::staged(&holder, &at);
        let children = stage.children().unwrap();
        // Four places fit in 1001 outer placements. Five exceed the budget.
        assert_eq!(crate::rasterize_stage(&children[0]), Some(vec![1]), "{what}");
        assert_eq!(crate::rasterize_stage(&children[1]), None, "{what}");
    }
}

#[test]
fn staged_holder_members_count_passes_around_the_image() {
    let copied = |copies: u32| [fx(crate::RASTERIZE, json!({})), transform(json!({"moveH": 1, "copies": copies}))];
    let [raster, copies] = copied(499);
    for (what, mut holder) in holders(&[raster, copies, shadow(5.0, 5.0, 2.0)]) {
        for (child, copies) in holder.children_mut().unwrap().iter_mut().zip([1, 2]) {
            Arc::make_mut(child).appearance.effects = copied(copies).to_vec();
        }
        let mut outer = Node::group(NodeId(4), vec![Arc::new(holder)]);
        outer.appearance.effects = copied(1).to_vec();
        let outer = crate::staged(&outer, &crate::rasterize_stage(&outer).unwrap());
        let around = crate::placed_image_group(&outer.children().unwrap()[0]).expect(what);
        let image = &around.children().unwrap()[0];
        let stage = crate::staged(image, &crate::rasterize_stage(image).unwrap());
        let children = stage.children().unwrap();
        // Two enclosing placements and two passes multiply the 500 inner placements.
        assert_eq!(crate::rasterize_stage(&children[0]), Some(vec![1]), "{what}: two places fit");
        assert_eq!(crate::rasterize_stage(&children[1]), None, "{what}: three places exceed the budget");
    }
}

/// The places that the Transform effects of `n`, with no symbols, put its Rasterize image in.
fn holder_places(n: &Node) -> Option<Vec<Affine>> {
    let at = crate::rasterize_stage(n)?;
    crate::art_stage_maps(Some(&Document::new(100.0, 100.0)), &crate::staged(n, &at), n, &at)
}

/// The Transform effects after a Rasterize effect of a group, layer or live object place its image, one
/// place for each copy, about the center of what its members draw with their own effects. Raster effects
/// after them paint around an object of the same kind that holds the image, and a Transform effect
/// before Rasterize moves the art, which the later ones turn about its new center.
#[test]
fn the_image_of_a_group_layer_or_blend_moves_about_the_center_of_its_members() {
    let rasterize = || fx(crate::RASTERIZE, json!({}));
    let turned = || transform(json!({"rotate": 30, "copies": 2}));
    let turn = |x: f64, deg: f64| Affine::translate((x, 25.0)) * Affine::rotate(-deg.to_radians()) * Affine::translate((-x, -25.0));
    // The members cover (0, 0) to (100, 50).
    for (what, n) in holders(&[rasterize(), turned()]) {
        let maps = holder_places(&n);
        assert!(maps.as_ref().is_some_and(|maps| same_maps(maps, &[turn(50.0, 60.0), turn(50.0, 30.0), Affine::IDENTITY])), "{what}: {maps:?}");
    }
    for (what, n) in holders(&[transform(json!({"moveH": 20})), rasterize(), turned()]) {
        let maps = holder_places(&n);
        assert!(maps.as_ref().is_some_and(|maps| same_maps(maps, &[turn(70.0, 60.0), turn(70.0, 30.0), Affine::IDENTITY])), "{what}: {maps:?}");
    }
    let effects = [rasterize(), turned(), shadow(5.0, 5.0, 2.0)];
    for (what, n) in holders(&effects) {
        let around = crate::placed_image_group(&n).unwrap_or_else(|| panic!("{what}: the shadow is around the images"));
        assert_eq!((around.id, &around.appearance.effects[..]), (n.id, &effects[2..]), "{what}");
        assert_eq!(matches!(around.kind, NodeKind::Layer { .. }), matches!(n.kind, NodeKind::Layer { .. }), "{what}");
        let [placed] = &around.children().unwrap()[..] else { panic!("{what}: one member") };
        assert_eq!((&placed.kind, &placed.appearance.effects[..]), (&n.kind, &effects[..2]), "{what}");
    }
}

/// The hidden members and the ruler guides of a layer do not move the center that its image turns about.
#[test]
fn hidden_members_and_guides_leave_the_center_of_a_rasterized_layer() {
    let [_, (_, layer), _] = holders(&[fx(crate::RASTERIZE, json!({})), transform(json!({"rotate": 30}))]);
    let mut hidden = square(4, vec![]);
    hidden.transform(Affine::translate((400.0, 400.0)), false);
    hidden.visible = false;
    let guide = Node::new(NodeId(5), NodeKind::RulerGuide { vertical: true, pos: 400.0, angle: 0.0, artboard: None });
    let want = holder_places(&layer).expect("the layer places its image");
    for (what, more) in [("a hidden square", hidden), ("a guide", guide)] {
        let mut layer = layer.clone();
        layer.children_mut().unwrap().push(Arc::new(more));
        let maps = holder_places(&layer);
        assert!(maps.as_ref().is_some_and(|maps| same_maps(maps, &want)), "{what}: {maps:?}, not {want:?}");
    }
}

#[test]
fn hidden_layer_members_leave_the_center_of_rasterized_copies() {
    let [(_, mut group), (_, layer), _] = holders(&[
        shadow(5.0, 5.0, 2.0),
        transform(json!({"moveH": 30, "copies": 1})),
        fx(crate::RASTERIZE, json!({})),
        transform(json!({"rotate": 30})),
    ]);
    let mut hidden = square(4, vec![]);
    hidden.transform(Affine::translate((400.0, 400.0)), false);
    hidden.visible = false;
    let hidden = Arc::new(hidden);

    let want = holder_places(&layer).expect("the layer places its image");
    let mut direct = layer.clone();
    direct.children_mut().unwrap().push(hidden.clone());
    let mut nested = layer;
    let mut sublayer = Node::layer(NodeId(5), "Sublayer", vectorcraft_doc::LayerColor::Preset(0));
    let children = nested.children_mut().unwrap();
    *sublayer.children_mut().unwrap() = std::mem::take(children);
    sublayer.children_mut().unwrap().push(hidden.clone());
    children.push(Arc::new(sublayer));
    for layer in [direct, nested] {
        let maps = holder_places(&layer).expect("the copies place their image");
        assert!(same_maps(&maps, &want), "{maps:?}, expected {want:?}");
    }

    let want = holder_places(&group).expect("the group places its image");
    group.children_mut().unwrap().push(hidden);
    let maps = holder_places(&group).expect("the copies place their image");
    assert!(!same_maps(&maps, &want), "the hidden group member changes the center");
}

/// The art of a group in perspective is on the plane already, so its image is placed as that of any group.
#[test]
fn a_group_in_perspective_places_its_image() {
    let [(_, group), ..] = holders(&[fx(crate::RASTERIZE, json!({})), transform(json!({"rotate": 30}))]);
    let want = holder_places(&group).expect("the group places its image");
    let maps = holder_places(&in_perspective(group)).expect("so does the one in perspective");
    assert!(same_maps(&maps, &want), "{maps:?}, expected {want:?}");
}

/// A group with a color adjustment, one with a 3D effect and a template layer place no image.
#[test]
fn groups_drawn_through_other_art_place_no_image() {
    let [(_, group), (_, layer), _] = holders(&[fx(crate::RASTERIZE, json!({})), transform(json!({"rotate": 30}))]);
    assert_eq!([&group, &layer].map(|n| holder_places(n).map(|maps| maps.len())), [Some(1), Some(1)]);
    let with_first = |e: Effect| {
        let mut n = group.clone();
        n.appearance.effects.insert(0, e);
        n
    };
    let mut traced = layer;
    if let NodeKind::Layer { template, .. } = &mut traced.kind {
        *template = true;
    }
    let cases = [
        ("an adjustment", with_first(fx("adjust.hueSaturation", json!({"hue": 90})))),
        ("a 3D effect", with_first(fx("threeD.extrude", json!({"depth": 20})))),
        ("a template layer", traced),
    ];
    for (what, n) in cases {
        assert_eq!(holder_places(&n), None, "{what}");
    }
}

/// The group that a file or Expand Appearance takes apart area type into keeps the order that the type is
/// drawn in: its Transform effects move the art in the image when the type's do, and the image when they
/// move that of the type.
#[test]
fn type_taken_apart_from_its_frame_keeps_what_its_transform_moves() {
    let style = vectorcraft_doc::CharStyle { size: 12.0, fill: Paint::solid(Color::BLACK), ..Default::default() };
    let mut text = vectorcraft_doc::TextObject::point(Point::ZERO, "R", style);
    text.kind = vectorcraft_doc::TextKind::Area { frame: shapes::rectangle(Rect::new(10.0, 10.0, 40.0, 30.0)) };
    let d = Document::new(100.0, 100.0);
    for fills in 1..=2 {
        let mut frame = Appearance::basic(Paint::solid(Color::rgb(0.0, 0.0, 1.0)), Paint::None, 0.0);
        frame.items.extend(vec![AppearanceItem::Fill(FillLayer::new(Paint::solid(Color::rgb(0.0, 1.0, 0.0)))); fills - 1]);
        text.type_path_paint = Some(Box::new(frame));
        let mut n = Node::new(NodeId(1), NodeKind::Text(Box::new(text.clone())));
        n.appearance.effects = vec![fx(crate::RASTERIZE, json!({})), transform(json!({"rotate": 30}))];
        let group = crate::separate_type_path(&d, &n).expect("the frame and the characters");
        let places = |n: &Node| {
            let at = crate::rasterize_stage(n)?;
            crate::art_stage_maps(Some(&d), &crate::staged(n, &at), n, &at).map(|maps| maps.len())
        };
        assert_eq!((places(&n), places(&group)), if fills == 1 { (Some(1), Some(1)) } else { (None, None) }, "fills: {fills}");
    }
}

/// A document with the symbols "Mark", with the art `inner`, "Outer", which shows an instance of "Mark"
/// 4 pt to the right, and "Flat", with the paths of "Outer" in place of that instance.
fn nested_symbols(inner: PathData) -> Document {
    let by = Affine::translate((4.0, 0.0));
    let path = |id, path| Node::path(NodeId(id), path, Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0));
    let flat = path(901, inner.transformed(by));
    let nested = Node::new(NodeId(902), NodeKind::SymbolInstance { symbol: "Mark".into(), xf: by });
    let group = |id, member| Node::group(NodeId(id), vec![Arc::new(member)]);
    let mut d = Document::new(200.0, 200.0);
    for (name, art) in [("Mark", path(900, inner)), ("Outer", group(903, nested)), ("Flat", group(904, flat))] {
        d.symbols.push(Symbol { dynamic: false, name: name.into(), art: Arc::new(art) });
    }
    d
}

/// An instance of `symbol` at (50, 50) with `effects`.
fn instance_of(symbol: &str, effects: &[Effect]) -> Node {
    let mut n = Node::new(NodeId(1), NodeKind::SymbolInstance { symbol: symbol.into(), xf: Affine::translate((50.0, 50.0)) });
    n.appearance.effects = effects.to_vec();
    n
}

/// Where the first instance of the symbol "Mark" in `art` is.
fn mark_in(art: &Node) -> Affine {
    let mut found = None;
    art.walk(&mut |n| {
        if let NodeKind::SymbolInstance { symbol, xf } = &n.kind
            && symbol == "Mark"
        {
            found = found.or(Some(*xf));
        }
    });
    found.expect("an instance of the nested symbol")
}

/// A Transform effect of an instance whose art shows an instance of another symbol turns it about the
/// center of the art that instance draws: the image of a Rasterize effect before it, and the art without
/// one. So does the Transform effect of a group with such an instance in it.
#[test]
fn a_nested_symbol_instance_counts_by_its_art_in_the_center_of_a_transform() {
    let d = nested_symbols(shapes::rectangle(Rect::new(0.0, 0.0, 30.0, 10.0)));
    // The art covers (54, 50) to (84, 60).
    let want = Affine::translate((69.0, 55.0)) * Affine::rotate(-30f64.to_radians()) * Affine::translate((-69.0, -55.0));
    let turn = transform(json!({"rotate": 30}));
    let places = |n: &Node| {
        let at = crate::rasterize_stage(n).unwrap();
        crate::art_stage_maps(Some(&d), &crate::staged(n, &at), n, &at).unwrap()
    };
    let image = places(&instance_of("Outer", &[fx(crate::RASTERIZE, json!({})), turn.clone()]));
    assert!(same_maps(&image, &[want]), "the image: {image:?}");

    let n = instance_of("Outer", std::slice::from_ref(&turn));
    let art = crate::reshape(Some(&d), &n, Some(&d.symbols[1].art)).unwrap();
    assert!(same_map(mark_in(&art), want * Affine::translate((54.0, 50.0))), "the art: {:?}", mark_in(&art));

    let mark = Node::new(NodeId(3), NodeKind::SymbolInstance { symbol: "Mark".into(), xf: Affine::translate((54.0, 50.0)) });
    let mut group = Node::group(NodeId(2), vec![Arc::new(mark)]);
    group.appearance.effects = vec![turn];
    let art = crate::evaluate_container(Some(&d), &group).unwrap();
    assert!(same_map(mark_in(&art), want * Affine::translate((54.0, 50.0))), "in a group: {:?}", mark_in(&art));
}

/// After a turn that is not square to the page, the next Transform effect takes the paths of a nested
/// instance, not the box around them: the image moves as that of a symbol with those paths in its own art.
#[test]
fn a_nested_symbol_instance_counts_by_its_paths_after_a_turn() {
    let corner = |x, y| Anchor::corner(Point::new(x, y));
    let d = nested_symbols(PathData::single(SubPath::new(vec![corner(0.0, 0.0), corner(40.0, 0.0), corner(0.0, 20.0)], true)));
    let effects = [fx(crate::RASTERIZE, json!({})), transform(json!({"rotate": 30})), transform(json!({"scaleH": 200, "scaleV": 50}))];
    let places = |symbol: &str| {
        let n = instance_of(symbol, &effects);
        let at = crate::rasterize_stage(&n).unwrap();
        crate::art_stage_maps(Some(&d), &crate::staged(&n, &at), &n, &at).unwrap()
    };
    let (nested, flat) = (places("Outer"), places("Flat"));
    assert_eq!(flat.len(), 1);
    assert!(same_maps(&nested, &flat), "{nested:?}, not {flat:?}");
    // The center of the triangle stays where the first effect turns it about its box.
    let center = Point::new(74.0, 60.0);
    assert!((flat[0] * center).distance(center) > 0.1, "the second effect takes the turned triangle: {flat:?}");
}

/// A symbol instance in perspective, one with a color adjustment and one whose symbol the document does
/// not have place no image.
#[test]
fn symbol_instances_drawn_through_other_art_place_no_image() {
    let effects = || vec![fx(crate::RASTERIZE, json!({})), transform(json!({"rotate": 30}))];
    let (n, art) = instance(1, effects());
    assert_eq!(instance_places(&n, &art).map(|maps| maps.len()), Some(1));
    let mut adjusted = n.clone();
    adjusted.appearance.effects.insert(0, fx("adjust.hueSaturation", json!({"hue": 90})));
    let mut missing = n.clone();
    missing.kind = NodeKind::SymbolInstance { symbol: "Circle".into(), xf: Affine::IDENTITY };
    let cases = [("in perspective", in_perspective(n.clone())), ("an adjustment", adjusted), ("no symbol", missing)];
    for (what, n) in cases {
        assert_eq!(instance_places(&n, &art), None, "{what}");
    }
}

/// The images that the art of a symbol instance places count those that Transform effects place of the
/// instance: 4004 draws and nine images inside one another in all. Past either limit the first Transform
/// effects in the art move the art of a later image, and as many of the last images as fit are placed.
#[test]
fn images_in_the_art_of_a_placed_symbol_instance_share_the_limits() {
    let rasterize = || fx(crate::RASTERIZE, json!({}));
    let copies = |n: u32| transform(json!({"moveH": 1, "copies": n}));
    let pairs = |n: usize| -> Vec<Effect> {
        std::iter::repeat_with(|| [rasterize(), transform(json!({"scaleH": 200, "scaleV": 200}))]).take(n).flatten().collect()
    };
    // The effects of the instance, those of the path in its art, and which of the latter place an image
    // in the innermost image of the instance, or the end of those before the raster effects around it.
    let cases = [
        // 1001 × 4 = 4004 draws, and 1001 × 5.
        (vec![rasterize(), copies(1000)], vec![rasterize(), copies(3)], Some(vec![1]), None),
        (vec![rasterize(), copies(1000)], vec![rasterize(), copies(4)], None, None),
        // The shadow draws each place once more.
        (vec![rasterize(), copies(1000)], vec![rasterize(), copies(1), shadow(5.0, 5.0, 2.0)], None, Some(2)),
        (vec![rasterize(), copies(1000)], vec![rasterize(), copies(2), shadow(5.0, 5.0, 2.0)], None, None),
        (pairs(8), pairs(1), Some(vec![1]), None),
        (pairs(9), pairs(1), None, None),
        (pairs(8), pairs(2), Some(vec![3]), None),
        // 20 × 20 × 2 × 20 = 16000 draws, and 400 of the last image alone, or 800 with a shadow around it.
        (vec![rasterize(), copies(19)], vec![rasterize(), copies(19), rasterize(), copies(19)], Some(vec![3]), None),
        (vec![rasterize(), copies(19)], vec![rasterize(), copies(19), rasterize(), copies(19), shadow(5.0, 5.0, 2.0)], None, Some(4)),
        // The last image alone is drawn 20 × 301 = 6020 times.
        (vec![rasterize(), copies(19)], vec![rasterize(), copies(19), rasterize(), copies(300)], None, None),
    ];
    for (own, inside, at, end) in cases {
        let what = format!("{} effects around {}, {end:?}", own.len(), inside.len());
        let (mut n, _) = instance(1, own);
        let art = square(2, inside);
        assert!(crate::rasterize_stage(&art).is_some() || crate::raster::placed_image_end(&art).is_some(), "{what}: alone it places an image");
        // The instance in its innermost image.
        loop {
            if let Some(at) = crate::rasterize_stage(&n) {
                n = crate::staged(&n, &at);
            } else if let Some(group) = crate::placed_image_group(&n) {
                n = Node::clone(&group.children().unwrap()[0]);
            } else {
                break;
            }
        }
        let shown = vectorcraft_doc::symbol_overrides::instance_art(&art, &n);
        assert_eq!((crate::rasterize_stage(&shown), crate::raster::placed_image_end(&shown)), (at, end), "{what}");
    }
}

/// In 20 places of a symbol instance, an object in its art, or a fill of that object, with two images in
/// 20 places each keeps the last one. The first Transform effect copies the art of that image.
#[test]
fn the_last_image_that_fits_in_the_places_of_an_instance_is_placed() {
    let pair = || [fx(crate::RASTERIZE, json!({})), transform(json!({"moveH": 1, "copies": 19}))];
    let (outer, _) = instance(1, pair().to_vec());
    let stage = crate::staged(&outer, &crate::rasterize_stage(&outer).expect("the outer images fit on their own"));
    let in_stage = |art: &Node| vectorcraft_doc::symbol_overrides::instance_art(art, &stage);
    let twice: Vec<Effect> = [pair(), pair()].concat();

    let shown = in_stage(&square(2, twice.clone()));
    assert_eq!(crate::rasterize_stage(&shown), Some(vec![3]));
    let image = crate::staged(&shown, &[3]);
    let marks = image.extras().image_marks.as_deref().expect("the images around it are counted");
    // 20 places of the instance times 20 of the image.
    assert_eq!((marks.draws, marks.images, marks.symbol_images, &marks.moves_art[..]), (400, 2, 1, &[1][..]));
    assert_eq!(crate::rasterize_stage(&image), None);

    let group = crate::item_image_group(&in_stage(&filled(vec![twice], vec![]))).expect("the last image of the fill fits");
    let [piece] = &group.children().unwrap()[..] else { panic!("one fill") };
    assert_eq!(crate::rasterize_stage(piece), Some(vec![3]));
    assert_eq!(crate::rasterize_stage(&crate::staged(piece, &[3])), None);
}

/// Of two images in 100 places each, the last one alone fits the limit on draws. It holds the copies of
/// the first Transform effect. When a fill and a stroke make each copy an object of its own, the image is
/// made of a group of those copies, which places no image itself. With Scale Strokes & Effects on,
/// Rasterize makes one image of all the copies.
#[test]
fn the_last_image_that_fits_holds_copies_that_are_objects_of_their_own() {
    let copies = |key: &str| transform(json!({key: 60, "copies": 99}));
    let rasterize = || fx(crate::RASTERIZE, json!({}));
    for stroked in [false, true] {
        let mut n = square(1, vec![rasterize(), copies("moveH"), rasterize(), copies("moveV")]);
        if stroked {
            n.appearance.items.push(AppearanceItem::Stroke(StrokeLayer::new(Paint::solid(Color::BLACK), 4.0)));
        }
        assert_eq!(crate::rasterize_stage(&n), Some(vec![3]), "stroked: {stroked}");
        let stage = crate::staged(&n, &[3]);
        let group = crate::placed_image_group(&stage);
        assert_eq!(group.is_some(), stroked, "stroked: {stroked}");
        assert!(crate::placed_image_group(&n).is_none(), "outside the image, the object has no such group: {stroked}");
        assert!(crate::PlacedImage::of(&n).is_none(), "the commands take the art of all the copies: {stroked}");
        let Some(group) = group else { continue };
        let ids = |n: &Node| n.appearance.effects.iter().map(|e| e.id.clone()).collect::<Vec<_>>();
        assert_eq!(ids(&group), [crate::RASTERIZE]);
        let [member] = &group.children().unwrap()[..] else { panic!("one member") };
        assert_eq!(ids(member), [crate::RASTERIZE, "distort.transform"]);
        assert_eq!((crate::rasterize_stage(member), crate::placed_image_group(member)), (None, None));
        // The later Rasterize effects of a long list leave the first one out, so the list stays whole.
        let mut long = stage.clone();
        long.appearance.effects.extend(vec![rasterize(); vectorcraft_doc::appearance::MAX_RASTERIZE]);
        assert!(crate::placed_image_group(&long).is_none());

        n.appearance.effects[1].params["strokes"] = json!(true);
        assert_eq!(crate::rasterize_stage(&n), Some(vec![3]));
        assert!(crate::placed_image_group(&crate::staged(&n, &[3])).is_none());

        // Both images fit here, so the first one is placed in the last.
        let turn = transform(json!({"rotate": 30}));
        let few = transform(json!({"moveH": 60, "copies": 2}));
        n.appearance.effects = vec![rasterize(), few, rasterize(), turn.clone()];
        let stage = crate::staged(&n, &[3]);
        assert_eq!((crate::raster::placed_image_end(&stage), crate::reshape::copies_in_image_end(&stage)), (Some(2), None));
        assert!(crate::PlacedImage::of(&n).is_some());

        let idle = transform(json!({"objects": false, "patterns": false, "strokes": false}));
        n.appearance.effects = vec![copies("moveH"), rasterize(), idle, turn.clone()];
        let stage = crate::staged(&n, &crate::rasterize_stage(&n).expect("the rotation places the image"));
        let group = crate::placed_image_group(&stage).expect("the image groups the copies");
        assert_eq!(ids(&group), [crate::RASTERIZE]);
        let [member] = &group.children().unwrap()[..] else { panic!("one member") };
        assert!(crate::reshape::has_transform_copies(member));

        n.appearance.effects = vec![copies("moveH")];
        n.appearance.effects.extend(vec![rasterize(); vectorcraft_doc::appearance::MAX_RASTERIZE + 1]);
        n.appearance.effects.push(turn);
        let stage = crate::staged(&n, &crate::rasterize_stage(&n).expect("the rotation places the image"));
        assert!(crate::placed_image_group(&stage).is_some());
    }
}

/// The image of a fill is not placed apart from the object when a Warp on the object measures its
/// strokes: a piece with the fill alone would be bent in a smaller box.
#[test]
fn a_fills_image_is_not_placed_apart_under_a_stroke_measured_warp() {
    for (measured, stroked, apart) in [(false, true, true), (true, true, false), (true, false, true)] {
        let warp = fx("warp.arc", json!({"bend": 50, "version": 1, "strokeBounds": measured}));
        let moved = vec![fx(crate::RASTERIZE, json!({})), transform(json!({"moveH": 10}))];
        let mut n = filled(vec![moved], vec![warp]);
        if stroked {
            n.appearance.items.push(AppearanceItem::Stroke(StrokeLayer::new(Paint::solid(Color::BLACK), 20.0)));
        }
        assert_eq!(crate::item_image_group(&n).is_some(), apart, "measured with the strokes: {measured}, stroked: {stroked}");
    }
}

/// Images in the opacity mask of an inline graphic share the limit with the images around the type, its
/// own and those of a symbol instance that shows it, in the outlines of the type: 1001 × 4 draws fit and
/// 1001 × 5 do not.
#[test]
fn images_in_an_outlined_inline_graphic_share_the_outer_image_limit() {
    use vectorcraft_doc::{InlineArt, OpacityMask, TextObject, TextRun};

    let placed = |copies: u32| vec![fx(crate::RASTERIZE, json!({})), transform(json!({"moveH": 1, "copies": copies}))];
    let staged = |n: &Node| crate::staged(n, &crate::rasterize_stage(n).expect("the outer images fit on their own"));
    let mut text = TextObject::point(Point::new(10.0, 60.0), "", Default::default());
    text.runs = vec![TextRun::inline(InlineArt::new("Masked"), Default::default())];
    let text = Node::new(NodeId(2), NodeKind::Text(Box::new(text)));
    let mut own = text.clone();
    own.appearance.effects = placed(1000);
    let (outer, _) = instance(1, placed(1000));
    let in_instance = vectorcraft_doc::symbol_overrides::instance_art(&text, &staged(&outer));

    for (what, shown, inner_copies, fits) in [
        ("no images around the type", &text, 4, true),
        ("the type's images", &staged(&own), 3, true),
        ("the type's images", &staged(&own), 4, false),
        ("the instance's images", &in_instance, 3, true),
        ("the instance's images", &in_instance, 4, false),
    ] {
        let mut art = square(900, vec![]);
        // An unlinked mask keeps the effects in it.
        art.extras_mut().mask = Some(Box::new(OpacityMask { linked: false, ..OpacityMask::new(square(901, placed(inner_copies)), true) }));
        let mut doc = Document::new(200.0, 200.0);
        doc.symbols.push(Symbol { dynamic: false, name: "Masked".into(), art: Arc::new(art) });
        let outlines = crate::outline_text_with_graphics(&doc, shown).expect("the type draws its graphic");
        let mut fit = vec![];
        outlines.walk(&mut |n| {
            if let Some(mask) = n.extras().mask.as_deref() {
                fit.push(crate::rasterize_stage(&mask.art).is_some());
            }
        });
        assert_eq!(fit, [fits], "{what}, {} inner places", inner_copies + 1);
    }
}

/// The images that the effects of a painted type frame, or of its fill, place in the art of a symbol
/// instance count those of the instance: 1001 × 4 draws fit in the limit and 1001 × 5 do not.
#[test]
fn images_of_a_type_frame_share_the_outer_image_limit() {
    use vectorcraft_doc::symbol_overrides::{counts_images, instance_art};
    use vectorcraft_doc::text::{CharStyle, TextKind, TextObject};

    let rasterize = || fx(crate::RASTERIZE, json!({}));
    let copies = |n: u32| transform(json!({"moveH": 1, "copies": n}));
    let (outer, _) = instance(1, vec![rasterize(), copies(1000)]);
    let stage = crate::staged(&outer, &crate::rasterize_stage(&outer).expect("the outer images fit on their own"));
    let places_image = |text: &Node| {
        let frame = text.type_path_shape().expect("a painted frame");
        crate::rasterize_stage(&frame).is_some() || crate::item_image_group(&frame).is_some()
    };

    for on_fill in [false, true] {
        for (inner_copies, fits) in [(3, true), (4, false)] {
            let what = format!("effects on the fill: {on_fill}, 1001 outer places times {} inner places", inner_copies + 1);
            let effects = vec![rasterize(), copies(inner_copies)];
            let mut paint = Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0);
            if on_fill {
                paint.fill_mut().unwrap().effects = effects;
            } else {
                paint.effects = effects;
            }
            let mut area = TextObject::point(Point::ZERO, "", CharStyle::default());
            area.kind = TextKind::Area { frame: shapes::rectangle(Rect::new(40.0, 40.0, 60.0, 60.0)) };
            area.type_path_paint = Some(Box::new(paint));
            let text = Node::new(NodeId(2), NodeKind::Text(Box::new(area)));
            assert!(places_image(&text), "{what}: alone it places an image");
            assert!(counts_images(&text, &stage), "{what}: the art is not shared");
            assert_eq!(places_image(&instance_art(&text, &stage)), fits, "{what}");
        }
    }
}

/// The canvas keeps type whose own effects place an image of it as type in the art of an instance with a
/// raster effect or a color adjustment, also in a group with one. It outlines the type when the instance
/// reshapes the art or passes an effect on to it, when the type has a visible effect on a fill or stroke
/// that paints, when the type is a clipping path, and when recolored type has an inline graphic.
#[test]
fn the_canvas_keeps_type_with_an_image_of_its_own_in_an_instances_art() {
    if !fonts() {
        eprintln!("skipped: built without the default font");
        return;
    }
    let recolor = || fx("adjust.brightnessContrast", json!({"brightness": 50}));
    let effects = || vec![fx(crate::RASTERIZE, json!({})), transform(json!({"rotate": 30}))];
    let member = |effects: Vec<Effect>| Arc::new(type_node(2, effects));
    let art = Node::group(NodeId(1), vec![member(effects())]);
    let fill_shadow = Node::group(NodeId(1), vec![Arc::new(with_row(type_node(2, effects()), false, vec![shadow(1.0, 1.0, 0.0)]))]);
    let plain = Node::group(NodeId(1), vec![member(vec![shadow(1.0, 1.0, 0.0)])]);
    let mut recolored = Node::group(NodeId(3), vec![Arc::new(art.clone())]);
    Arc::make_mut(&mut recolored.children_mut().unwrap()[0]).appearance.effects = vec![recolor()];
    let mut clipped = Node::group(NodeId(1), vec![member(effects()), member(effects())]);
    let NodeKind::Group { clip, .. } = &mut clipped.kind else { panic!("a group") };
    *clip = true;
    let mut inline = type_node(2, effects());
    let NodeKind::Text(t) = &mut inline.kind else { panic!("type") };
    t.runs.push(vectorcraft_doc::TextRun::inline(vectorcraft_doc::InlineArt::new("Dot"), Default::default()));
    let mut own = inline.clone();
    own.appearance.effects.insert(0, recolor());
    let own = Node::group(NodeId(1), vec![Arc::new(own)]);
    let inline = Node::group(NodeId(1), vec![Arc::new(inline)]);

    let around = |effects: Vec<Effect>| instance(9, effects).0;
    let shaded = || around(vec![shadow(1.0, 1.0, 0.0)]);
    let cases = [
        ("a shadow around type with an inline graphic", shaded(), &inline, 1),
        ("a color adjustment around type with an inline graphic", around(vec![recolor()]), &inline, 0),
        ("a shadow around type with an inline graphic and a color adjustment", shaded(), &own, 0),
        ("a shadow", shaded(), &art, 1),
        ("a shadow around a clip group", shaded(), &clipped, 1),
        ("a shadow around type without an image", shaded(), &plain, 0),
        ("a shadow on the type's own fill", shaded(), &fill_shadow, 0),
        ("a shadow around a recolored group", shaded(), &recolored, 1),
        ("a color adjustment", around(vec![recolor()]), &art, 1),
        ("a Transform effect", around(vec![transform(json!({"rotate": 30}))]), &art, 0),
        ("an effect of the fill", with_row(shaded(), false, vec![shadow(1.0, 1.0, 0.0)]), &art, 0),
    ];
    for (what, n, art, kept) in cases {
        let mut live = 0;
        crate::canvas_art(None, &n, Some(art)).unwrap().walk(&mut |c| live += usize::from(matches!(c.kind, NodeKind::Text(_))));
        assert_eq!(live, kept, "{what}");
    }
}

/// The canvas keeps type whose own effects place an image of it as type in the art of a blend with Knockout
/// Group off, a repeat or an Intertwine group with a raster effect or a color adjustment. It outlines the
/// type when a Repeater's boundary distorts it and when an envelope bends it, and it outlines type without
/// such an image.
#[test]
fn the_canvas_keeps_type_with_an_image_of_its_own_in_the_art_of_live_objects() {
    use vectorcraft_doc::Knockout;
    use vectorcraft_doc::live::{EnvelopeKind, EnvelopeOptions};
    use vectorcraft_doc::repeater::BoundaryDistortion;

    if !fonts() {
        eprintln!("skipped: built without the default font");
        return;
    }
    let turned: fn() -> Vec<Effect> = || vec![fx(crate::RASTERIZE, json!({})), transform(json!({"rotate": 30}))];
    let lettered = |id: u64, effects: Vec<Effect>| {
        let mut n = type_node(id, effects);
        let NodeKind::Text(t) = &mut n.kind else { panic!("type") };
        t.cached_bounds = Some(vectorcraft_text::layout(vectorcraft_text::FontDb::global(), t).bounds);
        Arc::new(n)
    };
    let around = |kind: NodeKind, effects: Vec<Effect>| {
        let mut n = Node::new(NodeId(1), kind);
        n.appearance.effects = effects;
        // The canvas draws a blend that knocks out from its steps, not from this art.
        n.knockout = Knockout::Off;
        n
    };
    let blend = |effects: fn() -> Vec<Effect>| NodeKind::Blend {
        children: vec![lettered(2, effects()), lettered(3, effects())],
        spec: Box::new(BlendSpec { spacing: BlendSpacing::Steps(1), ..Default::default() }),
    };
    let shaded = |kind: NodeKind| around(kind, vec![shadow(1.0, 1.0, 0.0)]);
    let boundary = Node::path(NodeId(3), shapes::rectangle(Rect::new(0.0, 0.0, 200.0, 200.0)), Appearance::default_art());
    let mut repeater = RepeatSpec::repeater(vec![lettered(2, turned())], Arc::new(boundary));
    let RepeatKind::Repeater(grid) = &mut repeater.kind else { panic!("a Repeater") };
    grid.distorted = true;
    grid.boundary_distortion = Some(Box::new(BoundaryDistortion { outline: None, effects: vec![transform(json!({"moveH": 20}))] }));
    let envelope = NodeKind::Envelope {
        content: vec![lettered(2, turned())],
        kind: Box::new(EnvelopeKind::Warp { style: "arc".into(), bend: 20.0, h: 0.0, v: 0.0, horizontal: true, version: 1 }),
        frame: Box::new(Affine::IDENTITY),
        options: EnvelopeOptions::default(),
        fidelity: 50.0,
        editing: false,
    };
    let recolored = |kind: NodeKind| around(kind, vec![fx("adjust.brightnessContrast", json!({"brightness": 50}))]);
    let repeat = || NodeKind::Repeat(RepeatSpec::grid(vec![lettered(2, turned())], 20.0, 20.0));
    let intertwine = || NodeKind::Intertwine { children: vec![lettered(2, turned()), lettered(3, turned())] };
    let cases = [
        ("a blend", shaded(blend(turned)), true),
        ("a repeat", shaded(repeat()), true),
        ("an Intertwine group", shaded(intertwine()), true),
        ("a recolored blend", recolored(blend(turned)), true),
        ("a recolored repeat", recolored(repeat()), true),
        ("a recolored Intertwine group", recolored(intertwine()), true),
        ("a blend of type without an image", shaded(blend(Vec::new)), false),
        ("a distorted Repeater", shaded(NodeKind::Repeat(repeater)), false),
        ("an envelope", shaded(envelope), false),
    ];
    for (what, n, kept) in cases {
        let art = crate::canvas_art(None, &n, None).unwrap();
        let mut live = 0;
        art.walk(&mut |c| live += usize::from(matches!(c.kind, NodeKind::Text(_))));
        assert_eq!((live > 0, paths_in(&art) > 0), (kept, !kept), "{what}: {live} type objects");
    }
}

/// Images from a nested instance's fill effects share the draw limit with the outer instance's images.
#[test]
fn images_from_a_nested_instances_fill_effects_share_the_outer_image_limit() {
    use vectorcraft_doc::symbol_overrides::dynamic_art;

    let rasterize = || fx(crate::RASTERIZE, json!({}));
    let copies = |n: u32| transform(json!({"moveH": 1, "copies": n}));
    let outer = instance_of("Outer", &[rasterize(), copies(1000)]);
    let stage = crate::staged(&outer, &crate::rasterize_stage(&outer).expect("the outer images fit on their own"));

    for (what, live_type) in [("path", false), ("point type", true)] {
        if live_type && !fonts() {
            eprintln!("skipped point type: built without the default font");
            continue;
        }
        for (inner_copies, fits) in [(3, true), (4, false)] {
            let (nested, square) = instance(2, vec![]);
            let nested = with_row(nested, false, vec![rasterize(), copies(inner_copies)]);
            let source = Arc::new(if live_type { type_node(900, vec![]) } else { square });
            let outer_art = Arc::new(Node::group(NodeId(3), vec![Arc::new(nested)]));
            let mut doc = Document::new(200.0, 200.0);
            doc.symbols.push(Symbol { dynamic: false, name: "Square".into(), art: source.clone() });
            doc.symbols.push(Symbol { dynamic: false, name: "Outer".into(), art: outer_art.clone() });

            let places_fill_image = |nested: &Node| {
                let shown = dynamic_art(&source, nested);
                let art = crate::outline_art(Some(&doc), nested, Some(&shown)).unwrap();
                let mut first = None;
                art.walk(&mut |n| {
                    if first.is_none()
                        && matches!(n.kind, NodeKind::Path { guide: false, clipping: false, .. } | NodeKind::Compound { .. })
                        && n.appearance.items.iter().any(crate::paints)
                    {
                        first = Some(n);
                    }
                });
                crate::item_image_group(first.expect("a painted path in the nested instance's art")).is_some()
            };
            let [alone] = &outer_art.children().unwrap()[..] else { panic!("one nested instance") };
            assert!(places_fill_image(alone), "{what}: {} inner places fit on their own", inner_copies + 1);
            let shown = dynamic_art(&outer_art, &stage);
            let [nested] = &shown.children().unwrap()[..] else { panic!("one nested instance in the outer image") };
            assert_eq!(places_fill_image(nested), fits, "{what}: 1001 outer places times {} inner places", inner_copies + 1);
        }
    }
}

/// A fill's own shadow in its moved image follows the Transform effects of the object that apply before
/// the fill's effects, as it does on a fill without an image: at 200% its offset and blur double.
#[test]
fn a_shadow_in_a_moved_image_follows_the_objects_earlier_transform() {
    let double = || transform(json!({"scaleH": 200, "scaleV": 200}));
    let own = vec![double(), fx("path.offsetPath", json!({"offset": 1}))];
    let n = filled(vec![vec![fx(crate::RASTERIZE, json!({})), shadow(10.0, 0.0, 4.0), transform(json!({"rotate": 90}))]], own);
    let group = crate::placed_image_group(&n).unwrap();
    let list = &group.children().unwrap()[0].appearance.effects;
    let drawn = raster_effects_of(list, n.id.0);
    let shadows: Vec<_> = drawn
        .iter()
        .filter_map(|r| match r {
            RasterFx::DropShadow { dx, dy, blur, .. } => Some((dx.hypot(*dy), *blur)),
            _ => None,
        })
        .collect();
    let [(offset, blur)] = shadows[..] else { panic!("one shadow: {shadows:?}") };
    assert!((offset - 20.0).abs() < 1e-9 && (blur - 8.0).abs() < 1e-9, "{offset} {blur}");
}

/// A Transform effect that keeps its reference point for the image of a fill reflects about the same point
/// as before, also when the room of a shadow puts that point more than 1,000,000,000 pt from the origin.
#[test]
fn a_kept_reference_point_past_the_reach_of_copies_stays_where_it_is() {
    let b = Rect::new(999_999_900.0, 0.0, 999_999_950.0, 50.0);
    let mut e = transform(json!({"reflectX": true}));
    e.params[vectorcraft_doc::random_transform::RASTER_BEFORE] = json!([shadow(300.0, 0.0, 0.0)]);
    let map = |e: &Effect| crate::distort::transform_map(b, &crate::merged_params(&e.id, &e.params), 1).0;
    let listed = map(&e);
    assert!(listed.as_coeffs()[4] > 2.0e9, "the point lies past the reach of copies: {listed:?}");
    crate::distort::fix_reference(&mut e, 1, |a| Some(a.transform_rect_bbox(b))).unwrap();
    assert_eq!(map(&e), listed);
}

/// A stroke of no weight whose Rasterize paints on white keeps its place over a fill with a moved image;
/// one without effects draws nothing and takes none.
#[test]
fn a_stroke_of_no_weight_with_a_white_image_stays_over_a_moved_image() {
    let stroke = |effects| AppearanceItem::Stroke(StrokeLayer { effects, ..StrokeLayer::new(Paint::solid(Color::BLACK), 0.0) });
    for (effects, want) in [(vec![fx(crate::RASTERIZE, json!({"background": "white"}))], 2), (vec![], 1)] {
        let mut n = filled(vec![vec![fx(crate::RASTERIZE, json!({})), transform(json!({"rotate": 30}))]], vec![]);
        n.appearance.items.push(stroke(effects));
        assert_eq!(members(&n).len(), want);
    }
}

/// The placed images that the image of a later Rasterize effect holds are drawn in each of its
/// places: they are nested in it, up to 4004 draws and eight levels in all. Past either limit the
/// first Transform effects copy the art instead, and as many of the later images as fit are nested.
#[test]
fn placed_images_nest_within_the_limits_on_their_draws_and_depth() {
    let rasterize = || fx(crate::RASTERIZE, json!({}));
    let scale = || transform(json!({"scaleH": 200, "scaleV": 200}));
    let copies = |n: u32| transform(json!({"moveH": 10, "copies": n}));
    let random = || transform(json!({"moveH": 10, "random": true}));
    let shadow = || shadow(5.0, 5.0, 2.0);
    let pairs = |n: usize| std::iter::repeat_with(|| [rasterize(), scale()]).take(n).flatten();
    // How many placed images are inside one another.
    let nested = |effects: &[Effect]| {
        let mut n = square(7, effects.to_vec());
        let mut levels = 0;
        loop {
            if let Some(group) = crate::placed_image_group(&n) {
                n = (*group.children().unwrap()[0]).clone();
            }
            let Some(at) = crate::rasterize_stage(&n) else { return levels };
            n = crate::staged(&n, &at);
            levels += 1;
        }
    };
    let cases: Vec<(Vec<Effect>, usize)> = vec![
        (vec![rasterize(), copies(1000)], 1),
        (vec![rasterize(), copies(2), shadow(), copies(2)], 2),
        // 45 × 2 × 44 = 3960 draws, and 45 × 2 × 45 = 4050.
        (vec![rasterize(), copies(44), rasterize(), copies(43)], 2),
        (vec![rasterize(), copies(44), rasterize(), copies(44)], 1),
        (vec![rasterize(), copies(1000), rasterize(), copies(1000)], 1),
        // 11 × 2 × 11 × 2 × 11 = 5324 draws, and 242 without the first copies.
        (vec![rasterize(), copies(10), rasterize(), copies(10), rasterize(), copies(10)], 2),
        (vec![rasterize(), copies(1000), rasterize(), copies(1000), rasterize(), scale()], 2),
        // 1001 × 2 places drawn twice, and three times.
        (vec![rasterize(), copies(1000), rasterize(), scale(), shadow()], 2),
        (vec![rasterize(), copies(1000), rasterize(), scale(), shadow(), shadow()], 1),
        // An image follows a Transform effect that moves at random too.
        (vec![rasterize(), copies(1), random(), rasterize(), scale()], 2),
        // Eight placed images inside the last one at most.
        (pairs(8).collect(), 8),
        (pairs(9).collect(), 9),
        (pairs(10).collect(), 9),
        (pairs(9).chain([shadow()]).collect(), 9),
        (pairs(10).chain([shadow()]).collect(), 9),
        (pairs(39).chain([shadow()]).collect(), 9),
    ];
    for (effects, want) in cases {
        let ids: Vec<&str> = effects.iter().map(|e| e.id.as_str()).collect();
        assert_eq!(nested(&effects), want, "{ids:?}");
    }
}

/// A path whose Rasterize image raster effects paint around after a Transform effect placed it is
/// drawn as a group with those effects, its transparency and its name, around the path with the
/// effects before them. An object drawn through other art, a guide and a clipping path are not.
#[test]
fn raster_effects_after_the_transform_paint_around_a_group_of_the_image() {
    let effects = || {
        vec![
            fx(crate::RASTERIZE, json!({})),
            transform(json!({"rotate": 30})),
            transform(json!({"objects": false, "strokes": true, "scaleH": 200, "scaleV": 200})),
            shadow(5.0, 5.0, 2.0),
        ]
    };
    let mut n = square(7, effects());
    (n.opacity, n.name, n.locked) = (0.5, Some("Label".into()), true);
    let group = crate::placed_image_group(&n).unwrap();
    assert_eq!((group.id, group.opacity, group.name.as_deref(), group.locked), (n.id, 0.5, Some("Label"), true));
    assert_eq!(group.appearance.effects, effects()[3..].to_vec());
    assert!(group.appearance.items.is_empty());
    let [placed] = &group.children().unwrap()[..] else { panic!("one member") };
    assert_eq!((placed.id, placed.opacity, placed.name.as_deref(), placed.locked), (n.id, 1.0, None, false));
    // The Transform effect with Transform Objects off scales the strokes of the art.
    assert_eq!(placed.appearance.effects, effects()[..3].to_vec());
    assert_eq!(placed.appearance.items, n.appearance.items);
    // The member's image moves by itself, and a group is not split again.
    assert_eq!(crate::rasterize_stage(placed), Some(vec![1]));
    assert!(crate::placed_image_group(&group).is_none());

    n.appearance.effects.insert(0, fx(crate::CROP_MARKS, json!({})));
    assert!(crate::placed_image_group(&n).is_none(), "Crop Marks");
    let mut n = square(7, effects());
    let NodeKind::Path { guide, .. } = &mut n.kind else { panic!("a path") };
    *guide = true;
    assert!(crate::placed_image_group(&n).is_none(), "a guide");
}

#[test]
fn a_blur_on_an_unpainted_type_frame_keeps_the_text_image_placed() {
    let mut n = type_node(7, vec![fx(crate::RASTERIZE, json!({})), transform(json!({"rotate": 30})), shadow(5.0, 5.0, 2.0)]);
    let NodeKind::Text(t) = &mut n.kind else { panic!("type") };
    t.kind = vectorcraft_doc::TextKind::Area { frame: shapes::rectangle(Rect::new(0.0, 0.0, 300.0, 100.0)) };
    let blur = fx("blur.gaussian", json!({"radius": 5}));
    t.type_path_paint = Some(Box::new(Appearance { effects: vec![blur.clone()], ..Default::default() }));

    let group = crate::placed_image_group(&n).expect("the unpainted frame keeps the text image placed");
    let [placed] = group.children().unwrap().as_slice() else { panic!("one image") };
    assert_eq!(crate::rasterize_stage(placed), Some(vec![1]));

    let NodeKind::Text(t) = &mut n.kind else { panic!("area type") };
    let mut frame = Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0);
    frame.effects.push(blur);
    t.type_path_paint = Some(Box::new(frame));
    assert!(crate::placed_image_group(&n).is_none(), "the painted frame draws separately");
}

/// A Transform effect with Transform Objects off, listed after a shadow around a placed image, goes
/// into the group's member without the shadow and keeps the reference point the shadow gives it: that
/// of the shadow before the image is scaled, as the member's art is not scaled yet. So it does for
/// the art in an image that is placed inside another one.
#[test]
fn a_transform_of_the_art_after_a_shadow_keeps_its_reference_point_in_the_group() {
    let rasterize = || fx(crate::RASTERIZE, json!({}));
    let moved = || transform(json!({"moveH": 30}));
    let doubled = || transform(json!({"scaleH": 200, "scaleV": 200}));
    let shadow = || shadow(10.0, 0.0, 0.0);
    let patterns = transform(json!({"objects": false, "patterns": true, "scaleH": 200, "scaleV": 200}));
    let nested = vec![rasterize(), moved(), shadow(), rasterize(), doubled(), shadow()];
    let nested_twice = vec![rasterize(), doubled(), shadow(), rasterize(), doubled(), shadow()];
    // How far the shadows reach past the art to the right: on the page, 10 pt from each one and
    // twice as much where the image is scaled after it.
    for (before, levels, room) in
        [(vec![rasterize(), moved(), shadow()], 1, 10.0), (vec![rasterize(), doubled(), shadow()], 1, 5.0), (nested, 2, 15.0), (nested_twice, 2, 7.5)]
    {
        let mut n = square(7, [before.clone(), vec![patterns.clone()]].concat());
        for level in 1..=levels {
            let group = crate::placed_image_group(&n).unwrap();
            assert!(group.appearance.effects.iter().all(|e| e.id != "distort.transform"), "{before:?}");
            n = (*group.children().unwrap()[0]).clone();
            if level < levels {
                let at = crate::rasterize_stage(&n).unwrap();
                n = crate::staged(&n, &at);
            }
        }
        let list = &n.appearance.effects;
        let last = list.last().unwrap();
        assert_eq!(last.params["patterns"], true, "{before:?}");
        let b = Rect::new(10.0, 10.0, 30.0, 40.0);
        let reference = crate::raster::reference_box(b, &crate::raster::geometry_params(list, last, None, 7), 7, Affine::IDENTITY);
        assert!(rects_near(&[reference], &[Rect::new(10.0, 10.0, 30.0 + room, 40.0)]), "{before:?}: {reference:?}");
    }
}

/// The canvas draws the last 16 Rasterize effects of an object. One on white listed before them gives
/// no box to clip to, and its room around the art is not counted for a later one on white.
#[test]
fn an_image_on_white_that_is_not_drawn_has_no_outline() {
    let raster = |background: &str, room: u32| {
        fx(crate::RASTERIZE, json!({"background": background, "addAround": room, "useDocumentResolution": false, "resolution": 72}))
    };
    let b = Rect::new(10.0, 10.0, 30.0, 40.0);
    let outline = |effects: &[Effect]| crate::white_image_outline(effects, Some(b), 72.0, 7).map(|(path, _)| path.bounding_box());
    let clear = |n: usize| vec![raster("transparent", 0); n];
    let first_drawn = outline(&[vec![raster("white", 20)], clear(15)].concat()).unwrap();
    assert!(first_drawn.x0 <= b.x0 - 20.0 && first_drawn.x1 >= b.x1 + 20.0, "{first_drawn:?}");
    assert_eq!(outline(&[vec![raster("white", 20)], clear(16)].concat()), None);
    let last = outline(&[vec![raster("white", 20)], clear(15), vec![raster("white", 0)]].concat()).unwrap();
    assert!(last.x0 > b.x0 - 10.0 && last.x1 < b.x1 + 10.0, "{last:?}");
}

/// Raster effects after a Transform effect with Random on paint around the image too, which moves by
/// the shares of the object's id in the group around it.
#[test]
fn raster_effects_after_a_random_transform_paint_around_the_image_it_moves() {
    let staged = shapes::rectangle(Rect::new(10.0, 10.0, 30.0, 40.0));
    let effects = || {
        let random = transform(json!({"scaleH": 300, "rotate": 120, "moveH": 40, "random": true}));
        vec![fx(crate::RASTERIZE, json!({})), random, shadow(5.0, 5.0, 2.0)]
    };
    let maps = [3, 4].map(|id| {
        let group = crate::placed_image_group(&square(id, effects())).unwrap();
        assert_eq!(group.appearance.effects, effects()[2..].to_vec());
        let [placed] = &group.children().unwrap()[..] else { panic!("one member") };
        let (fx, seed) = (&placed.appearance.effects, placed.id.0);
        assert_eq!((fx.clone(), seed), (effects()[..2].to_vec(), id));
        let at = crate::rasterize_stage(placed).unwrap();
        let maps = crate::stage_maps(placed, &at, &|_| made(&staged)).unwrap();
        // The image moves as the geometry pass moves the art of the same object.
        let ctx = GeomContext { seed: id, ..GeomContext::default() };
        let made = crate::apply_geometry_with(&effects()[1..2], &staged, staged.bounds().unwrap(), &ctx);
        let to = maps[0] * staged.subpaths[0].anchors[0].p;
        assert_eq!(maps.len(), 1);
        assert!((made.subpaths[0].anchors[0].p - to).hypot() < 1e-6, "object {id}: {to:?}");
        maps[0]
    });
    assert!(!same_map(maps[0], maps[1]), "each object takes its own shares");
}

/// The map that moves the image is each Transform effect's map about its reference point on the
/// bounds of the geometry it takes, in order.
#[test]
fn the_image_moves_by_each_transform_about_the_art_it_takes() {
    let staged = shapes::rectangle(Rect::new(10.0, 10.0, 30.0, 30.0));
    let effects = [fx(crate::RASTERIZE, json!({})), transform(json!({"scaleH": 200, "scaleV": 200})), transform(json!({"moveH": 5}))];
    let maps = super::places_of(&effects, &[1, 2], &|_| made(&staged), 1).unwrap();
    assert_eq!(maps.len(), 1);
    // Twice the size about the center (20, 20), then 5 pt to the right.
    let want = Affine::translate((5.0, 0.0)) * Affine::translate((20.0, 20.0)) * Affine::scale(2.0) * Affine::translate((-20.0, -20.0));
    assert!(same_map(maps[0], want), "{maps:?}");
    // The second Transform effect turns about the center of what the first one made.
    let effects = [fx(crate::RASTERIZE, json!({})), transform(json!({"moveH": 100})), transform(json!({"rotate": 90}))];
    let maps = super::places_of(&effects, &[1, 2], &|_| made(&staged), 1).unwrap();
    let c = maps[0] * Point::new(20.0, 20.0);
    assert!((c.x - 120.0).abs() < 1e-9 && (c.y - 20.0).abs() < 1e-9, "{c:?}");
    assert_eq!(super::places_of(&effects, &[1, 2], &|_| made(&PathData::default()), 1), None);
}

/// Is `a` `b`, each coefficient within 1e-9?
fn same_map(a: Affine, b: Affine) -> bool {
    a.as_coeffs().iter().zip(b.as_coeffs()).all(|(a, b)| (a - b).abs() < 1e-9)
}

/// Are `maps` `want`, in order?
fn same_maps(maps: &[Affine], want: &[Affine]) -> bool {
    maps.len() == want.len() && maps.iter().zip(want).all(|(m, w)| same_map(*m, *w))
}

/// A Transform effect with copies places the image once for the original and once for each copy,
/// copy `k` through its map `k` times about the art before it, the last copy lowest and the
/// original on top. A Transform effect after it moves every placement, about the bounds of all the
/// copies.
#[test]
fn each_copy_carries_the_image() {
    let staged = shapes::rectangle(Rect::new(10.0, 10.0, 30.0, 30.0));
    let rasterize = fx(crate::RASTERIZE, json!({}));
    let effects = [rasterize.clone(), transform(json!({"moveH": 100, "copies": 2}))];
    let maps = super::places_of(&effects, &[1], &|_| made(&staged), 1).unwrap();
    let want = [Affine::translate((200.0, 0.0)), Affine::translate((100.0, 0.0)), Affine::IDENTITY];
    assert!(same_maps(&maps, &want), "{maps:?}");
    // Turned 90° about the center (20, 20) each time: copy 2 turns 180°.
    let effects = [rasterize.clone(), transform(json!({"rotate": 90, "copies": 2}))];
    let maps = super::places_of(&effects, &[1], &|_| made(&staged), 1).unwrap();
    let turn = |deg: f64| Affine::translate((20.0, 20.0)) * Affine::rotate(-deg.to_radians()) * Affine::translate((-20.0, -20.0));
    let want = [turn(180.0), turn(90.0), Affine::IDENTITY];
    assert!(same_maps(&maps, &want), "{maps:?}");
    // A scale after the copies doubles every placement about the center of all three, (120, 20).
    let effects = [rasterize.clone(), transform(json!({"moveH": 100, "copies": 2})), transform(json!({"scaleH": 200, "scaleV": 200}))];
    let maps = super::places_of(&effects, &[1, 2], &|_| made(&staged), 1).unwrap();
    let scale = Affine::translate((120.0, 20.0)) * Affine::scale(2.0) * Affine::translate((-120.0, -20.0));
    let want = [scale * Affine::translate((200.0, 0.0)), scale * Affine::translate((100.0, 0.0)), scale];
    assert!(same_maps(&maps, &want), "{maps:?}");
    // A move before the copies moves the art they copy.
    let effects = [rasterize.clone(), transform(json!({"moveV": 5})), transform(json!({"moveH": 100, "copies": 1}))];
    let maps = super::places_of(&effects, &[1, 2], &|_| made(&staged), 1).unwrap();
    let want = [Affine::translate((100.0, 5.0)), Affine::translate((0.0, 5.0))];
    assert!(same_maps(&maps, &want), "{maps:?}");
    // Copies stop where the geometry pass stops them: none past its reach of 1e9 pt.
    let effects = [rasterize, transform(json!({"moveH": 1.0e7, "copies": 1000}))];
    let maps = super::places_of(&effects, &[1], &|_| made(&staged), 1).unwrap();
    assert_eq!(maps.len(), 100, "{}", maps.len());
}

/// A second Transform effect with copies repeats every place the first one made, about the bounds
/// of all of them: its last copy of the last copy is lowest and the original is on top.
#[test]
fn copies_of_copies_carry_the_image() {
    let staged = shapes::rectangle(Rect::new(10.0, 10.0, 30.0, 30.0));
    let rasterize = fx(crate::RASTERIZE, json!({}));
    let effects = [rasterize.clone(), transform(json!({"moveH": 100, "copies": 2})), transform(json!({"moveV": 50, "copies": 1}))];
    let maps = super::places_of(&effects, &[1, 2], &|_| made(&staged), 1).unwrap();
    let want = [(200.0, 50.0), (100.0, 50.0), (0.0, 50.0), (200.0, 0.0), (100.0, 0.0), (0.0, 0.0)].map(Affine::translate);
    assert!(same_maps(&maps, &want), "{maps:?}");
    // The two copies span 10..130 pt, so the second effect turns both about (70, 20).
    let effects = [rasterize, transform(json!({"moveH": 100, "copies": 1})), transform(json!({"rotate": 90, "copies": 1}))];
    let maps = super::places_of(&effects, &[1, 2], &|_| made(&staged), 1).unwrap();
    let turn = Affine::translate((70.0, 20.0)) * Affine::rotate(-90f64.to_radians()) * Affine::translate((-70.0, -20.0));
    let moved = Affine::translate((100.0, 0.0));
    assert!(same_maps(&maps, &[turn * moved, turn, moved, Affine::IDENTITY]), "{maps:?}");
}

/// A Transform effect copies the image as often as it asks to, however many anchors the art has: the
/// copies of an image are not copies of the art. A Transform effect after them takes its reference
/// point from all the places, also when they are inside the image of a later Rasterize effect. The
/// copies still stop at the reach of 1e9 pt.
#[test]
fn images_of_art_with_many_anchors_are_placed_as_often_as_asked() {
    // A square over 10..30 pt with many anchors along its left side.
    let side = (0..3000).map(|i| Point::new(10.0, 10.0 + 20.0 * f64::from(i) / 2999.0));
    let corners = [Point::new(30.0, 30.0), Point::new(30.0, 10.0)];
    let staged = PathData::single(SubPath::polyline(&side.chain(corners).collect::<Vec<_>>(), true));
    let geometry = |fx: &[Effect]| apply_geometry_carrying(fx, &staged, staged.bounds().unwrap(), &GeomContext::default());
    let rasterize = || fx(crate::RASTERIZE, json!({}));
    let copies = || transform(json!({"moveH": 1, "copies": 1000}));
    let grow = || transform(json!({"scaleH": 200, "scaleV": 200}));
    assert!(staged.anchor_count() * 1001 > crate::distort::MAX_COPY_ANCHORS);

    let maps = super::places_of(&[rasterize(), copies()], &[1], &geometry, 1).unwrap();
    assert_eq!(maps.len(), 1001);
    assert!(same_map(maps[0], Affine::translate((1000.0, 0.0))) && same_map(maps[1000], Affine::IDENTITY), "{:?}", maps[0]);
    // The places cover 10..1030 pt, so the art grows about (520, 20).
    let grown = Affine::translate((520.0, 20.0)) * Affine::scale(2.0) * Affine::translate((-520.0, -20.0));
    let maps = super::places_of(&[rasterize(), copies(), grow()], &[1, 2], &geometry, 1).unwrap();
    assert_eq!(maps.len(), 1001);
    assert!(same_map(maps[1000], grown), "{:?}", maps[1000]);
    let nested = [rasterize(), copies(), rasterize(), grow()];
    assert_eq!(super::stage_of(&nested, 1), Some(vec![3]));
    let maps = super::places_of(&nested, &[3], &geometry, 1).unwrap();
    assert!(same_maps(&maps, &[grown]), "{maps:?}");

    let far = transform(json!({"moveH": 1.0e7, "copies": 1000}));
    let evaluated = crate::try_whole_effects(|| {
        let maps = super::places_of(&[rasterize(), far], &[1], &geometry, 1).unwrap();
        assert_eq!(maps.len(), 100);
    });
    assert_eq!(evaluated, Err(crate::IncompleteEffect));
    assert!(crate::try_whole_effects(|| super::places_of(&nested, &[3], &geometry, 1)).is_ok());
}

/// In art that a placement turned, a Transform effect after many places of an image keeps the
/// reference point it has in the file: a corner of the box of all the places, not of the box around
/// the turned ones.
#[test]
fn a_reference_point_stays_for_the_many_places_of_a_turned_image() {
    let side = (0..3000).map(|i| Point::new(10.0, 10.0 + 20.0 * f64::from(i) / 2999.0));
    let corners = [Point::new(30.0, 30.0), Point::new(30.0, 10.0)];
    let turn = Affine::rotate(0.5);
    let staged = PathData::single(SubPath::polyline(&side.chain(corners).collect::<Vec<_>>(), true)).transformed(turn);
    let geometry = |fx: &[Effect]| apply_geometry_carrying(fx, &staged, staged.bounds().unwrap(), &GeomContext::default());
    let [a, b, c, d, ..] = turn.as_coeffs();
    let map = [a, b, c, d];
    let copies = transform(json!({"moveH": 1, "copies": 1000, "moveMap": map}));
    let grow = transform(json!({"scaleH": 200, "scaleV": 200, "reference": 0, "referenceMap": map}));
    assert!(staged.anchor_count() * 1001 > crate::distort::MAX_COPY_ANCHORS);

    let maps = super::places_of(&[fx(crate::RASTERIZE, json!({})), copies, grow], &[1, 2], &geometry, 1).unwrap();
    assert_eq!(maps.len(), 1001);
    let corner = (turn * Point::new(10.0, 10.0)).to_vec2();
    let grown = Affine::translate(corner) * Affine::scale(2.0) * Affine::translate(-corner);
    assert!(same_map(maps[1000], grown), "{:?}, expected {grown:?}", maps[1000]);
}

/// Art too complex to resolve into one area for all its places is covered by its subpaths in each
/// place, all one way round, and a subpath that is too complex on its own by its box. So is art whose
/// area can't be verified. Nothing that is painted is left out.
#[test]
fn the_outline_of_placed_art_too_complex_to_resolve_covers_all_of_it() {
    let places = [Affine::IDENTITY, Affine::translate((0.5, 0.0))];
    // 1,500 bars across and 1,500 down that run the other way: 9,000,000 pairs of long edges cross.
    let mut bars = PathData::default();
    for i in 0..1500 {
        let at = 2.0 * f64::from(i);
        bars.subpaths.extend(shapes::rectangle(Rect::new(0.0, at, 3000.0, at + 1.0)).subpaths);
        let mut down = shapes::rectangle(Rect::new(at, 0.0, at + 1.0, 3000.0));
        down.reverse();
        bars.subpaths.extend(down.subpaths);
    }
    assert!(craft_pathops::try_unite_all(&[(&bars, FillRule::NonZero)]).is_err());
    let (outline, rule) = crate::placed_outline(&(bars.to_bezpath(), FillRule::NonZero), &places);
    assert_eq!(rule, FillRule::NonZero);
    // A bar down in both places, where a bar across crosses it, and between the bars.
    let wound = [(2.75, 1.5), (2.75, 2.5), (1.75, 1.5)].map(|p| outline.winding(Point::from(p)).abs());
    assert_eq!(wound, [2, 4, 0]);

    // One zigzag of 4,001 points whose sides nearly all cross.
    let points: Vec<_> = (0..4001).map(|i| Point::new(if i % 2 == 0 { 0.0 } else { 1000.0 }, f64::from(i * 1237 % 4001))).collect();
    let zigzag = PathData::single(SubPath::polyline(&points, true));
    assert!(craft_pathops::try_unite_all(&[(&zigzag, FillRule::NonZero)]).is_err());
    let (outline, rule) = crate::placed_outline(&(zigzag.to_bezpath(), FillRule::EvenOdd), &places);
    assert_eq!(rule, FillRule::NonZero);
    assert_eq!(PathData::from_bezpath(&outline).anchor_count(), 2 * 4);
    assert_eq!(outline.bounding_box(), Rect::new(0.0, 0.0, 1000.5, 4000.0));
    // An even-odd grid of 200 bars has tens of thousands of corners where they cross. 101 places of
    // those would pass 2,000,000 anchors, so each place is covered by its bars and none is left out.
    let mut grid = PathData::default();
    for i in 0..100 {
        let at = 2.0 * f64::from(i);
        grid.subpaths.extend(shapes::rectangle(Rect::new(0.0, at, 200.0, at + 1.0)).subpaths);
        grid.subpaths.extend(shapes::rectangle(Rect::new(at, 0.0, at + 1.0, 200.0)).subpaths);
    }
    let many: Vec<_> = (0..=100).rev().map(|k| Affine::translate((f64::from(k), 0.0))).collect();
    let (outline, _) = crate::placed_outline(&(grid.to_bezpath(), FillRule::EvenOdd), &many);
    assert_eq!(PathData::from_bezpath(&outline).subpaths.len(), 200 * 101);
    assert!(crate::try_whole_effects(|| crate::placed_outline(&(grid.to_bezpath(), FillRule::EvenOdd), &many)).is_err());
    // The area of art that winds more than eight times around a point can't be verified: ten squares,
    // each inside the one before it, are followed one by one, where eight are followed as one area.
    for (squares, followed) in [(8, 1), (10, 10)] {
        let mut nested = PathData::default();
        for i in 0..squares {
            nested.subpaths.extend(shapes::rectangle(Rect::new(0.0, 0.0, 100.0, 100.0).inset(-f64::from(i))).subpaths);
        }
        let art = (nested.to_bezpath(), FillRule::NonZero);
        let (outline, rule) = crate::placed_outline(&art, &places);
        assert_eq!((PathData::from_bezpath(&outline).subpaths.len(), rule), (2 * followed, FillRule::NonZero), "{squares} squares");
        assert_eq!(crate::try_whole_effects(|| crate::placed_outline(&art, &places)).is_err(), followed > 1, "{squares} squares");
    }
    // One place, and places clear of each other, keep the outline and its rule.
    let apart = [Affine::IDENTITY, Affine::translate((2000.0, 0.0))];
    for places in [&places[..1], &apart] {
        let (outline, rule) = crate::placed_outline(&(zigzag.to_bezpath(), FillRule::EvenOdd), places);
        assert_eq!((PathData::from_bezpath(&outline).anchor_count(), rule), (4001 * places.len(), FillRule::EvenOdd));
    }
}

/// The outline that raster effects clip to holds the same places as the one bounds are measured on,
/// also when the area of the art has fewer anchors than the art.
#[test]
fn the_outline_of_placed_art_is_where_it_is_measured() {
    // A square with 249 small ones inside it, apart from each other: 1,000 anchors, and 4 around their area.
    let mut squares = shapes::rectangle(Rect::new(0.0, 0.0, 1000.0, 1000.0));
    for i in 0..249 {
        let at = Point::new(50.0 + 60.0 * f64::from(i % 16), 50.0 + 60.0 * f64::from(i / 16));
        squares.subpaths.extend(shapes::rectangle(Rect::from_origin_size(at, (20.0, 20.0))).subpaths);
    }
    let art = squares.to_bezpath();
    let maps: Vec<_> = (0..4000).map(|k| Affine::translate((f64::from(k), 0.0))).collect();
    let measured = crate::outline_in_places(&art, &maps).bounding_box();
    let (outline, rule) = crate::placed_outline(&(art, FillRule::NonZero), &maps);
    assert_eq!(rule, FillRule::NonZero);
    // The top 2,000 places make 2,000,000 anchors.
    assert_eq!(PathData::from_bezpath(&outline).subpaths.len(), 2000);
    let drawn = outline.bounding_box();
    assert!((measured.x0 - 2000.0).abs() < 1e-4 && (drawn.x0 - 2000.0).abs() < 1e-4, "{measured:?} {drawn:?}");
    assert!((measured.x1 - 4999.0).abs() < 1e-4 && (drawn.x1 - 4999.0).abs() < 1e-4, "{measured:?} {drawn:?}");
}

/// An SVG filter keeps its options: it paints in its own user space.
#[test]
fn an_svg_filter_before_a_transform_keeps_its_options() {
    let filter = fx(crate::SVG_FILTER, json!({"origin": [10, 10]}));
    let effects = [filter.clone(), transform(json!({"scaleH": 200, "scaleV": 200, "rotate": 90}))];
    assert_eq!(crate::raster::followed(&effects, Some(1))[0], filter);
    assert_eq!(crate::raster::without_geometry(&effects, 1), vec![filter]);
}

/// The offset of every Drop Shadow drawn on `n` and the nodes under it, from the object's effects
/// and from each fill's and stroke's.
fn shadows_in(n: &Node) -> Vec<(f64, f64)> {
    let mut out = vec![];
    n.walk(&mut |m| {
        let lists = std::iter::once(&m.appearance.effects).chain(m.appearance.items.iter().map(|i| i.effects()));
        for list in lists {
            for r in crate::raster_effects_of(list, m.id.0) {
                if let RasterFx::DropShadow { dx, dy, .. } = r {
                    out.push((dx, dy));
                }
            }
        }
    });
    out
}

fn near(a: &[(f64, f64)], b: &[(f64, f64)]) -> bool {
    a.len() == b.len() && a.iter().zip(b).all(|(p, q)| (p.0 - q.0).abs() < 1e-9 && (p.1 - q.1).abs() < 1e-9)
}

/// A square whose fill carries `effects` of its own.
fn fill_square(id: u64, effects: Vec<Effect>) -> Node {
    let mut n = square(id, vec![]);
    if let Some(item) = n.appearance.items.first_mut() {
        *item.effects_mut() = effects;
    }
    n
}

/// A fill's own Transform effect transforms the fill's raster effects before it: drawn as they are
/// (no options), drawn through the art the Transform Patterns or Scale Strokes & Effects option
/// makes, expanded and baked. Scale Strokes & Effects does not scale a shadow that follows the
/// Transform effect a second time.
#[test]
fn a_fills_shadow_follows_the_fills_own_transform() {
    let cases = [
        (json!({"rotate": 90}), (0.0, -10.0)),
        (json!({"rotate": 90, "strokes": true}), (0.0, -10.0)),
        (json!({"scaleH": 200, "scaleV": 200, "strokes": true}), (20.0, 0.0)),
        (json!({"scaleH": 200, "scaleV": 200, "patterns": true}), (20.0, 0.0)),
        (json!({"reflectX": true, "patterns": true}), (-10.0, 0.0)),
    ];
    for (params, want) in cases {
        let n = fill_square(11, vec![shadow(10.0, 0.0, 0.0), transform(params.clone())]);
        // Drawn and expanded through its art when an option makes some.
        if crate::has_transform_art(&n) {
            let art = crate::reshape(None, &n, None).unwrap();
            assert!(near(&shadows_in(&art), &[want]), "{params}: drawn {:?}", shadows_in(&art));
            let expanded = expand_outlined(None, &n, None).unwrap();
            assert!(near(&shadows_in(&expanded), &[want]), "{params}: expanded {:?}", shadows_in(&expanded));
        } else {
            assert!(near(&shadows_in(&n), &[want]), "{params}: drawn {:?}", shadows_in(&n));
        }
        let mut d = Document::new(800.0, 800.0);
        let layer = d.layers[0].id;
        d.raise_next_id(10_000);
        d.insert(Some(layer), 0, n).unwrap();
        let baked = bake_document(&d).unwrap();
        let b = baked.node(NodeId(11)).unwrap();
        assert!(near(&shadows_in(b), &[want]), "{params}: baked {:?}", shadows_in(b));
    }
}

/// A Transform effect after a fill's own Transform effect with Scale Strokes & Effects on turns the
/// shadow between them, which the first one leaves as it is; a shadow before a Transform effect with
/// Random on takes that effect's shares and then turns with the one after it.
#[test]
fn a_fills_later_transform_turns_the_shadow_after_its_first() {
    let n = fill_square(
        12,
        vec![transform(json!({"scaleH": 200, "scaleV": 200, "strokes": true})), shadow(10.0, 0.0, 0.0), transform(json!({"rotate": 90}))],
    );
    let art = crate::reshape(None, &n, None).unwrap();
    assert!(near(&shadows_in(&art), &[(0.0, -10.0)]), "{:?}", shadows_in(&art));
    let params = json!({"scaleH": 200, "scaleV": 200, "random": true, "strokes": true});
    let random = fill_square(13, vec![shadow(10.0, 0.0, 0.0), transform(params.clone()), transform(json!({"rotate": 90}))]);
    let art = crate::reshape(None, &random, None).unwrap();
    let to = Affine::rotate(-90f64.to_radians()) * moved_by(&params, 13) * Point::new(10.0, 0.0);
    assert!(near(&shadows_in(&art), &[(to.x, to.y)]), "{:?}, not {to:?}", shadows_in(&art));
}

/// A fill's own Transform effect with Transform Patterns or Scale Strokes & Effects on leaves the
/// fill's raster effects after it as they are: they paint around the transformed art, its copies
/// included. With Transform Objects off it leaves the raster effects before it as they are too.
/// Drawn, expanded and baked alike.
#[test]
fn a_fills_own_transform_leaves_the_shadow_after_it() {
    let cases = [
        vec![transform(json!({"scaleH": 200, "scaleV": 200, "strokes": true})), shadow(10.0, 0.0, 0.0)],
        vec![transform(json!({"scaleH": 200, "scaleV": 200, "patterns": true, "strokes": true})), shadow(10.0, 0.0, 0.0)],
        vec![transform(json!({"scaleH": 200, "scaleV": 200, "moveH": 120, "copies": 1, "strokes": true})), shadow(10.0, 0.0, 0.0)],
        vec![transform(json!({"scaleH": 200, "scaleV": 200, "objects": false, "strokes": true})), shadow(10.0, 0.0, 0.0)],
        vec![shadow(10.0, 0.0, 0.0), transform(json!({"scaleH": 200, "scaleV": 200, "objects": false, "strokes": true}))],
        // A later Transform effect with an option leaves the shadow after it as well.
        vec![
            transform(json!({"scaleH": 200, "scaleV": 200, "patterns": true})),
            transform(json!({"scaleH": 150, "scaleV": 150, "strokes": true})),
            shadow(10.0, 0.0, 0.0),
        ],
    ];
    for effects in cases {
        let n = fill_square(18, effects.clone());
        let art = crate::reshape(None, &n, None).unwrap();
        let drawn = shadows_in(&art);
        assert!(!drawn.is_empty() && near(&drawn, &vec![(10.0, 0.0); drawn.len()]), "{effects:?}: drawn {drawn:?}");
        let expanded = shadows_in(&expand_outlined(None, &n, None).unwrap());
        assert!(!expanded.is_empty() && near(&expanded, &vec![(10.0, 0.0); expanded.len()]), "{effects:?}: expanded {expanded:?}");
        let mut d = Document::new(800.0, 800.0);
        let layer = d.layers[0].id;
        d.raise_next_id(10_000);
        d.insert(Some(layer), 0, n).unwrap();
        let baked = bake_document(&d).unwrap();
        let b = shadows_in(baked.node(NodeId(18)).unwrap());
        assert!(!b.is_empty() && near(&b, &vec![(10.0, 0.0); b.len()]), "{effects:?}: baked {b:?}");
    }
}

/// A geometry effect after a fill's own Transform effect with Scale Strokes & Effects on reshapes
/// the transformed art by its own distance, as it does after an object's Transform effect.
#[test]
fn a_fills_own_transform_leaves_the_offset_after_it() {
    let offset = fx("path.offsetPath", json!({"offset": 5}));
    let scaled = transform(json!({"scaleH": 200, "scaleV": 200, "strokes": true}));
    let n = fill_square(19, vec![scaled.clone(), offset.clone()]);
    let on_fill = crate::reshape(None, &n, None).unwrap();
    let on_object = crate::reshape(None, &square(20, vec![scaled, offset]), None).unwrap();
    let (fill, object) = (on_fill.geometric_bounds().unwrap(), on_object.geometric_bounds().unwrap());
    // The 50 pt square scaled to 100 pt about its center, then offset by 5 pt on each side.
    assert!((fill.width() - 110.0).abs() < 1e-6 && (fill.height() - 110.0).abs() < 1e-6, "{fill:?}");
    assert!((fill.width() - object.width()).abs() < 1e-6 && (fill.x0 - object.x0).abs() < 1e-6, "{fill:?} {object:?}");
    let expanded = expand_outlined(None, &n, None).unwrap().geometric_bounds().unwrap();
    assert!((expanded.width() - 110.0).abs() < 1e-6 && (expanded.x0 - fill.x0).abs() < 1e-6, "expanded {expanded:?}");
}

/// The SVG filters on `n` and the nodes under it, from the object's effects and from each fill's
/// and stroke's.
fn filters_in(n: &Node) -> Vec<Effect> {
    let mut out = vec![];
    n.walk(&mut |m| {
        let lists = std::iter::once(&m.appearance.effects).chain(m.appearance.items.iter().map(|i| i.effects()));
        out.extend(lists.flatten().filter(|e| e.id == crate::SVG_FILTER).cloned());
    });
    out
}

/// An SVG filter after a fill's own Transform effect with Scale Strokes & Effects on keeps its
/// scale and the origin of its user space, as it does after the same Transform effect without
/// options and after an object's own Transform effect.
#[test]
fn a_fills_own_transform_leaves_the_svg_filter_after_it() {
    let filter = fx(crate::SVG_FILTER, json!({"scale": 1.0, "origin": [10.0, 10.0]}));
    for params in [
        json!({"scaleH": 200, "scaleV": 200, "moveH": 100, "strokes": true}),
        json!({"scaleH": 200, "scaleV": 200, "moveH": 100, "patterns": true}),
        json!({"scaleH": 200, "scaleV": 200, "moveH": 100, "copies": 1, "strokes": true}),
        json!({"scaleH": 200, "scaleV": 200, "objects": false, "strokes": true}),
    ] {
        let art = crate::reshape(None, &fill_square(21, vec![transform(params.clone()), filter.clone()]), None).unwrap();
        let drawn = filters_in(&art);
        assert!(!drawn.is_empty() && drawn.iter().all(|e| *e == filter), "{params}: {drawn:?}");
    }
    let object = square(22, vec![transform(json!({"scaleH": 200, "scaleV": 200, "moveH": 100, "strokes": true})), filter.clone()]);
    let art = crate::reshape(None, &object, None).unwrap();
    assert!(!filters_in(&art).is_empty() && filters_in(&art).iter().all(|e| *e == filter), "{:?}", filters_in(&art));
}

/// The 3D effects keep the shadow before a Transform effect that shapes the art they project, the
/// object's and its fill's 3D effect alike.
#[test]
fn a_shadow_before_a_transform_follows_it_into_3d_art() {
    let before = vec![shadow(10.0, 0.0, 0.0), transform(json!({"scaleH": 200, "scaleV": 200}))];
    for three_d in [crate::EXTRUDE, crate::REVOLVE] {
        let art = |n: &Node| if three_d == crate::EXTRUDE { crate::solid_art(n) } else { crate::revolve_art(n) };
        let mut on_object = before.clone();
        on_object.push(fx(three_d, json!({})));
        let projected = art(&square(14, on_object)).unwrap();
        assert!(near(&shadows_in(&projected), &[(20.0, 0.0)]), "{three_d} on the object: {:?}", shadows_in(&projected));
        let mut on_fill = square(15, before.clone());
        if let Some(item) = on_fill.appearance.items.first_mut() {
            *item.effects_mut() = vec![fx(three_d, json!({}))];
        }
        let projected = art(&on_fill).unwrap();
        assert!(near(&shadows_in(&projected), &[(20.0, 0.0)]), "{three_d} on the fill: {:?}", shadows_in(&projected));
    }
}

/// An object's Transform effect transforms the raster effects of its fills when only a fill has a
/// 3D effect: the shadow after that fill's 3D effect and another fill's shadow, as it does without
/// the 3D effect.
#[test]
fn an_objects_transform_moves_its_fills_shadows_beside_a_fills_3d_effect() {
    for three_d in [crate::EXTRUDE, crate::REVOLVE] {
        let art = |n: &Node| if three_d == crate::EXTRUDE { crate::solid_art(n) } else { crate::revolve_art(n) };
        let mut n = fill_square(18, vec![fx(three_d, json!({})), shadow(10.0, 10.0, 0.0)]);
        let mut other = n.appearance.items[0].clone();
        *other.effects_mut() = vec![shadow(10.0, 10.0, 0.0)];
        n.appearance.items.push(other);
        n.appearance.effects = vec![transform(json!({"scaleH": 200, "scaleV": 100}))];
        let drawn = shadows_in(&art(&n).unwrap());
        assert!(drawn.len() > 1 && near(&drawn, &vec![(20.0, 10.0); drawn.len()]), "{three_d}: {drawn:?}");
    }
}

#[test]
fn glows_blurs_and_feathers_scale_with_the_transform_after_them() {
    let effects = [
        fx("stylize.outerGlow", json!({"blur": 5})),
        fx("stylize.innerGlow", json!({"blur": 5})),
        fx("stylize.feather", json!({"radius": 5})),
        fx("blur.gaussian", json!({"radius": 5})),
        transform(json!({"scaleH": 50, "scaleV": 50})),
    ];
    let sizes: Vec<f64> = raster_effects(&effects)
        .iter()
        .map(|r| match r {
            RasterFx::OuterGlow { blur, .. } | RasterFx::InnerGlow { blur, .. } => *blur,
            RasterFx::Feather { radius, .. } | RasterFx::GaussianBlur { radius, .. } => *radius,
            other => panic!("unexpected {other:?}"),
        })
        .collect();
    assert_eq!(sizes, vec![2.5; 4]);
    // How far the shadow paints past the object follows too.
    let shadowed = [shadow(10.0, 10.0, 0.0), transform(json!({"scaleH": 200, "scaleV": 200}))];
    assert_eq!(crate::outset(&shadowed, Rect::new(0.0, 0.0, 100.0, 100.0), 1), 20.0);
}

#[test]
fn pixel_filter_sizes_scale_with_the_transform_after_them() {
    let effects = [
        fx("artistic.coloredPencil", json!({"pencilWidth": 5})),
        fx("artistic.paintDaubs", json!({"brushSize": 10})),
        transform(json!({"scaleH": 200, "scaleV": 200})),
    ];
    let drawn = raster_effects(&effects);
    assert!(matches!(drawn.first(), Some(RasterFx::Pixel(crate::PixelFx::ColoredPencil { width, .. })) if (width - 10.0).abs() < 1e-9), "{drawn:?}");
    assert!(matches!(drawn.get(1), Some(RasterFx::Pixel(crate::PixelFx::PaintDaubs { size, .. })) if (size - 20.0).abs() < 1e-9), "{drawn:?}");
}

/// The light direction of the first pixel filter `effects` draw, if it has one.
fn drawn_light(effects: &[Effect]) -> Option<Light> {
    raster_effects(effects).into_iter().find_map(|r| match r {
        RasterFx::Pixel(
            PixelFx::Underpainting { light, .. }
            | PixelFx::RoughPastels { light, .. }
            | PixelFx::ConteCrayon { light, .. }
            | PixelFx::BasRelief { light, .. }
            | PixelFx::Plaster { light, .. }
            | PixelFx::Texturizer { light, .. },
        ) => Some(light),
        _ => None,
    })
}

/// The stroke direction of the first pixel filter `effects` draw, if it has one.
fn drawn_strokes(effects: &[Effect]) -> Option<StrokeDirection> {
    raster_effects(effects).into_iter().find_map(|r| match r {
        RasterFx::Pixel(PixelFx::SprayedStrokes { direction, .. } | PixelFx::GraphicPen { direction, .. }) => Some(direction),
        _ => None,
    })
}

/// The screen angles of the first Color Halftone `effects` draw.
fn drawn_screens(effects: &[Effect]) -> [f64; 4] {
    match raster_effects(effects).into_iter().next() {
        Some(RasterFx::Pixel(PixelFx::ColorHalftone { angles, .. })) => angles,
        other => panic!("expected a Color Halftone, got {other:?}"),
    }
}

/// A Bas Relief lit from `light`, then a Transform effect with `params`: the light it draws with.
fn relief_then(light: &str, params: Value) -> Option<Light> {
    drawn_light(&[fx("sketch.basRelief", json!({ "lightDirection": light })), transform(params)])
}

/// A light direction before a Transform effect turns and reflects with the art (y down on the
/// page), to the nearest of the eight directions, the clockwise one at a tie.
#[test]
fn bas_relief_light_follows_rotation_and_reflection() {
    assert_eq!(relief_then("top", json!({"rotate": 90})), Some(Light::Left));
    assert_eq!(relief_then("top", json!({"reflectY": true})), Some(Light::Bottom));
    assert_eq!(relief_then("top", json!({"reflectX": true})), Some(Light::Top));
    assert_eq!(relief_then("left", json!({"reflectX": true})), Some(Light::Right));
    // 22.5° clockwise lies halfway between Top and Top Right; 22.5° counterclockwise halfway
    // between Top and Top Left.
    assert_eq!(relief_then("top", json!({"rotate": -22.5})), Some(Light::TopRight));
    assert_eq!(relief_then("top", json!({"rotate": 22.5})), Some(Light::Top));
    assert_eq!(relief_then("top", json!({"rotate": 30})), Some(Light::TopLeft));
    // A turn of 90° counterclockwise, from each direction.
    for (from, to) in [
        ("bottom", Light::Right),
        ("bottomLeft", Light::BottomRight),
        ("left", Light::Bottom),
        ("topLeft", Light::BottomLeft),
        ("top", Light::Left),
        ("topRight", Light::TopLeft),
        ("right", Light::Top),
        ("bottomRight", Light::TopRight),
    ] {
        assert_eq!(relief_then(from, json!({"rotate": 90})), Some(to), "{from}");
    }
    // Every filter with a light direction, and the two whose default light is Bottom.
    for id in ["artistic.underpainting", "artistic.roughPastels", "sketch.conteCrayon", "sketch.basRelief", "sketch.plaster", "texture.texturizer"] {
        let effects = [fx(id, json!({"lightDirection": "top"})), transform(json!({"rotate": 90}))];
        assert_eq!(drawn_light(&effects), Some(Light::Left), "{id}");
    }
    for id in ["sketch.basRelief", "artistic.roughPastels"] {
        assert_eq!(drawn_light(&[fx(id, json!({})), transform(json!({"rotate": 90}))]), Some(Light::Right), "{id}");
    }
    // The Transform effects after the filter turn it together, with one rounding at the end.
    let twice = [fx("sketch.basRelief", json!({"lightDirection": "top"})), transform(json!({"rotate": -22.5})), transform(json!({"rotate": -22.5}))];
    assert_eq!(drawn_light(&twice), Some(Light::TopRight));
}

/// A stroke direction before a Transform effect turns and reflects with the art, to the nearest
/// of the four, a stroke and its reverse being the same, the clockwise one at a tie.
#[test]
fn stroke_axis_follows_transform() {
    let strokes = |id: &str, way: Option<&str>, params: Value| {
        let p = way.map_or(json!({}), |w| json!({ "strokeDirection": w }));
        drawn_strokes(&[fx(id, p), transform(params)])
    };
    let sprayed = "brushStrokes.sprayedStrokes";
    let pen = "sketch.graphicPen";
    assert_eq!(strokes(sprayed, Some("horizontal"), json!({"rotate": 90})), Some(StrokeDirection::Vertical));
    assert_eq!(strokes(sprayed, Some("vertical"), json!({"rotate": 90})), Some(StrokeDirection::Horizontal));
    assert_eq!(strokes(pen, Some("rightDiagonal"), json!({"rotate": 90})), Some(StrokeDirection::LeftDiagonal));
    assert_eq!(strokes(pen, Some("rightDiagonal"), json!({"reflectX": true})), Some(StrokeDirection::LeftDiagonal));
    assert_eq!(strokes(pen, Some("leftDiagonal"), json!({"reflectY": true})), Some(StrokeDirection::RightDiagonal));
    assert_eq!(strokes(pen, None, json!({"rotate": 90})), Some(StrokeDirection::LeftDiagonal));
    assert_eq!(strokes(sprayed, Some("horizontal"), json!({"rotate": -22.5})), Some(StrokeDirection::LeftDiagonal));
    assert_eq!(strokes(sprayed, Some("horizontal"), json!({"rotate": 22.5})), Some(StrokeDirection::Horizontal));
    assert_eq!(strokes(sprayed, Some("horizontal"), json!({"rotate": -44})), Some(StrokeDirection::LeftDiagonal));
    assert_eq!(strokes(sprayed, Some("horizontal"), json!({"rotate": 180})), Some(StrokeDirection::Horizontal));
}

fn near4(a: [f64; 4], b: [f64; 4]) -> bool {
    a.iter().zip(b).all(|(p, q)| (p - q).abs() < 1e-6)
}

/// Color Halftone's screen angles before a Transform effect turn and reflect with the art.
#[test]
fn halftone_channels_follow_rotation_and_reflection() {
    let screens = |p: Value, transforms: &[Value]| {
        let mut effects = vec![fx("pixelate.colorHalftone", p)];
        effects.extend(transforms.iter().cloned().map(transform));
        drawn_screens(&effects)
    };
    let defaults = screens(json!({}), &[json!({"rotate": 90})]);
    assert!(near4(defaults, [198.0, 252.0, 180.0, 135.0]), "{defaults:?}");
    let reflected = screens(json!({"channel1": 45, "channel2": 30, "channel3": 0, "channel4": 270}), &[json!({"reflectX": true})]);
    assert!(near4(reflected, [135.0, 150.0, 180.0, 270.0]), "{reflected:?}");
    let flipped = screens(json!({"channel1": 45, "channel2": 30, "channel3": 0, "channel4": 270}), &[json!({"reflectY": true})]);
    assert!(near4(flipped, [315.0, 330.0, 0.0, 90.0]), "{flipped:?}");
    // One Transform effect reflects, then turns; two apply in the order they are listed.
    let p = json!({"channel1": 10.5, "channel2": -30, "channel3": 0, "channel4": 359.25});
    let one = screens(p.clone(), &[json!({"rotate": 30, "reflectX": true})]);
    assert!(near4(one, [199.5, 240.0, 210.0, 210.75]), "{one:?}");
    let two = screens(p, &[json!({"rotate": 30}), json!({"reflectX": true})]);
    assert!(near4(two, [139.5, 180.0, 150.0, 150.75]), "{two:?}");
}

/// Only the visible Transform effects listed after a filter that move the art once turn its
/// direction; a hidden filter turns too, and a zero scale leaves it as it is.
#[test]
fn only_earlier_visible_single_map_effects_follow() {
    let relief = fx("sketch.basRelief", json!({"lightDirection": "top"}));
    assert_eq!(drawn_light(&[transform(json!({"rotate": 90})), relief.clone()]), Some(Light::Top));
    for params in [
        json!({"rotate": 90, "objects": false}),
        json!({"rotate": 90, "copies": 1}),
        json!({"rotate": 90, "copies": 1, "random": true}),
        json!({"scaleH": 0, "scaleV": 0}),
    ] {
        assert_eq!(drawn_light(&[relief.clone(), transform(params.clone())]), Some(Light::Top), "{params}");
    }
    // A share of the turn turns the light as much as a turn by that angle does.
    let params = json!({"rotate": 360, "random": true});
    let turns: Vec<_> = (1..9)
        .map(|id| {
            let effects = [relief.clone(), transform(params.clone())];
            let light = drawn_light(&crate::raster::without_geometry(&effects, id));
            let [a, b, ..] = moved_by(&params, id).as_coeffs();
            let by = -b.atan2(a).to_degrees();
            assert_eq!(light, drawn_light(&[relief.clone(), transform(json!({"rotate": by}))]), "object {id}, turned {by}°");
            light
        })
        .collect();
    assert!(turns.iter().any(|light| *light != Some(Light::Top)), "{turns:?}");
    let mut hidden = transform(json!({"rotate": 90}));
    hidden.visible = false;
    assert_eq!(drawn_light(&[relief.clone(), hidden]), Some(Light::Top));
    let zero = [fx("pixelate.colorHalftone", json!({"channel1": 20})), transform(json!({"scaleH": 0, "scaleV": 0}))];
    assert!(near4(drawn_screens(&zero), [20.0, 162.0, 90.0, 45.0]), "{:?}", drawn_screens(&zero));
    // A hidden filter kept when the Transform effect is applied draws turned once it is shown.
    let mut off = relief;
    off.visible = false;
    let kept = crate::raster::without_geometry(&[off, transform(json!({"rotate": 90}))], 1);
    assert_eq!(kept.len(), 1);
    let mut shown = kept[0].clone();
    shown.visible = true;
    assert_eq!(drawn_light(&[shown]), Some(Light::Left));
}

/// The light direction of every Bas Relief drawn on `n` and the nodes under it, from the object's
/// effects and from each fill's and stroke's.
fn lights_in(n: &Node) -> Vec<Light> {
    let mut out = vec![];
    n.walk(&mut |m| {
        let lists = std::iter::once(&m.appearance.effects).chain(m.appearance.items.iter().map(|i| i.effects()));
        for list in lists {
            out.extend(drawn_light(list));
        }
    });
    out
}

/// The canvas, a fill's own effects, a group's members and export turn the light the same way.
#[test]
fn nested_and_baked_directions_match_canvas() {
    let relief = || fx("sketch.basRelief", json!({"lightDirection": "top"}));
    let turn = || transform(json!({"rotate": 90}));
    // A fill's own Transform effect, and the object's Transform effect over its fill.
    let fill = fill_square(31, vec![relief(), turn()]);
    let item = fill.appearance.items.first().unwrap();
    assert_eq!(drawn_light(item.effects()), Some(Light::Left));
    let mut over = fill_square(32, vec![relief()]);
    over.appearance.effects = vec![turn()];
    let item = over.appearance.items.first().unwrap();
    assert_eq!(drawn_light(&crate::item_effects_in(&over.appearance.effects, item.effects(), over.id.0)), Some(Light::Left));
    // A fill's own turn of 30° and the object's turn of 30° make 60°, rounded once: Top Left, not
    // Left (Top Left after the first turn, then Left after the second).
    let thirty = || transform(json!({"rotate": 30}));
    let mut both = fill_square(37, vec![relief(), thirty()]);
    both.appearance.effects = vec![thirty()];
    let item = both.appearance.items.first().unwrap();
    assert_eq!(drawn_light(&crate::item_effects_in(&both.appearance.effects, item.effects(), both.id.0)), Some(Light::TopLeft));
    // A group's Transform effect over a member's own filter and its fill's.
    let g = group(33, vec![square(34, vec![relief()]), fill_square(35, vec![relief()])], vec![turn()]);
    let art = crate::evaluate_container(None, &g).unwrap();
    assert_eq!(lights_in(&art), vec![Light::Left; 2]);
    // Baked for export: the Transform effect is applied and the filter keeps the turned light.
    let mut d = Document::new(800.0, 800.0);
    let layer = d.layers[0].id;
    d.raise_next_id(10_000);
    d.insert(Some(layer), 0, square(36, vec![relief(), turn()])).unwrap();
    d.insert(Some(layer), 1, g).unwrap();
    let baked = bake_document(&d).unwrap();
    let b = baked.node(NodeId(36)).unwrap();
    assert!(!b.appearance.effects.iter().any(|e| e.id == "distort.transform"), "{:?}", b.appearance.effects);
    assert_eq!(drawn_light(&b.appearance.effects), Some(Light::Left));
    for id in [34, 35] {
        assert_eq!(lights_in(baked.node(NodeId(id)).unwrap()), vec![Light::Left], "{id}");
    }
}

/// A member's light under two nested groups that each turn 30° turns 60° in all, rounded once:
/// Top Left, not Left (Top Left after the inner group's turn, then Left after the outer one's).
#[test]
fn nested_group_turns_round_the_light_once() {
    let relief = || fx("sketch.basRelief", json!({"lightDirection": "top"}));
    let thirty = || transform(json!({"rotate": 30}));
    let inner = group(41, vec![square(42, vec![relief()]), fill_square(43, vec![relief()])], vec![thirty()]);
    let outer = group(40, vec![inner], vec![thirty()]);
    let art = crate::evaluate_container(None, &outer).unwrap();
    assert_eq!(lights_in(&art), vec![Light::TopLeft; 2]);
    let mut d = Document::new(800.0, 800.0);
    let layer = d.layers[0].id;
    d.raise_next_id(10_000);
    d.insert(Some(layer), 0, outer).unwrap();
    let baked = bake_document(&d).unwrap();
    for id in [42, 43] {
        assert_eq!(lights_in(baked.node(NodeId(id)).unwrap()), vec![Light::TopLeft], "{id}");
    }
    // Three groups make 90°: Left, not Bottom Left.
    let three = group(44, vec![group(45, vec![group(46, vec![square(47, vec![relief()])], vec![thirty()])], vec![thirty()])], vec![thirty()]);
    let art = crate::evaluate_container(None, &three).unwrap();
    assert_eq!(lights_in(&art), vec![Light::Left]);
}

/// A Transform effect after a 3D effect that makes copies holds back the shadow before the 3D
/// effect, as it does without the 3D effect; one with Random on moves the shadow by the object's
/// shares, after the Transform effect before the 3D effect.
#[test]
fn a_copying_transform_after_3d_holds_the_shadow_back() {
    let random = json!({"scaleH": 150, "scaleV": 150, "random": true});
    let shares = moved_by(&random, 16) * Point::new(20.0, 0.0);
    for (later, want) in [(json!({"copies": 1}), (10.0, 0.0)), (random, (shares.x, shares.y))] {
        let plain = [shadow(10.0, 0.0, 0.0), transform(json!({"scaleH": 200, "scaleV": 200})), transform(later.clone())];
        assert!(close(seeded_shadow(&plain, 16), (want.0, want.1, 0.0)), "{later}: {:?}", seeded_shadow(&plain, 16));
        for three_d in [crate::EXTRUDE, crate::REVOLVE] {
            let art = |n: &Node| if three_d == crate::EXTRUDE { crate::solid_art(n) } else { crate::revolve_art(n) };
            let effects = vec![plain[0].clone(), plain[1].clone(), fx(three_d, json!({})), plain[2].clone()];
            let projected = art(&square(16, effects)).unwrap();
            let drawn = shadows_in(&projected);
            assert!(!drawn.is_empty() && near(&drawn, &vec![want; drawn.len()]), "{three_d} {later}: {drawn:?}");
        }
    }
}

/// In a fill's own effects, a Transform effect that makes copies after a Transform effect with
/// Transform Patterns on holds back the shadow before both, and before a Transform effect between
/// them.
#[test]
fn a_fills_copying_transform_holds_back_the_shadow_before_an_earlier_transform() {
    let patterns = transform(json!({"scaleH": 200, "scaleV": 200, "patterns": true}));
    let copies = transform(json!({"copies": 1}));
    let lists = [
        vec![shadow(10.0, 0.0, 0.0), patterns.clone(), copies.clone()],
        vec![shadow(10.0, 0.0, 0.0), patterns, transform(json!({"rotate": 90})), copies],
    ];
    for effects in lists {
        let n = fill_square(17, effects.clone());
        let art = crate::reshape(None, &n, None).unwrap();
        let drawn = shadows_in(&art);
        assert!(!drawn.is_empty() && near(&drawn, &vec![(10.0, 0.0); drawn.len()]), "{} effects: {drawn:?}", effects.len());
    }
}

#[test]
fn expanded_and_exported_objects_keep_the_shadow_the_canvas_draws() {
    let effects = vec![shadow(10.0, 10.0, 4.0), transform(json!({"scaleH": 200, "scaleV": 200}))];
    // A path drawn through its art (Scale Strokes & Effects on), expanded.
    let mut with_options = effects.clone();
    with_options[1] = transform(json!({"scaleH": 200, "scaleV": 200, "strokes": true}));
    let n = square(7, with_options);
    let expanded = expand_outlined(None, &n, None).unwrap();
    assert!(close(drawn_shadow(&expanded.appearance.effects), (20.0, 20.0, 8.0)), "{:?}", expanded.appearance.effects);
    // A path and a group, baked for export.
    let mut d = Document::new(800.0, 800.0);
    let layer = d.layers[0].id;
    d.raise_next_id(10_000);
    d.insert(Some(layer), 0, square(8, effects.clone())).unwrap();
    let mut g = Node::group(NodeId(9), vec![std::sync::Arc::new(square(10, vec![]))]);
    g.appearance.effects = effects.clone();
    d.insert(Some(layer), 1, g).unwrap();
    let baked = bake_document(&d).unwrap();
    for id in [8, 9] {
        let b = baked.node(NodeId(id)).unwrap();
        assert!(!b.appearance.effects.iter().any(|e| e.id == "distort.transform"), "{id}: {:?}", b.appearance.effects);
        assert!(close(drawn_shadow(&b.appearance.effects), (20.0, 20.0, 8.0)), "{id}: {:?}", b.appearance.effects);
    }
}

/// A group of `members` with `effects` of its own.
fn group(id: u64, members: Vec<Node>, effects: Vec<Effect>) -> Node {
    let mut g = Node::group(NodeId(id), members.into_iter().map(std::sync::Arc::new).collect());
    g.appearance.effects = effects;
    g
}

/// The node with `id` under `n`.
fn node_in(n: &Node, id: u64) -> Node {
    let mut found = None;
    n.walk(&mut |m| {
        if m.id == NodeId(id) && found.is_none() {
            found = Some(m.clone());
        }
    });
    found.unwrap_or_else(|| panic!("no node {id}"))
}

/// The offset of the Drop Shadow that the first fill of `n` draws, its own effects and `n`'s
/// Transform effects applied ([`crate::item_effects_in`]).
fn fill_shadow(n: &Node) -> (f64, f64) {
    let item = n.appearance.items.first().unwrap();
    match raster_effects(&crate::item_effects_in(&n.appearance.effects, item.effects(), n.id.0)).first() {
        Some(RasterFx::DropShadow { dx, dy, .. }) => (*dx, *dy),
        other => panic!("expected a drop shadow, got {other:?}"),
    }
}

/// A group's Transform effect transforms the raster effects of what the group holds with the art,
/// whatever its options: a member's own shadow, a member's fill's shadow and a nested group's own
/// shadow, drawn (the group's art) and baked.
#[test]
fn a_groups_transform_moves_its_members_shadows() {
    let cases = [
        (json!({"scaleH": 200, "scaleV": 200}), (20.0, 20.0)),
        (json!({"scaleH": 200, "scaleV": 100, "strokes": true}), (20.0, 10.0)),
        (json!({"rotate": 90, "patterns": true}), (10.0, -10.0)),
        (json!({"rotate": 90, "strokes": true}), (10.0, -10.0)),
    ];
    for (params, want) in cases {
        let members = vec![
            square(21, vec![shadow(10.0, 10.0, 0.0)]),
            fill_square(22, vec![shadow(10.0, 10.0, 0.0)]),
            group(23, vec![square(24, vec![])], vec![shadow(10.0, 10.0, 0.0)]),
        ];
        let g = group(20, members, vec![transform(params.clone())]);
        let art = crate::evaluate_container(None, &g).unwrap();
        assert!(near(&shadows_in(&art), &[want; 3]), "{params}: drawn {:?}", shadows_in(&art));
        let mut d = Document::new(800.0, 800.0);
        let layer = d.layers[0].id;
        d.raise_next_id(10_000);
        d.insert(Some(layer), 0, g).unwrap();
        let baked = bake_document(&d).unwrap();
        for id in [21, 22, 23] {
            let b = baked.node(NodeId(id)).unwrap();
            assert!(near(&shadows_in(b), &[want]), "{params}: {id} baked {:?}", shadows_in(b));
        }
    }
}

/// A group's Transform effect that makes copies, with Random on or off, leaves its members' shadows
/// as they are.
#[test]
fn a_groups_copying_transform_leaves_its_members_shadows() {
    for params in [json!({"scaleH": 200, "scaleV": 200, "copies": 1}), json!({"scaleH": 200, "scaleV": 200, "copies": 1, "random": true})] {
        let g = group(25, vec![square(26, vec![shadow(10.0, 10.0, 0.0)]), square(27, vec![])], vec![transform(params.clone())]);
        let art = crate::evaluate_container(None, &g).unwrap();
        let drawn = shadows_in(&art);
        assert!(!drawn.is_empty() && near(&drawn, &vec![(10.0, 10.0); drawn.len()]), "{params}: {drawn:?}");
    }
}

/// A layer of `members` with `effects` of its own.
fn layer(id: u64, members: Vec<Node>, effects: Vec<Effect>) -> Node {
    let mut l = Node::layer(NodeId(id), "Layer", vectorcraft_doc::LayerColor::Preset(0));
    if let Some(ch) = l.children_mut() {
        *ch = members.into_iter().map(std::sync::Arc::new).collect();
    }
    l.appearance.effects = effects;
    l
}

/// The offset and blur of the Drop Shadow that each member of `art` draws of its own, in order.
fn copy_shadows(art: &Node) -> Vec<(f64, f64, f64)> {
    art.children().into_iter().flatten().map(|c| drawn_shadow(&c.appearance.effects)).collect()
}

fn close_all(a: &[(f64, f64, f64)], b: &[(f64, f64, f64)]) -> bool {
    a.len() == b.len() && a.iter().zip(b).all(|(x, y)| close(*x, *y))
}

/// A group's or layer's Transform effect that makes copies gives each copy the shadow listed
/// before it, moved, turned, reflected and scaled with that copy, the last copy lowest: drawn and
/// baked. Each copy is a group holding all the members, which carry no shadow of their own, and
/// the art paints none around all the copies. With Scale Strokes & Effects on, the shadow is not
/// scaled a second time. A layer's art stays a layer.
#[test]
fn each_copy_of_a_groups_or_layers_transform_effect_carries_the_shadow_listed_before_it() {
    let cases = [
        (json!({"moveH": 100, "copies": 2}), vec![(10.0, 0.0, 4.0); 3]),
        // A turn of 90° counterclockwise on screen takes an offset to the right to one upward.
        (json!({"rotate": 90, "copies": 2}), vec![(-10.0, 0.0, 4.0), (0.0, -10.0, 4.0), (10.0, 0.0, 4.0)]),
        (json!({"reflectX": true, "moveH": 100, "copies": 1}), vec![(-10.0, 0.0, 4.0), (10.0, 0.0, 4.0)]),
        (json!({"scaleH": 200, "scaleV": 200, "moveH": 100, "copies": 1}), vec![(20.0, 0.0, 8.0), (10.0, 0.0, 4.0)]),
        (json!({"scaleH": 200, "scaleV": 200, "moveH": 100, "copies": 1, "strokes": true}), vec![(20.0, 0.0, 8.0), (10.0, 0.0, 4.0)]),
    ];
    for (params, want) in cases {
        let offsets: Vec<(f64, f64)> = want.iter().map(|w| (w.0, w.1)).collect();
        for container in ["group", "layer"] {
            let members = vec![square(101, vec![]), square(102, vec![])];
            let effects = vec![shadow(10.0, 0.0, 4.0), transform(params.clone())];
            let n = if container == "group" { group(100, members, effects) } else { layer(100, members, effects) };
            assert!(crate::outer_effects(&n).iter().all(|e| e.id != "stylize.dropShadow"), "{params}: {container}");
            let art = crate::evaluate_container(None, &n).unwrap();
            assert_eq!(matches!(art.kind, vectorcraft_doc::NodeKind::Layer { .. }), container == "layer", "{params}: {container}");
            assert!(raster_effects(&art.appearance.effects).is_empty(), "{params}: {container} {:?}", art.appearance.effects);
            let drawn = copy_shadows(&art);
            assert!(close_all(&drawn, &want), "{params}: {container} {drawn:?}");
            assert_eq!(shadows_in(&art).len(), want.len(), "{params}: {container}: the members draw none");
            for c in art.children().into_iter().flatten() {
                assert!(matches!(c.kind, vectorcraft_doc::NodeKind::Group { .. }) && paths_in(c) == 2, "{params}: {container} {c:?}");
            }
            let b = baked(n);
            assert!(near(&shadows_in(&b), &offsets), "{params}: {container} baked {:?}", shadows_in(&b));
        }
    }
}

/// A group's copying Transform effect leaves its members' own shadows on each copy as they are,
/// and a shadow listed after it paints once around all the copies. A clip group's copies each clip
/// and carry the shadow, and the art clips nothing. A Transform effect that makes no copies, or has
/// Transform Objects off, leaves the group's shadows on the group.
#[test]
fn a_groups_copying_transform_leaves_member_and_later_shadows_where_they_paint() {
    let g = group(
        110,
        vec![square(111, vec![shadow(5.0, 5.0, 0.0)]), square(112, vec![])],
        vec![shadow(10.0, 0.0, 0.0), transform(json!({"rotate": 90, "copies": 1})), shadow(0.0, 5.0, 0.0)],
    );
    assert_eq!(crate::outer_effects(&g).len(), 2);
    let art = crate::evaluate_container(None, &g).unwrap();
    assert!(near(&shadows_in(&art), &[(0.0, 5.0), (0.0, -10.0), (5.0, 5.0), (10.0, 0.0), (5.0, 5.0)]), "{:?}", shadows_in(&art));

    let mut clip = square(121, vec![]);
    if let vectorcraft_doc::NodeKind::Path { clipping, .. } = &mut clip.kind {
        *clipping = true;
    }
    let mut g = group(120, vec![clip, square(122, vec![])], vec![shadow(10.0, 0.0, 0.0), transform(json!({"moveH": 100, "copies": 1}))]);
    if let vectorcraft_doc::NodeKind::Group { clip, .. } = &mut g.kind {
        *clip = true;
    }
    let art = crate::evaluate_container(None, &g).unwrap();
    assert!(!art.clips());
    assert!(art.children().into_iter().flatten().all(|c| c.clips()), "{art:?}");
    assert!(close_all(&copy_shadows(&art), &[(10.0, 0.0, 0.0), (10.0, 0.0, 0.0)]), "{:?}", copy_shadows(&art));

    for params in [json!({"rotate": 90}), json!({"rotate": 90, "copies": 1, "objects": false})] {
        let g = group(130, vec![square(131, vec![]), square(132, vec![])], vec![shadow(10.0, 0.0, 0.0), transform(params.clone())]);
        assert_eq!(crate::outer_effects(&g).len(), 2, "{params}");
        let art = crate::evaluate_container(None, &g).unwrap();
        assert_eq!(raster_effects(&art.appearance.effects).len(), 1, "{params}: the group keeps its shadow");
    }
}

/// Copies of a group that stop at the effect budget each keep their shadow: no copy goes without
/// one, and no shadow is left without its copy.
#[test]
fn a_groups_copies_past_the_budget_each_keep_their_shadow() {
    let g = group(140, vec![path_node(141, wavy(30_000), vec![])], vec![shadow(1.0, 0.5, 0.0), transform(json!({"moveV": 50, "copies": 1000}))]);
    let art = crate::evaluate_container(None, &g).unwrap();
    let paths = paths_in(&art);
    assert!(paths > 1 && paths < 1001, "{paths}");
    assert_eq!(shadows_in(&art).len(), paths);
}

/// Two red 50 pt squares, the second 25 pt right of the first: 75 by 50 pt together.
fn overlapping(id: u64) -> Vec<Node> {
    vec![square(id, vec![]), path_node(id + 1, shapes::rectangle(Rect::new(25.0, 0.0, 75.0, 50.0)), vec![])]
}

/// The bounds of each member of `art`, in order.
fn copy_bounds(art: &Node) -> Vec<Rect> {
    art.children().into_iter().flatten().filter_map(|c| c.geometric_bounds()).collect()
}

/// Each edge of `got` within 0.05 pt of `want`'s: a Pathfinder operation refits its results to
/// within 0.01 pt.
fn rects_close(got: &[Rect], want: &[Rect]) -> bool {
    let near = |p: f64, q: f64| (p - q).abs() < 0.05;
    got.len() == want.len() && got.iter().zip(want).all(|(p, q)| near(p.x0, q.x0) && near(p.y0, q.y0) && near(p.x1, q.x1) && near(p.y1, q.y1))
}

/// Each copy that the Transform effect of a compound shape, or of a group or layer with a
/// Pathfinder effect, makes is the united shape of its members, once, with the shadow listed before
/// the Transform effect: drawn and baked. The Pathfinder effect combines the members first wherever
/// it is listed, and neither it nor the compound shape is left on the art.
#[test]
fn each_copy_of_combined_members_carries_the_shadow_listed_before_the_transform() {
    let add = || fx("pathfinder.add", json!({}));
    let moved = || transform(json!({"moveH": 100, "copies": 2}));
    let cast = || shadow(10.0, 0.0, 4.0);
    let mut compound = group(200, overlapping(201), vec![cast(), moved()]);
    compound.extras_mut().compound_shape = true;
    compound.appearance.items = Appearance::basic(Paint::solid(Color::rgb(0.0, 0.0, 1.0)), Paint::None, 0.0).items;
    let cases = [
        // The area, and the art its own fill paints.
        ("compound shape", compound, 2),
        ("group, listed first", group(200, overlapping(201), vec![add(), cast(), moved()]), 1),
        ("group, listed between", group(200, overlapping(201), vec![cast(), add(), moved()]), 1),
        ("group, listed last", group(200, overlapping(201), vec![cast(), moved(), add()]), 1),
        ("layer", layer(200, overlapping(201), vec![add(), cast(), moved()]), 1),
    ];
    for (what, n, paths) in cases {
        assert!(crate::outer_effects(&n).iter().all(|e| e.id != "stylize.dropShadow"), "{what}");
        let art = crate::evaluate_container(None, &n).unwrap();
        assert!(!crate::has_pathfinder(&art), "{what}: {:?}", art.appearance.effects);
        assert!(raster_effects(&art.appearance.effects).is_empty(), "{what}: {:?}", art.appearance.effects);
        assert!(close_all(&copy_shadows(&art), &[(10.0, 0.0, 4.0); 3]), "{what}: {:?}", copy_shadows(&art));
        assert_eq!(shadows_in(&art).len(), 3, "{what}: the members draw none");
        let want = [200.0, 100.0, 0.0].map(|x| Rect::new(x, 0.0, x + 75.0, 50.0));
        assert!(rects_close(&copy_bounds(&art), &want), "{what}: {:?}", copy_bounds(&art));
        let made: Vec<usize> = art.children().into_iter().flatten().map(|c| paths_in(c)).collect();
        assert_eq!(made, [paths; 3], "{what}: each copy is one united shape");
        let b = baked(n);
        assert!(near(&shadows_in(&b), &[(10.0, 0.0); 3]), "{what} baked: {:?}", shadows_in(&b));
    }
}

/// Trap keeps the members it adds traps over: each copy holds them all, under one shadow. The
/// pieces that Divide makes of a clipping layer's members, its clipping path among them, are all in
/// each copy, and neither the copies nor the layer's art clip.
#[test]
fn copies_of_trapped_and_clipped_pathfinder_results_keep_every_piece() {
    let effects = |id: &str| vec![fx(id, json!({})), shadow(10.0, 0.0, 0.0), transform(json!({"moveH": 100, "copies": 1}))];
    let trapped = group(210, overlapping(211), effects("pathfinder.trap"));
    let pieces = crate::pathfinder_children(None, &trapped, None).unwrap().len();
    assert!(pieces >= 2, "{pieces}");
    let art = crate::evaluate_container(None, &trapped).unwrap();
    let made: Vec<usize> = art.children().into_iter().flatten().map(|c| paths_in(c)).collect();
    assert_eq!(made, [pieces; 2]);
    assert!(near(&shadows_in(&art), &[(10.0, 0.0); 2]), "{:?}", shadows_in(&art));

    let mut l = layer(220, overlapping(221), effects("pathfinder.divide"));
    if let NodeKind::Layer { clip, .. } = &mut l.kind {
        *clip = true;
    }
    let pieces: usize = crate::pathfinder_children(None, &l, None).unwrap().iter().map(|c| paths_in(c)).sum();
    assert!(pieces >= 2, "{pieces}");
    let art = crate::evaluate_container(None, &l).unwrap();
    assert!(!art.clips());
    let clips: Vec<bool> = art.children().into_iter().flatten().map(|c| c.clips()).collect();
    assert_eq!(clips, [false, false]);
    let made: Vec<usize> = art.children().into_iter().flatten().map(|c| paths_in(c)).collect();
    assert_eq!(made, [pieces; 2]);
    let want = [100.0, 0.0].map(|x| Rect::new(x, 0.0, x + 75.0, 50.0));
    assert!(rects_close(&copy_bounds(&art), &want), "{:?}", copy_bounds(&art));
    assert!(near(&shadows_in(&art), &[(10.0, 0.0); 2]), "{:?}", shadows_in(&art));
}

/// Members past what a Pathfinder effect takes in stay as they are, and their copies stop at the
/// effect budget: each copy made has its shadow.
#[test]
fn copies_of_members_past_the_pathfinder_budget_each_keep_their_shadow() {
    let effects = vec![fx("pathfinder.add", json!({})), shadow(1.0, 0.5, 0.0), transform(json!({"moveV": 50, "copies": 1000}))];
    let g = group(230, vec![path_node(231, wavy(crate::group::PATHFINDER_MAX_SEGMENTS), vec![])], effects);
    let art = crate::evaluate_container(None, &g).unwrap();
    let paths = paths_in(&art);
    assert!(paths > 1 && paths < 1001, "{paths}");
    assert_eq!(shadows_in(&art).len(), paths);
}

/// A gradient without a placement on a compound shape's own fill fits each copy that carries the
/// shape's shadow, and stored placement keeps the box it has on the original.
#[test]
fn a_compound_shapes_gradient_fits_each_copy_that_carries_its_shadow() {
    let gradient = Paint::Gradient(Box::new(GradientPaint::new(Gradient::default())));
    let mut n = group(240, overlapping(241), vec![shadow(10.0, 0.0, 0.0)]);
    n.extras_mut().compound_shape = true;
    n.appearance.items = Appearance::basic(gradient, Paint::None, 0.0).items;
    let doc = Document::new(400.0, 100.0);
    let alone = crate::pinned_container_appearance(&doc, &n).unwrap();
    n.appearance.effects.push(transform(json!({"moveH": 100, "copies": 2})));
    let copied = crate::pinned_container_appearance(&doc, &n).unwrap();
    assert_eq!(copied.items, alone.items);
}

/// `n` with a blue fill of its own that has `effects`, or a 4 pt blue stroke.
fn own_paint(mut n: Node, stroke: bool, effects: Vec<Effect>) -> Node {
    let blue = Paint::solid(Color::rgb(0.0, 0.0, 1.0));
    let mut item = if stroke { AppearanceItem::Stroke(StrokeLayer::new(blue, 4.0)) } else { AppearanceItem::Fill(FillLayer::new(blue)) };
    *item.effects_mut() = effects;
    n.appearance.items = vec![item];
    n
}

/// The bounds of each path that a group's own fill or stroke makes in `art`, with that fill's or
/// stroke's geometry effects applied. Those paths have the group's id.
fn own_art_bounds(art: &Node, id: u64) -> Vec<Rect> {
    let mut out = vec![];
    art.walk(&mut |m| {
        if m.id == NodeId(id)
            && let NodeKind::Path { path, .. } = &m.kind
            && let (Some(b), [item]) = (path.bounds(), m.appearance.items.as_slice())
        {
            out.extend(crate::apply_geometry_with(item.effects(), path, b, &GeomContext::of(m).item(item)).bounds());
        }
    });
    out
}

/// Each copy that the Transform effect of a group, a layer, a compound shape or a Pathfinder group
/// makes carries the shadow listed before that effect when the group's own fill or stroke has a
/// geometry effect: Offset Path, 10 pt, takes that fill or stroke 10 pt past each copy on every
/// side. Without the shadow the fill or stroke covers the same area, and baked art holds the
/// offset shapes with one shadow for each copy.
#[test]
fn each_copy_carries_the_shadow_when_the_groups_own_fill_or_stroke_has_a_geometry_effect() {
    let offset = || fx("path.offsetPath", json!({"offset": 10}));
    let moved = || transform(json!({"moveH": 100, "copies": 2}));
    let cast = || shadow(10.0, 0.0, 4.0);
    let mut compound = group(400, overlapping(401), vec![cast(), moved()]);
    compound.extras_mut().compound_shape = true;
    let cases = [
        ("group", group(400, overlapping(401), vec![cast(), moved()])),
        ("layer", layer(400, overlapping(401), vec![cast(), moved()])),
        ("compound shape", compound),
        ("Pathfinder group", group(400, overlapping(401), vec![fx("pathfinder.add", json!({})), cast(), moved()])),
    ];
    let union = |r: Vec<Rect>| r.into_iter().reduce(|a, b| a.union(b)).unwrap();
    for (what, n) in cases {
        for stroke in [false, true] {
            let what = format!("{what}, stroke {stroke}");
            let n = own_paint(n.clone(), stroke, vec![offset()]);
            assert!(crate::outer_effects(&n).iter().all(|e| e.id != "stylize.dropShadow"), "{what}");
            let art = crate::evaluate_container(None, &n).unwrap();
            assert!(raster_effects(&art.appearance.effects).is_empty(), "{what}: {:?}", art.appearance.effects);
            assert!(close_all(&copy_shadows(&art), &[(10.0, 0.0, 4.0); 3]), "{what}: {:?}", copy_shadows(&art));
            assert_eq!(shadows_in(&art).len(), 3, "{what}: the fill, the stroke and the members draw none");
            let drawn: Vec<Rect> = art.children().into_iter().flatten().map(|c| union(own_art_bounds(c, 400))).collect();
            let want = [200.0, 100.0, 0.0].map(|x| Rect::new(x - 10.0, -10.0, x + 85.0, 60.0));
            assert!(rects_close(&drawn, &want), "{what}: {drawn:?}");

            let mut alone = n.clone();
            alone.appearance.effects.retain(|e| e.id != "stylize.dropShadow");
            let alone = crate::evaluate_container(None, &alone).unwrap();
            let area = [union(own_art_bounds(&alone, 400))];
            assert!(rects_close(&area, &[Rect::new(-10.0, -10.0, 285.0, 60.0)]), "{what}, no shadow: {area:?}");

            let b = baked(n);
            assert!(near(&shadows_in(&b), &[(10.0, 0.0); 3]), "{what} baked: {:?}", shadows_in(&b));
            let mut live = 0;
            b.walk(&mut |m| live += m.appearance.items.iter().filter(|i| crate::has_geometry(i.effects())).count());
            assert_eq!(live, 0, "{what} baked: no geometry effect is left");
            assert!(b.geometric_bounds().is_some_and(|r| r.x1 > 284.0 && r.y1 > 59.0), "{what} baked: {:?}", b.geometric_bounds());
        }
    }
}

/// The geometry effects of a group's own fill work on that fill's shape in each copy that carries a
/// shadow: an ellipse and a turn each have the copy as their reference box, and an offset keeps its
/// distance on a scaled copy unless Scale Strokes & Effects scales it with the copy's strokes. They
/// run after the group's own effects, those listed after the copies included, and in the copies of
/// copies too.
#[test]
fn a_groups_own_fill_takes_its_geometry_effects_in_each_copy_that_carries_a_shadow() {
    let ellipse = || fx("convertToShape.ellipse", json!({"extraW": 20, "extraH": 20}));
    let turned = 25.0 * (std::f64::consts::SQRT_2 - 1.0);
    let offset = || fx("path.offsetPath", json!({"offset": 10}));
    let double = |strokes: bool| transform(json!({"scaleH": 200, "scaleV": 200, "moveH": 100, "copies": 1, "strokes": strokes}));
    let by = |key: &str, copies: usize| transform(json!({key: 100, "copies": copies}));
    let square_at = |x: f64, y: f64, more: f64| Rect::new(x - more, y - more, x + 50.0 + more, y + 50.0 + more);
    let cases = [
        // 20 pt wider and taller than the copy.
        ("ellipse", ellipse(), vec![by("moveH", 1)], vec![square_at(100.0, 0.0, 10.0), square_at(0.0, 0.0, 10.0)]),
        // Each square stands on a corner, about its own center.
        ("turn", transform(json!({"rotate": 45})), vec![by("moveH", 1)], vec![square_at(100.0, 0.0, turned), square_at(0.0, 0.0, turned)]),
        // The copy is scaled about the square with its shadow: it is 70..170 across and -25..75 down.
        ("offset", offset(), vec![double(false)], vec![Rect::new(60.0, -35.0, 180.0, 85.0), square_at(0.0, 0.0, 10.0)]),
        ("scaled offset", offset(), vec![double(true)], vec![Rect::new(50.0, -45.0, 190.0, 95.0), square_at(0.0, 0.0, 10.0)]),
        ("later move", offset(), vec![by("moveH", 1), by("moveV", 0)], vec![square_at(100.0, 100.0, 10.0), square_at(0.0, 100.0, 10.0)]),
        (
            "copies of copies",
            offset(),
            vec![by("moveH", 1), by("moveV", 1)],
            vec![square_at(100.0, 100.0, 10.0), square_at(0.0, 100.0, 10.0), square_at(100.0, 0.0, 10.0), square_at(0.0, 0.0, 10.0)],
        ),
    ];
    for (what, own, transforms, want) in cases {
        let effects = std::iter::once(shadow(10.0, 0.0, 0.0)).chain(transforms).collect();
        let art = crate::evaluate_container(None, &own_paint(group(410, vec![square(411, vec![])], effects), false, vec![own])).unwrap();
        assert_eq!(shadows_in(&art).len(), want.len(), "{what}: one shadow for each copy");
        let drawn = own_art_bounds(&art, 410);
        assert!(rects_close(&drawn, &want), "{what}: {drawn:?}");
    }
}

/// Copies that carry a shadow stop at the effect budget by what the group's own fill makes in each
/// one: the fill's own Transform effect makes 1,000 copies of a square in every copy of the group.
/// The copies made fit the budget, one more would not, and each has its shadow.
#[test]
fn a_groups_copies_keep_what_its_own_fills_effects_make_to_the_budget() {
    let effects = vec![shadow(1.0, 0.5, 0.0), transform(json!({"moveV": 60, "copies": 1000}))];
    let g = own_paint(group(420, vec![square(421, vec![])], effects), false, vec![transform(json!({"moveH": 1, "copies": 1000}))]);
    let art = crate::evaluate_container(None, &g).unwrap();
    let anchors = shapes::rectangle(Rect::new(0.0, 0.0, 50.0, 50.0)).anchor_count();
    // The square, and the 1,001 squares that the fill paints.
    let each = anchors + 1001 * anchors;
    let made = art.children().map_or(0, Vec::len);
    assert_eq!(made, Budget::EFFECTS.anchors / each);
    assert!(made > 1 && made < 1001, "{made}");
    assert_eq!(shadows_in(&art).len(), made);
}

/// A geometry effect listed after the copies runs when the art it makes, with what the group's own
/// fill makes of that art, fits the effect budget, and is left out otherwise. Zig Zag gives each side
/// of the 101 squares 9 points instead of 1. The fill's own Transform effect then makes 100 copies
/// (fits: about 370,000 anchors) or 1,000 (about 3.6 million) of each square. The move listed before
/// Zig Zag runs in both cases.
#[test]
fn an_effect_after_copies_that_carry_a_shadow_counts_what_the_groups_own_fill_makes() {
    let ridges = || fx("distort.zigZag", json!({"size": 1, "ridges": 8, "points": "corner"}));
    let square_anchors = shapes::rectangle(Rect::new(0.0, 0.0, 50.0, 50.0)).anchor_count();
    for (own, runs) in [(100, true), (1000, false)] {
        let effects = vec![shadow(1.0, 0.5, 0.0), transform(json!({"moveV": 60, "copies": 100})), transform(json!({"moveH": 500})), ridges()];
        let g = own_paint(group(430, vec![square(431, vec![])], effects), false, vec![transform(json!({"moveH": 1, "copies": own}))]);
        let art = crate::evaluate_container(None, &g).unwrap();
        assert_eq!(shadows_in(&art).len(), 101, "{own}: every copy, with its shadow");
        let (mut rows, mut total) = (0, 0);
        art.walk(&mut |m| {
            let NodeKind::Path { path, .. } = &m.kind else { return };
            total += path.anchor_count();
            if m.id == NodeId(430) {
                rows += 1;
                assert_eq!(path.anchor_count(), if runs { square_anchors * 9 } else { square_anchors }, "{own}");
                assert!(path.bounds().is_some_and(|b| (b.x0 - 500.0).abs() < 1.5), "{own}: {:?}", path.bounds());
                total += path.anchor_count() * own;
            }
        });
        assert_eq!(rows, 101, "{own}: the group's own fill in each copy");
        assert!(total <= Budget::EFFECTS.anchors, "{own}: {total}");
    }
}

/// A shadow listed after the copies stays at its own offset when the Transform effect after it is
/// left out: Zig Zag, whose 100 ridges a side pass the effect budget in the 1,000 copies that the
/// group's own fill makes in each of its 6 copies, takes one of the 8 trials and seven moves by 0
/// take the others, so the last effect, scaling 200%, never runs. The effects around the art, and
/// the white background of a Rasterize effect on a group around it, place the shadow 60 pt to the
/// right, not 120 pt.
#[test]
fn a_shadow_after_the_copies_does_not_follow_a_transform_left_out_of_them() {
    let mut effects = vec![
        shadow(1.0, 0.0, 0.0),
        transform(json!({"moveV": 10, "copies": 5})),
        shadow(60.0, 0.0, 0.0),
        fx("distort.zigZag", json!({"size": 1, "ridges": 100, "points": "corner"})),
    ];
    effects.extend(std::iter::repeat_with(|| transform(json!({"moveH": 0}))).take(7));
    effects.push(transform(json!({"scaleH": 200, "scaleV": 200})));
    let g = own_paint(group(441, vec![square(442, vec![])], effects), false, vec![transform(json!({"moveH": 0.001, "copies": 1000}))]);
    let art = crate::evaluate_container(None, &g).unwrap();
    // The square is 50 pt across, and the last of the fill's copies lies 1 pt to its right.
    let made = own_art_bounds(&art, 441);
    assert!(made.len() == 6 && made.iter().all(|b| (b.x1 - 51.0).abs() < 0.01), "the last effect is left out: {made:?}");
    assert!(close(drawn_shadow(crate::outer_effects(&g)), (120.0, 0.0, 0.0)), "the list as it stands");
    assert!(close(drawn_shadow(&art.appearance.effects), (60.0, 0.0, 0.0)), "the art: {:?}", drawn_shadow(&art.appearance.effects));
    let around = crate::container_outer_effects(None, &g);
    assert!(close(drawn_shadow(&around), (60.0, 0.0, 0.0)), "around the art: {:?}", drawn_shadow(&around));
    // The art has no Pathfinder effect, which the group lists among the effects after the copies.
    let mut combined = g.clone();
    combined.appearance.effects.insert(2, fx("pathfinder.add", json!({})));
    let around = crate::container_outer_effects(None, &combined);
    assert!(close(drawn_shadow(&around), (60.0, 0.0, 0.0)), "around the combined art: {:?}", drawn_shadow(&around));
    let mut d = Document::new(400.0, 400.0);
    let layer = d.layers[0].id;
    d.insert(Some(layer), 0, group(440, vec![g], vec![fx("rasterize", json!({"background": "white"}))])).unwrap();
    // 51 pt, 1 pt for the copies' shadow and 60 pt for the one around them.
    let b = crate::preview::bounds_of(&d, &[NodeId(440)], true).unwrap();
    assert!((111.9..115.0).contains(&b.x1), "the white background: {b:?}");
}

/// A Shaper group `id` that draws two red faces, 25 by 50 pt each and 25 pt apart (75 pt across
/// together). Its original shapes, in the group `id` + 1, reach 175 pt across.
fn shaper(id: u64, effects: Vec<Effect>) -> Node {
    let bar = |id: u64, x0: f64, x1: f64| path_node(id, shapes::rectangle(Rect::new(x0, 0.0, x1, 50.0)), vec![]);
    let mut sources = group(id + 1, vec![bar(id + 2, 0.0, 50.0), bar(id + 3, 25.0, 175.0)], vec![]);
    sources.opacity = 0.0;
    let mut g = group(id, vec![sources, bar(id + 4, 0.0, 25.0), bar(id + 5, 50.0, 75.0)], effects);
    g.extras_mut().shaper = Some(Box::default());
    g
}

/// How many nodes under `art` are Shaper groups or have one of the ids of a [`shaper`] group's
/// original shapes.
fn shaper_leftovers(art: &Node, id: u64) -> usize {
    let mut left = 0;
    art.walk(&mut |c| left += usize::from(c.extras().shaper.is_some() || (id + 1..id + 4).contains(&c.id.0)));
    left
}

/// Each copy that a Shaper group's Transform effect makes holds the faces the group draws, with the
/// shadow listed before the effect: drawn and baked. No copy holds the original shapes, and the art
/// is no Shaper group: the bounds and hit testing of one leave its first member out.
#[test]
fn each_copy_of_a_shaper_group_carries_the_shadow_listed_before_the_transform() {
    let g = shaper(250, vec![shadow(10.0, 0.0, 4.0), transform(json!({"moveH": 100, "copies": 2}))]);
    assert_eq!(crate::outer_effects(&g).len(), 1, "the copies carry the shadow");
    let art = crate::evaluate_container(None, &g).unwrap();
    assert!(raster_effects(&art.appearance.effects).is_empty(), "{:?}", art.appearance.effects);
    assert!(close_all(&copy_shadows(&art), &[(10.0, 0.0, 4.0); 3]), "{:?}", copy_shadows(&art));
    let want = [200.0, 100.0, 0.0].map(|x| Rect::new(x, 0.0, x + 75.0, 50.0));
    assert!(rects_close(&copy_bounds(&art), &want), "{:?}", copy_bounds(&art));
    let made: Vec<usize> = art.children().into_iter().flatten().map(|c| paths_in(c)).collect();
    assert_eq!(made, [2; 3], "each copy is the two faces");
    assert_eq!(shaper_leftovers(&art, 250), 0);
    let b = baked(g);
    assert!(near(&shadows_in(&b), &[(10.0, 0.0); 3]), "{:?}", shadows_in(&b));
    assert_eq!(shaper_leftovers(&b, 250), 0, "baked");
}

/// The copies of a Shaper group with a fill of its own turn about the faces it draws, also when the
/// group and its members all have the id 0, as the objects in a blend step have.
#[test]
fn copies_of_a_shaper_group_whose_objects_share_an_id_turn_about_its_faces() {
    fn share_id(n: &mut Node) {
        n.id = NodeId(0);
        n.children_mut().into_iter().flatten().for_each(|c| share_id(Arc::make_mut(c)));
    }
    let mut g = shaper(250, vec![shadow(10.0, 0.0, 4.0), transform(json!({"rotate": 180, "copies": 1}))]);
    g.appearance.items = vec![AppearanceItem::Fill(FillLayer::new(Paint::solid(Color::rgb(0.0, 0.0, 1.0))))];
    let copies = |g: &Node| copy_bounds(&crate::evaluate_container(None, g).unwrap());
    let want = copies(&g);
    assert_eq!(want.len(), 2);
    share_id(&mut g);
    let got = copies(&g);
    assert!(rects_close(&got, &want), "{got:?}, not {want:?}");
}

/// `n` with an opacity mask of a 50 pt square, which has the id 260.
fn masked_by_square(mut n: Node, linked: bool) -> Node {
    let mask = vectorcraft_doc::OpacityMask { linked, ..vectorcraft_doc::OpacityMask::new(square(260, vec![]), true) };
    n.extras_mut().mask = Some(Box::new(mask));
    n
}

/// The bounds of the art of the opacity mask of `n`.
fn mask_bounds(n: &Node) -> Option<Rect> {
    n.extras().mask.as_ref().and_then(|m| m.art.geometric_bounds())
}

/// Each copy of a group or Shaper group with an opacity mask, linked or unlinked, carries the shadow
/// listed before its copying Transform effect, and none paints around all the copies. Baked, the one
/// mask stays where it is, around all the copies.
#[test]
fn each_copy_of_a_group_with_an_opacity_mask_carries_the_shadow() {
    let effects = || vec![shadow(10.0, 0.0, 4.0), transform(json!({"moveH": 100, "copies": 2}))];
    for (name, g) in [("group", group(255, vec![square(256, vec![])], effects())), ("Shaper group", shaper(250, effects()))] {
        for linked in [true, false] {
            let what = format!("{name}, linked {linked}");
            let g = masked_by_square(g.clone(), linked);
            assert_eq!(crate::outer_effects(&g).len(), 1, "{what}");
            let art = crate::evaluate_container(None, &g).unwrap();
            assert!(raster_effects(&art.appearance.effects).is_empty(), "{what}: around the copies");
            assert!(near(&shadows_in(&art), &[(10.0, 0.0); 3]), "{what}: {:?}", shadows_in(&art));
            let b = baked(g);
            assert!(near(&shadows_in(&b), &[(10.0, 0.0); 3]), "{what}, baked: {:?}", shadows_in(&b));
            assert!(rects_close(&[mask_bounds(&b).unwrap()], &[Rect::new(0.0, 0.0, 50.0, 50.0)]), "{what}, baked: {:?}", mask_bounds(&b));
        }
    }
}

/// Each copy of a path, an image, a symbol instance or a live object with an opacity mask, linked or
/// unlinked, carries the shadow listed before its copying Transform effect, scaled with that copy. A
/// baked path keeps its one mask where it is, around all the copies.
#[test]
fn each_copy_of_an_object_with_an_opacity_mask_carries_the_shadow() {
    let effects = || vec![shadow(10.0, 0.0, 4.0), transform(json!({"scaleH": 200, "scaleV": 200, "moveH": 100, "copies": 1}))];
    let want = [(20.0, 0.0), (10.0, 0.0)];
    let (placed, art) = instance(262, effects());
    let mut objects = vec![("path", square(261, effects()), None), ("instance", placed, Some(art)), ("image", image(263, effects()), None)];
    objects.extend(live_objects("with-an-opacity-mask", &effects()).into_iter().map(|(kind, n)| (kind, n, None)));
    for (name, n, symbol) in objects {
        for linked in [true, false] {
            let what = format!("{name}, linked {linked}");
            let n = masked_by_square(n.clone(), linked);
            assert!(crate::copies_carry_raster(&n), "{what}");
            assert_eq!(crate::outer_effects(&n).len(), 1, "{what}");
            let drawn = shadows_in(&crate::reshape(None, &n, symbol.as_ref()).unwrap());
            assert!(near(&drawn, &want), "{what}: {drawn:?}");
        }
    }
    let n = masked_by_square(square(261, effects()), true);
    let expanded = expand_outlined(None, &n, None).unwrap();
    assert!(near(&shadows_in(&expanded), &want), "expanded: {:?}", shadows_in(&expanded));
    let b = baked(n);
    assert!(near(&shadows_in(&b), &want), "baked: {:?}", shadows_in(&b));
    assert!(rects_close(&[mask_bounds(&b).unwrap()], &[Rect::new(0.0, 0.0, 50.0, 50.0)]), "baked: {:?}", mask_bounds(&b));
}

/// The Transform effect of a group moves the copies of a member with their shadows and the member's
/// linked opacity mask, and leaves an unlinked mask where it is.
#[test]
fn a_group_moves_the_copies_of_a_masked_member_with_their_shadows() {
    let effects = || vec![shadow(10.0, 0.0, 4.0), transform(json!({"moveH": 100, "copies": 1}))];
    for (linked, at) in [(true, 30.0), (false, 0.0)] {
        let member = masked_by_square(square(264, effects()), linked);
        let g = group(265, vec![member], vec![transform(json!({"moveH": 30}))]);
        let art = node_in(&crate::evaluate_container(None, &g).unwrap(), 264);
        assert!(near(&shadows_in(&art), &[(10.0, 0.0); 2]), "linked {linked}: {:?}", shadows_in(&art));
        let bounds = [art.geometric_bounds().unwrap(), mask_bounds(&art).unwrap()];
        let want = [Rect::new(30.0, 0.0, 180.0, 50.0), Rect::new(at, 0.0, at + 50.0, 50.0)];
        assert!(rects_close(&bounds, &want), "linked {linked}: {bounds:?}, not {want:?}");
    }
}

/// The Crop Marks of an object with a linked opacity mask go around all its copies, and each copy in the
/// object that is drawn inside them carries the shadow. Use Preview Bounds measures the object so, a path
/// and a group: the copy at 200 %, scaled about the middle of the square and its shadow, 30 pt across, is
/// 70..170 across, and its shadow is 20 pt to its right.
#[test]
fn each_copy_of_a_masked_object_with_crop_marks_is_drawn_and_measured_with_the_shadow() {
    let copying = || transform(json!({"scaleH": 200, "scaleV": 200, "moveH": 100, "copies": 1}));
    let lists = [vec![crop_marks(), shadow(10.0, 0.0, 0.0), copying()], vec![shadow(10.0, 0.0, 0.0), copying(), crop_marks()]];
    for (i, effects) in lists.into_iter().enumerate() {
        for n in [square(266, effects.clone()), group(266, vec![square(267, vec![])], effects)] {
            let what = format!("list {i}, group {}", n.children().is_some());
            let n = masked_by_square(n, true);
            assert!(!crate::copies_carry_raster(&n), "{what}: the marks are around all the copies");
            let unmarked = crate::without_outer_crop_marks(&n);
            assert!(!crate::has_crop_marks(&unmarked), "{what}");
            assert!(crate::copies_carry_raster(&unmarked), "{what} without its marks");
            let art = crate::crop_marks_art(None, &n).unwrap();
            assert_eq!(mask_bounds(&art), mask_bounds(&n), "{what}: the mask is around the object and its marks");
            let object = art.children().and_then(|members| members.first()).unwrap();
            assert!(object.extras().mask.is_none(), "{what}");
            let drawn = shadows_in(&evaluated(object));
            assert!(near(&drawn, &[(20.0, 0.0), (10.0, 0.0)]), "{what}: {drawn:?}");
            let mut d = Document::new(800.0, 800.0);
            let layer = d.layers[0].id;
            d.insert(Some(layer), 0, n).unwrap();
            let seen = crate::preview::bounds_of(&d, &[NodeId(266)], true).unwrap();
            assert!(rects_close(&[seen], &[Rect::new(0.0, -25.0, 190.0, 75.0)]), "{what}, measured: {seen:?}");
        }
    }
}

/// Crop Marks after the copies of a group with a linked opacity mask go around the group's own fill as its
/// own turn draws it on each copy: 0..50 across, and 70..170 across and -25..75 down, as the copy is scaled
/// about the middle of the group and its shadow, 30 pt across.
#[test]
fn crop_marks_of_a_masked_group_go_around_its_reshaped_fill_on_each_copy() {
    let copying = transform(json!({"scaleH": 200, "scaleV": 200, "moveH": 100, "copies": 1}));
    let effects = vec![shadow(10.0, 0.0, 0.0), copying, crop_marks()];
    let n = with_row(group(268, vec![square(269, vec![])], effects), false, vec![transform(json!({"rotate": 45}))]);
    let (first, second) = (25.0 * std::f64::consts::SQRT_2, 50.0 * std::f64::consts::SQRT_2);
    let all = Rect::new(25.0 - first, 25.0 - second, 120.0 + second, 25.0 + second);
    let d = Document::new(800.0, 800.0);
    let marks = marks_in(&crate::crop_marks_art(Some(&d), &masked_by_square(n, true)).unwrap());
    assert!(rects_close(&marks, &[framed(all, 1.0)]), "{marks:?}, not around {all:?}");
}

/// The evaluated art of a Shaper group with no raster effect holds only what is drawn and is no
/// Shaper group, so its bounds take in every copy, the lowest included, and a fill of the group's
/// own that lies below its contents. That fill paints the geometry of the original shapes as well
/// as the faces'.
#[test]
fn the_evaluated_art_of_a_shaper_group_draws_every_member() {
    let g = shaper(260, vec![transform(json!({"moveH": 100, "copies": 2}))]);
    let art = crate::evaluate_container(None, &g).unwrap();
    assert_eq!(shaper_leftovers(&art, 260), 0);
    assert_eq!(paths_in(&art), 6, "three copies of two faces");
    assert!(rects_close(art.geometric_bounds().as_slice(), &[Rect::new(0.0, 0.0, 275.0, 50.0)]), "{:?}", art.geometric_bounds());

    let mut g = shaper(270, vec![]);
    g.appearance.items = Appearance::basic(Paint::solid(Color::rgb(0.0, 0.0, 1.0)), Paint::None, 0.0).items;
    let below = g.appearance.items.len();
    g.appearance.set_contents_at(below);
    let art = crate::evaluate_container(None, &g).unwrap();
    assert_eq!(shaper_leftovers(&art, 270), 0);
    let want = [Rect::new(0.0, 0.0, 175.0, 50.0), Rect::new(0.0, 0.0, 25.0, 50.0), Rect::new(50.0, 0.0, 75.0, 50.0)];
    assert_eq!(copy_bounds(&art), want, "the fill, then the two faces");
}

/// `evaluate_container_rows` makes hidden paths of a hidden fill even when the group or Shaper group
/// has no visible fill or stroke: with no effect, a moving Transform effect, and one whose copies
/// carry a shadow. The Shaper group's hidden fill covers its original shapes too. `evaluate_container`
/// leaves the hidden fill out.
#[test]
fn a_groups_only_fill_makes_hidden_paths_when_it_is_hidden() {
    /// How many paths with a hidden fill `art` holds, and their bounds together.
    fn hidden_in(art: &Node) -> (usize, Option<Rect>) {
        let (mut count, mut bounds) = (0, None);
        art.walk(&mut |c| {
            if matches!(c.kind, NodeKind::Path { .. }) && c.appearance.items.iter().any(|i| !i.visible()) {
                count += 1;
                bounds = craft_geom::union_opt(bounds, c.geometric_bounds());
            }
        });
        (count, bounds)
    }
    let moved = || transform(json!({"moveH": 100}));
    let copied = || vec![shadow(10.0, 0.0, 4.0), transform(json!({"moveH": 100, "copies": 1}))];
    // The effects, how many times the hidden paths are made, and how far their left and right ends
    // lie right of those of the group's shapes.
    let cases = [("no effect", vec![], 1, 0.0, 0.0), ("moved", vec![moved()], 1, 100.0, 100.0), ("copied", copied(), 2, 0.0, 100.0)];
    for (what, effects, copies, left, right) in cases {
        // One square 50 pt across; two faces and two original shapes, 175 pt across together.
        for (kind, mut g, paths, width) in
            [("group", group(410, vec![square(411, vec![])], effects.clone()), 1, 50.0), ("Shaper group", shaper(420, effects.clone()), 4, 175.0)]
        {
            let mut fill = FillLayer::new(Paint::solid(Color::rgb(0.0, 0.0, 1.0)));
            fill.visible = false;
            g.appearance.items = vec![AppearanceItem::Fill(fill)];
            let art = crate::evaluate_container_rows(None, &g, crate::paints_when_shown);
            let (count, bounds) = art.as_ref().map(hidden_in).unwrap_or_default();
            assert_eq!(count, paths * copies, "{kind}, {what}");
            let want = Rect::new(left, 0.0, width + right, 50.0);
            assert!(rects_close(bounds.as_slice(), &[want]), "{kind}, {what}: {bounds:?}");
            let drawn = crate::evaluate_container(None, &g);
            assert_eq!(drawn.as_ref().map(hidden_in).unwrap_or_default().0, 0, "{kind}, {what}: only visible rows");
        }
    }
    // Copies without a raster effect to carry: the original shapes reach 175 pt across, the faces 75.
    let mut g = shaper(430, vec![transform(json!({"moveH": 100, "copies": 1}))]);
    let mut fill = FillLayer::new(Paint::solid(Color::rgb(0.0, 0.0, 1.0)));
    fill.visible = false;
    g.appearance.items = vec![AppearanceItem::Fill(fill)];
    let art = crate::evaluate_container_rows(None, &g, crate::paints_when_shown).unwrap();
    let bounds = hidden_in(&art).1;
    assert!(rects_close(bounds.as_slice(), &[Rect::new(0.0, 0.0, 275.0, 50.0)]), "copied without a shadow: {bounds:?}");
    assert_eq!(shaper_leftovers(&art, 430), 0, "the original shapes are only painted");
}

/// The copies of a Shaper group with a fill of its own are placed about the faces, though the fill
/// paints the original shapes too, and about the faces with their shadow when one is listed before
/// the Transform effect. With a geometry effect listed after the copies as well, one shadow paints
/// around them all.
#[test]
fn the_copies_of_a_shaper_group_with_its_own_fill_are_made_about_its_faces() {
    let own_fill = |effects: Vec<Effect>| {
        let mut g = shaper(310, effects);
        g.appearance.items = Appearance::basic(Paint::solid(Color::rgb(0.0, 0.0, 1.0)), Paint::None, 0.0).items;
        g
    };
    let halved = || transform(json!({"scaleH": 50, "copies": 1}));
    // The face 0..25 scaled 50 % about the middle of the faces, 0..75, and about that of the faces
    // with their shadow, which reaches 14 pt past them (0..89).
    for (effects, left) in [(vec![halved()], 18.75), (vec![shadow(10.0, 0.0, 4.0), halved()], 22.25)] {
        let face = Rect::new(left, 0.0, left + 12.5, 50.0);
        let art = crate::evaluate_container(None, &own_fill(effects.clone())).unwrap();
        let mut found = 0;
        art.walk(&mut |c| {
            if matches!(c.kind, vectorcraft_doc::NodeKind::Path { .. }) {
                found += usize::from(rects_close(c.geometric_bounds().as_slice(), &[face]));
            }
        });
        assert!(found > 0, "{} effects", effects.len());
    }
    let art = crate::evaluate_container(None, &own_fill(vec![shadow(10.0, 0.0, 4.0), halved()])).unwrap();
    let want = [Rect::new(22.25, 0.0, 109.75, 50.0), Rect::new(0.0, 0.0, 175.0, 50.0)];
    assert!(rects_close(&copy_bounds(&art), &want), "{:?}", copy_bounds(&art));
    // Copies of copies: the faces reach 0..175 together, 0..189 with the shadow, and the fill 0..275.
    let twice = own_fill(vec![shadow(10.0, 0.0, 4.0), transform(json!({"moveH": 100, "copies": 1})), halved()]);
    let art = crate::evaluate_container(None, &twice).unwrap();
    let want = [Rect::new(47.25, 0.0, 184.75, 50.0), Rect::new(0.0, 0.0, 275.0, 50.0)];
    assert!(rects_close(&copy_bounds(&art), &want), "{:?}", copy_bounds(&art));
    let turned = own_fill(vec![shadow(10.0, 0.0, 4.0), halved(), transform(json!({"rotate": 90}))]);
    assert_eq!(crate::outer_effects(&turned).len(), 3);
    let art = crate::evaluate_container(None, &turned).unwrap();
    assert_eq!(shadows_in(&art).len(), 1, "{:?}", shadows_in(&art));
}

/// A second Transform effect copies the copies of a filled Shaper group that carry crop marks, also without
/// an id.
#[test]
fn a_second_transform_copies_a_filled_shaper_group_with_marks() {
    for id in [310, 0] {
        let effects = vec![
            shadow(10.0, 0.0, 4.0),
            fx(crate::CROP_MARKS, json!({})),
            transform(json!({"moveH": 300, "copies": 1})),
            transform(json!({"moveV": 200, "copies": 1})),
        ];
        let mut g = shaper(310, effects);
        g.appearance.items = Appearance::basic(Paint::solid(Color::rgb(0.0, 0.0, 1.0)), Paint::None, 0.0).items;
        g.id = NodeId(id);
        let art = crate::evaluate_container(None, &g).unwrap();
        assert_eq!(art.children().map(Vec::len), Some(2), "id {id}");
        assert_eq!(shadows_in(&art).len(), 4, "id {id}");
    }
}

/// The art of a 3D effect on a Shaper group is no Shaper group, so its bounds take in its first
/// piece, and a Transform effect listed after the 3D effect keeps every piece.
#[test]
fn a_shaper_groups_3d_art_keeps_its_first_piece() {
    for id in ["threeD.extrude", "threeD.revolve"] {
        let g = shaper(330, vec![fx(id, json!({})), transform(json!({"moveH": 100}))]);
        let art = crate::solids::solid_art(&g).or_else(|| crate::revolve::revolve_art(&g)).unwrap();
        assert!(art.extras().shaper.is_none(), "{id}");
        let pieces = art.children().unwrap().len();
        assert!(pieces > 0, "{id}");
        let moved = crate::evaluate_container(None, &art).unwrap();
        assert_eq!(moved.children().unwrap().len(), pieces, "{id}");
    }
}

/// A Pathfinder effect on a Shaper group, or on a group that holds one, combines the faces and
/// leaves the original shapes out: the area the group removed stays empty.
#[test]
fn a_pathfinder_effect_leaves_out_a_shaper_groups_original_shapes() {
    let add = || fx("pathfinder.add", json!({}));
    let art = crate::evaluate_container(None, &shaper(280, vec![add()])).unwrap();
    let held = crate::evaluate_container(None, &group(290, vec![shaper(280, vec![])], vec![add()])).unwrap();
    for (what, art) in [("on the group", art), ("on a group that holds it", held)] {
        assert_eq!(shaper_leftovers(&art, 280), 0, "{what}");
        assert!(rects_close(art.geometric_bounds().as_slice(), &[Rect::new(0.0, 0.0, 75.0, 50.0)]), "{what}: {:?}", art.geometric_bounds());
        let mut removed = 0;
        art.walk(&mut |c| removed += c.path_data().map_or(0, |p| p.to_bezpath().winding(Point::new(37.5, 25.0)).abs()));
        assert_eq!(removed, 0, "{what}: nothing paints between the faces");
    }
}

/// The copies of a Shaper group without a fill or stroke of its own stop at the effect budget by
/// what the group draws: original shapes of 30,000 segments take none of it, so all 200 copies of
/// its faces are made, each with its shadow.
#[test]
fn a_shaper_groups_original_shapes_take_none_of_the_budget_of_its_copies() {
    let mut g = shaper(300, vec![shadow(1.0, 0.5, 0.0), transform(json!({"moveV": 60, "copies": 200}))]);
    if let Some(first) = g.children_mut().and_then(|ch| ch.first_mut()) {
        *first = Arc::new(group(301, vec![path_node(302, wavy(30_000), vec![])], vec![]));
    }
    let art = crate::evaluate_container(None, &g).unwrap();
    assert_eq!(paths_in(&art), 402);
    assert_eq!(shadows_in(&art).len(), 201);
}

/// A layer's ruler guides stay once above the copies of its Transform effect, and carry no shadow.
#[test]
fn a_layers_guides_stay_once_above_copies_that_carry_its_shadow() {
    let guide = Node::new(NodeId(152), vectorcraft_doc::NodeKind::RulerGuide { vertical: true, pos: 3.0, angle: 0.0, artboard: None });
    let l = layer(150, vec![square(151, vec![]), guide], vec![shadow(10.0, 0.0, 0.0), transform(json!({"moveH": 100, "copies": 2}))]);
    let art = crate::evaluate_container(None, &l).unwrap();
    let ch = art.children().unwrap();
    assert_eq!(ch.len(), 4, "three copies, then the guide");
    assert!(ch[3].is_ruler_guide() && ch.iter().filter(|c| c.is_ruler_guide()).count() == 1);
    assert_eq!(shadows_in(&art).len(), 3);
}

/// The bounds of every node with `id` under `art`, in order.
fn bounds_of(art: &Node, id: u64) -> Vec<Rect> {
    let mut out = vec![];
    art.walk(&mut |m| {
        if m.id == NodeId(id)
            && let Some(b) = m.geometric_bounds()
        {
            out.push(b);
        }
    });
    out
}

fn rects_near(a: &[Rect], b: &[Rect]) -> bool {
    let near = |p: f64, q: f64| (p - q).abs() < 1e-6;
    a.len() == b.len() && a.iter().zip(b).all(|(p, q)| near(p.x0, q.x0) && near(p.y0, q.y0) && near(p.x1, q.x1) && near(p.y1, q.y1))
}

/// A group with a fill of its own and only a shadow before its copying Transform effect applies
/// its members' own effects before it copies them, as a group without a fill does: a member's own
/// move is turned with each copy.
#[test]
fn a_painted_groups_copies_take_their_members_own_effects_first() {
    let members = || vec![square(171, vec![transform(json!({"moveH": 40}))]), square(172, vec![])];
    let effects = || vec![shadow(10.0, 0.0, 0.0), transform(json!({"rotate": 90, "copies": 1}))];
    let plain = crate::evaluate_container(None, &group(170, members(), effects())).unwrap();
    let mut painted = group(170, members(), effects());
    *painted.appearance = Appearance::basic(Paint::solid(Color::rgb(0.0, 0.0, 1.0)), Paint::None, 0.0);
    painted.appearance.effects = effects();
    let art = crate::evaluate_container(None, &painted).unwrap();
    let (want, got) = (bounds_of(&plain, 171), bounds_of(&art, 171));
    assert!(!want.is_empty());
    assert!(rects_near(&got, &want), "{got:?} {want:?}");
}

/// A layer's copies are made about the bounds of its visible members and the shadow listed before
/// the Transform effect, as the layer measures them: a hidden member does not move the center that
/// a reflected copy turns about.
#[test]
fn a_layers_copies_leave_its_hidden_members_out_of_their_reference() {
    let mut hidden = path_node(182, shapes::rectangle(Rect::new(1000.0, 0.0, 1050.0, 50.0)), vec![]);
    hidden.visible = false;
    let l = layer(180, vec![square(181, vec![]), hidden], vec![shadow(10.0, 0.0, 0.0), transform(json!({"reflectX": true, "copies": 1}))]);
    let art = crate::evaluate_container(None, &l).unwrap();
    let got = bounds_of(&art, 181);
    // The square and its shadow fill 0..60, so the copy, the lowest, is reflected about 30.
    assert!(rects_near(&got, &[Rect::new(10.0, 0.0, 60.0, 50.0), Rect::new(0.0, 0.0, 50.0, 50.0)]), "{got:?}");
}

/// A shadow carried by the copies of an earlier copying Transform effect of a group turns with each
/// copy of a later one, drawn and baked.
#[test]
fn a_groups_later_copying_transform_turns_the_shadows_of_earlier_copies() {
    let g = || {
        group(
            190,
            vec![square(191, vec![])],
            vec![shadow(10.0, 0.0, 0.0), transform(json!({"moveH": 100, "copies": 1})), transform(json!({"rotate": 90, "copies": 1}))],
        )
    };
    let want = [(0.0, -10.0), (0.0, -10.0), (10.0, 0.0), (10.0, 0.0)];
    let art = crate::evaluate_container(None, &g()).unwrap();
    assert!(near(&shadows_in(&art), &want), "{:?}", shadows_in(&art));
    let b = baked(g());
    assert!(near(&shadows_in(&b), &want), "baked {:?}", shadows_in(&b));
}

/// A group holding type whose Transform effect only moves its copies, baked for export, gives each
/// copy the shadow listed before that effect, as the canvas draws it, rather than keeping the type
/// as type under one shadow around all the copies. Built without fonts, type lays out no glyphs
/// and the test is skipped.
#[test]
fn a_baked_group_with_type_keeps_a_shadow_on_each_copy() {
    use vectorcraft_doc::text::{CharStyle, TextObject};
    let style = CharStyle { size: 40.0, fill: Paint::solid(Color::BLACK), ..Default::default() };
    let words = Node::new(NodeId(161), vectorcraft_doc::NodeKind::Text(Box::new(TextObject::point(Point::new(5.0, 60.0), "IIII", style))));
    if !fonts() {
        eprintln!("skipped: built without fonts (enable vectorcraft-text's bundled-fonts to run it)");
        return;
    }
    assert!(crate::outline_text(&words).is_some_and(|o| paths_in(&o) > 0), "the type outlines to paths");
    let g = group(160, vec![words, square(162, vec![])], vec![shadow(10.0, 0.0, 0.0), transform(json!({"moveH": 150, "copies": 1}))]);
    let b = baked(g);
    assert!(near(&shadows_in(&b), &[(10.0, 0.0), (10.0, 0.0)]), "{:?}", shadows_in(&b));
}

/// The Transform effects inside a group apply before the group's: a member's own turn of 90°
/// applies to its shadow before the group's uneven scale does, for the member's own shadow, its
/// fill's shadow, and the shadow of a member of a nested group that has the turn.
#[test]
fn a_groups_transform_applies_after_its_members_own() {
    let turn = || transform(json!({"rotate": 90}));
    let uneven = || transform(json!({"scaleH": 200, "scaleV": 100}));
    // Turned first, (10, 0) goes to (0, -10), which the scale leaves; scaled first, it would be (0, -20).
    let want = (0.0, -10.0);
    let own = group(30, vec![square(31, vec![shadow(10.0, 0.0, 0.0), turn()])], vec![uneven()]);
    let art = crate::evaluate_container(None, &own).unwrap();
    assert!(near(&shadows_in(&art), &[want]), "own: {:?}", shadows_in(&art));
    let mut on_fill = fill_square(33, vec![shadow(10.0, 0.0, 0.0)]);
    on_fill.appearance.effects = vec![turn()];
    let art = crate::evaluate_container(None, &group(32, vec![on_fill], vec![uneven()])).unwrap();
    // The member is drawn as its art: a group with its id holding the turned square.
    let filled = node_in(&art, 33).children().and_then(|ch| ch.first().map(|c| (**c).clone())).unwrap();
    assert!(near(&[fill_shadow(&filled)], &[want]), "fill: {:?}", fill_shadow(&filled));
    let nested = group(34, vec![group(35, vec![square(36, vec![shadow(10.0, 0.0, 0.0)])], vec![turn()])], vec![uneven()]);
    let art = crate::evaluate_container(None, &nested).unwrap();
    assert!(near(&shadows_in(&art), &[want]), "nested: {:?}", shadows_in(&art));
}

/// An object's Transform effect transforms the raster effects of its fills and strokes with the
/// art, whatever its options: drawn, drawn through the art an option makes, and baked. For one that
/// makes copies, see [`each_copy_of_an_objects_transform_carries_its_fills_or_strokes_shadow`].
#[test]
fn an_objects_transform_moves_its_fills_shadows() {
    let cases = [
        (json!({"scaleH": 200, "scaleV": 100}), (20.0, 10.0)),
        (json!({"scaleH": 200, "scaleV": 100, "strokes": true}), (20.0, 10.0)),
        (json!({"rotate": 90, "patterns": true}), (10.0, -10.0)),
        (json!({"rotate": 90, "strokes": true}), (10.0, -10.0)),
    ];
    for (params, want) in cases {
        let mut n = fill_square(40, vec![shadow(10.0, 10.0, 0.0)]);
        n.appearance.effects = vec![transform(params.clone())];
        if crate::has_transform_art(&n) {
            let art = crate::reshape(None, &n, None).unwrap();
            let drawn = shadows_in(&art);
            assert!(!drawn.is_empty() && near(&drawn, &vec![want; drawn.len()]), "{params}: drawn {drawn:?}");
        } else {
            assert!(near(&[fill_shadow(&n)], &[want]), "{params}: drawn {:?}", fill_shadow(&n));
        }
        let mut d = Document::new(800.0, 800.0);
        let layer = d.layers[0].id;
        d.raise_next_id(10_000);
        d.insert(Some(layer), 0, n).unwrap();
        let baked = bake_document(&d).unwrap();
        let drawn = shadows_in(baked.node(NodeId(40)).unwrap());
        assert!(!drawn.is_empty() && near(&drawn, &vec![want; drawn.len()]), "{params}: baked {drawn:?}");
    }
}

/// A 10 pt image at the origin with `effects`.
fn image(id: u64, effects: Vec<Effect>) -> Node {
    let mut n = Node::new(
        NodeId(id),
        vectorcraft_doc::NodeKind::Image(Box::new(vectorcraft_doc::ImageObject {
            key: "k".into(),
            width: 10,
            height: 10,
            xf: craft_geom::Affine::IDENTITY,
            link: None,
            placement: Default::default(),
            pixels: None,
        })),
    );
    n.appearance.effects = effects;
    n
}

/// A group's Transform effect transforms, with Scale Strokes & Effects off or on, the raster
/// effects that a member's own Transform effect with copies holds back: they keep their value
/// through the member's effect and transform with the group's. That holds for a shadow listed
/// before the member's copying effect (which each copy carries), one listed after it, a fill's
/// shadow under it, the shadow of a member of a nested group with such an effect, and an image's
/// shadow.
#[test]
fn a_groups_transform_moves_the_shadows_its_members_copies_hold_back() {
    let copies = || transform(json!({"moveH": 60, "copies": 1}));
    // Halved and turned 90° counterclockwise on screen, (10, 10) goes to (5, -5).
    let want = (5.0, -5.0);
    for strokes in [false, true] {
        let mut on_fill = fill_square(73, vec![shadow(10.0, 10.0, 0.0)]);
        on_fill.appearance.effects = vec![copies()];
        let members = vec![
            square(71, vec![shadow(10.0, 10.0, 0.0), copies()]),
            square(72, vec![copies(), shadow(10.0, 10.0, 0.0)]),
            on_fill,
            group(74, vec![square(75, vec![shadow(10.0, 10.0, 0.0)])], vec![copies()]),
            image(76, vec![shadow(10.0, 10.0, 0.0)]),
        ];
        let g = group(70, members, vec![transform(json!({"scaleH": 50, "scaleV": 50, "rotate": 90, "strokes": strokes}))]);
        let art = crate::evaluate_container(None, &g).unwrap();
        for id in [71, 72, 73, 75, 76] {
            let drawn = shadows_in(&node_in(&art, id));
            // The copies of 71 and 73 each carry the shadow, the object's or its fill's.
            let wanted = if matches!(id, 71 | 73) { vec![want, want] } else { vec![want] };
            assert!(near(&drawn, &wanted), "Scale Strokes & Effects {strokes}: {id} {drawn:?}");
        }
    }
}

/// In a group with a geometry effect, each copy that a member's own Transform effect makes carries
/// the shadow of the member's fill scaled with it, as it does outside a group, with a linked
/// opacity mask or without a mask.
#[test]
fn a_members_own_copies_each_carry_its_fills_shadow_in_a_reshaped_group() {
    for masked in [false, true] {
        let mut member = fill_square(77, vec![shadow(10.0, 10.0, 0.0)]);
        member.appearance.effects = vec![transform(json!({"scaleH": 50, "scaleV": 50, "moveH": 100, "copies": 1}))];
        if masked {
            member.extras_mut().mask = Some(Box::new(vectorcraft_doc::OpacityMask::new(square(78, vec![]), true)));
        }
        let art = crate::evaluate_container(None, &group(79, vec![member], vec![transform(json!({"moveH": 20}))])).unwrap();
        let drawn = shadows_in(&node_in(&art, 77));
        assert!(near(&drawn, &[(5.0, 5.0), (10.0, 10.0)]), "masked: {masked}: {drawn:?}");
    }
}

/// A group's Transform effect transforms the raster effects in the art of a member's linked opacity
/// mask with the member, a path's or an image's, with Scale Strokes & Effects off or on.
#[test]
fn a_groups_transform_moves_the_shadow_in_a_members_mask() {
    let masked = |mut n: Node, id: u64| {
        n.extras_mut().mask = Some(Box::new(vectorcraft_doc::OpacityMask::new(square(id, vec![shadow(10.0, 10.0, 0.0)]), true)));
        n
    };
    for strokes in [false, true] {
        let params = json!({"scaleH": 50, "scaleV": 50, "rotate": 90, "strokes": strokes});
        let g = group(80, vec![masked(square(81, vec![]), 82), masked(image(83, vec![]), 84)], vec![transform(params)]);
        let art = crate::evaluate_container(None, &g).unwrap();
        for id in [81, 83] {
            let member = node_in(&art, id);
            let mask = member.extras().mask.as_deref().unwrap();
            assert!(near(&shadows_in(&mask.art), &[(5.0, -5.0)]), "Scale Strokes & Effects {strokes}: {id} {:?}", shadows_in(&mask.art));
        }
    }
}

/// A group's Transform effect transforms the shadows of its members' fills that carry a Transform
/// effect of their own with Scale Strokes & Effects on, with the group's Scale Strokes & Effects off
/// or on: a shadow listed after the fill's Transform effect keeps its value through that effect and
/// transforms with the group's, and one listed before it follows the fill's Transform effect and
/// then the group's. Drawn through each member's art.
#[test]
fn a_groups_transform_moves_its_members_fills_shadows_beside_their_own_transform() {
    let scaled = || transform(json!({"scaleH": 200, "scaleV": 200, "strokes": true}));
    // Halved and turned 90° counterclockwise on screen, (10, 10) goes to (5, -5); doubled first by
    // the fill's own Transform effect, it goes to (10, -10).
    let cases = [(91, vec![scaled(), shadow(10.0, 10.0, 0.0)], (5.0, -5.0)), (92, vec![shadow(10.0, 10.0, 0.0), scaled()], (10.0, -10.0))];
    for strokes in [false, true] {
        let members = cases.iter().map(|(id, effects, _)| fill_square(*id, effects.clone())).collect();
        let g = group(90, members, vec![transform(json!({"scaleH": 50, "scaleV": 50, "rotate": 90, "strokes": strokes}))]);
        let art = crate::evaluate_container(None, &g).unwrap();
        for (id, _, want) in &cases {
            let member = node_in(&art, *id);
            // The member is drawn as its art, its fill's own Transform effect applied.
            let drawn = shadows_in(&member);
            assert!(!drawn.is_empty() && near(&drawn, &vec![*want; drawn.len()]), "Scale Strokes & Effects {strokes}: {id} {drawn:?}");
        }
    }
}

/// A closed path of `n` curves along the x axis, 2 pt apart, each drawn with 14 lines at 1 px/pt
/// and with 425 once scaled 1000 times ([`crate::util::line_estimate`]).
fn wavy(n: usize) -> PathData {
    let anchors = (0..=n)
        .map(|i| {
            let x = 2.0 * i as f64;
            Anchor::with_handles(Point::new(x, 0.0), Point::new(x - 0.5, -20.0), Point::new(x + 0.5, 20.0))
        })
        .collect();
    PathData::single(SubPath::new(anchors, true))
}

/// A red path `id` along `path` with object effects `effects`.
fn path_node(id: u64, path: PathData, effects: Vec<Effect>) -> Node {
    let mut n = Node::path(NodeId(id), path, Appearance::basic(Paint::solid(Color::rgb(1.0, 0.0, 0.0)), Paint::None, 0.0));
    n.appearance.effects = effects;
    n
}

/// A Transform effect scaling 1000 times.
fn thousandfold() -> Effect {
    transform(json!({"scaleH": 100000, "scaleV": 100000}))
}

/// `n` baked on its own ([`bake_document`]).
fn baked(n: Node) -> Node {
    let id = n.id;
    let mut d = Document::new(800.0, 800.0);
    let layer = d.layers[0].id;
    d.insert(Some(layer), 0, n).unwrap();
    super::store_empty_files(&mut d);
    bake_document(&d).unwrap().node(id).unwrap().clone()
}

/// A Transform effect whose result passes the 8 million lines of the effect budget is left out, so
/// the art stays where it is, and the shadow before it keeps its offset and blur with it: drawn,
/// baked for export, and once shown after baking when it is hidden. One within the budget moves
/// and scales both.
#[test]
fn a_transform_past_the_line_budget_moves_the_art_with_its_shadow() {
    let path = wavy(30_000);
    assert!(Budget::EFFECTS.fits(Budget::of(&path)), "{:?}", Budget::of(&path));
    let candidate = Budget::of(&path.transformed(Affine::scale(1000.0)));
    assert!(candidate.lines > MAX_EFFECT_LINES, "{candidate:?}");
    let b = path.bounds().unwrap();
    let n = path_node(30, path.clone(), vec![shadow(10.0, 5.0, 4.0), thousandfold()]);
    let (g, carry) = apply_geometry_carrying(&n.appearance.effects, &path, b, &GeomContext::of(&n));
    assert_eq!(g, path, "the art stays where it is");
    assert!(carry.skipped());
    let mut drawn = n.appearance.effects.clone();
    carry.hide_skipped(&mut drawn);
    assert!(close(drawn_shadow(&drawn), (10.0, 5.0, 4.0)), "drawn {:?}", drawn_shadow(&drawn));
    let out = baked(n.clone());
    assert_eq!(out.geometric_bounds(), Some(b));
    assert!(close(drawn_shadow(&out.appearance.effects), (10.0, 5.0, 4.0)), "baked {:?}", drawn_shadow(&out.appearance.effects));
    // A hidden shadow keeps its values too, once shown.
    let mut hidden = shadow(10.0, 5.0, 4.0);
    hidden.visible = false;
    let out = baked(path_node(31, path.clone(), vec![hidden, thousandfold()]));
    let mut shown = out.appearance.effects.clone();
    shown.iter_mut().for_each(|e| e.visible = true);
    assert!(close(drawn_shadow(&shown), (10.0, 5.0, 4.0)), "shown {:?}", drawn_shadow(&shown));
    // A fill's own shadow before its own Transform effect stays too.
    let mut fill = path_node(35, path.clone(), vec![]);
    if let Some(item) = fill.appearance.items.first_mut() {
        *item.effects_mut() = vec![shadow(10.0, 5.0, 4.0), thousandfold()];
    }
    let out = baked(fill);
    assert!(near(&shadows_in(&out), &[(10.0, 5.0)]), "baked fill {:?}", shadows_in(&out));
    // Within the budget, both move.
    let doubled = path_node(32, path.clone(), vec![shadow(10.0, 5.0, 4.0), transform(json!({"scaleH": 200, "scaleV": 200}))]);
    let (g, carry) = apply_geometry_carrying(&doubled.appearance.effects, &path, b, &GeomContext::of(&doubled));
    assert!(g != path && !carry.skipped());
    let out = baked(doubled);
    assert!(close(drawn_shadow(&out.appearance.effects), (20.0, 10.0, 8.0)), "baked {:?}", drawn_shadow(&out.appearance.effects));
}

/// The art of a path whose Transform effect is left out past the budget ([`crate::shape_art`],
/// as a group's or a mask's member is drawn) keeps the object's shadow and its fill's shadow with
/// their own offsets.
#[test]
fn the_shape_art_of_a_skipped_transform_keeps_its_shadows() {
    let mut n = path_node(34, wavy(30_000), vec![shadow(10.0, 5.0, 4.0), thousandfold()]);
    if let Some(item) = n.appearance.items.first_mut() {
        *item.effects_mut() = vec![shadow(1.0, 0.5, 0.0)];
    }
    let art = crate::shape_art(None, &n, None).unwrap();
    assert!(near(&shadows_in(&art), &[(10.0, 5.0), (1.0, 0.5)]), "{:?}", shadows_in(&art));
}

/// The same goes for a symbol instance, also with a Pathfinder effect listed first, which its art does
/// not have.
#[test]
fn the_shape_art_of_an_instances_skipped_transform_keeps_its_shadow() {
    let mut d = Document::new(800.0, 800.0);
    d.symbols.push(Symbol { name: "Wavy".into(), art: Arc::new(path_node(35, wavy(30_000), vec![])), dynamic: false });
    let hook = |c: &Node| crate::outline_object(Some(&d), c);
    for first in [vec![], vec![fx("pathfinder.add", json!({}))]] {
        let mut n = Node::new(NodeId(36), NodeKind::SymbolInstance { symbol: "Wavy".into(), xf: Affine::IDENTITY });
        n.appearance.effects = [first, vec![shadow(10.0, 5.0, 4.0), thousandfold()]].concat();
        let art = crate::shape_art(Some(&d), &n, Some(&hook)).unwrap();
        assert!(near(&shadows_in(&art), &[(10.0, 5.0)]), "{:?}", shadows_in(&art));
        assert!(!art.appearance.effects.iter().any(|e| e.id == "pathfinder.add"));
    }
}

/// A path whose own Transform effect is left out past the budget, in a group whose geometry effect
/// (a move, which leaves offsets as they are) runs after its members' own, is drawn with its shadow
/// at its own offset; one within the budget scales the shadow with the path.
#[test]
fn a_members_skipped_transform_keeps_its_shadow_under_its_groups_effects() {
    for (last, want) in [(thousandfold(), (10.0, 5.0)), (transform(json!({"scaleH": 200, "scaleV": 200})), (20.0, 10.0))] {
        let member = path_node(38, wavy(30_000), vec![shadow(10.0, 5.0, 4.0), last.clone()]);
        let g = group(37, vec![member], vec![transform(json!({"moveH": 5, "moveV": 5}))]);
        let art = crate::evaluate_container(None, &g).unwrap();
        assert!(near(&shadows_in(&node_in(&art, 38)), &[want]), "{last:?}: {:?}", shadows_in(&node_in(&art, 38)));
    }
}

/// Of two Transform effects after a shadow, the shadow follows only the ones that ran: the first
/// left out past the budget, or hidden, and the second within it; and both when the first's
/// result is exactly at the limit.
#[test]
fn only_transforms_that_ran_move_a_preceding_shadow() {
    let circle = shapes::ellipse(Rect::new(0.0, 0.0, 100.0, 100.0));
    let b = circle.bounds().unwrap();
    let doubled = Budget::of(&circle.transformed(Affine::scale(2.0))).lines;
    assert!(doubled > Budget::of(&circle).lines);
    let run = |effects: &[Effect], lines: usize| {
        let mut carry = Carry::default();
        apply_geometry_carrying_within(effects, &circle, b, &GeomContext::default(), Budget { anchors: 1000, lines }, Some(&mut carry));
        let mut drawn = effects.to_vec();
        carry.hide_skipped(&mut drawn);
        drawn_shadow(&drawn)
    };
    let effects = vec![shadow(10.0, 0.0, 4.0), transform(json!({"scaleH": 200, "scaleV": 200})), transform(json!({"rotate": 90}))];
    // Turned 90° counterclockwise on screen, (10, 0) goes to (0, -10).
    let only_turned = run(&effects, doubled - 1);
    assert!(only_turned.0.abs() < 1e-9 && (only_turned.1 + 10.0).abs() < 1e-9 && (only_turned.2 - 4.0).abs() < 1e-9, "{only_turned:?}");
    let both = run(&effects, doubled);
    assert!(both.0.abs() < 1e-9 && (both.1 + 20.0).abs() < 1e-9 && (both.2 - 8.0).abs() < 1e-9, "{both:?}");
    let mut hidden = effects.clone();
    hidden[1].visible = false;
    let turned = run(&hidden, doubled);
    assert!(turned.0.abs() < 1e-9 && (turned.1 + 10.0).abs() < 1e-9 && (turned.2 - 4.0).abs() < 1e-9, "{turned:?}");
}

/// A Transform effect left out past the budget does not move the reference point of the one after
/// it: the shadow before both counts at its own offset, whether it is listed or stored on the
/// Transform effects ([`crate::pin_transforms`]).
#[test]
fn a_skipped_transform_leaves_the_next_ones_reference_point() {
    let circle = shapes::ellipse(Rect::new(0.0, 0.0, 100.0, 100.0));
    let b = circle.bounds().unwrap();
    let doubled_lines = Budget::of(&circle.transformed(Affine::scale(2.0))).lines;
    let run = |effects: &[Effect], lines: usize| {
        let budget = Budget { anchors: 1000, lines };
        crate::geometry::apply_geometry_within(effects, &circle, b, &GeomContext::default(), budget).bounds().unwrap()
    };
    let mut n = path_node(43, circle.clone(), vec![shadow(10.0, 0.0, 0.0), doubled(), transform(json!({"reflectX": true}))]);
    let listed = n.appearance.effects.clone();
    crate::pin_transforms(&mut n);
    let stored: Vec<Effect> = n.appearance.effects.iter().filter(|e| crate::is_geometry(&e.id)).cloned().collect();
    assert_eq!((listed.len(), stored.len()), (3, 2));
    for (what, effects) in [("listed", listed), ("stored", stored)] {
        // Left out, the first leaves 0..100 and a shadow to 110: reflected about 55.
        let left = run(&effects, doubled_lines - 1);
        assert!(rects_near(&[left], &[Rect::new(10.0, 0.0, 110.0, 100.0)]), "{what}: {left:?}");
        // Doubled about (55, 50), -55..145 and a shadow to 165: reflected about 55 again.
        let both = run(&effects, doubled_lines);
        assert!(rects_near(&[both], &[Rect::new(-35.0, -50.0, 165.0, 150.0)]), "{what}: {both:?}");
    }
}

/// The same for a Transform effect that moves the image of a Rasterize effect listed after the one
/// left out, also when that image holds another placed image.
#[test]
fn a_skipped_transform_leaves_the_reference_point_of_a_placed_image() {
    let path = wavy(30_000);
    let b = path.bounds().unwrap();
    let geometry = |fx: &[Effect]| apply_geometry_carrying(fx, &path, b, &GeomContext::default());
    let rasterize = || fx(crate::RASTERIZE, json!({}));
    let reflect = || transform(json!({"reflectX": true}));
    let before = || vec![shadow(10.0, 0.0, 0.0), thousandfold(), rasterize()];
    // Reflected about the art and its shadow, 10 pt to the right, the art moves 10 pt to the right.
    let one = [before(), vec![reflect()]].concat();
    let nested = [before(), vec![transform(json!({"moveH": 5})), rasterize(), reflect()]].concat();
    for (what, effects, at, moved) in [("one image", one, 3, 10.0), ("an image in an image", nested, 5, 15.0)] {
        assert_eq!(super::stage_of(&effects, 1), Some(vec![at]), "{what}");
        let maps = super::places_of(&effects, &[at], &geometry, 1).unwrap();
        // The later image holds the one 5 pt to the right.
        let art = if at == 5 { b + Vec2::new(5.0, 0.0) } else { b };
        let placed: Vec<Rect> = maps.iter().map(|m| m.transform_rect_bbox(art)).collect();
        assert!(rects_near(&placed, &[b + Vec2::new(moved, 0.0)]), "{what}: {placed:?} {b:?}");
    }
}

/// The same in each pass that applies the effects of an object, a fill, a group or a 3D effect's
/// art: reflected left to right about the art and its shadow 10 pt to the right, the art moves 10
/// pt to the right.
#[test]
fn a_skipped_transform_leaves_the_next_ones_reference_point_in_every_pass() {
    let path = wavy(30_000);
    let b = path.bounds().unwrap();
    let moved = b + Vec2::new(10.0, 0.0);
    let after = |t: Effect, last: Value| vec![shadow(10.0, 0.0, 0.0), t, transform(last)];
    let fill = |effects: Vec<Effect>| {
        let mut n = path_node(44, path.clone(), vec![]);
        *n.appearance.items[0].effects_mut() = effects;
        n
    };
    let first_patterns = |t: Effect| [vec![transform(json!({"patterns": true}))], after(t, json!({"reflectX": true}))].concat();
    let large_patterns = transform(json!({"scaleH": 100000, "scaleV": 100000, "patterns": true}));
    let member = || path_node(45, path.clone(), vec![]);
    let reflected = || after(thousandfold(), json!({"reflectX": true}));
    let copied = || after(thousandfold(), json!({"reflectX": true, "copies": 1}));
    // The Transform effects store a shadow 10 pt to the right, and the one listed is 20 pt away.
    let kept = |copies: usize| {
        let stored = json!([shadow(10.0, 0.0, 0.0), thousandfold()]);
        let last = transform(json!({"reflectX": true, "copies": copies, "_rasterEffects": stored}));
        vec![shadow(20.0, 0.0, 0.0), thousandfold(), last]
    };
    let reshaped = |n: Node| crate::reshape(None, &n, None).unwrap();
    let instance_copies = {
        let mut n = Node::new(NodeId(47), NodeKind::SymbolInstance { symbol: "Wavy".into(), xf: Affine::IDENTITY });
        n.appearance.effects = kept(1);
        crate::reshape(None, &n, Some(&member())).unwrap()
    };
    let pinned = |mut n: Node| {
        crate::pin_transforms(&mut n);
        n
    };
    let evaluated = |effects: Vec<Effect>| crate::evaluate_container(None, &group(46, vec![member()], effects)).unwrap();
    let transforms_last = || vec![transform(json!({"scaleH": 100000, "scaleV": 100000, "patterns": true})), transform(json!({"reflectX": true}))];
    // Its own Transform effect left out, the fill's measures the fill's shadow at its own distance.
    let owned = {
        let mut n = fill(vec![shadow(10.0, 0.0, 0.0), transform(json!({"reflectX": true}))]);
        n.appearance.effects = vec![thousandfold()];
        n
    };
    let as_drawn = {
        let (effects, mut art) = (reflected(), group(46, vec![member()], vec![]));
        let fx: Vec<&Effect> = effects.iter().filter(|e| crate::is_geometry(&e.id)).collect();
        let drawn = art.clone();
        crate::reshape::reshape_leaves_as(&mut art, drawn, &fx, &effects, crate::reshape::ArtOf::MEMBERS, None);
        art
    };
    let cases = [
        ("a path", baked(path_node(44, path.clone(), reflected())), vec![moved]),
        ("a fill", baked(fill(reflected())), vec![moved]),
        (
            "a fill's last effect with Transform Patterns",
            reshaped(fill(after(thousandfold(), json!({"reflectX": true, "patterns": true})))),
            vec![moved],
        ),
        ("a fill's first effect with Transform Patterns", reshaped(fill(first_patterns(thousandfold()))), vec![moved]),
        ("a fill's first two effects with Transform Patterns", reshaped(fill(first_patterns(large_patterns))), vec![moved]),
        (
            "a fill's left out effect with Transform Patterns before the last",
            reshaped(fill([vec![shadow(10.0, 0.0, 0.0)], transforms_last()].concat())),
            vec![moved],
        ),
        ("a fill's stored list", reshaped(pinned(fill([vec![shadow(10.0, 0.0, 0.0)], transforms_last()].concat()))), vec![moved]),
        ("a fill of an object whose own effect is left out", baked(owned), vec![moved]),
        ("a group", evaluated(reflected()), vec![moved]),
        ("a 3D effect's art", as_drawn, vec![moved]),
        // The copy is the lowest.
        ("a path's copies", reshaped(path_node(44, path.clone(), copied())), vec![moved, b]),
        ("a group's copies", evaluated(copied()), vec![moved, b]),
        ("a path's copies, stored", reshaped(pinned(path_node(44, path.clone(), copied()))), vec![moved, b]),
        ("a path, another shadow stored", baked(path_node(44, path.clone(), kept(0))), vec![moved]),
        ("a path's copies, another shadow stored", reshaped(path_node(44, path.clone(), kept(1))), vec![moved, b]),
        ("a group's copies, another shadow stored", evaluated(kept(1)), vec![moved, b]),
        ("an instance's copies, another shadow stored", instance_copies, vec![moved, b]),
    ];
    for (what, art, want) in cases {
        let got = painted_bounds(&art);
        assert!(rects_near(&got, &want), "{what}: {got:?}, not {want:?}");
    }
}

/// The art of a symbol instance whose Transform effect is left out past the budget carries no
/// visible Pathfinder effect of the instance either, and the shadow is drawn at its own offset.
#[test]
fn a_skipped_transform_leaves_the_pathfinder_effect_off_an_instances_art() {
    let mut n = Node::new(NodeId(48), NodeKind::SymbolInstance { symbol: "Wavy".into(), xf: Affine::IDENTITY });
    n.appearance.effects = vec![shadow(10.0, 5.0, 4.0), thousandfold(), fx("pathfinder.add", json!({}))];
    let art = crate::reshape(None, &n, Some(&path_node(45, wavy(30_000), vec![]))).unwrap();
    let ids: Vec<&str> = art.appearance.effects.iter().map(|e| e.id.as_str()).collect();
    assert_eq!(ids, ["stylize.dropShadow"]);
    assert!(close(drawn_shadow(&art.appearance.effects), (10.0, 5.0, 4.0)), "on the art {:?}", drawn_shadow(&art.appearance.effects));
    let drawn = crate::drawn_outer_effects(&n, &art);
    assert!(close(drawn_shadow(&drawn), (10.0, 5.0, 4.0)), "drawn {:?}", drawn_shadow(&drawn));
}

/// The shadow of a group whose Transform effect is left out past the budget is drawn at its own
/// offset when the group has a Pathfinder effect too, hidden or not, which its art does not carry.
#[test]
fn a_skipped_transform_keeps_the_shadow_of_a_group_with_a_pathfinder_effect() {
    let add = |visible| Effect { visible, ..fx("pathfinder.add", json!({})) };
    let with = |visible| group(46, vec![path_node(45, wavy(30_000), vec![])], vec![shadow(10.0, 5.0, 4.0), thousandfold(), add(visible)]);
    let hidden = with(false);
    let art = crate::evaluate_container(None, &hidden).unwrap();
    let ids: Vec<&str> = art.appearance.effects.iter().map(|e| e.id.as_str()).collect();
    assert_eq!(ids, ["stylize.dropShadow"]);
    for (what, n) in [("hidden", hidden), ("visible", with(true))] {
        let drawn = crate::drawn_outer_effects(&n, &art);
        assert!(close(drawn_shadow(&drawn), (10.0, 5.0, 4.0)), "{what}: {:?}", drawn_shadow(&drawn));
    }
}

/// A fill's own Transform effect left out past the budget, after a Transform effect of that fill
/// that makes it a piece of its own (Transform Patterns), leaves the piece and the shadow before it
/// as they were. One within the budget scales both.
#[test]
fn a_skipped_item_transform_keeps_its_shadow() {
    let path = wavy(30_000);
    let b = path.bounds().unwrap();
    for (last, want) in [(thousandfold(), (10.0, 5.0)), (transform(json!({"scaleH": 200, "scaleV": 200})), (20.0, 10.0))] {
        let mut n = path_node(33, path.clone(), vec![]);
        if let Some(item) = n.appearance.items.first_mut() {
            *item.effects_mut() = vec![transform(json!({"patterns": true})), shadow(10.0, 5.0, 4.0), last.clone()];
        }
        let art = crate::reshape(None, &n, None).unwrap();
        assert!(near(&shadows_in(&art), &[want]), "{last:?}: {:?}", shadows_in(&art));
        if want == (10.0, 5.0) {
            assert_eq!(art.geometric_bounds(), Some(b), "the piece stays where it is");
        }
        // The same with the Transform effect before the one that makes the piece.
        let mut n = path_node(36, path.clone(), vec![]);
        if let Some(item) = n.appearance.items.first_mut() {
            *item.effects_mut() = vec![shadow(10.0, 5.0, 4.0), last.clone(), transform(json!({"patterns": true}))];
        }
        let art = crate::reshape(None, &n, None).unwrap();
        assert!(near(&shadows_in(&art), &[want]), "{last:?} first: {:?}", shadows_in(&art));
    }
}

/// A group's Transform effect moves each member's shadow as it moves that member: the member whose
/// result would pass what the budget leaves keeps its shape and its shadow, and the other takes
/// both.
#[test]
fn a_group_transform_follows_only_the_members_it_moved() {
    let small = path_node(41, shapes::rectangle(Rect::new(0.0, 0.0, 10.0, 10.0)), vec![shadow(1.0, 0.5, 0.0)]);
    let large = path_node(42, wavy(30_000), vec![shadow(1.0, 0.5, 0.0)]);
    let g = group(40, vec![small, large], vec![thousandfold()]);
    let art = crate::evaluate_container(None, &g).unwrap();
    assert!(near(&shadows_in(&node_in(&art, 41)), &[(1000.0, 500.0)]), "{:?}", shadows_in(&node_in(&art, 41)));
    assert!(near(&shadows_in(&node_in(&art, 42)), &[(1.0, 0.5)]), "{:?}", shadows_in(&node_in(&art, 42)));
}

/// A Transform effect that makes copies, or has Transform Objects off, keeps its own rule for the
/// shadow before it, past the budget or not: the shadow stays as it is, and the pass does not
/// report it as left out.
#[test]
fn copying_and_object_disabled_transforms_keep_their_existing_shadow_rules() {
    let path = wavy(30_000);
    let b = path.bounds().unwrap();
    for t in [
        transform(json!({"scaleH": 100000, "scaleV": 100000, "copies": 1})),
        transform(json!({"scaleH": 100000, "scaleV": 100000, "objects": false})),
    ] {
        let effects = vec![shadow(10.0, 5.0, 4.0), t.clone()];
        let (_, carry) = apply_geometry_carrying(&effects, &path, b, &GeomContext::default());
        assert!(!carry.skipped(), "{t:?}");
        assert!(close(drawn_shadow(&effects), (10.0, 5.0, 4.0)), "{t:?}: {:?}", drawn_shadow(&effects));
    }
}

/// The blur of every Drop Shadow drawn on `n` and the nodes under it, in the order of
/// [`shadows_in`].
fn shadow_blurs_in(n: &Node) -> Vec<f64> {
    let mut out = vec![];
    n.walk(&mut |m| {
        let lists = std::iter::once(&m.appearance.effects).chain(m.appearance.items.iter().map(|i| i.effects()));
        for list in lists {
            for r in raster_effects(list) {
                if let RasterFx::DropShadow { blur, .. } = r {
                    out.push(blur);
                }
            }
        }
    });
    out
}

/// How many paths `n` holds.
fn paths_in(n: &Node) -> usize {
    let mut count = 0;
    n.walk(&mut |m| count += usize::from(matches!(m.kind, vectorcraft_doc::NodeKind::Path { .. })));
    count
}

/// A Transform effect that makes copies gives each copy the shadow listed before it, moved, turned,
/// reflected and scaled with that copy, the last copy lowest: drawn, expanded and baked. The object
/// itself keeps the shadow as it is, and paints none around all of them. With Scale Strokes &
/// Effects on, the shadow is not scaled a second time.
#[test]
fn each_copy_of_a_transform_effect_carries_the_shadow_listed_before_it() {
    let cases = [
        (json!({"moveH": 100, "copies": 2}), vec![(10.0, 0.0), (10.0, 0.0), (10.0, 0.0)], vec![4.0, 4.0, 4.0]),
        // A turn of 90° counterclockwise on screen takes an offset to the right to one upward.
        (json!({"rotate": 90, "copies": 2}), vec![(-10.0, 0.0), (0.0, -10.0), (10.0, 0.0)], vec![4.0, 4.0, 4.0]),
        (json!({"reflectX": true, "moveH": 100, "copies": 1}), vec![(-10.0, 0.0), (10.0, 0.0)], vec![4.0, 4.0]),
        (json!({"scaleH": 200, "scaleV": 200, "moveH": 100, "copies": 1}), vec![(20.0, 0.0), (10.0, 0.0)], vec![8.0, 4.0]),
        (json!({"scaleH": 200, "scaleV": 200, "moveH": 100, "copies": 1, "strokes": true}), vec![(20.0, 0.0), (10.0, 0.0)], vec![8.0, 4.0]),
        (json!({"scaleH": 200, "scaleV": 200, "moveH": 100, "copies": 1, "random": true}), vec![(10.0, 0.0), (10.0, 0.0)], vec![4.0, 4.0]),
    ];
    for (params, want, blurs) in cases {
        let n = square(91, vec![shadow(10.0, 0.0, 4.0), transform(params.clone())]);
        assert!(crate::has_transform_art(&n), "{params}");
        assert!(crate::outer_effects(&n).iter().all(|e| e.id != "stylize.dropShadow"), "{params}");
        let random = params["random"].as_bool().unwrap_or(false);
        for (how, art) in
            [("drawn", crate::reshape(None, &n, None).unwrap()), ("expanded", expand_outlined(None, &n, None).unwrap()), ("baked", baked(n.clone()))]
        {
            let drawn = shadows_in(&art);
            assert_eq!(paths_in(&art), want.len(), "{params}: {how} {art:?}");
            if random {
                // Random scales the copy by a share of the 200 %, and its shadow with it; the object
                // keeps its own.
                assert_eq!(drawn.len(), want.len(), "{params}: {how} {drawn:?}");
                assert!(near(&drawn[1..], &want[1..]), "{params}: {how} {drawn:?}");
                continue;
            }
            assert!(near(&drawn, &want), "{params}: {how} {drawn:?}");
            let b = shadow_blurs_in(&art);
            assert!(b.len() == blurs.len() && b.iter().zip(&blurs).all(|(x, y)| (x - y).abs() < 1e-9), "{params}: {how} blurs {b:?}");
        }
    }
}

/// A shadow listed after a Transform effect that makes copies paints once around all of them, and
/// one listed before it on each copy. A Transform effect that makes no copies, or has Transform
/// Objects off, leaves the object's shadows on the object.
#[test]
fn a_shadow_after_a_copying_transform_paints_once_around_the_copies() {
    let n = square(92, vec![shadow(10.0, 0.0, 0.0), transform(json!({"rotate": 90, "copies": 1})), shadow(0.0, 5.0, 0.0)]);
    let art = crate::reshape(None, &n, None).unwrap();
    assert!(near(&shadows_in(&art), &[(0.0, 5.0), (0.0, -10.0), (10.0, 0.0)]), "{:?}", shadows_in(&art));
    assert_eq!(crate::outer_effects(&n).len(), 2);
    for params in [json!({"rotate": 90}), json!({"rotate": 90, "copies": 1, "objects": false})] {
        let n = square(93, vec![shadow(10.0, 0.0, 0.0), transform(params.clone())]);
        assert!(!crate::has_transform_art(&n), "{params}");
        assert_eq!(crate::outer_effects(&n).len(), 2, "{params}");
    }
}

/// Copies that stop at the effect budget each keep their shadow: no copy goes without one, and no
/// shadow is left without its copy.
#[test]
fn copies_past_the_budget_each_keep_their_shadow() {
    let n = path_node(94, wavy(30_000), vec![shadow(1.0, 0.5, 0.0), transform(json!({"moveV": 50, "copies": 1000}))]);
    let art = crate::reshape(None, &n, None).unwrap();
    let paths = paths_in(&art);
    assert!(paths > 1 && paths < 1001, "{paths}");
    assert_eq!(shadows_in(&art).len(), paths);
}

fn crop_marks() -> Effect {
    fx(crate::CROP_MARKS, json!({}))
}

/// The bounds of each group of crop marks in `n`, in the order they are drawn.
fn marks_in(n: &Node) -> Vec<Rect> {
    let mut out = vec![];
    n.walk(&mut |m| {
        if m.name.as_deref() == Some(vectorcraft_doc::marks::TrimMarks::GROUP_NAME) {
            out.extend(m.geometric_bounds());
        }
    });
    out
}

/// What the crop marks around `r` reach, `scale` times their own size: 9 pt off, 18 pt long.
fn framed(r: Rect, scale: f64) -> Rect {
    r.inflate(27.0 * scale, 27.0 * scale)
}

/// The art of `n`, evaluated for the canvas.
fn evaluated(n: &Node) -> Node {
    let art = match n.kind {
        NodeKind::Group { .. } | NodeKind::Layer { .. } => crate::evaluate_container(None, n),
        _ => crate::reshape(None, n, None),
    };
    art.unwrap()
}

/// Crop Marks listed before a Transform effect that makes copies are drawn around each copy, moved,
/// turned and scaled with it, on a path, a group, a layer and a Shaper group, drawn and baked, with
/// or without a raster effect beside them. A shadow beside them, before or after them, is on the
/// object in each copy and not on its marks. The copies are placed about the object with its shadow
/// and without its marks, so the shadow, 10 pt to the right, moves a copy that is turned or scaled by
/// `beside`. No marks are left around the whole art.
#[test]
fn each_copy_of_a_transform_effect_carries_the_crop_marks_listed_before_it() {
    let cases = [
        (json!({"moveH": 300, "copies": 2}), vec![(600.0, 1.0), (300.0, 1.0), (0.0, 1.0)], 0.0, vec![(10.0, 0.0); 3]),
        (json!({"rotate": 180, "moveH": 300, "copies": 1}), vec![(300.0, 1.0), (0.0, 1.0)], 10.0, vec![(-10.0, 0.0), (10.0, 0.0)]),
        (json!({"scaleH": 200, "scaleV": 200, "moveH": 300, "copies": 1}), vec![(300.0, 2.0), (0.0, 1.0)], -5.0, vec![(20.0, 0.0), (10.0, 0.0)]),
    ];
    for (params, places, beside, offsets) in cases {
        for kind in ["path", "group", "layer", "shaper"] {
            for (listed, before) in [
                ("marks first", vec![crop_marks(), shadow(10.0, 0.0, 0.0)]),
                ("shadow first", vec![shadow(10.0, 0.0, 0.0), crop_marks()]),
                ("marks alone", vec![crop_marks()]),
            ] {
                let effects = [before, vec![transform(params.clone())]].concat();
                let n = match kind {
                    "path" => square(300, effects),
                    "group" => group(300, vec![square(301, vec![]), square(302, vec![])], effects),
                    "layer" => layer(300, vec![square(301, vec![]), square(302, vec![])], effects),
                    _ => shaper(300, effects),
                };
                let what = format!("{params}: {kind}, {listed}");
                assert!(!crate::has_outer_crop_marks(&n), "{what}");
                assert!(crate::crop_marks_art(None, &n).is_none(), "{what}");
                let width = if kind == "shaper" { 75.0 } else { 50.0 };
                let want: Vec<Rect> = places
                    .iter()
                    .map(|(x, k)| {
                        let r = Rect::new(0.0, 0.0, width, 50.0).inflate(width * (k - 1.0) / 2.0, 50.0 * (k - 1.0) / 2.0);
                        let x = if *x > 0.0 && listed != "marks alone" { x + beside } else { *x };
                        framed(r + Vec2::new(x, 0.0), *k)
                    })
                    .collect();
                let shadows = if listed == "marks alone" { vec![] } else { offsets.clone() };
                for (how, art) in [("drawn", evaluated(&n)), ("baked", baked(n.clone()))] {
                    let marks = marks_in(&art);
                    assert!(rects_near(&marks, &want), "{what}, {how}: {marks:?}, not {want:?}");
                    assert!(near(&shadows_in(&art), &shadows), "{what}, {how}: {:?}", shadows_in(&art));
                    art.walk(&mut |m| {
                        let on_marks = m.name.as_deref() == Some(vectorcraft_doc::marks::TrimMarks::GROUP_NAME);
                        assert!(!on_marks || shadows_in(m).is_empty(), "{what}, {how}: the marks cast no shadow");
                        assert!(!crate::has_crop_marks(m), "{what}, {how}: no Crop Marks are left");
                    });
                }
            }
        }
    }
}

/// Crop Marks listed after a Transform effect that makes copies are drawn once, around all the
/// copies, and those listed before it around each copy as well, whose marks do not move the outer
/// ones out. A shadow listed before that effect stays on each copy.
#[test]
fn crop_marks_after_a_copying_transform_frame_all_the_copies() {
    let copies = || transform(json!({"moveH": 200, "copies": 1}));
    let d = Document::new(800.0, 800.0);
    let (first, second) = (Rect::new(0.0, 0.0, 50.0, 50.0), Rect::new(200.0, 0.0, 250.0, 50.0));
    let all = first.union(second);
    let cases = [
        (vec![shadow(10.0, 0.0, 0.0), copies(), crop_marks()], vec![framed(all, 1.0)], 2),
        (vec![copies(), crop_marks()], vec![framed(all, 1.0)], 0),
        (vec![crop_marks(), shadow(10.0, 0.0, 0.0), copies(), crop_marks()], vec![framed(second, 1.0), framed(first, 1.0), framed(all, 1.0)], 2),
    ];
    for (effects, want, shadows) in cases {
        for container in [false, true] {
            let n = if container { group(310, vec![square(311, vec![])], effects.clone()) } else { square(310, effects.clone()) };
            let what = format!("container {container}, {} effects", effects.len());
            assert!(crate::has_outer_crop_marks(&n), "{what}");
            let art = crate::crop_marks_art(Some(&d), &n).unwrap();
            let [object, _] = art.children().unwrap().as_slice() else { panic!("{what}: {art:?}") };
            assert_eq!(crate::has_crop_marks(object), want.len() > 1, "{what}: the object keeps the marks its copies carry");
            let art = baked(n);
            let marks = marks_in(&art);
            assert!(rects_near(&marks, &want), "{what}: {marks:?}, not {want:?}");
            assert_eq!(shadows_in(&art).len(), shadows, "{what}");
        }
    }
}

/// The crop marks that the copies of an earlier Transform effect carry move, turn and scale with
/// each copy of a later one, which places its copies about the objects without those marks: a square
/// (0..50 across) and its copy at 200 % (75..175 across) turned by 180° about the middle of both.
#[test]
fn a_later_copying_transform_carries_the_crop_marks_of_earlier_copies() {
    let effects = vec![
        crop_marks(),
        transform(json!({"scaleH": 200, "scaleV": 200, "moveH": 100, "copies": 1})),
        transform(json!({"rotate": 180, "copies": 1})),
    ];
    let want = [
        framed(Rect::new(0.0, -25.0, 100.0, 75.0), 2.0),
        framed(Rect::new(125.0, 0.0, 175.0, 50.0), 1.0),
        framed(Rect::new(75.0, -25.0, 175.0, 75.0), 2.0),
        framed(Rect::new(0.0, 0.0, 50.0, 50.0), 1.0),
    ];
    for n in [square(320, effects.clone()), group(320, vec![square(321, vec![])], effects)] {
        for (how, art) in [("drawn", evaluated(&n)), ("baked", baked(n.clone()))] {
            let marks = marks_in(&art);
            assert!(rects_near(&marks, &want), "{how}: {marks:?}, not {want:?}");
        }
    }
}

/// The two copies that an effect makes of a path or group of the user's named "Trim Marks" are both
/// its art: neither is taken for the crop marks of the other.
#[test]
fn copies_of_an_object_named_trim_marks_are_not_crop_marks() {
    let name = vectorcraft_doc::marks::TrimMarks::GROUP_NAME;
    let line = |id: u64| Node::path(NodeId(id), shapes::line(Point::ZERO, Point::new(10.0, 0.0)), Appearance::default());
    let copies = |mut object: Node| {
        object.name = Some(name.into());
        Node::group(object.id, vec![Arc::new(object.clone()), Arc::new(object)])
    };
    assert!(!crate::is_marked_copy(&copies(line(7))), "a path");
    assert!(!crate::is_marked_copy(&copies(Node::group(NodeId(7), vec![Arc::new(line(8))]))), "a group");
    // The lines of the marks on a copy share its id, and so do the faces of an object's 3D art.
    let mut art = copies(Node::group(NodeId(7), vec![Arc::new(line(7))]));
    assert!(crate::is_marked_copy(&art), "a copy and its marks");
    art.extras_mut().measured_by_last = true;
    assert!(!crate::is_marked_copy(&art), "an object and its 3D art");
}

/// Copies that stop at the effect budget each keep their crop marks and their shadow.
#[test]
fn copies_past_the_budget_each_keep_their_crop_marks() {
    let effects = vec![crop_marks(), shadow(1.0, 0.5, 0.0), transform(json!({"moveV": 50, "copies": 1000}))];
    for n in [path_node(330, wavy(30_000), effects.clone()), group(330, vec![path_node(331, wavy(30_000), vec![])], effects)] {
        let art = evaluated(&n);
        let marks = marks_in(&art).len();
        assert!(marks > 1 && marks < 1001, "{marks}");
        assert_eq!(shadows_in(&art).len(), marks);
        assert_eq!(paths_in(&art), marks * 9, "each copy is the path and its eight marks");
    }
}

/// Clicks, Use Preview Bounds and the marks listed after the copies find the copies that are drawn:
/// the marks on copies count against the limit on copied art there too. A path of 1,990 corners has
/// more copies without its marks: all 1,000 that an effect can make.
#[test]
fn copies_past_the_budget_are_measured_as_many_as_are_drawn() {
    let corners = (0..1990).map(|i| Anchor::corner(Point::new(f64::from(i), if i % 2 == 0 { 0.0 } else { 20.0 }))).collect();
    let teeth = PathData::single(SubPath::new(corners, true));
    let effects = vec![crop_marks(), transform(json!({"moveV": 50, "copies": 5000}))];
    let mut d = Document::new(800.0, 800.0);
    let layer = d.layers[0].id;
    for n in [path_node(335, teeth.clone(), effects.clone()), group(335, vec![path_node(336, teeth.clone(), vec![])], effects)] {
        let drawn = crate::without_carried_marks(&evaluated(&n)).into_owned();
        let want = drawn.visual_bounds().unwrap();
        let mut unmarked = n.clone();
        unmarked.appearance.effects.remove(0);
        let more = crate::preview::drawn_art(&d.symbol_boxes(), &unmarked).unwrap().visual_bounds().unwrap();
        assert!(more.y1 > want.y1 + 1.0, "the marks take copies from the limit: {more:?}, {want:?}");
        assert!(paths_in(&drawn) > 1);
        let clicked = crate::preview::drawn_art(&d.symbol_boxes(), &n).unwrap();
        assert_eq!(paths_in(&clicked), paths_in(&drawn), "a click finds the copies that are drawn");
        let mut framed_too = n.clone();
        framed_too.appearance.effects.push(crop_marks());
        let around = marks_in(&crate::crop_marks_art(Some(&d), &framed_too).unwrap());
        assert!(rects_near(&around, &[framed(want, 1.0)]), "marks after the copies: {around:?}, not around {want:?}");
        let id = n.id;
        d.insert(Some(layer), 0, n).unwrap();
        let measured = crate::preview::bounds_of(&d, &[id], true).unwrap();
        assert!(rects_near(&[measured], &[want]), "Use Preview Bounds measures {measured:?}, not {want:?}");
        d.remove(id).unwrap();
    }
}

/// The crop marks that copies carry do not move those copies: the effects listed after the copies,
/// those of a group around them and that group's own fill are placed about the art without the
/// marks, and clicks and Use Preview Bounds measure the art where it is drawn, without them. A
/// square (0..50 across) and its copy at 200 % (275..375 across) are turned by 90° about their
/// middle, as are a square, its copy and a square far to their right in a group.
#[test]
fn crop_marks_on_copies_do_not_move_what_later_effects_place() {
    let turned = || transform(json!({"rotate": 90}));
    let effects = vec![crop_marks(), transform(json!({"scaleH": 200, "scaleV": 200, "moveH": 300, "copies": 1})), turned()];
    let mut far = square(364, vec![]);
    far.transform(craft_geom::Affine::translate((500.0, 0.0)), false);
    let member = square(363, vec![crop_marks(), transform(json!({"moveH": 100, "copies": 1}))]);
    let mut around = group(362, vec![member, far], vec![turned()]);
    around.appearance.items = square(365, vec![]).appearance.items.clone();
    let cases = [
        ("path", square(360, effects.clone()), Rect::new(137.5, -162.5, 237.5, 212.5)),
        ("group", group(360, vec![square(361, vec![])], effects), Rect::new(137.5, -162.5, 237.5, 212.5)),
        ("group around it", around, Rect::new(250.0, -250.0, 300.0, 300.0)),
    ];
    let mut d = Document::new(800.0, 800.0);
    for (kind, n, want) in cases {
        let art = evaluated(&n);
        assert_eq!(marks_in(&art).len(), 2, "{kind}: marks around each copy");
        let drawn = crate::without_carried_marks(&art).geometric_bounds().unwrap();
        assert!(rects_near(&[drawn], &[want]), "{kind}: {drawn:?}, not {want:?}");
        if kind == "group around it" {
            let own = art.children().unwrap().iter().find(|c| c.id == n.id).expect("the group's own fill").geometric_bounds().unwrap();
            assert!(rects_near(&[own], &[want]), "{kind}: its fill paints {own:?}, not {want:?}");
        }
        let id = n.id;
        let layer = d.layers[0].id;
        d.insert(Some(layer), 0, n.clone()).unwrap();
        let clicked = crate::preview::drawn_art(&d.symbol_boxes(), &n).unwrap();
        assert!(marks_in(&clicked).is_empty(), "{kind}: a click does not find the marks");
        let measured = crate::preview::bounds_of(&d, &[id], true).unwrap();
        assert!(rects_near(&[measured], &[want]), "{kind}: Use Preview Bounds measures {measured:?}, not {want:?}");
        d.remove(id).unwrap();
    }
}

/// Effects other than Transform that are listed after the copies reshape the copies and leave the
/// crop marks they carry as lines where they are.
#[test]
fn later_effects_leave_the_crop_marks_on_copies_as_lines() {
    let copied = || vec![crop_marks(), transform(json!({"moveH": 200, "copies": 1}))];
    for later in [fx("convertToShape.rectangle", json!({})), fx("path.outlineStroke", json!({})), fx("warp.arc", json!({"bend": 50}))] {
        let effects = || [copied(), vec![later.clone()]].concat();
        for (n, plain) in [
            (square(380, effects()), square(380, copied())),
            (group(380, vec![square(381, vec![])], effects()), group(380, vec![square(381, vec![])], copied())),
        ] {
            let (marks, want) = (marks_in(&evaluated(&n)), marks_in(&evaluated(&plain)));
            assert_eq!(want.len(), 2);
            assert!(rects_near(&marks, &want), "{}: {marks:?}, not {want:?}", later.id);
        }
    }
}

/// The effect of a group reshapes the path beside a warped image and leaves the crop marks that the
/// copies of the image carry as lines where they are. The triangles that clip the pieces of the
/// image do not take the places of the marks among the paths.
#[test]
fn a_groups_effect_leaves_the_crop_marks_on_a_warped_images_copies_as_lines() {
    let d = Document::new(800.0, 800.0);
    let warped = image(382, vec![fx("warp.arc", json!({"bend": 50})), crop_marks(), transform(json!({"moveH": 200, "copies": 1}))]);
    let drawn = crate::reshape::own_effects_art(Some(&d), &warped).unwrap();
    let mut pieces = 0;
    drawn.walk(&mut |c| pieces += usize::from(vectorcraft_doc::live::warp_piece_corners(c).is_some()));
    assert!(pieces > 0, "the Warp cuts the image into pieces");
    let want = marks_in(&drawn);
    assert_eq!(want.len(), 2);
    let n = group(380, vec![warped, square(381, vec![])], vec![fx("convertToShape.rectangle", json!({}))]);
    let art = crate::evaluate_container(Some(&d), &n).unwrap();
    let marks = marks_in(&art);
    assert!(rects_near(&marks, &want), "{marks:?}, not {want:?}");
    let beside = node_in(&art, 381).geometric_bounds().unwrap();
    assert!(beside.width() > 50.0, "the square takes the effect: {beside:?}");
}

/// Placing the crop marks around all the copies of a group takes nothing from a placement limit on the
/// objects of the result, which the copies made only to measure them would. A limit too small for those
/// copies still refuses the art.
#[test]
fn measuring_copies_for_their_crop_marks_takes_no_placement_work() {
    use vectorcraft_doc::live::with_placement_work;

    let d = Document::new(800.0, 800.0);
    let effects = vec![shadow(10.0, 0.0, 0.0), transform(json!({"moveH": 200, "copies": 1})), crop_marks()];
    let n = group(380, vec![square(381, vec![])], effects);
    let mut left = 1000;
    let measured = with_placement_work(&mut left, || (crate::preview::drawn_art(&d.symbol_boxes(), &n), 0));
    assert!(measured.is_some_and(|(art, _)| art.is_some()) && left < 1000, "the copies are charged: {left}");
    let mut short = 1000 - left - 1;
    assert!(with_placement_work(&mut short, || (crate::crop_marks_art(Some(&d), &n), 0)).is_none(), "marks around fewer copies");
    let mut left = 1000;
    let marked = with_placement_work(&mut left, || (crate::crop_marks_art(Some(&d), &n), 0));
    assert_eq!(marked.and_then(|(art, _)| art).map(|art| marks_in(&art).len()), Some(1));
    assert_eq!(left, 1000, "the measured copies are not charged");
}

/// A live-effect plug-in that paints what it returns, on a group, gives a square in the group its 20 pt
/// piece and leaves the crop marks that the copies of the other members carry as lines where they are.
/// It also leaves a warped image whole, whose paths do not take the places of the marks.
#[test]
fn a_groups_painted_effect_leaves_the_crop_marks_on_its_members_copies_as_lines() {
    let id = "test.effects.markedcopies";
    let piece = shapes::rectangle(Rect::new(0.0, 0.0, 20.0, 20.0));
    let black = serde_json::to_value(Paint::solid(Color::BLACK)).unwrap();
    super::painted::install_painting(id, &json!({"objects": [{"path": piece, "fills": [black]}]}));
    let d = Document::new(800.0, 800.0);
    let copied = || vec![crop_marks(), transform(json!({"moveH": 200, "copies": 1}))];
    let warped = image(382, [vec![fx("warp.arc", json!({"bend": 50}))], copied()].concat());
    let marked = square(383, copied());
    let mut want = marks_in(&crate::reshape::own_effects_art(Some(&d), &warped).unwrap());
    want.extend(marks_in(&evaluated(&marked)));
    assert_eq!(want.len(), 4);
    let n = group(380, vec![warped, marked, square(381, vec![])], vec![fx(&format!("plugin.{id}"), json!({}))]);
    let art = crate::evaluate_container(Some(&d), &n).unwrap();
    vectorcraft_plugins::registry::remove(id);
    let marks = marks_in(&art);
    assert!(rects_near(&marks, &want), "{marks:?}, not {want:?}");
    let beside = node_in(&art, 381).geometric_bounds().unwrap();
    assert!((beside.width() - 20.0).abs() < 1e-6, "the square takes the piece: {beside:?}");
}

/// A color adjustment listed before a Transform effect that makes copies recolors all the copies
/// once: each copy carries its marks and shadow, and the adjustment is on the group of the copies.
#[test]
fn a_color_adjustment_leaves_each_copy_its_crop_marks() {
    let adjust = || fx("adjust.hueSaturation", json!({"hue": 120}));
    let effects = vec![crop_marks(), adjust(), shadow(10.0, 0.0, 0.0), transform(json!({"moveH": 200, "copies": 1}))];
    for n in [square(382, effects.clone()), group(382, vec![square(383, vec![])], effects)] {
        assert!(!crate::has_outer_crop_marks(&n));
        let art = evaluated(&n);
        assert_eq!(marks_in(&art).len(), 2);
        assert!(near(&shadows_in(&art), &[(10.0, 0.0), (10.0, 0.0)]), "{:?}", shadows_in(&art));
        assert!(crate::has_adjustment(&art), "the adjustment is on all the copies");
        let mut adjusted = 0;
        art.walk(&mut |c| adjusted += usize::from(crate::has_adjustment(c)));
        assert_eq!(adjusted, 1, "and on nothing in them");
    }
}

/// An adjustment that inverts colors recolors the copies of a red square and leaves the marks they
/// carry in Registration, those around copies that hold marked copies themselves included.
#[test]
fn a_color_adjustment_keeps_the_crop_marks_on_copies_in_registration() {
    let invert = || fx("adjust.curves", json!({"points": [[0, 255], [255, 0]]}));
    let copies = |by: &str| transform(json!({by: 200, "copies": 1}));
    // Two copies with marks; then those two in marks of their own, copied once.
    let cases =
        [(vec![crop_marks(), invert(), copies("moveH")], 2, 2), (vec![crop_marks(), invert(), copies("moveH"), crop_marks(), copies("moveV")], 6, 4)];
    for (effects, sets, squares) in cases {
        for n in [square(386, effects.clone()), group(386, vec![square(387, vec![])], effects)] {
            let art = crate::adjust(&evaluated(&n), &[], &|_| None, &mut |_, _, _| None, &|_| true).unwrap();
            let (mut marks, mut lines, mut fills) = (0, 0, vec![]);
            art.walk(&mut |c| {
                if c.name.as_deref() == Some(vectorcraft_doc::marks::TrimMarks::GROUP_NAME) {
                    marks += 1;
                }
                for item in c.appearance.items.iter().filter(|i| !i.paint().is_none()) {
                    match item {
                        AppearanceItem::Stroke(st) => {
                            assert_eq!(st.paint, Paint::registration(), "a mark");
                            lines += 1;
                        }
                        AppearanceItem::Fill(f) => fills.push(f.paint.color().unwrap().to_hex()),
                    }
                }
            });
            assert_eq!((marks, lines), (sets, sets * 8));
            assert_eq!(fills, vec!["#00ffff"; squares], "the squares are inverted");
        }
    }
}

/// The crop marks on copies of area type go around its frame, as they do without copies, also when
/// an effect that changes shapes is on a hidden fill, on one without a paint or on a hidden member.
#[test]
fn crop_marks_on_copies_of_area_type_go_around_its_frame() {
    if !fonts() {
        eprintln!("skipped: built without fonts (enable vectorcraft-text's bundled-fonts to run it)");
        return;
    }
    let area = |effects: Vec<Effect>| {
        let mut n = type_node(384, effects);
        if let NodeKind::Text(t) = &mut n.kind {
            t.kind = vectorcraft_doc::text::TextKind::Area { frame: shapes::rectangle(Rect::new(0.0, 0.0, 200.0, 150.0)) };
        }
        n
    };
    let copied = || vec![crop_marks(), transform(json!({"moveH": 300, "copies": 1}))];
    let offset = || fx("path.offsetPath", json!({"offset": 5}));
    // Area type with a fill of its own that draws nothing, whose effect changes shapes.
    let undrawn = |hidden: bool, effects: Vec<Effect>| {
        let mut n = area(effects);
        let mut fill = square(4, vec![]).appearance.items[0].clone();
        fill.effects_mut().push(offset());
        if hidden {
            let AppearanceItem::Fill(f) = &mut fill else { panic!("a fill") };
            f.visible = false;
        } else {
            *fill.paint_mut() = Paint::None;
        }
        n.appearance.items.push(fill);
        n
    };
    let with_hidden = |effects: Vec<Effect>| {
        let mut hidden = square(386, vec![offset()]);
        hidden.visible = false;
        group(385, vec![area(vec![]), hidden], effects)
    };
    for (plain, n) in [
        (area(vec![crop_marks()]), area(copied())),
        (undrawn(true, vec![crop_marks()]), undrawn(true, copied())),
        (undrawn(false, vec![crop_marks()]), undrawn(false, copied())),
        (group(385, vec![area(vec![])], vec![crop_marks()]), group(385, vec![area(vec![])], copied())),
        (with_hidden(vec![crop_marks()]), with_hidden(copied())),
    ] {
        let without = marks_in(&crate::crop_marks_art(None, &plain).unwrap());
        let marks = marks_in(&evaluated(&n));
        assert_eq!((without.len(), marks.len()), (1, 2));
        // The original is above its copy.
        assert!(rects_near(&marks[1..], &without), "{marks:?}, not {without:?}");
    }
}

/// The crop marks on copies of area type go around its painted frame where the frame's own Transform
/// effect draws it, on the type alone and in a group. With the frame and the type apart, they go around
/// the area of the type too, as the marks of the group without copies do. The effect of a hidden frame
/// does not move them.
#[test]
fn crop_marks_on_copies_of_area_type_go_around_its_moved_frame() {
    if !fonts() {
        eprintln!("skipped: built without fonts (enable vectorcraft-text's bundled-fonts to run it)");
        return;
    }
    let area = |shown: bool, effects: Vec<Effect>| {
        let mut n = type_node(387, effects);
        if let NodeKind::Text(t) = &mut n.kind {
            t.kind = vectorcraft_doc::text::TextKind::Area { frame: shapes::rectangle(Rect::new(0.0, 0.0, 200.0, 150.0)) };
            let mut fill = square(4, vec![]).appearance.items[0].clone();
            let AppearanceItem::Fill(f) = &mut fill else { panic!("a fill") };
            f.visible = shown;
            let frame = Appearance { items: vec![fill], effects: vec![transform(json!({"moveH": 300}))], ..Default::default() };
            t.type_path_paint = Some(Box::new(frame));
        }
        n
    };
    let copied = || vec![crop_marks(), transform(json!({"moveV": 600, "copies": 1}))];
    let marks = marks_in(&evaluated(&area(true, copied())));
    assert_eq!(marks.len(), 2);
    assert!(marks.iter().all(|m| m.x1 >= 500.0), "around the moved frame: {marks:?}");
    let other = marks_in(&evaluated(&group(388, vec![area(true, vec![])], copied())));
    assert!(rects_near(&other, &marks), "in a group: {other:?}, not {marks:?}");
    let apart = |effects: Vec<Effect>| area(true, effects).separate_type_path().unwrap();
    let other = marks_in(&evaluated(&apart(copied())));
    // The area starts at 5 and the first character at 8.6.
    let wider = marks[1].x0 - other[1].x0;
    assert!((wider - 3.6).abs() < 0.01, "apart: {other:?}, beside {marks:?}");
    let around: Vec<Rect> = marks.iter().map(|m| Rect { x0: m.x0 - wider, ..*m }).collect();
    assert!(rects_near(&other, &around), "apart: {other:?}, not {around:?}");
    // A turned and scaled copy has the frame where its marks are, as the frame and the type apart do. The
    // wider side of those is below it, twice as wide.
    let turned = || vec![crop_marks(), transform(json!({"rotate": 90, "scaleH": 200, "scaleV": 200, "moveV": 2000, "copies": 1}))];
    let art = evaluated(&area(true, turned()));
    let marks = marks_in(&art);
    let apart = marks_in(&evaluated(&apart(turned())));
    let [turned, one] = marks[..] else { panic!("two sets of marks: {marks:?}") };
    let around = [Rect { y1: turned.y1 + 2.0 * wider, ..turned }, Rect { x0: one.x0 - wider, ..one }];
    assert!(rects_near(&apart, &around), "turned: {apart:?}, not {around:?}");
    let mut moves = 0;
    art.walk(&mut |c| moves += usize::from(crate::has_geometry(&c.appearance.effects)));
    assert_eq!(moves, 0, "no frame in the copies has its move still to run");
    let still = marks_in(&crate::crop_marks_art(None, &area(false, vec![crop_marks()])).unwrap());
    let hidden = marks_in(&evaluated(&area(false, copied())));
    assert_eq!((still.len(), hidden.len()), (1, 2));
    assert!(rects_near(&hidden[1..], &still), "a hidden frame: {hidden:?}, not {still:?}");
}

/// The marks on copies are drawn above all of them only when the art has every copy: one set for
/// each copy of the Transform effects from the first that carries marks on.
#[test]
fn crop_marks_above_all_the_copies_need_every_copy() {
    let copies = |by: &str, n: usize| transform(json!({by: 200 * n, "copies": n}));
    for (effects, t, made) in [
        (vec![crop_marks(), copies("moveH", 2)], 1, 3),
        (vec![crop_marks(), copies("moveH", 1), copies("moveV", 2)], 2, 6),
        (vec![copies("moveH", 1), crop_marks(), copies("moveV", 2)], 2, 3),
    ] {
        let n = square(386, effects);
        let whole = evaluated(&n);
        assert_eq!(marks_in(&whole).len(), made);
        let d = Document::new(800.0, 800.0);
        assert_eq!(crate::marks::marks_apart(&d, &n, t, || Some(whole.clone())).map(|m| m.len()), Some(made));
        let mut short = whole;
        short.children_mut().unwrap().remove(0);
        assert!(crate::marks::marks_apart(&d, &n, t, || Some(short)).is_none(), "a copy is missing: {t}");
    }
}

/// The marks on a group's copies are not drawn above all the copies when something in the group can
/// paint past what the marks go around and reach another copy's marks: a member's shadow or 3D
/// effect, the shadow of a fill, of a type path or of its fill, a brushed stroke, or a symbol with a
/// shadow in its art, placed or inline in type. The shadow of a hidden member, or of a type path
/// whose fill is hidden or whose stroke has no weight, paints nothing, and a white Rasterize
/// background of such a type path or stroke does.
#[test]
fn crop_marks_stay_with_copies_whose_members_can_paint_over_other_marks() {
    let far = || shadow(200.0, 0.0, 0.0);
    let mut fill = square(391, vec![]);
    fill.appearance.items[0].effects_mut().push(far());
    let mut brushed = square(391, vec![]);
    let mut stroke = StrokeLayer::new(Paint::solid(Color::BLACK), 1.0);
    stroke.brush = Some("Dots".into());
    brushed.appearance.items.push(AppearanceItem::Stroke(stroke));
    let mut hidden = square(391, vec![far()]);
    hidden.visible = false;
    let mut d = Document::new(800.0, 800.0);
    d.symbols.push(Symbol { name: "plain".into(), art: Arc::new(square(4, vec![])), dynamic: false });
    d.symbols.push(Symbol { name: "shadowed".into(), art: Arc::new(square(4, vec![far()])), dynamic: false });
    let instance = |symbol: &str| Node::new(NodeId(391), NodeKind::SymbolInstance { symbol: symbol.into(), xf: Affine::IDENTITY });
    let area = |shadowed_path: bool, symbol: Option<&str>| {
        let mut n = type_node(391, vec![]);
        if let NodeKind::Text(t) = &mut n.kind {
            t.kind = vectorcraft_doc::text::TextKind::Area { frame: shapes::rectangle(Rect::new(0.0, 0.0, 50.0, 50.0)) };
            let mut paint = square(4, vec![]).appearance.items[0].clone();
            if shadowed_path {
                paint.effects_mut().push(far());
            }
            t.type_path_paint = Some(Box::new(Appearance { items: vec![paint], ..Default::default() }));
            t.runs[0].inline = symbol.map(vectorcraft_doc::InlineArt::new);
        }
        n
    };
    // Type whose path has a shadow of its own.
    let framed = |painted: bool| {
        let mut n = area(false, None);
        if let NodeKind::Text(t) = &mut n.kind {
            let path = t.type_path_paint.as_deref_mut().unwrap();
            path.effects.push(far());
            let AppearanceItem::Fill(fill) = &mut path.items[0] else { panic!("a fill") };
            fill.visible = painted;
        }
        n
    };
    // Type whose path has effects and nothing that paints: a hidden fill, or a stroke of no weight.
    let unpainted = |hidden_fill: bool, object: Vec<Effect>, row: Vec<Effect>| {
        let mut n = area(false, None);
        if let NodeKind::Text(t) = &mut n.kind {
            let path = t.type_path_paint.as_deref_mut().unwrap();
            path.effects = object;
            if hidden_fill {
                let AppearanceItem::Fill(fill) = &mut path.items[0] else { panic!("a fill") };
                fill.visible = false;
            } else {
                path.items = vec![AppearanceItem::Stroke(StrokeLayer::new(Paint::solid(Color::BLACK), 0.0))];
            }
            *path.items[0].effects_mut() = row;
        }
        n
    };
    let white = || fx(crate::RASTERIZE, json!({"background": "white", "addAround": 200}));
    for (case, member, above) in [
        ("a white Rasterize on a type path whose stroke has no weight", unpainted(false, vec![white()], vec![]), false),
        ("a white Rasterize on a type path's stroke of no weight", unpainted(false, vec![], vec![white()]), false),
        ("a white Rasterize on a type path whose fill is hidden", unpainted(true, vec![white()], vec![]), false),
        ("the shadow of a type path whose stroke has no weight", unpainted(false, vec![far()], vec![]), true),
        ("type with a painted path", area(false, None), true),
        ("the shadow of a type path's fill", area(true, None), false),
        ("the shadow of a type path", framed(true), false),
        ("the shadow of a type path that paints nothing", framed(false), true),
        ("a plain symbol inline in type", area(false, Some("plain")), true),
        ("a shadowed symbol inline in type", area(false, Some("shadowed")), false),
        ("a member's 3D effect", square(391, vec![fx(crate::EXTRUDE, json!({"depth": 300}))]), false),
        ("a plain square", square(391, vec![]), true),
        ("a hidden member's shadow", hidden, true),
        ("a plain symbol", instance("plain"), true),
        ("a member's shadow", square(391, vec![far()]), false),
        ("a shadow in a nested group", group(391, vec![square(392, vec![far()])], vec![]), false),
        ("a fill's shadow", fill, false),
        ("a brushed stroke", brushed, false),
        ("a symbol's shadow", instance("shadowed"), false),
    ] {
        let n = group(390, vec![square(393, vec![]), member], vec![crop_marks(), transform(json!({"moveH": 200, "copies": 1}))]);
        let art = crate::evaluate_container(Some(&d), &n);
        assert_eq!(marks_in(art.as_ref().unwrap()).len(), 2, "{case}");
        assert_eq!(crate::marks::marks_apart(&d, &n, 1, || art).is_some(), above, "{case}");
    }
}

/// A shadow listed after a Transform effect that makes copies is cast by all that is drawn before
/// it, the crop marks that the copies carry included: it is on the group of the copies.
#[test]
fn a_shadow_after_a_copying_transform_goes_around_copies_and_their_crop_marks() {
    let effects = vec![crop_marks(), transform(json!({"moveH": 200, "copies": 1})), shadow(10.0, 0.0, 0.0)];
    for n in [square(370, effects.clone()), group(370, vec![square(371, vec![])], effects)] {
        let art = baked(n);
        assert!(near(&shadows_in(&art), &[(10.0, 0.0)]), "{:?}", shadows_in(&art));
        assert_eq!(art.appearance.effects.len(), 1, "the shadow is on the art of both copies");
        assert_eq!(marks_in(&art).len(), 2, "which holds the marks of each");
    }
}

/// Crop Marks go around what the effects listed before them draw, on a path and a group, the effects of a
/// fill and of a member included. A Transform effect after them moves the marks with the object; another
/// effect after them, or copies the marks are not on, do not change them.
#[test]
fn crop_marks_go_around_what_the_effects_before_them_draw() {
    let d = Document::new(800.0, 800.0);
    let offset = |by: i32| fx("path.offsetPath", json!({"offset": by}));
    let moved = || transform(json!({"moveH": 100}));
    let plain = Rect::new(0.0, 0.0, 50.0, 50.0);
    let wide = plain.inflate(10.0, 10.0);
    let right = Vec2::new(100.0, 0.0);
    let masked = |mut n: Node| {
        n.extras_mut().mask = Some(Box::new(vectorcraft_doc::OpacityMask::new(square(349, vec![]), true)));
        n
    };
    let copies = || transform(json!({"moveH": 200, "copies": 1}));
    let turned = || transform(json!({"rotate": 90}));
    let patterns = || transform(json!({"moveH": 100, "objects": false, "patterns": true}));
    let mut cases = vec![
        ("an offset fill", fill_square(341, vec![offset(10)]), wide),
        ("an offset member", group(341, vec![square(342, vec![offset(10)])], vec![]), wide),
        ("copies the marks are not on", masked(square(341, vec![offset(10), crop_marks(), copies()])), wide),
        // The square and its copy turn about the middle of both, at 125, 25.
        ("a turn of such copies", masked(square(341, vec![crop_marks(), copies(), turned()])), Rect::new(100.0, 100.0, 150.0, 150.0)),
    ];
    for (_, n, _) in cases.iter_mut().take(2) {
        n.appearance.effects.push(crop_marks());
    }
    for (what, effects, want) in [
        ("an offset before", vec![offset(10), crop_marks()], wide),
        ("a move before", vec![moved(), crop_marks()], plain + right),
        ("a move after", vec![crop_marks(), moved()], plain + right),
        ("an offset after", vec![crop_marks(), offset(10)], plain),
        ("an offset before and a wider one after", vec![offset(10), crop_marks(), offset(40)], wide),
        ("an offset after and then a move", vec![crop_marks(), offset(10), moved()], wide + right),
        ("an offset after and then a move of patterns alone", vec![crop_marks(), offset(10), patterns()], plain),
    ] {
        cases.push((what, square(341, effects.clone()), want));
        cases.push((what, group(341, vec![square(342, vec![])], effects), want));
    }
    for (what, n, want) in cases {
        let marks = marks_in(&crate::crop_marks_art(Some(&d), &n).unwrap());
        assert!(rects_near(&marks, &[framed(want, 1.0)]), "{what}: {marks:?}, not around {want:?}");
    }
}

/// A Pathfinder effect after Crop Marks changes what the marks go around only when a Transform effect that
/// moves the object follows the marks: the members are combined before that effect runs, wherever the
/// Pathfinder effect is listed.
#[test]
fn crop_marks_only_count_a_later_pathfinder_with_a_later_placement() {
    let d = Document::new(800.0, 800.0);
    let intersect = || fx("pathfinder.intersect", json!({}));
    let shared = Rect::new(25.0, 0.0, 50.0, 50.0);
    let move_right = || transform(json!({"moveH": 100}));
    for (effects, want) in [
        (vec![crop_marks(), intersect()], Rect::new(0.0, 0.0, 75.0, 50.0)),
        (vec![intersect(), crop_marks()], shared),
        (vec![crop_marks(), intersect(), move_right()], shared + Vec2::new(100.0, 0.0)),
        (vec![crop_marks(), move_right(), intersect()], shared + Vec2::new(100.0, 0.0)),
    ] {
        let n = group(341, overlapping(342), effects);
        let marks = marks_in(&crate::crop_marks_art(Some(&d), &n).unwrap());
        assert!(rects_close(&marks, &[framed(want, 1.0)]), "{marks:?}, expected marks around {want:?}");
    }
}

/// Marks turn about the middle of what a Pathfinder effect leaves, or of the copies of it, as the art does.
#[test]
fn crop_marks_turn_about_what_a_later_pathfinder_leaves() {
    let d = Document::new(800.0, 800.0);
    let intersect = || fx("pathfinder.intersect", json!({}));
    let turned = || transform(json!({"rotate": 180}));
    let copied = || transform(json!({"moveH": 200, "copies": 1}));
    let bar = |id: u64, x0: f64, x1: f64| path_node(id, shapes::rectangle(Rect::new(x0, 0.0, x1, 50.0)), vec![]);
    let shared = Rect::new(50.0, 0.0, 60.0, 50.0);
    // The copy is at 250..260, so the original turns about x = 155.
    let over_the_copy = shared + Vec2::new(200.0, 0.0);
    for (effects, want) in [
        (vec![crop_marks(), turned(), intersect()], shared),
        (vec![crop_marks(), copied(), turned(), intersect()], over_the_copy),
        (vec![crop_marks(), copied(), intersect(), turned()], over_the_copy),
    ] {
        let mut n = group(341, vec![bar(342, 0.0, 100.0), bar(343, 50.0, 60.0)], effects);
        n.extras_mut().mask = Some(Box::new(vectorcraft_doc::OpacityMask::new(square(349, vec![]), true)));
        let marks = marks_in(&crate::crop_marks_art(Some(&d), &n).unwrap());
        assert!(rects_close(&marks, &[framed(want, 1.0)]), "{marks:?}, expected marks around {want:?}");
    }
}

/// An empty intersection draws no marks and keeps the same object art as without Crop Marks.
#[test]
fn crop_marks_leave_an_empty_intersection_unmarked() {
    let d = Document::new(800.0, 800.0);
    let right = path_node(343, shapes::rectangle(Rect::new(100.0, 0.0, 150.0, 50.0)), vec![]);
    let mut n = group(341, vec![square(342, vec![]), right], vec![fx("pathfinder.intersect", json!({}))]);
    let bounds = |n: &Node| crate::preview::drawn_art(&d.symbol_boxes(), n).unwrap().visual_bounds_with(&d.symbol_boxes());
    assert!(bounds(&n).is_none());
    n.appearance.effects.push(crop_marks());
    assert!(!crate::marks::has_marked_bounds(&d, &n));
    let art = crate::crop_marks_art(Some(&d), &n).unwrap();
    assert!(marks_in(&art).is_empty());
    let object = art.children().and_then(|children| children.first()).unwrap();
    assert!(!crate::has_crop_marks(object));
    assert!(bounds(object).is_none());
}

/// Marks that stay on the original of an object with copies turn with it about the middle of all the copies
/// and their shadow.
#[test]
fn crop_marks_turn_about_the_shadow_reference_after_copies() {
    let d = Document::new(800.0, 800.0);
    let effects = vec![shadow(20.0, 0.0, 0.0), crop_marks(), transform(json!({"moveH": 200, "copies": 1})), transform(json!({"rotate": 180}))];
    let mut n = square(341, effects);
    n.extras_mut().mask = Some(Box::new(vectorcraft_doc::OpacityMask::new(square(349, vec![]), true)));
    let marks = marks_in(&crate::crop_marks_art(Some(&d), &n).unwrap());
    // The original turns about x = 135, the center of the copies' bounds with the shadow.
    let want = Rect::new(220.0, 0.0, 270.0, 50.0);
    assert!(rects_near(&marks, &[framed(want, 1.0)]), "{marks:?}, expected marks around {want:?}");
}

/// The marks on masked area type follow its frame about the center of the original and copied letters.
#[test]
fn crop_marks_follow_the_moved_frame_of_masked_area_type() {
    if !fonts() {
        eprintln!("skipped: built without fonts (enable vectorcraft-text's bundled-fonts to run it)");
        return;
    }
    let d = Document::new(800.0, 800.0);
    let frame = Rect::new(0.0, 0.0, 200.0, 150.0);
    let mut n = area_node(384, frame, vec![]);
    let letters = crate::outline_text(&n).unwrap().geometric_bounds().unwrap();
    let center = letters.union(letters + Vec2::new(300.0, 0.0)).center();
    n.extras_mut().mask = Some(Box::new(vectorcraft_doc::OpacityMask::new(square(385, vec![]), true)));
    let turned = Rect::new(2.0 * center.x - frame.x1, 2.0 * center.y - frame.y1, 2.0 * center.x - frame.x0, 2.0 * center.y - frame.y0);
    for (rotation, placed) in [(0, frame), (180, turned)] {
        n.appearance.effects = vec![crop_marks(), transform(json!({"moveH": 300, "copies": 1})), transform(json!({"moveH": 40, "rotate": rotation}))];
        let marks = marks_in(&crate::crop_marks_art(Some(&d), &n).unwrap());
        let want = placed + Vec2::new(40.0, 0.0);
        assert!(rects_near(&marks, &[framed(want, 1.0)]), "{marks:?}, expected marks around {want:?}");
    }
}

/// Crop Marks on `n`, on a group that holds it and on a group in which another group holds it go around
/// `want`.
fn assert_marks_at_each_depth(n: &Node, want: Rect) {
    assert_marks_at_each_depth_in(&Document::new(800.0, 800.0), n, want);
}

/// [`assert_marks_at_each_depth`] with the symbols of `d`.
fn assert_marks_at_each_depth_in(d: &Document, n: &Node, want: Rect) {
    let around = |id: u64, n: Node| group(id, vec![n], vec![]);
    for (depth, mut marked) in [n.clone(), around(390, n.clone()), around(391, around(390, n.clone()))].into_iter().enumerate() {
        marked.appearance.effects.push(crop_marks());
        let marks = marks_in(&crate::crop_marks_art(Some(d), &marked).unwrap());
        assert!(rects_near(&marks, &[framed(want, 1.0)]), "in {depth} groups: {marks:?}, expected marks around {want:?}");
    }
}

/// Crop Marks on a clip group, or on a group that holds one, follow the transformed outline of its
/// unpainted clipping path.
#[test]
fn crop_marks_follow_a_moved_unpainted_clipping_path() {
    let outline = Rect::new(10.0, 10.0, 30.0, 30.0);
    let mut clip = Node::path(NodeId(342), shapes::rectangle(outline), Appearance::default());
    clip.set_clipping_path(true);
    clip.appearance.effects = vec![transform(json!({"moveH": 15}))];
    let mut n = Node::new(NodeId(341), NodeKind::Group { children: vec![Arc::new(clip), Arc::new(square(343, vec![]))], clip: true });
    assert_marks_at_each_depth(&n, outline + Vec2::new(15.0, 0.0));
    // A 3D effect on a fill of the group builds nothing.
    let mut fill = FillLayer::new(Paint::None);
    fill.effects.push(fx("threeD.extrude", json!({"depth": 60})));
    n.appearance.items.push(AppearanceItem::Fill(fill));
    assert_marks_at_each_depth(&n, outline + Vec2::new(15.0, 0.0));
}

/// Crop Marks follow the outline and stroke of a clipping path in its drawn position, moved or not, at
/// each depth of groups.
#[test]
fn crop_marks_follow_a_stroked_clipping_path() {
    let outline = Rect::new(10.0, 10.0, 30.0, 30.0);
    for movement in [None, Some(15)] {
        let paint = Appearance::basic(Paint::None, Paint::solid(Color::BLACK), 4.0);
        let mut clip = Node::path(NodeId(342), shapes::rectangle(outline), paint);
        clip.set_clipping_path(true);
        if let Some(x) = movement {
            clip.appearance.effects.push(transform(json!({"moveH": x})));
        }
        let n = Node::new(NodeId(341), NodeKind::Group { children: vec![Arc::new(clip), Arc::new(square(343, vec![]))], clip: true });
        assert_marks_at_each_depth(&n, outline.inflate(2.0, 2.0) + Vec2::new(f64::from(movement.unwrap_or_default()), 0.0));
    }
}

/// Crop Marks follow the frame of area type as its fill's Offset Path draws it, on the type and on a
/// group that holds it.
#[test]
fn crop_marks_follow_the_offset_fill_of_an_area_type_frame() {
    let frame = Rect::new(0.0, 0.0, 200.0, 150.0);
    let mut n = area_node(384, frame, vec![]);
    let NodeKind::Text(t) = &mut n.kind else { panic!("expected area type") };
    let mut fill = FillLayer::new(Paint::solid(Color::BLACK));
    fill.effects.push(fx("path.offsetPath", json!({"offset": 10})));
    t.type_path_paint = Some(Box::new(Appearance { items: vec![AppearanceItem::Fill(fill)], ..Default::default() }));
    assert_marks_at_each_depth(&n, frame.inflate(10.0, 10.0));
}

/// Crop Marks go around a moved frame fill of area type together with the characters that paint, and leave
/// out those without a paint.
#[test]
fn crop_marks_leave_out_unpainted_characters_beside_a_moved_frame() {
    if !fonts() {
        eprintln!("skipped: built without fonts (enable vectorcraft-text's bundled-fonts to run it)");
        return;
    }
    let frame = Rect::new(0.0, 0.0, 200.0, 150.0);
    let mut n = area_node(384, frame, vec![]);
    let letters = crate::outline_text(&n).unwrap().geometric_bounds().unwrap();
    let mut fill = FillLayer::new(Paint::solid(Color::BLACK));
    fill.effects.push(transform(json!({"moveH": 300})));
    let NodeKind::Text(t) = &mut n.kind else { panic!("expected area type") };
    t.type_path_paint = Some(Box::new(Appearance { items: vec![AppearanceItem::Fill(fill)], ..Default::default() }));
    let moved = frame + Vec2::new(300.0, 0.0);
    assert_marks_at_each_depth(&n, moved.union(letters));
    let NodeKind::Text(t) = &mut n.kind else { panic!("expected area type") };
    t.runs[0].style.fill = Paint::None;
    assert_marks_at_each_depth(&n, moved);
    // The fill of a group around the type paints its characters.
    let mut filled = group(392, vec![n], vec![]);
    filled.appearance.items = square(393, vec![]).appearance.items.clone();
    assert_marks_at_each_depth(&filled, moved.union(letters));
}

/// Crop Marks leave out the characters without a paint beside a moved frame fill also where a Transform
/// effect moves the type, or a group that holds it, and where copies of either carry the marks.
#[test]
fn crop_marks_leave_out_unpainted_characters_that_a_transform_moves() {
    if !fonts() {
        eprintln!("skipped: built without fonts (enable vectorcraft-text's bundled-fonts to run it)");
        return;
    }
    let d = Document::new(800.0, 800.0);
    let frame = Rect::new(0.0, 0.0, 200.0, 150.0);
    let letters = crate::outline_text(&area_node(384, frame, vec![])).unwrap().geometric_bounds().unwrap();
    let area = |painted: bool, effects: Vec<Effect>| {
        let mut n = area_node(384, frame, effects);
        let mut fill = FillLayer::new(Paint::solid(Color::BLACK));
        fill.effects.push(transform(json!({"moveH": 300})));
        let NodeKind::Text(t) = &mut n.kind else { panic!("expected area type") };
        t.type_path_paint = Some(Box::new(Appearance { items: vec![AppearanceItem::Fill(fill)], ..Default::default() }));
        if !painted {
            t.runs[0].style.fill = Paint::None;
        }
        n
    };
    let drawn = frame + Vec2::new(300.0, 0.0);
    let moved = || vec![transform(json!({"moveH": 40}))];
    let by = Vec2::new(40.0, 0.0);
    for (painted, bounds) in [(false, drawn), (true, drawn.union(letters))] {
        assert_marks_at_each_depth(&area(painted, moved()), bounds + by);
        assert_marks_at_each_depth(&group(394, vec![area(painted, vec![])], moved()), bounds + by);
        let copied = || vec![crop_marks(), transform(json!({"moveV": 400, "copies": 1}))];
        let want = [framed(bounds + Vec2::new(0.0, 400.0), 1.0), framed(bounds, 1.0)];
        let type_art = crate::reshape(Some(&d), &area(painted, copied()), None).unwrap();
        let group_art = crate::evaluate_container(Some(&d), &group(395, vec![area(painted, vec![])], copied())).unwrap();
        for (what, art) in [("type", type_art), ("group", group_art)] {
            let marks = marks_in(&art);
            assert!(rects_near(&marks, &want), "copies of the {what}, painted {painted}: {marks:?}, not {want:?}");
        }
        // Marks before the copies of a group with a linked mask go around the moved original.
        let mut masked = group(396, vec![area(painted, vec![])], [copied(), moved()].concat());
        masked.extras_mut().mask = Some(Box::new(vectorcraft_doc::OpacityMask::new(square(397, vec![]), true)));
        let marks = marks_in(&crate::crop_marks_art(Some(&d), &masked).unwrap());
        assert!(rects_near(&marks, &[framed(bounds + by, 1.0)]), "masked, painted {painted}: {marks:?}, not around {bounds:?} moved by 40");
    }
}

/// Makes an object with the given effects.
type Make<'a> = &'a dyn Fn(Vec<Effect>) -> Node;

/// The bounds of each set of crop marks in `art`, 8 lines each, where one group can hold several sets.
fn marks_of_each_copy(art: &Node) -> Vec<Rect> {
    let mut lines: Vec<Rect> = vec![];
    art.walk(&mut |m| {
        if m.name.as_deref() == Some(vectorcraft_doc::marks::TrimMarks::GROUP_NAME) {
            lines.extend(m.children().into_iter().flatten().filter_map(|line| line.geometric_bounds()));
        }
    });
    lines.chunks(8).filter_map(|set| set.iter().copied().reduce(|a, b| a.union(b))).collect()
}

/// Crop Marks on an object with a 3D effect, on either side of that effect, go around the art that the
/// effect builds, as later effects move it: around each copy that a later effect makes, when they are listed
/// before that effect, and around all the copies when they are listed after it. So do those on a group that
/// holds it.
#[test]
fn crop_marks_go_around_the_art_of_a_3d_effect() {
    let d = Document::new(800.0, 800.0);
    let moved = || transform(json!({"moveH": 40}));
    let copies = || transform(json!({"moveH": 300, "copies": 1}));
    let path = |effects: Vec<Effect>| square(398, effects);
    let holder = |effects: Vec<Effect>| group(399, vec![square(398, vec![])], effects);
    let objects: [(&str, &str, Make); _] =
        [("path", "shaded", &path), ("group", "shaded", &holder), ("path", "rendered", &path), ("group", "rendered", &holder)];
    // Turned about the vertical axis, the box shows its front and one side and keeps its height.
    let turn = 30f64.to_radians();
    let width = 50.0 * turn.cos() + 60.0 * turn.sin();
    for (kind, mode, object) in objects {
        let render = json!({"mode": mode, "quality": "low"});
        let solid = || fx("threeD.extrude", json!({"depth": 60, "rotationX": 0, "rotationY": 30, "rotationZ": 0, "render": render}));
        let built = crate::three_d_bounds_art_in(Some(&d), &object(vec![solid()])).unwrap().visual_bounds().unwrap();
        // Seam strokes and whole pixels reach a little past the faces.
        let near = (built.width() - width).abs() < 2.0 && (built.height() - 50.0).abs() < 2.0;
        assert!(near, "the {mode} solid of the {kind} is {built:?}, not {width} by 50 pt");
        let by = |x: f64| built + Vec2::new(x, 0.0);
        for (what, effects, want) in [
            ("after the 3D effect", vec![solid(), crop_marks()], vec![built]),
            ("before the 3D effect", vec![crop_marks(), solid()], vec![built]),
            ("before a move", vec![solid(), crop_marks(), moved()], vec![by(40.0)]),
            ("before the 3D effect and a move", vec![crop_marks(), solid(), moved()], vec![by(40.0)]),
            ("before the copies", vec![solid(), crop_marks(), copies()], vec![by(300.0), built]),
            ("before the 3D effect and the copies", vec![crop_marks(), solid(), copies()], vec![by(300.0), built]),
            ("before the copies and a move", vec![solid(), crop_marks(), copies(), moved()], vec![by(340.0), by(40.0)]),
            ("after the copies", vec![solid(), copies(), crop_marks()], vec![built.union(by(300.0))]),
            ("before and after the copies", vec![solid(), crop_marks(), copies(), crop_marks()], vec![by(300.0), built, built.union(by(300.0))]),
        ] {
            let marks = marks_of_each_copy(&crate::crop_marks_art(Some(&d), &object(effects)).unwrap());
            let want: Vec<Rect> = want.into_iter().map(|r| framed(r, 1.0)).collect();
            assert!(rects_near(&marks, &want), "{mode} {kind}, {what}: {marks:?}, not {want:?}");
        }
        // The marks of a copy at twice the size are twice as large.
        let scaled = transform(json!({"scaleH": 200, "scaleV": 200, "moveV": 300, "copies": 1}));
        let marks = marks_of_each_copy(&crate::crop_marks_art(Some(&d), &object(vec![solid(), crop_marks(), scaled])).unwrap());
        let [copy, original] = marks[..] else { panic!("{mode} {kind}: marks on both copies: {marks:?}") };
        let double = (copy.width() - 2.0 * original.width()).abs() < 1e-6 && (copy.height() - 2.0 * original.height()).abs() < 1e-6;
        assert!(double, "{mode} {kind}: {copy:?} is not twice as large as {original:?}");
        // With a turned copy, both sets together go around what the object draws without Crop Marks.
        let turned = || transform(json!({"rotate": 90, "moveV": 300, "copies": 1}));
        let solids = crate::three_d_bounds_art_in(Some(&d), &object(vec![solid(), turned()])).unwrap();
        let drawn = crate::evaluate_container(Some(&d), &solids).unwrap().visual_bounds().unwrap();
        let marks = marks_of_each_copy(&crate::crop_marks_art(Some(&d), &object(vec![solid(), crop_marks(), turned()])).unwrap());
        let [copy, original] = marks[..] else { panic!("{mode} {kind}: marks on the turned copy and the original: {marks:?}") };
        assert!(rects_near(&[copy.union(original)], &[framed(drawn, 1.0)]), "{mode} {kind}: {copy:?} and {original:?}, not around {drawn:?}");
        assert_marks_at_each_depth(&object(vec![solid(), moved()]), by(40.0));
    }
}

/// Crop Marks on an object with two 3D effects go around the art of the one that is drawn: Revolve, or else
/// the first one. The other one does not project that art again.
#[test]
fn crop_marks_go_around_the_one_3d_effect_that_an_object_draws() {
    let d = Document::new(800.0, 800.0);
    let revolve = || fx(crate::REVOLVE, json!({"render": {"mode": "shaded"}}));
    let extrude = |depth: f64| fx("threeD.extrude", json!({"depth": depth, "rotationX": 0, "rotationY": 30, "rotationZ": 0}));
    let path = |effects: Vec<Effect>| square(398, effects);
    let holder = |effects: Vec<Effect>| group(399, vec![square(398, vec![])], effects);
    let objects: [(&str, Make); _] = [("path", &path), ("group", &holder)];
    for (kind, object) in objects {
        for (what, first, second, drawn) in [
            ("Revolve and Extrude", revolve(), extrude(200.0), revolve()),
            ("Extrude and Revolve", extrude(200.0), revolve(), revolve()),
            ("two Extrude effects", extrude(60.0), extrude(200.0), extrude(60.0)),
        ] {
            let built = crate::three_d_bounds_art_in(Some(&d), &object(vec![drawn])).unwrap().visual_bounds().unwrap();
            let both = || vec![first.clone(), second.clone()];
            let moved = vec![transform(json!({"moveH": 40}))];
            for (effects, by) in [
                ([vec![crop_marks()], both()].concat(), 0.0),
                ([both(), vec![crop_marks()]].concat(), 0.0),
                ([vec![crop_marks()], both(), moved].concat(), 40.0),
            ] {
                let marks = marks_in(&crate::crop_marks_art(Some(&d), &object(effects)).unwrap());
                let want = framed(built + Vec2::new(by, 0.0), 1.0);
                assert!(rects_near(&marks, &[want]), "{kind} with {what}, moved by {by}: {marks:?}, not {want:?}");
            }
        }
    }
}

/// Crop Marks listed before copies stay around the original of an object that a fill's Revolve draws, with
/// or without an Extrude & Bevel effect on the object or after the Revolve on the fill, which that Revolve
/// replaces.
#[test]
fn crop_marks_follow_a_fill_revolve_before_object_copies() {
    let d = Document::new(800.0, 800.0);
    let mut n = square(398, vec![]);
    let AppearanceItem::Fill(fill) = &mut n.appearance.items[0] else { panic!("expected a fill") };
    fill.effects.push(fx(crate::REVOLVE, json!({"render": {"mode": "shaded"}})));
    let built = crate::three_d_bounds_art_in(Some(&d), &n).unwrap().visual_bounds().unwrap();
    n.appearance.effects = vec![crop_marks(), transform(json!({"moveH": 300, "copies": 1})), fx("threeD.extrude", json!({"depth": 60}))];
    let visible = marks_in(&crate::crop_marks_art(Some(&d), &n).unwrap());
    n.appearance.effects[2].visible = false;
    let hidden = marks_in(&crate::crop_marks_art(Some(&d), &n).unwrap());
    let want = [framed(built, 1.0)];
    assert!(rects_near(&visible, &hidden), "marks with visible Extrude {visible:?} differ from marks with hidden Extrude {hidden:?}");
    assert!(rects_near(&visible, &want), "marks {visible:?} should surround the original at {want:?}");
    let AppearanceItem::Fill(fill) = &mut n.appearance.items[0] else { panic!("expected a fill") };
    fill.effects.push(fx("threeD.extrude", json!({"depth": 60})));
    let on_fill = marks_in(&crate::crop_marks_art(Some(&d), &n).unwrap());
    assert!(rects_near(&on_fill, &want), "marks {on_fill:?} with Extrude on the fill should surround the original at {want:?}");
}

/// Crop Marks on a symbol instance, and on a group that holds it, go around the symbol's clip group as the
/// moved clipping path in it clips, around the moved path of a symbol without a clip and around the moved
/// frame fill of area type. They include projected text beside a moved clip group in a symbol and
/// the reshaped symbol beside a type box when a later Transform moves the original and its copy.
#[test]
fn crop_marks_follow_the_effects_in_the_art_of_a_symbol_instance() {
    let outline = Rect::new(10.0, 10.0, 30.0, 30.0);
    let mut clip = Node::path(NodeId(901), shapes::rectangle(outline), Appearance::default());
    clip.set_clipping_path(true);
    clip.appearance.effects = vec![transform(json!({"moveH": 15}))];
    let clipped = Node::new(NodeId(900), NodeKind::Group { children: vec![Arc::new(clip), Arc::new(square(902, vec![]))], clip: true });
    let path = |x: f64| path_node(904, shapes::rectangle(outline + Vec2::new(x, 0.0)), vec![transform(json!({"moveH": 15}))]);
    let moved = outline + Vec2::new(15.0, 0.0);
    let mut cases = vec![
        (clipped.clone(), moved),
        (group(903, vec![clipped.clone()], vec![]), moved),
        (path(0.0), moved),
        (group(903, vec![clipped.clone(), path(50.0)], vec![]), moved.union(moved + Vec2::new(50.0, 0.0))),
    ];
    if fonts() {
        // Area type whose characters have no paint, with a frame fill that is moved.
        let frame = Rect::new(0.0, 0.0, 200.0, 150.0);
        let mut area = area_node(905, frame, vec![]);
        let mut fill = FillLayer::new(Paint::solid(Color::BLACK));
        fill.effects.push(transform(json!({"moveH": 300})));
        let NodeKind::Text(t) = &mut area.kind else { panic!("expected area type") };
        t.type_path_paint = Some(Box::new(Appearance { items: vec![AppearanceItem::Fill(fill)], ..Default::default() }));
        t.runs[0].style.fill = Paint::None;
        cases.push((area, frame + Vec2::new(300.0, 0.0)));

        let mut text = type_node(906, vec![]);
        text.transform(Affine::translate((230.0, 100.0)), false);
        let mut letters = crate::outline_text(&text).unwrap();
        letters.transform(Affine::translate((50.0, 50.0)), false);
        let (n, _) = instance(400, vec![]);
        let n = in_perspective(n);
        crate::reshape::project_leaves(&mut letters, &n.projection().unwrap(), None);
        let want = on_plane(moved + Vec2::new(50.0, 50.0)).union(letters.visual_bounds().unwrap());
        let mut d = Document::new(800.0, 800.0);
        let art = group(907, vec![clipped, text], vec![]);
        d.symbols.push(Symbol { dynamic: false, name: "Square".into(), art: Arc::new(art) });
        assert_marks_at_each_depth_in(&d, &n, want);
    } else {
        eprintln!("type skipped: built without fonts (enable vectorcraft-text's bundled-fonts to run it)");
    }
    for (art, bounds) in cases {
        let want = bounds + Vec2::new(50.0, 50.0);
        let mut d = Document::new(800.0, 800.0);
        d.symbols.push(Symbol { dynamic: false, name: "Square".into(), art: Arc::new(art) });
        let (n, _) = instance(400, vec![]);
        assert_marks_at_each_depth_in(&d, &n, want);
        assert_marks_at_each_depth_in(&d, &in_perspective(n.clone()), on_plane(want));
        let copied = || vec![crop_marks(), transform(json!({"moveV": 400, "copies": 1}))];
        let below = Vec2::new(0.0, 400.0);
        let copies = marks_in(&crate::evaluate_container(Some(&d), &group(404, vec![n.clone()], copied())).unwrap());
        assert!(rects_near(&copies, &[framed(want + below, 1.0), framed(want, 1.0)]), "{copies:?}, not around {want:?} and its copy");
        if fonts() {
            // The marks go around the frame of the type beside the instance and around the instance.
            let frame = Rect::new(0.0, 0.0, 60.0, 65.0);
            let beside = vec![n, area_node(405, frame, vec![])];
            assert_marks_at_each_depth_in(&d, &group(406, beside.clone(), vec![]), want.union(frame));
            let copies = marks_in(&crate::evaluate_container(Some(&d), &group(407, beside.clone(), copied())).unwrap());
            let both = want.union(frame);
            assert!(rects_near(&copies, &[framed(both + below, 1.0), framed(both, 1.0)]), "{copies:?}, not around {both:?} and its copy");

            let mut effects = copied();
            effects.push(transform(json!({"moveH": 35})));
            let mut marked = group(408, beside, effects);
            // The copies of a group with a linked mask carry no marks.
            marked.extras_mut().mask = Some(Box::new(vectorcraft_doc::OpacityMask::new(square(409, vec![]), true)));
            let marks = marks_in(&crate::crop_marks_art(Some(&d), &marked).unwrap());
            let want = both + Vec2::new(35.0, 0.0);
            assert!(rects_near(&marks, &[framed(want, 1.0)]), "{marks:?}, expected marks around {want:?}");
        }
    }
}

/// A group's stroke does not extend the marks around a symbol's moved clip.
#[test]
fn crop_marks_follow_a_symbols_moved_clip_inside_a_stroked_group() {
    let outline = Rect::new(10.0, 10.0, 30.0, 30.0);
    let mut clip = Node::path(NodeId(901), shapes::rectangle(outline), Appearance::default());
    clip.set_clipping_path(true);
    clip.appearance.effects.push(transform(json!({"moveH": 15})));
    let art = Node::new(NodeId(900), NodeKind::Group { children: vec![Arc::new(clip), Arc::new(square(902, vec![]))], clip: true });
    let mut d = Document::new(800.0, 800.0);
    d.symbols.push(Symbol { dynamic: false, name: "Square".into(), art: Arc::new(art) });
    let (n, _) = instance(400, vec![]);
    let mut marked = group(404, vec![n], vec![crop_marks()]);
    marked.appearance.items.push(AppearanceItem::Stroke(StrokeLayer::new(Paint::solid(Color::BLACK), 80.0)));

    let want = outline + Vec2::new(65.0, 50.0);
    let marks = marks_in(&crate::crop_marks_art(Some(&d), &marked).unwrap());
    assert!(rects_near(&marks, &[framed(want, 1.0)]), "{marks:?}, expected marks around {want:?}");
}

/// Unpainted characters in a symbol affect the rotation center after copying. The marks surround
/// the original's moved frame fill.
#[test]
fn crop_marks_turn_about_copied_unpainted_characters_in_a_symbol() {
    if !fonts() {
        eprintln!("skipped: built without fonts (enable vectorcraft-text's bundled-fonts to run it)");
        return;
    }
    let mut d = Document::new(800.0, 800.0);
    let frame = Rect::new(0.0, 0.0, 200.0, 150.0);
    let mut area = area_node(905, frame, vec![]);
    let letters = crate::outline_text(&area).unwrap().geometric_bounds().unwrap();
    let mut fill = FillLayer::new(Paint::solid(Color::BLACK));
    fill.effects.push(transform(json!({"scaleH": 25, "scaleV": 25, "moveH": 300})));
    let NodeKind::Text(t) = &mut area.kind else { panic!("expected area type") };
    t.runs[0].style.fill = Paint::None;
    t.type_path_paint = Some(Box::new(Appearance { items: vec![AppearanceItem::Fill(fill)], ..Default::default() }));
    d.symbols.push(Symbol { dynamic: false, name: "Square".into(), art: Arc::new(area) });

    let (n, _) = instance(400, vec![]);
    let effects = vec![crop_marks(), transform(json!({"moveH": 400, "copies": 1})), transform(json!({"rotate": 180}))];
    let mut marked = group(404, vec![n], effects);
    marked.extras_mut().mask = Some(Box::new(vectorcraft_doc::OpacityMask::new(square(405, vec![]), true)));

    let placed = Vec2::new(50.0, 50.0);
    let fill = frame.inflate(-75.0, -56.25) + Vec2::new(300.0, 0.0) + placed;
    let full = fill.union(letters + placed);
    let center = full.union(full + Vec2::new(400.0, 0.0)).center();
    let want = Rect::new(2.0 * center.x - fill.x1, 2.0 * center.y - fill.y1, 2.0 * center.x - fill.x0, 2.0 * center.y - fill.y0);
    let marks = marks_in(&crate::crop_marks_art(Some(&d), &marked).unwrap());
    assert!(rects_near(&marks, &[framed(want, 1.0)]), "{marks:?}, expected marks around {want:?}");
}

/// The bounds of `r`, whose coordinates are positive, on the plane of [`in_perspective`].
fn on_plane(r: Rect) -> Rect {
    let scale = |x: f64| 1.0 / (1.0 + 0.001 * x);
    Rect::new(r.x0 * scale(r.x0), r.y0 * scale(r.x1), r.x1 * scale(r.x1), r.y1 * scale(r.x0))
}

/// The bounds of the crop marks around `r` on the plane of [`in_perspective`], drawn on that plane: those of
/// the outer ends of the lines.
fn marks_on_plane(r: Rect) -> Rect {
    let f = framed(r, 1.0);
    let ends = [(f.x0, r.y0), (f.x0, r.y1), (f.x1, r.y0), (f.x1, r.y1), (r.x0, f.y0), (r.x1, f.y0), (r.x0, f.y1), (r.x1, f.y1)];
    let placed = ends.map(|(x, y)| craft_geom::Point::new(x / (1.0 + 0.001 * x), y / (1.0 + 0.001 * x)));
    placed.iter().skip(1).fold(Rect::from_points(placed[0], placed[0]), |b, p| b.union_pt(*p))
}

/// The name of an object, how to make it with effects, and its bounds before its projection.
type PlacedObject<'a> = (&'a str, Make<'a>, Rect);

/// Crop Marks listed before the copies of type and symbol instances in perspective are drawn around each
/// copy, on the plane with it, and those listed after the copies once around all of them. With a copy whose
/// marks reach past the horizon, one set of marks goes around the original.
#[test]
fn each_copy_in_perspective_has_its_crop_marks_on_the_plane() {
    let copies = |by: f64| transform(json!({"moveH": by, "copies": 1}));
    let moved = || transform(json!({"moveH": 40}));
    let mut d = Document::new(800.0, 800.0);
    let (_, art) = instance(401, vec![]);
    d.symbols.push(Symbol { dynamic: false, name: "Square".into(), art: Arc::new(art) });
    let frame = Rect::new(20.0, 10.0, 220.0, 160.0);
    let placed_instance = |effects: Vec<Effect>| in_perspective(instance(401, effects).0);
    let placed_type = |effects: Vec<Effect>| in_perspective(area_node(402, frame, effects));
    let mut objects: Vec<PlacedObject> = vec![("instance", &placed_instance, Rect::new(40.0, 40.0, 60.0, 60.0))];
    if fonts() {
        objects.push(("type", &placed_type, frame));
    } else {
        eprintln!("type skipped: built without fonts (enable vectorcraft-text's bundled-fonts to run it)");
    }
    for (what, object, flat) in objects {
        let by = |x: f64| flat + Vec2::new(x, 0.0);
        let all = framed(on_plane(flat.union(by(300.0))), 1.0);
        let marks_with = |effects: Vec<Effect>| marks_of_each_copy(&crate::crop_marks_art(Some(&d), &object(effects)).unwrap());
        let upright = marks_with(vec![crop_marks()]);
        assert_eq!(upright.len(), 1, "{what}: {upright:?}");
        for (case, effects, want) in [
            ("before the copies", vec![crop_marks(), copies(300.0)], vec![marks_on_plane(by(300.0)), marks_on_plane(flat)]),
            ("before a move", vec![crop_marks(), copies(300.0), moved()], vec![marks_on_plane(by(340.0)), marks_on_plane(by(40.0))]),
            (
                "before and after the copies",
                vec![crop_marks(), copies(300.0), crop_marks()],
                vec![marks_on_plane(by(300.0)), marks_on_plane(flat), all],
            ),
            ("past the horizon", vec![crop_marks(), copies(-1000.0 - flat.x0 + 10.0)], upright),
        ] {
            let marks = marks_with(effects);
            assert!(rects_near(&marks, &want), "{what}, {case}: {marks:?}, not {want:?}");
        }
    }
}

/// The marks on a turned copy of a symbol instance in perspective are turned with it on the plane.
#[test]
fn a_turned_copy_in_perspective_has_its_crop_marks_around_it() {
    let mut d = Document::new(800.0, 800.0);
    let upright = shapes::rectangle(Rect::new(-10.0, -20.0, 10.0, 20.0));
    let art = Node::path(NodeId(900), upright, Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0));
    d.symbols.push(Symbol { dynamic: false, name: "Square".into(), art: Arc::new(art) });
    let turned = transform(json!({"rotate": 90, "moveH": 300, "copies": 1}));
    let (n, _) = instance(401, vec![crop_marks(), turned]);
    let want = [marks_on_plane(Rect::new(330.0, 40.0, 370.0, 60.0)), marks_on_plane(Rect::new(40.0, 30.0, 60.0, 70.0))];
    let marks = marks_of_each_copy(&crate::crop_marks_art(Some(&d), &in_perspective(n)).unwrap());
    assert!(rects_near(&marks, &want), "{marks:?}, expected {want:?}");
}

/// Copies of an object in perspective or with a 3D effect have no marks of their own when the object has a
/// linked opacity mask, or when it is drawn without its copies. One set goes around the original.
#[test]
fn copies_without_crop_marks_of_their_own_leave_one_set_around_the_original() {
    let mut d = Document::new(800.0, 800.0);
    let (_, art) = instance(401, vec![]);
    d.symbols.push(Symbol { dynamic: false, name: "Square".into(), art: Arc::new(art) });
    let solid = fx("threeD.extrude", json!({"depth": 60, "rotationX": 0, "rotationY": 30, "rotationZ": 0, "render": {"mode": "shaded"}}));
    let placed = |effects: Vec<Effect>| in_perspective(instance(401, effects).0);
    let built = |effects: Vec<Effect>| square(398, [vec![solid.clone()], effects].concat());
    let objects: [(&str, Make); _] = [("in perspective", &placed), ("with a 3D effect", &built)];
    for (what, object) in objects {
        let copied = object(vec![crop_marks(), transform(json!({"moveH": 300, "copies": 1}))]);
        let sets = |n: &Node| marks_of_each_copy(&crate::crop_marks_art(Some(&d), n).unwrap());
        assert_eq!(sets(&copied).len(), 2, "{what}: marks on each copy");
        let original = sets(&object(vec![crop_marks()]));
        assert_eq!(original.len(), 1, "{what}: {original:?}");

        let undrawn = vectorcraft_doc::live::without_copies(|| sets(&copied));
        assert!(rects_near(&undrawn, &original), "{what}, drawn without its copies: {undrawn:?}, expected {original:?}");
        let mut masked = copied;
        masked.extras_mut().mask = Some(Box::new(vectorcraft_doc::OpacityMask::new(square(430, vec![]), true)));
        let masked = sets(&masked);
        assert!(rects_near(&masked, &original), "{what}, with a linked mask: {masked:?}, expected {original:?}");
    }
}

/// When the effect budget stops the copies of a symbol instance in perspective, one set of marks goes around
/// the original.
#[test]
fn copies_in_perspective_past_the_budget_leave_one_set_of_crop_marks() {
    let mut d = Document::new(800.0, 800.0);
    d.symbols.push(Symbol { dynamic: false, name: "Square".into(), art: Arc::new(path_node(900, wavy(30_000), vec![])) });
    let (n, _) = instance(401, vec![crop_marks(), transform(json!({"moveV": 50, "copies": 1000}))]);
    let drawn = marks_of_each_copy(&crate::reshape::own_effects_art(Some(&d), &n).unwrap()).len();
    assert!(drawn > 1 && drawn < 1001, "{drawn}");

    let original = in_perspective(instance(401, vec![crop_marks()]).0);
    let want = marks_of_each_copy(&crate::crop_marks_art(Some(&d), &original).unwrap());
    let marks = marks_of_each_copy(&crate::crop_marks_art(Some(&d), &in_perspective(n)).unwrap());
    assert_eq!(marks.len(), 1, "{marks:?}");
    assert!(rects_near(&marks, &want), "{marks:?}, expected {want:?}");
}

/// Art that a clip group in the symbol hides can be past the horizon: only what the clipping path shows counts.
#[test]
fn clipped_symbol_copies_keep_their_crop_marks_at_the_horizon() {
    let mut d = Document::new(800.0, 800.0);
    let copies = transform(json!({"moveH": -900, "copies": 1}));
    let (n, mut clip) = instance(401, vec![crop_marks(), copies]);
    *clip.appearance = Appearance::default();
    clip.set_clipping_path(true);
    let wide = Node::path(
        NodeId(901),
        shapes::rectangle(Rect::new(-200.0, -10.0, 10.0, 10.0)),
        Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0),
    );
    let art = Node::new(NodeId(902), NodeKind::Group { children: vec![Arc::new(clip), Arc::new(wide)], clip: true });
    d.symbols.push(Symbol { dynamic: false, name: "Square".into(), art: Arc::new(art) });

    // The copy's hidden edge is at x = -1050. Its clip starts at -860 and its marks at -887.
    let flat = Rect::new(40.0, 40.0, 60.0, 60.0);
    let want = [marks_on_plane(flat + Vec2::new(-900.0, 0.0)), marks_on_plane(flat)];
    let marks = marks_of_each_copy(&crate::crop_marks_art(Some(&d), &in_perspective(n)).unwrap());
    assert!(rects_near(&marks, &want), "{marks:?}, expected {want:?}");
}

/// An object in a hidden group of a symbol draws nothing, so its 3D effect leaves the copies in perspective
/// their own marks.
#[test]
fn a_hidden_3d_object_in_a_symbol_leaves_each_copy_in_perspective_its_crop_marks() {
    let mut d = Document::new(800.0, 800.0);
    let (n, shown) = instance(401, vec![crop_marks(), transform(json!({"moveH": 300, "copies": 1}))]);
    // Hidden members count in the box of a group, so the object is inside the shown square.
    let mut solid = square(902, vec![fx(crate::EXTRUDE, json!({"depth": 60, "rotationY": 30, "render": {"mode": "shaded"}}))]);
    solid.transform(Affine::scale(0.1), false);
    let mut hidden = group(903, vec![solid], vec![]);
    hidden.visible = false;
    d.symbols.push(Symbol { dynamic: false, name: "Square".into(), art: Arc::new(group(904, vec![shown, hidden], vec![])) });
    let flat = Rect::new(40.0, 40.0, 60.0, 60.0);
    let want = [marks_on_plane(flat + Vec2::new(300.0, 0.0)), marks_on_plane(flat)];
    let marks = marks_of_each_copy(&crate::crop_marks_art(Some(&d), &in_perspective(n)).unwrap());
    assert!(rects_near(&marks, &want), "{marks:?}, expected {want:?}");
}

/// A symbol in perspective that shows a 3D object in a nested symbol has one set of marks, around the
/// original without its copies.
#[test]
fn a_nested_symbol_with_a_3d_effect_has_one_set_of_crop_marks_in_perspective() {
    let mut d = Document::new(800.0, 800.0);
    let (inner, mut art) = instance(402, vec![]);
    art.appearance.effects.push(fx(crate::EXTRUDE, json!({"depth": 60, "rotationY": 30, "render": {"mode": "shaded"}})));
    d.symbols.push(Symbol { dynamic: false, name: "Square".into(), art: Arc::new(art) });
    d.symbols.push(Symbol { dynamic: false, name: "Nested".into(), art: Arc::new(group(403, vec![inner], vec![])) });
    let mut n = Node::new(NodeId(401), NodeKind::SymbolInstance { symbol: "Nested".into(), xf: Affine::IDENTITY });
    n.appearance.effects = vec![crop_marks(), transform(json!({"moveH": 300, "copies": 1}))];

    // The nested solid uses a single crop-mark frame around the original.
    let marks = marks_of_each_copy(&crate::crop_marks_art(Some(&d), &in_perspective(n)).unwrap());
    assert_eq!(marks.len(), 1, "{marks:?}");
}

/// Offset Path can take a copy past the horizon while its marks stay in front of it.
#[test]
fn a_copy_offset_past_the_horizon_leaves_one_set_of_crop_marks() {
    let mut d = Document::new(800.0, 800.0);
    let copies = transform(json!({"moveH": -1000, "copies": 1}));
    let offset = fx("path.offsetPath", json!({"offset": 50}));
    let (flat, art) = instance(401, vec![crop_marks(), copies, offset]);
    d.symbols.push(Symbol { dynamic: false, name: "Square".into(), art: Arc::new(art) });

    let evaluated = crate::reshape::own_effects_art(Some(&d), &flat).unwrap();
    let marks = marks_of_each_copy(&evaluated);
    assert_eq!(marks.len(), 2, "the flat art has a set of marks for each copy");
    assert!(marks[0].x0 > -1000.0 && marks[1].x0 > -1000.0, "both sets of marks stay in front of the horizon");
    let artwork = crate::without_carried_marks(&evaluated);
    assert!(artwork.geometric_bounds().unwrap().x0 < -1000.0, "the offset copy crosses the horizon");

    let original = in_perspective(instance(401, vec![crop_marks()]).0);
    let want = marks_of_each_copy(&crate::crop_marks_art(Some(&d), &original).unwrap());
    let marks = marks_of_each_copy(&crate::crop_marks_art(Some(&d), &in_perspective(flat)).unwrap());
    assert_eq!(marks.len(), 1, "the copy past the horizon leaves one set of marks");
    assert!(rects_near(&marks, &want), "{marks:?}, expected the original's marks {want:?}");
}

/// Bloat bends a copy past the horizon between its anchors while its marks stay in front.
#[test]
fn a_copy_curving_past_the_horizon_leaves_one_set_of_crop_marks() {
    let mut d = Document::new(800.0, 800.0);
    let frame = Rect::new(0.0, 0.0, 200.0, 100.0);
    let art = Node::path(NodeId(900), shapes::rectangle(frame), Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0));
    d.symbols.push(Symbol { dynamic: false, name: "Square".into(), art: Arc::new(art) });
    let flat = frame + Vec2::new(50.0, 50.0);

    for (by, crosses) in [(-1020.0, true), (-800.0, false)] {
        let offset = Vec2::new(by, 0.0);
        let copies = transform(json!({"moveH": by, "copies": 1}));
        let bloat = fx("distort.puckerBloat", json!({"amount": 80}));
        let (n, _) = instance(401, vec![crop_marks(), copies, bloat]);
        let evaluated = crate::reshape::own_effects_art(Some(&d), &n).unwrap();
        let marks = marks_of_each_copy(&evaluated);
        assert!(rects_near(&marks, &[framed(flat + offset, 1.0), framed(flat, 1.0)]));
        assert!(marks[0].x0 > -1000.0, "{by}: the marks of the copy stay in front of the horizon");
        let artwork = crate::without_carried_marks(&evaluated);
        let mut handle_past = false;
        artwork.walk(&mut |piece| {
            if let Some(path) = piece.path_data() {
                for a in path.subpaths.iter().flat_map(|sp| &sp.anchors) {
                    assert!(a.p.x > -1000.0);
                    handle_past |= a.h_in.x.min(a.h_out.x) < -1000.0;
                }
            }
        });
        assert!(handle_past);
        assert_eq!(artwork.geometric_bounds().unwrap().x0 < -1000.0, crosses);

        let marks = marks_of_each_copy(&crate::crop_marks_art(Some(&d), &in_perspective(n)).unwrap());
        let want = if crosses { vec![framed(on_plane(flat), 1.0)] } else { vec![marks_on_plane(flat + offset), marks_on_plane(flat)] };
        assert!(rects_near(&marks, &want), "{by}: {marks:?}, expected {want:?}");
    }
}

/// The copies of a symbol instance in perspective with a 3D effect have their crop marks where the upright
/// solids of each copy are.
#[test]
fn the_solids_of_an_instance_in_perspective_have_their_crop_marks_upright() {
    let mut d = Document::new(800.0, 800.0);
    let (_, art) = instance(401, vec![]);
    d.symbols.push(Symbol { dynamic: false, name: "Square".into(), art: Arc::new(art) });
    let solid = || fx("threeD.extrude", json!({"depth": 60, "rotationX": 0, "rotationY": 30, "rotationZ": 0, "render": {"mode": "shaded"}}));
    let object = |effects: Vec<Effect>| in_perspective(instance(401, effects).0);
    let built = crate::three_d_bounds_art_in(Some(&d), &object(vec![solid()])).unwrap().visual_bounds().unwrap();
    let copies = transform(json!({"moveH": 300, "copies": 1}));
    let marks = marks_of_each_copy(&crate::crop_marks_art(Some(&d), &object(vec![crop_marks(), solid(), copies])).unwrap());
    let want = [framed(built + Vec2::new(300.0, 0.0), 1.0), framed(built, 1.0)];
    assert!(rects_near(&marks, &want), "{marks:?}, not {want:?}");
}

/// Copies in perspective keep their own crop marks when only an empty corner of the box around all the
/// marks is past a slanted horizon.
#[test]
fn copies_beside_a_slanted_horizon_keep_their_crop_marks() {
    let mut d = Document::new(800.0, 800.0);
    let (_, art) = instance(401, vec![]);
    d.symbols.push(Symbol { dynamic: false, name: "Square".into(), art: Arc::new(art) });
    // Points where x + y is 1000 or more are past the horizon: the corner (637, 637) of the box, but no mark
    // around the copies 550 pt down or to the right.
    let along = transform(json!({"moveH": 550, "copies": 1}));
    let down = transform(json!({"moveV": 550, "copies": 1}));
    let slanted = |effects: Vec<Effect>| {
        let mut n = in_perspective(instance(401, effects).0);
        n.extras_mut().perspective.as_mut().unwrap().projection = Some([1.0, 0.0, 0.0, 0.0, 1.0, 0.0, -0.001, -0.001, 1.0]);
        n
    };
    let sets = |effects: Vec<Effect>| marks_of_each_copy(&crate::crop_marks_art(Some(&d), &slanted(effects)).unwrap()).len();
    let turned = transform(json!({"moveH": 550, "moveV": -550, "copies": 1}));
    assert_eq!(sets(vec![crop_marks(), down.clone()]), 2, "one copy below the original");
    assert_eq!(sets(vec![crop_marks(), down.clone(), turned]), 4, "copies on both sides of the box");
    assert_eq!(sets(vec![crop_marks(), down, along]), 1, "a copy past the horizon");
}

/// Area type 905 in `frame` with characters that have no paint and a black frame fill that an effect of its
/// own moves 300 pt to the right.
fn moved_frame_fill(frame: Rect) -> Node {
    let mut area = area_node(905, frame, vec![]);
    let mut fill = FillLayer::new(Paint::solid(Color::BLACK));
    fill.effects.push(transform(json!({"moveH": 300})));
    let NodeKind::Text(t) = &mut area.kind else { panic!("expected area type") };
    t.runs[0].style.fill = Paint::None;
    t.type_path_paint = Some(Box::new(Appearance { items: vec![AppearanceItem::Fill(fill)], ..Default::default() }));
    area
}

/// Characters without a paint beside a reshaped frame fill in a symbol do not widen the crop marks when the
/// instance has a Transform effect of its own, on the instance, in groups, in perspective and on copies.
#[test]
fn crop_marks_leave_out_unpainted_characters_in_a_symbol_instance_that_moves() {
    if !fonts() {
        eprintln!("skipped: built without fonts (enable vectorcraft-text's bundled-fonts to run it)");
        return;
    }
    let mut d = Document::new(800.0, 800.0);
    let frame = Rect::new(0.0, 0.0, 200.0, 150.0);
    d.symbols.push(Symbol { dynamic: false, name: "Square".into(), art: Arc::new(moved_frame_fill(frame)) });

    let moved = || transform(json!({"moveH": 40}));
    let copied = || vec![crop_marks(), transform(json!({"moveV": 400, "copies": 1}))];
    let still = frame + Vec2::new(350.0, 50.0);
    let want = still + Vec2::new(40.0, 0.0);
    let (n, _) = instance(400, vec![moved()]);
    assert_marks_at_each_depth_in(&d, &n, want);
    assert_marks_at_each_depth_in(&d, &in_perspective(n.clone()), on_plane(want));

    let pair = |r: Rect| [framed(r + Vec2::new(0.0, 400.0), 1.0), framed(r, 1.0)];
    let holder = group(404, vec![n], copied());
    let marks = marks_in(&crate::evaluate_container(Some(&d), &holder).unwrap());
    assert!(rects_near(&marks, &pair(want)), "copies of a group: {marks:?}, not around {want:?} and its copy");
    let (own, _) = instance(400, copied());
    let marks = marks_in(&crate::reshape::own_effects_art(Some(&d), &own).unwrap());
    assert!(rects_near(&marks, &pair(still)), "copies of the instance: {marks:?}, not around {still:?} and its copy");

    // A group in the symbol paints the characters, and an override of the instance takes that fill away.
    let symbol = d.symbols.first_mut().unwrap();
    let mut painted = group(906, vec![Node::clone(&symbol.art)], vec![]);
    painted.appearance.items.push(AppearanceItem::Fill(FillLayer::new(Paint::solid(Color::BLACK))));
    (symbol.dynamic, symbol.art) = (true, Arc::new(painted));
    let (mut cleared, _) = instance(400, vec![moved()]);
    cleared.extras_mut().symbol_overrides.push(vectorcraft_doc::SymbolOverride { fill: Some(Paint::None), ..Default::default() });
    assert_marks_at_each_depth_in(&d, &cleared, want);
}

/// A painted group in a symbol does not paint the characters inside its nested symbol instance.
#[test]
fn crop_marks_leave_out_unpainted_characters_under_a_painted_group_in_a_symbol() {
    if !fonts() {
        eprintln!("skipped: built without fonts (enable vectorcraft-text's bundled-fonts to run it)");
        return;
    }
    let mut d = Document::new(800.0, 800.0);
    let frame = Rect::new(0.0, 0.0, 200.0, 150.0);
    d.symbols.push(Symbol { dynamic: false, name: "Inner".into(), art: Arc::new(moved_frame_fill(frame)) });

    let mut inner = instance_of("Inner", &[]);
    inner.id = NodeId(906);
    let mut painted = group(907, vec![inner], vec![]);
    painted.appearance.items.push(AppearanceItem::Fill(FillLayer::new(Paint::solid(Color::BLACK))));
    d.symbols.push(Symbol { dynamic: false, name: "Square".into(), art: Arc::new(painted) });
    let (n, _) = instance(400, vec![transform(json!({"moveH": 40})), crop_marks()]);
    let marks = marks_in(&crate::crop_marks_art(Some(&d), &n).unwrap());
    let want = framed(frame + Vec2::new(440.0, 100.0), 1.0);
    assert!(rects_near(&marks, &[want]), "{marks:?}, expected {want:?}");
}

/// Live objects whose objects are the type of [`moved_frame_fill`] in a frame of 200 by 150 pt, with the
/// bounds of the moved frame fills in the art of each.
fn live_objects_of_moved_frame_fills() -> Vec<(&'static str, Node, Rect)> {
    let frame = Rect::new(0.0, 0.0, 200.0, 150.0);
    let type_at = |down: f64| Arc::new(moved_frame_fill(frame + Vec2::new(0.0, down)));
    let spec = Box::new(BlendSpec { spacing: BlendSpacing::Steps(1), ..Default::default() });
    let blend = Node::new(NodeId(910), NodeKind::Blend { children: vec![type_at(0.0), type_at(400.0)], spec });
    let kind = RepeatKind::Mirror { angle: 0.0, center: Point::new(100.0, 200.0) };
    let mirror = Node::new(NodeId(911), NodeKind::Repeat(RepeatSpec { kind, source: vec![type_at(0.0)] }));
    vec![("a blend", blend, Rect::new(300.0, 0.0, 500.0, 550.0)), ("a mirror", mirror, Rect::new(300.0, 0.0, 500.0, 400.0))]
}

/// Characters without a paint in the art of a blend and of a mirror do not widen the crop marks around it,
/// when it has a Transform effect of its own and when a group with one and a linked opacity mask holds it
/// too. The fill of a group around the live object paints them, and the marks then include them.
#[test]
fn crop_marks_leave_out_unpainted_characters_in_live_objects() {
    if !fonts() {
        eprintln!("skipped: built without fonts (enable vectorcraft-text's bundled-fonts to run it)");
        return;
    }
    let d = Document::new(800.0, 800.0);
    let moved = || transform(json!({"moveH": 40}));
    let by = Vec2::new(40.0, 0.0);
    for (what, n, drawn) in live_objects_of_moved_frame_fills() {
        eprintln!("{what}");
        assert_marks_at_each_depth_in(&d, &n, drawn);
        let mut own = n.clone();
        own.appearance.effects.push(moved());
        assert_marks_at_each_depth_in(&d, &own, drawn + by);
        let mut masked = group(912, vec![n.clone()], vec![moved()]);
        masked.extras_mut().mask = Some(Box::new(vectorcraft_doc::OpacityMask::new(square(913, vec![]), true)));
        assert_marks_at_each_depth_in(&d, &masked, drawn + by);

        let mut painted = group(914, vec![n], vec![crop_marks()]);
        painted.appearance.items.push(AppearanceItem::Fill(FillLayer::new(Paint::solid(Color::BLACK))));
        let marks = marks_in(&crate::crop_marks_art(Some(&d), &painted).unwrap());
        assert!(marks.len() == 1 && marks[0].x0 < 100.0, "{what} in a painted group: {marks:?}, expected its characters inside");
    }
}

/// The marks on each copy of a group that holds a blend or a mirror leave out the characters without a
/// paint, and the copies have no flag on those characters. So does the one set of marks around a blend, a
/// mirror and a group with a linked opacity mask, whose copies have no marks of their own.
#[test]
fn crop_marks_on_copies_leave_out_unpainted_characters_in_live_objects() {
    if !fonts() {
        eprintln!("skipped: built without fonts (enable vectorcraft-text's bundled-fonts to run it)");
        return;
    }
    let d = Document::new(800.0, 800.0);
    let copied = || vec![crop_marks(), transform(json!({"moveV": 900, "copies": 1}))];
    for (what, n, drawn) in live_objects_of_moved_frame_fills() {
        let want = [framed(drawn + Vec2::new(0.0, 900.0), 1.0), framed(drawn, 1.0)];
        let mut own = n.clone();
        own.appearance.effects = copied();
        let holder = group(912, vec![n], copied());
        let mut masked = holder.clone();
        masked.extras_mut().mask = Some(Box::new(vectorcraft_doc::OpacityMask::new(square(913, vec![]), true)));
        let art = crate::evaluate_container(Some(&d), &holder).unwrap();
        let marks = marks_in(&art);
        assert!(rects_near(&marks, &want), "copies of a group with {what}: {marks:?}, not {want:?}");
        let mut left = 0;
        art.walk(&mut |c| left += usize::from(c.extras().unpainted_letters));
        assert_eq!(left, 0, "{what}: characters still marked in the drawn art");

        for (place, n) in [("alone", own), ("in a masked group", masked)] {
            let marks = marks_in(&crate::crop_marks_art(Some(&d), &n).unwrap());
            assert!(rects_near(&marks, &want[1..]), "{what} {place}: {marks:?}, not {:?}", &want[1..]);
        }
    }
}

/// A symbol that shows a blend or a mirror of such type, on an instance that moves, and in a group that
/// moves an instance without effects of its own, alone and with a linked opacity mask.
#[test]
fn crop_marks_leave_out_unpainted_characters_in_symbols_that_a_group_moves() {
    if !fonts() {
        eprintln!("skipped: built without fonts (enable vectorcraft-text's bundled-fonts to run it)");
        return;
    }
    let mut d = Document::new(800.0, 800.0);
    let frame = Rect::new(0.0, 0.0, 200.0, 150.0);
    let mut shown = live_objects_of_moved_frame_fills();
    shown.push(("the type", moved_frame_fill(frame), frame + Vec2::new(300.0, 0.0)));
    let moved = || vec![transform(json!({"moveH": 40}))];
    for (what, art, drawn) in shown {
        eprintln!("{what}");
        d.symbols = vec![Symbol { dynamic: false, name: "Square".into(), art: Arc::new(art) }];
        let want = drawn + Vec2::new(90.0, 50.0);
        assert_marks_at_each_depth_in(&d, &instance(400, moved()).0, want);
        let mut holder = group(404, vec![instance(400, vec![]).0], moved());
        assert_marks_at_each_depth_in(&d, &holder, want);
        holder.extras_mut().mask = Some(Box::new(vectorcraft_doc::OpacityMask::new(square(405, vec![]), true)));
        assert_marks_at_each_depth_in(&d, &holder, want);
    }
}

/// Crop Marks after an Offset Path effect of a group go around the offset frame fill of the type in it,
/// without the characters that have no paint.
#[test]
fn crop_marks_leave_out_unpainted_characters_that_a_group_offsets() {
    if !fonts() {
        eprintln!("skipped: built without fonts (enable vectorcraft-text's bundled-fonts to run it)");
        return;
    }
    let frame = Rect::new(0.0, 0.0, 200.0, 150.0);
    let offset = fx("path.offsetPath", json!({"offset": 10}));
    let n = group(404, vec![moved_frame_fill(frame)], vec![offset]);
    assert_marks_at_each_depth(&n, (frame + Vec2::new(300.0, 0.0)).inflate(10.0, 10.0));
}

/// The pieces that a Divide effect in a symbol makes of characters without a paint do not widen the marks
/// around an instance that moves.
#[test]
fn crop_marks_leave_out_the_divided_pieces_of_unpainted_characters() {
    if !fonts() {
        eprintln!("skipped: built without fonts (enable vectorcraft-text's bundled-fonts to run it)");
        return;
    }
    let mut d = Document::new(800.0, 800.0);
    let frame = Rect::new(0.0, 0.0, 200.0, 150.0);
    let divided = group(906, vec![moved_frame_fill(frame)], vec![fx("pathfinder.divide", json!({}))]);
    d.symbols.push(Symbol { dynamic: false, name: "Square".into(), art: Arc::new(divided) });
    let (n, _) = instance(400, vec![transform(json!({"moveH": 40}))]);
    assert_marks_at_each_depth_in(&d, &n, frame + Vec2::new(390.0, 50.0));
}

/// The fill of a group does not paint the characters in the art of a symbol instance that an envelope in the
/// group bends, so the marks leave them out. It paints those of type that the envelope bends itself, and the
/// fill of a group in the envelope paints those of the instance.
#[test]
fn crop_marks_keep_group_paint_off_the_characters_of_a_bent_instance() {
    use vectorcraft_doc::live::{EnvelopeKind, EnvelopeOptions};
    if !fonts() {
        eprintln!("skipped: built without fonts (enable vectorcraft-text's bundled-fonts to run it)");
        return;
    }
    let mut d = Document::new(800.0, 800.0);
    let frame = Rect::new(0.0, 0.0, 200.0, 150.0);
    d.symbols.push(Symbol { dynamic: false, name: "Square".into(), art: Arc::new(moved_frame_fill(frame)) });
    let painted = |content: Node| {
        let envelope = NodeKind::Envelope {
            content: vec![Arc::new(content)],
            kind: Box::new(EnvelopeKind::Warp { style: "arc".into(), bend: 0.0, h: 0.0, v: 0.0, horizontal: true, version: 1 }),
            frame: Box::new(Affine::IDENTITY),
            options: EnvelopeOptions::default(),
            fidelity: 50.0,
            editing: false,
        };
        let mut n = group(404, vec![Node::new(NodeId(403), envelope)], vec![crop_marks()]);
        n.appearance.items.push(AppearanceItem::Fill(FillLayer::new(Paint::solid(Color::BLACK))));
        let marks = marks_in(&crate::crop_marks_art(Some(&d), &n).unwrap());
        assert_eq!(marks.len(), 1, "{marks:?}, expected one set of marks");
        marks[0]
    };
    let bent = painted(instance(400, vec![]).0);
    assert!(bent.x0 > 200.0, "{bent:?}, expected the characters of the instance outside");
    let own = painted(moved_frame_fill(frame));
    assert!(own.x0 < 100.0, "{own:?}, expected the characters of the type inside");
    let mut filled = group(402, vec![instance(400, vec![]).0], vec![]);
    filled.appearance.items.push(AppearanceItem::Fill(FillLayer::new(Paint::solid(Color::BLACK))));
    let inside = painted(filled);
    assert!(inside.x0 < 200.0, "{inside:?}, expected the characters painted in the envelope inside");
}

/// The marks go around the characters where a moved fill of a group paints them, for type and for a mirror
/// of it with a Transform effect of their own.
#[test]
fn crop_marks_include_characters_that_a_moved_group_fill_paints() {
    if !fonts() {
        eprintln!("skipped: built without fonts (enable vectorcraft-text's bundled-fonts to run it)");
        return;
    }
    let d = Document::new(800.0, 800.0);
    let mut members = vec![("the type", moved_frame_fill(Rect::new(0.0, 0.0, 200.0, 150.0)))];
    members.extend(live_objects_of_moved_frame_fills().into_iter().map(|(what, n, _)| (what, n)));
    for (what, mut member) in members {
        member.appearance.effects.push(transform(json!({"moveH": 40})));
        let mut n = group(404, vec![member], vec![crop_marks()]);
        let mut fill = FillLayer::new(Paint::solid(Color::BLACK));
        fill.effects.push(transform(json!({"moveH": -600})));
        n.appearance.items.push(AppearanceItem::Fill(fill));
        let marks = marks_in(&crate::crop_marks_art(Some(&d), &n).unwrap());
        // The moved frame fill of the type starts at 340 - 600 pt, and its characters start near 40 - 600 pt.
        assert!(marks.len() == 1 && marks[0].x0 < -500.0, "{what}: {marks:?}, expected the characters 600 pt to the left inside");
    }
}

/// The marks go around the characters where a moved fill of a group paints them, and not around their first
/// place, which nothing paints: for the marks around the group, in a group that moves, and on each copy of a
/// group that holds it. A second fill that stays in place paints the first place too.
#[test]
fn crop_marks_leave_out_the_first_place_of_characters_that_a_moved_group_fill_paints() {
    if !fonts() {
        eprintln!("skipped: built without fonts (enable vectorcraft-text's bundled-fonts to run it)");
        return;
    }
    let d = Document::new(800.0, 800.0);
    // The characters start near 0 pt, their moved copy near 150 pt, and the moved frame fill at 300 pt.
    let painted = |effects: Vec<Effect>| {
        let mut n = group(404, vec![moved_frame_fill(Rect::new(0.0, 0.0, 200.0, 150.0))], effects);
        let mut fill = FillLayer::new(Paint::solid(Color::BLACK));
        fill.effects.push(transform(json!({"moveH": 150, "moveV": 600})));
        n.appearance.items.push(AppearanceItem::Fill(fill));
        n
    };
    let marks_of = |n: &Node| marks_in(&crate::crop_marks_art(Some(&d), n).unwrap());
    let starts_at_the_moved_copy = |r: &Rect| r.x0 > 100.0 && r.x0 < 250.0;

    let own = marks_of(&painted(vec![crop_marks()]));
    assert!(own.len() == 1 && starts_at_the_moved_copy(&own[0]), "{own:?}, expected the left edge near 123 pt");

    let around = marks_of(&group(405, vec![painted(vec![])], vec![transform(json!({"moveV": 40})), crop_marks()]));
    let want = own[0] + Vec2::new(0.0, 40.0);
    assert!(rects_near(&around, &[want]), "in a group that moves: {around:?}, expected {want:?}");

    let copied = group(405, vec![painted(vec![])], vec![crop_marks(), transform(json!({"moveV": 2000, "copies": 1}))]);
    let copies = marks_in(&crate::evaluate_container(Some(&d), &copied).unwrap());
    let want = [own[0] + Vec2::new(0.0, 2000.0), own[0]];
    assert!(rects_near(&copies, &want), "on copies: {copies:?}, expected {want:?}");

    let mut twice = painted(vec![crop_marks()]);
    twice.appearance.items.push(AppearanceItem::Fill(FillLayer::new(Paint::solid(Color::BLACK))));
    let twice = marks_of(&twice);
    assert!(twice.len() == 1 && twice[0].x0 < 50.0, "with a second fill in place: {twice:?}, expected the first place inside");
}

/// Offset Path on a group reshapes the 3D art in it, also that of a symbol, when the group holds type with a
/// moved frame fill and characters without a paint. The frame fill lies on the 3D art, so the marks are
/// those of the group without the type.
#[test]
fn crop_marks_around_offset_3d_art_are_the_same_beside_type_with_a_moved_frame_fill() {
    if !fonts() {
        eprintln!("skipped: built without fonts (enable vectorcraft-text's bundled-fonts to run it)");
        return;
    }
    let mut block = square(900, vec![fx("threeD.extrude", json!({"depth": 60, "rotationX": 0, "rotationY": 30, "rotationZ": 0}))]);
    *block.path_data_mut().unwrap() = shapes::rectangle(Rect::new(0.0, 0.0, 400.0, 400.0));
    // The characters are to the left of the block, and the moved frame fill is at 160 pt to 260 pt.
    let text = moved_frame_fill(Rect::new(-140.0, 100.0, -40.0, 200.0));
    let mut d = Document::new(800.0, 800.0);
    let mut marks_around = |members: Vec<Node>, in_symbol: bool| {
        let shown = if in_symbol {
            d.symbols = vec![Symbol { dynamic: false, name: "Square".into(), art: Arc::new(group(906, members, vec![])) }];
            vec![instance(400, vec![]).0]
        } else {
            members
        };
        let n = group(404, shown, vec![fx("path.offsetPath", json!({"offset": 50})), crop_marks()]);
        marks_in(&crate::crop_marks_art(Some(&d), &n).unwrap())
    };
    for in_symbol in [true, false] {
        let want = marks_around(vec![block.clone()], in_symbol);
        assert_eq!(want.len(), 1, "in a symbol: {in_symbol}, {want:?}");
        let marks = marks_around(vec![block.clone(), text.clone()], in_symbol);
        assert!(rects_near(&marks, &want), "in a symbol: {in_symbol}, {marks:?}, expected {want:?}");
    }
}

/// Two instances of one symbol in a third that moves: the fill of the symbol's group paints the characters
/// in one, and an override takes that fill away in the other. The marks include only the painted characters.
#[test]
fn crop_marks_tell_the_characters_of_nested_instances_apart() {
    if !fonts() {
        eprintln!("skipped: built without fonts (enable vectorcraft-text's bundled-fonts to run it)");
        return;
    }
    let mut d = Document::new(800.0, 800.0);
    let frame = Rect::new(0.0, 0.0, 200.0, 150.0);
    let mut filled = group(906, vec![moved_frame_fill(frame)], vec![]);
    filled.appearance.items.push(AppearanceItem::Fill(FillLayer::new(Paint::solid(Color::BLACK))));
    d.symbols.push(Symbol { dynamic: true, name: "Inner".into(), art: Arc::new(filled) });
    let inner = |id: u64, down: f64, cleared: bool| {
        let mut n = Node::new(NodeId(id), NodeKind::SymbolInstance { symbol: "Inner".into(), xf: Affine::translate((0.0, down)) });
        if cleared {
            n.extras_mut().symbol_overrides.push(vectorcraft_doc::SymbolOverride { fill: Some(Paint::None), ..Default::default() });
        }
        n
    };
    let mut marks_around = |members: Vec<Node>| {
        d.symbols.retain(|s| s.name != "Square");
        d.symbols.push(Symbol { dynamic: false, name: "Square".into(), art: Arc::new(group(909, members, vec![])) });
        let (n, _) = instance(400, vec![transform(json!({"moveH": 40})), crop_marks()]);
        let marks = marks_in(&crate::crop_marks_art(Some(&d), &n).unwrap());
        assert_eq!(marks.len(), 1, "{marks:?}, expected one set of marks");
        marks[0]
    };
    let cleared = marks_around(vec![inner(907, 0.0, true)]);
    let want = framed(frame + Vec2::new(390.0, 50.0), 1.0);
    assert!(rects_near(&[cleared], &[want]), "cleared: {cleared:?}, expected {want:?}");
    let painted = marks_around(vec![inner(908, 400.0, false)]);
    assert!(painted.x0 < 200.0, "painted: {painted:?}, expected its characters inside");
    let both = marks_around(vec![inner(907, 0.0, true), inner(908, 400.0, false)]);
    let want = cleared.union(painted);
    assert!(rects_near(&[both], &[want]), "both: {both:?}, expected {want:?}");
}

/// Each copy in the second stage has marks around both painted frames of the first stage.
#[test]
fn a_symbols_second_crop_mark_stage_surrounds_both_painted_frames() {
    if !fonts() {
        eprintln!("skipped: built without fonts (enable vectorcraft-text's bundled-fonts to run it)");
        return;
    }
    let mut d = Document::new(800.0, 800.0);
    let frame = Rect::new(0.0, 0.0, 200.0, 150.0);
    d.symbols.push(Symbol { dynamic: false, name: "Square".into(), art: Arc::new(moved_frame_fill(frame)) });

    let first = transform(json!({"moveV": 400, "copies": 1}));
    let second = transform(json!({"moveH": 500, "copies": 1}));
    let (n, _) = instance(400, vec![crop_marks(), first, crop_marks(), second]);
    let art = crate::reshape::own_effects_art(Some(&d), &n).unwrap();
    let marks = marks_in(&art);
    assert_eq!(marks.len(), 6, "each second-stage piece carries two first-stage sets and one second-stage set");
    let painted = frame + Vec2::new(350.0, 50.0);
    let both = painted.union(painted + Vec2::new(0.0, 400.0));
    let copy = framed(both + Vec2::new(500.0, 0.0), 1.0);
    let original = framed(both, 1.0);
    assert!(rects_near(&marks[2..3], &[copy]), "{marks:?}, expected the second-stage copy's marks around {both:?} moved right");
    assert!(rects_near(&marks[5..6], &[original]), "{marks:?}, expected the second-stage original's marks around {both:?}");
}

/// Crop Marks on type and symbol instances in perspective go around what earlier and later Transform effects
/// move and copy on the plane.
#[test]
fn crop_marks_follow_transforms_of_objects_in_perspective() {
    let moved = || transform(json!({"moveH": 40}));
    let copies = || transform(json!({"moveH": 200, "copies": 1}));
    let mut d = Document::new(800.0, 800.0);
    let (mut inst, art) = instance(401, vec![crop_marks(), moved()]);
    d.symbols.push(Symbol { dynamic: false, name: "Square".into(), art: Arc::new(art) });
    inst = in_perspective(inst);
    let mut cases = vec![("instance", inst, Rect::new(80.0, 40.0, 100.0, 60.0))];
    if fonts() {
        let frame = Rect::new(20.0, 10.0, 220.0, 160.0);
        let by = |x: f64| frame + Vec2::new(x, 0.0);
        cases.push(("type moved", in_perspective(area_node(402, frame, vec![moved(), crop_marks()])), by(40.0)));
        cases.push(("type copied", in_perspective(area_node(402, frame, vec![copies(), crop_marks()])), frame.union(by(200.0))));
    } else {
        eprintln!("type skipped: built without fonts (enable vectorcraft-text's bundled-fonts to run it)");
    }
    for (what, n, flat) in cases {
        let want = on_plane(flat);
        let marks = marks_in(&crate::crop_marks_art(Some(&d), &n).unwrap());
        assert!(rects_near(&marks, &[framed(want, 1.0)]), "{what}: {marks:?}, not around {want:?}");
    }
}

/// Crop Marks after Transform effects on area type go around its frame as those effects place it, on the
/// type alone, in a group and with a shadow before the copies: where the marks that the copies carry are.
#[test]
fn crop_marks_after_transforms_of_area_type_go_around_its_frame() {
    if !fonts() {
        eprintln!("skipped: built without fonts (enable vectorcraft-text's bundled-fonts to run it)");
        return;
    }
    let d = Document::new(800.0, 800.0);
    let area = |id: u64, effects: Vec<Effect>| {
        let mut n = type_node(id, effects);
        if let NodeKind::Text(t) = &mut n.kind {
            t.kind = vectorcraft_doc::text::TextKind::Area { frame: shapes::rectangle(Rect::new(0.0, 0.0, 200.0, 150.0)) };
        }
        n
    };
    let outer = |n: &Node| marks_in(&crate::crop_marks_art(Some(&d), n).unwrap()).pop().unwrap();
    // The marks keep their size when a copy is turned by 180° about the letters.
    let copied = || transform(json!({"rotate": 180, "moveH": 300, "copies": 1}));
    let moved = || transform(json!({"moveH": 40}));
    for grouped in [false, true] {
        let object = |effects: Vec<Effect>| if grouped { group(385, vec![area(384, vec![])], effects) } else { area(384, effects) };
        let still = outer(&object(vec![crop_marks()]));
        let after = outer(&object(vec![moved(), crop_marks()]));
        assert!(rects_near(&[after], &[still + Vec2::new(40.0, 0.0)]), "moved, grouped {grouped}: {after:?}, not {still:?} moved by 40");
        for (what, before) in [("copies alone", vec![]), ("a shadow before the copies", vec![shadow(10.0, 0.0, 0.0)])] {
            let carried = marks_in(&evaluated(&object([before.clone(), vec![crop_marks(), copied()]].concat())));
            assert_eq!(carried.len(), 2, "{what}, grouped {grouped}");
            let want = carried[0].union(carried[1]);
            let got = outer(&object([before, vec![copied(), crop_marks()]].concat()));
            assert!(rects_near(&[got], &[want]), "{what}, grouped {grouped}: {got:?}, not {want:?}");
        }
        // The marks that copies carry after an earlier move are around the moved frame.
        let carried = marks_in(&evaluated(&object(vec![moved(), crop_marks(), transform(json!({"moveV": 400, "copies": 1}))])));
        assert!(rects_near(&carried[1..], &[after]), "carried, grouped {grouped}: {carried:?}, not {after:?}");
        if grouped {
            let member = outer(&group(385, vec![area(384, vec![moved()])], vec![crop_marks()]));
            assert!(rects_near(&[member], &[after]), "a moved member: {member:?}, not {after:?}");
        }
    }
    // A frame that is turned by 45° and turned back by an effect has marks of the frame's own size.
    let size = outer(&area(384, vec![crop_marks()])).size();
    let mut tilted = area(384, vec![transform(json!({"rotate": 45})), crop_marks()]);
    if let NodeKind::Text(t) = &mut tilted.kind {
        t.xf = craft_geom::rotate_deg(45.0);
    }
    let back = outer(&tilted).size();
    assert!((back.width - size.width).abs() < 1e-3 && (back.height - size.height).abs() < 1e-3, "{back:?}, not {size:?}");
}

/// Crop Marks on a group go around the frame of its area type and around what the effects of the path beside
/// it draw.
#[test]
fn crop_marks_include_the_area_type_frame_and_the_reshaped_sibling() {
    if !fonts() {
        eprintln!("skipped: built without fonts (enable vectorcraft-text's bundled-fonts to run it)");
        return;
    }
    let d = Document::new(800.0, 800.0);
    let frame = Rect::new(0.0, 0.0, 200.0, 150.0);
    let area = area_node(384, frame, vec![]);
    let square_bounds = Rect::new(-50.0, 0.0, 0.0, 50.0);
    let sibling = path_node(386, shapes::rectangle(square_bounds), vec![fx("path.offsetPath", json!({"offset": 10}))]);
    let n = group(385, vec![area, sibling], vec![crop_marks()]);
    let marks = marks_in(&crate::crop_marks_art(Some(&d), &n).unwrap());
    let want = frame.union(square_bounds.inflate(10.0, 10.0));
    assert!(rects_near(&marks, &[framed(want, 1.0)]), "{marks:?}, expected marks around {want:?}");
}

/// Crop Marks after copies of area type that stop at the effect budget go around the copies that are drawn.
#[test]
fn crop_marks_after_copies_of_area_type_past_the_budget_go_around_those_drawn() {
    if !fonts() {
        eprintln!("skipped: built without fonts (enable vectorcraft-text's bundled-fonts to run it)");
        return;
    }
    let d = Document::new(800.0, 800.0);
    let mut n = type_node(384, vec![transform(json!({"moveV": 5, "copies": 1000})), crop_marks()]);
    if let NodeKind::Text(t) = &mut n.kind {
        t.kind = vectorcraft_doc::text::TextKind::Area { frame: shapes::rectangle(Rect::new(0.0, 0.0, 4000.0, 4000.0)) };
        t.runs[0].text = "OO ".repeat(1500);
    }
    let drawn = evaluated(&n).visual_bounds().unwrap();
    assert!(drawn.y1 < 5000.0, "the copies stop at the budget: {drawn:?}");
    let marks = marks_in(&crate::crop_marks_art(Some(&d), &n).unwrap());
    assert!(rects_near(&marks, &[framed(drawn, 1.0)]), "{marks:?}, not around {drawn:?}");
}

/// The effects of a Repeat tell the crop marks on the copies in its cells from the art, as those of a
/// group do: it turns its cells about the same point as without the marks, and a color adjustment on it
/// recolors the squares and leaves the marks in Registration.
#[test]
fn a_repeats_effects_leave_the_crop_marks_on_copies_in_its_cells_apart() {
    let repeat = |member: Vec<Effect>| {
        let mut spec = RepeatSpec::grid(vec![Arc::new(square(405, member))], 5.0, 5.0);
        let RepeatKind::Grid { rows, cols, .. } = &mut spec.kind else { panic!("a grid") };
        (*rows, *cols) = (1, 2);
        let mut n = Node::new(NodeId(400), NodeKind::Repeat(spec));
        let invert = fx("adjust.curves", json!({"points": [[0, 255], [255, 0]]}));
        n.appearance.effects = vec![transform(json!({"rotate": 90})), invert];
        crate::reshape(None, &n, None).unwrap()
    };
    let copies = || transform(json!({"scaleH": 200, "scaleV": 200, "moveV": 300, "copies": 1}));
    let art = repeat(vec![crop_marks(), copies()]);
    assert_eq!(marks_in(&art).len(), 4, "marks on the two copies in each of the two cells");
    let drawn = crate::without_carried_marks(&art);
    assert_eq!(marks_in(&drawn).len(), 0, "the marks are told from the art");
    let (got, want) = (drawn.geometric_bounds().unwrap(), repeat(vec![copies()]).geometric_bounds().unwrap());
    assert!(rects_near(&[got], &[want]), "{got:?}, not {want:?}");
    let recolored = crate::adjust(&art, &[], &|_| None, &mut |_, _, _| None, &|_| true).unwrap();
    let (mut lines, mut fills) = (vec![], vec![]);
    recolored.walk(&mut |c| {
        for item in c.appearance.items.iter().filter(|i| !i.paint().is_none()) {
            match item {
                AppearanceItem::Stroke(st) => lines.push(st.paint.clone()),
                AppearanceItem::Fill(f) => fills.push(f.paint.color().unwrap().to_hex()),
            }
        }
    });
    assert_eq!(lines, vec![Paint::registration(); 4 * 8], "the lines of the four sets of marks");
    assert_eq!(fills, ["#00ffff"; 4], "the squares are inverted");
}

/// Crop Marks listed before a Transform effect that makes copies stay around the object without its
/// copies when those carry no effects: with Vector Halftone or a linked opacity mask.
#[test]
fn crop_marks_stay_around_objects_whose_copies_carry_no_effects() {
    let effects = |extra: Vec<Effect>| [vec![crop_marks()], extra, vec![transform(json!({"moveH": 200, "copies": 1}))]].concat();
    let d = Document::new(800.0, 800.0);
    let halftone = || vec![fx(crate::addons::halftone::HALFTONE, json!({}))];
    let masked = |mut n: Node| {
        n.extras_mut().mask = Some(Box::new(vectorcraft_doc::OpacityMask::new(square(349, vec![]), true)));
        n
    };
    let objects = [
        square(340, effects(halftone())),
        group(340, vec![square(341, vec![])], effects(halftone())),
        masked(square(340, effects(vec![]))),
        masked(group(340, vec![square(341, vec![])], effects(vec![]))),
    ];
    for n in objects {
        assert_eq!(crate::outer_effects(&n).len(), n.appearance.effects.len(), "{n:?}");
        assert!(crate::has_outer_crop_marks(&n), "{n:?}");
        for doc in [None, Some(&d)] {
            let marks = marks_in(&crate::crop_marks_art(doc, &n).unwrap());
            assert!(rects_near(&marks, &[framed(Rect::new(0.0, 0.0, 50.0, 50.0), 1.0)]), "{marks:?}: {n:?}");
        }
    }
}

/// The document's axes, for [`has_spaces`].
const UPRIGHT: [f64; 4] = [1.0, 0.0, 0.0, 1.0];

/// An SVG filter whose user space starts at (10, 10) and has 2 pt units.
fn placed_filter() -> Effect {
    let xml = r#"<filter id="Shift"><feOffset dx="3"/></filter>"#;
    fx(crate::SVG_FILTER, json!({"name": "Shift", "xml": xml, "scale": 2.0, "origin": [10.0, 10.0]}))
}

/// Do the SVG filters under `art` have exactly the user spaces `want`: each one's `scale`, `origin`
/// and `axes`, in the order [`filters_in`] lists them?
fn has_spaces(art: &Node, want: &[(f64, [f64; 2], [f64; 4])]) -> bool {
    let numbers = |v: &Value| -> Vec<f64> { v.as_array().into_iter().flatten().filter_map(Value::as_f64).collect() };
    let same = |a: &[f64], b: &[f64]| a.len() == b.len() && a.iter().zip(b).all(|(x, y)| (x - y).abs() < 1e-9);
    let drawn = filters_in(art);
    drawn.len() == want.len()
        && drawn.iter().zip(want).all(|(e, (scale, origin, axes))| {
            let stored = e.params.get("axes").map_or(UPRIGHT.to_vec(), numbers);
            e.params["scale"].as_f64().is_some_and(|s| (s - scale).abs() < 1e-9) && same(&numbers(&e.params["origin"]), origin) && same(&stored, axes)
        })
}

/// A Transform effect that makes copies gives each copy the SVG filter listed before it, its user
/// space moved, turned, reflected and scaled with that copy, the last copy lowest: on a path drawn,
/// expanded and baked, and on a group and a layer drawn and baked. The object keeps the filter as
/// it is and paints none around the copies. With Scale Strokes & Effects on, the filter is not
/// scaled a second time.
#[test]
fn each_copy_of_a_transform_effect_carries_the_svg_filter_listed_before_it() {
    let own = (2.0, [10.0, 10.0], UPRIGHT);
    let cases = [
        (json!({"moveH": 100, "copies": 2}), vec![(2.0, [210.0, 10.0], UPRIGHT), (2.0, [110.0, 10.0], UPRIGHT), own]),
        // A turn of 90° counterclockwise on screen about (25, 25) takes the x axis upward.
        (json!({"rotate": 90, "copies": 1}), vec![(2.0, [10.0, 40.0], [0.0, -1.0, 1.0, 0.0]), own]),
        (json!({"reflectX": true, "moveH": 100, "copies": 1}), vec![(2.0, [140.0, 10.0], [-1.0, 0.0, 0.0, 1.0]), own]),
        (json!({"scaleH": 200, "scaleV": 200, "moveH": 100, "copies": 1}), vec![(4.0, [95.0, -5.0], UPRIGHT), own]),
        (json!({"scaleH": 200, "scaleV": 200, "moveH": 100, "copies": 1, "strokes": true}), vec![(4.0, [95.0, -5.0], UPRIGHT), own]),
        (json!({"scaleH": 200, "scaleV": 50, "copies": 1}), vec![(2.0, [-5.0, 17.5], [2.0, 0.0, 0.0, 0.5]), own]),
    ];
    for (params, want) in cases {
        let effects = || vec![placed_filter(), transform(params.clone())];
        let path = square(301, effects());
        let holders = [group(302, vec![square(303, vec![])], effects()), layer(304, vec![square(305, vec![])], effects())];
        for n in std::iter::once(&path).chain(&holders) {
            assert!(crate::outer_effects(n).iter().all(|e| e.id != crate::SVG_FILTER), "{params}: {:?}", n.id);
        }
        let mut arts = vec![
            ("path drawn", crate::reshape(None, &path, None).unwrap()),
            ("path expanded", expand_outlined(None, &path, None).unwrap()),
            ("path baked", baked(path)),
        ];
        for (how, n) in ["group", "layer"].into_iter().zip(holders) {
            arts.push((how, crate::evaluate_container(None, &n).unwrap()));
            arts.push((how, baked(n)));
        }
        for (how, art) in arts {
            assert!(has_spaces(&art, &want), "{params}: {how} {:?}", filters_in(&art));
        }
    }
}

/// An SVG filter and Crop Marks listed before a Transform effect that makes copies both go to each
/// copy, in either order: the filter's user space is mapped with the copy beside its marks, on a
/// path and on a group, drawn and baked, also when a later Transform effect copies those copies. A
/// color adjustment beside them does not keep them off the copies.
#[test]
fn each_copy_carries_the_svg_filter_beside_its_crop_marks() {
    let scaled = || vec![transform(json!({"scaleH": 200, "scaleV": 200, "moveH": 100, "copies": 1}))];
    let twice = || vec![transform(json!({"moveH": 100, "copies": 1})), transform(json!({"rotate": 90, "copies": 1}))];
    let square_at = |x: f64, y: f64| framed(Rect::new(x, y, x + 50.0, y + 50.0), 1.0);
    let turned = [0.0, -1.0, 1.0, 0.0];
    let own = (2.0, [10.0, 10.0], UPRIGHT);
    let cases = [
        (scaled(), vec![framed(Rect::new(75.0, -25.0, 175.0, 75.0), 2.0), square_at(0.0, 0.0)], vec![(4.0, [95.0, -5.0], UPRIGHT), own]),
        // The turn is about the center of the first two placements, (75, 25).
        (
            twice(),
            vec![square_at(50.0, -50.0), square_at(50.0, 50.0), square_at(100.0, 0.0), square_at(0.0, 0.0)],
            vec![(2.0, [60.0, -10.0], turned), (2.0, [60.0, 90.0], turned), (2.0, [110.0, 10.0], UPRIGHT), own],
        ),
    ];
    for (copies, frames, spaces) in cases {
        for before in [vec![crop_marks(), placed_filter()], vec![placed_filter(), crop_marks()]] {
            let effects = [before, copies.clone()].concat();
            for (kind, n) in [("path", square(306, effects.clone())), ("group", group(307, vec![square(308, vec![])], effects))] {
                assert!(!crate::has_outer_crop_marks(&n), "{kind}");
                for (how, art) in [("drawn", evaluated(&n)), ("baked", baked(n.clone()))] {
                    let marks = marks_in(&art);
                    assert!(rects_near(&marks, &frames), "{kind} {how}: {marks:?}, not {frames:?}");
                    assert!(has_spaces(&art, &spaces), "{kind} {how}: {:?}", filters_in(&art));
                }
            }
        }
    }
    let hue = fx("adjust.hueSaturation", json!({"hue": 120}));
    let effects = [vec![crop_marks(), hue, placed_filter()], scaled()].concat();
    for n in [square(309, effects.clone()), group(310, vec![square(311, vec![])], effects)] {
        assert_eq!(crate::outer_effects(&n), scaled(), "{:?}", n.id);
    }
}

/// An SVG filter listed after a Transform effect that makes copies paints once around all of them,
/// and one listed before it, with the shadow beside it, on each copy. A Transform effect that makes
/// no copies, or has Transform Objects off, leaves the filter on the object as it is.
#[test]
fn an_svg_filter_after_a_copying_transform_paints_once_around_the_copies() {
    let list = || vec![placed_filter(), shadow(10.0, 0.0, 0.0), transform(json!({"moveH": 100, "copies": 1})), placed_filter()];
    let own = (2.0, [10.0, 10.0], UPRIGHT);
    let want = [own, (2.0, [110.0, 10.0], UPRIGHT), own];
    let (path, holder) = (square(311, list()), group(312, vec![square(313, vec![])], list()));
    for (n, art) in [(&path, crate::reshape(None, &path, None).unwrap()), (&holder, crate::evaluate_container(None, &holder).unwrap())] {
        assert_eq!(crate::outer_effects(n).len(), 2, "{:?}", n.id);
        assert_eq!(art.appearance.effects, vec![placed_filter()], "{:?}", n.id);
        assert!(has_spaces(&art, &want), "{:?}: {:?}", n.id, filters_in(&art));
        assert!(near(&shadows_in(&art), &[(10.0, 0.0), (10.0, 0.0)]), "{:?}: {:?}", n.id, shadows_in(&art));
    }
    for params in [json!({"rotate": 90}), json!({"rotate": 90, "copies": 1, "objects": false})] {
        let effects = || vec![placed_filter(), transform(params.clone())];
        for n in [square(314, effects()), group(315, vec![square(316, vec![])], effects())] {
            assert_eq!(crate::outer_effects(&n).len(), 2, "{params}: {:?}", n.id);
        }
    }
}

/// A hidden SVG filter beside a shadow that the copies carry is mapped with each copy too, on a
/// path and on a group, so it draws with its copy once shown.
#[test]
fn a_hidden_svg_filter_follows_the_copies_that_carry_a_shadow() {
    let hidden = Effect { visible: false, ..placed_filter() };
    let effects = || vec![hidden.clone(), shadow(10.0, 0.0, 0.0), transform(json!({"scaleH": 200, "scaleV": 200, "moveH": 100, "copies": 1}))];
    // The copy scales about the center of the square and its shadow, (30, 25).
    let want = [(4.0, [90.0, -5.0], UPRIGHT), (2.0, [10.0, 10.0], UPRIGHT)];
    let path = crate::reshape(None, &square(317, effects()), None).unwrap();
    let holder = crate::evaluate_container(None, &group(318, vec![square(319, vec![])], effects())).unwrap();
    for (how, art) in [("path", path), ("group", holder)] {
        assert!(has_spaces(&art, &want), "{how}: {:?}", filters_in(&art));
        assert!(filters_in(&art).iter().all(|e| !e.visible), "{how}");
    }
}

/// An SVG filter effect left without a filter to draw, as when its filter was deleted from the
/// document, paints nothing, so it alone does not split the copies: they stay under the object's
/// own effects. Beside a shadow, the copies carry both.
#[test]
fn an_svg_filter_without_a_filter_to_draw_does_not_split_the_copies() {
    let empty = fx(crate::SVG_FILTER, json!({"name": "Gone", "xml": "", "scale": 2.0, "origin": [10.0, 10.0]}));
    let copies = || transform(json!({"moveH": 100, "copies": 1}));
    let holders = |id: u64, effects: Vec<Effect>| [square(id, effects.clone()), group(id + 1, vec![square(id + 2, vec![])], effects)];
    for n in holders(341, vec![empty.clone(), copies()]) {
        assert_eq!(crate::outer_effects(&n).len(), 2, "{:?}", n.id);
    }
    for n in holders(344, vec![empty, shadow(10.0, 0.0, 0.0), copies()]) {
        assert_eq!(crate::outer_effects(&n), [copies()], "{:?}", n.id);
    }
}

/// Each copy of a compound shape, of a group with a Pathfinder effect listed on either side of the
/// filter, and of a Shaper group carries the SVG filter listed before the Transform effect. With a
/// fill of the Shaper group's own and a geometry effect after the copies, the group keeps it.
#[test]
fn each_copy_of_combined_members_carries_the_svg_filter_listed_before_the_transform() {
    let copies = || transform(json!({"moveH": 100, "copies": 1}));
    let add = || fx("pathfinder.add", json!({}));
    let mut compound = group(350, overlapping(351), vec![placed_filter(), copies()]);
    compound.extras_mut().compound_shape = true;
    let cases = [
        ("compound shape", compound),
        ("Pathfinder first", group(350, overlapping(351), vec![add(), placed_filter(), copies()])),
        ("Pathfinder between", group(350, overlapping(351), vec![placed_filter(), add(), copies()])),
        ("Shaper group", shaper(360, vec![placed_filter(), copies()])),
    ];
    let want = [(2.0, [110.0, 10.0], UPRIGHT), (2.0, [10.0, 10.0], UPRIGHT)];
    for (what, n) in cases {
        assert!(crate::outer_effects(&n).iter().all(|e| e.id != crate::SVG_FILTER), "{what}");
        let art = crate::evaluate_container(None, &n).unwrap();
        assert!(has_spaces(&art, &want), "{what}: {:?}", filters_in(&art));
    }
    let mut kept = shaper(370, vec![placed_filter(), copies(), transform(json!({"rotate": 90}))]);
    kept.appearance.items = Appearance::basic(Paint::solid(Color::rgb(0.0, 0.0, 1.0)), Paint::None, 0.0).items;
    assert_eq!(crate::outer_effects(&kept).len(), 3);
}

/// The SVG filters that the copies of an earlier copying Transform effect carry move and turn with
/// each copy of a later one, on a path and on a group.
#[test]
fn a_later_copying_transform_maps_the_svg_filters_of_earlier_copies() {
    let effects = || vec![placed_filter(), transform(json!({"moveH": 100, "copies": 1})), transform(json!({"rotate": 90, "copies": 1}))];
    let turned = [0.0, -1.0, 1.0, 0.0];
    // The turn is about the center of the first two placements, (75, 25).
    let want = [(2.0, [60.0, -10.0], turned), (2.0, [60.0, 90.0], turned), (2.0, [110.0, 10.0], UPRIGHT), (2.0, [10.0, 10.0], UPRIGHT)];
    let path = crate::reshape(None, &square(321, effects()), None).unwrap();
    assert!(has_spaces(&path, &want), "path {:?}", filters_in(&path));
    let holder = group(322, vec![square(323, vec![])], effects());
    let art = crate::evaluate_container(None, &holder).unwrap();
    assert!(has_spaces(&art, &want), "group {:?}", filters_in(&art));
    let art = baked(holder);
    assert!(has_spaces(&art, &want), "group baked {:?}", filters_in(&art));
}

/// The object's own Transform effect without copies, listed after the one that copies, leaves the
/// SVG filters that the copies carry as they are, on a path and on a group, whatever its options.
/// The Transform effect of a group that holds the object moves each copy's filter with the copy.
#[test]
fn a_later_transform_without_copies_moves_the_svg_filters_of_copies_only_from_an_outer_group() {
    let copies = || transform(json!({"moveH": 100, "copies": 1}));
    let spaces = |by: f64| [(2.0, [110.0 + by, 10.0], UPRIGHT), (2.0, [10.0 + by, 10.0], UPRIGHT)];
    for options in [json!({}), json!({"strokes": true}), json!({"patterns": true}), json!({"strokes": true, "objects": false})] {
        let mut params = json!({"scaleH": 200, "scaleV": 200, "moveH": 300});
        params.as_object_mut().unwrap().extend(options.as_object().unwrap().clone());
        let effects = || vec![placed_filter(), copies(), transform(params.clone())];
        let path = square(324, effects());
        let holder = group(325, vec![square(326, vec![])], effects());
        let arts = [
            ("path drawn", crate::reshape(None, &path, None).unwrap()),
            ("path expanded", expand_outlined(None, &path, None).unwrap()),
            ("group", crate::evaluate_container(None, &holder).unwrap()),
        ];
        for (how, art) in arts {
            assert!(has_spaces(&art, &spaces(0.0)), "{options}: {how} {:?}", filters_in(&art));
        }
    }
    for option in ["strokes", "patterns"] {
        let member = square(327, vec![placed_filter(), copies()]);
        let outer = group(328, vec![member], vec![transform(json!({"moveH": 300, option: true}))]);
        let art = crate::evaluate_container(None, &outer).unwrap();
        assert!(has_spaces(&art, &spaces(300.0)), "outer group, {option}: {:?}", filters_in(&art));
    }
}

/// Copies of an image, a symbol instance and type each carry the SVG filter listed before the
/// Transform effect that makes them, also of an instance and type in perspective. Built without
/// fonts, type lays out no glyphs and only the image and the instances are checked.
#[test]
fn each_copy_of_type_an_image_or_a_symbol_instance_carries_the_svg_filter_listed_before_it() {
    let effects = || vec![placed_filter(), transform(json!({"moveH": 100, "copies": 1}))];
    let (inst, symbol) = instance(331, effects());
    let projected = in_perspective(inst.clone());
    let mut objects =
        vec![("image", image(332, effects()), None), ("instance in perspective", projected, Some(symbol.clone())), ("instance", inst, Some(symbol))];
    if fonts() {
        objects.push(("type", type_node(333, effects()), None));
        objects.push(("type in perspective", in_perspective(type_node(334, effects())), None));
    } else {
        eprintln!("type skipped: built without fonts (enable vectorcraft-text's bundled-fonts to run it)");
    }
    let want = [(2.0, [110.0, 10.0], UPRIGHT), (2.0, [10.0, 10.0], UPRIGHT)];
    for (kind, n, symbol) in objects {
        assert!(crate::outer_effects(&n).iter().all(|e| e.id != crate::SVG_FILTER), "{kind}");
        for (how, art) in [("drawn", crate::reshape(None, &n, symbol.as_ref())), ("expanded", expand_outlined(None, &n, symbol.as_ref()))] {
            let art = art.unwrap_or_else(|| panic!("{kind}: {how}"));
            assert!(has_spaces(&art, &want), "{kind}: {how} {:?}", filters_in(&art));
        }
    }
}

/// `n` with only its fill (or only a 4 pt blue stroke, with `stroke`), whose own effects are
/// `effects`.
fn one_row(mut n: Node, stroke: bool, effects: Vec<Effect>) -> Node {
    let mut item = if stroke {
        vectorcraft_doc::AppearanceItem::Stroke(vectorcraft_doc::StrokeLayer::new(Paint::solid(Color::rgb(0.0, 0.0, 1.0)), 4.0))
    } else {
        n.appearance.items.remove(0)
    };
    *item.effects_mut() = effects;
    n.appearance.items = vec![item];
    n
}

/// A case of [`copying_cases`]: the params, each copy's offset and each copy's blur.
type CopyingCase = (Value, Vec<(f64, f64)>, Vec<f64>);

/// The cases of a Transform effect that makes copies with a drop shadow (10, 0) and a blur of 4
/// before it: the params, each copy's offset and each copy's blur, the last copy first.
fn copying_cases() -> Vec<CopyingCase> {
    vec![
        (json!({"moveH": 100, "copies": 2}), vec![(10.0, 0.0), (10.0, 0.0), (10.0, 0.0)], vec![4.0, 4.0, 4.0]),
        // A turn of 90° counterclockwise on screen takes an offset to the right to one upward.
        (json!({"rotate": 90, "copies": 2}), vec![(-10.0, 0.0), (0.0, -10.0), (10.0, 0.0)], vec![4.0, 4.0, 4.0]),
        (json!({"reflectX": true, "moveH": 100, "copies": 1}), vec![(-10.0, 0.0), (10.0, 0.0)], vec![4.0, 4.0]),
        (json!({"scaleH": 200, "scaleV": 200, "moveH": 100, "copies": 1}), vec![(20.0, 0.0), (10.0, 0.0)], vec![8.0, 4.0]),
        // Scale Strokes & Effects does not scale the shadow a second time, nor leave it unturned.
        (
            json!({"scaleH": 200, "scaleV": 200, "rotate": 90, "moveH": 100, "copies": 1, "strokes": true}),
            vec![(0.0, -20.0), (10.0, 0.0)],
            vec![8.0, 4.0],
        ),
        (
            json!({"scaleH": 200, "scaleV": 200, "rotate": 90, "moveH": 100, "copies": 1, "patterns": true}),
            vec![(0.0, -20.0), (10.0, 0.0)],
            vec![8.0, 4.0],
        ),
    ]
}

/// Check that `n` is drawn, expanded and baked as `want.len()` paths, each with one shadow at the
/// offset and blur `want` and `blurs` give it, the last copy first.
fn assert_copies_carry(n: &Node, want: &[(f64, f64)], blurs: &[f64], what: &str) {
    assert!(crate::has_transform_art(n), "{what}");
    for (how, art) in
        [("drawn", crate::reshape(None, n, None).unwrap()), ("expanded", expand_outlined(None, n, None).unwrap()), ("baked", baked(n.clone()))]
    {
        assert_eq!(paths_in(&art), want.len(), "{what}: {how} {art:?}");
        let drawn = shadows_in(&art);
        assert!(near(&drawn, want), "{what}: {how} {drawn:?}");
        let b = shadow_blurs_in(&art);
        assert!(b.len() == blurs.len() && b.iter().zip(blurs).all(|(x, y)| (x - y).abs() < 1e-9), "{what}: {how} blurs {b:?}");
    }
}

/// A fill's or stroke's own Transform effect that makes copies gives each copy the shadow listed
/// before it in that fill's or stroke's effects, moved, turned, reflected and scaled with that copy,
/// the last copy lowest: drawn, expanded and baked. The original keeps the shadow as it is.
#[test]
fn each_copy_of_a_fills_or_strokes_own_transform_carries_the_shadow_before_it() {
    for stroke in [false, true] {
        for (params, want, blurs) in copying_cases() {
            let n = one_row(square(95, vec![]), stroke, vec![shadow(10.0, 0.0, 4.0), transform(params.clone())]);
            assert_copies_carry(&n, &want, &blurs, &format!("stroke {stroke}: {params}"));
        }
        // A Transform effect that makes copies before the shadow: its copies make one piece, which
        // the Transform effect after the shadow copies, each copy with its own shadow.
        let effects =
            vec![transform(json!({"moveV": 100, "copies": 1})), shadow(10.0, 0.0, 4.0), transform(json!({"rotate": 90, "moveH": 200, "copies": 1}))];
        let n = one_row(square(95, vec![]), stroke, effects);
        assert!(crate::has_transform_art(&n), "stroke {stroke}");
        for (how, art) in
            [("drawn", crate::reshape(None, &n, None).unwrap()), ("expanded", expand_outlined(None, &n, None).unwrap()), ("baked", baked(n.clone()))]
        {
            let drawn = shadows_in(&art);
            assert!(near(&drawn, &[(0.0, -10.0), (10.0, 0.0)]), "stroke {stroke}: two copying Transform effects, {how} {drawn:?}");
        }
    }
}

/// A Transform effect that makes copies, listed after a fill's or stroke's first Transform effect
/// with Transform Patterns on, gives each copy the shadow listed before it, as the first one's
/// copies do, with or without options of its own: drawn, expanded and baked.
#[test]
fn each_copy_of_a_later_copying_transform_carries_the_shadow_before_it() {
    for stroke in [false, true] {
        for (params, want, blurs) in copying_cases() {
            let effects = vec![transform(json!({"patterns": true})), shadow(10.0, 0.0, 4.0), transform(params.clone())];
            let n = one_row(square(102, vec![]), stroke, effects);
            assert_copies_carry(&n, &want, &blurs, &format!("stroke {stroke}: {params}"));
        }
    }
}

/// A fill's or stroke's shadow under its object's Transform effect that makes copies is carried by
/// each copy, moved, turned, reflected and scaled with it: for a single fill, a single stroke, and
/// a fill and a stroke that paint each copy below the one before. Drawn, expanded and baked.
#[test]
fn each_copy_of_an_objects_transform_carries_its_fills_or_strokes_shadow() {
    for (params, want, blurs) in copying_cases() {
        for stroke in [false, true] {
            let mut n = one_row(square(96, vec![]), stroke, vec![shadow(10.0, 0.0, 4.0)]);
            n.appearance.effects = vec![transform(params.clone())];
            assert_copies_carry(&n, &want, &blurs, &format!("stroke {stroke}: {params}"));
        }
        // Both a fill and a stroke: only the fill has the shadow.
        let mut n = square(97, vec![transform(params.clone())]);
        if let Some(vectorcraft_doc::AppearanceItem::Stroke(s)) = n.appearance.items.get_mut(1) {
            s.paint = Paint::solid(Color::BLACK);
            s.width = 2.0;
        }
        *n.appearance.items[0].effects_mut() = vec![shadow(10.0, 0.0, 4.0)];
        assert!(crate::has_transform_art(&n), "{params}");
        for (how, art) in
            [("drawn", crate::reshape(None, &n, None).unwrap()), ("expanded", expand_outlined(None, &n, None).unwrap()), ("baked", baked(n.clone()))]
        {
            let drawn = shadows_in(&art);
            assert!(near(&drawn, &want), "layered {params}: {how} {drawn:?}");
        }
    }
}

/// A shadow listed after a fill's own Transform effect that makes copies paints once around all of
/// them, and one listed before it on each copy. A Transform effect that makes no copies, or has
/// Transform Objects off, draws the fill as before, without art.
#[test]
fn a_fills_shadow_after_its_own_copying_transform_paints_once_around_the_copies() {
    let effects = vec![shadow(10.0, 0.0, 0.0), transform(json!({"rotate": 90, "copies": 1})), shadow(0.0, 5.0, 0.0)];
    let n = one_row(square(98, vec![]), false, effects);
    for (how, art) in
        [("drawn", crate::reshape(None, &n, None).unwrap()), ("expanded", expand_outlined(None, &n, None).unwrap()), ("baked", baked(n.clone()))]
    {
        assert!(near(&shadows_in(&art), &[(0.0, 5.0), (0.0, -10.0), (10.0, 0.0)]), "{how}: {:?}", shadows_in(&art));
        assert_eq!(paths_in(&art), 2, "{how}");
    }
    for params in [json!({"rotate": 90}), json!({"rotate": 90, "copies": 1, "objects": false})] {
        let n = one_row(square(99, vec![]), false, vec![shadow(10.0, 0.0, 0.0), transform(params.clone())]);
        assert!(!crate::has_transform_art(&n), "{params}");
        assert!(!crate::has_copied_row_raster(&n), "{params}");
    }
    // A shadow between two Transform effects that make copies paints on what the second one
    // copies, so the fill is drawn as before, without art.
    let copies = transform(json!({"rotate": 90, "copies": 1}));
    let n = one_row(square(99, vec![]), false, vec![shadow(10.0, 0.0, 0.0), copies.clone(), shadow(0.0, 5.0, 0.0), copies]);
    assert!(!crate::has_copied_row_raster(&n));
    assert!(!crate::has_transform_art(&n));
}

/// Copies of a fill's own Transform effect that stop at the effect budget each keep their shadow,
/// and so do those of an object's Transform effect for its fill's shadow.
#[test]
fn row_copies_past_the_budget_each_keep_their_shadow() {
    let copies = transform(json!({"moveV": 50, "copies": 1000}));
    let own = one_row(path_node(100, wavy(30_000), vec![]), false, vec![shadow(1.0, 0.5, 0.0), copies.clone()]);
    let mut owner = one_row(path_node(101, wavy(30_000), vec![]), false, vec![shadow(1.0, 0.5, 0.0)]);
    owner.appearance.effects = vec![copies];
    for n in [own, owner] {
        let art = crate::reshape(None, &n, None).unwrap();
        let paths = paths_in(&art);
        assert!(paths > 1 && paths < 1001, "{paths}");
        assert_eq!(shadows_in(&art).len(), paths);
    }
}

/// Black 40 pt "IIII" with its baseline at (5, 60) and `effects`.
fn type_node(id: u64, effects: Vec<Effect>) -> Node {
    use vectorcraft_doc::text::{CharStyle, TextObject};
    let style = CharStyle { size: 40.0, fill: Paint::solid(Color::BLACK), ..Default::default() };
    let mut n = Node::new(NodeId(id), vectorcraft_doc::NodeKind::Text(Box::new(TextObject::point(Point::new(5.0, 60.0), "IIII", style))));
    n.appearance.effects = effects;
    n
}

/// The type of [`type_node`] as area type in `frame`, given in the document.
fn area_node(id: u64, frame: Rect, effects: Vec<Effect>) -> Node {
    let mut n = type_node(id, effects);
    if let NodeKind::Text(t) = &mut n.kind {
        t.kind = vectorcraft_doc::text::TextKind::Area { frame: shapes::rectangle(frame) };
        t.xf = Affine::IDENTITY;
    }
    n
}

/// Whether the face of the default character style is installed, so that type lays out glyphs.
/// When it is, `type_node`'s type must outline to paths.
fn fonts() -> bool {
    let style = vectorcraft_doc::text::CharStyle::default();
    if vectorcraft_text::FontDb::global().face(&style.font_family, &style.font_style).is_none() {
        return false;
    }
    assert!(crate::outline_text(&type_node(95, vec![])).is_some_and(|o| paths_in(&o) > 0), "{}: the type outlines to paths", style.font_family);
    true
}

/// An instance at (50, 50) with `effects` of a symbol, and the symbol's art: a black 20 pt square
/// centered on its origin.
fn instance(id: u64, effects: Vec<Effect>) -> (Node, Node) {
    let art = Node::path(
        NodeId(900),
        shapes::rectangle(Rect::new(-10.0, -10.0, 10.0, 10.0)),
        Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0),
    );
    let mut n = Node::new(NodeId(id), vectorcraft_doc::NodeKind::SymbolInstance { symbol: "Square".into(), xf: Affine::translate((50.0, 50.0)) });
    n.appearance.effects = effects;
    (n, art)
}

/// Type, an image and a symbol instance with a Transform effect that makes copies give each copy
/// the shadow listed before it, turned and scaled with that copy, the last copy lowest: drawn and
/// expanded. The object paints none around all of them, and a shadow listed after the Transform
/// effect still paints once around them. Built without fonts, type lays out no glyphs and only the
/// image and the instance are checked.
#[test]
fn each_copy_of_type_an_image_or_a_symbol_instance_carries_the_shadow_listed_before_it() {
    let fonts = fonts();
    if !fonts {
        eprintln!("type skipped: built without fonts (enable vectorcraft-text's bundled-fonts to run it)");
    }
    let objects = |effects: Vec<Effect>| {
        let (inst, art) = instance(96, effects.clone());
        let mut out = vec![("image", image(97, effects.clone()), None), ("instance", inst, Some(art))];
        if fonts {
            out.push(("type", type_node(95, effects), None));
        }
        out
    };
    let cases = [
        (json!({"rotate": 90, "copies": 2}), vec![(-10.0, 0.0), (0.0, -10.0), (10.0, 0.0)], vec![4.0, 4.0, 4.0]),
        (json!({"scaleH": 200, "scaleV": 200, "moveH": 100, "copies": 1}), vec![(20.0, 0.0), (10.0, 0.0)], vec![8.0, 4.0]),
    ];
    for (params, want, blurs) in cases {
        for (kind, n, symbol) in objects(vec![shadow(10.0, 0.0, 4.0), transform(params.clone())]) {
            assert!(crate::outer_effects(&n).iter().all(|e| e.id != "stylize.dropShadow"), "{kind} {params}");
            let symbol = symbol.as_ref();
            for (how, drawn) in [("drawn", crate::reshape(None, &n, symbol)), ("expanded", expand_outlined(None, &n, symbol))] {
                let drawn = drawn.unwrap_or_else(|| panic!("{kind} {params}: {how}"));
                assert_eq!(drawn.children().map_or(0, Vec::len), want.len(), "{kind} {params}: {how} copies");
                assert!(drawn.appearance.effects.is_empty(), "{kind} {params}: {how} {:?}", drawn.appearance.effects);
                assert!(near(&shadows_in(&drawn), &want), "{kind} {params}: {how} {:?}", shadows_in(&drawn));
                let b = shadow_blurs_in(&drawn);
                assert!(b.len() == blurs.len() && b.iter().zip(&blurs).all(|(x, y)| (x - y).abs() < 1e-9), "{kind} {params}: {how} blurs {b:?}");
            }
        }
    }
    let effects = vec![shadow(10.0, 0.0, 0.0), transform(json!({"rotate": 90, "copies": 1})), shadow(0.0, 5.0, 0.0)];
    for (kind, n, symbol) in objects(effects) {
        assert_eq!(crate::outer_effects(&n).len(), 2, "{kind}");
        let drawn = crate::reshape(None, &n, symbol.as_ref()).unwrap();
        assert!(near(&shadows_in(&drawn), &[(0.0, 5.0), (0.0, -10.0), (10.0, 0.0)]), "{kind}: {:?}", shadows_in(&drawn));
    }
}

/// Type whose Transform effect only moves its copies, baked for export, gives each copy the shadow
/// listed before that effect, as the canvas draws it, rather than staying type under one shadow.
#[test]
fn baked_type_whose_transform_moves_its_copies_keeps_a_shadow_on_each() {
    if !fonts() {
        eprintln!("skipped: built without fonts (enable vectorcraft-text's bundled-fonts to run it)");
        return;
    }
    let n = type_node(99, vec![shadow(10.0, 0.0, 0.0), transform(json!({"moveH": 150, "copies": 1}))]);
    let drawn = baked(n);
    assert!(near(&shadows_in(&drawn), &[(10.0, 0.0), (10.0, 0.0)]), "{:?}", shadows_in(&drawn));
}

/// A repeat of one copy of `member`, which draws as `member` alone.
fn repeated_once(member: Node) -> NodeKind {
    let mut spec = RepeatSpec::grid(vec![Arc::new(member)], 5.0, 5.0);
    if let RepeatKind::Grid { rows, cols, .. } = &mut spec.kind {
        (*rows, *cols) = (1, 1);
    }
    NodeKind::Repeat(spec)
}

/// One of each kind of live object with the own effects `effects`: a blend, an envelope that bends
/// nothing, a gradient mesh, a repeat, an Intertwine group and a placed document, whose file is kept
/// under `key`, which each test chooses for itself.
fn live_objects(key: &str, effects: &[Effect]) -> Vec<(&'static str, Node)> {
    let page = Rect::new(0.0, 0.0, 50.0, 50.0);
    let pair = || overlapping(401).into_iter().map(Arc::new).collect::<Vec<_>>();
    let envelope = NodeKind::Envelope {
        content: vec![Arc::new(square(403, vec![]))],
        kind: Box::new(vectorcraft_doc::EnvelopeKind::Warp { style: "arc".into(), bend: 0.0, h: 0.0, v: 0.0, horizontal: true, version: 1 }),
        frame: Box::new(Affine::IDENTITY),
        options: Default::default(),
        fidelity: 50.0,
        editing: false,
    };
    let flat = vectorcraft_doc::live::MeshAppearance::Flat;
    let mesh = vectorcraft_doc::live::GradientMesh::for_path(&shapes::rectangle(page), 1, 1, Color::BLACK, flat, 0.0).unwrap();
    let placed = vectorcraft_doc::PlacedDocument {
        link: vectorcraft_doc::LinkInfo::new("/art/copied.vectorcraft"),
        key: key.into(),
        bounding: false,
        page_box: Default::default(),
        width: 50.0,
        height: 50.0,
        xf: Affine::IDENTITY,
        placement: Default::default(),
    };
    let file = (Document::new(50.0, 50.0), Node::group(NodeId(0), vec![Arc::new(square(404, vec![]))]), page);
    vectorcraft_doc::placed_document::prime(&placed, super::empty_file().bytes, file);
    let kinds = [
        ("blend", NodeKind::Blend { children: pair(), spec: Default::default() }),
        ("envelope", envelope),
        ("mesh", NodeKind::Mesh(mesh)),
        ("repeat", repeated_once(square(405, vec![]))),
        ("intertwine", NodeKind::Intertwine { children: pair() }),
        ("placed document", NodeKind::PlacedDocument(Box::new(placed))),
    ];
    kinds
        .into_iter()
        .map(|(kind, k)| {
            let mut n = Node::new(NodeId(400), k);
            n.appearance.effects = effects.to_vec();
            (kind, n)
        })
        .collect()
}

/// The plain group that Object › Expand makes of live object `n`, with the effects of `n`.
fn expanded(n: &Node) -> Node {
    let mut plain = n.clone();
    plain.appearance.effects.clear();
    let mut g = crate::expanded_live_group(None, &plain);
    g.appearance.effects = n.appearance.effects.clone();
    g
}

/// Each copy that a Transform effect makes of a live object carries the shadow listed before it,
/// turned, reflected and scaled with that copy, the last copy lowest: drawn, expanded and baked. The
/// copies and their shadows are those of the plain group the object expands to, the art paints no
/// shadow around all of them, and a shadow listed after the Transform effect still paints once around
/// them.
#[test]
fn each_copy_of_a_live_object_carries_the_shadow_listed_before_it() {
    for (params, offsets, blurs) in copying_cases() {
        let want: Vec<(f64, f64, f64)> = offsets.iter().zip(&blurs).map(|(o, b)| (o.0, o.1, *b)).collect();
        for (kind, n) in live_objects("each-copy-carries", &[shadow(10.0, 0.0, 4.0), transform(params.clone())]) {
            assert_eq!(crate::outer_effects(&n).len(), 1, "{kind} {params}: the shadow does not paint around all the copies");
            let of_group = crate::evaluate_container(None, &expanded(&n)).unwrap();
            assert!(close_all(&copy_shadows(&of_group), &want), "{kind} {params}: the group {:?}", copy_shadows(&of_group));
            for (how, art) in [("drawn", crate::reshape(None, &n, None)), ("expanded", expand_outlined(None, &n, None))] {
                let art = art.unwrap_or_else(|| panic!("{kind} {params}: {how}"));
                assert_eq!(shadows_in(&art).len(), want.len(), "{kind} {params}: {how} {:?}", shadows_in(&art));
                assert!(raster_effects(&art.appearance.effects).is_empty(), "{kind} {params}: {how} {:?}", art.appearance.effects);
                assert!(close_all(&copy_shadows(&art), &want), "{kind} {params}: {how} {:?}", copy_shadows(&art));
                let (got, same) = (copy_bounds(&art), copy_bounds(&of_group));
                assert!(rects_close(&got, &same), "{kind} {params}: {how} {got:?}, the group {same:?}");
            }
            let b = baked(n);
            assert!(near(&shadows_in(&b), &offsets), "{kind} {params}: baked {:?}", shadows_in(&b));
        }
    }
    let effects = [shadow(10.0, 0.0, 0.0), transform(json!({"rotate": 90, "copies": 1})), shadow(0.0, 5.0, 0.0)];
    for (kind, n) in live_objects("each-copy-carries", &effects) {
        assert_eq!(crate::outer_effects(&n).len(), 2, "{kind}");
        let art = crate::reshape(None, &n, None).unwrap();
        assert!(near(&shadows_in(&art), &[(0.0, 5.0), (0.0, -10.0), (10.0, 0.0)]), "{kind}: {:?}", shadows_in(&art));
    }
}

/// Each copy that a Transform effect makes of a live object carries the SVG filter listed before it,
/// its user space moved with that copy, and none paints around all the copies.
#[test]
fn each_copy_of_a_live_object_carries_the_svg_filter_listed_before_it() {
    let effects = [placed_filter(), transform(json!({"moveH": 100, "copies": 1}))];
    let want = [(2.0, [110.0, 10.0], UPRIGHT), (2.0, [10.0, 10.0], UPRIGHT)];
    for (kind, n) in live_objects("each-copy-filters", &effects) {
        assert!(crate::outer_effects(&n).iter().all(|e| e.id != crate::SVG_FILTER), "{kind}");
        for (how, art) in [("drawn", crate::reshape(None, &n, None)), ("expanded", expand_outlined(None, &n, None))] {
            let art = art.unwrap_or_else(|| panic!("{kind}: {how}"));
            let filters = filters_in(&art);
            assert_eq!(filters.len(), want.len(), "{kind}: {how} {filters:?}");
            assert!(filters.iter().all(|e| e.visible), "{kind}: {how} {filters:?}");
            assert!(has_spaces(&art, &want), "{kind}: {how} {filters:?}");
        }
    }
}

/// The copies of a live object or a symbol instance carry its SVG filter with the user space mapped, and the
/// SVG filter of an object in it as the copies of any other such object have it, also when both have the id 0.
#[test]
fn the_svg_filters_in_a_live_object_or_instance_with_the_id_zero_do_not_follow_its_copies() {
    let member = || {
        let mut filter = placed_filter();
        filter.params["origin"] = json!([5.0, 5.0]);
        square(0, vec![filter])
    };
    let mut d = Document::new(200.0, 200.0);
    d.symbols.push(Symbol { name: "filtered".into(), art: Arc::new(group(0, vec![member()], vec![])), dynamic: false });
    // Trim marks that the user made and grouped, which are no Crop Marks of the copies.
    let mut trim = group(0, vec![square(0, vec![])], vec![]);
    trim.name = Some(vectorcraft_doc::marks::TrimMarks::GROUP_NAME.into());
    let kinds = [
        ("intertwine", NodeKind::Intertwine { children: vec![Arc::new(member()), Arc::new(trim)] }),
        ("repeat", repeated_once(member())),
        ("instance", NodeKind::SymbolInstance { symbol: "filtered".into(), xf: Affine::IDENTITY }),
    ];
    for (what, kind) in kinds {
        let [named, step] = [410, 0].map(|id| {
            let mut n = Node::new(NodeId(id), kind.clone());
            let copies = [json!({"scaleH": 200, "scaleV": 200, "copies": 1}), json!({"rotate": 90, "copies": 1})];
            n.appearance.effects = std::iter::once(placed_filter()).chain(copies.map(transform)).collect();
            // An instance is drawn as the art of its symbol.
            let shown = matches!(n.kind, NodeKind::SymbolInstance { .. }).then_some(&*d.symbols[0].art);
            filters_in(&crate::reshape(Some(&d), &n, shown).unwrap())
        });
        assert!(named.len() > 4, "{what}: the filters of the four copies and of the objects in them: {named:?}");
        assert_eq!(step, named, "{what}");
    }
}

/// The SVG filter of each copy of the copies of a path or symbol instance with the id 0 is mapped, also beside
/// crop marks.
#[test]
fn the_svg_filters_of_copies_beside_crop_marks_are_mapped_with_the_id_zero() {
    let effects = vec![placed_filter(), transform(json!({"moveH": 100, "copies": 1})), crop_marks(), transform(json!({"rotate": 90, "copies": 1}))];
    let turned = [0.0, -1.0, 1.0, 0.0];
    // The turn is about the center of the first two placements, (75, 25).
    let want = [(2.0, [60.0, -10.0], turned), (2.0, [60.0, 90.0], turned), (2.0, [110.0, 10.0], UPRIGHT), (2.0, [10.0, 10.0], UPRIGHT)];
    let mut d = Document::new(200.0, 200.0);
    d.symbols.push(Symbol { name: "plain".into(), art: Arc::new(square(4, vec![])), dynamic: false });
    for id in [329, 0] {
        let mut instance = Node::new(NodeId(id), NodeKind::SymbolInstance { symbol: "plain".into(), xf: Affine::IDENTITY });
        instance.appearance.effects = effects.clone();
        for (what, n, shown) in [("path", square(id, effects.clone()), None), ("instance", instance, Some(&*d.symbols[0].art))] {
            let art = crate::reshape(Some(&d), &n, shown).unwrap();
            assert_eq!(marks_in(&art).len(), 2, "{what} {id}: marks around the first two placements and their copies");
            assert!(has_spaces(&art, &want), "{what} {id}: {:?}", filters_in(&art));
        }
    }
}

/// Copies of copies of a live object each carry the shadows listed before the Transform effects that
/// made them, as those of the plain group it expands to do.
#[test]
fn copies_of_copies_of_a_live_object_carry_the_shadows_of_its_expanded_group() {
    let effects = [
        shadow(10.0, 0.0, 0.0),
        transform(json!({"rotate": 90, "copies": 1})),
        shadow(0.0, 4.0, 0.0),
        transform(json!({"scaleH": 200, "scaleV": 200, "moveH": 300, "copies": 1})),
    ];
    for (kind, n) in live_objects("copies-of-copies", &effects) {
        let of_group = shadows_in(&crate::evaluate_container(None, &expanded(&n)).unwrap());
        assert_eq!(of_group.len(), 6, "{kind}: a shadow around each pair of copies and one on each copy: {of_group:?}");
        let drawn = shadows_in(&crate::reshape(None, &n, None).unwrap());
        assert!(near(&drawn, &of_group), "{kind}: {drawn:?}, the group {of_group:?}");
    }
}

/// The shadow of an object in a live object stays as it is on each copy, as a copying Transform effect
/// of the plain group leaves it, while the live object's own shadow turns with the copy.
#[test]
fn a_live_objects_copying_transform_leaves_its_members_shadows() {
    let member = |id| square(id, vec![shadow(5.0, 5.0, 0.0)]);
    let pair = vec![Arc::new(member(411)), Arc::new(square(412, vec![]))];
    for (kind, k) in [("intertwine", NodeKind::Intertwine { children: pair }), ("repeat", repeated_once(member(413)))] {
        let mut n = Node::new(NodeId(410), k);
        n.appearance.effects = vec![shadow(10.0, 0.0, 0.0), transform(json!({"rotate": 90, "copies": 1}))];
        let of_group = shadows_in(&crate::evaluate_container(None, &expanded(&n)).unwrap());
        let drawn = shadows_in(&crate::reshape(None, &n, None).unwrap());
        assert!(near(&drawn, &of_group), "{kind}: {drawn:?}, the group {of_group:?}");
        assert!(near(&drawn, &[(0.0, -10.0), (5.0, 5.0), (10.0, 0.0), (5.0, 5.0)]), "{kind}: {drawn:?}");
    }
}

/// The own Transform effect of a fill in a live object moves the fill after the object's copies are
/// made, with or without a shadow listed before them: the fill of the copy turned by 90° moves 20 pt to
/// the right, as that of the object does.
#[test]
fn the_fills_in_a_live_objects_copies_move_as_they_do_without_its_shadow() {
    let paths = |effects: Vec<Effect>| {
        let mut member = fill_square(415, vec![transform(json!({"moveH": 20, "strokes": true}))]);
        // A stroke without a paint would be a path of its own in the art.
        member.appearance.items.retain(crate::paints);
        let mut n = Node::new(NodeId(414), repeated_once(member));
        n.appearance.effects = effects;
        let mut out = vec![];
        // Without a shadow the copies are one compound path, which has the fill of its paths.
        let (mut filled, mut held) = (0, 0);
        crate::reshape(None, &n, None).unwrap().walk(&mut |m| match &m.kind {
            NodeKind::Path { .. } => {
                filled += usize::from(m.appearance.has_drawn_fill());
                out.extend(m.geometric_bounds());
            }
            NodeKind::Compound { children, .. } if m.appearance.has_drawn_fill() => held += children.len(),
            _ => {}
        });
        assert_eq!(filled + held, out.len(), "a copy without its fill");
        out
    };
    let copied = || transform(json!({"rotate": 90, "copies": 1}));
    let moved = [Rect::new(20.0, 0.0, 70.0, 50.0); 2];
    let plain = paths(vec![copied()]);
    assert!(rects_close(&plain, &moved), "without a shadow: {plain:?}");
    let shadowed = paths(vec![shadow(0.0, 0.0, 0.0), copied()]);
    assert!(rects_close(&shadowed, &moved), "with a shadow: {shadowed:?}");
}

/// Copies of a live object that stop at the effect budget each keep their shadow: no copy goes without
/// one, and no shadow is left without its copy.
#[test]
fn a_live_objects_copies_past_the_budget_each_keep_their_shadow() {
    let mut n = Node::new(NodeId(420), repeated_once(path_node(421, wavy(30_000), vec![])));
    n.appearance.effects = vec![shadow(1.0, 0.5, 0.0), transform(json!({"moveV": 50, "copies": 1000}))];
    let art = crate::reshape(None, &n, None).unwrap();
    let paths = paths_in(&art);
    assert!(paths > 1 && paths < 1001, "{paths}");
    assert_eq!(shadows_in(&art).len(), paths);
}

#[test]
fn a_live_object_keeps_its_shadow_when_the_first_copy_reservation_fails() {
    let mut n = Node::new(NodeId(420), repeated_once(square(421, vec![])));
    let piece = crate::expanded_live_group(None, &n);
    assert_eq!(piece.children().unwrap().len(), 1);
    n.appearance.effects = vec![shadow(10.0, 0.0, 0.0), transform(json!({"moveV": 50, "copies": 1}))];

    // The repeat is already evaluated, so the budget starts at the copying step.
    let result = vectorcraft_doc::live::with_placement_work(&mut 0, || {
        let art = crate::reshape(None, &n, Some(&piece)).unwrap();
        assert_eq!(paths_in(&art), 1);
        let [original] = art.children().unwrap().as_slice() else { panic!("expected the surviving original") };
        let shadows = shadows_in(original);
        assert!(near(&shadows, &[(10.0, 0.0)]), "{shadows:?}");
        ((), 0)
    });
    assert!(result.is_none());
}

/// A live object without a raster effect before its copies draws them as the plain group does, with a
/// shadow listed after the Transform effect once around them. One whose Transform effect makes no
/// copies, or that has visible Crop Marks or Vector Halftone, a visible Rasterize effect or color
/// adjustment before the copies, or a visible 3D effect after them, keeps its shadow around all of its
/// art. Hidden ones do not count.
#[test]
fn a_live_object_without_raster_effects_before_its_copies_keeps_the_others_around_them() {
    let copied = || transform(json!({"moveH": 100, "copies": 1}));
    for (kind, n) in live_objects("without-raster-effects", &[copied(), shadow(10.0, 0.0, 0.0)]) {
        assert!(!crate::copies_carry_raster(&n), "{kind}");
        let art = crate::reshape(None, &n, None).unwrap();
        assert!(near(&shadows_in(&art), &[(10.0, 0.0)]), "{kind}: {:?}", shadows_in(&art));
        let (got, want) = (art.geometric_bounds().unwrap(), crate::evaluate_container(None, &expanded(&n)).unwrap().geometric_bounds().unwrap());
        assert!(rects_close(&[got], &[want]), "{kind}: {got:?}, the group {want:?}");
    }
    for (kind, n) in live_objects("without-raster-effects", &[shadow(10.0, 0.0, 0.0), transform(json!({"moveH": 100}))]) {
        assert!(!crate::copies_carry_raster(&n), "{kind}, no copies");
    }
    for id in ["rasterize", "adjust.brightnessContrast", crate::CROP_MARKS, crate::addons::halftone::HALFTONE] {
        for visible in [true, false] {
            let other = Effect { visible, ..fx(id, json!({})) };
            for (kind, n) in live_objects("without-raster-effects", &[shadow(10.0, 0.0, 0.0), other, copied()]) {
                assert_eq!(crate::copies_carry_raster(&n), !visible, "{kind}, {id}, visible {visible}");
            }
        }
    }
    for id in [crate::EXTRUDE, crate::REVOLVE] {
        for visible in [true, false] {
            let solid = Effect { visible, ..fx(id, json!({})) };
            for (kind, n) in live_objects("without-raster-effects", &[shadow(10.0, 0.0, 0.0), copied(), solid]) {
                assert_eq!(crate::copies_carry_raster(&n), !visible, "{kind}, {id} after the copies, visible {visible}");
            }
        }
    }
}

/// `n`, type or a symbol instance, in perspective: drawn smaller the farther right it is.
fn in_perspective(mut n: Node) -> Node {
    let mut plane = vectorcraft_doc::PerspectiveAttachment::new("right", 0.0);
    plane.projection = Some([1.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.001, 0.0, 1.0]);
    n.extras_mut().perspective = Some(Box::new(plane));
    n
}

/// Each copy that a Transform effect makes of type or a symbol instance in perspective carries the
/// shadow listed before that effect at the offset and blur it has on a copy of the flat object, and
/// the copies are on the plane where they are when the Transform effect stores that shadow
/// ([`crate::pin_transforms`]) and none is drawn: drawn and expanded. A shadow listed after the
/// Transform effect paints once around all the copies. Built without fonts, only the instance is
/// checked.
#[test]
fn each_copy_of_type_or_a_symbol_instance_in_perspective_carries_the_shadow_listed_before_it() {
    let fonts = fonts();
    if !fonts {
        eprintln!("type skipped: built without fonts (enable vectorcraft-text's bundled-fonts to run it)");
    }
    let objects = |effects: Vec<Effect>| {
        let (inst, art) = instance(301, effects.clone());
        let mut out = vec![("instance", in_perspective(inst), Some(art))];
        if fonts {
            out.push(("type", in_perspective(type_node(302, effects)), None));
        }
        out
    };
    for (params, want, blurs) in copying_cases() {
        for (kind, n, symbol) in objects(vec![shadow(10.0, 0.0, 4.0), transform(params.clone())]) {
            assert_eq!(crate::outer_effects(&n).len(), 1, "{kind} {params}");
            let symbol = symbol.as_ref();
            let mut plain = n.clone();
            crate::pin_transforms(&mut plain);
            plain.appearance.effects.retain(|e| !crate::is_raster(&e.id));
            let placed = crate::reshape(None, &plain, symbol).unwrap().geometric_bounds().unwrap();
            for (how, drawn) in [("drawn", crate::reshape(None, &n, symbol)), ("expanded", expand_outlined(None, &n, symbol))] {
                let drawn = drawn.unwrap_or_else(|| panic!("{kind} {params}: {how}"));
                let what = format!("{kind} {params}: {how}");
                assert!(drawn.appearance.effects.is_empty(), "{what} {:?}", drawn.appearance.effects);
                assert!(near(&shadows_in(&drawn), &want), "{what} {:?}", shadows_in(&drawn));
                let b = shadow_blurs_in(&drawn);
                assert!(b.len() == blurs.len() && b.iter().zip(&blurs).all(|(x, y)| (x - y).abs() < 1e-9), "{what} blurs {b:?}");
                let at = drawn.geometric_bounds().unwrap();
                let off = [at.x0 - placed.x0, at.y0 - placed.y0, at.x1 - placed.x1, at.y1 - placed.y1];
                assert!(off.iter().all(|d| d.abs() < 1e-6), "{what}: {at:?}, without the shadow {placed:?}");
            }
        }
    }
    let effects = vec![shadow(10.0, 0.0, 0.0), transform(json!({"rotate": 90, "copies": 1})), shadow(0.0, 5.0, 0.0)];
    for (kind, n, symbol) in objects(effects) {
        let drawn = crate::reshape(None, &n, symbol.as_ref()).unwrap();
        assert!(near(&shadows_in(&drawn), &[(0.0, 5.0), (0.0, -10.0), (10.0, 0.0)]), "{kind}: {:?}", shadows_in(&drawn));
    }
}

/// Area type in perspective does not draw the fill of its frame, with or without a shadow on each
/// copy of its Transform effect. Built without fonts, nothing is checked.
#[test]
fn copies_of_area_type_in_perspective_leave_its_frame_out() {
    if !fonts() {
        eprintln!("skipped: built without fonts (enable vectorcraft-text's bundled-fonts to run it)");
        return;
    }
    let painted = |effects: Vec<Effect>| {
        let mut n = type_node(303, effects);
        if let vectorcraft_doc::NodeKind::Text(t) = &mut n.kind {
            t.kind = vectorcraft_doc::TextKind::Area { frame: shapes::rectangle(Rect::new(0.0, 0.0, 300.0, 100.0)) };
            t.type_path_paint = Some(Box::new(Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0)));
        }
        let drawn = crate::reshape(None, &in_perspective(n), None).unwrap();
        // The letters of a copy that carries a shadow are one path, so their outlines are counted.
        let mut outlines = 0;
        drawn.walk(&mut |m| {
            if let vectorcraft_doc::NodeKind::Path { path, .. } = &m.kind {
                outlines += path.subpaths.len();
            }
        });
        (outlines, shadows_in(&drawn).len())
    };
    let copies = || transform(json!({"moveH": 100, "copies": 1}));
    let (plain, _) = painted(vec![copies()]);
    assert!(plain > 0, "the letters");
    assert_eq!(painted(vec![shadow(10.0, 0.0, 4.0), copies()]), (plain, 2), "the letters alone, with a shadow on each copy");
}

/// Each copy of type with a fill whose own geometry effects reshape it carries the shadow listed before
/// the copies. In perspective, one shadow goes around all of them.
#[test]
fn each_copy_of_type_with_a_reshaped_fill_carries_the_shadow() {
    let effects = vec![shadow(10.0, 0.0, 0.0), transform(json!({"moveH": 100, "copies": 1}))];
    let mut filled = type_node(98, effects);
    filled.appearance.items.push(vectorcraft_doc::AppearanceItem::Fill(vectorcraft_doc::FillLayer {
        effects: vec![fx("path.offsetPath", json!({"offset": 2}))],
        ..vectorcraft_doc::FillLayer::new(Paint::solid(Color::BLACK))
    }));
    assert_eq!(crate::outer_effects(&filled).len(), 1);
    assert_eq!(crate::outer_effects(&in_perspective(filled.clone())).len(), 2, "in perspective");
    if !fonts() {
        eprintln!("the drawn type skipped: built without fonts (enable vectorcraft-text's bundled-fonts to run it)");
        return;
    }
    let art = crate::reshape(None, &filled, None).unwrap();
    assert!(near(&shadows_in(&art), &[(10.0, 0.0); 2]), "{:?}", shadows_in(&art));
}

/// The box of each path or compound path in `art` with a fill or stroke that draws, from left to right.
fn painted_boxes(art: &Node) -> Vec<Rect> {
    let mut boxes = vec![];
    art.walk(&mut |m| {
        let painted = matches!(m.kind, NodeKind::Path { .. } | NodeKind::Compound { .. }) && m.appearance.items.iter().any(crate::draws);
        boxes.extend(m.geometric_bounds().filter(|_| painted));
    });
    boxes.sort_by(|a, b| a.x0.total_cmp(&b.x0));
    boxes
}

/// Each copy of a path or compound path whose fill has geometry effects of its own carries the shadow
/// listed before the copies, and those effects reshape the fill of each copy about that copy: drawn,
/// baked and measured with Use Preview Bounds.
#[test]
fn each_copy_of_a_path_with_a_reshaped_fill_carries_the_shadow() {
    let copying = || vec![shadow(10.0, 0.0, 0.0), transform(json!({"moveH": 100, "copies": 1}))];
    let turned = 25.0 * (std::f64::consts::SQRT_2 - 1.0);
    let rows = [("offset", fx("path.offsetPath", json!({"offset": 10})), 10.0), ("turn", transform(json!({"rotate": 45})), turned)];
    for (what, row, more) in rows {
        let mut path = square(501, copying());
        path.appearance.items[0].effects_mut().push(row);
        let part = Node::path(NodeId(502), shapes::rectangle(Rect::new(0.0, 0.0, 50.0, 50.0)), Appearance::default());
        let mut compound = Node::new(NodeId(501), NodeKind::Compound { children: vec![Arc::new(part)], rule: FillRule::NonZero });
        compound.appearance = path.appearance.clone();
        for (kind, n) in [("path", path), ("compound path", compound)] {
            let what = format!("{kind}, {what}");
            assert!(crate::copies_carry_raster(&n), "{what}");
            assert_eq!(crate::outer_effects(&n).len(), 1, "{what}");
            let drawn = shadows_in(&crate::reshape(None, &n, None).unwrap());
            assert!(near(&drawn, &[(10.0, 0.0); 2]), "{what}: {drawn:?}");
            let b = baked(n.clone());
            assert!(near(&shadows_in(&b), &[(10.0, 0.0); 2]), "{what}, baked: {:?}", shadows_in(&b));
            let boxes = painted_boxes(&b);
            let want = [Rect::new(-more, -more, 50.0 + more, 50.0 + more), Rect::new(100.0 - more, -more, 150.0 + more, 50.0 + more)];
            assert!(rects_close(&boxes, &want), "{what}, baked: {boxes:?}");
            let mut d = Document::new(400.0, 400.0);
            let layer = d.layers[0].id;
            d.insert(Some(layer), 0, n).unwrap();
            let seen = crate::preview::bounds_of(&d, &[NodeId(501)], true).unwrap();
            assert!(rects_close(&[seen], &[Rect::new(-more, -more, 160.0 + more, 50.0 + more)]), "{what}, measured: {seen:?}");
        }
    }
}

/// Each copy of a path whose stroke has a Transform effect of its own carries the shadow listed before the
/// copies, and that effect moves the stroke of each copy after the copy is placed: drawn and baked. The copy
/// at 200 % is scaled about the middle of the path and its shadow, 30 pt across, so it is 70..170 before its
/// stroke moves by 5 pt.
#[test]
fn each_copy_of_a_path_with_a_reshaped_stroke_carries_the_shadow() {
    let effects = vec![shadow(10.0, 0.0, 0.0), transform(json!({"scaleH": 200, "scaleV": 200, "moveH": 100, "copies": 1}))];
    let n = one_row(square(507, effects), true, vec![transform(json!({"moveH": 5}))]);
    assert!(crate::copies_carry_raster(&n));
    let b = baked(n.clone());
    for (how, art) in [("drawn", crate::reshape(None, &n, None).unwrap()), ("baked", b.clone())] {
        assert!(near(&shadows_in(&art), &[(20.0, 0.0), (10.0, 0.0)]), "{how}: {:?}", shadows_in(&art));
    }
    let boxes = painted_boxes(&b);
    assert!(rects_close(&boxes, &[Rect::new(5.0, 0.0, 55.0, 50.0), Rect::new(75.0, -25.0, 175.0, 75.0)]), "{boxes:?}");
}

/// Crop marks listed before a path's own live-effect plug-in that paints go once around the path without the
/// plug-in, and each copy carries the shadow. Marks on an object whose fill has the plug-in go once around
/// the object: one shadow then stays around the copies of a path, and each copy of a group carries its own.
#[test]
fn crop_marks_beside_a_painting_plugin_go_once_around_the_object() {
    let id = "test.effects.copies.marks";
    let piece = Rect::new(0.0, 0.0, 20.0, 20.0);
    let black = serde_json::to_value(Paint::solid(Color::BLACK)).unwrap();
    super::painted::install_painting(id, &json!({"objects": [{"path": shapes::rectangle(piece), "fills": [black]}]}));
    let plugin = || fx(&format!("plugin.{id}"), json!({}));
    let copying = || transform(json!({"moveH": 100, "copies": 1}));
    let marked = || vec![shadow(10.0, 0.0, 0.0), crop_marks(), copying()];
    let own = square(531, vec![shadow(10.0, 0.0, 0.0), crop_marks(), plugin(), copying()]);
    let mut filled = group(531, vec![square(532, vec![])], marked());
    let fill = FillLayer { effects: vec![plugin()], ..FillLayer::new(Paint::solid(Color::BLACK)) };
    filled.appearance.items.push(AppearanceItem::Fill(fill));
    for (what, n, around, shadows) in [
        ("before a path's own plug-in", own, Some(Rect::new(0.0, 0.0, 50.0, 50.0)), 2),
        ("a path with the plug-in on its fill", one_row(square(531, marked()), false, vec![plugin()]), Some(piece), 1),
        ("a group with the plug-in on its fill", filled, None, 2),
    ] {
        let mut d = Document::new(400.0, 400.0);
        let layer = d.layers[0].id;
        d.insert(Some(layer), 0, n.clone()).unwrap();
        let art = crate::crop_marks_art(Some(&d), &n).unwrap();
        let marks = marks_in(&art);
        assert_eq!(marks.len(), 1, "{what}: {marks:?}");
        assert!(around.is_none_or(|r| rects_close(&marks, &[framed(r, 1.0)])), "{what}: {marks:?}");
        let object = art.children().and_then(|members| members.first()).unwrap();
        let drawn = shadows_in(&evaluated(object));
        assert!(near(&drawn, &vec![(10.0, 0.0); shadows]), "{what}: {drawn:?}");
    }
    vectorcraft_plugins::registry::remove(id);
}

/// Each copy of a path or compound path carries the shadow and the crop marks listed before the copies
/// around the 20 pt square that a live-effect plug-in paints for it: drawn, baked and measured with Use
/// Preview Bounds. A plug-in on the fill runs in each copy, which carries the shadow too. The plug-in
/// gives its square at the same place whatever it is given, so the squares of the fills lie on each other.
#[test]
fn each_copy_of_a_path_with_a_painting_plugin_carries_the_effects_before_it() {
    let id = "test.effects.copies.path";
    let piece = Rect::new(0.0, 0.0, 20.0, 20.0);
    let black = serde_json::to_value(Paint::solid(Color::BLACK)).unwrap();
    super::painted::install_painting(id, &json!({"objects": [{"path": shapes::rectangle(piece), "fills": [black]}]}));
    let plugin = || fx(&format!("plugin.{id}"), json!({}));
    let copying = || transform(json!({"moveH": 100, "copies": 1}));
    let part = || Node::path(NodeId(512), shapes::rectangle(Rect::new(0.0, 0.0, 50.0, 50.0)), Appearance::default());
    let compound = |n: &Node| {
        let mut c = Node::new(n.id, NodeKind::Compound { children: vec![Arc::new(part())], rule: FillRule::NonZero });
        c.appearance = n.appearance.clone();
        c
    };
    let own = square(511, vec![plugin(), shadow(10.0, 0.0, 0.0), copying()]);
    let on_fill = one_row(square(511, vec![shadow(10.0, 0.0, 0.0), copying()]), false, vec![plugin()]);
    let moved = Rect::new(100.0, 0.0, 120.0, 20.0);
    for (what, n, want) in [
        ("path", own.clone(), [piece, moved]),
        ("compound path", compound(&own), [piece, moved]),
        ("path, on the fill", on_fill.clone(), [piece, piece]),
        ("compound path, on the fill", compound(&on_fill), [piece, piece]),
    ] {
        assert_eq!(crate::outer_effects(&n).len(), 1, "{what}");
        for (how, art) in [("drawn", evaluated(&n)), ("baked", baked(n.clone()))] {
            assert!(near(&shadows_in(&art), &[(10.0, 0.0); 2]), "{what}, {how}: {:?}", shadows_in(&art));
            assert!(rects_close(&painted_boxes(&art), &want), "{what}, {how}: {:?}", painted_boxes(&art));
        }
        let mut d = Document::new(400.0, 400.0);
        let layer = d.layers[0].id;
        d.insert(Some(layer), 0, n).unwrap();
        let seen = crate::preview::bounds_of(&d, &[NodeId(511)], true).unwrap();
        assert!(rects_close(&[seen], &[Rect::new(0.0, 0.0, want[1].x1 + 10.0, 20.0)]), "{what}, measured: {seen:?}");
    }
    // A plug-in after the copies takes them together, so one shadow stays around what it paints.
    let after = vec![shadow(10.0, 0.0, 0.0), copying(), plugin()];
    for n in [square(511, after.clone()), group(511, vec![square(513, vec![])], after)] {
        assert_eq!(crate::outer_effects(&n).len(), 3);
        assert_eq!(shadows_in(&evaluated(&n)), [(10.0, 0.0)]);
    }
    for (what, effects) in [
        ("marks after the plug-in", vec![plugin(), crop_marks(), copying()]),
        ("marks on both sides of the plug-in", vec![crop_marks(), plugin(), crop_marks(), copying()]),
    ] {
        let marked = square(511, effects);
        assert!(!crate::has_outer_crop_marks(&marked), "{what}");
        let mut marks = marks_in(&evaluated(&marked));
        marks.sort_by(|a, b| a.x0.total_cmp(&b.x0));
        assert!(rects_close(&marks, &[framed(piece, 1.0), framed(moved, 1.0)]), "{what}: {marks:?}");
    }
    vectorcraft_plugins::registry::remove(id);
}

/// Each copy of a group or layer carries the shadow listed before the copies around what a live-effect
/// plug-in paints for its members, or for its own fill, and the members carry none: drawn and baked.
#[test]
fn each_copy_of_a_group_with_a_painting_plugin_carries_the_shadow_before_it() {
    let id = "test.effects.copies.group";
    let piece = Rect::new(0.0, 0.0, 20.0, 20.0);
    let black = serde_json::to_value(Paint::solid(Color::BLACK)).unwrap();
    super::painted::install_painting(id, &json!({"objects": [{"path": shapes::rectangle(piece), "fills": [black]}]}));
    let plugin = || fx(&format!("plugin.{id}"), json!({}));
    let effects = |own: bool| {
        let copying = [shadow(10.0, 0.0, 0.0), transform(json!({"moveH": 100, "copies": 1}))];
        own.then(plugin).into_iter().chain(copying).collect::<Vec<_>>()
    };
    let members = || vec![square(522, vec![])];
    let mut filled = group(521, members(), effects(false));
    let fill = FillLayer { effects: vec![plugin()], ..FillLayer::new(Paint::solid(Color::BLACK)) };
    filled.appearance.items.push(AppearanceItem::Fill(fill));
    let boxes = [piece, Rect::new(100.0, 0.0, 120.0, 20.0)];
    for (what, n, own) in
        [("group", group(521, members(), effects(true)), true), ("layer", layer(521, members(), effects(true)), true), ("its fill", filled, false)]
    {
        assert_eq!(crate::outer_effects(&n).len(), 1, "{what}");
        let art = evaluated(&n);
        assert!(close_all(&copy_shadows(&art), &[(10.0, 0.0, 0.0); 2]), "{what}: {:?}", copy_shadows(&art));
        for (how, art) in [("drawn", art), ("baked", baked(n))] {
            assert!(near(&shadows_in(&art), &[(10.0, 0.0); 2]), "{what}, {how}: {:?}", shadows_in(&art));
            assert!(!own || rects_close(&painted_boxes(&art), &boxes), "{what}, {how}: {:?}", painted_boxes(&art));
        }
    }
    vectorcraft_plugins::registry::remove(id);
}

/// The own Transform effect of a fill turns each copy that carries a shadow after the copy is stretched,
/// with and without Transform Patterns or Scale Strokes & Effects.
#[test]
fn a_fills_own_transform_turns_each_stretched_copy_that_carries_a_shadow() {
    let half = |w: f64, h: f64| (w + h) * std::f64::consts::FRAC_1_SQRT_2;
    for option in [json!({"rotate": 45}), json!({"rotate": 45, "patterns": true}), json!({"rotate": 45, "strokes": true})] {
        let what = option.to_string();
        let mut n = square(506, vec![shadow(10.0, 0.0, 0.0), transform(json!({"scaleH": 300, "moveH": 200, "copies": 1}))]);
        n.appearance.items[0].effects_mut().push(transform(option));
        let boxes = painted_boxes(&baked(n));
        assert_eq!(boxes.len(), 2, "{what}: {boxes:?}");
        for (b, side) in boxes.iter().zip([half(50.0, 50.0), half(150.0, 50.0)]) {
            assert!((b.width() - side).abs() < 0.05 && (b.height() - side).abs() < 0.05, "{what}: {b:?}, not {side}");
        }
    }
}

/// Zig Zag after the 101 copies of a path that carry a shadow is left out when the copies that the
/// fill's own Transform effect makes of each denser path pass the effect budget, and runs otherwise.
#[test]
fn an_effect_after_copies_that_carry_a_shadow_counts_what_a_paths_own_fill_makes() {
    let ridges = || fx("distort.zigZag", json!({"size": 1, "ridges": 8, "points": "corner"}));
    let square_anchors = shapes::rectangle(Rect::new(0.0, 0.0, 50.0, 50.0)).anchor_count();
    for (own, runs) in [(100, true), (1000, false)] {
        let mut n = square(507, vec![shadow(1.0, 0.5, 0.0), transform(json!({"moveV": 60, "copies": 100})), ridges()]);
        n.appearance.items[0].effects_mut().push(transform(json!({"moveH": 1, "copies": own})));
        let art = crate::reshape(None, &n, None).unwrap();
        assert_eq!(shadows_in(&art).len(), 101, "{own}: every copy, with its shadow");
        let mut anchors = vec![];
        art.walk(&mut |m| anchors.extend(m.path_data().map(|path| path.anchor_count())));
        assert_eq!(anchors, vec![if runs { square_anchors * 9 } else { square_anchors }; 101], "{own}");
    }
}

/// Convert to Rectangle on a fill draws one rectangle around the copies that a Transform effect before the
/// shadow makes, in each copy that carries the shadow: baked and expanded.
#[test]
fn expand_appearance_keeps_earlier_copies_together_for_a_fills_geometry_effect() {
    let mut n =
        square(508, vec![transform(json!({"moveH": 100, "copies": 1})), shadow(10.0, 0.0, 0.0), transform(json!({"moveV": 100, "copies": 1}))]);
    n.appearance.items[0].effects_mut().push(fx("convertToShape.rectangle", json!({"relative": true, "extraW": 0, "extraH": 0})));

    let expanded = expand_outlined(None, &n, None).unwrap();
    let mut expanded_boxes = vec![];
    expanded.walk(&mut |piece| {
        if matches!(piece.kind, NodeKind::Path { .. } | NodeKind::Compound { .. }) {
            let baked_piece = crate::bake_type_appearance(None, piece);
            expanded_boxes.extend(painted_boxes(baked_piece.as_ref().unwrap_or(piece)));
        }
    });
    let mut baked_boxes = painted_boxes(&baked(n));
    baked_boxes.sort_by(|a, b| a.y0.total_cmp(&b.y0));
    expanded_boxes.sort_by(|a, b| a.y0.total_cmp(&b.y0));

    let want = [Rect::new(0.0, 0.0, 150.0, 50.0), Rect::new(0.0, 100.0, 150.0, 150.0)];
    assert!(rects_close(&baked_boxes, &want), "baked: {baked_boxes:?}");
    assert!(rects_close(&expanded_boxes, &want), "expanded: {expanded_boxes:?}");
}

/// The geometry effects of a member's own fill run before those of the group around it, also when each
/// copy of the member carries a shadow: the group doubles the offset fills.
#[test]
fn a_group_scales_the_reshaped_fills_of_a_members_copies() {
    let mut member = square(503, vec![shadow(10.0, 0.0, 0.0), transform(json!({"moveH": 100, "copies": 1}))]);
    member.appearance.items[0].effects_mut().push(fx("path.offsetPath", json!({"offset": 10})));
    let g = group(504, vec![member], vec![doubled()]);
    let art = crate::evaluate_container(None, &g).unwrap();
    let boxes = painted_boxes(&art);
    assert_eq!(boxes.len(), 2);
    assert!(boxes.iter().all(|b| (b.width() - 140.0).abs() < 0.05 && (b.height() - 140.0).abs() < 0.05), "{boxes:?}");
    assert_eq!(shadows_in(&art).len(), 2, "one shadow for each copy");
}

/// With Crop Marks, one shadow stays around all the copies of an object whose fill has geometry effects of
/// its own, also in the object that is drawn inside the marks.
#[test]
fn crop_marks_keep_one_shadow_around_the_copies_of_a_path_with_a_reshaped_fill() {
    let mut n = square(505, vec![shadow(10.0, 0.0, 0.0), transform(json!({"moveH": 100, "copies": 1})), crop_marks()]);
    n.appearance.items[0].effects_mut().push(fx("path.offsetPath", json!({"offset": 10})));
    assert!(!crate::copies_carry_raster(&n));
    let mut d = Document::new(400.0, 400.0);
    let layer = d.layers[0].id;
    d.insert(Some(layer), 0, n.clone()).unwrap();
    let art = crate::crop_marks_art(Some(&d), &n).unwrap();
    let object = art.children().and_then(|members| members.first()).unwrap();
    assert!(!crate::has_crop_marks(object));
    assert_eq!(crate::outer_effects(object).len(), 2, "the shadow stays with the effects around the copies");
}

/// The fills and the strokes of a clipping path with Crop Marks are drawn apart, the marks with the strokes. A
/// geometry effect of the fill or of the stroke keeps one shadow around all the copies of both. Without marks,
/// each copy of both carries it. Also for a clipping path that is a piece of a group.
#[test]
fn crop_marks_keep_one_shadow_around_the_copies_of_the_fills_and_strokes_of_a_clipping_path() {
    for (row, marked, in_group) in [(0, true, false), (1, true, false), (0, false, false), (0, true, true), (1, true, true), (0, false, true)] {
        let mut effects = vec![shadow(10.0, 0.0, 0.0), transform(json!({"moveH": 100, "copies": 1, "strokes": true}))];
        effects.extend(marked.then(crop_marks));
        let mut n = square(505, effects);
        n.appearance = Appearance { effects: n.appearance.effects.clone(), ..stroked() }.into();
        n.appearance.items[row].effects_mut().push(fx("path.offsetPath", json!({"offset": 10})));
        let paint = if in_group {
            let mut pieces = Node::group(NodeId(506), vec![Arc::new(n)]);
            pieces.extras_mut().clip_pieces = true;
            pieces.set_clipping_path(true);
            pieces.clip_paint()
        } else {
            n.set_clipping_path(true);
            n.clip_paint()
        };
        for (part, art) in [("fills", paint.fill), ("strokes", paint.stroke)] {
            let art = art.unwrap_or_else(|| panic!("no {part}"));
            let piece = art.children().and_then(|members| members.first()).map_or(&art, |piece| &**piece);
            assert_eq!(crate::copies_carry_raster(piece), !marked, "{part}, effect on {row}, marked: {marked}, in a group: {in_group}");
        }
    }
}

/// A stroke of no weight draws nothing, so its geometry effect does not keep one shadow around the copies of the
/// fill of a clipping path with Crop Marks.
#[test]
fn a_stroke_of_no_weight_leaves_the_shadow_to_each_copy_of_a_clipping_paths_fill() {
    for (width, each) in [(0.0, true), (4.0, false)] {
        let copying = transform(json!({"scaleH": 200, "scaleV": 200, "moveH": 100, "copies": 1, "strokes": true}));
        let mut n = square(505, vec![shadow(10.0, 0.0, 0.0), copying, crop_marks()]);
        let look = Appearance::basic(Paint::solid(Color::rgb(1.0, 0.0, 0.0)), Paint::solid(Color::BLACK), width);
        n.appearance = Appearance { effects: n.appearance.effects.clone(), ..look }.into();
        n.appearance.items[1].effects_mut().push(fx("path.offsetPath", json!({"offset": 10})));
        n.set_clipping_path(true);
        assert_eq!(crate::copies_carry_raster(&n.clip_paint().fill.unwrap()), each, "a stroke {width} pt wide");
    }
}

/// A red fill and a black stroke 4 pt wide.
fn stroked() -> Appearance {
    Appearance::basic(Paint::solid(Color::rgb(1.0, 0.0, 0.0)), Paint::solid(Color::BLACK), 4.0)
}

/// Type whose own fill's Transform effect makes copies is drawn as its outlines, and each copy
/// carries the shadow listed before that Transform effect, as a path's copies do: for the fill's
/// first Transform effect and for one listed after a Transform effect with Transform Patterns on.
/// Drawn, expanded and baked.
#[test]
fn type_carries_its_fills_shadow_on_each_copy() {
    let filled = |mut n: Node, effects: Vec<Effect>| {
        n.appearance.items.push(vectorcraft_doc::AppearanceItem::Fill(vectorcraft_doc::FillLayer {
            effects,
            ..vectorcraft_doc::FillLayer::new(Paint::solid(Color::BLACK))
        }));
        n
    };
    let copying = vec![shadow(10.0, 0.0, 0.0), transform(json!({"moveH": 100, "copies": 1}))];
    if !fonts() {
        eprintln!("type skipped: built without fonts (enable vectorcraft-text's bundled-fonts to run it)");
        return;
    }
    let later = vec![transform(json!({"patterns": true})), shadow(10.0, 0.0, 0.0), transform(json!({"moveH": 100, "copies": 1}))];
    for (what, effects) in [("first", copying), ("later", later)] {
        let n = filled(type_node(95, vec![]), effects);
        for (how, art) in
            [("drawn", crate::reshape(None, &n, None)), ("expanded", expand_outlined(None, &n, None)), ("baked", Some(baked(n.clone())))]
        {
            let art = art.unwrap_or_else(|| panic!("{what}: {how}"));
            assert!(near(&shadows_in(&art), &[(10.0, 0.0), (10.0, 0.0)]), "{what}: {how} {:?}", shadows_in(&art));
            // The two shadows are on two objects 100 pt apart: the type and its copy.
            let mut lefts = vec![];
            art.walk(&mut |m| {
                let lists = std::iter::once(&m.appearance.effects).chain(m.appearance.items.iter().map(|i| i.effects()));
                let shadows = lists.map(|l| l.iter().filter(|e| e.id == "stylize.dropShadow").count()).sum::<usize>();
                if let Some(b) = m.geometric_bounds() {
                    lefts.extend(std::iter::repeat_n(b.x0, shadows));
                }
            });
            lefts.sort_by(f64::total_cmp);
            assert!(lefts.len() == 2 && (lefts[1] - lefts[0] - 100.0).abs() < 1e-6, "{what}: {how} {lefts:?}");
        }
    }
}

/// `n` with one more fill of its own, or a 4 pt stroke with `stroke`, whose own effects are `row`.
fn with_row(mut n: Node, stroke: bool, row: Vec<Effect>) -> Node {
    n.appearance.items.extend(one_row(square(0, vec![]), stroke, row).appearance.items.iter().cloned());
    n
}

/// Check that each copy in `art` has one shadow at the offset and blur `want` and `blurs` give it,
/// the last copy first.
fn assert_row_shadows(art: &Node, want: &[(f64, f64)], blurs: &[f64], what: &str) {
    assert!(near(&shadows_in(art), want), "{what}: {:?}", shadows_in(art));
    let b = shadow_blurs_in(art);
    assert!(b.len() == blurs.len() && b.iter().zip(blurs).all(|(x, y)| (x - y).abs() < 1e-9), "{what}: blurs {b:?}");
}

/// Each copy that a group's or layer's Transform effect makes has the group's or layer's own fill or
/// stroke, which carries its shadow moved, turned, reflected and scaled with that copy, once with
/// Scale Strokes & Effects on: drawn and baked.
#[test]
fn each_copy_of_a_groups_or_layers_transform_carries_its_own_fills_or_strokes_shadow() {
    for (params, want, blurs) in copying_cases() {
        for (is_layer, stroke) in [(false, false), (false, true), (true, false), (true, true)] {
            let what = format!("layer {is_layer}, stroke {stroke}: {params}");
            let (members, effects) = (vec![square(201, vec![])], vec![transform(params.clone())]);
            let n = if is_layer { layer(200, members, effects) } else { group(200, members, effects) };
            let n = with_row(n, stroke, vec![shadow(10.0, 0.0, 4.0)]);
            assert!(crate::copies_carry_raster(&n), "{what}");
            let art = crate::evaluate_container(None, &n).unwrap();
            assert_eq!(art.children().map_or(0, Vec::len), want.len(), "{what}: the copies");
            assert_eq!(paths_in(&art), 2 * want.len(), "{what}: a member and its paint in each copy");
            assert_row_shadows(&art, &want, &blurs, &what);
            assert_row_shadows(&baked(n), &want, &blurs, &format!("{what}, baked"));
        }
    }
}

/// The shadow of a group's own fill turns with each copy beside the group's own shadow listed before
/// the Transform effect, under two Transform effects that both make copies, and with a guide among
/// the group's members, which the copies leave out. A shadow listed after the Transform effect
/// paints once around all the copies.
#[test]
fn a_groups_fill_shadow_turns_with_each_copy_beside_the_groups_other_effects() {
    let turn = || transform(json!({"rotate": 90, "copies": 1}));
    let mut guide = square(212, vec![]);
    if let NodeKind::Path { guide, .. } = &mut guide.kind {
        *guide = true;
    }
    let twice = [(0.0, -10.0), (0.0, -10.0), (10.0, 0.0), (10.0, 0.0)];
    let cases = [
        ("own shadow", vec![], vec![shadow(0.0, 20.0, 0.0), turn()], vec![(20.0, 0.0), (0.0, -10.0), (0.0, 20.0), (10.0, 0.0)]),
        ("two copying effects", vec![], vec![transform(json!({"moveH": 100, "copies": 1})), turn()], twice.to_vec()),
        ("a guide", vec![guide], vec![turn()], vec![(0.0, -10.0), (10.0, 0.0)]),
        ("later shadow", vec![], vec![turn(), shadow(0.0, 5.0, 0.0)], vec![(0.0, 5.0), (0.0, -10.0), (10.0, 0.0)]),
    ];
    for (what, mut members, effects, want) in cases {
        members.push(square(211, vec![]));
        let g = with_row(group(210, members, effects), false, vec![shadow(10.0, 0.0, 0.0)]);
        let art = crate::evaluate_container(None, &g).unwrap();
        assert!(near(&shadows_in(&art), &want), "{what}: {:?}", shadows_in(&art));
    }
}

/// Each copy of a group or layer carries the SVG filter listed before the Transform effect, its user
/// space turned with the copy, beside the shadow of the object's own fill. A filter effect without a
/// filter to draw does not keep the copies from carrying that shadow.
#[test]
fn a_groups_copies_carry_its_svg_filter_beside_its_fills_shadow() {
    let turn = || transform(json!({"rotate": 90, "copies": 1}));
    let holders = |filter: Effect| {
        let effects = vec![filter, turn()];
        [group(214, vec![square(215, vec![])], effects.clone()), layer(216, vec![square(217, vec![])], effects)]
            .map(|n| with_row(n, false, vec![shadow(10.0, 0.0, 0.0)]))
    };
    for n in holders(placed_filter()) {
        assert_eq!(crate::outer_effects(&n), [turn()], "{:?}", n.id);
        let art = crate::evaluate_container(None, &n).unwrap();
        assert!(has_spaces(&art, &[(2.0, [10.0, 40.0], [0.0, -1.0, 1.0, 0.0]), (2.0, [10.0, 10.0], UPRIGHT)]), "{:?}: {:?}", n.id, filters_in(&art));
        assert!(near(&shadows_in(&art), &[(0.0, -10.0), (10.0, 0.0)]), "{:?}: {:?}", n.id, shadows_in(&art));
    }
    for n in holders(fx(crate::SVG_FILTER, json!({"name": "Gone", "xml": "", "scale": 2.0, "origin": [10.0, 10.0]}))) {
        assert_eq!(crate::outer_effects(&n), [turn()], "{:?}", n.id);
        let art = crate::evaluate_container(None, &n).unwrap();
        assert!(near(&shadows_in(&art), &[(0.0, -10.0), (10.0, 0.0)]), "{:?}: {:?}", n.id, shadows_in(&art));
    }
}

/// Each copy that the Transform effect of a compound shape, of a group with a Pathfinder effect
/// listed before or after it, or of a Shaper group makes has the object's own fill, which carries its
/// shadow turned with that copy: on the united shape, or on each of a Shaper group's two original
/// shapes and two faces.
#[test]
fn each_copy_of_combined_members_carries_its_own_fills_shadow() {
    let add = || fx("pathfinder.add", json!({}));
    let turn = || transform(json!({"rotate": 90, "copies": 1}));
    let mut compound = group(200, overlapping(201), vec![turn()]);
    compound.extras_mut().compound_shape = true;
    let cases = [
        ("compound shape", compound, 1),
        ("group, Pathfinder first", group(200, overlapping(201), vec![add(), turn()]), 1),
        ("group, Pathfinder last", group(200, overlapping(201), vec![turn(), add()]), 1),
        ("Shaper group", shaper(200, vec![turn()]), 4),
    ];
    for (what, n, shapes) in cases {
        let n = with_row(n, false, vec![shadow(10.0, 0.0, 0.0)]);
        assert!(crate::copies_carry_raster(&n), "{what}");
        let art = crate::evaluate_container(None, &n).unwrap();
        assert_eq!(art.children().map_or(0, Vec::len), 2, "{what}: the copies");
        let want = [vec![(0.0, -10.0); shapes], vec![(10.0, 0.0); shapes]].concat();
        assert!(near(&shadows_in(&art), &want), "{what}: {:?}", shadows_in(&art));
    }
}

/// Copies of a group that stop at the effect budget each keep the shadow of the group's own fill.
#[test]
fn a_painted_groups_copies_past_the_budget_each_keep_their_fills_shadow() {
    let g = group(220, vec![path_node(221, wavy(30_000), vec![])], vec![transform(json!({"moveV": 50, "copies": 1000}))]);
    let g = with_row(g, false, vec![shadow(1.0, 0.5, 0.0)]);
    let art = crate::evaluate_container(None, &g).unwrap();
    let copies = art.children().map_or(0, Vec::len);
    assert!(copies > 1 && copies < 1001, "{copies}");
    assert_eq!(shadows_in(&art).len(), copies);
}

/// Each copy that a Transform effect makes of type, an image or a symbol instance carries the shadow
/// of the object's own fill, turned, reflected and scaled with that copy, the last copy lowest:
/// drawn and expanded. An image's fill paints the shape that its Convert to Shape effect gives it,
/// and an instance's fill passes its shadow on to the symbol's art. In perspective, the copies of an
/// instance and of type carry the shadow at the same offsets and blurs. Built without fonts, type
/// lays out no glyphs and only the image and the instance are checked.
#[test]
fn each_copy_of_type_an_image_or_a_symbol_instance_carries_its_fills_shadow() {
    let fonts = fonts();
    if !fonts {
        eprintln!("type skipped: built without fonts (enable vectorcraft-text's bundled-fonts to run it)");
    }
    let shape = || fx("convertToShape.rectangle", json!({"relative": true, "extraW": 0, "extraH": 0}));
    for (params, want, blurs) in copying_cases() {
        let effects = || vec![transform(params.clone())];
        let row = || vec![shadow(10.0, 0.0, 4.0)];
        let (inst, art) = instance(231, effects());
        let inst = with_row(inst, false, row());
        let mut objects = vec![
            ("image", with_row(image(230, effects()), false, vec![shape(), shadow(10.0, 0.0, 4.0)]), None),
            ("instance in perspective", in_perspective(inst.clone()), Some(art.clone())),
            ("instance", inst, Some(art)),
        ];
        if fonts {
            let letters = with_row(type_node(232, effects()), false, row());
            objects.push(("type in perspective", in_perspective(letters.clone()), None));
            objects.push(("type", letters, None));
        }
        for (kind, n, symbol) in objects {
            assert!(crate::copies_carry_raster(&n), "{kind} {params}");
            let symbol = symbol.as_ref();
            for (how, drawn) in [("drawn", crate::reshape(None, &n, symbol)), ("expanded", expand_outlined(None, &n, symbol))] {
                let drawn = drawn.unwrap_or_else(|| panic!("{kind} {params}: {how}"));
                assert_row_shadows(&drawn, &want, &blurs, &format!("{kind} {params}: {how}"));
            }
        }
    }
}

/// The copies of an object's solids carry its shadow or SVG filter when a Transform effect listed
/// after both the 3D effect and the shadow or filter makes them, and the object's effects tell what
/// its built solids do, with a linked opacity mask too. Crop Marks are drawn above all the solids, so the
/// copies have none.
#[test]
fn an_objects_effects_tell_whether_its_copied_solids_carry_its_shadow() {
    let solid = || fx("threeD.extrude", json!({"depth": 10, "rotationX": 0, "rotationY": 0, "rotationZ": 0}));
    let cast = || shadow(10.0, 0.0, 0.0);
    let copied = || transform(json!({"moveH": 50, "copies": 1}));
    let moved = transform(json!({"moveH": 50}));
    let image = fx("rasterize", json!({}));
    let marks = || fx(crate::CROP_MARKS, json!({}));
    let hue = fx("adjust.hueSaturation", json!({"hue": 120}));
    for (what, effects, carries) in [
        ("crop marks and the shadow after the solid", vec![solid(), marks(), cast(), copied()], true),
        ("crop marks and the shadow before the solid", vec![marks(), cast(), solid(), copied()], true),
        ("crop marks alone", vec![solid(), marks(), copied()], false),
        ("a color adjustment before the copies", vec![solid(), hue, cast(), copied()], true),
        ("the shadow after the solid", vec![solid(), cast(), copied()], true),
        ("the shadow before the solid", vec![cast(), solid(), copied()], true),
        ("the shadow after the copies", vec![solid(), copied(), cast()], false),
        ("the solid after the copies", vec![cast(), copied(), solid()], false),
        ("no copies", vec![solid(), cast(), moved], false),
        ("an SVG filter after the solid", vec![solid(), placed_filter(), copied()], true),
        ("an SVG filter before the solid", vec![placed_filter(), solid(), copied()], true),
        ("an image before the copies", vec![solid(), cast(), image, copied()], false),
        ("no solid", vec![cast(), copied()], false),
    ] {
        let square = shapes::rectangle(Rect::new(0.0, 0.0, 20.0, 20.0));
        let path = Node::path(NodeId(7), square, Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0));
        let group = Node::group(NodeId(8), vec![Arc::new(path.clone())]);
        let masked = masked_by_square(path.clone(), true);
        for (kind, mut n) in [("a path", path), ("a group", group), ("a path with a linked opacity mask", masked)] {
            n.appearance.effects = effects.clone();
            assert_eq!(crate::solids_may_carry_raster(&n), carries, "{kind}, {what}");
            let (art, around) = crate::finish_solids(None, crate::solid_art(&n).unwrap_or_else(|| Node::group(NodeId(9), vec![])));
            assert_eq!(around.is_some(), carries, "{kind}, {what}: the built solids");
            art.walk(&mut |c| assert!(!crate::is_marked_copy(c), "{kind}, {what}: crop marks on a copy"));
        }
    }
}

/// A symbol instance's fill with a geometry effect and a shadow reshapes the art of all the copies
/// as one piece and gives it the same shadows, whether the fill has a paint or not.
#[test]
fn an_instances_fill_with_a_geometry_effect_draws_the_same_with_and_without_a_paint() {
    let [painted, unpainted] = [Paint::solid(Color::BLACK), Paint::None].map(|paint| {
        let (mut n, art) = instance(233, vec![transform(json!({"rotate": 90, "copies": 1}))]);
        let effects = vec![transform(json!({"moveH": 5})), shadow(10.0, 0.0, 0.0)];
        n.appearance
            .items
            .push(vectorcraft_doc::AppearanceItem::Fill(vectorcraft_doc::FillLayer { effects, ..vectorcraft_doc::FillLayer::new(paint.clone()) }));
        assert!(!crate::copies_carry_raster(&n), "{paint:?}");
        let drawn = crate::reshape(None, &n, Some(&art)).unwrap_or_else(|| panic!("{paint:?}"));
        (paths_in(&drawn), shadows_in(&drawn))
    });
    assert!(!painted.1.is_empty(), "the shadow is drawn");
    assert_eq!(painted.0, unpainted.0, "the paths");
    assert!(near(&painted.1, &unpainted.1), "{painted:?} {unpainted:?}");
}

#[test]
fn stage_maps_respects_stack_order_and_nested_orders() {
    let base = shapes::rectangle(Rect::new(0.0, 0.0, 10.0, 10.0));
    let xs_of = |effects: Vec<Effect>, at: &[usize]| -> Vec<f64> {
        let mut n = Node::path(NodeId(300), base.clone(), Appearance::default_art());
        n.appearance.effects = effects;
        let maps = crate::raster::stage_maps(&n, at, &|_| (base.clone(), crate::Carry::default())).expect("stage maps");
        maps.into_iter().map(|m| m.as_coeffs()[4]).collect()
    };
    let rasterize = Effect { id: crate::raster::RASTERIZE.into(), params: json!({}), visible: true };
    assert_eq!(xs_of(vec![rasterize.clone(), transform(json!({"moveH": 20, "copies": 2, "stackOrder": "above"}))], &[1]), [0.0, 20.0, 40.0]);
    assert_eq!(xs_of(vec![rasterize.clone(), transform(json!({"moveH": 20, "copies": 2, "stackOrder": "below"}))], &[1]), [40.0, 20.0, 0.0]);
    // Two Transforms after Rasterize with different orders:
    // T1 (above): [0, 10]; T2 (below, moveH 100): copy [100, 110] below original [0, 10].
    assert_eq!(
        xs_of(
            vec![
                rasterize.clone(),
                transform(json!({"moveH": 10, "copies": 1, "stackOrder": "above"})),
                transform(json!({"moveH": 100, "copies": 1, "stackOrder": "below"})),
            ],
            &[1, 2],
        ),
        [100.0, 110.0, 0.0, 10.0]
    );
    // T1 (below): [10, 0]; T2 (above, moveH 100): copy [110, 100] above original [10, 0].
    assert_eq!(
        xs_of(
            vec![
                rasterize,
                transform(json!({"moveH": 10, "copies": 1, "stackOrder": "below"})),
                transform(json!({"moveH": 100, "copies": 1, "stackOrder": "above"})),
            ],
            &[1, 2],
        ),
        [10.0, 0.0, 110.0, 100.0]
    );
}
