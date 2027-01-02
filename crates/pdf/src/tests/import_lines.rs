//! What a file's lines of type were (#508): the layer art ending a group's marked content belongs
//! to, layers ordered as the pages mark them, a stroke written as stroked glyph outlines, spaces
//! read from wide gaps, and lines wrapped in a frame rebuilt as area type.

use craft_geom::{Affine, Rect, shapes};
use kurbo::{BezPath, PathEl, Point, Shape};
use serde_json::json;
use vectorcraft_color::{Color, Paint};
use vectorcraft_doc::{AppearanceItem, CharStyle, Document, Justify, Node, NodeKind, TextKind, TextObject};
use vectorcraft_testkit::pdf::{PdfPage, first_extra, pdf_with_catalog};

use crate::*;

const HELVETICA: &str = "/Font << /F1 << /Type /Font /Subtype /Type1 /BaseFont /Helvetica >> >>";

/// Groups "A" and "B" (A painted first) for a file of `pages` pages, and the catalog entries.
fn groups(pages: usize) -> ([String; 2], String, String) {
    let (a, b) = (first_extra(pages), first_extra(pages) + 1);
    let objs = ["<< /Type /OCG /Name (A) >>".to_string(), "<< /Type /OCG /Name (B) >>".to_string()];
    let catalog = format!("/OCProperties << /OCGs [{a} 0 R {b} 0 R] /D << /Order [{b} 0 R {a} 0 R] >> >> ");
    let resources = format!("/Properties << /MC0 {a} 0 R /MC1 {b} 0 R >> {HELVETICA}");
    (objs, catalog, resources)
}

/// A file of 100 × 100 pt pages drawing `contents`, with groups A (`/MC0`) and B (`/MC1`).
fn layered(contents: &[&str]) -> Document {
    let (objs, catalog, resources) = groups(contents.len());
    let pages: Vec<PdfPage> = contents.iter().map(|c| PdfPage { resources: resources.clone(), ..PdfPage::new(100.0, 100.0, c) }).collect();
    import(&pdf_with_catalog(&pages, &[&objs[0], &objs[1]], &catalog, None)).unwrap()
}

/// The layers' names, bottom first, and the kinds of their art.
fn layers(d: &Document) -> Vec<(String, Vec<&'static str>)> {
    let kind = |n: &std::sync::Arc<Node>| match n.kind {
        NodeKind::Text(_) => "text",
        NodeKind::Group { .. } => "group",
        _ => "path",
    };
    d.layers.iter().map(|l| (l.name.clone().unwrap_or_default(), l.children().map_or(vec![], |c| c.iter().map(kind).collect()))).collect()
}

fn texts(d: &Document) -> Vec<TextObject> {
    let mut v = vec![];
    d.walk(|n| {
        if let NodeKind::Text(t) = &n.kind {
            v.push((**t).clone());
        }
    });
    v
}

fn named(layers: &[(&str, &[&'static str])]) -> Vec<(String, Vec<&'static str>)> {
    layers.iter().map(|(n, k)| (n.to_string(), k.to_vec())).collect()
}

#[test]
fn type_ending_a_layers_marked_content_stays_in_its_layer() {
    // The line is still being gathered when the group's sequence ends.
    let d = layered(&["/OC /MC0 BDC 0 0 1 rg 0 0 10 10 re f BT /F1 12 Tf 10 50 Td (Lead) Tj ET EMC /OC /MC1 BDC EMC"]);
    assert_eq!(layers(&d), named(&[("A", &["path", "text"]), ("B", &[])]));
}

#[test]
fn a_clip_ending_in_a_later_group_stays_with_its_art() {
    // The clip opens in A, its art is drawn in A, and it closes after B's (empty) sequence.
    let d = layered(&["/OC /MC0 BDC q 0 0 50 50 re W n 1 0 0 rg 40 40 20 20 re f EMC /OC /MC1 BDC EMC Q"]);
    assert_eq!(layers(&d), named(&[("A", &["group"]), ("B", &[])]));
}

#[test]
fn layers_stack_as_the_pages_mark_them_when_one_first_paints_on_a_later_page() {
    // A, the bottom layer, is empty on page 1 and has art on page 2 only.
    let d = layered(&["/OC /MC0 BDC EMC /OC /MC1 BDC 1 0 0 rg 0 0 10 10 re f EMC", "/OC /MC0 BDC 0 0 1 rg 0 0 10 10 re f EMC /OC /MC1 BDC EMC"]);
    assert_eq!(layers(&d), named(&[("A", &["path"]), ("B", &["path"])]));
    // A group marked with no art on any page is an empty layer in its place.
    let d = layered(&["/OC /MC0 BDC EMC /OC /MC1 BDC 1 0 0 rg 0 0 10 10 re f EMC"]);
    assert_eq!(layers(&d), named(&[("A", &[]), ("B", &["path"])]));
}

/// A 100 × 100 pt page drawing `content` in Helvetica.
fn page(content: &str) -> Vec<u8> {
    vectorcraft_testkit::pdf::pdf(&[PdfPage { resources: HELVETICA.into(), ..PdfPage::new(100.0, 100.0, content) }], None)
}

/// The outline of glyph `c` drawn at 24 pt from (x, y up), as it comes in (y down).
fn glyph_path(c: char, x: f64, y: f64) -> BezPath {
    let opts = ImportOptions { text_as: TextAs::Outlines, ..Default::default() };
    let d = import_with_report(&page(&format!("BT /F1 24 Tf {x} {y} Td ({c}) Tj ET")), &opts).unwrap().document;
    let mut p: Option<BezPath> = None;
    d.walk(|n| {
        if let NodeKind::Path { path, .. } = &n.kind {
            p = Some(path.to_bezpath());
        }
    });
    p.unwrap()
}

/// [`glyph_path`] in PDF operators (y up), stroked.
fn outline(c: char, x: f64, y: f64) -> String {
    outline_under(c, x, y, 1.0)
}

/// [`outline`] to be drawn under a matrix that stretches `wide` times across.
pub(super) fn outline_under(c: char, x: f64, y: f64, wide: f64) -> String {
    let pt = |q: Point| format!("{:.3} {:.3}", q.x / wide, 100.0 - q.y);
    let ops: String = glyph_path(c, x, y)
        .elements()
        .iter()
        .map(|e| match e {
            PathEl::MoveTo(a) => format!("{} m ", pt(*a)),
            PathEl::LineTo(a) => format!("{} l ", pt(*a)),
            PathEl::QuadTo(a, b) => format!("{} {} {} c ", pt(*a), pt(*b), pt(*b)),
            PathEl::CurveTo(a, b, c) => format!("{} {} {} c ", pt(*a), pt(*b), pt(*c)),
            PathEl::ClosePath => "h ".into(),
        })
        .collect();
    ops + "S "
}

#[test]
fn a_stroke_written_as_stroked_glyph_outlines_is_the_types_stroke() {
    // "Hi": the H is 722 units wide in Helvetica.
    let strokes = format!("0 0 1 RG 0.5 w {}{}", outline('H', 10.0, 50.0), outline('i', 10.0 + 0.722 * 24.0, 50.0));
    let text = "BT 1 0 0 rg /F1 24 Tf 10 50 Td (Hi) Tj ET ";
    for (content, below) in [(format!("{text}{strokes}"), false), (format!("{strokes}{text}"), true)] {
        let d = import(&page(&content)).unwrap();
        let art = d.layers[0].children().unwrap();
        assert_eq!(art.len(), 1, "one object: {art:?}");
        let NodeKind::Text(t) = &art[0].kind else { panic!("{:?}", art[0].kind) };
        assert_eq!(t.plain_text(), "Hi");
        assert_eq!(t.first_style().fill.color(), Some(Color::rgb(1.0, 0.0, 0.0)));
        let ap = &art[0].appearance;
        let [AppearanceItem::Stroke(st)] = ap.items.as_slice() else { panic!("{ap:?}") };
        assert_eq!(st.paint.color(), Some(Color::rgb(0.0, 0.0, 1.0)));
        assert!((st.width - 0.5).abs() < 1e-6);
        assert_eq!(ap.contents_at(), usize::from(below), "a stroke drawn first paints below the characters");
    }
    // A stroke that isn't on the glyphs stays a path.
    let d = import(&page(&format!("{text}0 0 1 RG 0.5 w {}", outline('H', 40.0, 50.0)))).unwrap();
    assert_eq!(d.layers[0].children().unwrap().len(), 2);
}

/// A stroked frame with the bounds of a glyph's ink is not the glyph's stroke: it stays a path, drawn
/// over or under the type, in the type's color or another, within the page and where its stroke
/// alone reaches past the edge.
#[test]
fn a_frame_around_a_glyph_is_not_the_types_stroke() {
    for y in [50.0, 0.1] {
        let b = glyph_path('H', 10.0, y).bounding_box();
        let frame = format!("0.5 w {:.3} {:.3} {:.3} {:.3} re S ", b.x0, 100.0 - b.y1, b.width(), b.height());
        let text = format!("BT 1 0 0 rg /F1 24 Tf 10 {y} Td (H) Tj ET ");
        for color in ["0 0 1 RG", "1 0 0 RG"] {
            for content in [format!("{text}{color} {frame}"), format!("{color} {frame}{text}")] {
                let (mut stroked, mut types) = (vec![], vec![]);
                import(&page(&content)).unwrap().walk(|n| match &n.kind {
                    NodeKind::Path { path, clipping: false, .. } => stroked.push(path.to_bezpath().bounding_box()),
                    NodeKind::Text(_) => types.push(n.appearance.items.len()),
                    _ => {}
                });
                assert_eq!(types, [0], "the type has no stroke of its own: {content}");
                assert_eq!(stroked.len(), 1, "the frame stays: {content}");
                assert!((stroked[0].x0 - b.x0).abs() < 0.01 && (stroked[0].y1 - b.y1).abs() < 0.01, "{:?}: {content}", stroked[0]);
            }
        }
    }
}

/// Type across two artboards that touch, over its stroke, in a layer that holds the art of both
/// pages: each page draws it at the same place, clipped to the page, and keeps its own stroke.
#[test]
fn type_across_two_pages_of_a_layer_keeps_its_stroke_on_each() {
    let on_page = |x: f64| format!("/OC /MC0 BDC 0 0 1 RG 0.5 w {}BT 1 0 0 rg /F1 24 Tf {x} 50 Td (H) Tj ET EMC", outline('H', x, 50.0));
    let (objs, catalog, resources) = groups(2);
    let pages = [90.0, -10.0].map(|x| PdfPage { resources: resources.clone(), ..PdfPage::new(100.0, 100.0, &on_page(x)) });
    let bytes = pdf_with_catalog(&pages, &[&objs[0], &objs[1]], &catalog, None);
    let d = import_with_report(&bytes, &ImportOptions { artboard_gap: 0.0, ..Default::default() }).unwrap().document;
    let art = d.layers[0].children().unwrap();
    assert_eq!(art.len(), 2, "one object for each page: {art:?}");
    for n in art {
        let NodeKind::Group { children, clip: true } = &n.kind else { panic!("clipped to its page: {:?}", n.kind) };
        assert!(matches!(children[1].kind, NodeKind::Text(_)), "{children:?}");
        let ap = &children[1].appearance;
        assert!(matches!(ap.items.as_slice(), [AppearanceItem::Stroke(_)]), "{ap:?}");
        assert_eq!(ap.contents_at(), 1, "the stroke stays below the characters");
    }
}

/// A `.ai` page moved right in the row, so its art past the artboard clears the page before it
/// (#1528), still has the stroke drawn on its type's glyphs read as the type's stroke.
#[test]
fn a_stroke_on_the_type_of_a_moved_ai_page_is_still_the_types_stroke() {
    let ai = "/PieceInfo << /Illustrator << /Private << /AIPrivateData1 7 /NumBlock 1 >> >> >>";
    let content = format!(
        "0 g -70 10 80 20 re f BT 1 0 0 rg /F1 24 Tf 10 50 Td (Hi) Tj ET 0 0 1 RG 0.5 w {}{}",
        outline('H', 10.0, 50.0),
        outline('i', 10.0 + 0.722 * 24.0, 50.0)
    );
    let pages = [("0 g 10 10 20 20 re f", String::new()), (content.as_str(), HELVETICA.to_string())].map(|(c, resources)| PdfPage {
        entries: ai.into(),
        resources,
        ..PdfPage::new(100.0, 100.0, c)
    });
    let d = import(&vectorcraft_testkit::pdf::pdf(&pages, None)).unwrap();
    assert!(d.artboards[1].rect.x0 > d.artboards[0].rect.x1 + 36.0 + 1.0, "page 2 moved: {:?}", d.artboards);
    let art = d.layers[1].children().unwrap();
    assert_eq!(art.len(), 2, "the note and the type: {art:?}");
    assert!(matches!(art[1].appearance.items.as_slice(), [AppearanceItem::Stroke(_)]), "{:?}", art[1].appearance);
}

/// So does type whose glyphs are stroked under a matrix that stretches: it takes the stroke of the
/// mean weight, on a page that stays where it is and on one that moves right.
#[test]
fn a_stretched_stroke_on_the_types_glyphs_is_the_types_stroke() {
    let strokes = outline_under('H', 10.0, 50.0, 2.25) + &outline_under('i', 10.0 + 0.722 * 24.0, 50.0, 2.25);
    let content = format!("BT 1 0 0 rg /F1 24 Tf 10 50 Td (Hi) Tj ET q 2.25 0 0 1 0 0 cm 0 0 1 RG 0.5 w {strokes}Q");
    let types_stroke = |art: &Node| {
        assert!(matches!(&art.kind, NodeKind::Text(t) if t.plain_text() == "Hi"), "{art:?}");
        let [AppearanceItem::Stroke(st)] = art.appearance.items.as_slice() else { panic!("{:?}", art.appearance) };
        assert!(st.paint.color() == Some(Color::rgb(0.0, 0.0, 1.0)) && (st.width - 0.75).abs() < 1e-6, "{st:?}");
    };
    let d = import(&page(&content)).unwrap();
    let art = d.layers[0].children().unwrap();
    assert_eq!(art.len(), 1, "one object: {art:?}");
    types_stroke(&art[0]);
    let ai = "/PieceInfo << /Illustrator << /Private << /AIPrivateData1 7 /NumBlock 1 >> >> >>";
    let pages = ["0 g 10 10 20 20 re f".to_string(), format!("0 g -70 10 80 20 re f {content}")].map(|c| PdfPage {
        entries: ai.into(),
        resources: HELVETICA.into(),
        ..PdfPage::new(100.0, 100.0, &c)
    });
    let d = import(&vectorcraft_testkit::pdf::pdf(&pages, None)).unwrap();
    assert!(d.artboards[1].rect.x0 > d.artboards[0].rect.x1 + 36.0 + 1.0, "page 2 moved: {:?}", d.artboards);
    let art = d.layers[1].children().unwrap();
    assert_eq!(art.len(), 2, "the note and the type: {art:?}");
    types_stroke(&art[1]);
}

/// A frame with the bounds of a glyph's ink isn't its stroke under a matrix that stretches either,
/// whether its line paints or lies in a gap of its dashes.
#[test]
fn a_stretched_frame_around_a_glyph_is_not_the_types_stroke() {
    let b = glyph_path('H', 10.0, 50.0).bounding_box();
    let frame = format!("{:.3} {:.3} {:.3} {:.3} re S", b.x0 / 2.25, 100.0 - b.y1, b.width() / 2.25, b.height());
    for (dash, left) in [("", 1), ("[1 500] 250 d", 0)] {
        let content = format!("BT 1 0 0 rg /F1 24 Tf 10 50 Td (H) Tj ET q 2.25 0 0 1 0 0 cm 0 0 1 RG 0.5 w {dash} {frame} Q");
        let d = import(&page(&content)).unwrap();
        let art = d.layers[0].children().unwrap();
        assert!(matches!(art[0].kind, NodeKind::Text(_)) && art[0].appearance.items.is_empty(), "the type has no stroke: {art:?}");
        assert_eq!(art.len(), 1 + left, "the frame as it is drawn: {art:?}");
    }
}

/// A glyph whose line lies in a gap of the dashes counts as stroked with the others. When the type
/// doesn't take the strokes, nothing is left of the line that paints nothing.
#[test]
fn a_glyph_in_a_gap_of_the_dashes_is_stroked_with_its_type() {
    let period = 10.0 + 0.722 * 24.0;
    let open = |period_color: &str| {
        let (h, dot) = (outline_under('H', 10.0, 50.0, 2.25), outline_under('.', period, 50.0, 2.25));
        let lines = format!("q 2.25 0 0 1 0 0 cm 0.5 w [5 20] 10 d 0 0 1 RG {h}{period_color} {dot}Q");
        import(&page(&format!("BT 1 0 0 rg /F1 24 Tf 10 50 Td (H.) Tj ET {lines}"))).unwrap()
    };
    let d = open("0 0 1 RG");
    let art = d.layers[0].children().unwrap();
    assert_eq!(art.len(), 1, "one object: {art:?}");
    assert!(matches!(&art[0].kind, NodeKind::Text(t) if t.plain_text() == "H."), "{art:?}");
    let [AppearanceItem::Stroke(st)] = art[0].appearance.items.as_slice() else { panic!("{:?}", art[0].appearance) };
    assert!((st.width - 0.75).abs() < 1e-6, "{st:?}");
    let d = open("0 1 0 RG");
    let art = d.layers[0].children().unwrap();
    assert!(art.len() == 2 && art[0].appearance.items.is_empty(), "the type and the line of H: {art:?}");
}

/// Nor is anything left of such a line when its type is on another artboard, in a clip round all of
/// them that cuts the type.
#[test]
fn a_line_that_paints_nothing_leaves_no_clip_without_its_type() {
    let ai = "/PieceInfo << /Illustrator << /Private << /AIPrivateData1 7 /NumBlock 1 >> >> >>";
    let line = outline_under('H', 10.0, 50.0, 2.25);
    let clipped =
        format!("q -5 -5 310 110 re W n BT 1 0 0 rg /F1 24 Tf 301 50 Td (H) Tj ET q 2.25 0 0 1 291 0 cm 0 0 1 RG 0.5 w [1 500] 250 d {line}Q Q");
    let pages = [clipped.clone(), format!("1 0 0 1 -200 0 cm {clipped}")].map(|c| PdfPage {
        entries: ai.into(),
        resources: HELVETICA.into(),
        ..PdfPage::new(100.0, 100.0, &c)
    });
    let d = import(&vectorcraft_testkit::pdf::pdf(&pages, None)).unwrap();
    let mut left = vec![];
    d.walk(|n| {
        if !matches!(n.kind, NodeKind::Layer { .. }) {
            left.push(n.clone());
        }
    });
    assert!(left.is_empty(), "{left:?}");
}

/// The gradient of such a stroke moves with the page the type is on.
#[test]
fn the_gradient_of_a_stretched_stroke_on_type_moves_with_its_page() {
    let ai = "/PieceInfo << /Illustrator << /Private << /AIPrivateData1 7 /NumBlock 1 >> >> >>";
    let shading = "/Pattern << /P0 << /PatternType 2 /Shading << /ShadingType 2 /ColorSpace /DeviceRGB /Coords [10 0 90 0] /Extend [true true] \
                   /Function << /FunctionType 2 /Domain [0 1] /C0 [1 0 0] /C1 [0 0 1] /N 1 >> >> >> >>";
    let line = outline_under('H', 10.0, 50.0, 2.25);
    let content = format!("BT 1 0 0 rg /F1 24 Tf 10 50 Td (H) Tj ET q /Pattern CS /P0 SCN 2.25 0 0 1 0 0 cm 0.5 w {line}Q");
    // Where the gradient starts on page 2, from the left of its artboard, and how far right of
    // page 1 the artboard is.
    let start = |before: &str| {
        let pages = ["0 g 10 10 20 20 re f".to_string(), format!("{before}{content}")].map(|c| PdfPage {
            entries: ai.into(),
            resources: format!("{HELVETICA} {shading}"),
            ..PdfPage::new(100.0, 100.0, &c)
        });
        let d = import(&vectorcraft_testkit::pdf::pdf(&pages, None)).unwrap();
        let text = d.layers[1].children().unwrap().iter().find(|n| matches!(n.kind, NodeKind::Text(_))).unwrap();
        let [AppearanceItem::Stroke(st)] = text.appearance.items.as_slice() else { panic!("{:?}", text.appearance) };
        let Paint::Gradient(g) = &st.paint else { panic!("{:?}", st.paint) };
        let left = d.artboards[1].rect.x0;
        (g.geom.unwrap().start.x - left, left)
    };
    let ((there, kept), (moved, right)) = (start(""), start("0 g -70 10 80 20 re f "));
    assert!(right > kept + 1.0, "page 2 moved: {kept} {right}");
    assert!((there - moved).abs() < 1e-3, "{there} {moved}");
}

/// The stretched stroke of type past the edge of a page keeps the part that reaches the page, which
/// the type's stroke of the mean weight would lose.
#[test]
fn a_stretched_stroke_that_reaches_the_page_from_the_type_past_it_stays_as_drawn() {
    let content = format!("BT 1 0 0 rg /F1 24 Tf -17 50 Td (H) Tj ET q 4 0 0 1 -27 0 cm 0 0 1 RG 2 w {}Q", outline_under('H', 10.0, 50.0, 4.0));
    let ai = "/PieceInfo << /Illustrator << /Private << /AIPrivateData1 7 /NumBlock 1 >> >> >>";
    let page = PdfPage { entries: ai.into(), resources: HELVETICA.into(), ..PdfPage::new(100.0, 100.0, &content) };
    let d = import(&vectorcraft_testkit::pdf::pdf(&[page], None)).unwrap();
    let art = d.layers[0].children().unwrap();
    let [text, line] = &art[..] else { panic!("the type and the line: {art:?}") };
    let NodeKind::Text(t) = &text.kind else { panic!("{text:?}") };
    assert!(t.plain_text() == "H" && text.appearance.items.is_empty(), "{text:?}");
    assert!(line.appearance.stroke().is_none() && line.geometric_bounds().unwrap().x1 > 1.0, "{line:?}");
}

#[test]
fn glyphs_each_followed_by_their_stroked_outline_stay_one_object() {
    // Type on a path is written glyph by glyph: each glyph, then its outline stroked in the same
    // colour (a shadow under the type).
    let glyph = |c: char, x: f64, stroke: &str| format!("BT 0 0 1 rg /F1 24 Tf {x} 50 Td ({c}) Tj ET {stroke} 0.5 w {}", outline(c, x, 50.0));
    let i_at = 10.0 + 0.722 * 24.0;
    let d = import(&page(&(glyph('H', 10.0, "0 0 1 RG") + &glyph('i', i_at, "0 0 1 RG")))).unwrap();
    let art = d.layers[0].children().unwrap();
    assert_eq!(art.len(), 1, "one object: {art:?}");
    let NodeKind::Text(t) = &art[0].kind else { panic!("{:?}", art[0].kind) };
    assert_eq!(t.plain_text(), "Hi");
    let [AppearanceItem::Stroke(st)] = art[0].appearance.items.as_slice() else { panic!("{:?}", art[0].appearance) };
    assert_eq!(st.paint.color(), Some(Color::rgb(0.0, 0.0, 1.0)));
    // A stroke of another colour drawn over each glyph in turn would also cover the next one's
    // neighbour as one object's stroke: the glyphs stay as the file draws them.
    let d = import(&page(&(glyph('H', 10.0, "1 1 1 RG") + &glyph('i', i_at, "1 1 1 RG")))).unwrap();
    assert_eq!(texts(&d).len(), 2);
}

/// A 300 × 200 pt page with `lines` of (x, y from the top, size, text) in Source Sans 3.
fn source_sans(lines: &[(f32, f32, f32, &str)]) -> Vec<u8> {
    crate::tests_live_text::text_pdf(lines, false)
}

#[test]
fn spaces_read_from_wide_gaps_keep_the_glyphs_after_them_in_place() {
    // A barcode's digits in three groups, set apart by more than a space.
    let (x1, x2) = (29.0, 69.0);
    let bytes = source_sans(&[(20.0, 50.0, 10.0, "3"), (x1, 50.0, 10.0, "533121"), (x2, 50.0, 10.0, "010629")]);
    let d = import(&bytes).unwrap();
    let t = texts(&d);
    assert_eq!(t.len(), 1);
    assert_eq!(t[0].plain_text(), "3 533121 010629");
    let laid = vectorcraft_text::layout(vectorcraft_text::FontDb::global(), &t[0]);
    let at = |byte: usize| (t[0].xf * laid.glyphs.iter().find(|g| g.byte == byte).unwrap().origin).x;
    assert!((at(2) - f64::from(x1)).abs() < 0.05, "the second group starts where the file has it: {} vs {x1}", at(2));
    assert!((at(9) - f64::from(x2)).abs() < 0.05, "the third group starts where the file has it: {} vs {x2}", at(9));
}

#[test]
fn words_set_ems_apart_keep_their_place() {
    // Gaps of about 1.75 and 2.6 em (#2384): each space's own tracking is more than an em.
    let (x1, x2) = (48.0, 84.0);
    let bytes = source_sans(&[(20.0, 50.0, 10.0, "ab"), (x1, 50.0, 10.0, "cd"), (x2, 50.0, 10.0, "ef")]);
    let d = import(&bytes).unwrap();
    let t = texts(&d);
    assert_eq!(t.len(), 1);
    assert_eq!(t[0].plain_text(), "ab cd ef");
    let laid = vectorcraft_text::layout(vectorcraft_text::FontDb::global(), &t[0]);
    let at = |byte: usize| (t[0].xf * laid.glyphs.iter().find(|g| g.byte == byte).unwrap().origin).x;
    assert!((at(3) - f64::from(x1)).abs() < 0.05, "the second word starts where the file has it: {} vs {x1}", at(3));
    assert!((at(6) - f64::from(x2)).abs() < 0.05, "the third word starts where the file has it: {} vs {x2}", at(6));
}

#[test]
fn words_set_ems_apart_beside_the_spaces_the_file_draws_keep_their_place() {
    // The same words, the file drawing each space (2 pt wide) after a word, before the next one,
    // or alone with a gap on each side.
    let (x1, x2) = (48.0, 84.0);
    let drawings: [&[(f32, f32, f32, &str)]; 3] = [
        &[(20.0, 50.0, 10.0, "ab "), (x1, 50.0, 10.0, "cd "), (x2, 50.0, 10.0, "ef")],
        &[(20.0, 50.0, 10.0, "ab"), (x1 - 2.0, 50.0, 10.0, " cd"), (x2 - 2.0, 50.0, 10.0, " ef")],
        &[(20.0, 50.0, 10.0, "ab"), (36.0, 50.0, 10.0, " "), (x1, 50.0, 10.0, "cd"), (70.0, 50.0, 10.0, " "), (x2, 50.0, 10.0, "ef")],
    ];
    for (k, lines) in drawings.iter().enumerate() {
        let d = import(&source_sans(lines)).unwrap();
        let t = texts(&d);
        assert_eq!(t.len(), 1, "drawing {k}");
        assert_eq!(t[0].plain_text(), "ab cd ef", "drawing {k}");
        let laid = vectorcraft_text::layout(vectorcraft_text::FontDb::global(), &t[0]);
        let at = |byte: usize| (t[0].xf * laid.glyphs.iter().find(|g| g.byte == byte).unwrap().origin).x;
        assert!((at(3) - f64::from(x1)).abs() < 0.05, "drawing {k}: the second word starts where the file has it: {} vs {x1}", at(3));
        assert!((at(6) - f64::from(x2)).abs() < 0.05, "drawing {k}: the third word starts where the file has it: {} vs {x2}", at(6));
    }
}

#[test]
fn words_set_ems_apart_beside_a_drawn_no_break_or_thin_space_keep_their_place() {
    // As above, the file drawing a no-break space and a thin space alone, with a gap on each side.
    let (x1, x2) = (48.0, 84.0);
    let lines: &[(f32, f32, f32, &str)] =
        &[(20.0, 50.0, 10.0, "ab"), (36.0, 50.0, 10.0, "\u{a0}"), (x1, 50.0, 10.0, "cd"), (70.0, 50.0, 10.0, "\u{2009}"), (x2, 50.0, 10.0, "ef")];
    let d = import(&source_sans(lines)).unwrap();
    let t = texts(&d);
    assert_eq!(t.len(), 1);
    assert_eq!(t[0].plain_text(), "ab\u{a0}cd\u{2009}ef");
    let laid = vectorcraft_text::layout(vectorcraft_text::FontDb::global(), &t[0]);
    let at = |byte: usize| (t[0].xf * laid.glyphs.iter().find(|g| g.byte == byte).unwrap().origin).x;
    assert!((at(4) - f64::from(x1)).abs() < 0.05, "the second word starts where the file has it: {} vs {x1}", at(4));
    assert!((at(9) - f64::from(x2)).abs() < 0.05, "the third word starts where the file has it: {} vs {x2}", at(9));
}

/// A document of area type `text` (Source Sans 3, 10 pt) `width` wide at (20, 30).
fn area_doc(text: &str, justify: Justify, width: f64, space_before: f64) -> Document {
    let style = CharStyle { size: 10.0, fill: Paint::solid(Color::BLACK), ..Default::default() };
    let mut t = TextObject::point(Point::ORIGIN, text, style);
    t.kind = TextKind::Area { frame: shapes::rectangle(Rect::new(0.0, 0.0, width, 200.0)) };
    t.xf = Affine::translate((20.0, 30.0));
    t.para.justify = justify;
    t.para.space_before = space_before;
    let mut d = Document::new(300.0, 300.0);
    let l = d.layers[0].id;
    let n = Node::new(d.alloc_id(), NodeKind::Text(Box::new(t)));
    d.insert(Some(l), 0, n).unwrap();
    d
}

/// `d` exported (real text) and imported again.
fn round_trip(d: &Document) -> Document {
    let settings: PdfSettings = serde_json::from_value(json!({"compression": {"compressText": false}, "advanced": {"outlineText": false}})).unwrap();
    let bytes = export_with_report(d, &PdfOptions { settings, ..Default::default() }).unwrap().bytes;
    import(&bytes).unwrap()
}

const PROSE: &str = "Stop losing your sinkers on the cast: the clip holds the lead until a snag pulls it free, \
                     so the fish swims on without the weight.\nIt works on every running rig and leaves the line clear.";

#[test]
fn lines_wrapped_in_a_frame_come_back_as_area_type() {
    for (justify, space) in [(Justify::Left, 0.0), (Justify::JustifyLeft, 4.0)] {
        let d = round_trip(&area_doc(PROSE, justify, 120.0, space));
        let t = texts(&d);
        assert_eq!(t.len(), 1, "{justify:?}: one object, not a line each: {:?}", t.iter().map(TextObject::plain_text).collect::<Vec<_>>());
        assert_eq!(t[0].plain_text(), PROSE);
        assert_eq!(t[0].para.justify, justify);
        assert!((t[0].para.space_before - space).abs() < 0.01, "{}", t[0].para.space_before);
        let TextKind::Area { frame } = &t[0].kind else { panic!("{:?}", t[0].kind) };
        let w = frame.to_bezpath().bounding_box().width();
        assert!(w <= 120.5 && w > 100.0, "{w}");
        let origin = t[0].xf * Point::ZERO;
        assert!((origin.x - 20.0).abs() < 0.05, "{origin:?}");
    }
}

#[test]
fn justified_lines_come_back_as_area_type_only_with_their_word_gaps_alike() {
    // "aa bb cc", "aa bb cc", "aa" with the file's spaces drawn, the wrapped lines 44 pt wide: "cc"
    // ends at 64, and "bb" starts where both gaps are 4.87 pt wider than a space, or elsewhere.
    let lines = |bb: f32| {
        [
            (20.0, 50.0, 10.0, "aa "),
            (bb, 50.0, 10.0, "bb "),
            (54.88, 50.0, 10.0, "cc "),
            (20.0, 62.0, 10.0, "aa "),
            (bb, 62.0, 10.0, "bb "),
            (54.88, 62.0, 10.0, "cc "),
            (20.0, 74.0, 10.0, "aa"),
        ]
    };
    let t = texts(&import(&source_sans(&lines(36.95))).unwrap());
    assert_eq!(t.len(), 1, "one object: {:?}", t.iter().map(TextObject::plain_text).collect::<Vec<_>>());
    assert_eq!(t[0].plain_text(), "aa bb cc aa bb cc aa");
    assert_eq!(t[0].para.justify, Justify::JustifyLeft);
    // Gaps 1 and 8.74 pt wider than a space were set by hand: the lines keep their words in place.
    let d = import(&source_sans(&lines(33.08))).unwrap();
    let t = texts(&d);
    assert_eq!(t.len(), 3, "{:?}", t.iter().map(TextObject::plain_text).collect::<Vec<_>>());
    let laid = vectorcraft_text::layout(vectorcraft_text::FontDb::global(), &t[0]);
    let bb = (t[0].xf * laid.glyphs.iter().find(|g| g.byte == 3).unwrap().origin).x;
    assert!((bb - 33.08).abs() < 0.05, "the second word starts where the file has it: {bb} vs 33.08");
}

#[test]
fn wrapped_lines_a_frame_does_not_break_alike_stay_lines() {
    // A line far short of the others.
    let bytes = source_sans(&[(20.0, 50.0, 10.0, "One two three four five six "), (20.0, 62.0, 10.0, "a "), (20.0, 74.0, 10.0, "seven")]);
    assert_eq!(texts(&import(&bytes).unwrap()).len(), 3);
}

#[test]
fn centered_and_right_aligned_lines_wrapped_in_a_frame_come_back_as_area_type() {
    for justify in [Justify::Center, Justify::Right, Justify::JustifyCenter, Justify::JustifyRight] {
        let d = area_doc(PROSE, justify, 120.0, 4.0);
        let back = round_trip(&d);
        let t = texts(&back);
        assert_eq!(t.len(), 1, "{justify:?}: one object: {:?}", plain(&t));
        assert_eq!(t[0].plain_text(), PROSE);
        assert_eq!(t[0].para.justify, justify);
        assert!((t[0].para.space_before - 4.0).abs() < 0.01, "{justify:?}: {}", t[0].para.space_before);
        assert!(matches!(t[0].kind, TextKind::Area { .. }), "{justify:?}: {:?}", t[0].kind);
        for (got, want) in line_starts(&t[0]).iter().zip(line_starts(&texts(&d)[0])) {
            assert!(got.distance(want) < 0.3, "{justify:?}: a line starts at {got:?}, not {want:?}");
        }
    }
}

/// The text of each of `t`.
fn plain(t: &[TextObject]) -> Vec<String> {
    t.iter().map(TextObject::plain_text).collect()
}

/// Where the first glyph of each line of `t` is, on the page.
fn line_starts(t: &TextObject) -> Vec<Point> {
    let laid = vectorcraft_text::layout(vectorcraft_text::FontDb::global(), t);
    laid.lines.iter().map(|l| t.xf * laid.glyphs[l.glyph_start].origin).collect()
}

/// How long Source Sans 3 sets `text` at `size`, the spaces ending it left out.
fn set_width(text: &str, size: f64) -> f64 {
    let t = TextObject::point(Point::ORIGIN, text.trim_end(), CharStyle { size, ..Default::default() });
    let laid = vectorcraft_text::layout(vectorcraft_text::FontDb::global(), &t);
    laid.lines[0].x1 - laid.lines[0].x0
}

/// Lines of (y, text) set in 10 pt, `share` of each line's length left of x = 100 (0: left
/// aligned, 0.5: centered, 1: right aligned).
fn aligned<'a>(share: f64, lines: &[(f32, &'a str)]) -> Vec<(f32, f32, f32, &'a str)> {
    lines.iter().map(|&(y, text)| ((100.0 - share * set_width(text, 10.0)) as f32, y, 10.0, text)).collect()
}

#[test]
fn lines_sharing_an_edge_and_leading_come_back_as_one_point_type_object() {
    // (#12833) None wrapped: each line ended with a Return.
    for (share, justify) in [(0.0, Justify::Left), (0.5, Justify::Center), (1.0, Justify::Right)] {
        for (rotated, step) in [(false, 12.0), (false, 15.0), (true, 12.0)] {
            let lines = aligned(share, &[(50.0, "Hooks"), (50.0 + step, "Swivels"), (50.0 + step * 2.0, "Leads")]);
            let d = import(&crate::tests_live_text::text_pdf(&lines, rotated)).unwrap();
            let t = texts(&d);
            assert_eq!(t.len(), 1, "{justify:?}, {step} apart, rotated {rotated}: one object, not a line each: {:?}", plain(&t));
            assert_eq!(t[0].plain_text(), "Hooks\nSwivels\nLeads");
            assert!(matches!(t[0].kind, TextKind::Point), "{:?}", t[0].kind);
            assert_eq!(t[0].para.justify, justify);
            // Auto leading is 120% of the size.
            assert_eq!(t[0].first_style().leading, (step != 12.0).then_some(f64::from(step)));
            let page = if rotated { Affine::new([0.0, 1.0, -1.0, 0.0, 150.0, 20.0]) } else { Affine::IDENTITY };
            let starts = line_starts(&t[0]);
            assert_eq!(starts.len(), 3);
            for (got, line) in starts.iter().zip(&lines) {
                let want = page * Point::new(line.0.into(), line.1.into());
                assert!(got.distance(want) < 0.1, "{justify:?}: a line starts at {got:?}, not {want:?}");
            }
        }
    }
}

#[test]
fn centered_lines_ending_in_spaces_a_frame_does_not_break_at_are_point_type() {
    // "We are" fits a frame as wide as the last line: the spaces were typed before Returns.
    let lines = aligned(0.5, &[(50.0, "We "), (62.0, "are "), (74.0, "open today")]);
    let t = texts(&import(&source_sans(&lines)).unwrap());
    assert_eq!(plain(&t), ["We\nare\nopen today"]);
    assert!(matches!(t[0].kind, TextKind::Point), "{:?}", t[0].kind);
    assert_eq!(t[0].para.justify, Justify::Center);
}

#[test]
fn each_joined_line_keeps_its_own_spacing() {
    // The second line's letters are 1 pt further apart.
    let mut lines = vec![(20.0, 50.0, 10.0, "Hooks")];
    let mut x = 20.0;
    for c in ["o", "p", "e", "n"] {
        lines.push((x, 62.0, 10.0, c));
        x += set_width(c, 10.0) as f32 + 1.0;
    }
    let d = import(&source_sans(&lines)).unwrap();
    let t = texts(&d);
    assert_eq!(plain(&t), ["Hooks\nopen"]);
    let laid = vectorcraft_text::layout(vectorcraft_text::FontDb::global(), &t[0]);
    let glyphs: Vec<_> = laid.glyphs.iter().filter(|g| g.byte > 5).collect();
    assert_eq!(glyphs.len(), 4);
    for (g, want) in glyphs.iter().zip(&lines[1..]) {
        let at = (t[0].xf * g.origin).x;
        assert!((at - f64::from(want.0)).abs() < 0.05, "a glyph is at {at}, not {}", want.0);
    }
}

#[test]
fn joined_lines_keep_the_font_the_file_carries() {
    use craft::pdf::write::backend as krilla;
    let mut pdf = krilla::Document::new();
    let mut page = pdf.start_page_with(krilla::page::PageSettings::from_wh(300.0, 200.0).unwrap());
    let mut s = page.surface();
    let font = krilla::text::Font::new(crate::tests_live_text::uninstalled_serif().into(), 0).unwrap();
    for (y, text) in [(50.0, "Hooks"), (62.0, "Swivels"), (74.0, "Leads")] {
        s.draw_text(krilla::geom::Point::from_xy(20.0, y), font.clone(), 10.0, text, false, krilla::text::TextDirection::Auto);
    }
    s.finish();
    page.finish();
    // The document holds the font's bytes.
    let d = import(&pdf.finish().unwrap()).unwrap();
    let t = texts(&d);
    assert_eq!(plain(&t), ["Hooks\nSwivels\nLeads"]);
    let db = vectorcraft_text::FontDb::global();
    let laid = vectorcraft_text::layout(db, &t[0]);
    let carried = laid.glyphs.iter().filter(|g| db.is_file_font(g.font_id)).count();
    assert_eq!((carried, laid.glyphs.len()), (17, 17), "every glyph is the file's");
}

#[test]
fn lines_join_only_when_all_the_fonts_the_file_carries_fit() {
    use crate::import_text::LineFacts;
    use vectorcraft_doc::{FileFont, FileFonts};

    let fonts: Vec<_> = (0..65).map(|i| FileFont { family: format!("Font {i}"), style: "Regular".into(), key: format!("font{i}") }).collect();
    let lines: Vec<_> = fonts
        .iter()
        .map(|font| {
            let style = CharStyle { font_family: font.family.clone(), font_style: font.style.clone(), ..Default::default() };
            let mut t = TextObject::point(Point::ZERO, "H", style);
            t.file_fonts = Some(Box::new(FileFonts::new(vec![font.clone()], "H")));
            t
        })
        .collect();
    let facts = LineFacts::default();
    for (count, expected) in [(64, Some(fonts[..64].to_vec())), (65, None)] {
        let texts: Vec<_> = lines[..count].iter().map(|t| (t, &facts)).collect();
        let runs = lines[..count].iter().flat_map(|t| t.runs.clone()).collect();
        let joined = crate::import_lines::joined(&texts, runs);
        assert_eq!(joined.map(|t| t.file_fonts_in_use().to_vec()), expected);
    }
}

#[test]
fn lines_that_are_not_alike_stay_objects_of_their_own() {
    // The second line's x, y and size, under one at 20, 50 in 10 pt.
    let cases = [
        ("no shared edge", (33.0, 62.0, 10.0)),
        ("another size", (20.0, 62.0, 8.0)),
        ("labels far apart", (20.0, 75.0, 10.0)),
        ("one above the other", (20.0, 38.0, 10.0)),
    ];
    for (what, (x, y, size)) in cases {
        let t = texts(&import(&source_sans(&[(20.0, 50.0, 10.0, "Hooks"), (x, y, size, "Swivels")])).unwrap());
        assert_eq!(t.len(), 2, "{what}: {:?}", plain(&t));
    }
}

/// Source Sans 3, with its width for `H`.
const SOURCE_SANS_H: &str = "/Font << /F1 << /Type /Font /Subtype /TrueType /BaseFont /SourceSans3-Regular /Encoding /WinAnsiEncoding \
                             /FirstChar 72 /LastChar 72 /Widths [652] >> >>";

#[test]
fn lines_join_where_one_object_draws_what_they_did() {
    let fade = "/ExtGState << /G0 << /ca 0.5 /CA 0.5 >> /G1 << /BM /Multiply >> >> /Pattern << /P0 << /PatternType 2 /Shading << /ShadingType 2 \
                /ColorSpace /DeviceRGB /Coords [0 0 100 0] /Function << /FunctionType 2 /Domain [0 1] /C0 [1 0 0] /C1 [0 0 1] /N 1 >> >> >> >> ";
    for (what, state, step, want) in [
        ("opaque lines apart", "", 12, 1),
        ("opaque lines drawn over each other", "", 6, 1),
        ("see-through lines apart", "/G0 gs", 12, 1),
        // The later line replaces the other where they overlap; one object paints both there.
        ("see-through lines drawn over each other", "/G0 gs", 6, 2),
        ("blended lines apart", "/G1 gs", 12, 1),
        ("blended lines drawn over each other", "/G1 gs", 6, 2),
        ("stroked lines apart", "0 0 1 RG 0.5 w 2 Tr", 12, 1),
        // The second line's letters cover the first one's stroke.
        ("stroked lines drawn over each other", "0 0 1 RG 0.5 w 2 Tr", 6, 2),
        // Each line is one object with a see-through fill and stroke of its own first.
        ("see-through stroked lines apart", "/G0 gs 0 0 1 RG 0.5 w 2 Tr", 12, 1),
        ("see-through stroked lines drawn over each other", "/G0 gs 0 0 1 RG 0.5 w 2 Tr", 6, 2),
        // A gradient is fitted to the object it fills.
        ("lines filled with a gradient", "/Pattern cs /P0 scn", 12, 2),
    ] {
        // Two lines ended by Returns, and one wrapped after its space.
        for first in ["HHH", "HHH "] {
            let content = format!("BT {state} /F1 10 Tf 20 60 Td ({first}) Tj 0 -{step} Td (HHH) Tj ET");
            let page = PdfPage { resources: format!("{fade}{SOURCE_SANS_H}"), ..PdfPage::new(100.0, 100.0, &content) };
            let t = texts(&import(&vectorcraft_testkit::pdf::pdf(&[page], None)).unwrap());
            assert_eq!(t.len(), want, "{what}, {first:?} first: {:?}", plain(&t));
        }
    }
    // A heading filled with a gradient stays apart; the lines under it are one object.
    let content = "BT /F1 10 Tf /Pattern cs /P0 scn 20 80 Td (Tackle) Tj 0 g 0 -12 Td (Hooks) Tj 0 -12 Td (Swivels) Tj 0 -12 Td (Leads) Tj ET";
    let page = PdfPage { resources: format!("{fade}{HELVETICA}"), ..PdfPage::new(100.0, 100.0, content) };
    assert_eq!(plain(&texts(&import(&vectorcraft_testkit::pdf::pdf(&[page], None)).unwrap())), ["Tackle", "Hooks\nSwivels\nLeads"]);
}

/// Type near the page's edge is clipped to the page where its letters or their strokes reach past the
/// edge, and not where only the box of its line does, also in a group and when the strokes' miter
/// limit would let sharper corners reach past. An artboard on the art's bounds stays on the page.
#[test]
fn type_is_clipped_to_the_page_by_what_it_paints() {
    let group = crate::tests_import_fidelity::stream(
        "/Type /XObject /Subtype /Form /BBox [0 0 100 100] /Group << /S /Transparency >>",
        "0 0 5 5 re f BT /F1 10 Tf 20 1.5 Td (HHH) Tj ET",
    );
    let state = format!("/ExtGState << /H << /ca 0.5 >> /K << /ca 0.5 /CA 0.5 >> >> /XObject << /X0 {} 0 R >> {SOURCE_SANS_H}", first_extra(1));
    let clipped = |content: &str, crop: CropTo| {
        let page = PdfPage { resources: state.clone(), ..PdfPage::new(100.0, 100.0, content) };
        let bytes = vectorcraft_testkit::pdf::pdf_with(&[page], &[&group], None);
        let r = import_with_report(&bytes, &ImportOptions { crop, ..Default::default() }).unwrap();
        let mut clips = 0;
        r.document.walk(|n| clips += usize::from(matches!(n.kind, NodeKind::Group { clip: true, .. })));
        assert_eq!(clips > 0, r.warnings.iter().any(|w| w == PAST_PAGE_NOTE), "{content}: {:?}", r.warnings);
        (clips, r.document.artboards[0].rect)
    };
    let stroked = |y: f64, pen: &str| format!("0 0 1 RG 2 w {pen} BT 2 Tr /F1 10 Tf 20 {y} Td (HHH) Tj ET");
    let replaced = |text: &str| format!("/Span << /ActualText ({text}) >> BDC BT /F1 10 Tf 20 1.5 Td (HHH) Tj ET EMC");
    let stroked_replacement = |y: f64| format!("/H gs 0 0 1 RG 2 w /Span << /ActualText (HHH) >> BDC BT 2 Tr /F1 10 Tf 20 {y} Td (HHH) Tj ET EMC");
    for (what, content, want) in [
        ("letters on the page", "BT /F1 10 Tf 20 1.5 Td (HHH) Tj ET".to_string(), 0),
        ("letters past the edge", "BT /F1 10 Tf 20 -1 Td (HHH) Tj ET".to_string(), 1),
        ("strokes on the page", stroked(1.5, ""), 0),
        ("dashed strokes on the page", stroked(1.5, "[3 2] 0 d"), 0),
        ("strokes past the edge", stroked(0.5, ""), 1),
        ("slanted letters on the page", "BT /F1 10 Tf 1 0 0.5 1 20 1.5 Tm (HHH) Tj ET".to_string(), 0),
        ("strokes on slanted letters", "0 0 1 RG 2 w BT 2 Tr /F1 10 Tf 1 0 0.5 1 20 1.5 Tm (HHH) Tj ET".to_string(), 0),
        ("strokes on slanted letters past the edge", "0 0 1 RG 2 w BT 2 Tr /F1 10 Tf 1 0 0.5 1 20 0.5 Tm (HHH) Tj ET".to_string(), 1),
        // The pen leans with the letters, so the box of the line tells.
        ("see-through strokes on slanted letters", "/K gs 0 0 1 RG 2 w BT 2 Tr /F1 10 Tf 1 0 0.5 1 20 1.5 Tm (HHH) Tj ET".to_string(), 1),
        ("a group on the page", "/H gs /X0 Do".to_string(), 0),
        ("replacement text that the glyphs draw", replaced("HHH"), 0),
        ("strokes taken off replacement text on the page", stroked_replacement(1.5), 0),
        ("strokes taken off replacement text past the edge", stroked_replacement(0.5), 1),
        // Its letters are not those the file draws, so the box of the line tells.
        ("other replacement text", replaced("WWW"), 1),
    ] {
        assert_eq!(clipped(&content, CropTo::Crop).0, want, "{what}");
    }
    let (clips, artboard) = clipped("BT /F1 10 Tf 20 1.5 Td (HHH) Tj ET", CropTo::Bounding);
    assert_eq!(clips, 0);
    assert!((artboard.y1 - 100.0).abs() < 1e-6 && artboard.width() < 50.0, "{artboard:?}");
}

/// A line that a page draws for the next one is kept on it where its letters reach the page, and not
/// where only the box of its line does, also in a group.
#[test]
fn a_line_on_two_pages_is_kept_where_its_ink_reaches() {
    for (baseline, expected) in [(-8.5, vec!["HHH"]), (-3.0, vec!["HHH", "HHH"])] {
        let line = format!("BT /F1 10 Tf 20 {baseline} Td (HHH) Tj ET");
        let group = crate::tests_import_fidelity::stream(
            &format!("/Type /XObject /Subtype /Form /BBox [0 -50 100 100] /Group << /S /Transparency >> /Resources << {SOURCE_SANS_H} >>"),
            &format!("0 -20 5 5 re f {line}"),
        );
        let resources = format!("/ExtGState << /H << /ca 0.5 >> >> /XObject << /X0 {} 0 R >> {SOURCE_SANS_H}", first_extra(2));
        for drawn in [line.as_str(), "/H gs /X0 Do"] {
            let first = format!("10 10 20 20 re f {drawn}");
            let pages = [first.as_str(), "BT /F1 10 Tf 20 50 Td (HHH) Tj ET"]
                .map(|content| PdfPage { resources: resources.clone(), ..PdfPage::new(100.0, 100.0, content) });
            let d = import(&vectorcraft_testkit::pdf::pdf_with(&pages, &[&group], None)).unwrap();
            assert_eq!(plain(&texts(&d)), expected, "{drawn}, baseline on page 1: {baseline}");
        }
    }
}

/// Lines at the page's edge join as other lines do, in one clip to the page: where only the second
/// reaches past the edge, and where see-through lines lie within the page but their strokes, drawn
/// after both, reach past it.
#[test]
fn lines_at_the_pages_edge_join_in_one_clip_to_the_page() {
    let fade = "/ExtGState << /G0 << /ca 0.5 /CA 0.5 >> >> ";
    for (what, content) in [
        ("the second line past the edge", "20 11 Td (HHH) Tj 0 -12 Td (HHH) Tj"),
        ("strokes past the edge", "/G0 gs 0 0 1 RG 2 w 1 j -0.2 60 Td (HHH) Tj 0 -12 Td (HHH) Tj 1 Tr 0 12 Td (HHH) Tj 0 -12 Td (HHH) Tj"),
    ] {
        let content = format!("BT /F1 10 Tf {content} ET");
        let page = PdfPage { resources: format!("{fade}{SOURCE_SANS_H}"), ..PdfPage::new(100.0, 100.0, &content) };
        let d = import(&vectorcraft_testkit::pdf::pdf(&[page], None)).unwrap();
        assert_eq!(plain(&texts(&d)), ["HHH\nHHH"], "{what}");
        let art = d.layers[0].children().unwrap();
        assert_eq!(art.len(), 1, "{what}: {art:?}");
        assert!(matches!(&art[0].kind, NodeKind::Group { children, clip: true } if children.len() == 2), "{what}: {art:?}");
    }
}

#[test]
fn lines_filled_with_a_tiling_pattern_stay_lines() {
    let p = first_extra(1);
    let cell = crate::tests_import_fidelity::stream(
        "/PatternType 1 /PaintType 1 /TilingType 1 /BBox [0 0 10 10] /XStep 10 /YStep 10 /Resources << >>",
        "1 0 0 rg 0 0 5 5 re f",
    );
    let content = "BT /Pattern cs /P0 scn /F1 10 Tf 20 60 Td (HHH) Tj 0 -12 Td (HHH) Tj ET";
    let page = PdfPage { resources: format!("/Pattern << /P0 {p} 0 R >> {SOURCE_SANS_H}"), ..PdfPage::new(100.0, 100.0, content) };
    let t = texts(&import(&vectorcraft_testkit::pdf::pdf_with(&[page], &[&cell], None)).unwrap());
    // The pattern's cell, read for each glyph, doesn't end the line.
    assert_eq!(plain(&t), ["HHH", "HHH"]);
    assert_eq!(t.iter().filter(|t| matches!(t.first_style().fill, Paint::Pattern { .. })).count(), 2);
}

/// See-through letters filled and stroked with a tiling pattern, whose cell is read for each fill and
/// each stroke: the strokes are a line over the fills that takes no letter filled after them.
#[test]
fn see_through_strokes_over_letters_filled_with_a_tiling_pattern_are_a_line_of_their_own() {
    let p = first_extra(1);
    let cell = crate::tests_import_fidelity::stream(
        "/PatternType 1 /PaintType 1 /TilingType 1 /BBox [0 0 10 10] /XStep 10 /YStep 10 /Resources << >>",
        "1 0 0 rg 0 0 5 5 re f",
    );
    let content = "/G0 gs 0.5 w BT /Pattern cs /P0 scn /Pattern CS /P0 SCN /F1 10 Tf 20 60 Td 2 Tr (HH) Tj 0 Tr (H) Tj ET";
    let resources = format!("/ExtGState << /G0 << /ca 0.5 /CA 0.5 >> >> /Pattern << /P0 {p} 0 R >> {SOURCE_SANS_H}");
    let page = PdfPage { resources, ..PdfPage::new(100.0, 100.0, content) };
    let t = texts(&import(&vectorcraft_testkit::pdf::pdf_with(&[page], &[&cell], None)).unwrap());
    let drawn: Vec<_> = t.iter().flat_map(|t| &t.runs).map(|r| (r.text.as_str(), !r.style.fill.is_none(), !r.style.stroke.is_none())).collect();
    assert_eq!(drawn, [("HH", true, false), ("HH", false, true), ("H", true, false)]);
    assert_eq!(plain(&t), ["HH", "HH", "H"]);
}

/// The cell read for the second letter of a line leaves the object that the line itself needs.
#[test]
fn a_pattern_cell_leaves_the_open_line_its_object() {
    let p = first_extra(1);
    let cell = crate::tests_import_fidelity::stream(
        "/PatternType 1 /PaintType 1 /TilingType 1 /BBox [0 0 10 10] /XStep 10 /YStep 10 /Resources << >>",
        "1 0 0 rg 0 0 5 5 re f",
    );
    // The letters of a span wait for its end, and the line they will be on needs its object too.
    for (tag, end, want) in [("", "", "HH"), ("/Span << /ActualText (Hi) >> BDC", "EMC", "Hi")] {
        let content = format!("{tag} BT /Pattern cs /P0 scn /F1 10 Tf 20 60 Td (HH) Tj ET {end}");
        let page = PdfPage { resources: format!("/Pattern << /P0 {p} 0 R >> {SOURCE_SANS_H}"), ..PdfPage::new(100.0, 100.0, &content) };
        let bytes = vectorcraft_testkit::pdf::pdf_with(&[page], &[&cell], None);
        // The cell read for the first letter takes one of the two objects. The limit is this
        // thread's, and `import_with_report` may read the file on another.
        let old = crate::import::TEST_MAX_OBJECTS.replace(2);
        let r = crate::import::read(&bytes, &ImportOptions::default());
        crate::import::TEST_MAX_OBJECTS.set(old);
        let r = r.unwrap();
        assert_eq!(plain(&texts(&r.document)), [want], "{:?}", r.warnings);
        let left_out = "the file draws more objects than can be imported: the rest were left out";
        assert!(r.warnings.iter().any(|w| w == left_out), "{want}: {:?}", r.warnings);
    }
}

/// The type before a long path takes its object before the points of the path are counted, so it stays when
/// the path is left out.
#[test]
fn type_before_a_long_path_that_is_left_out_stays() {
    // 321 points count as 20 objects, besides the one that the path is.
    let lines: String = (1..=320).map(|i| format!("{} {} l ", i % 20, i / 20)).collect();
    let content = format!("BT /F1 10 Tf 20 60 Td (HH) Tj ET 0 0 m {lines}f");
    let page = PdfPage { resources: SOURCE_SANS_H.into(), ..PdfPage::new(100.0, 100.0, &content) };
    let bytes = vectorcraft_testkit::pdf::pdf_with(&[page], &[], None);
    for (limit, paths) in [(22, 1), (21, 0), (20, 0), (1, 0)] {
        // The limit is this thread's, and `import_with_report` may read the file on another.
        let old = crate::import::TEST_MAX_OBJECTS.replace(limit);
        let r = crate::import::read(&bytes, &ImportOptions::default());
        crate::import::TEST_MAX_OBJECTS.set(old);
        let r = r.unwrap();
        assert_eq!(plain(&texts(&r.document)), ["HH"], "{limit}: {:?}", r.warnings);
        let mut drawn = 0;
        r.document.walk(|n| drawn += usize::from(matches!(n.kind, NodeKind::Path { .. })));
        assert_eq!(drawn, paths, "{limit}");
        assert_eq!(r.warnings.iter().any(|w| w == crate::import::TOO_MANY_OBJECTS), paths == 0, "{limit}: {:?}", r.warnings);
    }
}

/// A page drawing an `H` of 40 pt at each of `at`, each followed by a stroke of 48 points along its outline.
fn long_strokes_along_letters(at: &[f64]) -> Vec<u8> {
    let page = |content: &str| {
        vectorcraft_testkit::pdf::pdf_with(&[PdfPage { resources: SOURCE_SANS_H.into(), ..PdfPage::new(100.0, 100.0, content) }], &[], None)
    };
    let letter = |x: f64| format!("BT /F1 40 Tf {x} 40 Td (H) Tj ET ");
    let outlined = import_with_report(&page(&letter(0.0)), &ImportOptions { text_as: TextAs::Outlines, ..Default::default() }).unwrap().document;
    let mut corners = vec![];
    outlined.walk(|n| corners.extend(n.path_data().iter().flat_map(|p| &p.subpaths).flat_map(|s| &s.anchors).map(|a| a.p)));
    assert_eq!(corners.len(), 12, "the letter is one shape with twelve corners");
    // The letter's outline with each side in four parts.
    let outline = |x: f64| {
        let mut outline = String::new();
        for (i, a) in corners.iter().enumerate() {
            let b = corners[(i + 1) % corners.len()];
            for part in 0..4 {
                let at = a.lerp(b, f64::from(part) / 4.0);
                outline += &format!("{} {} {} ", x + at.x, 100.0 - at.y, if outline.is_empty() { "m" } else { "l" });
            }
        }
        outline
    };
    let content: String = at.iter().map(|&x| format!("{}{}h S ", letter(x), outline(x))).collect();
    page(&content)
}

/// Strokes along the glyphs of one line leave the room for the type and for the strokes held before them, so
/// more room never keeps fewer of them.
#[test]
fn long_strokes_along_glyphs_leave_the_room_for_those_before_them() {
    // The second letter is where the first one, 0.652 em wide, ends.
    let bytes = long_strokes_along_letters(&[10.0, 36.08]);
    // The type takes an object, and each stroke four.
    for (limit, kept) in [(4, 0), (5, 1), (6, 1), (7, 1), (8, 1), (9, 2)] {
        // The limit is this thread's, and `import_with_report` may read the file on another.
        let old = crate::import::TEST_MAX_OBJECTS.replace(limit);
        let r = crate::import::read(&bytes, &ImportOptions::default());
        crate::import::TEST_MAX_OBJECTS.set(old);
        let r = r.unwrap();
        assert_eq!(plain(&texts(&r.document)).concat(), "HH", "{limit}: {:?}", r.warnings);
        // The letters stroked in the type, and the strokes over it.
        let mut stroked = 0;
        r.document.walk(|n| {
            let own = n.appearance.stroke().is_some();
            stroked += match &n.kind {
                NodeKind::Text(t) => {
                    t.runs.iter().filter(|r| own || !matches!(r.style.stroke, Paint::None)).map(|r| r.text.chars().count()).sum::<usize>()
                }
                _ => usize::from(own),
            };
        });
        assert_eq!(stroked, kept, "{limit}: {:?}", r.warnings);
        assert_eq!(r.warnings.iter().any(|w| w == crate::import::TOO_MANY_OBJECTS), kept < 2, "{limit}: {:?}", r.warnings);
    }
}

/// The points of a stroke along the outline of the glyph before it count too. Without room for them the
/// stroke is left out and the type stays.
#[test]
fn a_long_stroke_along_a_glyph_counts_for_its_points() {
    let bytes = long_strokes_along_letters(&[20.0]);
    for (limit, left_out) in [(100, false), (3, true)] {
        // The limit is this thread's, and `import_with_report` may read the file on another.
        let old = crate::import::TEST_MAX_OBJECTS.replace(limit);
        let r = crate::import::read(&bytes, &ImportOptions::default());
        crate::import::TEST_MAX_OBJECTS.set(old);
        let r = r.unwrap();
        assert_eq!(plain(&texts(&r.document)), ["H"], "{limit}: {:?}", r.warnings);
        let mut has_stroke = false;
        // The stroke of the glyph's outline is the type object's own.
        r.document.walk(|n| has_stroke |= n.appearance.stroke().is_some());
        assert_eq!(has_stroke, !left_out, "{limit}");
        assert_eq!(r.warnings.iter().any(|w| w == crate::import::TOO_MANY_OBJECTS), left_out, "{limit}: {:?}", r.warnings);
    }
}

/// The letters of a span wait for its end while the cell of their pattern is read for each of them:
/// they stay one line with the span's replacement text, and none goes into the pattern.
#[test]
fn a_span_filled_with_a_tiling_pattern_keeps_its_replacement_text() {
    let p = first_extra(1);
    let cell = crate::tests_import_fidelity::stream(
        "/PatternType 1 /PaintType 1 /TilingType 1 /BBox [0 0 10 10] /XStep 10 /YStep 10 /Resources << >>",
        "1 0 0 rg 0 0 5 5 re f",
    );
    let content = "/Span << /ActualText (Hi) >> BDC BT /Pattern cs /P0 scn /F1 10 Tf 20 60 Td (HHH) Tj ET EMC";
    let page = PdfPage { resources: format!("/Pattern << /P0 {p} 0 R >> {SOURCE_SANS_H}"), ..PdfPage::new(100.0, 100.0, content) };
    let d = import(&vectorcraft_testkit::pdf::pdf_with(&[page], &[&cell], None)).unwrap();
    let t = texts(&d);
    assert_eq!(plain(&t), ["Hi"]);
    assert!(matches!(t[0].first_style().fill, Paint::Pattern { .. }), "{:?}", t[0].first_style().fill);
}

#[test]
fn unwrapped_lines_stay_lines_when_unpainted_or_painted_in_different_ways() {
    for (first, second) in [(3, 3), (0, 1)] {
        let content = format!("BT /F1 10 Tf {first} Tr 20 60 Td (HHH) Tj {second} Tr 0 -12 Td (HHH) Tj ET");
        let page = PdfPage { resources: SOURCE_SANS_H.into(), ..PdfPage::new(100.0, 100.0, &content) };
        let t = texts(&import(&vectorcraft_testkit::pdf::pdf(&[page], None)).unwrap());
        assert_eq!(plain(&t), ["HHH", "HHH"], "{first} Tr, {second} Tr");
    }
}

/// A stroke drawn as outlines over (or under) see-through type keeps its own opacity: the type's
/// opacity goes to a fill of the object's own, not to the stroke too. At the page's edge, where the
/// stroke reaches past it, the one object is in one clip to the page.
#[test]
fn a_stroke_on_the_glyph_outlines_of_see_through_type_keeps_its_opacity() {
    let resources = format!("/ExtGState << /G0 << /ca 0.5 >> /G1 << /ca 1 >> >> {HELVETICA}");
    for (y, clipped) in [(50.0, false), (0.1, true)] {
        let text = format!("/G0 gs BT 1 0 0 rg /F1 24 Tf 10 {y} Td (Hi) Tj ET /G1 gs");
        let stroke = format!("0 0 1 RG 0.5 w {}{}", outline('H', 10.0, y), outline('i', 10.0 + 0.722 * 24.0, y));
        for (content, over) in [(format!("{text} {stroke}"), true), (format!("{stroke} {text}"), false)] {
            let page = PdfPage { resources: resources.clone(), ..PdfPage::new(100.0, 100.0, &content) };
            let d = import(&vectorcraft_testkit::pdf::pdf(&[page], None)).unwrap();
            let art = d.layers[0].children().unwrap();
            assert_eq!(art.len(), 1, "at {y}, over {over}: {art:?}");
            assert_eq!(plain(&texts(&d)), ["Hi"]);
            let n = match &art[0].kind {
                NodeKind::Group { children, clip: true } if clipped => &children[1],
                _ => &art[0],
            };
            assert!(matches!(n.kind, NodeKind::Text(_)), "at {y}, over {over}: {art:?}");
            assert_eq!(std::sync::Arc::ptr_eq(n, &art[0]), !clipped, "at {y}, over {over}: {art:?}");
            let (below, above) = n.appearance.split_contents();
            let (stroke, fill) = if over { (above.last(), above.first()) } else { (below.first(), above.first()) };
            assert_eq!(n.opacity, 1.0, "at {y}, over {over}");
            assert!(matches!(stroke, Some(AppearanceItem::Stroke(s)) if s.opacity == 1.0), "at {y}, over {over}: {stroke:?}");
            assert!(matches!(fill, Some(AppearanceItem::Fill(f)) if (f.opacity - 0.5).abs() < 0.01), "at {y}, over {over}: {fill:?}");
        }
    }
}

#[test]
fn lines_with_a_stroke_on_their_glyph_outlines_join_only_with_plain_paint() {
    let gradient = "/Pattern << /P0 << /PatternType 2 /Shading << /ShadingType 2 /ColorSpace /DeviceRGB /Coords [0 0 100 0] \
                    /Function << /FunctionType 2 /Domain [0 1] /C0 [1 0 0] /C1 [0 0 1] /N 1 >> /Extend [true true] >> >> >>";
    // Each line is followed by its glyphs' outlines, stroked alike.
    for (stroke, expected) in [("/Pattern CS /P0 SCN", vec!["Hi", "Hi"]), ("0 0 1 RG", vec!["Hi\nHi"])] {
        let line = |y| {
            format!("BT 1 0 0 rg /F1 24 Tf 10 {y} Td (Hi) Tj ET {stroke} 0.5 w {}{}", outline('H', 10.0, y), outline('i', 10.0 + 0.722 * 24.0, y))
        };
        let content = line(50.0) + &line(20.0);
        let page = PdfPage { resources: format!("{gradient} {HELVETICA}"), ..PdfPage::new(100.0, 100.0, &content) };
        let d = import(&vectorcraft_testkit::pdf::pdf(&[page], None)).unwrap();
        let art = d.layers[0].children().unwrap();
        assert_eq!(art.len(), expected.len(), "{stroke}: {art:?}");
        assert_eq!(plain(&texts(&d)), expected);
        for n in art {
            let [AppearanceItem::Stroke(st)] = n.appearance.items.as_slice() else { panic!("{:?}", n.appearance) };
            if stroke.starts_with("/Pattern") {
                assert!(matches!(st.paint, Paint::Gradient(_)));
            } else {
                assert_eq!(st.paint.color(), Some(Color::rgb(0.0, 0.0, 1.0)));
            }
            assert!((st.width - 0.5).abs() < 1e-6);
        }
    }
}

#[test]
fn unwrapped_lines_with_many_runs_join_in_blocks() {
    use std::fmt::Write as _;

    let mut content = String::new();
    let mut expected = vec![];
    for i in 0..600 {
        let fill = if i % 2 == 0 { "1 0 0 rg" } else { "0 0 1 rg" };
        let y = 7300 - i * 12;
        write!(content, "BT {fill} /F1 10 Tf 20 {y} Td ({i}) Tj ET ").unwrap();
        expected.push(i.to_string());
    }
    let page = PdfPage { resources: HELVETICA.into(), ..PdfPage::new(100.0, 7400.0, &content) };
    let t = texts(&import(&vectorcraft_testkit::pdf::pdf(&[page], None)).unwrap());
    assert!(t.len() > 1);
    assert!(t.iter().any(|t| t.runs.len() > 1));
    assert!(t.iter().all(|t| t.runs.len() <= 512));
    assert_eq!(plain(&t).join("\n"), expected.join("\n"));
}

#[test]
fn centered_wrapped_lines_with_many_runs_stay_lines() {
    use std::fmt::Write as _;

    // "H HH" fits a frame as wide as "HHHHH": the spaces were typed before Returns.
    let mut content = String::new();
    let mut expected = vec![];
    for i in 0..600 {
        let text = ["H", "HH", "HHHHH"][i % 3];
        let x = 50.0 - text.len() as f64 * 3.26;
        let y = 7300 - i * 12;
        let fill = if i % 2 == 0 { "1 0 0 rg" } else { "0 0 1 rg" };
        write!(content, "BT {fill} /F1 10 Tf {x} {y} Td ({text} ) Tj ET ").unwrap();
        expected.push(text);
    }
    let page = PdfPage { resources: SOURCE_SANS_H.into(), ..PdfPage::new(100.0, 7400.0, &content) };
    let t = texts(&import(&vectorcraft_testkit::pdf::pdf(&[page], None)).unwrap());
    assert_eq!(plain(&t).iter().map(|s| s.trim_end()).collect::<Vec<_>>(), expected);
}

#[test]
fn lines_with_different_stroke_weights_join_when_their_ink_is_apart() {
    for (first, second, want) in [(7.0, 0.5, 1), (0.5, 7.0, 1), (7.0, 6.0, 2)] {
        let content = format!("BT 0 0 1 RG 2 Tr /F1 10 Tf {first} w 20 60 Td (HHH) Tj {second} w 0 -12 Td (HHH) Tj ET");
        let page = PdfPage { resources: SOURCE_SANS_H.to_string(), ..PdfPage::new(100.0, 100.0, &content) };
        let t = texts(&import(&vectorcraft_testkit::pdf::pdf(&[page], None)).unwrap());
        assert_eq!(t.len(), want, "{first}, {second}: {:?}", plain(&t));
    }
}

#[test]
fn a_line_set_closer_to_the_lines_after_it_goes_with_them() {
    let body = [(68.0, "Hooks"), (80.0, "Swivels"), (92.0, "Leads")];
    // A title 18 pt above lines 12 pt apart.
    let mut lines = aligned(0.0, &[(50.0, "Tackle")]);
    lines.extend(aligned(0.0, &body));
    assert_eq!(plain(&texts(&import(&source_sans(&lines)).unwrap())), ["Tackle", "Hooks\nSwivels\nLeads"]);
    // Lines further from the ones before them than those are from each other.
    let lines = aligned(0.0, &[(50.0, "Hooks"), (62.0, "Swivels"), (80.0, "Tackle"), (92.0, "Leads")]);
    assert_eq!(plain(&texts(&import(&source_sans(&lines)).unwrap())), ["Hooks\nSwivels", "Tackle\nLeads"]);
    // A title centered over the first of lines sharing their left edge, at their leading.
    let title = 100.0 + (set_width("Hooks", 10.0) - set_width("Tackle box", 10.0)) / 2.0;
    let mut lines = vec![(title as f32, 56.0, 10.0, "Tackle box")];
    lines.extend(aligned(0.0, &body));
    assert_eq!(plain(&texts(&import(&source_sans(&lines)).unwrap())), ["Tackle box", "Hooks\nSwivels\nLeads"]);
}
