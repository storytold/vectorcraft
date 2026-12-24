//! Colour bitmap glyphs (emoji): outlined text writes their images; live text leaves them to the
//! viewer, and embedded fonts don't carry them.

use craft_geom::{Affine, Point};
use skrifa::raw::TableProvider;
use vectorcraft_doc::color::{Color, Paint};
use vectorcraft_doc::{CharStyle, Document, Node, NodeKind, TextObject};
use vectorcraft_svg::{ExportOptions, export_full};
use vectorcraft_testkit::format::base64_decode;
use vectorcraft_text::test_fonts::{COLOUR_CHAR, colour_bitmap_family, colour_bitmap_font};

/// [`COLOUR_CHAR`] and an outline glyph in the `CBDT` test font, 24 pt.
fn doc() -> Document {
    vectorcraft_text::FontDb::global().add_font(colour_bitmap_font(false).unwrap());
    let mut d = Document::new(200.0, 100.0);
    let st = CharStyle { font_family: colour_bitmap_family(false).into(), size: 24.0, ..CharStyle::default() };
    let mut n =
        Node::new(vectorcraft_doc::NodeId(0), NodeKind::Text(Box::new(TextObject::point(Point::new(10.0, 50.0), &format!("{COLOUR_CHAR}F"), st))));
    n.id = d.alloc_id();
    let l = d.layers[0].id;
    d.insert(Some(l), 0, n).unwrap();
    d
}

#[test]
fn outlined_text_writes_bitmap_glyphs_as_images() {
    let svg = export_full(&doc(), &ExportOptions { outline_text: true, ..Default::default() }, None).svg;
    assert_eq!(svg.matches("<image ").count(), 1, "{svg}");
    assert!(svg.contains("width=\"16\" height=\"16\"") && svg.contains("xlink:href=\"data:image/png;base64,"), "{svg}");
    assert!(svg.contains("<path"), "the other glyph is an outline");
}

/// A bitmap glyph set three times is one image in the file, drawn three times.
#[test]
fn repeated_bitmap_glyphs_share_one_image() {
    let mut d = doc();
    let id = d.layers[0].editing_children()[0].id;
    let NodeKind::Text(t) = &mut d.node_mut(id).unwrap().kind else { panic!("expected text") };
    t.runs[0].text = COLOUR_CHAR.to_string().repeat(3);
    let svg = export_full(&d, &ExportOptions { outline_text: true, ..Default::default() }, None).svg;
    assert_eq!((svg.matches("data:image/png;base64,").count(), svg.matches("<use ").count()), (1, 3), "{svg}");
    let back = vectorcraft_svg::import(&svg).unwrap();
    let mut placed = vec![];
    back.visit_images(|_, im| placed.push(im.xf.as_coeffs()[4]));
    assert_eq!(placed.len(), 3);
    assert!(placed.windows(2).all(|x| x[0] < x[1]), "each in its place: {placed:?}");
}

#[test]
fn scaled_stroked_type_keeps_its_bitmap_glyph_transform() {
    for (size, scale) in [(19.37, 0.0001), (0.014, 1000.0)] {
        let mut d = doc();
        let id = d.layers[0].editing_children()[0].id;
        let NodeKind::Text(type_object) = &mut d.node_mut(id).unwrap().kind else { panic!("expected text") };
        type_object.xf *= Affine::scale(scale);
        type_object.runs[0].style.size = size;
        type_object.runs[0].style.stroke = Paint::solid(Color::BLACK);
        type_object.runs[0].style.stroke_width = size * 0.1;
        let layout = vectorcraft_text::layout(vectorcraft_text::FontDb::global(), type_object);
        let (_, image_xf) = layout.glyphs.iter().find_map(|glyph| glyph.placed_image()).expect("a bitmap glyph");
        let expected = (type_object.xf * image_xf).as_coeffs();
        let svg = export_full(&d, &ExportOptions { outline_text: true, ..Default::default() }, None).svg;
        let image = svg.split("<image ").nth(1).unwrap().split('>').next().unwrap();
        let xf = image.split("transform=\"matrix(").nth(1).unwrap().split(')').next().unwrap();
        let actual: Vec<_> = xf.split_whitespace().map(|value| value.parse::<f64>().unwrap()).collect();
        assert_eq!(actual.as_slice(), expected.as_slice(), "{scale}: {image}");
    }
}

#[test]
fn embedded_fonts_leave_bitmap_glyphs_to_the_viewer() {
    let out = export_full(&doc(), &ExportOptions { embed_fonts: true, ..Default::default() }, None);
    let data = out.svg.split("base64,").nth(1).unwrap().split(')').next().unwrap();
    let font = base64_decode(data).unwrap();
    let cmap = skrifa::FontRef::new(&font).unwrap().cmap().unwrap();
    assert!(cmap.map_codepoint('F').is_some());
    assert!(cmap.map_codepoint(COLOUR_CHAR).is_none(), "its subset would hold no bitmap");
    assert!(out.warnings.iter().any(|w| w.contains("emoji")), "{:?}", out.warnings);
    assert!(out.svg.contains(&format!("{COLOUR_CHAR}F")), "the character stays text");
}

/// `text` in the COLR test font (v1 or v0), 24 pt, filled blue.
fn colr_doc(v1: bool, text: impl std::fmt::Display) -> Document {
    use vectorcraft_text::test_fonts::{colr_family, colr_font};
    vectorcraft_text::FontDb::global().add_font(colr_font(v1).unwrap());
    let mut d = Document::new(200.0, 100.0);
    let fill = vectorcraft_doc::color::Paint::solid(vectorcraft_doc::color::Color::rgb8(0, 0, 255));
    let st = CharStyle { font_family: colr_family(v1).into(), size: 24.0, fill, ..CharStyle::default() };
    let n = Node::new(d.alloc_id(), NodeKind::Text(Box::new(TextObject::point(Point::new(10.0, 50.0), &text.to_string(), st))));
    let l = d.layers[0].id;
    d.insert(Some(l), 0, n).unwrap();
    d
}

#[test]
fn outlined_text_writes_colr_glyphs_as_vector_art() {
    let svg = export_full(&colr_doc(true, COLOUR_CHAR), &ExportOptions { outline_text: true, ..Default::default() }, None).svg;
    assert!(!svg.contains("<image "), "{svg}");
    assert!(svg.contains("<linearGradient") && svg.contains("<radialGradient"), "{svg}");
    assert!(svg.contains("<clipPath"), "the clip box: {svg}");
    assert!(svg.contains("mix-blend-mode:multiply") || svg.contains("mix-blend-mode: multiply"), "{svg}");
    let v0 = export_full(&colr_doc(false, COLOUR_CHAR), &ExportOptions { outline_text: true, ..Default::default() }, None).svg;
    assert!(v0.contains("#f00") || v0.contains("#ff0000"), "the red layer: {v0}");
    assert!(v0.contains("#00f") || v0.contains("#0000ff"), "the foreground layer in the fill: {v0}");
}

#[test]
fn outlined_text_writes_a_sweep_glyph_as_its_image() {
    use vectorcraft_text::test_fonts::COLR_SWEEP_CHAR;
    let svg = export_full(&colr_doc(true, COLR_SWEEP_CHAR), &ExportOptions { outline_text: true, ..Default::default() }, None).svg;
    assert_eq!(svg.matches("<image ").count(), 1, "{svg}");
}

#[test]
fn embedded_fonts_leave_colr_glyphs_to_the_viewer() {
    let out = export_full(&colr_doc(false, COLOUR_CHAR), &ExportOptions { embed_fonts: true, ..Default::default() }, None);
    assert!(!out.svg.contains("base64,"), "no subset without its colour layers: {}", out.svg);
    assert!(out.warnings.iter().any(|w| w.contains("emoji")), "{:?}", out.warnings);
    assert!(out.svg.contains(COLOUR_CHAR), "the character stays text");
}

/// Outlined text stacks as the canvas paints type: a run's colour glyphs under its paint, so a
/// plain character set over a colour one stays on top.
#[test]
fn outlined_colour_glyphs_stay_under_their_runs_paint() {
    let outlined = ExportOptions { outline_text: true, ..Default::default() };
    let svg = export_full(&doc(), &outlined, None).svg;
    assert!(svg.find("<image ").unwrap() < svg.find("<path").unwrap(), "the emoji, then the run: {svg}");
    let mut d = colr_doc(false, format!("{COLOUR_CHAR}F"));
    let id = d.layers[0].editing_children()[0].id;
    let NodeKind::Text(t) = &mut d.node_mut(id).unwrap().kind else { panic!("expected text") };
    t.xf *= Affine::scale_non_uniform(2.0, 1.0);
    let svg = export_full(&d, &outlined, None).svg;
    let first = &svg[svg.find("<path").unwrap()..];
    let first = &first[..=first.find('>').unwrap()];
    assert!(first.contains("f00"), "the red layer first: {svg}");

    let NodeKind::Text(t) = &mut d.node_mut(id).unwrap().kind else { panic!("expected text") };
    t.runs[0].style.stroke = Paint::solid(Color::BLACK);
    t.runs[0].style.stroke_width = 1.0;
    let stroked = export_full(&d, &outlined, None).svg;
    let art = stroked.find("<path").unwrap();
    assert!(stroked[art..].starts_with(first), "{stroked}");
    assert!(art < stroked.find("<g transform=\"matrix(").unwrap(), "{stroked}");
}
