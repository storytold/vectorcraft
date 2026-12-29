//! The pictures and text boxes of a placed Word document (File → Place): inline graphics of its
//! text, and text after its text.

use craft_geom::Rect;
use serde_json::{Value, json};
use vectorcraft_doc::source::{SourceError, with_free};
use vectorcraft_doc::{ImageObject, Node, NodeKind, TextObject};

use super::links::png;
use crate::*;

pub(super) const RED: [u8; 3] = [220, 30, 30];
pub(super) const BLUE: [u8; 3] = [30, 60, 220];
/// An inline graphic's character.
pub(super) const ART: char = '\u{FFFC}';
/// The warning about a document's text boxes.
pub(super) const BOXES: &str = "the Word document's text boxes were placed after its text";

/// The Transitional and Strict forms of the start of each namespace name.
pub(super) const TRANSITIONAL: [&str; 3] = [
    "http://schemas.openxmlformats.org/wordprocessingml/2006/main",
    "http://schemas.openxmlformats.org/drawingml/2006/",
    "http://schemas.openxmlformats.org/officeDocument/2006/relationships",
];
pub(super) const STRICT: [&str; 3] = [
    "http://purl.oclc.org/ooxml/wordprocessingml/main",
    "http://purl.oclc.org/ooxml/drawingml/",
    "http://purl.oclc.org/ooxml/officeDocument/relationships",
];

/// The main part of a Word document with `body` inside `w:body`.
pub(super) fn main_part(body: &str) -> String {
    let [w, d, r] = TRANSITIONAL;
    format!(
        r#"<w:document xmlns:w="{w}" xmlns:wp="{d}wordprocessingDrawing" xmlns:a="{d}main" xmlns:pic="{d}picture" xmlns:r="{r}" xmlns:mc="http://schemas.openxmlformats.org/markup-compatibility/2006" xmlns:v="urn:schemas-microsoft-com:vml" xmlns:wpg="http://schemas.microsoft.com/office/word/2010/wordprocessingGroup" xmlns:wpc="http://schemas.microsoft.com/office/word/2010/wordprocessingCanvas" xmlns:wps="http://schemas.microsoft.com/office/word/2010/wordprocessingShape"><w:body>{body}</w:body></w:document>"#
    )
}

/// A Word document's package: the main part `main`, its picture relationships (`id`, `target`; a
/// target with `:` is outside the package) and the parts `media`.
pub(super) fn package(main: &str, rels: &[(&str, &str)], media: &[(&str, &[u8])]) -> Vec<u8> {
    let rels: String = rels
        .iter()
        .map(|(id, target)| {
            let mode = if target.contains(':') { r#" TargetMode="External""# } else { "" };
            format!(r#"<Relationship Id="{id}" Type="{}/image" Target="{target}"{mode}/>"#, TRANSITIONAL[2])
        })
        .collect();
    let rels = format!(r#"<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">{rels}</Relationships>"#);
    let mut files = vec![("word/document.xml", main.as_bytes()), ("word/_rels/document.xml.rels", rels.as_bytes())];
    files.extend(media);
    cmd::fileio::zip::store(&files).unwrap()
}

/// A document of `body` with one red picture, `rId1`, 20 by 10 pixels.
fn with_picture(body: &str) -> Vec<u8> {
    package(&main_part(body), &[("rId1", "media/image1.png")], &[("word/media/image1.png", &png(20, 10, RED))])
}

/// The `pic:pic` element of the relationship `id`, with `crop` in its fill and `turn` on its
/// transform, `w` by `h` points.
pub(super) fn pic(id: &str, (w, h): (u32, u32), crop: &str, turn: &str) -> String {
    let (cx, cy) = (w * 12_700, h * 12_700);
    format!(
        r#"<pic:pic><pic:blipFill><a:blip r:embed="{id}"/>{crop}<a:stretch/></pic:blipFill><pic:spPr><a:xfrm {turn}><a:ext cx="{cx}" cy="{cy}"/></a:xfrm></pic:spPr></pic:pic>"#
    )
}

/// `graphic` in a drawing `w` by `h` points: `wp:inline` or `wp:anchor`.
pub(super) fn frame(kind: &str, graphic: &str, (w, h): (u32, u32)) -> String {
    let (cx, cy) = (w * 12_700, h * 12_700);
    format!(
        r#"<w:drawing><wp:{kind}><wp:extent cx="{cx}" cy="{cy}"/><wp:docPr id="1" name="Drawing"/><a:graphic><a:graphicData>{graphic}</a:graphicData></a:graphic></wp:{kind}></w:drawing>"#
    )
}

/// The DrawingML form `choice` and the VML form `fallback` of a drawing as alternate content.
pub(super) fn alternate(choice: &str, fallback: &str) -> String {
    format!(r#"<mc:AlternateContent><mc:Choice Requires="wps">{choice}</mc:Choice><mc:Fallback>{fallback}</mc:Fallback></mc:AlternateContent>"#)
}

/// A DrawingML group `size` points holding `inside`, whose shapes are placed in units `units`
/// points wide and high in all, with `turn` on its transform.
pub(super) fn group(turn: &str, size: (u32, u32), units: (u32, u32), inside: &str) -> String {
    let [cx, cy, across, down] = [size.0, size.1, units.0, units.1].map(|v| v * 12_700);
    format!(
        r#"<wpg:grpSp><wpg:grpSpPr><a:xfrm {turn}><a:off x="0" y="0"/><a:ext cx="{cx}" cy="{cy}"/><a:chOff x="0" y="0"/><a:chExt cx="{across}" cy="{down}"/></a:xfrm></wpg:grpSpPr>{inside}</wpg:grpSp>"#
    )
}

/// A DrawingML text box holding the paragraphs `inside`.
fn text_box(inside: &str) -> String {
    format!("<wps:wsp><wps:txbx><w:txbxContent>{inside}</w:txbxContent></wps:txbx><wps:bodyPr/></wps:wsp>")
}

/// A drawing of a DrawingML text box holding the paragraphs `inside`.
pub(super) fn boxed(inside: &str) -> String {
    frame("anchor", &text_box(inside), (40, 40))
}

/// A VML text box holding the paragraphs `inside`, with `style` on its shape.
fn vml_boxed(style: &str, inside: &str) -> String {
    format!(r#"<w:pict><v:shape style="{style}"><v:textbox><w:txbxContent>{inside}</w:txbxContent></v:textbox></v:shape></w:pict>"#)
}

/// The picture of the relationship `id` inline in the text, `size` points.
pub(super) fn inline(id: &str, size: (u32, u32)) -> String {
    frame("inline", &pic(id, size, "", ""), size)
}

pub(super) fn run(inside: &str) -> String {
    format!("<w:r>{inside}</w:r>")
}

pub(super) fn words(text: &str) -> String {
    run(&format!(r#"<w:t xml:space="preserve">{text}</w:t>"#))
}

pub(super) fn paragraph(runs: &str) -> String {
    format!("<w:p>{runs}</w:p>")
}

pub(super) fn session() -> Session {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 800, "height": 800})).unwrap();
    s
}

/// The type `docx` places in `s`, and the command's warnings.
pub(super) fn place(s: &mut Session, docx: &[u8]) -> (TextObject, Vec<String>) {
    let r = s.execute("file.place", &json!({"name": "letter.docx", "dataBase64": vectorcraft_format::base64_encode(docx)})).unwrap();
    assert_eq!(r["format"], "docx");
    let warnings = r["warnings"].as_array().map_or(vec![], |w| w.iter().filter_map(Value::as_str).map(str::to_string).collect());
    let node = s.doc().unwrap().doc.node(NodeId(r["ids"][0].as_u64().unwrap())).unwrap().clone();
    let NodeKind::Text(t) = node.kind else { panic!("not type") };
    (*t, warnings)
}

/// The type `docx` places in a square frame with sides of `side` points.
fn place_in(s: &mut Session, docx: &[u8], side: u32) -> TextObject {
    let params = json!({"name": "letter.docx", "dataBase64": vectorcraft_format::base64_encode(docx), "rect": [0, 0, side, side]});
    let r = s.execute("file.place", &params).unwrap();
    assert_eq!(r["warnings"], json!([]));
    let node = s.doc().unwrap().doc.node(NodeId(r["ids"][0].as_u64().unwrap())).unwrap().clone();
    let NodeKind::Text(t) = node.kind else { panic!("not type") };
    *t
}

/// The symbol each inline graphic of `t` shows.
pub(super) fn shown(t: &TextObject) -> Vec<&str> {
    t.runs.iter().filter_map(|r| r.inline.as_ref()).map(|i| i.symbol.as_str()).collect()
}

/// The size and position of `t`'s inline graphics as they are drawn, and the baseline each is on.
pub(super) fn drawn(t: &TextObject) -> Vec<(Rect, f64)> {
    let layout = vectorcraft_text::layout(vectorcraft_text::FontDb::global(), t);
    layout.inlines.iter().map(|i| (i.bounds, layout.glyphs[i.glyph].origin.y)).collect()
}

/// The art of the symbol `name`.
pub(super) fn symbol(s: &Session, name: &str) -> Node {
    let doc = &s.doc().unwrap().doc;
    (*doc.symbols.iter().find(|s| s.name == name).unwrap_or_else(|| panic!("no symbol {name}")).art).clone()
}

/// The images in `node`.
pub(super) fn images(node: &Node) -> Vec<ImageObject> {
    let mut found = vec![];
    node.walk(&mut |n| {
        if let NodeKind::Image(im) = &n.kind {
            found.push((**im).clone());
        }
    });
    found
}

/// The symbols whose names start with "Picture".
pub(super) fn picture_symbols(s: &Session) -> usize {
    s.doc().unwrap().doc.symbols.iter().filter(|s| s.name.starts_with("Picture")).count()
}

#[track_caller]
pub(super) fn assert_size(r: Rect, (w, h): (f64, f64)) {
    assert!((r.width() - w).abs() < 0.01 && (r.height() - h).abs() < 0.01, "{r:?} is not {w} by {h}");
}

#[track_caller]
pub(super) fn assert_near(a: f64, b: f64) {
    assert!((a - b).abs() < 0.01, "{a} is not {b}");
}

/// A picture is one character of the text where it is in the file, at the file's size, standing on
/// the baseline; the text, the symbol and the image are one undo step.
#[test]
fn an_inline_picture_is_an_inline_graphic_of_the_text() {
    let mut s = session();
    let body = paragraph(&[words("Before "), run(&inline("rId1", (72, 36))), words(" after")].concat());
    let (t, warnings) = place(&mut s, &with_picture(&body));
    assert_eq!(t.plain_text(), format!("Before {ART} after"));
    assert_eq!(shown(&t), ["Picture"]);
    assert_eq!(warnings, Vec::<String>::new());
    let art = drawn(&t);
    let [(bounds, baseline)] = art[..] else { panic!("one graphic: {art:?}") };
    assert_size(bounds, (72.0, 36.0));
    assert_near(bounds.y1, baseline);
    let pictures = images(&symbol(&s, "Picture"));
    let [image] = &pictures[..] else { panic!("one image: {pictures:?}") };
    assert_eq!((image.width, image.height), (20, 10));
    assert!(image.link.is_none(), "embedded");
    assert!(s.doc().unwrap().doc.images.contains_key(&image.key), "its file is in the document");
    s.execute("edit.undo", &json!({})).unwrap();
    assert_eq!(picture_symbols(&s), 0, "one undo step takes the symbol out");
    let mut left = 0;
    s.doc().unwrap().doc.walk(|n| left += usize::from(matches!(n.kind, NodeKind::Text(_))));
    assert_eq!(left, 0, "and the text");
}

/// An anchored picture goes where its anchor is in the text. Text around it keeps its formatting,
/// and underline and strikethrough don't run through a picture.
#[test]
fn an_anchored_picture_goes_where_its_anchor_is() {
    let mut s = session();
    let anchored = frame("anchor", &pic("rId1", (50, 50), "", ""), (50, 50));
    let underlined = |inside: &str| run(&format!(r#"<w:rPr><w:u w:val="single"/></w:rPr>{inside}"#));
    let body = [paragraph(&words("First")), paragraph(&[underlined("<w:t>Sec</w:t>"), underlined(&anchored), underlined("<w:t>ond</w:t>")].concat())]
        .concat();
    let (t, warnings) = place(&mut s, &with_picture(&body));
    assert_eq!(t.plain_text(), format!("First\nSec{ART}ond"));
    assert_eq!(warnings, Vec::<String>::new());
    assert_size(drawn(&t)[0].0, (50.0, 50.0));
    let lined: Vec<_> = t.runs.iter().filter(|r| r.style.underline).map(|r| r.text.as_str()).collect();
    assert_eq!(lined, ["Sec", "ond"]);
}

/// A crop shows part of the image at the picture's size, a turn turns the box, and a flip mirrors
/// it.
#[test]
fn a_picture_is_cropped_turned_and_flipped() {
    let mut s = session();
    let body = [
        paragraph(&run(&frame("inline", &pic("rId1", (60, 20), r#"<a:srcRect l="25000" b="50%"/>"#, ""), (60, 20)))),
        // The extent of a picture turned by a quarter is that of the box around it.
        paragraph(&run(&frame("inline", &pic("rId1", (60, 20), "", r#"rot="5400000""#), (20, 60)))),
        paragraph(&run(&frame("inline", &pic("rId1", (60, 20), "", r#"flipH="1""#), (60, 20)))),
    ]
    .concat();
    let (t, warnings) = place(&mut s, &with_picture(&body));
    assert_eq!(warnings, Vec::<String>::new());
    assert_eq!(shown(&t), ["Picture", "Picture 2", "Picture 3"]);
    let art = drawn(&t);
    assert_eq!(art.len(), 3);
    for ((bounds, _), size) in art.iter().zip([(60.0, 20.0), (20.0, 60.0), (60.0, 20.0)]) {
        assert_size(*bounds, size);
    }
    let image = |name: &str| images(&symbol(&s, name))[0].clone();
    let whole = |im: &ImageObject| im.xf.transform_rect_bbox(Rect::new(0.0, 0.0, f64::from(im.width), f64::from(im.height)));
    // The picture shows three quarters of the image's width and half its height.
    let cropped = whole(&image("Picture"));
    assert_size(cropped, (80.0, 40.0));
    assert_near(cropped.x1, 30.0);
    assert_near(cropped.y0, -10.0);
    let NodeKind::Group { clip, .. } = symbol(&s, "Picture").kind else { panic!("the crop is a clipping group") };
    assert!(clip);
    // Turned clockwise, the image's left side is at the top; flipped, it is on the right.
    let turned = image("Picture 2").xf;
    assert_near((turned * craft_geom::Point::new(0.0, 5.0)).y, -30.0);
    let flipped = image("Picture 3").xf;
    assert_near((flipped * craft_geom::Point::new(0.0, 5.0)).x, 30.0);
}

/// A drawing with several frames, inline or anchored, shows the picture of the last one.
#[test]
fn a_drawing_of_several_frames_shows_the_last() {
    let mut s = session();
    let [first, last] = ["inline", "anchor"].map(|kind| {
        let size = if kind == "inline" { (60, 30) } else { (40, 20) };
        frame(kind, &pic("rId1", size, "", ""), size)
    });
    let both = format!("{}{}", first.trim_end_matches("</w:drawing>"), last.trim_start_matches("<w:drawing>"));
    let (t, warnings) = place(&mut s, &with_picture(&paragraph(&run(&both))));
    assert_eq!(warnings, Vec::<String>::new());
    let art = drawn(&t);
    let [(bounds, _)] = art[..] else { panic!("one graphic: {art:?}") };
    assert_size(bounds, (40.0, 20.0));
}

/// Only the text box in the last frame of a drawing is placed.
#[test]
fn a_drawing_of_several_frames_places_the_last_text_box() {
    let mut s = session();
    let [first, last] = ["First", "Last"].map(|text| boxed(&paragraph(&words(text))));
    let both = format!("{}{}", first.trim_end_matches("</w:drawing>"), last.trim_start_matches("<w:drawing>"));
    let (t, warnings) = place(&mut s, &with_picture(&paragraph(&[words("Text"), run(&both)].concat())));
    assert_eq!(t.plain_text(), "Text\nLast");
    assert_eq!(warnings, [BOXES]);
}

/// A right-aligned list marker before a picture ends where the paragraph's first line starts. It is
/// drawn in the picture's formatting, which has no small caps and is larger than the text's when the
/// picture is tall.
#[test]
fn a_right_aligned_list_marker_ends_at_the_indent_before_a_picture() {
    let numbering = format!(
        r#"<w:numbering xmlns:w="{}"><w:abstractNum w:abstractNumId="1"><w:lvl w:ilvl="0"><w:start w:val="88"/><w:numFmt w:val="lowerRoman"/><w:lvlText w:val="%1."/><w:lvlJc w:val="right"/><w:pPr><w:ind w:left="2160"/></w:pPr></w:lvl></w:abstractNum><w:num w:numId="1"><w:abstractNumId w:val="1"/></w:num></w:numbering>"#,
        TRANSITIONAL[0]
    );
    let image = png(20, 10, RED);
    for (props, size) in [("<w:smallCaps/>", (40, 20)), (r#"<w:sz w:val="2"/>"#, (30, 150))] {
        let picture = run(&format!("<w:rPr>{props}</w:rPr>{}", inline("rId1", size)));
        let list = r#"<w:pPr><w:numPr><w:ilvl w:val="0"/><w:numId w:val="1"/></w:numPr></w:pPr>"#;
        let parts = [("word/media/image1.png", image.as_slice()), ("word/numbering.xml", numbering.as_bytes())];
        let docx = package(&main_part(&paragraph(&[list, picture.as_str()].concat())), &[("rId1", "media/image1.png")], &parts);
        let (t, warnings) = place(&mut session(), &docx);
        assert_eq!(warnings, Vec::<String>::new());
        assert!(t.paragraph_styles()[0].list.is_some(), "{props}: the marker is a list's");
        let layout = vectorcraft_text::layout(vectorcraft_text::FontDb::global(), &t);
        // The tab after the marker starts where the marker ends.
        let end = layout.glyphs[layout.inlines[0].glyph - 1].origin.x;
        assert!((end - 108.0).abs() < 0.01, "{props}: the marker ends at {end}");
    }
}

/// A picture that shows a sliver of its image keeps the rest of it within the canvas: its symbol is
/// smaller, and the picture has the document's size in the text.
#[test]
fn a_sliver_of_an_image_keeps_the_rest_within_the_canvas() {
    let mut s = session();
    let size = (9_000, 4_500);
    let sliver = frame("inline", &pic("rId1", size, r#"<a:srcRect l="99800"/>"#, ""), size);
    let docx = with_picture(&paragraph(&run(&sliver)));
    let t = place_in(&mut s, &docx, 12_000);
    let image = images(&symbol(&s, "Picture"))[0].clone();
    // At the document's size the image's left side is 4,495,500 pt from the symbol's origin.
    let whole = image.xf.transform_rect_bbox(Rect::new(0.0, 0.0, f64::from(image.width), f64::from(image.height)));
    assert!(whole.x0 >= -MAX_COORD && whole.x1 <= MAX_COORD, "{whole:?}");
    assert_size(drawn(&t)[0].0, (9_000.0, 4_500.0));
}

/// A photo that says its camera was turned is shown as its pixels are stored: the document has the
/// size and the turn of those.
#[test]
fn a_photo_is_not_turned_by_its_camera_orientation() {
    // A PNG with an `eXIf` chunk after its header: one TIFF entry, Orientation 6.
    let tiff = [&b"II*\0\x08\0\0\0\x01\0"[..], &[0x12, 0x01, 3, 0, 1, 0, 0, 0, 6, 0, 0, 0], &[0; 4]].concat();
    let chunk = [&b"eXIf"[..], &tiff].concat();
    let plain = png(20, 10, RED);
    let photo = [&plain[..33], &(tiff.len() as u32).to_be_bytes(), &chunk, &crc32fast::hash(&chunk).to_be_bytes(), &plain[33..]].concat();
    assert!(vectorcraft_doc::cmyk::exif_orientation(&photo).is_some());
    let mut s = session();
    let body = paragraph(&run(&inline("rId1", (60, 30))));
    let (t, _) = place(&mut s, &package(&main_part(&body), &[("rId1", "media/image1.png")], &[("word/media/image1.png", &photo)]));
    assert_size(drawn(&t)[0].0, (60.0, 30.0));
    let image = images(&symbol(&s, "Picture"))[0].clone();
    assert_eq!((image.width, image.height), (10, 20), "the image itself is upright");
    // The first stored pixel, at the top right of the upright image, is at the top left.
    let first = image.xf * craft_geom::Point::new(10.0, 0.0);
    assert_near(first.x, -30.0);
    assert_near(first.y, -15.0);
}

/// `mc:AlternateContent` holds one picture in several forms, and is one picture: the first form
/// that can be read.
#[test]
fn a_picture_in_alternate_content_is_placed_once() {
    let mut s = session();
    let vml = |id: &str| format!(r#"<w:pict><v:shape style="width:30pt;height:15pt"><v:imagedata r:id="{id}"/></v:shape></w:pict>"#);
    let shape = frame("inline", "<wps:wsp><wps:bodyPr/></wps:wsp>", (40, 40));
    let body = [
        paragraph(&run(&alternate(&inline("rId1", (60, 30)), &vml("rId1")))),
        paragraph(&run(&alternate(&inline("rIdMissing", (60, 30)), &vml("rId1")))),
        paragraph(&run(&alternate(&shape, ""))),
        paragraph(&words("End")),
    ]
    .concat();
    let (t, warnings) = place(&mut s, &with_picture(&body));
    assert_eq!(t.plain_text(), format!("{ART}\n{ART}\n\nEnd"));
    assert_eq!(warnings, Vec::<String>::new());
    let art = drawn(&t);
    assert_eq!(art.len(), 2);
    assert_size(art[0].0, (60.0, 30.0));
    assert_size(art[1].0, (30.0, 15.0));
}

/// A picture whose image is in several formats shows the first one that can be read, and one
/// without an image is left out with a warning.
#[test]
fn an_image_in_alternate_content_is_the_first_that_can_be_read() {
    let mut s = session();
    let blip = r#"<a:blip r:embed="rId1"/>"#;
    let forms = format!(
        r#"<mc:AlternateContent><mc:Choice Requires="ma"><a:blip r:embed="rIdPdf"/></mc:Choice><mc:Fallback>{blip}</mc:Fallback></mc:AlternateContent>"#
    );
    let several = inline("rId1", (60, 30)).replace(blip, &forms);
    let empty = inline("rId1", (60, 30)).replace(blip, "<a:blip/>");
    let body = paragraph(&[run(&several), words("Text"), run(&empty)].concat());
    let rels = [("rId1", "media/image1.png"), ("rIdPdf", "media/image1.pdf")];
    let red = png(20, 10, RED);
    let media: [(&str, &[u8]); 2] = [("word/media/image1.png", &red), ("word/media/image1.pdf", b"%PDF-1.4")];
    let (t, warnings) = place(&mut s, &package(&main_part(&body), &rels, &media));
    assert_eq!(t.plain_text(), format!("{ART}Text"));
    assert_eq!(warnings, ["1 picture in the Word document was left out: missing from the document or damaged"]);
    assert_size(drawn(&t)[0].0, (60.0, 30.0));
}

/// A picture scaled to the frame's height leaves room below the baseline for the text on its line.
#[test]
fn a_tall_picture_leaves_room_for_the_text_beside_it() {
    let mut s = session();
    let large = run(r#"<w:rPr><w:sz w:val="120"/></w:rPr><w:t>gy</w:t>"#);
    let body = paragraph(&[run(&inline("rId1", (200, 2000))), large].concat());
    let (t, _) = place(&mut s, &with_picture(&body));
    let layout = vectorcraft_text::layout(vectorcraft_text::FontDb::global(), &t);
    let [art] = &layout.inlines[..] else { panic!("the picture isn't in the frame") };
    assert!(art.bounds.height() > 400.0, "{:?}", art.bounds);
    let letters = layout.glyphs.iter().filter(|g| g.len > 0 && g.byte >= ART.len_utf8()).count();
    assert_eq!(letters, 2, "and so are both letters");
}

/// Text typed after a picture has the leading of the text around it, not the picture's.
#[test]
fn text_typed_after_a_picture_does_not_take_its_leading() {
    let mut s = session();
    let body = [paragraph(&words("Above")), paragraph(&run(&inline("rId1", (100, 300))))].concat();
    let (t, _) = place(&mut s, &with_picture(&body));
    let picture = t.runs.iter().find(|r| r.inline.is_some()).unwrap();
    assert!(picture.style.leading.is_some_and(|l| l > 300.0), "{:?}", picture.style.leading);
    let end = t.plain_text().len();
    let typed = vectorcraft_text::edit::insertion_style(&t.runs, end, end);
    assert_eq!(typed.leading, t.runs[0].style.leading);
    let over = vectorcraft_text::edit::insertion_style(&t.runs, end - ART.len_utf8(), end);
    assert_eq!(over.leading, t.runs[0].style.leading);
    // A character style made at the caret has it too.
    s.execute("charStyle.new", &json!({"name": "Caption", "start": end})).unwrap();
    let style = s.doc().unwrap().doc.char_styles.iter().find(|c| c.name == "Caption").unwrap().clone();
    assert_eq!(style.attrs.get("leading"), Some(&json!(t.runs[0].style.leading)));
}

/// A VML picture (`w:pict`) has the size and crop of its shape.
#[test]
fn a_vml_picture_is_placed() {
    let mut s = session();
    let shape =
        r#"<w:pict><v:shape style="position:absolute;width:1in;height:48px"><v:imagedata r:id="rId1" cropright="32768f"/></v:shape></w:pict>"#;
    let (t, warnings) = place(&mut s, &with_picture(&paragraph(&[words("Seal "), run(shape)].concat())));
    assert_eq!(t.plain_text(), format!("Seal {ART}"));
    assert_eq!(warnings, Vec::<String>::new());
    assert_size(drawn(&t)[0].0, (72.0, 36.0));
    assert!(matches!(symbol(&s, "Picture").kind, NodeKind::Group { clip: true, .. }), "cropped");
}

/// A picture linked to a file outside the package is never read, and is left out with a warning.
#[test]
fn a_linked_picture_is_left_out() {
    let mut s = session();
    let linked = frame("inline", r#"<pic:pic><pic:blipFill><a:blip r:link="rId2"/></pic:blipFill></pic:pic>"#, (40, 40));
    let vml = r#"<w:pict><v:shape style="width:30pt;height:15pt"><v:imagedata src="https://example.com/seal.png"/></v:shape></w:pict>"#;
    let body = paragraph(&[words("Text"), run(&inline("rId1", (40, 40))), run(&linked), run(vml), words(" stays")].concat());
    let rels = [("rId1", "file:///C:/pictures/logo.png"), ("rId2", "https://example.com/logo.png")];
    let (t, warnings) = place(&mut s, &package(&main_part(&body), &rels, &[]));
    assert_eq!(t.plain_text(), "Text stays");
    assert_eq!(warnings, ["3 pictures in the Word document were left out: linked to a file outside the document"]);
    assert_eq!(picture_symbols(&s), 0);
}

/// A picture whose crop leaves less than a thousandth of its image is left out without a warning,
/// whether its file is in the package or linked, or it names none. With a larger part left, a linked
/// one and one that names no file have their warnings.
#[test]
fn a_picture_cropped_away_is_left_out_without_a_warning() {
    let mut s = session();
    let drawing = |blip: &str, crop: &str| {
        let fill = format!("<a:blip {blip}/><a:srcRect {crop}/>");
        frame("inline", &format!("<pic:pic><pic:blipFill>{fill}</pic:blipFill></pic:pic>"), (40, 40))
    };
    let vml =
        |image: &str, crop: &str| format!(r#"<w:pict><v:shape style="width:30pt;height:15pt"><v:imagedata {image} {crop}/></v:shape></w:pict>"#);
    let mut placed = |pictures: String| {
        let rels = [("rId1", "media/image1.png"), ("rId2", "https://example.com/logo.png")];
        let main = main_part(&paragraph(&[words("Text"), run(&pictures)].concat()));
        let (t, warnings) = place(&mut s, &package(&main, &rels, &[("word/media/image1.png", &png(20, 10, RED))]));
        (t.plain_text(), warnings)
    };
    // A picture in the package, one whose relationship names a file outside it, and linked ones.
    let all = |crop: &str, vml_crop: &str| {
        let drawings = [r#"r:embed="rId1""#, r#"r:embed="rId2""#, r#"r:link="rId2""#].map(|blip| drawing(blip, crop)).concat();
        let shapes = [r#"r:id="rId2""#, r#"r:href="rId2""#, r#"src="https://example.com/seal.png""#].map(|image| vml(image, vml_crop)).concat();
        drawings + &shapes
    };
    // Pictures that name no image.
    let unnamed =
        |crop: &str, vml_crop: &str| [drawing("", crop), drawing(r#"r:embed="""#, crop), vml("", vml_crop), vml(r#"r:id="""#, vml_crop)].concat();
    // Crops of the whole image, and of all but 0.05% of it.
    for (crop, vml_crop) in [(r#"l="60000" r="40000""#, r#"croptop="0.5" cropbottom="32768f""#), (r#"l="99950""#, r#"cropleft="0.9995""#)] {
        let (text, warnings) = placed(all(crop, vml_crop) + &unnamed(crop, vml_crop));
        assert_eq!((text.as_str(), warnings), ("Text", vec![]), "{crop}");
    }
    let (text, warnings) = placed(all(r#"l="60000" r="30000""#, r#"croptop="0.5""#));
    assert_eq!(warnings, ["5 pictures in the Word document were left out: linked to a file outside the document"]);
    assert_eq!(text, format!("Text{ART}"));
    let (text, warnings) = placed(unnamed(r#"l="60000" r="30000""#, r#"croptop="0.5""#));
    assert_eq!(warnings, ["4 pictures in the Word document were left out: missing from the document or damaged"]);
    assert_eq!(text, "Text");
    // The other form of a picture that is cropped away isn't placed in its stead.
    for blip in [r#"r:link="rId2""#, ""] {
        let (text, warnings) = placed(alternate(&drawing(blip, r#"t="100%""#), &vml(r#"r:id="rId1""#, "")));
        assert_eq!((text.as_str(), warnings), ("Text", vec![]), "{blip}");
    }
}

/// A picture that can't be read is left out with a warning that says why, and the text is placed.
#[test]
fn pictures_that_cant_be_read_are_left_out() {
    let mut s = session();
    let ids = ["rIdNone", "rIdGone", "rIdUp", "rIdBad", "rIdPdf"];
    let runs: String = ids.iter().map(|id| run(&inline(id, (40, 40)))).collect();
    let rels = [
        ("rIdGone", "media/gone.png"),
        ("rIdUp", "../../../logo.png"),
        ("rIdBad", "media/bad.png"),
        ("rIdPdf", "media/image1.pdf"),
        ("rId1", "ok.png"),
    ];
    let red = png(20, 10, RED);
    let media: [(&str, &[u8]); 3] =
        [("word/media/bad.png", b"\x89PNG\r\n\x1a\nnot a header"), ("word/media/image1.pdf", b"%PDF-1.4"), ("word/ok.png", &red)];
    let body = paragraph(&[words("Text"), runs, run(&inline("rId1", (40, 20)))].concat());
    let (t, warnings) = place(&mut s, &package(&main_part(&body), &rels, &media));
    assert_eq!(t.plain_text(), format!("Text{ART}"), "the picture that can be read is placed");
    assert_eq!(
        warnings,
        [
            "1 picture in the Word document was left out: in a format that isn't placed from a Word document",
            "4 pictures in the Word document were left out: missing from the document or damaged",
        ]
    );
}

/// The bytes of a picture's part tell its format. A part named as a metafile isn't read in another
/// format, such as SVG, which can show files outside the document. The name of the first one also
/// ends in `.svg` where a long name is cut.
#[test]
fn a_part_that_is_only_named_a_metafile_is_left_out() {
    let mut s = session();
    // The comment is longer than the start of a file that is searched for an `svg` element.
    let comment = " ".repeat(5000);
    let svg =
        format!(r#"<!--{comment}--><svg xmlns="http://www.w3.org/2000/svg" width="20" height="10"><rect width="20" height="10" fill="red"/></svg>"#);
    let long = format!("{}.svg.wmf", "a".repeat(252));
    let body = paragraph(&[words("Text"), run(&inline("rId1", (40, 20))), run(&inline("rId2", (40, 20)))].concat());
    let rels = [("rId1", long.as_str()), ("rId2", "image.emf")];
    let part = format!("word/{long}");
    let media = [(part.as_str(), svg.as_bytes()), ("word/image.emf", svg.as_bytes())];
    let (t, warnings) = place(&mut s, &package(&main_part(&body), &rels, &media));
    assert_eq!(t.plain_text(), "Text");
    assert_eq!(warnings, ["2 pictures in the Word document were left out: in a format that isn't placed from a Word document"]);
    assert_eq!(picture_symbols(&s), 0);
}

/// The pictures in a group or a drawing canvas are inline graphics where its anchor is, and those
/// in a text box are in its text. A shape without a picture is left out.
#[test]
fn pictures_in_groups_and_text_boxes_are_placed() {
    let mut s = session();
    let two = [pic("rId1", (20, 10), "", ""), pic("rId1", (40, 20), "", "")].concat();
    let group = frame("inline", &format!("<wpg:wgp><wps:wsp/>{two}</wpg:wgp>"), (40, 40));
    let canvas = frame("anchor", &format!("<wpc:wpc>{}</wpc:wpc>", pic("rId1", (24, 12), "", "")), (90, 90));
    let vml = r#"<w:pict><v:group><v:shape style="width:30pt;height:15pt"><v:imagedata r:id="rId1"/></v:shape></v:group></w:pict>"#;
    let shape = r#"<w:pict><v:rect style="width:30pt;height:15pt"/></w:pict>"#;
    // Each kind of text box with a picture of the other kind in its text.
    let vml_box = vml_boxed("", &paragraph(&run(&inline("rId1", (28, 14)))));
    let old = r#"<w:pict><v:shape style="width:36pt;height:18pt"><v:imagedata r:id="rId1"/></v:shape></w:pict>"#;
    let new_box = boxed(&paragraph(&run(old)));
    let body = paragraph(&[words("Text"), run(&group), run(&canvas), run(vml), run(shape), run(&vml_box), run(&new_box)].concat());
    let (t, warnings) = place(&mut s, &with_picture(&body));
    assert_eq!(t.plain_text(), format!("Text{ART}{ART}{ART}{ART}\n{ART}\n{ART}"));
    assert_eq!(warnings, [BOXES]);
    let art = drawn(&t);
    assert_eq!(art.len(), 6);
    for ((bounds, _), size) in art.iter().zip([(20.0, 10.0), (40.0, 20.0), (24.0, 12.0), (30.0, 15.0), (28.0, 14.0), (36.0, 18.0)]) {
        assert_size(*bounds, size);
    }
}

/// A picture in a group has the size, turn and flip that the groups around it give it.
#[test]
fn a_picture_in_a_group_is_scaled_turned_and_flipped_with_it() {
    let mut s = session();
    let picture = |turn: &str| pic("rId1", (60, 20), "", turn);
    let vml = |outer: &str, inner: &str, shape: &str| {
        format!(
            r#"<w:pict><v:group {outer}><v:group {inner}><v:shape style="{shape}"><v:imagedata r:id="rId1"/></v:shape></v:group></v:group></w:pict>"#
        )
    };
    let drawings = [
        group("", (100, 50), (200, 100), &picture("")),
        // Each group's scale is over those of the groups in it.
        group("", (100, 50), (200, 100), &group("", (100, 50), (50, 50), &picture(""))),
        // A turned picture's width is along the group's height.
        group("", (100, 100), (200, 100), &picture(r#"rot="5400000""#)),
        group(r#"rot="5400000""#, (100, 100), (200, 100), &picture("")),
        group(r#"flipH="1""#, (100, 100), (100, 100), &picture(r#"rot="5400000""#)),
        // A group with no size of its own, or whose shapes' units aren't known, doesn't scale them.
        group("", (100, 100), (0, 100), &picture("")),
    ];
    let vml = [
        vml(r#"style="width:100pt;height:50pt" coordsize="2000,500""#, r#"style="width:1000;height:250" coordsize="10,10""#, "width:4;height:2"),
        // 1000 units each way when it doesn't say.
        vml(r#"style="width:200pt;height:100pt""#, r#"style="width:500;height:500;rotation:90""#, "width:1000;height:400;flip:x"),
        // A length with a unit isn't in the group's units.
        vml(r#"style="width:100pt;height:50pt" coordsize="7,7""#, "", "width:30pt;height:15pt"),
    ];
    // A picture turned by 30 degrees in a stretched group is stretched along its own sides, to 30 by
    // 20 points, and not skewed.
    let slanted = frame("inline", &group("", (100, 100), (200, 100), &picture(r#"rot="1800000""#)), (100, 100));
    let drawings = drawings.iter().map(|d| frame("inline", d, (100, 100)));
    let runs: Vec<String> = drawings.chain(vml).chain([slanted]).map(|d| run(&d)).collect();
    let body: String = runs.iter().map(|r| paragraph(r)).collect();
    let (t, warnings) = place(&mut s, &with_picture(&body));
    assert_eq!(warnings, Vec::<String>::new());
    let art = drawn(&t);
    let sizes = [(30.0, 10.0), (60.0, 10.0), (10.0, 60.0), (20.0, 30.0), (20.0, 60.0), (60.0, 20.0), (20.0, 5.0), (40.0, 50.0), (30.0, 15.0)];
    let slanted = (30.0 * 0.75_f64.sqrt() + 10.0, 15.0 + 20.0 * 0.75_f64.sqrt());
    assert_eq!(art.len(), sizes.len() + 1);
    for ((bounds, _), size) in art.iter().zip(sizes.into_iter().chain([slanted])) {
        assert_size(*bounds, size);
    }
    let names: Vec<String> = shown(&t).iter().map(|n| n.to_string()).collect();
    let xf = |i: usize| images(&symbol(&s, &names[i]))[0].xf;
    // Turned clockwise, the image's left side is at the top and its top side at the right.
    for i in [2, 3] {
        assert!((xf(i) * craft_geom::Point::new(0.0, 5.0)).y < -1.0, "{i}");
        assert!((xf(i) * craft_geom::Point::new(10.0, 0.0)).x > 1.0, "{i}");
    }
    // The flip of the group is after the turn of the picture in it, so the top side is at the left.
    assert!((xf(4) * craft_geom::Point::new(0.0, 5.0)).y < -1.0);
    assert!((xf(4) * craft_geom::Point::new(10.0, 0.0)).x < -1.0);
    // The turn of the group is after the flip of the picture in it.
    assert!((xf(7) * craft_geom::Point::new(0.0, 5.0)).y > 1.0);
    assert!((xf(7) * craft_geom::Point::new(10.0, 0.0)).x > 1.0);
}

/// The pictures of a group that can't be read are left out with a warning, those of a hidden group
/// or shape without one, and the others are placed.
#[test]
fn linked_and_hidden_pictures_in_a_group_are_left_out() {
    let mut s = session();
    let linked = r#"<pic:pic><pic:blipFill><a:blip r:link="rId2"/></pic:blipFill></pic:pic>"#;
    let good = pic("rId1", (40, 20), "", "");
    let hidden = good.replace("<pic:pic>", r#"<pic:pic><pic:nvPicPr><pic:cNvPr id="2" name="Seal" hidden="1"/></pic:nvPicPr>"#);
    let hidden_group = format!(r#"<wpg:grpSp><wpg:cNvPr id="3" name="Group" hidden="true"/>{good}</wpg:grpSp>"#);
    let first = frame("inline", &format!("<wpg:wgp>{linked}{good}{hidden}{hidden_group}</wpg:wgp>"), (90, 90));
    let vml = r#"<w:pict><v:group style="visibility:hidden"><v:shape style="width:30pt;height:15pt"><v:imagedata r:id="rId1"/></v:shape></v:group></w:pict>"#;
    let body = paragraph(&[words("Text"), run(&first), run(vml)].concat());
    let rels = [("rId1", "media/image1.png"), ("rId2", "https://example.com/logo.png")];
    let (t, warnings) = place(&mut s, &package(&main_part(&body), &rels, &[("word/media/image1.png", &png(20, 10, RED))]));
    assert_eq!(t.plain_text(), format!("Text{ART}"));
    assert_eq!(warnings, ["1 picture in the Word document was left out: linked to a file outside the document"]);
    assert_size(drawn(&t)[0].0, (40.0, 20.0));
}

/// A text box is in the file in two forms, and is placed once: its paragraphs, with their
/// formatting, are after the text of the document. The text and the text box are one undo step.
#[test]
fn a_text_box_is_placed_after_the_text() {
    let mut s = session();
    let inside = [
        format!(r#"<w:p><w:pPr><w:jc w:val="center"/></w:pPr>{}</w:p>"#, run("<w:rPr><w:b/></w:rPr><w:t>Quote</w:t>")),
        paragraph(&words("its source")),
        // Blank paragraphs at its end are left out.
        paragraph(""),
    ]
    .concat();
    let form = alternate(&boxed(&inside), &vml_boxed("width:80pt;height:40pt", &inside));
    let body = [paragraph(&[words("Be"), run(&form), words("fore")].concat()), paragraph(&words("after")), paragraph("")].concat();
    let steps = s.doc().unwrap().history.undo.len();
    let (t, warnings) = place(&mut s, &with_picture(&body));
    assert_eq!(t.plain_text(), "Before\nafter\nQuote\nits source");
    assert_eq!(warnings, [BOXES]);
    let bold: Vec<_> = t.runs.iter().filter(|r| r.style.font_style == "Bold").map(|r| r.text.trim()).collect();
    assert_eq!(bold, ["Quote"]);
    let centered: Vec<_> = t.paragraph_styles().iter().map(|p| p.justify == vectorcraft_doc::Justify::Center).collect();
    assert_eq!(centered, [false, false, true, false]);
    assert_eq!(s.doc().unwrap().history.undo.len(), steps + 1, "one undo step");
}

/// The text boxes are in the order of their anchors, wherever those are: in a paragraph, a table
/// cell, a group or a drawing canvas. A text box in the text of another comes right after it.
#[test]
fn text_boxes_are_in_the_order_of_their_anchors() {
    let mut s = session();
    let named = |name: &str| paragraph(&words(name));
    let outer =
        paragraph(&[words("A"), run(&boxed(&paragraph(&[words("A1"), run(&boxed(&named("A2")))].concat()))), run(&boxed(&named("A3")))].concat());
    let both = [text_box(&named("B")), pic("rId1", (20, 10), "", ""), text_box(&named("C"))].concat();
    let grouped = frame("anchor", &format!("<wpg:wgp>{both}</wpg:wgp>"), (90, 90));
    let canvas = frame("inline", &format!("<wpc:wpc>{}</wpc:wpc>", group("", (50, 50), (50, 50), &text_box(&named("D")))), (90, 90));
    let vml = format!(
        r#"<w:pict><v:shapetype><v:textbox><w:txbxContent>{}</w:txbxContent></v:textbox></v:shapetype><v:group><v:rect><v:textbox><w:txbxContent>{}</w:txbxContent></v:textbox></v:rect></v:group></w:pict>"#,
        named("no"),
        named("E")
    );
    let cell = |inside: &str| format!("<w:tc>{}</w:tc>", paragraph(inside));
    let row = format!("<w:tbl><w:tr>{}{}</w:tr></w:tbl>", cell(&[words("x"), run(&grouped)].concat()), cell(&[run(&canvas), words("y")].concat()));
    let body = [paragraph(&[run(&boxed(&outer)), words("Text")].concat()), row, paragraph(&run(&vml))].concat();
    let (t, warnings) = place(&mut s, &with_picture(&body));
    assert_eq!(t.plain_text(), format!("Text\nx{ART}\ty\nA\nA1\nA2\nA3\nB\nC\nD\nE"));
    assert_eq!(warnings, [BOXES]);
}

/// A blank text box places nothing, and neither do the blank paragraphs that only hold anchors when
/// the document's text is all in its text boxes.
#[test]
fn blank_text_boxes_and_blank_text_are_left_out() {
    let mut s = session();
    let blank = [paragraph(""), paragraph(&words("  ")), paragraph("")].concat();
    let body = [paragraph(&words("Text")), paragraph(&run(&boxed(&blank)))].concat();
    let (t, warnings) = place(&mut s, &with_picture(&body));
    assert_eq!(t.plain_text(), "Text");
    assert_eq!(warnings, Vec::<String>::new());
    let anchors = [boxed(&blank), boxed(&paragraph(&words("One"))), boxed(&blank), boxed(&paragraph(&words("Two")))].map(|b| paragraph(&run(&b)));
    let (t, warnings) = place(&mut s, &with_picture(&anchors.concat()));
    assert_eq!(t.plain_text(), "One\nTwo");
    assert_eq!(t.paragraph_styles().len(), 2);
    assert_eq!(warnings, [BOXES]);
}

/// Text boxes anchored in hidden or deleted text or in a field's instructions are left out with
/// it, and so are hidden ones.
#[test]
fn hidden_and_deleted_text_boxes_are_left_out() {
    let mut s = session();
    let secret = boxed(&paragraph(&words("secret")));
    let field = |kind: &str| run(&format!(r#"<w:fldChar w:fldCharType="{kind}"/>"#));
    let hidden = secret.replace(r#"name="Drawing""#, r#"name="Drawing" hidden="1""#);
    let visible = vml_boxed("width:30pt", &paragraph(&words("secret")));
    let shape = secret.replace("<wps:wsp>", r#"<wps:wsp><wps:cNvPr id="2" name="Box" hidden="1"/>"#);
    let body = [
        words("a"),
        run(&format!("<w:rPr><w:vanish/></w:rPr>{secret}")),
        format!("<w:del>{}</w:del>", run(&secret)),
        field("begin"),
        run(&secret),
        field("separate"),
        words("b"),
        field("end"),
        run(&hidden),
        run(&shape),
        run(&vml_boxed("width:30pt;visibility:hidden", &paragraph(&words("secret")))),
        // The other form of a hidden drawing isn't placed in its stead, even when it doesn't say
        // that it is hidden.
        run(&alternate(&hidden, &visible)),
        run(&alternate(&shape, &visible)),
    ];
    let (t, warnings) = place(&mut s, &with_picture(&paragraph(&body.concat())));
    assert_eq!(t.plain_text(), "ab");
    assert_eq!(warnings, Vec::<String>::new());
}

/// Each text box starts a paragraph, whatever the text before it leaves open: a field, a paragraph
/// with a hidden mark, a line break or a table.
#[test]
fn text_boxes_are_read_apart_from_each_other() {
    let mut s = session();
    let field = run(r#"<w:fldChar w:fldCharType="begin"/>"#);
    let joined = |runs: &str| format!("<w:p><w:pPr><w:rPr><w:vanish/></w:rPr></w:pPr>{runs}</w:p>");
    let cell = |inside: &str| format!("<w:tc>{}</w:tc>", paragraph(inside));
    let table = format!("<w:tbl><w:tr>{}{}</w:tr></w:tbl>", cell(&words("4")), cell(""));
    let boxes = [
        paragraph(&[words("1"), field].concat()),
        joined(&words("2")),
        joined(&[words("3"), run("<w:br/>")].concat()),
        table,
        paragraph(&words("5")),
    ];
    let anchors: String = boxes.iter().map(|b| run(&boxed(b))).collect();
    let (t, _) = place(&mut s, &with_picture(&joined(&[words("Text"), anchors].concat())));
    assert_eq!(t.plain_text(), "Text\n1\n2\n3\n4\t\n5");
    assert_eq!(t.paragraph_styles().len(), 6);
}

/// The most text boxes, paragraphs, runs and text a document may have count those of its text boxes
/// with those of its text, the blank ones that are left out too.
#[test]
fn text_boxes_count_towards_the_limits() {
    let mut s = session();
    let boxes = |n: usize| paragraph(&[words("Text"), run(&format!("<w:pict>{}</w:pict>", "<w:txbxContent/>".repeat(n)))].concat());
    let (t, _) = place(&mut s, &with_picture(&boxes(10_000)));
    assert_eq!(t.plain_text(), "Text");
    let mut refused = |body: &str| {
        let docx = vectorcraft_format::base64_encode(&with_picture(body));
        s.execute("file.place", &json!({"name": "letter.docx", "dataBase64": docx})).unwrap_err().to_string()
    };
    let e = refused(&boxes(10_001));
    assert!(e.contains("too much text or formatting") && e.contains("10000 text boxes"), "{e}");
    // More paragraphs than are placed, with no more than half of them in the text or the text box.
    let half = |end: &str| [paragraph("").repeat(50_001), end.to_string()].concat();
    let e = refused(&half(&paragraph(&[words("Text"), run(&boxed(&half(&paragraph(&words("Box")))))].concat())));
    assert!(e.contains("too much text or formatting"), "{e}");
    // More than is placed of paragraphs and of runs, in two blank text boxes, and of paragraphs in the
    // blank ends of the text and of a text box with text.
    let twice = |blank: &str| paragraph(&[words("Text"), run(&boxed(blank)), run(&boxed(blank))].concat());
    let bold = run("<w:rPr><w:b/></w:rPr><w:t>\u{A0}</w:t>");
    let plain = run("<w:t>\u{A0}</w:t>");
    for blank in [half(""), paragraph(&[bold, plain].concat().repeat(25_001))] {
        let e = refused(&twice(&blank));
        assert!(e.contains("too much text or formatting"), "{e}");
    }
    // More text than one chunk may have, which needs the memory of a second one.
    let text = twice(&paragraph(&words(&"\u{A0}".repeat(1_100_000))));
    let e = with_free(Some(0), None, || refused(&text));
    assert_eq!(e, SourceError::Memory.to_string());
    let ended = [paragraph(&words("Box")), half("")].concat();
    let e = refused(&[paragraph(&[words("Text"), run(&boxed(&ended))].concat()), half("")].concat());
    assert!(e.contains("too much text or formatting"), "{e}");
    // More paragraphs than are placed, with no text before the last text box. The last paragraph of
    // the blank text and of each blank text box counts too.
    let blank = [half(""), paragraph("").repeat(49_999)].map(|text| run(&boxed(&text))).concat();
    let e = refused(&paragraph(&[blank, run(&boxed(&paragraph(&words("Box"))))].concat()));
    assert!(e.contains("too much text or formatting"), "{e}");
    // As many as are placed: the blank paragraph of the text, 99,998 in the blank text boxes, and
    // the last text box's.
    let blank = [half(""), paragraph("").repeat(49_997)].map(|text| run(&boxed(&text))).concat();
    let (t, _) = place(&mut s, &with_picture(&paragraph(&[blank, run(&boxed(&paragraph(&words("Box"))))].concat())));
    assert_eq!(t.plain_text(), "Box");
}

/// Pictures of one file share its image, and the same picture shown again shares its symbol.
#[test]
fn a_picture_shown_several_times_is_kept_once() {
    let mut s = session();
    let runs = ["rId1", "rId1", "rId2", "rId1"].map(|id| run(&inline(id, (40, 20)))).concat();
    let body = paragraph(&[runs, run(&inline("rId1", (80, 40))), run(&inline("rId3", (40, 20)))].concat());
    let (red, blue) = (png(20, 10, RED), png(20, 10, BLUE));
    let rels = [("rId1", "media/image1.png"), ("rId2", "/word/media/image1.png"), ("rId3", "media/image2.png")];
    let (t, _) = place(&mut s, &package(&main_part(&body), &rels, &[("word/media/image1.png", &red), ("word/media/image2.png", &blue)]));
    assert_eq!(shown(&t), ["Picture", "Picture", "Picture", "Picture", "Picture 2", "Picture 3"]);
    let key = |name: &str| images(&symbol(&s, name))[0].key.clone();
    assert_eq!(key("Picture"), key("Picture 2"));
    assert_ne!(key("Picture"), key("Picture 3"));
    assert_eq!(s.doc().unwrap().doc.images.len(), 2);
}

/// A second document's pictures get names of their own.
#[test]
fn pictures_take_names_the_document_does_not_have() {
    let mut s = session();
    let docx = with_picture(&paragraph(&run(&inline("rId1", (40, 20)))));
    let (first, _) = place(&mut s, &docx);
    let (second, _) = place(&mut s, &docx);
    assert_eq!((shown(&first), shown(&second)), (vec!["Picture"], vec!["Picture 2"]));
}

/// A line's leading makes room for its picture, and a picture larger than the frame is scaled down
/// to fit it, its proportions kept.
#[test]
fn a_picture_has_room_in_the_frame() {
    let mut s = session();
    let body = [paragraph(&words("First")), paragraph(&[run(&inline("rId1", (200, 100))), words("second")].concat())].concat();
    let (t, _) = place(&mut s, &with_picture(&body));
    let layout = vectorcraft_text::layout(vectorcraft_text::FontDb::global(), &t);
    let second = layout.glyphs[layout.inlines[0].glyph].origin.y;
    let first = layout.glyphs[0].origin.y;
    assert!(second - first >= 100.0, "the line above is at {first}, the picture's at {second}");
    assert_size(layout.inlines[0].bounds, (200.0, 100.0));

    for (size, indent) in [((2000, 1000), ""), ((1000, 2000), ""), ((400, 400), r#"<w:pPr><w:ind w:left="8000"/></w:pPr>"#)] {
        let body = format!("<w:p>{indent}{}</w:p>", run(&inline("rId1", size)));
        let (t, warnings) = place(&mut s, &with_picture(&body));
        assert_eq!(warnings, Vec::<String>::new());
        let art = drawn(&t);
        let [(bounds, _)] = art[..] else { panic!("{size:?} isn't in the frame") };
        let frame = area_frame(&t);
        assert!(bounds.x0 >= frame.x0 - 0.01 && bounds.x1 <= frame.x1 + 0.01, "{size:?}: {bounds:?} in {frame:?}");
        assert!(bounds.y0 >= frame.y0 - 0.01 && bounds.y1 <= frame.y1 + 0.01, "{size:?}: {bounds:?} in {frame:?}");
        assert!(bounds.width() < f64::from(size.0) - 1.0, "scaled down");
        assert_near(bounds.width() / bounds.height(), f64::from(size.0) / f64::from(size.1));
    }
}

/// A picture as wide as a line that starts a numbered paragraph keeps the size the document gives
/// it, on the line after the marker's.
#[test]
fn a_picture_with_no_room_after_a_list_marker_goes_to_the_next_line() {
    let numbering = format!(
        r#"<w:numbering xmlns:w="{}"><w:abstractNum w:abstractNumId="1"><w:lvl w:ilvl="0"><w:start w:val="1"/><w:numFmt w:val="decimal"/><w:lvlText w:val="%1)"/></w:lvl></w:abstractNum><w:num w:numId="1"><w:abstractNumId w:val="1"/></w:num></w:numbering>"#,
        TRANSITIONAL[0]
    );
    let list = r#"<w:pPr><w:numPr><w:ilvl w:val="0"/><w:numId w:val="1"/></w:numPr></w:pPr>"#;
    let main = main_part(&paragraph(&[list.to_string(), run(&inline("rId1", (290, 60)))].concat()));
    let parts = [("word/media/image1.png", &png(20, 10, RED)[..]), ("word/numbering.xml", numbering.as_bytes())];
    let t = place_in(&mut session(), &package(&main, &[("rId1", "media/image1.png")], &parts), 300);
    assert_eq!(t.plain_text(), format!("1)\t{ART}"));
    let layout = vectorcraft_text::layout(vectorcraft_text::FontDb::global(), &t);
    let [art] = &layout.inlines[..] else { panic!("the picture isn't in the frame") };
    assert_size(art.bounds, (290.0, 60.0));
    let marker = layout.glyphs[0].origin.y;
    assert!(art.bounds.y0 >= marker, "the picture starts at {} and the marker is at {marker}", art.bounds.y0);
}

/// A picture taller than the largest leading is scaled down to it, so that it stays below the line
/// above it in a frame that has room for more.
#[test]
fn a_picture_is_no_taller_than_the_largest_leading() {
    let mut s = session();
    let body = [paragraph(&words("First")), paragraph(&run(&inline("rId1", (9_000, 9_000))))].concat();
    let t = place_in(&mut s, &with_picture(&body), 12_000);
    let layout = vectorcraft_text::layout(vectorcraft_text::FontDb::global(), &t);
    let [art] = &layout.inlines[..] else { panic!("the picture isn't in the frame") };
    let first = layout.glyphs[0].origin.y;
    assert!(art.bounds.y0 >= first, "the picture starts at {} and the line above it is at {first}", art.bounds.y0);
    assert!(art.bounds.height() > 4_900.0, "{:?}", art.bounds);
}

/// The bounds of area type's frame, in the type's own space.
fn area_frame(t: &TextObject) -> Rect {
    let vectorcraft_doc::TextKind::Area { frame } = &t.kind else { panic!("not area type") };
    frame.bounds().unwrap()
}

/// Text raised in the file (`w:position`) raises its picture off the baseline.
#[test]
fn a_raised_picture_is_above_the_baseline() {
    let mut s = session();
    let raised = format!(r#"<w:rPr><w:position w:val="12"/></w:rPr>{}"#, inline("rId1", (72, 36)));
    let (t, _) = place(&mut s, &with_picture(&paragraph(&run(&raised))));
    let (bounds, baseline) = drawn(&t)[0];
    assert_near(baseline - bounds.y1, 6.0);
    assert_size(bounds, (72.0, 36.0));
}

/// A lowered picture reaches below the baseline, and a picture on the next line is clear of it.
#[test]
fn a_picture_is_clear_of_a_lowered_one_above_it() {
    let mut s = session();
    let lowered = format!(r#"<w:rPr><w:position w:val="-40"/></w:rPr>{}"#, inline("rId1", (72, 36)));
    let body = [paragraph(&run(&lowered)), paragraph(&run(&inline("rId1", (72, 72))))].concat();
    let (t, _) = place(&mut s, &with_picture(&body));
    let [(first, baseline), (second, _)] = drawn(&t)[..] else { panic!("both pictures aren't drawn") };
    assert_near(first.y1 - baseline, 20.0);
    assert!(second.y0 >= first.y1 - 0.01, "{first:?} {second:?}");
}

/// A picture's line leaves more room below a line with a subscript than below the same line without
/// one.
#[test]
fn a_picture_is_clear_of_a_subscript_above_it() {
    let leading = |script: &str| {
        let above = run(&format!(r#"<w:rPr>{script}<w:sz w:val="120"/></w:rPr><w:t>g</w:t>"#));
        let body = [paragraph(&above), paragraph(&run(&inline("rId1", (72, 72))))].concat();
        let (t, _) = place(&mut session(), &with_picture(&body));
        let picture = t.runs.iter().find(|r| r.inline.is_some()).unwrap();
        picture.style.leading.unwrap()
    };
    let (plain, lowered) = (leading(""), leading(r#"<w:vertAlign w:val="subscript"/>"#));
    assert!(lowered > plain + 1.0, "{lowered} is not more than {plain}");
}

/// A picture in a table cell comes after the tab between the cells.
#[test]
fn a_picture_in_a_table_cell_follows_its_tab() {
    let mut s = session();
    let cell = |inside: &str| format!("<w:tc>{}</w:tc>", paragraph(inside));
    let body = format!("<w:tbl><w:tr>{}{}</w:tr></w:tbl>", cell(&words("Logo")), cell(&run(&inline("rId1", (40, 20)))));
    let (t, _) = place(&mut s, &with_picture(&body));
    assert_eq!(t.plain_text(), format!("Logo\t{ART}"));
    let graphics: Vec<_> = t.runs.iter().filter(|r| r.inline.is_some()).map(|r| r.text.as_str()).collect();
    assert_eq!(graphics, ["\u{FFFC}"]);
}

/// Hidden and deleted pictures, and those in a field's instruction, are left out as such text is.
#[test]
fn hidden_and_deleted_pictures_are_left_out() {
    let mut s = session();
    let picture = inline("rId1", (40, 20));
    let field = |kind: &str| run(&format!(r#"<w:fldChar w:fldCharType="{kind}"/>"#));
    let body = [
        words("a"),
        run(&format!("<w:rPr><w:vanish/></w:rPr>{picture}")),
        format!("<w:del>{}</w:del>", run(&picture)),
        field("begin"),
        run(&picture),
        field("separate"),
        words("b"),
        field("end"),
        run(&picture.replace(r#"name="Drawing""#, r#"name="Drawing" hidden="1""#)),
    ];
    let (t, warnings) = place(&mut s, &with_picture(&paragraph(&body.concat())));
    assert_eq!(t.plain_text(), "ab");
    assert_eq!(warnings, Vec::<String>::new());
    assert_eq!(s.doc().unwrap().doc.images.len(), 0, "their files aren't read");
}

/// A document of the Strict namespaces has its pictures too.
#[test]
fn a_strict_document_has_its_pictures() {
    let mut s = session();
    let mut main = main_part(&paragraph(&run(&inline("rId1", (72, 36)))));
    for (from, to) in TRANSITIONAL.into_iter().zip(STRICT) {
        assert!(main.contains(from), "{from}");
        main = main.replace(from, to);
    }
    let (t, _) = place(&mut s, &package(&main, &[("rId1", "media/image1.png")], &[("word/media/image1.png", &png(20, 10, RED))]));
    assert_eq!(shown(&t), ["Picture"]);
    assert_size(drawn(&t)[0].0, (72.0, 36.0));
}

/// A metafile is placed as vector art at the picture's size.
#[test]
fn a_metafile_is_vector_art() {
    let mut s = session();
    s.execute("shape.rectangle", &json!({"x": 0, "y": 0, "width": 60, "height": 40})).unwrap();
    let emf = vectorcraft_metafile::export(&s.doc().unwrap().doc, Rect::new(0.0, 0.0, 60.0, 40.0), vectorcraft_metafile::Kind::Emf).unwrap().bytes;
    let body = paragraph(&run(&inline("rId1", (120, 80))));
    let (t, _) = place(&mut s, &package(&main_part(&body), &[("rId1", "media/image1.emf")], &[("word/media/image1.emf", &emf)]));
    assert_eq!(shown(&t), ["Picture"]);
    assert_size(drawn(&t)[0].0, (120.0, 80.0));
    let art = symbol(&s, "Picture");
    let mut paths = 0;
    art.walk(&mut |n| paths += usize::from(matches!(&n.kind, NodeKind::Path { clipping: false, .. })));
    assert!(paths > 0, "the rectangle is a path");
    assert_eq!(images(&art).len(), 0);
}

/// `bytes` as gzip data.
fn gzip(bytes: &[u8]) -> Vec<u8> {
    use std::io::Write as _;
    let mut out = flate2::write::GzEncoder::new(vec![], flate2::Compression::default());
    out.write_all(bytes).unwrap();
    out.finish().unwrap()
}

/// A metafile of `kind`: a rectangle, 60 by 40 points.
pub(super) fn metafile(kind: vectorcraft_metafile::Kind) -> Vec<u8> {
    let mut s = session();
    s.execute("shape.rectangle", &json!({"x": 0, "y": 0, "width": 60, "height": 40})).unwrap();
    vectorcraft_metafile::export(&s.doc().unwrap().doc, Rect::new(0.0, 0.0, 60.0, 40.0), kind).unwrap().bytes
}

/// The paths in the art of the symbol `name`.
fn paths(s: &Session, name: &str) -> usize {
    let mut paths = 0;
    symbol(s, name).walk(&mut |n| paths += usize::from(matches!(&n.kind, NodeKind::Path { clipping: false, .. })));
    paths
}

/// A compressed EMF or WMF picture is the same vector art as the file in it, whatever its part is
/// named.
#[test]
fn a_compressed_metafile_is_vector_art() {
    use vectorcraft_metafile::Kind;
    let (emf, wmf) = (metafile(Kind::Emf), metafile(Kind::Wmf));
    let (emz, wmz) = (gzip(&emf), gzip(&wmf));
    let mut s = session();
    let rels = [("rId1", "media/image1.emf"), ("rId2", "media/image2.emz"), ("rId3", "media/image3.wmf"), ("rId4", "media/image4.png")];
    let media: [(&str, &[u8]); 4] =
        [("word/media/image1.emf", &emf), ("word/media/image2.emz", &emz), ("word/media/image3.wmf", &wmf), ("word/media/image4.png", &wmz)];
    let body = paragraph(&rels.map(|(id, _)| run(&inline(id, (120, 80)))).concat());
    let (t, warnings) = place(&mut s, &package(&main_part(&body), &rels, &media));
    assert_eq!(warnings, Vec::<String>::new());
    assert_eq!(shown(&t), ["Picture", "Picture 2", "Picture 3", "Picture 4"]);
    let art = drawn(&t);
    assert_eq!(art.len(), 4);
    for (bounds, _) in art {
        assert_size(bounds, (120.0, 80.0));
    }
    let [emf, emz, wmf, wmz] = ["Picture", "Picture 2", "Picture 3", "Picture 4"].map(|name| paths(&s, name));
    assert!(emf > 0 && wmf > 0, "the rectangle is a path");
    assert_eq!((emz, wmz), (emf, wmf));
}

/// Gzip data that holds anything but an EMF or WMF file is left out with a warning: SVG, which can
/// show files outside the document, an image, and a metafile compressed twice.
#[test]
fn only_a_metafile_is_read_from_gzip_data() {
    let mut s = session();
    let svg = br#"<svg xmlns="http://www.w3.org/2000/svg" width="20" height="10"><rect width="20" height="10" fill="red"/></svg>"#;
    let twice = gzip(&metafile(vectorcraft_metafile::Kind::Emf));
    let red = png(20, 10, RED);
    let [svg, twice, image] = [&svg[..], &twice, &red].map(gzip);
    let rels = [("rId1", "media/image1.emz"), ("rId2", "media/image2.emz"), ("rId3", "media/image3.wmz"), ("rId4", "media/image4.wmz")];
    let media: [(&str, &[u8]); 4] = [
        ("word/media/image1.emz", &svg),
        ("word/media/image2.emz", &twice),
        ("word/media/image3.wmz", &image),
        ("word/media/image4.wmz", b"\x1f\x8b\x08cut"),
    ];
    let runs = rels.map(|(id, _)| run(&inline(id, (40, 20)))).concat();
    let (t, warnings) = place(&mut s, &package(&main_part(&paragraph(&[words("Text"), runs].concat())), &rels, &media));
    assert_eq!(t.plain_text(), "Text");
    assert_eq!(
        warnings,
        [
            "3 pictures in the Word document were left out: in a format that isn't placed from a Word document",
            "1 picture in the Word document was left out: missing from the document or damaged",
        ]
    );
    assert_eq!(picture_symbols(&s), 0);
}

/// An embedded or linked object (`w:object`) is its preview picture, a VML shape or a drawing, at
/// the size the document gives it. Placing the document is one undo step.
#[test]
fn an_embedded_object_is_its_preview_picture() {
    let mut s = session();
    let shape = r#"<v:shapetype id="t"><v:path/></v:shapetype><v:shape style="width:90pt;height:60pt"><v:imagedata r:id="rId1"/></v:shape>"#;
    let object = |inside: &str, link: &str| {
        run(&format!(
            r#"<w:object w:dxaOrig="1800" w:dyaOrig="1200">{inside}<o:OLEObject xmlns:o="urn:schemas-microsoft-com:office:office" {link}/></w:object>"#
        ))
    };
    let body = paragraph(
        &[
            words("Sum "),
            object(shape, r#"Type="Embed" r:id="rId2""#),
            object(shape, r#"Type="Link" r:id="rId3""#),
            object(&inline("rId1", (30, 20)), r#"Type="Embed" r:id="rId2""#),
            words(" end"),
        ]
        .concat(),
    );
    let wmz = gzip(&metafile(vectorcraft_metafile::Kind::Wmf));
    let rels = [("rId1", "media/image1.wmz"), ("rId2", "embeddings/oleObject1.bin"), ("rId3", "file:///C:/books/sums.xlsx")];
    // The embedded object is itself an image, which would be placed if it were opened.
    let media: [(&str, &[u8]); 2] = [("word/media/image1.wmz", &wmz), ("word/embeddings/oleObject1.bin", &png(20, 10, RED))];
    let (t, warnings) = place(&mut s, &package(&main_part(&body), &rels, &media));
    assert_eq!(t.plain_text(), format!("Sum {ART}{ART}{ART} end"));
    assert_eq!(warnings, Vec::<String>::new());
    assert_eq!(shown(&t), ["Picture", "Picture", "Picture 2"]);
    let art = drawn(&t);
    assert_eq!(art.len(), 3);
    for ((bounds, _), size) in art.iter().zip([(90.0, 60.0), (90.0, 60.0), (30.0, 20.0)]) {
        assert_size(*bounds, size);
    }
    assert!(paths(&s, "Picture") > 0, "the preview is vector art");
    assert_eq!(s.doc().unwrap().doc.images.len(), 0, "the object itself isn't read");
    s.execute("edit.undo", &json!({})).unwrap();
    assert_eq!(picture_symbols(&s), 0);
}

/// An object with its preview picture in several forms shows the first that can be read, once.
/// Those in alternate content come last.
#[test]
fn an_object_shows_the_first_form_that_can_be_read() {
    let mut s = session();
    let shape = |id: &str| format!(r#"<v:shape style="width:30pt;height:15pt"><v:imagedata r:id="{id}"/></v:shape>"#);
    let drawing = inline("rId1", (60, 30));
    let object = |inside: &str| run(&format!("<w:object>{inside}</w:object>"));
    let unread = shape("rIdNone");
    let body = [
        object(&format!("{}{drawing}", shape("rId1"))),
        object(&format!("{unread}{drawing}")),
        object(&alternate(&inline("rIdNone", (60, 30)), &shape("rId1"))),
        object(&format!("{}{drawing}", alternate(&shape("rId1"), ""))),
        run(&alternate(&format!("<w:object>{unread}</w:object>"), &format!("<w:object>{drawing}</w:object>"))),
    ]
    .concat();
    let (t, warnings) = place(&mut s, &with_picture(&paragraph(&body)));
    assert_eq!(warnings, Vec::<String>::new());
    assert_eq!(shown(&t), ["Picture", "Picture 2", "Picture", "Picture 2", "Picture 2"]);
    let art = drawn(&t);
    assert_eq!(art.len(), 5);
    for ((bounds, _), size) in art.iter().zip([(30.0, 15.0), (60.0, 30.0), (30.0, 15.0), (60.0, 30.0), (60.0, 30.0)]) {
        assert_size(*bounds, size);
    }
}

/// The preview of an object can be a group, whose pictures are placed at the size it gives them,
/// and can have a text box, which is placed after the text. Each is one form of the preview.
#[test]
fn an_object_shows_the_groups_and_text_boxes_of_its_preview() {
    let mut s = session();
    let group = r#"<v:group style="width:120pt;height:60pt" coordsize="60,30"><v:shape style="width:20;height:10"><v:imagedata r:id="rId1"/></v:shape><v:shape style="width:30;height:15"><v:imagedata r:id="rId1"/></v:shape></v:group>"#;
    let labeled = format!("<v:shape><v:textbox><w:txbxContent>{}</w:txbxContent></v:textbox></v:shape>", paragraph(&words("Label")));
    let object = |form: &str| run(&format!("<w:object>{form}{}</w:object>", inline("rId1", (90, 45))));
    let (t, warnings) = place(&mut s, &with_picture(&paragraph(&[words("Sum "), object(group), object(&labeled)].concat())));
    assert_eq!(t.plain_text(), format!("Sum {ART}{ART}\nLabel"));
    assert_eq!(warnings, [BOXES]);
    let art = drawn(&t);
    assert_eq!(art.len(), 2);
    for ((bounds, _), size) in art.iter().zip([(40.0, 20.0), (60.0, 30.0)]) {
        assert_size(*bounds, size);
    }
}

/// The shapes side by side in an object are the parts of one preview: all of them are placed but
/// the hidden ones, and one that can't be read is left out with a warning.
#[test]
fn an_object_shows_all_the_shapes_of_its_preview() {
    let mut s = session();
    let shape = |id: &str, style: &str| format!(r#"<v:shape style="{style}"><v:imagedata r:id="{id}"/></v:shape>"#);
    let label = format!("<v:shape><v:textbox><w:txbxContent>{}</w:txbxContent></v:textbox></v:shape>", paragraph(&words("Label")));
    let shapes = [
        shape("rId1", "width:10pt;height:5pt;visibility:hidden"),
        shape("rId1", "width:30pt;height:15pt"),
        label,
        shape("rIdNone", "width:20pt;height:10pt"),
        shape("rId1", "width:60pt;height:30pt"),
    ]
    .concat();
    // The drawing is another form of the same preview.
    let object = run(&format!("<w:object>{shapes}{}</w:object>", inline("rId1", (90, 45))));
    let (t, warnings) = place(&mut s, &with_picture(&paragraph(&[words("Sum "), object].concat())));
    assert_eq!(t.plain_text(), format!("Sum {ART}{ART}\nLabel"));
    assert_eq!(warnings, [BOXES, "1 picture in the Word document was left out: missing from the document or damaged"]);
    let art = drawn(&t);
    assert_eq!(art.len(), 2);
    for ((bounds, _), size) in art.iter().zip([(30.0, 15.0), (60.0, 30.0)]) {
        assert_size(*bounds, size);
    }
}

/// An object whose preview picture can't be read is left out with a warning, a hidden one, also
/// with a second form, one cropped away and one without a preview picture without one.
#[test]
fn an_object_without_a_picture_to_place_is_left_out() {
    let mut s = session();
    let object = |inside: &str| format!("<w:object>{inside}</w:object>");
    let shape = |data: &str| object(&format!(r#"<v:shape style="width:30pt;height:15pt">{data}</v:shape>"#));
    let hidden = format!("<w:rPr><w:vanish/></w:rPr>{}", shape(r#"<v:imagedata r:id="rId1"/>"#));
    let unseen = object(&format!(r#"<v:shape style="visibility:hidden"><v:imagedata r:id="rId1"/></v:shape>{}"#, inline("rId1", (30, 15))));
    let missing = shape(r#"<v:imagedata r:id="rIdNone"/>"#);
    let linked = shape(r#"<v:imagedata r:id="rId2"/>"#);
    let cropped = |name: &str| {
        let linked = format!(r#"<v:shape style="width:30pt;height:15pt"><v:imagedata {name}="rId2" croptop="0.5" cropbottom="0.5"/></v:shape>"#);
        object(&format!("{linked}{}", inline("rId1", (30, 15))))
    };
    let cropped = ["r:id", "r:href"].map(|name| run(&cropped(name))).concat();
    let runs = [&hidden, &unseen, &shape(""), &object(""), &missing, &linked].map(|r| run(r)).concat() + &cropped;
    let rels = [("rId1", "media/image1.png"), ("rId2", "https://example.com/preview.wmz")];
    let red = png(20, 10, RED);
    let docx = package(&main_part(&paragraph(&[words("Text"), runs].concat())), &rels, &[("word/media/image1.png", &red)]);
    let (t, warnings) = place(&mut s, &docx);
    assert_eq!(t.plain_text(), "Text");
    assert_eq!(
        warnings,
        [
            "1 picture in the Word document was left out: linked to a file outside the document",
            "1 picture in the Word document was left out: missing from the document or damaged",
        ]
    );
}

/// File › Open of a document that is only a picture opens it as File › Place sets it.
#[test]
fn a_document_of_one_picture_opens() {
    let mut s = Session::new();
    let docx = with_picture(&paragraph(&run(&inline("rId1", (72, 36)))));
    s.execute("document.open", &json!({"name": "seal.docx", "dataBase64": vectorcraft_format::base64_encode(&docx)})).unwrap();
    let mut found = vec![];
    s.doc().unwrap().doc.walk(|n| {
        if let NodeKind::Text(t) = &n.kind {
            found.push((**t).clone());
        }
    });
    let [t] = &found[..] else { panic!("one text object, not {}", found.len()) };
    assert_eq!(shown(t), ["Picture"]);
    assert_size(drawn(t)[0].0, (72.0, 36.0));
}
