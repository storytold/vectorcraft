//! The bounds of the art an export draws measure type by its letters and their strokes: each box is
//! compared with the pixels the renderer paints. Culling keeps the larger layout box.

use std::sync::Arc;

use craft_geom::{Affine, Point, Rect, shapes};
use vectorcraft_color::{Color, Paint};
use vectorcraft_doc::text::{InlineArt, TextRun};
use vectorcraft_doc::{Appearance, AppearanceItem, CharStyle, Document, Effect, FillLayer, LineJoin, Node, NodeKind, Symbol, TextKind, TextObject};

use super::{Renderer, art_bounds, art_bounds_on};
use crate::tests_fontchange::{fonts_steady, with_fonts_unchanged};

const PAGE: Rect = Rect::new(0.0, 0.0, 400.0, 300.0);
const SCALE: f64 = 4.0;

/// 60 pt bold letters with a 10 pt black character stroke, or without one.
fn letters(stroke: Option<LineJoin>) -> CharStyle {
    let plain = CharStyle { font_style: "Bold".into(), size: 60.0, fill: Paint::solid(Color::BLACK), ..Default::default() };
    match stroke {
        Some(stroke_join) => CharStyle { stroke: Paint::solid(Color::BLACK), stroke_width: 10.0, stroke_join, ..plain },
        None => plain,
    }
}

fn type_at(d: &mut Document, x: f64, text: &str, style: CharStyle) -> Node {
    Node::new(d.alloc_id(), NodeKind::Text(Box::new(TextObject::point(Point::new(x, 150.0), text, style))))
}

fn black_rect(d: &mut Document, r: Rect) -> Node {
    Node::path(d.alloc_id(), shapes::rectangle(r), Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0))
}

fn page() -> Document {
    Document::new(PAGE.width(), PAGE.height())
}

/// `d` with `n` on its first layer.
fn holding(mut d: Document, n: Node) -> Document {
    let l = d.layers[0].id;
    d.insert(Some(l), 0, n).unwrap();
    d
}

/// The box of the pixels of the page that `d` paints.
fn painted(d: &Document) -> Rect {
    let img = Renderer::new().render_region(d, PAGE, SCALE, false);
    (0..img.height)
        .flat_map(|y| (0..img.width).map(move |x| (x, y)))
        .filter(|&(x, y)| img.pixel(x, y)[3] > 0)
        .map(|(x, y)| Rect::new(f64::from(x), f64::from(y), f64::from(x + 1), f64::from(y + 1)))
        .reduce(|a, b| a.union(b))
        .map(|b| Rect::new(b.x0 / SCALE, b.y0 / SCALE, b.x1 / SCALE, b.y1 / SCALE))
        .expect("the art paints")
}

/// The bounds of `d`'s art end where its paint does, to within the size of two pixels.
#[track_caller]
fn ends_with_the_paint(d: &Document, what: &str) {
    let (b, ink) = with_fonts_unchanged(|| (art_bounds(d).unwrap(), painted(d)));
    let near = |a: f64, b: f64| (a - b).abs() <= 2.0 / SCALE;
    assert!(near(b.x0, ink.x0) && near(b.y0, ink.y0) && near(b.x1, ink.x1) && near(b.y1, ink.y1), "{what}: {b:?}, painted {ink:?}");
}

#[test]
fn stroked_type_is_measured_by_the_joins_its_strokes_draw() {
    let _fonts = fonts_steady();
    for stroke in [None, Some(LineJoin::Miter), Some(LineJoin::Round), Some(LineJoin::Bevel)] {
        // The corners of A, V, M and W are sharp enough for long miters.
        for text in ["HOME", "AVMW"] {
            let mut d = page();
            let n = type_at(&mut d, 60.0, text, letters(stroke));
            ends_with_the_paint(&holding(d, n), &format!("{text} with {stroke:?} joins"));
        }
    }
}

#[test]
fn turned_and_stretched_type_is_measured_by_its_letters() {
    let _fonts = fonts_steady();
    let mut d = page();
    let mut n = type_at(&mut d, 0.0, "HOME", letters(Some(LineJoin::Miter)));
    if let NodeKind::Text(t) = &mut n.kind {
        t.xf = Affine::translate((80.0, 120.0)) * Affine::rotate(0.4) * Affine::scale_non_uniform(1.2, 0.7);
    }
    ends_with_the_paint(&holding(d, n), "turned and stretched");
}

#[test]
fn type_in_symbols_blends_and_clips_is_measured_by_its_letters() {
    let _fonts = fonts_steady();
    let style = letters(Some(LineJoin::Miter));

    let mut d = page();
    let art = type_at(&mut d, 0.0, "HOME", style.clone());
    d.symbols.push(Symbol { dynamic: false, name: "Sign".into(), art: Arc::new(art) });
    let placed = NodeKind::SymbolInstance { symbol: "Sign".into(), xf: Affine::translate((60.0, 40.0)) * Affine::scale(0.8) };
    let mut n = Node::new(d.alloc_id(), placed);
    ends_with_the_paint(&holding(d.clone(), n.clone()), "a symbol instance");
    n.appearance.effects.push(Effect { id: "distort.transform".into(), params: serde_json::json!({"scaleH": 80}), visible: true });
    ends_with_the_paint(&holding(d, n), "a symbol instance with a geometry effect");

    let mut d = page();
    let keys = [60.0, 260.0].map(|x| Arc::new(type_at(&mut d, x, "HO", style.clone())));
    let n = Node::new(d.alloc_id(), NodeKind::Blend { children: keys.to_vec(), spec: Default::default() });
    ends_with_the_paint(&holding(d, n), "a blend");

    let mut d = page();
    let words = [("HO", 60.0), ("ME", 110.0)].map(|(text, x)| Arc::new(type_at(&mut d, x, text, style.clone())));
    let n = Node::new(d.alloc_id(), NodeKind::Intertwine { children: words.to_vec() });
    ends_with_the_paint(&holding(d, n), "an Intertwine group");

    // The letters clip a rectangle that covers the page, and their stroke paints outside the clip.
    let mut d = page();
    let clip = type_at(&mut d, 60.0, "HOME", style);
    let under = black_rect(&mut d, PAGE);
    let n = Node::new(d.alloc_id(), NodeKind::Group { children: vec![Arc::new(clip), Arc::new(under)], clip: true });
    ends_with_the_paint(&holding(d, n), "a clip group");
}

/// A lowered underline reaches past the type's box on one side, and an instance that turns or mirrors
/// it is measured by the bar where it is drawn, without room on the other sides.
#[test]
fn a_lowered_underline_in_a_turned_or_mirrored_instance_is_measured_where_it_is_drawn() {
    let _fonts = fonts_steady();
    let mirrored = Affine::translate((400.0, 0.0)) * Affine::scale_non_uniform(-1.0, 1.0);
    let quarter = Affine::translate((320.0, 0.0)) * Affine::rotate(std::f64::consts::FRAC_PI_2);
    for (what, xf) in [("in place", Affine::IDENTITY), ("mirrored", mirrored), ("turned a quarter", quarter)] {
        let mut d = page();
        let art = type_at(&mut d, 60.0, "HOME", CharStyle { underline: true, baseline_shift: -80.0, ..letters(None) });
        d.symbols.push(Symbol { dynamic: false, name: "Sign".into(), art: Arc::new(art) });
        let n = Node::new(d.alloc_id(), NodeKind::SymbolInstance { symbol: "Sign".into(), xf });
        ends_with_the_paint(&holding(d, n), what);
    }
}

/// Only type under a visible Rasterize effect keeps its layout box.
#[test]
fn rasterize_on_other_art_or_a_hidden_fill_leaves_type_measured_by_its_letters() {
    let _fonts = fonts_steady();
    let rasterize = || Effect { id: "rasterize".into(), params: serde_json::json!({"background": "white"}), visible: true };

    let mut d = page();
    let mut n = type_at(&mut d, 60.0, "HOME", letters(Some(LineJoin::Miter)));
    let mut hidden = FillLayer::new(Paint::solid(Color::BLACK));
    hidden.visible = false;
    hidden.effects.push(rasterize());
    n.appearance.items.push(AppearanceItem::Fill(hidden));
    ends_with_the_paint(&holding(d, n), "type with a hidden rasterized fill");

    // The rasterized square is behind the letters, inside their box.
    let mut d = page();
    let mut square = black_rect(&mut d, Rect::new(90.0, 125.0, 100.0, 135.0));
    square.appearance.effects.push(rasterize());
    let text = type_at(&mut d, 60.0, "HOME", letters(Some(LineJoin::Miter)));
    let art = Node::group(d.alloc_id(), vec![Arc::new(square), Arc::new(text)]);
    d.symbols.push(Symbol { dynamic: false, name: "Sign".into(), art: Arc::new(art) });
    let n = Node::new(d.alloc_id(), NodeKind::SymbolInstance { symbol: "Sign".into(), xf: Affine::IDENTITY });
    ends_with_the_paint(&holding(d, n), "a symbol that holds type and a rasterized square");

    // Small rasterized type is behind the letters, and its image is inside their box.
    let mut d = page();
    let mut small = type_at(&mut d, 90.0, "o", CharStyle { size: 8.0, ..letters(None) });
    if let NodeKind::Text(t) = &mut small.kind {
        t.xf = Affine::translate((90.0, 135.0));
    }
    small.appearance.effects.push(rasterize());
    let text = type_at(&mut d, 60.0, "HOME", letters(Some(LineJoin::Miter)));
    let art = Node::group(d.alloc_id(), vec![Arc::new(small), Arc::new(text)]);
    d.symbols.push(Symbol { dynamic: false, name: "Sign".into(), art: Arc::new(art) });
    let n = Node::new(d.alloc_id(), NodeKind::SymbolInstance { symbol: "Sign".into(), xf: Affine::IDENTITY });
    ends_with_the_paint(&holding(d, n), "a symbol that holds type and rasterized type");
}

#[test]
fn a_shadow_on_type_reaches_past_its_letters() {
    let _fonts = fonts_steady();
    let mut d = page();
    let mut n = type_at(&mut d, 60.0, "HOME", letters(Some(LineJoin::Miter)));
    let plain = holding(d.clone(), n.clone());
    n.appearance.effects.push(Effect { id: "stylize.dropShadow".into(), params: serde_json::json!({"x": 8, "y": 0, "blur": 0}), visible: true });
    let d = holding(d, n);
    let (plain, b, ink) = with_fonts_unchanged(|| (art_bounds(&plain).unwrap(), art_bounds(&d).unwrap(), painted(&d)));
    assert!(b.x0 <= plain.x0 && b.x1 >= plain.x1 + 8.0, "the shadow 8 pt right of {plain:?}: {b:?}");
    let pixel = 1.0 / SCALE;
    assert!(b.inflate(pixel, pixel).contains_rect(ink), "{b:?} holds the paint {ink:?}");
    let loose = crate::effect_bounds(&d.symbol_boxes(), &d.layers[0]).unwrap();
    assert!(b.height() < loose.height(), "without the room for the longest miters: {b:?}, {loose:?}");
}

/// The shadow of a brushed line falls from its brush art, which is three times as wide as its stroke.
#[test]
fn the_shadow_of_a_brushed_path_beside_type_reaches_past_its_brush_art() {
    let _fonts = fonts_steady();
    let mut d = page();
    let word = type_at(&mut d, 60.0, "HOME", letters(None));
    let mut look = Appearance::basic(Paint::None, Paint::solid(Color::BLACK), 10.0);
    look.stroke_mut().unwrap().brush = Some("3 pt. Round".into());
    look.effects.push(Effect { id: "stylize.dropShadow".into(), params: serde_json::json!({"x": 0, "y": 20, "blur": 0}), visible: true });
    let line = Node::path(d.alloc_id(), shapes::line(Point::new(100.0, 230.0), Point::new(200.0, 230.0)), look);
    let n = Node::new(d.alloc_id(), NodeKind::Intertwine { children: vec![Arc::new(word), Arc::new(line)] });
    let d = holding(d, n);
    let (b, ink) = with_fonts_unchanged(|| (art_bounds(&d).unwrap(), painted(&d)));
    let pixel = 1.0 / SCALE;
    assert!(b.inflate(pixel, pixel).contains_rect(ink), "{b:?} holds the shadow of the brush art: {ink:?}");
}

/// A placed file's art is scaled from its frame to the size stored when it was placed, so the frame
/// keeps measuring type by its layout box.
#[test]
fn the_frame_of_a_placed_file_measures_type_by_its_layout_box() {
    let _fonts = fonts_steady();
    let mut d = page();
    let n = type_at(&mut d, 60.0, "HOME", letters(Some(LineJoin::Miter)));
    let group = Node::group(d.alloc_id(), vec![Arc::new(n)]);
    let symbols = d.symbol_boxes();
    let (frame, layout, letters) = with_fonts_unchanged(|| {
        (super::drawn_layout_bounds(&symbols, &group), crate::effect_bounds(&symbols, &group), super::drawn_bounds(&symbols, &group))
    });
    assert_eq!(frame, layout);
    assert!(frame.unwrap().height() > letters.unwrap().height(), "{frame:?} is taller than the letters: {letters:?}");
}

#[test]
fn blank_type_adds_nothing_to_the_arts_bounds() {
    let _fonts = fonts_steady();
    let mut d = page();
    let blank = type_at(&mut d, 200.0, "   ", letters(Some(LineJoin::Miter)));
    let square = black_rect(&mut d, Rect::new(10.0, 10.0, 20.0, 20.0));
    assert_eq!(art_bounds(&holding(d.clone(), blank.clone())), None, "blank type alone draws nothing");
    let mut widened = blank.clone();
    widened.appearance.effects.push(Effect { id: "distort.transform".into(), params: serde_json::json!({"scaleH": 200}), visible: true });
    assert_eq!(art_bounds(&holding(d.clone(), widened)), None, "nor does it with a geometry effect");
    let alone = art_bounds(&holding(d.clone(), square.clone()));
    assert!(alone.is_some());
    assert_eq!(art_bounds(&holding(holding(d, square), blank)), alone);
}

/// The source art of a Shaper group paints nothing, so a selection's crop ends at its shown art.
#[test]
fn the_source_of_a_shaper_group_that_shows_type_adds_nothing() {
    let _fonts = fonts_steady();
    let mut d = page();
    let source = Node::path(d.alloc_id(), shapes::rectangle(Rect::new(5.0, 5.0, 395.0, 295.0)), Appearance::basic(Paint::None, Paint::None, 0.0));
    let shown = type_at(&mut d, 60.0, "HOME", letters(Some(LineJoin::Miter)));
    let mut shaper = Node::group(d.alloc_id(), vec![Arc::new(source), Arc::new(shown.clone())]);
    shaper.extras_mut().shaper = Some(Box::default());
    let symbols = d.symbol_boxes();
    let crop = with_fonts_unchanged(|| crate::export_bounds(&symbols, &shaper));
    assert!(crop.is_some());
    assert_eq!(crop, crate::export_bounds(&symbols, &shown));
}

/// Rasterize makes its image over the layout box, and its white background paints all of it.
#[test]
fn rasterized_type_keeps_the_box_of_its_image() {
    let _fonts = fonts_steady();
    let mut d = page();
    let mut n = type_at(&mut d, 60.0, "HOME", letters(None));
    let letters_only = holding(d.clone(), n.clone());
    n.appearance.effects.push(Effect { id: "rasterize".into(), params: serde_json::json!({"background": "white"}), visible: true });
    let d = holding(d, n);
    let (plain, b, ink) = with_fonts_unchanged(|| (art_bounds(&letters_only).unwrap(), art_bounds(&d).unwrap(), painted(&d)));
    assert!(ink.height() > plain.height(), "the background reaches past the letters: {ink:?}, {plain:?}");
    // The image is on whole pixels of the document's raster effects resolution.
    assert!(b.inflate(1.0, 1.0).contains_rect(ink), "{b:?} holds the image {ink:?}");
}

/// Radial Blur turns or scales the paint about a place in the layout box, and an inverted Vector
/// Halftone without Clip to Art fills the layout box with dots, on type and on a group that holds it.
#[test]
fn effects_placed_by_the_layout_box_of_type_keep_their_paint() {
    let _fonts = fonts_steady();
    let cases = [
        (".", "blur.radial", serde_json::json!({"method": "spin", "amount": 50})),
        (".", "blur.radial", serde_json::json!({"method": "zoom", "amount": 50})),
        ("HOME", vectorcraft_effects::addons::halftone::HALFTONE, serde_json::json!({"invert": true, "clip": false})),
    ];
    for (text, id, params) in cases {
        for grouped in [false, true] {
            let mut d = page();
            let n = type_at(&mut d, 60.0, text, letters(None));
            let mut n = if grouped { Node::group(d.alloc_id(), vec![Arc::new(n)]) } else { n };
            let letters_only = holding(d.clone(), n.clone());
            n.appearance.effects.push(Effect { id: id.into(), params: params.clone(), visible: true });
            let d = holding(d, n);
            let (plain, b, ink) = with_fonts_unchanged(|| (art_bounds(&letters_only).unwrap(), art_bounds(&d).unwrap(), painted(&d)));
            assert!(ink.height() > plain.height(), "{id} {params}, in a group: {grouped}: it paints past the letters: {ink:?}, {plain:?}");
            assert!(b.inflate(1.0, 1.0).contains_rect(ink), "{id} {params}, in a group: {grouped}: {b:?} holds the paint {ink:?}");
        }
    }
}

/// The bounds hold the shadow on one of type's own fills, which is painted. A hidden shadow leaves
/// them at the letters.
#[test]
fn a_shadow_on_a_fill_of_type_is_painted_and_held() {
    let _fonts = fonts_steady();
    let made = |visible: bool| {
        let mut d = page();
        let mut n = type_at(&mut d, 60.0, "HOME", letters(None));
        let mut fill = FillLayer::new(Paint::solid(Color::BLACK));
        fill.effects.push(Effect { id: "stylize.dropShadow".into(), params: serde_json::json!({"x": 50, "y": 0, "blur": 0}), visible });
        n.appearance.items.push(AppearanceItem::Fill(fill));
        holding(d, n)
    };
    let (plain, d) = (made(false), made(true));
    ends_with_the_paint(&plain, "type with a hidden shadow on an added fill");
    let (letters_only, b, ink) = with_fonts_unchanged(|| (painted(&plain), art_bounds(&d).unwrap(), painted(&d)));
    assert!((ink.x1 - letters_only.x1 - 50.0).abs() <= 2.0 / SCALE, "the shadow is painted 50 pt to the right: {ink:?}, {letters_only:?}");
    assert!(b.inflate(0.5, 0.5).contains_rect(ink), "{b:?} holds the paint {ink:?}");
}

/// The image of rasterized type keeps its layout box where a symbol instance or an inline graphic
/// shows the type, also in a symbol that the inline graphic's art shows.
#[test]
fn rasterized_type_in_a_symbol_or_an_inline_graphic_keeps_the_box_of_its_image() {
    let _fonts = fonts_steady();
    let rasterize = Effect { id: "rasterize".into(), params: serde_json::json!({"background": "white"}), visible: true };
    for (what, inline, nested) in [("an instance", false, false), ("an inline graphic", true, false), ("a nested inline graphic", true, true)] {
        let build = |rasterized: bool| {
            let mut d = page();
            let mut art = type_at(&mut d, 0.0, "HOME", letters(None));
            if rasterized {
                art.appearance.effects.push(rasterize.clone());
            }
            d.symbols.push(Symbol { dynamic: false, name: "Sign".into(), art: Arc::new(art) });
            let shown = if nested {
                let inner = Node::new(d.alloc_id(), NodeKind::SymbolInstance { symbol: "Sign".into(), xf: Affine::IDENTITY });
                d.symbols.push(Symbol { dynamic: false, name: "Outer".into(), art: Arc::new(inner) });
                "Outer"
            } else {
                "Sign"
            };
            let n = if inline {
                // The graphic is three times as tall as the letter before it.
                let mut n = type_at(&mut d, 60.0, "H", CharStyle { size: 20.0, ..letters(None) });
                if let NodeKind::Text(t) = &mut n.kind {
                    let style = t.runs[0].style.clone();
                    t.runs.push(TextRun::inline(InlineArt { scale: 3.0, ..InlineArt::new(shown) }, style));
                }
                n
            } else {
                Node::new(d.alloc_id(), NodeKind::SymbolInstance { symbol: shown.into(), xf: Affine::translate((60.0, 0.0)) })
            };
            let mut d = holding(d, n);
            d.resolve_inline_art();
            d
        };
        let (letters_only, d) = (build(false), build(true));
        let (plain, b, ink) = with_fonts_unchanged(|| (art_bounds(&letters_only).unwrap(), art_bounds(&d).unwrap(), painted(&d)));
        assert!(ink.height() > plain.height() + 4.0, "{what}: the background reaches past the letters: {ink:?}, {plain:?}");
        assert!(b.inflate(1.0, 1.0).contains_rect(ink), "{what}: {b:?} holds the image {ink:?}");
    }
}

/// Objects in the art of an inline graphic that the canvas leaves out, a guide and a hidden path,
/// add nothing to the box of the type that shows it.
#[test]
fn guides_and_hidden_objects_in_an_inline_graphic_add_nothing() {
    let _fonts = fonts_steady();
    for what in ["a guide", "a hidden path"] {
        let mut d = page();
        let square = black_rect(&mut d, Rect::new(0.0, 0.0, 20.0, 20.0));
        // Below and to the right of the square.
        let mut left_out = black_rect(&mut d, Rect::new(0.0, 0.0, 60.0, 60.0));
        if what == "a guide" {
            if let NodeKind::Path { guide, .. } = &mut left_out.kind {
                *guide = true;
            }
        } else {
            left_out.visible = false;
        }
        assert_eq!(left_out.is_guide(), what == "a guide");
        let art = Node::group(d.alloc_id(), vec![Arc::new(square), Arc::new(left_out)]);
        d.symbols.push(Symbol { dynamic: false, name: "Mark".into(), art: Arc::new(art) });
        let mut n = type_at(&mut d, 60.0, "H", CharStyle { size: 20.0, ..letters(None) });
        if let NodeKind::Text(t) = &mut n.kind {
            let style = t.runs[0].style.clone();
            t.runs.push(TextRun::inline(InlineArt { scale: 3.0, ..InlineArt::new("Mark") }, style));
        }
        let mut d = holding(d, n);
        d.resolve_inline_art();
        ends_with_the_paint(&d, what);
    }
}

#[test]
fn culling_keeps_room_for_miters_after_an_export_measured_the_letters() {
    let _fonts = fonts_steady();
    let mut d = page();
    let n = type_at(&mut d, 60.0, "HOME", letters(Some(LineJoin::Miter)));
    let d = holding(d, n);
    let node = d.layers[0].children().unwrap()[0].clone();
    let (exported, again, cull, fresh, whole) = with_fonts_unchanged(|| {
        let symbols = d.symbol_boxes();
        let mut r = Renderer::new();
        let exported = r.art_bounds_on(&d, PAGE);
        (exported, r.art_bounds_on(&d, PAGE), r.effect_bounds(&symbols, &node), crate::effect_bounds(&symbols, &node), art_bounds(&d))
    });
    assert_eq!((exported, again), (whole, whole), "the renderer measures an export's box as `art_bounds` does, twice");
    assert_eq!(cull, fresh, "and keeps its own box for culling");
    let (whole, cull) = (whole.unwrap(), cull.unwrap());
    assert!(cull.contains_rect(whole) && cull.height() > whole.height(), "{cull:?} is larger than {whole:?}");
    assert_eq!(art_bounds_on(&d, PAGE), Some(whole));
}

/// `d` with `clip` clipping its first layer, which has a Pathfinder effect.
fn clipping_layer(d: Document, clip: Node) -> Document {
    let mut d = holding(d, clip);
    let layer = Arc::make_mut(&mut d.layers[0]);
    if let NodeKind::Layer { clip, .. } = &mut layer.kind {
        *clip = true;
    }
    layer.appearance.effects.push(Effect { id: "pathfinder.add".into(), params: serde_json::json!({}), visible: true });
    d
}

/// A clipping layer with a Pathfinder effect is measured on an artboard by the letters its clipping
/// type shows and by their strokes.
#[test]
fn clipping_type_in_a_pathfinder_layer_counts_its_stroke_on_an_artboard() {
    let _fonts = fonts_steady();
    let box_of = |stroke| {
        let mut d = page();
        let clip = type_at(&mut d, 60.0, "HOME", CharStyle { fill: Paint::None, ..letters(stroke) });
        art_bounds_on(&clipping_layer(d, clip), PAGE).unwrap()
    };
    let (plain, stroked) = with_fonts_unchanged(|| (box_of(None), box_of(Some(LineJoin::Round))));
    let half = 5.0 - 1.0 / SCALE;
    assert!(stroked.inflate(-half, -half).contains_rect(plain), "the stroke reaches 5 pt past {plain:?}: {stroked:?}");
}

/// The painted frame of clipping area type draws outside the letters it clips to, also when the type
/// is blank and clips everything away.
#[test]
fn the_painted_frame_of_clipping_type_counts() {
    let _fonts = fonts_steady();
    let frame = Rect::new(40.0, 40.0, 240.0, 160.0);
    for text in ["HO", " "] {
        let mut d = page();
        let mut clip = type_at(&mut d, 60.0, text, CharStyle { fill: Paint::None, ..letters(None) });
        if let NodeKind::Text(t) = &mut clip.kind {
            t.xf = Affine::IDENTITY;
            t.kind = TextKind::Area { frame: shapes::rectangle(frame) };
            t.type_path_paint = Some(Box::new(Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0)));
        }
        let group = Node::new(d.alloc_id(), NodeKind::Group { children: vec![Arc::new(clip.clone())], clip: true });
        ends_with_the_paint(&holding(d.clone(), group), &format!("a clip group of {text:?}"));
        let on = with_fonts_unchanged(|| art_bounds_on(&clipping_layer(d.clone(), clip.clone()), PAGE));
        assert!(on.is_some_and(|b| b.contains_rect(frame)), "{text:?} on an artboard: {on:?}");
    }
}
