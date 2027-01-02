//! Raster effects on type's own fills and strokes, compared with the same effects on a path of the
//! type's outline that is placed below or above the characters.

use std::sync::Arc;

use craft_geom::{PathData, Point, shapes};
use serde_json::{Value, json};
use vectorcraft_color::{Color, Paint};
use vectorcraft_doc::text::{CharStyle, InlineArt, TextObject, TextRun};
use vectorcraft_doc::{Appearance, AppearanceItem, Document, Effect, FillLayer, Node, NodeKind, StrokeLayer, Symbol, TextKind};

use crate::tests_fontchange::{fonts_steady, with_fonts_unchanged};
use crate::*;

fn fx(id: &str, params: Value) -> Effect {
    Effect { id: id.into(), params, visible: true }
}

/// An opaque blue Drop Shadow without blur.
fn shadow(x: f64, y: f64) -> Effect {
    fx("stylize.dropShadow", json!({"x": x, "y": y, "blur": 0, "opacity": 100, "mode": "normal", "color": "#0000ff"}))
}

fn solid(r: f32, g: f32, b: f32) -> Paint {
    Paint::solid(Color::rgb(r, g, b))
}

fn red_fill(effects: Vec<Effect>) -> AppearanceItem {
    AppearanceItem::Fill(FillLayer { effects, ..FillLayer::new(solid(1.0, 0.0, 0.0)) })
}

fn red_stroke(effects: Vec<Effect>) -> AppearanceItem {
    let mut stroke = StrokeLayer::new(solid(1.0, 0.0, 0.0), 6.0);
    stroke.effects = effects;
    AppearanceItem::Stroke(stroke)
}

/// Point type, area type and type on a path.
fn kinds() -> [(&'static str, TextKind); 3] {
    let line = PathData::from_bezpath(&craft_geom::BezPath::from_svg("M20 90 L180 60").unwrap());
    [
        ("point type", TextKind::Point),
        ("area type", TextKind::Area { frame: shapes::rectangle(Rect::new(20.0, 20.0, 180.0, 120.0)) }),
        ("type on a path", TextKind::OnPath { path: line, start: 0.0, end: None }),
    ]
}

/// "HI" at 40 pt in green, with `item` as its own fill or stroke under the characters when `below`,
/// else over them.
fn type_with(d: &mut Document, kind: TextKind, item: Option<AppearanceItem>, below: bool) -> Node {
    let at = if matches!(kind, TextKind::Point) { Point::new(40.0, 80.0) } else { Point::ZERO };
    let mut t = TextObject::point(at, "HI", CharStyle { size: 40.0, fill: solid(0.0, 1.0, 0.0), ..Default::default() });
    t.kind = kind;
    let mut n = Node::new(d.alloc_id(), NodeKind::Text(Box::new(t)));
    if let Some(item) = item {
        n.appearance.items.push(item);
        if below {
            n.appearance.set_contents_at(1);
        }
    }
    n
}

/// Type `n` without its own fills and strokes as paths, with a path of its whole outline that has
/// them, under the characters when `below`.
fn as_paths(d: &mut Document, n: &Node, below: bool) -> Node {
    let mut plain = n.clone();
    plain.appearance = Appearance::default().into();
    let characters = effects::outline_text(&plain).unwrap();
    let pieces = effects::outline_text(n).unwrap();
    let own = n.appearance.items[0].effects();
    let outline = pieces.children().unwrap().iter().find(|c| c.appearance.items.first().is_some_and(|i| i.effects() == own)).unwrap();
    let mut path = Node::new(d.alloc_id(), outline.kind.clone());
    path.appearance = Appearance { items: n.appearance.items.clone(), ..Default::default() }.into();
    let mut members = vec![Arc::new(characters), Arc::new(path)];
    if below {
        members.reverse();
    }
    Node::group(d.alloc_id(), members)
}

fn draw(mut d: Document, n: Node, view: Affine) -> Rendered {
    let l = d.layers[0].id;
    d.insert(Some(l), 0, n).unwrap();
    let opts = RenderOptions { background: Some([255, 255, 255, 255]), ..Default::default() };
    Renderer::new().render(&d, 200, 200, view, &opts)
}

/// The largest difference between two pixels' channels.
fn worst(a: &Rendered, b: &Rendered) -> u8 {
    assert_eq!(a.pixels.len(), b.pixels.len());
    a.pixels.iter().zip(&b.pixels).map(|(a, b)| a.abs_diff(*b)).max().unwrap()
}

/// How many pixels are mostly the blue of [`shadow`].
fn blue(img: &Rendered) -> usize {
    img.pixels.as_chunks::<4>().0.iter().filter(|p| p[2] > p[0].saturating_add(80) && p[2] > p[1].saturating_add(80)).count()
}

/// A frame's white Rasterize background survives outlining for a shadow on the type's fill.
#[test]
fn a_type_row_shadow_keeps_a_frame_that_paints_only_through_rasterize() {
    let _fonts = fonts_steady();
    let (drawn, expected) = with_fonts_unchanged(|| {
        let mut d = Document::new(200.0, 200.0);
        let mut n = type_with(&mut d, kinds()[1].1.clone(), Some(red_fill(vec![shadow(15.0, 20.0)])), false);
        let frame = Appearance { effects: vec![fx("rasterize", json!({"background": "white", "clippingMask": false}))], ..Default::default() };
        let NodeKind::Text(t) = &mut n.kind else { panic!("expected type") };
        t.type_path_paint = Some(Box::new(frame));
        let path = n.type_path_shape().unwrap();
        let mut characters = n.clone();
        let NodeKind::Text(t) = &mut characters.kind else { panic!("expected type") };
        t.type_path_paint = None;
        let separate = Node::group(d.alloc_id(), vec![Arc::new(path), Arc::new(characters)]);
        let render = |mut doc: Document, art: Node| {
            doc.insert(doc.default_layer(), 0, art).unwrap();
            let opts = RenderOptions { background: Some([0, 0, 0, 255]), ..Default::default() };
            Renderer::new().render(&doc, 200, 200, Affine::IDENTITY, &opts)
        };
        (render(d.clone(), n), render(d, separate))
    });
    let white = |img: &Rendered| img.pixels.as_chunks::<4>().0.iter().filter(|p| p[..3].iter().all(|v| *v > 240)).count();
    assert!(white(&expected) > 1000, "the frame creates white pixels without path paint");
    assert!(worst(&drawn, &expected) <= 4, "the frame and characters draw as their separate artwork");
}

/// Frames that snap type to whole pixels snap type with a Drop Shadow on its own fill as they snap it
/// without one: the letters draw the same pixels, and the shadow falls below them.
#[test]
fn type_with_a_row_shadow_snaps_to_pixels_as_type_without_one() {
    let _fonts = fonts_steady();
    for (scale, below) in [(1.0, false), (1.0, true), (1.3, false), (1.3, true)] {
        let what = format!("scale {scale}, below the characters {below}");
        let made = |effects: Vec<Effect>, anti_alias: AntiAlias| {
            let mut d = Document::new(200.0, 200.0);
            let mut n = type_with(&mut d, TextKind::Point, Some(red_fill(effects)), below);
            n.transform(Affine::translate((0.37, 0.61)), false);
            d.insert(d.default_layer(), 0, n).unwrap();
            let opts = RenderOptions { background: Some([255, 255, 255, 255]), anti_alias, ..Default::default() };
            Renderer::new().render(&d, 200, 200, Affine::scale(scale), &opts)
        };
        let (plain, shadowed, unsnapped) = with_fonts_unchanged(|| {
            let shadow = vec![shadow(0.0, 50.0)];
            (made(vec![], AntiAlias::Type), made(shadow.clone(), AntiAlias::Type), made(shadow, AntiAlias::Art))
        });
        // The rows of pixels down to 10 pt below the baseline: the letters without the shadow.
        let letters = (90.0 * scale) as usize * 200 * 4;
        let off = |a: &Rendered| a.pixels[..letters].iter().zip(&plain.pixels[..letters]).map(|(a, b)| a.abs_diff(*b)).max().unwrap();
        assert!(blue(&shadowed) > 100, "{what}: the shadow draws");
        assert!(off(&unsnapped) > 40, "{what}: snapping moves the letters");
        assert!(off(&shadowed) <= 4, "{what}: a channel of the letters is {} off the type without a shadow", off(&shadowed));
    }
}

#[test]
fn snapping_type_leaves_the_shared_layout_unchanged() {
    use crate::text_geom::{laid_out_geom, text_geom_snapped};
    use vectorcraft_text::{FontDb, OutputLayouts, TextLayout, laid_out, test_fonts::steady_fonts};

    let _steady = steady_fonts(FontDb::global());
    let _layouts = OutputLayouts::begin();
    let t = TextObject::point(Point::new(40.37, 80.61), "HI", CharStyle::default());
    let before = laid_out(&t);
    let origins = |layout: &TextLayout| layout.glyphs.iter().map(|g| g.origin).collect::<Vec<_>>();
    let original_origins = origins(&before);
    let outline = laid_out_geom(&t, &before).all;
    let snapped = text_geom_snapped(&t, Some(t.xf)).all;
    let after = laid_out(&t);

    assert_ne!(snapped, outline);
    assert!(Arc::ptr_eq(&before, &after));
    assert_eq!(origins(&after), original_origins);
}

/// The Type Optimized image of a Rasterize effect that a Transform effect then enlarges snaps type
/// with a raster effect on its own fill to the pixels of the image, as it snaps type without one. The
/// shadow here is clear, so both images show the same letters.
///
/// At 39 pt the advance of an I in the bundled font is 10.257 pt, so the four letters start 0, 0.257,
/// 0.514 and 0.771 of a pixel past a whole one from the first, at one pixel a point. Wherever the pixels
/// start, one of the letters is then at least 0.37 of a pixel from a whole one. Moving its left edge that
/// far changes a pixel's coverage by 0.18 or more, and its green channel by 47 or more.
#[test]
fn type_with_a_row_effect_snaps_to_the_pixels_of_an_image_that_a_transform_places() {
    let _fonts = fonts_steady();
    let made = |effects: Vec<Effect>, anti_alias: &str| {
        let mut d = Document::new(200.0, 200.0);
        let mut n = type_with(&mut d, TextKind::Point, Some(red_fill(effects)), false);
        let NodeKind::Text(t) = &mut n.kind else { panic!("expected type") };
        t.runs[0].text = "IIII".into();
        t.runs[0].style.size = 39.0;
        let image = json!({"antiAlias": anti_alias, "useDocumentResolution": false, "resolution": 72});
        n.appearance.effects = vec![fx("rasterize", image), fx("distort.transform", json!({"scaleH": 200, "scaleV": 200}))];
        draw(d, n, Affine::IDENTITY)
    };
    let (plain, shadowed, unsnapped) = with_fonts_unchanged(|| {
        let clear = fx("stylize.dropShadow", json!({"x": 0, "y": 0, "blur": 0, "opacity": 0}));
        (made(vec![], "type"), made(vec![clear.clone()], "type"), made(vec![clear], "art"))
    });
    assert!(worst(&unsnapped, &plain) > 40, "snapping moves the letters in the image");
    let off = worst(&shadowed, &plain);
    assert!(off <= 4, "a channel is {off} off the type without a shadow");
}

/// A black stroke of no weight with a Rasterize on `background`.
fn weightless_stroke(background: &str) -> AppearanceItem {
    let mut stroke = StrokeLayer::new(solid(0.0, 0.0, 0.0), 0.0);
    stroke.effects.push(fx("rasterize", json!({"background": background, "clippingMask": false})));
    AppearanceItem::Stroke(stroke)
}

/// `art` in `d` drawn on black.
fn draw_on_black(mut d: Document, art: Node) -> Rendered {
    d.insert(d.default_layer(), 0, art).unwrap();
    let opts = RenderOptions { background: Some([0, 0, 0, 255]), ..Default::default() };
    Renderer::new().render(&d, 200, 200, Affine::IDENTITY, &opts)
}

/// How many pixels are white.
fn white(img: &Rendered) -> usize {
    img.pixels.as_chunks::<4>().0.iter().filter(|p| p[..3].iter().all(|v| *v > 240)).count()
}

/// A stroke of no weight on type draws the white background of its Rasterize effect as one on a path
/// of the type's outline does. A Rasterize without a background draws nothing there.
#[test]
fn a_white_rasterize_on_a_stroke_of_no_weight_draws_on_type_as_on_a_path() {
    let _fonts = fonts_steady();
    for (kind_name, kind) in kinds() {
        for below in [false, true] {
            let what = format!("{kind_name}, below the characters {below}");
            let (drawn, expected) = with_fonts_unchanged(|| {
                let mut d = Document::new(200.0, 200.0);
                let n = type_with(&mut d, kind.clone(), Some(weightless_stroke("white")), below);
                let paths = as_paths(&mut d, &n, below);
                (draw_on_black(d.clone(), n), draw_on_black(d, paths))
            });
            assert!(white(&expected) > 200, "{what}: the image on the path is white: {} pixels", white(&expected));
            let off = worst(&drawn, &expected);
            assert!(off <= 4, "{what}: a channel is {off} off the same effect on a path");
        }
        let (clear, without) = with_fonts_unchanged(|| {
            let made = |item: Option<AppearanceItem>| {
                let mut d = Document::new(200.0, 200.0);
                let n = type_with(&mut d, kind.clone(), item, false);
                draw_on_black(d, n)
            };
            (made(Some(weightless_stroke("transparent"))), made(None))
        });
        assert_eq!((worst(&clear, &without), white(&clear)), (0, 0), "{kind_name}: an image without a background is clear");
    }
}

/// Clipping type keeps the white background that a Rasterize paints on a stroke of no weight: behind
/// the characters' clip for a stroke of its frame, and over it for one of its own.
#[test]
fn clipping_type_draws_a_white_rasterize_on_a_stroke_of_no_weight() {
    let _fonts = fonts_steady();
    for on_frame in [true, false] {
        let made = |background: &str, separate: bool| {
            let mut d = Document::new(200.0, 200.0);
            let own = (!on_frame).then(|| weightless_stroke(background));
            let mut n = type_with(&mut d, kinds()[1].1.clone(), own, false);
            let NodeKind::Text(t) = &mut n.kind else { panic!("expected type") };
            t.type_path_paint = on_frame.then(|| Box::new(Appearance { items: vec![weightless_stroke(background)], ..Default::default() }));
            let row = match (separate, on_frame) {
                (false, _) => None,
                (true, true) => n.type_path_shape().map(Arc::new),
                (true, false) => as_paths(&mut d, &n, false).children().and_then(|c| c.last().cloned()),
            };
            if separate {
                let NodeKind::Text(t) = &mut n.kind else { panic!("expected type") };
                t.type_path_paint = None;
                n.appearance = Appearance::default().into();
            }
            n.set_clipping_path(true);
            let blue = Appearance::basic(solid(0.0, 0.0, 1.0), Paint::None, 0.0);
            let inside = Node::path(d.alloc_id(), shapes::rectangle(Rect::new(0.0, 0.0, 200.0, 200.0)), blue);
            let clip = Node::new(d.alloc_id(), NodeKind::Group { clip: true, children: vec![Arc::new(n), Arc::new(inside)] });
            let art = match row {
                None => clip,
                Some(row) if on_frame => Node::group(d.alloc_id(), vec![row, Arc::new(clip)]),
                Some(row) => Node::group(d.alloc_id(), vec![Arc::new(clip), row]),
            };
            draw_on_black(d, art)
        };
        let (drawn, expected, clear) = with_fonts_unchanged(|| (made("white", false), made("white", true), made("transparent", false)));
        assert!(white(&expected) > 200, "frame {on_frame}: the image is white: {} pixels", white(&expected));
        let off = worst(&drawn, &expected);
        assert!(off <= 4, "frame {on_frame}: a channel is {off} off the clip and the image as separate art");
        assert!(blue(&clear) > 50, "frame {on_frame}: the characters show the art inside them");
        assert_eq!(white(&clear), 0, "frame {on_frame}: an image without a background is clear");
    }
}

#[test]
fn effects_on_types_own_fill_and_stroke_draw_as_on_a_path() {
    let _fonts = fonts_steady();
    let stacks = [
        ("a shadow", vec![shadow(25.0, 35.0)]),
        ("a soft shadow", vec![fx("stylize.dropShadow", json!({"x": 10, "y": 30, "blur": 4, "opacity": 75}))]),
        ("an outer glow", vec![fx("stylize.outerGlow", json!({"blur": 8, "opacity": 100, "mode": "normal", "color": "#0000ff"}))]),
        ("a blur", vec![fx("blur.gaussian", json!({"radius": 5}))]),
        ("a feather", vec![fx("stylize.feather", json!({"radius": 4}))]),
    ];
    for (what, stack) in &stacks {
        for (kind_name, kind) in kinds() {
            for (part, item) in [("fill", red_fill(stack.clone())), ("stroke", red_stroke(stack.clone()))] {
                for below in [false, true] {
                    let what = format!("{what} on the {part} of {kind_name}, below the characters {below}");
                    let (drawn, expected) = with_fonts_unchanged(|| {
                        let mut d = Document::new(200.0, 200.0);
                        let n = type_with(&mut d, kind.clone(), Some(item.clone()), below);
                        let paths = as_paths(&mut d, &n, below);
                        (draw(d.clone(), n, Affine::IDENTITY), draw(d, paths, Affine::IDENTITY))
                    });
                    let off = worst(&drawn, &expected);
                    assert!(off <= 4, "{what}: a channel is {off} off the same effect on a path");
                }
            }
        }
    }
}

#[test]
fn separated_type_row_effects_keep_their_symbol_placement() {
    let _fonts = fonts_steady();
    let draw = |instance: bool, clipped: bool| {
        let mut d = Document::new(200.0, 200.0);
        let gold = Color::cmyk(0.0, 0.6, 1.0, 0.0);
        d.swatches.push(vectorcraft_color::Swatch { name: "Gold".into(), paint: Paint::solid(gold), global: true, spot: true });
        let paint = Paint::Solid { color: gold, swatch: Some("Gold".into()), tint: 1.0 };
        let mut stroke = StrokeLayer::new(paint, 6.0);
        stroke.effects.push(fx("blur.gaussian", json!({"radius": 2})));
        let mut n = type_with(&mut d, TextKind::Point, Some(AppearanceItem::Stroke(stroke)), false);
        if clipped {
            n.set_clipping_path(true);
            n = Node::new(d.alloc_id(), NodeKind::Group { clip: true, children: vec![Arc::new(n)] });
        }
        let xf = Affine::translate((95.0, 65.0)) * Affine::scale(0.75);
        if instance {
            d.symbols.push(Symbol { dynamic: false, name: "Type".into(), art: Arc::new(n) });
            n = Node::new(d.alloc_id(), NodeKind::SymbolInstance { symbol: "Type".into(), xf });
        } else {
            n.transform(xf, false);
        }
        d.insert(d.default_layer(), 0, n).unwrap();
        let proof = proof::ProofSetup { separations: Some(vec!["Gold".into()]), ..Default::default() };
        let opts = RenderOptions { proof: Some(proof), color_single_plate: true, background: Some([255; 4]), ..Default::default() };
        Renderer::new().render(&d, 200, 200, Affine::IDENTITY, &opts)
    };
    for clipped in [false, true] {
        let (placed, instance) = with_fonts_unchanged(|| (draw(false, clipped), draw(true, clipped)));
        let gold = |img: &Rendered| img.pixels.as_chunks::<4>().0.iter().filter(|p| p[0] > p[2].saturating_add(30)).count();
        assert!(gold(&placed) > 50, "the placed stroke prints on Gold");
        assert!(worst(&placed, &instance) <= 4, "the symbol prints the same stroke in the same place");
    }
}

/// The shadow of a thin stroke lies over the characters when the stroke is over them. The characters
/// cover the part inside them when it is under them. The view is four times the size.
#[test]
fn a_shadow_on_types_own_stroke_keeps_its_place_in_the_stack() {
    let _fonts = fonts_steady();
    let blue_pixels = |below: bool| {
        let mut d = Document::new(200.0, 200.0);
        let mut stroke = StrokeLayer::new(solid(1.0, 0.0, 0.0), 1.0);
        stroke.effects = vec![shadow(1.7, 0.0)];
        let n = type_with(&mut d, TextKind::Point, Some(AppearanceItem::Stroke(stroke)), below);
        blue(&draw(d, n, Affine::translate((-150.0, -200.0)) * Affine::scale(4.0)))
    };
    let (over, under) = with_fonts_unchanged(|| (blue_pixels(false), blue_pixels(true)));
    assert!(under > 50, "the shadow is drawn outside the characters over it: {under} blue pixels");
    assert!(over > under + 50, "the characters cover the part of the shadow inside them: {under} of {over} blue pixels");
}

#[test]
fn a_hidden_effect_and_one_on_a_hidden_fill_draw_nothing() {
    let _fonts = fonts_steady();
    let hidden_effect = red_fill(vec![Effect { visible: false, ..shadow(25.0, 35.0) }]);
    let hidden_fill = AppearanceItem::Fill(FillLayer { visible: false, effects: vec![shadow(25.0, 35.0)], ..FillLayer::new(solid(1.0, 0.0, 0.0)) });
    for (what, item, without) in [("a hidden effect", hidden_effect, Some(red_fill(vec![]))), ("a hidden fill", hidden_fill, None)] {
        let (drawn, expected) = with_fonts_unchanged(|| {
            let mut d = Document::new(200.0, 200.0);
            let n = type_with(&mut d, TextKind::Point, Some(item.clone()), false);
            assert!(!fx::has_object_fx(&n), "{what} leaves the type drawn by its glyphs");
            let plain = type_with(&mut d, TextKind::Point, without.clone(), false);
            (draw(d.clone(), n, Affine::IDENTITY), draw(d, plain, Affine::IDENTITY))
        });
        assert_eq!((worst(&drawn, &expected), blue(&drawn)), (0, 0), "{what}");
    }
}

#[test]
fn the_object_shadow_pass_omits_plain_paint_below_the_characters() {
    let _fonts = fonts_steady();
    let img = with_fonts_unchanged(|| {
        let mut d = Document::new(200.0, 200.0);
        let mut n = type_with(&mut d, TextKind::Point, Some(red_fill(vec![])), true);
        n.appearance.items.push(red_stroke(vec![shadow(20.0, 0.0)]));
        n.appearance.effects.push(shadow(0.0, 80.0));
        d.insert(d.default_layer(), 0, n).unwrap();
        let opts = RenderOptions { shadows_only: true, background: Some([255; 4]), ..Default::default() };
        Renderer::new().render(&d, 200, 200, Affine::IDENTITY, &opts)
    });
    assert!(blue(&img) > 100, "the object's shadow paints");
    let red = img.pixels.as_chunks::<4>().0.iter().filter(|p| p[0] > p[1].saturating_add(80) && p[0] > p[2].saturating_add(80)).count();
    assert_eq!(red, 0, "ordinary paint is absent from the shadow pass");
}

/// A stroke of no weight that draws through a Rasterize on white is the lowest row of type: the shadow
/// pass draws its shadow, and not that of the fill over it.
#[test]
fn the_shadow_pass_draws_the_shadow_of_a_lowest_stroke_of_no_weight() {
    let _fonts = fonts_steady();
    let shadows = |fill_over: bool| {
        let mut d = Document::new(200.0, 200.0);
        let mut stroke = weightless_stroke("white");
        stroke.effects_mut().push(shadow(20.0, 0.0));
        let mut n = type_with(&mut d, TextKind::Point, Some(stroke), true);
        if fill_over {
            n.appearance.items.push(red_fill(vec![shadow(0.0, 80.0)]));
            n.appearance.set_contents_at(2);
        }
        d.insert(d.default_layer(), 0, n).unwrap();
        let opts = RenderOptions { shadows_only: true, background: Some([0, 0, 0, 255]), ..Default::default() };
        Renderer::new().render(&d, 200, 200, Affine::IDENTITY, &opts)
    };
    let (alone, under_fill) = with_fonts_unchanged(|| (shadows(false), shadows(true)));
    assert!(blue(&alone) > 100, "the stroke's shadow paints: {} pixels", blue(&alone));
    assert_eq!(white(&alone), 0, "its white image does not");
    assert_eq!(worst(&under_fill, &alone), 0, "the fill over it adds no shadow");
}

/// Shadows alone hold that of a stroke of no weight below the characters whose Rasterize on white
/// draws, and not those of the fills over it. A clear Rasterize draws nothing to cast one, so the
/// shadow of the fill over it is the lowest.
#[test]
fn the_object_shadow_pass_holds_the_shadow_of_a_white_image_on_a_stroke_of_no_weight() {
    let _fonts = fonts_steady();
    // The blue pixels that the shadow of the stroke, at the right, and that of the fill, below, leave.
    let shadows = |background: &str, fill: Vec<Effect>| {
        let mut d = Document::new(200.0, 200.0);
        let mut row = weightless_stroke(background);
        row.effects_mut().push(shadow(20.0, 0.0));
        let mut n = type_with(&mut d, TextKind::Point, Some(row), true);
        n.appearance.items.push(red_fill(fill));
        n.appearance.set_contents_at(2);
        d.insert(d.default_layer(), 0, n).unwrap();
        let opts = RenderOptions { shadows_only: true, background: Some([255; 4]), ..Default::default() };
        let img = Renderer::new().render(&d, 200, 200, Affine::IDENTITY, &opts);
        let (over, under) = img.pixels.split_at(img.pixels.len() / 2);
        [over, under].map(|half| half.as_chunks::<4>().0.iter().filter(|p| p[2] > p[0].saturating_add(80) && p[2] > p[1].saturating_add(80)).count())
    };
    let [plain, white, clear] = with_fonts_unchanged(|| {
        [shadows("white", vec![]), shadows("white", vec![shadow(0.0, 80.0)]), shadows("transparent", vec![shadow(0.0, 80.0)])]
    });
    assert!(plain[0] > 100, "the shadow of the white image paints: {plain:?}");
    assert_eq!(white, plain, "the shadow of the fill over it is left out");
    assert!(clear[0] == 0 && clear[1] > 100, "the shadow of the fill alone: {clear:?}");
}

/// The view holds the shadow and leaves the characters past its left edge.
#[test]
fn a_shadow_on_types_own_fill_is_drawn_when_only_it_is_in_view() {
    let _fonts = fonts_steady();
    let mut d = Document::new(400.0, 200.0);
    let n = type_with(&mut d, TextKind::Point, Some(red_fill(vec![shadow(200.0, 0.0)])), false);
    let img = with_fonts_unchanged(|| draw(d.clone(), n.clone(), Affine::translate((-200.0, 0.0))));
    assert!(blue(&img) > 100, "{} blue pixels", blue(&img));
}

/// How many pixels Highlight Substituted Fonts tints in type in a missing font whose characters have
/// no fill, with a red stroke of its own above them or a red fill of its own `below` them.
fn highlighted(effects: Vec<Effect>, below: bool) -> usize {
    let mut d = Document::new(200.0, 200.0);
    let style = CharStyle { size: 60.0, font_family: "No Such Family".into(), fill: Paint::None, ..Default::default() };
    let mut n = Node::new(d.alloc_id(), NodeKind::Text(Box::new(TextObject::point(Point::new(10.0, 60.0), "HI", style))));
    n.appearance.items.push(if below {
        red_fill(effects)
    } else {
        let mut stroke = StrokeLayer::new(solid(1.0, 0.0, 0.0), 1.0);
        stroke.effects = effects;
        AppearanceItem::Stroke(stroke)
    });
    n.appearance.set_contents_at(usize::from(below));
    let l = d.layers[0].id;
    d.insert(Some(l), 0, n).unwrap();
    let on = RenderOptions { background: Some([255, 255, 255, 255]), highlight_substitutions: true, ..Default::default() };
    let off = RenderOptions { highlight_substituted_fonts: false, ..on.clone() };
    let [on, off] = [&on, &off].map(|opts| Renderer::new().render(&d, 200, 200, Affine::IDENTITY, opts));
    on.pixels.as_chunks::<4>().0.iter().zip(off.pixels.as_chunks::<4>().0).filter(|(a, b)| a[1].abs_diff(b[1]) > 30).count()
}

/// Highlight Substituted Fonts tints type with a shadow on its own fill or stroke as it does without
/// the shadow: over a fill below the characters, and under a stroke above them.
#[test]
fn a_substituted_font_stays_highlighted_with_a_shadow_on_types_own_fill_or_stroke() {
    let _fonts = fonts_steady();
    for below in [false, true] {
        let (with, without) = with_fonts_unchanged(|| (highlighted(vec![shadow(0.0, 80.0)], below), highlighted(vec![], below)));
        assert!(without > 100, "below the characters {below}: live type shows its highlight on {without} pixels");
        assert!(with.abs_diff(without) < 30, "below the characters {below}: {with} pixels with the shadow, {without} without");
    }
}

/// Outline view leaves out the effects on type's own fills and draws the type as it does without
/// them, the hairline of an area type's frame and of a type path included.
#[test]
fn outline_view_draws_type_with_a_shadow_on_its_own_fill_as_live_type() {
    let _fonts = fonts_steady();
    let opts = RenderOptions { outline: true, background: Some([255, 255, 255, 255]), ..Default::default() };
    for (what, kind) in kinds() {
        let outline = |effects: Vec<Effect>, object: Vec<Effect>| {
            let mut d = Document::new(200.0, 200.0);
            let mut n = type_with(&mut d, kind.clone(), Some(red_fill(effects)), false);
            n.appearance.effects = object;
            let l = d.layers[0].id;
            d.insert(Some(l), 0, n).unwrap();
            Renderer::new().render(&d, 200, 200, Affine::IDENTITY, &opts)
        };
        let own = || vec![shadow(25.0, 35.0)];
        let (with, both, without) = with_fonts_unchanged(|| (outline(own(), vec![]), outline(own(), own()), outline(vec![], vec![])));
        assert!(without.pixels.as_chunks::<4>().0.iter().any(|p| p[0] < 100), "{what} is drawn");
        assert_eq!(worst(&with, &without), 0, "{what}");
        assert_eq!(worst(&both, &without), 0, "{what} with a shadow of its own as well");
    }
}

/// Preview draws the facets of a Vector Bevel on type with a shadow on its own fill outside the
/// letters, and the shadow pass cannot draw that shadow from the facets. Outline view leaves out the
/// bevel, as it does every effect, and draws the live type.
#[test]
fn a_vector_bevel_on_type_with_a_shadow_on_its_own_fill_draws_its_facets() {
    let _fonts = fonts_steady();
    let bevel = || fx(effects::VECTOR_BEVEL, json!({"direction": "outside", "join": "round", "size": 6}));
    let drawn = |object: Vec<Effect>| {
        let mut d = Document::new(200.0, 200.0);
        let mut n = type_with(&mut d, TextKind::Point, Some(red_fill(vec![shadow(25.0, 35.0)])), true);
        n.appearance.effects = object;
        let rows = (crate::fx::draws_type_rows(&n), casts_alone(&n, 1));
        d.insert(d.default_layer(), 0, n).unwrap();
        let view = |outline: bool| {
            let opts = RenderOptions { outline, background: Some([255, 255, 255, 255]), ..Default::default() };
            Renderer::new().render(&d, 200, 200, Affine::IDENTITY, &opts)
        };
        (rows, view(false), view(true))
    };
    let (plain, beveled) = with_fonts_unchanged(|| (drawn(vec![]), drawn(vec![bevel()])));
    assert_eq!((plain.0, beveled.0), ((true, true), (false, false)));
    // The rows of pixels above the baseline: the letters and the facets around them without the shadow.
    let painted = |img: &Rendered| img.pixels[..80 * 200 * 4].as_chunks::<4>().0.iter().filter(|p| p[..3].iter().any(|c| *c < 200)).count();
    let (letters, facets) = (painted(&plain.1), painted(&beveled.1));
    assert!(letters > 100, "the letters cover {letters} pixels");
    assert!(facets > letters + 300, "the facets lie outside the letters: {facets} pixels with them, {letters} without");
    assert!(plain.2.pixels.as_chunks::<4>().0.iter().any(|p| p[0] < 100), "Outline view draws the letters");
    assert_eq!(worst(&beveled.2, &plain.2), 0, "Outline view draws the live type");
}

/// Type that holds an inline graphic leaves out the geometry effects on its own fills, beside a
/// shadow too, as exports do.
#[test]
fn an_offset_path_beside_a_shadow_on_a_fill_of_type_with_an_inline_graphic_is_left_out() {
    let _fonts = fonts_steady();
    let made = |effects: Vec<Effect>| {
        let mut d = Document::new(200.0, 200.0);
        let black = Appearance::basic(solid(0.0, 0.0, 0.0), Paint::None, 0.0);
        let art = Node::path(d.alloc_id(), shapes::rectangle(Rect::new(0.0, 0.0, 6.0, 6.0)), black);
        d.symbols.push(Symbol { dynamic: false, name: "Dot".into(), art: Arc::new(art) });
        let mut n = type_with(&mut d, TextKind::Point, Some(red_fill(effects)), false);
        if let NodeKind::Text(t) = &mut n.kind {
            let style = t.runs[0].style.clone();
            t.runs.push(TextRun::inline(InlineArt::new("Dot"), style));
        }
        let l = d.layers[0].id;
        d.insert(Some(l), 0, n).unwrap();
        d.resolve_inline_art();
        let opts = RenderOptions { background: Some([255, 255, 255, 255]), ..Default::default() };
        Renderer::new().render(&d, 200, 200, Affine::IDENTITY, &opts)
    };
    let offset = fx("path.offsetPath", json!({"offset": 8}));
    let (with, without) = with_fonts_unchanged(|| (made(vec![offset.clone(), shadow(25.0, 35.0)]), made(vec![shadow(25.0, 35.0)])));
    assert!(blue(&without) > 50, "the shadow is drawn");
    assert_eq!(worst(&with, &without), 0);
}

/// On type that holds an inline graphic, a Transform listed after a shadow on a fill is not drawn, so
/// the shadow keeps its length: in the picture, in the box, in the box Use Preview Bounds gives, and
/// in the image of a Rasterize effect.
#[test]
fn a_transform_after_a_shadow_on_a_fill_of_type_with_an_inline_graphic_does_not_shorten_the_shadow() {
    let _fonts = fonts_steady();
    let made = |fill: Vec<Effect>, own: Vec<Effect>| {
        let mut d = Document::new(200.0, 200.0);
        let black = Appearance::basic(solid(0.0, 0.0, 0.0), Paint::None, 0.0);
        let art = Node::path(d.alloc_id(), shapes::rectangle(Rect::new(0.0, 0.0, 6.0, 6.0)), black);
        d.symbols.push(Symbol { dynamic: false, name: "Dot".into(), art: Arc::new(art) });
        let mut n = type_with(&mut d, TextKind::Point, Some(red_fill(fill)), false);
        n.appearance.effects = own;
        if let NodeKind::Text(t) = &mut n.kind {
            let style = t.runs[0].style.clone();
            t.runs.push(TextRun::inline(InlineArt::new("Dot"), style));
        }
        let (l, id) = (d.layers[0].id, n.id);
        d.insert(Some(l), 0, n).unwrap();
        d.resolve_inline_art();
        let opts = RenderOptions { background: Some([255, 255, 255, 255]), ..Default::default() };
        let drawn = crate::fx::drawn_bounds(&d.symbol_boxes(), d.node(id).unwrap()).unwrap();
        let bounds = [drawn, effects::preview::bounds_of(&d, &[id], true).unwrap()];
        (Renderer::new().render(&d, 200, 200, Affine::IDENTITY, &opts), bounds)
    };
    let small = fx("distort.transform", json!({"scaleH": 1, "scaleV": 1}));
    let image = |background: &str| fx("rasterize", json!({"useDocumentResolution": false, "resolution": 72, "background": background}));
    for own in [vec![], vec![image("transparent")], vec![image("white")]] {
        let ((with, held), (without, whole)) =
            with_fonts_unchanged(|| (made(vec![shadow(0.0, 90.0), small.clone()], own.clone()), made(vec![shadow(0.0, 90.0)], own.clone())));
        assert!(blue(&without) > 50, "the shadow is drawn");
        let [drawn, preview] = whole;
        assert!(drawn.y1 > 150.0, "the drawn box holds the shadow: {drawn:?}");
        assert!(preview.y1 > 150.0, "the preview bounds hold the shadow: {preview:?}");
        assert_eq!(held, whole);
        assert_eq!(worst(&with, &without), 0);
    }
}

/// The pixels that a blur, a Feather or a Rasterize effect makes of a Multiply fill or stroke
/// multiply with the art under it, as an object with that blend mode does. A shadow of it keeps its
/// own mode.
#[test]
fn a_fill_made_into_pixels_keeps_its_blend_mode() {
    let blur = || fx("blur.gaussian", json!({"radius": 4}));
    let stacks = [
        vec![blur()],
        vec![fx("stylize.feather", json!({"radius": 4}))],
        vec![fx("rasterize", json!({"useDocumentResolution": false, "resolution": 72}))],
        vec![fx("rasterize", json!({"useDocumentResolution": false, "resolution": 72})), blur()],
    ];
    for effects in stacks {
        let drawn = red_over_green(true, effects.clone(), vec![]);
        assert_near(drawn.pixel(100, 100), [0, 0, 0, 255], &format!("{effects:?}: red multiplies with green"));
        assert!(worst(&drawn, &red_over_green(false, effects.clone(), vec![])) <= 2, "{effects:?}: as an object that multiplies");
    }
    let shadowed = red_over_green(true, vec![blur(), shadow(75.0, 0.0)], vec![]);
    assert_near(shadowed.pixel(100, 100), [0, 0, 0, 255], "red multiplies with green");
    assert_near(shadowed.pixel(180, 100), [0, 0, 255, 255], "the Normal shadow covers the green");
}

/// A red square with the effects `own`, whose fill has the effects `on_fill`, over green. The fill has
/// the Multiply blend mode when `blend_row`, else the square does.
fn red_over_green(blend_row: bool, on_fill: Vec<Effect>, own: Vec<Effect>) -> Rendered {
    let mut d = Document::new(200.0, 200.0);
    let rect = |d: &mut Document, r: Rect, item: AppearanceItem| {
        Node::path(d.alloc_id(), shapes::rectangle(r), Appearance { items: vec![item], ..Default::default() })
    };
    let green = AppearanceItem::Fill(FillLayer::new(solid(0.0, 1.0, 0.0)));
    let under = rect(&mut d, Rect::new(0.0, 0.0, 200.0, 200.0), green);
    let mut over = rect(&mut d, Rect::new(50.0, 50.0, 150.0, 150.0), red_fill(on_fill));
    over.appearance.effects = own;
    let multiply = vectorcraft_color::BlendMode::Multiply;
    if blend_row {
        let AppearanceItem::Fill(fill) = &mut over.appearance.items[0] else { panic!("a fill") };
        fill.blend = multiply;
    } else {
        over.blend = multiply;
    }
    let art = Node::group(d.alloc_id(), vec![Arc::new(under), Arc::new(over)]);
    draw(d, art, Affine::IDENTITY)
}

/// `pixel` is `want`, but for the rounding of the pixels an effect makes.
fn assert_near(pixel: [u8; 4], want: [u8; 4], what: &str) {
    let off = pixel.iter().zip(want).map(|(a, b)| a.abs_diff(b)).max();
    assert!(off.is_some_and(|off| off <= 2), "{what}: {pixel:?}, not {want:?}");
}

/// The image that a Rasterize effect makes of a Multiply fill multiplies with the art under it where a
/// Transform effect of the fill or of the object moves it. The shadow of the fill keeps its own mode,
/// listed before or after that Transform effect.
#[test]
fn a_moved_rasterize_image_keeps_the_blend_mode_of_its_fill() {
    let raster = || fx("rasterize", json!({"useDocumentResolution": false, "resolution": 72}));
    let moved = || fx("distort.transform", json!({"moveH": 10}));
    let blur = || fx("blur.gaussian", json!({"radius": 4}));
    for (on_fill, own) in [
        (vec![raster(), moved()], vec![]),
        (vec![raster()], vec![moved()]),
        (vec![raster(), moved(), blur()], vec![]),
        (vec![raster(), moved(), raster(), moved()], vec![]),
    ] {
        let drawn = red_over_green(true, on_fill.clone(), own.clone());
        let what = format!("{on_fill:?}, {own:?}");
        assert_near(drawn.pixel(100, 100), [0, 0, 0, 255], &what);
        assert_near(drawn.pixel(30, 100), [0, 255, 0, 255], &what);
        assert!(worst(&drawn, &red_over_green(false, on_fill, own)) <= 2, "{what}: as an object that multiplies");
    }
    let cast = || shadow(75.0, 0.0);
    let strokes_only = || fx("distort.transform", json!({"objects": false, "strokes": true, "scaleH": 200, "scaleV": 200}));
    for (on_fill, own) in [
        (vec![raster(), cast(), moved()], vec![]),
        (vec![raster(), moved(), cast()], vec![]),
        (vec![raster(), cast()], vec![moved()]),
        (vec![raster(), moved(), blur(), cast(), strokes_only()], vec![]),
    ] {
        let what = format!("{on_fill:?}, {own:?}");
        let drawn = red_over_green(true, on_fill, own);
        assert_near(drawn.pixel(100, 100), [0, 0, 0, 255], &format!("{what}: red multiplies with green"));
        assert_near(drawn.pixel(190, 100), [0, 0, 255, 255], &format!("{what}: the Normal shadow covers the green"));
    }
    // A blur after the Transform effect makes one image of the shadow and the fill.
    for on_fill in [vec![raster(), cast(), moved(), blur()], vec![raster(), moved(), cast(), strokes_only(), blur()]] {
        let what = format!("{on_fill:?}");
        let drawn = red_over_green(true, on_fill.clone(), vec![]);
        assert_near(drawn.pixel(100, 100), [0, 0, 0, 255], &format!("{what}: red multiplies with green under the blur"));
        assert!(worst(&drawn, &red_over_green(false, on_fill, vec![])) <= 2, "{what}: the blurred image multiplies as one object");
    }
}

/// The area of a compound shape takes no effect from the fills of the type in it.
#[test]
fn a_compound_shape_of_type_takes_no_shadow_from_the_types_own_fill() {
    let _fonts = fonts_steady();
    let shape = |effects: Vec<Effect>| {
        let mut d = Document::new(200.0, 200.0);
        let n = type_with(&mut d, TextKind::Point, Some(red_fill(effects)), false);
        let mut g = Node::group(d.alloc_id(), vec![Arc::new(n)]);
        g.extras_mut().compound_shape = true;
        g.appearance.items = vec![red_fill(vec![])];
        draw(d, g, Affine::IDENTITY)
    };
    let (with, without) = with_fonts_unchanged(|| (shape(vec![shadow(25.0, 35.0)]), shape(vec![])));
    assert_eq!((worst(&with, &without), blue(&with)), (0, 0));
}
