//! Tiling patterns that fill overprinting fills and strokes. A pattern's cell starts in the graphics
//! state that its parent content stream begins with (ISO 32000-1, 8.7.3.1), so it sets overprinting
//! itself.

use std::sync::Arc;

use craft_geom::{Affine, Point, Rect, shapes};
use image::ImageEncoder;
use vectorcraft_color::{BlendMode, Color, Gradient, GradientKind, GradientMethod, GradientPaint, GradientStop, Paint};
use vectorcraft_doc::pattern::pattern_paint;
use vectorcraft_doc::{
    Appearance, Arrowhead, CharStyle, ColorMode, Document, ImageBlob, ImageObject, Node, NodeId, NodeKind, PatternDef, StrokeGradientMode, Symbol,
    TextKind, TextObject,
};

use super::add;
use crate::export::{OPACITY_KNOCKS_OUT, TILES_KNOCK_OUT};
use crate::patch::Xref;
use crate::{Compatibility, ExportReport, Overprint, PdfOptions, Standard, export_with_report};

/// How a cell that overprints starts.
const SET: &str = "/VCop gs\n";
/// How a cell or its content form starts when it disables inherited overprinting.
const RESET: &str = "/VCko gs\n";
pub(super) const CYAN: [f32; 4] = [1.0, 0.0, 0.0, 0.0];
pub(super) const MAGENTA: [f32; 4] = [0.0, 1.0, 0.0, 0.0];

/// A rectangle 10 high from `x0` to `x1`, filled with `inks`.
pub(super) fn square(x0: f64, x1: f64, [c, m, y, k]: [f32; 4]) -> Node {
    let look = Appearance::basic(Paint::solid(Color::cmyk(c, m, y, k)), Paint::None, 0.0);
    Node::path(NodeId(0), shapes::rectangle(Rect::new(x0, 0.0, x1, 10.0)), look)
}

/// A CMYK document with pattern "Tile", 10 × 10, of `art`.
fn tiled(art: Vec<Node>) -> Document {
    let mut d = Document::new(100.0, 100.0);
    d.color_mode = ColorMode::Cmyk;
    let tile = Rect::new(0.0, 0.0, 10.0, 10.0);
    d.patterns.push(PatternDef { tile, ..PatternDef::new("Tile", art.into_iter().map(Arc::new).collect()) });
    d
}

/// Adds a rectangle painted with "Tile": its fill, or its stroke when `stroked`.
fn add_painted(d: &mut Document, stroked: bool, overprint: bool) -> NodeId {
    let (fill, stroke) = if stroked { (Paint::None, pattern_paint("Tile")) } else { (pattern_paint("Tile"), Paint::None) };
    let mut n = Node::path(NodeId(0), shapes::rectangle(Rect::new(20.0, 20.0, 80.0, 80.0)), Appearance::basic(fill, stroke, 8.0));
    *n.appearance.items.iter_mut().find(|i| !i.paint().is_none()).unwrap().overprint_mut() = overprint;
    add(d, n)
}

/// A document with an overprinting rectangle filled with tiles of `art`.
fn overprinting(art: Vec<Node>) -> Document {
    let mut d = tiled(art);
    add_painted(&mut d, false, true);
    d
}

pub(super) fn options() -> PdfOptions {
    PdfOptions { created: Some(0), ..PdfOptions::uncompressed() }
}

/// The contents of the pattern cells in `r`, sorted.
fn cells(r: &ExportReport) -> Vec<String> {
    let xref = Xref::read(&r.bytes).unwrap();
    let mut out: Vec<String> = crate::forms::objects(&r.bytes, &xref)
        .values()
        .filter(|o| o.dict.get(b"TilingType").is_some())
        .map(|o| String::from_utf8_lossy(&o.data(&r.bytes, u64::MAX).unwrap()).into_owned())
        .collect();
    out.sort();
    out
}

/// The sorted overprint operators at the start of the cells, with `None` for cells that inherit the state.
fn cell_states(d: &Document, o: &PdfOptions) -> Vec<Option<&'static str>> {
    let r = export_with_report(d, o).unwrap();
    let pdf = String::from_utf8_lossy(&r.bytes);
    assert!(!pdf.contains("-32001") && !pdf.contains("-32003"), "an overprint mark is left");
    let mut states: Vec<_> = cells(&r).iter().map(|c| [SET, RESET].into_iter().find(|&state| c.starts_with(state))).collect();
    states.sort_unstable();
    states
}

/// The file as text without its spaces.
pub(super) fn text(r: &ExportReport) -> String {
    String::from_utf8_lossy(&r.bytes).replace(' ', "")
}

#[test]
fn the_tiles_of_an_overprinting_fill_or_stroke_overprint() {
    for stroked in [false, true] {
        let mut d = tiled(vec![square(0.0, 5.0, CYAN)]);
        let id = add_painted(&mut d, stroked, false);
        assert_eq!(cell_states(&d, &options()), [None], "stroked {stroked}: inherits");
        *d.node_mut(id).unwrap().appearance.items.iter_mut().find(|i| !i.paint().is_none()).unwrap().overprint_mut() = true;
        assert_eq!(cell_states(&d, &options()), [Some(SET)], "stroked {stroked}: overprints");
    }
}

#[test]
fn a_pattern_shared_with_a_fill_that_knocks_out_is_written_once_for_each() {
    let mut d = tiled(vec![square(0.0, 5.0, CYAN)]);
    for overprint in [true, false, true, false] {
        add_painted(&mut d, false, overprint);
    }
    assert_eq!(cell_states(&d, &options()), [None, Some(SET)]);
}

#[test]
fn a_pattern_in_the_tiles_of_an_overprinting_fill_overprints() {
    let inner = Node::path(NodeId(0), shapes::rectangle(Rect::new(0.0, 0.0, 8.0, 10.0)), Appearance::basic(pattern_paint("Inner"), Paint::None, 0.0));
    let mut d = overprinting(vec![inner]);
    let tile = Rect::new(0.0, 0.0, 2.0, 10.0);
    d.patterns.push(PatternDef { tile, ..PatternDef::new("Inner", vec![Arc::new(square(0.0, 1.0, CYAN))]) });
    assert_eq!(cell_states(&d, &options()), [Some(SET), Some(SET)]);
}

#[test]
fn a_fallback_cell_and_its_nested_pattern_disable_overprinting_in_a_knockout_group() {
    let mut middle = square(6.0, 9.0, CYAN);
    middle.appearance.fill_mut().unwrap().paint = pattern_paint("Middle");
    let mut d = overprinting(vec![square(0.0, 4.0, CYAN), square(1.0, 3.0, MAGENTA), middle]);
    let mut base = square(0.0, 2.0, CYAN);
    base.appearance.fill_mut().unwrap().opacity = 0.5;
    let mut glass = square(0.0, 1.0, MAGENTA);
    glass.appearance.fill_mut().unwrap().opacity = 0.5;
    let mut inner = square(2.0, 4.0, CYAN);
    inner.appearance.fill_mut().unwrap().paint = pattern_paint("Inner");
    let tile = Rect::new(0.0, 0.0, 4.0, 10.0);
    d.patterns.push(PatternDef { tile, ..PatternDef::new("Middle", vec![Arc::new(base), Arc::new(glass), Arc::new(inner)]) });
    let tile = Rect::new(0.0, 0.0, 2.0, 10.0);
    d.patterns.push(PatternDef { tile, ..PatternDef::new("Inner", vec![Arc::new(square(0.0, 1.0, CYAN))]) });

    let r = export_with_report(&d, &options()).unwrap();
    assert!(r.warnings.iter().any(|w| w == TILES_KNOCK_OUT), "{:?}", r.warnings);
    assert!(text(&r).contains("/Ktrue"));
    assert_eq!(cell_states(&d, &options()), [Some(RESET), Some(RESET), Some(SET)]);
}

#[test]
fn an_inline_pattern_in_the_tiles_of_an_overprinting_fill_knocks_out() {
    let mut inner = square(0.0, 8.0, CYAN);
    inner.appearance.fill_mut().unwrap().paint = Paint::Pattern { pattern: "Inner".into(), xf: Affine::translate((2e9, 0.0)) };
    let mut d = overprinting(vec![inner]);
    let tile = Rect::new(0.0, 0.0, 2.0, 10.0);
    let art = vec![Arc::new(square(0.0, 2.0, CYAN)), Arc::new(square(0.0, 1.0, MAGENTA))];
    d.patterns.push(PatternDef { tile, ..PatternDef::new("Inner", art) });

    let r = export_with_report(&d, &options()).unwrap();
    let cells = cells(&r);
    assert_eq!(cells.len(), 1);
    assert!(cells[0].starts_with(RESET));
    assert!(r.warnings.iter().any(|w| w.contains("written as their tiles")), "{:?}", r.warnings);
    assert!(r.warnings.iter().any(|w| w == TILES_KNOCK_OUT), "{:?}", r.warnings);
}

/// The fifth pattern of a nest is written as one paint in the cell of the fourth. In a blend mode, that
/// paint would reach the art below the fill, so the fourth cell knocks out. Where the fourth pattern
/// fills an object itself, its cell holds the cell of the fifth and overprints.
#[test]
fn a_cell_with_a_blending_paint_for_a_pattern_nested_too_deep_knocks_out() {
    for (blend, direct, states) in [
        (BlendMode::Normal, false, vec![Some(SET); 4]),
        (BlendMode::Screen, false, vec![Some(RESET), Some(SET), Some(SET), Some(SET)]),
        (BlendMode::Screen, true, vec![Some(RESET), Some(RESET), Some(SET), Some(SET), Some(SET), Some(SET)]),
    ] {
        let painted = |name: &str| {
            let mut n = square(0.0, 8.0, CYAN);
            n.appearance.fill_mut().unwrap().paint = pattern_paint(name);
            n
        };
        let mut d = overprinting(vec![painted("Level 2")]);
        let mut last = square(0.0, 5.0, CYAN);
        last.appearance.fill_mut().unwrap().blend = blend;
        for (level, art) in [(2, painted("Level 3")), (3, painted("Level 4")), (4, painted("Level 5")), (5, last)] {
            let tile = Rect::new(0.0, 0.0, 10.0, 10.0);
            d.patterns.push(PatternDef { tile, ..PatternDef::new(&format!("Level {level}"), vec![Arc::new(art)]) });
        }
        if direct {
            let id = add_painted(&mut d, false, true);
            d.node_mut(id).unwrap().appearance.fill_mut().unwrap().paint = pattern_paint("Level 4");
        }

        let r = export_with_report(&d, &options()).unwrap();
        assert!(r.warnings.iter().any(|w| w == vectorcraft_doc::pattern::NESTED_WARNING), "{blend:?}: {:?}", r.warnings);
        assert_eq!(r.warnings.iter().any(|w| w == TILES_KNOCK_OUT), blend != BlendMode::Normal, "{blend:?}: {:?}", r.warnings);
        assert_eq!(cell_states(&d, &options()), states, "{blend:?}, the fourth pattern in a fill of its own: {direct}");
    }
}

/// `d` with the patterns "Level 2" to "Level 5", each in the tile of the one before it, and `last` in the
/// tile of the fifth, which is written as one paint.
fn nested(mut d: Document, last: Node) -> Document {
    let painted = |name: &str| {
        let mut n = square(0.0, 8.0, CYAN);
        n.appearance.fill_mut().unwrap().paint = pattern_paint(name);
        n
    };
    for (level, art) in [(2, painted("Level 3")), (3, painted("Level 4")), (4, painted("Level 5")), (5, last)] {
        let tile = Rect::new(0.0, 0.0, 10.0, 10.0);
        d.patterns.push(PatternDef { tile, ..PatternDef::new(&format!("Level {level}"), vec![Arc::new(art)]) });
    }
    d
}

/// An object in the tile of a pattern nested too deep keeps its Isolate Blending in the one paint written
/// for the tiles: a Screen fill in it does not blend with the art below, so the cell that holds the paint
/// overprints like the others.
#[test]
fn the_paint_for_an_isolated_object_nested_too_deep_does_not_blend() {
    let mut holder = square(0.0, 8.0, CYAN);
    holder.appearance.fill_mut().unwrap().paint = pattern_paint("Level 2");
    let mut last = square(0.0, 5.0, CYAN);
    last.isolate = true;
    last.appearance.fill_mut().unwrap().blend = BlendMode::Screen;
    let d = nested(overprinting(vec![holder]), last);
    let r = export_with_report(&d, &options()).unwrap();
    assert!(r.warnings.iter().any(|w| w == vectorcraft_doc::pattern::NESTED_WARNING), "{:?}", r.warnings);
    assert!(!r.warnings.iter().any(|w| w == TILES_KNOCK_OUT), "{:?}", r.warnings);
    assert_eq!(cell_states(&d, &options()), [Some(SET); 4]);
    assert!(!text(&r).contains("/BM/Screen"));
}

/// The one paint written for a pattern nested too deep overprints as the fill in its tile does, unless
/// that object isolates its blending: its overprint then stays inside it.
#[test]
fn the_paint_for_an_isolated_object_nested_too_deep_does_not_overprint() {
    for isolate in [false, true] {
        let mut holder = square(0.0, 8.0, CYAN);
        holder.appearance.fill_mut().unwrap().paint = pattern_paint("Level 2");
        let mut d = tiled(vec![holder]);
        add_painted(&mut d, false, false);
        let mut last = square(0.0, 5.0, MAGENTA);
        last.isolate = isolate;
        last.appearance.fill_mut().unwrap().overprint = true;
        let r = export_with_report(&nested(d, last), &options()).unwrap();
        assert!(r.warnings.iter().any(|w| w == vectorcraft_doc::pattern::NESTED_WARNING), "{:?}", r.warnings);
        assert_eq!(text(&r).contains("/VCopgs"), !isolate, "isolated: {isolate}");
    }
}

/// A pattern whose art crosses many of its tiles may be written as one paint in the cell that holds it. In
/// a blend mode, that paint would reach the art below the fill, so the cell knocks out.
#[test]
fn a_cell_with_a_blending_pattern_that_may_be_one_paint_knocks_out() {
    for (reach, blend, overprints) in [(5.0, BlendMode::Screen, true), (500.0, BlendMode::Screen, false), (500.0, BlendMode::Normal, true)] {
        let mut holder = square(0.0, 8.0, CYAN);
        holder.appearance.fill_mut().unwrap().paint = pattern_paint("Inner");
        let mut d = overprinting(vec![holder]);
        let mut inner = square(0.0, reach, CYAN);
        inner.appearance.fill_mut().unwrap().blend = blend;
        let tile = Rect::new(0.0, 0.0, 10.0, 10.0);
        d.patterns.push(PatternDef { tile, ..PatternDef::new("Inner", vec![Arc::new(inner)]) });
        assert_eq!(cell_states(&d, &options()).contains(&Some(SET)), overprints, "{reach}, {blend:?}");
    }
}

#[test]
fn a_cell_overprints_in_mode_0_in_pdf_a() {
    let mut o = options();
    (o.settings.standard, o.settings.compatibility) = (Standard::PdfA2b, Standard::PdfA2b.version());
    let d = overprinting(vec![square(0.0, 5.0, CYAN)]);
    assert_eq!(cell_states(&d, &o), [Some(SET)]);
    let r = export_with_report(&d, &o).unwrap();
    assert!(text(&r).contains("/OPtrue/optrue/OPM0") && !text(&r).contains("/OPM1"));
}

#[test]
fn a_file_without_overprint_holds_no_trace_of_it() {
    let art = || vec![square(0.0, 10.0, CYAN), square(0.0, 5.0, MAGENTA)];
    let mut plain = tiled(art());
    add_painted(&mut plain, false, false);
    let mut discard = options();
    discard.settings.advanced.overprint = Overprint::Discard;
    let written = export_with_report(&overprinting(art()), &discard).unwrap();
    assert_eq!(cells(&written).len(), 1);
    assert_eq!(written.bytes, export_with_report(&plain, &options()).unwrap().bytes);
    assert!(!text(&written).contains("/OPtrue") && !text(&written).contains("/VCko") && !text(&written).contains("/Ktrue"));
}

/// The objects of a tile cover each other as on the canvas while the tile overprints what is below the
/// fill: a knockout group holds them only where an opaque object covers another color.
#[test]
fn objects_that_overlap_in_an_overprinting_tile_cover_each_other() {
    let mut inked = square(0.0, 5.0, MAGENTA);
    inked.appearance.fill_mut().unwrap().overprint = true;
    let mut glass = square(0.0, 5.0, CYAN);
    glass.appearance.fill_mut().unwrap().opacity = 0.5;
    let held = |below: Node, above: Node| {
        let mut group = Node::group(NodeId(0), vec![Arc::new(below), Arc::new(above)]);
        group.knockout = vectorcraft_doc::Knockout::Off;
        group
    };
    let cases = [
        ("apart", vec![square(0.0, 5.0, CYAN), square(5.0, 10.0, MAGENTA)], false),
        ("a solid translucent fill", vec![glass], false),
        ("one color", vec![square(0.0, 10.0, CYAN), square(0.0, 5.0, CYAN)], false),
        ("covered", vec![square(0.0, 10.0, CYAN), square(0.0, 5.0, MAGENTA)], true),
        ("a narrow overlap", vec![square(0.0, 5.0005, CYAN), square(5.0, 10.0, MAGENTA)], true),
        ("overprinting on its own", vec![square(0.0, 10.0, CYAN), inked], false),
        ("apart in a group with Knockout Group Off", vec![held(square(0.0, 5.0, CYAN), square(5.0, 10.0, MAGENTA))], false),
        ("covered in a group with Knockout Group Off", vec![held(square(0.0, 10.0, CYAN), square(0.0, 5.0, MAGENTA))], true),
    ];
    for (case, art, grouped) in cases {
        let r = export_with_report(&overprinting(art), &options()).unwrap();
        let cells = cells(&r);
        assert!(cells.len() == 1 && cells[0].starts_with(SET), "{case}: {cells:?}");
        assert_eq!(text(&r).contains("/Ktrue"), grouped, "{case}");
        assert!(!r.warnings.iter().any(|w| w == TILES_KNOCK_OUT), "{case}: {:?}", r.warnings);
    }
}

#[test]
fn objects_that_overlap_in_a_symbol_of_a_tile_cover_each_other() {
    let instance = Node::new(NodeId(0), NodeKind::SymbolInstance { symbol: "Art".into(), xf: Affine::scale(0.5) });
    let mut d = overprinting(vec![instance]);
    let members = vec![Arc::new(square(0.0, 10.0, CYAN)), Arc::new(square(0.0, 5.0, MAGENTA))];
    let art = Arc::new(Node::new(NodeId(0), NodeKind::Group { children: members, clip: false }));
    d.symbols.push(Symbol { dynamic: false, name: "Art".into(), art });
    assert_eq!(cell_states(&d, &options()), [Some(SET)]);
    assert!(text(&export_with_report(&d, &options()).unwrap()).contains("/Ktrue"));
}

/// Tiles that cannot preserve their colors while overprinting knock out and warn.
#[test]
fn tiles_that_cannot_overprint_with_their_colors_knock_out() {
    use vectorcraft_text::test_fonts::{COLOUR_CHAR, colr_family, colr_font};

    let mut old = options();
    old.settings.compatibility = Compatibility::Pdf13;
    let covered = overprinting(vec![square(0.0, 10.0, CYAN), square(0.0, 5.0, MAGENTA)]);
    let mut glass = square(0.0, 5.0, MAGENTA);
    glass.appearance.fill_mut().unwrap().opacity = 0.5;
    let mixed = overprinting(vec![square(0.0, 10.0, CYAN), glass]);
    let mut transparent = square(0.0, 10.0, MAGENTA);
    transparent.appearance.fill_mut().unwrap().opacity = 0.0;
    let transparent = overprinting(vec![square(0.0, 10.0, CYAN), transparent]);
    // Drawn in an isolated group, and against the art below the fill.
    let mut grouped = square(0.0, 5.0, CYAN);
    grouped.opacity = 0.5;
    let grouped = overprinting(vec![grouped]);
    let mut screened = square(0.0, 5.0, CYAN);
    screened.appearance.fill_mut().unwrap().blend = BlendMode::Screen;
    let screened = overprinting(vec![screened]);
    // A clipping path's stroke is painted over the art it clips.
    let outline = Appearance::basic(Paint::None, Paint::solid(Color::cmyk(0.0, 1.0, 0.0, 0.0)), 2.0);
    let clip = Node::path(NodeId(0), shapes::rectangle(Rect::new(1.0, 1.0, 9.0, 9.0)), outline);
    let mut inked = square(0.0, 10.0, CYAN);
    inked.appearance.fill_mut().unwrap().overprint = true;
    let stroked = Node::new(NodeId(0), NodeKind::Group { children: vec![Arc::new(clip), Arc::new(inked)], clip: true });
    let stroked = overprinting(vec![stroked]);

    let style = CharStyle { size: 5.0, fill: Paint::solid(Color::cmyk(0.0, 1.0, 0.0, 0.0)), ..Default::default() };
    let mut framed = TextObject::point(Point::ZERO, "A", style);
    framed.kind = TextKind::Area { frame: shapes::rectangle(Rect::new(0.0, 0.0, 10.0, 10.0)) };
    framed.type_path_paint = Some(Box::new(Appearance::basic(Paint::solid(Color::cmyk(1.0, 0.0, 0.0, 0.0)), Paint::None, 0.0)));
    let framed = overprinting(vec![Node::new(NodeId(0), NodeKind::Text(Box::new(framed)))]);

    let stops = vec![GradientStop::new(0.0, Color::cmyk(1.0, 0.0, 0.0, 0.0)), GradientStop::new(1.0, Color::cmyk(0.25, 0.0, 0.0, 0.0))];
    let gradient = Gradient { dither: true, method: GradientMethod::Classic, ..Gradient::new(GradientKind::Linear, stops) };
    let fill = Paint::Gradient(Box::new(GradientPaint::new(gradient)));
    let mut dithered = square(0.0, 5.0, CYAN);
    dithered.appearance.fill_mut().unwrap().paint = fill.clone();
    let dithered = overprinting(vec![dithered]);
    let glyphs = TextObject::point(Point::new(1.0, 7.0), "A", CharStyle { size: 5.0, fill, ..Default::default() });
    let glyphs = overprinting(vec![Node::new(NodeId(0), NodeKind::Text(Box::new(glyphs)))]);

    vectorcraft_text::FontDb::global().add_font(colr_font(false).unwrap());
    let style = CharStyle { font_family: colr_family(false).into(), size: 5.0, fill: Paint::None, ..Default::default() };
    let color_glyph = TextObject::point(Point::new(1.0, 7.0), &COLOUR_CHAR.to_string(), style);
    let color_glyph = overprinting(vec![Node::new(NodeId(0), NodeKind::Text(Box::new(color_glyph)))]);

    let mut png = vec![];
    image::codecs::png::PngEncoder::new(&mut png).write_image(&[255, 0, 0], 1, 1, image::ExtendedColorType::Rgb8).unwrap();
    let xf = Affine::scale(5.0);
    let im = ImageObject { key: "pic".into(), width: 1, height: 1, xf, link: None, placement: Default::default(), pixels: None };
    let mut pic = Node::new(NodeId(0), NodeKind::Image(Box::new(im)));
    pic.extras_mut().colorize = Some(Box::new(Paint::solid(Color::cmyk(1.0, 0.0, 0.0, 0.0))));
    pic.extras_mut().colorize_overprint = true;
    let mut pictured = overprinting(vec![pic]);
    pictured.images.insert("pic".into(), ImageBlob::png(png));

    let new = options();
    let cases = [
        ("no transparency", &covered, &old),
        ("translucent", &mixed, &new),
        ("zero fill opacity", &transparent, &new),
        ("object opacity", &grouped, &new),
        ("a blend mode", &screened, &new),
        ("a clip's stroke", &stroked, &new),
        ("a painted text frame", &framed, &new),
        ("a dithered path fill", &dithered, &new),
        ("a dithered glyph fill", &glyphs, &new),
        ("a color glyph with no fill", &color_glyph, &new),
        ("an image marked to colorize and overprint", &pictured, &new),
    ];
    for (case, d, o) in cases {
        let r = export_with_report(d, o).unwrap();
        let cells = cells(&r);
        assert!(cells.len() == 1 && cells[0].starts_with(RESET), "{case}: {cells:?}");
        assert!(text(&r).contains("/OPfalse/opfalse"), "{case}");
        assert!(r.warnings.iter().any(|w| w == TILES_KNOCK_OUT), "{case}: {:?}", r.warnings);
        assert!(!text(&r).contains("/Ktrue"), "{case}");
    }
    assert_eq!(cell_states(&overprinting(vec![square(0.0, 5.0, CYAN)]), &old), [Some(SET)], "tiles without overlaps need no group");
}

/// Type with a fill at zero opacity is written, so in a knockout group it would cut through the objects
/// below it: the tile knocks out instead. Type without a fill leaves the tile as it is.
#[test]
fn clear_type_over_covered_objects_of_a_tile_knocks_out() {
    let magenta = || Paint::solid(Color::cmyk(0.0, 1.0, 0.0, 0.0));
    for (case, fill, fill_opacity, state) in [("a clear fill", magenta(), 0.0, RESET), ("no fill", Paint::None, 1.0, SET)] {
        let style = CharStyle { size: 5.0, fill, fill_opacity, ..Default::default() };
        let type_above = Node::new(NodeId(0), NodeKind::Text(Box::new(TextObject::point(Point::new(1.0, 7.0), "A", style))));
        let d = overprinting(vec![square(0.0, 10.0, CYAN), square(0.0, 5.0, MAGENTA), type_above]);
        assert_eq!(cell_states(&d, &options()), [Some(state)], "{case}");
        let r = export_with_report(&d, &options()).unwrap();
        assert_eq!((knocks_out(&r), text(&r).contains("/Ktrue")), (state == RESET, state == SET), "{case}: {:?}", r.warnings);
        if state == RESET {
            // Text rendering mode 0 fills the glyphs (ISO 32000-1, 9.3.6).
            assert_eq!(cells(&r)[0].matches("BT 0 Tr").count(), 1, "{case}: the type is filled: {:?}", cells(&r));
        }
    }
}

/// The opacity of a see-through paint of several objects in a tile is a mask, which lets it overprint.
#[test]
fn see_through_paints_of_several_objects_in_a_tile_overprint() {
    let line = |paint: Paint| {
        let mut n = Node::path(NodeId(0), shapes::line(Point::new(1.0, 5.0), Point::new(9.0, 5.0)), Appearance::basic(Paint::None, paint, 1.0));
        n.appearance.stroke_mut().unwrap().opacity = 0.5;
        n
    };
    let stops = vec![GradientStop::new(0.0, Color::cmyk(1.0, 0.0, 0.0, 0.0)), GradientStop::new(1.0, Color::cmyk(0.25, 0.0, 0.0, 0.0))];
    let gradient = Gradient { method: GradientMethod::Classic, ..Gradient::new(GradientKind::Linear, stops) };
    let mut sliced = line(Paint::Gradient(Box::new(GradientPaint::new(gradient))));
    sliced.appearance.stroke_mut().unwrap().gradient_mode = StrokeGradientMode::Along;
    let mut arrow = line(Paint::solid(Color::cmyk(1.0, 0.0, 0.0, 0.0)));
    arrow.appearance.stroke_mut().unwrap().end_arrow = Some(Arrowhead::Triangle);
    let mut nested = square(0.0, 8.0, CYAN);
    let fill = nested.appearance.fill_mut().unwrap();
    (fill.paint, fill.opacity) = (pattern_paint("Inner"), 0.5);

    for (case, art, count) in [("a gradient along a stroke", sliced, 1), ("a line with an arrowhead", arrow, 1), ("a pattern", nested, 2)] {
        let mut d = overprinting(vec![art]);
        d.page_isolate = true;
        let tile = Rect::new(0.0, 0.0, 2.0, 10.0);
        d.patterns.push(PatternDef { tile, ..PatternDef::new("Inner", vec![Arc::new(square(0.0, 1.0, CYAN))]) });
        assert_eq!(cell_states(&d, &options()), vec![Some(SET); count], "{case}");
        let r = export_with_report(&d, &options()).unwrap();
        assert!(!knocks_out(&r) && !r.warnings.iter().any(|w| w == OPACITY_KNOCKS_OUT), "{case}: {:?}", r.warnings);
        assert_eq!(isolated_groups(&r), 1, "{case}: only the page's group is isolated");
    }
}

/// The opacity of an overprinting fill is a mask around it: the cell itself isn't drawn in a group,
/// where it would find no inks to leave.
#[test]
fn a_translucent_overprinting_fill_keeps_its_cell_out_of_an_isolated_group() {
    let mut d = tiled(vec![square(0.0, 5.0, CYAN)]);
    let id = add_painted(&mut d, false, true);
    d.node_mut(id).unwrap().appearance.fill_mut().unwrap().opacity = 0.5;
    let r = export_with_report(&d, &options()).unwrap();
    let cells = cells(&r);
    assert!(cells.len() == 1 && cells[0].starts_with(SET) && !cells[0].contains(" Do"), "{cells:?}");
    assert!(text(&r).contains("/SMask"), "the opacity is a mask");
}

/// [`overprinting`] over a yellow page, with the pattern placed too far away for a tiling pattern: its
/// tiles are drawn one by one.
fn inline(art: Vec<Node>, overprint: bool) -> Document {
    let mut d = tiled(art);
    let page = Appearance::basic(Paint::solid(Color::cmyk(0.0, 0.0, 1.0, 0.0)), Paint::None, 0.0);
    add(&mut d, Node::path(NodeId(0), shapes::rectangle(Rect::new(0.0, 0.0, 100.0, 100.0)), page));
    let id = add_painted(&mut d, false, overprint);
    let far = Paint::Pattern { pattern: "Tile".into(), xf: Affine::translate((2e9, 0.0)) };
    d.node_mut(id).unwrap().appearance.fill_mut().unwrap().paint = far;
    d
}

/// The fill of [`inline`], the last object of the document.
fn far_fill(d: &mut Document) -> &mut vectorcraft_doc::FillLayer {
    let id = d.layers[0].children().unwrap().last().unwrap().id;
    d.node_mut(id).unwrap().appearance.fill_mut().unwrap()
}

/// `d` written with its tiles one by one, without a pattern cell.
fn written_inline(d: &Document, o: &PdfOptions) -> ExportReport {
    let r = export_with_report(d, o).unwrap();
    assert!(r.warnings.iter().any(|w| w.contains("written as their tiles")) && cells(&r).is_empty(), "{:?}", r.warnings);
    r
}

fn knocks_out(r: &ExportReport) -> bool {
    r.warnings.iter().any(|w| w == TILES_KNOCK_OUT)
}

#[test]
fn tiles_drawn_one_by_one_overprint_when_the_fill_misses_the_overlap() {
    let mut old = options();
    old.settings.compatibility = Compatibility::Pdf13;
    let mut d = inline(vec![square(0.0, 8.0, CYAN), square(8.0, 12.0, MAGENTA)], true);
    let id = d.layers[0].children().unwrap().last().unwrap().id;
    for (area, overlaps) in [(Rect::new(24.0, 22.0, 26.0, 28.0), false), (Rect::new(20.0, 22.0, 26.0, 28.0), true)] {
        let NodeKind::Path { path, .. } = &mut d.node_mut(id).unwrap().kind else { panic!("fill is a path") };
        *path = shapes::rectangle(area);
        let r = written_inline(&d, &old);
        assert_eq!((text(&r).contains("/VCkogs"), knocks_out(&r)), (overlaps, overlaps), "{area:?}: {:?}", r.warnings);
    }
}

#[test]
fn objects_that_overlap_in_tiles_drawn_one_by_one_cover_each_other() {
    let mut inked = square(0.0, 5.0, MAGENTA);
    inked.appearance.fill_mut().unwrap().overprint = true;
    let cases = [
        ("apart", vec![square(0.0, 5.0, CYAN), square(5.0, 10.0, MAGENTA)], false),
        ("one color", vec![square(0.0, 10.0, CYAN), square(0.0, 5.0, CYAN)], false),
        ("overprinting on its own", vec![square(0.0, 10.0, CYAN), inked], false),
        ("covered", vec![square(0.0, 10.0, CYAN), square(0.0, 5.0, MAGENTA)], true),
        ("covered by the next tile", vec![square(0.0, 5.0, CYAN), square(5.0, 12.0, MAGENTA)], true),
    ];
    for (case, art, grouped) in cases {
        let r = written_inline(&inline(art, true), &options());
        let pdf = text(&r);
        assert!(pdf.contains("/VCopgs") && !pdf.contains("/VCkogs"), "{case}: the tiles overprint");
        assert_eq!(pdf.contains("/Ktrue"), grouped, "{case}");
        assert!(!knocks_out(&r), "{case}: {:?}", r.warnings);
    }
}

/// Side by side objects meet at one line whatever the scale, and an overlap too thin to show counts once
/// the pattern's placement enlarges it.
#[test]
fn a_placement_that_enlarges_a_thin_overlap_covers_it() {
    let thin = |scale: f64, overlap: f64| {
        let mut d = inline(vec![square(0.0, 5.0, CYAN), square(5.0 - overlap, 10.0, MAGENTA)], true);
        far_fill(&mut d).paint = Paint::Pattern { pattern: "Tile".into(), xf: Affine::new([scale, 0.0, 0.0, scale, 2e9, 0.0]) };
        text(&written_inline(&d, &options())).contains("/Ktrue")
    };
    assert_eq!([thin(1.0, 0.0), thin(1.0, 5e-10), thin(1e3, 0.0), thin(1e3, 5e-10)], [false, false, false, true]);
}

#[test]
fn tiles_drawn_one_by_one_that_cannot_overprint_with_their_colors_knock_out() {
    let covered = || vec![square(0.0, 10.0, CYAN), square(0.0, 5.0, MAGENTA)];
    let mut old = options();
    old.settings.compatibility = Compatibility::Pdf13;
    let mut glass = square(0.0, 5.0, MAGENTA);
    glass.appearance.fill_mut().unwrap().opacity = 0.5;
    let mut blended = inline(covered(), true);
    far_fill(&mut blended).blend = BlendMode::Difference;
    let mut apart = inline(vec![square(0.0, 5.0, CYAN), square(5.0, 10.0, MAGENTA)], true);
    far_fill(&mut apart).blend = BlendMode::Difference;
    let cases = [
        ("no groups", inline(covered(), true), old, true),
        ("translucent art", inline(vec![square(0.0, 10.0, CYAN), glass], true), options(), true),
        ("a blending fill", blended, options(), false),
        ("a blending fill without overlaps", apart, options(), false),
    ];
    for (case, d, o, warns) in cases {
        let r = written_inline(&d, &o);
        assert!(text(&r).contains("/VCkogs") && !text(&r).contains("/Ktrue"), "{case}");
        assert_eq!(knocks_out(&r), warns, "{case}: {:?}", r.warnings);
    }
}

/// A fill in Multiply is not marked to overprint, so its tiles need no state of their own.
#[test]
fn tiles_drawn_one_by_one_in_a_multiply_fill_set_no_overprint_state() {
    let mut d = inline(vec![square(0.0, 10.0, CYAN), square(0.0, 5.0, MAGENTA)], true);
    far_fill(&mut d).blend = BlendMode::Multiply;
    let r = written_inline(&d, &options());
    let pdf = text(&r);
    assert!(pdf.contains("/Multiply") && !pdf.contains("/VCop") && !pdf.contains("/VCko"));
    assert!(!knocks_out(&r), "{:?}", r.warnings);
}

/// A group at the fill's opacity would leave the tiles nothing to overprint.
#[test]
fn the_opacity_of_covered_tiles_drawn_one_by_one_is_a_mask() {
    let mut d = inline(vec![square(0.0, 10.0, CYAN), square(0.0, 5.0, MAGENTA)], true);
    far_fill(&mut d).opacity = 0.5;
    let r = written_inline(&d, &options());
    assert!(text(&r).contains("/SMask") && text(&r).contains("/Ktrue"));
    assert!(!knocks_out(&r), "{:?}", r.warnings);
}

/// How many isolated groups the file holds. A page with a see-through object is one.
pub(super) fn isolated_groups(r: &ExportReport) -> usize {
    text(r).matches("/Itrue").count()
}

#[test]
fn see_through_tiles_drawn_one_by_one_that_lie_apart_overprint_without_an_isolated_group() {
    let apart = || vec![square(0.0, 5.0, CYAN), square(5.0, 10.0, MAGENTA)];
    for (overprint, groups) in [(true, 1), (false, 2)] {
        let mut filled = inline(apart(), overprint);
        far_fill(&mut filled).opacity = 0.5;
        let mut stroked = tiled(apart());
        let id = add_painted(&mut stroked, true, overprint);
        let stroke = stroked.node_mut(id).unwrap().appearance.stroke_mut().unwrap();
        stroke.paint = Paint::Pattern { pattern: "Tile".into(), xf: Affine::translate((2e9, 0.0)) };
        stroke.opacity = 0.5;
        for (case, d) in [("a fill", filled), ("a stroke", stroked)] {
            let r = written_inline(&d, &options());
            let pdf = text(&r);
            assert_eq!((pdf.contains("/VCopgs"), pdf.contains("/SMask")), (overprint, overprint), "{case}, overprint {overprint}");
            assert_eq!(isolated_groups(&r), groups, "{case}, overprint {overprint}");
            assert!(!pdf.contains("/VCkogs") && !pdf.contains("/Ktrue") && !knocks_out(&r), "{case}: {:?}", r.warnings);
        }
    }
}

/// A pattern in the tiles that blends would blend with the art below a see-through fill that no group
/// isolates.
#[test]
fn see_through_tiles_drawn_one_by_one_with_a_blending_pattern_knock_out_in_a_group() {
    let mut outer = square(0.0, 8.0, CYAN);
    outer.appearance.fill_mut().unwrap().paint = pattern_paint("Inner");
    let mut blending = square(0.0, 1.0, CYAN);
    blending.appearance.fill_mut().unwrap().blend = BlendMode::Multiply;
    let mut d = inline(vec![outer], true);
    let tile = Rect::new(0.0, 0.0, 2.0, 10.0);
    d.patterns.push(PatternDef { tile, ..PatternDef::new("Inner", vec![Arc::new(blending)]) });
    far_fill(&mut d).opacity = 0.5;

    let r = export_with_report(&d, &options()).unwrap();
    assert!(r.warnings.iter().any(|w| w.contains("written as their tiles")) && knocks_out(&r), "{:?}", r.warnings);
    let xref = Xref::read(&r.bytes).unwrap();
    let objects = crate::forms::objects(&r.bytes, &xref);
    let mut forms = objects.values().filter(|o| o.dict.name(b"Subtype") == Some(b"Form")).filter_map(|o| o.data(&r.bytes, u64::MAX));
    assert!(forms.any(|data| data.starts_with(RESET.as_bytes())), "the tiles knock out");
    assert_eq!((isolated_groups(&r), text(&r).contains("/SMask")), (2, false));
}

#[test]
fn tiles_drawn_one_by_one_without_overprint_have_no_group() {
    let covered = || vec![square(0.0, 10.0, CYAN), square(0.0, 5.0, MAGENTA)];
    let plain = written_inline(&inline(covered(), false), &options());
    assert!(!text(&plain).contains("/Ktrue") && !text(&plain).contains("/VCko") && !text(&plain).contains("/VCop"));
    let mut discard = options();
    discard.settings.advanced.overprint = Overprint::Discard;
    assert_eq!(written_inline(&inline(covered(), true), &discard).bytes, plain.bytes);
}

/// The canvas draws a fill with a blend mode of its own in that mode only. The fill is marked to
/// overprint only for the spot inks that take the mode as Normal, and its tiles knock out within it.
#[test]
fn the_tiles_of_a_blending_fill_do_not_overprint() {
    let mut d = tiled(vec![square(0.0, 5.0, CYAN)]);
    let id = add_painted(&mut d, false, true);
    let mut states = |blend: BlendMode| {
        d.node_mut(id).unwrap().appearance.fill_mut().unwrap().blend = blend;
        cell_states(&d, &options())
    };
    assert_eq!(states(BlendMode::Multiply), [None], "nothing is set to overprint");
    assert_eq!(states(BlendMode::Difference), [Some(RESET)]);
}

#[test]
fn the_tiles_of_a_translucent_blending_fill_knock_out_in_their_form() {
    let mut d = tiled(vec![square(0.0, 5.0, CYAN)]);
    let id = add_painted(&mut d, false, true);
    let fill = d.node_mut(id).unwrap().appearance.fill_mut().unwrap();
    fill.blend = BlendMode::Difference;
    fill.opacity = 0.5;

    let r = export_with_report(&d, &options()).unwrap();
    assert!(!String::from_utf8_lossy(&r.bytes).contains("-32003"), "a knockout mark is left");
    let xref = Xref::read(&r.bytes).unwrap();
    let objects = crate::forms::objects(&r.bytes, &xref);
    let mut forms = objects.values().filter(|o| o.dict.name(b"Subtype") == Some(b"Form")).filter_map(|o| o.data(&r.bytes, u64::MAX));
    assert!(forms.any(|data| data.starts_with(RESET.as_bytes())), "no form starts with the knockout reset");
}
