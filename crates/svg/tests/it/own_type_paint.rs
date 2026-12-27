//! Type whose characters have no paint, painted by its own fill and stroke: SVG text with that paint
//! where it draws the same picture, glyph outlines beside unpainted text elsewhere. Filled characters
//! over or under a stroke of the object's own are written the same way.

use craft_geom::{Affine, BezPath, PathData, Point, Rect, shapes};
use vectorcraft_color::{BlendMode, Color, Gradient, GradientKind, GradientPaint, GradientStop, Paint};
use vectorcraft_doc::{
    Appearance, AppearanceItem, CharAlign, CharStyle, Composer, Dash, Document, Effect, FillLayer, Justify, LineCap, LineJoin, Node, NodeKind,
    StrokeAlign, StrokeLayer, TextKind, TextObject, WidthProfile,
};
use vectorcraft_svg::{ExportOptions, Profile, Styling, export, import};
use vectorcraft_testkit::raster::{assert_similar, render_artboard};
use vectorcraft_text::test_fonts::{CONJUNCT_FAMILY, OPTICAL_SIZE_FAMILY, conjunct_font, named_copy, optical_size_font};

fn red() -> Paint {
    Paint::solid(Color::rgb8(255, 0, 0))
}

fn fill(opacity: f32) -> FillLayer {
    FillLayer { opacity, ..FillLayer::new(red()) }
}

fn stroke(width: f64) -> StrokeLayer {
    StrokeLayer { join: LineJoin::Round, ..StrokeLayer::new(Paint::solid(Color::rgb8(0, 0, 255)), width) }
}

/// Point type at (20, 100) whose characters have no paint, tracked by `tracking`.
fn unpainted(text: &str, tracking: f64) -> TextObject {
    let style = CharStyle { size: 60.0, fill: Paint::None, tracking, ..Default::default() };
    TextObject::point(Point::new(20.0, 100.0), text, style)
}

/// A page of `t` alone with its own fills and strokes `items`.
fn page(t: TextObject, items: Vec<AppearanceItem>) -> Document {
    let mut d = Document::new(300.0, 200.0);
    let mut n = Node::new(d.alloc_id(), NodeKind::Text(Box::new(t)));
    n.appearance.items = items;
    let l = d.layers[0].id;
    d.insert(Some(l), 0, n).unwrap();
    d
}

/// Options that write the whole page.
fn whole_page() -> ExportOptions {
    ExportOptions { artboard: Some(0), ..Default::default() }
}

/// The start tag of the only `<text>` of `svg`.
fn text_tag(svg: &str) -> &str {
    assert_eq!(svg.matches("<text ").count(), 1, "{svg}");
    let tag = &svg[svg.find("<text ").unwrap()..];
    &tag[..tag.find('>').unwrap()]
}

/// The only type object of `d`.
fn only_type(d: &Document) -> (Node, TextObject) {
    let mut found = vec![];
    d.walk(|n| {
        if let NodeKind::Text(t) = &n.kind {
            found.push((n.clone(), (**t).clone()));
        }
    });
    assert_eq!(found.len(), 1, "one type object");
    found.remove(0)
}

/// Assert that the file `svg` of `d` opens with the drawing of `d`. Returns what it opens as.
fn opens_alike(svg: &str, d: &Document) -> Document {
    let canvas = render_artboard(d);
    assert!(canvas.ink() > 100, "the type shows");
    let back = import(svg).unwrap();
    assert_similar(&render_artboard(&back), &canvas, 8.0, 0.01);
    back
}

#[test]
fn an_opaque_own_fill_is_the_fill_of_the_text() {
    let d = page(unpainted("Own", 0.0), vec![AppearanceItem::Fill(fill(1.0))]);
    let svg = export(&d, &whole_page());
    let tag = text_tag(&svg);
    assert!(tag.contains(" fill=\"#ff0000\"") && !tag.contains("opacity"), "{svg}");
    assert!(!svg.contains("<path") && !svg.contains("fill=\"none\""), "no outlines beside the text: {svg}");
    let (n, t) = only_type(&opens_alike(&svg, &d));
    assert_eq!((t.plain_text(), t.first_style().fill, n.opacity), ("Own".to_string(), red(), 1.0));
}

/// The opacity of the fill and that of the object are one `opacity` on the text, under which
/// overlapping glyphs come out no darker than the others.
#[test]
fn a_see_through_own_fill_is_the_opacity_of_the_text() {
    for tracking in [0.0, -300.0] {
        let mut d = page(unpainted("HHH", tracking), vec![AppearanceItem::Fill(fill(0.5))]);
        d.node_mut_at(&[0, 0]).unwrap().opacity = 0.5;
        let svg = export(&d, &whole_page());
        let tag = text_tag(&svg);
        assert!(tag.contains(" opacity=\"0.25\"") && tag.contains(" fill=\"#ff0000\""), "{tracking}: {svg}");
        assert!(!svg.contains("<path") && !svg.contains("fill-opacity"), "{tracking}: {svg}");
        let (n, t) = only_type(&opens_alike(&svg, &d));
        assert_eq!((n.opacity, t.first_style().fill), (0.25, red()), "{tracking}");
    }
}

/// The weight of an own stroke is measured on the page, that of a text's stroke in the text.
#[test]
fn an_own_stroke_is_the_stroke_of_the_text() {
    for (scale, width) in [(1.0, "3"), (2.0, "1.5")] {
        let mut t = unpainted("Own", 0.0);
        t.runs[0].style.size = 60.0 / scale;
        t.xf *= Affine::scale(scale);
        let mut own = stroke(3.0);
        own.opacity = 0.5;
        let d = page(t, vec![AppearanceItem::Stroke(own)]);
        let svg = export(&d, &whole_page());
        let tag = text_tag(&svg);
        let weight = format!(" stroke-width=\"{width}\"");
        for attr in [" fill=\"none\"", " stroke=\"#0000ff\"", " stroke-linejoin=\"round\"", " opacity=\"0.5\"", weight.as_str()] {
            assert!(tag.contains(attr), "{scale}, {attr}: {svg}");
        }
        assert!(!svg.contains("<path"), "{scale}: {svg}");
        let (_, t) = only_type(&opens_alike(&svg, &d));
        let drawn = t.first_style().stroke_width * t.xf.determinant().abs().sqrt();
        assert!((drawn - 3.0).abs() < 1e-3, "{scale}: {drawn}");
    }
}

/// Turned and scaled type keeps its place in a file with few decimals.
#[test]
fn own_painted_type_is_placed_exactly() {
    for (name, turn, scale) in [("turned", 3f64.to_radians(), 1.0), ("shrunk", 0.0, 0.04), ("enlarged", 0.0, 40.0)] {
        let mut t = unpainted("Own", 0.0);
        t.runs[0].style.size = 60.0 / scale;
        t.xf *= Affine::rotate(turn) * Affine::scale(scale);
        let xf = t.xf;
        let d = page(t, vec![AppearanceItem::Fill(fill(1.0))]);
        let svg = export(&d, &ExportOptions { decimals: 1, ..whole_page() });
        assert!(text_tag(&svg).contains(" fill=\"#ff0000\"") && !svg.contains("<path"), "{name}: {svg}");
        let written = svg.split("matrix(").nth(1).unwrap_or_else(|| panic!("{name}: {svg}"));
        let written: Vec<f64> = written[..written.find(')').unwrap()].split(' ').map(|v| v.parse().unwrap()).collect();
        assert_eq!(written, xf.as_coeffs(), "{name}: {svg}");
        opens_alike(&svg, &d);
    }
}

/// The rounding of the size and the letter spacing doesn't add up along a line.
#[test]
fn a_long_line_of_own_painted_type_keeps_its_length() {
    let mut t = unpainted("A line of type long enough to run on for a while.", 50.0);
    t.runs[0].style.size = 9.04;
    let d = page(t, vec![AppearanceItem::Fill(fill(1.0))]);
    let svg = export(&d, &ExportOptions { decimals: 1, ..whole_page() });
    let tag = text_tag(&svg);
    assert!(tag.contains(" font-size=\"9.04\"") && tag.contains(" letter-spacing=\"0.452\""), "{svg}");
    assert!(tag.contains(" fill=\"#ff0000\"") && !svg.contains("<path"), "{svg}");
    opens_alike(&svg, &d);
}

#[test]
fn an_own_fill_and_stroke_are_those_of_the_text_in_either_order() {
    let items = [AppearanceItem::Fill(fill(1.0)), AppearanceItem::Stroke(stroke(4.0))];
    for stroke_first in [false, true] {
        let mut items = items.to_vec();
        if stroke_first {
            items.reverse();
        }
        let d = page(unpainted("HI", 200.0), items);
        let svg = export(&d, &whole_page());
        let tag = text_tag(&svg);
        assert!(tag.contains(" fill=\"#ff0000\"") && tag.contains(" stroke=\"#0000ff\"") && tag.contains(" stroke-width=\"4\""), "{svg}");
        assert_eq!(tag.contains(" paint-order=\"stroke\""), stroke_first, "{svg}");
        assert!(!svg.contains("<path"), "{svg}");
        let (n, t) = only_type(&opens_alike(&svg, &d));
        // A stroke under the fill opens as the object's own stroke below the characters.
        assert_eq!((n.appearance.contents_at(), t.first_style().has_stroke()), (usize::from(stroke_first), !stroke_first));
    }
    // Text that is painted in parts would show one glyph's fill over the stroke of another.
    let svg = export(&page(unpainted("HH", -300.0), items.to_vec()), &whole_page());
    assert!(text_tag(&svg).contains(" fill=\"none\"") && svg.contains("<path"), "{svg}");
}

#[test]
fn an_own_fill_is_that_of_type_on_a_path_and_in_an_area() {
    let mut on_path = unpainted("On a path", 0.0);
    on_path.runs[0].style.size = 30.0;
    on_path.xf = Affine::IDENTITY;
    let mut line = BezPath::new();
    line.move_to((20.0, 100.0));
    line.curve_to((100.0, 40.0), (200.0, 40.0), (280.0, 100.0));
    on_path.kind = TextKind::OnPath { path: PathData::from_bezpath(&line), start: 0.0, end: None };
    let mut area = unpainted("Two lines of type", 0.0);
    area.runs[0].style.size = 30.0;
    area.xf = Affine::translate((20.0, 20.0));
    area.kind = TextKind::Area { frame: shapes::rectangle(Rect::new(0.0, 0.0, 160.0, 160.0)) };
    let mut framed = area.clone();
    framed.type_path_paint = Some(Box::new(Appearance::basic(Paint::solid(Color::rgb8(255, 255, 0)), Paint::None, 0.0)));

    // The path type runs along is the only one in its file.
    for (name, t, paths) in [("on a path", on_path, 1), ("in an area", area, 0)] {
        let d = page(t, vec![AppearanceItem::Fill(fill(0.5))]);
        let svg = export(&d, &whole_page());
        let tag = text_tag(&svg);
        assert!(tag.contains(" fill=\"#ff0000\"") && tag.contains(" opacity=\"0.5\""), "{name}: {svg}");
        assert_eq!(svg.matches("<path ").count(), paths, "{name}: {svg}");
        assert_eq!(only_type(&opens_alike(&svg, &d)).0.opacity, 0.5, "{name}");
    }
    // The frame's own fill is as opaque as it was.
    let d = page(framed, vec![AppearanceItem::Fill(fill(0.5))]);
    let svg = export(&d, &whole_page());
    let tag = text_tag(&svg);
    assert!(tag.contains(" fill=\"#ff0000\"") && tag.contains(" opacity=\"0.5\""), "{svg}");
    assert_eq!(svg.matches("opacity").count(), 1, "{svg}");
    opens_alike(&svg, &d);
}

#[test]
fn every_styling_writes_the_own_fill_on_the_text() {
    for styling in [Styling::PresentationAttributes, Styling::InlineStyle, Styling::StyleEntities, Styling::InternalCss] {
        let d = page(unpainted("Own", 0.0), vec![AppearanceItem::Fill(fill(0.5))]);
        let svg = export(&d, &ExportOptions { styling, ..whole_page() });
        text_tag(&svg);
        assert!(!svg.contains("<path") && !svg.contains("fill-opacity"), "{styling:?}: {svg}");
        let (n, t) = only_type(&opens_alike(&svg, &d));
        assert_eq!((n.opacity, t.first_style().fill), (0.5, red()), "{styling:?}");
    }
}

/// The own fill stays on the outlines in SVG Tiny 1.2, whose text has no type on a path, placed
/// lines, letter spacing or `opacity`.
#[test]
fn an_own_fill_stays_on_outlines_in_svg_tiny() {
    for opacity in [1.0, 0.5] {
        let d = page(unpainted("HI", 200.0), vec![AppearanceItem::Fill(fill(opacity))]);
        for (profile, live) in [(Profile::Svg11, true), (Profile::Tiny12, false)] {
            let svg = export(&d, &ExportOptions { profile, ..whole_page() });
            let painted = text_tag(&svg).contains(" fill=\"#ff0000\"");
            assert_eq!((painted, svg.contains("<path")), (live, !live), "{profile:?}, {opacity}: {svg}");
        }
    }
}

/// Puts `t` round a rectangle from `start`, a share of its length.
fn round(t: &mut TextObject, start: f64) {
    t.xf = Affine::IDENTITY;
    t.kind = TextKind::OnPath { path: shapes::rectangle(Rect::new(60.0, 60.0, 240.0, 160.0)), start, end: None };
}

/// Type that runs on past the start of its closed path is outlined, so the file has no text for its
/// own fill: the fill is on the outlines alone. The same type that stays on the path is text.
#[test]
fn an_own_fill_over_the_start_of_a_closed_path_is_on_outlines_alone() {
    for (start, live) in [(0.1, true), (0.95, false)] {
        let mut t = unpainted("Own", 0.0);
        t.runs[0].style.size = 30.0;
        round(&mut t, start);
        let d = page(t, vec![AppearanceItem::Fill(fill(1.0))]);
        let svg = export(&d, &whole_page());
        assert_eq!((svg.contains("<text "), svg.contains("<textPath")), (live, live), "{start}: {svg}");
        assert_eq!(svg.matches("#ff0000").count(), 1, "{start}: {svg}");
        assert_eq!(svg.contains("aria-label=\"Own\""), !live, "{start}: {svg}");
        opens_alike(&svg, &d);
    }
}

/// Type that a reader would space, place or decorate differently keeps its own fill on the
/// outlines. The same type without the setting is written as text with that fill.
#[test]
fn type_a_reader_sets_differently_keeps_its_fill_on_outlines() {
    let open = |t: &mut TextObject, length: f64, start: f64| {
        let mut line = BezPath::new();
        line.move_to((20.0, 100.0));
        line.line_to((20.0 + length, 100.0));
        t.xf = Affine::IDENTITY;
        t.kind = TextKind::OnPath { path: PathData::from_bezpath(&line), start, end: None };
    };
    // A copy of Inter, which has contextual alternates.
    const ALTERNATING: &str = "SVGOwnPaintAlternating";
    for font in [optical_size_font(), conjunct_font(), named_copy(true, (ALTERNATING, "Regular", "1.0", ALTERNATING))] {
        vectorcraft_text::FontDb::global().add_font(font.expect("the test font builds"));
    }
    let alternating = |t: &mut TextObject, tracking: f64| {
        (t.runs[0].style.font_family, t.runs[0].style.tracking) = (ALTERNATING.into(), tracking);
    };
    // "fi" is one glyph in Source Serif 4, tracked by up to 55 too.
    let ligature = |t: &mut TextObject, tracking: f64| {
        t.runs[0].text = "fi".into();
        (t.runs[0].style.font_family, t.runs[0].style.tracking) = ("Source Serif 4".into(), tracking);
    };
    let two_sizes = |t: &mut TextObject, align: CharAlign| {
        let mut small = t.runs[0].clone();
        (small.style.size, small.style.char_align) = (10.0, align);
        t.runs.push(small);
    };
    // The Devanagari letter Ka.
    let ka = |t: &mut TextObject, composer: Composer| {
        (t.runs[0].text, t.runs[0].style.font_family) = ("\u{915}".into(), CONJUNCT_FAMILY.into());
        t.para.composer = composer;
    };
    type Change<'a> = &'a dyn Fn(&mut TextObject);
    let capitals = |t: &mut TextObject, text: &str, tracking: f64| {
        t.runs[0].text = text.into();
        (t.runs[0].style.all_caps, t.runs[0].style.tracking) = (true, tracking);
    };
    let cases: [(&str, bool, bool, Change); _] = [
        ("as it is", false, true, &|_| {}),
        ("fewer tspans", true, true, &|_| {}),
        ("fewer tspans, justified", true, false, &|t| t.para.justify = Justify::JustifyLeft),
        ("optical kerning", false, false, &|t| t.runs[0].style.optical_kerning = true),
        ("turned characters", false, false, &|t| t.runs[0].style.rotation = 10.0),
        ("whole-point advances", false, false, &|t| t.fractional_widths = false),
        ("on a closed path", false, true, &|t| round(t, 0.1)),
        ("underlined", false, false, &|t| t.runs[0].style.underline = true),
        ("struck through", false, false, &|t| t.runs[0].style.strikethrough = true),
        ("in a missing font", false, false, &|t| t.runs[0].style.font_family = "No Such Family".into()),
        ("in a missing style", false, false, &|t| t.runs[0].style.font_style = "No Such Style".into()),
        ("with a character its font lacks", false, false, &|t| t.runs[0].text = "O\u{6f22}".into()),
        ("with a tab", false, true, &|t| t.runs[0].text = "a\tb".into()),
        ("in All Caps", false, true, &|t| capitals(t, "Own", 0.0)),
        // All Caps shows "ß" as two characters, with the layout's tracking after them once.
        ("in All Caps that take more characters", false, true, &|t| capitals(t, "Maß", 0.0)),
        ("in letter-spaced All Caps that take more characters", false, false, &|t| capitals(t, "Maß", 20.0)),
        ("with a ligature", false, true, &|t| ligature(t, 0.0)),
        ("with a letter-spaced ligature", false, true, &|t| ligature(t, 20.0)),
        ("with contextual alternates", false, true, &|t| alternating(t, 0.0)),
        ("with letter-spaced contextual alternates", false, true, &|t| alternating(t, 20.0)),
        ("in two sizes", false, true, &|t| two_sizes(t, CharAlign::RomanBaseline)),
        ("in two sizes aligned by the em box", false, true, &|t| two_sizes(t, CharAlign::EmBoxCenter)),
        ("in two sizes aligned by the em box, fewer tspans", true, true, &|t| two_sizes(t, CharAlign::EmBoxCenter)),
        ("with an optical size", false, true, &|t| t.runs[0].style.font_family = OPTICAL_SIZE_FAMILY.into()),
        ("in a complex script", false, true, &|t| ka(t, Composer::EveryLine)),
        ("in an unshaped complex script", false, false, &|t| ka(t, Composer::StandardEveryLine)),
        // Readers hide the characters before an open path, as the layout does.
        ("from before an open path", false, true, &|t| open(t, 200.0, -0.1)),
        ("too long for its path", false, false, &|t| open(t, 40.0, 0.0)),
    ];
    for (name, fewer_tspans, live, change) in cases {
        let mut t = unpainted("Own", 0.0);
        t.runs[0].style.size = 30.0;
        change(&mut t);
        let svg = export(&page(t, vec![AppearanceItem::Fill(fill(1.0))]), &ExportOptions { fewer_tspans, ..whole_page() });
        assert_eq!(text_tag(&svg).contains(" fill=\"#ff0000\""), live, "{name}: {svg}");
        // The other paint of the file is on the outlines.
        assert_eq!(svg.matches("#ff0000").count(), 1, "{name}: {svg}");
    }
}

/// The own fill of type in a font that only the document has, from a file of its own, stays on the
/// outlines: no reader finds that font.
#[cfg(not(target_arch = "wasm32"))]
#[test]
fn an_own_fill_stays_on_outlines_in_a_font_of_the_document() {
    const FAMILY: &str = "SVGOwnPaintDocument";
    let dir = vectorcraft_testkit::temp_dir("svg-own-paint-document-font");
    let path = dir.join("Document.ttf");
    std::fs::write(&path, named_copy(false, (FAMILY, "Regular", "1.0", FAMILY)).unwrap()).unwrap();
    let db = vectorcraft_text::FontDb::global();
    assert!(db.use_document_fonts(u64::MAX, db.read_unloaded_file(&path, u64::MAX).faces));
    std::fs::remove_file(path).unwrap();
    let mut t = unpainted("Own", 0.0);
    t.runs[0].style.font_family = FAMILY.into();
    let svg = export(&page(t, vec![AppearanceItem::Fill(fill(1.0))]), &whole_page());
    db.release_document_fonts(u64::MAX);
    assert!(text_tag(&svg).contains(FAMILY) && text_tag(&svg).contains(" fill=\"none\""), "{svg}");
    assert!(svg.contains("<path") && svg.contains("#ff0000"), "{svg}");
}

/// Paint that text can't show as the canvas does stays on the glyph outlines, beside the text. An
/// item that is hidden or has no paint doesn't count.
#[test]
fn own_paint_that_text_cannot_show_stays_on_outlines() {
    let write = |items| export(&page(unpainted("HI", 200.0), items), &whole_page());
    let hidden = FillLayer { visible: false, blend: BlendMode::Multiply, ..fill(1.0) };
    let shown = write(vec![
        AppearanceItem::Fill(hidden),
        AppearanceItem::Fill(fill(1.0)),
        AppearanceItem::Stroke(StrokeLayer::new(Paint::None, 2.0)),
        AppearanceItem::Stroke(stroke(0.0)),
    ]);
    assert!(text_tag(&shown).contains(" fill=\"#ff0000\"") && !shown.contains("<path"), "{shown}");

    let stops = vec![GradientStop::new(0.0, Color::BLACK), GradientStop::new(1.0, Color::WHITE)];
    let gradient = Paint::Gradient(Box::new(GradientPaint::new(Gradient::new(GradientKind::Linear, stops))));
    let blurred = Effect { id: "blur.gaussian".into(), params: serde_json::json!({ "radius": 2 }), visible: true };
    let dash = Some(Dash { pattern: vec![4.0, 2.0], ..Default::default() });
    let one = |f: FillLayer| vec![AppearanceItem::Fill(f)];
    let line = |s: StrokeLayer| vec![AppearanceItem::Stroke(s)];
    for (name, items) in [
        ("two fills", vec![AppearanceItem::Fill(fill(1.0)), AppearanceItem::Fill(fill(0.5))]),
        ("a gradient", one(FillLayer::new(gradient))),
        ("a blend mode", one(FillLayer { blend: BlendMode::Multiply, ..fill(1.0) })),
        ("an effect", one(FillLayer { effects: vec![blurred], ..fill(1.0) })),
        ("a see-through fill under a stroke", vec![AppearanceItem::Fill(fill(0.5)), AppearanceItem::Stroke(stroke(2.0))]),
        (
            "a fill under a see-through stroke",
            vec![AppearanceItem::Fill(fill(1.0)), AppearanceItem::Stroke(StrokeLayer { opacity: 0.5, ..stroke(2.0) })],
        ),
        ("a dashed stroke", line(StrokeLayer { dash, ..stroke(2.0) })),
        ("an outside stroke", line(StrokeLayer { align: StrokeAlign::Outside, ..stroke(2.0) })),
    ] {
        let svg = write(items);
        assert!(text_tag(&svg).contains(" fill=\"none\"") && !text_tag(&svg).contains(" stroke="), "{name}: {svg}");
        assert!(svg.contains("<path"), "{name}: {svg}");
    }
    // Painted characters keep their paint, with the object's own fill over them.
    let mut painted = unpainted("HI", 200.0);
    painted.runs[0].style.fill = Paint::solid(Color::rgb8(0, 255, 0));
    let svg = export(&page(painted, vec![AppearanceItem::Fill(fill(0.5))]), &whole_page());
    assert!(text_tag(&svg).contains(" fill=\"#00ff00\"") && svg.contains("<path"), "{svg}");
    // So does type exported as outlines.
    let opts = ExportOptions { outline_text: true, ..whole_page() };
    let svg = export(&page(unpainted("HI", 200.0), vec![AppearanceItem::Fill(fill(1.0))]), &opts);
    assert!(!svg.contains("<text") && svg.contains("#ff0000"), "{svg}");
}

/// [`unpainted`] type with red characters.
fn filled(text: &str, tracking: f64) -> TextObject {
    let mut t = unpainted(text, tracking);
    t.runs[0].style.fill = red();
    t
}

/// A half opaque object `t` alone on a page, the first `below` of its own `items` under its characters.
fn page_below(t: TextObject, items: Vec<AppearanceItem>, below: usize) -> Document {
    let mut d = page(t, items);
    let n = d.node_mut_at(&[0, 0]).unwrap();
    n.appearance.set_contents_at(below);
    n.opacity = 0.5;
    d
}

/// The characters of `t` that show, each with its fill.
fn fills(t: &TextObject) -> Vec<(char, Paint)> {
    t.runs.iter().flat_map(|r| r.text.chars().filter(|c| !c.is_whitespace()).map(move |c| (c, r.style.fill.clone()))).collect()
}

/// Assert that `n` has `own` alone, under its characters.
fn assert_under(n: &Node, own: &StrokeLayer, name: &str) {
    assert_eq!(n.appearance.contents_at(), 1, "{name}");
    let [AppearanceItem::Stroke(s)] = &n.appearance.items[..] else { panic!("{name}: {:?}", n.appearance.items) };
    assert_eq!((&s.paint, s.cap, s.join, s.opacity), (&own.paint, own.cap, own.join, 1.0), "{name}");
    assert!((s.width - own.width).abs() < 1e-3, "{name}: {}", s.width);
    if own.join == LineJoin::Miter {
        assert_eq!(s.miter_limit, own.miter_limit, "{name}");
    }
}

/// Assert that the characters of `n`, the type `t`, have the stroke `own`, and `n` no paint of its own.
fn assert_over(n: &Node, t: &TextObject, own: &StrokeLayer, name: &str) {
    assert!(n.appearance.items.is_empty(), "{name}: {:?}", n.appearance.items);
    let scale = t.xf.determinant().abs().sqrt();
    for r in t.runs.iter().filter(|r| !r.text.trim().is_empty()) {
        let s = r.style.stroke_layer();
        assert_eq!((&s.paint, s.cap, s.join), (&own.paint, own.cap, own.join), "{name}, {:?}", r.text);
        assert!((s.width * scale - own.width).abs() < 1e-3, "{name}, {:?}: {}", r.text, s.width);
        if own.join == LineJoin::Miter {
            assert_eq!(s.miter_limit, own.miter_limit, "{name}, {:?}", r.text);
        }
    }
}

/// Filled characters with the object's own stroke under or over them are text with that stroke. A
/// stroke under them opens as the object's, and one over them as the characters'.
#[test]
fn an_own_stroke_of_filled_characters_is_the_stroke_of_the_text() {
    let green = Paint::solid(Color::rgb8(0, 160, 0));
    let with = |change: &dyn Fn(&mut TextObject)| {
        let mut t = filled("HI", 200.0);
        change(&mut t);
        t
    };
    let second = |t: &mut TextObject, size: f64, fill: &Paint| {
        let mut run = t.runs[0].clone();
        (run.style.size, run.style.fill) = (size, fill.clone());
        t.runs.push(run);
    };
    let small = |t: &mut TextObject| t.runs[0].style.size = 30.0;
    let on_path = with(&|t| {
        small(t);
        let mut line = BezPath::new();
        line.move_to((20.0, 100.0));
        line.curve_to((100.0, 40.0), (200.0, 40.0), (280.0, 100.0));
        t.xf = Affine::IDENTITY;
        t.kind = TextKind::OnPath { path: PathData::from_bezpath(&line), start: 0.0, end: None };
    });
    let in_area = with(&|t| {
        t.runs[0].text = "HI HI".into();
        t.xf = Affine::translate((20.0, 20.0));
        t.kind = TextKind::Area { frame: shapes::rectangle(Rect::new(0.0, 0.0, 160.0, 160.0)) };
    });
    let doubled = with(&|t| {
        small(t);
        t.xf *= Affine::scale(2.0);
    });
    let miter = StrokeLayer { join: LineJoin::Miter, miter_limit: 2.0, ..stroke(4.0) };
    let bevel = StrokeLayer { join: LineJoin::Bevel, cap: LineCap::Square, ..stroke(4.0) };
    // The path type runs along is the only one in its file.
    for (name, t, own, paths) in [
        ("one line", filled("HI", 200.0), stroke(4.0), 0),
        ("two lines", filled("HI\nIH", 200.0), stroke(4.0), 0),
        ("two fills", with(&|t| second(t, 60.0, &green)), stroke(4.0), 0),
        ("a run without a fill", with(&|t| second(t, 60.0, &Paint::None)), stroke(4.0), 0),
        ("two sizes", with(&|t| second(t, 30.0, &green)), stroke(4.0), 0),
        ("in an area", in_area, stroke(4.0), 0),
        ("on a path", on_path, stroke(2.0), 1),
        ("scaled", doubled, stroke(4.0), 0),
        ("a miter join", filled("HI", 200.0), miter, 0),
        ("a bevel join and a cap", filled("HI", 200.0), bevel, 0),
    ] {
        let written = fills(&t);
        for below in [1, 0] {
            let name = format!("{name}, {below} below");
            let d = page_below(t.clone(), vec![AppearanceItem::Stroke(own.clone())], below);
            let svg = export(&d, &whole_page());
            let tag = text_tag(&svg);
            assert!(tag.contains(" fill=\"#ff0000\"") && tag.contains(" stroke=\"#0000ff\""), "{name}: {svg}");
            assert_eq!(svg.contains("paint-order"), below == 1, "{name}: {svg}");
            assert_eq!(svg.matches("<path").count(), paths, "{name}: {svg}");
            let (n, opened) = only_type(&opens_alike(&svg, &d));
            if below == 1 {
                assert_under(&n, &own, &name);
                assert!(!opened.runs.iter().any(|r| r.style.has_stroke()), "{name}");
            } else {
                assert_over(&n, &opened, &own, &name);
            }
            assert_eq!((&fills(&opened), n.opacity), (&written, 0.5), "{name}");
        }
    }
}

/// The text written for an opened file is that of the file, in every styling.
#[test]
fn filled_characters_over_an_own_stroke_are_written_the_same_again() {
    let element = |svg: &str| {
        let from = svg.find("<text ").unwrap_or_else(|| panic!("{svg}"));
        svg[from..from + svg[from..].find("</text>").unwrap()].to_string()
    };
    for styling in [Styling::PresentationAttributes, Styling::InlineStyle, Styling::StyleEntities, Styling::InternalCss] {
        for text in ["HI", "HI\nIH"] {
            let name = format!("{styling:?}, {text:?}");
            let opts = ExportOptions { styling, ..whole_page() };
            let own = stroke(4.0);
            let svg = export(&page_below(filled(text, 200.0), vec![AppearanceItem::Stroke(own.clone())], 1), &opts);
            assert!(!svg.contains("<path"), "{name}: {svg}");
            let back = import(&svg).unwrap();
            assert_under(&only_type(&back).0, &own, &name);
            assert_eq!(element(&export(&back, &opts)), element(&svg), "{name}");
        }
    }
}

/// An own stroke that text can't show under or over its filled characters as the canvas does stays
/// on the glyph outlines, beside the filled text.
#[test]
fn an_own_stroke_that_text_cannot_show_with_its_fill_stays_on_outlines() {
    let line = |s: StrokeLayer| vec![AppearanceItem::Stroke(s)];
    let write = |t: TextObject, items: Vec<AppearanceItem>, below: usize, profile: Profile| {
        let d = page_below(t, items, below);
        let svg = export(&d, &ExportOptions { profile, ..whole_page() });
        (svg, d)
    };
    // Items that paint nothing don't count, below or above the characters.
    let hidden = AppearanceItem::Fill(FillLayer { visible: false, ..fill(1.0) });
    let items = [hidden, AppearanceItem::Stroke(stroke(4.0)), AppearanceItem::Stroke(stroke(0.0))];
    for (below, under) in [(0, false), (1, false), (2, true), (3, true)] {
        let (svg, _) = write(filled("HI", 200.0), items.to_vec(), below, Profile::Svg11);
        assert!(text_tag(&svg).contains(" stroke=\"#0000ff\"") && !svg.contains("<path"), "{below}: {svg}");
        assert_eq!(svg.contains(" paint-order=\"stroke\""), under, "{below}: {svg}");
    }

    let gradient = || {
        let stops = vec![GradientStop::new(0.0, Color::BLACK), GradientStop::new(1.0, Color::WHITE)];
        Paint::Gradient(Box::new(GradientPaint::new(Gradient::new(GradientKind::Linear, stops))))
    };
    let blurred = Effect { id: "blur.gaussian".into(), params: serde_json::json!({ "radius": 2 }), visible: true };
    let dash = Some(Dash { pattern: vec![4.0, 2.0], ..Default::default() });
    let profile = Some(WidthProfile { points: vec![(0.0, 1.0, 1.0), (1.0, 0.2, 0.2)] });
    let with = |change: &dyn Fn(&mut CharStyle)| {
        let mut t = filled("HI", 200.0);
        change(&mut t.runs[0].style);
        t
    };
    let plain = || filled("HI", 200.0);
    let mut close_lines = filled("HI\nHI", 200.0);
    close_lines.runs[0].style.leading = Some(30.0);
    for (name, t, items, below) in [
        ("overlapping glyphs", filled("HH", -300.0), line(stroke(4.0)), 1),
        ("a stroke that reaches the next glyph", plain(), line(stroke(60.0)), 1),
        ("lines that meet", close_lines, line(stroke(4.0)), 1),
        ("two strokes", plain(), vec![AppearanceItem::Stroke(stroke(8.0)), AppearanceItem::Stroke(stroke(4.0))], 1),
        ("with a fill below", plain(), vec![AppearanceItem::Fill(fill(1.0)), AppearanceItem::Stroke(stroke(4.0))], 2),
        ("with a fill above", plain(), vec![AppearanceItem::Stroke(stroke(4.0)), AppearanceItem::Fill(fill(0.5))], 1),
        ("see-through", plain(), line(StrokeLayer { opacity: 0.5, ..stroke(4.0) }), 1),
        ("a gradient", plain(), line(StrokeLayer { paint: gradient(), ..stroke(4.0) }), 1),
        ("a blend mode", plain(), line(StrokeLayer { blend: BlendMode::Multiply, ..stroke(4.0) }), 1),
        ("an effect", plain(), line(StrokeLayer { effects: vec![blurred], ..stroke(4.0) }), 1),
        ("dashed", plain(), line(StrokeLayer { dash, ..stroke(4.0) }), 1),
        ("outside", plain(), line(StrokeLayer { align: StrokeAlign::Outside, ..stroke(4.0) }), 1),
        ("a width profile", plain(), line(StrokeLayer { profile, ..stroke(4.0) }), 1),
        ("characters with a gradient", with(&|st| st.fill = gradient()), line(stroke(4.0)), 1),
        ("characters with a stroke", with(&|st| (st.stroke, st.stroke_width) = (red(), 1.0)), line(stroke(4.0)), 1),
        ("turned characters", with(&|st| st.rotation = 10.0), line(stroke(4.0)), 1),
        ("underlined", with(&|st| st.underline = true), line(stroke(4.0)), 1),
    ] {
        // As listed, and with every item over the characters.
        for below in [below, 0] {
            let (svg, _) = write(t.clone(), items.clone(), below, Profile::Svg11);
            assert!(svg.contains("<path"), "{name}, {below} below: {svg}");
            // Only the outlines over the characters with a fill above their stroke paint the stroke first.
            assert_eq!(svg.contains("paint-order"), (name, below) == ("with a fill above", 0), "{name}, {below} below: {svg}");
            let tag = text_tag(&svg);
            assert!(!tag.contains("paint-order"), "{name}, {below} below: {svg}");
            assert!(!tag.contains(" fill=\"none\"") && !tag.contains(" stroke=\"#0000ff\""), "{name}, {below} below: {svg}");
        }
    }
    for below in [1, 0] {
        // Overlapping glyphs keep their fills whole over the stroke, and the stroke whole over their fills.
        let (svg, d) = write(filled("HH", -300.0), line(stroke(4.0)), below, Profile::Svg11);
        opens_alike(&svg, &d);
        let (svg, _) = write(plain(), line(stroke(4.0)), below, Profile::Tiny12);
        assert!(!text_tag(&svg).contains(" stroke=\"#0000ff\"") && svg.contains("<path"), "{below} below: {svg}");
        assert!(!svg.contains("paint-order"), "{below} below: {svg}");
    }
}
