//! The layers of an Illustrator EPS and `.ai`: read from the editing copy of the art the file
//! carries (see `native`). The files here are small ones written by hand for the tests, with the
//! operators seen in files their users own.

use std::sync::Arc;

use vectorcraft_doc::{Document, LayerColor, Node, NodeKind, PatternDef, Unit};

use crate::import::import;

/// `data` as ASCII85, up to the `~>`.
pub(super) fn ascii85(data: &[u8]) -> String {
    let mut out = String::new();
    for chunk in data.chunks(4) {
        let v = chunk.iter().enumerate().fold(0u32, |v, (i, b)| v | u32::from(*b) << (24 - 8 * i));
        let mut d = [0u8; 5];
        let mut x = v;
        for c in d.iter_mut().rev() {
            *c = (x % 85) as u8 + b'!';
            x /= 85;
        }
        out.extend(d.iter().take(chunk.len() + 1).map(|c| char::from(*c)));
    }
    out.push_str("~>");
    out
}

fn zstd(data: &str) -> Vec<u8> {
    ruzstd::encoding::compress_to_vec(data.as_bytes(), ruzstd::encoding::CompressionLevel::Fastest)
}

/// The editing copy of a file with `layers` (made by [`layer`]), 100 × 100 points.
fn native(layers: &str) -> String {
    format!(
        "%!PS-Adobe-3.0 \n%%BoundingBox: 0 0 100 100\n%%HiResBoundingBox: 0 0 100 100\n%AI3_Cropmarks: 0 0 100 100\n%AI5_NumLayers: 2\n{layers}%%Trailer\n"
    )
}

/// The editing copy of a Large Canvas file (#2031): art and boxes written at 1/`scale`, declared
/// with `%AI24_LargeCanvasScale` as Illustrator writes it. The file's page is `size × scale`
/// points.
pub(super) fn native_large_canvas(size: f64, scale: f64, layers: &str) -> String {
    format!(
        "%!PS-Adobe-3.0 \n%%BoundingBox: 0 0 {size} {size}\n%%HiResBoundingBox: 0 0 {size} {size}\n%AI3_Cropmarks: 0 0 {size} {size}\n%AI24_LargeCanvasScale: {scale}\n%AI5_NumLayers: 1\n{layers}%%Trailer\n"
    )
}

/// A layer as the format writes it.
pub(super) fn layer(name: &str, visible: bool, body: &str) -> String {
    format!("%AI5_BeginLayer\n{} 1 1 1 0 0 1 0 79 128 255 0 50 0 Lb\n({name}) Ln\n{body}\nLB\n%AI5_EndLayer--\n", u8::from(visible))
}

/// A yellow square of 4 points at (`x`, `y`) in the format's operators.
pub(super) fn square(x: u32, y: u32) -> String {
    format!("0 0 1 0 k\n{x} {y} m\n{} {y} L\n{} {} L\n{x} {} L\nf", x + 4, x + 4, y + 4, y + 4)
}

fn square_path(x: u32, y: u32) -> String {
    format!("{x} {y} m\n{} {y} L\n{} {} L\n{x} {} L\nf", x + 4, x + 4, y + 4, y + 4)
}

/// An EPS whose page draws `page` and whose private data is `native`.
fn eps(page: &str, native: &str) -> Vec<u8> {
    let stream = ascii85(&zstd(native));
    let lines: Vec<String> = stream.as_bytes().chunks(60).map(|c| format!("%{}", String::from_utf8_lossy(c))).collect();
    format!(
        "%!PS-Adobe-3.0 EPSF-3.0\n%%BoundingBox: 0 0 100 100\n%%EndComments\n{page}\nshowpage\n%%EOF\n%AI9_PrivateDataBegin\n%AI24_DataStream\n{}\n%AI9_PrivateDataEnd\n",
        lines.join("\n")
    )
    .into_bytes()
}

/// The page's drawing of the square at (`x`, `y`).
fn page_square(x: u32, y: u32) -> String {
    format!("0 0 1 0 setcmykcolor {x} {y} moveto {} {y} lineto {} {} lineto {x} {} lineto closepath fill", x + 4, x + 4, y + 4, y + 4)
}

fn names(d: &Document) -> Vec<String> {
    d.layers.iter().map(|l| l.name.clone().unwrap_or_default()).collect()
}

/// The ruler guides of `d` by their line, artboard and layer.
fn guide_lines(d: &Document) -> Vec<vectorcraft_doc::Guide> {
    d.ruler_guides()
        .into_iter()
        .map(|g| vectorcraft_doc::Guide { artboard: g.artboard, layer: g.layer, ..vectorcraft_doc::Guide::new(g.vertical, g.pos) })
        .collect()
}

#[test]
fn ruler_units_in_the_program_header_alone_are_kept() {
    let art = layer("Art", true, &square(10, 10));
    let native = |units: &str| {
        format!(
            "%!PS-Adobe-3.0 \n%%BoundingBox: 0 0 100 100\n%%HiResBoundingBox: 0 0 100 100\n%AI3_Cropmarks: 0 0 100 100\n{units}%AI5_NumLayers: 1\n{art}%%Trailer\n"
        )
    };
    let with_header = |data: Vec<u8>| {
        let at = data.windows(13).position(|w| w == b"%%EndComments").unwrap();
        [&data[..at], &b"%AI5_RulerUnits: 0\n"[..], &data[at..]].concat()
    };
    let r = import(&with_header(eps(&page_square(10, 10), &native("")))).unwrap();
    assert_eq!((r.document.units, r.document.units_from_file), (Unit::Inches, true), "the program's header gives them");
    let r = import(&with_header(eps(&page_square(10, 10), &native("%AI5_RulerUnits: 1\n")))).unwrap();
    assert_eq!(r.document.units, Unit::Millimeters, "the editing data's own come first");
    let r = import(&eps(&page_square(10, 10), &native(""))).unwrap();
    assert_eq!((r.document.units, r.document.units_from_file), (Unit::Points, false), "none recorded");
}

#[test]
fn native_import_keeps_ruler_units_from_editing_data() {
    let art = layer("Art", true, &square(10, 10));
    let native = format!(
        "%!PS-Adobe-3.0 \n%%BoundingBox: 0 0 100 100\n%%HiResBoundingBox: 0 0 100 100\n%AI3_Cropmarks: 0 0 100 100\n%AI5_RulerUnits: 1\n%AI5_NumLayers: 1\n{art}%%Trailer\n"
    );
    let r = import(&eps(&page_square(10, 10), &native)).unwrap();
    assert_eq!(r.document.units, Unit::Millimeters);
}

#[test]
fn an_eps_takes_the_author_and_custom_colors_of_its_own_header() {
    let art = layer("Art", true, &square(10, 10));
    let outer = |data: Vec<u8>| {
        let at = data.windows(13).position(|w| w == b"%%EndComments").unwrap();
        let header = b"%%For: (Outer Author) (Org)\n%%CMYKCustomColor: 0 0 1 0 (Outer Ink)\n%%+ 0 1 0 0 (Shared Ink)\n%%+ 0 0.5 0.5 0 (Red)\n";
        [&data[..at], &header[..], &data[at..]].concat()
    };
    let r = import(&outer(eps(&page_square(10, 10), &native(&art)))).unwrap();
    assert_eq!(names(&r.document), ["Art"]);
    assert_eq!(r.document.metadata.author, "Outer Author");
    let ink = |d: &Document, name: &str| d.swatch(name).map(|s| (s.paint.color(), s.spot));
    assert_eq!(ink(&r.document, "Outer Ink"), Some((Some(vectorcraft_color::Color::cmyk(0.0, 0.0, 1.0, 0.0)), true)));
    assert_eq!(ink(&r.document, "Red"), Some((Some(vectorcraft_color::Color::cmyk(0.0, 0.5, 0.5, 0.0)), true)), "in place of the default");
    // The private data's own header comes first.
    let own = native(&art).replacen("%%BoundingBox", "%%For: (Inner Author) ()\n%%RGBCustomColor: 1 0 0 (Shared Ink)\n%%BoundingBox", 1);
    let r = import(&outer(eps(&page_square(10, 10), &own))).unwrap();
    assert_eq!(r.document.metadata.author, "Inner Author");
    assert_eq!(ink(&r.document, "Shared Ink"), Some((Some(vectorcraft_color::Color::rgb(1.0, 0.0, 0.0)), true)));
}

fn kinds(l: &Node) -> Vec<&'static str> {
    l.children()
        .into_iter()
        .flatten()
        .map(|n| match &n.kind {
            NodeKind::Group { clip: true, children } => {
                ["clip[0]", "clip[1]", "clip[2]", "clip[3]"].get(children.len()).copied().unwrap_or("clip[many]")
            }
            NodeKind::Group { children, .. } => {
                ["group[0]", "group[1]", "group[2]", "group[3]"].get(children.len()).copied().unwrap_or("group[many]")
            }
            NodeKind::Compound { children, .. } => {
                ["compound[0]", "compound[1]", "compound[2]", "compound[3]"].get(children.len()).copied().unwrap_or("compound[many]")
            }
            NodeKind::Path { clipping: true, .. } => "clippath",
            NodeKind::Path { .. } => "path",
            NodeKind::Text(_) => "text",
            _ => "other",
        })
        .collect()
}

#[test]
fn layers_come_in_with_their_names_colours_and_hidden_state() {
    let art = native(&(layer("Back", true, &square(10, 10)) + &layer("Hidden", false, &square(50, 50))));
    let r = import(&eps(&page_square(10, 10), &art)).unwrap();
    let d = &r.document;
    assert_eq!(names(d), ["Back", "Hidden"], "{:?}", r.warnings);
    assert_eq!([d.layers[0].visible, d.layers[1].visible], [true, false]);
    // What is on a hidden layer stays: the page doesn't have it.
    assert_eq!(kinds(&d.layers[1]), ["path"]);
    // Colour 0 of the layer colours (light blue), by its place in the list.
    assert!(matches!(&d.layers[0].kind, NodeKind::Layer { color: LayerColor::Preset(0), .. }));
    assert!(r.warnings.is_empty(), "{:?}", r.warnings);
    // The page is where the page's art was.
    let b = d.layers[0].children().unwrap()[0].visual_bounds().unwrap();
    assert!((b.x0 - 10.0).abs() < 1e-6 && (b.y0 - 86.0).abs() < 1e-6, "{b:?}");
}

#[test]
fn sublayers_groups_compounds_clip_groups_and_hidden_objects_come_in() {
    let body = [
        "u".to_string(),
        square(10, 10),
        "U".into(),
        "*u".into(),
        square(20, 10),
        square(30, 10),
        "*U".into(),
        // A clipping group: its objects, then its clip path (filled, so it paints too).
        "q".into(),
        square(40, 10),
        "50 10 m 60 10 L 60 20 L 50 20 L h W f".into(),
        "Q".into(),
        // Hidden until the next `Xw`.
        "1 Xw".into(),
        "u".into(),
        square(70, 10),
        "U".into(),
        "0 Xw".into(),
    ]
    .join("\n");
    let sub = layer("Inner", true, &square(80, 10));
    let art = native(&layer("Outer", true, &format!("{body}\n{sub}")));
    // The page has what shows: the clip group's square is outside its clip path, which paints.
    let clip_fill = "0 0 1 0 setcmykcolor 50 10 moveto 60 10 lineto 60 20 lineto 50 20 lineto closepath fill";
    let page = [10, 20, 30, 80].map(|x| page_square(x, 10)).join("\n") + "\n" + clip_fill;
    let r = import(&eps(&page, &art)).unwrap();
    let outer = &r.document.layers[0];
    assert_eq!(kinds(outer), ["group[1]", "compound[2]", "clip[2]", "group[1]", "other"]);
    let children = outer.children().unwrap();
    assert!(children[0].visible && !children[3].visible, "the hidden object is hidden, not left out");
    // The clip path comes first in its group, with its fill.
    let clip = &children[2].children().unwrap()[0];
    assert!(matches!(clip.kind, NodeKind::Path { clipping: true, .. }) && clip.clip_paint().fill.is_some(), "{clip:?}");
    // The sublayer is a layer of the layer.
    assert!(matches!(&children[4].kind, NodeKind::Layer { .. }));
    assert_eq!(children[4].name.as_deref(), Some("Inner"));
}

#[test]
fn what_the_layers_cant_say_keeps_the_page_when_it_shows_and_not_when_it_doesnt() {
    // An operator that isn't read (`Zq`) on a layer that shows: the layers would draw without it.
    let shown = native(&layer("Art", true, &format!("{}\n0 0 0 1 0 0 Zq", square(10, 10))));
    let r = import(&eps(&page_square(10, 10), &shown)).unwrap();
    assert_eq!(names(&r.document), ["Layer 1"]);
    assert!(r.warnings.iter().any(|w| w.contains("layers weren't read") && w.contains("`Zq`")), "{:?}", r.warnings);
    // On a hidden layer it only costs that layer's look.
    let hidden = native(&(layer("Art", true, &square(10, 10)) + &layer("Old", false, "0 0 0 1 0 0 Zq")));
    let r = import(&eps(&page_square(10, 10), &hidden)).unwrap();
    assert_eq!(names(&r.document), ["Art", "Old"]);
    assert!(r.warnings.iter().any(|w| w.contains("hidden layers have art this can't read")), "{:?}", r.warnings);
}

#[test]
fn text_and_its_strokes_come_from_the_page_into_the_layer_of_its_text_object() {
    let page = format!(
        "{}\n/Helvetica findfont 12 scalefont setfont 10 50 moveto (Hi) show\n10 50 moveto (Hi) false charpath 2 setlinewidth stroke",
        page_square(10, 10)
    );
    let words = layer("Words", true, "/AI11Text :\n0 /FreeUndo ,\n;\n\n0 0 Xd");
    let art = native(&(layer("Art", true, &square(10, 10)) + &words));
    let r = import(&eps(&page, &art)).unwrap();
    assert_eq!(names(&r.document), ["Art", "Words"], "{:?}", r.warnings);
    assert_eq!(kinds(&r.document.layers[0]), ["path"]);
    // The text and the path of its stroke, where the text object is (no group of their own).
    assert_eq!(kinds(&r.document.layers[1]), ["text", "path"], "{:?}", r.warnings);
    assert!(super::tests::program_warnings(&r.warnings).is_empty(), "{:?}", r.warnings);
}

/// The stroke of type drawn under a transform that stretches it is its outline, filled: it goes
/// with the type into the text object as a stroke does.
#[test]
fn stretched_strokes_of_type_stay_with_it() {
    let words = layer("Words", true, "/AI11Text :\n0 /FreeUndo ,\n;\n\n0 0 Xd");
    let art = native(&(layer("Art", true, &square(10, 10)) + &words));
    let (show, path) = ("10 50 moveto (Hi) show", "10 50 moveto (Hi) false charpath");
    // The type and its outline, stroked, or filled and stroked, after the type or before it.
    for (body, want) in [
        (format!("{show} {path} 2 setlinewidth stroke"), &["text", "path"][..]),
        (format!("{show} {path} gsave fill grestore 2 setlinewidth stroke"), &["text", "path", "path"]),
        (format!("{path} gsave fill grestore 2 setlinewidth stroke {show}"), &["path", "path", "text"]),
    ] {
        let page = format!("{}\n1.25 1 scale /Helvetica findfont 12 scalefont setfont {body}", page_square(10, 10));
        let r = import(&eps(&page, &art)).unwrap();
        assert_eq!(names(&r.document), ["Art", "Words"], "{body}: {:?}", r.warnings);
        assert_eq!(kinds(&r.document.layers[1]), want, "{body}: {:?}", r.warnings);
        assert!(r.document.layers[1].children().unwrap().iter().all(|n| n.appearance.stroke().is_none()), "{body}");
    }
    // A line that a strong stretch makes reach 16 pt past the letters, and one of its mean weight
    // less than 6 pt.
    let (show, path) = ("2 50 moveto (H) show", "2 50 moveto (H) false charpath");
    let letter = super::tests::read(&format!("8 1 scale /Helvetica findfont 8 scalefont setfont {path} fill")).document;
    let letter = super::tests::objects(&letter);
    // The outline, without the point that `moveto` leaves before it.
    let outline = letter[0].path_data().unwrap().subpaths.iter().filter(|s| s.anchors.len() > 1).flat_map(|s| &s.anchors);
    let (left, right) = outline.fold((f64::MAX, f64::MIN), |(l, r), a| (l.min(a.p.x), r.max(a.p.x)));
    let letter = right - left;
    for (body, want) in [
        (format!("{show} {path} 4 setlinewidth stroke"), &["text", "path"][..]),
        (format!("{path} gsave fill grestore 4 setlinewidth stroke {show}"), &["path", "path", "text"]),
    ] {
        let page = format!("{}\n8 1 scale /Helvetica findfont 8 scalefont setfont {body}", page_square(10, 10));
        let r = import(&eps(&page, &art)).unwrap();
        assert_eq!(names(&r.document), ["Art", "Words"], "{body}: {:?}", r.warnings);
        assert_eq!(kinds(&r.document.layers[1]), want, "{body}: {:?}", r.warnings);
        // It comes in as the page draws it, not as the even stroke it is matched by.
        let words = r.document.layers[1].children().unwrap();
        let widest = words.iter().filter(|n| n.appearance.stroke().is_none()).filter_map(|n| n.geometric_bounds()).map(|b| b.width());
        let past = widest.fold(0.0, f64::max) - letter;
        assert!((past - 2.0 * 16.0).abs() < 0.05, "{body}: {past} pt wider than the letter: {words:?}");
    }
}

/// A point type object in the legacy format (`To` … `TO`), as an EPS saved for Illustrator 10
/// keeps its type in the editing data: no `/AI11Text` for the page's type to go in.
fn legacy_text(x: u32, y: u32, text: &str) -> String {
    format!("0 To\n1 0 0 1 {x} {y} 0 Tp\nTP\n0 Tr\n0 0 0 1 k\n/_Helvetica 12 Tf\n({text}) Tx\nTO")
}

#[test]
fn type_in_the_legacy_format_is_the_layers_own_and_the_page_has_text() {
    let page = format!("{}\n0 0 0 1 setcmykcolor /Helvetica findfont 12 scalefont setfont 10 50 moveto (Hi) show", page_square(10, 10));
    let art = native(&(layer("Art", true, &square(10, 10)) + &layer("Words", true, &legacy_text(10, 50, "Hi"))));
    let r = import(&eps(&page, &art)).unwrap();
    assert_eq!(names(&r.document), ["Art", "Words"], "{:?}", r.warnings);
    let texts = text_of(&r.document.layers[1]);
    assert_eq!(texts.len(), 1, "{:?}", r.warnings);
    assert_eq!(texts[0].plain_text(), "Hi");
    assert!(!r.warnings.iter().any(|w| w.contains("left out") || w.contains("weren't read")), "{:?}", r.warnings);
    // Type the editing data keeps as outlines (here a stand-in, a small square where the page has
    // more type) comes in as they are, and the import says so.
    let page = format!("{page}\n/Helvetica findfont 4 scalefont setfont 60 20 moveto (o) show");
    let outlines = format!("{}\n0 0 0 1 k\n60.5 20 m\n62.5 20 L\n62.5 22 L\n60.5 22 L\nf", legacy_text(10, 50, "Hi"));
    let art = native(&(layer("Art", true, &square(10, 10)) + &layer("Words", true, &outlines)));
    let r = import(&eps(&page, &art)).unwrap();
    assert_eq!(names(&r.document), ["Art", "Words"], "{:?}", r.warnings);
    assert_eq!(kinds(&r.document.layers[1]), ["text", "path"], "{:?}", r.warnings);
    assert!(r.warnings.iter().any(|w| w.starts_with("1 text objects of the page are outlines on the layers")), "{:?}", r.warnings);
}

/// Type that the page only measures in a CMap read by a stand-in gives its own note, unless the
/// layers have type read that way: their warning is then the only one.
#[test]
fn a_page_that_measures_what_the_layers_show_in_a_stand_in_cmap_warns_once() {
    use crate::import::text::{NEAR_CMAP, UNSHOWN_CMAP};
    let page = format!(
        "{}\n0 0 0 1 setcmykcolor /X /78-RKSJ-H [/Ryumin-Light] composefont 12 scalefont setfont <93fa> stringwidth pop pop\n\
         /Y /90ms-RKSJ-H [/Ryumin-Light] composefont 12 scalefont setfont 10 50 moveto <93fa> show",
        page_square(10, 10)
    );
    for (cmap, note) in [("78-RKSJ-H", NEAR_CMAP), ("90ms-RKSJ-H", UNSHOWN_CMAP)] {
        let words = legacy_text(10, 50, "\\223\\372").replace("/_Helvetica", &format!("/_Ryumin-Light-{cmap}"));
        let art = native(&(layer("Art", true, &square(10, 10)) + &layer("Words", true, &words)));
        let r = crate::import_trusting(&eps(&page, &art), true, true).unwrap();
        assert_eq!(names(&r.document), ["Art", "Words"], "{cmap}: {:?}", r.warnings);
        let notes: Vec<&String> = r.warnings.iter().filter(|w| [NEAR_CMAP, UNSHOWN_CMAP].contains(&w.as_str())).collect();
        assert_eq!(notes, [note], "{cmap}: {:?}", r.warnings);
    }
}

/// The warning about fonts that aren't available names the fonts of the type the document keeps,
/// wherever it came from: type the editing copy sets in a font that isn't available is named
/// though the page sets it in one that is, and type only the page sets in such a font is not. A
/// style that an available family lacks is named with its family (#12937), and so is an available
/// font without a glyph for some of the type (#13858).
#[test]
fn the_missing_fonts_warning_names_the_fonts_of_the_documents_type() {
    let page = |font: &str| format!("{}\n0 0 0 1 setcmykcolor /{font} findfont 12 scalefont setfont 10 50 moveto (Hi) show", page_square(10, 10));
    // `legacy_text` in `font`.
    let words = |font: &str| format!("0 To\n1 0 0 1 10 50 0 Tp\nTP\n0 Tr\n0 0 0 1 k\n/_{font} 12 Tf\n(Hi) Tx\nTO");
    let font = vectorcraft_text::test_fonts::named_copy(false, ("Epsgap Sans", "Regular", "1.0", "EpsgapSans-Regular")).unwrap();
    assert_eq!(vectorcraft_text::FontDb::global().add_font(font), 1);
    // A font without a glyph for the `i` of `Hi`.
    let few = vectorcraft_text::test_fonts::limited_font("Epsfew Sans", "EpsfewSans-Regular", "H").unwrap();
    assert_eq!(vectorcraft_text::FontDb::global().add_font(few), 1);
    let cases = [
        ("Inter-Regular", "EpsfewSans-Regular", Some((vectorcraft_text::LACKING_GLYPHS_NOTE, "Epsfew Sans Regular"))),
        ("Inter-Regular", "Nowhere-Bold", Some((vectorcraft_text::MISSING_FONTS_NOTE, "Nowhere"))),
        ("Nowhere-Bold", "Inter-Regular", None),
        ("EpsgapSans-Regular", "EpsgapSans-BlackCondensed", Some((vectorcraft_text::MISSING_STYLES_NOTE, "Epsgap Sans Black Condensed"))),
        ("EpsgapSans-BlackCondensed", "EpsgapSans-Regular", None),
    ];
    for (on_page, in_copy, named) in cases {
        let art = native(&(layer("Art", true, &square(10, 10)) + &layer("Words", true, &words(in_copy))));
        let r = import(&eps(&page(on_page), &art)).unwrap();
        assert_eq!(names(&r.document), ["Art", "Words"], "{:?}", r.warnings);
        assert_eq!(text_of(&r.document.layers[1]).len(), 1, "{:?}", r.warnings);
        let notes: Vec<&String> = r.warnings.iter().filter(|w| vectorcraft_text::UnavailableFonts::is_note(w)).collect();
        let want: Vec<String> = named.iter().map(|(note, font)| format!("{note}: {font}")).collect();
        assert_eq!(notes, want.iter().collect::<Vec<_>>(), "page {on_page}, editing copy {in_copy}: {:?}", r.warnings);
    }
}

#[test]
fn a_damaged_editing_copy_leaves_the_page() {
    // Not ASCII85, ASCII85 of something that isn't Zstandard, Zstandard of something that isn't art.
    let plain = |data: &str| {
        let lines = format!("%{}", data);
        format!(
            "%!PS-Adobe-3.0 EPSF-3.0\n%%BoundingBox: 0 0 100 100\n%%EndComments\n{}\nshowpage\n%%EOF\n%AI9_PrivateDataBegin\n%AI24_DataStream\n{lines}\n%AI9_PrivateDataEnd\n",
            page_square(10, 10)
        )
        .into_bytes()
    };
    for bytes in [plain("this is not ascii85 {{{~>"), plain(&ascii85(b"not zstandard at all")), eps(&page_square(10, 10), "nothing of the art here")]
    {
        let r = import(&bytes).unwrap();
        assert_eq!(names(&r.document), ["Layer 1"], "{:?}", r.warnings);
        assert_eq!(r.document.layers[0].extras().auto_layer_name, Some(1));
    }
    // A file that has the data but not in a form that can be read says so (and a write over it asks).
    let r = import(&plain("this is not ascii85 {{{~>")).unwrap();
    assert!(r.warnings.iter().any(|w| w.contains("damaged") && crate::is_loss(w)), "{:?}", r.warnings);
}

/// The `.ai`'s editing data: its marker, then the Zstandard stream.
pub(super) fn private(native: &str) -> Vec<u8> {
    [b"%AI24_ZStandard_Data".as_slice(), &zstd(native)].concat()
}

/// A page of 100 × 100 with a square at (`x`, `y`) in one layer, as a PDF part would give.
fn pdf_part(x: f64, y: f64) -> Document {
    let mut d = Document::new(100.0, 100.0);
    let id = d.alloc_id();
    let path = craft_geom::shapes::rectangle(craft_geom::Rect::new(x, y, x + 4.0, y + 4.0));
    let paint = vectorcraft_color::Paint::solid(vectorcraft_color::Color::cmyk(0.0, 0.0, 1.0, 0.0));
    let item = vectorcraft_doc::AppearanceItem::Fill(vectorcraft_doc::FillLayer::new(paint));
    let n = Node::path(id, path, vectorcraft_doc::Appearance { items: vec![item], ..Default::default() });
    let layer = d.layers[0].id;
    d.insert(Some(layer), 0, n).unwrap();
    d
}

fn pdf_two_squares() -> Document {
    let mut page = pdf_part(10.0, 86.0);
    let other = pdf_part(50.0, 86.0);
    let layer = page.layers[0].id;
    let mut square = page.reid(&other.layers[0].children().unwrap()[0]);
    square.appearance = vectorcraft_doc::Appearance {
        items: vec![vectorcraft_doc::AppearanceItem::Fill(vectorcraft_doc::FillLayer::new(vectorcraft_color::Paint::solid(
            vectorcraft_color::Color::cmyk(1.0, 0.0, 0.0, 0.0),
        )))],
        ..Default::default()
    }
    .into();
    page.insert(Some(layer), 1, square).unwrap();
    page
}

fn pdf_three_squares() -> Document {
    let mut page = pdf_two_squares();
    let other = pdf_part(70.0, 86.0);
    let layer = page.layers[0].id;
    let square = page.reid(&other.layers[0].children().unwrap()[0]);
    page.insert(Some(layer), 2, square).unwrap();
    page
}

fn pdf_split_square() -> Document {
    let mut page = pdf_part(10.0, 86.0);
    let layer = page.layers[0].id;
    for (i, color) in [vectorcraft_color::Color::cmyk(1.0, 0.0, 0.0, 0.0), vectorcraft_color::Color::cmyk(0.0, 1.0, 0.0, 0.0)].into_iter().enumerate()
    {
        let x = 50.0 + 2.0 * i as f64;
        let path = craft_geom::shapes::rectangle(craft_geom::Rect::new(x, 86.0, x + 2.0, 90.0));
        let appearance = vectorcraft_doc::Appearance {
            items: vec![vectorcraft_doc::AppearanceItem::Fill(vectorcraft_doc::FillLayer::new(vectorcraft_color::Paint::solid(color)))],
            ..Default::default()
        };
        let node = Node::path(page.alloc_id(), path, appearance);
        page.insert(Some(layer), i + 1, node).unwrap();
    }
    page
}

fn os1_group(body: &str) -> String {
    format!("u\n{body}\nU\n")
}

fn replacement_is_cyan(doc: &Document, layer: usize, child: usize) {
    let group = &doc.layers[layer].children().unwrap()[child];
    let art = &group.children().unwrap()[0];
    assert!(matches!(art.kind, NodeKind::Path { .. }));
    assert!(matches!(art.appearance.items.first(), Some(vectorcraft_doc::AppearanceItem::Fill(fill))
        if fill.paint == vectorcraft_color::Paint::solid(vectorcraft_color::Color::cmyk(1.0, 0.0, 0.0, 0.0))));
}

fn replacement_has_two_halves(doc: &Document) {
    let group = &doc.layers[1].children().unwrap()[0];
    let art = group.children().unwrap();
    assert_eq!(art.len(), 2);
    assert_eq!(art[0].geometric_bounds().unwrap().x0, 50.0);
    assert_eq!(art[1].geometric_bounds().unwrap().x0, 52.0);
    assert!(matches!(art[0].appearance.items.first(), Some(vectorcraft_doc::AppearanceItem::Fill(fill))
        if fill.paint == vectorcraft_color::Paint::solid(vectorcraft_color::Color::cmyk(1.0, 0.0, 0.0, 0.0))));
    assert!(matches!(art[1].appearance.items.first(), Some(vectorcraft_doc::AppearanceItem::Fill(fill))
        if fill.paint == vectorcraft_color::Paint::solid(vectorcraft_color::Color::cmyk(0.0, 1.0, 0.0, 0.0))));
}

#[test]
fn top_level_symbol_uses_page_art_beside_live_path() {
    let symbol = format!("%AI14_BeginSymbol\n(Dot) 0 Ae\n{}\n%AI10_EndSymbol\n", square(0, 0));
    let instance = "/SymbolInstance :\n(Dot) /SymbolRef ,\n[1 0 0 1 50 10] /Matrix ,\n;";
    let art = native(&(symbol + &layer("Live", true, &square(10, 10)) + &layer("Mixed", true, &format!("{instance}\n{}", square(70, 10)))));
    let (doc, notes, read) = crate::layered_ai(&private(&art), pdf_three_squares(), vec![], false, false, 1.0).unwrap();
    assert!(read, "{notes:?}");
    assert_eq!(names(&doc), ["Live", "Mixed"]);
    assert_eq!(kinds(&doc.layers[1]), ["group[1]", "path"]);
    replacement_is_cyan(&doc, 1, 0);
    assert!(notes.iter().any(|n| n.contains("symbols (1)")), "{notes:?}");
}

/// An instance of a symbol that holds a placed PDF's content stays live where the page draws the
/// same art: the content's box is where the page has it.
#[test]
fn a_symbol_with_a_placed_pdf_stays_live_beside_its_page() {
    use super::ai::tests::{placed_pdf, tiny_pdf};
    // The template box puts art space's origin at canvas (8141.5, 8241.5): the content's box is
    // -2..2 across and -3..3 down in the symbol, its red half at the top.
    let pdf = tiny_pdf(10.0, "0 0 1 rg 1 2 4 3 re f 1 0 0 rg 1 5 4 3 re f");
    let defs = symbol_def("Placed", &placed_pdf(&pdf, -8154.5, 8256.5), 5);
    let instance = "/SymbolInstance :\n(Placed) /SymbolRef ,\n1 0 0 -1 50 50 /RTransformMatrix\n;\n9 () XW\n";
    let layers = layer("Live", true, &(square(10, 10) + instance));
    let art = native(&format!("%AI3_TemplateBox: 50 50 50 50\n%AI5_Begin_NonPrinting\n{defs}%AI5_End_NonPrinting--\n{layers}"));
    let mut page = pdf_part(10.0, 86.0);
    let front = page.layers[0].id;
    for (i, (top, color)) in [(50.0, [0.0, 0.0, 1.0]), (47.0, [1.0, 0.0, 0.0])].into_iter().enumerate() {
        let path = craft_geom::shapes::rectangle(craft_geom::Rect::new(48.0, top, 52.0, top + 3.0));
        let [r, g, b] = color;
        let fill = vectorcraft_doc::FillLayer::new(vectorcraft_color::Paint::solid(vectorcraft_color::Color::rgb(r, g, b)));
        let look = vectorcraft_doc::Appearance { items: vec![vectorcraft_doc::AppearanceItem::Fill(fill)], ..Default::default() };
        let half = Node::path(page.alloc_id(), path, look);
        page.insert(Some(front), i + 1, half).unwrap();
    }
    let (doc, notes, read) = crate::layered_ai(&private(&art), page, vec![], false, false, 1.0).unwrap();
    assert!(read, "{notes:?}");
    assert_eq!(symbol_names(&doc), ["Placed"], "{notes:?}");
    let objects = doc.layers[0].children().unwrap();
    assert_eq!(objects.len(), 2, "{notes:?}");
    assert!(matches!(&objects[1].kind, NodeKind::SymbolInstance { symbol, .. } if symbol == "Placed"), "{:?} {notes:?}", objects[1].kind);
}

#[test]
fn group_with_only_symbol_instance_uses_page_art() {
    let symbol = format!("%AI14_BeginSymbol\n(Dot) 0 Ae\n{}\n%AI10_EndSymbol\n", square(0, 0));
    let instance = "/SymbolInstance :\n(Dot) /SymbolRef ,\n[1 0 0 1 50 10] /Matrix ,\n;";
    let art = native(&(symbol + &layer("Live", true, &square(10, 10)) + &layer("Mixed", true, &os1_group(instance))));
    let (doc, notes, read) = crate::layered_ai(&private(&art), pdf_two_squares(), vec![], false, false, 1.0).unwrap();
    assert!(read, "{notes:?}");
    assert_eq!(names(&doc), ["Live", "Mixed"]);
    assert_eq!(kinds(&doc.layers[1]), ["group[1]"]);
    replacement_is_cyan(&doc, 1, 0);
    assert!(notes.iter().any(|n| n.contains("symbols (1)")), "{notes:?}");
}

#[test]
fn unread_group_uses_page_opacity_once() {
    let symbol = format!("%AI14_BeginSymbol\n(Dot) 0 Ae\n{}\n%AI10_EndSymbol\n", square(0, 0));
    let instance = "/SymbolInstance :\n(Dot) /SymbolRef ,\n[1 0 0 1 50 10] /Matrix ,\n;";
    let group = format!("0 Ae\nu\n{instance}\nU\n0 0.5 0 0 0 Xy\n0 0 Xd\n6 () XW");
    let art = native(&(symbol + &layer("Live", true, &square(10, 10)) + &layer("Mixed", true, &group)));
    let mut page = pdf_two_squares();
    let id = page.layers[0].children().unwrap()[1].id;
    page.node_mut(id).unwrap().opacity = 0.5;
    let (doc, notes, read) = crate::layered_ai(&private(&art), page, vec![], false, false, 1.0).unwrap();
    assert!(read, "{notes:?}");
    assert_eq!(names(&doc), ["Live", "Mixed"]);
    let replacement = &doc.layers[1].children().unwrap()[0];
    assert_eq!(replacement.opacity, 1.0);
    assert_eq!(replacement.children().unwrap()[0].opacity, 0.5);
    let rendered = vectorcraft_render::Renderer::new().render_region(&doc, craft_geom::Rect::new(50.0, 86.0, 54.0, 90.0), 4.0, false);
    let pixel = rendered.pixels.as_chunks::<4>().0.get(8 * rendered.width as usize + 8).unwrap();
    assert!((120..=136).contains(&pixel[3]), "the final document draws the group at 50% once: {pixel:?}");
}

#[test]
fn unread_group_with_unidentified_transparency_uses_page_document() {
    let symbol = format!("%AI14_BeginSymbol\n(Dot) 0 Ae\n{}\n%AI10_EndSymbol\n", square(0, 0));
    let instance = "/SymbolInstance :\n(Dot) /SymbolRef ,\n[1 0 0 1 50 10] /Matrix ,\n;";
    let group = format!("0 Ae\nu\n{instance}\nU\n0 0.5 0 0 0 Xy\n0 0 Xd\n6 () XW");
    let art = native(&(symbol + &layer("Live", true, &square(10, 10)) + &layer("Mixed", true, &group)));
    let (doc, notes, read) = crate::layered_ai(&private(&art), pdf_two_squares(), vec![], false, false, 1.0).unwrap();
    assert!(!read, "{notes:?}");
    assert_eq!(names(&doc), ["Layer 1"]);
    assert!(notes.iter().any(|n| n.contains("appearance is not identifiable")), "{notes:?}");
}

#[test]
fn group_with_only_placed_file_without_preview_uses_page_art() {
    let placed = "%AI5_BeginPlace\n[1 0 0 1 0 0] 50 10 54 14 (missing) `\n~\n%AI5_EndPlace";
    let art = native(&(layer("Live", true, &square(10, 10)) + &layer("Mixed", true, &os1_group(placed))));
    let (doc, notes, read) = crate::layered_ai(&private(&art), pdf_two_squares(), vec![], false, false, 1.0).unwrap();
    assert!(read, "{notes:?}");
    assert_eq!(names(&doc), ["Live", "Mixed"]);
    assert_eq!(kinds(&doc.layers[1]), ["group[1]"]);
    replacement_is_cyan(&doc, 1, 0);
    assert!(notes.iter().any(|n| n.contains("placed files (1)")), "{notes:?}");
}

/// A linked image whose pixels the editing data doesn't keep (`XF`) shows a placeholder where the
/// PDF part draws the image: the layers are compared with the PDF part there, and the file comes in
/// as its PDF part when they differ.
#[test]
fn a_linked_image_without_pixels_is_compared_with_the_pdf_part() {
    let linked = "%AI5_File:\n%AI5_BeginRaster\n(photo.tif) 0 XG\n[ 10 0 0 10 50 54 ] 0 0 4 4 4 4 8 3 0 0 0 0 XF\n%AI5_EndRaster";
    let art = native(&(layer("Live", true, &square(10, 10)) + &layer("Linked", true, linked)));
    let (doc, notes, read) = crate::layered_ai(&private(&art), pdf_two_squares(), vec![], false, false, 1.0).unwrap();
    assert!(!read, "{notes:?}");
    assert_eq!(names(&doc), ["Layer 1"]);
}

#[test]
fn top_level_pattern_uses_page_art_beside_live_path() {
    let body = format!("(Absent) 0 0 1 1 0 0 0 0 0 [1 0 0 1 0 0] p\n{}\n{}", square_path(50, 10), square(70, 10));
    let art = native(&(layer("Live", true, &square(10, 10)) + &layer("Mixed", true, &body)));
    let (doc, notes, read) = crate::layered_ai(&private(&art), pdf_three_squares(), vec![], false, false, 1.0).unwrap();
    assert!(read, "{notes:?}");
    assert_eq!(names(&doc), ["Live", "Mixed"]);
    assert_eq!(kinds(&doc.layers[1]), ["group[1]", "path"]);
    replacement_is_cyan(&doc, 1, 0);
    assert!(notes.iter().any(|n| n.contains("pattern fills (1)")), "{notes:?}");
}

#[test]
fn pattern_set_in_plain_group_replaces_later_sibling_from_page_art() {
    let group = os1_group(&format!("(Absent) 0 0 1 1 0 0 0 0 0 [1 0 0 1 0 0] p\n{}", square_path(50, 10)));
    let art = native(&(layer("Live", true, &square(10, 10)) + &layer("Mixed", true, &format!("{group}\n{}", square_path(70, 10)))));
    let (doc, notes, read) = crate::layered_ai(&private(&art), pdf_three_squares(), vec![], false, false, 1.0).unwrap();
    assert!(read, "{notes:?}");
    assert_eq!(names(&doc), ["Live", "Mixed"]);
    assert_eq!(kinds(&doc.layers[1]), ["group[1]", "group[1]"]);
    replacement_is_cyan(&doc, 1, 0);
    assert!(notes.iter().any(|n| n.contains("pattern fills (2)")), "{notes:?}");
}

#[test]
fn top_level_placed_file_without_preview_uses_page_art() {
    let placed = "%AI5_BeginPlace\n[1 0 0 1 0 0] 50 10 54 14 (missing) `\n~\n%AI5_EndPlace";
    let art = native(&(layer("Live", true, &square(10, 10)) + &layer("Mixed", true, &format!("{placed}\n{}", square(70, 10)))));
    let (doc, notes, read) = crate::layered_ai(&private(&art), pdf_three_squares(), vec![], false, false, 1.0).unwrap();
    assert!(read, "{notes:?}");
    assert_eq!(names(&doc), ["Live", "Mixed"]);
    assert_eq!(kinds(&doc.layers[1]), ["group[1]", "path"]);
    replacement_is_cyan(&doc, 1, 0);
    assert!(notes.iter().any(|n| n.contains("placed files (1)")), "{notes:?}");
}

#[test]
fn nested_previewless_placed_file_at_box_corner_falls_back() {
    let place = "%AI5_BeginPlace\n[1 0 0 -1 -7970 8070] 8000 8000 8040 8040 4 4 0\n(missing.png)`\n~\n%AI5_EndPlace";
    let art = native(&layer("Placed", true, &os1_group(place))).replace("%AI5_NumLayers", "%AI3_TemplateBox: 100 50 100 50\n%AI5_NumLayers");
    let mut page = Document::new(100.0, 100.0);
    let id = page.alloc_id();
    let path = craft_geom::shapes::rectangle(craft_geom::Rect::new(30.0, 30.0, 70.0, 70.0));
    let fill = vectorcraft_doc::FillLayer::new(vectorcraft_color::Paint::solid(vectorcraft_color::Color::gray(0.5)));
    page.insert(
        Some(page.layers[0].id),
        0,
        Node::path(id, path, vectorcraft_doc::Appearance { items: vec![vectorcraft_doc::AppearanceItem::Fill(fill)], ..Default::default() }),
    )
    .unwrap();
    let (doc, notes, read) = crate::layered_ai(&private(&art), page, vec![], false, false, 1.0).unwrap();
    assert!(!read, "a nested placeholder has no group-wide corner alternative: {notes:?}");
    assert_eq!(names(&doc), ["Layer 1"]);
}

#[test]
fn group_with_previewless_placed_file_and_readable_sibling_keeps_sibling() {
    let place = "%AI5_BeginPlace\n[1 0 0 -1 -7970 8070] 8000 8000 8040 8040 4 4 0\n(missing.png)`\n~\n%AI5_EndPlace";
    let group = os1_group(&format!("{place}\n{}", square(70, 10)));
    let art = native(&layer("Mixed", true, &group)).replace("%AI5_NumLayers", "%AI3_TemplateBox: 100 50 100 50\n%AI5_NumLayers");
    let mut page = pdf_part(70.0, 86.0);
    let id = page.alloc_id();
    let path = craft_geom::shapes::rectangle(craft_geom::Rect::new(30.0, 30.0, 70.0, 70.0));
    let fill = vectorcraft_doc::FillLayer::new(vectorcraft_color::Paint::solid(vectorcraft_color::Color::gray(0.5)));
    page.insert(
        Some(page.layers[0].id),
        1,
        Node::path(id, path, vectorcraft_doc::Appearance { items: vec![vectorcraft_doc::AppearanceItem::Fill(fill)], ..Default::default() }),
    )
    .unwrap();
    let (doc, notes, read) = crate::layered_ai(&private(&art), page, vec![], false, false, 1.0).unwrap();
    if read {
        let mixed = doc.layers.iter().find(|layer| layer.name.as_deref() == Some("Mixed")).unwrap();
        assert!(
            mixed.children().unwrap().iter().any(|child| {
                child.children().is_some_and(|children| children.iter().any(|n| n.geometric_bounds().is_some_and(|b| b.x0 == 70.0)))
            }),
            "readable sibling was dropped: {notes:?}"
        );
    } else {
        assert_eq!(names(&doc), ["Layer 1"], "{notes:?}");
    }
}

#[test]
fn previewless_placed_file_tries_corner_when_first_box_contains_live_art() {
    let place = "%AI5_BeginPlace\n[1 0 0 -1 -7970 8070] 8000 8000 8040 8040 4 4 0\n(missing.png)`\n~\n%AI5_EndPlace";
    let live = "0 0 1 0 k\n130 -180 m\n134 -180 L\n134 -184 L\n130 -184 L\nf";
    let art = native(&(layer("Live", true, live) + &layer("Placed", true, place)))
        .replace("%AI5_NumLayers", "%AI3_TemplateBox: 100 50 100 50\n%AI5_NumLayers");
    let mut page = Document::new(100.0, 100.0);
    let id = page.alloc_id();
    let path = craft_geom::shapes::rectangle(craft_geom::Rect::new(30.0, 30.0, 70.0, 70.0));
    let fill = vectorcraft_doc::FillLayer::new(vectorcraft_color::Paint::solid(vectorcraft_color::Color::gray(0.5)));
    page.insert(
        Some(page.layers[0].id),
        0,
        Node::path(id, path, vectorcraft_doc::Appearance { items: vec![vectorcraft_doc::AppearanceItem::Fill(fill)], ..Default::default() }),
    )
    .unwrap();
    let (doc, notes, read) = crate::layered_ai(&private(&art), page, vec![], false, false, 1.0).unwrap();
    assert!(read, "{notes:?}");
    assert_eq!(names(&doc), ["Live", "Placed"]);
    assert_eq!(kinds(&doc.layers[0]), ["path"]);
    assert_eq!(kinds(&doc.layers[1]), ["group[1]"]);
    assert!(notes.iter().any(|note| note.contains("placed files (1)")), "{notes:?}");
}

#[test]
fn replaced_page_art_reids_opacity_mask_art() {
    let place = "%AI5_BeginPlace\n[1 0 0 1 0 0] 50 10 54 14 (missing) `\n~\n%AI5_EndPlace";
    let art = native(&layer("Placed", true, place));
    let mut page = pdf_part(50.0, 86.0);
    let page_node_id = page.layers[0].children().unwrap()[0].id;
    let mask_id = page.alloc_id();
    let mask_path = craft_geom::shapes::rectangle(craft_geom::Rect::new(50.0, 86.0, 54.0, 90.0));
    let mask_fill = vectorcraft_doc::FillLayer::new(vectorcraft_color::Paint::solid(vectorcraft_color::Color::WHITE));
    let mask_art = Node::path(
        mask_id,
        mask_path,
        vectorcraft_doc::Appearance { items: vec![vectorcraft_doc::AppearanceItem::Fill(mask_fill)], ..Default::default() },
    );
    page.node_mut(page_node_id).unwrap().extras_mut().mask = Some(Box::new(vectorcraft_doc::OpacityMask::new(mask_art, true)));
    let (doc, notes, read) = crate::layered_ai(&private(&art), page, vec![], false, false, 1.0).unwrap();
    assert!(read, "{notes:?}");
    let replacement = &doc.layers[0].children().unwrap()[0].children().unwrap()[0];
    let mask = replacement.extras().mask.as_ref().unwrap();
    assert_ne!(mask.art.id, mask_id);
    assert_ne!(mask.art.id, replacement.id);
    assert!(mask.art.id.0 < doc.peek_next_id());
}

#[test]
fn top_level_placed_file_replacement_keeps_page_image_data() {
    use vectorcraft_doc::{ImageBlob, ImageObject};

    let placed = "%AI5_BeginPlace\n[1 0 0 1 0 0] 50 10 54 14 (missing) `\n~\n%AI5_EndPlace";
    let art = native(&(layer("Live", true, &square(10, 10)) + &layer("Mixed", true, placed)));
    let mut page = pdf_part(10.0, 86.0);
    let pixels = image::RgbaImage::from_pixel(4, 4, image::Rgba([0, 255, 255, 255]));
    let mut png = Vec::new();
    {
        let __dyn: image::DynamicImage = pixels.into();
        let (__w, __h) = (__dyn.width(), __dyn.height());
        let (__layout, __sample, __raw) = match __dyn {
            image::DynamicImage::ImageLuma8(b) => (craft_image_codecs::ChannelLayout::Gray, craft_image_codecs::SampleType::U8, b.into_raw()),
            image::DynamicImage::ImageLumaA8(b) => (craft_image_codecs::ChannelLayout::GrayA, craft_image_codecs::SampleType::U8, b.into_raw()),
            image::DynamicImage::ImageRgb8(b) => (craft_image_codecs::ChannelLayout::Rgb, craft_image_codecs::SampleType::U8, b.into_raw()),
            image::DynamicImage::ImageRgba8(b) => (craft_image_codecs::ChannelLayout::Rgba, craft_image_codecs::SampleType::U8, b.into_raw()),
            image::DynamicImage::ImageLuma16(b) => (
                craft_image_codecs::ChannelLayout::Gray,
                craft_image_codecs::SampleType::U16,
                b.into_raw().into_iter().flat_map(|s| s.to_ne_bytes()).collect(),
            ),
            image::DynamicImage::ImageLumaA16(b) => (
                craft_image_codecs::ChannelLayout::GrayA,
                craft_image_codecs::SampleType::U16,
                b.into_raw().into_iter().flat_map(|s| s.to_ne_bytes()).collect(),
            ),
            image::DynamicImage::ImageRgb16(b) => (
                craft_image_codecs::ChannelLayout::Rgb,
                craft_image_codecs::SampleType::U16,
                b.into_raw().into_iter().flat_map(|s| s.to_ne_bytes()).collect(),
            ),
            image::DynamicImage::ImageRgba16(b) => (
                craft_image_codecs::ChannelLayout::Rgba,
                craft_image_codecs::SampleType::U16,
                b.into_raw().into_iter().flat_map(|s| s.to_ne_bytes()).collect(),
            ),
            other => (craft_image_codecs::ChannelLayout::Rgba, craft_image_codecs::SampleType::U8, other.into_rgba8().into_raw()),
        };
        let __cimg = craft_image_codecs::Image::from_raw(__w, __h, __layout, __sample, __raw).unwrap();
        craft_image_codecs::encode(&__cimg, craft_image_codecs::Format::Png, &craft_image_codecs::EncodeOptions::default())
            .map(|__b| png.extend_from_slice(&__b))
    }
    .unwrap();
    let blob = ImageBlob::new("image/png", png);
    let key = blob.content_key();
    let expected = blob.bytes.clone();
    page.images.insert(key.clone(), blob);
    let image = Node::new(
        page.alloc_id(),
        NodeKind::Image(Box::new(ImageObject {
            key: key.clone(),
            width: 4,
            height: 4,
            xf: craft_geom::Affine::translate(craft_geom::Vec2::new(50.0, 86.0)),
            link: None,
            placement: Default::default(),
            pixels: None,
        })),
    );
    page.insert(Some(page.layers[0].id), 1, image).unwrap();

    let (doc, notes, read) = crate::layered_ai(&private(&art), page, vec![], false, false, 1.0).unwrap();
    assert!(read, "{notes:?}");
    assert_eq!(names(&doc), ["Live", "Mixed"]);
    let replacement = &doc.layers[1].children().unwrap()[0];
    let [image] = replacement.children().unwrap().as_slice() else { panic!("{replacement:?}") };
    let NodeKind::Image(im) = &image.kind else { panic!("{image:?}") };
    assert!(im.pixels.is_none(), "PDF-imported images use document data");
    assert_eq!(doc.images.get(&im.key).map(|blob| &blob.bytes), Some(&expected));
    assert!(notes.iter().any(|note| note.contains("placed files (1)")), "{notes:?}");
}

#[test]
fn top_level_pattern_replacement_keeps_gradient_stop_swatch() {
    use vectorcraft_color::gradient::{GradientKind, GradientPaint, GradientStop};
    use vectorcraft_color::{Color, Gradient, Paint, Swatch};

    let body = format!("(Absent) 0 0 1 1 0 0 0 0 0 [1 0 0 1 0 0] p\n{}", square_path(50, 10));
    let art = native(&(layer("Live", true, &square(10, 10)) + &layer("Mixed", true, &body)));
    let mut page = pdf_two_squares();
    let cyan = Color::cmyk(1.0, 0.0, 0.0, 0.0);
    page.swatches.push(Swatch { name: "Linked Cyan".into(), paint: Paint::solid(cyan), global: true, spot: false });
    let mut stop = GradientStop::new(0.0, cyan);
    stop.swatch = Some("Linked Cyan".into());
    let gradient = Gradient::new(GradientKind::Linear, vec![stop, GradientStop::new(1.0, cyan)]);
    let id = page.layers[0].children().unwrap()[1].id;
    let node = page.node_mut(id).unwrap();
    node.appearance = vectorcraft_doc::Appearance {
        items: vec![vectorcraft_doc::AppearanceItem::Fill(vectorcraft_doc::FillLayer::new(Paint::Gradient(Box::new(GradientPaint::new(gradient)))))],
        ..Default::default()
    }
    .into();

    let (doc, notes, read) = crate::layered_ai(&private(&art), page, vec![], false, false, 1.0).unwrap();
    assert!(read, "{notes:?}");
    let group = &doc.layers[1].children().unwrap()[0];
    let replacement = &group.children().unwrap()[0];
    assert!(matches!(replacement.appearance.fill().map(|f| &f.paint), Some(Paint::Gradient(g))
        if g.gradient.stops[0].swatch.as_deref() == Some("Linked Cyan")));
    assert!(matches!(doc.swatch("Linked Cyan"), Some(s) if s.global && s.paint == Paint::solid(cyan)));
}

/// Page art with a spot ink stands in for an unread object beside a placed PDF whose ink has the same
/// name: it takes that ink's swatch when the colors are the same but for rounding, else one of its own
/// with a number. The file opens from its layers either way.
#[test]
fn page_art_with_the_ink_of_a_placed_pdf_keeps_editing_layers() {
    use super::ai::tests::{harbor, patterned_pdf, placed_pdf};
    use vectorcraft_color::{Color, Paint, Swatch};

    let pdf = patterned_pdf(&[], &harbor("0 1 0 0"), "/CS0 cs 1 scn 1 2 4 6 re f");
    let kept = format!("{}\n{}", square(10, 10), placed_pdf(&pdf, 0.0, 50.0));
    let unread = format!("(Absent) 0 0 1 1 0 0 0 0 0 [1 0 0 1 0 0] p\n{}", square_path(50, 10));
    let art = native(&(layer("Hidden", false, &kept) + &layer("Mixed", true, &unread)));
    for (color, want, inks) in [(Color::cmyk(0.0, 0.99999, 0.0, 0.0), "Harbor", 1), (Color::cmyk(1.0, 0.0, 0.0, 0.0), "Harbor 2", 2)] {
        let mut page = pdf_part(50.0, 86.0);
        page.swatches.push(Swatch { name: "Harbor".into(), paint: Paint::solid(color), global: true, spot: true });
        let id = page.layers[0].children().unwrap()[0].id;
        let paint = Paint::Solid { color, swatch: Some("Harbor".into()), tint: 1.0 };
        let fill = vectorcraft_doc::AppearanceItem::Fill(vectorcraft_doc::FillLayer::new(paint));
        page.node_mut(id).unwrap().appearance = vectorcraft_doc::Appearance { items: vec![fill], ..Default::default() }.into();

        let (doc, notes, read) = crate::layered_ai(&private(&art), page, vec![], false, false, 1.0).unwrap();
        assert!(read, "{want}: {notes:?}");
        assert_eq!(names(&doc), ["Hidden", "Mixed"], "{want}");
        let replacement = &doc.layers[1].children().unwrap()[0].children().unwrap()[0];
        let fill = replacement.appearance.fill().map(|f| &f.paint);
        assert!(matches!(fill, Some(Paint::Solid { swatch: Some(link), .. }) if link == want), "{want}: {fill:?}");
        assert_eq!(doc.swatches_iter().filter(|s| s.spot).count(), inks, "{want}");
    }
}

/// Two independently imported copies of the same tile have different node IDs.
fn page_with_named_pattern(native_art: &str, different: bool) -> Document {
    use vectorcraft_color::Paint;

    let (editing, _) = crate::ai_alone(&private(&native_art.replace("(Absent)", "(Dots)"))).unwrap();
    let source = editing.pattern("Dots").unwrap();
    let mut page = pdf_two_squares();
    let mut pattern = source.clone();
    pattern.art = source.art.iter().map(|node| std::sync::Arc::new(page.reid(node))).collect();
    if different {
        pattern.tile.x1 += 1.0;
    }
    page.patterns.push(pattern);
    let id = page.layers[0].children().unwrap()[1].id;
    let node = page.node_mut(id).unwrap();
    node.appearance = vectorcraft_doc::Appearance {
        items: vec![vectorcraft_doc::AppearanceItem::Fill(vectorcraft_doc::FillLayer::new(Paint::Pattern {
            pattern: "Dots".into(),
            xf: craft_geom::Affine::IDENTITY,
        }))],
        ..Default::default()
    }
    .into();
    page
}

fn named_pattern_replacement_art() -> String {
    let dots = "%AI3_BeginPattern: (Dots)\n(Dots) 0 0 4 4\n%_0 0 0 1 k\n%_1 1 m\n%_3 1 L\n%_3 3 L\n%_1 3 L\n%_f\nE\n%AI3_EndPattern\n";
    let unread = format!("(Absent) 0 0 1 1 0 0 0 0 0 [1 0 0 1 0 0] p\n{}", square_path(50, 10));
    native(&format!("{dots}{}{}", layer("Live", true, &square(10, 10)), layer("Mixed", true, &unread)))
}

#[test]
fn same_named_pattern_in_page_art_keeps_editing_layers() {
    let art = named_pattern_replacement_art();
    let page = page_with_named_pattern(&art, false);
    let (doc, notes, read) = crate::layered_ai(&private(&art), page, vec![], false, false, 1.0).unwrap();
    assert!(read, "{notes:?}");
    assert_eq!(names(&doc), ["Live", "Mixed"]);
    assert_eq!(doc.patterns.iter().filter(|p| p.name == "Dots").count(), 1);
    let replacement = &doc.layers[1].children().unwrap()[0].children().unwrap()[0];
    assert!(matches!(replacement.appearance.fill().map(|f| &f.paint), Some(vectorcraft_color::Paint::Pattern { pattern, .. }) if pattern == "Dots"));
}

#[test]
fn copied_page_pattern_reids_its_mask_art() {
    let source_art = named_pattern_replacement_art();
    let mut page = page_with_named_pattern(&source_art, false);
    let mask_id = page.alloc_id();
    let path = craft_geom::shapes::rectangle(craft_geom::Rect::new(0.0, 0.0, 4.0, 4.0));
    let fill = vectorcraft_doc::FillLayer::new(vectorcraft_color::Paint::solid(vectorcraft_color::Color::WHITE));
    let mask_art =
        Node::path(mask_id, path, vectorcraft_doc::Appearance { items: vec![vectorcraft_doc::AppearanceItem::Fill(fill)], ..Default::default() });
    std::sync::Arc::make_mut(&mut page.patterns[0].art[0]).extras_mut().mask = Some(Box::new(vectorcraft_doc::OpacityMask::new(mask_art, true)));
    let art = native(&format!(
        "{}{}",
        layer("Live", true, &square(10, 10)),
        layer("Mixed", true, &format!("(Absent) 0 0 1 1 0 0 0 0 0 [1 0 0 1 0 0] p\n{}", square_path(50, 10)))
    ));
    let (doc, notes, read) = crate::layered_ai(&private(&art), page, vec![], false, false, 1.0).unwrap();
    assert!(read, "{notes:?}");
    let mask = doc.pattern("Dots").unwrap().art[0].extras().mask.as_ref().unwrap();
    assert_ne!(mask.art.id, mask_id);
    assert!(mask.art.id.0 < doc.peek_next_id());
}

#[test]
fn different_named_pattern_in_page_art_falls_back() {
    let art = named_pattern_replacement_art();
    let page = page_with_named_pattern(&art, true);
    let (doc, notes, read) = crate::layered_ai(&private(&art), page, vec![], false, false, 1.0).unwrap();
    assert!(!read, "{notes:?}");
    assert_eq!(names(&doc), ["Layer 1"]);
    assert!(notes.iter().any(|n| n.contains("page art conflicts with pattern Dots")), "{notes:?}");
}

#[test]
fn partly_overlapping_page_art_does_not_replace_an_object() {
    let art = native(&(layer("Live", true, &square(10, 10)) + &layer("Mixed", true, &os1_group(&format!("{}\nZZ", square(50, 10))))));
    let mut page = pdf_part(10.0, 86.0);
    let other = pdf_part(48.0, 86.0);
    let id = page.layers[0].id;
    let square = page.reid(&other.layers[0].children().unwrap()[0]);
    page.insert(Some(id), 1, square).unwrap();
    let (doc, notes, read) = crate::layered_ai(&private(&art), page, vec![], false, false, 1.0).unwrap();
    assert!(!read, "{notes:?}");
    assert_eq!(names(&doc), ["Layer 1"]);
    assert!(notes.iter().any(|n| n.contains("page art wasn't found")), "{notes:?}");
}

/// Page art for the unread square and its neighbor under one PDF group.
fn grouped_page_across_unread_and_neighbor(clipped: bool) -> Document {
    let mut page = pdf_two_squares();
    let layer = page.layers[0].id;
    let unread = page.remove(page.layers[0].children().unwrap()[1].id).unwrap();
    let other = pdf_part(70.0, 86.0);
    let neighbor = page.reid(&other.layers[0].children().unwrap()[0]);
    let mut children = Vec::new();
    if clipped {
        let path = craft_geom::shapes::rectangle(craft_geom::Rect::new(50.0, 86.0, 74.0, 90.0));
        let mut clip = Node::path(page.alloc_id(), path, vectorcraft_doc::Appearance::default());
        if let NodeKind::Path { clipping, .. } = &mut clip.kind {
            *clipping = true;
        }
        children.push(std::sync::Arc::new(clip));
    }
    children.extend([unread, std::sync::Arc::new(neighbor)]);
    let mut group = Node::group(page.alloc_id(), children);
    group.set_clips(clipped);
    page.insert(Some(layer), 1, group).unwrap();
    page
}

#[test]
fn clipped_pdf_group_across_unread_and_neighbor_falls_back() {
    let body = format!("{}\n{}", os1_group(&format!("{}\nZZ", square(50, 10))), square(70, 10));
    let art = native(&(layer("Live", true, &square(10, 10)) + &layer("Mixed", true, &body)));
    let (doc, notes, read) = crate::layered_ai(&private(&art), grouped_page_across_unread_and_neighbor(true), vec![], false, false, 1.0).unwrap();
    assert!(!read, "{notes:?}");
    assert_eq!(names(&doc), ["Layer 1"]);
    assert!(notes.iter().any(|n| n.contains("clipping or appearance ancestor")), "{notes:?}");
}

#[test]
fn plain_pdf_group_across_unread_and_neighbor_uses_child() {
    let body = format!("{}\n{}", os1_group(&format!("{}\nZZ", square(50, 10))), square(70, 10));
    let art = native(&(layer("Live", true, &square(10, 10)) + &layer("Mixed", true, &body)));
    let (doc, notes, read) = crate::layered_ai(&private(&art), grouped_page_across_unread_and_neighbor(false), vec![], false, false, 1.0).unwrap();
    assert!(read, "{notes:?}");
    assert_eq!(names(&doc), ["Live", "Mixed"]);
    replacement_is_cyan(&doc, 1, 0);
    assert!(notes.iter().any(|n| n.contains("`ZZ` (1)")), "{notes:?}");
}

#[test]
fn live_art_inside_unread_bounds_falls_back_instead_of_drawing_twice() {
    let body = format!("{}\n{}", os1_group(&format!("{}\nZZ", square(50, 10))), "0 0 1 0 k\n51 11 m\n53 11 L\n53 13 L\n51 13 L\nf");
    let art = native(&(layer("Live", true, &square(10, 10)) + &layer("Mixed", true, &body)));
    let mut page = pdf_two_squares();
    let inner = craft_geom::shapes::rectangle(craft_geom::Rect::new(51.0, 87.0, 53.0, 89.0));
    let appearance = (*page.layers[0].children().unwrap()[0].appearance).clone();
    let node = Node::path(page.alloc_id(), inner, appearance);
    let layer_id = page.layers[0].id;
    page.insert(Some(layer_id), 2, node).unwrap();
    let (doc, notes, read) = crate::layered_ai(&private(&art), page, vec![], false, false, 1.0).unwrap();
    assert!(!read, "{notes:?}");
    assert_eq!(names(&doc), ["Layer 1"]);
    assert!(notes.iter().any(|n| n.contains("bounds also contain live art")), "{notes:?}");
}

#[test]
fn live_art_crossing_unread_bounds_by_half_a_point_falls_back() {
    let neighbor = "0 0 1 0 k\n53.5 11 m\n54.5 11 L\n54.5 13 L\n53.5 13 L\nf";
    let art = native(&layer("Mixed", true, &format!("{}\n{neighbor}", os1_group(&format!("{}\nZZ", square(50, 10))))));
    let mut page = pdf_part(50.0, 86.0);
    let path = craft_geom::shapes::rectangle(craft_geom::Rect::new(53.5, 87.0, 54.5, 89.0));
    let appearance = (*page.layers[0].children().unwrap()[0].appearance).clone();
    let node = Node::path(page.alloc_id(), path, appearance);
    let layer = page.layers[0].id;
    page.insert(Some(layer), 1, node).unwrap();
    let (doc, notes, read) = crate::layered_ai(&private(&art), page, vec![], false, false, 1.0).unwrap();
    assert!(!read, "{notes:?}");
    assert_eq!(names(&doc), ["Layer 1"]);
    assert!(notes.iter().any(|n| n.contains("bounds also contain live art")), "{notes:?}");
}

#[test]
fn overlapping_unread_objects_cannot_claim_the_same_page_art() {
    let first = os1_group(&format!("{}\nZZ", square(50, 10)));
    let second = os1_group(&format!("{}\nZZ", square(52, 10)));
    let art = native(&layer("Mixed", true, &format!("{first}\n{second}")));
    let mut page = pdf_part(52.0, 86.0);
    let path = craft_geom::shapes::rectangle(craft_geom::Rect::new(52.0, 86.0, 54.0, 90.0));
    let node = page.layers[0].children().unwrap()[0].as_ref().clone();
    let layer = page.layers[0].id;
    page.remove(node.id).unwrap();
    let replacement = Node::path(page.alloc_id(), path, (*node.appearance).clone());
    page.insert(Some(layer), 0, replacement).unwrap();
    let (doc, notes, read) = crate::layered_ai(&private(&art), page, vec![], false, false, 1.0).unwrap();
    assert!(!read, "{notes:?}");
    assert_eq!(names(&doc), ["Layer 1"]);
    assert!(notes.iter().any(|n| n.contains("more than one unread object")), "{notes:?}");
}

#[test]
fn top_level_pattern_without_page_art_falls_back() {
    let body = format!("(Absent) 0 0 1 1 0 0 0 0 0 [1 0 0 1 0 0] p\n{}", square_path(50, 10));
    let art = native(&(layer("Live", true, &square(10, 10)) + &layer("Mixed", true, &body)));
    let (doc, notes, read) = crate::layered_ai(&private(&art), pdf_part(10.0, 86.0), vec![], false, false, 1.0).unwrap();
    assert!(!read, "{notes:?}");
    assert_eq!(names(&doc), ["Layer 1"]);
    assert!(notes.iter().any(|n| n.contains("page art wasn't found")), "{notes:?}");
}

#[test]
fn top_level_placed_file_without_page_art_falls_back() {
    let placed = "%AI5_BeginPlace\n[1 0 0 1 0 0] 50 10 54 14 (missing) `\n~\n%AI5_EndPlace";
    let art = native(&(layer("Live", true, &square(10, 10)) + &layer("Mixed", true, placed)));
    let (doc, notes, read) = crate::layered_ai(&private(&art), pdf_part(10.0, 86.0), vec![], false, false, 1.0).unwrap();
    assert!(!read, "{notes:?}");
    assert_eq!(names(&doc), ["Layer 1"]);
    assert!(notes.iter().any(|n| n.contains("page art wasn't found")), "{notes:?}");
}

const BLACK: &str = "0 0 0 1";
const YELLOW: &str = "0 0 1 0";
const PAGE_CYAN: [f32; 4] = [1.0, 0.0, 0.0, 0.0];
const PAGE_YELLOW: [f32; 4] = [0.0, 0.0, 1.0, 0.0];

/// A square of 16 points at (`x`, 10) in the format's operators, painted in CMYK `cmyk`.
fn square_16(x: u32, cmyk: &str) -> String {
    format!("{cmyk} k\n{x} 10 m\n{} 10 L\n{} 26 L\n{x} 26 L\nf", x + 16, x + 16)
}

/// A 100 × 100 page with a square of 16 points at each (`x`, `y`, CMYK) of `squares`: at `y` 74
/// where [`square_16`] puts the layers' squares.
fn page_16(squares: &[(f64, f64, [f32; 4])]) -> Document {
    let mut d = Document::new(100.0, 100.0);
    let layer = d.layers[0].id;
    for (i, (x, y, [c, m, ye, k])) in squares.iter().enumerate() {
        let path = craft_geom::shapes::rectangle(craft_geom::Rect::new(*x, *y, x + 16.0, y + 16.0));
        let paint = vectorcraft_color::Paint::solid(vectorcraft_color::Color::cmyk(*c, *m, *ye, *k));
        let item = vectorcraft_doc::AppearanceItem::Fill(vectorcraft_doc::FillLayer::new(paint));
        let n = Node::path(d.alloc_id(), path, vectorcraft_doc::Appearance { items: vec![item], ..Default::default() });
        d.insert(Some(layer), i, n).unwrap();
    }
    d
}

/// Three squares on two layers, the middle one black in the layers and cyan on the page.
fn middle_differs() -> (String, Document) {
    let front = format!("{}\n{}", square_16(40, BLACK), square_16(76, YELLOW));
    let art = native(&(layer("Back", true, &square_16(4, YELLOW)) + &layer("Front", true, &front)));
    (art, page_16(&[(4.0, 74.0, PAGE_YELLOW), (40.0, 74.0, PAGE_CYAN), (76.0, 74.0, PAGE_YELLOW)]))
}

#[test]
fn an_object_that_draws_differently_comes_in_as_the_page_art() {
    let (art, page) = middle_differs();
    let (doc, notes, read) = crate::layered_ai(&private(&art), page, vec![], false, false, 1.0).unwrap();
    assert!(read, "{notes:?}");
    assert_eq!(names(&doc), ["Back", "Front"]);
    assert_eq!(kinds(&doc.layers[0]), ["path"]);
    assert_eq!(kinds(&doc.layers[1]), ["group[1]", "path"]);
    replacement_is_cyan(&doc, 1, 0);
    let note = "objects that drew differently from the file's own page came in as its art: Front (1)";
    assert!(notes.iter().any(|n| n == note && crate::is_loss(n)), "{notes:?}");
    assert!(!notes.iter().any(|n| n.contains("weren't read")), "{notes:?}");
}

#[test]
fn two_differing_objects_on_different_layers_are_both_replaced() {
    let back = format!("{}\n{}", square_16(4, BLACK), square_16(28, YELLOW));
    let front = format!("{}\n{}", square_16(52, YELLOW), square_16(76, BLACK));
    let art = native(&(layer("Back", true, &back) + &layer("Front", true, &front)));
    let page = page_16(&[(4.0, 74.0, PAGE_CYAN), (28.0, 74.0, PAGE_YELLOW), (52.0, 74.0, PAGE_YELLOW), (76.0, 74.0, PAGE_CYAN)]);
    let (doc, notes, read) = crate::layered_ai(&private(&art), page, vec![], false, false, 1.0).unwrap();
    assert!(read, "{notes:?}");
    assert_eq!(names(&doc), ["Back", "Front"]);
    assert_eq!(kinds(&doc.layers[0]), ["group[1]", "path"]);
    assert_eq!(kinds(&doc.layers[1]), ["path", "group[1]"]);
    replacement_is_cyan(&doc, 0, 0);
    replacement_is_cyan(&doc, 1, 1);
    let note = "objects that drew differently from the file's own page came in as its art: Back (1), Front (1)";
    assert!(notes.iter().any(|n| n == note), "{notes:?}");
}

/// The text wrap options of a 2-point offset, for the object before them.
const WRAP_OPTIONS: &str = "%_/ArtDictionary :\n%_0 /Bool (AI11TextWrapInvert) ,\n%_2 /Real (AI11TextWrapOffset) ,\n%_;\n%_\n";

#[test]
fn a_differing_wrap_object_keeps_its_wrap_options() {
    let front = format!("{}\n{WRAP_OPTIONS}{}", square_16(40, BLACK), square_16(76, YELLOW));
    let art = native(&(layer("Back", true, &square_16(4, YELLOW)) + &layer("Front", true, &front)));
    let page = page_16(&[(4.0, 74.0, PAGE_YELLOW), (40.0, 74.0, PAGE_CYAN), (76.0, 74.0, PAGE_YELLOW)]);
    let (doc, notes, read) = crate::layered_ai(&private(&art), page, vec![], false, false, 1.0).unwrap();
    assert!(read, "{notes:?}");
    assert_eq!(kinds(&doc.layers[1]), ["group[1]", "path"]);
    replacement_is_cyan(&doc, 1, 0);
    let group = &doc.layers[1].children().unwrap()[0];
    assert_eq!(group.extras().wrap, Some(vectorcraft_doc::TextWrap { offset: 2.0, invert: false }));
}

#[test]
fn a_differing_group_holding_a_wrap_object_still_falls_back() {
    let group = os1_group(&format!("{}\n{WRAP_OPTIONS}", square_16(40, BLACK)));
    let front = format!("{group}\n{}", square_16(76, YELLOW));
    let art = native(&(layer("Back", true, &square_16(4, YELLOW)) + &layer("Front", true, &front)));
    let page = page_16(&[(4.0, 74.0, PAGE_YELLOW), (40.0, 74.0, PAGE_CYAN), (76.0, 74.0, PAGE_YELLOW)]);
    let (doc, notes, read) = crate::layered_ai(&private(&art), page, vec![], false, false, 1.0).unwrap();
    assert!(!read, "{notes:?}");
    assert_eq!(names(&doc), ["Layer 1"]);
    assert!(!notes.iter().any(|n| n.starts_with("objects that drew")), "{notes:?}");
}

#[test]
fn a_page_that_differs_everywhere_still_comes_in_as_its_pdf_part() {
    let front = format!("{}\n{}", square_16(40, BLACK), square_16(76, BLACK));
    let art = native(&(layer("Back", true, &square_16(4, BLACK)) + &layer("Front", true, &front)));
    let page = page_16(&[(4.0, 74.0, PAGE_CYAN), (40.0, 74.0, PAGE_CYAN), (76.0, 74.0, PAGE_CYAN)]);
    let (doc, notes, read) = crate::layered_ai(&private(&art), page, vec![], false, false, 1.0).unwrap();
    assert!(!read, "{notes:?}");
    assert_eq!(names(&doc), ["Layer 1"]);
    assert!(notes.iter().any(|n| n.contains("weren't read") && n.contains("differs from the page's")), "{notes:?}");
    assert!(!notes.iter().any(|n| n.starts_with("objects that drew")), "{notes:?}");
}

#[test]
fn a_page_object_outside_every_layer_object_still_falls_back() {
    let front = format!("{}\n{}", square_16(40, YELLOW), square_16(76, YELLOW));
    let art = native(&(layer("Back", true, &square_16(4, YELLOW)) + &layer("Front", true, &front)));
    let page = page_16(&[(4.0, 74.0, PAGE_YELLOW), (40.0, 74.0, PAGE_YELLOW), (76.0, 74.0, PAGE_YELLOW), (40.0, 20.0, PAGE_CYAN)]);
    let (doc, notes, read) = crate::layered_ai(&private(&art), page, vec![], false, false, 1.0).unwrap();
    assert!(!read, "{notes:?}");
    assert_eq!(names(&doc), ["Layer 1"]);
    assert!(notes.iter().any(|n| n.contains("differs from the page's")), "{notes:?}");
}

#[test]
fn a_differing_object_with_live_art_inside_falls_back() {
    // The group reaches over the square between its own two.
    let group = os1_group(&format!("{}\n{}", square_16(4, BLACK), square_16(40, YELLOW)));
    let front = format!("{group}\n{}\n{}", square_16(22, YELLOW), square_16(76, YELLOW));
    let art = native(&layer("Front", true, &front));
    let page = page_16(&[(4.0, 74.0, PAGE_CYAN), (22.0, 74.0, PAGE_YELLOW), (40.0, 74.0, PAGE_YELLOW), (76.0, 74.0, PAGE_YELLOW)]);
    let (doc, notes, read) = crate::layered_ai(&private(&art), page, vec![], false, false, 1.0).unwrap();
    assert!(!read, "{notes:?}");
    assert_eq!(names(&doc), ["Layer 1"]);
    assert!(notes.iter().any(|n| n.contains("differs from the page's")), "{notes:?}");
}

#[test]
fn trusted_editing_data_keeps_a_differing_object() {
    let (art, page) = middle_differs();
    let (doc, notes, read) = crate::layered_ai(&private(&art), page, vec![], false, true, 1.0).unwrap();
    assert!(read, "{notes:?}");
    assert_eq!(names(&doc), ["Back", "Front"]);
    assert_eq!(kinds(&doc.layers[1]), ["path", "path"]);
    assert!(notes.iter().any(|n| n.ends_with("they come from its editing data all the same")), "{notes:?}");
    assert!(!notes.iter().any(|n| n.starts_with("objects that drew")), "{notes:?}");
}

#[test]
fn a_differing_object_on_an_unnamed_layer_is_counted_under_its_panel_name() {
    let front = format!("{}\n{}", square_16(40, BLACK), square_16(76, YELLOW));
    let art = native(&(layer("Back", true, &square_16(4, YELLOW)) + &layer("", true, &front)));
    let page = page_16(&[(4.0, 74.0, PAGE_YELLOW), (40.0, 74.0, PAGE_CYAN), (76.0, 74.0, PAGE_YELLOW)]);
    let (_, notes, read) = crate::layered_ai(&private(&art), page, vec![], false, false, 1.0).unwrap();
    assert!(read, "{notes:?}");
    let note = "objects that drew differently from the file's own page came in as its art: <Layer> (1)";
    assert!(notes.iter().any(|n| n == note), "{notes:?}");
}

#[test]
fn at_most_64_differing_objects_come_in_as_the_page_art() {
    // 130 squares of 4 points, the first `black` of them black in the layers and cyan on the page.
    let grid = |black: usize| {
        let at = |i: usize| (4 + 7 * (i % 13) as u32, 4 + 7 * (i / 13) as u32);
        let art: String = (0..130)
            .map(|i| {
                let (x, y) = at(i);
                if i < black { format!("{BLACK} k\n{}", square_path(x, y)) } else { square(x, y) }
            })
            .collect::<Vec<_>>()
            .join("\n");
        let mut page = Document::new(100.0, 100.0);
        let layer_id = page.layers[0].id;
        for i in 0..130 {
            let (x, y) = at(i);
            let (x, y) = (f64::from(x), 96.0 - f64::from(y));
            let path = craft_geom::shapes::rectangle(craft_geom::Rect::new(x, y, x + 4.0, y + 4.0));
            let color =
                if i < black { vectorcraft_color::Color::cmyk(1.0, 0.0, 0.0, 0.0) } else { vectorcraft_color::Color::cmyk(0.0, 0.0, 1.0, 0.0) };
            let item = vectorcraft_doc::AppearanceItem::Fill(vectorcraft_doc::FillLayer::new(vectorcraft_color::Paint::solid(color)));
            let n = Node::path(page.alloc_id(), path, vectorcraft_doc::Appearance { items: vec![item], ..Default::default() });
            page.insert(Some(layer_id), i, n).unwrap();
        }
        crate::layered_ai(&private(&native(&layer("Grid", true, &art))), page, vec![], false, false, 1.0).unwrap()
    };
    let (_, notes, read) = grid(64);
    assert!(read, "{notes:?}");
    let note = "objects that drew differently from the file's own page came in as its art: Grid (64)";
    assert!(notes.iter().any(|n| n == note), "{notes:?}");
    let (doc, notes, read) = grid(65);
    assert!(!read, "{notes:?}");
    assert_eq!(names(&doc), ["Layer 1"]);
    assert!(!notes.iter().any(|n| n.starts_with("objects that drew")), "{notes:?}");
}

#[test]
fn a_differing_object_under_the_type_of_a_text_object_that_stays_falls_back() {
    // A black rectangle under area type whose frame reaches past it; the page draws the rectangle
    // cyan, with the type on it.
    let big = format!("{BLACK} k\n10 2 m\n60 2 L\n60 40 L\n10 40 L\nf");
    let doc = document_of(&[area_frame(34.0, 26.0, 95.0, 38.0)], &[story("Hi\\r", &[0], "/0 0", "/1 8.0")]);
    let art = native_with_text(&(layer("Art", true, &format!("{big}\n{}", frame_object(0, 0))) + &layer("Top", true, &square_16(76, YELLOW))), &doc);
    let mut page = page_16(&[(76.0, 74.0, PAGE_YELLOW)]);
    let layer_id = page.layers[0].id;
    let path = craft_geom::shapes::rectangle(craft_geom::Rect::new(10.0, 60.0, 60.0, 98.0));
    let paint = vectorcraft_color::Paint::solid(vectorcraft_color::Color::cmyk(1.0, 0.0, 0.0, 0.0));
    let item = vectorcraft_doc::AppearanceItem::Fill(vectorcraft_doc::FillLayer::new(paint));
    let square = Node::path(page.alloc_id(), path, vectorcraft_doc::Appearance { items: vec![item], ..Default::default() });
    page.insert(Some(layer_id), 0, square).unwrap();
    let style = vectorcraft_doc::CharStyle { size: 8.0, ..Default::default() };
    let text = vectorcraft_doc::TextObject::point(craft_geom::Point::new(34.0, 69.0), "Hi", style);
    let text = Node::new(page.alloc_id(), NodeKind::Text(Box::new(text)));
    page.insert(Some(layer_id), 1, text).unwrap();
    let (doc, notes, read) = crate::layered_ai(&private(&art), page, vec![], false, false, 1.0).unwrap();
    assert!(!read, "{notes:?}");
    assert_eq!(names(&doc), ["Layer 1"]);
    assert!(!notes.iter().any(|n| n.starts_with("objects that drew")), "{notes:?}");
}

#[test]
fn unread_object_on_second_artboard_takes_second_page_art() {
    let boards = "%_/Document :\n%_/Dictionary :\n%_/Array :\n\
        %_/Dictionary :\n%_0 100 /RealPointRelToROrigin\n%_ (PositionPoint1) ,\n%_100 0 /RealPointRelToROrigin\n%_ (PositionPoint2) ,\n%_; ,\n\
        %_/Dictionary :\n%_0 -50 /RealPointRelToROrigin\n%_ (PositionPoint1) ,\n%_100 -150 /RealPointRelToROrigin\n%_ (PositionPoint2) ,\n%_; ,\n\
        %_; (ArtboardArray) ,\n%_; /NotRecorded ,\n%_;\n";
    let second = "u\n0 0 1 0 k\n50 -100 m\n54 -100 L\n54 -96 L\n50 -96 L\nf\nZZ\nU";
    let art = native(&(boards.to_string() + &layer("Live", true, &square(10, 10)) + &layer("Mixed", true, second)));
    let mut page = pdf_part(10.0, 86.0);
    let mut board = page.artboards[0].clone();
    (board.id, board.rect) = (2, craft_geom::Rect::new(120.0, 0.0, 220.0, 100.0));
    page.artboards.push(board);
    let path = craft_geom::shapes::rectangle(craft_geom::Rect::new(170.0, 46.0, 174.0, 50.0));
    let paint = vectorcraft_color::Paint::solid(vectorcraft_color::Color::cmyk(1.0, 0.0, 0.0, 0.0));
    let appearance = vectorcraft_doc::Appearance {
        items: vec![vectorcraft_doc::AppearanceItem::Fill(vectorcraft_doc::FillLayer::new(paint))],
        ..Default::default()
    };
    let node = Node::path(page.alloc_id(), path, appearance);
    let layer = page.layers[0].id;
    page.insert(Some(layer), 1, node).unwrap();
    let (doc, notes, read) = crate::layered_ai(&private(&art), page, vec![], false, false, 1.0).unwrap();
    assert!(read, "{notes:?}");
    assert_eq!(names(&doc), ["Live", "Mixed"]);
    replacement_is_cyan(&doc, 1, 0);
    let bounds = doc.layers[1].children().unwrap()[0].visual_bounds().unwrap();
    assert_eq!(bounds, craft_geom::Rect::new(50.0, 196.0, 54.0, 200.0));
}

#[test]
fn page_art_from_second_artboard_moves_its_pattern_tile() {
    let boards = "%_/Document :\n%_/Dictionary :\n%_/Array :\n\
        %_/Dictionary :\n%_0 100 /RealPointRelToROrigin\n%_ (PositionPoint1) ,\n%_100 0 /RealPointRelToROrigin\n%_ (PositionPoint2) ,\n%_; ,\n\
        %_/Dictionary :\n%_0 -50 /RealPointRelToROrigin\n%_ (PositionPoint1) ,\n%_100 -150 /RealPointRelToROrigin\n%_ (PositionPoint2) ,\n%_; ,\n\
        %_; (ArtboardArray) ,\n%_; /NotRecorded ,\n%_;\n";
    let dots = "%AI3_BeginPattern: (Dots)\n(Dots) 0 0 4 4\n%_0 0 0 1 k\n%_1 1 m\n%_3 1 L\n%_3 3 L\n%_1 3 L\n%_f\nE\n%AI3_EndPattern\n";
    let second = "u\n0 0 1 0 k\n50 -100 m\n54 -100 L\n54 -96 L\n50 -96 L\nf\nZZ\nU";
    let art = native(&(boards.to_string() + dots + &layer("Live", true, &square(10, 10)) + &layer("Mixed", true, second)));
    let (editing, _) = crate::ai_alone(&private(&native(&format!("{dots}{}", layer("Live", true, &square(10, 10)))))).unwrap();
    let source = editing.pattern("Dots").unwrap();
    let mut page = pdf_part(10.0, 86.0);
    let mut pattern = source.clone();
    pattern.art = source.art.iter().map(|node| std::sync::Arc::new(page.reid(node))).collect();
    page.patterns.push(pattern);
    let mut board = page.artboards[0].clone();
    (board.id, board.rect) = (2, craft_geom::Rect::new(120.0, 0.0, 220.0, 100.0));
    page.artboards.push(board);
    let path = craft_geom::shapes::rectangle(craft_geom::Rect::new(170.0, 46.0, 174.0, 50.0));
    let paint = vectorcraft_color::Paint::Pattern { pattern: "Dots".into(), xf: craft_geom::Affine::IDENTITY };
    let appearance = vectorcraft_doc::Appearance {
        items: vec![vectorcraft_doc::AppearanceItem::Fill(vectorcraft_doc::FillLayer::new(paint))],
        ..Default::default()
    };
    let node = Node::path(page.alloc_id(), path, appearance);
    let layer = page.layers[0].id;
    page.insert(Some(layer), 1, node).unwrap();
    let (doc, notes, read) = crate::layered_ai(&private(&art), page, vec![], false, false, 1.0).unwrap();
    assert!(read, "{notes:?}");
    let replacement = &doc.layers[1].children().unwrap()[0].children().unwrap()[0];
    assert_eq!(replacement.visual_bounds().unwrap(), craft_geom::Rect::new(50.0, 196.0, 54.0, 200.0));
    let Some(vectorcraft_color::Paint::Pattern { xf, .. }) = replacement.appearance.fill().map(|f| &f.paint) else {
        panic!("the page art's pattern fill is kept: {:?}", replacement.appearance);
    };
    assert_eq!(*xf, craft_geom::Affine::translate(craft_geom::Vec2::new(-120.0, 150.0)));
}

#[test]
fn unknown_operator_between_objects_falls_back() {
    let body = format!("{}\nZZ\n{}", square(50, 10), square(70, 10));
    let art = native(&(layer("Live", true, &square(10, 10)) + &layer("Mixed", true, &body)));
    let (doc, notes, read) = crate::layered_ai(&private(&art), pdf_three_squares(), vec![], false, false, 1.0).unwrap();
    assert!(!read, "{notes:?}");
    assert_eq!(names(&doc), ["Layer 1"]);
    assert!(notes.iter().any(|n| n.contains("`ZZ`")), "{notes:?}");
}

#[test]
fn unread_object_without_page_art_names_what_is_unread() {
    let art = native(&layer("Mixed", true, &os1_group(&format!("{}\nZZ", square(50, 10)))));
    let e = crate::ai_alone(&private(&art)).unwrap_err();
    assert_eq!(e, "it has operators VectorCraft doesn't know (`ZZ`), which VectorCraft doesn't read from it yet");
    let pattern = os1_group(&format!("(Absent) 0 0 1 1 0 0 0 0 0 [1 0 0 1 0 0] p\n{}", square_path(70, 10)));
    let art = native(&layer("Mixed", true, &format!("{}\n{pattern}", os1_group(&format!("{}\nZZ", square(50, 10))))));
    let e = crate::ai_alone(&private(&art)).unwrap_err();
    assert_eq!(e, "it has operators VectorCraft doesn't know (`ZZ`) and pattern fills, which VectorCraft doesn't read from it yet");
}

#[test]
fn unread_pattern_inside_one_object_uses_page_art_and_keeps_layers() {
    let art = native(
        &(layer("Live", true, &square(10, 10))
            + &layer(
                "Mixed",
                true,
                &format!("{}\n{}", os1_group(&format!("(Absent) 0 0 1 1 0 0 0 0 0 [1 0 0 1 0 0] p\n{}", square_path(50, 10))), square(70, 10)),
            )),
    );
    let (doc, notes, read) = crate::layered_ai(&private(&art), pdf_three_squares(), vec![], false, false, 1.0).unwrap();
    assert!(read, "{notes:?}");
    assert_eq!(names(&doc), ["Live", "Mixed"]);
    assert_eq!(kinds(&doc.layers[0]), ["path"]);
    assert_eq!(kinds(&doc.layers[1]), ["group[1]", "path"]);
    replacement_is_cyan(&doc, 1, 0);
    assert!(notes.iter().any(|n| n.contains("pattern fills (1)") && n.contains("page's art")), "{notes:?}");
}

#[test]
fn unknown_operator_inside_group_uses_page_art() {
    let art = native(&(layer("Live", true, &square(10, 10)) + &layer("Mixed", true, &os1_group(&format!("{}\nZZ", square(50, 10))))));
    let (doc, notes, read) = crate::layered_ai(&private(&art), pdf_split_square(), vec![], false, false, 1.0).unwrap();
    assert!(read, "{notes:?}");
    assert_eq!(names(&doc), ["Live", "Mixed"]);
    assert_eq!(kinds(&doc.layers[1]), ["group[2]"]);
    replacement_has_two_halves(&doc);
    assert!(notes.iter().any(|n| n.contains("`ZZ` (1)")), "{notes:?}");
}

#[test]
fn unread_object_on_hidden_layer_stays_left_out() {
    let art = native(&(layer("Live", true, &square(10, 10)) + &layer("Hidden", false, &os1_group(&format!("{}\nZZ", square(50, 10))))));
    let (doc, notes, read) = crate::layered_ai(&private(&art), pdf_part(10.0, 86.0), vec![], false, false, 1.0).unwrap();
    assert!(read, "{notes:?}");
    assert_eq!(names(&doc), ["Live", "Hidden"]);
    assert!(notes.iter().any(|n| n.contains("left out of them")), "{notes:?}");
}

#[test]
fn unread_object_without_page_art_falls_back() {
    let art = native(&(layer("Live", true, &square(10, 10)) + &layer("Mixed", true, &os1_group(&format!("{}\nZZ", square(50, 10))))));
    let (doc, notes, read) = crate::layered_ai(&private(&art), pdf_part(10.0, 86.0), vec![], false, false, 1.0).unwrap();
    assert!(!read, "{notes:?}");
    assert_eq!(names(&doc), ["Layer 1"]);
    assert!(notes.iter().any(|n| n.contains("page art wasn't found")), "{notes:?}");
}

#[test]
fn unclosed_unread_group_falls_back() {
    let art = native(&(layer("Live", true, &square(10, 10)) + &layer("Mixed", true, &format!("u\n{}\nZZ", square(50, 10)))));
    let (doc, notes, read) = crate::layered_ai(&private(&art), pdf_two_squares(), vec![], false, false, 1.0).unwrap();
    assert!(!read, "{notes:?}");
    assert_eq!(names(&doc), ["Layer 1"]);
    assert!(notes.iter().any(|n| n.contains("closes something it didn't open")), "{notes:?}");
}

#[test]
fn eps_unread_group_uses_printed_page_art() {
    let art = native(&(layer("Live", true, &square(10, 10)) + &layer("Mixed", true, &os1_group(&format!("{}\nZZ", square(50, 10))))));
    let page = format!(
        "{}\n1 0 0 0 setcmykcolor 50 10 moveto 52 10 lineto 52 14 lineto 50 14 lineto closepath fill\n0 1 0 0 setcmykcolor 52 10 moveto 54 10 lineto 54 14 lineto 52 14 lineto closepath fill",
        page_square(10, 10)
    );
    let result = import(&eps(&page, &art)).unwrap();
    assert_eq!(names(&result.document), ["Live", "Mixed"], "{:?}", result.warnings);
    replacement_has_two_halves(&result.document);
    assert!(result.warnings.iter().any(|n| n.contains("`ZZ` (1)")), "{:?}", result.warnings);
}

/// An unread object whose page art is an image mask in a spot ink takes that art colorized by the
/// ink, and the ink's swatch comes with it: the layers have no swatch of it of their own, or only
/// the default one of its name, whose place it takes.
#[test]
fn eps_unread_object_takes_a_page_image_mask_with_its_ink() {
    let art = native(&(layer("Live", true, &square(10, 10)) + &layer("Mixed", true, &os1_group(&format!("{}\nZZ", square(50, 10))))));
    for name in ["Spot Red", "Red"] {
        let page = format!(
            "{}\n[/Separation ({name}) /DeviceCMYK {{0 exch dup 0}}] setcolorspace 1 setcolor true setoverprint\n\
             gsave 50 10 translate 4 4 scale 4 4 true [4 0 0 4 0 0] <f0f0f0f0> imagemask grestore",
            page_square(10, 10)
        );
        let result = import(&eps(&page, &art)).unwrap();
        assert_eq!(names(&result.document), ["Live", "Mixed"], "{name}: {:?}", result.warnings);
        let mut found = vec![];
        result.document.walk(|n| {
            if matches!(n.kind, NodeKind::Image(_)) {
                found.push((n.extras().colorize.as_deref().cloned(), n.extras().colorize_overprint));
            }
        });
        let ink = |p: &Option<vectorcraft_color::Paint>| matches!(p, Some(vectorcraft_color::Paint::Solid { swatch: Some(s), .. }) if s == name);
        assert!(matches!(found.as_slice(), [(p, true)] if ink(p)), "{name}: {found:?}");
        let swatches: Vec<bool> = result.document.swatches_iter().filter(|s| s.name == name).map(|s| s.spot).collect();
        assert_eq!(swatches, [true], "{name}: the ink's swatch comes with the page art");
    }
}

/// The page art an unread object takes when it is an image mask in a spot ink at a tint prints as
/// that ink: on separations its stencil lands on the ink's plate at the tint and on none of the
/// process plates of the ink's alternate, and, overprinting, it leaves the process ink of the live
/// art below on that ink's plate; knocking out, it clears it.
#[test]
fn eps_unread_object_s_page_image_mask_separates_onto_its_ink_at_its_tint() {
    let tint = 0.6;
    // Live process cyan from (40, 0) to (70, 30), under the unread object at (50, 10).
    let under = "1 0 0 0 k\n40 0 m\n70 0 L\n70 30 L\n40 30 L\nf";
    let art = native(&(layer("Live", true, under) + &layer("Mixed", true, &os1_group(&format!("{}\nZZ", square(50, 10))))));
    // A 4 × 4 mask over the unread object's 4 points: its set bits, the left half, paint.
    let plates = |overprint: bool| {
        let page = format!(
            "1 0 0 0 setcmykcolor 40 0 moveto 70 0 lineto 70 30 lineto 40 30 lineto closepath fill\n\
             [/Separation (Spot Red) /DeviceCMYK {{0 exch dup 0}}] setcolorspace {tint} setcolor {overprint} setoverprint\n\
             gsave 50 10 translate 4 4 scale 4 4 true [4 0 0 4 0 0] <c0c0c0c0> imagemask grestore"
        );
        let doc = import(&eps(&page, &art)).unwrap().document;
        assert_eq!(names(&doc), ["Live", "Mixed"]);
        // One image, the mask, in the layer of the object it fills in for.
        let images = |layer: &Node| {
            let mut found = vec![];
            layer.walk(&mut |n: &Node| {
                if matches!(n.kind, NodeKind::Image(_)) {
                    found.extend(n.visual_bounds());
                }
            });
            found
        };
        let (live, mixed) = (images(&doc.layers[0]), images(&doc.layers[1]));
        let [mask] = mixed.as_slice() else { panic!("one image in Mixed: {mixed:?}") };
        assert!(live.is_empty(), "no image in Live: {live:?}");
        let mask = *mask;
        let settings: vectorcraft_pdf::PrintSettings = serde_json::from_value(serde_json::json!({"output": {"mode": "separations"}})).unwrap();
        [false, true].map(|postscript| {
            let plan =
                vectorcraft_pdf::plan(&doc, &vectorcraft_pdf::PrintOptions { settings: settings.clone(), postscript, ..Default::default() }).unwrap();
            // Ink `ink`'s plate over the mask, 4 px a point: the gray at a pixel well inside its
            // painted (left) half and one well inside its clear (right) half.
            let plate = |ink: &str| {
                let i = plan.sheets.iter().find(|s| s.ink.as_ref().is_some_and(|p| p.name == ink)).and_then(|s| s.plate).expect(ink);
                let img = vectorcraft_testkit::raster::render_region(&plan.plates[i], mask, 4.0);
                (img.over_white(img.width / 4, img.height / 2)[0], img.over_white(3 * img.width / 4, img.height / 2)[0])
            };
            (postscript, plate("Spot Red"), plate("Cyan"), [plate("Magenta"), plate("Yellow")])
        })
    };
    let paper = 250;
    let at_tint = |gray: u8| (f32::from(gray) - 255.0 * (1.0 - tint)).abs() < 20.0;
    for overprint in [true, false] {
        for (postscript, red, cyan, alternate) in plates(overprint) {
            let case = format!("overprint {overprint}, postscript {postscript}: Spot Red {red:?}, Cyan {cyan:?}, Magenta and Yellow {alternate:?}");
            assert!(at_tint(red.0) && red.1 >= paper, "the stencil on the spot plate at the tint, paper beside it; {case}");
            assert!(cyan.1 < 10, "the cyan beside the stencil prints; {case}");
            // The spot's alternate is magenta and yellow: the stencil prints on neither plate.
            for (painted, clear) in alternate {
                assert!(painted >= paper && clear >= paper, "no stencil on the process plates; {case}");
            }
            if overprint {
                assert!(cyan.0 < 10, "the cyan under the stencil prints; {case}");
            } else {
                assert!(cyan.0 >= paper, "the stencil knocks the cyan out; {case}");
            }
        }
    }
}

/// The PDF part `d` as read in points from pages of `k` points a unit (their `UserUnit`): its
/// pages and art `k` times as large.
fn in_points(mut d: Document, k: f64) -> Document {
    for layer in &mut d.layers {
        std::sync::Arc::make_mut(layer).transform(craft_geom::Affine::scale(k), true);
    }
    for a in &mut d.artboards {
        a.rect = a.rect.scale_from_origin(k);
    }
    d
}

/// A 1-bit gray image of `w` × `h` pixels in the format's operators, its samples `rows` (binary,
/// rows padded to whole bytes, a set bit white), placed by the matrix `m`.
fn raster_1bit(m: &str, (w, h): (u32, u32), rows: &str) -> String {
    format!(
        "%AI5_File:\n%AI5_BeginRaster\n() 1 XG\n/DeviceGray XN\n[ {m} ] {w} {h} 0 Xh\n\
         [ {m} ] 0 0 {w} {h} {w} {h} 1 1 0 0 1 0 4 4 0 0\n%%BeginData: {}\rXI\n{rows}%%EndData\r\nXH\r\n%AI5_EndRaster\r\nN",
        rows.len()
    )
}

/// #1479: an image past 2^25 pixels keeps the layers, at full size; a 1-bit one is a 1-bit PNG of
/// its rows.
#[test]
fn an_ai_file_with_an_image_past_2_25_pixels_keeps_its_layers() {
    // 6,000 × 6,000 pixels, each row black and white in turn ('U' is 01010101).
    let image = raster_1bit("0.0005 0 0 0.0005 50 14", (6000, 6000), &"U".repeat(750 * 6000));
    let art = native(&(layer("Live", true, &square(10, 10)) + &layer("Texture", true, &image)));
    let (d, warnings, read) = crate::layered_ai(&private(&art), pdf_part(10.0, 86.0), vec![], false, true, 1.0).unwrap();
    assert!(read, "{warnings:?}");
    assert_eq!(names(&d), ["Live", "Texture"]);
    assert_eq!(kinds(&d.layers[0]), ["path"]);
    let [image] = d.layers[1].children().unwrap().as_slice() else { panic!("{:?}", d.layers[1]) };
    let NodeKind::Image(im) = &image.kind else { panic!("{image:?}") };
    assert_eq!((im.width, im.height), (6000, 6000));
    let png = &d.images[&im.key].bytes;
    // Bit depth 1, colour type 0 (gray).
    assert_eq!(png.get(24..26), Some([1, 0].as_slice()));
    let gray = craft_image_codecs::decode(png)
        .map(|__cimg| {
            let (__w, __h) = __cimg.dimensions();
            match (__cimg.layout(), __cimg.sample_type()) {
                (craft_image_codecs::ChannelLayout::Gray, craft_image_codecs::SampleType::U8) => {
                    image::DynamicImage::ImageLuma8(image::GrayImage::from_raw(__w, __h, __cimg.into_data()).unwrap())
                }
                (craft_image_codecs::ChannelLayout::GrayA, craft_image_codecs::SampleType::U8) => {
                    image::DynamicImage::ImageLumaA8(image::GrayAlphaImage::from_raw(__w, __h, __cimg.into_data()).unwrap())
                }
                (craft_image_codecs::ChannelLayout::Rgb, craft_image_codecs::SampleType::U8) => {
                    image::DynamicImage::ImageRgb8(image::RgbImage::from_raw(__w, __h, __cimg.into_data()).unwrap())
                }
                _ => image::DynamicImage::ImageRgba8(image::RgbaImage::from_raw(__w, __h, __cimg.to_rgba8()).unwrap()),
            }
        })
        .unwrap()
        .to_luma8();
    assert_eq!((gray.get_pixel(0, 0)[0], gray.get_pixel(1, 0)[0], gray.get_pixel(5999, 5999)[0]), (0, 255, 255));
    assert!(warnings.iter().all(|w| !w.contains("image")), "{warnings:?}");
}

/// An image past the target size is averaged down by the smallest whole step that fits, a 1-bit
/// one into gray coverage, the blocks at its edges over the pixels they have; it covers the box
/// the full size would.
#[test]
fn an_ai_image_past_the_target_size_is_reduced_and_keeps_the_layers() {
    // 17 × 13 pixels: rows black, and in turn (the first one) white but for columns 0, 8 and 16.
    let rows: String = (0..13).map(|y| if y % 2 == 0 { "\u{7f}\u{7f}\0" } else { "\0\0\0" }).collect();
    let image = raster_1bit("1 0 0 1 50 14", (17, 13), &rows);
    let art = native(&(layer("Live", true, &square(10, 10)) + &layer("Texture", true, &image)));
    let (d, warnings, read) = crate::import::ai::with_image_limits(20, 1 << 31, 512 << 20, || {
        crate::layered_ai(&private(&art), pdf_part(10.0, 86.0), vec![], false, true, 1.0).unwrap()
    });
    assert!(read, "{warnings:?}");
    assert_eq!(names(&d), ["Live", "Texture"]);
    assert!(warnings.contains(&"an embedded image of 17 × 13 pixels was reduced to 5 × 4 pixels to keep the layers".to_string()), "{warnings:?}");
    let [image] = d.layers[1].children().unwrap().as_slice() else { panic!("{:?}", d.layers[1]) };
    let NodeKind::Image(im) = &image.kind else { panic!("{image:?}") };
    assert_eq!((im.width, im.height), (5, 4));
    let full = im.xf.transform_rect_bbox(craft_geom::Rect::new(0.0, 0.0, 5.0, 4.0));
    assert!(
        (full.x0 - 50.0).abs() < 1e-9 && (full.x1 - 67.0).abs() < 1e-9 && (full.y0 - 86.0).abs() < 1e-9 && (full.y1 - 99.0).abs() < 1e-9,
        "{full:?}"
    );
    let gray = craft_image_codecs::decode(&d.images[&im.key].bytes)
        .map(|__cimg| {
            let (__w, __h) = __cimg.dimensions();
            match (__cimg.layout(), __cimg.sample_type()) {
                (craft_image_codecs::ChannelLayout::Gray, craft_image_codecs::SampleType::U8) => {
                    image::DynamicImage::ImageLuma8(image::GrayImage::from_raw(__w, __h, __cimg.into_data()).unwrap())
                }
                (craft_image_codecs::ChannelLayout::GrayA, craft_image_codecs::SampleType::U8) => {
                    image::DynamicImage::ImageLumaA8(image::GrayAlphaImage::from_raw(__w, __h, __cimg.into_data()).unwrap())
                }
                (craft_image_codecs::ChannelLayout::Rgb, craft_image_codecs::SampleType::U8) => {
                    image::DynamicImage::ImageRgb8(image::RgbImage::from_raw(__w, __h, __cimg.into_data()).unwrap())
                }
                _ => image::DynamicImage::ImageRgba8(image::RgbaImage::from_raw(__w, __h, __cimg.to_rgba8()).unwrap()),
            }
        })
        .unwrap()
        .to_luma8();
    // Steps of 4: blocks of rows 0–11 are half white rows, the last block row 12 alone; blocks of
    // columns 0–3 and 8–11 have 3 white columns of 4, and the last block column 16 alone.
    let rows: Vec<Vec<u8>> = (0..4).map(|y| (0..5).map(|x| gray.get_pixel(x, y)[0]).collect()).collect();
    assert_eq!(rows, [vec![96, 128, 96, 128, 0], vec![96, 128, 96, 128, 0], vec![96, 128, 96, 128, 0], vec![191, 255, 191, 255, 0]]);
}

/// An image past the hard limits is a box that the page's art inside it replaces, and the
/// layers stay; without page art (the editing data alone), it is left out with a note.
#[test]
fn an_ai_image_past_the_hard_limits_comes_in_as_the_pages_art() {
    let image = raster_1bit("1 0 0 1 50 14", (4, 4), &"\0".repeat(4));
    let art = native(&(layer("Live", true, &square(10, 10)) + &layer("Texture", true, &image)));
    let (d, notes, read) = crate::import::ai::with_image_limits(20, 15, 512 << 20, || {
        crate::layered_ai(&private(&art), pdf_two_squares(), vec![], false, false, 1.0).unwrap()
    });
    assert!(read, "{notes:?}");
    assert_eq!(names(&d), ["Live", "Texture"]);
    assert_eq!(kinds(&d.layers[1]), ["group[1]"]);
    replacement_is_cyan(&d, 1, 0);
    assert!(notes.iter().any(|n| n.contains("very large images") && n.contains("they came in as the page's art")), "{notes:?}");
    // Past the bytes the samples may take, too.
    let (_, notes, read) = crate::import::ai::with_image_limits(20, 1 << 31, 1, || {
        crate::layered_ai(&private(&art), pdf_two_squares(), vec![], false, false, 1.0).unwrap()
    });
    assert!(read && notes.iter().any(|n| n.contains("very large images")), "{notes:?}");
    let (d, notes) = crate::import::ai::with_image_limits(20, 15, 512 << 20, || crate::ai_alone(&private(&art))).unwrap();
    assert_eq!(names(&d), ["Live", "Texture"]);
    assert!(d.layers[1].children().unwrap().is_empty());
    assert!(notes.iter().any(|n| n == "an image too large to read from the editing data was left out"), "{notes:?}");
}

/// A `.ai` whose layers hold a placed PDF and no text object: its PDF part draws the placed file,
/// type and all, where the layers show the file's preview. That type is the placed file's and needs
/// no text object, so the file comes in from its layers, the placed file where its matrix takes the
/// canvas point of art space's origin or at the corner of its box (see
/// `a_placed_file_at_its_boxs_corner_matches_the_page`). Type outside the placed file still needs
/// one, and without it the file comes in as its PDF part.
#[test]
fn type_of_the_page_inside_a_placed_file_needs_no_text_object() {
    // A file placed on (30, 30)–(70, 70) whose preview is 2 × 2 pixels of half-transparent black,
    // as in `a_placed_file_at_its_boxs_corner_matches_the_page`; with the template box, the canvas
    // point of art space's origin puts it off the page, and the box's corner on it.
    let place = format!(
        "%AI5_BeginPlace\n%%FileType: 1\n[1 0 0 -1 -7970 8070] 8000 8000 8040 8040 4 4 0\n(/files/pages.pdf)`\n\
         %AI26_BeginPlacedObjectPreview\n2 2 8 32 17 {}\n%AI26_EndPlacedObjectPreview\n~\n%AI5_EndPlace\n",
        "\x7f\0\0\0".repeat(4)
    );
    let at_origin = native(&layer("Pages", true, &place));
    let at_corner = at_origin.replace("%AI5_NumLayers", "%AI3_TemplateBox: 100 50 100 50\n%AI5_NumLayers");
    // The PDF part: the placed file's page in 50% grey, and type at (`x`, 55).
    let pdf = |x: f64| {
        let mut d = Document::new(100.0, 100.0);
        let grey = vectorcraft_doc::FillLayer::new(vectorcraft_color::Paint::solid(vectorcraft_color::Color::gray(0.5)));
        let rect = craft_geom::shapes::rectangle(craft_geom::Rect::new(30.0, 30.0, 70.0, 70.0));
        let page = Node::path(
            d.alloc_id(),
            rect,
            vectorcraft_doc::Appearance { items: vec![vectorcraft_doc::AppearanceItem::Fill(grey)], ..Default::default() },
        );
        let style = vectorcraft_doc::CharStyle { size: 14.0, ..Default::default() };
        let text = vectorcraft_doc::TextObject::point(craft_geom::Point::new(x, 55.0), "Hi", style);
        let text = Node::new(d.alloc_id(), NodeKind::Text(Box::new(text)));
        let layer = d.layers[0].id;
        d.insert(Some(layer), 0, page).unwrap();
        d.insert(Some(layer), 1, text).unwrap();
        d
    };
    for data in [&at_origin, &at_corner] {
        let (d, warnings, read) = crate::layered_ai(&private(data), pdf(38.0), vec![], false, false, 1.0).unwrap();
        assert!(read, "{warnings:?}");
        assert_eq!(names(&d), ["Pages"]);
        let mut links = vec![];
        d.visit_images(|_, im| links.extend(im.link.as_ref().map(|l| l.path.clone())));
        assert_eq!(links, ["/files/pages.pdf"], "{warnings:?}");
        assert!(warnings.iter().all(|w| !w.contains("no text object")), "the type is the placed file's, not left out: {warnings:?}");
        // Type beside the placed file is a text object's, which the layers don't have.
        let (_, warnings, read) = crate::layered_ai(&private(data), pdf(5.0), vec![], false, false, 1.0).unwrap();
        assert!(!read, "{warnings:?}");
        assert!(warnings.iter().any(|w| w.contains("its layers have no text objects")), "{warnings:?}");
    }
    // With a text object the text document makes beside it, the placed file's type is still its
    // own, not type left out.
    // The template box's centre (100, 50) is the canvas centre: the anchor is at (5, 10) in the art.
    let doc = text_document(&[("Note\r", 0, (8096.5, 8231.5), (0.0, 0.0), 0.0)]);
    let both = native_with_text(&layer("Pages", true, &format!("{place}{}", text_object(0))), &doc)
        .replace("%AI3_TemplateBox: 50 50 50 50", "%AI3_TemplateBox: 100 50 100 50");
    let mut page = pdf(38.0);
    let style = vectorcraft_doc::CharStyle { size: 14.0, ..Default::default() };
    let note =
        Node::new(page.alloc_id(), NodeKind::Text(Box::new(vectorcraft_doc::TextObject::point(craft_geom::Point::new(5.0, 90.0), "Note", style))));
    let layer_id = page.layers[0].id;
    page.insert(Some(layer_id), 2, note).unwrap();
    let (d, warnings, read) = crate::layered_ai(&private(&both), page, vec![], false, false, 1.0).unwrap();
    assert!(read, "{warnings:?}");
    assert_eq!(text_of(&d.layers[0]).iter().map(|t| t.plain_text()).collect::<Vec<_>>(), ["Note"], "{warnings:?}");
    assert!(!warnings.iter().any(|w| w.contains("left out")), "{warnings:?}");
}

const LIGHT_BLUE: [u8; 3] = [128, 128, 255];

/// Editing data whose layer `Photo` has a linked picture on (30, 30)–(70, 70), and `more` after it. Its
/// preview is 2 × 2 pixels of half-transparent blue.
fn linked_picture(more: &str) -> String {
    let row = "\x7f\0\0\x7f".repeat(2);
    let place = format!(
        "%AI5_BeginPlace\n%%FileType: 1\n[1 0 0 -1 -7970 8070] 8000 8000 8040 8040 4 4 0\n(/files/photo.png)`\n\
         %AI26_BeginPlacedObjectPreview\n2 2 8 32 17 {row}{row}\n%AI26_EndPlacedObjectPreview\n~\n%AI5_EndPlace\n"
    );
    native(&layer("Photo", true, &format!("{place}{more}")))
}

/// A page of 100 × 100 with a picture of 20 × 20 pixels, `left` on its left and light blue (the
/// look of [`linked_picture`]'s preview) on its right, on the square of 40 points at each of `at`; with `mask`, its left half is clear under a soft mask
/// of 10 × 10 pixels.
fn page_with_pictures(left: [u8; 3], at: &[(f64, f64)], mask: bool) -> Document {
    use vectorcraft_doc::{ImageBlob, ImageObject, OpacityMask};
    let mut d = Document::new(100.0, 100.0);
    let mut picture = |side: u32, color: &dyn Fn(u32) -> [u8; 3]| {
        let mut png = vec![];
        image::RgbImage::from_fn(side, side, |x, _| image::Rgb(color(x)))
            .write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png)
            .unwrap();
        let blob = ImageBlob::new("image/png", png);
        let key = blob.content_key();
        d.images.insert(key.clone(), blob);
        move |(x, y): (f64, f64)| {
            let xf = craft_geom::Affine::translate((x, y)) * craft_geom::Affine::scale(40.0 / f64::from(side));
            NodeKind::Image(Box::new(ImageObject {
                key: key.clone(),
                width: side,
                height: side,
                xf,
                link: None,
                placement: Default::default(),
                pixels: None,
            }))
        }
    };
    let photo = picture(20, &|x| if x < 10 { left } else { LIGHT_BLUE });
    let alpha = picture(10, &|x| [if x < 5 { 0 } else { 255 }; 3]);
    let layer = d.layers[0].id;
    for (i, at) in at.iter().enumerate() {
        let mut n = Node::new(d.alloc_id(), photo(*at));
        if mask {
            n.extras_mut().mask = Some(Box::new(OpacityMask::new(Node::new(d.alloc_id(), alpha(*at)), true)));
        }
        d.insert(Some(layer), i, n).unwrap();
    }
    d
}

/// The soft mask of the pictures of `page` ([`page_with_pictures`]) lets all of them show:
/// white, `side` pixels a side.
fn show_all(page: &mut Document, side: u32) {
    let mut white = vec![];
    image::GrayImage::from_pixel(side, side, image::Luma([255])).write_to(&mut std::io::Cursor::new(&mut white), image::ImageFormat::Png).unwrap();
    let mut alpha = None;
    page.walk(|n| {
        if let Some(NodeKind::Image(im)) = n.extras().mask.as_deref().map(|m| &m.art.kind) {
            alpha = Some(im.key.clone())
        }
    });
    if let Some(alpha) = alpha {
        page.images.insert(alpha, vectorcraft_doc::ImageBlob::new("image/png", white));
    }
}

/// The images of `d`: the path each is linked to, its width in pixels and its bounds.
fn pictures(d: &Document) -> Vec<(Option<String>, u32, craft_geom::Rect)> {
    let mut found = vec![];
    d.visit_images(|n, im| found.push((im.link.as_ref().map(|l| l.path.clone()), im.width, n.visual_bounds().unwrap())));
    found
}

/// A linked picture whose file isn't there shows the picture its page has at its place, and stays
/// linked: it came in as its low-resolution preview, or, when that differed enough from the page,
/// as the page's art without its link.
#[test]
fn a_missing_linked_picture_shows_the_pages_copy_and_stays_linked() {
    let place = craft_geom::Rect::new(30.0, 30.0, 70.0, 70.0);
    // With the template box, the picture is at its box's corner, the other place its data gives.
    let at_origin = linked_picture("");
    let at_corner = at_origin.replace("%AI5_NumLayers", "%AI3_TemplateBox: 100 50 100 50\n%AI5_NumLayers");
    for data in [&at_origin, &at_corner] {
        for mask in [false, true] {
            let page = page_with_pictures([255, 0, 0], &[(30.0, 30.0)], mask);
            let (d, warnings, read) = crate::layered_ai(&private(data), page, vec![], false, false, 1.0).unwrap();
            assert!(read, "{warnings:?}");
            let found = pictures(&d);
            let [(Some(path), 20, bounds)] = &found[..] else { panic!("the page's pixels, linked: {found:?} {warnings:?}") };
            assert_eq!(path, "/files/photo.png");
            assert!((bounds.origin() - place.origin()).hypot() < 1e-6 && (bounds.width() - 40.0).abs() < 1e-6, "{bounds:?}");
            assert!(warnings.iter().any(|w| w == crate::LINKED_PAGE_PICTURES), "{warnings:?}");
            assert!(!warnings.iter().any(|w| w == crate::LINKED_PREVIEWS), "{warnings:?}");
            let mut shown = vec![];
            d.visit_images(|_, im| shown.push(d.images[&im.key].clone()));
            assert!(shown[0].is_proxy(), "its file is still missing");
            let px = image::load_from_memory(&shown[0].bytes).unwrap().to_rgba8();
            assert_eq!(px.get_pixel(15, 10).0, [128, 128, 255, 255]);
            assert_eq!(px.get_pixel(5, 10).0[3], if mask { 0 } else { 255 }, "the page's soft mask is its alpha");
        }
    }
}

/// A linked picture keeps its preview when it isn't clear which picture of the page is its own:
/// none is at its place, several are, or the layers have another image there.
#[test]
fn a_missing_linked_picture_keeps_its_preview_without_one_picture_of_its_own_on_the_page() {
    let raster = "%AI5_File:\n%AI5_BeginRaster\n() 1 XG\n/DeviceRGB XN\n[ 20 0 0 40 30 70 ] 2 1 0 Xh\n\
         [ 20 0 0 40 30 70 ] 0 0 2 1 2 1 8 3 0 0 0 0 4 4 0 0\n%%BeginData: 12\nXI\n8080ff8080ff\n%%EndData\nXH\n%AI5_EndRaster\nN\n";
    for (data, at) in
        [(linked_picture(""), &[(30.5, 30.0)][..]), (linked_picture(""), &[(30.0, 30.0), (30.0, 30.0)]), (linked_picture(raster), &[(30.0, 30.0)])]
    {
        let (d, warnings, read) = crate::layered_ai(&private(&data), page_with_pictures(LIGHT_BLUE, at, false), vec![], false, false, 1.0).unwrap();
        assert!(read, "{warnings:?}");
        let found = pictures(&d);
        assert!(found.iter().any(|(link, w, _)| link.is_some() && *w == 2), "{at:?}: {found:?} {warnings:?}");
        assert!(warnings.iter().any(|w| w == crate::LINKED_PREVIEWS) && !warnings.iter().any(|w| w == crate::LINKED_PAGE_PICTURES), "{warnings:?}");
    }
}

/// A page's JPEG in ink amounts isn't taken for a linked picture, also when its inks can't be read:
/// its header alone says so, and nothing of it is decoded.
#[test]
fn a_missing_linked_picture_takes_no_page_picture_in_inks() {
    // The headers of a 20 × 20 JPEG of three or four components, its scan's too, without pixels.
    let jpeg = |parts: u8| {
        let mut bytes = vec![0xFF, 0xD8, 0xFF, 0xC0, 0, 8 + 3 * parts, 8, 0, 20, 0, 20, parts];
        bytes.extend((1..=parts).flat_map(|id| [id, 0x11, 0]));
        bytes.extend([0xFF, 0xDA, 0, 6 + 2 * parts, parts]);
        bytes.extend((1..=parts).flat_map(|id| [id, 0]));
        bytes.extend([0, 63, 0, 0xFF, 0xD9]);
        let blob = vectorcraft_doc::ImageBlob::new("image/jpeg", bytes);
        assert!(blob.is_cmyk() == (parts == 4) && blob.cmyk().is_none());
        blob
    };
    for (parts, taken) in [(3, true), (4, false)] {
        let mut page = page_with_pictures(LIGHT_BLUE, &[(30.0, 30.0)], false);
        let mut photo = None;
        page.visit_images(|_, im| photo = photo.take().or_else(|| (im.width == 20).then(|| im.key.clone())));
        page.images.insert(photo.unwrap(), jpeg(parts));
        let (_, warnings, _) = crate::layered_ai(&private(&linked_picture("")), page, vec![], false, false, 1.0).unwrap();
        assert_eq!(warnings.iter().any(|w| w == crate::LINKED_PAGE_PICTURES), taken, "{parts}: {warnings:?}");
    }
}

/// Each image of a linked file is matched with the page on its own: one without a picture of its own
/// there keeps the preview, and doesn't take the picture, or the soft mask, of another.
#[test]
fn a_missing_linked_picture_takes_no_page_picture_of_another_place() {
    // The second one is off the page.
    let one = linked_picture("");
    let start = one.find("%AI5_BeginPlace").unwrap();
    let end = one.find("%AI5_EndPlace\n").unwrap() + "%AI5_EndPlace\n".len();
    let data = linked_picture(&one[start..end].replace("-7970 8070", "-7770 8070"));
    let page = page_with_pictures([255, 0, 0], &[(30.0, 30.0)], true);
    let (d, warnings, read) = crate::layered_ai(&private(&data), page, vec![], false, false, 1.0).unwrap();
    assert!(read, "{warnings:?}");
    let mut found = pictures(&d);
    found.sort_by(|a, b| a.2.x0.total_cmp(&b.2.x0));
    let [(Some(_), 20, _), (Some(_), 2, _)] = &found[..] else { panic!("{found:?} {warnings:?}") };
    for note in [crate::LINKED_PAGE_PICTURES, crate::LINKED_PREVIEWS] {
        assert!(warnings.iter().any(|w| w == note), "{warnings:?}");
    }
}

/// A linked picture under an opacity mask of the layers doesn't take a page's picture with a soft
/// mask, or with transparent pixels of its own, which may be the same one: it would cover the
/// picture twice.
#[test]
fn a_masked_linked_picture_takes_no_page_picture_with_a_mask() {
    let mask = "%_/ArtDictionary :\n%_/Mask :\n%_X=\n%_1 g\n%_30 30 m\n%_30 70 L\n%_70 70 L\n%_70 30 L\n%_f\n%_X+\n%_(Art) ,\n\
         %_1 /Bool (Clipping) ,\n%_; (AI9_Mask) ,\n%_;\n";
    // `alpha`: the picture's own pixels let what is under them show through, a little.
    for (mask, page_mask, alpha, taken) in
        [(mask, true, 255, false), (mask, false, 255, true), ("", true, 255, true), (mask, false, 250, false), ("", false, 250, true)]
    {
        let mut page = page_with_pictures(LIGHT_BLUE, &[(30.0, 30.0)], page_mask);
        let mut photo = None;
        page.visit_images(|n, im| photo = photo.take().or_else(|| (im.width == 20 && !n.is_layer()).then(|| im.key.clone())));
        let [r, g, b] = LIGHT_BLUE;
        let mut png = vec![];
        image::RgbaImage::from_pixel(20, 20, image::Rgba([r, g, b, alpha]))
            .write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png)
            .unwrap();
        page.images.insert(photo.unwrap(), vectorcraft_doc::ImageBlob::new("image/png", png));
        // The page's soft mask lets the whole picture show, as the layers' mask does.
        show_all(&mut page, 10);
        let (d, warnings, read) = crate::layered_ai(&private(&linked_picture(mask)), page, vec![], false, false, 1.0).unwrap();
        assert!(read, "{warnings:?}");
        let mut masked = false;
        d.visit_images(|n, im| masked |= im.link.is_some() && n.extras().mask.is_some());
        assert!(masked != mask.is_empty() || !taken, "{warnings:?}");
        assert_eq!(warnings.iter().any(|w| w == crate::LINKED_PAGE_PICTURES), taken, "{warnings:?}");
    }
}

/// A linked picture no mask covers doesn't take a page's picture that is in a masked group, whose
/// pixels alone don't look as the page does. One under a mask of the layers does.
#[test]
fn a_linked_picture_takes_no_page_picture_out_of_a_masked_group() {
    let mask = "%_/ArtDictionary :\n%_/Mask :\n%_X=\n%_1 g\n%_30 30 m\n%_30 70 L\n%_70 70 L\n%_70 30 L\n%_f\n%_X+\n%_(Art) ,\n\
         %_1 /Bool (Clipping) ,\n%_; (AI9_Mask) ,\n%_;\n";
    for (layers_mask, group_mask, taken) in [("", true, false), ("", false, true), (mask, true, true)] {
        let mut page = page_with_pictures(LIGHT_BLUE, &[(30.0, 30.0)], group_mask);
        let id = page.alloc_id();
        let mut art = std::mem::take(Arc::make_mut(&mut page.layers[0]).children_mut().unwrap());
        // The picture's mask covers a group of it instead, and lets all of it show.
        let mask = Arc::make_mut(&mut art[0]).extras_mut().mask.take();
        if let Some(NodeKind::Image(im)) = mask.as_deref().map(|m| &m.art.kind) {
            let mut white = vec![];
            image::GrayImage::from_pixel(10, 10, image::Luma([255]))
                .write_to(&mut std::io::Cursor::new(&mut white), image::ImageFormat::Png)
                .unwrap();
            page.images.insert(im.key.clone(), vectorcraft_doc::ImageBlob::new("image/png", white));
        }
        let mut group = Node::new(id, NodeKind::Group { children: art, clip: false });
        if mask.is_some() {
            group.extras_mut().mask = mask;
        }
        Arc::make_mut(&mut page.layers[0]).children_mut().unwrap().push(Arc::new(group));
        let (d, warnings, read) = crate::layered_ai(&private(&linked_picture(layers_mask)), page, vec![], false, false, 1.0).unwrap();
        assert!(read, "{warnings:?}");
        assert_eq!(warnings.iter().any(|w| w == crate::LINKED_PAGE_PICTURES), taken, "{layers_mask:?} {group_mask}: {warnings:?}");
        assert_eq!(pictures(&d)[0].1, if taken { 20 } else { 2 }, "{warnings:?}");
    }
}

/// The soft mask of a page's picture is the lightness and the alpha of its image: white pixels
/// whose alpha is the mask hide what they are clear over. A mask that has a mask or an opacity of
/// its own isn't the pixels of its image alone, so the linked picture keeps its preview.
#[test]
fn a_page_pictures_mask_is_read_with_its_alpha() {
    let own_mask = |page: &Document| {
        let mut art = None;
        page.walk(|n| {
            let extras = n.extras();
            if let (None, Some(mask)) = (&art, extras.mask.as_deref()) {
                art = Some((*mask.art).clone());
            }
        });
        art.map(|art| Box::new(vectorcraft_doc::OpacityMask::new(art, true)))
    };
    for (nested, opacity, taken) in [(false, 1.0, true), (true, 1.0, false), (false, 0.9, false)] {
        let mut page = page_with_pictures(LIGHT_BLUE, &[(30.0, 30.0)], true);
        let mut white = vec![];
        image::RgbaImage::from_fn(10, 10, |x, _| image::Rgba([255, 255, 255, if taken && x < 5 { 0 } else { 255 }]))
            .write_to(&mut std::io::Cursor::new(&mut white), image::ImageFormat::Png)
            .unwrap();
        let own = own_mask(&page).unwrap();
        let NodeKind::Image(alpha) = &own.art.kind else { panic!("a mask that is an image") };
        page.images.insert(alpha.key.clone(), vectorcraft_doc::ImageBlob::new("image/png", white));
        let mut mask = own.clone();
        let art = Arc::make_mut(&mut mask.art);
        art.opacity = opacity;
        if nested {
            art.extras_mut().mask = Some(own.clone());
        }
        let layer = Arc::make_mut(&mut page.layers[0]);
        Arc::make_mut(layer.children_mut().unwrap().first_mut().unwrap()).extras_mut().mask = Some(mask);
        let (d, warnings, read) = crate::layered_ai(&private(&linked_picture("")), page, vec![], false, false, 1.0).unwrap();
        assert!(read, "{warnings:?}");
        assert_eq!(warnings.iter().any(|w| w == crate::LINKED_PAGE_PICTURES), taken, "{nested} {opacity}: {warnings:?}");
        let mut sides = vec![];
        d.visit_images(|_, im| {
            if im.link.is_some() && im.width == 20 {
                let px = image::load_from_memory(&d.images[&im.key].bytes).unwrap().into_rgba8();
                sides.push([px.get_pixel(1, 10).0[3], px.get_pixel(18, 10).0[3]]);
            }
        });
        assert_eq!(sides, if taken { vec![[0, 255]] } else { vec![] }, "{warnings:?}");
    }
}

/// Two files whose places on the page show the same picture under the same mask share its pixels,
/// which are made once; past the most pixels decoded for a page the others keep their previews.
#[test]
fn page_pictures_are_made_once_and_stop_at_a_limit() {
    use super::native::PICTURE_PIXELS;
    let one = linked_picture("");
    let start = one.find("%AI5_BeginPlace").unwrap();
    let end = one.find("%AI5_EndPlace\n").unwrap() + "%AI5_EndPlace\n".len();
    let (first, second) = ("-7995 8095", "-7945 8045");
    let other = one[start..end].replace("-7970 8070", second).replace("photo.png", "other.png");
    let data = private(&one.replace("-7970 8070", first).replace("%AI5_EndPlace\n", &format!("%AI5_EndPlace\n{other}")));
    // A picture is 20 × 20 pixels of 4 bytes, or of 3 samples of 2 bytes, and its mask `side` × `side`
    // of 4.
    for (deep, side, limit, taken) in
        [(false, 10, 2000, 2), (false, 10, 1999, 0), (true, 10, 2800, 2), (true, 10, 2799, 0), (false, 40, 8000, 2), (false, 40, 7999, 0)]
    {
        PICTURE_PIXELS.set(limit);
        let mut page = page_with_pictures(LIGHT_BLUE, &[(5.0, 5.0), (55.0, 55.0)], true);
        show_all(&mut page, side);
        if deep {
            let mut photo = None;
            page.visit_images(|_, im| photo = photo.take().or_else(|| (im.width == 20).then(|| im.key.clone())));
            let mut png = vec![];
            image::ImageBuffer::from_pixel(20, 20, image::Rgb(LIGHT_BLUE.map(|c| u16::from(c) * 257)))
                .write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png)
                .unwrap();
            page.images.insert(photo.unwrap(), vectorcraft_doc::ImageBlob::new("image/png", png));
        }
        let (d, warnings, read) = crate::layered_ai(&data, page, vec![], false, false, 1.0).unwrap();
        assert!(read, "{warnings:?}");
        let mut shown = vec![];
        d.visit_images(|_, im| {
            if im.link.is_some() && im.width == 20 {
                shown.push((im.key.clone(), d.images[&im.key].bytes.clone()));
            }
        });
        assert_eq!(shown.len(), taken, "{limit}: {warnings:?}");
        assert_eq!(pictures(&d).iter().filter(|p| p.0.is_some()).count(), 2, "both stay linked: {warnings:?}");
        if let [(a, first), (b, second)] = &shown[..] {
            assert_ne!(a, b, "each file's images have a key of their own");
            assert!(Arc::ptr_eq(first, second), "the pixels are shared");
        }
        assert_eq!(warnings.iter().any(|w| w == crate::LINKED_PREVIEWS), taken == 0, "{warnings:?}");
    }
}

/// Layers whose only previews are those of placed pages open without the PDF part: it has nothing
/// for them.
#[test]
fn layers_with_only_a_placed_page_dont_wait_on_the_page() {
    let family = installed_family();
    let doc = text_document(&[("Note\r", 0, (8170.0, 8220.0), (0.0, 0.0), 0.0)]).replace("(Helvetica)", &format!("({family})"));
    let doc = if ascii85(doc.as_bytes()).len() % 60 == 1 { doc + "\n" } else { doc };
    let place = |of: String| of.replace("-7970 8070] 8000 8000 8040 8040", "-8111.5 8311.5] 8141.5 8241.5 8181.5 8281.5");
    let one = linked_picture("");
    let start = one.find("%AI5_BeginPlace").unwrap();
    let end = one.find("%AI5_EndPlace\n").unwrap() + "%AI5_EndPlace\n".len();
    for (art, waits) in [(place(placed_page_two(false)), false), (place(one[start..end].to_string()), true)] {
        let file = private(&native_with_text(&layer("Art", true, &(art + &text_object(0))), &doc));
        match crate::ai_layers_alone(&file, &[(100.0, 100.0)], 1.0, crate::NameEncoding::default(), Default::default()) {
            Ok((d, notes)) => {
                assert!(!waits, "{notes:?}");
                assert!(d.layers[0].children().unwrap().iter().any(|n| matches!(n.kind, NodeKind::PlacedDocument(_))), "{notes:?}");
                assert!(notes.iter().any(|n| n == crate::LINKED_PREVIEWS), "{notes:?}");
            }
            Err(layers) => {
                assert!(waits, "the placed page waited on the PDF part");
                let (d, notes) = layers.open_alone(None).expect("the layers alone, when the PDF part can't be imported");
                assert!(matches!(&pictures(&d)[..], [(Some(_), 2, _)]), "{notes:?}");
            }
        }
    }
}

/// Layers that need nothing but the pictures of their linked files from the page open alone, their
/// images linked, when they don't draw as the page.
#[test]
fn layers_with_a_missing_linked_picture_open_alone_when_the_page_differs() {
    let family = installed_family();
    let doc = text_document(&[("Note\r", 0, (8170.0, 8220.0), (0.0, 0.0), 0.0)]).replace("(Helvetica)", &format!("({family})"));
    // [`native_with_text`] writes 60 characters a line: the end of the data, `~>`, isn't split.
    let doc = if ascii85(doc.as_bytes()).len() % 60 == 1 { doc + "\n" } else { doc };
    let one = linked_picture("");
    let start = one.find("%AI5_BeginPlace").unwrap();
    let end = one.find("%AI5_EndPlace\n").unwrap() + "%AI5_EndPlace\n".len();
    // Its box's corner is the canvas point its pixels start at: the data gives one place.
    let place = one[start..end].replace("-7970 8070] 8000 8000 8040 8040", "-8111.5 8311.5] 8141.5 8241.5 8181.5 8281.5");
    let file = private(&native_with_text(&layer("Art", true, &(place + &text_object(0))), &doc));
    let names = crate::NameEncoding::default();
    let open = |page: Document| {
        let Err(layers) = crate::ai_layers_alone(&file, &[(100.0, 100.0)], 1.0, names, Default::default()) else { panic!("opened without the page") };
        let (d, notes, read) = crate::layered_ai_from(layers, page, vec![], false, false, 1.0, names).unwrap();
        assert!(read, "{notes:?}");
        (d, notes)
    };
    let (alone, notes) = open(pdf_part(80.0, 80.0));
    assert!(matches!(&pictures(&alone)[..], [(Some(_), 2, _)]), "{notes:?}");
    assert!(notes.iter().any(|n| n == crate::LINKED_PREVIEWS), "{notes:?}");
    // A page that draws as those layers, with more pixels of the picture.
    let mut page = page_with_pictures(LIGHT_BLUE, &[(30.0, 30.0)], false);
    let layer = page.layers[0].id;
    let mut text = None;
    alone.walk(|n| {
        if matches!(n.kind, NodeKind::Text(_)) {
            text = Some(n.clone());
        }
    });
    let mut text = text.expect("the type");
    text.id = page.alloc_id();
    page.insert(Some(layer), 1, text).unwrap();
    let (d, notes) = open(page);
    assert!(matches!(&pictures(&d)[..], [(Some(_), 20, _)]), "{notes:?}");
    assert!(notes.iter().any(|n| n == crate::LINKED_PAGE_PICTURES), "{notes:?}");
}

/// A palette of `[None]` and White, and a color group `Inks` holding a spot color, Red ink.
const PALETTE: &str =
    "%AI5_BeginPalette\n0 0 Pb\n0 0 0 0 1 1 1 Xa\n(White)\nPc\n1 (Inks) 1 Pg\n0.06 0.98 1 0 (Red ink) 0 x\n(Red ink)\nPc\nPB\n%AI5_EndPalette\n";

/// A `.ai` that comes in as its PDF part, whose layers can't be used, still gets the swatches and
/// color groups of its editing data's palette in place of the defaults, and keeps the inks its PDF
/// part's art paints with that the palette doesn't have.
#[test]
fn an_ai_file_that_comes_in_as_its_pdf_part_keeps_the_swatches_of_its_palette() {
    let image = "%AI5_File:\n%AI5_BeginRaster\n() 1 XG\n/DeviceGray XN\n[ 1 0 0 1 0 100 ] 6000 6000 0 Xh\n\
         [ 1 0 0 1 0 100 ] 0 0 6000 6000 6000 6000 8 1 0 0 1 0 4 4 0 0\n%%BeginData: 1\rXI\n\u{0}%%EndData\r\nXH\r\n%AI5_EndRaster\r\nN";
    let art = native(&format!("{PALETTE}{}", layer("Texture", true, &format!("{}\n{image}", square(10, 10)))));
    let mut part = pdf_part(10.0, 86.0);
    let gold = vectorcraft_color::Paint::solid(vectorcraft_color::Color::cmyk(0.0, 0.2, 0.9, 0.1));
    let ink = |name: &str| vectorcraft_color::swatch::Swatch { name: name.into(), paint: gold.clone(), global: true, spot: true };
    part.swatches.push(ink("Gold ink"));
    // An ink in the place of a default swatch of a color group.
    *part.swatch_mut("Bright Red").unwrap() = ink("Bright Red");
    // An image past 2^25 pixels isn't read here, and the page has no art of its own in its box.
    let (d, warnings, read) = crate::import::ai::with_image_limits(1 << 26, 1 << 25, 512 << 20, || {
        crate::layered_ai(&private(&art), part, vec![], false, true, 1.0).unwrap()
    });
    assert!(!read, "the PDF part is used: {warnings:?}");
    let swatches: Vec<&str> = d.swatches.iter().map(|s| s.name.as_str()).collect();
    assert_eq!(swatches, ["[None]", "White", "Gold ink", "Bright Red"], "{warnings:?}");
    let groups: Vec<&str> = d.swatch_groups.iter().map(|g| g.name.as_str()).collect();
    assert_eq!(groups, ["Inks"]);
    assert!(d.swatch("Red ink").is_some_and(|s| s.spot));
}

/// A `.ai` gradient library (a palette of gradient swatches and no layers) gets the palette's
/// gradient swatches, each holding its gradient without a link to a swatch.
#[test]
fn an_ai_file_without_layers_keeps_the_gradients_of_its_palette_unlinked() {
    let sky = "%AI5_BeginGradient: (Sky)\n(Sky) 0 2 Bd\n[\n%_1 0 50 0 Bs\n%_0 0 50 100 Bs\nBD\n%AI5_EndGradient\n";
    let palette = "%AI5_BeginPalette\n0 0 Pb\nBb\n2 (Sky) 0 0 0 1 1 0 0 1 0 0 1 Bg\n0 BB\n(Sky)\nPc\nPB\n%AI5_EndPalette\n";
    let art = native(&format!("{sky}{palette}"));
    let (d, warnings, read) = crate::layered_ai(&private(&art), pdf_part(10.0, 86.0), vec![], false, true, 1.0).unwrap();
    assert!(!read, "{warnings:?}");
    let swatches: Vec<&str> = d.swatches.iter().map(|s| s.name.as_str()).collect();
    assert_eq!(swatches, ["[None]", "Sky"], "{warnings:?}");
    let Some(vectorcraft_color::Paint::Gradient(g)) = d.swatch("Sky").map(|s| &s.paint) else { panic!("{:?}", d.swatch("Sky")) };
    assert_eq!(g.swatch, None, "the swatch's own paint");
    assert_eq!(g.gradient.stops.len(), 2);
}

/// A file that comes in as its PDF part reads the palette's names that aren't UTF-8 in the encoding
/// picked, with the notes on them; a layer name that isn't UTF-8, in layers that aren't used, gets
/// none.
#[test]
fn an_ai_file_that_comes_in_as_its_pdf_part_notes_its_palette_names_in_a_legacy_encoding() {
    let image = "%AI5_File:\n%AI5_BeginRaster\n() 1 XG\n/DeviceGray XN\n[ 1 0 0 1 0 100 ] 6000 6000 0 Xh\n\
         [ 1 0 0 1 0 100 ] 0 0 6000 6000 6000 6000 8 1 0 0 1 0 4 4 0 0\n%%BeginData: 1\rXI\n\u{0}%%EndData\r\nXH\r\n%AI5_EndRaster\r\nN";
    // 빨강 (red) in code page 949, for the group and its ink; 그라 for the layer.
    let palette = PALETTE.replace("Inks", r"\273\241\260\255").replace("Red ink", r"\273\241\260\255 ink");
    let art = native(&format!("{palette}{}", layer(r"\261\327\266\363", true, &format!("{}\n{image}", square(10, 10)))));
    // An image past 2^25 pixels isn't read here, and the page has no art of its own in its box.
    let (d, warnings, read) = crate::import::ai::with_image_limits(1 << 26, 1 << 25, 512 << 20, || {
        crate::layered_ai_from(crate::AiLayers::decode(&private(&art)), pdf_part(10.0, 86.0), vec![], false, true, 1.0, crate::NameEncoding::Korean)
            .unwrap()
    });
    assert!(!read, "the PDF part is used: {warnings:?}");
    let groups: Vec<&str> = d.swatch_groups.iter().map(|g| g.name.as_str()).collect();
    assert_eq!(groups, ["빨강"]);
    assert!(d.swatch("빨강 ink").is_some_and(|s| s.spot));
    let notes: Vec<&String> = warnings.iter().filter(|w| w.contains("isn't UTF-8")).collect();
    assert_eq!(notes.len(), 2, "{warnings:?}");
    assert!(notes.iter().all(|n| n.contains("windows-949") && !n.contains("그라")), "{notes:?}");
}

/// A library without layers reads the names of its brushes, graphic styles, symbols, variables and
/// data sets that aren't UTF-8 in the encoding picked, with a note on each name it brings in.
#[test]
fn an_ai_library_without_layers_reads_its_names_in_a_legacy_encoding() {
    // 빨강 and 그라 in code page 949.
    let (red, gra) = (r"\273\241\260\255", r"\261\327\266\363");
    let art = format!("%AI8_BeginBrushPattern\n({gra})\n0 0 m\n4 0 L\n4 4 L\nf\n%AI8_EndBrushPattern\n");
    let spray = format!(
        "%AI8_BeginPluginObject\n(Adobe Scatter Brush Tool)\n({red})\n(2 /{gra}/ 5 1 0 0 / 0 0.5 1.5 1 1.2 2 0 -0.25 0.25 2 -45 30 1 1 0) .\n%AI8_EndPluginObject\n"
    );
    let order = format!(
        "%AI8_BeginPluginObject\n(Adobe Brush Manager Order)\n(Adobe Brush Manager Order)\n( Adobe Scatter Brush Tool/ {red}/) .\n%AI8_EndPluginObject\n"
    );
    let styles =
        format!("%AI9_BeginArtStyles\n{}%AI9_EndArtStyles\n%AI9_BeginArtStyleList\n({red})\n%AI9_EndArtStyleList\n", stroke_art_style(red, 1.0, ""));
    let symbols = format!("%AI5_Begin_NonPrinting\n{}%AI5_End_NonPrinting--\n", symbol_def(gra, &symbol_square(-2.0, -2.0, 2.0, 2.0), 1));
    let variables = vectorcraft_testkit::ai::variable_library(&["QVARQ"], &["QSETQ"]).replace("QVARQ", red).replace("QSETQ", gra);
    let library = format!(
        "%!PS-Adobe-3.0 \n%%BoundingBox: 0 0 100 100\n%%BeginSetup\n{art}{order}{spray}{styles}{symbols}{variables}%%EndSetup\n%%PageTrailer\n%%Trailer\n"
    );
    let (d, warnings, read) = crate::layered_ai_from(
        crate::AiLayers::decode(&private(&library)),
        pdf_part(10.0, 86.0),
        vec![],
        false,
        true,
        1.0,
        crate::NameEncoding::Korean,
    )
    .unwrap();
    assert!(!read, "{warnings:?}");
    assert_eq!(vectorcraft_brush::library(&d).iter().map(|b| b.name.as_str()).collect::<Vec<_>>(), ["빨강"], "{warnings:?}");
    assert_eq!(d.graphic_styles.iter().map(|g| g.name.as_str()).collect::<Vec<_>>(), ["빨강"], "{warnings:?}");
    assert_eq!(d.symbols.iter().map(|s| s.name.as_str()).collect::<Vec<_>>(), ["그라"], "{warnings:?}");
    assert_eq!(d.variables.variables.iter().map(|v| v.name.as_str()).collect::<Vec<_>>(), ["빨강"], "{warnings:?}");
    assert_eq!(d.variables.datasets.iter().map(|s| s.name.as_str()).collect::<Vec<_>>(), ["그라"], "{warnings:?}");
    let notes: Vec<&String> = warnings.iter().filter(|w| w.contains("isn't UTF-8") || w.contains("aren't UTF-8")).collect();
    assert_eq!(notes.len(), 2, "{warnings:?}");
    assert!(notes.iter().all(|n| n.contains("windows-949")), "{notes:?}");
}

/// A pattern of a file without layers that takes a free name beside a pattern of the PDF part has
/// a note on the name it was read under.
#[test]
fn a_renamed_pattern_of_a_file_without_layers_has_a_note_on_its_legacy_name() {
    // 빨강 in code page 949.
    let red = r"\273\241\260\255";
    let tile = format!("%AI3_BeginPattern: ({red})\n({red}) 0 0 4 4\n%_0 0 0 1 k\n%_1 1 m\n%_3 1 L\n%_3 3 L\n%_1 3 L\n%_f\nE\n%AI3_EndPattern\n");
    let palette = format!("%AI5_BeginPalette\n0 0 Pb\n({red}) 0 0 1 1 0 0 0 0 0 [1 0 0 1 0 0] p\n(Tile)\nPc\nPB\n%AI5_EndPalette\n");
    let art = native(&format!("{tile}{palette}"));
    let mut part = pdf_part(10.0, 86.0);
    part.patterns.push(vectorcraft_doc::PatternDef::new("빨강", vec![]));
    let (d, warnings, read) =
        crate::layered_ai_from(crate::AiLayers::decode(&private(&art)), part, vec![], false, true, 1.0, crate::NameEncoding::Korean).unwrap();
    assert!(!read, "{warnings:?}");
    assert!(d.pattern("빨강 2").is_some(), "{:?}", d.patterns.iter().map(|p| &p.name).collect::<Vec<_>>());
    let notes: Vec<&String> = warnings.iter().filter(|w| w.contains("isn't UTF-8")).collect();
    assert_eq!(notes.len(), 1, "{warnings:?}");
    assert!(notes[0].contains("`빨강`"), "{notes:?}");
}

/// A `.ai` pattern library (a palette of pattern swatches and no layers) whose PDF part defines no
/// pattern gets the patterns its editing data defines with the palette's pattern swatches.
#[test]
fn an_ai_file_without_layers_keeps_the_patterns_of_its_palette() {
    let dots = "%AI3_BeginPattern: (Dots)\n(Dots) 0 0 4 4\n%_0 0 0 1 k\n%_1 1 m\n%_3 1 L\n%_3 3 L\n%_1 3 L\n%_f\nE\n%AI3_EndPattern\n";
    let palette =
        "%AI5_BeginPalette\n0 0 Pb\n0 0 0 0 1 1 1 Xa\n(White)\nPc\n(Dots) 0 0 1 1 0 0 0 0 0 [1 0 0 1 0 0] p\n(Dots)\nPc\nPB\n%AI5_EndPalette\n";
    let art = native(&format!("{dots}{palette}"));
    let (d, warnings, read) = crate::layered_ai(&private(&art), pdf_part(10.0, 86.0), vec![], false, true, 1.0).unwrap();
    assert!(!read, "{warnings:?}");
    let swatches: Vec<&str> = d.swatches.iter().map(|s| s.name.as_str()).collect();
    assert_eq!(swatches, ["[None]", "White", "Dots"], "{warnings:?}");
    assert!(matches!(&d.swatch("Dots").map(|s| &s.paint), Some(vectorcraft_color::Paint::Pattern { pattern, .. }) if pattern == "Dots"));
    assert!(d.pattern("Dots").is_some_and(|p| !p.art.is_empty()));

    // A pattern that shows an image brings the image's data with it.
    let pic = "%AI3_BeginPattern: (Pic)\n(Pic) 0 0 4 4\n%AI5_File:\n%AI5_BeginRaster\n() 1 XG\n/DeviceGray XN\n[ 4 0 0 4 0 4 ] 1 1 0 Xh\n\
               [ 4 0 0 4 0 4 ] 0 0 1 1 1 1 8 1 0 0 1 0 4 4 0 0\n%%BeginData: 1\rXI\n\u{0}%%EndData\r\nXH\r\n%AI5_EndRaster\r\nN\nE\n%AI3_EndPattern\n";
    let art = native(&format!("{pic}{}", palette.replace("(Dots)", "(Pic)")));
    let (d, warnings, _) = crate::layered_ai(&private(&art), pdf_part(10.0, 86.0), vec![], false, true, 1.0).unwrap();
    let mut keys = vec![];
    d.visit_images(|_, im| keys.push(im.key.clone()));
    assert_eq!(keys.len(), 1, "{warnings:?}");
    assert!(keys.iter().all(|k| d.images.contains_key(k)), "{keys:?}");
}

/// The art of a pattern with an opacity mask that a palette swatch or a brush's art paints with,
/// in a file without layers, takes ids of the document, its mask's art included.
#[test]
fn a_pattern_of_a_file_without_layers_takes_ids_for_its_mask_art() {
    let mask_art: String = symbol_square(0.0, 0.0, 4.0, 4.0).replace("0 1 1 0 1 0 0 Xa", "1 g").lines().map(|l| format!("%_{l}\n")).collect();
    let mask = format!("%_/ArtDictionary :\n%_/Mask :\n%_X=\n{mask_art}%_X+\n%_(Art) ,\n%_1 /Bool (Clipping) ,\n%_; (AI9_Mask) ,\n%_;\n");
    let hidden = |art: String| -> String { art.lines().map(|l| format!("%_{l}\n")).collect() };
    let tile = format!("{}{mask}{}", hidden(symbol_square(0.0, 0.0, 4.0, 4.0)), hidden(symbol_square(1.0, 1.0, 3.0, 3.0)));
    let dots = format!("%AI3_BeginPattern: (Dots)\n(Dots) 0 0 4 4\n{tile}E\n%AI3_EndPattern\n");
    let palette = "%AI5_BeginPalette\n0 0 Pb\n(Dots) 0 0 1 1 0 0 0 0 0 [1 0 0 1 0 0] p\n(Dots)\nPc\nPB\n%AI5_EndPalette\n";
    let order = "%AI8_BeginPluginObject\n(Adobe Brush Manager Order)\n(Adobe Brush Manager Order)\n( Adobe Scatter Brush Tool/ Spray/) .\n%AI8_EndPluginObject\n";
    let spray = "%AI8_BeginPluginObject\n(Adobe Scatter Brush Tool)\n(Spray)\n(2 /Dot art/ 5 1 0 0 / 0 0.5 1.5 1 ) -\n\
                 (1.2 2 0 -0.25 0.25 2 -45 30 1 1 0) .\n%AI8_EndPluginObject\n";
    let dot = "%AI8_BeginBrushPattern\n(Dot art)\n(Dots) 0 0 1 1 0 0 0 0 0 [1 0 0 1 0 0] p\n0 0 m\n4 0 L\n4 4 L\nf\n%AI8_EndBrushPattern\n";
    for setup in [format!("{dots}{palette}"), format!("{dots}{dot}{order}{spray}")] {
        let library = format!("%!PS-Adobe-3.0 \n%%BoundingBox: 0 0 100 100\n%%BeginSetup\n{setup}%%EndSetup\n%%PageTrailer\n%%Trailer\n");
        let (d, warnings, read) = crate::layered_ai(&private(&library), pdf_part(10.0, 86.0), vec![], false, true, 1.0).unwrap();
        assert!(!read, "{warnings:?}");
        let art = d.pattern("Dots").map(|p| p.art.clone()).unwrap_or_default();
        let mut masked = art.iter().flat_map(|n| std::iter::once(n).chain(n.children().into_iter().flatten()));
        assert!(masked.any(|n| n.extras().mask.is_some()), "the mask is read: {art:#?} {warnings:?}");
        let mut ids = vec![];
        for n in d.layers.iter().chain(d.patterns.iter().flat_map(|p| &p.art)) {
            all_ids(n, &mut ids);
        }
        let unique: std::collections::HashSet<_> = ids.iter().copied().collect();
        assert_eq!(unique.len(), ids.len(), "{ids:?}");
        assert!(ids.iter().all(|id| id.0 < d.peek_next_id()), "{ids:?}");
    }
}

/// A brush library (brush objects and their art, no layers) comes in as its PDF part with the
/// library's brushes in place of the default ones: Other Library lists them.
#[test]
fn an_ai_brush_library_without_layers_keeps_its_brushes() {
    let order = "%AI8_BeginPluginObject\n(Adobe Brush Manager Order)\n(Adobe Brush Manager Order)\n\
                 ( Adobe Scatter Brush Tool/ Spray/ Adobe Calli) -\n(graphic Brush Tool/ Nib/) .\n%AI8_EndPluginObject\n";
    let nib = "%AI8_BeginPluginObject\n(Adobe Calligraphic Brush Tool)\n(Nib)\n(1 2 6 40 60 -30 10 1 0 2 0) .\n%AI8_EndPluginObject\n";
    let spray = "%AI8_BeginPluginObject\n(Adobe Scatter Brush Tool)\n(Spray)\n(2 /Dot art/ 5 1 0 0 / 0 0.5 1.5 1 ) -\n\
                 (1.2 2 0 -0.25 0.25 2 -45 30 1 1 0) .\n%AI8_EndPluginObject\n";
    // The art is filled with a pattern no swatch paints with: it comes in with the brush.
    let dots = "%AI3_BeginPattern: (Dots)\n(Dots) 0 0 4 4\n%_0 0 0 1 k\n%_1 1 m\n%_3 1 L\n%_3 3 L\n%_1 3 L\n%_f\nE\n%AI3_EndPattern\n";
    let dot = "%AI8_BeginBrushPattern\n(Dot art)\n(Dots) 0 0 1 1 0 0 0 0 0 [1 0 0 1 0 0] p\n0 0 m\n4 0 L\n4 4 L\nf\n%AI8_EndBrushPattern\n";
    let library =
        format!("%!PS-Adobe-3.0 \n%%BoundingBox: 0 0 0 0\n%%BeginSetup\n{dots}{dot}{order}{nib}{spray}%%EndSetup\n%%PageTrailer\n%%Trailer\n");
    let (d, warnings, read) = crate::layered_ai(&private(&library), pdf_part(10.0, 86.0), vec![], false, true, 1.0).unwrap();
    assert!(!read, "{warnings:?}");
    let lib = vectorcraft_brush::library(&d);
    assert_eq!(lib.iter().map(|b| b.name.as_str()).collect::<Vec<_>>(), ["Spray", "Nib"], "{warnings:?}");
    assert!(warnings.is_empty(), "{warnings:?}");
    assert!(d.pattern("Dots").is_some_and(|p| !p.art.is_empty()), "the pattern the brush's art paints with");
}

/// An art style that strokes with black at `width` units, after the effects `effects` (filters as
/// the format writes them), as the format writes it.
fn stroke_art_style(name: &str, width: f64, effects: &str) -> String {
    format!(
        "/KnownStyle :\n({name}) /Name ,\n/ActiveStyle :\n/CompoundFilter :\n(Chain Style Filter) 0 0 /Filter ,\n1 /Visible ,\n{effects}\
         /BasicFilter :\n(Stroke Style Filter) 0 0 /Filter ,\n1 /Visible ,\n/Dictionary : /NotRecorded ,\n\
         /StrokeStyle : 0 R\n0 0 0 0 0 0 1 XA\n0 J 0 j {width} w 10 M []0 d\n0 XR\n1 0 Xd\n/Def ;\n (StrokeStyle) ,\n; /Dict ;\n /Part ,\n;\n"
    )
}

/// The art styles and the style list of a graphic style library: Thin, Medium and Thick, listed in
/// that order, 1, 2 and 3 units wide, Medium after an Offset Path of 4 units, and Unlisted, which
/// the list leaves out, with Thin listed twice.
fn style_list() -> String {
    let offset = "/BasicFilter :\n(Adobe Offset Path) 1 0 /Filter ,\n1 /Visible ,\n(OffsetPath.aip) /PluginFileName ,\n(Offset Path) /Title ,\n\
        /Dictionary : /NotRecorded ,\n4 /Real (ofst) ,\n6 /Real (mlim) ,\n1 /Int (jntp) ,\n; /Dict ;\n /Part ,\n";
    format!(
        "%AI9_BeginArtStyles\n{}{}{}{}%AI9_EndArtStyles\n%AI9_BeginArtStyleList\n(Thin)\n(Medium)\n(Thick)\n(Thin)\n%AI9_EndArtStyleList\n",
        stroke_art_style("Thick", 3.0, ""),
        stroke_art_style("Unlisted", 4.0, ""),
        stroke_art_style("Thin", 1.0, ""),
        stroke_art_style("Medium", 2.0, offset)
    )
}

/// The offset of each Offset Path in the graphic styles of `d`.
fn style_offsets(d: &Document) -> Vec<f64> {
    let effects = d.graphic_styles.iter().flat_map(|g| &g.appearance.effects);
    effects.filter(|e| e.id == "path.offsetPath").filter_map(|e| e.params["offset"].as_f64()).collect()
}

/// A graphic style library (the art styles and list of [`style_list`], and no layers) with the
/// editing data's setup `setup` before them.
fn style_library(setup: &str) -> String {
    let styles = style_list();
    format!("%!PS-Adobe-3.0 \n%%BoundingBox: 0 0 100 100\n%%BeginSetup\n{setup}{styles}%%EndSetup\n%%PageTrailer\n%%Trailer\n")
}

/// A graphic style library (art styles and their list, no layers) comes in as its PDF part with the
/// library's graphic styles in place of the default ones, in the list's order: Other Library lists them.
#[test]
fn an_ai_graphic_style_library_without_layers_keeps_its_styles() {
    let (d, warnings, read) = crate::layered_ai(&private(&style_library("")), pdf_part(10.0, 86.0), vec![], false, true, 1.0).unwrap();
    assert!(!read, "{warnings:?}");
    let styles: Vec<(&str, u32, f64)> = d.graphic_styles.iter().map(|g| (g.name.as_str(), g.id, g.appearance.stroke_width())).collect();
    assert_eq!(styles, [("Thin", 1, 1.0), ("Medium", 2, 2.0), ("Thick", 3, 3.0)], "{warnings:?}");
    assert_eq!(style_offsets(&d), [4.0]);
    assert!(warnings.is_empty(), "{warnings:?}");
    // Without a style list, the default styles stay.
    let (d, warnings, _) = crate::layered_ai(&private(&native("")), pdf_part(10.0, 86.0), vec![], false, true, 1.0).unwrap();
    assert_eq!(d.graphic_styles, Document::new(1.0, 1.0).graphic_styles, "{warnings:?}");
}

#[test]
fn a_graphic_style_with_a_pattern_stroke_comes_in_with_it_or_with_a_note() {
    // GUARDS: a graphic style's pattern stroke left the style out, and one whose stroke isn't read
    // (here a gradient before the pattern, or a style of one paint without its `Xd`) was left out
    // without the pattern styles' note. Each is checked as filters and as one paint.
    use vectorcraft_color::Paint;
    let tile = "%AI3_BeginPattern: (Dots)\n(Dots) 0 0 4 4\n%_0 0 0 1 k\n%_1 1 m\n%_3 1 L\n%_3 3 L\n%_1 3 L\n%_f\nE\n%AI3_EndPattern\n";
    let pattern = "(Dots) 0 0 1 1 0 0 0 0 0 [1 0 0 1 0 0] P";
    let styled = |name: &str, paint: &str| stroke_art_style(name, 2.0, "").replace("0 0 0 0 0 0 1 XA", paint);
    let one_paint = |name: &str, xd: &str| format!("/KnownStyle :\n({name}) /Name ,\n/SimpleStyle :\n0 R\n{pattern}\n2 w\n{xd}/Paint ;\n/Def ;\n");
    let styles = format!(
        "%AI9_BeginArtStyles\n{}{}{}{}%AI9_EndArtStyles\n%AI9_BeginArtStyleList\n(Dotted)\n(Blended)\n(One Dotted)\n(One Loose)\n%AI9_EndArtStyleList\n",
        styled("Dotted", pattern),
        styled("Blended", &format!("(G) 0 0 0 0 1 0 0 1 0 0 Bg\n{pattern}")),
        one_paint("One Dotted", "1 0 Xd\n"),
        one_paint("One Loose", "")
    );
    let (d, warnings, _) = crate::layered_ai(&private(&native(&format!("{tile}{styles}"))), pdf_part(10.0, 86.0), vec![], false, true, 1.0).unwrap();
    for read in ["Dotted", "One Dotted"] {
        let dotted = d.graphic_style(read).unwrap_or_else(|| panic!("{read}: {warnings:?}"));
        assert!(matches!(dotted.appearance.stroke_paint(), Paint::Pattern { .. }), "{read}: {:?}", dotted.appearance);
    }
    for unread in ["Blended", "One Loose"] {
        assert!(d.graphic_style(unread).is_none(), "{unread}: {warnings:?}");
        let noted = |w: &String| w.starts_with(crate::import::GRAPHIC_STYLE_LOOK_UNREAD) && w.contains(&format!("`{unread}`"));
        assert!(warnings.iter().any(noted), "{unread}: {warnings:?}");
    }
}

/// A style that paints with a pattern whose tile uses Ink at half tint.
fn fallback_pattern_with_spot(page: Document, other: &str, stroke: bool) -> Document {
    let tile = "%AI3_BeginPattern: (Ink Tile)\n(Ink Tile) 0 0 4 4\n%_0 0 1 0 (Ink) 0.5 0 Xx\n\
                %_1 1 m\n%_3 1 L\n%_3 3 L\n%_1 3 L\n%_f\nE\n%AI3_EndPattern\n";
    let styles = "%AI9_BeginArtStyles\n/KnownStyle :\n(Tile Fill) /Name ,\n/SimpleStyle :\n0 O\n\
                  (Ink Tile) 0 0 1 1 0 0 0 0 0 [1 0 0 1 0 0] p\n0 1 Xd\n/Paint ;\n/Def ;\n%AI9_EndArtStyles\n\
                  %AI9_BeginArtStyleList\n(Tile Fill)\n%AI9_EndArtStyleList\n";
    let styles = if stroke { styles.replace("0 1 Xd", "0 R\n0 0 1 0 (Ink) 0.75 0 XX\n2 w\n1 1 Xd") } else { styles.to_string() };
    let (d, warnings, read) = crate::layered_ai(&private(&native(&format!("{tile}{styles}{other}"))), page, vec![], false, true, 1.0).unwrap();
    assert!(!read, "the style comes in with the PDF part: {warnings:?}");
    d
}

fn assert_fallback_tile_ink(d: &Document, expected_name: &str) {
    use vectorcraft_color::{Color, Paint};

    let style = d.graphic_style("Tile Fill").expect("the named pattern style is present");
    let Paint::Pattern { pattern, .. } = style.appearance.fill_paint() else { panic!("expected the pattern fill") };
    let tile = d.pattern(&pattern).expect("the style's tile is present");
    let ink = Color::cmyk(0.0, 0.0, 1.0, 0.0);
    let swatch = d.swatch(expected_name).expect("the named spot used only inside the tile must come along");
    assert!(swatch.spot);
    assert_eq!(swatch.paint, Paint::solid(ink));
    assert_eq!(tile.art[0].appearance.fill_paint(), Paint::Solid { color: ink.tinted(0.5), swatch: Some(expected_name.into()), tint: 0.5 });
}

#[test]
fn a_fallback_graphic_style_pattern_keeps_its_spot_ink() {
    let d = fallback_pattern_with_spot(pdf_part(10.0, 86.0), "", false);
    assert_fallback_tile_ink(&d, "Ink");
}

#[test]
fn a_fallback_graphic_style_pattern_preserves_a_conflicting_page_ink() {
    use vectorcraft_color::{Color, Paint, Swatch};

    let mut page = pdf_part(10.0, 86.0);
    let page_ink = Paint::solid(Color::cmyk(0.0, 1.0, 0.0, 0.0));
    page.swatches.push(Swatch { name: "Ink".into(), paint: page_ink.clone(), global: true, spot: true });
    let d = fallback_pattern_with_spot(page, "", true);
    assert_eq!(d.swatch("Ink").unwrap().paint, page_ink);
    assert_fallback_tile_ink(&d, "Ink 2");
    let ink = Color::cmyk(0.0, 0.0, 1.0, 0.0);
    let stroke = d.graphic_style("Tile Fill").unwrap().appearance.stroke_paint();
    assert_eq!(stroke, Paint::Solid { color: ink.tinted(0.25), swatch: Some("Ink 2".into()), tint: 0.25 });
}

#[test]
fn recovered_pattern_review_installs_an_undeclared_stroke_ink_beside_the_page_ink() {
    use vectorcraft_color::{Color, Paint, Swatch};

    let tile = "%AI3_BeginPattern: (Process Tile)\n(Process Tile) 0 0 4 4\n%_0 g\n%_1 1 m\n%_3 1 L\n%_3 3 L\n%_1 3 L\n%_f\nE\n%AI3_EndPattern\n";
    let styles = "%AI9_BeginArtStyles\n/KnownStyle :\n(Tile Stroke) /Name ,\n/SimpleStyle :\n(Process Tile) 0 0 1 1 0 0 0 0 0 [1 0 0 1 0 0] p\n0 0 1 0 (Ink) 0.75 0 XX\n2 w\n1 1 Xd\n/Paint ;\n/Def ;\n%AI9_EndArtStyles\n%AI9_BeginArtStyleList\n(Tile Stroke)\n%AI9_EndArtStyleList\n";
    for conflict in [false, true] {
        let mut page = pdf_part(10.0, 86.0);
        let page_ink = Paint::solid(Color::cmyk(0.0, 1.0, 0.0, 0.0));
        if conflict {
            page.swatches.push(Swatch { name: "Ink".into(), paint: page_ink.clone(), global: true, spot: true });
        }
        let (d, warnings, read) = crate::layered_ai(&private(&native(&format!("{tile}{styles}"))), page, vec![], false, true, 1.0).unwrap();
        assert!(!read, "{warnings:?}");
        let name = if conflict { "Ink 2" } else { "Ink" };
        let ink = Color::cmyk(0.0, 0.0, 1.0, 0.0);
        let swatch = d.swatch(name).expect("the stroke's full ink must be installed");
        assert!(swatch.spot);
        assert_eq!(swatch.paint, Paint::solid(ink));
        assert_eq!(
            d.graphic_style("Tile Stroke").unwrap().appearance.stroke_paint(),
            Paint::Solid { color: ink.tinted(0.25), swatch: Some(name.into()), tint: 0.25 }
        );
        if conflict {
            assert_eq!(d.swatch("Ink").unwrap().paint, page_ink);
        }
    }
}

#[test]
fn a_fallback_graphic_style_pattern_shares_its_renamed_ink_with_symbols() {
    use vectorcraft_color::{Color, Paint, Swatch};

    let mut page = pdf_part(10.0, 86.0);
    let page_ink = Paint::solid(Color::cmyk(0.0, 1.0, 0.0, 0.0));
    page.swatches.push(Swatch { name: "Ink".into(), paint: page_ink, global: true, spot: true });
    let art = "0 0 1 0 (Ink) 0.5 0 Xx\n0 0 m\n4 0 L\n4 4 L\n0 4 L\nf\n";
    let symbol = symbol_def("Ink Symbol", art, 1);
    let symbols = format!("%AI5_Begin_NonPrinting\n{symbol}%AI5_End_NonPrinting--\n%AI24_BeginSymbolList\n(Ink Symbol)\n%AI24_EndSymbolList\n");
    let d = fallback_pattern_with_spot(page, &symbols, false);
    assert_fallback_tile_ink(&d, "Ink 2");
    let symbol = d.symbols.iter().find(|s| s.name == "Ink Symbol").expect("the symbol is present");
    let mut shared_ink = false;
    vectorcraft_doc::swatches::node_colors(&symbol.art, &mut |_, link| shared_ink |= link == Some("Ink 2"));
    assert!(shared_ink && d.swatch("Ink 3").is_none(), "the file's artwork shares a single imported ink");
}

/// A graphic style library whose artboard is its page in the units of a `UserUnit` of 10 comes in
/// with its styles' stroke weights and effects ten times as large, as the page's art is; one whose
/// artboard is the page in points keeps them. Without a `UserUnit`, a Large Canvas library whose
/// artboard is the page at its declared scale of 10 comes in with them ten times as large too.
#[test]
fn an_ai_graphic_style_library_in_the_units_of_a_user_unit_page_comes_in_at_the_pages_size() {
    let board = "%_/Document :\n%_/Dictionary :\n%_/Array :\n\
        %_/Dictionary :\n%_0 100 /RealPointRelToROrigin\n%_ (PositionPoint1) ,\n%_100 0 /RealPointRelToROrigin\n%_ (PositionPoint2) ,\n%_; ,\n\
        %_; (ArtboardArray) ,\n%_; /NotRecorded ,\n%_;\n";
    let widths = |d: &Document| d.graphic_styles.iter().map(|g| g.appearance.stroke_width()).collect::<Vec<_>>();
    let page = in_points(pdf_part(10.0, 86.0), 10.0);
    let (d, warnings, read) = crate::layered_ai(&private(&style_library(board)), page, vec![], false, true, 10.0).unwrap();
    assert!(!read, "{warnings:?}");
    assert_eq!(widths(&d), [10.0, 20.0, 30.0], "{warnings:?}");
    assert_eq!(style_offsets(&d), [40.0]);
    let points = board.replace("0 100 /Real", "0 1000 /Real").replace("100 0 /Real", "1000 0 /Real");
    let page = in_points(pdf_part(10.0, 86.0), 10.0);
    let (d, warnings, _) = crate::layered_ai(&private(&style_library(&points)), page, vec![], false, true, 10.0).unwrap();
    assert_eq!(widths(&d), [1.0, 2.0, 3.0], "{warnings:?}");
    assert_eq!(style_offsets(&d), [4.0]);
    let large = format!("%AI24_LargeCanvasScale: 10\n{board}");
    let page = in_points(pdf_part(10.0, 86.0), 10.0);
    let (d, warnings, _) = crate::layered_ai(&private(&style_library(&large)), page, vec![], false, true, 1.0).unwrap();
    assert_eq!(widths(&d), [10.0, 20.0, 30.0], "{warnings:?}");
    assert_eq!(style_offsets(&d), [40.0]);
}

/// An EPS whose editing copy has graphic styles and no layers comes in as its page with those
/// styles, at the page's size when the copy is a Large Canvas one.
#[test]
fn an_eps_without_layers_keeps_its_graphic_styles() {
    let r = import(&eps(&page_square(50, 50), &style_library(""))).unwrap();
    let names: Vec<&str> = r.document.graphic_styles.iter().map(|g| g.name.as_str()).collect();
    assert_eq!(names, ["Thin", "Medium", "Thick"], "{:?}", r.warnings);
    let r = import(&eps(&page_square(50, 50), &style_library("%AI24_LargeCanvasScale: 10\n"))).unwrap();
    let widths: Vec<f64> = r.document.graphic_styles.iter().map(|g| g.appearance.stroke_width()).collect();
    assert_eq!(widths, [10.0, 20.0, 30.0], "{:?}", r.warnings);
    assert_eq!(style_offsets(&r.document), [40.0]);
}

/// A `.ai` that comes in as its PDF part, and an EPS that comes in as its page, because their
/// layers can't be used (their editing data is for another page) get the graphic styles of their
/// editing data's style list in place of the default ones.
#[test]
fn a_file_whose_layers_cant_be_used_keeps_its_graphic_styles() {
    let art = native(&format!("{}{}", style_list(), layer("Art", true, &square(10, 10)))).replace(" 0 0 100 100", " 0 0 600 400");
    let names = |d: &Document| d.graphic_styles.iter().map(|g| g.name.clone()).collect::<Vec<_>>();
    let (d, warnings, read) = crate::layered_ai(&private(&art), pdf_part(10.0, 86.0), vec![], false, false, 1.0).unwrap();
    assert!(!read && warnings.iter().any(|w| w.contains("600 × 400")), "{warnings:?}");
    assert_eq!(names(&d), ["Thin", "Medium", "Thick"], "{warnings:?}");
    let r = import(&eps(&page_square(10, 10), &art)).unwrap();
    assert!(r.warnings.iter().any(|w| w.contains("600 × 400")), "{:?}", r.warnings);
    assert_eq!(names(&r.document), ["Thin", "Medium", "Thick"], "{:?}", r.warnings);
}

/// A symbol named `name` whose art is `art` (in the symbol's space, y down), with the registration
/// point `registration` (1 to 9 from the top left, row by row), as the editing data defines it.
pub(super) fn symbol_def(name: &str, art: &str, registration: u32) -> String {
    format!(
        "%AI14_BeginSymbol\n({name})\n0 A\n0 Xw\n0 Ae\nu\n{art}U\n%_/ArtDictionary :\n%_{registration} /Int (AI13PatternRegistrationType) ,\n%_;\n%_\n9 () XW\n%AI10_EndSymbol\n"
    )
}

/// A red square from (`x0`, `y0`) to (`x1`, `y1`), as a symbol's art.
fn symbol_square(x0: f64, y0: f64, x1: f64, y1: f64) -> String {
    format!("0 1 1 0 1 0 0 Xa\n{x0} {y0} m\n{x0} {y1} L\n{x1} {y1} L\n{x1} {y0} L\n{x0} {y0} L\nf\n")
}

/// The symbols Dot (a square of 4 about the origin, registered at its top left), Bar (12 × 2 about
/// the origin) and Masked (a square with an opacity mask), listed as Bar, Masked, Dot.
fn symbol_defs() -> String {
    let mask_art: String = symbol_square(-2.0, -2.0, 2.0, 2.0).replace("0 1 1 0 1 0 0 Xa", "1 g").lines().map(|l| format!("%_{l}\n")).collect();
    let mask = format!("%_/ArtDictionary :\n%_/Mask :\n%_X=\n{mask_art}%_X+\n%_(Art) ,\n%_1 /Bool (Clipping) ,\n%_; (AI9_Mask) ,\n%_;\n");
    let masked = format!("{}{mask}{}", symbol_square(-2.0, -2.0, 2.0, 2.0), symbol_square(-1.0, -1.0, 1.0, 1.0));
    let defs = symbol_def("Dot", &symbol_square(-2.0, -2.0, 2.0, 2.0), 1)
        + &symbol_def("Bar", &symbol_square(-6.0, -1.0, 6.0, 1.0), 5)
        + &symbol_def("Masked", &masked, 5);
    format!("%AI5_Begin_NonPrinting\n{defs}%AI5_End_NonPrinting--\n%AI24_BeginSymbolList\n(Bar)\n(Masked)\n(Dot)\n%AI24_EndSymbolList\n")
}

/// A symbol library (the symbols of [`symbol_defs`], and no layers).
fn symbol_library() -> String {
    format!("%!PS-Adobe-3.0 \n%%BoundingBox: 0 0 100 100\n%%BeginSetup\n{}%%EndSetup\n%%PageTrailer\n%%Trailer\n", symbol_defs())
}

/// The ids of `n`, what it holds and the art of its opacity masks.
fn all_ids(n: &Node, out: &mut Vec<vectorcraft_doc::NodeId>) {
    out.push(n.id);
    if let Some(m) = n.extras().mask.as_ref() {
        all_ids(&m.art, out);
    }
    for c in n.children().into_iter().flatten() {
        all_ids(c, out);
    }
}

/// The names of the symbols of `d`, in the Symbols panel's order.
fn symbol_names(d: &Document) -> Vec<&str> {
    d.symbols.iter().map(|s| s.name.as_str()).collect()
}

/// A symbol library comes in as its PDF part with the library's symbols, in the list's order, with
/// their registration points: Other Library lists them. Their art takes ids of the document, the
/// art of an opacity mask in it included.
#[test]
fn an_ai_symbol_library_without_layers_keeps_its_symbols() {
    let (d, warnings, read) = crate::layered_ai(&private(&symbol_library()), pdf_part(10.0, 86.0), vec![], false, true, 1.0).unwrap();
    assert!(!read, "{warnings:?}");
    assert_eq!(symbol_names(&d), ["Bar", "Masked", "Dot"], "{warnings:?}");
    assert_eq!(d.symbol_registration("Dot"), vectorcraft_doc::SymbolRegistration(0));
    assert!(d.symbol_registration("Bar").is_center());
    let boxes = d.symbol_boxes();
    let bar = d.symbols.first().and_then(|s| s.art.visual_bounds_with(&boxes));
    assert_eq!(bar, Some(craft_geom::Rect::new(-6.0, -1.0, 6.0, 1.0)));
    drop(boxes);
    let mut ids = vec![];
    for n in d.layers.iter().chain(d.symbols.iter().map(|s| &s.art)) {
        all_ids(n, &mut ids);
    }
    let masked = d.symbols.get(1).map(|s| &s.art);
    assert!(masked.is_some_and(|a| a.children().into_iter().flatten().any(|c| c.extras().mask.is_some())), "the mask is read");
    let unique: std::collections::HashSet<_> = ids.iter().copied().collect();
    assert_eq!(unique.len(), ids.len(), "{ids:?}");
    assert!(warnings.is_empty(), "{warnings:?}");
    // Without symbols, the PDF part's (none) stay.
    let (d, warnings, _) = crate::layered_ai(&private(&native("")), pdf_part(10.0, 86.0), vec![], false, true, 1.0).unwrap();
    assert!(d.symbols.is_empty(), "{warnings:?}");
}

/// A symbol library whose symbol holds a placed PDF brings the PDF's pattern, under a name the page's
/// patterns don't have, and the swatch of its spot ink, which the pattern's tile paints with. The
/// objects of the tile take ids of the document.
#[test]
fn an_ai_symbol_library_brings_the_patterns_and_inks_of_its_placed_pdfs() {
    use super::ai::tests::{harbor, patterned_pdf, placed_pdf, tiling_pattern};
    use vectorcraft_color::Paint;

    let tile = tiling_pattern(1, &harbor("0 1 0 0"), "/CS0 cs 1 scn 0 0 1 1 re f 0 0 1 rg 1 0 1 1 re f");
    let pdf = patterned_pdf(&[&tile], "", "/Pattern cs /P0 scn 1 2 4 6 re f");
    let defs = symbol_def("Placed", &placed_pdf(&pdf, -8154.5, 8256.5), 5);
    let library = format!(
        "%!PS-Adobe-3.0 \n%%BoundingBox: 0 0 100 100\n%%BeginSetup\n%AI3_TemplateBox: 50 50 50 50\n%AI5_Begin_NonPrinting\n{defs}%AI5_End_NonPrinting--\n%%EndSetup\n%%PageTrailer\n%%Trailer\n"
    );
    let mut page = pdf_part(10.0, 86.0);
    page.patterns.push(PatternDef::new("Placed Pattern", vec![]));
    let (d, warnings, read) = crate::layered_ai(&private(&library), page, vec![], false, true, 1.0).unwrap();
    assert!(!read, "{warnings:?}");
    assert_eq!(symbol_names(&d), ["Placed"], "{warnings:?}");
    assert_eq!(d.patterns.iter().map(|p| p.name.as_str()).collect::<Vec<_>>(), ["Placed Pattern", "Placed Pattern 2"]);
    let mut painted = vec![];
    vectorcraft_doc::swatches::visit_node_paints(&d.symbols[0].art, &mut |paint| {
        if let Paint::Pattern { pattern, .. } = paint {
            painted.push(pattern.clone());
        }
    });
    assert_eq!(painted, ["Placed Pattern 2"]);
    assert_eq!(d.swatches_iter().filter(|s| s.spot).map(|s| s.name.as_str()).collect::<Vec<_>>(), ["Harbor"]);
    let mut links = vec![];
    for n in &d.patterns[1].art {
        vectorcraft_doc::swatches::visit_node_paints(n, &mut |paint| {
            if let Paint::Solid { swatch: Some(link), .. } = paint {
                links.push(link.clone());
            }
        });
    }
    assert_eq!(links, ["Harbor"]);
    let mut ids = vec![];
    for n in d.layers.iter().chain(d.symbols.iter().map(|s| &s.art)).chain(d.patterns.iter().flat_map(|p| &p.art)) {
        all_ids(n, &mut ids);
    }
    let unique: std::collections::HashSet<_> = ids.iter().copied().collect();
    assert_eq!(unique.len(), ids.len(), "{ids:?}");
}

/// The spot ink of a placed PDF in a symbol library takes the page's spot swatch of its name when the
/// colors are the same but for rounding, else a swatch with a number.
#[test]
fn an_ai_symbol_librarys_placed_ink_takes_the_pages_swatch_of_its_color() {
    use super::ai::tests::{harbor, patterned_pdf, placed_pdf};
    use vectorcraft_color::{Color, Paint, Swatch};

    let pdf = patterned_pdf(&[], &harbor("0 1 0 0"), "/CS0 cs 1 scn 1 2 4 6 re f");
    let defs = symbol_def("Placed", &placed_pdf(&pdf, -8154.5, 8256.5), 5);
    let library = format!(
        "%!PS-Adobe-3.0 \n%%BoundingBox: 0 0 100 100\n%%BeginSetup\n%AI3_TemplateBox: 50 50 50 50\n%AI5_Begin_NonPrinting\n{defs}%AI5_End_NonPrinting--\n%%EndSetup\n%%PageTrailer\n%%Trailer\n"
    );
    for (color, want) in [(Color::cmyk(0.0, 0.99999, 0.0, 0.0), &["Harbor"][..]), (Color::cmyk(1.0, 0.0, 0.0, 0.0), &["Harbor", "Harbor 2"][..])] {
        let mut page = pdf_part(10.0, 86.0);
        page.swatches.push(Swatch { name: "Harbor".into(), paint: Paint::solid(color), global: true, spot: true });
        let (d, warnings, _) = crate::layered_ai(&private(&library), page, vec![], false, true, 1.0).unwrap();
        assert_eq!(symbol_names(&d), ["Placed"], "{warnings:?}");
        let spots: Vec<&str> = d.swatches_iter().filter(|s| s.spot).map(|s| s.name.as_str()).collect();
        assert_eq!(spots, want);
        let mut links = vec![];
        vectorcraft_doc::swatches::visit_node_paints(&d.symbols[0].art, &mut |paint| {
            if let Paint::Solid { swatch: Some(link), .. } = paint {
                links.push(link.clone());
            }
        });
        assert_eq!(links.iter().map(String::as_str).collect::<Vec<_>>(), want[want.len() - 1..]);
    }
}

/// A separated image of a placed PDF in a symbol library names its plate after the swatch its ink gets
/// beside the page's swatch of that name in another color, also when the ink's name is as long as a
/// plate's can be.
#[test]
fn an_ai_symbol_librarys_separated_image_names_its_plate_after_its_swatch() {
    use super::ai::tests::{placed_pdf, separated_image_pdf_in};
    use vectorcraft_color::{Color, Paint, Swatch};
    use vectorcraft_doc::separated::MAX_NAME;

    let long = "x".repeat(MAX_NAME);
    for (ink, number) in [("Harbor", "Harbor 2".to_string()), (long.as_str(), super::ai::plates::numbered(&long, 2))] {
        let defs = symbol_def("Placed", &placed_pdf(&separated_image_pdf_in(ink), -8154.5, 8256.5), 5);
        let library = format!(
            "%!PS-Adobe-3.0 \n%%BoundingBox: 0 0 100 100\n%%BeginSetup\n%AI3_TemplateBox: 50 50 50 50\n%AI5_Begin_NonPrinting\n{defs}%AI5_End_NonPrinting--\n%%EndSetup\n%%PageTrailer\n%%Trailer\n"
        );
        let mut page = pdf_part(10.0, 86.0);
        page.swatches.push(Swatch { name: ink.into(), paint: Paint::solid(Color::cmyk(1.0, 0.0, 0.0, 0.0)), global: true, spot: true });
        let (d, warnings, _) = crate::layered_ai(&private(&library), page, vec![], false, true, 1.0).unwrap();
        assert_eq!(symbol_names(&d), ["Placed"], "{warnings:?}");
        let spots: Vec<&str> = d.swatches_iter().filter(|s| s.spot).map(|s| s.name.as_str()).collect();
        assert_eq!(spots, [ink, number.as_str()]);
        let mut plates = vec![];
        d.visit_images(|_, image| plates.extend(d.images[&image.key].spot_plates().into_iter().map(|(name, _)| name)));
        assert_eq!(plates, [number]);
    }
}

/// The export type (1 Graphic, any other number Movie Clip) and 9-slice guides of each symbol, in
/// a file with layers and in a library: guides that are off are left out even with a grid, and
/// guides that are on without a usable grid are left out with a warning, a grid with text in place
/// of a guide included, whose other numbers make usable guides. A 4 pt wide symbol's guides 1 pt in
/// from its edges are a quarter in.
#[test]
fn the_export_type_and_nine_slice_guides_of_symbols_are_read() {
    use vectorcraft_doc::{SymbolExportType, SymbolNineSlice};
    let grid = |numbers: &str| format!("%_{numbers} /RealMatrix\n%_ (AI13Pattern9SliceScalingGridKey) ,\n");
    let on = "%_1 /Bool (AI13PatternEnableGuides) ,\n";
    let off = "%_0 /Bool (AI13PatternEnableGuides) ,\n";
    let kind = |number: u32| format!("%_{number} /Int (AI13PatternExportType) ,\n");
    let cases = [
        ("On", format!("{on}{}{}", kind(1), grid("1 3 3 1 0 0")), SymbolExportType::Graphic, Some(SymbolNineSlice::default())),
        ("Off", format!("{off}{}{}", kind(2), grid("1 3 3 1 0 0")), SymbolExportType::MovieClip, None),
        ("Unknown", kind(3), SymbolExportType::MovieClip, None),
        ("Bare", String::new(), SymbolExportType::MovieClip, None),
    ];
    let bad = [
        ("Missing", on.to_string()),
        ("Short", format!("{on}{}", grid("1 3 3"))),
        ("Crossed", format!("{on}{}", grid("3 1 1 3 0 0"))),
        ("Worded", format!("{on}{}", grid("1 (x) 3 3 1 0"))),
    ];
    let define =
        |name: &str, options: &str| symbol_def(name, &symbol_square(-2.0, -2.0, 2.0, 2.0), 5).replacen("%_;\n", &format!("{options}%_;\n"), 1);
    let good: String = cases.iter().map(|(name, options, ..)| define(name, options)).collect();
    let unusable: String = bad.iter().map(|(name, options)| define(name, options)).collect();
    for (library, defs, warns) in [
        (true, good.clone(), false),
        (false, good.clone(), false),
        (true, format!("{good}{unusable}"), true),
        (false, format!("{good}{unusable}"), true),
    ] {
        let setup = format!("%AI5_Begin_NonPrinting\n{defs}%AI5_End_NonPrinting--\n");
        let text = if library {
            symbol_library().replace(&symbol_defs(), &setup)
        } else {
            native(&format!("{setup}{}", layer("Art", true, &square(10, 10))))
        };
        let (d, warnings, read) = crate::layered_ai(&private(&text), pdf_part(10.0, 86.0), vec![], false, true, 1.0).unwrap();
        assert_eq!(read, !library, "{warnings:?}");
        for (name, _, export_type, guides) in &cases {
            assert!(symbol_names(&d).contains(name), "{name}: {warnings:?}");
            assert_eq!((d.symbol_export_type(name), d.symbol_nine_slice(name)), (*export_type, *guides), "{name}, library: {library}");
        }
        for (name, _) in &bad {
            assert_eq!(d.symbol_nine_slice(name), None, "{name}, library: {library}");
        }
        assert_eq!(warnings.iter().any(|w| w == crate::symbol_guides::UNREAD), warns, "library: {library}, {warnings:?}");
    }
}

/// An EPS whose editing copy has symbols and no layers comes in as its page with those symbols.
#[test]
fn an_eps_without_layers_keeps_its_symbols() {
    let r = import(&eps(&page_square(50, 50), &symbol_library())).unwrap();
    assert_eq!(symbol_names(&r.document), ["Bar", "Masked", "Dot"], "{:?}", r.warnings);
}

/// A text object of story `story` in an area frame, the rectangle `x0 y0 x1 y1` of a symbol's space,
/// its frame's art ending with `An`, which sets no geometry.
pub(super) fn symbol_area_object(story: u32, (x0, y0, x1, y1): (f64, f64, f64, f64)) -> String {
    format!(
        "/AI11Text :\n0 /FreeUndo ,\n0 /FrameIndex ,\n{story} /StoryIndex ,\n/Art :\nX=\n{x0} {y0} m\n{x1} {y0} L\n{x1} {y1} L\n{x0} {y1} L\n{x0} {y0} L\nn\n1 An\nX+\n; /ConfiningPath ,\n2 /TextAntialiasing ,\n;\n"
    )
}

/// The text document of the symbols' type: "Point" (8 pt point type at (5, 12) of the symbol's
/// space, the canvas's) and "Area type" (in the area frame 10 20 50 40 there). If `with_notes`
/// is true, the document also holds the layer's "Notes" story.
fn symbol_text_document(with_notes: bool) -> String {
    let point = "<< /0 << /0 [ 0 0 ] /2 << /2 [ 1 0 0 1 5 12 ] >> >> >>".to_string();
    let corners = [(10.0, 20.0), (10.0, 40.0), (50.0, 40.0), (50.0, 20.0), (10.0, 20.0)];
    let segments: Vec<String> =
        corners.windows(2).map(|w| format!("{} {} {} {} {} {} {} {}", w[0].0, w[0].1, w[0].0, w[0].1, w[1].0, w[1].1, w[1].0, w[1].1)).collect();
    let area = format!("<< /0 << /0 [ 0 0 ] /1 << /0 [ {} ] >> /2 << /0 1 >> >> >>", segments.join(" "));
    let mut frames = vec![point, area];
    let mut stories = vec![story("Point\\r", &[0], "/0 0", "/1 8.0"), story("Area type\\r", &[1], "/0 0", "/1 8.0")];
    if with_notes {
        frames.push("<< /0 << /0 [ 0 0 ] /2 << /2 [ 1 0 0 1 8200 8180 ] >> >> >>".to_string());
        stories.push(story("Notes\\r", &[2], "/0 0", "/1 8.0"));
    }
    document_of(&frames, &stories)
}

/// The symbols Tag (a square with point type and area type, [`symbol_text_document`]'s stories 0
/// and 1) and Outer (a bar with an instance of Tag), and a plain Dot.
fn typed_symbol_defs() -> String {
    let tag = symbol_square(-2.0, -2.0, 2.0, 2.0) + &text_object(0) + &symbol_area_object(1, (10.0, 20.0, 50.0, 40.0));
    // In a symbol's art an instance's matrix is written about the canvas point of art space's
    // origin, (8141.5, 8241.5): this one places Tag as it is.
    let outer =
        symbol_square(-6.0, -1.0, 6.0, 1.0) + "/SymbolInstance :\n(Tag) /SymbolRef ,\n1 0 0 -1 -8141.5 8241.5 /RTransformMatrix\n;\n9 () XW\n";
    let defs = symbol_def("Tag", &tag, 5) + &symbol_def("Outer", &outer, 5) + &symbol_def("Dot", &symbol_square(-2.0, -2.0, 2.0, 2.0), 1);
    format!("%AI5_Begin_NonPrinting\n{defs}%AI5_End_NonPrinting--\n")
}

/// The text objects in `n`, in order.
fn symbol_texts(n: &Node, out: &mut Vec<vectorcraft_doc::TextObject>) {
    if let NodeKind::Text(t) = &n.kind {
        out.push((**t).clone());
    }
    for c in n.children().into_iter().flatten() {
        symbol_texts(c, out);
    }
}

/// Type in a symbol's art comes in as type in the symbol, made from the text document in the
/// symbol's space: point type where its story puts it, area type in its frame. The symbol and one
/// that holds an instance of it are kept, and the file comes in from its layers.
#[test]
fn type_in_a_symbols_art_comes_in_in_the_symbol() {
    let layers = layer("Back", true, &square(10, 10))
        + &layer("Spare", false, "/SymbolInstance :\n(Outer) /SymbolRef ,\n1 0 0 -1 20 50 /RTransformMatrix\n;\n9 () XW\n");
    let art = native_with_text(&format!("{}{layers}", typed_symbol_defs()), &symbol_text_document(false));
    let r = import(&eps(&page_square(10, 10), &art)).unwrap();
    assert_eq!(names(&r.document), ["Back", "Spare"], "{:?}", r.warnings);
    assert!(!r.warnings.iter().any(|w| w.contains("layers weren't read")), "{:?}", r.warnings);
    assert_eq!(symbol_names(&r.document), ["Tag", "Outer", "Dot"], "{:?}", r.warnings);
    let mut texts = vec![];
    symbol_texts(&r.document.symbols[0].art, &mut texts);
    assert_eq!(texts.len(), 2, "{:?}", r.warnings);
    let (point, area) = (&texts[0], &texts[1]);
    assert_eq!(point.plain_text(), "Point");
    assert!(matches!(point.kind, vectorcraft_doc::TextKind::Point));
    let [.., e, f] = point.xf.as_coeffs();
    assert!((e - 5.0).abs() < 1e-6 && (f - 12.0).abs() < 1e-6, "{:?}", point.xf);
    assert_eq!(point.runs[0].style.size, 8.0);
    assert_eq!(area.plain_text(), "Area type");
    let vectorcraft_doc::TextKind::Area { frame } = &area.kind else { panic!("area type: {:?}", area.kind) };
    let b = area.xf.transform_rect_bbox(frame.bounds().unwrap());
    assert!((b.x0 - 10.0).abs() < 1e-6 && (b.y0 - 20.0).abs() < 1e-6 && (b.x1 - 50.0).abs() < 1e-6 && (b.y1 - 40.0).abs() < 1e-6, "{b:?}");
    // Outer still shows Tag.
    let mut outer = vec![];
    symbol_texts(&r.document.symbols[1].art, &mut outer);
    assert!(outer.is_empty());
    assert!(
        r.document.symbols[1].art.children().unwrap().iter().any(|n| matches!(&n.kind, NodeKind::SymbolInstance { symbol, .. } if symbol == "Tag"))
    );
    // Without a PDF part, the type is made the same way.
    let (d, notes) = crate::ai_alone(&private(&art)).unwrap();
    let mut alone = vec![];
    symbol_texts(&d.symbols[0].art, &mut alone);
    assert_eq!(alone.iter().map(|t| t.plain_text()).collect::<Vec<_>>(), ["Point", "Area type"], "{notes:?}");
    // With type asked for as outlines, that of symbols whose instances don't show stays type.
    let (d, w, read) = crate::layered_ai(&private(&art), pdf_part(10.0, 86.0), vec![], true, false, 1.0).unwrap();
    assert!(read, "{w:?}");
    assert_eq!(symbol_names(&d), ["Tag", "Outer", "Dot"], "{w:?}");
    let mut hidden = vec![];
    symbol_texts(&d.symbols[0].art, &mut hidden);
    assert_eq!(hidden.iter().map(|t| t.plain_text()).collect::<Vec<_>>(), ["Point", "Area type"], "{w:?}");
}

/// The definitions of [`typed_symbol_defs`] with one more, `more`, after them.
fn typed_symbol_defs_and(more: &str) -> String {
    typed_symbol_defs().replace("%AI5_End_NonPrinting--\n", &format!("{more}%AI5_End_NonPrinting--\n"))
}

/// The note in `warnings` that names the symbols left out for their type.
fn left_out_symbols(warnings: &[String]) -> Vec<&str> {
    warnings.iter().filter(|w| w.starts_with("symbols with type that wasn't made")).map(String::as_str).collect()
}

/// A symbol that no instance uses, with type of a story that the text document doesn't have, is left out
/// alone, with a note that names it: the layers and the other symbols come in, with a page and without.
#[test]
fn an_unused_symbol_whose_type_is_not_made_is_left_out_alone() {
    let defs = typed_symbol_defs_and(&symbol_def("Bad", &text_object(9), 5));
    let layers = layer("Back", true, &square(10, 10))
        + &layer("Spare", false, "/SymbolInstance :\n(Outer) /SymbolRef ,\n1 0 0 -1 20 50 /RTransformMatrix\n;\n9 () XW\n");
    let art = native_with_text(&format!("{defs}{layers}"), &symbol_text_document(false));
    let r = import(&eps(&page_square(10, 10), &art)).unwrap();
    let alone = crate::ai_alone(&private(&art)).unwrap();
    for (what, d, warnings) in [("with a page", &r.document, &r.warnings), ("without", &alone.0, &alone.1)] {
        assert_eq!(names(d), ["Back", "Spare"], "{what}: {warnings:?}");
        assert!(!warnings.iter().any(|w| w.contains("layers weren't read")), "{what}: {warnings:?}");
        assert_eq!(symbol_names(d), ["Tag", "Outer", "Dot"], "{what}: {warnings:?}");
        let mut texts = vec![];
        symbol_texts(&d.symbols[0].art, &mut texts);
        assert_eq!(texts.iter().map(|t| t.plain_text()).collect::<Vec<_>>(), ["Point", "Area type"], "{what}: {warnings:?}");
        let notes = left_out_symbols(warnings);
        assert_eq!(notes.len(), 1, "{what}: {warnings:?}");
        assert!(notes[0].ends_with("(Bad)") && crate::is_loss(notes[0]), "{what}: {warnings:?}");
    }
}

/// An instance of a symbol whose type isn't made comes in as the page's art in the box of the symbol's
/// art, its text frame included, and an instance of a good symbol beside it stays one. Where the text
/// document doesn't say where the symbol's type is, the layers aren't read.
#[test]
fn an_instance_of_a_symbol_whose_type_is_not_made_comes_in_as_the_pages_art() {
    let instances = placed_symbol("Bad", 20, 50) + &placed_symbol("Good", 80, 20);
    let red = |x: u32, y: u32| page_square(x, y).replace("0 0 1 0 setcmykcolor", "0 1 1 0 setcmykcolor");
    let page = format!(
        "{} {} 0 0 0 1 setcmykcolor /Helvetica findfont 8 scalefont setfont 30 23 moveto (A story) show {}",
        page_square(10, 80),
        red(18, 48),
        red(78, 18)
    );
    for (what, text, read) in [("a frame", symbol_area_object(0, (10.0, 20.0, 50.0, 40.0)), true), ("a missing story", text_object(9), false)] {
        let r = import(&eps(&page, &native_with_a_bad_symbol(&text, 2.0, &instances))).unwrap();
        let unread = r.warnings.iter().any(|w| w.contains("layers weren't read") && w.contains("symbol holds type"));
        assert_eq!(unread, !read, "{what}: {:?}", r.warnings);
        assert_eq!(symbol_names(&r.document), ["Good"], "{what}: {:?}", r.warnings);
        if !read {
            continue;
        }
        assert_eq!(names(&r.document), ["Art"], "{:?}", r.warnings);
        let notes = left_out_symbols(&r.warnings);
        assert_eq!(notes.len(), 1, "{:?}", r.warnings);
        assert!(notes[0].ends_with("(Bad)"), "{:?}", r.warnings);
        assert!(r.warnings.iter().any(|w| w.contains("symbols (1)") && w.contains("they came in as the page's art")), "{:?}", r.warnings);
        let mut texts = vec![];
        symbol_texts(&r.document.layers[0], &mut texts);
        assert_eq!(texts.iter().map(|t| t.plain_text()).collect::<Vec<_>>(), ["A story"], "{:?}", r.warnings);
        let objects = r.document.layers[0].children().unwrap();
        assert_eq!(objects.len(), 3, "{:?}", r.warnings);
        assert!(matches!(&objects[2].kind, NodeKind::SymbolInstance { symbol, .. } if symbol == "Good"), "{:?}", objects[2].kind);
        // The square and the line of type of the page, each once.
        let (mut squares, mut lines) = (0, 0);
        objects[1].walk(&mut |n| match n.kind {
            NodeKind::Path { .. } => squares += 1,
            NodeKind::Text(_) => lines += 1,
            _ => {}
        });
        assert_eq!((squares, lines), (1, 1), "{:?}", r.warnings);
    }
}

/// An instance of the symbol `name` at (`x`, `y`) in the art.
fn placed_symbol(name: &str, x: u32, y: u32) -> String {
    format!("/SymbolInstance :\n({name}) /SymbolRef ,\n1 0 0 -1 {x} {y} /RTransformMatrix\n;\n9 () XW\n")
}

/// Layers with the art `body` after a yellow square, and the symbols Bad, whose `text` isn't made, and
/// Good, a bar of `half` points to each side. The text document's only story flows through two frames, so
/// its type isn't made in a symbol.
fn native_with_a_bad_symbol(text: &str, half: f64, body: &str) -> String {
    let frames = [area_frame(10.0, 20.0, 50.0, 40.0), area_frame(50.0, 60.0, 80.0, 80.0)];
    let doc = document_of(&frames, &[story("A story\\r", &[0, 1], "/0 0", "/1 8.0")]);
    let bad = symbol_square(-2.0, -2.0, 2.0, 2.0) + text;
    let defs = symbol_def("Bad", &bad, 5) + &symbol_def("Good", &symbol_square(-half, -2.0, half, 2.0), 5);
    let layers = layer("Art", true, &format!("{}\n{body}", square(10, 80)));
    native_with_text(&format!("%AI5_Begin_NonPrinting\n{defs}%AI5_End_NonPrinting--\n{layers}"), &doc)
}

/// An instance of a good symbol stays one in a group without a look, whether or not its transparency is
/// written, with an instance of a bad one, which alone comes in as the page's art. Where the good one's
/// art reaches into the bad one's box, the page's art in the box can be of either, and the layers aren't
/// read.
#[test]
fn a_good_symbol_stays_beside_a_bad_one_unless_their_art_meets() {
    let red = |x: u32, y: u32| page_square(x, y).replace("0 0 1 0 setcmykcolor", "0 1 1 0 setcmykcolor");
    let text = symbol_area_object(0, (10.0, 20.0, 50.0, 40.0));
    let written = "0 1 0 0 0 Xy\n0 0 Xd\n6 () XW\n";
    for (what, (x, y), state, read) in
        [("apart", (80, 20), "", true), ("apart, written", (80, 20), written, true), ("meeting", (70, 28), written, false)]
    {
        let members = placed_symbol("Bad", 20, 50) + &placed_symbol("Good", x, y);
        let art = native_with_a_bad_symbol(&text, 2.0, &format!("0 Ae\nu\n{members}U\n{state}"));
        let page = format!("{} {} {}", page_square(10, 80), red(18, 48), red(x - 2, y - 2));
        let r = import(&eps(&page, &art)).unwrap();
        let unread = r.warnings.iter().any(|w| w.contains("layers weren't read") && w.contains("symbol holds type"));
        assert_eq!(unread, !read, "{what}: {:?}", r.warnings);
        assert_eq!(symbol_names(&r.document), ["Good"], "{what}: {:?}", r.warnings);
        if read {
            let group = &r.document.layers[0].children().unwrap()[1];
            let members = group.children().unwrap();
            assert_eq!(members.len(), 2, "{:?}", r.warnings);
            assert!(matches!(members[0].kind, NodeKind::Group { .. }), "the page's art: {:?}", members[0].kind);
            assert!(matches!(&members[1].kind, NodeKind::SymbolInstance { symbol, .. } if symbol == "Good"), "{:?}", members[1].kind);
        }
    }
}

/// An instance in a group at no opacity draws nothing on the page, so its symbol is left out even where
/// the text document doesn't say where its type is.
#[test]
fn an_instance_at_no_opacity_of_a_bad_symbol_needs_no_page_art() {
    let group = format!("0 Ae\nu\n{}U\n0 0 0 0 0 Xy\n0 0 Xd\n6 () XW\n", placed_symbol("Bad", 20, 50));
    let r = import(&eps(&page_square(10, 80), &native_with_a_bad_symbol(&text_object(9), 2.0, &group))).unwrap();
    assert_eq!(names(&r.document), ["Art"], "{:?}", r.warnings);
    assert_eq!(symbol_names(&r.document), ["Good"], "{:?}", r.warnings);
    assert_eq!(left_out_symbols(&r.warnings).len(), 1, "{:?}", r.warnings);
    let mut instances = 0;
    r.document.layers[0].walk(&mut |n| instances += usize::from(matches!(n.kind, NodeKind::SymbolInstance { .. })));
    assert_eq!(instances, 0, "{:?}", r.warnings);
}

/// The page has no art of a layer that shows and doesn't print, so a bad symbol is left out where only
/// such a layer has an instance of it, and the layers are read.
#[test]
fn an_instance_of_a_bad_symbol_on_a_layer_that_does_not_print_needs_no_page_art() {
    let notes = layer("Notes", true, &placed_symbol("Bad", 20, 50)).replace("1 1 1 1 0 0 1 0 79", "1 1 1 0 0 0 1 0 79");
    let art = native_with_a_bad_symbol(&text_object(9), 2.0, "").replacen("%AI5_BeginLayer", &format!("{notes}%AI5_BeginLayer"), 1);
    let (d, w, read) = crate::layered_ai(&private(&art), pdf_part(10.0, 16.0), vec![], false, false, 1.0).unwrap();
    assert!(read, "{w:?}");
    assert_eq!(names(&d), ["Notes", "Art"], "{w:?}");
    assert!(matches!(d.layers[0].kind, NodeKind::Layer { printable: false, .. }), "{w:?}");
    assert_eq!(d.layers[0].children().map(|c| c.len()), Some(0), "{w:?}");
    assert_eq!(symbol_names(&d), ["Good"], "{w:?}");
    assert_eq!(left_out_symbols(&w).len(), 1, "{w:?}");
}

/// A group at half opacity with an instance of a bad symbol comes in whole as the page's art, that of a
/// good symbol in it included, which reaches past the bad one's box.
#[test]
fn a_faded_group_with_a_bad_symbol_takes_the_page_art_of_the_good_one_too() {
    let members = placed_symbol("Bad", 20, 50) + &placed_symbol("Good", 80, 20);
    let group = format!("0 Ae\nu\n{members}U\n0 0.5 0 0 0 Xy\n0 0 Xd\n6 () XW\n");
    let art = native_with_a_bad_symbol(&symbol_area_object(0, (10.0, 20.0, 50.0, 40.0)), 15.0, &group);
    let mut page = pdf_part(10.0, 16.0);
    let drawn = [(18.0, 48.0, 22.0, 52.0), (65.0, 78.0, 95.0, 82.0)].map(|(x0, y0, x1, y1)| {
        let mut bar = pdf_part(10.0, 16.0).layers[0].children().unwrap()[0].as_ref().clone();
        bar.id = page.alloc_id();
        let NodeKind::Path { path, .. } = &mut bar.kind else { panic!("a path: {:?}", bar.kind) };
        *path = craft_geom::shapes::rectangle(craft_geom::Rect::new(x0, y0, x1, y1));
        std::sync::Arc::new(bar)
    });
    let mut faded = Node::group(page.alloc_id(), drawn.to_vec());
    faded.opacity = 0.5;
    let front = page.layers[0].id;
    page.insert(Some(front), 1, faded).unwrap();
    let (d, w, read) = crate::layered_ai(&private(&art), page, vec![], false, false, 1.0).unwrap();
    assert!(read, "{w:?}");
    assert_eq!(names(&d), ["Art"], "{w:?}");
    let (mut paths, mut instances) = (0, 0);
    d.layers[0].children().unwrap()[1].walk(&mut |n| match n.kind {
        NodeKind::Path { .. } => paths += 1,
        NodeKind::SymbolInstance { .. } => instances += 1,
        _ => {}
    });
    assert_eq!((paths, instances), (2, 0), "{w:?}");
}

/// A yellow bar of `page`, a page made by [`pdf_part`], that isn't on it yet.
fn page_bar(page: &mut Document, (x0, y0, x1, y1): (f64, f64, f64, f64)) -> Node {
    let mut bar = page.layers[0].children().unwrap()[0].as_ref().clone();
    bar.id = page.alloc_id();
    let NodeKind::Path { path, .. } = &mut bar.kind else { panic!("a path: {:?}", bar.kind) };
    *path = craft_geom::shapes::rectangle(craft_geom::Rect::new(x0, y0, x1, y1));
    bar
}

/// A multi-layer mask over an instance of a bad symbol and a path whose pattern the file doesn't have
/// comes in whole as the page's art, which its clipping group holds, with the reason for each. The square
/// outside of the mask stays the layers'. So does it with the two in a group inside the mask.
#[test]
fn a_clipping_group_with_a_bad_symbol_and_another_unread_object_is_replaced_once() {
    let pattern = format!("(Absent) 0 0 1 1 0 0 0 0 0 [1 0 0 1 0 0] p\n{}\n", square_path(80, 20));
    let members = pattern + &placed_symbol("Bad", 20, 50);
    for (what, members) in [("on the layer", members.clone()), ("in a group", format!("u\n{members}U\n"))] {
        let masked = format!("Mb\n12 5 m\n95 5 L\n95 60 L\n12 60 L\n12 5 L\nh\nW\nn\nMd\n{members}MB\n");
        let art = native_with_a_bad_symbol(&symbol_area_object(0, (10.0, 20.0, 50.0, 40.0)), 2.0, &masked);
        let mut page = pdf_part(10.0, 16.0);
        let [mut clip, dot, tile] =
            [(12.0, 40.0, 95.0, 95.0), (18.0, 48.0, 22.0, 52.0), (80.0, 76.0, 84.0, 80.0)].map(|bar| page_bar(&mut page, bar));
        let NodeKind::Path { clipping, .. } = &mut clip.kind else { panic!("a path: {:?}", clip.kind) };
        *clipping = true;
        clip.appearance = vectorcraft_doc::Appearance::default().into();
        let mut group = Node::group(page.alloc_id(), vec![Arc::new(clip), Arc::new(dot), Arc::new(tile)]);
        let NodeKind::Group { clip, .. } = &mut group.kind else { panic!("a group: {:?}", group.kind) };
        *clip = true;
        let front = page.layers[0].id;
        page.insert(Some(front), 1, group).unwrap();
        let (d, w, read) = crate::layered_ai(&private(&art), page, vec![], false, false, 1.0).unwrap();
        assert!(read, "{what}: {w:?}");
        assert_eq!(names(&d), ["Art"], "{what}: {w:?}");
        assert_eq!(symbol_names(&d), ["Good"], "{what}: {w:?}");
        for reason in ["pattern fills (1)", "symbols (1)"] {
            assert_eq!(w.iter().map(|w| w.matches(reason).count()).sum::<usize>(), 1, "{what}, {reason}: {w:?}");
        }
        let objects = d.layers[0].children().unwrap();
        assert_eq!(objects.len(), 2, "{what}: {w:?}");
        assert!(matches!(objects[0].kind, NodeKind::Path { .. }), "{what}: {:?}", objects[0].kind);
        let (mut clips, mut paths, mut instances) = (0, 0, 0);
        objects[1].walk(&mut |n| match n.kind {
            NodeKind::Path { clipping: true, .. } => clips += 1,
            NodeKind::Path { .. } => paths += 1,
            NodeKind::SymbolInstance { .. } => instances += 1,
            _ => {}
        });
        assert_eq!((clips, paths, instances), (1, 2, 0), "{what}: {w:?}");
    }
}

/// With type asked for as outlines, a dynamic symbol whose instances all hide its type, at no opacity or
/// without paint, keeps its type and its instances. One instance that shows the type, for want of an
/// override or with one that leaves it on, has the symbol left out.
#[test]
fn a_dynamic_symbol_whose_instances_hide_its_type_stays_with_type_asked_for_as_outlines() {
    use vectorcraft_color::{Color, Paint};
    use vectorcraft_doc::SymbolOverride;
    let on_type = |change: SymbolOverride| SymbolOverride { path: vec![1], ..change };
    let clear = on_type(SymbolOverride { opacity: Some(0.0), ..Default::default() });
    let half = on_type(SymbolOverride { opacity: Some(0.5), ..Default::default() });
    let unfilled = on_type(SymbolOverride { fill: Some(Paint::None), ..Default::default() });
    let outlined = on_type(SymbolOverride { stroke: Some(Paint::solid(Color::BLACK)), ..unfilled.clone() });
    let placed = |x: u32, change: &Option<SymbolOverride>| {
        let instance = placed_symbol("Label", x, 50);
        let Some(change) = change else { return instance };
        let hex: String = serde_json::to_vec(&[change]).unwrap().iter().map(|b| format!("{b:02x}")).collect();
        format!("{instance}%_/ArtDictionary :\n%_({hex}) /String ({}) ,\n%_;\n%_\n", crate::ai_editing::OVERRIDES_KEY)
    };
    let yellow = symbol_square(-2.0, -2.0, 2.0, 2.0).replace("0 1 1 0 1 0 0 Xa", "0 0 1 0 k");
    let label = symbol_def("Label", &(yellow + &text_object(0)), 5).replace("%_5 /Int", "%_1 /Bool (AI19SymbolAppearanceOverride) ,\n%_5 /Int");
    for (what, first, second, stays) in [
        ("both clear", Some(&clear), Some(&clear), true),
        ("clear and unpainted", Some(&clear), Some(&unfilled), true),
        ("one with no override", Some(&clear), None, false),
        ("one at half opacity", Some(&clear), Some(&half), false),
        ("one with a stroke for its fill", Some(&clear), Some(&outlined), false),
        ("no overrides", None, None, false),
    ] {
        let (first, second) = (first.cloned(), second.cloned());
        let layers = layer("Art", true, &format!("{}\n{}{}", square(10, 10), placed(20, &first), placed(60, &second)));
        let art = native_with_text(&format!("{}{layers}", typed_symbol_defs_and(&label)), &symbol_text_document(false));
        // The square of each instance, and the outlines of "Point" where it shows.
        let mut page = pdf_part(10.0, 86.0);
        let front = page.layers[0].id;
        for (x, change) in [(20.0, &first), (60.0, &second)] {
            let shows = change.as_ref().is_none_or(|c| *c == half || *c == outlined);
            let drawn = [Some((x - 2.0, 48.0, x + 2.0, 52.0)), shows.then_some((x + 7.0, 57.0, x + 20.0, 61.0))];
            for bar in drawn.into_iter().flatten() {
                let bar = page_bar(&mut page, bar);
                page.insert(Some(front), usize::MAX, bar).unwrap();
            }
        }
        let (d, w, read) = crate::layered_ai(&private(&art), page, vec![], true, false, 1.0).unwrap();
        assert!(read, "{what}: {w:?}");
        assert_eq!(symbol_names(&d).contains(&"Label"), stays, "{what}: {w:?}");
        assert_eq!(left_out_symbols(&w).len(), usize::from(!stays), "{what}: {w:?}");
        let objects = d.layers[0].children().unwrap();
        assert_eq!(objects.len(), 3, "{what}: {w:?}");
        let instances = objects.iter().filter(|n| matches!(n.kind, NodeKind::SymbolInstance { .. })).count();
        assert_eq!(instances, if stays { 2 } else { 0 }, "{what}: {w:?}");
        if stays {
            let mut texts = vec![];
            symbol_texts(&d.symbols.iter().find(|s| s.name == "Label").unwrap().art, &mut texts);
            assert_eq!(texts.iter().map(|t| t.plain_text()).collect::<Vec<_>>(), ["Point"], "{what}: {w:?}");
        }
    }
}

/// A text object of a dynamic symbol whose story is blank leaves an empty group, so the overrides of an
/// instance, which name objects by their places, are on the type after it.
#[test]
fn blank_type_in_a_dynamic_symbol_keeps_its_place() {
    let frames = ["<< /0 << /0 [ 0 0 ] /2 << /2 [ 1 0 0 1 5 12 ] >> >> >>"; 2].map(String::from);
    let doc = document_of(&frames, &[story(" \\r", &[0], "/0 0", "/1 8.0"), story("Point\\r", &[1], "/0 0", "/1 8.0")]);
    let art = symbol_square(-2.0, -2.0, 2.0, 2.0) + &text_object(0) + &text_object(1);
    let fixed = symbol_def("Fixed", &art, 5);
    let dynamic = symbol_def("Dynamic", &art, 5).replace("%_5 /Int", "%_1 /Bool (AI19SymbolAppearanceOverride) ,\n%_5 /Int");
    let defs = format!("%AI5_Begin_NonPrinting\n{fixed}{dynamic}%AI5_End_NonPrinting--\n");
    let r = import(&eps(&page_square(10, 10), &native_with_text(&format!("{defs}{}", layer("Art", true, &square(10, 10))), &doc))).unwrap();
    assert_eq!(symbol_names(&r.document), ["Fixed", "Dynamic"], "{:?}", r.warnings);
    let kinds = |at: usize| -> Vec<String> {
        let kind = |n: &Arc<Node>| match &n.kind {
            NodeKind::Text(t) => t.plain_text(),
            NodeKind::Group { children, .. } => format!("a group of {}", children.len()),
            _ => "art".to_string(),
        };
        r.document.symbols[at].art.children().unwrap().iter().map(kind).collect()
    };
    assert_eq!(kinds(0), ["art", "Point"], "{:?}", r.warnings);
    assert_eq!(kinds(1), ["art", "a group of 0", "Point"], "{:?}", r.warnings);
}

/// With type asked for as outlines, an instance that shows of a symbol with type comes in as the page's
/// outlines, and the symbol goes, with one that holds an instance of it. A symbol with type that no
/// instance uses keeps it as type, and one whose type is hidden or at no opacity keeps its instances.
#[test]
fn symbols_with_type_asked_for_as_outlines_are_left_out_where_they_show() {
    let yellow = symbol_square(-2.0, -2.0, 2.0, 2.0).replace("0 1 1 0 1 0 0 Xa", "0 0 1 0 k");
    let clear = format!("0 Ae\nu\n{}U\n0 0 0 0 0 Xy\n0 0 Xd\n6 () XW\n", text_object(0));
    let quiet = yellow + &format!("1 Xw\n{}0 Xw\n{clear}", text_object(0));
    let defs = typed_symbol_defs_and(&(symbol_def("Label", &text_object(0), 5) + &symbol_def("Quiet", &quiet, 5)));
    let layers = layer("Art", true, &format!("{}\n{}{}", square(10, 10), placed_symbol("Tag", 20, 50), placed_symbol("Quiet", 90, 90)));
    let art = native_with_text(&format!("{defs}{layers}"), &symbol_text_document(false));
    // The square of Tag, outlines where its "Point" and its "Area type" draw, and the square of Quiet.
    let mut pdf = pdf_part(10.0, 86.0);
    let front = pdf.layers[0].id;
    let drawn = [(18.0, 48.0, 22.0, 52.0), (27.0, 57.0, 40.0, 61.0), (31.0, 72.0, 60.0, 78.0), (88.0, 8.0, 92.0, 12.0)];
    for (i, (x0, y0, x1, y1)) in drawn.into_iter().enumerate() {
        let mut outline = pdf_part(10.0, 86.0).layers[0].children().unwrap()[0].as_ref().clone();
        outline.id = pdf.alloc_id();
        let NodeKind::Path { path, .. } = &mut outline.kind else { panic!("a path: {:?}", outline.kind) };
        *path = craft_geom::shapes::rectangle(craft_geom::Rect::new(x0, y0, x1, y1));
        pdf.insert(Some(front), i + 1, outline).unwrap();
    }
    let (d, w, read) = crate::layered_ai(&private(&art), pdf, vec![], true, false, 1.0).unwrap();
    assert!(read, "{w:?}");
    assert_eq!(names(&d), ["Art"], "{w:?}");
    assert_eq!(symbol_names(&d), ["Dot", "Label", "Quiet"], "{w:?}");
    let mut texts = vec![];
    symbol_texts(&d.symbols[1].art, &mut texts);
    assert_eq!(texts.iter().map(|t| t.plain_text()).collect::<Vec<_>>(), ["Point"], "{w:?}");
    let objects = d.layers[0].children().unwrap();
    assert_eq!(objects.len(), 3, "{w:?}");
    assert_eq!(objects[1].children().map(|c| c.len()), Some(3), "{w:?}");
    assert!(matches!(&objects[2].kind, NodeKind::SymbolInstance { symbol, .. } if symbol == "Quiet"), "{:?}", objects[2].kind);
    let notes = left_out_symbols(&w);
    assert_eq!(notes.len(), 1, "{w:?}");
    assert!(notes[0].ends_with("(Outer, Tag)"), "{w:?}");
}

/// The name of a text slot in a symbol's art goes on the text made for that slot.
#[test]
fn named_text_in_a_symbols_art_keeps_its_name() {
    let point = text_object(0);
    let dictionary = "%_/ArtDictionary :\n%_(Point label) /String (AIArtName) ,\n%_;\n";
    let defs = typed_symbol_defs().replace(&point, &format!("{point}{dictionary}"));
    let layers = layer("Back", true, &square(10, 10));
    let art = native_with_text(&format!("{defs}{layers}"), &symbol_text_document(false));
    let r = import(&eps(&page_square(10, 10), &art)).unwrap();
    let tag = r.document.symbols.iter().find(|s| s.name == "Tag").unwrap();
    let point = tag.art.children().unwrap().iter().find(|n| matches!(&n.kind, NodeKind::Text(t) if t.plain_text() == "Point")).unwrap();
    assert_eq!(point.name.as_deref(), Some("Point label"), "{:?}", r.warnings);
}

/// An unused symbol that holds the first frame of a threaded story is left out, and the story's later
/// frame on a layer, which shows what doesn't fit in the first, is left without type.
#[test]
fn a_symbol_holding_the_first_frame_of_a_thread_is_left_out() {
    let frames = [area_frame(10.0, 20.0, 50.0, 40.0), area_frame(50.0, 60.0, 80.0, 80.0)];
    let doc = document_of(&frames, &[story("A story in two frames\\r", &[0, 1], "/0 0", "/1 8.0")]);
    let first = symbol_area_object(0, (10.0, 20.0, 50.0, 40.0));
    let defs = format!("%AI5_Begin_NonPrinting\n{}%AI5_End_NonPrinting--\n", symbol_def("Tag", &first, 5));
    let layers = layer("Back", true, &square(10, 10)) + &layer("Spare", false, &frame_object(0, 1));
    let r = import(&eps(&page_square(10, 10), &native_with_text(&format!("{defs}{layers}"), &doc))).unwrap();
    assert_eq!(names(&r.document), ["Back", "Spare"], "{:?}", r.warnings);
    assert!(symbol_names(&r.document).is_empty(), "{:?}", r.warnings);
    assert!(all_texts(&r.document).is_empty(), "{:?}", r.warnings);
    assert!(r.warnings.iter().any(|w| w.starts_with("1 text objects")), "{:?}", r.warnings);
    let notes = left_out_symbols(&r.warnings);
    assert_eq!(notes.len(), 1, "{:?}", r.warnings);
    assert!(notes[0].ends_with("(Tag)"), "{:?}", r.warnings);
}

/// Shown page text matching a symbol instance lets the file open from its layers, including when
/// a hidden layer has its own text. Shown page text outside the instance triggers page fallback.
#[test]
fn page_type_where_an_instance_shows_its_symbols_type_is_that_type() {
    // The instance moves the symbol's space by (20, 50) on the page, y down: "Point" to (25, 38) of
    // the art, y up, and the frame of "Area type" to 30 10 70 30.
    let layers = layer("Art", true, &(square(10, 10) + "/SymbolInstance :\n(Outer) /SymbolRef ,\n1 0 0 -1 20 50 /RTransformMatrix\n;\n9 () XW\n"));
    let art = native_with_text(&format!("{}{layers}", typed_symbol_defs()), &symbol_text_document(false));
    let page = |area_y: f64| {
        format!(
            "{} 0 0 0 1 setcmykcolor /Helvetica findfont 8 scalefont setfont 25 38 moveto (Point) show 30 {area_y} moveto (Area type) show",
            page_square(10, 10)
        )
    };
    let r = import(&eps(&page(23.0), &art)).unwrap();
    assert_eq!(names(&r.document), ["Art"], "{:?}", r.warnings);
    assert!(all_texts(&r.document).is_empty(), "{:?}", r.warnings);
    assert_eq!(symbol_names(&r.document), ["Tag", "Outer", "Dot"], "{:?}", r.warnings);
    let r = import(&eps(&page(80.0), &art)).unwrap();
    assert!(r.warnings.iter().any(|w| w.contains("layers weren't read")), "{:?}", r.warnings);

    // The PDF part keeps the type of the hidden layer alongside the shown symbol type.
    let layers = layers + &layer("Spare", false, &text_object(2));
    let art = native_with_text(&format!("{}{layers}", typed_symbol_defs()), &symbol_text_document(true));
    let mut pdf = import(&eps(&page(23.0), &native(""))).unwrap().document;
    let spare = pdf.add_layer(Some("Spare"));
    pdf.node_mut(spare).unwrap().visible = false;
    let style = vectorcraft_doc::CharStyle { size: 8.0, ..Default::default() };
    let text = vectorcraft_doc::TextObject::point(craft_geom::Point::new(58.5, 38.5), "Notes", style);
    let text = Node::new(pdf.alloc_id(), NodeKind::Text(Box::new(text)));
    pdf.insert(Some(spare), 0, text).unwrap();
    let (d, warnings, read) = crate::layered_ai(&private(&art), pdf, vec![], false, false, 1.0).unwrap();
    assert!(read, "{warnings:?}");
    assert_eq!(names(&d), ["Art", "Spare"], "{warnings:?}");
    assert!(!d.layers[1].visible, "{warnings:?}");
    assert_eq!(text_of(&d.layers[1]).iter().map(|t| t.plain_text()).collect::<Vec<_>>(), ["Notes"], "{warnings:?}");
}

/// A layer's made type and a symbol instance both account for the text drawn on the page.
#[test]
fn page_type_of_a_symbol_instance_is_accounted_for_alongside_made_layer_type() {
    let instance = "/SymbolInstance :\n(Outer) /SymbolRef ,\n1 0 0 -1 20 50 /RTransformMatrix\n;\n9 () XW\n";
    let layers = layer("Art", true, &(square(10, 10) + instance + &text_object(2)));
    let art = native_with_text(&format!("{}{layers}", typed_symbol_defs()), &symbol_text_document(true));
    // The Notes anchor at (8200, 8180) on the canvas is (58.5, 61.5) in the art.
    let page = format!(
        "{} 0 0 0 1 setcmykcolor /Helvetica findfont 8 scalefont setfont \
         25 38 moveto (Point) show 30 23 moveto (Area type) show 58.5 61.5 moveto (Notes) show",
        page_square(10, 10)
    );
    let r = import(&eps(&page, &art)).unwrap();
    assert_eq!(names(&r.document), ["Art"], "{:?}", r.warnings);
    assert_eq!(text_of(&r.document.layers[0]).iter().map(|t| t.plain_text()).collect::<Vec<_>>(), ["Notes"]);
    assert!(!r.warnings.iter().any(|w| w.contains("layers weren't read") || w.contains("left out")), "{:?}", r.warnings);
}

/// The page supplies the type when a shown layer slot has no story in the text document and
/// a symbol instance also draws type on the page.
#[test]
fn page_type_of_a_symbol_instance_leaves_layers_unread_when_layer_type_is_not_made() {
    let instance = "/SymbolInstance :\n(Outer) /SymbolRef ,\n1 0 0 -1 20 50 /RTransformMatrix\n;\n9 () XW\n";
    let layers = layer("Art", true, &(square(10, 10) + instance + &text_object(9)));
    let art = native_with_text(&format!("{}{layers}", typed_symbol_defs()), &symbol_text_document(false));
    let page = format!(
        "{} 0 0 0 1 setcmykcolor /Helvetica findfont 8 scalefont setfont \
         25 38 moveto (Point) show 30 23 moveto (Area type) show",
        page_square(10, 10)
    );
    let r = import(&eps(&page, &art)).unwrap();
    assert!(r.warnings.iter().any(|w| w.contains("layers weren't read") && w.contains("share its page")), "{:?}", r.warnings);
}

/// Hidden page type drawn by a symbol instance can't supply an unmade hidden layer slot, even
/// when the text document makes every shown slot's type.
#[test]
fn hidden_page_type_of_a_symbol_instance_leaves_layers_unread_when_hidden_layer_type_is_not_made() {
    let instance = "/SymbolInstance :\n(Outer) /SymbolRef ,\n1 0 0 -1 20 50 /RTransformMatrix\n;\n9 () XW\n";
    let spare = layer("Spare", false, &(instance.to_string() + &text_object(9)));
    let style = vectorcraft_doc::CharStyle { size: 8.0, ..Default::default() };
    let text = |d: &mut Document, x, y, s| {
        let t = vectorcraft_doc::TextObject::point(craft_geom::Point::new(x, y), s, style.clone());
        Node::new(d.alloc_id(), NodeKind::Text(Box::new(t)))
    };
    // With made shown type, the hidden slot would be filled by the all-made path.
    for shown_type in [false, true] {
        let mut shown_art = square(10, 10);
        let mut pdf = pdf_part(10.0, 86.0);
        if shown_type {
            shown_art.push_str(&text_object(2));
            let front = pdf.layers[0].id;
            let notes = text(&mut pdf, 58.5, 38.5, "Notes");
            pdf.insert(Some(front), 1, notes).unwrap();
        }
        let hidden = pdf.add_layer(Some("Spare"));
        pdf.node_mut(hidden).unwrap().visible = false;
        // The instance puts the area frame at (30, 70) to (70, 90) on the PDF page.
        let area = text(&mut pdf, 30.0, 77.0, "Area type");
        pdf.insert(Some(hidden), 0, area).unwrap();
        let layers = layer("Art", true, &shown_art) + &spare;
        let art = native_with_text(&format!("{}{layers}", typed_symbol_defs()), &symbol_text_document(true));
        let (_, warnings, read) = crate::layered_ai(&private(&art), pdf, vec![], false, false, 1.0).unwrap();
        assert!(!read && warnings.iter().any(|w| w.contains("layers weren't read") && w.contains("share its page")), "{warnings:?}");
    }
}

/// Each text object of a symbol counts its story's length, before any type is made: a story the
/// symbols' text objects repeat past the import's limit leaves the layers unread, whether one symbol
/// repeats it or several that no instance uses.
#[test]
fn symbols_that_repeat_a_story_past_the_limit_leave_the_layers_unread() {
    let long = "a".repeat(1 << 20);
    let doc = document_of(&["<< /0 << /0 [ 0 0 ] /2 << /2 [ 1 0 0 1 5 12 ] >> >> >>".to_string()], &[story(&long, &[0], "/0 0", "/1 8.0")]);
    let several: String = (0..17).map(|i| symbol_def(&format!("Long{i}"), &text_object(0), 5)).collect();
    let layers = layer("Spare", false, "/SymbolInstance :\n(Long) /SymbolRef ,\n1 0 0 -1 20 50 /RTransformMatrix\n;\n9 () XW\n");
    for (what, defs, layers) in [
        ("one symbol", symbol_def("Long", &text_object(0).repeat(17), 5), layers),
        ("several symbols", several, layer("Back", true, &square(10, 10))),
    ] {
        let art = native_with_text(&format!("%AI5_Begin_NonPrinting\n{defs}%AI5_End_NonPrinting--\n{layers}"), &doc);
        let r = import(&eps(&page_square(10, 10), &art)).unwrap();
        assert!(r.warnings.iter().any(|w| w.contains("layers weren't read") && w.contains("too much text")), "{what}: {:?}", r.warnings);
    }
}

/// A square with an opacity mask of `art`.
pub(super) fn masked_by(art: &str) -> String {
    let art: String = art.lines().map(|l| format!("%_{l}\n")).collect();
    let end = "%_X+\n%_(Art) ,\n%_1 /Bool (Clipping) ,\n%_; (AI9_Mask) ,\n%_;\n";
    format!("{}\n%_/ArtDictionary :\n%_/Mask :\n%_X=\n{art}{end}", square(20, 20))
}

/// The type in the opacity masks of `d`'s layers, in order.
fn mask_texts(d: &Document) -> Vec<vectorcraft_doc::TextObject> {
    let mut out = vec![];
    for l in &d.layers {
        vectorcraft_doc::swatches::walk_with_masks(l, &mut |n| {
            if let Some(m) = n.extras().mask.as_deref() {
                symbol_texts(&m.art, &mut out);
            }
        });
    }
    out
}

/// Type in opacity masks comes in as type, made from the text document in the layers' space: point
/// type where its story puts it, area type in its frame. Its story is decoded once for all the
/// objects that name it.
#[test]
fn type_in_opacity_masks_comes_in_in_the_masks() {
    let frames = [point_frame(30.0, 40.0), area_frame(10.0, 20.0, 60.0, 40.0)];
    let stories = [story("Point\\r", &[0], "/0 0", "/1 8.0"), story("Area type\\r", &[1], "/0 0", "/1 8.0")];
    let doc = document_of(&frames, &stories);
    let spare = [masked_by(&text_object(0)), masked_by(&(text_object(1) + &text_object(0))), text_object(0)].concat();
    let art = native_with_text(&(layer("Back", true, &square(10, 10)) + &layer("Spare", false, &spare)), &doc);
    crate::import::ate::STORIES_DECODED.set(0);
    let r = import(&eps(&page_square(10, 10), &art)).unwrap();
    assert_eq!(names(&r.document), ["Back", "Spare"], "{:?}", r.warnings);
    assert_eq!(crate::import::ate::STORIES_DECODED.get(), 2);
    let texts = mask_texts(&r.document);
    assert_eq!(texts.iter().map(|t| t.plain_text()).collect::<Vec<_>>(), ["Point", "Area type", "Point"], "{:?}", r.warnings);
    let [.., x, y] = texts[0].xf.as_coeffs();
    // The art has y up on a page 100 high.
    assert!((x - 30.0).abs() < 1e-6 && (y - 60.0).abs() < 1e-6, "{:?}", texts[0].xf);
    let vectorcraft_doc::TextKind::Area { frame } = &texts[1].kind else { panic!("area type: {:?}", texts[1].kind) };
    let b = texts[1].xf.transform_rect_bbox(frame.bounds().unwrap());
    assert!((b.x0 - 10.0).abs() < 1e-6 && (b.y0 - 60.0).abs() < 1e-6 && (b.x1 - 60.0).abs() < 1e-6 && (b.y1 - 80.0).abs() < 1e-6, "{b:?}");
    // Without a page, the type is made the same way.
    let (d, notes) = crate::ai_alone(&private(&art)).unwrap();
    assert_eq!(mask_texts(&d).iter().map(|t| t.plain_text()).collect::<Vec<_>>(), ["Point", "Area type", "Point"], "{notes:?}");
}

/// Area type below a wrap object in an opacity mask's art, or in the art of a symbol that another symbol
/// holds an instance of, wraps around it as the same art on a layer does.
#[test]
fn area_type_in_masks_and_symbols_wraps_as_on_a_layer() {
    // In a symbol the frame is in the symbol's space: x and y as they are.
    let in_symbol = area_frame(10.0 - 8141.5, 8241.5 - 40.0, 50.0 - 8141.5, 8241.5 - 20.0);
    let frames = [area_frame(10.0, 20.0, 50.0, 40.0), area_frame(10.0, 20.0, 50.0, 40.0), in_symbol];
    let stories = [0, 1, 2].map(|i| story("Area type\\r", &[i], "/0 0", "/1 4.0"));
    let dict = "/ArtDictionary :\n3 /Real (AI11TextWrapOffset) ,\n0 /Bool (AI11TextWrapInvert) ,\n;\n";
    let after: String = dict.lines().map(|l| format!("%_{l}\n")).collect();
    let over = symbol_square(20.0, 28.0, 30.0, 32.0);
    let card = symbol_area_object(2, (10.0, 20.0, 50.0, 40.0)) + &over + &after;
    let outer =
        symbol_square(-6.0, -1.0, 6.0, 1.0) + "/SymbolInstance :\n(Card) /SymbolRef ,\n1 0 0 -1 -8141.5 8241.5 /RTransformMatrix\n;\n9 () XW\n";
    let defs = symbol_def("Card", &card, 5) + &symbol_def("Outer", &outer, 5);
    let body = [
        text_object(0) + &over + &after,
        masked_by(&(text_object(1) + &over + dict)),
        "/SymbolInstance :\n(Outer) /SymbolRef ,\n1 0 0 -1 20 50 /RTransformMatrix\n;\n9 () XW\n".to_string(),
    ];
    let art = format!("%AI5_Begin_NonPrinting\n{defs}%AI5_End_NonPrinting--\n{}", layer("Art", true, &body.concat()));
    let (d, notes) = crate::ai_alone(&private(&native_with_text(&art, &document_of(&frames, &stories)))).unwrap();
    assert_eq!(symbol_names(&d), ["Card", "Outer"], "{notes:?}");
    let in_mask = mask_texts(&d);
    let mut in_symbols = vec![];
    d.symbols.iter().for_each(|s| symbol_texts(&s.art, &mut in_symbols));
    let on_layer = text_of(&d.layers[0]);
    assert_eq!([on_layer.len(), in_mask.len(), in_symbols.len()], [1, 1, 1], "{notes:?}");
    for (what, t) in [("layer", on_layer[0]), ("mask", &in_mask[0]), ("symbol", &in_symbols[0])] {
        let vectorcraft_doc::TextKind::Area { frame } = &t.kind else { panic!("{what}: {:?}", t.kind) };
        assert_eq!(t.wrap.len(), 1, "{what}: {notes:?}");
        assert_eq!(t.wrap[0].wrap, vectorcraft_doc::TextWrap { offset: 3.0, invert: false }, "{what}");
        let [f, b] = [frame, &t.wrap[0].path].map(|p| t.xf.transform_rect_bbox(p.bounds().unwrap()));
        // The wrap object is in the middle of the frame's height, whichever way y goes.
        let apart = [b.x0 - f.x0 - 10.0, b.y0 - f.y0 - 8.0, f.x1 - b.x1 - 20.0, f.y1 - b.y1 - 8.0];
        assert!(apart.iter().fold(0.0f64, |m, d| m.max(d.abs())) < 1e-6, "{what}: {f:?} {b:?}");
    }
}

/// With type asked for as outlines, type in the opacity mask of an object that shows leaves the layers
/// unread, as only the page draws it. In the mask of a hidden object, or in a disabled mask, it doesn't.
#[test]
fn type_in_opacity_masks_asked_for_as_outlines_is_the_pages_where_it_shows() {
    let doc = document_of(&[point_frame(30.0, 40.0)], &[story("Point\\r", &[0], "/0 0", "/1 8.0")]);
    let masked = masked_by(&text_object(0));
    let disabled = masked.replace("(Clipping) ,\n", "(Clipping) ,\n%_1 /Bool (Disabled) ,\n");
    for (what, layers, unread) in [
        ("a shown object", layer("Art", true, &masked), true),
        ("a hidden object", layer("Back", true, &square(10, 10)) + &layer("Spare", false, &masked), false),
        ("a disabled mask", layer("Art", true, &disabled), false),
    ] {
        let art = native_with_text(&layers, &doc);
        let page = if what == "a hidden object" { pdf_part(10.0, 86.0) } else { pdf_part(20.0, 76.0) };
        let (d, w, read) = crate::layered_ai(&private(&art), page, vec![], true, false, 1.0).unwrap();
        assert_eq!(w.iter().any(|w| w.contains("come in as outlines")), unread, "{what}: {w:?}");
        assert_eq!(read, !unread, "{what}: {w:?}");
        assert_eq!(mask_texts(&d).len(), usize::from(!unread), "{what}: {w:?}");
    }
}

/// Type in opacity masks that the text document doesn't make (of a story it doesn't have, or a frame
/// of a threaded one) is left out with a note that counts it, the rest of the mask kept.
#[test]
fn type_in_opacity_masks_that_is_not_made_is_noted() {
    let frames = [area_frame(10.0, 20.0, 60.0, 40.0), area_frame(10.0, 50.0, 60.0, 80.0)];
    let doc = document_of(&frames, &[story("In two frames\\r", &[0, 1], "/0 0", "/1 8.0")]);
    let spare = masked_by(&(text_object(7) + &frame_object(0, 0) + &frame_object(0, 1) + "1 g\n" + &square_path(20, 20)));
    let art = native_with_text(&(layer("Back", true, &square(10, 10)) + &layer("Spare", false, &spare)), &doc);
    let r = import(&eps(&page_square(10, 10), &art)).unwrap();
    assert_eq!(names(&r.document), ["Back", "Spare"], "{:?}", r.warnings);
    assert!(r.warnings.iter().any(|w| w.starts_with("3 text objects")), "{:?}", r.warnings);
    assert!(mask_texts(&r.document).is_empty());
    let masked = &r.document.layers[1].children().unwrap()[0];
    let mut paths = 0;
    masked.extras().mask.as_ref().unwrap().art.walk(&mut |n| paths += usize::from(matches!(n.kind, NodeKind::Path { .. })));
    assert_eq!(paths, 1);
}

/// The painted frame of area type in an opacity mask masks with its type: as the type's own path, and
/// where the type gets a taller frame to show in, as a path of the file's size behind it.
#[test]
fn the_painted_frame_of_type_in_an_opacity_mask_masks_with_it() {
    for (at, own) in [([30.0, 50.0, 80.0, 70.0], true), ([30.0, 50.0, 80.0, 53.0], false)] {
        let masked = masked_by(&framed_object(0, 0, at, RED_FILL, "f"));
        let art = native_with_text(&layer("Art", true, &masked), &area_document("Framed", at));
        let (d, notes) = crate::ai_alone(&private(&art)).unwrap();
        assert_eq!(mask_texts(&d).iter().map(|t| t.plain_text()).collect::<Vec<_>>(), ["Framed"], "{at:?}: {notes:?}");
        let mask = d.layers[0].children().unwrap()[0].extras().mask.clone().expect("the mask");
        assert_eq!(matches!(mask.art.kind, NodeKind::Text(_)), own, "{at:?}: {:?}", mask.art);
        let mut painted = vec![];
        mask.art.walk(&mut |n| match n.kind {
            NodeKind::Path { .. } => painted.push(n.clone()),
            _ => painted.extend(n.type_path_shape()),
        });
        let [frame] = painted.as_slice() else { panic!("{at:?}: {painted:?}") };
        assert!(is_at(frame, at), "{at:?}: {frame:?}");
        assert_eq!(frame.appearance.fill_paint().color(), Some(vectorcraft_color::Color::rgb(1.0, 0.0, 0.0)), "{at:?}");
    }
}

/// Type in an opacity mask whose look drew only the type, in a style that isn't read, comes in with a
/// note that its other fills, strokes and effects are left out. With no such look there is no note.
#[test]
fn type_in_an_opacity_mask_that_lost_its_style_is_noted() {
    let at = [30.0, 50.0, 80.0, 70.0];
    let object = framed_object(0, 0, at, RED_FILL, "n");
    let look = "u\n/AI11Text :\n1 /FreeUndo ,\n;\nU\n";
    for (art, noted) in [(format!("{look}{object}1 (Unlisted) XW\n"), true), (object, false)] {
        let file = native_with_text(&layer("Art", true, &masked_by(&art)), &area_document("Plain", at));
        let (d, notes) = crate::ai_alone(&private(&file)).unwrap();
        assert_eq!(mask_texts(&d).iter().map(|t| t.plain_text()).collect::<Vec<_>>(), ["Plain"], "{noted}: {notes:?}");
        assert_eq!(notes.iter().any(|n| n == crate::import::ai::TYPE_STYLE_UNREAD), noted, "{notes:?}");
    }
}

/// At the depth limit a group round type in an opacity mask and its frame would take the mask with it:
/// the type stays in the mask, and a note says that the frame's paint is left out.
#[test]
fn a_painted_frame_too_deep_in_an_opacity_mask_leaves_the_mask() {
    let short = [30.0, 50.0, 80.0, 53.0];
    // In `groups` groups the masked object is `groups + 2` deep, and the mask's art one deeper.
    for (groups, painted) in [(vectorcraft_doc::MAX_DEPTH - 4, true), (vectorcraft_doc::MAX_DEPTH - 3, false)] {
        let masked = masked_by(&framed_object(0, 0, short, RED_FILL, "f"));
        let body = format!("{}{masked}\n{}", "u\n".repeat(groups), "U\n".repeat(groups));
        let (d, notes) = crate::ai_alone(&private(&native_with_text(&layer("Art", true, &body), &area_document("Deep", short)))).unwrap();
        assert_eq!(mask_texts(&d).iter().map(|t| t.plain_text()).collect::<Vec<_>>(), ["Deep"], "{groups}: {notes:?}");
        let mut paths = 0;
        d.walk(|n| {
            if let Some(m) = n.extras().mask.as_deref() {
                m.art.walk(&mut |n| paths += usize::from(matches!(n.kind, NodeKind::Path { .. }) || n.type_path_shape().is_some()));
            }
        });
        assert_eq!(paths, usize::from(painted), "{groups}: {notes:?}");
        assert_eq!(notes.iter().any(|n| n.contains("nested too deep to go behind its type")), !painted, "{groups}: {notes:?}");
    }
}

/// The type of all the file's opacity masks counts towards one text limit, by its story's size and its
/// frame's path, before any story is decoded: in one mask, one text object in each of many masks, and
/// one mask before layers whose own type is past the limit.
#[test]
fn type_in_opacity_masks_past_the_limit_is_turned_down_before_its_story_is_decoded() {
    let doc = document_of(&[many_segment_frame(1 << 14)], &[story("Hi\\r", &[0], "/0 0", "/1 8.0")]);
    for (what, spare) in [
        ("one mask", masked_by(&text_object(0).repeat(1025))),
        ("many masks", masked_by(&text_object(0)).repeat(1025)),
        ("the layers' type", masked_by(&text_object(0)) + "\n" + &text_object(0).repeat(1025)),
    ] {
        let art = native_with_text(&(layer("Back", true, &square(10, 10)) + &layer("Spare", false, &spare)), &doc);
        let file = eps(&page_square(10, 10), &art);
        crate::import::ate::STORIES_DECODED.set(0);
        let r = import(&file).unwrap();
        assert!(r.warnings.iter().any(|w| w.contains("layers weren't read") && w.contains("too much text")), "{what}: {:?}", r.warnings);
        assert_eq!(crate::import::ate::STORIES_DECODED.get(), 0, "{what}");
    }
}

/// The definition of the pattern Words: `art` in a tile of 100 × 100 at the origin, on `%_` lines.
/// A line of `art` that is a `%_` line already, as those of [`masked_by`]'s dictionary, stays as it is.
pub(super) fn typed_tile(art: &str) -> String {
    let art: String = art.lines().map(|l| format!("%_{}\n", l.strip_prefix("%_").unwrap_or(l))).collect();
    format!("%AI3_BeginPattern: (Words)\n(Words) 0 0 100 100\n{art}E\n%AI3_EndPattern\n")
}

/// A square of 4 points at (`x`, `y`) filled with the pattern Words.
pub(super) fn words_square(x: u32, y: u32) -> String {
    format!("(Words) 0 0 1 1 0 0 0 0 0 [1 0 0 1 0 0] p\n{}\n", square_path(x, y))
}

/// The type in the tiles of `d`'s patterns, that of the opacity masks there included, in order.
fn tile_texts(d: &Document) -> Vec<vectorcraft_doc::TextObject> {
    let mut out = vec![];
    for art in d.patterns.iter().flat_map(|p| &p.art) {
        vectorcraft_doc::swatches::walk_with_masks(art, &mut |n| {
            if let NodeKind::Text(t) = &n.kind {
                out.push((**t).clone());
            }
        });
    }
    out
}

/// Type in a pattern's tile, and in an opacity mask there, comes in as type in the pattern's space (y
/// down, the tile above the origin): point type where its story puts it, area type in its frame. Its
/// story is decoded once for all the text objects that name it, on the layers and in the tile.
#[test]
fn type_in_a_patterns_tile_comes_in_in_the_tile() {
    let frames = [point_frame(30.0, 40.0), area_frame(10.0, 20.0, 60.0, 40.0)];
    let stories = [story("Point\\r", &[0], "/0 0", "/1 8.0"), story("Area type\\r", &[1], "/0 0", "/1 8.0")];
    let doc = document_of(&frames, &stories);
    let tile = typed_tile(&(text_object(0) + &text_object(1) + &masked_by(&text_object(0))));
    let spare = words_square(20, 20) + &words_square(40, 20) + &text_object(0);
    let layers = layer("Back", true, &square(10, 10)) + &layer("Spare", false, &spare);
    let art = native_with_text(&format!("{tile}{layers}"), &doc);
    crate::import::ate::STORIES_DECODED.set(0);
    let r = import(&eps(&page_square(10, 10), &art)).unwrap();
    assert_eq!(names(&r.document), ["Back", "Spare"], "{:?}", r.warnings);
    assert_eq!(crate::import::ate::STORIES_DECODED.get(), 2);
    let texts = tile_texts(&r.document);
    assert_eq!(texts.iter().map(|t| t.plain_text()).collect::<Vec<_>>(), ["Point", "Area type", "Point"], "{:?}", r.warnings);
    for t in [&texts[0], &texts[2]] {
        let [.., x, y] = t.xf.as_coeffs();
        assert!((x - 30.0).abs() < 1e-6 && (y + 40.0).abs() < 1e-6, "{:?}", t.xf);
    }
    let vectorcraft_doc::TextKind::Area { frame } = &texts[1].kind else { panic!("area type: {:?}", texts[1].kind) };
    let b = texts[1].xf.transform_rect_bbox(frame.bounds().unwrap());
    assert!((b.x0 - 10.0).abs() < 1e-6 && (b.y0 + 40.0).abs() < 1e-6 && (b.x1 - 60.0).abs() < 1e-6 && (b.y1 + 20.0).abs() < 1e-6, "{b:?}");
    // The type is within the tile, so nothing cuts it.
    let words = r.document.pattern("Words").unwrap();
    assert_eq!(words.tile, craft_geom::Rect::new(0.0, -100.0, 100.0, 0.0));
    assert_eq!(words.art.len(), 3, "{:?}", words.art);
    // Without a page, the type is made the same way.
    let (d, notes) = crate::ai_alone(&private(&art)).unwrap();
    assert_eq!(tile_texts(&d).iter().map(|t| t.plain_text()).collect::<Vec<_>>(), ["Point", "Area type", "Point"], "{notes:?}");
}

/// Type that reaches past its pattern's tile is cut to the tile, as the definition's box cuts its
/// other art.
#[test]
fn type_past_its_patterns_tile_is_cut_to_the_tile() {
    let doc = document_of(&[point_frame(95.0, 40.0)], &[story("Wide words\\r", &[0], "/0 0", "/1 8.0")]);
    let art = native_with_text(&format!("{}{}", typed_tile(&text_object(0)), layer("Art", true, &words_square(20, 20))), &doc);
    let (d, notes) = crate::ai_alone(&private(&art)).unwrap();
    let words = d.pattern("Words").unwrap();
    let [cut] = words.art.as_slice() else { panic!("{:?} {notes:?}", words.art) };
    assert!(cut.clips(), "{cut:?}");
    let members = cut.children().unwrap();
    assert_eq!(members.len(), 2, "{members:?}");
    assert_eq!(members[0].geometric_bounds(), Some(words.tile));
    assert!(matches!(&members[1].kind, NodeKind::Text(t) if t.plain_text() == "Wide words"), "{members:?}");
}

/// The painted frame of area type in a pattern's tile is drawn with its type: as the type's own path,
/// and where the type gets a taller frame to show in, as a path of the file's size behind it.
#[test]
fn the_painted_frame_of_type_in_a_patterns_tile_is_drawn_with_it() {
    for (at, own) in [([30.0, 50.0, 80.0, 70.0], true), ([30.0, 50.0, 80.0, 53.0], false)] {
        let tile = typed_tile(&framed_object(0, 0, at, RED_FILL, "f"));
        let art = native_with_text(&format!("{tile}{}", layer("Art", true, &words_square(20, 20))), &area_document("Framed", at));
        let (d, notes) = crate::ai_alone(&private(&art)).unwrap();
        assert_eq!(tile_texts(&d).iter().map(|t| t.plain_text()).collect::<Vec<_>>(), ["Framed"], "{at:?}: {notes:?}");
        let mut painted = vec![];
        for art in &d.pattern("Words").unwrap().art {
            art.walk(&mut |n| match n.kind {
                NodeKind::Path { .. } => painted.push((false, n.clone())),
                _ => painted.extend(n.type_path_shape().map(|p| (true, p))),
            });
        }
        let [(is_own, frame)] = painted.as_slice() else { panic!("{at:?}: {painted:?}") };
        assert_eq!(*is_own, own, "{at:?}");
        let (b, [x0, y0, x1, y1]) = (frame.geometric_bounds().unwrap(), at);
        assert!([b.x0 - x0, b.y0 + y1, b.x1 - x1, b.y1 + y0].iter().all(|d| d.abs() < 1e-6), "{at:?}: {b:?}");
        assert_eq!(frame.appearance.fill_paint().color(), Some(vectorcraft_color::Color::rgb(1.0, 0.0, 0.0)), "{at:?}");
    }
}

/// Type of a pattern's tile that the text document doesn't make (of a story it doesn't have) is left
/// out with a note that counts it, the rest of the tile kept. A tile with a later frame of a threaded
/// story isn't read.
#[test]
fn type_in_a_patterns_tile_that_is_not_made_is_noted() {
    let frames = [area_frame(10.0, 20.0, 60.0, 40.0), area_frame(10.0, 50.0, 60.0, 80.0)];
    let doc = document_of(&frames, &[story("In two frames\\r", &[0, 1], "/0 0", "/1 8.0")]);
    let layers = layer("Back", true, &square(10, 10)) + &layer("Spare", false, &words_square(20, 20));
    let read = |tile: &str| {
        let art = native_with_text(&format!("{}{layers}", typed_tile(tile)), &doc);
        import(&eps(&page_square(10, 10), &art)).unwrap()
    };
    let r = read(&(text_object(7) + &text_object(7) + "1 g\n" + &square_path(20, 20)));
    assert_eq!(names(&r.document), ["Back", "Spare"], "{:?}", r.warnings);
    assert!(r.warnings.iter().any(|w| w.starts_with("2 text objects")), "{:?}", r.warnings);
    assert!(tile_texts(&r.document).is_empty());
    let mut paths = 0;
    for art in &r.document.pattern("Words").unwrap().art {
        art.walk(&mut |n| paths += usize::from(matches!(n.kind, NodeKind::Path { .. })));
    }
    assert_eq!(paths, 1);

    assert!(read(&(frame_object(0, 0) + &frame_object(0, 1))).document.pattern("Words").is_none());
}

/// A text object that a pattern's definition has twice, plainly and on `%_` lines, comes in once.
#[test]
fn type_a_patterns_tile_has_twice_comes_in_once() {
    let doc = document_of(&[point_frame(30.0, 40.0)], &[story("Point\\r", &[0], "/0 0", "/1 8.0")]);
    let hidden: String = text_object(0).lines().map(|l| format!("%_{l}\n")).collect();
    let tile = format!("%AI3_BeginPattern: (Words)\n(Words) 0 0 100 100\n{}{hidden}E\n%AI3_EndPattern\n", text_object(0));
    let art = native_with_text(&format!("{tile}{}", layer("Art", true, &words_square(20, 20))), &doc);
    let (d, notes) = crate::ai_alone(&private(&art)).unwrap();
    assert_eq!(tile_texts(&d).iter().map(|t| t.plain_text()).collect::<Vec<_>>(), ["Point"], "{notes:?}");
}

/// With type asked for as outlines, a pattern whose tile holds type leaves the layers unread where it
/// paints an object that shows, as only the page draws its type. Where it paints none, a hidden one, or
/// the art of a symbol that no instance that shows draws, it doesn't.
#[test]
fn type_in_a_patterns_tile_asked_for_as_outlines_is_the_pages_where_it_paints() {
    let doc = document_of(&[point_frame(30.0, 40.0)], &[story("Point\\r", &[0], "/0 0", "/1 8.0")]);
    let shown = |art: &str| layer("Art", true, art);
    let place = |symbol: &str| format!("/SymbolInstance :\n({symbol}) /SymbolRef ,\n1 0 0 -1 20 50 /RTransformMatrix\n;\n9 () XW\n");
    // Badge is painted with the pattern, in the space its definition declares, and Holder places Badge.
    let space = format!("%_1 /Int ({}) ,\n%_;\n%_\n9 () XW\n", crate::ai_editing::PATTERN_SPACE_KEY);
    let badge = symbol_def("Badge", &words_square(20, 20), 5).replace("%_;\n%_\n9 () XW\n", &space);
    let holder = symbol_def("Holder", &place("Badge"), 5);
    let symbols = format!("%AI5_Begin_NonPrinting\n{badge}{holder}%AI5_End_NonPrinting--\n");
    let hidden = |art: &str| layer("Spare", false, art);
    for (what, layers, unread) in [
        ("painted", shown(&words_square(10, 10)), true),
        ("not painted", shown(&square(10, 10)), false),
        ("painted on a hidden layer", shown(&square(10, 10)) + &hidden(&words_square(20, 20)), false),
        ("painted in a symbol that nothing places", format!("{symbols}{}", shown(&square(10, 10))), false),
        ("painted in a symbol placed on a hidden layer", format!("{symbols}{}{}", shown(&square(10, 10)), hidden(&place("Holder"))), false),
        ("painted in a symbol that is placed", format!("{symbols}{}", shown(&(square(10, 10) + "\n" + &place("Badge")))), true),
        ("painted in a symbol that a placed one places", format!("{symbols}{}", shown(&(square(10, 10) + "\n" + &place("Holder")))), true),
    ] {
        let art = native_with_text(&format!("{}{layers}", typed_tile(&text_object(0))), &doc);
        let (d, w, read) = crate::layered_ai(&private(&art), pdf_part(10.0, 86.0), vec![], true, false, 1.0).unwrap();
        assert_eq!(w.iter().any(|w| w.contains("come in as outlines")), unread, "{what}: {w:?}");
        assert_eq!(read, !unread, "{what}: {w:?}");
        assert_eq!(tile_texts(&d).len(), usize::from(!unread), "{what}: {w:?}");
    }
}

/// The type of all the file's patterns counts towards the text limit it shares with the opacity masks,
/// by its story's size and its frame's path, before any story is decoded.
#[test]
fn type_in_patterns_tiles_past_the_limit_is_turned_down_before_its_story_is_decoded() {
    let doc = document_of(&[many_segment_frame(1 << 14)], &[story("Hi\\r", &[0], "/0 0", "/1 8.0")]);
    let half = text_object(0).repeat(513);
    for (what, tile, masked) in [("one tile", text_object(0).repeat(1025), String::new()), ("a tile and a mask", half.clone(), masked_by(&half))] {
        let layers = layer("Back", true, &square(10, 10)) + &layer("Spare", false, &(words_square(20, 20) + &masked));
        let file = eps(&page_square(10, 10), &native_with_text(&format!("{}{layers}", typed_tile(&tile)), &doc));
        crate::import::ate::STORIES_DECODED.set(0);
        let r = import(&file).unwrap();
        assert!(r.warnings.iter().any(|w| w.contains("layers weren't read") && w.contains("too much text")), "{what}: {:?}", r.warnings);
        assert_eq!(crate::import::ate::STORIES_DECODED.get(), 0, "{what}");
    }
}

/// A paragraph style that only type in a pattern's tile links is defined at that type's scale, so the
/// linked paragraph has no overrides.
#[test]
fn paragraph_styles_follow_the_scale_of_a_tiles_type() {
    let layers = layer("Back", true, &square(10, 10)) + &layer("Spare", false, &words_square(20, 20));
    let art = native_with_text(&format!("{}{layers}", typed_tile(&text_object(0))), &heading_document(&[(2.0, "Styled\r")]));
    let r = import(&eps(&page_square(10, 10), &art)).unwrap();
    let texts = tile_texts(&r.document);
    assert_eq!(texts.len(), 1, "{:?}", r.warnings);
    let heading = r.document.para_styles.iter().find(|s| s.name == "Heading").expect("Heading is in the catalog");
    // The definition holds what the style sets, the values the paragraph has.
    let mut own = texts[0].para.style_attrs();
    own.retain(|field, _| heading.attrs.contains_key(field));
    assert_eq!((texts[0].para.left_indent, &heading.attrs), (16.0, &own));
    assert!(own.contains_key("left_indent"), "{own:?}");
}

/// The palette of a file whose layers aren't read brings no pattern whose tile holds type, as only the
/// layers' import makes that type, with a note; its other patterns come in.
#[test]
fn the_palette_of_a_file_without_layers_leaves_out_patterns_that_hold_type() {
    let swatch = "(Words) 0 0 1 1 0 0 0 0 0 [1 0 0 1 0 0] p\n(Words)\nPc\n";
    let palette = format!("%AI5_BeginPalette\n0 0 Pb\n0 0 0 0 1 1 1 Xa\n(White)\nPc\n{swatch}PB\n%AI5_EndPalette\n");
    let doc = document_of(&[point_frame(30.0, 40.0)], &[story("Point\\r", &[0], "/0 0", "/1 8.0")]);
    for (tile, kept) in [(square(20, 20), true), (square(20, 20) + "\n" + &text_object(0), false)] {
        let art = native_with_text(&format!("{}{palette}", typed_tile(&tile)), &doc);
        let (d, warnings, read) = crate::layered_ai(&private(&art), pdf_part(10.0, 86.0), vec![], false, true, 1.0).unwrap();
        assert!(!read && d.swatch("White").is_some(), "{warnings:?}");
        assert_eq!(d.pattern("Words").is_some(), kept, "{warnings:?}");
        assert_eq!(warnings.iter().any(|w| w.starts_with("pattern swatches with type in their tiles")), !kept, "{warnings:?}");
    }
}

/// A frame of area type whose path has `segments` segments.
fn many_segment_frame(segments: usize) -> String {
    format!("<< /0 << /0 [ 0 0 ] /1 << /0 [ {}] >> /2 << /0 1 >> >> >>", "0 0 0 0 9 9 9 9 ".repeat(segments))
}

/// The stories of a file whose type is too much to import, or doesn't come in, are turned down by
/// their frames and sizes, before any is decoded: a symbol's story through more than one frame, which
/// leaves out the symbol alone, a symbol's stories past the text limit by the path segments of their
/// frame, and a layer's story past it by one frame it names again and again.
#[test]
fn type_past_the_limits_is_turned_down_before_its_stories_are_decoded() {
    let symbol = |objects: &str| format!("%AI5_Begin_NonPrinting\n{}%AI5_End_NonPrinting--\n", symbol_def("Typed", objects, 5));
    let instance = layer("Spare", false, "/SymbolInstance :\n(Typed) /SymbolRef ,\n1 0 0 -1 20 50 /RTransformMatrix\n;\n9 () XW\n");
    let again = vec![0; 4096];
    let framed = symbol(&text_object(0)) + &layer("Back", true, &square(10, 10)) + &instance;
    for (what, note, art, segments, frames) in [
        ("frames of a symbol's story", "symbols with type that wasn't made", framed, 4, &again[..2]),
        ("segments of a symbol's stories", "too much text", symbol(&text_object(0).repeat(1025)) + &instance, 1 << 14, &again[..1]),
        ("segments of a layer's story", "too much text", layer("Art", true, &text_object(0)), 1 << 12, &again[..]),
    ] {
        let doc = document_of(&[many_segment_frame(segments)], &[story("Hi\\r", frames, "/0 0", "/1 8.0")]);
        let file = eps(&page_square(10, 10), &native_with_text(&art, &doc));
        crate::import::ate::STORIES_DECODED.set(0);
        let r = import(&file).unwrap();
        assert!(r.warnings.iter().any(|w| w.contains(note)), "{what}: {:?}", r.warnings);
        let unread = r.warnings.iter().any(|w| w.contains("layers weren't read"));
        assert_eq!(unread, note == "too much text", "{what}: {:?}", r.warnings);
        assert_eq!(crate::import::ate::STORIES_DECODED.get(), 0, "{what}");
    }
}

/// Point type has no path, so path data its frame carries doesn't count towards the text limit, in a
/// symbol's art or on a layer.
#[test]
fn path_data_in_a_point_type_frame_does_not_count_towards_the_limit() {
    let path = "0 0 0 0 9 9 9 9 ".repeat(1 << 14);
    let point = format!("<< /0 << /0 [ 0 0 ] /1 << /0 [ {path}] >> /2 << /0 0 /2 [ 1 0 0 1 5 12 ] >> >> >>");
    let doc = document_of(&[point], &[story("Hi\\r", &[0], "/0 0", "/1 8.0")]);
    let objects = text_object(0).repeat(1025);
    let symbol = format!("%AI5_Begin_NonPrinting\n{}%AI5_End_NonPrinting--\n", symbol_def("Typed", &objects, 5));
    for (what, art) in [("a symbol", symbol), ("a layer", layer("Spare", false, &objects))] {
        let art = art + &layer("Back", true, &square(10, 10));
        let r = import(&eps(&page_square(10, 10), &native_with_text(&art, &doc))).unwrap();
        assert!(!r.warnings.iter().any(|w| w.contains("too much text")), "{what}: {:?}", r.warnings);
        let mut texts = vec![];
        r.document.symbols.iter().map(|s| &s.art).chain(&r.document.layers).for_each(|n| symbol_texts(n, &mut texts));
        assert_eq!(texts.len(), 1025, "{what}: {:?}", r.warnings);
        assert!(texts.iter().all(|t| matches!(t.kind, vectorcraft_doc::TextKind::Point)), "{what}");
    }
}

/// Area type of one story in two symbols and on a layer keeps the frame of each text object. The
/// frame of a copy on `%_` lines, left out for the plain copy, goes to none of them.
#[test]
fn text_objects_that_share_a_story_keep_their_own_frames() {
    let (one, two, on_layer) = ((10.0, 20.0, 50.0, 40.0), (100.0, 60.0, 180.0, 90.0), (30.0, 20.0, 90.0, 50.0));
    let copy: String = symbol_area_object(1, (1.0, 2.0, 73.0, 74.0)).lines().map(|l| format!("%_{l}\n")).collect();
    let defs = symbol_def("One", &(copy + &symbol_area_object(1, one)), 5) + &symbol_def("Two", &symbol_area_object(1, two), 5);
    let layers = layer("Back", true, &square(10, 10)) + &layer("Spare", false, &symbol_area_object(1, on_layer));
    let art = native_with_text(&format!("%AI5_Begin_NonPrinting\n{defs}%AI5_End_NonPrinting--\n{layers}"), &symbol_text_document(false));
    let file = eps(&page_square(10, 10), &art);
    crate::import::ate::STORIES_DECODED.set(0);
    let r = import(&file).unwrap();
    assert_eq!(names(&r.document), ["Back", "Spare"], "{:?}", r.warnings);
    assert_eq!(crate::import::ate::STORIES_DECODED.get(), 1);
    let frames = |n: &Node| -> Vec<craft_geom::Rect> {
        let mut texts = vec![];
        symbol_texts(n, &mut texts);
        let frame = |t: &vectorcraft_doc::TextObject| {
            let vectorcraft_doc::TextKind::Area { frame } = &t.kind else { panic!("area type: {:?}", t.kind) };
            t.xf.transform_rect_bbox(frame.bounds().unwrap()).round()
        };
        texts.iter().map(frame).collect()
    };
    let rect = |(x0, y0, x1, y1)| craft_geom::Rect::new(x0, y0, x1, y1);
    assert_eq!(frames(&r.document.symbols[0].art), [rect(one)], "{:?}", r.warnings);
    assert_eq!(frames(&r.document.symbols[1].art), [rect(two)]);
    // The layer's art has y up on a page 100 high.
    assert_eq!(frames(&r.document.layers[1]), [rect((30.0, 50.0, 90.0, 80.0))]);
}

/// Area type whose own `/Art` path can't be read keeps the frame the text document gives its story,
/// not the path of another text object of the same story. One without an `/Art` takes that path.
#[test]
fn a_text_object_whose_own_frame_cant_be_read_doesnt_take_anothers() {
    let readable = symbol_area_object(0, (10.0, 10.0, 40.0, 30.0));
    let (start, rest) = readable.split_once("X=\n").unwrap();
    let unreadable = format!("{start}X=\n{}", &rest[rest.find("X+\n").unwrap()..]);
    let doc = document_of(&[area_frame(30.0, 20.0, 90.0, 50.0)], &[story("Area type\\r", &[0], "/0 0", "/1 8.0")]);
    let layers = layer("Back", true, &square(10, 10)) + &layer("Spare", false, &(readable + &unreadable + &frame_object(0, 0)));
    let r = import(&eps(&page_square(10, 10), &native_with_text(&layers, &doc))).unwrap();
    let frame = |t: &vectorcraft_doc::TextObject| {
        let vectorcraft_doc::TextKind::Area { frame } = &t.kind else { panic!("area type: {:?}", t.kind) };
        t.xf.transform_rect_bbox(frame.bounds().unwrap()).round()
    };
    // The art has y up on a page 100 high.
    let own = craft_geom::Rect::new(10.0, 70.0, 40.0, 90.0);
    let frames: Vec<_> = text_of(&r.document.layers[1]).into_iter().map(frame).collect();
    assert_eq!(frames, [own, craft_geom::Rect::new(30.0, 50.0, 90.0, 80.0), own], "{:?}", r.warnings);
}

/// A text object without an `/Art` takes the path its story has elsewhere, also when its strings hold
/// those bytes.
#[test]
fn a_string_in_a_text_object_isnt_its_frame() {
    let copy = text_object(0).replace("2 /TextAntialiasing ,\n", "/StoryDictionary :\n(/Art :) /Note ,\n; /Story ,\n");
    let doc = document_of(&[area_frame(30.0, 20.0, 90.0, 50.0)], &[story("Area type\\r", &[0], "/0 0", "/1 8.0")]);
    let objects = symbol_area_object(0, (10.0, 10.0, 40.0, 30.0)) + &copy;
    let layers = layer("Back", true, &square(10, 10)) + &layer("Spare", false, &objects);
    let r = import(&eps(&page_square(10, 10), &native_with_text(&layers, &doc))).unwrap();
    let frames: Vec<_> = text_of(&r.document.layers[1])
        .into_iter()
        .map(|t| {
            let vectorcraft_doc::TextKind::Area { frame } = &t.kind else { panic!("area type: {:?}", t.kind) };
            t.xf.transform_rect_bbox(frame.bounds().unwrap()).round()
        })
        .collect();
    assert_eq!(frames, [craft_geom::Rect::new(10.0, 70.0, 40.0, 90.0); 2], "{:?}", r.warnings);
}

/// The editing data of a file whose layer shows an instance of the symbol Labels, which holds the
/// point type `labels`: the text, its style and its frame's matrix in the symbol's space. The
/// instance moves that by (20, 50) on the page, y down. `more` is art after the instance, and
/// `layers` are layers after its own.
fn labels_in_a_symbol(labels: &[(&str, &str, &str)], more: &str, layers: &str) -> String {
    let frames: Vec<String> = labels.iter().map(|(.., m)| format!("<< /0 << /0 [ 0 0 ] /2 << /2 [ {m} ] >> >> >>")).collect();
    let stories: Vec<String> = labels.iter().enumerate().map(|(i, (text, style, _))| story(&format!("{text}\\r"), &[i], "/0 0", style)).collect();
    let in_symbol = labels.len() - usize::from(!more.is_empty());
    let objects: String = (0..in_symbol).map(|i| text_object(i as u32)).collect();
    let defs = format!("%AI5_Begin_NonPrinting\n{}%AI5_End_NonPrinting--\n", symbol_def("Labels", &objects, 5));
    let instance = "/SymbolInstance :\n(Labels) /SymbolRef ,\n1 0 0 -1 20 50 /RTransformMatrix\n;\n9 () XW\n";
    let mut doc = document_of(&frames, &stories);
    while ascii85(doc.as_bytes()).len() % 60 == 1 {
        doc.push('\n');
    }
    native_with_text(&format!("{defs}{}{layers}", layer("Art", true, &(square(10, 10) + instance + more))), &doc)
}

/// Labels of a symbol side by side on one baseline are the symbol's type, where the page draws them
/// in pieces next to each other or as one piece of type with spaces between them or none. With a word
/// no label has, they aren't.
#[test]
fn labels_side_by_side_in_a_symbol_are_the_pages_type() {
    let read = |labels: &[(&str, f64)], page: &[(&str, f64)]| {
        let matrices: Vec<String> = labels.iter().map(|(_, x)| format!("1 0 0 1 {x} 12")).collect();
        let labels: Vec<_> = labels.iter().zip(&matrices).map(|((text, _), m)| (*text, "/1 8.0", m.as_str())).collect();
        let mut pdf = pdf_part(10.0, 86.0);
        let front = pdf.layers[0].id;
        for (i, (text, x)) in page.iter().enumerate() {
            let label = page_label(&mut pdf, x + 20.0, 62.0, text);
            pdf.insert(Some(front), i + 1, label).unwrap();
        }
        crate::layered_ai(&private(&labels_in_a_symbol(&labels, "", "")), pdf, vec![], false, false, 1.0).unwrap()
    };
    let two = [("Sale", 5.0), ("Today", 25.0)];
    let three = [two[0], two[1], ("Only", 50.0)];
    for (labels, page) in [
        (&two[..], &two[..]),
        (&two, &[("Sale Today", 5.0)]),
        (&[("Sale", 5.0), ("Today", 21.5)], &[("SaleToday", 5.0)]),
        (&three, &three),
        (&three, &[("Sale Today Only", 5.0)]),
        (&three, &[("Sale", 5.0), ("Today Only", 25.0)]),
    ] {
        let (d, warnings, read) = read(labels, page);
        assert!(read, "{page:?}: {warnings:?}");
        assert!(all_texts(&d).is_empty(), "{page:?}");
    }
    for page in [&[("Sale", 5.0), ("Later", 25.0)][..], &[("Sale Later", 5.0)]] {
        let (_, warnings, read) = read(&two, page);
        assert!(!read, "{page:?}: {warnings:?}");
    }
}

/// A page text object at (`x`, `y`) of `d`, 8 points high.
fn page_label(d: &mut Document, x: f64, y: f64, text: &str) -> Node {
    let style = vectorcraft_doc::CharStyle { size: 8.0, ..Default::default() };
    let t = vectorcraft_doc::TextObject::point(craft_geom::Point::new(x, y), text, style);
    Node::new(d.alloc_id(), NodeKind::Text(Box::new(t)))
}

/// Where a symbol's label and a layer's are side by side on one baseline, the symbol takes its own
/// and the rest stays the layer's: none of the page's type is reported as left out.
#[test]
fn a_symbols_label_beside_a_layers_leaves_the_layers_type() {
    // Notes is the layer's: its anchor on the canvas is (45, 38) in the art.
    let (x, y) = canvas(45.0, 38.0);
    let notes = format!("1 0 0 1 {x} {y}");
    let labels = [("Sale", "/1 8.0", "1 0 0 1 5 12"), ("Notes", "/1 8.0", notes.as_str())];
    let art = labels_in_a_symbol(&labels, &text_object(1), "");
    let mut pdf = pdf_part(10.0, 86.0);
    let front = pdf.layers[0].id;
    for (i, (x, text)) in [(25.0, "Sale"), (45.0, "Notes")].into_iter().enumerate() {
        let label = page_label(&mut pdf, x, 62.0, text);
        pdf.insert(Some(front), i + 1, label).unwrap();
    }
    let (d, warnings, read) = crate::layered_ai(&private(&art), pdf, vec![], false, false, 1.0).unwrap();
    assert!(read, "{warnings:?}");
    assert_eq!(all_texts(&d), ["Notes"], "{warnings:?}");
    assert!(!warnings.iter().any(|w| w.contains("left out")), "{warnings:?}");
}

/// A visible instance draws no hidden page type: a hidden text object whose story can't be read takes
/// the page's hidden type, though an instance that shows draws the same words there.
#[test]
fn a_visible_instance_leaves_hidden_page_type_to_a_hidden_text_object() {
    let art = labels_in_a_symbol(&[("Sale", "/1 8.0", "1 0 0 1 5 12")], "", &layer("Spare", false, &text_object(9)));
    let mut pdf = pdf_part(10.0, 86.0);
    let front = pdf.layers[0].id;
    let shown = page_label(&mut pdf, 25.0, 62.0, "Sale");
    pdf.insert(Some(front), 1, shown).unwrap();
    let spare = pdf.add_layer(Some("Spare"));
    pdf.node_mut(spare).unwrap().visible = false;
    let hidden = page_label(&mut pdf, 25.0, 62.0, "Sale");
    pdf.insert(Some(spare), 0, hidden).unwrap();
    let (d, warnings, read) = crate::layered_ai(&private(&art), pdf, vec![], false, false, 1.0).unwrap();
    assert!(read, "{warnings:?}");
    assert_eq!(text_of(&d.layers[1]).iter().map(|t| t.plain_text()).collect::<Vec<_>>(), ["Sale"], "{warnings:?}");
}

/// Symbol type is matched with the page's where it draws, at the size its frame's matrix gives it, or
/// its own vertical scale or baseline shift.
#[test]
fn scaled_type_in_a_symbol_is_matched_where_it_draws() {
    for (what, style, matrix, font, y) in [
        ("a scaled frame", "/1 2.0", "10 0 0 10 5 30", "20 scalefont", 20),
        ("a vertical scale", "/1 8.0 /7 6.0", "1 0 0 1 5 45", "[ 8 0 0 48 0 0 ] makefont", 5),
        ("a baseline shift", "/1 8.0 /9 30.0", "1 0 0 1 5 45", "8 scalefont", 35),
    ] {
        let page = format!("{} 0 0 0 1 setcmykcolor /Helvetica findfont {font} setfont 25 {y} moveto (Hi) show", page_square(10, 10));
        let r = import(&eps(&page, &labels_in_a_symbol(&[("Hi", style, matrix)], "", ""))).unwrap();
        assert!(!r.warnings.iter().any(|w| w.contains("layers weren't read")), "{what}: {:?}", r.warnings);
    }
}

/// A story that the type of several symbols and of a layer names is decoded once.
#[test]
fn a_story_of_several_symbols_and_a_layer_is_decoded_once() {
    let symbols: String = ["One", "Two", "Three"].map(|name| symbol_def(name, &text_object(0), 5)).concat();
    let layers = layer("Back", true, &square(10, 10)) + &layer("Spare", false, &text_object(0));
    let art = native_with_text(&format!("%AI5_Begin_NonPrinting\n{symbols}%AI5_End_NonPrinting--\n{layers}"), &symbol_text_document(false));
    let file = eps(&page_square(10, 10), &art);
    crate::import::ate::STORIES_DECODED.set(0);
    let r = import(&file).unwrap();
    assert_eq!(names(&r.document), ["Back", "Spare"], "{:?}", r.warnings);
    assert_eq!(crate::import::ate::STORIES_DECODED.get(), 1);
    assert_eq!(text_of(&r.document.layers[1]).len(), 1);
    for s in &r.document.symbols {
        let mut texts = vec![];
        symbol_texts(&s.art, &mut texts);
        assert_eq!(texts.iter().map(|t| t.plain_text()).collect::<Vec<_>>(), ["Point"], "{}", s.name);
    }
    assert_eq!(r.document.symbols.len(), 3);
}

/// A file whose symbols' type its text document doesn't make (here it has none) leaves out the symbols
/// that hold type and those that show them, with their instances on a hidden layer, and says so. A symbol
/// library leaves out the symbols too.
#[test]
fn symbols_whose_type_is_not_made_leave_their_hidden_instances_out() {
    let layers = layer("Back", true, &square(10, 10))
        + &layer("Spare", false, "/SymbolInstance :\n(Tag) /SymbolRef ,\n1 0 0 -1 20 50 /RTransformMatrix\n;\n9 () XW\n");
    let art = native(&format!("%AI3_TemplateBox: 50 50 50 50\n{}{layers}", typed_symbol_defs()));
    let r = import(&eps(&page_square(10, 10), &art)).unwrap();
    assert_eq!(names(&r.document), ["Back", "Spare"], "{:?}", r.warnings);
    assert_eq!(symbol_names(&r.document), ["Dot"], "{:?}", r.warnings);
    assert_eq!(r.document.layers[1].children().map(|c| c.len()), Some(0), "{:?}", r.warnings);
    let notes = left_out_symbols(&r.warnings);
    assert_eq!(notes.len(), 1, "{:?}", r.warnings);
    assert!(notes[0].ends_with("(Outer, Tag)"), "{:?}", r.warnings);
    assert!(r.warnings.iter().any(|w| w.starts_with("hidden layers have art this can't read (symbols)")), "{:?}", r.warnings);
    let library = symbol_library().replace(&symbol_defs(), &typed_symbol_defs());
    let (d, warnings, read) = crate::layered_ai(&private(&library), pdf_part(10.0, 86.0), vec![], false, true, 1.0).unwrap();
    assert!(!read, "{warnings:?}");
    assert_eq!(symbol_names(&d), ["Dot"], "{warnings:?}");
}

/// The box of the art of `d`'s first symbol (Bar, 12 × 2 about the origin in the editing data).
fn bar_bounds(d: &Document) -> Option<craft_geom::Rect> {
    d.symbols.first().and_then(|s| s.art.geometric_bounds())
}

/// A symbol library without layers whose editing data is drawn larger than its units comes in with
/// its symbols' art as large as a document read from its layers has it: an EPS of a Large Canvas
/// copy at its declared scale, and a `.ai` whose artboard is its PDF part's page at that scale or
/// in the units of its `UserUnit`. One whose artboard is the page in points keeps its art's size.
#[test]
fn a_symbol_library_in_larger_units_comes_in_at_the_pages_size() {
    let board = "%_/Document :\n%_/Dictionary :\n%_/Array :\n\
        %_/Dictionary :\n%_0 100 /RealPointRelToROrigin\n%_ (PositionPoint1) ,\n%_100 0 /RealPointRelToROrigin\n%_ (PositionPoint2) ,\n%_; ,\n\
        %_; (ArtboardArray) ,\n%_; /NotRecorded ,\n%_;\n";
    let library = |setup: &str| symbol_library().replace("%%BeginSetup\n", &format!("%%BeginSetup\n{setup}"));
    let ten = Some(craft_geom::Rect::new(-60.0, -10.0, 60.0, 10.0));
    let r = import(&eps(&page_square(50, 50), &library("%AI24_LargeCanvasScale: 10\n"))).unwrap();
    assert_eq!(bar_bounds(&r.document), ten, "{:?}", r.warnings);
    let large = format!("%AI24_LargeCanvasScale: 10\n{board}");
    let (d, warnings, read) = crate::layered_ai(&private(&library(&large)), in_points(pdf_part(10.0, 86.0), 10.0), vec![], false, true, 1.0).unwrap();
    assert!(!read, "{warnings:?}");
    assert_eq!(bar_bounds(&d), ten, "{warnings:?}");
    let (d, warnings, _) = crate::layered_ai(&private(&library(board)), in_points(pdf_part(10.0, 86.0), 10.0), vec![], false, true, 10.0).unwrap();
    assert_eq!(bar_bounds(&d), ten, "{warnings:?}");
    let points = board.replace("0 100 /Real", "0 1000 /Real").replace("100 0 /Real", "1000 0 /Real");
    let (d, warnings, _) = crate::layered_ai(&private(&library(&points)), in_points(pdf_part(10.0, 86.0), 10.0), vec![], false, true, 10.0).unwrap();
    assert_eq!(bar_bounds(&d), Some(craft_geom::Rect::new(-6.0, -1.0, 6.0, 1.0)), "{warnings:?}");
    // A library VectorCraft wrote (its `%%Creator`) has its symbols at their own size, whatever its
    // scale.
    let own =
        |setup: &str| library(setup).replacen("%!PS-Adobe-3.0 \n", &format!("%!PS-Adobe-3.0 \n%%Creator: {}\n", crate::ai_editing::CREATOR_TEXT), 1);
    let own_size = Some(craft_geom::Rect::new(-6.0, -1.0, 6.0, 1.0));
    let r = import(&eps(&page_square(50, 50), &own("%AI24_LargeCanvasScale: 10\n"))).unwrap();
    assert_eq!(bar_bounds(&r.document), own_size, "{:?}", r.warnings);
    let (d, warnings, _) = crate::layered_ai(&private(&own(&large)), in_points(pdf_part(10.0, 86.0), 10.0), vec![], false, true, 1.0).unwrap();
    assert_eq!(bar_bounds(&d), own_size, "{warnings:?}");
}

/// A `.ai` that comes in as its PDF part, and an EPS that comes in as its page, because their
/// layers can't be used (their editing data is for another page) get the symbols defined before
/// their layers.
#[test]
fn a_file_whose_layers_cant_be_used_keeps_its_symbols() {
    let art = native(&format!("{}{}", symbol_defs(), layer("Art", true, &square(10, 10)))).replace(" 0 0 100 100", " 0 0 600 400");
    let (d, warnings, read) = crate::layered_ai(&private(&art), pdf_part(10.0, 86.0), vec![], false, false, 1.0).unwrap();
    assert!(!read && warnings.iter().any(|w| w.contains("600 × 400")), "{warnings:?}");
    assert_eq!(symbol_names(&d), ["Bar", "Masked", "Dot"], "{warnings:?}");
    let r = import(&eps(&page_square(10, 10), &art)).unwrap();
    assert!(r.warnings.iter().any(|w| w.contains("600 × 400")), "{:?}", r.warnings);
    assert_eq!(symbol_names(&r.document), ["Bar", "Masked", "Dot"], "{:?}", r.warnings);
}

/// A symbol library's symbols bring the spot colors their art is linked to. A color whose name a
/// swatch of the library's palette has for another color comes in under a free variant of the
/// name, which the art then names, as it does for an ink of the PDF part; without a palette, it
/// takes the place of the default swatch of that name.
#[test]
fn an_ai_symbol_librarys_symbols_keep_their_spot_colors() {
    let library = |setup: &str, ink: &str| {
        let art = format!("0 0 1 0 ({ink}) 1 x\n-2 -2 m\n-2 2 L\n2 2 L\n2 -2 L\n-2 -2 L\nf\n");
        let defs = format!("{setup}%AI5_Begin_NonPrinting\n{}%AI5_End_NonPrinting--\n", symbol_def("Inked", &art, 5));
        format!("%!PS-Adobe-3.0 \n%%BoundingBox: 0 0 100 100\n%%BeginSetup\n{defs}%%EndSetup\n%%PageTrailer\n%%Trailer\n")
    };
    let open = |text: &str| crate::layered_ai(&private(text), pdf_part(10.0, 86.0), vec![], false, true, 1.0).unwrap();
    let link = |d: &Document| match d.symbols.first().and_then(|s| s.art.appearance.fill()).map(|f| &f.paint) {
        Some(vectorcraft_color::Paint::Solid { swatch, .. }) => swatch.clone(),
        _ => None,
    };
    let ink = |d: &Document, name: &str| d.swatch(name).map(|s| (s.paint.color(), s.spot));
    let yellow = Some(vectorcraft_color::Color::cmyk(0.0, 0.0, 1.0, 0.0));
    let (d, warnings, _) = open(&library("", "Brand Ink"));
    assert_eq!(link(&d).as_deref(), Some("Brand Ink"), "{warnings:?}");
    assert_eq!(ink(&d, "Brand Ink"), Some((yellow, true)));
    let palette = "%AI5_BeginPalette\n0 0 Pb\n0 0 0 0 0 1 0 Xa\n(Clash)\nPc\nPB\n%AI5_EndPalette\n";
    let (d, warnings, _) = open(&library(palette, "Clash"));
    assert_eq!(link(&d).as_deref(), Some("Clash 2"), "{warnings:?}");
    assert_eq!(ink(&d, "Clash 2"), Some((yellow, true)));
    assert_eq!(ink(&d, "Clash"), Some((Some(vectorcraft_color::Color::rgb(0.0, 1.0, 0.0)), false)));
    let (d, warnings, _) = open(&library("", "Red"));
    assert_eq!(link(&d).as_deref(), Some("Red"), "{warnings:?}");
    assert_eq!(ink(&d, "Red"), Some((yellow, true)));
    assert_eq!(d.swatches.iter().filter(|s| s.name == "Red").count(), 1);
    // An ink of the PDF part keeps its swatch: the library's color of that name is renamed.
    let mut part = pdf_part(10.0, 86.0);
    let green = vectorcraft_color::Paint::solid(vectorcraft_color::Color::cmyk(1.0, 0.0, 1.0, 0.0));
    part.swatches.push(vectorcraft_color::Swatch { name: "Ink".into(), paint: green.clone(), global: true, spot: true });
    let (d, warnings, _) = crate::layered_ai(&private(&library("", "Ink")), part, vec![], false, true, 1.0).unwrap();
    assert_eq!(link(&d).as_deref(), Some("Ink 2"), "{warnings:?}");
    assert_eq!(ink(&d, "Ink 2"), Some((yellow, true)));
    assert_eq!(d.swatch("Ink").map(|s| &s.paint), Some(&green));
    // A color group of the PDF part keeps its name: the library's color of that name is renamed.
    let mut part = pdf_part(10.0, 86.0);
    part.swatch_groups.push(vectorcraft_color::SwatchGroup { name: "Kit".into(), swatches: vec![] });
    let (d, warnings, _) = crate::layered_ai(&private(&library("", "Kit")), part, vec![], false, true, 1.0).unwrap();
    assert_eq!(link(&d).as_deref(), Some("Kit 2"), "{warnings:?}");
    assert_eq!(ink(&d, "Kit 2"), Some((yellow, true)));
    assert!(d.swatch("Kit").is_none());
}

/// A symbol library's symbols bring a global process color their art is filled with as a global
/// swatch that isn't an ink, and a spot color a stop of their gradient names as an ink.
#[test]
fn an_ai_symbol_librarys_symbols_keep_their_global_and_gradient_stop_colors() {
    let gradient = "%AI5_BeginGradient: (Fade)\n(Fade) 0 2 Bd\n[\n\
                    %_0 1 1 0 (Brand) 0 0 5 1 6 50 0 Bs\n%_0 0 0 0 1 0 0 2 1 6 50 100 Bs\nBD\n%AI5_EndGradient\n";
    let global = "0 0 1 0 (Process Yellow) 0 0 Xk\n-2 -2 m\n-2 2 L\n2 2 L\n2 -2 L\n-2 -2 L\nf\n";
    let graded = "Bb\n1 (Fade) 0 0 0 4 1 0 0 1 0 0 Bg\n-2 -2 m\n-2 2 L\n2 2 L\n2 -2 L\n-2 -2 L\nf\n0 BB\n";
    let defs = symbol_def("Global", global, 5) + &symbol_def("Graded", graded, 5);
    let text = format!(
        "%!PS-Adobe-3.0 \n%%BoundingBox: 0 0 100 100\n%%BeginSetup\n{gradient}%AI5_Begin_NonPrinting\n{defs}%AI5_End_NonPrinting--\n\
         %%EndSetup\n%%PageTrailer\n%%Trailer\n"
    );
    let (d, warnings, _) = crate::layered_ai(&private(&text), pdf_part(10.0, 86.0), vec![], false, true, 1.0).unwrap();
    assert_eq!(symbol_names(&d), ["Global", "Graded"], "{warnings:?}");
    let swatch = |name: &str| d.swatch(name).map(|s| (s.paint.color(), s.global, s.spot));
    assert_eq!(swatch("Process Yellow"), Some((Some(vectorcraft_color::Color::cmyk(0.0, 0.0, 1.0, 0.0)), true, false)), "{warnings:?}");
    assert_eq!(swatch("Brand"), Some((Some(vectorcraft_color::Color::cmyk(0.0, 1.0, 1.0, 0.0)), true, true)), "{warnings:?}");
}

/// A symbol library's symbol shows its image from the document's images, and an object of a
/// symbol's art linked to a style of the library's style list links to that style as the document
/// has it.
#[test]
fn an_ai_symbol_librarys_symbols_bring_their_images_and_style_links() {
    // The template box's center is (100.5, 50.5): art space's origin is at canvas (8091, 8242).
    let m = "[ 5 0 0 5 -8096 8244.5 ]";
    let raster = format!(
        "%AI5_File:\n%AI5_BeginRaster\n() 1 XG\n/DeviceRGB XN\n{m} 2 1 0 Xh\n{m} 0 0 2 1 2 1 8 3 0 0 1 0 4 4 0 0\n\
         %%BeginData: 6\rXI\nABCDEF%%EndData\r\nXH\r\n%AI5_EndRaster\r\nN\n"
    );
    let path = "-2 -2 m\n-2 2 L\n2 2 L\n2 -2 L\n-2 -2 L\n";
    let hidden: String = path.lines().map(|l| format!("%_{l}\n")).collect();
    let styled = format!("0 Ae\nu\n0 0 0 0 0 0 1 XA\n0 J 0 j 3 w 10 M []0 d\n{path}S\nU\n{hidden}%_S\n1 (Thick) XW\n");
    let defs = format!("%AI5_Begin_NonPrinting\n{}{}%AI5_End_NonPrinting--\n", symbol_def("Pic", &raster, 5), symbol_def("Line", &styled, 5));
    let text = style_library(&defs).replacen("%%BeginSetup", "%AI3_TemplateBox: 100.5 50.5 100.5 50.5\n%%BeginSetup", 1);
    let (d, warnings, read) = crate::layered_ai(&private(&text), pdf_part(10.0, 86.0), vec![], false, true, 1.0).unwrap();
    assert!(!read, "{warnings:?}");
    assert_eq!(symbol_names(&d), ["Pic", "Line"], "{warnings:?}");
    let key = d.symbols.first().and_then(|s| if let NodeKind::Image(im) = &s.art.kind { Some(im.key.clone()) } else { None });
    let key = key.unwrap_or_else(|| panic!("an image: {:#?}", d.symbols.first()));
    assert!(d.images.contains_key(&key), "{key}");
    let mut linked = vec![];
    let mut stack: Vec<&Node> = d.symbols.get(1).map(|s| &*s.art).into_iter().collect();
    while let Some(n) = stack.pop() {
        linked.extend(n.extras().graphic_style);
        stack.extend(n.children().into_iter().flatten().map(|c| &**c));
    }
    let named: Vec<&str> = linked.iter().filter_map(|id| d.graphic_styles.iter().find(|g| g.id == *id)).map(|g| g.name.as_str()).collect();
    assert_eq!(named, ["Thick"], "{linked:?}");
}

#[test]
fn a_symbol_and_its_linked_style_use_the_same_trim_scale_on_a_larger_pdf_crop() {
    let board = "%_/Document :\n%_/Dictionary :\n%_/Array :\n\
        %_/Dictionary :\n%_0 100 /RealPointRelToROrigin\n%_ (PositionPoint1) ,\n%_100 0 /RealPointRelToROrigin\n%_ (PositionPoint2) ,\n%_; ,\n\
        %_; (ArtboardArray) ,\n%_; /NotRecorded ,\n%_;\n";
    let path = "-2 -2 m\n-2 2 L\n2 2 L\n2 -2 L\n-2 -2 L\n";
    let hidden: String = path.lines().map(|l| format!("%_{l}\n")).collect();
    let styled = format!("0 Ae\nu\n0 0 0 0 0 0 1 XA\n0 J 0 j 3 w 10 M []0 d\n{path}S\nU\n{hidden}%_S\n1 (Thick) XW\n");
    let symbols = format!("%AI5_Begin_NonPrinting\n{}%AI5_End_NonPrinting--\n", symbol_def("Line", &styled, 5));
    let data = style_library(&format!("{board}{symbols}"));
    let layers =
        crate::AiLayers::decode(&private(&data)).with_pdf_crop_box().with_pdf_trim(Some(craft_geom::Affine::IDENTITY), Some(vec![(1000.0, 1000.0)]));
    let (d, warnings, read) = crate::layered_ai_from(layers, Document::new(1200.0, 1100.0), vec![], false, true, 10.0, Default::default()).unwrap();
    assert!(!read, "the selected PDF crop is kept: {warnings:?}");
    let style = d.graphic_style("Thick").unwrap();
    assert_eq!(style.appearance.stroke_width(), 30.0);
    let symbol = d.symbols.iter().find(|s| s.name == "Line").unwrap();
    let mut linked_widths = Vec::new();
    vectorcraft_doc::swatches::walk_with_masks(&symbol.art, &mut |node| {
        if node.extras().graphic_style == Some(style.id) {
            linked_widths.push(node.appearance.stroke_width());
        }
    });
    assert_eq!(linked_widths, [style.appearance.stroke_width()], "the symbol retains the same stroke as its linked style");
}

/// The instances of a symbol library's symbols that would draw more than
/// [`vectorcraft_doc::depth::MAX_DRAWN_DEPTH`] objects deep go, with the note saying so, and a
/// document that has symbols already keeps them.
#[test]
fn an_ai_symbol_librarys_instances_drawn_too_deep_go() {
    // C0 is a square, and each later symbol holds an instance of the one before it. The template
    // box's center is (100.5, 50.5): art space's origin is at canvas (8091, 8242).
    let instance = |name: &str| format!("/SymbolInstance :\n({name}) /SymbolRef ,\n1 0 0 -1 -8091 8242 /RTransformMatrix\n;\n9 () XW\n");
    let count = vectorcraft_doc::depth::MAX_DRAWN_DEPTH + 10;
    let mut defs = symbol_def("C0", &symbol_square(-2.0, -2.0, 2.0, 2.0), 5);
    for i in 1..count {
        defs.push_str(&symbol_def(&format!("C{i}"), &instance(&format!("C{}", i - 1)), 5));
    }
    let text = format!(
        "%!PS-Adobe-3.0 \n%%BoundingBox: 0 0 100 100\n%AI3_TemplateBox: 100.5 50.5 100.5 50.5\n%%BeginSetup\n\
         %AI5_Begin_NonPrinting\n{defs}%AI5_End_NonPrinting--\n%%EndSetup\n%%PageTrailer\n%%Trailer\n"
    );
    let (d, warnings, _) = crate::layered_ai(&private(&text), pdf_part(10.0, 86.0), vec![], false, true, 1.0).unwrap();
    assert_eq!(d.symbols.len(), count, "{warnings:?}");
    let instances = d.symbols.iter().filter(|s| matches!(s.art.kind, NodeKind::SymbolInstance { .. })).count();
    assert!(instances < count - 1, "{instances}");
    assert!(warnings.contains(&vectorcraft_doc::depth::symbols_note()), "{warnings:?}");
    // A document with symbols keeps its own.
    let mut part = pdf_part(10.0, 86.0);
    let mine = Node::group(part.alloc_id(), vec![]);
    part.symbols.push(vectorcraft_doc::Symbol { name: "Mine".into(), art: std::sync::Arc::new(mine), dynamic: false });
    let (d, warnings, _) = crate::layered_ai(&private(&text), part, vec![], false, true, 1.0).unwrap();
    assert_eq!(symbol_names(&d), ["Mine"], "{warnings:?}");
}

/// A PDF part whose tiling has the name of a pattern its editing data defines (the PDF part names
/// its tilings `Pattern 1`, `Pattern 2` and so on): the editing data's pattern comes in under a free
/// variant of the name, and the palette's swatch and the brush's art paint with it, not with the
/// tiling.
#[test]
fn an_ai_file_without_layers_keeps_its_patterns_apart_from_the_pdf_parts_tilings() {
    let dots = "%AI3_BeginPattern: (Pattern 1)\n(Pattern 1) 0 0 4 4\n%_0 0 0 1 k\n%_1 1 m\n%_3 1 L\n%_3 3 L\n%_1 3 L\n%_f\nE\n%AI3_EndPattern\n";
    let palette = "%AI5_BeginPalette\n0 0 Pb\n(Pattern 1) 0 0 1 1 0 0 0 0 0 [1 0 0 1 0 0] p\n(Dots)\nPc\nPB\n%AI5_EndPalette\n";
    let order = "%AI8_BeginPluginObject\n(Adobe Brush Manager Order)\n(Adobe Brush Manager Order)\n( Adobe Scatter Brush Tool/ Spray/) .\n%AI8_EndPluginObject\n";
    let spray = "%AI8_BeginPluginObject\n(Adobe Scatter Brush Tool)\n(Spray)\n(2 /Dot art/ 5 1 0 0 / 0 0.5 1.5 1 ) -\n\
                 (1.2 2 0 -0.25 0.25 2 -45 30 1 1 0) .\n%AI8_EndPluginObject\n";
    let dot = "%AI8_BeginBrushPattern\n(Dot art)\n(Pattern 1) 0 0 1 1 0 0 0 0 0 [1 0 0 1 0 0] p\n0 0 m\n4 0 L\n4 4 L\nf\n%AI8_EndBrushPattern\n";
    let part = || {
        let mut part = pdf_part(10.0, 86.0);
        let id = part.alloc_id();
        let square = craft_geom::shapes::rectangle(craft_geom::Rect::new(0.0, 0.0, 9.0, 9.0));
        let tiling = std::sync::Arc::new(Node::path(id, square, vectorcraft_doc::Appearance::default()));
        let tile = craft_geom::Rect::new(0.0, 0.0, 9.0, 9.0);
        part.patterns.push(vectorcraft_doc::PatternDef { tile, ..vectorcraft_doc::PatternDef::new("Pattern 1", vec![tiling]) });
        part
    };
    let width = |d: &Document, name: &str| d.pattern(name).map(|p| p.tile.width());
    let swatch_pattern = |d: &Document| match d.swatch("Dots").map(|s| &s.paint) {
        Some(vectorcraft_color::Paint::Pattern { pattern, .. }) => Some(pattern.clone()),
        _ => None,
    };
    fn painted(n: &Node, out: &mut Vec<String>) {
        for p in vectorcraft_doc::swatches::node_paints(n) {
            if let vectorcraft_color::Paint::Pattern { pattern, .. } = p {
                out.push(pattern.clone());
            }
        }
        for c in n.children().into_iter().flatten() {
            painted(c, out);
        }
    }
    let brushed = |d: &Document| {
        let mut out = vec![];
        for b in vectorcraft_brush::library(d) {
            for a in b.art() {
                painted(a, &mut out);
            }
        }
        out
    };

    // The palette alone.
    let art = native(&format!("{dots}{palette}"));
    let (d, warnings, read) = crate::layered_ai(&private(&art), part(), vec![], false, true, 1.0).unwrap();
    assert!(!read, "{warnings:?}");
    assert_eq!(width(&d, "Pattern 1"), Some(9.0), "the PDF part's tiling stays");
    assert_eq!(swatch_pattern(&d).as_deref(), Some("Pattern 1 2"), "{warnings:?}");
    assert_eq!(width(&d, "Pattern 1 2"), Some(4.0));

    // A brush library: the brush's art paints with the editing data's pattern.
    let library = format!("%!PS-Adobe-3.0 \n%%BoundingBox: 0 0 0 0\n%%BeginSetup\n{dots}{dot}{order}{spray}%%EndSetup\n%%PageTrailer\n%%Trailer\n");
    let (d, warnings, read) = crate::layered_ai(&private(&library), part(), vec![], false, true, 1.0).unwrap();
    assert!(!read, "{warnings:?}");
    assert_eq!(brushed(&d), ["Pattern 1 2"], "{warnings:?}");
    assert_eq!(width(&d, "Pattern 1"), Some(9.0));
    assert_eq!(width(&d, "Pattern 1 2"), Some(4.0));

    // Both: the palette's swatch and the brush paint with the one pattern, added once.
    let both =
        format!("%!PS-Adobe-3.0 \n%%BoundingBox: 0 0 0 0\n%%BeginSetup\n{dots}{palette}{dot}{order}{spray}%%EndSetup\n%%PageTrailer\n%%Trailer\n");
    let (d, warnings, _) = crate::layered_ai(&private(&both), part(), vec![], false, true, 1.0).unwrap();
    assert_eq!(swatch_pattern(&d).as_deref(), Some("Pattern 1 2"), "{warnings:?}");
    assert_eq!(brushed(&d), ["Pattern 1 2"], "{warnings:?}");
    let names: Vec<&str> = d.patterns.iter().map(|p| p.name.as_str()).collect();
    assert_eq!(names, ["Pattern 1", "Pattern 1 2"]);
}

/// A `.ai` that comes in as its PDF part, whose layers can't be used or that has none, gets the
/// variables, data sets, active data set and lock of its editing data's variable library, and so
/// does an EPS that comes in as its page.
#[test]
fn ai_variable_library_pdf_fallback() {
    use vectorcraft_testkit::ai::{XmlValue, sample_variable_sets, variable_library_data, xml_element, xml_text};
    let check = |d: &Document, warnings: &[String]| {
        let vars = &d.variables;
        assert_eq!((vars.variables.len(), vars.datasets.len()), (5, 3), "{warnings:?}");
        assert!(vars.locked);
        assert_eq!(vars.active_dataset.as_deref(), Some("ds_two"));
    };
    let library = variable_library_data(&sample_variable_sets("variableAndTypes", &[]));
    // Layers that can't be used (an operator the reader doesn't know).
    let art = native(&format!("{library}{}", layer("Art", true, "1 Zz")));
    let (d, warnings, read) = crate::layered_ai(&private(&art), pdf_part(10.0, 86.0), vec![], false, true, 1.0).unwrap();
    assert!(!read, "{warnings:?}");
    check(&d, &warnings);
    assert!(!warnings.iter().any(|w| w.contains("variable library")), "{warnings:?}");
    // No layers at all.
    let (d, warnings, read) = crate::layered_ai(&private(&native(&library)), pdf_part(10.0, 86.0), vec![], false, true, 1.0).unwrap();
    assert!(!read, "{warnings:?}");
    check(&d, &warnings);
    // An EPS that comes in as its page.
    let r = import(&eps(&page_square(10, 10), &art)).unwrap();
    assert_eq!(names(&r.document), ["Layer 1"], "{:?}", r.warnings);
    check(&r.document, &r.warnings);
    // What can't be read is noted on each path.
    let graph = xml_element("v_graph", &[], &[xml_text(XmlValue::Str("a,b"))]);
    let partly = variable_library_data(&sample_variable_sets("variableAndTypes", &[graph]));
    let note = "the file's variable library was partly read (entries skipped: 1): the Variables panel lists the rest".to_string();
    let art = native(&format!("{partly}{}", layer("Art", true, "1 Zz")));
    let (_, warnings, _) = crate::layered_ai(&private(&art), pdf_part(10.0, 86.0), vec![], false, true, 1.0).unwrap();
    assert!(warnings.contains(&note), "{warnings:?}");
    let (_, warnings, _) = crate::layered_ai(&private(&native(&partly)), pdf_part(10.0, 86.0), vec![], false, true, 1.0).unwrap();
    assert!(warnings.contains(&note), "{warnings:?}");
    let r = import(&eps(&page_square(10, 10), &art)).unwrap();
    assert!(r.warnings.contains(&note), "{:?}", r.warnings);
    // The objects the library binds aren't those of the page: none is bound, and the note counts
    // the library's three bindings.
    let bindings = "the file's variable bindings weren't all read (bindings skipped: 3): those objects aren't bound to their variables".to_string();
    assert!(r.warnings.contains(&bindings), "{:?}", r.warnings);
    assert!(r.document.variables.bindings.is_empty());
    let (d, warnings, _) = crate::layered_ai(&private(&art), pdf_part(10.0, 86.0), vec![], false, true, 1.0).unwrap();
    assert!(warnings.contains(&bindings), "{warnings:?}");
    assert!(d.variables.bindings.is_empty());
}

/// The objects the variable library binds come in bound to its variables: type (made from the text
/// document), an object in a group, and a second object of the same variable, each found by its XML
/// id. A binding whose object isn't in the file, whose object isn't of the variable's kind (type
/// for a text variable), whose variable is of unknown kind, or whose reference can't be read binds
/// nothing, and the note counts them. Another object with the same id as the group is left alone.
#[test]
fn ai_variable_bindings_bind_the_objects_they_name() {
    use vectorcraft_testkit::ai::{XmlValue, named, variable_library_data, xml_element, xml_node};
    let declare = |name: &str, t: Option<&str>, art: Option<XmlValue>| {
        let mut attributes: Vec<(&str, XmlValue)> = t.map(|t| ("trait", XmlValue::Str(t))).into_iter().collect();
        attributes.push(("varName", XmlValue::Unicode(name)));
        attributes.extend(art.map(|a| ("docRef", a)));
        xml_node(1, "variable", XmlValue::Str(""), &attributes, &[])
    };
    let uid = |id: &str| format!("/XMLUIDREF : ({id}) ;");
    let declared = vec![
        declare("v_text", Some("textcontent"), Some(XmlValue::Raw(&uid("type_x5F_1")))),
        declare("v_shown", Some("visibility"), Some(XmlValue::Raw(&uid("square_x5F_1")))),
        declare("v_shown", Some("visibility"), Some(XmlValue::Raw(&uid("inner_x5F_1")))),
        declare("v_wrong", Some("textcontent"), Some(XmlValue::Raw(&uid("square_x5F_1")))),
        declare("v_gone", Some("visibility"), Some(XmlValue::Raw(&uid("nowhere")))),
        declare("v_odd", None, Some(XmlValue::Raw(&uid("square_x5F_1")))),
        declare("v_bad", Some("visibility"), Some(XmlValue::Str("square_x5F_1"))),
        declare("v_twice", Some("visibility"), Some(XmlValue::Raw(&uid("twice")))),
        declare("v_free", Some("visibility"), None),
    ];
    let set = xml_element("variableSet", &[("locked", "none")], &[xml_element("variables", &[], &declared)]);
    let library = variable_library_data(&xml_element("variableSets", &[], &[set]));
    let back = format!(
        "u\n{}\n{}U\n{}{}\n{}{}\n{}",
        square(10, 10),
        named("inner_x5F_1"),
        named("twice"),
        square(30, 10),
        named("square_x5F_1"),
        square(50, 10),
        named("twice")
    );
    let spare = format!("{}{}", text_object(0), named("type_x5F_1"));
    let doc = text_document(&[("Hi there\r", 0, (8200.0, 8180.0), (0.0, 0.0), 0.0)]);
    // The type is on a layer that shows and doesn't print (its fourth flag off), which the page
    // doesn't draw: it is made from the text document.
    let spare = layer("Spare", true, &spare).replace("1 1 1 1 0 0 1 0 79", "1 1 1 0 0 0 1 0 79");
    let art = native_with_text(&(library + &layer("Back", true, &back) + &spare), &doc);
    let page = [10, 30, 50].map(|x| page_square(x, 10)).join("\n");
    let r = import(&eps(&page, &art)).unwrap();
    assert_eq!(names(&r.document), ["Back", "Spare"], "{:?}", r.warnings);
    let back = r.document.layers[0].children().unwrap();
    let inner = back[0].children().unwrap()[0].id;
    let (square_id, type_id) = (back[1].id, r.document.layers[1].children().unwrap()[0].id);
    assert!(matches!(r.document.node(type_id).map(|n| &n.kind), Some(NodeKind::Text(_))), "{:?}", r.warnings);
    let vars = &r.document.variables;
    assert_eq!(vars.objects_of("v_text"), [type_id], "{:?}", r.warnings);
    let mut shown = vec![square_id, inner];
    shown.sort_unstable();
    assert_eq!(vars.objects_of("v_shown"), shown);
    assert_eq!(vars.bindings.len(), 3, "{:?}", vars.bindings);
    let note = "the file's variable bindings weren't all read (bindings skipped: 5): those objects aren't bound to their variables".to_string();
    assert!(r.warnings.contains(&note), "{:?}", r.warnings);
    assert!(!r.warnings.iter().any(|w| w.contains("variable library")), "{:?}", r.warnings);
}

/// A text variable bound to a story by the story's own XML id (`AI11_StoryUID` in the text object's
/// `/StoryDictionary`, not the object's `AI10_ArtUID`) binds the type made from that story, also
/// when the story is written twice, plainly and on `%_` lines, and leaves no note.
#[test]
fn a_text_variable_bound_to_its_story_binds_the_type() {
    use vectorcraft_testkit::ai::{XmlValue, named, variable_library_data, xml_element, xml_node};
    let declare = |name: &str, id: &str| {
        let docref = format!("/XMLUIDREF : ({id}) ;");
        let attributes = [("trait", XmlValue::Str("textcontent")), ("varName", XmlValue::Unicode(name)), ("docRef", XmlValue::Raw(&docref))];
        xml_node(1, "variable", XmlValue::Str(""), &attributes, &[])
    };
    let declared = vec![declare("v_name", "story_x5F_1"), declare("v_number", "story_x5F_2")];
    let set = xml_element("variableSet", &[("locked", "none")], &[xml_element("variables", &[], &declared)]);
    let library = variable_library_data(&xml_element("variableSets", &[], &[set]));
    let with_story = |story: u32, uid: &str| {
        text_object(story).replace(
            "2 /TextAntialiasing ,",
            &format!("/Dictionary :\n/XMLUID : ({uid}) ; (AI11_StoryUID) ,\n; /StoryDictionary ,\n2 /TextAntialiasing ,"),
        )
    };
    // Each story is also written on `%_` lines, before the plain copy for one and after it for the
    // other: the commented copy goes, and the story's id names the plain one.
    let commented = |text: String| text.lines().map(|l| format!("%_{l}\n")).collect::<String>();
    let spare = format!(
        "{}{}{}{}{}{}",
        commented(with_story(0, "story_x5F_1")),
        with_story(0, "story_x5F_1"),
        named("art_x5F_1"),
        with_story(1, "story_x5F_2"),
        named("art_x5F_2"),
        commented(with_story(1, "story_x5F_2"))
    );
    let doc = text_document(&[("Name\r", 0, (8200.0, 8180.0), (0.0, 0.0), 0.0), ("23\r", 0, (8200.0, 8150.0), (0.0, 0.0), 0.0)]);
    // A layer that shows and doesn't print, which the page doesn't draw: the type is made from the text document.
    let spare = layer("Spare", true, &spare).replace("1 1 1 1 0 0 1 0 79", "1 1 1 0 0 0 1 0 79");
    let art = native_with_text(&(library + &layer("Back", true, &square(10, 10)) + &spare), &doc);
    let r = import(&eps(&page_square(10, 10), &art)).unwrap();
    assert_eq!(names(&r.document), ["Back", "Spare"], "{:?}", r.warnings);
    let types: Vec<vectorcraft_doc::NodeId> =
        r.document.layers[1].children().unwrap().iter().filter(|n| matches!(n.kind, NodeKind::Text(_))).map(|n| n.id).collect();
    assert_eq!(types.len(), 2, "{:?}", r.warnings);
    let vars = &r.document.variables;
    assert_eq!(vars.objects_of("v_name"), [types[0]], "{:?}", r.warnings);
    assert_eq!(vars.objects_of("v_number"), [types[1]], "{:?}", r.warnings);
    assert!(!r.warnings.iter().any(|w| w.contains("variable bindings")), "{:?}", r.warnings);
}

/// An asset of the Asset Export collection that holds type holds the type made from the text
/// document, which takes the place of the object the editing data read (#9231).
#[test]
fn an_asset_holding_type_holds_the_type_made_from_the_text_document() {
    let art_id = |id: u32| format!("%_/ArtDictionary :\n%_{id} /Real (artId) ,\n%_;\n%_\n");
    let record = "%AI9_BeginDocumentData\n%_/Document :\n%_/Dictionary :\n%_/Dictionary :\n%_/Dictionary :\n\
                  %_(Title) /UnicodeString (AssetDict/AssetNameKey) ,\n%_/Dictionary :\n%_1 /Bool (2) ,\n%_; (AssetDict/ArtsKey) ,\n\
                  %_; (1) ,\n%_; (DocumentDict/ExportableAssetsKey) ,\n%_; /Recorded ,\n%_;\n%AI9_EndDocumentData\n";
    let spare = format!("{}{}{}", text_object(0), art_id(2), text_object(1));
    let doc = text_document(&[("Name\r", 0, (8200.0, 8180.0), (0.0, 0.0), 0.0), ("23\r", 0, (8200.0, 8150.0), (0.0, 0.0), 0.0)]);
    // A layer that shows and doesn't print, which the page doesn't draw: the type is made from the text document.
    let spare = layer("Spare", true, &spare).replace("1 1 1 1 0 0 1 0 79", "1 1 1 0 0 0 1 0 79");
    let art = native_with_text(&(record.to_string() + &layer("Back", true, &square(10, 10)) + &spare), &doc);
    let r = import(&eps(&page_square(10, 10), &art)).unwrap();
    let types: Vec<vectorcraft_doc::NodeId> =
        r.document.layers[1].children().unwrap().iter().filter(|n| matches!(n.kind, NodeKind::Text(_))).map(|n| n.id).collect();
    assert_eq!(types.len(), 2, "{:?}", r.warnings);
    let assets: Vec<(&str, Vec<vectorcraft_doc::NodeId>)> = r.document.assets.iter().map(|a| (a.name.as_str(), a.nodes.clone())).collect();
    assert_eq!(assets, [("Title", vec![types[0]])], "{:?}", r.warnings);
}

/// The Asset Export collection of the `/Document` dictionary: each asset's name and the ids of the
/// art it holds, keyed in the order given.
fn assets_record(assets: &[(&str, &[u32])]) -> String {
    let mut s = String::from("%AI9_BeginDocumentData\n%_/Document :\n%_/Dictionary :\n%_/Dictionary :\n");
    for (key, (name, arts)) in assets.iter().enumerate() {
        let arts: String = arts.iter().map(|a| format!("%_1 /Bool ({a}) ,\n")).collect();
        s += &format!(
            "%_/Dictionary :\n%_({name}) /UnicodeString (AssetDict/AssetNameKey) ,\n%_/Dictionary :\n{arts}%_; (AssetDict/ArtsKey) ,\n%_; ({}) ,\n",
            key + 1
        );
    }
    s + "%_; (DocumentDict/ExportableAssetsKey) ,\n%_; /Recorded ,\n%_;\n%AI9_EndDocumentData\n"
}

/// The dictionary after an object that gives it the id `id` (`artId`).
fn asset_art_id(id: u32) -> String {
    format!("%_/ArtDictionary :\n%_{id} /Real (artId) ,\n%_;\n%_\n")
}

/// An asset naming blank point type, which the import leaves out, keeps the rest of its art; one
/// that names only that type doesn't open (#9231).
#[test]
fn an_asset_of_blank_point_type_keeps_only_what_opens() {
    let frames = [area_frame(10.0, 50.0, 90.0, 90.0), point_frame(30.0, 30.0)];
    let doc = document_of(&frames, &[story("\\r", &[0], "/0 0", "/1 6.0"), story(" \\r", &[1], "/0 0", "/1 6.0")]);
    let body = format!("{}{}{}{}", text_object(0), asset_art_id(2), text_object(1), asset_art_id(3));
    let record = assets_record(&[("Both", &[2, 3]), ("Blank", &[3])]);
    let art = native_with_text(&(record + &layer("Art", true, &body)), &doc);
    let (d, notes) = crate::ai_alone(&private(&art)).unwrap();
    assert_eq!(text_kinds(&d), [("".to_string(), "area")], "{notes:?}");
    let mut area = vec![];
    d.walk(|n| {
        if matches!(n.kind, NodeKind::Text(_)) {
            area.push(n.id);
        }
    });
    let assets: Vec<(&str, Vec<vectorcraft_doc::NodeId>)> = d.assets.iter().map(|a| (a.name.as_str(), a.nodes.clone())).collect();
    assert_eq!(assets, [("Both", area)], "{notes:?}");
}

/// A story's XML id that another object's `AI10_ArtUID` also has, one on `%_` lines and one plain in
/// either order, names neither: the variable bound to it is left out with the bindings note, not
/// bound to the plain one.
#[test]
fn a_story_id_another_object_has_too_binds_neither() {
    use vectorcraft_testkit::ai::{XmlValue, named, variable_library_data, xml_element, xml_node};
    let declare = |name: &str, id: &str| {
        let docref = format!("/XMLUIDREF : ({id}) ;");
        let attributes = [("trait", XmlValue::Str("textcontent")), ("varName", XmlValue::Unicode(name)), ("docRef", XmlValue::Raw(&docref))];
        xml_node(1, "variable", XmlValue::Str(""), &attributes, &[])
    };
    let declared = vec![declare("v_a", "id_x5F_a"), declare("v_b", "id_x5F_b")];
    let set = xml_element("variableSet", &[("locked", "none")], &[xml_element("variables", &[], &declared)]);
    let library = variable_library_data(&xml_element("variableSets", &[], &[set]));
    let with_story = |story: u32, uid: &str| {
        text_object(story).replace(
            "2 /TextAntialiasing ,",
            &format!("/Dictionary :\n/XMLUID : ({uid}) ; (AI11_StoryUID) ,\n; /StoryDictionary ,\n2 /TextAntialiasing ,"),
        )
    };
    let commented = |text: String| text.lines().map(|l| format!("%_{l}\n")).collect::<String>();
    // `id_a`: another story's text object on `%_` lines has it, then a plain story. `id_b`: a plain
    // text object has it, then a story only on `%_` lines.
    let spare = format!(
        "{}{}{}{}{}{}",
        commented(with_story(1, "other_x5F_1")),
        named("id_x5F_a"),
        with_story(0, "id_x5F_a"),
        with_story(2, "other_x5F_2"),
        named("id_x5F_b"),
        commented(with_story(3, "id_x5F_b"))
    );
    let story = |text| (text, 0, (8200.0, 8180.0), (0.0, 0.0), 0.0);
    let doc = text_document(&[story("A\r"), story("B\r"), story("C\r"), story("D\r")]);
    let spare = layer("Spare", true, &spare).replace("1 1 1 1 0 0 1 0 79", "1 1 1 0 0 0 1 0 79");
    let art = native_with_text(&(library + &layer("Back", true, &square(10, 10)) + &spare), &doc);
    let r = import(&eps(&page_square(10, 10), &art)).unwrap();
    let vars = &r.document.variables;
    assert!(vars.objects_of("v_a").is_empty(), "{:?}", r.warnings);
    assert!(vars.objects_of("v_b").is_empty(), "{:?}", r.warnings);
    assert!(r.warnings.iter().any(|w| w.contains("variable bindings")), "{:?}", r.warnings);
}

/// Hidden, locked type whose style comes in as a group of its drawn look and the type (the look has
/// its own transparency) is hidden and locked on that group. A visibility variable bound to the
/// type binds the group, so showing it shows the type; a text variable still binds the type.
#[test]
fn a_visibility_variable_on_hidden_styled_type_binds_the_group_that_hides_it() {
    use vectorcraft_testkit::ai::{XmlValue, named, variable_library_data, xml_element, xml_node};
    let declare = |name: &str, t: &str| {
        let uid = "/XMLUIDREF : (type_x5F_1) ;";
        let attributes = [("trait", XmlValue::Str(t)), ("varName", XmlValue::Unicode(name)), ("docRef", XmlValue::Raw(uid))];
        xml_node(1, "variable", XmlValue::Str(""), &attributes, &[])
    };
    let declared = vec![declare("v_shown", "visibility"), declare("v_text", "textcontent")];
    let set = xml_element("variableSet", &[("locked", "none")], &[xml_element("variables", &[], &declared)]);
    let library = variable_library_data(&xml_element("variableSets", &[], &[set]));
    let doc = text_document(&[("Bang\r", 0, (8200.0, 8180.0), (0.0, 0.0), 0.0)]);
    let drawing = "0 0 1 0 k\n54 56 m\n100 56 L\n100 80 L\n54 80 L\nf";
    // The look at half opacity; the type hidden (`1 Xw`) and locked (`1 A`), with its XML id.
    let look = format!("0 Ae\nu\n/AI11Text :\n1 /FreeUndo ,\n0 /FrameIndex ,\n0 /StoryIndex ,\n;\n{drawing}\nU\n0 0.5 0 0 0 Xy\n0 0 Xd\n6 () XW\n");
    let own: String = text_object(0).lines().map(|l| format!("%_{l}\n")).collect();
    let styled = format!("{look}1 Xw\n1 A\n{own}{}1 (Unlisted) XW\n0 Xw\n0 A\n", named("type_x5F_1"));
    let art = native_with_text(&(library + &layer("Art", true, &styled)), &doc);
    let (d, notes) = crate::ai_alone(&private(&art)).unwrap();
    let a = d.layers[0].children().unwrap();
    let [group] = a.as_slice() else { panic!("one group of the look and the type: {a:#?} {notes:?}") };
    assert!(matches!(group.kind, NodeKind::Group { .. }) && !group.visible && group.locked, "{group:#?}");
    let type_id = group.children().unwrap().iter().find(|n| matches!(n.kind, NodeKind::Text(_))).map(|n| n.id);
    assert!(type_id.is_some(), "{group:#?}");
    let vars = &d.variables;
    assert_eq!(vars.objects_of("v_shown"), [group.id], "the hidden group, not the type in it: {notes:?}");
    assert_eq!(vars.objects_of("v_text").first().copied(), type_id, "{notes:?}");
}

/// Clipping type that took the place of its group is bound to the variables of both. It has one
/// visibility, so with a visibility variable on each, the first binds it and the note counts the
/// other. A variable must also bind every other individually hidden object that joined the type.
#[test]
fn clipping_type_is_bound_to_the_variables_of_its_group() {
    use vectorcraft_testkit::ai::{XmlValue, named, variable_library_data, xml_element, xml_node};
    let declare = |name: &str, t: &str, id: &str| {
        let uid = format!("/XMLUIDREF : ({id}) ;");
        let attributes = [("trait", XmlValue::Str(t)), ("varName", XmlValue::Unicode(name)), ("docRef", XmlValue::Raw(&uid))];
        xml_node(1, "variable", XmlValue::Str(""), &attributes, &[])
    };
    let (text, on_group) = (declare("v_text", "textcontent", "type_x5F_1"), declare("v_group", "visibility", "group_x5F_1"));
    let on_type = |variable: &str| declare(variable, "visibility", "type_x5F_1");
    let doc = text_document(&[("Bang\r", 0, (8200.0, 8180.0), (0.0, 0.0), 0.0)]);
    for (declared, hidden, group_bound, skipped) in [
        (vec![text.clone(), on_group.clone()], false, true, false),
        (vec![text.clone(), on_group.clone(), on_type("v_group")], false, true, false),
        (vec![text.clone(), on_group.clone()], true, false, true),
        (vec![text.clone(), on_group.clone(), on_type("v_group")], true, true, false),
        // The type's binding to a variable the group has too, declared later, is kept.
        (vec![text.clone(), declare("v_first", "visibility", "group_x5F_1"), on_type("v_group"), on_group.clone()], false, true, false),
        (vec![text, on_group, on_type("v_type")], false, true, true),
    ] {
        // The group opens while shown; only the text object is read with `Xw` set to 1.
        let own = text_object(0) + &named("type_x5F_1");
        let own = if hidden { format!("1 Xw\n{own}0 Xw\n") } else { own };
        let typed = format!("u\nH\n{own}U\n{}", named("group_x5F_1"));
        let clipped = format!("q\n0 0 1 0 k\n0 0 m\n100 0 L\n100 100 L\n0 100 L\nf\n{typed}Q\n");
        let set = xml_element("variableSet", &[("locked", "none")], &[xml_element("variables", &[], &declared)]);
        let library = variable_library_data(&xml_element("variableSets", &[], &[set]));
        let art = native_with_text(&(library + &layer("Art", true, &clipped)), &doc);
        let (d, notes) = crate::ai_alone(&private(&art)).unwrap();
        let a = d.layers[0].children().unwrap();
        let [group] = a.as_slice() else { panic!("one group: {a:#?} {notes:?}") };
        let text = group.children().unwrap().iter().find(|n| matches!(n.kind, NodeKind::Text(_))).expect("the type");
        assert_eq!(text.visible, !hidden, "{notes:?}");
        let vars = &d.variables;
        assert_eq!(vars.objects_of("v_text"), [text.id], "{notes:?}");
        let expected = if group_bound { vec![text.id] } else { vec![] };
        assert_eq!(vars.objects_of("v_group"), expected, "{notes:?}");
        assert!(vars.objects_of("v_type").is_empty(), "{notes:?}");
        assert_eq!(notes.iter().any(|n| n.contains("bindings skipped:")), skipped, "{notes:?}");
        if skipped {
            assert!(notes.iter().any(|n| n.contains("(bindings skipped: 1)")), "{notes:?}");
        }
    }
}

/// An EPS whose editing data can't be used, a palette with no layers among others, comes in as its
/// page with the swatches and color groups of that palette in place of the defaults.
#[test]
fn an_eps_that_comes_in_as_its_page_keeps_the_swatches_of_its_palette() {
    let r = import(&eps(&page_square(10, 10), &native(PALETTE))).unwrap();
    assert_eq!(names(&r.document), ["Layer 1"], "{:?}", r.warnings);
    let swatches: Vec<&str> = r.document.swatches.iter().map(|s| s.name.as_str()).collect();
    assert_eq!(swatches, ["[None]", "White"], "{:?}", r.warnings);
    let groups: Vec<&str> = r.document.swatch_groups.iter().map(|g| g.name.as_str()).collect();
    assert_eq!(groups, ["Inks"]);
}

#[test]
fn an_ai_file_gets_its_layers_and_the_art_outside_its_artboard() {
    // A square on the artboard, and one above it (the artboard is y 0 to 100 here).
    let art = native(&(layer("Jig", true, &square(10, 10)) + &layer("Parts", true, &square(30, 110)) + &layer("Old", false, &square(60, 60))));
    let (d, warnings, read) = crate::layered_ai(&private(&art), pdf_part(10.0, 86.0), vec!["a note".into()], false, false, 1.0).unwrap();
    assert_eq!(names(&d), ["Jig", "Parts", "Old"], "{warnings:?}");
    assert!(read);
    assert_eq!(warnings, ["a note"], "nothing else to say");
    let above = d.layers[1].children().unwrap()[0].visual_bounds().unwrap();
    assert!(above.y1 <= 0.0 + 1e-6, "the art above the artboard is kept, outside it: {above:?}");
    assert!(!d.layers[2].visible);
}

/// A `.ai` of versions 10 to 13, whose symbol instances are placed by a `TransformMatrix` on the
/// canvas, opens from its layers: the art outside its artboard, an instance among it, comes in,
/// rather than the PDF part alone, which has none of it.
#[test]
fn an_older_ai_files_symbols_keep_its_layers_and_the_art_outside_its_artboard() {
    // The template box's center is (50.5, 50.5): art space's origin is at canvas (8141, 8242). The
    // instance puts Box at (150, 50) in art space, right of the artboard (x 0 to 100).
    let instance = "/SymbolInstance :\n(Box) /SymbolRef ,\n1 0 0 1 8291 8192 /TransformMatrix\n;\n9 () XW";
    let layers = format!(
        "{}{}{}",
        stroked_box_symbol(),
        layer("Jig", true, &square(10, 10)),
        layer("Parts", true, &format!("{}\n{instance}", square(30, 110)))
    );
    let art = native(&layers).replacen("%AI5_NumLayers", "%AI3_TemplateBox: 50.5 50.5 50.5 50.5\n%AI5_NumLayers", 1);
    let (d, warnings, read) = crate::layered_ai(&private(&art), pdf_part(10.0, 86.0), vec![], false, false, 1.0).unwrap();
    assert!(read, "{warnings:?}");
    assert_eq!(names(&d), ["Jig", "Parts"], "{warnings:?}");
    let parts = d.layers[1].children().unwrap();
    let above = parts[0].visual_bounds().unwrap();
    assert!(above.y1 <= 1e-6, "the square above the artboard is kept, outside it: {above:?}");
    let NodeKind::SymbolInstance { symbol, .. } = &parts[1].kind else { panic!("an instance: {:?} {warnings:?}", parts[1].kind) };
    assert_eq!(symbol, "Box");
    let b = parts[1].visual_bounds_with(&d.symbol_boxes()).unwrap();
    let near = [b.x0 - 149.0, b.y0 - 49.5, b.x1 - 151.0, b.y1 - 50.5].iter().all(|v| v.abs() < 0.3);
    assert!(near, "the instance right of the artboard: {b:?}");
}

/// A `.ai` whose PDF part was read in points from a page of 10 points a unit (its `UserUnit`), and
/// whose editing data has the page in those units: its layers come in at the page's size, ten
/// times as large as the editing data has them, with stroke weights and dashes ten times as large.
/// Editing data with the page in points comes in as it is.
#[test]
fn editing_data_in_the_units_of_a_user_unit_page_comes_in_at_the_pages_size() {
    // A dashed line 2 units wide on a hidden layer, which the page doesn't draw.
    let line = "0 0 1 0 K\n2 w\n[4 2] 1 d\n10 50 m\n50 50 L\nS";
    let art = native(&(layer("Jig", true, &square(10, 10)) + &layer("Parts", true, &square(30, 110)) + &layer("Old", false, line)));
    let page = in_points(pdf_part(10.0, 86.0), 10.0);
    let first = |d: &Document, l: usize| d.layers[l].children().unwrap()[0].visual_bounds().unwrap();
    let near = |r: craft_geom::Rect, want: [f64; 4]| [r.x0, r.y0, r.x1, r.y1].iter().zip(want).all(|(a, b)| (a - b).abs() < 1e-6);
    let (d, w, read) = crate::layered_ai(&private(&art), page.clone(), vec![], false, false, 10.0).unwrap();
    assert!(read, "{w:?}");
    assert_eq!(names(&d), ["Jig", "Parts", "Old"]);
    assert_eq!(d.artboards[0].rect, craft_geom::Rect::new(0.0, 0.0, 1000.0, 1000.0));
    // The square on the artboard and the one above it, ten times as large and as far from its corner.
    assert!(near(first(&d, 0), [100.0, 860.0, 140.0, 900.0]), "{:?}", first(&d, 0));
    assert!(near(first(&d, 1), [300.0, -140.0, 340.0, -100.0]), "{:?}", first(&d, 1));
    let stroke = d.layers[2].children().unwrap()[0].appearance.stroke().cloned().unwrap();
    let dash = stroke.dash.unwrap();
    assert_eq!((stroke.width, dash.pattern, dash.offset), (20.0, vec![40.0, 20.0], 10.0));
    // Read as if its page had no `UserUnit`, the editing data is for another page.
    let (_, w, read) = crate::layered_ai(&private(&art), page.clone(), vec![], false, false, 1.0).unwrap();
    assert!(!read && w.iter().any(|w| w.contains("for a 100 × 100 pt page, the file's 1000 × 1000 pt page at 1:10")), "{w:?}");
    // Editing data with the page in points.
    let points = native(&layer("Jig", true, "0 0 1 0 k\n100 100 m\n140 100 L\n140 140 L\n100 140 L\nf")).replace(" 0 0 100 100", " 0 0 1000 1000");
    let (d, w, read) = crate::layered_ai(&private(&points), page, vec![], false, false, 10.0).unwrap();
    assert!(read, "{w:?}");
    assert_eq!(d.artboards[0].rect, craft_geom::Rect::new(0.0, 0.0, 1000.0, 1000.0));
    assert!(near(first(&d, 0), [100.0, 860.0, 140.0, 900.0]), "{:?}", first(&d, 0));
}

/// The graphic styles of a `.ai` whose editing data is in the units of a `UserUnit` page come in
/// with their stroke weights as large as the art's; the default styles stay as they are.
#[test]
fn graphic_styles_in_the_units_of_a_user_unit_page_come_in_at_the_pages_size() {
    let line = "/KnownStyle :\n(Line) /Name ,\n/ActiveStyle :\n/CompoundFilter :\n(Chain Style Filter) 0 0 /Filter ,\n1 /Visible ,\n\
                /BasicFilter :\n(Stroke Style Filter) 0 0 /Filter ,\n1 /Visible ,\n/Dictionary : /NotRecorded ,\n\
                /StrokeStyle : 0 R\n0 0 0 0 0 0 1 XA\n0 J 0 j 2 w 10 M []0 d\n0 XR\n1 0 Xd\n/Def ;\n (StrokeStyle) ,\n; /Dict ;\n /Part ,\n;\n";
    let styles = format!("%AI9_BeginArtStyles\n{line}%AI9_EndArtStyles\n%AI9_BeginArtStyleList\n(Line)\n%AI9_EndArtStyleList\n");
    let page = in_points(pdf_part(10.0, 86.0), 10.0);
    let art = native(&format!("{styles}{}", layer("Jig", true, &square(10, 10)) + &layer("Parts", true, &square(30, 110))));
    let (d, w, read) = crate::layered_ai(&private(&art), page.clone(), vec![], false, false, 10.0).unwrap();
    assert!(read, "{w:?}");
    let widths: Vec<(&str, f64)> = d.graphic_styles.iter().map(|g| (g.name.as_str(), g.appearance.stroke_width())).collect();
    assert_eq!(widths, [("Line", 20.0)]);
    let art = native(&(layer("Jig", true, &square(10, 10)) + &layer("Parts", true, &square(30, 110))));
    let (d, w, read) = crate::layered_ai(&private(&art), page, vec![], false, false, 10.0).unwrap();
    assert!(read, "{w:?}");
    assert_eq!(d.graphic_styles, Document::new(1.0, 1.0).graphic_styles);
}

/// #779: a `.ai`'s ruler guides come in as guides of their layers, at the page's size when the
/// editing data is in the units of a `UserUnit` page.
#[test]
fn an_ai_files_ruler_guides_come_in_on_their_layers() {
    // Across the canvas (16,383 points around the template box's centre, 50 50) at y 40, and
    // across the artboard at x 20.
    let guides = "-8141.5 40 m\n8241.5 40 L\n(N) *\n20 0 m\n20 100 L\n(N) *\n";
    let art = native(&layer("Jig", true, &format!("{}\n{guides}", square(10, 10))));
    let art = art.replacen("%AI5_NumLayers", "%AI3_TemplateBox: 50 50 50 50\n%AI5_NumLayers", 1);
    for k in [1.0, 10.0] {
        let page = in_points(pdf_part(10.0, 86.0), k);
        let (d, w, read) = crate::layered_ai(&private(&art), page, vec![], false, false, k).unwrap();
        assert!(read, "{w:?}");
        let jig = d.layers[0].id;
        let want = [
            vectorcraft_doc::Guide { layer: Some(jig), ..vectorcraft_doc::Guide::new(false, 60.0 * k) },
            vectorcraft_doc::Guide { artboard: Some(d.artboards[0].id), layer: Some(jig), ..vectorcraft_doc::Guide::new(true, 20.0 * k) },
        ];
        assert_eq!(guide_lines(&d), want);
        assert_eq!(d.layers[0].children().map_or(0, |c| c.iter().filter(|c| !c.is_ruler_guide()).count()), 1, "the square alone");
    }
}

/// An EPS whose page is its art's box keeps only its first artboard, and the guides of that one:
/// the ruler guides of the artboards left out go with them.
#[test]
fn an_eps_of_its_art_box_keeps_the_guides_of_its_first_artboard() {
    let point = |x: u32, y: u32, n: u8| format!("%_{x} {y} /RealPointRelToROrigin\n%_ (PositionPoint{n}) ,\n");
    let board = |x0: u32, x1: u32| format!("%_/Dictionary :\n{}{}%_; ,\n", point(x0, 50, 1), point(x1, 0, 2));
    let array = format!("%_/Array :\n{}{}%_; (ArtboardArray) ,\n", board(0, 50), board(50, 100));
    let boards = format!("%_/Document :\n%_/Dictionary :\n{array}%_; /NotRecorded ,\n%_;\n");
    let guides = "25 0 m\n25 50 L\n(N) *\n75 0 m\n75 50 L\n(N) *\n";
    let art = native(&format!("{boards}{}", layer("Art", true, &format!("{}\n{guides}", square(10, 10)))));
    let r = import(&eps(&page_square(10, 10), &art)).unwrap();
    assert_eq!(names(&r.document), ["Art"], "{:?}", r.warnings);
    assert_eq!(r.document.artboards.len(), 1);
    let (board, layer) = (r.document.artboards[0].id, r.document.layers[0].id);
    assert_eq!(
        guide_lines(&r.document),
        [vectorcraft_doc::Guide { artboard: Some(board), layer: Some(layer), ..vectorcraft_doc::Guide::new(true, 25.0) }]
    );
}

/// A PDF part read from a `UserUnit` page cropped to the art: the art's box, not the artboard, is
/// the page in the editing data's units, so the layers are read at the page's size, with their
/// artboard.
#[test]
fn a_user_unit_page_cropped_to_the_art_is_read_in_its_units() {
    // A 50 × 50 artboard, art over 100 × 100 (its bounding box), and a page of that box at 10 pt a
    // unit: 1000 × 1000 pt.
    let art = native(&layer("Jig", true, &square(10, 10))).replace("%AI3_Cropmarks: 0 0 100 100", "%AI3_Cropmarks: 0 0 50 50");
    let page = in_points(pdf_part(10.0, 86.0), 10.0);
    let (d, w, read) = crate::layered_ai(&private(&art), page, vec![], false, false, 10.0).unwrap();
    assert!(read, "{w:?}");
    assert_eq!(d.artboards[0].rect.size(), craft_geom::Size::new(500.0, 500.0));
    // The square, 36 down the artboard, ten times as large and as far.
    let b = d.layers[0].children().unwrap()[0].visual_bounds().unwrap();
    assert!([b.x0 - 100.0, b.y0 - 360.0, b.x1 - 140.0, b.y1 - 400.0].iter().all(|v| v.abs() < 1e-6), "{b:?}");
}

/// A PDF part whose pages are each cropped to all of the art holds the art once a page: the type
/// of the pages after the first is that type again, and only the first page's goes into the
/// layers.
#[test]
fn type_on_the_copies_of_a_page_cropped_to_the_art_is_read_once() {
    // A 50 × 50 artboard, art over 100 × 100, a text object with no story in the file, and two
    // pages of the art's box in a row, 20 apart, each with the square and the type.
    let art = native(&layer("Art", true, &(square(10, 10) + &text_object(0)))).replace("%AI3_Cropmarks: 0 0 100 100", "%AI3_Cropmarks: 0 0 50 50");
    let mut pdf = pdf_part(10.0, 86.0);
    let mut second = pdf.artboards[0].clone();
    (second.id, second.rect) = (2, craft_geom::Rect::new(120.0, 0.0, 220.0, 100.0));
    pdf.artboards.push(second);
    let copy = pdf_part(130.0, 86.0).layers[0].children().unwrap()[0].as_ref().clone();
    let layer_id = pdf.layers[0].id;
    let id = pdf.alloc_id();
    pdf.insert(Some(layer_id), 1, Node { id, ..copy }).unwrap();
    for x in [30.0, 150.0] {
        let style = vectorcraft_doc::CharStyle { size: 14.0, ..Default::default() };
        let text = vectorcraft_doc::TextObject::point(craft_geom::Point::new(x, 40.0), "Hi", style);
        let id = pdf.alloc_id();
        pdf.insert(Some(layer_id), 2, Node::new(id, NodeKind::Text(Box::new(text)))).unwrap();
    }
    let (d, w, read) = crate::layered_ai(&private(&art), pdf, vec![], false, false, 1.0).unwrap();
    assert!(read, "{w:?}");
    let texts = text_of(&d.layers[0]);
    // The first page's type, where the art has it: 50 above the artboard's top.
    assert_eq!(texts.iter().map(|t| t.plain_text()).collect::<Vec<_>>(), ["Hi"], "{w:?}");
    let [.., e, f] = texts[0].xf.as_coeffs();
    assert!((e - 30.0).abs() < 1e-6 && (f + 10.0).abs() < 1e-6, "{:?}", texts[0].xf);
}

/// A PDF saved with only the second of its two artboards has a page for that one, while its
/// editing data keeps both: the layers are compared with the page on that artboard, and the page's
/// type goes there.
#[test]
fn a_pdf_of_its_second_artboard_is_compared_on_that_artboard() {
    // Two 100-point artboards side by side, 50 apart (art space, y up), a square on each, and a
    // text object with no story in the file.
    let board = |x0: i32| {
        format!(
            "%_/Dictionary :\n%_{x0} 100 /RealPointRelToROrigin\n%_ (PositionPoint1) ,\n%_{} 0 /RealPointRelToROrigin\n%_ (PositionPoint2) ,\n%_; ,\n",
            x0 + 100
        )
    };
    let boards = format!("%_/Document :\n%_/Dictionary :\n%_/Array :\n{}{}%_; (ArtboardArray) ,\n%_; /NotRecorded ,\n%_;\n", board(0), board(150));
    let art = native(&(boards + &layer("Art", true, &(square(10, 10) + "\n" + &square(180, 50) + "\n" + &text_object(0)))));
    // The page: the second artboard, its square 30 from the left and 46 down, and the type.
    let mut pdf = pdf_part(30.0, 46.0);
    let style = vectorcraft_doc::CharStyle { size: 14.0, ..Default::default() };
    let text = vectorcraft_doc::TextObject::point(craft_geom::Point::new(40.0, 20.0), "Hi", style);
    let (layer_id, id) = (pdf.layers[0].id, pdf.alloc_id());
    pdf.insert(Some(layer_id), 1, Node::new(id, NodeKind::Text(Box::new(text)))).unwrap();
    for explicit_crop in [false, true] {
        let layers = crate::AiLayers::decode(&private(&art));
        let layers = if explicit_crop { layers.with_pdf_crop_box() } else { layers };
        let (d, w, read) = crate::layered_ai_from(layers, pdf.clone(), vec![], false, false, 1.0, crate::NameEncoding::default()).unwrap();
        assert!(read, "{w:?}");
        assert_eq!(d.artboards.len(), 2, "both artboards are kept");
        let texts = text_of(&d.layers[0]);
        assert_eq!(texts.iter().map(|t| t.plain_text()).collect::<Vec<_>>(), ["Hi"], "{w:?}");
        let [.., e, f] = texts[0].xf.as_coeffs();
        assert!((e - 190.0).abs() < 1e-6 && (f - 20.0).abs() < 1e-6, "on the second artboard: {:?}", texts[0].xf);
    }
}

/// Two 100-point artboards, the second 50 below the first (art space, y up), as the editing data
/// lists them.
const TWO_BOARDS: &str = "%_/Document :\n%_/Dictionary :\n%_/Array :\n\
    %_/Dictionary :\n%_0 100 /RealPointRelToROrigin\n%_ (PositionPoint1) ,\n%_100 0 /RealPointRelToROrigin\n%_ (PositionPoint2) ,\n%_; ,\n\
    %_/Dictionary :\n%_0 -50 /RealPointRelToROrigin\n%_ (PositionPoint1) ,\n%_100 -150 /RealPointRelToROrigin\n%_ (PositionPoint2) ,\n%_; ,\n\
    %_; (ArtboardArray) ,\n%_; /NotRecorded ,\n%_;\n";

/// The PDF part of a file with [`TWO_BOARDS`]: a page for each artboard in a row, the first with a
/// square at (10, 86), and the second with one at (`x`, `y`) of its own when given.
fn two_pages(second: Option<(f64, f64)>) -> Document {
    let mut page = pdf_part(10.0, 86.0);
    let mut board = page.artboards[0].clone();
    (board.id, board.rect) = (2, craft_geom::Rect::new(120.0, 0.0, 220.0, 100.0));
    page.artboards.push(board);
    if let Some((x, y)) = second {
        let other = pdf_part(120.0 + x, y);
        let square = page.reid(&other.layers[0].children().unwrap()[0]);
        let layer = page.layers[0].id;
        page.insert(Some(layer), 1, square).unwrap();
    }
    page
}

/// Every explicit crop page must match an editing artboard, including pages after the first.
#[test]
fn an_explicit_crop_box_checks_every_page_size() {
    let art = private(&native(&(TWO_BOARDS.to_string() + &layer("Art", true, &square(10, 10)))));
    let open =
        |page| crate::layered_ai_from(crate::AiLayers::decode(&art).with_pdf_crop_box(), page, vec![], false, true, 1.0, Default::default()).unwrap();
    let page = two_pages(None);
    let (_, notes, read) = open(page.clone());
    assert!(read, "matching sizes accept trusted editing art: {notes:?}");
    let mut mismatch = page;
    mismatch.artboards[1].rect.x1 += 20.0;
    let expected = mismatch.artboards.clone();
    let (fallback, notes, read) = open(mismatch);
    assert!(!read, "{notes:?}");
    assert_eq!(fallback.artboards, expected);
    assert!(notes.iter().any(|n| n.contains("artboards do not match the PDF crop boxes")), "{notes:?}");
    let (_, notes, read) = open(Document::new(120.0, 100.0));
    assert!(!read, "a mismatched first page fails too: {notes:?}");
    assert!(notes.iter().any(|n| n.contains("editing data is for a")), "{notes:?}");
}

/// The layers are compared with every page: art that they draw on the second artboard and its page
/// doesn't sends the file to its PDF part, as it would on the first.
#[test]
fn art_only_the_layers_draw_on_the_second_artboard_makes_the_file_come_in_as_its_pdf_part() {
    // A 60-point square on the second artboard, 20 from its left and 20 down.
    let big = "0 0 1 0 k\n20 -130 m\n80 -130 L\n80 -70 L\n20 -70 L\nf";
    let art = native(&(TWO_BOARDS.to_string() + &layer("Live", true, &square(10, 10)) + &layer("Second", true, big)));
    let (d, w, read) = crate::layered_ai(&private(&art), two_pages(None), vec![], false, false, 1.0).unwrap();
    assert!(!read, "{w:?}");
    assert_ne!(names(&d), ["Live", "Second"], "{w:?}");
    assert!(w.iter().any(|w| w.contains("differs from the page's")), "{w:?}");
    // The same square on the first artboard, which its page doesn't draw either.
    let big = "0 0 1 0 k\n20 20 m\n80 20 L\n80 80 L\n20 80 L\nf";
    let art = native(&(TWO_BOARDS.to_string() + &layer("Live", true, &square(10, 10)) + &layer("Second", true, big)));
    let (_, w, read) = crate::layered_ai(&private(&art), two_pages(None), vec![], false, false, 1.0).unwrap();
    assert!(!read && w.iter().any(|w| w.contains("differs from the page's")), "{w:?}");
}

/// Art that the second page draws and the layers don't sends the file to its PDF part too.
#[test]
fn art_only_the_second_page_draws_makes_the_file_come_in_as_its_pdf_part() {
    let art = native(&(TWO_BOARDS.to_string() + &layer("Live", true, &square(10, 10))));
    // A 60-point square on the second page, 20 from its left and 20 down.
    let mut page = two_pages(None);
    let path = craft_geom::shapes::rectangle(craft_geom::Rect::new(140.0, 20.0, 200.0, 80.0));
    let paint = vectorcraft_color::Paint::solid(vectorcraft_color::Color::cmyk(0.0, 0.0, 0.0, 1.0));
    let appearance = vectorcraft_doc::Appearance {
        items: vec![vectorcraft_doc::AppearanceItem::Fill(vectorcraft_doc::FillLayer::new(paint))],
        ..Default::default()
    };
    let node = Node::path(page.alloc_id(), path, appearance);
    let layer_id = page.layers[0].id;
    page.insert(Some(layer_id), 1, node).unwrap();
    let (_, w, read) = crate::layered_ai(&private(&art), page, vec![], false, false, 1.0).unwrap();
    assert!(!read, "{w:?}");
    assert!(w.iter().any(|w| w.contains("differs from the page's")), "{w:?}");
}

/// A PDF saved with some of the artboards, not starting with the first, can hold any of the
/// others after it: its later pages aren't compared with the artboards that follow the first.
#[test]
fn the_later_pages_of_a_pdf_of_some_artboards_are_not_compared() {
    // Four 100-point artboards side by side, 50 apart (art space, y up), a 4-point square on the
    // first, second and fourth, and a 60-point square on the third.
    let board = |x0: i32| {
        format!(
            "%_/Dictionary :\n%_{x0} 100 /RealPointRelToROrigin\n%_ (PositionPoint1) ,\n%_{} 0 /RealPointRelToROrigin\n%_ (PositionPoint2) ,\n%_; ,\n",
            x0 + 100
        )
    };
    let boards = format!(
        "%_/Document :\n%_/Dictionary :\n%_/Array :\n{}{}{}{}%_; (ArtboardArray) ,\n%_; /NotRecorded ,\n%_;\n",
        board(0),
        board(150),
        board(300),
        board(450)
    );
    let big = "0 0 1 0 k\n320 20 m\n380 20 L\n380 80 L\n320 80 L\nf";
    let art = native(&(boards + &layer("Art", true, &(square(10, 10) + "\n" + &square(180, 50) + "\n" + big + "\n" + &square(460, 30)))));
    // The PDF part: a page for the second artboard, then one for the fourth.
    let mut pdf = pdf_part(30.0, 46.0);
    let mut second = pdf.artboards[0].clone();
    (second.id, second.rect) = (2, craft_geom::Rect::new(120.0, 0.0, 220.0, 100.0));
    pdf.artboards.push(second);
    let other = pdf_part(130.0, 66.0);
    let fourth = pdf.reid(&other.layers[0].children().unwrap()[0]);
    let layer_id = pdf.layers[0].id;
    pdf.insert(Some(layer_id), 1, fourth).unwrap();
    let (d, w, read) = crate::layered_ai(&private(&art), pdf, vec![], false, false, 1.0).unwrap();
    assert!(read, "{w:?}");
    assert_eq!(d.artboards.len(), 4, "{w:?}");
}

/// The editing data of four 100-point artboards side by side, 50 apart (art space, y up), with a
/// 4-point square on each at (`squares[i]`, 10 + 20 × i), and a text object with no story in the
/// file.
fn four_boards_with_type(squares: [u32; 4]) -> String {
    let board = |x0: u32| {
        format!(
            "%_/Dictionary :\n%_{x0} 100 /RealPointRelToROrigin\n%_ (PositionPoint1) ,\n%_{} 0 /RealPointRelToROrigin\n%_ (PositionPoint2) ,\n%_; ,\n",
            x0 + 100
        )
    };
    let boards = (0..4u32).map(|i| board(i * 150)).collect::<String>();
    let boards = format!("%_/Document :\n%_/Dictionary :\n%_/Array :\n{boards}%_; (ArtboardArray) ,\n%_; /NotRecorded ,\n%_;\n");
    let art: Vec<String> = (0..4u32).map(|i| square(i * 150 + squares[i as usize], 10 + 20 * i)).collect();
    native(&(boards + &layer("Art", true, &(art.join("\n") + "\n" + &text_object(0)))))
}

/// The PDF part of a file with [`four_boards_with_type`] saved with two of its artboards: a page
/// for each in a row, page `i` with a square `squares[i].0` from its left and `squares[i].1` up
/// from its bottom, and "Hi" 30 from the second page's left and 20 down.
fn two_pages_with_type(squares: [(f64, u32); 2]) -> Document {
    let at = |(x, y): (f64, u32), page: f64| pdf_part(page + x, 100.0 - f64::from(y) - 4.0);
    let mut pdf = at(squares[0], 0.0);
    let mut second = pdf.artboards[0].clone();
    (second.id, second.rect) = (2, craft_geom::Rect::new(120.0, 0.0, 220.0, 100.0));
    pdf.artboards.push(second);
    let other = at(squares[1], 120.0);
    let square = pdf.reid(&other.layers[0].children().unwrap()[0]);
    let layer_id = pdf.layers[0].id;
    pdf.insert(Some(layer_id), 1, square).unwrap();
    let style = vectorcraft_doc::CharStyle { size: 14.0, ..Default::default() };
    let text = vectorcraft_doc::TextObject::point(craft_geom::Point::new(150.0, 20.0), "Hi", style);
    let id = pdf.alloc_id();
    pdf.insert(Some(layer_id), 2, Node::new(id, NodeKind::Text(Box::new(text)))).unwrap();
    pdf
}

/// A PDF saved with artboards that don't follow one another has a page for each: the type on a
/// later page goes to the artboard that page shows, not to the one after the previous page's.
#[test]
fn type_on_a_later_page_of_a_pdf_of_some_artboards_goes_to_its_artboard() {
    // The squares 10, 20, 30 and 40 from each artboard's left.
    let art = four_boards_with_type([10, 20, 30, 40]);
    // Pages for the second and fourth artboards. The fourth artboard starts at x 450, so the type
    // 30 from its left is at x 480.
    let (d, w, read) = crate::layered_ai(&private(&art), two_pages_with_type([(20.0, 30), (40.0, 70)]), vec![], false, false, 1.0).unwrap();
    assert!(read, "{w:?}");
    assert_eq!(d.artboards.len(), 4, "{w:?}");
    let texts = text_of(&d.layers[0]);
    assert_eq!(texts.iter().map(|t| t.plain_text()).collect::<Vec<_>>(), ["Hi"], "{w:?}");
    let [.., e, f] = texts[0].xf.as_coeffs();
    assert!((e - 480.0).abs() < 1e-6 && (f - 20.0).abs() < 1e-6, "on the fourth artboard: {:?}", texts[0].xf);
}

/// A PDF saved with the first and third of four artboards: the type on its second page goes to
/// the third artboard.
#[test]
fn type_on_the_second_page_of_a_pdf_of_the_first_and_third_artboards_goes_to_the_third() {
    let art = four_boards_with_type([10, 20, 30, 40]);
    // The third artboard starts at x 300, so the type 30 from its left is at x 330.
    let (d, w, read) = crate::layered_ai(&private(&art), two_pages_with_type([(10.0, 10), (30.0, 50)]), vec![], false, false, 1.0).unwrap();
    assert!(read, "{w:?}");
    assert_eq!(d.artboards.len(), 4, "{w:?}");
    let texts = text_of(&d.layers[0]);
    assert_eq!(texts.iter().map(|t| t.plain_text()).collect::<Vec<_>>(), ["Hi"], "{w:?}");
    let [.., e, f] = texts[0].xf.as_coeffs();
    assert!((e - 330.0).abs() < 1e-6 && (f - 20.0).abs() < 1e-6, "on the third artboard: {:?}", texts[0].xf);
}

/// An EPS whose page is its art's box: an object the layers can't draw takes the page's art from
/// that box, when the editing data's first artboard has the page's size elsewhere.
#[test]
fn an_unread_object_of_an_eps_of_its_art_box_takes_the_page_art_on_that_box() {
    let point = |x: u32, y: u32, n: u8| format!("%_{x} {y} /RealPointRelToROrigin\n%_ (PositionPoint{n}) ,\n");
    let board = |x0: u32| format!("%_/Dictionary :\n{}{}%_; ,\n", point(x0, 100, 1), point(x0 + 100, 0, 2));
    let array = format!("%_/Array :\n{}{}%_; (ArtboardArray) ,\n", board(200), board(0));
    let boards = format!("%_/Document :\n%_/Dictionary :\n{array}%_; /NotRecorded ,\n%_;\n");
    let symbol = format!("%AI14_BeginSymbol\n(Dot) 0 Ae\n{}\n%AI10_EndSymbol\n", square(0, 0));
    let instance = "/SymbolInstance :\n(Dot) /SymbolRef ,\n[1 0 0 1 50 10] /Matrix ,\n;";
    let layers = layer("Live", true, &square(10, 10)) + &layer("Mixed", true, &format!("{instance}\n{}", square(70, 10)));
    let art = native(&format!("{boards}{symbol}{layers}"));
    let cyan = page_square(50, 10).replace("0 0 1 0 setcmykcolor", "1 0 0 0 setcmykcolor");
    let page = format!("{}\n{cyan}\n{}", page_square(10, 10), page_square(70, 10));
    let r = import(&eps(&page, &art)).unwrap();
    assert_eq!(names(&r.document), ["Live", "Mixed"], "{:?}", r.warnings);
    assert_eq!(kinds(&r.document.layers[1]), ["group[1]", "path"], "{:?}", r.warnings);
    replacement_is_cyan(&r.document, 1, 0);
}

/// Layers that draw each page's art on its artboard come in.
#[test]
fn layers_that_match_every_page_come_in() {
    // A square on the second artboard, 50 from its left and 46 down, which its page draws too.
    let second = "0 0 1 0 k\n50 -100 m\n54 -100 L\n54 -96 L\n50 -96 L\nf";
    let art = native(&(TWO_BOARDS.to_string() + &layer("Live", true, &square(10, 10)) + &layer("Second", true, second)));
    let (d, w, read) = crate::layered_ai(&private(&art), two_pages(Some((50.0, 46.0))), vec![], false, false, 1.0).unwrap();
    assert!(read, "{w:?}");
    assert_eq!(names(&d), ["Live", "Second"], "{w:?}");
    assert!(w.is_empty(), "{w:?}");
}

/// Layers that draw each page's art come in from [`TWO_BOARDS`] changed to `boards`.
fn two_boards_come_in(boards: String) {
    let second = "0 0 1 0 k\n50 -100 m\n54 -100 L\n54 -96 L\n50 -96 L\nf";
    let art = native(&(boards + &layer("Live", true, &square(10, 10)) + &layer("Second", true, second)));
    let (d, w, read) = crate::layered_ai(&private(&art), two_pages(Some((50.0, 46.0))), vec![], false, false, 1.0).unwrap();
    assert!(read, "{w:?}");
    assert_eq!(names(&d), ["Live", "Second"], "{w:?}");
}

/// A first artboard up to half a point larger than its page is compared on an area of the page's
/// size.
#[test]
fn a_first_artboard_a_little_wider_than_its_page_is_compared_on_the_pages_size() {
    two_boards_come_in(TWO_BOARDS.replace("%_100 0 /", "%_100.3 0 /"));
}

/// A later artboard up to half a point smaller than its page is compared on an area of the page's
/// size.
#[test]
fn a_second_artboard_a_little_shorter_than_its_page_is_compared_on_the_pages_size() {
    two_boards_come_in(TWO_BOARDS.replace("%_100 -150", "%_100 -149.7"));
}

/// A text object the second page doesn't draw is left out even when the first page differs by more
/// than the comparison allows.
#[test]
fn an_unseen_text_object_on_the_second_page_is_weighed_while_the_first_page_differs() {
    let doc = text_document(&[("Ghost\r", 0, (8200.0, 8330.0), (0.0, 0.0), 0.0)]);
    let big = "0 0 1 0 k\n20 20 m\n80 20 L\n80 80 L\n20 80 L\nf";
    let art = native_with_text(&(TWO_BOARDS.to_string() + &layer("Art", true, &(square(10, 10) + "\n" + big + "\n" + &text_object(0)))), &doc);
    // The first page draws the 60-point square in black.
    let mut page = two_pages(None);
    let path = craft_geom::shapes::rectangle(craft_geom::Rect::new(20.0, 20.0, 80.0, 80.0));
    let paint = vectorcraft_color::Paint::solid(vectorcraft_color::Color::cmyk(0.0, 0.0, 0.0, 1.0));
    let appearance = vectorcraft_doc::Appearance {
        items: vec![vectorcraft_doc::AppearanceItem::Fill(vectorcraft_doc::FillLayer::new(paint))],
        ..Default::default()
    };
    let node = Node::path(page.alloc_id(), path, appearance);
    let layer_id = page.layers[0].id;
    page.insert(Some(layer_id), 1, node).unwrap();
    let (d, w, read) = crate::layered_ai(&private(&art), page, vec![], false, false, 1.0).unwrap();
    assert!(read, "{w:?}");
    let mut texts = vec![];
    d.walk(|n| {
        if let NodeKind::Text(t) = &n.kind {
            texts.push(t.plain_text());
        }
    });
    assert!(texts.is_empty(), "{w:?}");
    assert!(w.iter().any(|w| w.contains("doesn't draw")), "{w:?}");
}

/// A text object on the second artboard that its page doesn't draw is weighed as one on the first
/// is: it is taken out, unless its layer doesn't print.
#[test]
fn a_text_object_the_second_page_doesnt_draw_is_left_out_unless_its_layer_doesnt_print() {
    // "Ghost" 38.5 down the second artboard (150 below the first's anchor in the canvas).
    let doc = text_document(&[("Ghost\r", 0, (8200.0, 8330.0), (0.0, 0.0), 0.0)]);
    let all_text = |d: &Document| {
        let mut all = vec![];
        d.walk(|n| {
            if let NodeKind::Text(t) = &n.kind {
                all.push(t.plain_text());
            }
        });
        all
    };
    let art = native_with_text(&(TWO_BOARDS.to_string() + &layer("Art", true, &(square(10, 10) + "\n" + &text_object(0)))), &doc);
    let (d, w, read) = crate::layered_ai(&private(&art), two_pages(None), vec![], false, false, 1.0).unwrap();
    assert!(read, "{w:?}");
    assert!(all_text(&d).is_empty(), "{w:?}");
    assert!(w.iter().any(|w| w.contains("doesn't draw")), "{w:?}");
    // On a layer that shows and doesn't print, it stays.
    let tips = layer("Tips", true, &text_object(0)).replace("1 1 1 1 0 0 1 0 79", "1 1 1 0 0 0 1 0 79");
    let art = native_with_text(&(TWO_BOARDS.to_string() + &layer("Art", true, &square(10, 10)) + &tips), &doc);
    let (d, w, read) = crate::layered_ai(&private(&art), two_pages(None), vec![], false, false, 1.0).unwrap();
    assert!(read, "{w:?}");
    assert_eq!(names(&d), ["Art", "Tips"], "{w:?}");
    assert_eq!(all_text(&d), ["Ghost"], "{w:?}");
    assert!(!w.iter().any(|w| w.contains("doesn't draw")), "{w:?}");
}

#[test]
fn an_ai_file_that_cant_be_read_through_its_editing_data_keeps_its_pdf_part() {
    let pdf = pdf_part(10.0, 86.0);
    // No editing data this reads.
    let (d, w, read) = crate::layered_ai(b"nothing", pdf.clone(), vec![], false, false, 1.0).unwrap();
    assert_eq!(d.layers.len(), pdf.layers.len());
    assert!(w.is_empty() && !read);
    // Editing data that isn't for this page: neither its artboard nor its art's box is the page.
    let other = native(&layer("Jig", true, &square(10, 10))).replace(" 0 0 100 100", " 0 0 50 50");
    let (d, w, _) = crate::layered_ai(&private(&other), pdf.clone(), vec![], false, false, 1.0).unwrap();
    assert_eq!(names(&d), names(&pdf));
    assert!(w.iter().any(|w| w.contains("for a 50 × 50 pt page, the file's 100 × 100 pt page at 1:2")), "{w:?}");
    // A page cropped to the art's box, not the artboard, is that art's page: the layers are read,
    // with their artboard.
    let cropped = native(&layer("Jig", true, &square(10, 10))).replace("%AI3_Cropmarks: 0 0 100 100", "%AI3_Cropmarks: 0 0 50 50");
    let (d, w, read) = crate::layered_ai(&private(&cropped), pdf.clone(), vec![], false, false, 1.0).unwrap();
    assert!(read, "{w:?}");
    assert_eq!(names(&d), ["Jig"]);
    assert_eq!(d.artboards[0].rect.size(), craft_geom::Size::new(50.0, 50.0));
}

/// #2034: editing data for a page of another size gives both sizes in points, in an EPS's note and
/// in a `.ai`'s.
#[test]
fn editing_data_for_a_page_of_another_size_names_both_sizes() {
    let art = native(&layer("Jig", true, &square(10, 10))).replace(" 0 0 100 100", " 0 0 600 400");
    let file = String::from_utf8(eps(&page_square(10, 10), &art)).unwrap().replace("%%BoundingBox: 0 0 100 100", "%%BoundingBox: 0 0 612 792");
    let r = import(file.as_bytes()).unwrap();
    assert_eq!(names(&r.document), ["Jig", "Layer 1"], "{:?}", r.warnings);
    let note = "the file's layers weren't read (its editing data is for a 600 × 400 pt page, not the file's 612 × 792 pt page): it comes in as its page, on a layer above its layers, which come in empty";
    assert!(r.warnings.iter().any(|w| w == note), "{:?}", r.warnings);
    // A `.ai` whose PDF part has an A4 page.
    let (_, w, read) = crate::layered_ai(&private(&art), Document::new(595.2756, 841.8898), vec![], false, false, 1.0).unwrap();
    let note = "the file's layers weren't read from its editing data (its editing data is for a 600 × 400 pt page, not the file's 595.276 × 841.89 pt page): they come from its PDF part";
    assert!(!read && w.iter().any(|w| w == note), "{w:?}");
}

/// #2033: an EPS whose layers can't be used (here its editing data is for another page) still
/// keeps its layer tree: the layers come in empty, in their order and with their names and
/// options (sublayers too), and the page comes in on a layer above them, under a name none of
/// them has.
#[test]
fn an_eps_whose_layers_cant_be_used_keeps_its_layer_tree() {
    // Unlocked 0 (locked), printing 0.
    let locked = layer("Locked", true, &layer("Sub", true, &square(20, 20))).replacen("1 1 1 1 0 0 1 0", "1 1 0 0 0 0 1 0", 1);
    let layers = [layer("Layer 1", true, ""), locked, layer("Hidden", false, &square(50, 50))].concat();
    let art = native(&layers).replace(" 0 0 100 100", " 0 0 600 400");
    let r = import(&eps(&page_square(10, 10), &art)).unwrap();
    let d = &r.document;
    assert_eq!(names(d), ["Layer 1", "Locked", "Hidden", "Layer 6"], "{:?}", r.warnings);
    let [back, locked, hidden, page] = &d.layers[..] else { panic!("{:?}", names(d)) };
    assert!(back.extras().auto_layer_name.is_none());
    assert!(locked.extras().auto_layer_name.is_none() && hidden.extras().auto_layer_name.is_none());
    assert_eq!(page.extras().auto_layer_name, Some(6));
    let options = |l: &Node| (l.visible, l.locked, matches!(l.kind, NodeKind::Layer { printable: true, .. }));
    assert_eq!(
        [options(back), options(locked), options(hidden), options(page)],
        [(true, false, true), (true, true, false), (false, false, true), (true, false, true)]
    );
    assert!(back.children().unwrap().is_empty() && hidden.children().unwrap().is_empty());
    let [sub] = &locked.children().unwrap()[..] else { panic!("{locked:?}") };
    assert!(sub.name.as_deref() == Some("Sub") && sub.children().unwrap().is_empty());
    assert_eq!(page.children().unwrap().len(), 1, "the page's square");
    let mut ids = std::collections::BTreeSet::new();
    d.walk(|n| assert!(ids.insert(n.id), "{:?} twice", n.id));
    let note = "the file's layers weren't read (its editing data is for a 600 × 400 pt page, not the file's 100 × 100 pt page): it comes in as its page, on a layer above its layers, which come in empty";
    assert!(r.warnings.iter().any(|w| w == note), "{:?}", r.warnings);
}

/// #2034: editing data whose page is the file's at another scale (a Large Canvas file without its
/// scale, for one) gives that scale, the editing data's page to the file's.
#[test]
fn editing_data_for_the_page_at_another_scale_names_the_scale() {
    let art = native(&layer("Jig", true, &square(10, 10)));
    let note = |file: &str| {
        let r = import(file.as_bytes()).unwrap();
        assert_eq!(names(&r.document), ["Jig", "Layer 1"], "{:?}", r.warnings);
        r.warnings.into_iter().find(|w| w.contains("its editing data is for")).unwrap_or_default()
    };
    let file = String::from_utf8(eps(&page_square(10, 10), &art)).unwrap();
    let ten = file.replace("%%BoundingBox: 0 0 100 100", "%%BoundingBox: 0 0 1000 1000");
    assert_eq!(
        note(&ten),
        "the file's layers weren't read (its editing data is for a 100 × 100 pt page, the file's 1000 × 1000 pt page at 1:10): it comes in as its page, on a layer above its layers, which come in empty"
    );
    let wide = file.replace("%%BoundingBox: 0 0 100 100", "%%BoundingBox: 0 0 250 250");
    assert!(note(&wide).contains("for a 100 × 100 pt page, the file's 250 × 250 pt page at 1:2.5)"));
    let half = file.replace("%%BoundingBox: 0 0 100 100", "%%BoundingBox: 0 0 50 50");
    assert!(note(&half).contains("for a 100 × 100 pt page, the file's 50 × 50 pt page at 2:1)"));
    // A scale that rounds to 1:1 isn't given.
    let large = art.replace(" 0 0 100 100", " 0 0 2000 2000");
    let (_, w, _) = crate::layered_ai(&private(&large), Document::new(2000.8, 2000.8), vec![], false, false, 1.0).unwrap();
    assert!(w.iter().any(|w| w.contains("for a 2000 × 2000 pt page, not the file's 2000.8 × 2000.8 pt page)")), "{w:?}");
}

/// Page-size warnings use points even when comparison uses user-space or declared canvas units.
#[test]
fn scaled_page_size_mismatches_report_points_without_scaling_the_ratio() {
    for (unit, canvas) in [(10.0_f64, 1.0), (1.0, 10.0), (1.0, 1.0)] {
        for (width, height, suffix) in [(50.0, 50.0, "at 2:1"), (50.0, 40.0, "")] {
            let art = native_large_canvas(100.0, canvas, &layer("Art", true, &square(10, 10)))
                .replace("BoundingBox: 0 0 100 100", &format!("BoundingBox: 0 0 {width} {height}"));
            let scale = unit.max(canvas);
            let page = Document::new(width * scale, height * scale);
            let expected = page.clone();
            let (doc, notes, read) = crate::layered_ai_from(
                crate::AiLayers::decode(&private(&art)).with_pdf_crop_box(),
                page,
                vec![],
                false,
                true,
                unit,
                Default::default(),
            )
            .unwrap();
            assert!(!read, "{notes:?}");
            assert_eq!(doc.artboards, expected.artboards);
            assert_eq!(doc.layers, expected.layers);
            let dimensions = format!(
                "for a {} × {} pt page, {}the file's {} × {} pt page",
                100.0 * scale,
                100.0 * scale,
                if suffix.is_empty() { "not " } else { "" },
                width * scale,
                height * scale,
            );
            assert!(notes.iter().any(|n| n.contains(&dimensions) && n.contains(suffix)), "{notes:?}");
        }
        // A matching scaled page still accepts its editable layers.
        let art = native_large_canvas(100.0, canvas, &layer("Art", true, &square(10, 10)));
        let (_, notes, read) = crate::layered_ai_from(
            crate::AiLayers::decode(&private(&art)).with_pdf_crop_box(),
            Document::new(100.0 * unit.max(canvas), 100.0 * unit.max(canvas)),
            vec![],
            false,
            true,
            unit,
            Default::default(),
        )
        .unwrap();
        assert!(read, "{notes:?}");
    }
}

/// Editing data that can't be decompressed leaves the `.ai` as its PDF part, after its notes, with a
/// note saying why its layers weren't read, which counts as a loss.
#[test]
fn an_ai_file_whose_editing_data_cant_be_decompressed_says_so() {
    let pdf = pdf_part(10.0, 86.0);
    for (private, why) in [
        (&b"%AI12_CompressedDataxx"[..], "its zlib compression is damaged"),
        (b"%AI24_ZStandard_Data nothing", "its Zstandard compression is damaged"),
    ] {
        let (d, w, read) = crate::layered_ai(private, pdf.clone(), vec!["a note".into()], false, false, 1.0).unwrap();
        assert!(!read);
        assert_eq!(names(&d), names(&pdf));
        assert_eq!(w, ["a note".to_string(), format!("the file's layers weren't read from its editing data ({why}): they come from its PDF part")]);
        assert!(crate::is_loss(&w[1]), "{w:?}");
    }
}

/// #2031: a Large Canvas editing copy (`%AI24_LargeCanvasScale: 10`) writes its art and boxes at
/// 1/10 scale; the import scales them back, so its layers are read instead of being rejected as
/// another page's — with the art at the page's size. Art that doesn't match the page at that
/// scale is still another page's.
#[test]
fn a_large_canvas_eps_keeps_its_layers_at_the_pages_size() {
    // 10 art units for the page's 100 points: a 0.4-unit square at (5, 5) is the page's 4-point
    // square at (50, 50).
    let art = native_large_canvas(10.0, 10.0, &layer("Art", true, "0 0 1 0 k\n5 5 m\n5.4 5 L\n5.4 5.4 L\n5 5.4 L\nf"));
    let r = import(&eps(&page_square(50, 50), &art)).unwrap();
    let d = &r.document;
    assert_eq!(names(d), ["Art"], "{:?}", r.warnings);
    assert!(r.warnings.is_empty(), "{:?}", r.warnings);
    let b = d.layers[0].children().unwrap()[0].visual_bounds().unwrap();
    assert!((b.x0 - 50.0).abs() < 1e-6 && (b.y0 - 46.0).abs() < 1e-6, "at the page's place: {b:?}");
    assert!((b.width() - 4.0).abs() < 1e-6 && (b.height() - 4.0).abs() < 1e-6, "at the page's size: {b:?}");
    // A declared scale the art doesn't fit still makes it another page's.
    let art = native_large_canvas(20.0, 10.0, &layer("Art", true, &square(10, 10)));
    let r = import(&eps(&page_square(10, 10), &art)).unwrap();
    assert_eq!(names(&r.document), ["Art", "Layer 1"], "{:?}", r.warnings);
    assert!(r.warnings.iter().any(|w| w.contains("for a 200 × 200 pt page, the file's 100 × 100 pt page at 2:1")), "{:?}", r.warnings);
    // A `.ai` keeps its art space: its PDF part is read at the size it declares.
    let art = native_large_canvas(100.0, 10.0, &layer("Art", true, &square(10, 10)));
    let (d, w, read) = crate::layered_ai(&private(&art), pdf_part(10.0, 86.0), vec![], false, false, 1.0).unwrap();
    assert!(read && names(&d) == ["Art"], "{w:?}");
}

/// The graphic styles of a Large Canvas editing copy come in at the page's size, as its art does, and
/// an object drawn with one stays linked to it.
#[test]
fn a_large_canvas_eps_keeps_its_graphic_styles_at_the_pages_size() {
    let line = "/KnownStyle :\n(Line) /Name ,\n/ActiveStyle :\n/CompoundFilter :\n(Chain Style Filter) 0 0 /Filter ,\n1 /Visible ,\n\
                /BasicFilter :\n(Stroke Style Filter) 0 0 /Filter ,\n1 /Visible ,\n/Dictionary : /NotRecorded ,\n\
                /StrokeStyle : 0 R\n0 0 0 0 0 0 1 XA\n0 J 0 j 0.2 w 10 M []0 d\n0 XR\n1 0 Xd\n/Def ;\n (StrokeStyle) ,\n; /Dict ;\n /Part ,\n;\n";
    let styles = format!("%AI9_BeginArtStyles\n{line}%AI9_EndArtStyles\n%AI9_BeginArtStyleList\n(Line)\n%AI9_EndArtStyleList\n");
    let square = "5 5 m\n5.4 5 L\n5.4 5.4 L\n5 5.4 L\n";
    let hidden: String = square.lines().map(|l| format!("%_{l}\n")).collect();
    let styled = format!("0 Ae\nu\n0 0 1 0 K\n0.2 w\n{square}s\nU\n{hidden}%_n\n1 (Line) XW\n");
    let art = native_large_canvas(10.0, 10.0, &format!("{styles}{}", layer("Art", true, &styled)));
    let r = import(&eps(&page_square(50, 50), &art)).unwrap();
    let d = &r.document;
    assert_eq!(names(d), ["Art"], "{:?}", r.warnings);
    let widths: Vec<(&str, f64)> = d.graphic_styles.iter().map(|g| (g.name.as_str(), g.appearance.stroke_width())).collect();
    assert_eq!(widths, [("Line", 2.0)]);
    let object = &d.layers[0].children().unwrap()[0];
    assert_eq!((object.appearance.stroke_width(), object.extras().graphic_style), (2.0, Some(1)), "{object:#?}");
}

/// The definition of the symbol Box: a rectangle 2 × 1 about the origin, stroked 0.4 wide.
fn stroked_box_symbol() -> String {
    let art = "0 0 0 1 K\n0.4 w\n-1 -0.5 m\n-1 0.5 L\n1 0.5 L\n1 -0.5 L\n-1 -0.5 L\nS\n";
    format!("%AI5_Begin_NonPrinting\n{}%AI5_End_NonPrinting--\n", symbol_def("Box", art, 5))
}

/// The art of `d`'s symbol Box ([`stroked_box_symbol`]) is ten times as large, its stroke 4 wide,
/// and its instance on `d`'s second layer, placed in the file at twice its size about (`x`, `y`),
/// keeps that scale and draws a box of 40 × 20 about `center`.
fn box_symbol_at_ten_times(d: &Document, center: (f64, f64), notes: &[String]) {
    let art = &d.symbols.iter().find(|s| s.name == "Box").unwrap_or_else(|| panic!("{notes:?}")).art;
    let b = art.geometric_bounds().unwrap();
    let close = |r: craft_geom::Rect, e: [f64; 4]| [r.x0, r.y0, r.x1, r.y1].iter().zip(e).all(|(a, b)| (a - b).abs() < 1e-6);
    assert!(close(b, [-10.0, -5.0, 10.0, 5.0]), "the art at the page's size: {b:?} {notes:?}");
    let mut widths = vec![];
    art.walk(&mut |n| {
        if matches!(n.kind, NodeKind::Path { .. }) {
            widths.push(n.appearance.stroke_width());
        }
    });
    assert_eq!(widths, [4.0], "{notes:?}");
    let instance = d.layers[1].children().unwrap().first().unwrap_or_else(|| panic!("{:#?} {notes:?}", d.layers));
    let NodeKind::SymbolInstance { xf, .. } = &instance.kind else { panic!("an instance: {:?}", instance.kind) };
    let [a, b0, c, d0, ..] = xf.as_coeffs();
    assert!((a.hypot(b0) - 2.0).abs() < 1e-9 && (c.hypot(d0) - 2.0).abs() < 1e-9, "the instance's own scale: {xf:?}");
    let (x, y) = center;
    assert!(close(xf.transform_rect_bbox(b), [x - 20.0, y - 10.0, x + 20.0, y + 10.0]), "{:?}", xf.transform_rect_bbox(b));
}

/// The symbols of a Large Canvas editing copy come in at the page's size, as its art does: their
/// art and its strokes ten times as large, and each instance with the scale the file gives it,
/// drawn where and as large as before.
#[test]
fn a_large_canvas_eps_keeps_its_symbols_at_the_pages_size() {
    let instance = "/SymbolInstance :\n(Box) /SymbolRef ,\n2 0 0 -2 5 5 /RTransformMatrix\n;\n9 () XW";
    let square = "0 0 1 0 k\n5 5 m\n5.4 5 L\n5.4 5.4 L\n5 5.4 L\nf";
    let art = native_large_canvas(10.0, 10.0, &format!("{}{}{}", stroked_box_symbol(), layer("Art", true, square), layer("Box", false, instance)));
    let r = import(&eps(&page_square(50, 50), &art)).unwrap();
    assert_eq!(names(&r.document), ["Art", "Box"], "{:?}", r.warnings);
    box_symbol_at_ten_times(&r.document, (50.0, 50.0), &r.warnings);
}

/// The 9-slice guides of a symbol of a Large Canvas editing copy are at its art's scale: those a
/// quarter in from the edges of the 2 × 1 box, whose stroke reaches 0.2 past them, are a quarter in
/// once the art is ten times as large.
#[test]
fn a_large_canvas_eps_keeps_its_symbols_nine_slice_guides() {
    let guides = "%_1 /Bool (AI13PatternEnableGuides) ,\n%_0.7 1.7 0.95 0.45 0 0 /RealMatrix\n%_ (AI13Pattern9SliceScalingGridKey) ,\n%_;\n";
    let symbol = stroked_box_symbol().replacen("%_;\n", guides, 1);
    let art = native_large_canvas(10.0, 10.0, &format!("{symbol}{}", layer("Art", true, "0 0 1 0 k\n5 5 m\n5.4 5 L\n5.4 5.4 L\n5 5.4 L\nf")));
    let r = import(&eps(&page_square(50, 50), &art)).unwrap();
    let g = r.document.symbol_nine_slice("Box").unwrap_or_else(|| panic!("{:?}", r.warnings));
    assert!([g.left, g.top, g.right, g.bottom].iter().all(|v| (v - 0.25).abs() < 1e-6), "{g:?}");
}

/// A large canvas `.ai` 100 units square at a scale of 10, with the symbol Box
/// ([`stroked_box_symbol`]) and an instance of it at twice its size about (50, 50), its header
/// carrying `creator` when given, read with its PDF part, on a page whose PDF part can't be read,
/// and without a page.
fn large_canvas_ai_box_reads(creator: Option<&str>) -> Vec<(&'static str, Document, Vec<String>)> {
    let instance = "/SymbolInstance :\n(Box) /SymbolRef ,\n2 0 0 -2 50 50 /RTransformMatrix\n;\n9 () XW";
    let layers = format!("{}{}{}", stroked_box_symbol(), layer("Art", true, &square(10, 10)), layer("Box", false, instance));
    let mut art = native_large_canvas(100.0, 10.0, &layers);
    if let Some(creator) = creator {
        art = art.replacen("%!PS-Adobe-3.0 \n", &format!("%!PS-Adobe-3.0 \n%%Creator: {creator}\n"), 1);
    }
    let data = private(&art);
    let (d, notes, read) = crate::layered_ai(&data, in_points(pdf_part(10.0, 86.0), 10.0), vec![], false, false, 1.0).unwrap();
    assert!(read, "{notes:?}");
    let on_page = crate::ai_alone_on_page(&data, (1000.0, 1000.0), 10.0, Default::default()).unwrap();
    let no_page = crate::ai_alone(&data).unwrap();
    vec![("PDF part", d, notes), ("on a page", on_page.0, on_page.1), ("no page", no_page.0, no_page.1)]
}

/// A `.ai` whose editing data is read at its declared large canvas scale has its symbols scaled
/// with the art, as an EPS has, however the file opens.
#[test]
fn a_large_canvas_ai_keeps_its_symbols_at_the_pages_size() {
    for (how, d, notes) in large_canvas_ai_box_reads(None) {
        let notes: Vec<String> = notes.into_iter().chain([how.to_string()]).collect();
        box_symbol_at_ten_times(&d, (500.0, 500.0), &notes);
    }
}

/// A large canvas `.ai` that VectorCraft wrote (its `%%Creator`) has its symbols defined at their
/// own size, as its `.ai` save writes them: their art keeps that size, and the instance, scaled with
/// the layers, draws the same box, however the file opens.
#[test]
fn a_large_canvas_ai_vectorcraft_wrote_keeps_its_symbols_at_their_own_size() {
    for (how, d, notes) in large_canvas_ai_box_reads(Some(crate::ai_editing::CREATOR_TEXT)) {
        let art = &d.symbols.iter().find(|s| s.name == "Box").unwrap_or_else(|| panic!("{how}: {notes:?}")).art;
        let b = art.geometric_bounds().unwrap();
        assert_eq!(b, craft_geom::Rect::new(-1.0, -0.5, 1.0, 0.5), "{how}: {notes:?}");
        let instance = d.layers[1].children().unwrap().first().unwrap_or_else(|| panic!("{how}: {:#?} {notes:?}", d.layers));
        let NodeKind::SymbolInstance { xf, .. } = &instance.kind else { panic!("{how}: an instance: {:?}", instance.kind) };
        let drawn = xf.transform_rect_bbox(b);
        let close = [drawn.x0 - 480.0, drawn.y0 - 490.0, drawn.x1 - 520.0, drawn.y1 - 510.0].iter().all(|v| v.abs() < 1e-6);
        assert!(close, "{how}: {drawn:?}");
    }
}

#[test]
fn type_with_a_listed_art_style_is_linked_to_its_graphic_style() {
    let doc = text_document(&[("Bang\r", 0, (8200.0, 8180.0), (0.0, 0.0), 0.0)]);
    let drawing = "0 0 1 0 k\n54 56 m\n100 56 L\n100 80 L\n54 80 L\nf";
    let look = format!("u\n/AI11Text :\n1 /FreeUndo ,\n0 /FrameIndex ,\n0 /StoryIndex ,\n;\n{drawing}\nU\n9 () XW\n");
    let own: String = text_object(0).lines().map(|l| format!("%_{l}\n")).collect();
    let list = "%AI9_BeginArtStyleList\n(Comic)\n%AI9_EndArtStyleList\n";
    let art = native_with_text(&(comic_style() + list + &layer("Art", true, &format!("{look}{own}1 (Comic) XW\n"))), &doc);
    let (d, notes) = crate::ai_alone(&private(&art)).unwrap();
    assert_eq!(d.graphic_styles.iter().map(|g| (g.name.as_str(), g.id)).collect::<Vec<_>>(), [("Comic", 1)]);
    let mut texts = vec![];
    d.walk(|n| {
        if matches!(n.kind, NodeKind::Text(_)) {
            texts.push(n.extras().graphic_style);
        }
    });
    assert_eq!(texts, [Some(1)], "{notes:?}");
}

/// A `.ai` whose layers can't be read comes in as its PDF part, a page per artboard in a row; its
/// pages still go where its editing data puts its artboards, with their art, and keep their names (#1068).
#[test]
fn an_ai_file_read_as_its_pdf_part_keeps_its_artboard_layout() {
    // Two 100-point artboards, the second below the first (art space, y up).
    let board = |x0: i32, y0: i32| {
        format!(
            "%_/Dictionary :\n%_{x0} {} /RealPointRelToROrigin\n%_ (PositionPoint1) ,\n%_{} {y0} /RealPointRelToROrigin\n%_ (PositionPoint2) ,\n%_(at {x0} {y0}) /UnicodeString (Name) ,\n%_; ,\n",
            y0 + 100,
            x0 + 100
        )
    };
    let boards = |list: &[(i32, i32)]| {
        let all: String = list.iter().map(|(x, y)| board(*x, *y)).collect();
        format!("%_/Document :\n%_/Dictionary :\n%_/Array :\n{all}%_; (ArtboardArray) ,\n%_; /NotRecorded ,\n%_;\n")
    };
    // An operator this doesn't know, so the layers aren't read.
    let unread = |list: &[(i32, i32)]| native(&(boards(list) + &layer("Art", true, &(square(10, 10) + "\n1 Zz"))));
    // The PDF part: the pages side by side, 20 points apart, a square on each.
    let mut pdf = pdf_part(10.0, 10.0);
    let second = pdf_part(130.0, 10.0).layers[0].children().unwrap()[0].clone();
    let mut second = (*second).clone();
    second.id = pdf.alloc_id();
    let layer_id = pdf.layers[0].id;
    pdf.insert(Some(layer_id), 1, second).unwrap();
    let mut page = pdf.artboards[0].clone();
    (page.id, page.rect) = (2, craft_geom::Rect::new(120.0, 0.0, 220.0, 100.0));
    pdf.artboards.push(page);
    let squares = |d: &Document| d.layers[0].children().unwrap().iter().map(|n| n.visual_bounds().unwrap().origin()).collect::<Vec<_>>();
    let (d, w, read) = crate::layered_ai(&private(&unread(&[(0, 0), (0, -150)])), pdf.clone(), vec![], false, false, 1.0).unwrap();
    assert!(!read && w.iter().any(|w| w.contains("layers weren't read")), "{w:?}");
    let rects: Vec<_> = d.artboards.iter().map(|a| a.rect).collect();
    assert_eq!(rects, [craft_geom::Rect::new(0.0, 0.0, 100.0, 100.0), craft_geom::Rect::new(0.0, 150.0, 100.0, 250.0)]);
    let board_names: Vec<_> = d.artboards.iter().map(|a| a.name.as_str()).collect();
    assert_eq!(board_names, ["at 0 0", "at 0 -150"]);
    let moved = squares(&d);
    assert!((moved[0] - squares(&pdf)[0]).hypot() < 1e-6, "the first page's art stays: {moved:?}");
    assert!((moved[1] - craft_geom::Point::new(10.0, 160.0)).hypot() < 1e-6, "the second's goes with its page: {moved:?}");
    // Artboards that don't match the pages leave them in a row.
    for list in [&[(0, 0)][..], &[(0, 0), (0, -150), (200, 0)]] {
        let (d, _, _) = crate::layered_ai(&private(&unread(list)), pdf.clone(), vec![], false, false, 1.0).unwrap();
        assert_eq!(d.artboards[1].rect, pdf.artboards[1].rect, "{list:?}");
        assert_eq!(d.artboards[1].name, pdf.artboards[1].name, "{list:?}");
    }
    // Pages read in points from a user space of 10 points a unit, with artboards in those units:
    // the same layout, ten times as large.
    let (d, _, read) = crate::layered_ai(&private(&unread(&[(0, 0), (0, -150)])), in_points(pdf.clone(), 10.0), vec![], false, false, 10.0).unwrap();
    assert!(!read);
    let rects: Vec<_> = d.artboards.iter().map(|a| a.rect).collect();
    assert_eq!(rects, [craft_geom::Rect::new(0.0, 0.0, 1000.0, 1000.0), craft_geom::Rect::new(0.0, 1500.0, 1000.0, 2500.0)]);
    let moved = squares(&d);
    assert!((moved[1] - craft_geom::Point::new(100.0, 1600.0)).hypot() < 1e-6, "the second's art goes with its page: {moved:?}");
}

/// A `.ai` read as its PDF part opens on the page of the artboard its editing data names as the
/// active one (`CropAreaActive`), also when the reading stops before the artboards.
#[test]
fn an_ai_file_read_as_its_pdf_part_keeps_its_active_artboard() {
    let board = |x0: i32| {
        format!(
            "%_/Dictionary :\n%_{x0} 100 /RealPointRelToROrigin\n%_ (PositionPoint1) ,\n%_{} 0 /RealPointRelToROrigin\n%_ (PositionPoint2) ,\n%_; ,\n",
            x0 + 100
        )
    };
    // `before` in the document's data, before the artboards; an operator this doesn't know, so the
    // layers aren't read.
    let unread = |before: &str, active: &str| {
        let boards = format!(
            "%_/Document :\n%_/Dictionary :\n{before}%_/Array :\n{}{}%_; (ArtboardArray) ,\n{active}%_; /NotRecorded ,\n%_;\n",
            board(0),
            board(120)
        );
        native(&(boards + &layer("Art", true, &(square(10, 10) + "\n1 Zz"))))
    };
    let mut pdf = pdf_part(10.0, 10.0);
    let mut page = pdf.artboards[0].clone();
    (page.id, page.rect) = (2, craft_geom::Rect::new(120.0, 0.0, 220.0, 100.0));
    pdf.artboards.push(page);
    let opened = |before: &str, active: &str| {
        let (d, w, read) = crate::layered_ai(&private(&unread(before, active)), pdf.clone(), vec![], false, false, 1.0).unwrap();
        assert!(!read && w.iter().any(|w| w.contains("layers weren't read")), "{w:?}");
        d.opened_artboard
    };
    let stops = "%_/Array :\n%_/Dictionary :\nLB\n";
    // Another entry, a dictionary of its own, between the array and the entry.
    let between = "%_/Dictionary :\n%_1 /Int (Other) ,\n%_; (Inner) ,\n%_1 /Int (CropAreaActive) ,\n";
    for before in ["", stops] {
        assert_eq!(opened(before, "%_1 /Int (CropAreaActive) ,\n"), Some(2), "{before}");
        assert_eq!(opened(before, between), Some(2), "{before}");
        assert_eq!(opened(before, "%_0 /Int (CropAreaActive) ,\n"), None, "{before}");
        assert_eq!(opened(before, ""), None, "{before}");
        // A `CropAreaActive` of a dictionary inside the holder is not the holder's.
        assert_eq!(opened(before, "%_/Dictionary :\n%_1 /Int (CropAreaActive) ,\n%_; (Inner) ,\n"), None, "{before}");
    }
    // The entry before the array, after what stops the reading.
    assert_eq!(opened(&format!("{stops}%_; ,\n%_; (Art) ,\n%_1 /Int (CropAreaActive) ,\n"), ""), Some(2));
    // What stops the reading between the array and the entry.
    assert_eq!(opened("", "%_/Dictionary :\nLB\n%_; (Inner) ,\n%_1 /Int (CropAreaActive) ,\n"), Some(2));
    // Lines ended by carriage returns.
    let (d, ..) =
        crate::layered_ai(&private(&unread(stops, "%_1 /Int (CropAreaActive) ,\n").replace('\n', "\r")), pdf.clone(), vec![], false, false, 1.0)
            .unwrap();
    assert_eq!(d.opened_artboard, Some(2));
}

/// A `.ai` whose editing data has artboards and no layers comes in as its PDF part, open on the
/// page of the artboard the editing data names as the active one when there is a page per artboard
/// of its size.
#[test]
fn an_ai_file_with_no_layers_keeps_its_active_artboard() {
    let board = |x0: i32| {
        format!(
            "%_/Dictionary :\n%_{x0} 100 /RealPointRelToROrigin\n%_ (PositionPoint1) ,\n%_{} 0 /RealPointRelToROrigin\n%_ (PositionPoint2) ,\n%_; ,\n",
            x0 + 100
        )
    };
    let no_layers = |active: &str| {
        native(&format!(
            "%_/Document :\n%_/Dictionary :\n%_/Array :\n{}{}%_; (ArtboardArray) ,\n{active}%_; /NotRecorded ,\n%_;\n",
            board(0),
            board(120)
        ))
    };
    let mut pdf = pdf_part(10.0, 10.0);
    let mut page = pdf.artboards[0].clone();
    (page.id, page.rect) = (2, craft_geom::Rect::new(120.0, 0.0, 220.0, 100.0));
    pdf.artboards.push(page.clone());
    let opened = |pdf: &Document, active: &str| {
        let data = no_layers(active);
        assert!(!data.contains("%AI5_BeginLayer"));
        let (d, w, read) = crate::layered_ai(&private(&data), pdf.clone(), vec![], false, false, 1.0).unwrap();
        assert!(!read && !w.iter().any(|w| w.contains("layers weren't read")), "{w:?}");
        assert_eq!(d.artboards.iter().map(|a| a.rect).collect::<Vec<_>>(), pdf.artboards.iter().map(|a| a.rect).collect::<Vec<_>>());
        d.opened_artboard
    };
    assert_eq!(opened(&pdf, "%_1 /Int (CropAreaActive) ,\n"), Some(2));
    assert_eq!(opened(&pdf, "%_0 /Int (CropAreaActive) ,\n"), None);
    assert_eq!(opened(&pdf, ""), None);
    // Not a page per artboard, or a page of another size: the pages aren't the artboards.
    let mut three = pdf.clone();
    (page.id, page.rect) = (3, craft_geom::Rect::new(240.0, 0.0, 340.0, 100.0));
    three.artboards.push(page);
    assert_eq!(opened(&three, "%_1 /Int (CropAreaActive) ,\n"), None);
    let mut other_size = pdf.clone();
    other_size.artboards[1].rect = craft_geom::Rect::new(120.0, 0.0, 320.0, 100.0);
    assert_eq!(opened(&other_size, "%_1 /Int (CropAreaActive) ,\n"), None);
}

#[test]
fn art_moved_with_its_page_moves_its_pattern_tile() {
    // Two 100-point artboards, the second 50 below the first; an operator this doesn't know, so
    // the layers aren't read.
    let boards = "%_/Document :\n%_/Dictionary :\n%_/Array :\n\
        %_/Dictionary :\n%_0 100 /RealPointRelToROrigin\n%_ (PositionPoint1) ,\n%_100 0 /RealPointRelToROrigin\n%_ (PositionPoint2) ,\n%_; ,\n\
        %_/Dictionary :\n%_0 -50 /RealPointRelToROrigin\n%_ (PositionPoint1) ,\n%_100 -150 /RealPointRelToROrigin\n%_ (PositionPoint2) ,\n%_; ,\n\
        %_; (ArtboardArray) ,\n%_; /NotRecorded ,\n%_;\n";
    let art = native(&(boards.to_string() + &layer("Art", true, &(square(10, 10) + "\n1 Zz"))));
    // The PDF part: the second page 20 points right of the first, with a pattern-filled square.
    let mut pdf = pdf_part(10.0, 10.0);
    let mut page = pdf.artboards[0].clone();
    (page.id, page.rect) = (2, craft_geom::Rect::new(120.0, 0.0, 220.0, 100.0));
    pdf.artboards.push(page);
    let path = craft_geom::shapes::rectangle(craft_geom::Rect::new(130.0, 10.0, 134.0, 14.0));
    let paint = vectorcraft_color::Paint::Pattern { pattern: "Dots".into(), xf: craft_geom::Affine::IDENTITY };
    let appearance = vectorcraft_doc::Appearance {
        items: vec![vectorcraft_doc::AppearanceItem::Fill(vectorcraft_doc::FillLayer::new(paint))],
        ..Default::default()
    };
    let (id, layer_id) = (pdf.alloc_id(), pdf.layers[0].id);
    pdf.insert(Some(layer_id), 1, Node::path(id, path, appearance)).unwrap();
    let (d, w, read) = crate::layered_ai(&private(&art), pdf, vec![], false, false, 1.0).unwrap();
    assert!(!read, "{w:?}");
    let square = &d.layers[0].children().unwrap()[1];
    assert_eq!(square.visual_bounds().unwrap().origin(), craft_geom::Point::new(10.0, 160.0));
    let Some(vectorcraft_color::Paint::Pattern { xf, .. }) = square.appearance.fill().map(|f| &f.paint) else {
        panic!("the square keeps its pattern fill: {:?}", square.appearance);
    };
    assert_eq!(*xf, craft_geom::Affine::translate(craft_geom::Vec2::new(-120.0, 150.0)));
}

#[test]
fn a_gray_is_a_grayscale_colour() {
    // `g` is a gray: 0.25 is 75 % of the black ink, as the page's own CMYK black says; the colour
    // stays in its grayscale model.
    let art = native(&layer("Art", true, "0.25 g\n10 10 m\n14 10 L\n14 14 L\n10 14 L\nf"));
    let page = "0 0 0 0.75 setcmykcolor 10 10 moveto 14 10 lineto 14 14 lineto 10 14 lineto closepath fill";
    let r = import(&eps(page, &art)).unwrap();
    assert_eq!(names(&r.document), ["Art"], "{:?}", r.warnings);
    let fill = r.document.layers[0].children().unwrap()[0].appearance.fill().and_then(|f| f.paint.color());
    assert_eq!(fill, Some(vectorcraft_color::Color::gray(0.75)));
    assert!(r.warnings.is_empty(), "{:?}", r.warnings);
}

/// `native` as a CS-era file keeps it: zlib, under `%AI9_DataStream`.
fn older_eps(page: &str, native: &str) -> Vec<u8> {
    use std::io::Write;
    let mut z = flate2::write::ZlibEncoder::new(vec![], flate2::Compression::default());
    z.write_all(native.as_bytes()).unwrap();
    let stream = ascii85(&z.finish().unwrap());
    let lines: Vec<String> = stream.as_bytes().chunks(60).map(|c| format!("%{}", String::from_utf8_lossy(c))).collect();
    format!(
        "%!PS-Adobe-3.0 EPSF-3.0\n%%BoundingBox: 0 0 100 100\n%%EndComments\n{page}\nshowpage\n%%EOF\n%AI9_PrivateDataBegin\n%AI9_DataStream\n{}\n%AI9_PrivateDataEnd\n",
        lines.join("\n")
    )
    .into_bytes()
}

#[test]
fn files_from_before_zstandard_give_their_layers_too() {
    let art = native(&(layer("Back", true, &square(10, 10)) + &layer("Hidden", false, &square(50, 50))));
    let r = import(&older_eps(&page_square(10, 10), &art)).unwrap();
    assert_eq!(names(&r.document), ["Back", "Hidden"], "{:?}", r.warnings);
    assert_eq!([r.document.layers[0].visible, r.document.layers[1].visible], [true, false]);
    assert!(r.warnings.is_empty(), "{:?}", r.warnings);
}

#[test]
fn custom_colours_open_paths_and_planar_group_marks_are_read() {
    // `x` and `X` are the custom colours of a fill and a stroke (four inks, a name, a tint), `Xx` one
    // with its Lab values; `H` ends an open path, `XP` marks a group the app made from a planar map.
    let body = "0.1 0.2 0.3 0.4 (Spot) 0 x\n0 0 0 1 (Edge) 0 X\n10 10 m\n14 10 L\n14 14 L\n10 14 L\nf\n\
                0.8 0.1 0 0 62.7 -28 -42 (Blue) 0 2 Xx\n(Adobe Planar Group) 1 0 0 XP\n20 20 m\n24 20 L\n24 24 L\nH\nF";
    let r = import(&older_eps(
        "0.1 0.2 0.3 0.4 setcmykcolor 10 10 moveto 14 10 lineto 14 14 lineto 10 14 lineto closepath fill          0.8 0.1 0 0 setcmykcolor 20 20 moveto 24 20 lineto 24 24 lineto closepath fill",
        &native(&layer("Art", true, body)),
    ))
    .unwrap();
    assert_eq!(names(&r.document), ["Art"], "{:?}", r.warnings);
    assert_eq!(kinds(&r.document.layers[0]), ["path", "path"]);
}

/// A text document of `stories` (each as the text, its alignment code, its anchor and the frame's
/// translation, and the start of its first line from the anchor), one font and a 14 point default.
/// A story: its text, alignment code, anchor, frame translation and first line's start.
pub(super) type Story<'a> = (&'a str, u8, (f64, f64), (f64, f64), f64);

pub(super) fn text_document(stories: &[Story<'_>]) -> String {
    let story = |(text, align, anchor, _t, start): &Story<'_>| {
        let n = text.chars().count();
        format!(
            "<< /0 << /0 ({text}) /5 << /0 [ << /0 << /0 << /0 () /5 << /0 {align} >> /6 0 >> >> /1 {n} >> ] >> \
             /6 << /0 [ << /0 << /0 << /0 () /5 0 /6 << /0 0 /1 14.0 /53 << /99 /CAITextPaint /0 << /0 2 /1 [ 1.0 0.0 1.0 0.0 0.0 ] >> >> >> >> >> /1 {n} >> ] >> >> \
             /1 << /0 [ << /0 0 >> ] /2 [ << /99 /PC /6 [ << /99 /F /0 << /0 [ {} {} ] >> /6 [ << /99 /R /6 [ << /99 /R /6 [ << /99 /L /6 [ \
             << /99 /S /0 << /0 [ {start} 0.0 ] >> /15 << /0 {n} >> >> ] >> ] >> ] >> ] >> ] >> ] >> >>",
            anchor.0, anchor.1
        )
    };
    let frame =
        |(_, _, _, t, _): &(&str, u8, (f64, f64), (f64, f64), f64)| format!("<< /0 << /0 [ 0 0 ] /2 << /2 [ 1 0 0 1 {} {} ] >> >> >>", t.0, t.1);
    format!(
        "/0 << /1 << /0 [ << /0 << /0 << /0 (Helvetica) >> >> >> ] >> /8 << /0 [ {} ] >> >>\n/1 << /1 [ {} ] /2 << /1 12.0 >> >>\n",
        stories.iter().map(frame).collect::<Vec<_>>().join(" "),
        stories.iter().map(story).collect::<Vec<_>>().join(" ")
    )
}

/// [`text_document`] with its keys written by name, as files saved for version 11 write them: a
/// typed node's kind under `/StreamTag`, the strikes' kinds by their long names.
fn named_text_document(stories: &[Story<'_>]) -> String {
    let story = |(text, align, anchor, _t, start): &Story<'_>| {
        let n = text.chars().count();
        format!(
            "<< /Model << /Text ({text}) /ParagraphRun << /RunArray [ << /RunData << /ParagraphSheet << /Name () /Features << /Justification {align} >> /Parent 0 >> >> /Length {n} >> ] >> \
             /StyleRun << /RunArray [ << /RunData << /StyleSheet << /Name () /Parent 0 /Features << /Font 0 /FontSize 14.0 /FillColor << /StreamTag /CAITextPaint /Color << /Type 2 /Values [ 1.0 0.0 1.0 0.0 0.0 ] >> >> >> >> >> /Length {n} >> ] >> >> \
             /View << /Frames [ << /Resource 0 >> ] /Strikes [ << /StreamTag /PathSelectGroupCharacter /Children [ << /StreamTag /FrameStrike /Transform << /Origin [ {} {} ] >> \
             /Children [ << /StreamTag /RowColStrike /Children [ << /StreamTag /RowColStrike /Children [ << /StreamTag /LineStrike /Children [ \
             << /StreamTag /Segment /Transform << /Origin [ {start} 0.0 ] >> /Mapping << /CharacterCount {n} >> >> ] >> ] >> ] >> ] >> ] >> ] >> >>",
            anchor.0, anchor.1
        )
    };
    let frame = |(_, _, _, t, _): &Story<'_>| format!("<< /Resource << /Point [ 0 0 ] /Data << /FrameMatrix [ 1 0 0 1 {} {} ] >> >> >>", t.0, t.1);
    format!(
        "/DocumentResources << /FontSet << /Resources [ << /Resource << /StreamTag /CoolTypeFont /Identifier << /Name (Helvetica) >> >> >> ] >> \
         /TextFrameSet << /Resources [ {} ] >> >>\n/DocumentObjects << /TextObjects [ {} ] /OriginalNormalStyleFeatures << /FontSize 12.0 >> >>\n",
        stories.iter().map(frame).collect::<Vec<_>>().join(" "),
        stories.iter().map(story).collect::<Vec<_>>().join(" ")
    )
}

/// The editing copy of a 100 × 100 file with `layers` and the text `document`; its template box is
/// centred at (50, 50).
pub(super) fn native_with_text(layers: &str, document: &str) -> String {
    let lines: Vec<String> = ascii85(document.as_bytes()).as_bytes().chunks(60).map(|c| format!("%{}", String::from_utf8_lossy(c))).collect();
    format!(
        "%!PS-Adobe-3.0 \n%%BoundingBox: 0 0 100 100\n%%HiResBoundingBox: 0 0 100 100\n%AI3_Cropmarks: 0 0 100 100\n%AI3_TemplateBox: 50 50 50 50\n\
         %AI5_NumLayers: 2\n{layers}%AI11_BeginTextDocument\n/AI11TextDocument : /ASCII85Decode ,\n{}\n%AI11_EndTextDocument\n%%Trailer\n",
        lines.join("\n")
    )
}

/// [`text_document`] of `stories`, padded so that [`native_with_text`] doesn't split the end of its
/// data, `~>`, across two lines.
pub(super) fn unsplit_text_document(stories: &[Story<'_>]) -> String {
    let mut doc = text_document(stories);
    while ascii85(doc.as_bytes()).len() % 60 == 1 {
        doc.push('\n');
    }
    doc
}

/// A text object of story `story`, as the layers hold it.
pub(super) fn text_object(story: u32) -> String {
    format!("/AI11Text :\n0 /FreeUndo ,\n0 /FrameIndex ,\n{story} /StoryIndex ,\n2 /TextAntialiasing ,\n;\n")
}

fn text_of(l: &Node) -> Vec<&vectorcraft_doc::TextObject> {
    l.children().into_iter().flatten().filter_map(|n| if let NodeKind::Text(t) = &n.kind { Some(&**t) } else { None }).collect()
}

#[test]
fn type_on_a_hidden_layer_comes_from_the_text_document() {
    // Canvas centre 8191.5 is the template box's centre (50, 50): the anchor is 8.5 right of it and
    // 11.5 above it, so at (58.5, 61.5) in the art, which is 38.5 down the page.
    let doc = text_document(&[("Hi there\r", 0, (8200.0, 8180.0), (0.0, 0.0), 0.0), ("Mid\r", 2, (8191.5, 8191.5), (0.0, 0.0), -10.0)]);
    let art = native_with_text(&(layer("Back", true, &square(10, 10)) + &layer("Spare", false, &(text_object(0) + &text_object(1)))), &doc);
    let r = import(&eps(&page_square(10, 10), &art)).unwrap();
    assert_eq!(names(&r.document), ["Back", "Spare"], "{:?}", r.warnings);
    let spare = &r.document.layers[1];
    assert!(!spare.visible);
    let texts = text_of(spare);
    assert_eq!(texts.len(), 2, "{:?}", r.warnings);
    let [a, b] = [texts[0], texts[1]];
    assert_eq!(a.plain_text(), "Hi there");
    let [.., e, f] = a.xf.as_coeffs();
    assert!((e - 58.5).abs() < 1e-6 && (f - 38.5).abs() < 1e-6, "{:?}", a.xf);
    assert_eq!(a.runs[0].style.size, 14.0);
    assert_eq!(a.para.justify, vectorcraft_doc::Justify::Left);
    // Centred type is anchored at its middle.
    assert_eq!(b.para.justify, vectorcraft_doc::Justify::Center);
    let [.., e, f] = b.xf.as_coeffs();
    assert!((e - 50.0).abs() < 1e-6 && (f - 50.0).abs() < 1e-6, "{:?}", b.xf);
    assert!(!r.warnings.iter().any(|w| w.contains("couldn't be read")), "{:?}", r.warnings);
}

/// Text of an older format version that was never updated opens as type from the art that stands
/// for it, with the paths beside it, and each text object has its own story.
#[test]
fn text_that_was_never_updated_opens_as_type() {
    // GUARDS: the layers opened with neither the type nor the square, and no note.
    let doc = unsplit_text_document(&[("Hi there\r", 0, (8200.0, 8180.0), (0.0, 0.0), 0.0), ("Mid\r", 0, (8191.5, 8191.5), (0.0, 0.0), 0.0)]);
    let object = |art: &str| format!("/ArtLegacyText :\n1 /Version ,\n/Data ,\n%,u@!!/MSk8~>\nX=\n{art}X+\n /AI11TextFrameGroup ,\n;\n");
    let body = object(&format!("0 A\nu\n{}{}\nU\n", text_object(1), square(50, 50))) + &object(&text_object(0));
    let (d, notes) = crate::ai_alone(&private(&native_with_text(&layer("Art", true, &body), &doc))).unwrap();
    assert_eq!(kinds(&d.layers[0]), ["group[2]", "text"], "{notes:?}");
    let group = &d.layers[0].children().unwrap()[0];
    assert_eq!(kinds(group), ["text", "path"], "{notes:?}");
    assert_eq!((text_of(group)[0].plain_text(), text_of(&d.layers[0])[0].plain_text()), ("Mid".into(), "Hi there".into()));
}

#[test]
fn type_comes_from_a_text_document_whose_end_is_split_across_two_lines() {
    // GUARDS: the end of the text document's data was looked for on one line, so a document whose
    // `~` ended a line and whose `%>` started the next wasn't read and its type was left out.
    let mut doc = text_document(&[("Hi there\r", 0, (8200.0, 8180.0), (0.0, 0.0), 0.0)]);
    while ascii85(doc.as_bytes()).len() % 60 != 1 {
        doc.push('\n');
    }
    let art = native_with_text(&(layer("Back", true, &square(10, 10)) + &layer("Spare", false, &text_object(0))), &doc);
    assert!(art.contains("~\n%>\n"), "{art}");
    let r = import(&eps(&page_square(10, 10), &art)).unwrap();
    let texts = text_of(&r.document.layers[1]);
    assert_eq!(texts.len(), 1, "{:?}", r.warnings);
    assert_eq!(texts[0].plain_text(), "Hi there");
}

/// The attributes that the paragraph style Heading of these tests sets, its left indent alone, where
/// that is `left_indent`.
fn set_by_heading(left_indent: f64) -> serde_json::Map<String, serde_json::Value> {
    serde_json::Map::from_iter([("left_indent".to_string(), serde_json::json!(left_indent))])
}

#[test]
fn editing_data_keeps_named_paragraph_styles_and_local_overrides() {
    let stories = [("Styled\r", 0, (8200.0, 8180.0), (0.0, 0.0), 0.0), ("Plain\r", 0, (8200.0, 8160.0), (0.0, 0.0), 0.0)];
    let mut doc = text_document(&stories)
        .replacen(
            "/0 << /1 ",
            r"/0 << /6 << /0 [ << /0 << /0 (Normal) /5 << /4 3 /9 false >> >> >>
         << /0 << /0 (\376\377\000H\000e\000a\000d\000i\000n\000g) /5 << /2 8 >> /6 0 >> >> ] >> /1 ",
            1,
        )
        .replacen("/5 << /0 0 >> /6 0", "/5 << /0 0 /2 19 >> /6 1", 1);
    // Keep ASCII85's end marker on one line after inserting the style definitions.
    while ascii85(doc.as_bytes()).len() % 60 == 1 {
        doc.push('\n');
    }
    let layers = layer("Back", true, &square(10, 10)) + &layer("Spare", false, &(text_object(0) + &text_object(1)));
    let art = native_with_text(&layers, &doc);
    let result = import(&eps(&page_square(10, 10), &art)).unwrap();
    assert_eq!(names(&result.document), ["Back", "Spare"], "{:?}", result.warnings);
    let catalog = &result.document.para_styles;
    let heading = catalog.iter().find(|style| style.name == "Heading").expect("the named sheet is in the document catalog");
    assert_eq!(heading.attrs, set_by_heading(8.0), "Normal's attributes aren't the style's own");
    let normal = catalog.iter().find(|style| style.name == "[Normal Paragraph Style]").expect("Normal is in the document catalog");
    assert_eq!((&normal.attrs["space_before"], &normal.attrs["hyphenate"]), (&serde_json::json!(3.0), &serde_json::json!(false)));
    let texts = text_of(&result.document.layers[1]);
    assert_eq!(texts.len(), 2);
    assert_eq!(texts[0].para.style_name.as_deref(), Some("Heading"));
    assert_eq!(texts[0].para.left_indent, 19.0);
    assert_eq!(texts[0].para.space_before, 3.0);
    assert!(!texts[0].para.hyphenate);
    assert!(texts[1].para.style_name.is_none(), "source Normal keeps normal paragraph identity");
}

#[test]
fn editing_data_keeps_named_character_styles_and_local_overrides() {
    let stories = [("Styled\r", 0, (8200.0, 8180.0), (0.0, 0.0), 0.0), ("Plain\r", 0, (8200.0, 8160.0), (0.0, 0.0), 0.0)];
    let doc = text_document(&stories)
        .replacen(
            "/0 << /1 ",
            "/0 << /5 << /0 [ << /0 << /0 (Normal) /6 << /8 21 >> >> >> \
             << /0 << /0 (Title) /5 0 /6 << /0 0 /1 18 >> >> >> ] >> /1 ",
            1,
        )
        .replacen("/0 () /5 0 /6 << /0 0 /1 14.0", "/0 () /5 1 /6 << /0 0 /1 14.0", 1);
    let layers = layer("Back", true, &square(10, 10)) + &layer("Spare", false, &(text_object(0) + &text_object(1)));
    let result = import(&eps(&page_square(10, 10), &native_with_text(&layers, &doc))).unwrap();
    let catalog = &result.document.char_styles;
    assert_eq!(catalog.iter().map(|style| style.name.as_str()).collect::<Vec<_>>(), ["[Normal Character Style]", "Title"]);
    assert_eq!(catalog[1].attrs["size"], serde_json::json!(18.0));
    assert_eq!(catalog[0].attrs["tracking"], serde_json::json!(21.0));
    assert!(!catalog[1].attrs.contains_key("tracking"), "Normal's attributes aren't those of the style based on it");
    assert_eq!(catalog[1].attrs["fontAxes"], serde_json::json!({}));
    let text = text_of(&result.document.layers[1]);
    assert_eq!(text.len(), 2);
    assert_eq!(text[0].runs[0].style.style_name.as_deref(), Some("Title"));
    assert_eq!(text[0].runs[0].style.size, 14.0);
    assert_eq!(text[0].runs[0].style.tracking, 21.0);
    for (key, expected) in [
        ("font_version", serde_json::json!(text[0].runs[0].style.font_version)),
        ("font_postscript", serde_json::json!(text[0].runs[0].style.font_postscript)),
    ] {
        assert_eq!(catalog[1].attrs.get(key), Some(&expected));
    }
    assert!(text[1].runs[0].style.style_name.is_none());
}

/// A named character style whose fill is linked to a swatch keeps the link. Without room for it the
/// style has the plain color, and the file has the warning once even when all its runs have their
/// paints.
#[test]
fn a_named_character_style_without_room_for_its_swatch_link_gets_the_warning() {
    use vectorcraft_color::Paint;
    let ink = "<< /99 /CAITextPaint /5 (Anon 1) /0 << /0 2 /1 [ 1.0 0.0 1.0 1.0 0.0 ] >> >>";
    let doc = text_document(&[("Plain\r", 0, (8200.0, 8180.0), (0.0, 0.0), 0.0)]).replacen(
        "/0 << /1 ",
        &format!("/0 << /5 << /0 [ << /0 << /0 (Normal) /6 << /8 21 >> >> >> << /0 << /0 (Title) /5 0 /6 << /53 {ink} >> >> >> ] >> /1 "),
        1,
    );
    let styles = "%AI9_BeginArtStyles\n/KnownStyle :\n(Anon 1) /Name ,\n/SimpleStyle :\n0 O\n0 1 1 0 (Red Ink) 0 x\n0 1 0 0 0 Xy\n\
        0 J 0 j 1 w 10 M []0 d\n0 XR\n0 1 Xd\n/Paint ;\n /Def ;\n%AI9_EndArtStyles\n";
    let layers = layer("Back", true, &square(10, 10)) + &layer("Spare", false, &text_object(0));
    let art = native_with_text(&format!("{styles}{layers}"), &doc);
    for (room, linked) in [(1000, true), (0, false)] {
        let (d, notes) = crate::import::with_type_paint_limit(room, || crate::ai_alone(&private(&art))).unwrap();
        let title = d.char_styles.iter().find(|s| s.name == "Title").unwrap();
        let fill: Paint = serde_json::from_value(title.attrs["fill"].clone()).unwrap();
        let Paint::Solid { swatch, .. } = &fill else { panic!("{fill:?}") };
        assert_eq!(swatch.as_deref(), linked.then_some("Red Ink"), "{room}");
        let warned = notes.iter().filter(|n| *n == crate::import::TYPE_PAINTS_LEFT_OUT).count();
        assert_eq!(warned, usize::from(!linked), "{room}: {notes:?}");
    }
}

#[test]
fn editing_data_rejects_fractional_character_style_references() {
    let stories = [("Child\r", 0, (8200.0, 8180.0), (0.0, 0.0), 0.0), ("Invalid\r", 0, (8200.0, 8160.0), (0.0, 0.0), 0.0)];
    let doc = text_document(&stories).replacen(
        "/0 << /1 ",
        "/0 << /5 << /0 [ << /0 << /0 (Normal) /6 << /8 21 >> >> >> \
             << /0 << /0 (Parent) /5 0 /6 << /8 78 >> >> >> \
             << /0 << /0 (Child) /5 1.5 /6 << /9 4 >> >> >> ] >> /1 ",
        1,
    );
    let run = "/0 () /5 0 /6 << /0 0 /1 14.0";
    let doc = doc.replacen(run, "/0 () /5 2 /6 << /0 0 /1 14.0", 1).replacen(run, "/0 () /5 1.5 /6 << /0 0 /1 14.0", 1);
    let layers = layer("Back", true, &square(10, 10)) + &layer("Spare", false, &(text_object(0) + &text_object(1)));
    let result = import(&eps(&page_square(10, 10), &native_with_text(&layers, &doc))).unwrap();
    let catalog = &result.document.char_styles;
    let child = catalog.iter().find(|style| style.name == "Child").expect("the named child still imports");
    assert_eq!(child.attrs["baseline_shift"], serde_json::json!(4.0));
    assert!(!child.attrs.contains_key("tracking"), "the rejected parent adds no catalog attributes");
    let text = text_of(&result.document.layers[1]);
    assert_eq!(text.len(), 2);
    let child_run = &text[0].runs[0].style;
    assert_eq!(child_run.style_name.as_deref(), Some("Child"));
    assert_eq!((child_run.baseline_shift, child_run.tracking), (4.0, 21.0));
    let invalid_run = &text[1].runs[0].style;
    assert!(invalid_run.style_name.is_none());
    assert_eq!(invalid_run.tracking, 21.0);
}

#[test]
fn character_style_catalog_and_runs_share_the_ancestry_depth_limit() {
    let mut sheets = String::from("<< /0 << /0 (Normal) /6 << /8 21 >> >> >> ");
    for index in 1..=17 {
        let features = match index {
            1 => "/56 false",
            17 => "/53 << /99 /CAITextPaint /0 << /0 2 /1 [ 1.0 0.0 1.0 0.0 0.0 ] >> >>",
            _ => "",
        };
        sheets.push_str(&format!("<< /0 << /0 (Style {index}) /5 {} /6 << {features} >> >> >> ", index - 1));
    }
    let stories = [("Deep\r", 0, (8200.0, 8180.0), (0.0, 0.0), 0.0)];
    let doc = text_document(&stories).replacen("/0 << /1 ", &format!("/0 << /5 << /0 [ {sheets} ] >> /1 "), 1).replacen(
        "/0 () /5 0 /6 << /0 0 /1 14.0",
        "/0 () /5 17 /6 << /0 0 /1 14.0",
        1,
    );
    let layers = layer("Back", true, &square(10, 10)) + &layer("Spare", false, &text_object(0));
    let result = import(&eps(&page_square(10, 10), &native_with_text(&layers, &doc))).unwrap();
    let style = result.document.char_styles.iter().find(|style| style.name == "Style 17").unwrap();
    let text = text_of(&result.document.layers[1]);
    let run = &text[0].runs[0].style;
    assert_eq!(run.style_name.as_deref(), Some("Style 17"));
    assert!(!run.fill.is_none());
    assert_eq!(style.attrs["fill"], serde_json::json!(run.fill));
}

#[test]
fn editing_data_resolves_direct_paragraph_sheet_references() {
    let stories = [("Heading\r", 0, (8200.0, 8180.0), (0.0, 0.0), 0.0), ("Invalid\r", 0, (8200.0, 8160.0), (0.0, 0.0), 0.0)];
    let mut doc = text_document(&stories)
        .replacen(
            "/0 << /1 ",
            "/0 << /6 << /0 [ << /0 << /0 (Normal) /5 << /4 3 /9 false >> >> >> \
             << /0 << /0 (Heading) /5 << /2 8 >> /6 0 >> >> ] >> /1 ",
            1,
        )
        .replacen("/0 << /0 << /0 () /5 << /0 0 >> /6 0 >> >>", "/0 << /0 1 >>", 1)
        .replacen("/0 << /0 << /0 () /5 << /0 0 >> /6 0 >> >>", "/0 << /0 1.5 >>", 1);
    while ascii85(doc.as_bytes()).len() % 60 == 1 {
        doc.push('\n');
    }
    let layers = layer("Back", true, &square(10, 10)) + &layer("Spare", false, &(text_object(0) + &text_object(1)));
    let result = import(&eps(&page_square(10, 10), &native_with_text(&layers, &doc))).unwrap();
    let text = text_of(&result.document.layers[1]);
    assert_eq!(text.len(), 2);
    assert_eq!(text[0].plain_text(), "Heading");
    assert_eq!(text[0].para.style_name.as_deref(), Some("Heading"));
    assert_eq!(text[0].para.left_indent, 8.0);
    assert_eq!(text[0].para.space_before, 3.0);
    assert_eq!(text[1].plain_text(), "Invalid");
    assert_eq!(text[1].para.style_name, None);
    assert_eq!(text[1].para.left_indent, 0.0);
}

/// The text document of [`editing_data_keeps_named_paragraph_styles_and_local_overrides`] with one
/// point type story per `(scale, text)` in `stories`, each story's frame matrix scaled by its scale
/// and its paragraph linked to Heading (left indent 8, space before 3) with no local attributes.
fn heading_document(stories: &[(f64, &str)]) -> String {
    let scales: Vec<f64> = stories.iter().map(|(s, _)| *s).collect();
    let stories: Vec<Story<'_>> =
        stories.iter().enumerate().map(|(i, (_, text))| (*text, 0, (8200.0, 8180.0 - 20.0 * i as f64), (0.0, 0.0), 0.0)).collect();
    let mut doc = text_document(&stories).replacen(
        "/0 << /1 ",
        r"/0 << /6 << /0 [ << /0 << /0 (Normal) /5 << /4 3 >> >> >>
         << /0 << /0 (\376\377\000H\000e\000a\000d\000i\000n\000g) /5 << /2 8 >> /6 0 >> >> ] >> /1 ",
        1,
    );
    // Each replacement takes the next frame, story and paragraph still as `text_document` writes
    // them: frame `i` gets scale `scales[i]`, and story `i` flows through frame `i`.
    for (i, s) in scales.iter().enumerate() {
        doc = doc
            .replacen("/2 [ 1 0 0 1 ", &format!("/2 [ {s:?} 0 0 {s:?} "), 1)
            .replacen("/1 << /0 [ << /0 0 >> ] /2 [", &format!("/1 << /0 [ << /0 {i} >> ]  /2 ["), 1)
            .replacen("/5 << /0 0 >> /6 0", "/5 << /0 0 >> /6 1", 1);
    }
    while ascii85(doc.as_bytes()).len() % 60 == 1 {
        doc.push('\n');
    }
    doc
}

/// The file with a text object on a layer for each of `stories` ([`heading_document`]). The
/// document's catalog and the text objects it keeps, in order.
fn heading_type_at_scales(stories: &[(f64, &str)]) -> (Vec<vectorcraft_doc::TextStyleDef>, Vec<vectorcraft_doc::TextObject>) {
    let doc = heading_document(stories);
    let objects: String = (0..stories.len()).map(|i| text_object(i as u32)).collect();
    let art = native_with_text(&(layer("Back", true, &square(10, 10)) + &layer("Spare", false, &objects)), &doc);
    let result = import(&eps(&page_square(10, 10), &art)).unwrap();
    let texts = text_of(&result.document.layers[1]).into_iter().cloned().collect();
    (result.document.para_styles.iter().cloned().collect(), texts)
}

/// A paragraph style that only type in a symbol's art links is defined at the scale that type has in
/// the symbol, so the linked paragraph has no overrides. In a large canvas file VectorCraft wrote,
/// whose symbols are at their own size, the canvas's scale isn't part of it.
#[test]
fn paragraph_styles_follow_the_scale_of_a_symbols_type() {
    let defs = format!("%AI5_Begin_NonPrinting\n{}%AI5_End_NonPrinting--\n", symbol_def("Typed", &text_object(0), 5));
    let layers = layer("Back", true, &square(10, 10))
        + &layer("Spare", false, "/SymbolInstance :\n(Typed) /SymbolRef ,\n1 0 0 -1 20 50 /RTransformMatrix\n;\n9 () XW\n");
    let check = |d: &Document, space: (f64, f64), what: &str| {
        let mut texts = vec![];
        symbol_texts(&d.symbols[0].art, &mut texts);
        assert_eq!(texts.len(), 1, "{what}");
        let para = &texts[0].para;
        assert_eq!((para.left_indent, para.space_before), space, "{what}");
        let heading = d.para_styles.iter().find(|s| s.name == "Heading").expect("Heading is in the catalog");
        assert_eq!(heading.attrs, set_by_heading(para.left_indent), "{what}");
    };
    let art = native_with_text(&format!("{defs}{layers}"), &heading_document(&[(2.0, "Styled\r")]));
    let r = import(&eps(&page_square(10, 10), &art)).unwrap();
    check(&r.document, (16.0, 6.0), "a frame at twice its size");
    let head = format!("%%Creator: {}\n%AI24_LargeCanvasScale: 10\n%%BoundingBox", crate::ai_editing::CREATOR_TEXT);
    let large = art.replacen("%%BoundingBox", &head, 1);
    let (d, notes) = crate::ai_alone(&private(&large)).unwrap();
    assert!(d.artboards[0].rect.width() > 900.0, "the art is at the large canvas scale: {notes:?}");
    check(&d, (16.0, 6.0), "a large canvas file");
}

/// A paragraph style that only type in an opacity mask links is defined at that type's scale, so the
/// linked paragraph has no overrides.
#[test]
fn paragraph_styles_follow_the_scale_of_a_masks_type() {
    let layers = layer("Back", true, &square(10, 10)) + &layer("Spare", false, &masked_by(&text_object(0)));
    let art = native_with_text(&layers, &heading_document(&[(2.0, "Styled\r")]));
    let r = import(&eps(&page_square(10, 10), &art)).unwrap();
    let texts = mask_texts(&r.document);
    assert_eq!(texts.len(), 1, "{:?}", r.warnings);
    let para = &texts[0].para;
    assert_eq!(para.style_name.as_deref(), Some("Heading"));
    assert_eq!((para.left_indent, para.space_before), (16.0, 6.0));
    let heading = r.document.para_styles.iter().find(|s| s.name == "Heading").expect("Heading is in the catalog");
    assert_eq!(heading.attrs, set_by_heading(16.0), "the linked paragraph has no overrides");
}

/// Type stored with a frame matrix that scales it takes that scale on its paragraphs' indents and
/// spacing, and the paragraph style it links is defined at the same scale: the linked paragraph
/// matches its style (no overrides), so applying the style with overrides cleared keeps its
/// spacing. Type stored at scale 1 keeps the definition at scale 1 (#11046).
#[test]
fn paragraph_styles_are_defined_at_the_scale_of_the_type_that_links_them() {
    let heading =
        |catalog: &[vectorcraft_doc::TextStyleDef]| catalog.iter().find(|s| s.name == "Heading").expect("Heading is in the catalog").attrs.clone();
    let styled = "Styled\r";
    let (catalog, texts) = heading_type_at_scales(&[(2.0, styled)]);
    assert_eq!(texts.len(), 1);
    let para = &texts[0].para;
    assert_eq!(para.style_name.as_deref(), Some("Heading"));
    assert_eq!((para.left_indent, para.space_before), (16.0, 6.0));
    assert_eq!(heading(&catalog), set_by_heading(16.0), "the linked paragraph has no overrides");

    let (catalog, texts) = heading_type_at_scales(&[(1.0, styled)]);
    assert_eq!((texts[0].para.left_indent, texts[0].para.space_before), (8.0, 3.0));
    assert_eq!(heading(&catalog), set_by_heading(8.0));

    // Type at several scales: the style takes the scale most of it has; a tie goes to scale 1.
    let (catalog, texts) = heading_type_at_scales(&[(1.0, styled), (0.5, styled), (0.5, styled)]);
    assert_eq!(texts.len(), 3);
    assert_eq!((texts[1].para.left_indent, heading(&catalog)), (4.0, set_by_heading(4.0)));
    let (catalog, texts) = heading_type_at_scales(&[(0.5, styled), (1.0, styled)]);
    assert_eq!((texts[1].para.left_indent, heading(&catalog)), (8.0, set_by_heading(8.0)));

    // Blank point type makes no text object, so its scale doesn't count.
    let (catalog, texts) = heading_type_at_scales(&[(1.0, styled), (2.0, "  \r"), (2.0, "  \r")]);
    assert_eq!(texts.len(), 1);
    assert_eq!((texts[0].para.left_indent, heading(&catalog)), (8.0, set_by_heading(8.0)));
}

/// Threaded area type holds its story's paragraphs in its first frame: the frames after it, empty,
/// hold no Heading paragraph, so their scale doesn't count for Heading.
#[test]
fn empty_threaded_frames_do_not_set_the_scale_of_the_styles_they_do_not_hold() {
    let frame =
        |x: f64, matrix: &str| format!("<< /0 << /0 [ 0 0 ] /1 << /0 [ {} ] >> /2 << /0 1 {matrix} >> >> >>", canvas_rect(x, 60.0, x + 20.0, 80.0));
    // Twice the size, about the frame's own corner on the canvas.
    let twice = |x: f64| {
        let (cx, cy) = canvas(x, 80.0);
        format!("/2 [ 2 0 0 2 {} {} ]", -cx, -cy)
    };
    let frames = [frame(10.0, ""), frame(40.0, &twice(40.0)), frame(70.0, &twice(70.0))];
    // "Normal text\r" (12 characters) in Normal, then "Heading\r" (8) linked to Heading.
    let story = "<< /0 << /0 (Normal text\\rHeading\\r) /5 << /0 [ << /0 << /0 << /0 () /5 << /0 0 >> /6 0 >> >> /1 12 >> \
                 << /0 << /0 << /0 () /5 << /0 0 >> /6 1 >> >> /1 8 >> ] >> \
                 /6 << /0 [ << /0 << /0 << /0 () /5 0 /6 << /1 10.0 >> >> >> /1 20 >> ] >> >> /1 << /0 [ << /0 0 >> << /0 1 >> << /0 2 >> ] >> >>";
    let mut doc = document_of(&frames, &[story.to_string()]).replacen(
        "/0 << /1 ",
        r"/0 << /6 << /0 [ << /0 << /0 (Normal) /5 << /4 3 >> >> >>
         << /0 << /0 (\376\377\000H\000e\000a\000d\000i\000n\000g) /5 << /2 8 >> /6 0 >> >> ] >> /1 ",
        1,
    );
    while ascii85(doc.as_bytes()).len() % 60 == 1 {
        doc.push('\n');
    }
    let objects = frame_object(0, 0) + &frame_object(0, 1) + &frame_object(0, 2);
    let art = native_with_text(&(layer("Back", true, &square(10, 10)) + &layer("Spare", false, &objects)), &doc);
    let r = import(&eps(&page_square(10, 10), &art)).unwrap();
    let texts = text_of(&r.document.layers[1]);
    assert_eq!(texts.len(), 3, "{:?}", r.warnings);
    let heading_para = texts[0].para_at(1);
    assert_eq!(heading_para.style_name.as_deref(), Some("Heading"));
    let heading = r.document.para_styles.iter().find(|s| s.name == "Heading").expect("Heading is in the catalog");
    assert_eq!((heading_para.left_indent, &heading.attrs), (8.0, &set_by_heading(8.0)), "the linked paragraph has no overrides");
}

/// The type a live envelope holds counts for the scale of the paragraph style it links, as the text
/// object it takes the place of: two envelopes of Heading type at scale 1 outnumber one Heading text
/// object at scale 2, so Heading is defined at scale 1.
#[test]
fn paragraph_styles_count_the_type_of_live_envelopes_at_its_scale() {
    let family = installed_family();
    let scales = [1.0, 1.0, 2.0];
    let stories: Vec<Story<'_>> = (0..3).map(|i| ("FLUX\r", 0, (8170.0, 8180.0 - 20.0 * i as f64), (0.0, 0.0), 0.0)).collect();
    let mut doc = text_document(&stories).replace("(Helvetica)", &format!("({family})")).replacen(
        "/0 << /1 ",
        r"/0 << /6 << /0 [ << /0 << /0 (Normal) /5 << /4 3 >> >> >>
         << /0 << /0 (\376\377\000H\000e\000a\000d\000i\000n\000g) /5 << /2 8 >> /6 0 >> >> ] >> /1 ",
        1,
    );
    for (i, s) in scales.iter().enumerate() {
        doc = doc
            .replacen("/2 [ 1 0 0 1 ", &format!("/2 [ {s:?} 0 0 {s:?} "), 1)
            .replacen("/1 << /0 [ << /0 0 >> ] /2 [", &format!("/1 << /0 [ << /0 {i} >> ]  /2 ["), 1)
            .replacen("/5 << /0 0 >> /6 0", "/5 << /0 0 >> /6 1", 1);
    }
    while ascii85(doc.as_bytes()).len() % 60 == 1 {
        doc.push('\n');
    }
    let (mut envelopes, mut pages) = (String::new(), String::new());
    for story in 0..2 {
        let (drawn, page) = drawn_envelope(&arc_envelope(&made_envelope_type_of(&doc, story), 30.0));
        envelopes += &type_envelope_of(story, &arc_keys(0.3), &drawn, "");
        pages += &format!("\n{page}");
    }
    let art = native_with_text(&(layer("Art", true, &format!("{}\n{envelopes}", square(10, 10))) + &layer("Spare", false, &text_object(2))), &doc);
    let r = import(&eps(&format!("{}{pages}", page_square(10, 10)), &art)).unwrap();
    let (live, loose) = envelopes_and_type(&r.document);
    assert_eq!(live.len(), 2, "{:?}", r.warnings);
    assert_eq!(loose, [("FLUX".to_string(), true)], "{:?}", r.warnings);
    let heading = r.document.para_styles.iter().find(|s| s.name == "Heading").expect("Heading is in the catalog");
    assert_eq!(heading.attrs["left_indent"], serde_json::json!(8.0));
}

/// A run that sets no colour of its own takes its character style's (here `[Normal Character
/// Style]`, black), not the text document's base attributes (here white, which hid the type).
/// A style takes what it doesn't set from the style it is based on, and a run's own setting wins.
#[test]
fn type_from_the_text_document_takes_its_character_styles_attributes() {
    let own_fill = "/53 << /99 /CAITextPaint /0 << /0 2 /1 [ 1.0 0.0 1.0 0.0 0.0 ] >> >> ";
    let run = |style: u8| format!("/5 {style} /6 << /0 0 /1 14.0 >>");
    let doc = text_document(&[
        ("Normal\r", 0, (8200.0, 8180.0), (0.0, 0.0), 0.0),
        ("Based\r", 0, (8200.0, 8170.0), (0.0, 0.0), 0.0),
        ("Own\r", 0, (8200.0, 8160.0), (0.0, 0.0), 0.0),
    ])
    // The first two runs set no colour, the second of the style based on the normal one.
    .replacen(own_fill, "", 2)
    .replacen(&run(0), "/5 X", 1)
    .replacen(&run(0), &run(1), 1)
    .replacen("/5 X", &run(0), 1)
    // The document's base attributes: grey level 1, white, with auto leading.
    .replacen("/2 << /1 12.0 >>", "/2 << /1 12.0 /4 true /53 << /99 /SimplePaint /0 << /0 0 /1 [ 1.0 1.0 ] >> >> >>", 1)
    // Its character styles: the normal one black with 18-point leading, and one based on it in red.
    .replacen(
        "/0 << /1 <<",
        "/0 << /5 << /0 [ << /0 << /0 ([Normal Character Style]) /6 << /4 false /5 18.0 \
         /53 << /99 /SimplePaint /0 << /0 1 /1 [ 1.0 0.0 0.0 0.0 ] >> >> >> >> >> \
         << /0 << /0 (Red) /5 0 /6 << /53 << /99 /SimplePaint /0 << /0 1 /1 [ 1.0 1.0 0.0 0.0 ] >> >> >> >> >> ] >> /1 <<",
        1,
    );
    let spare = text_object(0) + &text_object(1) + &text_object(2);
    let art = native_with_text(&(layer("Back", true, &square(10, 10)) + &layer("Spare", false, &spare)), &doc);
    let r = import(&eps(&page_square(10, 10), &art)).unwrap();
    let texts = text_of(&r.document.layers[1]);
    assert_eq!(texts.iter().map(|t| t.plain_text()).collect::<Vec<_>>(), ["Normal", "Based", "Own"], "{:?}", r.warnings);
    let style = |i: usize| (texts[i].runs[0].style.fill.clone(), texts[i].runs[0].style.leading);
    let solid = vectorcraft_color::Paint::solid;
    use vectorcraft_color::Color;
    assert_eq!(style(0), (solid(Color::rgb(0.0, 0.0, 0.0)), Some(18.0)), "the normal style's");
    assert_eq!(style(1), (solid(Color::rgb(1.0, 0.0, 0.0)), Some(18.0)), "its style's colour, the leading of the one it's based on");
    assert_eq!(style(2), (solid(Color::cmyk(0.0, 1.0, 0.0, 0.0)), Some(18.0)), "the run's own colour");
}

/// Type the text document gives no colour, in its run, its styles or its base attributes, is black
/// in the document's colour mode: black ink alone in CMYK, RGB black in RGB.
#[test]
fn type_from_the_text_document_without_a_colour_takes_the_black_of_the_colour_mode() {
    use vectorcraft_color::Color;
    let own_fill = "/53 << /99 /CAITextPaint /0 << /0 2 /1 [ 1.0 0.0 1.0 0.0 0.0 ] >> >> ";
    let doc = text_document(&[("Plain\r", 0, (8200.0, 8180.0), (0.0, 0.0), 0.0)]).replacen(own_fill, "", 1);
    let art = native_with_text(&(layer("Back", true, &square(10, 10)) + &layer("Spare", false, &text_object(0))), &doc);
    for (model, black) in [(2, Color::cmyk(0.0, 0.0, 0.0, 1.0)), (1, Color::BLACK)] {
        let art = art.replacen("%AI5_NumLayers: 2\n", &format!("%AI5_NumLayers: 2\n%AI9_ColorModel: {model}\n"), 1);
        let r = import(&eps(&page_square(10, 10), &art)).unwrap();
        let texts = text_of(&r.document.layers[1]);
        assert_eq!(texts.len(), 1, "color model {model}: {:?}", r.warnings);
        assert_eq!(texts[0].runs[0].style.fill, vectorcraft_color::Paint::solid(black), "color model {model}");
    }
}

/// The PostScript name and version of the face that type from a text document whose font record is
/// `record` (in place of `/0 (Helvetica)`) is set in.
fn face_set_from(record: &str) -> (String, String) {
    let doc = text_document(&[("Hamburg\r", 0, (8200.0, 8180.0), (0.0, 0.0), 0.0)]).replacen("/0 (Helvetica)", record, 1);
    let art = native_with_text(&(layer("Back", true, &square(10, 10)) + &layer("Spare", false, &text_object(0))), &doc);
    let r = import(&eps(&page_square(10, 10), &art)).unwrap();
    let texts = text_of(&r.document.layers[1]);
    assert_eq!(texts.len(), 1, "{record}: {:?}", r.warnings);
    let face = vectorcraft_text::FontDb::global().style_face(&texts[0].runs[0].style).unwrap();
    (face.postscript_name(), face.version.clone())
}

/// Installs the copies of each font `copies` lists, the first of each loaded first.
fn install(copies: &[(bool, vectorcraft_text::test_fonts::CopyNames<'_>)]) {
    for (inter, names) in copies {
        let font = vectorcraft_text::test_fonts::named_copy(*inter, *names).unwrap();
        assert_eq!(vectorcraft_text::FontDb::global().add_font(font), 1, "{names:?}");
    }
}

/// Type from the text document is set in the installed face of exactly the PostScript name its
/// font record gives, whatever other installed copies answer to that name too: one whose family
/// is spelled alike but for case and punctuation (`SAMPLE INK` beside `Sample/Ink`, PostScript name
/// `SampleInk`), one whose PostScript name differs only in case or punctuation (in its own family or
/// another), or another copy of the same family and style under another PostScript name (an older
/// build of the font: the type names its version). Those copies set the type at other widths.
#[test]
fn type_from_the_text_document_takes_the_face_of_its_exact_postscript_name() {
    install(&[
        (true, ("FUZZTEST INK", "Regular", "Version 1.000", "FUZZTESTINK-Regular")),
        (false, ("Fuzztest/Ink", "Regular", "Version 1.000", "FuzztestInk")),
        (true, ("CASETEST INK", "Regular", "Version 1.000", "CASETESTINK")),
        (false, ("Casetest Ink", "Regular", "Version 2.000", "CasetestInk")),
        (true, ("Copytest Ink", "Regular", "Version 1.000", "CopytestInk-Light")),
        (false, ("Copytest Ink", "Regular", "Version 2.000", "CopytestInk-Regular")),
        (true, ("NeuetestInk", "Bold", "Version 1.000", "NeuetestInkBold")),
        (false, ("Neuetest Ink", "Bold", "Version 1.000", "NeuetestInk-Bold")),
    ]);
    assert_eq!(face_set_from("/0 (FuzztestInk)").0, "FuzztestInk", "not the family spelled alike");
    assert_eq!(face_set_from("/0 (FUZZTESTINK-Regular)").0, "FUZZTESTINK-Regular");
    assert_eq!(face_set_from("/0 (CasetestInk)").0, "CasetestInk", "not the name in other case, loaded first");
    assert_eq!(face_set_from("/0 (CASETESTINK)").0, "CASETESTINK");
    assert_eq!(face_set_from("/0 (CopytestInk-Regular)"), ("CopytestInk-Regular".to_string(), "Version 2.000".to_string()));
    assert_eq!(face_set_from("/0 (CopytestInk-Light)"), ("CopytestInk-Light".to_string(), "Version 1.000".to_string()));
    assert_eq!(face_set_from("/0 (NeuetestInk-Bold)").0, "NeuetestInk-Bold", "not the name without its hyphen, in another family");
    // A name in a case no installed face has still finds the font.
    assert_eq!(face_set_from("/0 (casetestink)").0, "CASETESTINK");
}

/// A font record may keep the font's version string (key 5, name ID 5): of two installed copies
/// with one PostScript name, family and style, the type is set in that version, also when the
/// record spells the name with other punctuation. A version that isn't installed, or a record
/// without one, gives the copy the family and style resolve to.
#[test]
fn type_from_the_text_document_takes_the_version_its_font_record_keeps() {
    install(&[(true, ("Vertest Ink", "Regular", "1.0", "VertestInk-Regular")), (false, ("Vertest Ink", "Regular", "1.1", "VertestInk-Regular"))]);
    let version = |record: &str| face_set_from(record).1;
    assert_eq!(version("/0 (VertestInk-Regular) /5 (1.1)"), "1.1");
    assert_eq!(version("/0 (VertestInk-Regular) /5 (1.0)"), "1.0");
    assert_eq!(version("/0 (VertestInk-Regular)"), "1.0");
    assert_eq!(version("/0 (VertestInk-Regular) /5 (9.9)"), "1.0");
    assert_eq!(version("/0 (VertestInk-Regular) /5 ()"), "1.0");
    // A record whose name differs from the copies' in punctuation alone still picks its version.
    assert_eq!(version("/0 (Vertest-Ink-Regular) /5 (1.1)"), "1.1");
    assert_eq!(version("/0 (Vertest-Ink-Regular)"), "1.0");
    // Files saved for versions older than the key write it by name among the numbered ones.
    assert_eq!(version("/0 (VertestInk-Regular) /VersionString (1.1)"), "1.1");
}

/// The widths a `.ai`'s PDF part gives the characters of `text` in its font `name` (a subset of
/// it, a TrueType font in `WinAnsiEncoding`): those `width` gives each, in thousandths of an em.
fn page_widths(name: &str, text: &str, width: impl Fn(char) -> f64) -> vectorcraft_pdf::PageWidths {
    let widths: Vec<String> = (32u8..=126).map(char::from).map(|c| if text.contains(c) { width(c).to_string() } else { "0".into() }).collect();
    let font = format!(
        "/Font << /F1 << /Type /Font /Subtype /TrueType /BaseFont /ABCDEF+{name} /FirstChar 32 /Widths [{}] /Encoding /WinAnsiEncoding >> >>",
        widths.join(" ")
    );
    let page = vectorcraft_testkit::pdf::PdfPage { resources: font, ..vectorcraft_testkit::pdf::PdfPage::new(100.0, 100.0, "") };
    vectorcraft_pdf::open_pdf(&vectorcraft_testkit::pdf::pdf_with(&[page], &[], None), None).unwrap().page_widths()
}

/// [`page_widths`] of a composite font (`Identity-H`, a TrueType CIDFont) whose `ToUnicode` map gives
/// CID 1 the first character of `text`, CID 2 the next and so on, `W` their widths.
fn page_widths_cid(name: &str, text: &str, width: impl Fn(char) -> f64) -> vectorcraft_pdf::PageWidths {
    let chars: Vec<char> = text.chars().collect();
    let pairs: Vec<String> = chars.iter().enumerate().map(|(i, c)| format!("<{:04X}> <{:04X}>", i + 1, u32::from(*c))).collect();
    let cmap = format!(
        "begincmap\n1 begincodespacerange\n<0000> <FFFF>\nendcodespacerange\n{} beginbfchar\n{}\nendbfchar\nendcmap\n",
        pairs.len(),
        pairs.join("\n")
    );
    let w: Vec<String> = chars.iter().map(|c| width(*c).to_string()).collect();
    let extra = vectorcraft_testkit::pdf::first_extra(1);
    let font = format!(
        "/Font << /F1 << /Type /Font /Subtype /Type0 /BaseFont /ABCDEF+{name}-Identity-H /Encoding /Identity-H /ToUnicode {extra} 0 R \
         /DescendantFonts [<< /Type /Font /Subtype /CIDFontType2 /BaseFont /ABCDEF+{name} /W [1 [{}]] >>] >> >>",
        w.join(" ")
    );
    let page = vectorcraft_testkit::pdf::PdfPage { resources: font, ..vectorcraft_testkit::pdf::PdfPage::new(100.0, 100.0, "") };
    let file = vectorcraft_testkit::pdf::pdf_with(&[page], &[&format!("<< /Length {} >>\nstream\n{cmap}endstream", cmap.len())], None);
    vectorcraft_pdf::open_pdf(&file, None).unwrap().page_widths()
}

/// The advance of `c` in installed `face`, in thousandths of an em.
fn advance(face: &vectorcraft_text::FontFace, c: char) -> f64 {
    face.advance(face.glyph_for(c)) * 1000.0 / face.units_per_em()
}

/// The version of the face that type from the text document of a `.ai` whose font record is
/// `record` (in place of `/0 (Helvetica)`) is set in, its layers read alone with `widths`, the
/// widths its PDF part gives the characters of its fonts.
fn version_on_page(record: &str, widths: vectorcraft_pdf::PageWidths) -> String {
    let doc = text_document(&[("Hamburg\r", 0, (8200.0, 8180.0), (0.0, 0.0), 0.0)]).replacen("/0 (Helvetica)", record, 1);
    let file = private(&native_with_text(&layer("Art", true, &text_object(0)), &doc));
    let names = crate::NameEncoding::default();
    let Ok((d, notes)) = crate::ai_layers_alone(&file, &[(100.0, 100.0)], 1.0, names, widths) else { panic!("{record}: opened with the page") };
    let texts = text_of(&d.layers[0]);
    assert_eq!(texts.len(), 1, "{record}: {notes:?}");
    vectorcraft_text::FontDb::global().style_face(&texts[0].runs[0].style).unwrap().version.clone()
}

/// Two installed copies of one font can share its PostScript name, family and style, and differ
/// in their glyphs' widths alone. Type from the text document of a `.ai` whose font record keeps no
/// version is set in the copy that sets the characters its PDF part draws at the widths the PDF
/// part gives them, also when the record spells the name with other punctuation. Without those
/// widths, or when no copy sets the characters at them, it takes the copy it took before (the first
/// loaded); a version the record keeps decides first. The widths of a simple font in
/// `WinAnsiEncoding` and of a composite font with a `ToUnicode` map both tell the copies apart.
#[test]
fn type_from_the_text_document_takes_the_copy_that_sets_the_pages_widths() {
    install(&[(true, ("Widtest Ink", "Regular", "1.0", "WidtestInk-Regular")), (false, ("Widtest Ink", "Regular", "1.1", "WidtestInk-Regular"))]);
    let copies = vectorcraft_text::FontDb::global().postscript_faces("WidtestInk-Regular");
    let copy = |version: &str| copies.iter().find(|f| f.version == version).unwrap().clone();
    let (old, new) = (copy("1.0"), copy("1.1"));
    assert!((advance(&old, 'H') - advance(&new, 'H')).abs() > 10.0, "the copies set the type at other widths");
    let on = |name: &str, face: &vectorcraft_text::FontFace| page_widths(name, "Hamburg", |c| advance(face, c));
    assert_eq!(version_on_page("/0 (WidtestInk-Regular)", Default::default()), "1.0");
    assert_eq!(version_on_page("/0 (WidtestInk-Regular)", on("WidtestInk-Regular", &new)), "1.1");
    assert_eq!(version_on_page("/0 (WidtestInk-Regular)", on("WidtestInk-Regular", &old)), "1.0");
    // Widths a file rounds are within 1/1000 em of the advances; farther off, they aren't the copy's.
    let off = |by: f64| page_widths("WidtestInk-Regular", "Hamburg", |c| advance(&new, c) + by);
    assert_eq!(version_on_page("/0 (WidtestInk-Regular)", off(0.9)), "1.1");
    assert_eq!(version_on_page("/0 (WidtestInk-Regular)", off(-0.9)), "1.1");
    assert_eq!(version_on_page("/0 (WidtestInk-Regular)", off(2.0)), "1.0");
    // A record whose name differs from the copies' in punctuation alone, as its PDF part's font.
    assert_eq!(version_on_page("/0 (Widtest-Ink-Regular)", on("Widtest-Ink-Regular", &new)), "1.1");
    // Widths of another font, or no copy setting the characters at the PDF part's widths.
    assert_eq!(version_on_page("/0 (WidtestInk-Regular)", on("OtherInk-Regular", &new)), "1.0");
    assert_eq!(version_on_page("/0 (WidtestInk-Regular)", page_widths("WidtestInk-Regular", "Hamburg", |_| 1000.0)), "1.0");
    // A version the record keeps picks the copy, and one that isn't installed gives the copy it gave.
    assert_eq!(version_on_page("/0 (WidtestInk-Regular) /5 (1.0)", on("WidtestInk-Regular", &new)), "1.0");
    assert_eq!(version_on_page("/0 (WidtestInk-Regular) /5 (9.9)", on("WidtestInk-Regular", &new)), "1.0");
    // The widths of a composite font.
    assert_eq!(version_on_page("/0 (WidtestInk-Regular)", page_widths_cid("WidtestInk-Regular", "Hamburg", |c| advance(&new, c))), "1.1");
    assert_eq!(version_on_page("/0 (WidtestInk-Regular)", page_widths_cid("WidtestInk-Regular", "Hamburg", |c| advance(&old, c))), "1.0");
    // A font installed once is set in that copy whatever the widths.
    install(&[(true, ("Onewtest Ink", "Regular", "1.0", "OnewtestInk-Regular"))]);
    assert_eq!(version_on_page("/0 (OnewtestInk-Regular)", on("OnewtestInk-Regular", &new)), "1.0");
    // Of several copies that set the characters at the widths, the first in the order the faces
    // are found (the first loaded).
    install(&[
        (true, ("Firstwtest Ink", "Regular", "1.0", "FirstwtestInk-Regular")),
        (false, ("Firstwtest Ink", "Regular", "1.1", "FirstwtestInk-Regular")),
        (false, ("Firstwtest Ink", "Regular", "1.2", "FirstwtestInk-Regular")),
    ]);
    assert_eq!(version_on_page("/0 (FirstwtestInk-Regular)", on("FirstwtestInk-Regular", &new)), "1.1");
}

/// A story with no runs, and a run or paragraph that names no style, is set in `[Normal Character
/// Style]` and `[Normal Paragraph Style]` before the text document's base attributes. A Large
/// Canvas copy (1:10) writes the styles at the art's scale (1.2 for 12 points, 0.6 for a 6-point
/// indent) and the base attributes at the page's, so the type comes in at 12 points with a 6-point
/// indent.
#[test]
fn a_story_without_runs_takes_the_normal_styles() {
    let own_style = "/5 0 /6 << /0 0 /1 14.0 /53 << /99 /CAITextPaint /0 << /0 2 /1 [ 1.0 0.0 1.0 0.0 0.0 ] >> >> >>";
    let doc = text_document(&[("Plain\r", 0, (8191.5, 8191.5), (0.0, 0.0), 0.0), ("Runs\r", 0, (8191.5, 8190.5), (0.0, -1.0), 0.0)])
        // The first story has no runs.
        .replacen(&format!("/6 << /0 [ << /0 << /0 << /0 () {own_style} >> >> /1 6 >> ] >> "), "", 1)
        .replacen("/5 << /0 [ << /0 << /0 << /0 () /5 << /0 0 >> /6 0 >> >> /1 6 >> ] >> ", "", 1)
        // The second story's runs name no style.
        .replacen(own_style, "/6 << /0 0 >>", 1)
        .replacen("/5 << /0 0 >> /6 0", "/5 << /0 0 >>", 1)
        // The document's base attributes: 12 points, white, a 60-point indent, hyphenated.
        .replacen("/2 << /1 12.0 >>", "/2 << /1 12.0 /53 << /99 /SimplePaint /0 << /0 0 /1 [ 1.0 1.0 ] >> >> >> /3 << /1 60.0 /9 true >>", 1)
        // The normal styles: 1.2 art units, blue; a 0.6 art unit indent, not hyphenated.
        .replacen(
            "/0 << /1 <<",
            "/0 << /5 << /0 [ << /0 << /0 ([Normal Character Style]) /6 << /0 0 /1 1.2 \
             /53 << /99 /SimplePaint /0 << /0 1 /1 [ 1.0 0.0 0.0 1.0 ] >> >> >> >> >> ] >> \
             /6 << /0 [ << /0 << /0 ([Normal Paragraph Style]) /5 << /1 0.6 /9 false >> >> >> ] >> /1 <<",
            1,
        );
    assert!(!doc.contains("/1 14.0") && !doc.contains("/6 0 "), "{doc}");
    // A 10 × 10 unit copy of the page's 100 × 100 points, its template box centered at (5, 5).
    let art = native_with_text(
        &(layer("Back", true, "0 0 1 0 k\n5 5 m\n5.4 5 L\n5.4 5.4 L\n5 5.4 L\nf") + &layer("Spare", false, &(text_object(0) + &text_object(1)))),
        &doc,
    )
    .replace("0 0 100 100", "0 0 10 10")
    .replace("%AI3_TemplateBox: 50 50 50 50\n", "%AI3_TemplateBox: 5 5 5 5\n%AI24_LargeCanvasScale: 10\n");
    let r = import(&eps(&page_square(50, 50), &art)).unwrap();
    assert_eq!(names(&r.document), ["Back", "Spare"], "{:?}", r.warnings);
    let texts = text_of(&r.document.layers[1]);
    assert_eq!(texts.iter().map(|t| t.plain_text()).collect::<Vec<_>>(), ["Plain", "Runs"], "{:?}", r.warnings);
    let [.., e, f] = texts[0].xf.as_coeffs();
    assert!((e - 50.0).abs() < 1e-6 && (f - 50.0).abs() < 1e-6, "{:?}", texts[0].xf);
    for t in texts {
        let style = &t.runs[0].style;
        assert!((style.size - 12.0).abs() < 1e-9, "{}: {}", t.plain_text(), style.size);
        assert_eq!(style.fill, vectorcraft_color::Paint::solid(vectorcraft_color::Color::rgb(0.0, 0.0, 1.0)), "{}", t.plain_text());
        assert!((t.para.first_line_indent - 6.0).abs() < 1e-9 && !t.para.hyphenate, "{}: {:?}", t.plain_text(), t.para);
    }
}

#[test]
fn type_from_the_text_document_keeps_its_case_setting() {
    // Key 12 of a character style is its case: 1 Small Caps, 2 All Caps. The characters stay as
    // typed; the setting shows them as capitals.
    let doc = text_document(&[
        ("hon. guest\r", 0, (8200.0, 8180.0), (0.0, 0.0), 0.0),
        ("Book Now\r", 0, (8200.0, 8170.0), (0.0, 0.0), 0.0),
        ("plain\r", 0, (8200.0, 8160.0), (0.0, 0.0), 0.0),
    ])
    .replacen("/1 14.0 /53", "/1 14.0 /12 2 /53", 1)
    .replacen("/1 14.0 /53", "/1 14.0 /12 1 /53", 1);
    let spare = text_object(0) + &text_object(1) + &text_object(2);
    let art = native_with_text(&(layer("Back", true, &square(10, 10)) + &layer("Spare", false, &spare)), &doc);
    let r = import(&eps(&page_square(10, 10), &art)).unwrap();
    let texts = text_of(&r.document.layers[1]);
    assert_eq!(texts.len(), 3, "{:?}", r.warnings);
    let case = |i: usize| texts[i].runs.iter().map(|r| (r.style.all_caps, r.style.small_caps)).collect::<Vec<_>>();
    assert_eq!(texts[0].plain_text(), "hon. guest");
    assert_eq!(case(0), [(true, None)]);
    assert_eq!(texts[1].plain_text(), "Book Now");
    assert_eq!(case(1), [(false, Some(r.document.setup.small_caps_size))]);
    assert_eq!(case(2), [(false, None)]);
}

#[test]
fn type_from_the_text_document_keeps_its_character_rotation() {
    // GUARDS: key 10 of a character style, Character Rotation in degrees, wasn't read, so rotated
    // characters came in upright with no note. The second story takes it from its character style
    // alone; the third has none.
    let doc = text_document(&[
        ("Bang\r", 0, (8200.0, 8180.0), (0.0, 0.0), 0.0),
        ("Pow\r", 0, (8200.0, 8170.0), (0.0, 0.0), 0.0),
        ("Flat\r", 0, (8200.0, 8160.0), (0.0, 0.0), 0.0),
    ])
    .replacen("/1 14.0 /53", "/1 14.0 /10 30.0 /53", 1)
    .replacen("/5 0 /6 << /0 0 /1 14.0 /53", "/5 1 /6 << /0 0 /53", 1)
    .replacen(
        "/8 << /0 [",
        "/5 << /0 [ << /0 << /0 (Normal) /6 << >> >> >> << /0 << /0 (Turned) /5 0 /6 << /10 -12.5 >> >> >> ] >> /8 << /0 [",
        1,
    );
    let art = native_with_text(&layer("Art", true, &(0..3).map(text_object).collect::<String>()), &doc);
    let (d, notes) = crate::ai_alone(&private(&art)).unwrap();
    let mut found = vec![];
    d.walk(|n| {
        if let NodeKind::Text(t) = &n.kind {
            found.push((t.plain_text(), t.runs.iter().map(|r| r.style.rotation).collect::<Vec<_>>()));
        }
    });
    let expected = [("Bang", 30.0), ("Pow", -12.5), ("Flat", 0.0)].map(|(text, turn)| (text.to_string(), vec![turn]));
    assert_eq!(found, expected, "{notes:?}");
    assert!(notes.is_empty(), "{notes:?}");
}

#[test]
fn type_from_the_text_document_keeps_its_position_at_the_documents_proportions() {
    use vectorcraft_doc::{CharPosition, ScriptMetrics};
    // Key 13 of a character style is its position: 1 Superscript, 2 Subscript. The text settings'
    // keys 3 to 7 are the Superscript size and position, the Subscript size and position and the
    // Small Caps size, each a fraction of the font size. The fourth story takes Superscript from
    // its character style alone; the third's 3 is no position.
    let doc = text_document(&[
        ("x2\r", 0, (8200.0, 8180.0), (0.0, 0.0), 0.0),
        ("H2O\r", 0, (8200.0, 8170.0), (0.0, 0.0), 0.0),
        ("odd\r", 0, (8200.0, 8160.0), (0.0, 0.0), 0.0),
        ("styled\r", 0, (8200.0, 8150.0), (0.0, 0.0), 0.0),
        ("Small\r", 0, (8200.0, 8140.0), (0.0, 0.0), 0.0),
    ])
    .replacen("/1 14.0 /53", "/1 14.0 /13 1 /53", 1)
    .replacen("/1 14.0 /53", "/1 14.0 /13 2 /53", 1)
    .replacen("/1 14.0 /53", "/1 14.0 /13 3 /53", 1)
    .replacen("/5 0 /6 << /0 0 /1 14.0 /53", "/5 1 /6 << /0 0 /53", 1)
    .replacen("/1 14.0 /53", "/1 14.0 /12 1 /53", 1)
    .replacen("/8 << /0 [", "/5 << /0 [ << /0 << /0 (Normal) /6 << >> >> >> << /0 << /0 (Up) /5 0 /6 << /13 1 >> >> >> ] >> /8 << /0 [", 1)
    .replacen("\n/1 << /1 [", "\n/1 << /0 << /3 0.5 /4 0.25 /5 0.4 /6 0.125 /7 0.8 >> /1 [", 1);
    let spare = (0..5).map(text_object).collect::<String>();
    let art = native_with_text(&(layer("Back", true, &square(10, 10)) + &layer("Spare", false, &spare)), &doc);
    let r = import(&eps(&page_square(10, 10), &art)).unwrap();
    let texts = text_of(&r.document.layers[1]);
    assert_eq!(texts.iter().map(|t| t.plain_text()).collect::<Vec<_>>(), ["x2", "H2O", "odd", "styled", "Small"], "{:?}", r.warnings);
    let up = ScriptMetrics { size: 50.0, position: 25.0 };
    let down = ScriptMetrics { size: 40.0, position: 12.5 };
    let setup = &r.document.setup;
    assert_eq!((setup.superscript, setup.subscript, setup.small_caps_size), (up, down, 80.0));
    let position = |i: usize| texts[i].runs.iter().map(|r| r.style.position).collect::<Vec<_>>();
    assert_eq!(position(0), [CharPosition::Superscript(up)]);
    assert_eq!(position(1), [CharPosition::Subscript(down)]);
    assert_eq!(position(2), [CharPosition::Normal]);
    assert_eq!(position(3), [CharPosition::Superscript(up)]);
    assert_eq!(position(4), [CharPosition::Normal]);
    assert_eq!(texts[4].runs[0].style.small_caps, Some(80.0));
}

/// `doc` (from [`text_document`]) with its frames vertical (key 1 of what a frame carries at 2) and
/// its first story's layout given a second line one pitch on, `line` from its start.
fn vertical_text_document(doc: &str, line: f64) -> String {
    doc.replace("/2 << /2 [", "/2 << /1 2 /2 [").replacen(
        "] >> ] >> ] >> ] >> ] >>",
        &format!("] >> << /99 /L /0 << /0 [ {line} 16.8 ] >> /6 [ << /99 /S /0 << /0 [ 0.0 0.0 ] >> >> ] >> ] >> ] >> ] >> ] >>"),
        1,
    )
}

/// `doc` with the text of its stories `from` set to `to` (a string of the text document: `\247` is
/// `§`, which stands upright in a column in the bundled fonts).
fn with_text(doc: &str, from: &str, to: &str) -> String {
    let (from, to) = (format!("({from})"), format!("({to})"));
    assert!(doc.contains(&from));
    doc.replace(&from, &to)
}

/// The centres of `t`'s glyphs that draw, as it is laid out.
fn glyph_centres(t: &vectorcraft_doc::TextObject) -> Vec<kurbo::Point> {
    use kurbo::Shape;
    let l = vectorcraft_text::layout(vectorcraft_text::FontDb::global(), t);
    l.glyphs.iter().filter(|g| !g.outline.elements().is_empty()).map(|g| g.outline.bounding_box().center()).collect()
}

#[test]
fn vertical_point_type_reads_as_columns_from_right_to_left() {
    let doc = vertical_text_document(&text_document(&[("SS\rS\r", 0, (8200.0, 8180.0), (0.0, 0.0), 0.0)]), 0.0);
    let doc = with_text(&doc, "SS\rS\r", "\\247\\247\r\\247\r");
    let art = native_with_text(&(layer("Back", true, &square(10, 10)) + &layer("Spare", false, &text_object(0))), &doc);
    let r = import(&eps(&page_square(10, 10), &art)).unwrap();
    let texts = text_of(&r.document.layers[1]);
    assert_eq!(texts.len(), 1, "{:?}", r.warnings);
    let t = texts[0];
    assert!(t.vertical, "vertical type");
    assert_eq!(t.plain_text(), "§§\n§");
    // The anchor is the top of the first column, where horizontal type would start its line.
    let [.., e, f] = t.xf.as_coeffs();
    assert!((e - 58.5).abs() < 1e-6 && (f - 38.5).abs() < 1e-6, "{:?}", t.xf);
    let c = glyph_centres(t);
    assert_eq!(c.len(), 3);
    assert!(c[1].y > c[0].y + 5.0 && (c[0].x - c[1].x).abs() < 0.5, "down the first column: {c:?}");
    assert!(c[2].x < c[0].x - 5.0, "the second column is left of the first: {c:?}");
}

#[test]
fn vertical_area_type_keeps_its_orientation() {
    let doc = vertical_text_document(&text_document(&[("SSS SSS SSS SSS\r", 0, (8200.0, 8180.0), (0.0, 0.0), 0.0)]), 0.0);
    let doc = with_text(&doc, "SSS SSS SSS SSS\r", &format!("{}\r", ["\\247\\247\\247"; 4].join(" ")))
        // An area frame 60 points wide and 35 tall (its top right at the anchor): two of the
        // 14-point `§` fit in a column, not three.
        .replace("/0 << /0 [ 0 0 ] /2 << /1 2", "/0 << /0 [ 0 0 ] /1 << /0 [ 8140 8180 8140 8180 8200 8180 8200 8180 8200 8180 8200 8180 8200 8215 8200 8215 8200 8215 8200 8215 8140 8215 8140 8215 8140 8215 8140 8215 8140 8180 8140 8180 ] >> /2 << /0 1 /1 2")
        // The file's first column 8 points in from the frame's right edge, the next 16.8 further.
        .replacen("/99 /L /6 [", "/99 /L /0 << /0 [ 0.0 8.0 ] >> /6 [", 1)
        .replacen("/0 << /0 [ 0 16.8 ] >>", "/0 << /0 [ 0 24.8 ] >>", 1);
    assert!(doc.contains("[ 0.0 8.0 ]") && doc.contains("[ 0 24.8 ]"));
    let art = native_with_text(&(layer("Back", true, &square(10, 10)) + &layer("Spare", false, &text_object(0))), &doc);
    let r = import(&eps(&page_square(10, 10), &art)).unwrap();
    let texts = text_of(&r.document.layers[1]);
    assert_eq!(texts.len(), 1, "{:?}", r.warnings);
    let t = texts[0];
    assert!(matches!(t.kind, vectorcraft_doc::TextKind::Area { .. }), "{:?}", t.kind);
    assert!(t.vertical);
    let vectorcraft_doc::TextKind::Area { frame } = &t.kind else { panic!("area") };
    let frame = frame.bounds().unwrap();
    let c = glyph_centres(t);
    assert!(!c.is_empty());
    let columns: std::collections::BTreeSet<i64> = c.iter().map(|p| (p.x * 2.0).round() as i64).collect();
    assert!(columns.len() >= 2, "the text wraps into more than one column: {c:?}");
    assert!(c.first().unwrap().x > c.last().unwrap().x, "the first column is the rightmost: {c:?}");
    assert!(c.iter().all(|p| p.x > frame.x0 - 1.0 && p.x < frame.x1 + 1.0), "inside the frame {frame:?}: {c:?}");
    // The first column where the file has it: its centre line 8 points left of the right edge.
    let first = vectorcraft_text::layout(vectorcraft_text::FontDb::global(), t).baselines()[0].0.x;
    assert!((first - (frame.x1 - 8.0)).abs() < 1e-6, "{first} in {frame:?}");
}

#[test]
fn a_tate_chu_yoko_run_is_marked() {
    // Three runs over "§12§": the middle one, the two digits, has key 35 at 3.
    let doc = vertical_text_document(&text_document(&[("S12S\r", 0, (8200.0, 8180.0), (0.0, 0.0), 0.0)]), 0.0);
    let doc = with_text(&doc, "S12S\r", "\\24712\\247\r");
    let run = |n: u32, own: &str| {
        format!(
            "<< /0 << /0 << /0 () /5 0 /6 << /0 0 /1 14.0 {own}/53 << /99 /CAITextPaint /0 << /0 2 /1 [ 1.0 0.0 1.0 0.0 0.0 ] >> >> >> >> >> /1 {n} >>"
        )
    };
    let one = run(5, "");
    assert!(doc.contains(&one));
    let doc = doc.replacen(&one, &format!("{} {} {}", run(1, ""), run(2, "/35 3 "), run(2, "")), 1);
    let art = native_with_text(&(layer("Back", true, &square(10, 10)) + &layer("Spare", false, &text_object(0))), &doc);
    let r = import(&eps(&page_square(10, 10), &art)).unwrap();
    let texts = text_of(&r.document.layers[1]);
    assert_eq!(texts.len(), 1, "{:?}", r.warnings);
    let marked: Vec<(String, bool)> = texts[0].runs.iter().map(|r| (r.text.clone(), r.style.tate_chu_yoko)).collect();
    assert_eq!(marked, [("§".to_string(), false), ("12".to_string(), true), ("§".to_string(), false)]);
}

#[test]
fn a_standard_baseline_run_keeps_standard_vertical_roman_alignment() {
    // Three runs over "ab12": "ab" with key 35 at 1 (Standard), "1" at 2 (rotated), "2" without it.
    // Horizontal type keeps the mark too.
    for vertical in [true, false] {
        let doc = text_document(&[("ab12\r", 0, (8200.0, 8180.0), (0.0, 0.0), 0.0)]);
        let doc = if vertical { vertical_text_document(&doc, 0.0) } else { doc };
        let run = |n: u32, own: &str| {
            format!(
                "<< /0 << /0 << /0 () /5 0 /6 << /0 0 /1 14.0 {own}/53 << /99 /CAITextPaint /0 << /0 2 /1 [ 1.0 0.0 1.0 0.0 0.0 ] >> >> >> >> >> /1 {n} >>"
            )
        };
        let one = run(5, "");
        assert!(doc.contains(&one));
        let doc = doc.replacen(&one, &format!("{} {} {}", run(2, "/35 1 "), run(1, "/35 2 "), run(2, "")), 1);
        let art = native_with_text(&(layer("Back", true, &square(10, 10)) + &layer("Spare", false, &text_object(0))), &doc);
        let r = import(&eps(&page_square(10, 10), &art)).unwrap();
        let texts = text_of(&r.document.layers[1]);
        assert_eq!(texts.len(), 1, "{:?}", r.warnings);
        assert_eq!(texts[0].vertical, vertical);
        let marked: Vec<(String, bool, bool)> =
            texts[0].runs.iter().map(|r| (r.text.clone(), r.style.standard_vertical_roman, r.style.tate_chu_yoko)).collect();
        assert_eq!(marked, [("ab".to_string(), true, false), ("1".to_string(), false, false), ("2".to_string(), false, false)], "{vertical}");
    }
}

#[test]
fn type_from_the_text_document_keeps_fill_overprint_per_run() {
    // Synthetic text document. Key /59 is the Overprint Fill flag reported in #9769.
    let doc = text_document(&[("ABCD\r", 0, (8200.0, 8180.0), (0.0, 0.0), 0.0)]);
    let run = |len, parent, flag| format!("<< /0 << /0 << /0 () /5 {parent} /6 << /0 0 /1 14.0 {flag} >> >> >> /1 {len} >>");
    let original =
        "<< /0 << /0 << /0 () /5 0 /6 << /0 0 /1 14.0 /53 << /99 /CAITextPaint /0 << /0 2 /1 [ 1.0 0.0 1.0 0.0 0.0 ] >> >> >> >> >> /1 5 >>";
    assert!(doc.contains(original));
    let runs = [run(1, 0, "/59 true"), run(1, 1, "/59 false"), run(1, 1, ""), run(2, 0, "")].join(" ");
    let mut doc = doc.replacen(original, &runs, 1).replacen(
        "/0 << /1 <<",
        "/0 << /5 << /0 [ << /0 << /0 (Normal) /6 << >> >> >> << /0 << /0 (Overprint) /5 0 /6 << /59 true >> >> >> ] >> /1 <<",
        1,
    );
    while ascii85(doc.as_bytes()).len() % 60 == 1 {
        doc.push('\n');
    }
    let art = native_with_text(&(layer("Back", true, &square(10, 10)) + &layer("Spare", false, &text_object(0))), &doc);
    let r = import(&eps(&page_square(10, 10), &art)).unwrap();
    let texts = text_of(&r.document.layers[1]);
    let [text] = texts.as_slice() else { panic!("{texts:?}") };
    let flags = text.runs.iter().flat_map(|run| run.text.chars().map(|c| (c, run.style.overprint_fill))).collect::<Vec<_>>();
    assert_eq!(flags, [('A', true), ('B', false), ('C', true), ('D', false)]);
}

#[test]
fn stroked_type_keeps_its_cap_join_and_miter_limit() {
    // GUARDS: type strokes came in with a miter join at a limit of 10 whatever the file said, so
    // type the file strokes with round or bevel joins, or a lower limit, drew spikes at its corners.
    // Four runs over "abcdefgh": "ab" stroked with round caps and joins at a miter limit of 4, "cd"
    // with projecting caps and bevel joins at 2.5, "ef" stroked without the keys (the defaults), and
    // "gh" with the keys but no stroke, which a stroke given to it takes.
    use vectorcraft_doc::{LineCap, LineJoin};
    let doc = text_document(&[("abcdefgh\r", 0, (8200.0, 8180.0), (0.0, 0.0), 0.0)]);
    let run = |n: u32, own: &str| {
        format!(
            "<< /0 << /0 << /0 () /5 0 /6 << /0 0 /1 14.0 {own}/53 << /99 /CAITextPaint /0 << /0 2 /1 [ 1.0 0.0 1.0 0.0 0.0 ] >> >> >> >> >> /1 {n} >>"
        )
    };
    let one = run(9, "");
    assert!(doc.contains(&one));
    let stroke = "/54 << /99 /CAITextPaint /0 << /0 2 /1 [ 1.0 0.0 0.0 0.0 1.0 ] >> >> /57 true /63 3.0 ";
    let runs = [
        run(2, &format!("{stroke}/61 1 /62 1 /64 4.0 ")),
        run(2, &format!("{stroke}/61 2 /62 2 /64 2.5 ")),
        run(2, stroke),
        run(3, "/61 1 /62 1 /64 4.0 "),
    ];
    let doc = doc.replacen(&one, &runs.join(" "), 1);
    let art = native_with_text(&(layer("Back", true, &square(10, 10)) + &layer("Spare", false, &text_object(0))), &doc);
    let r = import(&eps(&page_square(10, 10), &art)).unwrap();
    let texts = text_of(&r.document.layers[1]);
    assert_eq!(texts.len(), 1, "{:?}", r.warnings);
    let strokes: Vec<(String, f64, LineCap, LineJoin, f64)> = texts[0]
        .runs
        .iter()
        .map(|r| (r.text.clone(), r.style.stroke_width, r.style.stroke_cap, r.style.stroke_join, r.style.stroke_miter_limit))
        .collect();
    assert_eq!(
        strokes,
        [
            ("ab".to_string(), 3.0, LineCap::Round, LineJoin::Round, 4.0),
            ("cd".to_string(), 3.0, LineCap::Square, LineJoin::Bevel, 2.5),
            ("ef".to_string(), 3.0, LineCap::Butt, LineJoin::Miter, 10.0),
            ("gh".to_string(), 0.0, LineCap::Round, LineJoin::Round, 4.0),
        ]
    );
}

#[test]
fn stroked_type_keeps_its_stroke_overprint() {
    // GUARDS: type the file strokes with Overprint Stroke on (key 60) came in knocking out. Four
    // runs over "abcdefgh": "ab" stroked with key 60 true, "cd" stroked with it false, "ef"
    // stroked without it, and "gh" with it but no stroke.
    let doc = text_document(&[("abcdefgh\r", 0, (8200.0, 8180.0), (0.0, 0.0), 0.0)]);
    let run = |n: u32, own: &str| {
        format!(
            "<< /0 << /0 << /0 () /5 0 /6 << /0 0 /1 14.0 {own}/53 << /99 /CAITextPaint /0 << /0 2 /1 [ 1.0 0.0 1.0 0.0 0.0 ] >> >> >> >> >> /1 {n} >>"
        )
    };
    let one = run(9, "");
    assert!(doc.contains(&one));
    let stroke = "/54 << /99 /CAITextPaint /0 << /0 2 /1 [ 1.0 0.0 0.0 0.0 1.0 ] >> >> /57 true /63 3.0 ";
    let runs = [run(2, &format!("{stroke}/60 true ")), run(2, &format!("{stroke}/60 false ")), run(2, stroke), run(3, "/60 true ")];
    let doc = doc.replacen(&one, &runs.join(" "), 1);
    let art = native_with_text(&(layer("Back", true, &square(10, 10)) + &layer("Spare", false, &text_object(0))), &doc);
    let r = import(&eps(&page_square(10, 10), &art)).unwrap();
    let texts = text_of(&r.document.layers[1]);
    assert_eq!(texts.len(), 1, "{:?}", r.warnings);
    let flags: String = texts[0]
        .runs
        .iter()
        .flat_map(|r| r.text.chars().filter(|c| c.is_alphabetic()).map(|c| (c, r.style.overprint_stroke)))
        .map(|(c, on)| if on { c.to_ascii_uppercase() } else { c })
        .collect();
    assert_eq!(flags, "ABcdefGH");
}

#[test]
fn type_painted_with_a_pattern_takes_it_from_the_art_style_its_paint_names() {
    // GUARDS: type filled or stroked with a pattern swatch came in black: the text document keeps
    // black as the paint's colour, and the pattern is in the art style that key 5 of the paint
    // names, a style of one paint (`/SimpleStyle`) whose matrix is in art space.
    use craft_geom::Point;
    use vectorcraft_color::{Color, Paint};
    let dots = "%AI3_BeginPattern: (Dots)\n(Dots) 0 0 4 4\n%_0 0 0 1 k\n%_1 1 m\n%_3 1 L\n%_3 3 L\n%_1 3 L\n%_f\nE\n%AI3_EndPattern\n";
    let simple = |name: &str, paint: &str| {
        format!(
            "/KnownStyle :\n({name}) /Name ,\n/SimpleStyle :\n0 O\n{paint}\n0 1 0 0 0 Xy\n0 J 0 j 1 w 10 M []0 d\n0 XR\n0 1 Xd\n/Paint ;\n /Def ;\n"
        )
    };
    let pattern = |m: &str| format!("(Dots) 0 0 1 1 0 0 0 0 0 [{m}] p");
    let styles = [
        simple("Anon 1", &pattern("1 0 0 1 0 0")),
        simple("Anon 2", &pattern("2 0 0 2 10 20")),
        // Styles that give no pattern: one the file doesn't define, a matrix that doesn't place, no
        // name, a colour after the pattern, a colour, a gradient.
        simple("Anon 3", "(Absent) 0 0 1 1 0 0 0 0 0 [1 0 0 1 0 0] p"),
        simple("Anon 4", &pattern("0 0 0 0 0 0")),
        simple("Anon 5", "0 0 1 1 0 0 0 0 0 [1 0 0 1 0 0] p"),
        simple("Anon 6", &format!("{}\n0 0 0 1 k", pattern("1 0 0 1 0 0"))),
        simple("Anon 7", "0 0 0 1 k"),
        simple("Anon 8", "0 Bb\n2 (Rainbow) 0 0 0 100 1 0 0 1 0 0 Bg\n0 BB"),
    ]
    .concat();
    let styles = format!("%AI9_BeginArtStyles\n{styles}%AI9_EndArtStyles\n");
    let doc = text_document(&[("abcdefghijklmnopq\r", 0, (8200.0, 8180.0), (0.0, 0.0), 0.0)]);
    let one = "<< /0 << /0 << /0 () /5 0 /6 << /0 0 /1 14.0 /53 << /99 /CAITextPaint /0 << /0 2 /1 [ 1.0 0.0 1.0 0.0 0.0 ] >> >> >> >> >> /1 18 >>";
    assert!(doc.contains(one));
    let black = |style: &str| format!("<< /99 /CAITextPaint /0 << /0 0 /1 [ 1.0 0.0 ] >> /5 ({style}) >>");
    let run = |own: &str| format!("<< /0 << /0 << /0 () /5 0 /6 << /0 0 /1 14.0 {own} >> >> >> /1 2 >>");
    let mut runs = vec![run(&format!("/53 {}", black("Anon 1"))), run(&format!("/53 {} /57 true /54 {} /63 2.0", black("Anon 7"), black("Anon 2")))];
    runs.extend((3..=8).map(|n| run(&format!("/53 {}", black(&format!("Anon {n}"))))));
    // A style the file doesn't have, over "q" and the story's end.
    runs.push(run(&format!("/53 {}", black("Anon 9"))));
    let doc = doc.replacen(one, &runs.join(" "), 1);
    let art = native_with_text(&format!("{dots}{styles}{}{}", layer("Back", true, &square(10, 10)), layer("Spare", false, &text_object(0))), &doc);
    let r = import(&eps(&page_square(10, 10), &art)).unwrap();
    let texts = text_of(&r.document.layers[1]);
    assert_eq!(texts.len(), 1, "{:?}", r.warnings);
    let t = texts[0];
    // Each character's fill and stroke, a pattern as where its tile's top left corner is.
    let paint = |p: &Paint| match p {
        Paint::Pattern { pattern, xf } => {
            let at = t.xf * *xf * Point::ZERO;
            format!("{pattern} at {:.3} {:.3}", at.x, at.y)
        }
        Paint::Solid { color, .. } if *color == Color::gray(1.0) => "black".into(),
        Paint::None => "none".into(),
        other => format!("{other:?}"),
    };
    let chars: Vec<(char, String, String)> =
        t.runs.iter().flat_map(|r| r.text.chars().map(|c| (c, paint(&r.style.fill), paint(&r.style.stroke))).collect::<Vec<_>>()).collect();
    let want = |c: char, fill: &str, stroke: &str| (c, fill.to_string(), stroke.to_string());
    // The tile's top left (0, 4) in art space, on a page 100 high: (0, 96). Scaled twice and moved
    // by (10, 20): (10, 28) in art space, (10, 72) in the document.
    let mut expected = vec![want('a', "Dots at 0.000 96.000", "none"), want('b', "Dots at 0.000 96.000", "none")];
    expected.extend(['c', 'd'].map(|c| want(c, "black", "Dots at 10.000 72.000")));
    expected.extend("efghijklmnopq".chars().map(|c| want(c, "black", "none")));
    assert_eq!(chars, expected);
    assert_eq!(r.document.pattern("Dots").map(|p| p.tile.height()), Some(4.0));
}

/// The art style that type's paint names places its pattern in art space, and the pattern goes where
/// the type's own place goes: in a symbol's art to the symbol's space, about the canvas point of art
/// space's origin, (8141.5, 8241.5), and on a layer to the document.
#[test]
fn type_painted_with_a_pattern_in_a_symbol_has_it_in_the_symbols_space() {
    use craft_geom::Point;
    use vectorcraft_color::Paint;
    let dots = "%AI3_BeginPattern: (Dots)\n(Dots) 0 0 4 4\n%_0 0 0 1 k\n%_1 1 m\n%_3 1 L\n%_3 3 L\n%_1 3 L\n%_f\nE\n%AI3_EndPattern\n";
    // The tile's lower left at (-8136.5, 8225.5) in art space and its top left 4 above it.
    let styles = "%AI9_BeginArtStyles\n/KnownStyle :\n(Anon 1) /Name ,\n/SimpleStyle :\n0 O\n\
        (Dots) 0 0 1 1 0 0 0 0 0 [1 0 0 1 -8136.5 8225.5] p\n0 1 0 0 0 Xy\n0 J 0 j 1 w 10 M []0 d\n0 XR\n0 1 Xd\n/Paint ;\n /Def ;\n%AI9_EndArtStyles\n";
    let black = "<< /99 /CAITextPaint /0 << /0 0 /1 [ 1.0 0.0 ] >> /5 (Anon 1) >>";
    let style = format!("/1 8.0 /53 {black} /57 true /54 {black} /63 1.0");
    let frame = |x: f64, y: f64| format!("<< /0 << /0 [ 0 0 ] /2 << /2 [ 1 0 0 1 {x} {y} ] >> >> >>");
    let stories = [story("Tag\\r", &[0], "/0 0", &style), story("Notes\\r", &[1], "/0 0", &style)];
    let doc = document_of(&[frame(5.0, 12.0), frame(8200.0, 8180.0)], &stories);
    let tag = symbol_square(-2.0, -2.0, 2.0, 2.0) + &text_object(0);
    let defs = format!("%AI5_Begin_NonPrinting\n{}%AI5_End_NonPrinting--\n", symbol_def("Tag", &tag, 5));
    let layers = layer("Back", true, &square(10, 10)) + &layer("Spare", false, &text_object(1));
    let art = native_with_text(&format!("{dots}{styles}{defs}{layers}"), &doc);
    let r = import(&eps(&page_square(10, 10), &art)).unwrap();
    assert_eq!(names(&r.document), ["Back", "Spare"], "{:?}", r.warnings);
    assert_eq!(symbol_names(&r.document), ["Tag"], "{:?}", r.warnings);
    // Where the tile's top left corner and the points one unit right of it and below it are, for the
    // fill and the stroke of each run.
    let tiles = |t: &vectorcraft_doc::TextObject| -> Vec<[Point; 3]> {
        let tile = |p: &Paint| match p {
            Paint::Pattern { pattern, xf } if pattern == "Dots" => {
                [Point::ZERO, Point::new(1.0, 0.0), Point::new(0.0, 1.0)].map(|at| t.xf * *xf * at)
            }
            other => panic!("not the pattern: {other:?}"),
        };
        t.runs.iter().flat_map(|r| [tile(&r.style.fill), tile(&r.style.stroke)]).collect()
    };
    // The tile isn't turned, mirrored or scaled.
    let near = |got: Vec<[Point; 3]>, corner: Point| {
        assert_eq!(got.len(), 2, "{got:?}");
        let want = [corner, corner + (1.0, 0.0), corner + (0.0, 1.0)];
        for (p, w) in got.iter().flat_map(|tile| tile.iter().zip(&want)) {
            assert!((*p - *w).hypot() < 1e-6, "{got:?} for {want:?}");
        }
    };
    let mut tags = vec![];
    symbol_texts(&r.document.symbols[0].art, &mut tags);
    assert_eq!(tags.iter().map(vectorcraft_doc::TextObject::plain_text).collect::<Vec<_>>(), ["Tag"]);
    // At the type's own place in the symbol.
    near(tiles(&tags[0]), Point::new(5.0, 12.0));
    let notes = text_of(&r.document.layers[1]);
    assert_eq!(notes.len(), 1, "{:?}", r.warnings);
    near(tiles(notes[0]), Point::new(-8136.5, 100.0 - 8229.5));
}

/// Whether the pattern of type's art style places is told at the type's size on the page: a matrix
/// too small to be inverted at the art's size keeps the pattern in a Large Canvas copy, which comes
/// in ten times as large, as a path's pattern fill does, and gives the color of the paint without it.
#[test]
fn a_tiny_pattern_of_type_places_at_the_size_of_the_page() {
    use vectorcraft_color::Paint;
    let dots = "%AI3_BeginPattern: (Dots)\n(Dots) 0 0 4 4\n%_0 0 0 1 k\n%_1 1 m\n%_3 1 L\n%_3 3 L\n%_1 3 L\n%_f\nE\n%AI3_EndPattern\n";
    let tiny = "(Dots) 0 0 1 1 0 0 0 0 0 [0.0000005 0 0 0.0000005 0 0] p";
    let styles = format!(
        "%AI9_BeginArtStyles\n/KnownStyle :\n(Anon 1) /Name ,\n/SimpleStyle :\n0 O\n{tiny}\n0 1 0 0 0 Xy\n0 J 0 j 1 w 10 M []0 d\n0 XR\n0 1 Xd\n/Paint ;\n /Def ;\n%AI9_EndArtStyles\n"
    );
    let style = "/1 8.0 /53 << /99 /CAITextPaint /0 << /0 0 /1 [ 1.0 0.0 ] >> /5 (Anon 1) >>";
    let frame = "<< /0 << /0 [ 0 0 ] /2 << /2 [ 1 0 0 1 8200 8180 ] >> >> >>".to_string();
    let doc = document_of(&[frame], &[story("Tag\\r", &[0], "/0 0", style)]);
    let layers = layer("Back", true, &square(10, 10)) + &layer("Spare", false, &text_object(0));
    let art = native_with_text(&format!("{dots}{styles}{layers}"), &doc);
    let fill = |art: &str| {
        let (d, notes) = crate::ai_alone(&private(art)).unwrap();
        let texts = text_of(&d.layers[1]);
        assert_eq!(texts.len(), 1, "{notes:?}");
        (texts[0].xf, texts[0].runs[0].style.fill.clone())
    };
    let (_, plain) = fill(&art);
    assert!(matches!(plain, Paint::Solid { .. }), "{plain:?}");
    let large = art.replacen("%AI5_NumLayers", "%AI24_LargeCanvasScale: 10\n%AI5_NumLayers", 1);
    let (xf, paint) = fill(&large);
    let Paint::Pattern { pattern, xf: placed } = paint else { panic!("not the pattern: {paint:?}") };
    assert_eq!(pattern, "Dots");
    let area = (xf * placed).determinant().abs();
    assert!((area / 25e-12 - 1.0).abs() < 1e-6, "{area}");
}

#[test]
fn type_set_in_a_spot_ink_takes_it_from_the_art_style_its_paint_names() {
    // GUARDS: type set in a spot ink or a global process colour came in as a process colour, so it
    // printed on the process plates (and white type on none): the text document keeps only the
    // colour's process values at its tint, and the ink's name and tint are in the art style that
    // key 5 of the paint names, a style of one paint (`/SimpleStyle`), its fill's for a stroke too.
    use vectorcraft_color::{Color, Paint};
    let simple = |name: &str, paint: &str| {
        format!(
            "/KnownStyle :\n({name}) /Name ,\n/SimpleStyle :\n0 O\n{paint}\n0 1 0 0 0 Xy\n0 J 0 j 1 w 10 M []0 d\n0 XR\n0 1 Xd\n/Paint ;\n /Def ;\n"
        )
    };
    let styles = [
        simple("Anon 1", "0 0 0 0 (White Ink) 0 x"),
        simple("Anon 2", "0 1 1 0 (Red Ink) 0.4 x"),
        simple("Anon 3", "0 0 0 0 1 1 1 (Chalk) 0 1 Xx"),
        simple("Anon 4", "0 0.5 1 0 (Brand Orange) 0 0 Xk"),
        // Styles that give no swatch colour: a process colour, a stroke's colour after the fill's.
        simple("Anon 5", "0 1 1 0 k"),
        simple("Anon 6", "0 0 0 0 (Stray Ink) 0 x\n0 0 0 1 K"),
    ]
    .concat();
    let styles = format!("%AI9_BeginArtStyles\n{styles}%AI9_EndArtStyles\n");
    let doc = text_document(&[("abcdefghijklmn\r", 0, (8200.0, 8180.0), (0.0, 0.0), 0.0)]);
    let one = "<< /0 << /0 << /0 () /5 0 /6 << /0 0 /1 14.0 /53 << /99 /CAITextPaint /0 << /0 2 /1 [ 1.0 0.0 1.0 0.0 0.0 ] >> >> >> >> >> /1 15 >>";
    assert!(doc.contains(one));
    // Each paint keeps the process values of its colour at its tint, as the files do.
    let cmyk = |v: &str, style: &str| format!("<< /99 /CAITextPaint /5 ({style}) /0 << /0 2 /1 [ 1.0 {v} ] >> >>");
    let rgb = |v: &str, style: &str| format!("<< /99 /CAITextPaint /5 ({style}) /0 << /0 1 /1 [ 1.0 {v} ] >> >>");
    let run = |own: &str| format!("<< /0 << /0 << /0 () /5 0 /6 << /0 0 /1 14.0 {own} >> >> >> /1 2 >>");
    let white = cmyk("0.0 0.0 0.0 0.0", "Anon 1");
    let runs = [
        run(&format!("/53 {white}")),
        run(&format!("/53 {}", cmyk("0.0 .6 .6 0.0", "Anon 2"))),
        run(&format!("/53 {}", rgb("1.0 1.0 1.0", "Anon 3"))),
        run(&format!("/53 {}", cmyk("0.0 .5 1.0 0.0", "Anon 4"))),
        run(&format!("/53 {} /57 true /54 {white} /63 2.0", cmyk("0.0 1.0 1.0 0.0", "Anon 5"))),
        run(&format!("/53 {}", cmyk("0.0 0.0 0.0 0.0", "Anon 6"))),
        // A style the file doesn't have, over "m", "n" and the story's end.
        run(&format!("/53 {}", cmyk("0.0 0.0 0.0 1.0", "Anon 7"))).replace("/1 2 >>", "/1 3 >>"),
    ];
    let doc = doc.replacen(one, &runs.join(" "), 1);
    // The art beside the type paints with one of the inks too: the type's is the same swatch.
    let spare = format!("0 1 1 0 (Red Ink) 0 x\n{}\n{}", square_path(30, 30), text_object(0));
    let art = native_with_text(&format!("{styles}{}{}", layer("Back", true, &square(10, 10)), layer("Spare", false, &spare)), &doc);
    let r = import(&eps(&page_square(10, 10), &art)).unwrap();
    let texts = text_of(&r.document.layers[1]);
    assert_eq!(texts.len(), 1, "{:?}", r.warnings);
    // Each character's fill and stroke: the swatch it is linked to at its tint, else "process".
    let paint = |p: &Paint| match p {
        Paint::Solid { swatch: Some(name), tint, .. } => format!("{name} at {:.0} %", tint * 100.0),
        Paint::Solid { swatch: None, .. } => "process".into(),
        Paint::None => "none".into(),
        other => format!("{other:?}"),
    };
    let chars: Vec<(char, String, String)> =
        texts[0].runs.iter().flat_map(|r| r.text.chars().map(|c| (c, paint(&r.style.fill), paint(&r.style.stroke))).collect::<Vec<_>>()).collect();
    let want = |c: char, fill: &str, stroke: &str| (c, fill.to_string(), stroke.to_string());
    let mut expected = vec![];
    expected.extend(['a', 'b'].map(|c| want(c, "White Ink at 100 %", "none")));
    expected.extend(['c', 'd'].map(|c| want(c, "Red Ink at 60 %", "none")));
    expected.extend(['e', 'f'].map(|c| want(c, "Chalk at 100 %", "none")));
    expected.extend(['g', 'h'].map(|c| want(c, "Brand Orange at 100 %", "none")));
    expected.extend(['i', 'j'].map(|c| want(c, "process", "White Ink at 100 %")));
    expected.extend("klmn".chars().map(|c| want(c, "process", "none")));
    assert_eq!(chars, expected);
    // The tinted ink draws as its tint, the colour the text document keeps for it.
    let red = texts[0].runs.iter().find(|r| r.text.starts_with('c')).and_then(|r| r.style.fill.color());
    assert_eq!(red, Some(Color::cmyk(0.0, 1.0, 1.0, 0.0).tinted(0.6)));
    // The inks are the document's spot swatches, each once, and the global colour a process one.
    let swatch = |name: &str| r.document.swatches_iter().filter(|s| s.name == name).map(|s| (s.spot, s.global)).collect::<Vec<_>>();
    for ink in ["White Ink", "Red Ink", "Chalk"] {
        assert_eq!(swatch(ink), [(true, true)], "{ink}");
    }
    assert_eq!(swatch("Brand Orange"), [(false, true)]);
    assert_eq!(r.document.swatch("White Ink").and_then(|s| s.paint.color()), Some(Color::cmyk(0.0, 0.0, 0.0, 0.0)));
    assert_eq!(r.document.swatch("Chalk").and_then(|s| s.paint.color()), Some(Color::rgb(1.0, 1.0, 1.0)));
}

#[test]
fn type_keeps_its_manual_kerning() {
    // GUARDS: the text document's manual kerning (key 8 of a story's text: runs of characters, each
    // with its value or none) wasn't read, so type the file kerns by hand came in spaced by the
    // font alone and drifted from the page from each kerned pair on. "Wave": "W" kerned by -140,
    // "av" automatic, "e" by 60.
    let doc = text_document(&[("Wave\r", 0, (8200.0, 8180.0), (0.0, 0.0), 0.0)]);
    let run = "<< /0 << /0 << /0 () /5 0 /6 << /0 0 /1 14.0 /53 << /99 /CAITextPaint /0 << /0 2 /1 [ 1.0 0.0 1.0 0.0 0.0 ] >> >> >> >> >> /1 5 >>";
    assert!(doc.contains(run));
    let kerns = "/8 << /0 [ << /0 << /0 -140 >> /1 1 >> << /0 << >> /1 2 >> << /0 << /0 60 >> /1 1 >> << /0 << >> /1 1 >> ] >>";
    let doc = doc.replacen(run, &format!("{run} ] >> {kerns}"), 1).replacen(&format!("{kerns} ] >> >>"), &format!("{kerns} >>"), 1);
    let art = native_with_text(&(layer("Back", true, &square(10, 10)) + &layer("Spare", false, &text_object(0))), &doc);
    let r = import(&eps(&page_square(10, 10), &art)).unwrap();
    let texts = text_of(&r.document.layers[1]);
    assert_eq!(texts.len(), 1, "{:?}", r.warnings);
    let runs: Vec<(String, Option<f64>)> = texts[0].runs.iter().map(|r| (r.text.clone(), r.style.kerning)).collect();
    assert_eq!(runs, [("W".to_string(), Some(-140.0)), ("av".to_string(), None), ("e".to_string(), Some(60.0))]);
}

#[test]
fn orientation_and_tate_chu_yoko_values_it_cant_use_are_ignored() {
    for bad in ["(2)", "2.5", "1e300", "-2", "1", "true", "[ 2 ]"] {
        let doc = vertical_text_document(&text_document(&[("x1\r", 0, (8200.0, 8180.0), (0.0, 0.0), 0.0)]), 0.0)
            .replace("/2 << /1 2 /2 [", &format!("/2 << /1 {bad} /2 ["))
            .replace("/1 14.0 /53", &format!("/1 14.0 /35 {bad} /53"));
        let art = native_with_text(&(layer("Back", true, &square(10, 10)) + &layer("Spare", false, &text_object(0))), &doc);
        let r = import(&eps(&page_square(10, 10), &art)).unwrap();
        let texts = text_of(&r.document.layers[1]);
        assert_eq!(texts.len(), 1, "{bad}: {:?}", r.warnings);
        assert!(!texts[0].vertical, "{bad}");
        assert!(texts[0].runs.iter().all(|r| !r.style.tate_chu_yoko), "{bad}");
        // Key 35 at 1 is Standard Vertical Roman Alignment; the other values leave it off.
        assert!(texts[0].runs.iter().all(|r| r.style.standard_vertical_roman == (bad == "1")), "{bad}");
    }
}

#[test]
fn threaded_frames_of_different_orientations_are_not_read() {
    // The story flows through two point frames, the second horizontal.
    let doc = vertical_text_document(&text_document(&[("xx\r", 0, (8200.0, 8180.0), (0.0, 0.0), 0.0)]), 0.0)
        .replacen(
            "/8 << /0 [ << /0 << /0 [ 0 0 ] /2 << /1 2 /2 [ 1 0 0 1 0 0 ] >> >> >> ]",
            "/8 << /0 [ << /0 << /0 [ 0 0 ] /2 << /1 2 /2 [ 1 0 0 1 0 0 ] >> >> >> << /0 << /0 [ 0 0 ] /2 << /2 [ 1 0 0 1 0 0 ] >> >> >> ]",
            1,
        )
        .replacen("/1 << /0 [ << /0 0 >> ]", "/1 << /0 [ << /0 0 >> << /0 1 >> ]", 1);
    let art = native_with_text(&(layer("Back", true, &square(10, 10)) + &layer("Spare", false, &text_object(0))), &doc);
    let r = import(&eps(&page_square(10, 10), &art)).unwrap();
    assert!(text_of(&r.document.layers[1]).is_empty(), "{:?}", r.warnings);
    assert!(r.warnings.iter().any(|w| w.contains("couldn't be read")), "{:?}", r.warnings);
}

#[test]
fn horizontal_type_stays_horizontal() {
    let doc = with_text(&text_document(&[("SS\r", 0, (8200.0, 8180.0), (0.0, 0.0), 0.0)]), "SS\r", "\\247\\247\r");
    let art = native_with_text(&(layer("Back", true, &square(10, 10)) + &layer("Spare", false, &text_object(0))), &doc);
    let r = import(&eps(&page_square(10, 10), &art)).unwrap();
    let texts = text_of(&r.document.layers[1]);
    assert_eq!(texts.len(), 1, "{:?}", r.warnings);
    assert!(!texts[0].vertical);
    assert_eq!(texts[0].plain_text(), "§§");
    let [.., e, f] = texts[0].xf.as_coeffs();
    assert!((e - 58.5).abs() < 1e-6 && (f - 38.5).abs() < 1e-6, "{:?}", texts[0].xf);
    let c = glyph_centres(texts[0]);
    assert!(c[1].x > c[0].x + 5.0 && (c[0].y - c[1].y).abs() < 0.5, "along a line: {c:?}");
}

#[test]
fn type_with_a_frame_it_cant_read_is_left_out_with_a_note() {
    // A story whose frame is of a kind this doesn't know isn't guessed at.
    let mut doc = text_document(&[("Area\r", 0, (8200.0, 8180.0), (0.0, 0.0), 0.0)]);
    doc = doc.replace("/2 << /2 [ 1 0 0 1 0 0 ] >>", "/2 << /0 9 /2 [ 1 0 0 1 0 0 ] >>");
    let art = native_with_text(&(layer("Back", true, &square(10, 10)) + &layer("Spare", false, &text_object(0))), &doc);
    let r = import(&eps(&page_square(10, 10), &art)).unwrap();
    assert!(text_of(&r.document.layers[1]).is_empty());
    assert!(r.warnings.iter().any(|w| w.contains("1 text objects whose type couldn't be read")), "{:?}", r.warnings);
    assert!(crate::is_loss(r.warnings.iter().find(|w| w.contains("couldn't be read")).unwrap()));
}

#[test]
fn shown_type_keeps_the_pages_and_type_off_the_page_comes_from_the_text_document() {
    // Story 0 is where the page draws "Hi there"; story 1 is off the page, so the page has nothing of it.
    let doc = text_document(&[("Hi there\r", 0, (8200.0, 8180.0), (0.0, 0.0), 0.0), ("Away\r", 0, (8300.0, 8180.0), (0.0, 0.0), 0.0)]);
    let art = native_with_text(&layer("Art", true, &(text_object(0) + &text_object(1))), &doc);
    let page = "0 0 0 1 setcmykcolor /Helvetica findfont 14 scalefont setfont 58.5 61.5 moveto (Hi there) show";
    let r = import(&eps(page, &art)).unwrap();
    assert_eq!(names(&r.document), ["Art"], "{:?}", r.warnings);
    let texts = text_of(&r.document.layers[0]);
    // The page's own object, and the other made from the file.
    let all: Vec<String> = {
        let mut v = vec![];
        r.document.walk(|n| {
            if let NodeKind::Text(t) = &n.kind {
                v.push(t.plain_text());
            }
        });
        v
    };
    assert_eq!(all.len(), 2, "{all:?} {:?}", r.warnings);
    assert!(all.contains(&"Hi there".to_string()) && all.contains(&"Away".to_string()), "{all:?}");
    assert_eq!(texts.len(), 2, "the page's type is in the layer as it is, not in a group");
    assert!(!r.warnings.iter().any(|w| w.contains("order the page paints")), "{:?}", r.warnings);
}

#[test]
fn a_text_document_with_named_keys_gives_type_off_the_page_too() {
    // Files saved for version 11 write the text document's keys by name. Story 1 is off the page:
    // only the text document has it, and story 0 stays in its own text object.
    let stories = [("Hi there\r", 0, (8200.0, 8180.0), (0.0, 0.0), 0.0), ("Away\r", 0, (8300.0, 8180.0), (0.0, 0.0), 0.0)];
    let art = native_with_text(&layer("Art", true, &(text_object(0) + &text_object(1))), &named_text_document(&stories));
    let page = "0 0 0 1 setcmykcolor /Helvetica findfont 14 scalefont setfont 58.5 61.5 moveto (Hi there) show";
    let r = import(&eps(page, &art)).unwrap();
    let texts = text_of(&r.document.layers[0]);
    assert_eq!(texts.iter().map(|t| t.plain_text()).collect::<Vec<_>>(), ["Hi there", "Away"], "{:?}", r.warnings);
    let x = |t: &vectorcraft_doc::TextObject| t.xf.as_coeffs()[4];
    assert!((x(texts[0]) - 58.5).abs() < 1e-6 && (x(texts[1]) - 158.5).abs() < 1e-6, "{:?} {:?}", texts[0].xf, texts[1].xf);
}

#[test]
fn a_named_text_document_keeps_fill_overprint_per_run() {
    let mut doc = named_text_document(&[("On\r", 0, (8200.0, 8180.0), (0.0, 0.0), 0.0), ("Off\r", 0, (8200.0, 8160.0), (0.0, 0.0), 0.0)]);
    doc = doc.replacen("/FontSize 14.0", "/FontSize 14.0 /FillOverPrint true", 1);
    doc = doc.replacen("/FontSize 14.0 /FillColor", "/FontSize 14.0 /FillOverPrint false /FillColor", 1);
    while ascii85(doc.as_bytes()).len() % 60 == 1 {
        doc.push('\n');
    }
    let spare = text_object(0) + &text_object(1);
    let art = native_with_text(&(layer("Back", true, &square(10, 10)) + &layer("Spare", false, &spare)), &doc);
    let r = import(&eps(&page_square(10, 10), &art)).unwrap();
    let texts = text_of(&r.document.layers[1]);
    let flags: Vec<_> = texts.iter().map(|t| (t.plain_text(), t.runs[0].style.overprint_fill)).collect();
    assert_eq!(flags, [("On".to_string(), true), ("Off".to_string(), false)]);
}

#[test]
fn a_text_document_with_named_keys_reads_as_the_same_one_with_numbers() {
    // Type on a hidden layer comes only from the text document: its styles, paints, frames and
    // layout read the same whichever way its keys are written.
    let stories = [("Hi there\r", 0, (8200.0, 8180.0), (0.0, 0.0), 0.0), ("Mid\r", 2, (8191.5, 8191.5), (0.0, 0.0), -10.0)];
    let spare = |doc: &str| {
        let art = native_with_text(&(layer("Back", true, &square(10, 10)) + &layer("Spare", false, &(text_object(0) + &text_object(1)))), doc);
        let r = import(&eps(&page_square(10, 10), &art)).unwrap();
        let texts: Vec<vectorcraft_doc::TextObject> = text_of(&r.document.layers[1]).into_iter().cloned().collect();
        (texts, r.warnings)
    };
    let (numbered, _) = spare(&text_document(&stories));
    let (named, warnings) = spare(&named_text_document(&stories));
    assert_eq!(numbered.len(), 2);
    assert_eq!(named, numbered, "{warnings:?}");
    assert_eq!(named[1].para.justify, vectorcraft_doc::Justify::Center);
    let magenta = vectorcraft_color::Paint::solid(vectorcraft_color::Color::cmyk(0.0, 1.0, 0.0, 0.0));
    assert_eq!(named[0].runs[0].style.fill, magenta);
}

#[test]
fn a_paragraph_keeps_its_justification_spacing() {
    // Keys 17, 18 and 19 of a paragraph's features are Justification…'s Word Spacing, Letter
    // Spacing and Glyph Scaling, each [min desired max] as a share; files saved for version 11
    // write them by name.
    let spacing = |doc: String| {
        let art = native_with_text(&layer("Art", true, &text_object(0)), &doc);
        let (d, notes) = crate::ai_alone(&private(&art)).unwrap();
        assert!(notes.is_empty(), "{notes:?}");
        let mut found = vec![];
        d.walk(|n| {
            if let NodeKind::Text(t) = &n.kind {
                let j = &t.para.justification;
                found.push((j.word_spacing, j.letter_spacing, j.glyph_scaling));
            }
        });
        found
    };
    let stories = [("Spaced\r", 0, (8200.0, 8180.0), (0.0, 0.0), 0.0)];
    let numbered =
        text_document(&stories).replacen("/5 << /0 0 >>", "/5 << /0 0 /17 [ 0.8 1.2 1.33 ] /18 [ -0.05 0.25 0.5 ] /19 [ 0.9 1.0 1.1 ] >>", 1);
    let named = named_text_document(&stories).replacen(
        "/Justification 0 >>",
        "/Justification 0 /WordSpacing [ 0.8 1.2 1.33 ] /LetterSpacing [ -0.05 0.25 0.5 ] /GlyphSpacing [ 0.9 1.0 1.1 ] >>",
        1,
    );
    let expected = [([80.0, 120.0, 133.0], [-5.0, 25.0, 50.0], [90.0, 100.0, 110.0])];
    assert_eq!(spacing(numbered), expected);
    assert_eq!(spacing(named), expected);
    // A list that isn't three numbers keeps the default, and the other keys still read.
    let long = format!("[ {} ]", vec!["1.2"; 10_000].join(" "));
    let odd = text_document(&stories).replacen("/5 << /0 0 >>", &format!("/5 << /0 0 /17 {long} /18 [ -0.05 0.25 0.5 ] /19 [ 0.9 /nil 1.1 ] >>"), 1);
    let d = vectorcraft_doc::JustificationOptions::default();
    assert_eq!(spacing(odd), [(d.word_spacing, [-5.0, 25.0, 50.0], d.glyph_scaling)]);
}

#[test]
fn a_text_document_with_named_keys_takes_a_runs_style_by_its_number() {
    // Files saved for version 11 name a run's paragraph and character styles by their numbers in the
    // document's style sets, and give point type a curve of four equal points. Styles 1 center the
    // paragraph and paint the type magenta; paragraph style 2 sets its direction right to left.
    let magenta = "<< /StreamTag /CAITextPaint /Color << /Type 2 /Values [ 1.0 0.0 1.0 0.0 0.0 ] >> >>";
    let story = |text: &str, para: u8, chars: u8, x: f64| {
        let n = text.chars().count();
        format!(
            "<< /Model << /Text ({text}) /ParagraphRun << /RunArray [ << /RunData << /ParagraphSheet {para} >> /Length {n} >> ] >> \
             /StyleRun << /RunArray [ << /RunData << /StyleSheet {chars} >> /Length {n} >> ] >> >> \
             /View << /Frames [ << /Resource 0 >> ] /Strikes [ << /StreamTag /PathSelectGroupCharacter /Children [ << /StreamTag /FrameStrike \
             /Transform << /Origin [ {x} 8180.0 ] >> /Children [ << /StreamTag /RowColStrike /Children [ << /StreamTag /RowColStrike /Children [ \
             << /StreamTag /LineStrike /Children [ << /StreamTag /Segment /Transform << /Origin [ 0.0 0.0 ] >> >> ] >> ] >> ] >> ] >> ] >> ] >> >>"
        )
    };
    let doc = format!(
        "/DocumentResources << /FontSet << /Resources [ << /Resource << /StreamTag /CoolTypeFont /Identifier << /Name (Helvetica) >> >> >> ] >> \
         /StyleSheetSet << /Resources [ << /Resource << /Name (Normal) /Features << /Font 0 /FontSize 14.0 >> >> >> \
         << /Resource << /Name (Magenta) /Parent 0 /Features << /FillColor {magenta} >> >> >> ] >> \
         /ParagraphSheetSet << /Resources [ << /Resource << /Name (Normal) /Features << /Justification 0 >> >> >> \
         << /Resource << /Name (Centered) /Parent 0 /Features << /Justification 2 >> >> >> \
         << /Resource << /Name (Leftward) /Parent 0 /Features << /ParagraphDirection 1 >> >> >> ] >> \
         /TextFrameSet << /Resources [ << /Resource << /Bezier << /Points [ 8191.5 8191.5 8191.5 8191.5 8191.5 8191.5 8191.5 8191.5 ] >> \
         /Data << /Type 0 /FrameMatrix [ 1 0 0 1 0 0 ] >> >> >> ] >> >>\n\
         /DocumentObjects << /TextObjects [ {} {} ] /OriginalNormalStyleFeatures << /FontSize 12.0 >> >>\n",
        story("Mid\r", 1, 1, 8200.0),
        story("Back\r", 2, 0, 8300.0)
    );
    let art = native_with_text(&(layer("Back", true, &square(10, 10)) + &layer("Spare", false, &(text_object(0) + &text_object(1)))), &doc);
    let r = import(&eps(&page_square(10, 10), &art)).unwrap();
    let texts = text_of(&r.document.layers[1]);
    assert_eq!(texts.iter().map(|t| t.plain_text()).collect::<Vec<_>>(), ["Mid", "Back"], "{:?}", r.warnings);
    assert_eq!(texts[0].para.justify, vectorcraft_doc::Justify::Center);
    let magenta = vectorcraft_color::Paint::solid(vectorcraft_color::Color::cmyk(0.0, 1.0, 0.0, 0.0));
    assert_eq!(texts[0].runs[0].style.fill, magenta);
    assert_eq!(texts[1].para.direction, Some(vectorcraft_doc::ParaDirection::RightToLeft));
    assert_eq!(texts[1].para.justify, vectorcraft_doc::Justify::Right);
    assert_ne!(texts[1].runs[0].style.fill, magenta);
}

#[test]
fn type_keeps_the_character_attributes_of_its_paragraph_styles() {
    // Paragraph style 1 sets a size, a font and a color, and 2, based on it, tracking. One character
    // run in the Normal style, with no attributes of its own, goes over a paragraph in each.
    let magenta = "/53 << /99 /CAITextPaint /0 << /0 2 /1 [ 1.0 0.0 1.0 0.0 0.0 ] >> >>";
    let sheets = format!(
        "/5 << /0 [ << /0 << /0 (Normal) /6 << /0 0 /1 14.0 >> >> >> ] >> \
         /6 << /0 [ << /0 << /0 (Normal) /5 << /2 3 >> >> >> \
         << /0 << /0 (Heading) /5 << /32 << /1 18.0 /0 0 {magenta} >> >> /6 0 >> >> \
         << /0 << /0 (Wide) /5 << /32 << /8 50 >> >> /6 1 >> >> ] >>"
    );
    let mut doc = text_document(&[("One\rTwo\r", 0, (8200.0, 8180.0), (0.0, 0.0), 0.0)])
        .replacen("/0 << /1 ", &format!("/0 << {sheets} /1 "), 1)
        .replacen("<< /0 << /0 << /0 () /5 << /0 0 >> /6 0 >> >> /1 8 >>", "<< /0 << /0 1 >> /1 4 >> << /0 << /0 2 >> /1 4 >>", 1)
        .replacen(&format!("/0 () /5 0 /6 << /0 0 /1 14.0 {magenta} >>"), "/0 () /5 0 /6 << >>", 1);
    assert_eq!(doc.matches(magenta).count(), 1, "only the paragraph style has the color: {doc}");
    // Keep ASCII85's end marker on one line.
    while ascii85(doc.as_bytes()).len() % 60 == 1 {
        doc.push('\n');
    }
    let art = native_with_text(&(layer("Back", true, &square(10, 10)) + &layer("Spare", false, &text_object(0))), &doc);
    let r = import(&eps(&page_square(10, 10), &art)).unwrap();
    let texts = text_of(&r.document.layers[1]);
    assert_eq!(texts.len(), 1, "{:?}", r.warnings);
    let t = texts[0];
    let runs: Vec<_> = t.runs.iter().map(|run| (run.text.trim_end(), run.style.size, run.style.tracking)).collect();
    assert_eq!(runs, [("One", 18.0, 0.0), ("Two", 18.0, 50.0)]);
    let red = vectorcraft_color::Paint::solid(vectorcraft_color::Color::cmyk(0.0, 1.0, 0.0, 0.0));
    // Each paragraph style gives type those attributes, so the type has no overrides of them.
    let styles = vectorcraft_doc::text::TypeStyles::of(&r.document);
    let look = |s: &vectorcraft_doc::CharStyle| (s.size, s.tracking, s.fill.clone(), s.font_family.clone(), s.font_style.clone());
    for ((i, run), name) in t.runs.iter().enumerate().zip(["Heading", "Wide"]) {
        assert_eq!(t.para_at(i).style_name.as_deref(), Some(name));
        assert_eq!((&run.style.style_name, &run.style.fill), (&None, &red), "{name}");
        assert_eq!(look(&run.style), look(&styles.base(Some(name))), "{name}");
    }
    let names: Vec<_> = r.document.para_styles.iter().map(|s| (s.name.as_str(), s.char_attrs.contains_key("tracking"), s.char_attrs.len())).collect();
    assert_eq!(names, [("[Normal Paragraph Style]", false, 0), ("Heading", false, 7), ("Wide", true, 8)]);
}

#[test]
fn a_text_object_written_as_comments_is_read_like_any_other() {
    let doc = text_document(&[("Hi\r", 0, (8200.0, 8180.0), (0.0, 0.0), 0.0)]);
    let commented: String = text_object(0).lines().map(|l| format!("%_{l}\n")).collect();
    let art = native_with_text(&(layer("Back", true, &square(10, 10)) + &layer("Spare", false, &commented)), &doc);
    let r = import(&eps(&page_square(10, 10), &art)).unwrap();
    let texts = text_of(&r.document.layers[1]);
    assert_eq!(texts.len(), 1, "{:?}", r.warnings);
    assert_eq!(texts[0].plain_text(), "Hi");
}

#[test]
fn an_area_type_object_with_its_own_nested_art_doesnt_swallow_the_art_after_it() {
    let area = "/AI11Text :\n0 /FreeUndo ,\n0 /FrameIndex ,\n3 /StoryIndex ,\n/Art :\n1 Ap\n0 0 m\n9 0 L\n9 9 L\nn\n; /ConfiningPath ,\n2 /TextAntialiasing ,\n;\n";
    let art = native(&layer("Art", true, &(square(10, 10) + "\n" + area + &square(30, 30))));
    let r = import(&eps(&(page_square(10, 10) + "\n" + &page_square(30, 30)), &art)).unwrap();
    let paths = r.document.layers[0].children().map_or(0, Vec::len);
    assert!(paths >= 2, "{paths} {:?}", r.warnings);
}

#[test]
fn a_line_the_page_draws_in_pieces_goes_to_its_text_object_whole() {
    // The page sets "Hi there" as "Hi" and " there" (as when kerning changes); the story is one line.
    let doc = text_document(&[("Hi there\r", 0, (8200.0, 8180.0), (0.0, 0.0), 0.0)]);
    let art = native_with_text(&layer("Art", true, &text_object(0)), &doc);
    let page = "0 0 0 1 setcmykcolor /Helvetica findfont 14 scalefont setfont 58.5 61.5 moveto (Hi) show 70 61.5 moveto (there) show";
    let r = import(&eps(page, &art)).unwrap();
    // One text, with the line's space between the pieces.
    let art = &r.document.layers[0];
    assert_eq!(kinds(art), ["text"], "{:?}", r.warnings);
    let texts: Vec<String> = text_of(art).iter().map(|t| t.plain_text()).collect();
    assert_eq!(texts, ["Hi there"]);
    // Its bounds are laid out afresh for the whole text, not those of the first piece.
    let NodeKind::Text(t) = &art.children().unwrap()[0].kind else { panic!("text") };
    assert!(t.cached_bounds.is_none() && t.cached_baselines.is_empty());
}

/// `doc` (from [`text_document`], whose stories all name the first frame) with its last story in
/// its own frame, the last, of a kind this doesn't read.
fn last_frame_unread(doc: &str) -> String {
    let frames = doc.matches("/2 << /2 [").count();
    let mut doc = doc.to_string();
    let at = doc.rfind("/1 << /0 [ << /0 0 >> ]").unwrap();
    doc.replace_range(at..at + 23, &format!("/1 << /0 [ << /0 {} >> ]", frames - 1));
    let at = doc.rfind("/2 << /2 [").unwrap() + "/2 << ".len();
    doc.insert_str(at, "/0 9 ");
    doc
}

/// The plain text of every text object in `d`, in order.
fn all_texts(d: &Document) -> Vec<String> {
    let mut all = vec![];
    d.walk(|n| {
        if let NodeKind::Text(t) = &n.kind {
            all.push(t.plain_text());
        }
    });
    all
}

/// Type of the page that no story places goes to the text object whose type the text document
/// can't make, not into made type; with no such text object and none of the page's type in a text
/// object, it is art the layers don't draw, which the comparison weighs.
#[test]
fn type_of_the_page_that_no_story_places_goes_to_a_text_object_that_cant_be_made() {
    let doc =
        last_frame_unread(&text_document(&[("Hi there\r", 0, (8200.0, 8180.0), (0.0, 0.0), 0.0), ("Note\r", 0, (8200.0, 8120.0), (0.0, 0.0), 0.0)]));
    let art = native_with_text(&layer("Art", true, &(text_object(0) + &text_object(1))), &doc);
    let page = "0 0 0 1 setcmykcolor /Helvetica findfont 14 scalefont setfont 58.5 61.5 moveto (Hi there) show 58.5 30 moveto (Extra) show";
    let r = import(&eps(page, &art)).unwrap();
    assert_eq!(names(&r.document), ["Art"], "{:?}", r.warnings);
    assert_eq!(all_texts(&r.document), ["Hi there", "Extra"], "{:?}", r.warnings);
    // Every text object's type made: the page's "Extra" is in none of them, so the file comes in as its page.
    let doc = text_document(&[("Hi there\r", 0, (8200.0, 8180.0), (0.0, 0.0), 0.0)]);
    let r = import(&eps(page, &native_with_text(&layer("Art", true, &text_object(0)), &doc))).unwrap();
    assert!(r.warnings.iter().any(|w| w.contains("layers weren't read")), "{:?}", r.warnings);
}

/// A story whose first frame's type is made and whose second frame's can't be: the page's type of
/// the first frame stays the made type's, and isn't the second frame's too.
#[test]
fn page_type_of_a_made_frame_isnt_given_to_the_storys_other_frame() {
    let mut doc = text_document(&[("Hi there\r", 0, (8200.0, 8180.0), (0.0, 0.0), 0.0), ("Spare\r", 0, (8200.0, 8160.0), (0.0, 0.0), 0.0)]);
    // Story 0 in frames 0 and 1, both point type: point type isn't threaded, so its second frame has none.
    let at = doc.find("/1 << /0 [ << /0 0 >> ]").unwrap();
    doc.replace_range(at..at + 23, "/1 << /0 [ << /0 0 >> << /0 1 >> ]");
    let art = native_with_text(&layer("Art", true, &(frame_object(0, 0) + &frame_object(0, 1))), &doc);
    let page = "0 0 0 1 setcmykcolor /Helvetica findfont 14 scalefont setfont 58.5 61.5 moveto (Hi there) show";
    let r = import(&eps(page, &art)).unwrap();
    assert_eq!(names(&r.document), ["Art"], "{:?}", r.warnings);
    assert_eq!(all_texts(&r.document), ["Hi there"], "{:?}", r.warnings);
}

/// Page type of no text object that lies where made type draws, with its words in any case, is that
/// type as the page draws it, and doesn't go to a text object whose type can't be made. Page type
/// with other words there, or beside made type, does.
#[test]
fn type_of_the_page_where_made_type_draws_with_its_words_is_that_type() {
    let doc =
        last_frame_unread(&text_document(&[("Hi there\r", 0, (8200.0, 8180.0), (0.0, 0.0), 0.0), ("Note\r", 0, (8200.0, 8120.0), (0.0, 0.0), 0.0)]));
    let art = native_with_text(&layer("Art", true, &(text_object(0) + &text_object(1))), &doc);
    let with = |drawn: &str, y: f64| {
        format!("0 0 0 1 setcmykcolor /Helvetica findfont 14 scalefont setfont 58.5 61.5 moveto (Hi there) show 58.5 {y} moveto ({drawn}) show")
    };
    // "THERE" over the line of "Hi there", a point below it.
    let r = import(&eps(&with("THERE", 60.5), &art)).unwrap();
    assert_eq!(names(&r.document), ["Art"], "{:?}", r.warnings);
    assert_eq!(all_texts(&r.document), ["Hi there"], "{:?}", r.warnings);
    assert!(r.warnings.iter().any(|w| w.starts_with("1 text objects")), "{:?}", r.warnings);
    // "Extra" there, or 11.5 below that line: the text object that can't be made takes it.
    for y in [60.5, 50.0] {
        let r = import(&eps(&with("Extra", y), &art)).unwrap();
        assert_eq!(all_texts(&r.document), ["Hi there", "Extra"], "{y}: {:?}", r.warnings);
    }
}

/// Page type of no text object that lies where made type is and has its letters, in any case, is that
/// type as the page draws it: the made type stays, and the page's is left out.
#[test]
fn type_of_the_page_with_the_letters_of_made_type_where_it_lies_is_that_type() {
    // The page draws the line 3 points below where the story starts it, so no line of the story
    // owns it.
    let doc = text_document(&[("Hi there\r", 0, (8200.0, 8180.0), (0.0, 0.0), 0.0)]);
    let art = native_with_text(&layer("Art", true, &text_object(0)), &doc);
    for drawn in ["Hi there", "HI THERE", "there"] {
        let page = format!("0 0 0 1 setcmykcolor /Helvetica findfont 14 scalefont setfont 58.5 58.5 moveto ({drawn}) show");
        let r = import(&eps(&page, &art)).unwrap();
        let mut all = vec![];
        r.document.walk(|n| {
            if let NodeKind::Text(t) = &n.kind {
                all.push((t.plain_text(), t.xf.as_coeffs()[5]));
            }
        });
        assert_eq!(all, [("Hi there".to_string(), 38.5)], "{drawn}: {:?}", r.warnings);
        assert!(!r.warnings.iter().any(|w| w.contains("doesn't draw") || w.contains("with another's")), "{drawn}: {:?}", r.warnings);
    }
}

/// A right-to-left paragraph's page type has its words in the order they show, not the order they
/// are typed (a dimension's label " 120.5 mm " is drawn "mm 120.5"): it is still that text
/// object's type as the page draws it, not a second copy of it with the nearest text object.
#[test]
fn type_of_the_page_with_the_words_of_made_type_in_another_order_is_that_type() {
    let doc = text_document(&[("Hi there\r", 0, (8200.0, 8180.0), (0.0, 0.0), 0.0)]);
    let art = native_with_text(&layer("Art", true, &text_object(0)), &doc);
    let page = "0 0 0 1 setcmykcolor /Helvetica findfont 14 scalefont setfont 58.5 58.5 moveto (there Hi) show";
    let r = import(&eps(page, &art)).unwrap();
    let mut all = vec![];
    r.document.walk(|n| {
        if let NodeKind::Text(t) = &n.kind {
            all.push(t.plain_text());
        }
    });
    assert_eq!(all, ["Hi there"], "{:?}", r.warnings);
    assert!(!r.warnings.iter().any(|w| w.contains("with another's")), "{:?}", r.warnings);
}

/// Page type of no text object that lies where the made type of two text objects is, with the
/// letters of one of them in each of its pieces, is the type of both as the page draws it.
#[test]
fn type_of_the_page_with_the_letters_of_two_made_types_where_it_lies_is_their_type() {
    // The two stories start 16.5 apart on one line, and the page draws both 3 points below it: its
    // two pieces are one object, which no line of either story owns.
    let doc = text_document(&[("Hi\r", 0, (8200.0, 8180.0), (0.0, 0.0), 0.0), ("there\r", 0, (8216.5, 8180.0), (0.0, 0.0), 0.0)]);
    let art = native_with_text(&layer("Art", true, &(text_object(0) + &text_object(1))), &doc);
    let page = "0 0 0 1 setcmykcolor /Helvetica findfont 14 scalefont setfont 58.5 58.5 moveto (Hi) show 75 58.5 moveto (there) show";
    let r = import(&eps(page, &art)).unwrap();
    let mut all = vec![];
    r.document.walk(|n| {
        if let NodeKind::Text(t) = &n.kind {
            all.push((t.plain_text(), t.xf.as_coeffs()[5]));
        }
    });
    assert_eq!(all, [("Hi".to_string(), 38.5), ("there".to_string(), 38.5)], "{:?}", r.warnings);
    assert!(!r.warnings.iter().any(|w| w.contains("doesn't draw") || w.contains("with another's")), "{:?}", r.warnings);
}

/// A box from (`x0`, `y0`) to (`x1`, `y1`) in the format's operators, filled yellow.
fn filled_box(x0: u32, y0: u32, x1: u32, y1: u32) -> String {
    format!("0 0 1 0 k\n{x0} {y0} m\n{x1} {y0} L\n{x1} {y1} L\n{x0} {y1} L\nf\n")
}

/// The type in a drawn look (`1 /FreeUndo`): a story of another text document.
const LOOK_TYPE: &str = "/AI11Text :\n1 /FreeUndo ,\n0 /FrameIndex ,\n0 /StoryIndex ,\n;\n";

/// The text of each text object in `n`, and whether it is in a group whose box is `around`.
fn texts_in(n: &Node, around: (f64, f64), out: &mut Vec<(String, bool)>) {
    for c in n.children().into_iter().flatten() {
        match &c.kind {
            NodeKind::Text(t) => {
                let inside = n.visual_bounds().is_some_and(|b| (b.x0 - around.0).abs() < 0.5 && (b.y0 - around.1).abs() < 7.0);
                out.push((t.plain_text(), inside));
            }
            _ => texts_in(c, around, out),
        }
    }
}

#[test]
fn a_copy_that_a_layers_look_draws_takes_the_pages_type_of_that_copy() {
    // GUARDS: type in a copy that a layer's or group's look draws had no text object, so the page's
    // type was dealt by painting order into other groups, and the copy had none.
    // The look: a group with a copy of a box and its type, 50 to the right of the box itself.
    let look = format!("0 Ae\nu\nu\n{LOOK_TYPE}{}U\nU\n", filled_box(60, 10, 90, 20));
    let original = format!("0 Ae\nu\n{}{}U\n", text_object(0), filled_box(10, 10, 40, 20));
    let art = native(&(layer("Art", true, &format!("{look}{original}")) + &layer("Words", true, &text_object(1))));
    let page = "0 0 1 0 setcmykcolor 60 10 moveto 90 10 lineto 90 20 lineto 60 20 lineto closepath fill \
        10 10 moveto 40 10 lineto 40 20 lineto 10 20 lineto closepath fill \
        0 0 0 1 setcmykcolor /Helvetica findfont 6 scalefont setfont 61 12 moveto (Copy) show 11 12 moveto (Box) show 10 80 moveto (Other) show";
    let r = import(&eps(page, &art)).unwrap();
    assert_eq!(names(&r.document), ["Art", "Words"], "{:?}", r.warnings);
    // Art y 10..20 is 80..90 down the page.
    let mut texts = vec![];
    texts_in(&r.document.layers[0], (60.0, 80.0), &mut texts);
    assert_eq!(texts, [("Copy".to_string(), true), ("Box".to_string(), false)], "{:?}", r.warnings);
    assert_eq!(text_of(&r.document.layers[1]).iter().map(|t| t.plain_text()).collect::<Vec<_>>(), ["Other"], "{:?}", r.warnings);
    assert!(!r.warnings.iter().any(|w| w.contains("order the page paints")), "{:?}", r.warnings);
}

/// A `.ai` whose page (its PDF part) has a yellow box from (10, 70) to (50, 90), and the type
/// `text` at (12, 84) when there is one.
fn pdf_box_with_type(text: Option<&str>) -> Document {
    let mut d = Document::new(100.0, 100.0);
    let layer_id = d.layers[0].id;
    let path = craft_geom::shapes::rectangle(craft_geom::Rect::new(10.0, 70.0, 50.0, 90.0));
    let paint = vectorcraft_color::Paint::solid(vectorcraft_color::Color::cmyk(0.0, 0.0, 1.0, 0.0));
    let item = vectorcraft_doc::AppearanceItem::Fill(vectorcraft_doc::FillLayer::new(paint));
    let square = Node::path(d.alloc_id(), path, vectorcraft_doc::Appearance { items: vec![item], ..Default::default() });
    d.insert(Some(layer_id), 0, square).unwrap();
    if let Some(text) = text {
        let style = vectorcraft_doc::CharStyle { size: 6.0, ..Default::default() };
        let text = vectorcraft_doc::TextObject::point(craft_geom::Point::new(12.0, 84.0), text, style);
        let id = d.alloc_id();
        d.insert(Some(layer_id), 1, Node::new(id, NodeKind::Text(Box::new(text)))).unwrap();
    }
    d
}

#[test]
fn a_copy_that_a_look_draws_in_an_ai_file_takes_the_type_of_its_pdf_part() {
    let look = format!("0 Ae\nu\nu\n{LOOK_TYPE}{}U\nU\n", filled_box(10, 10, 50, 30));
    let art = native(&layer("Art", true, &look));
    let (d, w, read) = crate::layered_ai(&private(&art), pdf_box_with_type(Some("Copy")), vec![], false, false, 1.0).unwrap();
    assert!(read, "{w:?}");
    let mut texts = vec![];
    texts_in(&d.layers[0], (10.0, 70.0), &mut texts);
    assert_eq!(texts, [("Copy".to_string(), true)], "{w:?}");
    assert!(!w.iter().any(|w| w.contains("left out") || w.contains("order the page paints")), "{w:?}");
    // With its type asked for as outlines, the copy has no type to hold, and the layers still come in.
    let (d, w, read) = crate::layered_ai(&private(&art), pdf_box_with_type(None), vec![], true, false, 1.0).unwrap();
    assert!(read, "{w:?}");
    assert!(all_texts(&d).is_empty(), "{w:?}");
}

#[test]
fn the_pages_type_beside_a_copys_art_goes_by_painting_order() {
    // The copy's box is that of its art: type beside it, not in it, goes to the other layer's text
    // object, by painting order.
    let look = format!("0 Ae\nu\nu\n{LOOK_TYPE}{}U\nU\n", filled_box(10, 10, 50, 30));
    let art = native(&(layer("Art", true, &look) + &layer("Words", true, "/AI11Text :\n0 /FreeUndo ,\n;\n")));
    let page = "0 0 1 0 setcmykcolor 10 10 moveto 50 10 lineto 50 30 lineto 10 30 lineto closepath fill \
        0 0 0 1 setcmykcolor /Helvetica findfont 6 scalefont setfont 70 15 moveto (Beside) show";
    let r = import(&eps(page, &art)).unwrap();
    assert_eq!(names(&r.document), ["Art", "Words"], "{:?}", r.warnings);
    assert!(text_of(&r.document.layers[0]).is_empty() && all_texts(&r.document) == ["Beside"], "{:?}", r.warnings);
    assert_eq!(text_of(&r.document.layers[1]).iter().map(|t| t.plain_text()).collect::<Vec<_>>(), ["Beside"], "{:?}", r.warnings);
}

#[test]
fn a_copy_in_the_place_of_made_type_with_its_words_takes_none_of_it() {
    // A copy that a layer's look draws where made type draws, and the page's type there once, with
    // the made type's words: that type is the made type as the page draws it, not the copy's.
    let doc = text_document(&[("Other\r", 0, (8201.5, 8231.5), (0.0, 0.0), 0.0)]);
    let look = format!("0 Ae\nu\nu\n{LOOK_TYPE}{}U\nU\n", filled_box(56, 4, 100, 30));
    let art = native_with_text(&(layer("Art", true, &look) + &layer("Words", true, &text_object(0))), &doc);
    let page = "0 0 1 0 setcmykcolor 56 4 moveto 100 4 lineto 100 30 lineto 56 30 lineto closepath fill \
        0 0 0 1 setcmykcolor /Helvetica findfont 14 scalefont setfont 60 10 moveto (Other) show";
    let r = import(&eps(page, &art)).unwrap();
    assert_eq!(names(&r.document), ["Art", "Words"], "{:?}", r.warnings);
    assert_eq!(all_texts(&r.document), ["Other"], "{:?}", r.warnings);
    assert_eq!(text_of(&r.document.layers[1]).iter().map(|t| t.plain_text()).collect::<Vec<_>>(), ["Other"], "{:?}", r.warnings);
    assert!(!r.warnings.iter().any(|w| w.contains("left out")), "{:?}", r.warnings);
}

#[test]
fn a_text_object_beside_a_copys_type_keeps_the_pages_type() {
    // A group with type that a look draws and a text object of its own whose story isn't read: the
    // page's type there goes to both by painting order, and to the text object when there is only
    // one.
    let group = format!("u\n{LOOK_TYPE}/AI11Text :\n0 /FreeUndo ,\n;\n{}U\n", filled_box(10, 10, 50, 30));
    let art = native(&layer("Art", true, &group));
    let page = "0 0 1 0 setcmykcolor 10 10 moveto 50 10 lineto 50 30 lineto 10 30 lineto closepath fill \
        0 0 0 1 setcmykcolor /Helvetica findfont 6 scalefont setfont 12 22 moveto (Copy) show 12 15 moveto (Own) show";
    let r = import(&eps(page, &art)).unwrap();
    assert_eq!(names(&r.document), ["Art"], "{:?}", r.warnings);
    let mut texts = vec![];
    texts_in(&r.document.layers[0], (10.0, 70.0), &mut texts);
    assert_eq!(texts, [("Copy".to_string(), true), ("Own".to_string(), true)], "{:?}", r.warnings);
    assert!(!r.warnings.iter().any(|w| w.contains("left out") || w.contains("order the page paints")), "{:?}", r.warnings);
    let page = page.replace("12 22 moveto (Copy) show ", "");
    let r = import(&eps(&page, &art)).unwrap();
    let group = &r.document.layers[0].children().unwrap()[0];
    assert_eq!(kinds(group), ["text", "path"], "{:?}", r.warnings);
    assert!(!r.warnings.iter().any(|w| w.contains("left out") || w.contains("order the page paints")), "{:?}", r.warnings);
}

#[test]
fn a_copy_takes_no_more_of_the_pages_type_than_it_has_text_objects() {
    // A copy with one text object, and a text object on another layer over it: the page's type there
    // goes one to each, by painting order.
    let look = format!("0 Ae\nu\nu\n{LOOK_TYPE}{}U\nU\n", filled_box(10, 10, 50, 30));
    let art = native(&(layer("Art", true, &look) + &layer("Words", true, "/AI11Text :\n0 /FreeUndo ,\n;\n")));
    let page = "0 0 1 0 setcmykcolor 10 10 moveto 50 10 lineto 50 30 lineto 10 30 lineto closepath fill \
        0 0 0 1 setcmykcolor /Helvetica findfont 6 scalefont setfont 12 22 moveto (Copy) show 12 15 moveto (Over) show";
    let r = import(&eps(page, &art)).unwrap();
    assert_eq!(names(&r.document), ["Art", "Words"], "{:?}", r.warnings);
    let mut texts = vec![];
    texts_in(&r.document.layers[0], (10.0, 70.0), &mut texts);
    assert_eq!(texts, [("Copy".to_string(), true)], "{:?}", r.warnings);
    assert_eq!(text_of(&r.document.layers[1]).iter().map(|t| t.plain_text()).collect::<Vec<_>>(), ["Over"], "{:?}", r.warnings);
    assert!(!r.warnings.iter().any(|w| w.contains("left out") || w.contains("order the page paints")), "{:?}", r.warnings);
    // With the other layer below, the page paints its type first.
    let art = native(&(layer("Words", true, "/AI11Text :\n0 /FreeUndo ,\n;\n") + &layer("Art", true, &look)));
    let page = page.replace("(Copy) show 12 15 moveto (Over)", "(Over) show 12 15 moveto (Copy)");
    let r = import(&eps(&page, &art)).unwrap();
    assert_eq!(names(&r.document), ["Words", "Art"], "{:?}", r.warnings);
    let mut texts = vec![];
    texts_in(&r.document.layers[1], (10.0, 70.0), &mut texts);
    assert_eq!(texts, [("Copy".to_string(), true)], "{:?}", r.warnings);
    assert_eq!(text_of(&r.document.layers[0]).iter().map(|t| t.plain_text()).collect::<Vec<_>>(), ["Over"], "{:?}", r.warnings);
    // With a layer below and one above, the copy's type is the middle one.
    let words = |name: &str| layer(name, true, "/AI11Text :\n0 /FreeUndo ,\n;\n");
    let art = native(&(words("Below") + &layer("Art", true, &look) + &words("Above")));
    let page = page.replace("12 15 moveto (Copy) show", "12 15 moveto (Copy) show 12 12 moveto (Top) show");
    let r = import(&eps(&page, &art)).unwrap();
    assert_eq!(names(&r.document), ["Below", "Art", "Above"], "{:?}", r.warnings);
    let mut texts = vec![];
    texts_in(&r.document.layers[1], (10.0, 70.0), &mut texts);
    assert_eq!(texts, [("Copy".to_string(), true)], "{:?}", r.warnings);
    let of = |l: usize| text_of(&r.document.layers[l]).iter().map(|t| t.plain_text()).collect::<Vec<_>>();
    assert_eq!((of(0), of(2)), (vec!["Over".to_string()], vec!["Top".to_string()]), "{:?}", r.warnings);
}

#[test]
fn a_copy_takes_all_its_lines_when_every_other_text_object_is_made() {
    // The page draws the copy's type as two text objects (two lines); the text object on the other
    // layer is made from the text document.
    let doc = text_document(&[("Other\r", 0, (8201.5, 8231.5), (0.0, 0.0), 0.0)]);
    let look = format!("0 Ae\nu\nu\n{LOOK_TYPE}{}U\nU\n", filled_box(10, 40, 50, 70));
    let art = native_with_text(&(layer("Art", true, &look) + &layer("Words", true, &text_object(0))), &doc);
    let page = "0 0 1 0 setcmykcolor 10 40 moveto 50 40 lineto 50 70 lineto 10 70 lineto closepath fill \
        0 0 0 1 setcmykcolor /Helvetica findfont 6 scalefont setfont 12 60 moveto (One) show 12 50 moveto (Two) show \
        /Helvetica findfont 14 scalefont setfont 60 10 moveto (Other) show";
    let r = import(&eps(page, &art)).unwrap();
    assert_eq!(names(&r.document), ["Art", "Words"], "{:?}", r.warnings);
    let mut texts = vec![];
    // Art y 40..70 is 30..60 down the page.
    texts_in(&r.document.layers[0], (10.0, 30.0), &mut texts);
    assert_eq!(texts, [("One".to_string(), true), ("Two".to_string(), true)], "{:?}", r.warnings);
    assert!(!r.warnings.iter().any(|w| w.contains("left out")), "{:?}", r.warnings);
    // The same with a text object elsewhere whose story isn't read, and its type on the page.
    let art = native(&(layer("Art", true, &look) + &layer("Words", true, "/AI11Text :\n0 /FreeUndo ,\n;\n")));
    let r = import(&eps(page, &art)).unwrap();
    let mut texts = vec![];
    texts_in(&r.document.layers[0], (10.0, 30.0), &mut texts);
    assert_eq!(texts, [("One".to_string(), true), ("Two".to_string(), true)], "{:?}", r.warnings);
    assert_eq!(text_of(&r.document.layers[1]).iter().map(|t| t.plain_text()).collect::<Vec<_>>(), ["Other"], "{:?}", r.warnings);
}

#[test]
fn copies_in_the_same_place_take_the_pages_type_by_painting_order() {
    let copy = format!("u\n{LOOK_TYPE}{}U\n", filled_box(10, 10, 50, 30));
    let art = native(&layer("Art", true, &format!("0 Ae\nu\n{copy}{copy}U\n")));
    let page = "0 0 1 0 setcmykcolor 10 10 moveto 50 10 lineto 50 30 lineto 10 30 lineto closepath fill \
        0 0 0 1 setcmykcolor /Helvetica findfont 6 scalefont setfont 12 22 moveto (One) show 12 15 moveto (Two) show";
    let r = import(&eps(page, &art)).unwrap();
    let look = &r.document.layers[0].children().unwrap()[0];
    let texts: Vec<Vec<String>> = look.children().unwrap().iter().map(|g| text_of(g).iter().map(|t| t.plain_text()).collect()).collect();
    assert_eq!(texts, [["One"], ["Two"]], "{:?}", r.warnings);
}

#[test]
fn overlapping_copies_that_a_look_draws_each_take_their_own_type() {
    // Two copies whose boxes overlap (10..50 and 30..60 across), and a third that draws only type,
    // in a group with a box of its own (10..90 across, 60..80 up).
    let a = format!("u\n{LOOK_TYPE}{}U\n", filled_box(10, 10, 50, 30));
    let b = format!("u\n{LOOK_TYPE}{}U\n", filled_box(30, 10, 60, 30));
    let only_type = format!("u\n{}u\n{LOOK_TYPE}U\nU\n", filled_box(10, 60, 90, 80));
    let art = native(&layer("Art", true, &format!("0 Ae\nu\n{a}{b}{only_type}U\n")));
    let page = "0 0 1 0 setcmykcolor 10 10 moveto 50 10 lineto 50 30 lineto 10 30 lineto closepath fill \
        30 10 moveto 60 10 lineto 60 30 lineto 30 30 lineto closepath fill \
        10 60 moveto 90 60 lineto 90 80 lineto 10 80 lineto closepath fill \
        0 0 0 1 setcmykcolor /Helvetica findfont 6 scalefont setfont 12 15 moveto (Aye) show 34 15 moveto (Bee) show 20 70 moveto (Sea) show";
    let r = import(&eps(page, &art)).unwrap();
    assert_eq!(names(&r.document), ["Art"], "{:?}", r.warnings);
    // Art x 10 and 30 at y 10..30 are 70..90 down the page; the third copy's type is alone in its
    // group, at x 20 and about 26 down.
    for (around, text) in [((10.0, 70.0), "Aye"), ((30.0, 70.0), "Bee"), ((20.0, 26.0), "Sea")] {
        let mut texts = vec![];
        texts_in(&r.document.layers[0], around, &mut texts);
        let inside: Vec<&str> = texts.iter().filter(|(_, i)| *i).map(|(t, _)| t.as_str()).collect();
        assert_eq!(inside, [text], "{texts:?} {:?}", r.warnings);
    }
    assert!(!r.warnings.iter().any(|w| w.contains("left out") || w.contains("order the page paints")), "{:?}", r.warnings);
}

#[test]
fn a_copy_over_made_type_takes_the_pages_type_with_other_words() {
    // Made type at (60, 10), and a copy that a layer's look draws over it, whose type has other words.
    let doc = text_document(&[("Other\r", 0, (8201.5, 8231.5), (0.0, 0.0), 0.0)]);
    let look = format!("0 Ae\nu\nu\n{LOOK_TYPE}{}U\nU\n", filled_box(56, 4, 100, 30));
    let art = native_with_text(&(layer("Art", true, &look) + &layer("Words", true, &text_object(0))), &doc);
    let page = "0 0 1 0 setcmykcolor 56 4 moveto 100 4 lineto 100 30 lineto 56 30 lineto closepath fill \
        0 0 0 1 setcmykcolor /Helvetica findfont 14 scalefont setfont 60 10 moveto (Other) show 60 12 moveto (Copy) show";
    let r = import(&eps(page, &art)).unwrap();
    assert_eq!(names(&r.document), ["Art", "Words"], "{:?}", r.warnings);
    let mut texts = vec![];
    // Art y 4..30 is 70..96 down the page.
    texts_in(&r.document.layers[0], (56.0, 70.0), &mut texts);
    assert_eq!(texts, [("Copy".to_string(), true)], "{:?}", r.warnings);
    assert_eq!(text_of(&r.document.layers[1]).iter().map(|t| t.plain_text()).collect::<Vec<_>>(), ["Other"], "{:?}", r.warnings);
    assert!(!r.warnings.iter().any(|w| w.contains("left out")), "{:?}", r.warnings);
}

#[test]
fn copies_that_a_groups_look_draws_take_the_pages_type_beside_made_type() {
    // A group whose style isn't read keeps its drawn look: the box and a copy of it 50 down and to
    // the left, each with its type. The group itself follows on `%_` lines. Type on another layer
    // is made from the text document.
    let doc = text_document(&[("Box\r", 0, (8200.0, 8180.0), (0.0, 0.0), 0.0), ("Other\r", 0, (8201.5, 8231.5), (0.0, 0.0), 0.0)]);
    let look = format!("0 Ae\nu\nu\n{LOOK_TYPE}{}U\nu\n{LOOK_TYPE}{}U\nU\n", filled_box(54, 56, 100, 80), filled_box(4, 6, 50, 30));
    let own: String = format!("u\n{}{}U\n", text_object(0), filled_box(54, 56, 100, 80)).lines().map(|l| format!("%_{l}\n")).collect();
    let art = native_with_text(&(layer("Art", true, &format!("{look}{own}1 (Shadow) XW\n")) + &layer("Words", true, &text_object(1))), &doc);
    let page = "0 0 1 0 setcmykcolor 54 56 moveto 100 56 lineto 100 80 lineto 54 80 lineto closepath fill \
        4 6 moveto 50 6 lineto 50 30 lineto 4 30 lineto closepath fill \
        0 0 0 1 setcmykcolor /Helvetica findfont 14 scalefont setfont 58.5 61.5 moveto (Box) show 8.5 11.5 moveto (Box) show 60 10 moveto (Other) show";
    let r = import(&eps(page, &art)).unwrap();
    assert_eq!(names(&r.document), ["Art", "Words"], "{:?}", r.warnings);
    // Art y 6..30 is 70..94 down the page; y 56..80 is 20..44.
    let mut texts = vec![];
    texts_in(&r.document.layers[0], (4.0, 70.0), &mut texts);
    assert_eq!(texts, [("Box".to_string(), false), ("Box".to_string(), true)], "{:?}", r.warnings);
    let mut texts = vec![];
    texts_in(&r.document.layers[0], (54.0, 20.0), &mut texts);
    assert_eq!(texts, [("Box".to_string(), true), ("Box".to_string(), false)], "{:?}", r.warnings);
    assert_eq!(text_of(&r.document.layers[1]).iter().map(|t| t.plain_text()).collect::<Vec<_>>(), ["Other"], "{:?}", r.warnings);
    assert!(!r.warnings.iter().any(|w| w.contains("left out") || w.contains("order the page paints")), "{:?}", r.warnings);
    // Without a page, the copies have no type to take, and their text objects aren't ones that
    // couldn't be read.
    let (d, notes) = crate::ai_alone(&private(&art)).unwrap();
    let mut texts = vec![];
    texts_in(&d.layers[0], (4.0, 70.0), &mut texts);
    assert!(texts.is_empty(), "{texts:?} {notes:?}");
    assert_eq!(text_of(&d.layers[1]).iter().map(|t| t.plain_text()).collect::<Vec<_>>(), ["Other"], "{notes:?}");
    assert!(!notes.iter().any(|n| n.contains("left out")), "{notes:?}");
}

/// The file's text document is trusted where the page has type where it lays type out, whatever
/// letters that type has: the type is the text document's, and the difference is noted as type.
/// The page's type with other words is left out, with a note that is a loss.
#[test]
fn page_type_where_made_type_is_trusts_the_text_document_whatever_its_letters() {
    let doc = text_document(&[("Hi there\r", 0, (8200.0, 8180.0), (0.0, 0.0), 0.0)]);
    let art = native_with_text(&layer("Art", true, &text_object(0)), &doc);
    let page = "0 0 0 1 setcmykcolor /Helvetica findfont 14 scalefont setfont 58.5 50 moveto (Extra) show";
    let r = import(&eps(page, &art)).unwrap();
    assert_eq!(all_texts(&r.document), ["Hi there"], "{:?}", r.warnings);
    assert!(r.warnings.iter().any(|w| w.starts_with("the type on the layers differs")), "{:?}", r.warnings);
    assert!(!r.warnings.iter().any(|w| w.contains("doesn't draw")), "{:?}", r.warnings);
    assert!(r.warnings.iter().any(|w| w.ends_with("so it is left out") && crate::is_loss(w)), "{:?}", r.warnings);
    // The page's type with the text document's words, in capitals: nothing is left out.
    let page = "0 0 0 1 setcmykcolor /Helvetica findfont 14 scalefont setfont 58.5 50 moveto (HI THERE) show";
    let r = import(&eps(page, &art)).unwrap();
    assert_eq!(all_texts(&r.document), ["Hi there"], "{:?}", r.warnings);
    assert!(!r.warnings.iter().any(|w| w.contains("left out")), "{:?}", r.warnings);
}

#[test]
fn type_the_page_draws_of_a_text_object_on_a_hidden_layer_stays_hidden() {
    // A file's page may draw what its layers have hidden since: story 1's type is on the page at
    // (58.5, 30), and its text object is on a layer that doesn't show.
    let doc = text_document(&[("Hi there\r", 0, (8200.0, 8180.0), (0.0, 0.0), 0.0), ("Extra\r", 0, (8200.0, 8211.5), (0.0, 0.0), 0.0)]);
    let art = native_with_text(&(layer("Art", true, &text_object(0)) + &layer("Spare", false, &text_object(1))), &doc);
    let page = "0 0 0 1 setcmykcolor /Helvetica findfont 14 scalefont setfont 58.5 61.5 moveto (Hi there) show 58.5 30 moveto (Extra) show";
    let r = import(&eps(page, &art)).unwrap();
    assert_eq!(names(&r.document), ["Art", "Spare"], "{:?}", r.warnings);
    let texts = |l: usize| text_of(&r.document.layers[l]).iter().map(|t| t.plain_text()).collect::<Vec<_>>();
    assert_eq!((texts(0), texts(1)), (vec!["Hi there".to_string()], vec!["Extra".to_string()]), "{:?}", r.warnings);
    assert!(!r.warnings.iter().any(|w| w.contains("with another's")), "{:?}", r.warnings);
}

/// The opacity and blend mode of a text object (an `Xy` before it, as a path has, or after it, as a
/// group has, or on the look of one with an appearance) are its type's, made from the text document
/// or taken from the page, and are applied once where the type comes with other art.
#[test]
fn type_keeps_the_opacity_and_blend_mode_of_its_text_object() {
    use vectorcraft_color::BlendMode;
    use vectorcraft_doc::Knockout;
    let states = |d: &Document| {
        let mut v = vec![];
        d.walk(|n| {
            if let NodeKind::Text(_) = &n.kind {
                v.push((n.opacity, n.blend));
            }
        });
        v
    };
    let doc = text_document(&[("Hi there\r", 0, (8200.0, 8180.0), (0.0, 0.0), 0.0)]);
    let look = "0 Ae\nu\n/AI11Text :\n1 /FreeUndo ,\n0 /FrameIndex ,\n0 /StoryIndex ,\n;\nU\n1 0.2 0 1 0 Xy\n0 0 Xd\n6 () XW\n";
    let own: String = text_object(0).lines().map(|l| format!("%_{l}\n")).collect();
    let page = "0 0 0 1 setcmykcolor /Helvetica findfont 14 scalefont setfont 58.5 61.5 moveto (Hi there) show";
    for body in [
        format!("1 0.2 0 0 0 Xy\n{}", text_object(0)),
        format!("{}1 0.2 0 0 0 Xy\n", text_object(0)),
        format!("{look}%_0 1 0 0 0 Xy\n{own}1 (Style) XW\n"),
    ] {
        let art = native_with_text(&layer("Art", true, &body), &doc);
        // Made from the text document.
        let (d, notes) = crate::ai_alone(&private(&art)).unwrap();
        assert_eq!(states(&d), [(0.2, BlendMode::Multiply)], "{body}{notes:?}");
        // From an EPS page, which draws it without transparency.
        let r = import(&eps(page, &art)).unwrap();
        assert_eq!(names(&r.document), ["Art"], "{body}{:?}", r.warnings);
        assert_eq!(states(&r.document), [(0.2, BlendMode::Multiply)], "{body}{:?}", r.warnings);
    }
    // A look with transparency that draws more than the type: the look and the type are in a group
    // that has the transparency once, whatever state the object is read in.
    let drawing = look.replace("U\n", &format!("{}\nU\n", square(10, 10)));
    for reset in ["%_0 1 0 0 0 Xy\n", ""] {
        let art = native_with_text(&layer("Art", true, &format!("{drawing}{reset}{own}1 (Style) XW\n")), &doc);
        let (d, notes) = crate::ai_alone(&private(&art)).unwrap();
        assert_eq!(kinds(&d.layers[0]), ["group[2]"], "{reset}{notes:?}");
        let group = &d.layers[0].children().unwrap()[0];
        assert_eq!((group.opacity, group.blend, group.knockout), (0.2, BlendMode::Multiply, Knockout::On), "{reset}");
        assert_eq!(kinds(group), ["group[1]", "text"], "{reset}");
        assert_eq!(group.children().unwrap()[0].knockout, Knockout::Neutral, "{reset}");
        assert!(group.children().unwrap().iter().all(|p| (p.opacity, p.blend) == (1.0, BlendMode::Normal)), "{reset}");
    }
    // Such a group isn't the look of a text object after it, so the groups don't nest.
    fn depth(n: &Node) -> usize {
        1 + n.children().map_or(0, |c| c.iter().map(|c| depth(c)).max().unwrap_or(0))
    }
    let art = native_with_text(&layer("Art", true, &(drawing.clone() + &format!("{own}1 (Style) XW\n").repeat(50))), &doc);
    let (d, notes) = crate::ai_alone(&private(&art)).unwrap();
    assert_eq!(depth(&d.layers[0]), 4, "{notes:?}");
    // A story in a frame of a kind this doesn't know: the type that shows is the page's. An EPS page has
    // no transparency, so its type takes its text object's.
    let doc = doc.replace("/2 << /2 [ 1 0 0 1 0 0 ] >>", "/2 << /0 9 /2 [ 1 0 0 1 0 0 ] >>");
    let art = native_with_text(&layer("Art", true, &format!("{}\n1 0.2 0 0 0 Xy\n{}", square(10, 10), text_object(0))), &doc);
    let r = import(&eps(&(page_square(10, 10) + "\n" + page), &art)).unwrap();
    assert_eq!(names(&r.document), ["Art"], "{:?}", r.warnings);
    assert_eq!(states(&r.document), [(0.2, BlendMode::Multiply)], "{:?}", r.warnings);
    // A PDF part's type at its text object's transparency has it once; transparency of its own that
    // the text object doesn't have (a fill's) stays.
    let pdf = |state: (f32, BlendMode)| {
        let mut pdf = pdf_part(10.0, 86.0);
        let style = vectorcraft_doc::CharStyle { size: 14.0, ..Default::default() };
        let text = vectorcraft_doc::TextObject::point(craft_geom::Point::new(58.5, 38.5), "Hi there", style);
        let mut text = Node::new(pdf.alloc_id(), NodeKind::Text(Box::new(text)));
        (text.opacity, text.blend) = state;
        let layer_id = pdf.layers[0].id;
        pdf.insert(Some(layer_id), 1, text).unwrap();
        pdf
    };
    let (d, w, read) = crate::layered_ai(&private(&art), pdf((0.2, BlendMode::Multiply)), vec![], false, false, 1.0).unwrap();
    assert!(read, "{w:?}");
    assert_eq!(states(&d), [(0.2, BlendMode::Multiply)], "{w:?}");
    let plain = native_with_text(&layer("Art", true, &format!("{}\n{}", square(10, 10), text_object(0))), &doc);
    let (d, w, read) = crate::layered_ai(&private(&plain), pdf((0.7, BlendMode::Normal)), vec![], false, false, 1.0).unwrap();
    assert!(read, "{w:?}");
    assert_eq!(states(&d), [(0.7, BlendMode::Normal)], "{w:?}");
    // The same type with a look that draws more than it, which the page draws with the look's
    // transparency: the group of the two has it once.
    let art = native_with_text(&layer("Art", true, &format!("{drawing}{own}1 (Style) XW\n")), &doc);
    let (d, w, read) = crate::layered_ai(&private(&art), pdf((0.2, BlendMode::Multiply)), vec![], false, false, 1.0).unwrap();
    assert!(read, "{w:?}");
    assert_eq!(kinds(&d.layers[0]), ["group[2]"], "{w:?}");
    let group = &d.layers[0].children().unwrap()[0];
    assert_eq!((group.opacity, group.blend), (0.2, BlendMode::Multiply));
    assert_eq!(states(&d), [(1.0, BlendMode::Normal)], "{w:?}");
    // Page type that is a text and the path of its stroke: a group of the two takes the transparency.
    let page = format!(
        "{}\n/Helvetica findfont 12 scalefont setfont 10 50 moveto (Hi) show\n10 50 moveto (Hi) false charpath 2 setlinewidth stroke",
        page_square(10, 10)
    );
    let words = layer("Words", true, "1 0.2 0 0 0 Xy\n/AI11Text :\n0 /FreeUndo ,\n;\n");
    let r = import(&eps(&page, &native(&(layer("Art", true, &square(10, 10)) + &words)))).unwrap();
    let words = &r.document.layers[1];
    assert_eq!(kinds(words), ["group[2]"], "{:?}", r.warnings);
    let group = &words.children().unwrap()[0];
    assert_eq!((group.opacity, group.blend), (0.2, BlendMode::Multiply));
    assert_eq!(kinds(group), ["text", "path"]);
    assert!(group.children().unwrap().iter().all(|p| (p.opacity, p.blend) == (1.0, BlendMode::Normal)));
}

/// The knockout shape flag of a text object's `Xy` is its type's, made from the text document or
/// taken from the page, and is on the group of the two where the type comes with other art.
#[test]
fn type_keeps_the_knockout_shape_of_its_text_object() {
    let shapes = |d: &Document| {
        let mut v = vec![];
        d.walk(|n| {
            if let NodeKind::Text(_) = &n.kind {
                v.push(n.knockout_shape);
            }
        });
        v
    };
    let doc = text_document(&[("Hi there\r", 0, (8200.0, 8180.0), (0.0, 0.0), 0.0)]);
    let page = "0 0 0 1 setcmykcolor /Helvetica findfont 14 scalefont setfont 58.5 61.5 moveto (Hi there) show";
    for body in [format!("1 0.2 0 0 1 Xy\n{}", text_object(0)), format!("{}1 0.2 0 0 1 Xy\n", text_object(0))] {
        let art = native_with_text(&layer("Art", true, &body), &doc);
        let (d, notes) = crate::ai_alone(&private(&art)).unwrap();
        assert_eq!(shapes(&d), [true], "{body}{notes:?}");
        let r = import(&eps(page, &art)).unwrap();
        assert_eq!(shapes(&r.document), [true], "{body}{:?}", r.warnings);
    }
    let art = native_with_text(&layer("Art", true, &format!("1 0.2 0 0 0 Xy\n{}", text_object(0))), &doc);
    assert_eq!(shapes(&crate::ai_alone(&private(&art)).unwrap().0), [false]);
    let page = format!(
        "{}\n/Helvetica findfont 12 scalefont setfont 10 50 moveto (Hi) show\n10 50 moveto (Hi) false charpath 2 setlinewidth stroke",
        page_square(10, 10)
    );
    let words = layer("Words", true, "0 1 0 0 1 Xy\n/AI11Text :\n0 /FreeUndo ,\n;\n");
    let r = import(&eps(&page, &native(&(layer("Art", true, &square(10, 10)) + &words)))).unwrap();
    let words = &r.document.layers[1];
    assert_eq!(kinds(words), ["group[2]"], "{:?}", r.warnings);
    assert!(words.children().unwrap()[0].knockout_shape);
}

#[test]
fn a_commented_copy_of_a_story_that_has_a_plain_text_object_is_not_another_object() {
    // The file writes some stories twice (plain, then as comments) and others only as comments.
    let doc = text_document(&[("One\r", 0, (8200.0, 8180.0), (0.0, 0.0), 0.0), ("Two\r", 0, (8300.0, 8180.0), (0.0, 0.0), 0.0)]);
    let commented = |story| -> String { text_object(story).lines().map(|l| format!("%_{l}\n")).collect() };
    let body = text_object(0) + &commented(0) + &commented(1);
    let art = native_with_text(&(layer("Back", true, &square(10, 10)) + &layer("Spare", false, &body)), &doc);
    let r = import(&eps(&page_square(10, 10), &art)).unwrap();
    let texts: Vec<String> = text_of(&r.document.layers[1]).iter().map(|t| t.plain_text()).collect();
    assert_eq!(texts, ["One", "Two"], "{:?}", r.warnings);
}

#[test]
fn a_shown_text_object_on_the_page_that_the_page_doesnt_draw_is_left_out() {
    // Story 1 is at (58.5, 61.5) on the 100 × 100 page, where the page paints no type: the file
    // keeps it but the app that wrote it doesn't draw it (type turned to outlines leaves one).
    let doc = text_document(&[("Hi there\r", 0, (8200.0, 8180.0), (0.0, 0.0), 0.0), ("Ghost\r", 0, (8200.0, 8200.0), (0.0, 0.0), 0.0)]);
    let art = native_with_text(&layer("Art", true, &(text_object(0) + &text_object(1))), &doc);
    let page = "0 0 0 1 setcmykcolor /Helvetica findfont 14 scalefont setfont 58.5 61.5 moveto (Hi there) show";
    let r = import(&eps(page, &art)).unwrap();
    let mut all = vec![];
    r.document.walk(|n| {
        if let NodeKind::Text(t) = &n.kind {
            all.push(t.plain_text());
        }
    });
    assert_eq!(all, ["Hi there"], "{:?}", r.warnings);
    assert!(r.warnings.iter().any(|w| w.contains("doesn't draw")), "{:?}", r.warnings);
}

/// A text object on a layer that shows and doesn't print, which the page doesn't draw, isn't taken
/// out: it comes in from the text document, on its layer.
#[test]
fn a_shown_text_object_on_a_layer_that_doesnt_print_stays_on_its_layer() {
    let doc = text_document(&[("Hi there\r", 0, (8200.0, 8180.0), (0.0, 0.0), 0.0)]);
    // The layer's options with its fourth flag, printing, off.
    let tips = layer("Tips", true, &text_object(0)).replace("1 1 1 1 0 0 1 0 79", "1 1 1 0 0 0 1 0 79");
    let art = native_with_text(&(layer("Art", true, &square(10, 10)) + &tips), &doc);
    let (d, w, read) = crate::layered_ai(&private(&art), pdf_part(10.0, 86.0), vec![], false, false, 1.0).unwrap();
    assert!(read, "{w:?}");
    assert_eq!(names(&d), ["Art", "Tips"], "{w:?}");
    let tips = &d.layers[1];
    assert!(tips.visible && matches!(tips.kind, NodeKind::Layer { printable: false, .. }));
    let texts: Vec<String> = text_of(tips).iter().map(|t| t.plain_text()).collect();
    assert_eq!(texts, ["Hi there"], "{w:?}");
    assert!(!w.iter().any(|w| w.contains("doesn't draw")), "{w:?}");
}

#[test]
fn pieces_of_two_lines_the_page_draws_alternately_go_each_to_its_own_text() {
    // "Hello" is drawn as "He" and "llo", with "abcd" ("ab", "cd") drawn between them.
    let doc = text_document(&[("Hello\r", 0, (8200.0, 8180.0), (0.0, 0.0), 0.0), ("abcd\r", 0, (8200.0, 8160.0), (0.0, 0.0), 0.0)]);
    let art = native_with_text(&layer("Art", true, &(text_object(0) + &text_object(1))), &doc);
    let page = "0 0 0 1 setcmykcolor /Helvetica findfont 14 scalefont setfont 58.5 61.5 moveto (He) show 58.5 81.5 moveto (ab) show \
                74.1 81.5 moveto (cd) show 76.4 61.5 moveto (llo) show";
    let r = import(&eps(page, &art)).unwrap();
    let mut all = vec![];
    r.document.walk(|n| {
        if let NodeKind::Text(t) = &n.kind {
            all.push(t.plain_text());
        }
    });
    all.sort();
    assert_eq!(all, ["Hello", "abcd"], "{:?}", r.warnings);
}

#[test]
fn a_run_longer_than_any_text_doesnt_overflow() {
    let doc = text_document(&[("Hi there\r", 0, (8200.0, 8180.0), (0.0, 0.0), 0.0)]).replace("/1 9 >>", "/1 1e30 >>");
    let art = native_with_text(&(layer("Back", true, &square(10, 10)) + &layer("Spare", false, &text_object(0))), &doc);
    let r = import(&eps(&page_square(10, 10), &art)).unwrap();
    assert_eq!(names(&r.document), ["Back", "Spare"], "{:?}", r.warnings);
}

#[test]
fn more_text_objects_than_are_matched_leave_the_page() {
    // Text objects whose type the text document can't make are matched with the page's type.
    let many = text_object(0).repeat(5001);
    let doc = last_frame_unread(&text_document(&[("Hi\r", 0, (8200.0, 8180.0), (0.0, 0.0), 0.0)]));
    let art = native_with_text(&(layer("Back", true, &square(10, 10)) + &layer("Spare", false, &many)), &doc);
    let r = import(&eps(&page_square(10, 10), &art)).unwrap();
    assert_eq!(names(&r.document), ["Back", "Spare", "Layer 1"], "{:?}", r.warnings);
    assert!(r.warnings.iter().any(|w| w.contains("too many text objects") && crate::is_loss(w)), "{:?}", r.warnings);
}

#[test]
fn a_dictionary_left_open_at_the_end_of_a_layer_is_a_damaged_file() {
    let open = "/AI11Text :\n0 /FreeUndo ,\n";
    let art = native(&(layer("A", true, &(square(10, 10) + open)) + &layer("B", true, &square(20, 20))));
    let r = import(&eps(&page_square(10, 10), &art)).unwrap();
    assert_eq!(names(&r.document), ["Layer 1"], "{:?}", r.warnings);
    assert!(r.warnings.iter().any(|w| crate::is_loss(w)), "{:?}", r.warnings);
}

#[test]
fn an_ai_file_without_its_pdf_part_reads_its_layers_and_makes_its_type() {
    // Point type from the text document, shown or not; a story it can't read is left out, with a
    // note that is a loss.
    let mut doc = text_document(&[("Hi there\r", 0, (8200.0, 8180.0), (0.0, 0.0), 0.0), ("Area\r", 0, (8200.0, 8160.0), (0.0, 0.0), 0.0)]);
    // Story 1 in frame 1, a frame of a kind this doesn't know.
    let at = doc.rfind("/1 << /0 [ << /0 0 >> ]").unwrap();
    doc.replace_range(at..at + 23, "/1 << /0 [ << /0 1 >> ]");
    let at = doc.rfind("/2 << /2 [ 1 0 0 1 0 0 ] >>").unwrap();
    doc.replace_range(at..at + 27, "/2 << /0 9 /2 [ 1 0 0 1 0 0 ] >>");
    let art = native_with_text(&(layer("Back", true, &square(10, 10)) + &layer("Words", true, &(text_object(0) + &text_object(1)))), &doc);
    let (d, notes) = crate::ai_alone(&private(&art)).unwrap();
    assert_eq!(names(&d), ["Back", "Words"], "{notes:?}");
    let texts: Vec<String> = text_of(&d.layers[1]).iter().map(|t| t.plain_text()).collect();
    assert_eq!(texts, ["Hi there"], "{notes:?}");
    let left = notes.iter().find(|n| n.contains("left out")).unwrap();
    assert!(left.starts_with("1 ") && crate::is_loss(left), "{notes:?}");
    assert!(!notes.iter().any(|n| n.contains("order the page paints")), "{notes:?}");
    assert!(crate::ai_alone(b"%AI24_ZStandard_Data nothing").is_err());
}

/// A `.ai`'s PDF part has a page for each artboard, in a row: the type on a later page goes to
/// its text object where the layers have that artboard, not by the first page's place.
#[test]
fn type_on_a_later_artboard_of_an_ai_file_goes_to_its_text_object() {
    // Two 100-point artboards, the second 50 below the first; the type is 50 down the second
    // (art space: (58.5, -100); the canvas centre 8191.5 is the template box's centre, (50, 50)).
    let boards = "%_/Document :\n%_/Dictionary :\n%_/Array :\n\
        %_/Dictionary :\n%_0 100 /RealPointRelToROrigin\n%_ (PositionPoint1) ,\n%_100 0 /RealPointRelToROrigin\n%_ (PositionPoint2) ,\n%_; ,\n\
        %_/Dictionary :\n%_0 -50 /RealPointRelToROrigin\n%_ (PositionPoint1) ,\n%_100 -150 /RealPointRelToROrigin\n%_ (PositionPoint2) ,\n%_; ,\n\
        %_; (ArtboardArray) ,\n%_; /NotRecorded ,\n%_;\n";
    let doc = text_document(&[("Hi there\r", 0, (8200.0, 8341.5), (0.0, 0.0), 0.0)]);
    let art = native_with_text(&(boards.to_string() + &layer("Art", true, &(square(10, 10) + &text_object(0)))), &doc);
    // The PDF part: the second page 20 points right of the first, the type 50 down it.
    let mut pdf = pdf_part(10.0, 86.0);
    let mut page = pdf.artboards[0].clone();
    (page.id, page.rect) = (2, craft_geom::Rect::new(120.0, 0.0, 220.0, 100.0));
    pdf.artboards.push(page);
    let style = vectorcraft_doc::CharStyle { size: 14.0, ..Default::default() };
    let text = vectorcraft_doc::TextObject::point(craft_geom::Point::new(178.5, 50.0), "Hi there", style);
    let (id, layer_id) = (pdf.alloc_id(), pdf.layers[0].id);
    pdf.insert(Some(layer_id), 1, Node::new(id, NodeKind::Text(Box::new(text)))).unwrap();
    let (d, w, read) = crate::layered_ai(&private(&art), pdf, vec![], false, false, 1.0).unwrap();
    assert!(read, "{w:?}");
    assert_eq!(d.artboards[1].rect, craft_geom::Rect::new(0.0, 150.0, 100.0, 250.0));
    let texts = text_of(&d.layers[0]);
    assert_eq!(texts.len(), 1, "{w:?}");
    let [.., e, f] = texts[0].xf.as_coeffs();
    assert!((e - 58.5).abs() < 1e-6 && (f - 200.0).abs() < 1e-6, "{:?}", texts[0].xf);
    assert!(!w.iter().any(|w| w.contains("with another's") || w.contains("doesn't draw")), "{w:?}");
}

#[test]
fn page_type_on_a_later_artboard_moves_its_pattern_tile() {
    // As above, with a frame this doesn't read, so the text object takes the page's type, which
    // has a pattern fill.
    let boards = "%_/Document :\n%_/Dictionary :\n%_/Array :\n\
        %_/Dictionary :\n%_0 100 /RealPointRelToROrigin\n%_ (PositionPoint1) ,\n%_100 0 /RealPointRelToROrigin\n%_ (PositionPoint2) ,\n%_; ,\n\
        %_/Dictionary :\n%_0 -50 /RealPointRelToROrigin\n%_ (PositionPoint1) ,\n%_100 -150 /RealPointRelToROrigin\n%_ (PositionPoint2) ,\n%_; ,\n\
        %_; (ArtboardArray) ,\n%_; /NotRecorded ,\n%_;\n";
    let doc = last_frame_unread(&text_document(&[("Hi there\r", 0, (8200.0, 8341.5), (0.0, 0.0), 0.0)]));
    let art = native_with_text(&(boards.to_string() + &layer("Art", true, &(square(10, 10) + &text_object(0)))), &doc);
    let mut pdf = pdf_part(10.0, 86.0);
    let mut page = pdf.artboards[0].clone();
    (page.id, page.rect) = (2, craft_geom::Rect::new(120.0, 0.0, 220.0, 100.0));
    pdf.artboards.push(page);
    let style = vectorcraft_doc::CharStyle { size: 14.0, ..Default::default() };
    let text = vectorcraft_doc::TextObject::point(craft_geom::Point::new(178.5, 50.0), "Hi there", style);
    let (id, layer_id) = (pdf.alloc_id(), pdf.layers[0].id);
    let mut node = Node::new(id, NodeKind::Text(Box::new(text)));
    let paint = vectorcraft_color::Paint::Pattern { pattern: "Dots".into(), xf: craft_geom::Affine::IDENTITY };
    node.appearance = vectorcraft_doc::Appearance {
        items: vec![vectorcraft_doc::AppearanceItem::Fill(vectorcraft_doc::FillLayer::new(paint))],
        ..Default::default()
    }
    .into();
    pdf.insert(Some(layer_id), 1, node).unwrap();
    let (d, w, read) = crate::layered_ai(&private(&art), pdf, vec![], false, false, 1.0).unwrap();
    assert!(read, "{w:?}");
    let texts: Vec<&Node> = d.layers[0].children().unwrap().iter().filter(|n| matches!(n.kind, NodeKind::Text(_))).map(|n| &**n).collect();
    assert_eq!(texts.len(), 1, "{w:?}");
    let Some(vectorcraft_color::Paint::Pattern { xf, .. }) = texts[0].appearance.fill().map(|f| &f.paint) else {
        panic!("the page's type keeps its pattern fill: {:?}", texts[0].appearance);
    };
    assert_eq!(*xf, craft_geom::Affine::translate(craft_geom::Vec2::new(-120.0, 150.0)));
}

/// A global process colour (`Xk`) or a pattern fill on a sublayer no longer sends a `.ai` to its
/// PDF part, which has only the top-level layers (#1025).
#[test]
fn a_global_colour_or_a_pattern_fill_keeps_the_sublayers_of_an_ai_file() {
    // The PDF part's yellow square, in a global yellow at full tint, on a sublayer; a hidden
    // sublayer with a pattern fill (the page doesn't have it).
    let yellow = "0 0 1 0 (Yellow global) 0 0 Xk\n10 10 m\n14 10 L\n14 14 L\n10 14 L\nf";
    let dots = "%AI3_BeginPattern: (Dots)\n(Dots) 0 0 4 4\n%_0 0 0 1 k\n%_1 1 m\n%_3 1 L\n%_3 3 L\n%_1 3 L\n%_f\nE\n%AI3_EndPattern\n";
    let patterned = "(Dots) 0 0 1 1 0 0 0 0 0 [1 0 0 1 0 0] p\n50 50 m\n70 50 L\n70 70 L\n50 70 L\nf";
    let ground = layer("Ground", true, &(layer("Lawn", true, yellow) + &layer("Paving", false, patterned)));
    let art = native(&format!("{dots}{ground}"));
    let (d, warnings, _) = crate::layered_ai(&private(&art), pdf_part(10.0, 86.0), vec![], false, false, 1.0).unwrap();
    assert_eq!(names(&d), ["Ground"], "{warnings:?}");
    let subs: Vec<_> = d.layers[0].children().unwrap().iter().map(|l| (l.name.clone().unwrap_or_default(), kinds(l))).collect();
    assert_eq!(subs, [("Lawn".to_string(), vec!["path"]), ("Paving".to_string(), vec!["path"])]);
    assert!(warnings.is_empty(), "{warnings:?}");
    assert!(d.swatch("Yellow global").is_some_and(|s| s.global && !s.spot));
    assert!(d.pattern("Dots").is_some() && d.swatch("Dots").is_some());
    // Without a PDF part, the pattern fill shows.
    let shown = native(&format!("{dots}{}", layer("Ground", true, &layer("Lawn", true, patterned))));
    let (d, notes) = crate::ai_alone(&private(&shown)).unwrap();
    let lawn = &d.layers[0].children().unwrap()[0];
    assert_eq!((lawn.name.as_deref(), kinds(lawn)), (Some("Lawn"), vec!["path"]), "{notes:?}");
    let fill = lawn.children().unwrap()[0].appearance.fill().map(|f| f.paint.clone());
    assert!(matches!(&fill, Some(vectorcraft_color::Paint::Pattern { pattern, .. }) if pattern == "Dots"), "{fill:?}");
}

/// A `.ai` whose PDF part is older than its editing copy draws less than its layers: trusted, the
/// layers are used anyway, and the difference is noted.
#[test]
fn a_trusted_editing_copy_is_used_where_it_draws_differently_from_the_pdf_part() {
    let extra = "0 0 1 0 k\n50 50 m\n70 50 L\n70 70 L\n50 70 L\nf";
    let art = native(&layer("Back", true, &(square(10, 10) + "\n" + extra)));
    let (d, w, _) = crate::layered_ai(&private(&art), pdf_part(10.0, 86.0), vec![], false, false, 1.0).unwrap();
    assert_ne!(names(&d), ["Back"], "untrusted, the PDF part is used: {w:?}");
    let (d, w, _) = crate::layered_ai(&private(&art), pdf_part(10.0, 86.0), vec![], false, true, 1.0).unwrap();
    assert_eq!(names(&d), ["Back"], "{w:?}");
    assert_eq!(d.layers[0].children().unwrap().len(), 2);
    assert!(w.iter().any(|w| w.contains("differs from the page's") && w.contains("all the same")), "{w:?}");
}

#[test]
fn an_object_the_page_doesnt_draw_makes_the_file_come_in_as_its_page() {
    // A 20-point square that the page doesn't draw: 4% of the page, and an object all the same.
    let extra = "0 0 1 0 k\n50 50 m\n70 50 L\n70 70 L\n50 70 L\nf";
    let art = native(&layer("Back", true, &(square(10, 10) + "\n" + extra)));
    let r = import(&eps(&page_square(10, 10), &art)).unwrap();
    assert_eq!(names(&r.document), ["Back", "Layer 1"], "{:?}", r.warnings);
    assert!(r.warnings.iter().any(|w| w.contains("layers weren't read") && w.contains("differs from the page's")), "{:?}", r.warnings);
}

/// An RGB file saved with its page in CMYK opens from its layers, in RGB, when they draw as the page
/// with their transparency blended in inks: a green screened over a gray of black ink leaves no ink
/// there. A note says that the document draws in screen colors. A page with a color that neither way
/// of blending gives still takes the page's art.
#[test]
fn an_rgb_file_with_its_page_blended_in_cmyk_opens_from_its_layers() {
    let gray = "0 0 0 0.6 k\n0 0 m\n100 0 L\n100 100 L\n0 100 L\nf";
    let green = "2 1 0 0 0 Xy\n1 0 1 0 k\n20 20 m\n80 20 L\n80 80 L\n20 80 L\nf\n0 1 0 0 0 Xy";
    let art = native(&layer("Art", true, &format!("{gray}\n{green}"))).replace("%AI5_NumLayers", "%AI9_ColorModel: 1\n%AI5_NumLayers");
    let page = |middle: &str| format!("0 0 0 0.6 setcmykcolor 0 0 100 100 rectfill {middle} setcmykcolor 20 20 60 60 rectfill");
    let r = import(&eps(&page("0 0 0 0"), &art)).unwrap();
    assert_eq!(names(&r.document), ["Art"], "{:?}", r.warnings);
    assert_eq!(r.document.color_mode, vectorcraft_doc::ColorMode::Rgb);
    let blends: Vec<_> = r.document.layers[0].children().unwrap().iter().map(|n| n.blend).collect();
    assert_eq!(blends, [vectorcraft_color::BlendMode::Normal, vectorcraft_color::BlendMode::Screen]);
    let [note] = &r.warnings[..] else { panic!("{:?}", r.warnings) };
    assert!(note.starts_with("the file's own page is in CMYK, and the document opens in RGB") && !crate::is_loss(note), "{note}");
    let r = import(&eps(&page("0 1 0 0.5"), &art)).unwrap();
    assert!(r.warnings.iter().any(|w| crate::is_loss(w)), "{:?}", r.warnings);
}

/// The page sets "Hi there" in pieces, and the layers lay the line out again as one: the page and
/// the layers differ only where the type is.
fn page_in_pieces_and_layers(art: &str) -> Vec<u8> {
    let doc = text_document(&[("Hi there\r", 0, (8200.0, 8180.0), (0.0, 0.0), 0.0)]);
    let page = "0 0 0 1 setcmykcolor /Helvetica findfont 14 scalefont setfont 58.5 61.5 moveto (Hi) show 70 61.5 moveto (there) show";
    eps(page, &native_with_text(&layer("Art", true, &format!("{art}{}", text_object(0))), &doc))
}

#[test]
fn type_laid_out_again_is_noted_as_type_and_not_as_art_the_layers_dont_describe() {
    let r = import(&page_in_pieces_and_layers("")).unwrap();
    assert_eq!(names(&r.document), ["Art"], "{:?}", r.warnings);
    assert!(r.warnings.iter().any(|w| w.starts_with("the type on the layers differs from the file's own page")), "{:?}", r.warnings);
    assert!(!r.warnings.iter().any(|w| w.contains("brush strokes")), "{:?}", r.warnings);
}

#[test]
fn art_the_page_doesnt_draw_is_noted_with_its_own_share_and_not_the_types() {
    // A bar of 0.5 × 80 points that the page doesn't draw, too thin to be refused as an object: 0.4% of
    // the page, away from the type.
    let bar = "0 0 0 1 k\n20 10 m\n20.5 10 L\n20.5 90 L\n20 90 L\nf\n";
    let r = import(&page_in_pieces_and_layers(bar)).unwrap();
    assert_eq!(names(&r.document), ["Art"], "{:?}", r.warnings);
    let notes: Vec<&String> = r.warnings.iter().filter(|w| w.contains("differs from the file's own page")).collect();
    // The type, all laid out again from the text document, has a note of its own.
    assert_eq!(notes.len(), 2, "{:?}", r.warnings);
    assert!(notes[0].starts_with("the art on the layers differs from the file's own page in about 0.4% of it (brush strokes"), "{notes:?}");
    assert!(notes[1].starts_with("the type on the layers differs from the file's own page"), "{notes:?}");
}

/// An EPS whose page is its art's box `[x0 y0 x1 y1]` (not its artboard, 0 0 100 100), drawing
/// `page`, with the editing copy of `layers`.
fn eps_of_art(art_box: [u32; 4], page: &str, layers: &str) -> Vec<u8> {
    let [x0, y0, x1, y1] = art_box;
    let native = native(layers).replace(
        "%%BoundingBox: 0 0 100 100\n%%HiResBoundingBox: 0 0 100 100",
        &format!("%%BoundingBox: {x0} {y0} {x1} {y1}\n%%HiResBoundingBox: {x0} {y0} {x1} {y1}"),
    );
    String::from_utf8(eps(page, &native))
        .unwrap()
        .replacen("%%BoundingBox: 0 0 100 100", &format!("%%BoundingBox: {x0} {y0} {x1} {y1}"), 1)
        .into_bytes()
}

#[test]
fn art_the_layers_print_outside_an_eps_page_of_its_art_makes_it_come_in_as_its_page() {
    // The page is the box of the art it prints, round the square at (10, 10).
    let file = |far: &str| eps_of_art([10, 10, 14, 14], &page_square(10, 10), &(layer("Art", true, &square(10, 10)) + far));
    // A square the layers print far from it: the page would have it.
    let r = import(&file(&layer("Far", true, &square(80, 80)))).unwrap();
    assert_eq!(names(&r.document), ["Art", "Far", "Layer 1"], "{:?}", r.warnings);
    assert!(r.warnings.iter().any(|w| w.contains("layers weren't read")), "{:?}", r.warnings);
    // Hidden, or on a layer that doesn't print, the page doesn't have it.
    let r = import(&file(&layer("Far", false, &square(80, 80)))).unwrap();
    assert_eq!(names(&r.document), ["Art", "Far"], "{:?}", r.warnings);
    let not_printed = format!("%AI5_BeginLayer\n1 1 1 0 0 0 1 0 79 128 255 0 50 0 Lb\n(Notes) Ln\n{}\nLB\n%AI5_EndLayer--\n", square(80, 80));
    let r = import(&file(&not_printed)).unwrap();
    assert_eq!(names(&r.document), ["Art", "Notes"], "{:?}", r.warnings);
    assert!(r.warnings.is_empty(), "{:?}", r.warnings);
}

/// An EPS whose page is its art's box keeps that page when it comes in through its layers, as it
/// does as its page: not the editing data's artboard (#1102).
#[test]
fn an_eps_page_of_its_art_stays_its_page_through_the_layers() {
    let file = eps_of_art([10, 10, 14, 14], &page_square(10, 10), &(layer("Art", true, &square(10, 10)) + &layer("Far", false, &square(80, 80))));
    let r = import(&file).unwrap();
    assert_eq!(names(&r.document), ["Art", "Far"], "{:?}", r.warnings);
    let boards: Vec<_> = r.document.artboards.iter().map(|a| a.rect).collect();
    let art = r.document.layers[0].children().unwrap()[0].visual_bounds().unwrap();
    assert_eq!(boards.len(), 1);
    assert!((boards[0].width() - 4.0).abs() < 1e-6 && (boards[0].height() - 4.0).abs() < 1e-6, "{boards:?}");
    assert!(boards[0].inflate(1e-6, 1e-6).contains_rect(art), "{boards:?} round {art:?}");
    // Its private data is an EPS's editing copy, whatever the file is named.
    let named_ai = crate::import::import_ai(&file, true, false, crate::NameEncoding::default()).unwrap();
    assert_eq!(named_ai.document.artboards.iter().map(|a| a.rect).collect::<Vec<_>>(), boards, "{:?}", named_ai.warnings);
}

#[test]
fn an_eps_saved_as_its_artboard_keeps_the_art_outside_it() {
    // The page is the artboard (0 0 100 100): the art beyond it is the pasteboard's.
    let art = native(&(layer("Art", true, &square(10, 10)) + &layer("Scraps", true, &square(120, 10))));
    let r = import(&eps(&page_square(10, 10), &art)).unwrap();
    assert_eq!(names(&r.document), ["Art", "Scraps"], "{:?}", r.warnings);
    assert!(r.warnings.is_empty(), "{:?}", r.warnings);
}

#[test]
fn type_asked_for_as_outlines_leaves_a_file_whose_type_shows_as_its_pdf_part() {
    let doc = text_document(&[("Hi\r", 0, (8200.0, 8180.0), (0.0, 0.0), 0.0)]);
    // Type that shows: the PDF part's outlines are its type, which the text objects can't hold.
    let shown = native_with_text(&layer("Art", true, &(square(10, 10) + "\n" + &text_object(0))), &doc);
    let (d, w, _) = crate::layered_ai(&private(&shown), pdf_part(10.0, 86.0), vec![], true, false, 1.0).unwrap();
    assert_eq!(names(&d), ["Layer 1"], "{w:?}");
    assert!(w.iter().any(|w| w.contains("layers weren't read") && w.contains("outlines")), "{w:?}");
    // Type only on a hidden layer: the layers come in.
    let hidden = native_with_text(&(layer("Art", true, &square(10, 10)) + &layer("Notes", false, &text_object(0))), &doc);
    let (d, w, _) = crate::layered_ai(&private(&hidden), pdf_part(10.0, 86.0), vec![], true, false, 1.0).unwrap();
    assert_eq!(names(&d), ["Art", "Notes"], "{w:?}");
}

/// A point of the art (y up) on the canvas of a file whose template box is centred at (50, 50).
fn canvas(x: f64, y: f64) -> (f64, f64) {
    (x + 8141.5, 8241.5 - y)
}

/// The segments (four points each) of the rectangle `x0 y0 x1 y1` of the art, on the canvas.
fn canvas_rect(x0: f64, y0: f64, x1: f64, y1: f64) -> String {
    let corners = [canvas(x0, y1), canvas(x0, y0), canvas(x1, y0), canvas(x1, y1), canvas(x0, y1)];
    corners
        .windows(2)
        .map(|w| format!("{} {} {} {} {} {} {} {}", w[0].0, w[0].1, w[0].0, w[0].1, w[1].0, w[1].1, w[1].0, w[1].1))
        .collect::<Vec<_>>()
        .join(" ")
}

/// A story of `text` in `frames`, one paragraph (`para`: its keys) and one style (`style`).
fn story(text: &str, frames: &[usize], para: &str, style: &str) -> String {
    let n = text.chars().count();
    let frames: String = frames.iter().map(|f| format!("<< /0 {f} >> ")).collect();
    format!(
        "<< /0 << /0 ({text}) /5 << /0 [ << /0 << /0 << /0 () /5 << {para} >> /6 0 >> >> /1 {n} >> ] >> \
         /6 << /0 [ << /0 << /0 << /0 () /5 0 /6 << {style} >> >> >> /1 {n} >> ] >> >> /1 << /0 [ {frames}] >> >>"
    )
}

/// A text document of `frames` and `stories` (written by [`story`]).
fn document_of(frames: &[String], stories: &[String]) -> String {
    format!(
        "/0 << /1 << /0 [ << /0 << /0 << /0 (Helvetica) >> >> >> ] >> /8 << /0 [ {} ] >> >>\n/1 << /1 [ {} ] /2 << /1 12.0 >> >>\n",
        frames.join(" "),
        stories.join(" ")
    )
}

/// A text object of frame `frame` of story `story`.
pub(super) fn frame_object(story: u32, frame: u32) -> String {
    format!("/AI11Text :\n0 /FreeUndo ,\n{frame} /FrameIndex ,\n{story} /StoryIndex ,\n;\n")
}

/// A blend whose two key objects are the text objects `keys`, drawn as the objects `steps`.
pub(super) fn type_blend(keys: [String; 2], steps: [String; 2]) -> String {
    let key = |slot: &str, id: char| {
        let slot: String = slot.lines().map(|l| format!("%_{l}\n")).collect();
        format!("{slot}%_/ArtDictionary :\n%_({id}) /String (ShapeBlendPathID) ,\n%_(K) /String (ShapeBlendPathType) ,\n%_;\n")
    };
    let ids = ['A', 'B'].map(|id| [u32::from(id), 0, 0, 0, 0, 0]).concat();
    let words = [vec![u32::from_le_bytes(*b"DCBA"), 1, 0, 0, 0, 0, 0, 0, 0, 0, 2], ids].concat();
    let hex: String = words.iter().flat_map(|w| w.to_le_bytes()).map(|b| format!("{b:02X}")).collect();
    format!(
        "%_0 Ae\n%_u\n{}{}%_U\n%_9 () XW\nu\n{}\n{}\nU\n9 () XW\n0 Ae\n(Adobe Path Blends) 1 0 {} XP\n%{hex}\n",
        key(&keys[0], 'A'),
        key(&keys[1], 'B'),
        steps[0],
        steps[1],
        hex.len() / 2
    )
}

/// The editing copy of a 100 × 100 file whose one layer holds area type, the second frame of the
/// story "ONE", "TWO", and a blend ([`type_blend`]) with the story's first frame and "KEY" as its key
/// objects, drawn as squares at 20 20 and 40 20, or with `typed` as area type like the key objects.
pub(super) fn story_from_a_blends_key(typed: bool) -> String {
    let (first, second, key) = (area_frame(10.0, 60.0, 45.0, 80.0), area_frame(55.0, 60.0, 90.0, 80.0), area_frame(10.0, 30.0, 45.0, 50.0));
    let frames = [first.clone(), second, key.clone(), first, key];
    let of = |text: &str, frames: &[usize]| story(text, frames, "/0 0", "/0 0 /1 14.0");
    let stories = [of("ONE\\rTWO\\r", &[0, 1]), of("KEY\\r", &[2]), of("ONE\\r", &[3]), of("KEY\\r", &[4])];
    let steps = if typed { [frame_object(2, 0), frame_object(3, 0)] } else { [square(20, 20), square(40, 20)] };
    let mut doc = document_of(&frames, &stories).replacen("/0 (Helvetica)", "/0 (SourceSans3-Regular)", 1);
    while ascii85(doc.as_bytes()).len() % 60 == 1 {
        doc.push('\n');
    }
    native_with_text(&layer("Art", true, &(frame_object(0, 1) + &type_blend([frame_object(0, 0), frame_object(1, 0)], steps))), &doc)
}

/// Area type whose story starts in a key object of a blend, which goes when the blend keeps its drawn
/// steps, takes the page's type: the story can't flow into it from a frame that isn't there. The type
/// that the steps draw where the key was stays the steps'.
#[test]
fn a_story_that_flows_out_of_a_blends_key_keeps_the_pages_type() {
    let words = "0 0 0 1 setcmykcolor /SourceSans3-Regular findfont 14 scalefont setfont 55 66 moveto (TWO) show";
    let squares = format!("{} {} {words}", page_square(20, 20), page_square(40, 20));
    let typed = format!("{words} 10 66 moveto (ONE) show 10 36 moveto (KEY) show");
    for (typed, page, expected) in [(false, squares, vec!["TWO"]), (true, typed, vec!["TWO", "ONE", "KEY"])] {
        let r = import(&eps(&page, &story_from_a_blends_key(typed))).unwrap();
        assert_eq!(names(&r.document), ["Art"], "typed steps {typed}: {:?}", r.warnings);
        let mut texts = vec![];
        r.document.walk(|n| {
            if let NodeKind::Text(t) = &n.kind {
                texts.push(t.plain_text().trim().to_string());
            }
        });
        assert_eq!(texts, expected, "typed steps {typed}: {:?}", r.warnings);
        assert!(r.document.text_threads.is_empty(), "typed steps {typed}: {:?}", r.document.text_threads);
    }
}

#[test]
fn area_type_and_type_on_a_path_come_from_the_text_document() {
    let area = format!("<< /0 << /0 [ 0 0 ] /1 << /0 [ {} ] >> /2 << /0 1 /7 18 /8 18 >> >> >>", canvas_rect(10.0, 20.0, 60.0, 40.0));
    // An open path of two segments, the type from halfway along the first to the end.
    let (a, b, c) = (canvas(10.0, 70.0), canvas(30.0, 70.0), canvas(50.0, 70.0));
    let path = format!(
        "<< /0 << /0 [ 0 0 ] /1 << /0 [ {} {} {} {} {} {} {} {} {} {} {} {} {} {} {} {} ] >> /2 << /0 2 /6 [ 0.5 2.0 ] >> >> >>",
        a.0, a.1, a.0, a.1, b.0, b.1, b.0, b.1, b.0, b.1, b.0, b.1, c.0, c.1, c.0, c.1
    );
    let red = "/1 9.0 /8 50 /6 1.5 /53 << /99 /CAITextPaint /0 << /0 1 /1 [ 1.0 1.0 0.0 0.0 ] >> >>";
    let doc = document_of(
        &[area, path],
        &[story("Area type\\rSecond\\r", &[0], "/0 2 /1 4 /2 6 /4 3", red), story("On a path\\r", &[1], "/0 0", "/1 8.0")],
    );
    let art = native_with_text(&(layer("Back", true, &square(10, 10)) + &layer("Spare", false, &(text_object(0) + &text_object(1)))), &doc);
    let r = import(&eps(&page_square(10, 10), &art)).unwrap();
    let texts = text_of(&r.document.layers[1]);
    assert_eq!(texts.len(), 2, "{:?}", r.warnings);
    let (area, path) = (texts[0], texts[1]);
    assert_eq!(area.plain_text(), "Area type\nSecond");
    let vectorcraft_doc::TextKind::Area { frame } = &area.kind else { panic!("area type: {:?}", area.kind) };
    // Art y 20..40 is 60..80 down the 100 pt page.
    let b = frame.bounds().unwrap();
    assert!((b.x0 - 10.0).abs() < 1e-6 && (b.y0 - 60.0).abs() < 1e-6 && (b.x1 - 60.0).abs() < 1e-6 && (b.y1 - 80.0).abs() < 1e-6, "{b:?}");
    assert_eq!(area.para.justify, vectorcraft_doc::Justify::Center);
    assert_eq!((area.para.first_line_indent, area.para.left_indent, area.para.space_before), (4.0, 6.0, 3.0));
    let style = &area.runs[0].style;
    assert_eq!((style.size, style.tracking, style.h_scale), (9.0, 50.0, 150.0));
    assert_eq!(style.fill.color(), Some(vectorcraft_color::Color::rgb(1.0, 0.0, 0.0)));
    let vectorcraft_doc::TextKind::OnPath { path: p, start, end } = &path.kind else { panic!("type on a path: {:?}", path.kind) };
    assert!((start - 0.25).abs() < 1e-3 && end.is_none(), "{start} {end:?}");
    assert_eq!(p.bounds().unwrap().width(), 40.0);
    assert_eq!(path.runs[0].style.size, 8.0);
    assert!(!r.warnings.iter().any(|w| w.contains("couldn't be read")), "{:?}", r.warnings);
}

/// Type on a path keeps the effect, alignment and flip its frame keeps. The flip applies to the
/// object's own path, the one its art draws, once.
#[test]
fn type_on_a_path_keeps_its_type_on_a_path_options() {
    let (a, b, c) = (canvas(10.0, 70.0), canvas(30.0, 70.0), canvas(50.0, 70.0));
    let segments =
        format!("{} {} {} {} {} {} {} {} {} {} {} {} {} {} {} {}", a.0, a.1, a.0, a.1, b.0, b.1, b.0, b.1, b.0, b.1, b.0, b.1, c.0, c.1, c.0, c.1);
    let frame = |options: &str| format!("<< /0 << /0 [ 0 0 ] /1 << /0 [ {segments} ] >> /2 << /0 2 /6 [ 0.5 2.0 ] {options} >> >> >>");
    let frames = [frame("/11 << /0 true /1 1 /2 0 /4 -28 /18 -28.0 /6 false /22 0.025 >>"), frame("")];
    let stories = [story("Flipped\\r", &[0], "/0 0", "/1 8.0"), story("Plain\\r", &[1], "/0 0", "/1 8.0")];
    let doc = document_of(&frames, &stories);
    let objects = text_object(0) + &text_object(1);
    let art = native_with_text(&(layer("Back", true, &square(10, 10)) + &layer("Spare", false, &objects)), &doc);
    let r = import(&eps(&page_square(10, 10), &art)).unwrap();
    let texts = text_of(&r.document.layers[1]);
    assert_eq!(texts.len(), 2, "{:?}", r.warnings);
    let (flipped, plain) = (texts[0], texts[1]);
    assert_eq!((flipped.path_effect, flipped.path_align), (vectorcraft_doc::PathEffect::Skew, vectorcraft_doc::PathAlign::Ascender));
    assert_eq!((plain.path_effect, plain.path_align), (vectorcraft_doc::PathEffect::Rainbow, vectorcraft_doc::PathAlign::Baseline));
    let first_x = |t: &vectorcraft_doc::TextObject| {
        let vectorcraft_doc::TextKind::OnPath { path, .. } = &t.kind else { panic!("type on a path: {:?}", t.kind) };
        let Some(kurbo::PathEl::MoveTo(p)) = path.to_bezpath().elements().first().copied() else { panic!("a path") };
        p.x
    };
    assert_eq!(first_x(plain), 10.0);
    assert_eq!(first_x(flipped), 50.0);
    // The file's range, 0.25 to the end of the path, stays that stretch of it.
    let (from, to) = flipped.kind.path_span().unwrap();
    assert!(from.abs() < 1e-3 && (to - 0.75).abs() < 1e-3, "{from} {to}");
}

/// `text` in Source Sans 3 of an em `em` wide, shown with each letter placed as the font kerns it:
/// a page draws type with automatic kerning so, as `show` alone doesn't kern.
fn kerned_show(text: &str, em: f64) -> String {
    let style = vectorcraft_doc::CharStyle { font_family: "Source Sans 3".into(), size: em, ..Default::default() };
    let t = vectorcraft_doc::TextObject::point(craft_geom::Point::ZERO, text, style);
    let laid = vectorcraft_text::layout(vectorcraft_text::FontDb::global(), &t);
    let moves: Vec<String> = laid.glyphs.iter().map(|g| g.advance.to_string()).collect();
    format!("({text}) [{}] xshow", moves.join(" "))
}

/// Type on a path is matched with the page's type where its glyphs draw: they stand on the path, so
/// they lie above the box of a path that turns down after them, and the page's type there is
/// theirs. Nothing is noted as left out. (By the path's box, which holds the glyphs' feet only, the
/// page's type had no text object.)
#[test]
fn type_on_a_path_takes_the_pages_type_where_its_glyphs_draw() {
    // An open path of two segments, level from (10, 70) to (80, 70), then down to (90, 58): a box 12
    // points tall under the level stretch. "TOP" in 30 point Source Sans 3 (bundled, so the glyphs
    // don't hang on the fonts installed) stands on the level stretch from its start, its capitals
    // about 20 points tall, all above the box.
    let (a, b, c) = (canvas(10.0, 70.0), canvas(80.0, 70.0), canvas(90.0, 58.0));
    let path = format!(
        "<< /0 << /0 [ 0 0 ] /1 << /0 [ {} {} {} {} {} {} {} {} {} {} {} {} {} {} {} {} ] >> /2 << /0 2 /6 [ 0.0 2.0 ] >> >> >>",
        a.0, a.1, a.0, a.1, b.0, b.1, b.0, b.1, b.0, b.1, b.0, b.1, c.0, c.1, c.0, c.1
    );
    let doc = document_of(&[path], &[story("TOP\\r", &[0], "/0 0", "/0 0 /1 30.0")]).replacen("/0 (Helvetica)", "/0 (SourceSans3-Regular)", 1);
    let art = native_with_text(&layer("Art", true, &text_object(0)), &doc);
    // The page draws the word where the glyphs stand.
    let page = format!("0 0 0 1 setcmykcolor /SourceSans3-Regular findfont 30 scalefont setfont 10 70 moveto {}", kerned_show("TOP", 30.0));
    let r = import(&eps(&page, &art)).unwrap();
    assert_eq!(names(&r.document), ["Art"], "{:?}", r.warnings);
    let texts = text_of(&r.document.layers[0]);
    assert_eq!(texts.iter().map(|t| t.plain_text()).collect::<Vec<_>>(), ["TOP"], "{:?}", r.warnings);
    assert!(matches!(texts[0].kind, vectorcraft_doc::TextKind::OnPath { .. }), "{:?}", texts[0].kind);
    assert!(!r.warnings.iter().any(|w| crate::is_loss(w)), "{:?}", r.warnings);
}

/// The page paints the later frame's flowed text above its original path box. The visual check
/// retains the editable layer when the only difference is the stored thread's unflowed text.
#[test]
fn visible_threaded_path_glyphs_keep_the_native_layer() {
    let (a, b, c) = (canvas(10.0, 70.0), canvas(80.0, 70.0), canvas(90.0, 58.0));
    let path = format!(
        "<< /0 << /0 [ 0 0 ] /1 << /0 [ {} {} {} {} {} {} {} {} {} {} {} {} {} {} {} {} ] >> /2 << /0 2 /6 [ 0.0 2.0 ] >> >> >>",
        a.0, a.1, a.0, a.1, b.0, b.1, b.0, b.1, b.0, b.1, b.0, b.1, c.0, c.1, c.0, c.1
    );
    let frames = [area_frame(5.0, 5.0, 95.0, 33.0), path];
    let doc =
        document_of(&frames, &[story("ONE\\rTOP\\r", &[0, 1], "/0 0", "/0 0 /1 20.0")]).replacen("/0 (Helvetica)", "/0 (SourceSans3-Regular)", 1);
    let art = native_with_text(&layer("Art", true, &(frame_object(0, 0) + &frame_object(0, 1))), &doc);
    let page = "0 0 0 setrgbcolor /SourceSans3-Regular findfont 20 scalefont setfont 5 13 moveto (ONE) show 10 70 moveto (TOP) show";
    let r = import(&eps(page, &art)).unwrap();
    assert_eq!(names(&r.document), ["Art"], "{:?}", r.warnings);
    assert_eq!(r.document.text_threads.len(), 1, "{:?}", r.warnings);
    assert_eq!(threaded_frames_text(&r.document, 0), ["ONE\n", "TOP"]);
    assert!(matches!(text_of(&r.document.layers[0])[1].kind, vectorcraft_doc::TextKind::OnPath { .. }));
    assert!(!r.warnings.iter().any(|w| crate::is_loss(w)), "{:?}", r.warnings);

    // An unrelated rectangle the native layer lacks still makes the page artwork differ.
    let mismatched = format!("{page} 1 0 0 setrgbcolor 80 80 moveto 95 80 lineto 95 95 lineto 80 95 lineto closepath fill");
    let r = import(&eps(&mismatched, &art)).unwrap();
    assert!(r.warnings.iter().any(|w| w.contains("layers weren't read")), "{:?}", r.warnings);
}

/// A wrap object at the right of the preceding area frame does not change its word or the later path frame's glyphs.
#[test]
fn a_wrapped_area_keeps_the_visible_threaded_path_layer() {
    let (a, b, c) = (canvas(10.0, 70.0), canvas(80.0, 70.0), canvas(90.0, 58.0));
    let path = format!(
        "<< /0 << /0 [ 0 0 ] /1 << /0 [ {} {} {} {} {} {} {} {} {} {} {} {} {} {} {} {} ] >> /2 << /0 2 /6 [ 0.0 2.0 ] >> >> >>",
        a.0, a.1, a.0, a.1, b.0, b.1, b.0, b.1, b.0, b.1, b.0, b.1, c.0, c.1, c.0, c.1
    );
    let frames = [area_frame(5.0, 5.0, 95.0, 33.0), path];
    let doc =
        document_of(&frames, &[story("ONE\\rTOP\\r", &[0, 1], "/0 0", "/0 0 /1 20.0")]).replacen("/0 (Helvetica)", "/0 (SourceSans3-Regular)", 1);
    let wrap = wrap_bar(true).replace("40 ", "80 ").replace("60 ", "85 ");
    let art = native_with_text(&layer("Art", true, &(frame_object(0, 0) + &frame_object(0, 1) + &wrap)), &doc);
    let page = "0 0 0 setrgbcolor /SourceSans3-Regular findfont 20 scalefont setfont 5 13 moveto (ONE) show 10 70 moveto (TOP) show \
                0 0 1 0 setcmykcolor 80 0 moveto 80 100 lineto 85 100 lineto 85 0 lineto closepath fill";
    let r = import(&eps(page, &art)).unwrap();
    assert_eq!(names(&r.document), ["Art"], "{:?}", r.warnings);
    assert_eq!(r.document.text_threads.len(), 1, "{:?}", r.warnings);
    assert_eq!(threaded_frames_text(&r.document, 0), ["ONE\n", "TOP"]);
    let texts = text_of(&r.document.layers[0]);
    assert_eq!(texts[0].wrap.len(), 1);
    assert!(matches!(texts[1].kind, vectorcraft_doc::TextKind::OnPath { .. }));
    assert!(!r.warnings.iter().any(|w| crate::is_loss(w)), "{:?}", r.warnings);
}

/// Area type keeps the rows, columns, gutters and first baseline its frame keeps, and so does
/// each frame of a thread; a frame without them keeps the defaults.
#[test]
fn area_type_keeps_its_area_type_options() {
    let frame = |rect: (f64, f64, f64, f64), options: &str| {
        format!("<< /0 << /0 [ 0 0 ] /1 << /0 [ {} ] >> /2 << /0 1 {options} >> >> >>", canvas_rect(rect.0, rect.1, rect.2, rect.3))
    };
    let frames = [
        frame((10.0, 50.0, 90.0, 90.0), "/3 2 /4 3 /7 6 /8 4 /10 << /0 0 /1 9 >>"),
        frame((10.0, 10.0, 40.0, 40.0), "/4 2 /7 5 /8 5 /10 << /0 2 /1 0 >>"),
        frame((50.0, 10.0, 90.0, 40.0), ""),
    ];
    let doc = document_of(&frames, &[story("Area type in cells\\r", &[0, 1], "/0 0", "/1 6.0"), story("Plain\\r", &[2], "/0 0", "/1 6.0")]);
    let objects = frame_object(0, 0) + &frame_object(0, 1) + &text_object(1);
    let art = native_with_text(&(layer("Back", true, &square(10, 10)) + &layer("Spare", false, &objects)), &doc);
    let r = import(&eps(&page_square(10, 10), &art)).unwrap();
    let texts = text_of(&r.document.layers[1]);
    assert_eq!(texts.len(), 3, "{:?}", r.warnings);
    let a = &texts[0].area;
    assert_eq!((a.rows, a.columns, a.gutter, a.row_gutter), (2, 3, 4.0, Some(6.0)));
    assert_eq!((a.first_baseline, a.first_baseline_min), (vectorcraft_doc::FirstBaseline::Fixed, 9.0));
    let b = &texts[1].area;
    assert_eq!((b.rows, b.columns, b.gutter, b.row_gutter), (1, 2, 5.0, None));
    assert_eq!(b.first_baseline, vectorcraft_doc::FirstBaseline::CapHeight);
    assert_eq!(texts[2].area, vectorcraft_doc::AreaOptions::default());
}

/// Area type threaded through two frames takes the page's type in both: the story is made whole in
/// its first frame's text object, and the second frame, empty until the thread is added, shows the
/// rest of it, so the page's type there has its story's words. Nothing is noted as left out.
#[test]
fn threaded_area_type_takes_the_pages_type_in_its_later_frames() {
    // Two frames side by side, 20 points tall: one line of 14 point type each, so the story's second
    // paragraph flows into the second frame. Source Sans 3 is bundled, so the lines don't hang on
    // the fonts installed.
    let frame = |rect: (f64, f64, f64, f64)| {
        format!("<< /0 << /0 [ 0 0 ] /1 << /0 [ {} ] >> /2 << /0 1 >> >> >>", canvas_rect(rect.0, rect.1, rect.2, rect.3))
    };
    let frames = [frame((10.0, 60.0, 45.0, 80.0)), frame((55.0, 60.0, 90.0, 80.0))];
    let doc =
        document_of(&frames, &[story("ONE\\rTWO\\r", &[0, 1], "/0 0", "/0 0 /1 14.0")]).replacen("/0 (Helvetica)", "/0 (SourceSans3-Regular)", 1);
    let art = native_with_text(&layer("Art", true, &(frame_object(0, 0) + &frame_object(0, 1))), &doc);
    // The page draws each paragraph on the first line of its frame.
    let page = "0 0 0 1 setcmykcolor /SourceSans3-Regular findfont 14 scalefont setfont 10 66 moveto (ONE) show 55 66 moveto (TWO) show";
    let r = import(&eps(page, &art)).unwrap();
    assert_eq!(names(&r.document), ["Art"], "{:?}", r.warnings);
    assert_eq!(text_of(&r.document.layers[0]).len(), 2, "{:?}", r.warnings);
    assert_eq!(r.document.text_threads.len(), 1, "{:?}", r.warnings);
    // Each frame shows the paragraph the page draws in it once the story flows through the thread.
    let shown = threaded_frames_text(&r.document, 0);
    assert!(shown[0].contains("ONE") && !shown[0].contains("TWO"), "{shown:?}");
    assert!(shown[1].contains("TWO") && !shown[1].contains("ONE"), "{shown:?}");
    assert!(!r.warnings.iter().any(|w| crate::is_loss(w)), "{:?}", r.warnings);
}

/// A file with an unread separate text slot uses the fallback planner. The page text of the
/// later threaded frame still belongs to its own story, rather than the unread point text.
#[test]
fn threaded_later_frame_is_kept_when_another_text_slot_needs_page_art() {
    let frames =
        [area_frame(10.0, 60.0, 45.0, 80.0), area_frame(55.0, 60.0, 90.0, 80.0), point_frame(20.0, 20.0).replace("/2 << /2 [", "/2 << /0 9 /2 [")];
    let doc = document_of(&frames, &[story("ONE\\rTWO\\r", &[0, 1], "/0 0", "/0 0 /1 14.0"), story("NOTE\\r", &[2], "/0 0", "/0 0 /1 14.0")])
        .replacen("/0 (Helvetica)", "/0 (SourceSans3-Regular)", 1);
    let art = native_with_text(&layer("Art", true, &(frame_object(0, 0) + &frame_object(0, 1) + &text_object(1))), &doc);
    let page = "0 0 0 1 setcmykcolor /SourceSans3-Regular findfont 14 scalefont setfont 10 66 moveto (ONE) show \
                55 66 moveto (TWO) show 20 20 moveto (NOTE) show";
    let r = import(&eps(page, &art)).unwrap();
    assert_eq!(names(&r.document), ["Art"], "{:?}", r.warnings);
    assert_eq!(r.document.text_threads.len(), 1, "{:?}", r.warnings);
    assert_eq!(threaded_frames_text(&r.document, 0), ["ONE\n", "TWO"]);
    let texts = text_kinds(&r.document);
    assert_eq!(texts.iter().filter(|(_, kind)| *kind == "point").map(|(s, _)| s.as_str()).collect::<Vec<_>>(), ["NOTE"], "{:?}", r.warnings);
    assert!(!r.warnings.iter().any(|w| w.contains("some of the page's type has no text object")), "{:?}", r.warnings);
    assert!(!r.warnings.iter().any(|w| w.contains("the page's type wasn't checked against the text objects")), "{:?}", r.warnings);
}

/// A word of the page's type in a later frame of a thread is that frame's type only when the frame
/// shows it: a word the story has in another frame, or in its overflow that no frame shows, doesn't
/// make the page's type there its type, and the page's type is noted as left out.
#[test]
fn a_word_a_later_frame_doesnt_show_isnt_its_type() {
    // The frames of `threaded_area_type_takes_the_pages_type_in_its_later_frames`, one line of 14
    // point type each: the second frame shows "TWO". In the second story "THREE" doesn't fit.
    let frame = |rect: (f64, f64, f64, f64)| {
        format!("<< /0 << /0 [ 0 0 ] /1 << /0 [ {} ] >> /2 << /0 1 >> >> >>", canvas_rect(rect.0, rect.1, rect.2, rect.3))
    };
    let frames = [frame((10.0, 60.0, 45.0, 80.0)), frame((55.0, 60.0, 90.0, 80.0))];
    // The page draws "ONE" in the first frame and, in the second, a word of the first frame's share
    // ("ONE") or of the overflow ("THREE").
    for (text, second) in [("ONE\\rTWO\\r", "ONE"), ("ONE\\rTWO\\rTHREE\\r", "THREE")] {
        let doc = document_of(&frames, &[story(text, &[0, 1], "/0 0", "/0 0 /1 14.0")]).replacen("/0 (Helvetica)", "/0 (SourceSans3-Regular)", 1);
        let art = native_with_text(&layer("Art", true, &(frame_object(0, 0) + &frame_object(0, 1))), &doc);
        let page =
            format!("0 0 0 1 setcmykcolor /SourceSans3-Regular findfont 14 scalefont setfont 10 66 moveto (ONE) show 55 66 moveto ({second}) show");
        let r = import(&eps(&page, &art)).unwrap();
        assert!(r.warnings.iter().any(|w| crate::is_loss(w) && w.contains("no text object in the layers")), "{second}: {:?}", r.warnings);
    }
}

/// A word a later frame of a thread shows once takes one of the page's text objects that draw it
/// there, not both: the page's second "TWO" in the frame, a text object of its own, is type with no
/// text object in the layers, and is noted as left out, a loss.
#[test]
fn a_word_a_later_frame_shows_once_takes_one_of_the_pages_copies() {
    // The frames and story of `threaded_area_type_takes_the_pages_type_in_its_later_frames`: the
    // second frame shows "TWO" once.
    let frame = |rect: (f64, f64, f64, f64)| {
        format!("<< /0 << /0 [ 0 0 ] /1 << /0 [ {} ] >> /2 << /0 1 >> >> >>", canvas_rect(rect.0, rect.1, rect.2, rect.3))
    };
    let frames = [frame((10.0, 60.0, 45.0, 80.0)), frame((55.0, 60.0, 90.0, 80.0))];
    let doc =
        document_of(&frames, &[story("ONE\\rTWO\\r", &[0, 1], "/0 0", "/0 0 /1 14.0")]).replacen("/0 (Helvetica)", "/0 (SourceSans3-Regular)", 1);
    let art = native_with_text(&layer("Art", true, &(frame_object(0, 0) + &frame_object(0, 1))), &doc);
    // The page draws "TWO" where the frame shows it, and again, small, under it in the frame: two
    // text objects, on lines apart.
    let page = "0 0 0 1 setcmykcolor /SourceSans3-Regular findfont 14 scalefont setfont 10 66 moveto (ONE) show 55 66 moveto (TWO) show \
                /SourceSans3-Regular findfont 4 scalefont setfont 60 61 moveto (TWO) show";
    let r = import(&eps(page, &art)).unwrap();
    // The layers are read: the note is from matching the page's type, not from coming in as the page.
    assert_eq!(names(&r.document), ["Art"], "{:?}", r.warnings);
    assert!(r.warnings.iter().any(|w| crate::is_loss(w) && w.contains("no text object in the layers")), "{:?}", r.warnings);
}

/// The page painting a word a later frame of a thread shows once twice where it starts, once for its
/// fill and once for its stroke, is that frame's type: copies at one place count once, whichever
/// text objects they are in, so nothing is noted as left out.
#[test]
fn a_word_a_later_frame_shows_once_is_its_type_with_its_fill_and_stroke() {
    // The frames and story of `threaded_area_type_takes_the_pages_type_in_its_later_frames`: the
    // second frame shows "TWO" once.
    let frame = |rect: (f64, f64, f64, f64)| {
        format!("<< /0 << /0 [ 0 0 ] /1 << /0 [ {} ] >> /2 << /0 1 >> >> >>", canvas_rect(rect.0, rect.1, rect.2, rect.3))
    };
    let frames = [frame((10.0, 60.0, 45.0, 80.0)), frame((55.0, 60.0, 90.0, 80.0))];
    let doc =
        document_of(&frames, &[story("ONE\\rTWO\\r", &[0, 1], "/0 0", "/0 0 /1 14.0")]).replacen("/0 (Helvetica)", "/0 (SourceSans3-Regular)", 1);
    let art = native_with_text(&layer("Art", true, &(frame_object(0, 0) + &frame_object(0, 1))), &doc);
    // The page paints "TWO" twice in place where the frame shows it, as it paints type's fill and
    // then its stroke: two copies at one place.
    let page = "0 0 0 1 setcmykcolor /SourceSans3-Regular findfont 14 scalefont setfont 10 66 moveto (ONE) show 55 66 moveto (TWO) show \
                1 0 0 0 setcmykcolor 55 66 moveto (TWO) show";
    let r = import(&eps(page, &art)).unwrap();
    assert_eq!(names(&r.document), ["Art"], "{:?}", r.warnings);
    assert!(!r.warnings.iter().any(|w| crate::is_loss(w)), "{:?}", r.warnings);
}

/// A small "TWO" that starts where a later frame's "TWO" starts is another copy of it, not the
/// frame's type painted again: the frame shows it once, so it is noted as left out.
#[test]
fn a_smaller_copy_of_a_word_where_a_later_frame_s_starts_is_another_copy() {
    // The frames and story of `threaded_area_type_takes_the_pages_type_in_its_later_frames`.
    let frame = |rect: (f64, f64, f64, f64)| {
        format!("<< /0 << /0 [ 0 0 ] /1 << /0 [ {} ] >> /2 << /0 1 >> >> >>", canvas_rect(rect.0, rect.1, rect.2, rect.3))
    };
    let frames = [frame((10.0, 60.0, 45.0, 80.0)), frame((55.0, 60.0, 90.0, 80.0))];
    let doc =
        document_of(&frames, &[story("ONE\\rTWO\\r", &[0, 1], "/0 0", "/0 0 /1 14.0")]).replacen("/0 (Helvetica)", "/0 (SourceSans3-Regular)", 1);
    let art = native_with_text(&layer("Art", true, &(frame_object(0, 0) + &frame_object(0, 1))), &doc);
    let page = "0 0 0 1 setcmykcolor /SourceSans3-Regular findfont 14 scalefont setfont 10 66 moveto (ONE) show 55 66 moveto (TWO) show \
                /SourceSans3-Regular findfont 4 scalefont setfont 55 66 moveto (TWO) show";
    let r = import(&eps(page, &art)).unwrap();
    assert_eq!(names(&r.document), ["Art"], "{:?}", r.warnings);
    assert!(r.warnings.iter().any(|w| crate::is_loss(w) && w.contains("no text object in the layers")), "{:?}", r.warnings);
}

/// A later frame's line that the page paints for its fill in one piece of type and for its stroke
/// in two ("TWO", then " SIX" where it ends) is the frame's type: each word's copies start to draw
/// at one place, so nothing is noted as left out.
#[test]
fn a_later_frame_s_line_painted_in_pieces_cut_differently_is_its_type() {
    // The frames of `threaded_area_type_takes_the_pages_type_in_its_later_frames`, the second wide
    // enough for "TWO SIX" on one line.
    let frame = |rect: (f64, f64, f64, f64)| {
        format!("<< /0 << /0 [ 0 0 ] /1 << /0 [ {} ] >> /2 << /0 1 >> >> >>", canvas_rect(rect.0, rect.1, rect.2, rect.3))
    };
    let frames = [frame((10.0, 60.0, 45.0, 80.0)), frame((55.0, 60.0, 200.0, 80.0))];
    let doc =
        document_of(&frames, &[story("ONE\\rTWO SIX\\r", &[0, 1], "/0 0", "/0 0 /1 14.0")]).replacen("/0 (Helvetica)", "/0 (SourceSans3-Regular)", 1);
    let art = native_with_text(&layer("Art", true, &(frame_object(0, 0) + &frame_object(0, 1))), &doc);
    let page = "0 0 0 1 setcmykcolor /SourceSans3-Regular findfont 14 scalefont setfont 10 66 moveto (ONE) show \
                55 66 moveto (TWO SIX) show 1 0 0 0 setcmykcolor 55 66 moveto (TWO) show ( SIX) show";
    let r = import(&eps(page, &art)).unwrap();
    assert_eq!(names(&r.document), ["Art"], "{:?}", r.warnings);
    assert_eq!(threaded_frames_text(&r.document, 0), ["ONE\n", "TWO SIX"]);
    assert!(!r.warnings.iter().any(|w| crate::is_loss(w)), "{:?}", r.warnings);
}

/// "TWO" after other words in two pieces of type that start where a later frame's line does ("A
/// TWO", "LONG TWO") draws at two places: the frame shows it once, so one is noted as left out.
#[test]
fn a_word_after_others_in_pieces_that_start_together_is_two_copies_in_a_later_frame() {
    let frame = |rect: (f64, f64, f64, f64)| {
        format!("<< /0 << /0 [ 0 0 ] /1 << /0 [ {} ] >> /2 << /0 1 >> >> >>", canvas_rect(rect.0, rect.1, rect.2, rect.3))
    };
    let frames = [frame((10.0, 60.0, 45.0, 80.0)), frame((55.0, 60.0, 200.0, 80.0))];
    let doc = document_of(&frames, &[story("ONE\\rA LONG TWO\\r", &[0, 1], "/0 0", "/0 0 /1 14.0")]).replacen(
        "/0 (Helvetica)",
        "/0 (SourceSans3-Regular)",
        1,
    );
    let art = native_with_text(&layer("Art", true, &(frame_object(0, 0) + &frame_object(0, 1))), &doc);
    let page = "0 0 0 1 setcmykcolor /SourceSans3-Regular findfont 14 scalefont setfont 10 66 moveto (ONE) show \
                55 66 moveto (A TWO) show 55 66 moveto (LONG TWO) show";
    let r = import(&eps(page, &art)).unwrap();
    assert_eq!(names(&r.document), ["Art"], "{:?}", r.warnings);
    assert!(r.warnings.iter().any(|w| crate::is_loss(w) && w.contains("no text object in the layers")), "{:?}", r.warnings);
}

/// A later frame of a thread showing two lines that the page paints in two passes, every line for
/// the fill and then every line for the stroke, is the page's type: each line's copies take its
/// words once, and nothing is noted as left out.
#[test]
fn a_later_frame_s_lines_painted_in_two_passes_are_its_type() {
    // The frames of `threaded_area_type_takes_the_pages_type_in_its_later_frames`, the second two
    // lines tall: it shows "TWO" and "SIX".
    let frame = |rect: (f64, f64, f64, f64)| {
        format!("<< /0 << /0 [ 0 0 ] /1 << /0 [ {} ] >> /2 << /0 1 >> >> >>", canvas_rect(rect.0, rect.1, rect.2, rect.3))
    };
    let frames = [frame((10.0, 60.0, 45.0, 80.0)), frame((55.0, 40.0, 90.0, 80.0))];
    let doc = document_of(&frames, &[story("ONE\\rTWO\\rSIX\\r", &[0, 1], "/0 0", "/0 0 /1 14.0")]).replacen(
        "/0 (Helvetica)",
        "/0 (SourceSans3-Regular)",
        1,
    );
    let art = native_with_text(&layer("Art", true, &(frame_object(0, 0) + &frame_object(0, 1))), &doc);
    let page = "0 0 0 1 setcmykcolor /SourceSans3-Regular findfont 14 scalefont setfont 10 66 moveto (ONE) show \
                55 66 moveto (TWO) show 55 49 moveto (SIX) show 1 0 0 0 setcmykcolor 55 66 moveto (TWO) show 55 49 moveto (SIX) show";
    let r = import(&eps(page, &art)).unwrap();
    assert_eq!(names(&r.document), ["Art"], "{:?}", r.warnings);
    assert_eq!(threaded_frames_text(&r.document, 0), ["ONE\n", "TWO\nSIX"]);
    assert!(!r.warnings.iter().any(|w| crate::is_loss(w)), "{:?}", r.warnings);
}

/// The text each frame of `doc`'s thread `k` shows, in thread order, once the story flows through
/// them as the opened document flows it.
fn threaded_frames_text(doc: &Document, k: usize) -> Vec<String> {
    let frames: Vec<&vectorcraft_doc::TextObject> = doc.text_threads[k]
        .iter()
        .filter_map(|id| match &doc.node(*id)?.kind {
            NodeKind::Text(t) => Some(&**t),
            _ => None,
        })
        .collect();
    let runs = vectorcraft_text::thread::story(&frames);
    let paras = vectorcraft_text::thread::story_paras(&frames, &[]);
    let db = vectorcraft_text::FontDb::global();
    let slices = vectorcraft_text::thread::distribute(db, &frames, &runs, &paras);
    let last = slices.len().saturating_sub(1);
    slices
        .into_iter()
        .zip(frames)
        .enumerate()
        .map(|(k, (slice, frame))| {
            let mut text: String = slice.runs.iter().map(|r| r.text.as_str()).collect();
            if k == last {
                let mut shown = frame.clone();
                shown.runs = slice.runs;
                shown.set_paragraph_styles(slice.paras);
                shown.first_para_continues = slice.continues;
                shown.list_count = slice.list_count;
                shown.list_level_counts = slice.list_level_counts;
                let fits = vectorcraft_text::thread::shown_bytes(db, &shown);
                assert!(text.is_char_boundary(fits));
                text.truncate(fits);
            }
            text
        })
        .collect()
}

/// A blank story in an area frame, hidden or shown, comes in as a text object that keeps its frame
/// and draws nothing (its spaces kept), as VectorCraft's Type tool keeps an empty frame (#85, #154).
/// As point type, hidden or shown, it draws nothing and has nothing to keep: it is left out, without
/// a note that something wasn't read.
#[test]
fn blank_stories_keep_their_area_frame_and_leave_point_type_out_quietly() {
    let frames = [area_frame(10.0, 50.0, 90.0, 90.0), point_frame(20.0, 20.0), point_frame(30.0, 30.0), area_frame(60.0, 10.0, 90.0, 40.0)];
    let stories = [
        story("\\r", &[0], "/0 0", "/1 6.0"),
        story("\\r", &[1], "/0 0", "/1 6.0"),
        story(" \\r", &[2], "/0 0", "/1 6.0"),
        story(" \\r", &[3], "/0 0", "/1 6.0"),
    ];
    let doc = document_of(&frames, &stories);
    // A shown blank area frame too: it draws nothing, so the page can't show it, and it stays.
    let shown = square(10, 10) + &text_object(2) + &text_object(3);
    let art = native_with_text(&(layer("Back", true, &shown) + &layer("Spare", false, &(text_object(0) + &text_object(1)))), &doc);
    let r = import(&eps(&page_square(10, 10), &art)).unwrap();
    let texts = text_of(&r.document.layers[1]);
    assert_eq!(texts.len(), 1, "{:?}", r.warnings);
    assert_eq!(texts[0].plain_text(), "");
    let vectorcraft_doc::TextKind::Area { frame } = &texts[0].kind else { panic!("area type: {:?}", texts[0].kind) };
    // Art y 50..90 is 10..50 down the 100 pt page.
    let b = frame.bounds().unwrap();
    assert!((b.x0 - 10.0).abs() < 1e-6 && (b.y0 - 10.0).abs() < 1e-6 && (b.x1 - 90.0).abs() < 1e-6 && (b.y1 - 50.0).abs() < 1e-6, "{b:?}");
    let shown = text_of(&r.document.layers[0]);
    assert_eq!(shown.len(), 1, "{:?}", r.warnings);
    assert_eq!(shown[0].plain_text(), " ");
    let vectorcraft_doc::TextKind::Area { frame } = &shown[0].kind else { panic!("area type: {:?}", shown[0].kind) };
    // Art y 10..40 is 60..90 down the page.
    let b = frame.bounds().unwrap();
    assert!((b.x0 - 60.0).abs() < 1e-6 && (b.y0 - 60.0).abs() < 1e-6 && (b.x1 - 90.0).abs() < 1e-6 && (b.y1 - 90.0).abs() < 1e-6, "{b:?}");
    assert!(!r.warnings.iter().any(|w| w.contains("couldn't be read")), "{:?}", r.warnings);
}

/// A blank story whose object the page still draws type for takes the page's type, as before: the
/// empty frame is only for a slot nothing else fills.
#[test]
fn a_blank_area_story_the_page_draws_type_for_takes_the_pages_type() {
    let doc = document_of(&[area_frame(10.0, 50.0, 90.0, 90.0)], &[story("\\r", &[0], "/0 0", "/1 6.0")]);
    let art = native_with_text(&layer("Art", true, &text_object(0)), &doc);
    let page = "0 0 0 1 setcmykcolor /Helvetica findfont 14 scalefont setfont 20 75 moveto (Hi there) show";
    let r = import(&eps(page, &art)).unwrap();
    let mut all = vec![];
    r.document.walk(|n| {
        if let NodeKind::Text(t) = &n.kind {
            all.push(t.plain_text());
        }
    });
    assert_eq!(all, ["Hi there".to_string()], "{:?}", r.warnings);
}

/// The text objects of `d`: each one's text and kind, in the layers' order.
fn text_kinds(d: &Document) -> Vec<(String, &'static str)> {
    let mut out = vec![];
    d.walk(|n| {
        if let NodeKind::Text(t) = &n.kind {
            let kind = match t.kind {
                vectorcraft_doc::TextKind::Area { .. } => "area",
                vectorcraft_doc::TextKind::OnPath { .. } => "path",
                _ => "point",
            };
            out.push((t.plain_text(), kind));
        }
    });
    out
}

/// A blank story threaded through two shown area frames comes in as both frames, empty and still
/// one thread: the later frame the text document makes empty stays with the first.
#[test]
fn a_blank_story_threaded_through_two_shown_frames_keeps_both() {
    let frames = [area_frame(10.0, 60.0, 40.0, 80.0), area_frame(50.0, 60.0, 80.0, 80.0)];
    let doc = document_of(&frames, &[story("\\r", &[0, 1], "/0 0", "/1 10.0")]);
    let art = native_with_text(&layer("Art", true, &(square(10, 10) + &frame_object(0, 0) + &frame_object(0, 1))), &doc);
    let r = import(&eps(&page_square(10, 10), &art)).unwrap();
    // The thread names only text objects the document has.
    assert!(r.document.text_threads.iter().flatten().all(|id| r.document.node(*id).is_some()), "{:?} {:?}", r.document.text_threads, r.warnings);
    assert_eq!(text_kinds(&r.document), [("".to_string(), "area"), ("".to_string(), "area")], "{:?}", r.warnings);
    let ids: Vec<_> = r.document.layers[0].children().unwrap().iter().filter(|n| matches!(n.kind, NodeKind::Text(_))).map(|n| n.id).collect();
    assert_eq!(r.document.text_threads, [ids]);
}

/// A blank story threaded from a hidden frame into a shown one: both frames come in, one thread.
#[test]
fn a_blank_story_threaded_from_a_hidden_frame_into_a_shown_one_keeps_both() {
    let frames = [area_frame(10.0, 60.0, 40.0, 80.0), area_frame(50.0, 60.0, 80.0, 80.0)];
    let doc = document_of(&frames, &[story("\\r", &[0, 1], "/0 0", "/1 10.0")]);
    let art = native_with_text(&(layer("Back", true, &(square(10, 10) + &frame_object(0, 1))) + &layer("Spare", false, &frame_object(0, 0))), &doc);
    let r = import(&eps(&page_square(10, 10), &art)).unwrap();
    assert!(r.document.text_threads.iter().flatten().all(|id| r.document.node(*id).is_some()), "{:?} {:?}", r.document.text_threads, r.warnings);
    assert_eq!(text_kinds(&r.document), [("".to_string(), "area"), ("".to_string(), "area")], "{:?}", r.warnings);
    assert_eq!(r.document.text_threads.len(), 1, "{:?}", r.warnings);
    assert_eq!(r.document.text_threads[0].len(), 2, "{:?}", r.warnings);
}

/// An unread group holding a frame of a blank story's thread is replaced by its page art as for
/// any other text object (the frame holds no type): the layers are read, and the thread, left with
/// one frame, isn't one any more.
#[test]
fn unread_group_holding_a_blank_threaded_frame_is_replaced() {
    let frames = [
        format!("<< /0 << /0 [ 0 0 ] /1 << /0 [ {} ] >> /2 << /0 1 >> >> >>", canvas_rect(50.0, 10.0, 54.0, 14.0)),
        format!("<< /0 << /0 [ 0 0 ] /1 << /0 [ {} ] >> /2 << /0 1 >> >> >>", canvas_rect(70.0, 10.0, 74.0, 14.0)),
    ];
    let text = document_of(&frames, &[story("\\r", &[0, 1], "/0 0", "/1 10.0")]);
    for removed in [0, 1] {
        let grouped = os1_group(&format!("{}\n{}\nZZ", square(if removed == 0 { 50 } else { 70 }, 10), frame_object(0, removed)));
        let other = frame_object(0, 1 - removed);
        let art = native_with_text(&(layer("Back", true, &square(10, 10)) + &layer("Mixed", true, &format!("{grouped}\n{other}"))), &text);
        let (doc, notes, read) = crate::layered_ai(&private(&art), pdf_three_squares(), vec![], false, true, 1.0).unwrap();
        assert!(read, "removed frame {removed}: {notes:?}");
        assert!(doc.text_threads.is_empty(), "removed frame {removed}: {:?} {notes:?}", doc.text_threads);
        assert_eq!(text_kinds(&doc), [("".to_string(), "area")], "removed frame {removed}: {notes:?}");
    }
}

/// Type "TOP" on a path level from (10, 70) to (60, 70), then down to (70, 58), its frame's matrix
/// `m` (its scales and slants, about the path's start): the layers and text document of a file.
fn type_on_a_path_with_matrix(m: [f64; 4]) -> String {
    let (a, b, c) = (canvas(10.0, 70.0), canvas(60.0, 70.0), canvas(70.0, 58.0));
    let [xx, yx, xy, yy] = m;
    let (dx, dy) = (a.0 - (xx * a.0 + xy * a.1), a.1 - (yx * a.0 + yy * a.1));
    let path = format!(
        "<< /0 << /0 [ 0 0 ] /1 << /0 [ {} {} {} {} {} {} {} {} {} {} {} {} {} {} {} {} ] >> /2 << /0 2 /2 [ {xx} {yx} {xy} {yy} {dx} {dy} ] /6 [ 0.0 2.0 ] >> >> >>",
        a.0, a.1, a.0, a.1, b.0, b.1, b.0, b.1, b.0, b.1, b.0, b.1, c.0, c.1, c.0, c.1
    );
    let doc = document_of(&[path], &[story("TOP\\r", &[0], "/0 0", "/0 0 /1 24.0")]).replacen("/0 (Helvetica)", "/0 (SourceSans3-Regular)", 1);
    native_with_text(&layer("Art", true, &(square(10, 10) + &text_object(0))), &doc)
}

/// A file without a page keeps type on a path that its frame stretches or slants, however little:
/// nothing else draws it.
#[test]
fn stretched_type_on_a_path_comes_in_without_a_page() {
    for m in [[1.0, 0.0, 0.0, 1.0], [0.99999, 0.0, 0.0, 1.0], [1.2, 0.0, 0.0, 1.0], [1.0, 0.0, 0.4, 1.0]] {
        let (d, notes) = crate::ai_alone(&private(&type_on_a_path_with_matrix(m))).unwrap();
        assert_eq!(text_kinds(&d), [("TOP".to_string(), "path")], "{m:?}: {notes:?}");
        assert!(!notes.iter().any(|n| crate::is_loss(n)), "{m:?}: {notes:?}");
        // The path is where the matrix carries it, and the type is stretched with it.
        let t = text_of(&d.layers[0])[0];
        let [xx, _, xy, yy] = m;
        let b = t.bounds().unwrap();
        let (width, height) = ((xx * 50.0).max(xx * 60.0 + xy * 12.0), yy * 12.0);
        assert!((b.width() - width).abs() < 1e-6 && (b.height() - height).abs() < 1e-6, "{m:?}: {b:?}");
        let [a, _, c, e, ..] = t.xf.as_coeffs();
        assert!((a / e - xx / yy).abs() < 1e-3 && (c / e - xy / yy).abs() < 1e-3, "{m:?}: {:?}", t.xf);
    }
}

/// With a page, stretched or slanted type on a path comes in as type that draws as the page does:
/// the page's own type is taken for it, and the layers are kept.
#[test]
fn stretched_type_on_a_path_draws_as_its_page_does() {
    // The canvas is y down and the page y up, so a slant changes sign.
    for (m, font, width) in [([1.2, 0.0, 0.0, 1.0], "28.8 0 0 24", 28.8), ([1.0, 0.0, 0.4, 1.0], "24 0 -9.6 24", 24.0)] {
        let show = kerned_show("TOP", width);
        let page =
            format!("{}\n0 0 0 setrgbcolor /SourceSans3-Regular findfont [{font} 0 0] makefont setfont 10 70 moveto {show}", page_square(10, 10));
        let r = import(&eps(&page, &type_on_a_path_with_matrix(m))).unwrap();
        assert_eq!(names(&r.document), ["Art"], "{m:?}: {:?}", r.warnings);
        assert_eq!(text_kinds(&r.document), [("TOP".to_string(), "path")], "{m:?}: {:?}", r.warnings);
        assert!(!r.warnings.iter().any(|w| crate::is_loss(w)), "{m:?}: {:?}", r.warnings);
    }
}

/// A file without a page keeps point type, area type and type on a path that their frames mirror:
/// nothing else draws them.
#[test]
fn mirrored_type_comes_in_without_a_page() {
    // Each frame is mirrored across the line x = 30 of the art.
    let x = 2.0 * canvas(30.0, 0.0).0;
    let (px, py) = canvas(30.0, 90.0);
    let point = format!("<< /0 << /0 [ 0 0 ] /2 << /2 [ -1 0 0 1 {px} {py} ] >> >> >>");
    let area = format!("<< /0 << /0 [ 0 0 ] /1 << /0 [ {} ] >> /2 << /0 1 /2 [ -1 0 0 1 {x} 0 ] >> >> >>", canvas_rect(10.0, 40.0, 45.0, 55.0));
    let (a, b) = (canvas(10.0, 20.0), canvas(50.0, 20.0));
    let path = format!(
        "<< /0 << /0 [ 0 0 ] /1 << /0 [ {} {} {} {} {} {} {} {} ] >> /2 << /0 2 /2 [ -1 0 0 1 {x} 0 ] /6 [ 0.0 1.0 ] >> >> >>",
        a.0, a.1, a.0, a.1, b.0, b.1, b.0, b.1
    );
    let style = "/0 0 /1 8.0";
    let stories = [story("Alpha\\r", &[0], "/0 0", style), story("Delta\\r", &[1], "/0 0", style), story("TOP\\r", &[2], "/0 0", style)];
    let mut doc = document_of(&[point, area, path], &stories).replacen("/0 (Helvetica)", "/0 (SourceSans3-Regular)", 1);
    // Padded as `unsplit_text_document` pads, so that `native_with_text` keeps the data's end, `~>`, on one line.
    while ascii85(doc.as_bytes()).len() % 60 == 1 {
        doc.push('\n');
    }
    let art = native_with_text(&layer("Art", true, &(square(10, 10) + &text_object(0) + &text_object(1) + &text_object(2))), &doc);
    let (d, notes) = crate::ai_alone(&private(&art)).unwrap();
    let want = [("Alpha", "point"), ("Delta", "area"), ("TOP", "path")].map(|(t, k)| (t.to_string(), k));
    assert_eq!(text_kinds(&d), want, "{notes:?}");
    assert!(!notes.iter().any(|n| crate::is_loss(n)), "{notes:?}");
    let texts = text_of(&d.layers[0]);
    for t in &texts {
        let [a, b, c, e, ..] = t.xf.as_coeffs();
        assert!((a + 1.0).abs() < 1e-9 && b.abs() < 1e-9 && c.abs() < 1e-9 && (e - 1.0).abs() < 1e-9, "{}: {:?}", t.plain_text(), t.xf);
    }
    // The point type is anchored at (30, 10) on the page and runs leftwards from there.
    let [.., ax, ay] = texts[0].xf.as_coeffs();
    assert!((ax - 30.0).abs() < 1e-6 && (ay - 10.0).abs() < 1e-6, "{:?}", texts[0].xf);
    let point = texts[0].bounds().unwrap();
    assert!(point.x1 <= 30.0 + 1e-6 && point.x0 < 25.0, "{point:?}");
    // The frame and the path are where the mirror carries them: 15 to 50 and 10 to 50 across.
    let frame = texts[1].area_frame().unwrap().bounds().unwrap();
    assert!((frame.x0 - 15.0).abs() < 1e-6 && (frame.x1 - 50.0).abs() < 1e-6 && (frame.y0 - 45.0).abs() < 1e-6, "{frame:?}");
    let path = texts[2].type_path().unwrap().bounds().unwrap();
    assert!((path.x0 - 10.0).abs() < 1e-6 && (path.x1 - 50.0).abs() < 1e-6 && (path.y0 - 80.0).abs() < 1e-6, "{path:?}");
}

/// With a page, mirrored type on a path comes in as type on that path, and the layers are kept.
#[test]
fn mirrored_type_on_a_path_draws_as_its_page_does() {
    // Mirrored top to bottom about the path's start: the type hangs upside down under its path,
    // which rises from (60, 70) to (70, 82) on the page.
    let show = kerned_show("TOP", 24.0);
    let page =
        format!("{}\n0 0 0 setrgbcolor /SourceSans3-Regular findfont [24 0 0 -24 0 0] makefont setfont 10 70 moveto {show}", page_square(10, 10));
    let r = import(&eps(&page, &type_on_a_path_with_matrix([1.0, 0.0, 0.0, -1.0]))).unwrap();
    assert_eq!(names(&r.document), ["Art"], "{:?}", r.warnings);
    assert_eq!(text_kinds(&r.document), [("TOP".to_string(), "path")], "{:?}", r.warnings);
    assert!(!r.warnings.iter().any(|w| crate::is_loss(w)), "{:?}", r.warnings);
    let t = text_of(&r.document.layers[0])[0];
    assert!(t.xf.determinant() < 0.0, "{:?}", t.xf);
    let path = t.type_path().unwrap().bounds().unwrap();
    assert!((path.x0 - 10.0).abs() < 1e-6 && (path.x1 - 70.0).abs() < 1e-6 && (path.y0 - 18.0).abs() < 1e-6, "{path:?}");
    // Its glyphs hang below the path on the page (y down), as the page draws them.
    let glyphs = t.xf.transform_rect_bbox(vectorcraft_text::layout(vectorcraft_text::FontDb::global(), t).bounds);
    assert!(glyphs.y0 >= 30.0 - 1.0 && glyphs.y1 > 40.0 && glyphs.x0 >= 10.0 - 1.0, "{glyphs:?}");
    // Each glyph is where the page's own type, read from the page alone, has it.
    let alone = format!("%!PS-Adobe-3.0 EPSF-3.0\n%%BoundingBox: 0 0 100 100\n%%EndComments\n{page}\nshowpage\n%%EOF\n");
    let page_only = import(alone.as_bytes()).unwrap();
    let mut drawn = vec![];
    page_only.document.walk(|n| {
        if let NodeKind::Text(t) = &n.kind {
            drawn.push((**t).clone());
        }
    });
    let [drawn] = &drawn[..] else { panic!("{} text objects on the page", drawn.len()) };
    let placed = |t: &vectorcraft_doc::TextObject| -> Vec<(u32, craft_geom::Rect)> {
        use kurbo::Shape;
        let laid = vectorcraft_text::layout(vectorcraft_text::FontDb::global(), t);
        laid.glyphs.iter().map(|g| (g.gid, (t.xf * g.outline.clone()).bounding_box())).collect()
    };
    let (got, want) = (placed(t), placed(drawn));
    assert_eq!((got.len(), want.len()), (3, 3), "{got:?}, not {want:?}");
    for ((gid, g), (page_gid, w)) in got.iter().zip(&want) {
        let off = [g.x0 - w.x0, g.y0 - w.y0, g.x1 - w.x1, g.y1 - w.y1];
        assert!(gid == page_gid && off.iter().all(|v| v.abs() < 0.05), "{got:?}, not {want:?}");
    }
}

/// A blank story on a path comes in as empty type on that path.
#[test]
fn a_blank_story_on_a_path_keeps_its_path() {
    let (a, b, c) = (canvas(10.0, 70.0), canvas(30.0, 70.0), canvas(50.0, 70.0));
    let path = format!(
        "<< /0 << /0 [ 0 0 ] /1 << /0 [ {} {} {} {} {} {} {} {} {} {} {} {} {} {} {} {} ] >> /2 << /0 2 /6 [ 0.5 2.0 ] >> >> >>",
        a.0, a.1, a.0, a.1, b.0, b.1, b.0, b.1, b.0, b.1, b.0, b.1, c.0, c.1, c.0, c.1
    );
    let doc = document_of(&[path], &[story("\\r", &[0], "/0 0", "/1 8.0")]);
    let art = native_with_text(&layer("Art", true, &(square(10, 10) + &text_object(0))), &doc);
    let r = import(&eps(&page_square(10, 10), &art)).unwrap();
    assert_eq!(text_kinds(&r.document), [("".to_string(), "path")], "{:?}", r.warnings);
    let mut on_path = vec![];
    r.document.walk(|n| {
        if let NodeKind::Text(t) = &n.kind
            && let vectorcraft_doc::TextKind::OnPath { path, start, end } = &t.kind
        {
            on_path.push((path.bounds(), *start, *end));
        }
    });
    // The path as `area_type_and_type_on_a_path_come_from_the_text_document` reads it: 40 pt long,
    // the type from a quarter of the way along.
    let [(Some(b), start, end)] = on_path.as_slice() else { panic!("{on_path:?}") };
    assert!((b.width() - 40.0).abs() < 1e-6 && (start - 0.25).abs() < 1e-3 && end.is_none(), "{b:?} {start} {end:?}");
}

/// Where every shown text object's type comes from the text document (the page isn't matched with
/// them), a hidden blank area story still comes in as its empty frame, and blank point type is left
/// out without a note.
#[test]
fn blank_stories_beside_type_the_text_document_makes() {
    let frames = [point_frame(20.0, 20.0), area_frame(10.0, 50.0, 90.0, 90.0), point_frame(30.0, 30.0)];
    let stories = [story("Hi there\\r", &[0], "/0 0", "/1 6.0"), story("\\r", &[1], "/0 0", "/1 6.0"), story("\\r", &[2], "/0 0", "/1 6.0")];
    let doc = document_of(&frames, &stories);
    let art = native_with_text(
        &(layer("Back", true, &(square(10, 10) + &text_object(0))) + &layer("Spare", false, &(text_object(1) + &text_object(2)))),
        &doc,
    );
    // The page draws the square and "Hi there" where the text document sets it.
    let page = format!("{}\n0 0 0 1 setcmykcolor /Helvetica findfont 6 scalefont setfont 20 20 moveto (Hi there) show", page_square(10, 10));
    let r = import(&eps(&page, &art)).unwrap();
    assert_eq!(text_kinds(&r.document), [("Hi there".to_string(), "point"), ("".to_string(), "area")], "{:?}", r.warnings);
    assert!(!r.warnings.iter().any(|w| w.contains("couldn't be read")), "{:?}", r.warnings);
}

/// Without a page (the editing data alone), a blank area story comes in as its empty frame and
/// blank point type is left out, without the note for type of kinds that aren't read.
#[test]
fn blank_stories_without_a_page() {
    let frames = [area_frame(10.0, 50.0, 90.0, 90.0), point_frame(30.0, 30.0)];
    let doc = document_of(&frames, &[story("\\r", &[0], "/0 0", "/1 6.0"), story(" \\r", &[1], "/0 0", "/1 6.0")]);
    let art = native_with_text(&layer("Art", true, &(text_object(0) + &text_object(1))), &doc);
    let (d, notes) = crate::ai_alone(&private(&art)).unwrap();
    assert_eq!(text_kinds(&d), [("".to_string(), "area")], "{notes:?}");
    assert!(!notes.iter().any(|w| w.contains("left out")), "{notes:?}");
}

/// The paragraph settings left out of area type are noted once for the file, whether its text object
/// is on a layer, in an opacity mask or in a symbol (however many instances it has), and whether it is
/// a blank frame or has characters. Blank point type is left out whole, with no note on its settings.
#[test]
fn a_blank_frame_names_the_paragraph_settings_left_out_wherever_it_is() {
    use crate::import::ate::{KINSOKU_SETS_LEFT_OUT, MAX_TABS, MOJIKUMI_SETS_LEFT_OUT, TABS_LEFT_OUT};
    // One tab stop more than a paragraph is read with.
    let stops: String = (0..=MAX_TABS).map(|i| format!("<< /0 {i} >> ")).collect();
    let tabs = format!("/30 << /0 [ {stops}] >>");
    // The file's first Kinsoku and Mojikumi sets are its own.
    let settings = [
        (String::new(), vec![]),
        (tabs.clone(), vec![TABS_LEFT_OUT]),
        ("/27 0".to_string(), vec![KINSOKU_SETS_LEFT_OUT]),
        ("/28 0".to_string(), vec![MOJIKUMI_SETS_LEFT_OUT]),
        (format!("/27 0 /28 0 {tabs}"), vec![TABS_LEFT_OUT, KINSOKU_SETS_LEFT_OUT, MOJIKUMI_SETS_LEFT_OUT]),
    ];
    let area = area_frame(10.0, 50.0, 90.0, 90.0);
    let point = point_frame(30.0, 30.0);
    let instance = "/SymbolInstance :\n(S0) /SymbolRef ,\n1 0 0 -1 20 50 /RTransformMatrix\n;\n9 () XW\n";
    let own_sets = "/0 << /3 << /0 [ << /0 << /0 (House) >> >> ] >> /4 << /0 [ << /0 << /0 (House) >> >> ] >> ";
    for (setting, noted) in &settings {
        for (frame, text, kept) in [(&area, "\\r", 1), (&area, "Type\\r", 1), (&point, "\\r", 0)] {
            let doc = document_of(std::slice::from_ref(frame), &[story(text, &[0], &format!("/0 0 {setting}"), "/1 6.0")]);
            let doc = doc.replacen("/0 << ", own_sets, 1);
            assert_eq!(doc.matches("(House)").count(), 2);
            // How many text objects are on the layer and in masks, and how many symbols hold one.
            for (on_layer, in_masks, in_symbols, instances) in [(1, 0, 0, 0), (0, 1, 0, 0), (0, 0, 1, 0), (0, 0, 1, 2), (1, 2, 2, 2)] {
                let what = format!("{noted:?}, {text:?}: {on_layer} on the layer, {in_masks} masks, {in_symbols} symbols, {instances} instances");
                let object = text_object(0);
                let defs: String = (0..in_symbols).map(|i| symbol_def(&format!("S{i}"), &object, 5)).collect();
                let body = [square(10, 10) + "\n", masked_by(&object).repeat(in_masks), instance.repeat(instances), object.repeat(on_layer)].concat();
                let layers = format!("%AI5_Begin_NonPrinting\n{defs}%AI5_End_NonPrinting--\n{}", layer("Art", true, &body));
                let (d, notes) = crate::ai_alone(&private(&native_with_text(&layers, &doc))).unwrap();

                let mut made_in_symbols = vec![];
                d.symbols.iter().for_each(|s| symbol_texts(&s.art, &mut made_in_symbols));
                let mut made_on_layer = vec![];
                symbol_texts(&d.layers[0], &mut made_on_layer);
                let made = (made_on_layer.len(), mask_texts(&d).len(), made_in_symbols.len());
                assert_eq!(made, (on_layer * kept, in_masks * kept, in_symbols * kept), "{what}: {notes:?}");
                let left_out: Vec<&str> =
                    notes.iter().map(String::as_str).filter(|n| [TABS_LEFT_OUT, KINSOKU_SETS_LEFT_OUT, MOJIKUMI_SETS_LEFT_OUT].contains(n)).collect();
                let want: &[&str] = if kept == 0 { &[] } else { noted };
                assert_eq!(left_out, want, "{what}");
            }
        }
    }
}

/// The page's spare type goes to a shown text object the text document can't make, not to a blank
/// story beside it, whichever the page paints first: the blank area story comes in as its empty
/// frame. A blank slot takes the page's type only where every other shown text object is made.
#[test]
fn spare_page_type_goes_to_the_unread_object_not_the_blank_one() {
    // Story 0's frame is of a kind this doesn't read, so neither shown object is made: the page's
    // one piece of type is spare.
    let frames = [point_frame(20.0, 20.0).replace("/2 << /2 [", "/2 << /0 9 /2 ["), area_frame(10.0, 50.0, 90.0, 90.0)];
    let doc = document_of(&frames, &[story("Hi there\\r", &[0], "/0 0", "/1 6.0"), story("\\r", &[1], "/0 0", "/1 6.0")]);
    let page = "0 0 0 1 setcmykcolor /Helvetica findfont 6 scalefont setfont 20 20 moveto (Hi there) show";
    for (order, body) in [("blank first", text_object(1) + &text_object(0)), ("blank last", text_object(0) + &text_object(1))] {
        let art = native_with_text(&layer("Art", true, &body), &doc);
        let r = import(&eps(page, &art)).unwrap();
        let mut texts = text_kinds(&r.document);
        texts.sort();
        assert_eq!(texts, [("".to_string(), "area"), ("Hi there".to_string(), "point")], "{order}: {:?}", r.warnings);
    }
}

/// Two shown blank area stories and one piece of the page's type that no text object owns: with no
/// other slot open, the blank ones take it by painting order; the one left without type comes in as
/// its empty frame, not dropped as merged type.
#[test]
fn a_blank_area_story_the_spare_page_type_skips_keeps_its_frame() {
    let frames = [area_frame(10.0, 50.0, 90.0, 90.0), area_frame(10.0, 5.0, 40.0, 30.0)];
    let doc = document_of(&frames, &[story("\\r", &[0], "/0 0", "/1 6.0"), story("\\r", &[1], "/0 0", "/1 6.0")]);
    let art = native_with_text(&layer("Art", true, &(text_object(0) + &text_object(1))), &doc);
    // Away from both frames, so neither owns it.
    let page = "0 0 0 1 setcmykcolor /Helvetica findfont 6 scalefont setfont 60 40 moveto (Hi there) show";
    let r = import(&eps(page, &art)).unwrap();
    let mut texts = text_kinds(&r.document);
    texts.sort();
    assert_eq!(texts, [("".to_string(), "area"), ("Hi there".to_string(), "point")], "{:?}", r.warnings);
}

/// A warp or an envelope holding the second frame of a blank story threaded from a frame outside
/// it: a thread names only text objects the document has. The warped frame stays type, and the
/// thread stays whole, as for other threaded type, whatever the warp's look draws; the frame in the
/// envelope comes in as the envelope's drawn art, and no thread is left.
#[test]
fn a_warp_or_an_envelope_holding_a_frame_of_a_blank_thread_keeps_its_thread_of_text() {
    let frames = [area_frame(10.0, 5.0, 40.0, 30.0), area_frame(20.0, 40.0, 80.0, 70.0)];
    let doc = document_of(&frames, &[story("\\r", &[0, 1], "/0 0", "/1 10.0")]);
    let envelope = type_envelope_of(0, &arc_keys(0.3), &format!("{}\n", square(30, 50)), "").replace("%_0 /FrameIndex ,", "%_1 /FrameIndex ,");
    assert!(envelope.contains("%_1 /FrameIndex ,"));
    let warp: String = frame_object(0, 1).lines().map(|l| format!("%_{l}\n")).collect();
    let warped = format!("u\n0 1 1 0 1 0 0 Xa\n2 2 m\n9 2 L\n9 9 L\n2 9 L\nf\nU\n9 () XW\n{warp}1 (Warped) XW\n");
    let check = |what: &str, d: &Document, notes: &[String]| {
        assert!(
            d.text_threads.iter().flatten().all(|id| d.node(*id).is_some_and(|n| matches!(n.kind, NodeKind::Text(_)))),
            "{what}: {:?} {notes:?}",
            d.text_threads
        );
    };
    let art = native_with_text(&layer("Art", true, &format!("{}\n{}\n{envelope}", square(10, 10), frame_object(0, 0))), &doc);
    // The page draws the envelope's drawn art.
    let r = import(&eps(&format!("{}\n{}", page_square(10, 10), page_square(30, 50)), &art)).unwrap();
    check("envelope, with the page", &r.document, &r.warnings);
    assert!(r.document.text_threads.is_empty(), "{:?} {:?}", r.document.text_threads, r.warnings);
    let (d, notes) = crate::ai_alone(&private(&art)).unwrap();
    check("envelope, editing data alone", &d, &notes);
    assert!(d.text_threads.is_empty(), "{:?} {notes:?}", d.text_threads);
    let art = native_with_text(&(warped_style(40.0, WarpOn::Object) + &layer("Art", true, &format!("{}\n{warped}", frame_object(0, 0)))), &doc);
    let (d, notes) = crate::ai_alone(&private(&art)).unwrap();
    check("warp", &d, &notes);
    assert_eq!(d.text_threads.len(), 1, "{notes:?}");
    assert!(!notes.iter().any(|w| w.starts_with(crate::import::ai::WARPED_TYPE_DRAWN)), "{notes:?}");
}

/// A blank story's thread whose first frame an unread group takes with it leaves its other frame
/// alone, no longer threaded: in a warp, that frame is weighed against its look as any warped text
/// object is (the look draws a square the empty frame doesn't, so the look takes its place).
#[test]
fn a_blank_frame_an_unread_group_leaves_alone_in_a_warp_is_weighed_as_lone_type() {
    let frames = [
        format!("<< /0 << /0 [ 0 0 ] /1 << /0 [ {} ] >> /2 << /0 1 >> >> >>", canvas_rect(50.0, 10.0, 54.0, 14.0)),
        format!("<< /0 << /0 [ 0 0 ] /1 << /0 [ {} ] >> /2 << /0 1 >> >> >>", canvas_rect(70.0, 10.0, 74.0, 14.0)),
    ];
    let text = document_of(&frames, &[story("\\r", &[0, 1], "/0 0", "/1 10.0")]);
    let grouped = os1_group(&format!("{}\n{}\nZZ", square(50, 10), frame_object(0, 0)));
    let own: String = frame_object(0, 1).lines().map(|l| format!("%_{l}\n")).collect();
    let warped = format!("u\n0 1 1 0 1 0 0 Xa\n70 10 m\n74 10 L\n74 14 L\n70 14 L\nf\nU\n9 () XW\n{own}1 (Warped) XW\n");
    let art = native_with_text(
        &(warped_style(40.0, WarpOn::Object) + &layer("Back", true, &square(10, 10)) + &layer("Mixed", true, &format!("{grouped}\n{warped}"))),
        &text,
    );
    let (doc, notes, read) = crate::layered_ai(&private(&art), pdf_three_squares(), vec![], false, true, 1.0).unwrap();
    assert!(read, "{notes:?}");
    assert!(doc.text_threads.is_empty(), "{:?} {notes:?}", doc.text_threads);
    assert!(notes.iter().any(|w| w.starts_with(crate::import::ai::WARPED_TYPE_DRAWN)), "{notes:?}");
    // The look took the frame's place: no text object is left.
    assert!(text_kinds(&doc).is_empty(), "{:?} {notes:?}", text_kinds(&doc));
}

/// A point type frame at the point (`x`, `y`) of the art.
fn point_frame(x: f64, y: f64) -> String {
    let (cx, cy) = canvas(x, y);
    format!("<< /0 << /0 [ 0 0 ] /2 << /2 [ 1 0 0 1 {cx} {cy} ] >> >> >>")
}

/// An area type frame of the rectangle `x0 y0 x1 y1` of the art.
fn area_frame(x0: f64, y0: f64, x1: f64, y1: f64) -> String {
    format!("<< /0 << /0 [ 0 0 ] /1 << /0 [ {} ] >> /2 << /0 1 >> >> >>", canvas_rect(x0, y0, x1, y1))
}

/// The text of `n` when it is a text object, or a group of one object whose text that is.
fn lone_text(n: &Node) -> Option<String> {
    match &n.kind {
        NodeKind::Text(t) => Some(t.plain_text()),
        NodeKind::Group { .. } => match n.children()?.as_slice() {
            [only] => lone_text(only),
            _ => None,
        },
        _ => None,
    }
}

/// What each object of layer `l` holds as one text object ([`lone_text`]).
fn lone_texts(l: &Node) -> Vec<Option<String>> {
    l.children().into_iter().flatten().map(|n| lone_text(n)).collect()
}

/// `text` as a string of the text document: UTF-16 after its byte order mark, each byte in octal.
pub(super) fn utf16(text: &str) -> String {
    let mut out = String::from("\\376\\377");
    for unit in text.encode_utf16() {
        for b in unit.to_be_bytes() {
            out.push_str(&format!("\\{b:03o}"));
        }
    }
    out
}

/// Type the text document makes for every text object that shows stays in each one's own group,
/// on its own layer, however the page draws it: in pieces, in another order, with a quote hung
/// outside its frame.
#[test]
fn type_from_the_text_document_stays_in_its_groups() {
    let frames = [
        point_frame(10.0, 90.0),
        point_frame(10.0, 78.0),
        point_frame(55.0, 90.0),
        area_frame(10.0, 40.0, 45.0, 55.0),
        area_frame(55.0, 40.0, 90.0, 55.0),
    ];
    let style = "/1 8.0";
    let doc = document_of(
        &frames,
        &[
            story("Alpha\\r", &[0], "/0 0", style),
            story("Bravo\\r", &[1], "/0 0", style),
            story("Charlie\\r", &[2], "/0 0", style),
            story("\"Delta\"\\r", &[3], "/0 0", style),
            story("\"Echo\"\\r", &[4], "/0 0", style),
        ],
    );
    let nested = |s: u32| format!("u\nu\n{}U\nU\n", frame_object(s, 0));
    let single = |s: u32| format!("u\n{}U\n", frame_object(s, 0));
    let words = layer("Words", true, &(nested(0) + &nested(1) + &single(3)));
    let more = layer("More", true, &(single(2) + &nested(4)));
    let art = native_with_text(&(words + &more), &doc);
    // The page paints the third story before the first, each in two pieces, and hangs the area
    // type's opening quotes outside their frames, painted last.
    let page = "0 0 0 1 setcmykcolor /Helvetica findfont 8 scalefont setfont \
                55 90 moveto (Char) show 72.3 90 moveto (lie) show 10 90 moveto (Al) show 17.1 90 moveto (pha) show \
                10 78 moveto (Bravo) show 10 48.5 moveto (Delta\") show 55 48.5 moveto (Echo\") show \
                7.2 48.5 moveto (\") show 52.2 48.5 moveto (\") show";
    let r = import(&eps(page, &art)).unwrap();
    assert_eq!(names(&r.document), ["Words", "More"], "{:?}", r.warnings);
    let some = |v: &[&str]| v.iter().map(|s| Some(s.to_string())).collect::<Vec<_>>();
    assert_eq!(lone_texts(&r.document.layers[0]), some(&["Alpha", "Bravo", "\"Delta\""]), "{:?}", r.warnings);
    assert_eq!(lone_texts(&r.document.layers[1]), some(&["Charlie", "\"Echo\""]), "{:?}", r.warnings);
    assert_eq!(all_texts(&r.document).len(), 5, "{:?}", r.warnings);
}

/// The page's type isn't matched with the text objects when the text document makes the type of
/// every one: a file of more of them than are matched still comes in with its layers.
#[test]
fn six_thousand_point_stories_open_with_layers() {
    let stories: Vec<(String, (f64, f64))> =
        (0..6000).map(|i| (format!("S{i}\r"), (8150.0 + f64::from(i % 60), 8150.0 + f64::from(i / 60) * 0.8))).collect();
    let list: Vec<Story<'_>> = stories.iter().map(|(t, at)| (t.as_str(), 0, *at, (0.0, 0.0), 0.0)).collect();
    let doc = text_document(&list);
    let objects: String = (0..6000).map(text_object).collect();
    let art = native_with_text(&(layer("Back", true, &square(10, 10)) + &layer("Words", true, &objects)), &doc);
    let (d, notes) = crate::ai_alone(&private(&art)).unwrap();
    assert_eq!(names(&d), ["Back", "Words"], "{notes:?}");
    assert_eq!(text_of(&d.layers[1]).len(), 6000, "{notes:?}");
}

/// A story in a frame of a kind this doesn't read takes the page's type for its own text object
/// only: the others keep the type made from the text document, in their groups, and the page's
/// type beside made type, with its letters, goes to the text object that can't be made.
#[test]
fn a_story_with_an_unknown_frame_kind_falls_back_for_that_slot_only() {
    let doc = last_frame_unread(&text_document(&[
        ("Hi there\r", 0, (8200.0, 8180.0), (0.0, 0.0), 0.0),
        ("Low\r", 0, (8160.0, 8221.5), (0.0, 0.0), 0.0),
        ("Hi\r", 0, (8200.0, 8191.5), (0.0, 0.0), 0.0),
    ]));
    let grouped = |s: u32| format!("u\n{}U\n", text_object(s));
    let art = native_with_text(&layer("Art", true, &(grouped(0) + &grouped(1) + &grouped(2))), &doc);
    let page = "0 0 0 1 setcmykcolor /Helvetica findfont 14 scalefont setfont 58.5 61.5 moveto (Hi there) show 18.5 20 moveto (Low) show \
                58.5 50 moveto (Hi) show";
    let r = import(&eps(page, &art)).unwrap();
    assert_eq!(names(&r.document), ["Art"], "{:?}", r.warnings);
    let some = |v: &[&str]| v.iter().map(|s| Some(s.to_string())).collect::<Vec<_>>();
    assert_eq!(lone_texts(&r.document.layers[0]), some(&["Hi there", "Low", "Hi"]), "{:?}", r.warnings);
    assert!(!r.warnings.iter().any(|w| w.contains("left out")), "{:?}", r.warnings);
}

/// Type laid out from the text document that the page draws differently (in another font, where
/// the file's isn't installed) keeps the layers, with a note; art that differs still doesn't.
#[test]
fn type_drawn_in_another_font_keeps_the_layers() {
    let lines = [("Hello\r", 8221.5), ("World\r", 8201.5), ("Again\r", 8181.5), ("Today\r", 8161.5)];
    let list: Vec<Story<'_>> = lines.iter().map(|(t, y)| (*t, 0, (8146.5, *y), (0.0, 0.0), 0.0)).collect();
    let doc = text_document(&list).replace("/1 14.0", "/1 20.0");
    let objects: String = (0..4).map(text_object).collect();
    // The page draws each line in capitals: a font that isn't this one.
    let page = "0 0 0 1 setcmykcolor /Helvetica findfont 20 scalefont setfont \
                5 85 moveto (HELLO) show 5 65 moveto (WORLD) show 5 45 moveto (AGAIN) show 5 25 moveto (TODAY) show";
    let r = import(&eps(page, &native_with_text(&layer("Art", true, &objects), &doc))).unwrap();
    assert_eq!(names(&r.document), ["Art"], "{:?}", r.warnings);
    assert_eq!(all_texts(&r.document), ["Hello", "World", "Again", "Today"], "{:?}", r.warnings);
    assert!(r.warnings.iter().any(|w| w.starts_with("the type on the layers differs from the file's own page")), "{:?}", r.warnings);
    // A square the page doesn't draw, away from the type: the file comes in as its page.
    let block = "0 0 0 1 k\n80 5 m\n90 5 L\n90 15 L\n80 15 L\nf\n";
    let r = import(&eps(page, &native_with_text(&layer("Art", true, &format!("{block}{objects}")), &doc))).unwrap();
    assert!(r.warnings.iter().any(|w| w.contains("layers weren't read")), "{:?}", r.warnings);
}

/// Type laid out from the text document where the page draws nothing is art the page lacks, even
/// with more such text objects than are weighed one by one against the page.
#[test]
fn type_the_page_doesnt_draw_on_bare_page_still_differs() {
    let mut list: Vec<Story<'_>> = vec![("Hi there\r", 0, (8200.0, 8180.0), (0.0, 0.0), 0.0)];
    for i in 0..14 {
        list.push(("Gm\r", 0, (8146.5 + f64::from(i % 4) * 22.0, 8216.5 + f64::from(i / 4) * 18.0), (0.0, 0.0), 0.0));
    }
    let doc = text_document(&list);
    let objects: String = (0..15).map(text_object).collect();
    let page = "0 0 0 1 setcmykcolor /Helvetica findfont 14 scalefont setfont 58.5 61.5 moveto (Hi there) show";
    let r = import(&eps(page, &native_with_text(&layer("Art", true, &objects), &doc))).unwrap();
    assert!(r.warnings.iter().any(|w| w.contains("layers weren't read")), "{:?}", r.warnings);
}

/// A hidden text object whose type the text document can't make takes the page's hidden type, as
/// it does when some shown text object's type can't be made either, but not the page's hidden type
/// of one whose type is made.
#[test]
fn a_hidden_text_object_that_cant_be_made_takes_the_pages_hidden_type() {
    let doc = last_frame_unread(&text_document(&[
        ("Hi there\r", 0, (8200.0, 8180.0), (0.0, 0.0), 0.0),
        ("Known\rMore\r", 0, (8200.0, 8200.0), (0.0, 0.0), 0.0),
        ("Secret\r", 0, (8200.0, 8160.0), (0.0, 0.0), 0.0),
    ]));
    let spare = layer("Spare", false, &(text_object(1) + &text_object(2)));
    let art = native_with_text(&(layer("Art", true, &format!("{}\n{}", square(10, 10), text_object(0))) + &spare), &doc);
    let style = vectorcraft_doc::CharStyle { size: 14.0, ..Default::default() };
    let text = |d: &mut Document, s: &str, y: f64| {
        Node::new(d.alloc_id(), NodeKind::Text(Box::new(vectorcraft_doc::TextObject::point(craft_geom::Point::new(58.5, y), s, style.clone()))))
    };
    // The last text object's type over "Known", in words or in marks only.
    for secret in ["Secret", "?!"] {
        let mut page = pdf_part(10.0, 86.0);
        let shown = text(&mut page, "Hi there", 38.5);
        let first = page.layers[0].id;
        page.insert(Some(first), 1, shown).unwrap();
        let spare = page.add_layer(Some("Spare"));
        // The two lines of "Known More" where its story puts them, and the other over them, painted
        // first.
        for (i, (s, y)) in [(secret, 60.0), ("Known", 58.5), ("More", 73.0)].into_iter().enumerate() {
            let n = text(&mut page, s, y);
            page.insert(Some(spare), i, n).unwrap();
        }
        if let Some(l) = page.node_mut(spare) {
            l.visible = false;
        }
        let (d, w, read) = crate::layered_ai(&private(&art), page, vec![], false, false, 1.0).unwrap();
        assert!(read, "{secret}: {w:?}");
        assert_eq!(names(&d), ["Art", "Spare"], "{w:?}");
        let texts = |l: usize| text_of(&d.layers[l]).iter().map(|t| t.plain_text()).collect::<Vec<_>>();
        assert_eq!((texts(0), texts(1)), (vec!["Hi there".to_string()], vec!["Known\nMore".to_string(), secret.to_string()]), "{w:?}");
    }
}

/// A text object with the grey opacity mask over the page whose type the text document can't make
/// (the file's editing data), and a page that draws its type as three parts, the first with the same
/// grey mask of its own.
fn masked_text_object_and_page() -> (String, Document) {
    let doc = last_frame_unread(&text_document(&[("Hi\rthere\rnow\r", 0, (8200.0, 8180.0), (0.0, 0.0), 0.0)]));
    let grey = "%_/ArtDictionary :\n%_/Mask :\n%_X=\n%_0.5 g\n%_-10 -10 m\n%_-10 110 L\n%_110 110 L\n%_110 -10 L\n%_f\n%_X+\n\
                %_(Art) ,\n%_1 /Bool (Clipping) ,\n%_; (AI9_Mask) ,\n%_;\n";
    let art = native_with_text(&layer("Art", true, &format!("{}{grey}", text_object(0))), &doc);
    // The page draws the story's three lines as three parts, the first with the same grey mask of its
    // own.
    let mut page = Document::new(100.0, 100.0);
    let style = vectorcraft_doc::CharStyle { size: 14.0, ..Default::default() };
    let first = page.layers[0].id;
    for (i, (s, y)) in [("Hi", 38.5), ("there", 53.0), ("now", 67.5)].into_iter().enumerate() {
        let t = vectorcraft_doc::TextObject::point(craft_geom::Point::new(58.5, y), s, style.clone());
        let mut n = Node::new(page.alloc_id(), NodeKind::Text(Box::new(t)));
        if i == 0 {
            let fill = vectorcraft_doc::AppearanceItem::Fill(vectorcraft_doc::FillLayer::new(vectorcraft_color::Paint::solid(
                vectorcraft_color::Color::rgb(0.5, 0.5, 0.5),
            )));
            let rect = craft_geom::shapes::rectangle(craft_geom::Rect::new(-10.0, -10.0, 110.0, 110.0));
            let mask_art = Node::path(page.alloc_id(), rect, vectorcraft_doc::Appearance { items: vec![fill], ..Default::default() });
            n.extras_mut().mask = Some(Box::new(vectorcraft_doc::OpacityMask::new(mask_art, true)));
        }
        page.insert(Some(first), i, n).unwrap();
    }
    (art, page)
}

/// A text object with an opacity mask whose type the text document can't make takes the page's
/// parts of it, and each part is masked once, as drawn: a part the page draws with a mask of its
/// own keeps that one (the text object's on it too would mask it twice), and a plain part beside it
/// takes the text object's (each with mask art of its own ids). The mask is a 50% grey over the
/// page, so a part masked once shows at about half its ink and one masked twice at about a quarter.
#[test]
fn a_masked_text_object_masks_each_of_its_page_parts_once() {
    let (art, page) = masked_text_object_and_page();
    let (d, w, read) = crate::layered_ai(&private(&art), page, vec![], false, false, 1.0).unwrap();
    assert!(read, "{w:?}");
    let mut parts = vec![];
    d.walk(|n| {
        if let NodeKind::Text(t) = &n.kind {
            parts.push((t.plain_text(), n.visual_bounds(), n.extras().mask.as_ref().map(|m| m.art.id)));
        }
    });
    assert_eq!(parts.iter().map(|(s, ..)| s.as_str()).collect::<Vec<_>>(), ["Hi", "there", "now"], "{w:?}");
    // The two plain parts' copies of the text object's mask don't share their art's id.
    assert!(matches!(parts.as_slice(), [_, (.., Some(a)), (.., Some(b))] if a != b), "{parts:?}");
    // The ink of each part, drawn as imported and with no mask anywhere.
    let mut plain = d.clone();
    for l in &mut plain.layers {
        fn unmask(n: &mut std::sync::Arc<Node>) {
            let n = std::sync::Arc::make_mut(n);
            n.extras_mut().mask = None;
            n.children_mut().into_iter().flatten().for_each(unmask);
        }
        unmask(l);
    }
    let ink = |doc: &Document, r: craft_geom::Rect| -> f64 {
        let px = vectorcraft_render::Renderer::new().render_region(doc, r, 4.0, true);
        px.pixels.chunks(4).map(|p| f64::from(255 - p[1])).sum()
    };
    for (s, bounds, _) in &parts {
        let r = bounds.expect("a part draws").inflate(1.0, 1.0);
        let share = ink(&d, r) / ink(&plain, r).max(1.0);
        assert!((0.35..0.7).contains(&share), "{s}: {share} of its ink");
    }
}

/// Past the budget for copies of text objects' masks, the layers aren't used: the file comes in as
/// its PDF part, with the note that says why.
#[test]
fn masked_type_past_the_budget_for_mask_copies_comes_from_the_pdf_part() {
    let (art, page) = masked_text_object_and_page();
    let (_, w, read) = super::native::with_mask_copies(0, || crate::layered_ai(&private(&art), page, vec![], false, false, 1.0)).unwrap();
    assert!(!read, "{w:?}");
    assert!(w.iter().any(|n| n.contains("layers weren't read") && n.contains("opacity masks") && crate::is_loss(n)), "{w:?}");
}

/// A small label the page draws where no text object of the layers has type differs too little to
/// send the file to its page: the import says it is left out. Type the page draws of a hidden
/// text object isn't counted.
#[test]
fn a_small_label_of_the_page_in_no_text_object_is_noted() {
    let doc = text_document(&[("Hi there\r", 0, (8200.0, 8180.0), (0.0, 0.0), 0.0), ("Extra\r", 0, (8200.0, 8211.5), (0.0, 0.0), 0.0)]);
    let art = native_with_text(&(layer("Art", true, &text_object(0)) + &layer("Spare", false, &text_object(1))), &doc);
    let page = "0 0 0 1 setcmykcolor /Helvetica findfont 14 scalefont setfont 58.5 61.5 moveto (Hi there) show 58.5 30 moveto (Extra) show";
    let r = import(&eps(page, &art)).unwrap();
    assert_eq!(names(&r.document), ["Art", "Spare"], "{:?}", r.warnings);
    assert!(!r.warnings.iter().any(|w| w.contains("so it is left out")), "{:?}", r.warnings);
    let label = format!("{page} /Helvetica findfont 3 scalefont setfont 10 90 moveto (no.) show");
    let r = import(&eps(&label, &art)).unwrap();
    assert_eq!(names(&r.document), ["Art", "Spare"], "{:?}", r.warnings);
    let note = r.warnings.iter().find(|w| *w == "some of the page's type has no text object in the layers, so it is left out");
    assert!(note.is_some_and(|w| crate::is_loss(w)), "{:?}", r.warnings);
}

/// Point type that isn't aligned left is matched with the page's type where it draws: right-aligned
/// type ends at its anchor and centered type lies round it, so the page's type there is theirs and
/// nothing is noted as left out. (The box of type that isn't laid out yet runs right from its
/// anchor, past the page's type.)
#[test]
fn right_aligned_and_centered_point_type_takes_the_pages_type_where_it_draws() {
    // "Hi there" in 14 point Helvetica is about 49 points wide. The anchors are 90 and 50 across the
    // art; the page draws the line so that it ends at the first and lies round the second.
    for (align, anchor, at) in [(1, 8231.5, 41.0), (2, 8191.5, 25.5)] {
        let doc = text_document(&[("Hi there\r", align, (anchor, 8180.0), (0.0, 0.0), 0.0)]);
        let art = native_with_text(&layer("Art", true, &text_object(0)), &doc);
        let page = format!("0 1 0 0 setcmykcolor /Helvetica findfont 14 scalefont setfont {at} 61.5 moveto (Hi there) show");
        let r = import(&eps(&page, &art)).unwrap();
        assert_eq!(names(&r.document), ["Art"], "{align}: {:?}", r.warnings);
        let texts: Vec<String> = text_of(&r.document.layers[0]).iter().map(|t| t.plain_text()).collect();
        assert_eq!(texts, ["Hi there"], "{align}: {:?}", r.warnings);
        assert!(!r.warnings.iter().any(|w| crate::is_loss(w)), "{align}: {:?}", r.warnings);
    }
}

/// Centered point type at a heading's size, set tight, is matched with the page's type where it
/// draws, round its anchor. (The box of type that isn't laid out yet runs right from the anchor and
/// holds the right half of the line; with a leading under the type's size it ends at the baseline,
/// so it holds less than the half of the page's type the match needs. At 14 points the 6 points
/// round the box make up for it.)
#[test]
fn centered_point_type_at_a_heading_s_size_takes_the_pages_type_where_it_draws() {
    // A 500 × 150 artboard, its centre (250, 75) the canvas centre 8191.5. "Hi there, hi" in 72 point
    // Helvetica on a 58 point leading is about 348 points wide; its anchor is the artboard's middle,
    // 86.5 points up.
    let doc = text_document(&[("Hi there, hi\r", 2, (8191.5, 8180.0), (0.0, 0.0), 0.0)]).replacen("/1 14.0 /53", "/1 72.0 /4 false /5 58.0 /53", 1);
    let art = native_with_text(&layer("Art", true, &text_object(0)), &doc).replace("0 0 100 100", "0 0 500 150").replacen(
        "%AI3_TemplateBox: 50 50 50 50",
        "%AI3_TemplateBox: 250 75 250 75",
        1,
    );
    let page = "0 1 0 0 setcmykcolor /Helvetica findfont 72 scalefont setfont 76 86.5 moveto (Hi there, hi) show";
    let file = String::from_utf8(eps(page, &art)).unwrap().replacen("%%BoundingBox: 0 0 100 100", "%%BoundingBox: 0 0 500 150", 1);
    let r = import(file.as_bytes()).unwrap();
    assert_eq!(names(&r.document), ["Art"], "{:?}", r.warnings);
    let texts: Vec<String> = text_of(&r.document.layers[0]).iter().map(|t| t.plain_text()).collect();
    assert_eq!(texts, ["Hi there, hi"], "{:?}", r.warnings);
    assert!(!r.warnings.iter().any(|w| crate::is_loss(w)), "{:?}", r.warnings);
}

/// Right-aligned point type that the page draws in another colour differs from the page as type,
/// where it draws, before its anchor: the layers are read and the note says the type differs.
/// (Counted as art, away from the box of type that isn't laid out, it sent the file to its page.)
#[test]
fn right_aligned_point_type_that_differs_from_the_page_differs_as_type() {
    let doc = text_document(&[("Hi there\r", 1, (8231.5, 8180.0), (0.0, 0.0), 0.0)]);
    let art = native_with_text(&layer("Art", true, &text_object(0)), &doc);
    // The text document's type is magenta; the page draws it black, ending at the anchor.
    let page = "0 0 0 1 setcmykcolor /Helvetica findfont 14 scalefont setfont 41 61.5 moveto (Hi there) show";
    let r = import(&eps(page, &art)).unwrap();
    assert_eq!(names(&r.document), ["Art"], "{:?}", r.warnings);
    assert!(r.warnings.iter().any(|w| w.starts_with("the type on the layers differs from the file's own page")), "{:?}", r.warnings);
    assert!(!r.warnings.iter().any(|w| w.starts_with("the art on the layers differs")), "{:?}", r.warnings);
}

/// The tests of lines the page draws as one piece set their type in the bundled Source Sans 3, at
/// 14 points (a space 2.8 points wide, a digit 6.958, "G" 8.638, "O" 9.296), so that where the page
/// draws each word doesn't hang on the fonts installed. [`text_document`] of `stories` in it.
fn sans_text_document(stories: &[Story<'_>]) -> String {
    text_document(stories).replacen("/0 (Helvetica)", "/0 (SourceSans3-Regular)", 1)
}

/// The page's colour and font for the tests of lines the page draws as one piece.
const SANS_PAGE: &str = "0 1 0 0 setcmykcolor /SourceSans3-Regular findfont 14 scalefont setfont";

/// Two text objects on one line, far apart, that the page draws as one piece of type (one string
/// with the space between them): neither holds half of the piece, but each lies in it and is spelled
/// by words of it, so the page's type is theirs and nothing is noted as left out.
#[test]
fn a_line_the_page_draws_as_one_piece_is_the_type_of_the_text_objects_along_it() {
    // "20" starts 20 points across the art, "24" where ten spaces after it end (13.916 + 28).
    let doc = sans_text_document(&[("20\r", 0, (8161.5, 8180.0), (0.0, 0.0), 0.0), ("24\r", 0, (8203.5, 8180.0), (0.0, 0.0), 0.0)]);
    let art = native_with_text(&layer("Art", true, &(text_object(0) + &text_object(1))), &doc);
    let page = format!("{SANS_PAGE} 20 61.5 moveto (20          24) show");
    let r = import(&eps(&page, &art)).unwrap();
    assert_eq!(names(&r.document), ["Art"], "{:?}", r.warnings);
    let texts: Vec<String> = text_of(&r.document.layers[0]).iter().map(|t| t.plain_text()).collect();
    assert_eq!(texts, ["20", "24"], "{:?}", r.warnings);
    assert!(!r.warnings.iter().any(|w| crate::is_loss(w)), "{:?}", r.warnings);
}

/// Type set in All Caps along such a line is its words as it shows them: "go" in All Caps where the
/// page draws "GO" takes it, as "GO" would.
#[test]
fn all_caps_type_along_a_line_the_page_draws_as_one_piece_takes_its_words_in_capitals() {
    // "24" where ten spaces after "GO" end (17.934 + 28); "go" is set in All Caps (key 12, 2).
    let stories = [("go\r", 0, (8161.5, 8180.0), (0.0, 0.0), 0.0), ("24\r", 0, (8207.5, 8180.0), (0.0, 0.0), 0.0)];
    let doc = sans_text_document(&stories).replacen("/1 14.0 /53", "/1 14.0 /12 2 /53", 1);
    let art = native_with_text(&layer("Art", true, &(text_object(0) + &text_object(1))), &doc);
    let page = format!("{SANS_PAGE} 20 61.5 moveto (GO          24) show");
    let r = import(&eps(&page, &art)).unwrap();
    assert_eq!(names(&r.document), ["Art"], "{:?}", r.warnings);
    let texts = text_of(&r.document.layers[0]);
    assert_eq!(texts.iter().map(|t| t.plain_text()).collect::<Vec<_>>(), ["go", "24"], "{:?}", r.warnings);
    assert!(texts[0].runs[0].style.all_caps);
    assert!(!r.warnings.iter().any(|w| crate::is_loss(w)), "{:?}", r.warnings);
}

/// Copies of two text objects stacked on a line: the page draws one of each as a piece of its own,
/// its fill and then its stroke over it in the same place, and the other two as one string. That is
/// two copies of each, not three: with both in the layers there's no loss note, and with one of them
/// missing there is.
#[test]
fn stacked_copies_the_page_draws_in_part_as_one_piece_are_counted_one_to_one() {
    let stroked = "/53 << /99 /CAITextPaint /0 << /0 2 /1 [ 0.0 1.0 0.0 0.0 0.0 ] >> >> /54 << /99 /CAITextPaint /0 << /0 2 /1 [ 1.0 0.0 0.0 0.0 1.0 ] >> >> /57 true /63 1.0";
    let filled = "/53 << /99 /CAITextPaint /0 << /0 2 /1 [ 1.0 0.0 1.0 0.0 0.0 ] >> >>";
    let open = |stories: &[Story<'_>]| {
        // The first two stories, the copies at the back, are stroked too.
        let doc = sans_text_document(stories).replacen(filled, stroked, 2);
        let body: String = (0..stories.len() as u32).map(text_object).collect();
        let piece = |s: &str, x: f64| {
            format!(
                "0 1 0 0 setcmykcolor {x} 61.5 moveto ({s}) show 0 0 0 1 setcmykcolor newpath {x} 61.5 moveto ({s}) false charpath 1 setlinewidth stroke"
            )
        };
        let page = format!("{SANS_PAGE} {} {} 0 1 0 0 setcmykcolor 20 61.5 moveto (20          24) show", piece("20", 20.0), piece("24", 61.916));
        import(&eps(&page, &native_with_text(&layer("Art", true, &body), &doc))).unwrap()
    };
    let left_out = |r: &crate::import::Imported| r.warnings.iter().any(|w| w.contains("some of the page's type has no text object in the layers"));
    let at = |text: &'static str, x: f64| -> Story<'static> { (text, 0, (x, 8180.0), (0.0, 0.0), 0.0) };
    let (one, two) = (at("20\r", 8161.5), at("24\r", 8203.5));
    let r = open(&[one, two, one, two]);
    assert_eq!(names(&r.document), ["Art"], "{:?}", r.warnings);
    assert_eq!(text_of(&r.document.layers[0]).len(), 4, "{:?}", r.warnings);
    assert!(!left_out(&r), "{:?}", r.warnings);
    let r = open(&[one, two, one]);
    assert!(left_out(&r), "{:?}", r.warnings);
}

/// Along a line the page draws as one piece, only the type the page draws there is its type: a
/// text object in the gap, a copy stacked on a text object that already has the whole line, a copy
/// stacked on one of two words spelled alike, text objects in the other order, and words written another way (marks, case) take none of it. What
/// the page doesn't draw is weighed against it as before, and the page's words that nobody has keep
/// the loss note or send the file to its page.
#[test]
fn type_the_page_doesnt_draw_along_a_line_takes_none_of_the_piece() {
    let open = |stories: &[Story<'_>], line: &str| {
        let body: String = (0..stories.len() as u32).map(text_object).collect();
        let art = native_with_text(&layer("Art", true, &body), &sans_text_document(stories));
        let page = format!("{SANS_PAGE} 20 61.5 moveto ({line}) show");
        import(&eps(&page, &art)).unwrap()
    };
    let at = |text: &'static str, x: f64| -> Story<'static> { (text, 0, (x, 8180.0), (0.0, 0.0), 0.0) };
    let texts = |r: &crate::import::Imported| text_of(&r.document.layers[0]).iter().map(|t| t.plain_text()).collect::<Vec<_>>();
    let noted = |r: &crate::import::Imported, note: &str| r.warnings.iter().any(|w| w.contains(note));
    let (left_out, unseen) =
        ("some of the page's type has no text object in the layers", "text objects that the file keeps but its page doesn't draw");
    // A second "24" in the gap: the two the page draws are its type, the third is taken out.
    let r = open(&[at("20\r", 8161.5), at("24\r", 8203.5), at("24\r", 8182.5)], "20          24");
    assert_eq!((names(&r.document), texts(&r)), (vec!["Art".to_string()], vec!["20".to_string(), "24".to_string()]), "{:?}", r.warnings);
    assert!(noted(&r, unseen) && !noted(&r, left_out), "{:?}", r.warnings);
    // A "20" stacked on a text object that has the whole line: its words are taken already.
    let r = open(&[at("20          24\r", 8161.5), at("20\r", 8161.5)], "20          24");
    assert_eq!(texts(&r).len(), 1, "{:?}", r.warnings);
    assert!(noted(&r, unseen), "{:?}", r.warnings);
    // Two "20"s stacked on the first of the page's two (five spaces apart, 13.916 + 14): the second
    // finds that place taken, and the page's other "20" has no text object.
    let r = open(&[at("20\r", 8161.5), at("20\r", 8161.5), at("24\r", 8217.5)], "20     20     24");
    assert!(noted(&r, left_out), "{:?}", r.warnings);
    // "24" where the page draws "20" and the other way round.
    let r = open(&[at("24\r", 8161.5), at("20\r", 8203.5)], "20          24");
    assert!(noted(&r, left_out), "{:?}", r.warnings);
    // "Go!" and "go" where the page draws "GO": the piece isn't theirs. "Go!" keeps its layers and
    // the page's words keep the loss note; "go" is far enough from the page that the file opens as
    // its page.
    let r = open(&[at("Go!\r", 8161.5), at("24\r", 8207.5)], "GO          24");
    assert!(names(&r.document) == ["Art"] && noted(&r, left_out), "{:?}", r.warnings);
    let r = open(&[at("go\r", 8161.5), at("24\r", 8207.5)], "GO          24");
    assert_ne!(names(&r.document), ["Art"], "{:?}", r.warnings);
}

/// Where a text object's type isn't made, the page's line goes into its slot as the page draws it:
/// the text objects along the line don't take it too (it would be drawn twice), and are weighed
/// against the page as before.
#[test]
fn a_line_given_to_a_text_object_without_made_type_isnt_also_the_text_objects_along_it() {
    // Three text objects; the third names a story the text document doesn't have.
    let doc = sans_text_document(&[("20\r", 0, (8161.5, 8180.0), (0.0, 0.0), 0.0), ("24\r", 0, (8203.5, 8180.0), (0.0, 0.0), 0.0)]);
    let art = native_with_text(&layer("Art", true, &(text_object(0) + &text_object(1) + &text_object(2))), &doc);
    let page = format!("{SANS_PAGE} 20 61.5 moveto (20          24) show");
    let r = import(&eps(&page, &art)).unwrap();
    assert_eq!(names(&r.document), ["Art"], "{:?}", r.warnings);
    let texts: Vec<String> = text_of(&r.document.layers[0]).iter().map(|t| t.plain_text()).collect();
    assert_eq!(texts, ["20          24"], "{:?}", r.warnings);
    assert!(r.warnings.iter().any(|w| w.contains("text objects that the file keeps but its page doesn't draw")), "{:?}", r.warnings);
}

/// A line the page draws turned a quarter isn't the type of text objects set level over its words:
/// the file opens as its page, as before.
#[test]
fn a_line_the_page_draws_turned_isnt_the_type_of_level_text_objects_over_its_words() {
    // The page's line runs up from (24, 20); "20" and "24" lie level over where its two words are.
    let doc = sans_text_document(&[("20\r", 0, (8150.5, 8219.5), (0.0, 0.0), 0.0), ("24\r", 0, (8150.5, 8159.5), (0.0, 0.0), 0.0)]);
    let art = native_with_text(&layer("Art", true, &(text_object(0) + &text_object(1))), &doc);
    let page = format!("{SANS_PAGE} gsave 24 20 translate 90 rotate 0 0 moveto (20          24) show grestore");
    let r = import(&eps(&page, &art)).unwrap();
    assert_ne!(names(&r.document), ["Art"], "{:?}", r.warnings);
}

/// A line the page draws turned 30 degrees is the type of text objects set along it at the same
/// turn: nothing is noted as left out. "20" over "24" stacked at the start of such a line doesn't
/// draw the line's "24" (the boxes are compared square to the line, where they don't grow along it),
/// and the page's words keep the loss note.
#[test]
fn a_line_the_page_draws_slanted_is_the_type_of_the_text_objects_set_along_it() {
    let (c, s) = (30f64.to_radians().cos(), 30f64.to_radians().sin());
    // The stories' anchors along a level line from (8161.5, 8180) on the canvas, and the frame they
    // share turns them 30 degrees up (the canvas runs down) round its start.
    let (x0, y0) = (8161.5, 8180.0);
    let around = (x0 - (c * x0 + s * y0), y0 - (c * y0 - s * x0));
    let turned = |stories: &[Story<'_>]| sans_text_document(stories).replace("/2 << /2 [ 1 0 0 1 ", &format!("/2 << /2 [ {c} {} {s} {c} ", -s));
    let at = |text: &'static str, along: f64| -> Story<'static> { (text, 0, (x0 + along, y0), around, 0.0) };
    let open = |stories: &[Story<'_>], line: &str| {
        let body: String = (0..stories.len() as u32).map(text_object).collect();
        let art = native_with_text(&layer("Art", true, &body), &turned(stories));
        let page = format!("{SANS_PAGE} gsave 20 61.5 translate 30 rotate 0 0 moveto ({line}) show grestore");
        import(&eps(&page, &art)).unwrap()
    };
    let left_out = |r: &crate::import::Imported| r.warnings.iter().any(|w| w.contains("some of the page's type has no text object in the layers"));
    // "24" where ten spaces after "20" end (13.916 + 28) along the line.
    let r = open(&[at("20\r", 0.0), at("24\r", 42.0)], "20          24");
    assert_eq!(names(&r.document), ["Art"], "{:?}", r.warnings);
    assert_eq!(text_of(&r.document.layers[0]).iter().map(|t| t.plain_text()).collect::<Vec<_>>(), ["20", "24"], "{:?}", r.warnings);
    assert!(!r.warnings.iter().any(|w| crate::is_loss(w)), "{:?}", r.warnings);
    // "20" over "24" at the start of "20 24 … 28", and "28" where the page draws it (13.916 + 2.8 +
    // 13.916 + 28 along).
    let r = open(&[at("20\r24\r", 0.0), at("28\r", 58.632)], "20 24          28");
    assert!(left_out(&r), "{:?}", r.warnings);
}

/// A ligature along a line the page draws as one piece is the word of a text object only where the
/// page names the letters it draws. The page draws "fine" with its "fi" as one glyph: named `fi`, a
/// glyph whose letters are known, it is the text object's "fine" and nothing is noted as left out;
/// named `uniE028` (a private-use character), at the same place, it could stand for other letters,
/// so the page's word keeps the loss note.
#[test]
fn a_ligature_along_a_line_is_its_text_object_s_word_only_where_its_letters_are_known() {
    let doc = sans_text_document(&[("20\r", 0, (8161.5, 8180.0), (0.0, 0.0), 0.0), ("fine\r", 0, (8203.5, 8180.0), (0.0, 0.0), 0.0)]);
    let art = native_with_text(&layer("Art", true, &(text_object(0) + &text_object(1))), &doc);
    let open = |glyph: &str| {
        // The page's font with code 127 naming the ligature glyph, under the font's own name.
        let page = format!(
            "0 1 0 0 setcmykcolor /SourceSans3-Regular findfont dup length dict copy \
             dup /Encoding StandardEncoding 256 array copy dup 127 /{glyph} put put /SourceSans3-Regular exch definefont \
             14 scalefont setfont 20 61.5 moveto (20          \\177ne) show"
        );
        import(&eps(&page, &art)).unwrap()
    };
    let left_out = |r: &crate::import::Imported| r.warnings.iter().any(|w| w.contains("some of the page's type has no text object in the layers"));
    let r = open("fi");
    assert_eq!(names(&r.document), ["Art"], "{:?}", r.warnings);
    assert_eq!(text_of(&r.document.layers[0]).iter().map(|t| t.plain_text()).collect::<Vec<_>>(), ["20", "fine"], "{:?}", r.warnings);
    assert!(!r.warnings.iter().any(|w| crate::is_loss(w)), "{:?}", r.warnings);
    let r = open("uniE028");
    assert_eq!(names(&r.document), ["Art"], "{:?}", r.warnings);
    assert!(left_out(&r) && r.warnings.iter().any(|w| crate::is_loss(w)), "{:?}", r.warnings);
}

/// A ligature the page shows by a glyph its font's encoding names `uniE028` (a private-use
/// character, without the letters it stands for) is the letters of its text object: the page's type
/// has one, and nothing is noted as left out.
#[test]
fn a_ligature_glyph_without_letters_is_matched_to_its_text_object() {
    let doc = text_document(&[("Quality here\r", 0, (8200.0, 8180.0), (0.0, 0.0), 0.0)]);
    let art = native_with_text(&layer("Art", true, &text_object(0)), &doc);
    let page = "0 0 0 1 setcmykcolor /Helvetica findfont dup length dict copy \
        dup /Encoding StandardEncoding 256 array copy dup 127 /uniE028 put put /Lig exch definefont \
        14 scalefont setfont 58.5 61.5 moveto (Qual\\177y here) show";
    let r = import(&eps(page, &art)).unwrap();
    assert_eq!(names(&r.document), ["Art"], "{:?}", r.warnings);
    assert!(!r.warnings.iter().any(|w| w.contains("so it is left out")), "{:?}", r.warnings);
    assert_eq!(text_of(&r.document.layers[0]).iter().map(|t| t.plain_text()).collect::<Vec<_>>(), ["Quality here"], "{:?}", r.warnings);
}

/// A line break inside a paragraph (`\x03` in the text document) stays a line break in it.
#[test]
fn a_soft_return_is_a_line_break_in_its_paragraph() {
    let doc = text_document(&[("One\\003Two\r", 0, (8200.0, 8180.0), (0.0, 0.0), 0.0)]);
    let art = native_with_text(&(layer("Back", true, &square(10, 10)) + &layer("Words", true, &text_object(0))), &doc);
    let (d, notes) = crate::ai_alone(&private(&art)).unwrap();
    let texts = text_of(&d.layers[1]);
    assert_eq!(texts.len(), 1, "{notes:?}");
    assert_eq!(texts[0].plain_text(), "One\u{2028}Two");
    assert!(texts[0].paras.is_empty(), "one paragraph: {:?}", texts[0].paras);
}

/// A Thai story is one text object however the page splits its type: by word, and its marks
/// above apart from their letters, above the top of its frame.
#[test]
fn a_thai_story_stays_one_text_object() {
    let thai = "\u{0E2A}\u{0E38}\u{0E02}\u{0E2A}\u{0E31}\u{0E19}\u{0E15}\u{0E4C} \u{0E27}\u{0E31}\u{0E19}\u{0E40}\u{0E01}\u{0E34}\u{0E14}";
    let doc = document_of(&[area_frame(10.0, 30.0, 90.0, 60.0)], &[story(&utf16(&format!("{thai}\r")), &[0], "/0 0", "/1 14.0")]);
    let art = native_with_text(&layer("Art", true, &format!("{}\nu\n{}U\n", square(10, 10), frame_object(0, 0))), &doc);
    let mut page = pdf_part(10.0, 86.0);
    let layer_id = page.layers[0].id;
    let style = vectorcraft_doc::CharStyle { size: 14.0, ..Default::default() };
    // Doc y 40 is the frame's top: the words on its first line, the marks a little above it.
    let pieces = [
        ("\u{0E2A}\u{0E38}\u{0E02}\u{0E2A}\u{0E19}\u{0E15}", 10.0, 53.0),
        ("\u{0E27}\u{0E19}\u{0E40}\u{0E01}\u{0E14}", 50.0, 53.0),
        ("\u{0E31}\u{0E4C}", 24.0, 41.0),
        ("\u{0E31}\u{0E34}", 58.0, 41.0),
    ];
    for (i, (text, x, y)) in pieces.iter().enumerate() {
        let t = vectorcraft_doc::TextObject::point(craft_geom::Point::new(*x, *y), text, style.clone());
        let n = Node::new(page.alloc_id(), NodeKind::Text(Box::new(t)));
        page.insert(Some(layer_id), 1 + i, n).unwrap();
    }
    let (d, w, read) = crate::layered_ai(&private(&art), page, vec![], false, false, 1.0).unwrap();
    assert!(read, "{w:?}");
    assert_eq!(names(&d), ["Art"], "{w:?}");
    assert_eq!(all_texts(&d), [thai], "{w:?}");
    assert_eq!(lone_texts(&d.layers[0]).last(), Some(&Some(thai.to_string())), "{w:?}");
}

/// A story of `text` on frame 0 whose layout sets glyphs `advance` wide round the outside of a
/// circle of radius `radius`, the circle's length between their centres `fraction` of an advance.
fn round_story(text: &str, advance: f64, radius: f64, fraction: f64) -> String {
    round_story_with(text, advance, radius, fraction, "")
}

/// The same with `extra` in the line's `G`.
fn round_story_with(text: &str, advance: f64, radius: f64, fraction: f64, extra: &str) -> String {
    let n = text.chars().count();
    let (mut xs, mut ys, mut matrices, mut ends) = (vec![], vec![], vec![], vec![]);
    for i in 0..=n {
        // From the circle's left, clockwise on the canvas (y down), feet towards its centre.
        let angle = std::f64::consts::PI + i as f64 * advance * fraction / radius;
        let along = (-angle.sin(), angle.cos());
        xs.push(radius * angle.cos() - along.0 * advance * 0.5);
        ys.push(radius * angle.sin() - along.1 * advance * 0.5);
        matrices.push(format!("{} {} {} {} 0 0", along.0, along.1, -along.1, along.0));
        ends.push(i as f64 * advance);
    }
    let nums = |v: &[f64]| v.iter().map(|x| format!("{x}")).collect::<Vec<_>>().join(" ");
    format!(
        "<< /0 << /0 ({text}) /5 << /0 [ << /0 << /0 << /0 () /5 << /0 0 >> /6 0 >> >> /1 {n} >> ] >> \
         /6 << /0 [ << /0 << /0 << /0 () /5 0 /6 << /1 12.0 >> >> >> /1 {n} >> ] >> >> /1 << /0 [ << /0 0 >> ] \
         /2 [ << /99 /PC /6 [ << /99 /F /6 [ << /99 /L /6 [ << /99 /S /6 [ << /99 /G {extra} /21 << /1 [ {} ] /2 [ {} ] /3 [ {} ] /4 [ {} ] >> >> ] >> ] >> ] >> ] >> ] >> >>",
        nums(&xs),
        nums(&ys),
        matrices.join(" "),
        nums(&ends)
    )
}

/// The file closes type up round the outside of a curve (its layout puts the glyphs' centres
/// closer than their advances), though the frame has no spacing of its own: the type comes in
/// spaced as the layout is, not at its advances, so it doesn't run on past where the page ends it.
#[test]
fn type_round_a_circle_is_spaced_as_the_file_lays_it_out() {
    // A circle of radius 40 round the middle of the page, in four cubics from its right, clockwise
    // on the page; the type from its left, over the top, round almost all of it.
    let k = 40.0 * 0.552_284_75;
    let points = [
        (90.0, 50.0),
        (90.0, 50.0 - k),
        (50.0 + k, 10.0),
        (50.0, 10.0),
        (50.0 - k, 10.0),
        (10.0, 50.0 - k),
        (10.0, 50.0),
        (10.0, 50.0 + k),
        (50.0 - k, 90.0),
        (50.0, 90.0),
        (50.0 + k, 90.0),
        (90.0, 50.0 + k),
        (90.0, 50.0),
    ];
    let all: Vec<(f64, f64)> = points.iter().map(|(x, y)| canvas(*x, *y)).collect();
    let segment = |i: usize| (0..4).map(|j| format!("{} {}", all[i * 3 + j].0, all[i * 3 + j].1)).collect::<Vec<_>>().join(" ");
    let frame =
        format!("<< /0 << /0 [ 0 0 ] /1 << /0 [ {} ] >> /2 << /0 2 /6 [ 2.0 5.99 ] >> >> >>", (0..4).map(segment).collect::<Vec<_>>().join(" "));
    // Glyphs 5 apart, their centres 5 × 40/48 apart round the circle: spaced 8 above the path.
    let doc = document_of(&[frame], &[round_story("abcdefgh", 5.0, 40.0, 40.0 / 48.0)]);
    let art = native_with_text(&(layer("Back", true, &square(10, 10)) + &layer("Spare", false, &text_object(0))), &doc);
    let r = import(&eps(&page_square(10, 10), &art)).unwrap();
    let texts = text_of(&r.document.layers[1]);
    assert_eq!(texts.len(), 1, "{:?}", r.warnings);
    let t = texts[0];
    assert!(matches!(t.kind, vectorcraft_doc::TextKind::OnPath { .. }), "{:?}", t.kind);
    assert!((t.path_spacing - 8.0).abs() < 0.05, "{}", t.path_spacing);
    // Laid out, the glyphs' centres are 40/48 of their advances apart round the circle.
    let layout = vectorcraft_text::layout(vectorcraft_text::FontDb::global(), t);
    let centres: Vec<(f64, f64)> = layout
        .glyphs
        .iter()
        .map(|g| (g.origin.x + g.angle.cos() * g.advance * 0.5 - 50.0, g.origin.y + g.angle.sin() * g.advance * 0.5 - 50.0, g.advance))
        .map(|(x, y, a)| (y.atan2(x), a))
        .collect();
    assert_eq!(centres.len(), 8);
    for w in centres.windows(2) {
        let turn = (w[1].0 - w[0].0 + std::f64::consts::PI).rem_euclid(std::f64::consts::TAU) - std::f64::consts::PI;
        let ratio = turn.abs() * 40.0 / ((w[0].1 + w[1].1) * 0.5);
        assert!((ratio - 40.0 / 48.0).abs() < 0.01, "{ratio}");
    }
}

/// A story on frame `frame` whose layout keeps its glyphs but not their positions (no key 21 in its
/// glyph run), as some files write it.
fn glyphs_only_story(text: &str, frame: usize) -> String {
    let n = text.chars().count();
    let ids: Vec<String> = (0..n).map(|i| format!("{}", 30 + i)).collect();
    format!(
        "<< /0 << /0 ({text}\\r) /5 << /0 [ << /0 << /0 << /0 () /5 << /0 0 >> /6 0 >> >> /1 {m} >> ] >> \
         /6 << /0 [ << /0 << /0 << /0 () /5 0 /6 << /1 8.0 >> >> >> /1 {m} >> ] >> >> /1 << /0 [ << /0 {frame} >> ] \
         /2 [ << /99 /PC /6 [ << /99 /F /6 [ << /99 /L /14 -6.0 /15 2.0 /6 [ << /99 /S /6 [ << /99 /G /5 [ {} ] /6 << /0 [ << /3 0.0 >> ] /1 [ {n} ] >> >> ] >> ] >> ] >> ] >> ] >> >>",
        ids.join(" "),
        m = n + 1,
    )
}

/// A file whose layout keeps no glyph positions spaces type on a path by the number its frame's
/// options keep at key 4 (at key 18 where key 4 is left out; held to 1000). Where the glyphs stand round the outside of the curve the type comes in
/// spaced at a fifth of it; where they hang inside it (the path turning towards their tops), at half
/// of it. The side is the one the glyphs stand on once laid out, on the path the object ends up
/// with: a path that runs the other way, the same path flipped, or a copy whose own art path runs
/// the other way puts them on the other side. A layout with its glyphs but not their positions is
/// read the same way; one with positions keeps the spacing fitted from them. Type aligned by its
/// ascender takes a number below 0 the other way round: a fifth of it inside the curve, half of it
/// outside. Other alignments and effects, and vertical type, keep no spacing. A frame whose matrix scales its layout up scales
/// the number with it, as it does the type and a fitted spacing.
#[test]
fn type_on_a_path_without_glyph_positions_is_spaced_by_its_frames_number() {
    // A circle of radius 40 round the middle of the page, from its right: clockwise on the page, and
    // the other way round.
    let k = 40.0 * 0.552_284_75;
    let clockwise = [
        (90.0, 50.0),
        (90.0, 50.0 - k),
        (50.0 + k, 10.0),
        (50.0, 10.0),
        (50.0 - k, 10.0),
        (10.0, 50.0 - k),
        (10.0, 50.0),
        (10.0, 50.0 + k),
        (50.0 - k, 90.0),
        (50.0, 90.0),
        (50.0 + k, 90.0),
        (90.0, 50.0 + k),
        (90.0, 50.0),
    ];
    let mut other_way = clockwise;
    other_way.reverse();
    // A frame's segments are in its own space, which its matrix (key 2 of `carries`, if any) scales
    // by `scale` onto the canvas.
    let frame_in = |points: &[(f64, f64); 13], carries: &str, scale: f64| {
        let all: Vec<(f64, f64)> = points.iter().map(|(x, y)| canvas(*x, *y)).map(|(x, y)| (x / scale, y / scale)).collect();
        let segment = |i: usize| (0..4).map(|j| format!("{} {}", all[i * 3 + j].0, all[i * 3 + j].1)).collect::<Vec<_>>().join(" ");
        format!(
            "<< /0 << /0 [ 0 0 ] /1 << /0 [ {} ] >> /2 << /0 2 /6 [ 0.5 1.5 ] {carries} >> >> >>",
            (0..4).map(segment).collect::<Vec<_>>().join(" ")
        )
    };
    let frame = |points: &[(f64, f64); 13], carries: &str| frame_in(points, carries, 1.0);
    let options = "/11 << /4 20 /18 20.0 /6 false >>";
    let frames = [
        frame(&clockwise, options),
        frame(&other_way, options),
        frame(&clockwise, "/11 << /0 true /4 20 /18 20.0 /6 false >>"),
        frame(&clockwise, "/11 << /2 0 /4 20 /18 20.0 /6 false >>"),
        frame(&clockwise, "/11 << /1 1 /4 20 /18 20.0 /6 false >>"),
        frame(&clockwise, &format!("/1 2 {options}")),
        frame(&clockwise, options),
        frame(&clockwise, options),
        frame(&clockwise, options),
        frame_in(&clockwise, &format!("/2 [ 2 0 0 2 0 0 ] {options}"), 2.0),
        frame(&clockwise, "/11 << /18 20.0 /6 false >>"),
        frame(&clockwise, "/11 << /4 5000 /6 false >>"),
        frame(&clockwise, "/11 << /2 0 /4 -20 /18 -20.0 /6 false >>"),
        frame(&other_way, "/11 << /2 0 /4 -20 /18 -20.0 /6 false >>"),
        frame(&clockwise, "/11 << /2 2 /4 20 /18 20.0 /6 false >>"),
    ];
    let mut stories: Vec<String> = (0..6usize).map(|i| story("ABC\\r", &[i], "/0 0", "/1 8.0")).collect();
    stories.push(glyphs_only_story("ABC", 6));
    // Glyphs 5 apart, their centres 5 × 40/48 apart round the circle: fitted at 8 above the path.
    stories.push(round_story("abcdefgh", 5.0, 40.0, 40.0 / 48.0).replacen("<< /0 0 >> ]", "<< /0 7 >> ]", 1));
    stories.push(story("ABC\\r", &[8], "/0 0", "/1 8.0"));
    stories.push(story("ABC\\r", &[9], "/0 0", "/1 8.0"));
    stories.push(story("ABC\\r", &[10], "/0 0", "/1 8.0"));
    stories.extend((11..15usize).map(|i| story("ABC\\r", &[i], "/0 0", "/1 8.0")));
    let doc = document_of(&frames, &stories);
    // The last object is a copy whose own art path is the circle drawn the other way round from
    // its frame's.
    let art_circle: String = {
        let p = |i: usize| format!("{} {}", other_way[i].0, other_way[i].1);
        let mut out = format!("{} m\n", p(0));
        for s in 0..4 {
            out += &format!("{} {} {} c\n", p(s * 3 + 1), p(s * 3 + 2), p(s * 3 + 3));
        }
        out
    };
    let copy = format!(
        "/AI11Text :\n0 /FreeUndo ,\n0 /FrameIndex ,\n8 /StoryIndex ,\n/Art :\nX=\n{art_circle}N\n;\n/ConfiningPath ,\n2 /TextAntialiasing ,\n;\n"
    );
    let objects: String = (0..8).map(text_object).collect::<String>() + &copy + &(9..15).map(text_object).collect::<String>();
    let art = native_with_text(&(layer("Back", true, &square(10, 10)) + &layer("Spare", false, &objects)), &doc);
    let r = import(&eps(&page_square(10, 10), &art)).unwrap();
    let texts = text_of(&r.document.layers[1]);
    assert_eq!(texts.len(), 15, "{:?}", r.warnings);
    // How far the middle of the laid-out glyphs' outlines stands from the circle's centre.
    let reach = |t: &vectorcraft_doc::TextObject| {
        let layout = vectorcraft_text::layout(vectorcraft_text::FontDb::global(), t);
        let (sum, n) = layout
            .glyphs
            .iter()
            .filter(|g| !g.outline.elements().is_empty())
            .map(|g| kurbo::Shape::bounding_box(&g.outline).center())
            .fold((0.0, 0.0), |(s, n), c| (s + (c.x - 50.0).hypot(c.y - 50.0), n + 1.0));
        assert!(n > 0.0, "glyphs drawn");
        sum / n
    };
    let spacings: Vec<f64> = texts.iter().map(|t| t.path_spacing).collect();
    for i in [0, 1, 2, 6, 8, 9] {
        let outside = reach(texts[i]) > 40.0;
        let scale = if i == 9 { 2.0 } else { 1.0 };
        let expected = scale * if outside { 4.0 } else { 10.0 };
        assert!((spacings[i] - expected).abs() < 1e-9, "object {i}, outside {outside}: {spacings:?}");
    }
    // The path the other way round, flipped, or the copy's own path the other way round, puts the
    // glyphs on the other side.
    assert!((spacings[0] - spacings[1]).abs() > 1.0, "{spacings:?}");
    assert!((spacings[1] - spacings[2]).abs() < 1e-9, "{spacings:?}");
    assert!((spacings[0] - spacings[8]).abs() > 1.0, "{spacings:?}");
    // Aligned by the ascender, a number below 0 closes the glyphs up where the path turns towards
    // their tops, at a fifth of it, and opens them up at half of it on the other side.
    for (below, above) in [(12, 0), (13, 1)] {
        let expected = if spacings[above] < 5.0 { -10.0 } else { -4.0 };
        assert!((spacings[below] - expected).abs() < 1e-9, "object {below}: {spacings:?}");
    }
    // Above 0 aligned by the ascender, under Skew, vertical, and aligned by the center, the number
    // isn't taken.
    assert_eq!((spacings[3], spacings[4], spacings[5], spacings[14]), (0.0, 0.0, 0.0, 0.0));
    // A layout without positions is read as none; one with positions keeps its fit.
    assert!((spacings[6] - spacings[0]).abs() < 1e-9, "{spacings:?}");
    assert!((spacings[7] - 8.0).abs() < 0.05, "{spacings:?}");
    // On the same path as the first: key 18 where key 4 is left out gives the same spacing, and a
    // number past 1000 is held to 1000.
    assert!((spacings[10] - spacings[0]).abs() < 1e-9, "{spacings:?}");
    assert!((spacings[11] - spacings[0] / 20.0 * 1000.0).abs() < 1e-9, "{spacings:?}");
}

/// Type on a closed path whose object's own path in the art is its frame's curve drawn from another
/// anchor and the other way round stays where the frame puts it, as the page draws it: the
/// brackets are places on the frame's path, and carried as fractions onto a path that starts
/// elsewhere they would land elsewhere (#13186). Three stories on identical frames, centred near
/// the frame's start; the second object has its own path from another anchor the other way round,
/// the third from another anchor the same way round.
#[test]
fn path_type_whose_own_path_starts_elsewhere() {
    let k = 40.0 * 0.552_284_75;
    // The frame: a circle round the page's middle from its top, counterclockwise on the page.
    let points = [
        (50.0, 90.0),
        (50.0 - k, 90.0),
        (10.0, 50.0 + k),
        (10.0, 50.0),
        (10.0, 50.0 - k),
        (50.0 - k, 10.0),
        (50.0, 10.0),
        (50.0 + k, 10.0),
        (90.0, 50.0 - k),
        (90.0, 50.0),
        (90.0, 50.0 + k),
        (50.0 + k, 90.0),
        (50.0, 90.0),
    ];
    let all: Vec<(f64, f64)> = points.iter().map(|(x, y)| canvas(*x, *y)).collect();
    let segment = |i: usize| (0..4).map(|j| format!("{} {}", all[i * 3 + j].0, all[i * 3 + j].1)).collect::<Vec<_>>().join(" ");
    let segs = (0..4).map(segment).collect::<Vec<_>>().join(" ");
    let frame = format!("<< /0 << /0 [ 0 0 ] /1 << /0 [ {segs} ] >> /2 << /0 2 /6 [ 3.98 3.97 ] >> >> >>");
    let stories: Vec<String> = (0..3usize).map(|i| story("ABCDEFG\\r", &[i], "/0 2", "/1 8.0")).collect();
    let doc = document_of(&[frame.clone(), frame.clone(), frame], &stories);
    // The second object's own path: the same circle from its right, the other way round.
    let own =
        format!("90 50 m\n90 {a} {b} 10 50 10 c\n{a} 10 10 {a} 10 50 c\n10 {b} {a} 90 50 90 c\n{b} 90 90 {b} 90 50 c\n", a = 50.0 - k, b = 50.0 + k);
    // The third object's own path: the same circle from its right, the same way round.
    let turned =
        format!("90 50 m\n90 {b} {b} 90 50 90 c\n{a} 90 10 {b} 10 50 c\n10 {a} {a} 10 50 10 c\n{b} 10 90 {a} 90 50 c\n", a = 50.0 - k, b = 50.0 + k);
    let with_own = |story: usize, path: &str| {
        format!(
            "/AI11Text :\n0 /FreeUndo ,\n0 /FrameIndex ,\n{story} /StoryIndex ,\n/Art :\nX=\n{path}N\n;\n/ConfiningPath ,\n2 /TextAntialiasing ,\n;\n"
        )
    };
    let objects = text_object(0) + &with_own(1, &own) + &with_own(2, &turned);
    let art = native_with_text(&(layer("Back", true, &square(10, 10)) + &layer("Spare", false, &objects)), &doc);
    let r = import(&eps(&page_square(10, 10), &art)).unwrap();
    let texts = text_of(&r.document.layers[1]);
    assert_eq!(texts.len(), 3, "{:?}", r.warnings);
    // The middle of the laid-out glyphs' outlines, and which way round the circle they run (the
    // sign of the turn from the first glyph to the last about its centre).
    let laid_out = |t: &vectorcraft_doc::TextObject| {
        let layout = vectorcraft_text::layout(vectorcraft_text::FontDb::global(), t);
        let c: Vec<kurbo::Point> =
            layout.glyphs.iter().filter(|g| !g.outline.elements().is_empty()).map(|g| kurbo::Shape::bounding_box(&g.outline).center()).collect();
        assert!(c.len() > 1, "glyphs drawn");
        let n = c.len() as f64;
        let middle = c.iter().fold((0.0, 0.0), |(x, y), p| (x + p.x / n, y + p.y / n));
        let (first, last) = (c[0] - kurbo::Point::new(50.0, 50.0), c[c.len() - 1] - kurbo::Point::new(50.0, 50.0));
        (middle, first.cross(last).signum())
    };
    let (a, a_way) = laid_out(texts[0]);
    // All centred at the bottom of the circle on the page, running the same way.
    assert!((a.0 - 48.0).abs() < 2.0 && (a.1 - 86.0).abs() < 2.0, "{a:?}");
    for t in &texts[1..] {
        let (b, b_way) = laid_out(t);
        assert!((b.0 - a.0).abs() < 0.5 && (b.1 - a.1).abs() < 0.5, "{a:?} {b:?}");
        assert_eq!(a_way, b_way);
    }
}

/// Type aligned to its path by its ascender: the file's baselines run on a smaller circle than the
/// path, and the type comes in spaced as it runs along the path, not along those baselines.
#[test]
fn aligned_type_round_a_circle_runs_along_its_path_as_the_file_lays_it_out() {
    let k = 40.0 * 0.552_284_75;
    let points = [
        (90.0, 50.0),
        (90.0, 50.0 - k),
        (50.0 + k, 10.0),
        (50.0, 10.0),
        (50.0 - k, 10.0),
        (10.0, 50.0 - k),
        (10.0, 50.0),
        (10.0, 50.0 + k),
        (50.0 - k, 90.0),
        (50.0, 90.0),
        (50.0 + k, 90.0),
        (90.0, 50.0 + k),
        (90.0, 50.0),
    ];
    let all: Vec<(f64, f64)> = points.iter().map(|(x, y)| canvas(*x, *y)).collect();
    let segment = |i: usize| (0..4).map(|j| format!("{} {}", all[i * 3 + j].0, all[i * 3 + j].1)).collect::<Vec<_>>().join(" ");
    let frame = format!(
        "<< /0 << /0 [ 0 0 ] /1 << /0 [ {} ] >> /2 << /0 2 /6 [ 2.0 5.99 ] /11 << /2 0 >> >> >> >>",
        (0..4).map(segment).collect::<Vec<_>>().join(" ")
    );
    // Baselines 10 inside the circle of radius 40. Along the path the centres of glyphs 5 wide are
    // 5 × 40/48 apart (spacing 8), so on the baselines they are 5 × 30/48 apart.
    let doc = document_of(&[frame], &[round_story_with("abcdefgh", 5.0, 30.0, 30.0 / 48.0, "/0 << /0 [ 0 10 ] >>")]);
    let art = native_with_text(&(layer("Back", true, &square(10, 10)) + &layer("Spare", false, &text_object(0))), &doc);
    let r = import(&eps(&page_square(10, 10), &art)).unwrap();
    let texts = text_of(&r.document.layers[1]);
    assert_eq!(texts.len(), 1, "{:?}", r.warnings);
    let t = texts[0];
    assert_eq!(t.path_align, vectorcraft_doc::PathAlign::Ascender);
    assert!((t.path_spacing - 8.0).abs() < 0.05, "{}", t.path_spacing);
    let layout = vectorcraft_text::layout(vectorcraft_text::FontDb::global(), t);
    let centres: Vec<(f64, f64)> = layout
        .glyphs
        .iter()
        .map(|g| (g.origin.x + g.angle.cos() * g.advance * 0.5 - 50.0, g.origin.y + g.angle.sin() * g.advance * 0.5 - 50.0, g.advance))
        .map(|(x, y, a)| (y.atan2(x), a))
        .collect();
    assert_eq!(centres.len(), 8);
    for w in centres.windows(2) {
        let turn = (w[1].0 - w[0].0 + std::f64::consts::PI).rem_euclid(std::f64::consts::TAU) - std::f64::consts::PI;
        let ratio = turn.abs() * 40.0 / ((w[0].1 + w[1].1) * 0.5);
        assert!((ratio - 40.0 / 48.0).abs() < 0.01, "{ratio}");
    }
}

/// Type aligned to a circle by its ascender, center or descender, in the default face at 12 pt: the
/// file's baselines lie inside the path by the top of the face's em box (its `BASE` table's
/// `ideo` -170 plus one em), half the height of its H's top (656 units) or the bottom of its
/// bounding box (-295), and laid out, the type's baselines lie where the file has them.
#[test]
fn aligned_type_lies_as_far_from_its_path_as_the_file_lays_it_out() {
    let k = 40.0 * 0.552_284_75;
    let points = [
        (90.0, 50.0),
        (90.0, 50.0 - k),
        (50.0 + k, 10.0),
        (50.0, 10.0),
        (50.0 - k, 10.0),
        (10.0, 50.0 - k),
        (10.0, 50.0),
        (10.0, 50.0 + k),
        (50.0 - k, 90.0),
        (50.0, 90.0),
        (50.0 + k, 90.0),
        (90.0, 50.0 + k),
        (90.0, 50.0),
    ];
    let all: Vec<(f64, f64)> = points.iter().map(|(x, y)| canvas(*x, *y)).collect();
    let segment = |i: usize| (0..4).map(|j| format!("{} {}", all[i * 3 + j].0, all[i * 3 + j].1)).collect::<Vec<_>>().join(" ");
    for (key, align, inside) in [
        (0, vectorcraft_doc::PathAlign::Ascender, 0.83 * 12.0),
        (2, vectorcraft_doc::PathAlign::Center, 0.328 * 12.0),
        (1, vectorcraft_doc::PathAlign::Descender, -0.295 * 12.0),
    ] {
        let frame = format!(
            "<< /0 << /0 [ 0 0 ] /1 << /0 [ {} ] >> /2 << /0 2 /6 [ 2.0 5.99 ] /11 << /2 {key} >> >> >> >>",
            (0..4).map(segment).collect::<Vec<_>>().join(" ")
        );
        let radius = 40.0 - inside;
        let doc = document_of(&[frame], &[round_story_with("abcdefgh", 5.0, radius, radius / 48.0, &format!("/0 << /0 [ 0 {inside:.3} ] >>"))]);
        let art = native_with_text(&(layer("Back", true, &square(10, 10)) + &layer("Spare", false, &text_object(0))), &doc);
        let r = import(&eps(&page_square(10, 10), &art)).unwrap();
        let texts = text_of(&r.document.layers[1]);
        assert_eq!(texts.len(), 1, "{align:?}: {:?}", r.warnings);
        assert_eq!(texts[0].path_align, align);
        let layout = vectorcraft_text::layout(vectorcraft_text::FontDb::global(), texts[0]);
        assert_eq!(layout.glyphs.len(), 8);
        // The four cubics stray up to 0.011 from the circle.
        for g in &layout.glyphs {
            let (x, y) = (g.origin.x + g.angle.cos() * g.advance * 0.5 - 50.0, g.origin.y + g.angle.sin() * g.advance * 0.5 - 50.0);
            assert!((x.hypot(y) - radius).abs() < 0.02, "{align:?}: {} from the center, want {radius}", x.hypot(y));
        }
    }
}

#[test]
fn threaded_area_type_flows_through_its_frames() {
    let frames = [
        format!("<< /0 << /0 [ 0 0 ] /1 << /0 [ {} ] >> /2 << /0 1 >> >> >>", canvas_rect(10.0, 60.0, 40.0, 80.0)),
        format!("<< /0 << /0 [ 0 0 ] /1 << /0 [ {} ] >> /2 << /0 1 >> >> >>", canvas_rect(50.0, 60.0, 80.0, 80.0)),
    ];
    let doc = document_of(&frames, &[story("A story in two frames\\r", &[0, 1], "/0 0", "/1 10.0")]);
    let art = native_with_text(&(layer("Back", true, &square(10, 10)) + &layer("Spare", false, &(frame_object(0, 0) + &frame_object(0, 1)))), &doc);
    let r = import(&eps(&page_square(10, 10), &art)).unwrap();
    let texts = text_of(&r.document.layers[1]);
    assert_eq!(texts.len(), 2, "{:?}", r.warnings);
    assert_eq!(texts[0].plain_text(), "A story in two frames");
    assert_eq!(texts[1].plain_text(), "");
    let ids: Vec<_> = r.document.layers[1].children().unwrap().iter().map(|n| n.id).collect();
    assert_eq!(r.document.text_threads, [ids]);
}

/// A filled bar of the art from x 40 to 60, the whole page high, made a wrap object with an offset
/// of 2 points when `wrap` is set.
fn wrap_bar(wrap: bool) -> String {
    let dict = "%_/ArtDictionary :\n%_0 /Bool (AI11TextWrapInvert) ,\n%_2 /Real (AI11TextWrapOffset) ,\n%_;\n%_\n";
    format!("0 0 1 0 k\n40 0 m\n40 100 L\n60 100 L\n60 0 L\nf\n{}", if wrap { dict } else { "" })
}

/// A story long enough to fill several lines of a 10-point area type frame.
const WRAP_STORY: &str = "Text flows around the bar in the middle of its frame when the bar is a wrap object\\r";

/// The `.ai` editing data of area type from x 10 to 90 of the art, with `below` before it and
/// `above` after it in its layer, and `other` on a layer above → the document read from it alone.
fn wrapped_area(below: &str, above: &str, other: Option<&str>) -> Document {
    let doc = document_of(&[area_frame(10.0, 10.0, 90.0, 90.0)], &[story(WRAP_STORY, &[0], "/0 0", "/1 10.0")]);
    let mut layers = layer("Art", true, &format!("{below}\n{}{above}", frame_object(0, 0)));
    if let Some(other) = other {
        layers += &layer("Top", true, other);
    }
    let (d, notes) = crate::ai_alone(&private(&native_with_text(&layers, &doc))).unwrap();
    assert!(!notes.iter().any(|n| n.contains("couldn't be read")), "{notes:?}");
    d
}

/// The area type of `d` (its first text object).
fn area_text(d: &Document) -> vectorcraft_doc::TextObject {
    let mut found = None;
    d.walk(|n| {
        if let NodeKind::Text(t) = &n.kind
            && found.is_none()
        {
            found = Some((**t).clone());
        }
    });
    found.expect("area type")
}

#[test]
fn wrap_area_after_open() {
    let d = wrapped_area("", &wrap_bar(true), None);
    let t = area_text(&d);
    assert_eq!(t.wrap.len(), 1, "one wrap shape, the bar's");
    assert_eq!(t.wrap[0].wrap, vectorcraft_doc::TextWrap { offset: 2.0, invert: false });
    // Each line keeps to one side of the bar and its 2-point offset.
    let lay = vectorcraft_text::layout(vectorcraft_text::FontDb::global(), &t);
    assert!(lay.lines.len() > 1);
    let spans: Vec<(f64, f64)> = lay.lines.iter().map(|l| l.avail).collect();
    assert!(spans.iter().all(|(a, b)| *b <= 38.0 + 1e-6 || *a >= 62.0 - 1e-6), "{spans:?}");
    assert!(spans.iter().any(|(_, b)| *b <= 38.0 + 1e-6) && spans.iter().any(|(a, _)| *a >= 62.0 - 1e-6), "{spans:?}");
    // A wrap object below the type, or on another layer, doesn't wrap it.
    assert!(area_text(&wrapped_area(&wrap_bar(true), "", None)).wrap.is_empty());
    assert!(area_text(&wrapped_area("", "", Some(&wrap_bar(true)))).wrap.is_empty());
}

#[test]
fn no_wrap_metadata_unchanged() {
    let d = wrapped_area("", &wrap_bar(false), None);
    let t = area_text(&d);
    assert!(t.wrap.is_empty());
    let mut wraps = 0;
    d.walk(|n| wraps += usize::from(n.extras().wrap.is_some()));
    assert_eq!(wraps, 0);
    // The lines span the frame, through the bar.
    let lay = vectorcraft_text::layout(vectorcraft_text::FontDb::global(), &t);
    assert!(
        lay.lines.iter().all(|l| l.avail.0 <= 10.0 + 1e-6 && l.avail.1 >= 90.0 - 1e-6),
        "{:?}",
        lay.lines.iter().map(|l| l.avail).collect::<Vec<_>>()
    );
}

/// A text object that is itself a wrap object keeps its options when its type is made from the
/// text document.
#[test]
fn a_wrapped_text_object_stays_a_wrap_object() {
    let doc = document_of(
        &[area_frame(10.0, 10.0, 90.0, 90.0), point_frame(45.0, 50.0)],
        &[story(WRAP_STORY, &[0], "/0 0", "/1 10.0"), story("Mid\\r", &[1], "/0 0", "/1 10.0")],
    );
    let dict = "%_/ArtDictionary :\n%_0 /Bool (AI11TextWrapInvert) ,\n%_4 /Real (AI11TextWrapOffset) ,\n%_;\n%_\n";
    let layers = layer("Art", true, &format!("{}{}{dict}", frame_object(0, 0), frame_object(1, 0)));
    let (d, notes) = crate::ai_alone(&private(&native_with_text(&layers, &doc))).unwrap();
    let kids = d.layers[0].children().unwrap();
    assert_eq!(kids.len(), 2, "{notes:?}");
    assert_eq!(kids[1].extras().wrap, Some(vectorcraft_doc::TextWrap { offset: 4.0, invert: false }), "{notes:?}");
    let NodeKind::Text(area) = &kids[0].kind else { panic!("area type") };
    assert_eq!(area.wrap.len(), 1, "the area type wraps around the text object above it");
}

/// A Large Canvas editing copy is written at 1/N scale: the wrap offset is scaled with the art.
#[test]
fn wrap_offset_on_a_large_canvas() {
    let dict = "%_/ArtDictionary :\n%_0.5 /Real (AI11TextWrapOffset) ,\n%_0 /Bool (AI11TextWrapInvert) ,\n%_;\n%_\n";
    let art = native_large_canvas(10.0, 10.0, &layer("Art", true, &format!("0 0 1 0 k\n5 5 m\n5.4 5 L\n5.4 5.4 L\n5 5.4 L\nf\n{dict}")));
    let r = import(&eps(&page_square(50, 50), &art)).unwrap();
    let kids = r.document.layers[0].children().unwrap();
    assert_eq!(kids[0].extras().wrap.map(|w| w.offset), Some(5.0), "{:?}", r.warnings);
    // A `.ai`'s art is scaled when its page is read in its units: the offset with it.
    let art = native_large_canvas(100.0, 10.0, &layer("Art", true, &format!("{}\n{dict}", square(10, 10))));
    let (d, w, read) = crate::layered_ai(&private(&art), pdf_part(10.0, 86.0), vec![], false, false, 1.0).unwrap();
    assert!(read, "{w:?}");
    assert_eq!(d.layers[0].children().unwrap()[0].extras().wrap.map(|w| w.offset), Some(0.5), "{w:?}");
}

/// Replacing a group containing either threaded frame must use the PDF page instead.
#[test]
fn unread_group_holding_threaded_frame_falls_back() {
    let frames = [
        format!("<< /0 << /0 [ 0 0 ] /1 << /0 [ {} ] >> /2 << /0 1 >> >> >>", canvas_rect(50.0, 10.0, 54.0, 14.0)),
        format!("<< /0 << /0 [ 0 0 ] /1 << /0 [ {} ] >> /2 << /0 1 >> >> >>", canvas_rect(70.0, 10.0, 74.0, 14.0)),
    ];
    let text = document_of(&frames, &[story("Threaded\\r", &[0, 1], "/0 0", "/1 10.0")]);
    for removed in [0, 1] {
        let grouped = os1_group(&format!("{}\n{}\nZZ", square(if removed == 0 { 50 } else { 70 }, 10), frame_object(0, removed)));
        let other = frame_object(0, 1 - removed);
        let art = native_with_text(&(layer("Back", true, &square(10, 10)) + &layer("Mixed", true, &format!("{grouped}\n{other}"))), &text);
        let (doc, notes, read) = crate::layered_ai(&private(&art), pdf_three_squares(), vec![], false, true, 1.0).unwrap();
        assert!(!read, "removed frame {removed}: {notes:?}");
        assert_eq!(names(&doc), ["Layer 1"]);
        assert!(notes.iter().any(|n| n.contains("an unread object holds a frame of threaded type")), "removed frame {removed}: {notes:?}");
    }
}

/// Replacing an unread group may still discard a single-frame text object.
#[test]
fn unread_group_holding_single_frame_uses_page_art() {
    let frame = format!("<< /0 << /0 [ 0 0 ] /1 << /0 [ {} ] >> /2 << /0 1 >> >> >>", canvas_rect(50.0, 10.0, 54.0, 14.0));
    let text = document_of(&[frame], &[story("Single\\r", &[0], "/0 0", "/1 10.0")]);
    let grouped = os1_group(&format!("{}\n{}\nZZ", square(50, 10), frame_object(0, 0)));
    let art = native_with_text(&(layer("Back", true, &square(10, 10)) + &layer("Mixed", true, &grouped)), &text);
    let (doc, notes, read) = crate::layered_ai(&private(&art), pdf_two_squares(), vec![], false, false, 1.0).unwrap();
    assert!(read, "{notes:?}");
    assert_eq!(names(&doc), ["Back", "Mixed"]);
    assert!(doc.text_threads.is_empty());
}

/// The page's type inside an unread object's box comes in once, with the page's art that replaces
/// the object, whether every text object's type is made from the text document or not.
#[test]
fn page_type_inside_an_unread_object_comes_in_with_its_page_art() {
    let unread = os1_group("0 0 1 0 k\n20 10 m\n50 10 L\n50 30 L\n20 30 L\nf\nZZ");
    let page = "0 0 0 1 setcmykcolor /Helvetica findfont 14 scalefont setfont 58.5 61.5 moveto (Hi there) show \
                1 0 0 0 setcmykcolor 20 10 moveto 50 10 lineto 50 30 lineto 20 30 lineto closepath fill \
                0 0 0 1 setcmykcolor /Helvetica findfont 8 scalefont setfont 22 14 moveto (Ex) show";
    let made = text_document(&[("Hi there\r", 0, (8200.0, 8180.0), (0.0, 0.0), 0.0)]);
    let unmade =
        last_frame_unread(&text_document(&[("Hi there\r", 0, (8200.0, 8180.0), (0.0, 0.0), 0.0), ("Note\r", 0, (8200.0, 8120.0), (0.0, 0.0), 0.0)]));
    for (doc, objects) in [(made, text_object(0)), (unmade, text_object(0) + &text_object(1))] {
        let art = native_with_text(&(layer("Words", true, &objects) + &layer("Mixed", true, &unread)), &doc);
        let r = import(&eps(page, &art)).unwrap();
        assert_eq!(names(&r.document), ["Words", "Mixed"], "{:?}", r.warnings);
        let mut texts = all_texts(&r.document);
        texts.retain(|t| !t.is_empty());
        assert_eq!(texts, ["Hi there", "Ex"], "{:?}", r.warnings);
        assert!(!r.warnings.iter().any(|w| w.starts_with("some of the page's type")), "{:?}", r.warnings);
        assert!(r.warnings.iter().any(|w| w.contains("`ZZ` (1)")), "{:?}", r.warnings);
    }
}

#[test]
fn shown_type_the_page_draws_in_pieces_comes_whole_from_the_text_document() {
    // Type on a path the page draws letter by letter: the letters lie on the path, and only the
    // text document's type object comes in.
    let (a, b) = (canvas(10.0, 50.0), canvas(90.0, 50.0));
    let path = format!(
        "<< /0 << /0 [ 0 0 ] /1 << /0 [ {} {} {} {} {} {} {} {} ] >> /2 << /0 2 /6 [ 0 0.99 ] >> >> >>",
        a.0, a.1, a.0, a.1, b.0, b.1, b.0, b.1
    );
    let doc = document_of(&[path], &[story("Letters\\r", &[0], "/0 0", "/1 12.0")]);
    let art = native_with_text(&layer("Art", true, &text_object(0)), &doc);
    let letters: String = "Letters".chars().enumerate().map(|(i, c)| format!("{} 50 moveto ({c}) show ", 12 + 7 * i)).collect();
    let page = format!("0 0 0 1 setcmykcolor /Helvetica findfont 12 scalefont setfont {letters}");
    let r = import(&eps(&page, &art)).unwrap();
    let mut all = vec![];
    r.document.walk(|n| {
        if let NodeKind::Text(t) = &n.kind {
            all.push(t.plain_text());
        }
    });
    assert_eq!(all, ["Letters"], "{:?}", r.warnings);
    assert!(!r.warnings.iter().any(|w| w.contains("page's type")), "{:?}", r.warnings);
}

#[test]
fn a_copied_area_type_object_is_framed_where_its_own_art_path_is() {
    // The text document's frame is the original's (art 10..60 × 20..40); this copy's own `/Art`
    // path puts it at 30..80 × 50..70.
    let area = format!("<< /0 << /0 [ 0 0 ] /1 << /0 [ {} ] >> /2 << /0 1 >> >> >>", canvas_rect(10.0, 20.0, 60.0, 40.0));
    let doc = document_of(&[area], &[story("Copied\r", &[0], "/0 0", "/1 8.0")]);
    let copy = "/AI11Text :\n0 /FreeUndo ,\n0 /FrameIndex ,\n0 /StoryIndex ,\n/Art :\nX=\n30 50 m\n80 50 L\n80 70 L\n30 70 L\nN\n;\n/ConfiningPath ,\n2 /TextAntialiasing ,\n;\n";
    let art = native_with_text(&(layer("Back", true, &square(10, 10)) + &layer("Spare", false, copy)), &doc);
    let r = import(&eps(&page_square(10, 10), &art)).unwrap();
    let texts = text_of(&r.document.layers[1]);
    assert_eq!(texts.len(), 1, "{:?}", r.warnings);
    let vectorcraft_doc::TextKind::Area { frame } = &texts[0].kind else { panic!("area type: {:?}", texts[0].kind) };
    // Art y 50..70 is 30..50 down the 100 pt page.
    let b = frame.bounds().unwrap();
    assert!((b.x0 - 30.0).abs() < 1e-6 && (b.y0 - 30.0).abs() < 1e-6 && (b.x1 - 80.0).abs() < 1e-6 && (b.y1 - 50.0).abs() < 1e-6, "{b:?}");
}

/// The lines a file laid area type out in stay in use whatever frame the import gives it: its own
/// art path, a little off the text document's or of another shape, and one made taller for its type.
#[test]
fn area_type_keeps_its_files_lines_in_the_frame_the_import_gives_it() {
    let rect = "30 50 m\n80 50 L\n80 70 L\n30 70 L";
    let wider = "30 50 m\n80.4 50 L\n80.4 70 L\n30 70 L";
    let slanted = "28 50 m\n82 50 L\n80 70 L\n30 70 L";
    let (short, short_slanted) = ("30 66 m\n80 66 L\n80 70 L\n30 70 L", "28 66 m\n82 66 L\n80 70 L\n30 70 L");
    for (path, height) in [(rect, 20.0), (wider, 20.0), (slanted, 20.0), (short, 4.0), (short_slanted, 4.0)] {
        let (x, y) = canvas(30.0, 63.0);
        let segment = |n: usize| format!("<< /99 /L /6 [ << /99 /S /0 << /0 [ 0.0 0.0 ] >> /15 << /0 {n} >> >> ] >>");
        let lines = format!(
            "/2 [ << /99 /PC /6 [ << /99 /F /0 << /0 [ {x} {y} ] >> /6 [ << /99 /R /6 [ << /99 /R /6 [ {} {} ] >> ] >> ] >> ] >> ]",
            segment(8),
            segment(6)
        );
        let story = story("one two three\r", &[0], "/0 0", "/1 8.0").replace("/1 << /0 [ << /0 0 >> ]", &format!("/1 << /0 [ << /0 0 >> ] {lines}"));
        let doc = document_of(&[area_frame(30.0, 50.0, 80.0, 70.0)], &[story]);
        let object = format!(
            "/AI11Text :\n0 /FreeUndo ,\n0 /FrameIndex ,\n0 /StoryIndex ,\n/Art :\nX=\n{path}\nN\n;\n/ConfiningPath ,\n2 /TextAntialiasing ,\n;\n"
        );
        let art = native_with_text(&(layer("Back", true, &square(10, 10)) + &layer("Spare", false, &object)), &doc);
        let r = import(&eps(&page_square(10, 10), &art)).unwrap();
        let texts = text_of(&r.document.layers[1]);
        let [t] = texts.as_slice() else { panic!("{path}: {:?}", r.warnings) };
        let vectorcraft_doc::TextKind::Area { frame } = &t.kind else { panic!("area type: {:?}", t.kind) };
        let made = frame.bounds().unwrap().height();
        assert_eq!(made > height + 0.1, height < 8.0, "{path}: {made}");
        assert_eq!(t.source_lines_in_use().map(|l| l.ends.as_slice()), Some(&[8, 13][..]), "{path}");
    }
}

/// The text document of area type of one line of 8 points, `text` in its frame `[x0, y0, x1, y1]`,
/// its baseline 7 points below the frame's top.
fn area_document(text: &str, [x0, y0, x1, y1]: [f64; 4]) -> String {
    let frame = format!("<< /0 << /0 [ 0 0 ] /1 << /0 [ {} ] >> /2 << /0 1 >> >> >>", canvas_rect(x0, y0, x1, y1));
    let story = story(&format!("{text}\r"), &[0], "/0 0", "/1 8.0");
    laid_out_in_a_line(&document_of(&[frame], &[story]), 0, canvas(x0, y1 - 7.0), text.len() + 1)
}

/// The text document `doc` with the story of frame `frame` laid out in one line of `n` characters,
/// which starts at `(x, y)` on the canvas.
fn laid_out_in_a_line(doc: &str, frame: usize, (x, y): (f64, f64), n: usize) -> String {
    let story = format!("/1 << /0 [ << /0 {frame} >> ]");
    assert_eq!(doc.matches(&story).count(), 1, "one story of frame {frame}");
    let line = format!(
        "/2 [ << /99 /PC /6 [ << /99 /F /0 << /0 [ {x} {y} ] >> /6 [ << /99 /R /6 [ << /99 /R /6 [ << /99 /L /6 [ \
         << /99 /S /0 << /0 [ 0.0 0.0 ] >> /15 << /0 {n} >> >> ] >> ] >> ] >> ] >> ] >> ]"
    );
    doc.replace(&story, &format!("{story} {line}"))
}

/// The text object of frame `frame` of story `story`, its frame `[x0, y0, x1, y1]` drawn by the
/// operators `paint` and `op`.
fn framed_object(story: u32, frame: u32, [x0, y0, x1, y1]: [f64; 4], paint: &str, op: &str) -> String {
    format!(
        "/AI11Text :\n0 /FreeUndo ,\n{frame} /FrameIndex ,\n{story} /StoryIndex ,\n/Art :\nX=\n{paint}\n{x0} {y0} m\n{x1} {y0} L\n{x1} {y1} L\n{x0} {y1} L\n{op}\nX+\n;\n\
         /ConfiningPath ,\n2 /TextAntialiasing ,\n;\n"
    )
}

/// A red fill.
const RED_FILL: &str = "0 1 1 0 1 0 0 Xa";

/// Is `n`'s box in the document `[x0, y0, x1, y1]` of the art, whose page is 100 points high?
fn is_at(n: &Node, [x0, y0, x1, y1]: [f64; 4]) -> bool {
    n.geometric_bounds().is_some_and(|b| [b.x0 - x0, b.y0 - (100.0 - y1), b.x1 - x1, b.y1 - (100.0 - y0)].iter().all(|d| d.abs() < 1e-6))
}

#[test]
fn a_filled_text_frame_stays_behind_its_type() {
    // GUARDS: the page shows the filled frame; the layers had only its type, with no warning.
    let at = [30.0, 50.0, 80.0, 70.0];
    let art = native_with_text(&layer("Art", true, &framed_object(0, 0, at, RED_FILL, "f")), &area_document("Filled", at));
    let page = "1 0 0 setrgbcolor 30 50 50 20 rectfill 0 0 0 1 setcmykcolor /Helvetica findfont 8 scalefont setfont 30 63 moveto (Filled) show";
    let r = import(&eps(page, &art)).unwrap();
    assert_eq!(kinds(&r.document.layers[0]), ["text"], "{:?}", r.warnings);
    let frame = r.document.layers[0].children().unwrap()[0].type_path_shape().expect("the frame's paint");
    assert!(is_at(&frame, at), "{frame:?}");
    assert_eq!(frame.appearance.fill_paint().color(), Some(vectorcraft_color::Color::rgb(1.0, 0.0, 0.0)));
}

#[test]
fn each_frame_of_threaded_type_keeps_its_own_paint() {
    // GUARDS: the paint belongs to the frame, not to the story its frames share.
    let (first, second) = ([10.0, 70.0, 40.0, 82.0], [50.0, 70.0, 80.0, 82.0]);
    let frame = |[x0, y0, x1, y1]: [f64; 4], next: &str| {
        format!("<< /0 << /0 [ 0 0 ] /1 << /0 [ {} ] >> /2 << /0 1 {next} >> >> >>", canvas_rect(x0, y0, x1, y1))
    };
    let doc = document_of(&[frame(first, ""), frame(second, "")], &[story("Words that flow on\\r", &[0, 1], "/0 0", "/1 8.0")]);
    let objects = framed_object(0, 0, first, RED_FILL, "f") + &framed_object(0, 1, second, "0 0 1 0 0 0 1 Xa", "f");
    let (d, notes) = crate::ai_alone(&private(&native_with_text(&layer("Art", true, &objects), &doc))).unwrap();
    let fills: Vec<_> = text_of(&d.layers[0]).iter().map(|t| t.type_path_appearance().and_then(|a| a.fill_paint().color())).collect();
    let rgb = vectorcraft_color::Color::rgb;
    assert_eq!(fills, [Some(rgb(1.0, 0.0, 0.0)), Some(rgb(0.0, 0.0, 1.0))], "{notes:?}");
    assert_eq!(d.text_threads.len(), 1, "{notes:?}");
}

#[test]
fn the_paint_of_a_text_s_path_stays_on_the_path_its_type_is_on() {
    // GUARDS: type on a path has a `/ConfiningPath` too; its stroke is the path's, at its weight on
    // a Large Canvas as on any other.
    let (a, b) = (canvas(10.0, 70.0), canvas(60.0, 70.0));
    let path = format!("<< /0 << /0 [ 0 0 ] /1 << /0 [ {0} {1} {0} {1} {2} {3} {2} {3} ] >> /2 << /0 2 /6 [ 0.0 1.0 ] >> >> >>", a.0, a.1, b.0, b.1);
    let doc = document_of(&[path], &[story("On a path\\r", &[0], "/0 0", "/1 8.0")]);
    let text = "/AI11Text :\n0 /FreeUndo ,\n0 /FrameIndex ,\n0 /StoryIndex ,\n/Art :\nX=\n0 0 1 0 0 0 1 XA\n3 w\n10 70 m\n60 70 L\nS\nX+\n;\n/ConfiningPath ,\n;\n";
    let plain = format!("{text}10 40 m\n60 40 L\nS\n");
    for scale in ["", "%AI24_LargeCanvasScale: 10\n"] {
        let art = native_with_text(&layer("Art", true, &plain), &doc).replace("%AI5_NumLayers", &format!("{scale}%AI5_NumLayers"));
        let (d, notes) = crate::ai_alone(&private(&art)).unwrap();
        assert_eq!(kinds(&d.layers[0]), ["text", "path"], "{notes:?}");
        let [text, path] = d.layers[0].children().unwrap().as_slice() else { panic!("{notes:?}") };
        let on = text.type_path_shape().expect("the path's paint");
        assert_eq!(on.appearance.items, path.appearance.items, "painted as the next path: {notes:?}");
        let (b, c) = (on.geometric_bounds().unwrap(), path.geometric_bounds().unwrap());
        assert!((b.x0 - c.x0).abs() < 1e-6 && (b.x1 - c.x1).abs() < 1e-6, "{b:?} {c:?}");
    }
}

/// The objects of `n`, each with its opacity, and the opacity that what paints in it gets from all
/// the objects round it.
fn opacities(n: &Node, round: f32, out: &mut Vec<(&'static str, f32)>) {
    let own = round * n.opacity;
    match &n.kind {
        NodeKind::Path { .. } => out.push(("path", own)),
        NodeKind::Text(t) => {
            out.extend(t.type_path_appearance().map(|a| ("path", own * a.items[0].opacity())));
            out.push(("text", own));
        }
        _ => n.children().into_iter().flatten().for_each(|c| opacities(c, own, out)),
    }
}

#[test]
fn a_transparency_written_after_a_text_object_is_its_frame_s_too() {
    // GUARDS: the `Xy` after a text object set its type's transparency alone, behind it an opaque frame.
    let at = [30.0, 50.0, 80.0, 70.0];
    let import = |object: &str, doc: &str| {
        let (d, notes) = crate::ai_alone(&private(&native_with_text(&layer("Art", true, object), doc))).unwrap();
        let mut out = vec![];
        opacities(&d.layers[0], 1.0, &mut out);
        (out, d.layers[0].children().unwrap().len(), notes)
    };
    let half = |paint: &str, after: &str| framed_object(0, 0, at, paint, "f") + after;
    // The second frame is too short for its line here: its type is in a taller one, and its box a path.
    let short = [30.0, 50.0, 80.0, 53.0];
    let after = "0 0.5 0 0 0 Xy\n0 0 Xd\n6 () XW\n";
    let (out, objects, notes) = import(&half(RED_FILL, after), &area_document("Half", at));
    assert_eq!((out, objects), (vec![("path", 0.5), ("text", 0.5)], 1), "{notes:?}");
    let shorter = framed_object(0, 0, short, RED_FILL, "f") + after;
    let (out, objects, notes) = import(&shorter, &area_document("Half", short));
    assert_eq!((out, objects), (vec![("path", 0.5), ("text", 0.5)], 1), "{notes:?}");
    // A frame whose art sets its own keeps it.
    let own = half(&format!("0 0.25 0 0 0 Xy\n{RED_FILL}"), "0 1 0 0 0 Xy\n0 0 Xd\n6 () XW\n");
    let (out, _, notes) = import(&own, &area_document("Own", at));
    assert_eq!(out, [("path", 0.25), ("text", 1.0)], "{notes:?}");
}

#[test]
fn a_framed_text_at_the_depth_limit_keeps_its_transparency() {
    // GUARDS: the group round a frame and its type is merged away at the depth limit, and the
    // object's transparency, hidden state and lock must not go with it.
    let short = [30.0, 50.0, 80.0, 53.0];
    let deep = vectorcraft_doc::MAX_DEPTH - 2;
    for (state, shown) in [("", true), ("1 Xw\n", false)] {
        let object = framed_object(0, 0, short, RED_FILL, "f");
        let body = format!("{}{state}0 0.5 0 0 0 Xy\n{object}{}", "u\n".repeat(deep), "U\n".repeat(deep));
        let (d, notes) = crate::ai_alone(&private(&native_with_text(&layer("Art", true, &body), &area_document("Deep", short)))).unwrap();
        let mut out = vec![];
        opacities(&d.layers[0], 1.0, &mut out);
        assert_eq!(out, [("path", 0.5), ("text", 0.5)], "{notes:?}");
        d.walk(|n| assert!(n.children().is_some() || n.visible == shown, "{n:?}"));
    }
}

#[test]
fn a_painted_text_frame_too_short_for_its_type_keeps_its_size() {
    // GUARDS: the type gets a taller frame to show in; its box must not be painted that tall.
    let at = [30.0, 50.0, 80.0, 53.0];
    let art = native_with_text(&layer("Art", true, &framed_object(0, 0, at, RED_FILL, "f")), &area_document("Short", at));
    let (d, notes) = crate::ai_alone(&private(&art)).unwrap();
    assert!(notes.iter().any(|n| n.contains("taller frames")), "{notes:?}");
    let mut painted = vec![];
    d.walk(|n| match n.kind {
        NodeKind::Path { .. } => painted.push(n.clone()),
        _ => painted.extend(n.type_path_shape()),
    });
    assert!(matches!(painted.as_slice(), [one] if is_at(one, at)), "{painted:?}");
}

/// The notes on the type made from the text document are given once for the file, each with the count
/// of the text objects on the layers, in the opacity masks and in the symbols together.
#[test]
fn a_note_on_made_type_counts_the_layers_the_masks_and_the_symbols_together() {
    let short = [30.0, 50.0, 80.0, 53.0];
    let tall = [30.0, 50.0, 80.0, 70.0];
    // How many text objects are on the layer, how many masks hold one, and how many symbols do.
    for (at, on_layer, in_masks, in_symbols) in [
        (short, 1, 2, 2),
        (short, 1, 0, 0),
        (short, 0, 1, 0),
        (short, 0, 0, 1),
        (short, 1, 0, 3),
        // However many masks a file has, it has as many notes as a file with one.
        (short, 0, 40, 0),
        (tall, 1, 2, 2),
    ] {
        let what = format!("{at:?}: {on_layer} on the layer, {in_masks} masks, {in_symbols} symbols");
        let object = framed_object(0, 0, at, RED_FILL, "n");
        let defs: String = (0..in_symbols).map(|i| symbol_def(&format!("S{i}"), &object, 5)).collect();
        let body = square(10, 10) + "\n" + &masked_by(&object).repeat(in_masks) + &object.repeat(on_layer);
        // The paragraph has a Kinsoku set of the file's own.
        let doc = area_document("Short", at).replacen("/0 << ", "/0 << /4 << /0 [ << /0 << /0 (House) >> >> ] >> ", 1);
        let doc = doc.replacen("/5 << /0 0 >>", "/5 << /0 0 /27 0 >>", 1);
        assert_eq!((doc.matches("(House)").count(), doc.matches("/27 0").count()), (1, 1), "{what}");
        let layers = format!("%AI5_Begin_NonPrinting\n{defs}%AI5_End_NonPrinting--\n{}", layer("Art", true, &body));
        let (d, notes) = crate::ai_alone(&private(&native_with_text(&layers, &doc))).unwrap();

        let mut made_in_symbols = vec![];
        d.symbols.iter().for_each(|s| symbol_texts(&s.art, &mut made_in_symbols));
        let mut made_on_layer = vec![];
        symbol_texts(&d.layers[0], &mut made_on_layer);
        assert_eq!((made_on_layer.len(), mask_texts(&d).len(), made_in_symbols.len()), (on_layer, in_masks, in_symbols), "{what}: {notes:?}");

        let taller = (at == short).then(|| {
            format!(
                "area type in frames too short for a line of the font it shows in got taller frames ({}): their type wouldn't show otherwise",
                on_layer + in_masks + in_symbols
            )
        });
        let want: Vec<String> = taller.into_iter().chain([crate::import::ate::KINSOKU_SETS_LEFT_OUT.to_string()]).collect();
        let on_type: Vec<String> = notes.iter().filter(|n| n.contains("too short for a line") || n.contains("Kinsoku")).cloned().collect();
        assert_eq!(on_type, want, "{what}");
    }
}

#[test]
fn type_taken_from_the_page_keeps_its_frame_s_paint_once() {
    // GUARDS: without its story the type is the page's, which has no frame to paint; the page's own
    // drawing of the frame, close round its type, would come in with the type as well.
    let at = [28.0, 48.0, 50.0, 62.0];
    let object = framed_object(7, 0, at, "0 0 1 0 0 0 1 XA\n1 w", "s");
    let art = native_with_text(&layer("Art", true, &object), &area_document("Other", at));
    let page = "0 0 1 setrgbcolor 1 setlinewidth 28 48 22 14 rectstroke 0 setgray /Helvetica findfont 8 scalefont setfont 30 52 moveto (Page) show";
    let r = import(&eps(page, &art)).unwrap();
    let mut painted = vec![];
    r.document.walk(|n| match n.kind {
        NodeKind::Path { .. } => painted.push(n.clone()),
        _ => painted.extend(n.type_path_shape()),
    });
    assert_eq!(r.document.layers[0].name.as_deref(), Some("Art"), "{:?}", r.warnings);
    assert!(matches!(painted.as_slice(), [one] if is_at(one, at)), "{painted:?} {:?}", r.warnings);
    let mut text = 0;
    r.document.walk(|n| text += usize::from(matches!(n.kind, NodeKind::Text(_))));
    assert_eq!(text, 1, "{:?}", r.warnings);
}

/// The blue 1 pt stroke of the frame of [`paths_beside_a_page_frame`].
const BLUE_FRAME: &str = "0 0 1 0 0 0 1 XA\n1 w";

/// The paths of the document of the EPS of the page `page` and the text object of
/// [`type_taken_from_the_page_keeps_its_frame_s_paint_once`], whose frame `paint` strokes, each with
/// its first stroke's color and its anchor count; a frame's paint counts as a path.
fn paths_beside_a_page_frame(paint: &str, page: &str) -> (Vec<(Option<vectorcraft_color::Color>, usize)>, Vec<String>) {
    let at = [28.0, 48.0, 50.0, 62.0];
    let object = framed_object(7, 0, at, paint, "s");
    let art = native_with_text(&layer("Art", true, &object), &area_document("Other", at));
    let r = import(&eps(page, &art)).unwrap();
    let mut painted = vec![];
    r.document.walk(|n| match n.kind {
        NodeKind::Path { .. } => painted.push(n.clone()),
        _ => painted.extend(n.type_path_shape()),
    });
    let paths = painted
        .iter()
        .map(|n| {
            let NodeKind::Path { path, .. } = &n.kind else { panic!("{n:?}") };
            (n.appearance.stroke_paint().color(), path.subpaths.iter().map(|s| s.anchors.len()).sum())
        })
        .collect();
    (paths, r.warnings)
}

#[test]
fn a_page_path_across_a_text_frame_s_box_stays_beside_its_paint() {
    // GUARDS: every path of the page within half a point of the frame's box was taken for the page's
    // drawing of the frame and left out, so a diagonal line corner to corner went.
    let type_ = "0 setgray /Helvetica findfont 8 scalefont setfont 30 52 moveto (Page) show";
    let frame = "0 0 1 setrgbcolor 1 setlinewidth 28 48 22 14 rectstroke";
    let line = "0 0 1 setrgbcolor 1 setlinewidth 28 48 moveto 50 62 lineto stroke";
    let (paths, warnings) = paths_beside_a_page_frame(BLUE_FRAME, &format!("{frame} {line} {type_}"));
    let mut anchors: Vec<_> = paths.iter().map(|(_, n)| *n).collect();
    anchors.sort_unstable();
    assert_eq!(anchors, [2, 4], "the line and the frame once: {paths:?} {warnings:?}");
    let blue = |c: &Option<vectorcraft_color::Color>| c.is_some_and(|c| c.to_rgb().iter().zip([0.0, 0.0, 1.0]).all(|(x, y)| (x - y).abs() < 0.01));
    assert!(paths.iter().all(|(c, _)| blue(c)), "{paths:?}");
}

#[test]
fn a_page_rectangle_on_a_text_frame_in_another_paint_stays() {
    // GUARDS: a rectangle the page draws on the frame's outline in a paint the frame does not have is
    // an object of its own, not the page's drawing of the frame.
    let type_ = "0 setgray /Helvetica findfont 8 scalefont setfont 30 52 moveto (Page) show";
    let frame = "0 0 1 setrgbcolor 1 setlinewidth 28 48 22 14 rectstroke";
    let red = "1 0 0 setrgbcolor 1 setlinewidth 28 48 22 14 rectstroke";
    let (paths, warnings) = paths_beside_a_page_frame(BLUE_FRAME, &format!("{frame} {red} {type_}"));
    let near = |want: [f32; 3]| {
        let is = |c: &Option<vectorcraft_color::Color>| c.is_some_and(|c| c.to_rgb().iter().zip(want).all(|(x, y)| (x - y).abs() < 0.01));
        paths.iter().filter(|(c, n)| is(c) && *n == 4).count()
    };
    assert_eq!((paths.len(), near([0.0, 0.0, 1.0]), near([1.0, 0.0, 0.0])), (2, 1, 1), "{paths:?} {warnings:?}");
}

#[test]
fn a_page_s_dashed_frame_written_as_a_longer_pattern_is_left_out() {
    // GUARDS: `[2 2]` and `[2 2 2 2]` draw the same dashes; comparing the arrays as written kept the
    // page's drawing of the dashed frame beside the frame's paint.
    let type_ = "0 setgray /Helvetica findfont 8 scalefont setfont 30 52 moveto (Page) show";
    let frame = "0 0 1 setrgbcolor 1 setlinewidth [2 2 2 2] 0 setdash 28 48 22 14 rectstroke [] 0 setdash";
    let (paths, warnings) = paths_beside_a_page_frame(&format!("{BLUE_FRAME}\n[2 2] 0 d"), &format!("{frame} {type_}"));
    assert_eq!(paths.len(), 1, "the frame once: {paths:?} {warnings:?}");
}

/// A variable library whose visibility variable `v_shown` names the object `box_1`.
fn visibility_of_box_1() -> String {
    use vectorcraft_testkit::ai::{XmlValue, variable_library_data, xml_element, xml_node};
    let uid = "/XMLUIDREF : (box_x5F_1) ;";
    let attributes = [("trait", XmlValue::Str("visibility")), ("varName", XmlValue::Unicode("v_shown")), ("docRef", XmlValue::Raw(uid))];
    let declared = xml_node(1, "variable", XmlValue::Str(""), &attributes, &[]);
    let set = xml_element("variableSet", &[("locked", "none")], &[xml_element("variables", &[], &[declared])]);
    variable_library_data(&xml_element("variableSets", &[], &[set]))
}

#[test]
fn a_visibility_variable_shows_and_hides_type_and_its_frame_together() {
    // GUARDS: the variable bound the type alone, so its filled box stayed when it hid the object.
    fn shown(n: &Node, round: bool, out: &mut Vec<&'static str>) {
        let on = round && n.visible;
        let mut add = |what| {
            if on {
                out.push(what)
            }
        };
        match &n.kind {
            NodeKind::Path { .. } => add("path"),
            NodeKind::Text(t) => {
                if t.type_path_appearance().is_some() {
                    add("path");
                }
                add("text");
            }
            _ => n.children().into_iter().flatten().for_each(|c| shown(c, on, out)),
        }
    }
    use vectorcraft_testkit::ai::named;
    // A frame its type fits, and one that is too short for it (a path behind the type).
    for at in [[30.0, 50.0, 80.0, 70.0], [30.0, 50.0, 80.0, 53.0]] {
        for hidden in [false, true] {
            let object = format!("{}{}{}", if hidden { "1 Xw\n" } else { "" }, framed_object(0, 0, at, RED_FILL, "f"), named("box_x5F_1"));
            let art = native_with_text(&(visibility_of_box_1() + &layer("Art", true, &object)), &area_document("Box", at));
            let (mut d, notes) = crate::ai_alone(&private(&art)).unwrap();
            let seen = |d: &Document| {
                let mut out = vec![];
                shown(&d.layers[0], true, &mut out);
                out
            };
            let all = vec!["path", "text"];
            assert_eq!(seen(&d), if hidden { vec![] } else { all.clone() }, "{at:?} {notes:?}");
            // What applying a data set does: it sets `visible` of each object the variable binds.
            let bound = d.variables.objects_of("v_shown").to_vec();
            for (visible, expected) in [(hidden, if hidden { all.clone() } else { vec![] }), (!hidden, if hidden { vec![] } else { all.clone() })] {
                for id in &bound {
                    d.node_mut(*id).unwrap().visible = visible;
                }
                assert_eq!(seen(&d), expected, "{at:?}, hidden {hidden}, set {visible}: {notes:?}");
            }
        }
    }
}

#[test]
fn an_objects_on_path_group_keeps_its_framed_type() {
    // GUARDS: an object more in the group, or a group round its type, made it a plain group.
    use vectorcraft_testkit::ai::{on_path_member, on_path_options, on_path_record};
    let ids = ["0a6d1e52-0000-4000-8000-000000000001", "0a6d1e52-0000-4000-8000-000000000002", "0a6d1e52-0000-4000-8000-000000000003"];
    let record = on_path_record("Adobe Align On Path", &ids, &on_path_options(2, 4, 0.0, "")); // brand-ok: the record's name in the files
    for at in [[30.0, 50.0, 60.0, 70.0], [30.0, 50.0, 60.0, 53.0]] {
        for transparency in ["", "0 0.5 0 0 0 Xy\n"] {
            let group = format!(
                "0 Ae\nu\n/ConstraintGroup :\n128 /GroupType ,\n;\n0 0 1 0 0 0 1 XA\n2 w\n20 20 m\n50 60 L\n90 20 L\nS\n{}{}\n{}{}{transparency}{}U\n",
                on_path_member(ids[0], None, 0.0),
                square(10, 10),
                on_path_member(ids[1], Some(0), 0.0),
                framed_object(0, 0, at, RED_FILL, "f"),
                on_path_member(ids[2], Some(1), 0.0)
            );
            let art = native_with_text(&(record.clone() + &layer("Art", true, &group)), &area_document("Tag", at));
            let (d, notes) = crate::ai_alone(&private(&art)).unwrap();
            let group = &d.layers[0].children().unwrap()[0];
            let on_path = group.extras().objects_on_path.as_deref();
            let on_path = on_path.unwrap_or_else(|| panic!("{at:?} {transparency:?}: a plain group of {:?}: {notes:?}", kinds(group)));
            let children: Vec<vectorcraft_doc::NodeId> = group.children().unwrap().iter().map(|c| c.id).collect();
            assert_eq!(on_path.members.len(), 2);
            assert!(on_path.members.iter().all(|m| children.contains(&m.id)), "its members are in the group: {on_path:?} {children:?}");
            assert_eq!(children.len(), 3, "{:?}", kinds(group));
        }
    }
}

#[test]
fn the_frame_of_type_that_clips_its_group_paints_behind_what_it_clips() {
    // GUARDS: a clipping path's fill paints under the art it clips; type's frame is its own art, so
    // it is neither clipped by the type nor one of the objects it clips. The second frame is made
    // taller, and its type must still clip.
    for at in [[10.0, 50.0, 60.0, 70.0], [10.0, 50.0, 60.0, 53.0]] {
        let body = format!("q\n{}\n{}Q\n", square(20, 55), framed_object(0, 0, at, RED_FILL, "f"));
        let art = native_with_text(&layer("Art", true, &body), &area_document("Clip", at));
        let (d, notes) = crate::ai_alone(&private(&art)).unwrap();
        let group = &d.layers[0].children().unwrap()[0];
        let NodeKind::Group { children, clip: true } = &group.kind else { panic!("{group:#?} {notes:?}") };
        assert_eq!(kinds(group), ["text", "path"], "{notes:?}");
        assert!(children[0].clip_paint().background.is_some(), "{notes:?}");
    }
}

#[test]
fn a_visibility_variable_and_an_asset_hold_a_framed_text_at_the_depth_limit() {
    // GUARDS: both held the group round the frame and its type, which the depth limit merges away,
    // so they held nothing.
    let short = [30.0, 50.0, 80.0, 53.0];
    let deep = vectorcraft_doc::MAX_DEPTH - 2;
    let object = framed_object(0, 0, short, RED_FILL, "f") + &vectorcraft_testkit::ai::named("box_x5F_1");
    let object = object + "%_/ArtDictionary :\n%_2 /Real (artId) ,\n%_;\n%_\n";
    let body = format!("{}{object}{}", "u\n".repeat(deep), "U\n".repeat(deep));
    let art =
        native_with_text(&(assets_record(&[("Box", &[2])]) + &visibility_of_box_1() + &layer("Art", true, &body)), &area_document("Deep", short));
    let (d, notes) = crate::ai_alone(&private(&art)).unwrap();
    let mut leaves = vec![];
    d.walk(|n| leaves.extend(n.children().is_none().then_some(n.id)));
    assert_eq!(leaves.len(), 2, "{notes:?}");
    assert_eq!(d.variables.objects_of("v_shown"), leaves, "{notes:?}");
    assert_eq!(d.assets.iter().map(|a| a.nodes.as_slice()).collect::<Vec<_>>(), [leaves.as_slice()], "{notes:?}");
}

#[test]
fn a_masked_framed_text_object_masks_each_of_its_page_parts_once() {
    // GUARDS: the object's mask went on the group round the frame and the page's parts of its type,
    // one of which has a mask of its own; and that group took that part's mask past the depth limit.
    let (art, mut page) = masked_text_object_and_page();
    // The page draws the frame too, under the same mask.
    let fill = vectorcraft_doc::FillLayer::new(vectorcraft_color::Paint::solid(vectorcraft_color::Color::rgb(1.0, 0.0, 0.0)));
    let look = vectorcraft_doc::Appearance { items: vec![vectorcraft_doc::AppearanceItem::Fill(fill)], ..Default::default() };
    let mut drawn = Node::path(page.alloc_id(), craft_geom::shapes::rectangle(craft_geom::Rect::new(57.0, 25.0, 98.0, 75.0)), look);
    let first = page.layers[0].id;
    drawn.extras_mut().mask = page.layers[0].children().unwrap()[0].extras().mask.clone();
    page.insert(Some(first), 0, drawn).unwrap();
    let framed = framed_object(0, 0, [57.0, 25.0, 98.0, 75.0], RED_FILL, "f");
    let art = art.replace(&text_object(0), &framed);
    assert!(art.contains("/ConfiningPath"));
    fn masks(n: &Node, round: usize, out: &mut Vec<(&'static str, usize)>) {
        let here = round + usize::from(n.extras().mask.is_some());
        match &n.kind {
            NodeKind::Path { .. } => out.push(("path", here)),
            NodeKind::Text(_) => out.push(("text", here)),
            _ => n.children().into_iter().flatten().for_each(|c| masks(c, here, out)),
        }
    }
    // In a layer alone, and as deep as an object can be and keep its mask.
    for groups in [0, vectorcraft_doc::MAX_DEPTH - 3] {
        let end = "(AI9_Mask) ,\n%_;\n";
        let art = art.replace(&framed, &format!("{}{framed}", "u\n".repeat(groups))).replace(end, &format!("{end}{}", "U\n".repeat(groups)));
        let (d, w, read) = crate::layered_ai(&private(&art), page.clone(), vec![], false, false, 1.0).unwrap();
        assert!(read, "{groups}: {w:?}");
        let mut out = vec![];
        d.layers.iter().for_each(|l| masks(l, 0, &mut out));
        assert_eq!(out, [("path", 1), ("text", 1), ("text", 1), ("text", 1)], "{groups}: {w:?}");
    }
}

#[test]
fn a_masked_page_part_of_a_deep_see_through_framed_text_stays() {
    // GUARDS: the frame beside the page's one part of the type had the two put in a group, which took
    // the part's mask past the depth limit, so the part went; or it was painted at full opacity.
    for (object, part) in [(0.5, 1.0), (0.5, 0.25)] {
        let (art, mut page) = masked_text_object_and_page();
        let parts = std::sync::Arc::make_mut(&mut page.layers[0]).children_mut().unwrap();
        parts.truncate(1);
        std::sync::Arc::make_mut(&mut parts[0]).opacity = part;
        let groups = vectorcraft_doc::MAX_DEPTH - 3;
        let framed = framed_object(0, 0, [57.0, 25.0, 98.0, 75.0], RED_FILL, "f");
        let end = "(AI9_Mask) ,\n%_;\n";
        let art = art
            .replace(&text_object(0), &format!("{}0 {object} 0 0 0 Xy\n{framed}", "u\n".repeat(groups)))
            .replace(end, &format!("{end}{}", "U\n".repeat(groups)));
        let (d, w, read) = crate::layered_ai(&private(&art), page, vec![], false, false, 1.0).unwrap();
        assert!(read, "{w:?}");
        let mut out = vec![];
        d.walk(|n| out.extend(n.children().is_none().then(|| (matches!(n.kind, NodeKind::Text(_)), n.opacity, n.extras().mask.is_some()))));
        let opacity = if part < 1.0 { part } else { object };
        assert_eq!(out, [(true, opacity, true)], "{w:?}");
        assert!(w.iter().any(|n| n.contains("nested too deep")), "{w:?}");
    }
}

/// A copy of flipped type on a path takes its own `/Art` path, and that path is the one that flips.
#[test]
fn a_copied_flipped_type_on_a_path_flips_its_own_art_path() {
    let (a, b) = (canvas(10.0, 20.0), canvas(60.0, 20.0));
    let path = format!(
        "<< /0 << /0 [ 0 0 ] /1 << /0 [ {} {} {} {} {} {} {} {} ] >> /2 << /0 2 /6 [ 0.0 1.0 ] /11 << /0 true >> >> >> >>",
        a.0, a.1, a.0, a.1, b.0, b.1, b.0, b.1
    );
    let doc = document_of(&[path], &[story("Copied\r", &[0], "/0 0", "/1 8.0")]);
    let copy = "/AI11Text :\n0 /FreeUndo ,\n0 /FrameIndex ,\n0 /StoryIndex ,\n/Art :\nX=\n30 50 m\n80 50 L\nN\n;\n/ConfiningPath ,\n2 /TextAntialiasing ,\n;\n";
    let art = native_with_text(&(layer("Back", true, &square(10, 10)) + &layer("Spare", false, copy)), &doc);
    let r = import(&eps(&page_square(10, 10), &art)).unwrap();
    let texts = text_of(&r.document.layers[1]);
    assert_eq!(texts.len(), 1, "{:?}", r.warnings);
    let vectorcraft_doc::TextKind::OnPath { path, .. } = &texts[0].kind else { panic!("type on a path: {:?}", texts[0].kind) };
    // The copy's path runs from x 30 to x 80 at art y 50, so flipped it starts at x 80, 50 down the page.
    let Some(kurbo::PathEl::MoveTo(first)) = path.to_bezpath().elements().first().copied() else { panic!("a path") };
    assert_eq!((first.x, first.y), (80.0, 50.0));
}

/// A raster print page can carry a fully vector editing copy. The legacy mesh has no
/// opacity operand and its vector mask hides half of it: ignoring either loses this import.
#[test]
fn raster_print_page_recovers_legacy_mesh_vector_mask_and_editable_curve() {
    let mesh = "/Mesh X!\n%_/DeviceRGB /CS X#\n\
        %_[0 0 1 20 20 20 30 1 30 20 1] /N X#\n\
        %_[0 0 1 20 60 30 60 1 20 50 1] /N X#\n\
        %_[0 0 1 60 60 60 50 1 50 60 1] /N X#\n\
        %_[0 0 1 60 20 50 20 1 60 30 1] /N X#\n%_/E X#\n/End X!\n";
    let mask = "%_/ArtDictionary :\n%_/Mask :\n%_X=\n%_1 g\n%_20 20 m\n%_20 60 L\n%_40 60 L\n%_40 20 L\n%_f\n%_X+\n%_(Art) ,\n%_1 /Bool (Clipping) ,\n%_1 /Bool (Linked) ,\n%_; (AI9_Mask) ,\n%_;\n";
    let curve = "0 1 1 0 1 0 0 Xa\n70 20 m\n70 50 90 50 90 20 c\nf\n";
    let data = native(&layer("Editable", true, &format!("u\n{mesh}{mask}{curve}U\n")));
    let samples = ("0000ff".repeat(20) + &"ffffff".repeat(20)).repeat(40);
    let page = format!(
        "gsave 20 20 translate 40 40 scale /DeviceRGB setcolorspace \
        << /ImageType 1 /Width 40 /Height 40 /BitsPerComponent 8 /Decode [0 1 0 1 0 1] \
        /ImageMatrix [40 0 0 -40 0 40] /DataSource <{samples}> >> image grestore \
        1 0 0 setrgbcolor 70 20 moveto 70 50 90 50 90 20 curveto closepath fill"
    );
    // Use AI9's zlib container, too, rather than only the newer Zstandard test helper.
    use std::io::Write as _;
    let mut encoder = flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::default());
    encoder.write_all(data.as_bytes()).unwrap();
    let packed = ascii85(&encoder.finish().unwrap());
    let file = format!(
        "%!PS-Adobe-3.0 EPSF-3.0\n%%BoundingBox: 0 0 100 100\n%%EndComments\n{page}\nshowpage\n%%EOF\n%AI9_PrivateDataBegin\n%AI9_DataStream\n%{packed}\n%AI9_PrivateDataEnd\n"
    );
    let r = import(file.as_bytes()).unwrap();
    assert!(r.warnings.is_empty(), "{:?}", r.warnings);
    assert_eq!(names(&r.document), ["Editable"]);
    let group = &r.document.layers[0].children().unwrap()[0];
    let a = group.children().unwrap();
    assert_eq!(a.len(), 2);
    assert!(matches!(a[0].kind, NodeKind::Mesh(_)));
    assert!(a[0].extras().mask.is_some());
    let NodeKind::Path { path, .. } = &a[1].kind else { panic!("editable path") };
    assert_eq!(path.anchor_count(), 2);
    assert_ne!(path.subpaths[0].anchors[0].h_out, path.subpaths[0].anchors[0].p);
    assert_ne!(a[0].id, a[1].id);
    // The normal EPS path remains available explicitly.
    let page = crate::import_with(file.as_bytes(), false).unwrap();
    assert!(matches!(page.document.layers[0].children().unwrap()[0].kind, NodeKind::Image(_)));
    // A wrong editing copy must still fail the page comparison.
    let wrong = file.replace("%%BoundingBox: 0 0 100 100", "%%BoundingBox: 0 0 120 100");
    let r = import(wrong.as_bytes()).unwrap();
    assert!(r.warnings.iter().any(|w| w.contains("for a 100 × 100 pt page, not the file's 120 × 100 pt page")), "{:?}", r.warnings);
}

#[test]
fn envelope_options_keep_the_source_text_hidden_under_its_outlined_appearance() {
    let doc = text_document(&[("CHONKYCATS\r", 0, (8200.0, 8180.0), (0.0, 0.0), 0.0)]);
    let slot: String = text_object(0).lines().map(|line| format!("%_{line}\n")).collect();
    let envelope =
        format!("%_/ArtDictionary :\n%_1 /Int (AIDeformOptionsKey) ,\n%_198 /Real (AIDeformArtHeightKey) ,\n%_X=\n%_0 Ae\n%_u\n{slot}%_U\n%_;\n");
    let art = native_with_text(&layer("Art", true, &format!("{}\n{envelope}", square(10, 10))), &doc);
    let r = import(&eps(&page_square(10, 10), &art)).unwrap();
    assert_eq!(names(&r.document), ["Art"], "{:?}", r.warnings);
    assert_eq!(kinds(&r.document.layers[0]), ["path", "text"], "{:?}", r.warnings);
    let mut texts = vec![];
    r.document.walk(|n| {
        if let NodeKind::Text(t) = &n.kind {
            texts.push((t.plain_text(), n.visible));
        }
    });
    assert_eq!(texts, [("CHONKYCATS".to_string(), false)], "{:?}", r.warnings);
    // The notes say the type isn't editable.
    assert_eq!(super::tests::program_warnings(&r.warnings), [crate::import::ai::ENVELOPE_TYPE_DRAWN], "{:?}", r.warnings);
}

/// A family that is installed, for type that must draw as itself: at the least Source Sans 3, which
/// is bundled.
fn installed_family() -> String {
    let db = vectorcraft_text::FontDb::global();
    let family = ["DejaVu Sans", "Liberation Sans", "Noto Sans", "Source Sans 3"].into_iter().find(|f| db.has_family(f));
    family.expect("Source Sans 3 is bundled").to_string()
}

/// The art space of the 100 × 100 page of [`native_with_text`] has y up.
fn to_art(p: kurbo::Point) -> (f64, f64) {
    (p.x, 100.0 - p.y)
}

/// What the live envelope `envelope` (on the page axes) draws, as VectorCraft draws it: the
/// format's paths (each subpath filled on its own, in the color its type is drawn in) and the
/// page's PostScript for them.
fn drawn_envelope(envelope: &Node) -> (String, String) {
    fn walk(n: &Node, color: [f32; 3], art: &mut String, page: &mut String) {
        let [r, g, b] = n.appearance.fill().and_then(|f| f.paint.color()).map_or(color, |c| c.to_rgb());
        let NodeKind::Path { path, .. } = &n.kind else {
            n.children().into_iter().flatten().for_each(|c| walk(c, [r, g, b], art, page));
            return;
        };
        let pt = |p: kurbo::Point| {
            let (x, y) = to_art(p);
            format!("{x} {y}")
        };
        for el in path.to_bezpath().elements() {
            match *el {
                kurbo::PathEl::MoveTo(p) => {
                    *art += &format!("0 0 0 0 {r} {g} {b} Xa\n{} m\n", pt(p));
                    *page += &format!("{r} {g} {b} setrgbcolor newpath {} moveto ", pt(p));
                }
                kurbo::PathEl::LineTo(p) => {
                    *art += &format!("{} L\n", pt(p));
                    *page += &format!("{} lineto ", pt(p));
                }
                kurbo::PathEl::CurveTo(a, c, p) => {
                    *art += &format!("{} {} {} C\n", pt(a), pt(c), pt(p));
                    *page += &format!("{} {} {} curveto ", pt(a), pt(c), pt(p));
                }
                kurbo::PathEl::QuadTo(..) => {}
                kurbo::PathEl::ClosePath => {
                    *art += "f\n";
                    *page += "closepath fill\n";
                }
            }
        }
    }
    let (mut art, mut page) = (String::new(), String::new());
    walk(&vectorcraft_effects::expand_live_deep(None, envelope), [0.0; 3], &mut art, &mut page);
    (art, page)
}

/// An arc warp of `bend` (a fraction) in the editing data's keys, with the Envelope Options new
/// envelopes have and Fidelity 50.
fn arc_keys(bend: f64) -> String {
    format!(
        "131073 /Int (AIDeformOptionsKey) ,\n50 /Int (AIDeformFidelityKey) ,\n0 /Bool (AIDeformEditModeKey) ,\n1 /Int (DeformStyle) ,\n0 /Real (DeformHoriz) ,\n{bend} /Real (DeformValue) ,\n0 /Real (DeformVert) ,\n0 /Bool (Rotate) ,\n"
    )
}

/// An envelope made with a warp (`keys`) around the type of story 0, as the editing data writes
/// it: on `%_` lines the group with its mesh, its dictionary with the text object in its contents,
/// then its drawn art `drawn` on plain lines and the plugin's `XP`.
fn type_envelope(keys: &str, drawn: &str) -> String {
    type_envelope_with(keys, drawn, "")
}

/// [`type_envelope`], with `after` (on plain lines, written on `%_` ones) after the text object in
/// its contents, such as the text object's XML id.
fn type_envelope_with(keys: &str, drawn: &str, after: &str) -> String {
    type_envelope_of(0, keys, drawn, after)
}

/// [`type_envelope_with`] around the type of story `story`.
fn type_envelope_of(story: u32, keys: &str, drawn: &str, after: &str) -> String {
    let corner = |x: f64, y: f64, nx: f64, ny: f64, px: f64, py: f64| format!("[0.8 1 {x} {y} {nx} {ny} 1 {px} {py} 1] /N X#\n");
    let mesh = format!(
        "/Mesh X!\n2 /Version X#\n/Cartesian /Type X#\n[1 1] /Size X#\n/Data X#\n/DeviceGray /CS X#\n[0 0] /P X#\n{}{}{}{}/E X#\n/End X!\n",
        corner(20.0, 40.0, 20.0, 50.0, 30.0, 40.0),
        corner(20.0, 70.0, 30.0, 70.0, 20.0, 60.0),
        corner(80.0, 70.0, 80.0, 60.0, 70.0, 70.0),
        corner(80.0, 40.0, 70.0, 40.0, 80.0, 50.0),
    );
    type_envelope_on_story(story, keys, &mesh, drawn, after)
}

/// [`type_envelope_with`], with `shape` (on plain lines, written on `%_` ones) in the group before
/// its dictionary, where the editing data saves the envelope's mesh.
fn type_envelope_on(keys: &str, shape: &str, drawn: &str, after: &str) -> String {
    type_envelope_on_story(0, keys, shape, drawn, after)
}

/// [`type_envelope_on`] around the type of story `story`.
fn type_envelope_on_story(story: u32, keys: &str, shape: &str, drawn: &str, after: &str) -> String {
    type_envelope_holding(keys, shape, &format!("{}{after}", text_object(story)), drawn)
}

/// [`type_envelope_on`] whose contents are `contents` (on plain lines, written on `%_` ones), which
/// hold its text objects.
fn type_envelope_holding(keys: &str, shape: &str, contents: &str, drawn: &str) -> String {
    let hidden = |s: &str| -> String { s.lines().map(|l| format!("%_{l}\n")).collect() };
    format!(
        "{}{}%_X=\n{}%_X+\n%_ (AIDeformArtKey) ,\n%_1 /Int (AIDeformStyle) ,\n%_;\n%_\n%_9 () XW\nu\n{drawn}U\n9 () XW\n(Adobe Deform Plugin) 1 0 0 XP\n",
        hidden(&format!("u\n{shape}U\n")),
        hidden(&format!("/ArtDictionary :\n{keys}")),
        hidden(&format!("u\n{contents}U\n9 () XW\n")),
    )
}

/// The text document of the type in [`type_envelope`]: "FLUX" set in `family`, drawn in `paint` (a
/// text paint, the default's when `None`).
fn type_envelope_text(family: &str, paint: Option<&str>) -> String {
    let doc = text_document(&[("FLUX\r", 0, (8170.0, 8180.0), (0.0, 0.0), 0.0)]).replace("(Helvetica)", &format!("({family})"));
    let mut doc = match paint {
        Some(p) => doc.replace("/0 << /0 2 /1 [ 1.0 0.0 1.0 0.0 0.0 ] >>", p),
        None => doc,
    };
    // [`native_with_text`] writes 60 characters a line: the end of the data, `~>`, isn't split.
    while ascii85(doc.as_bytes()).len() % 60 == 1 {
        doc.push('\n');
    }
    doc
}

/// The live envelope an arc warp of `bend` (in percent) makes of `text`, as the reader makes it.
fn arc_envelope(text: &Node, bend: f64) -> Node {
    let mut text = text.clone();
    text.visible = true;
    let kind = vectorcraft_doc::live::EnvelopeKind::Warp {
        style: "arc".into(),
        bend,
        h: 0.0,
        v: 0.0,
        horizontal: true,
        version: vectorcraft_doc::live::WARP_NET,
    };
    Node::new(
        vectorcraft_doc::NodeId(1_000_000),
        NodeKind::Envelope {
            content: vec![std::sync::Arc::new(text)],
            kind: Box::new(kind),
            fidelity: 50.0,
            editing: false,
            options: vectorcraft_doc::live::EnvelopeOptions::NEW,
            frame: Box::default(),
        },
    )
}

/// The type of the file with an envelope of type whose drawn art is `drawn`, read with its text
/// document `doc`: the hidden text object it keeps, as the reader makes it.
fn made_envelope_type(doc: &str) -> Node {
    made_envelope_type_of(doc, 0)
}

/// [`made_envelope_type`] of story `story`.
fn made_envelope_type_of(doc: &str, story: u32) -> Node {
    let art = native_with_text(&layer("Art", true, &type_envelope_of(story, &arc_keys(0.3), &format!("{}\n", square(10, 10)), "")), doc);
    let r = import(&eps(&page_square(10, 10), &art)).unwrap();
    let mut text = None;
    r.document.walk(|n| {
        if matches!(n.kind, NodeKind::Text(_)) {
            text = Some(n.clone());
        }
    });
    text.unwrap_or_else(|| panic!("no type: {:?}", r.warnings))
}

/// The envelopes and the type, shown or not, in the layers of `d`: each envelope's contents, and
/// the plain text of the type outside envelopes with whether it shows.
fn envelopes_and_type(d: &Document) -> (Vec<Vec<String>>, Vec<(String, bool)>) {
    let (mut envelopes, mut loose) = (vec![], vec![]);
    fn walk(n: &Node, envelopes: &mut Vec<Vec<String>>, loose: &mut Vec<(String, bool)>) {
        match &n.kind {
            NodeKind::Envelope { content, .. } => envelopes.push(
                content
                    .iter()
                    .map(|c| {
                        if let NodeKind::Text(t) = &c.kind {
                            format!("{}{}", t.plain_text(), if c.visible { "" } else { " (hidden)" })
                        } else {
                            "art".into()
                        }
                    })
                    .collect(),
            ),
            NodeKind::Text(t) => loose.push((t.plain_text(), n.visible)),
            _ => n.children().into_iter().flatten().for_each(|c| walk(c, envelopes, loose)),
        }
    }
    d.layers.iter().for_each(|l| walk(l, &mut envelopes, &mut loose));
    (envelopes, loose)
}

/// An envelope of type whose live envelope, its type laid out from the text document, draws as its
/// drawn art opens live: the type is its contents, shown and editable, and the hidden copy of the
/// type goes (#3179).
#[test]
fn an_envelope_of_type_that_draws_as_its_drawn_art_opens_live() {
    let family = installed_family();
    let doc = type_envelope_text(&family, None);
    let (drawn, page) = drawn_envelope(&arc_envelope(&made_envelope_type(&doc), 30.0));
    let art = native_with_text(&layer("Art", true, &format!("{}\n{}", square(10, 10), type_envelope(&arc_keys(0.3), &drawn))), &doc);
    let r = import(&eps(&format!("{}\n{page}", page_square(10, 10)), &art)).unwrap();
    assert_eq!(names(&r.document), ["Art"], "{:?}", r.warnings);
    let (envelopes, loose) = envelopes_and_type(&r.document);
    assert_eq!(envelopes, [vec!["FLUX".to_string()]], "{:?}", r.warnings);
    assert!(loose.is_empty(), "{loose:?}");
    assert!(super::tests::program_warnings(&r.warnings).is_empty(), "{:?}", r.warnings);
}

/// An envelope of type at 50% opacity, its state block after its `XP`, is at 50% live, and as its
/// drawn art where it draws apart from it (the file's art bends the other way) (#13837).
#[test]
fn an_envelope_of_type_keeps_the_opacity_after_its_xp() {
    let family = installed_family();
    let doc = type_envelope_text(&family, None);
    let text = made_envelope_type(&doc);
    let [r, g, b] = text_fill(&text).expect("type with a fill").to_rgb();
    let half = |c: f32| (1.0 + c) / 2.0;
    for (bend, live) in [(30.0, true), (-30.0, false)] {
        let (drawn, page) = drawn_envelope(&arc_envelope(&text, bend));
        let color = format!("{r} {g} {b} setrgbcolor");
        assert!(page.contains(&color), "{color}: {page}");
        let page = page.replace(&color, &format!("{} {} {} setrgbcolor", half(r), half(g), half(b)));
        let body = format!("{}\n{}0 0.5 0 0 0 Xy\n0 0 Xd\n6 () XW\n", square(10, 10), type_envelope(&arc_keys(0.3), &drawn));
        let r = import(&eps(&format!("{}\n{page}", page_square(10, 10)), &native_with_text(&layer("Art", true, &body), &doc))).unwrap();
        assert_eq!(names(&r.document), ["Art"], "{:?}", r.warnings);
        let objects = r.document.layers[0].children().unwrap();
        // The square, the drawn art's hidden type where it stays, and the envelope or its drawn art.
        let last = objects.last().unwrap();
        assert_eq!(matches!(last.kind, NodeKind::Envelope { .. }), live, "{last:#?} {:?}", r.warnings);
        assert_eq!((objects[0].opacity, last.opacity), (1.0, 0.5), "live: {live}");
    }
}

/// An envelope of type with no fill and no stroke, its drawn art the bent outlines unpainted, opens
/// live: neither draws a pixel, so they draw alike, and the type stays editable.
#[test]
fn an_envelope_of_unpainted_type_whose_drawn_art_paints_nothing_opens_live() {
    let family = installed_family();
    // The outlines come from the type filled; the file's type has its fill turned off (`/56 false`).
    let filled = type_envelope_text(&family, None);
    let mut doc = text_document(&[("FLUX\r", 0, (8170.0, 8180.0), (0.0, 0.0), 0.0)])
        .replace("(Helvetica)", &format!("({family})"))
        .replace("/53 <<", "/56 false /53 <<");
    while ascii85(doc.as_bytes()).len() % 60 == 1 {
        doc.push('\n');
    }
    assert_eq!(text_fill(&made_envelope_type(&doc)), None);
    let (drawn, _) = drawn_envelope(&arc_envelope(&made_envelope_type(&filled), 30.0));
    assert!(drawn.contains("f\n"), "{drawn}");
    let unpainted = drawn.replace("f\n", "n\n");
    let art = native_with_text(&layer("Art", true, &format!("{}\n{}", square(10, 10), type_envelope(&arc_keys(0.3), &unpainted))), &doc);
    let r = import(&eps(&page_square(10, 10), &art)).unwrap();
    assert_eq!(names(&r.document), ["Art"], "{:?}", r.warnings);
    let (envelopes, loose) = envelopes_and_type(&r.document);
    assert_eq!(envelopes, [vec!["FLUX".to_string()]], "{:?}", r.warnings);
    assert!(loose.is_empty(), "{loose:?}");
    assert!(super::tests::program_warnings(&r.warnings).is_empty(), "{:?}", r.warnings);
}

/// An envelope of type whose live envelope draws apart from its drawn art (the file's art bends the
/// other way) keeps its drawn art and its type, hidden, with a note.
#[test]
fn an_envelope_of_type_that_draws_apart_from_its_drawn_art_keeps_it() {
    let family = installed_family();
    let doc = type_envelope_text(&family, None);
    let (drawn, page) = drawn_envelope(&arc_envelope(&made_envelope_type(&doc), -30.0));
    let art = native_with_text(&layer("Art", true, &format!("{}\n{}", square(10, 10), type_envelope(&arc_keys(0.3), &drawn))), &doc);
    let r = import(&eps(&format!("{}\n{page}", page_square(10, 10)), &art)).unwrap();
    assert_eq!(names(&r.document), ["Art"], "{:?}", r.warnings);
    let (envelopes, loose) = envelopes_and_type(&r.document);
    assert!(envelopes.is_empty(), "{envelopes:?}");
    assert_eq!(loose, [("FLUX".to_string(), false)], "{:?}", r.warnings);
    assert_eq!(super::tests::program_warnings(&r.warnings), [crate::import::ai::ENVELOPE_TYPE_DRAWN], "{:?}", r.warnings);
}

/// An envelope of type in the drawn look that an object keeps, shown or hidden, opens live where it
/// draws as its drawn art, and keeps that art and its type, hidden, where it doesn't.
#[test]
fn an_envelope_of_type_in_a_kept_look_opens_live_or_keeps_its_type() {
    // GUARDS: the look lost the type, which is on `%_` lines, so the envelope never opened live.
    let family = installed_family();
    let doc = type_envelope_text(&family, None);
    let text = made_envelope_type(&doc);
    let own: String = square(10, 10).lines().map(|l| format!("%_{l}\n")).collect();
    for (bend, live) in [(30.0, true), (-30.0, false)] {
        let (drawn, page) = drawn_envelope(&arc_envelope(&text, bend));
        let look = format!("0 Ae\nu\n{}U\n9 () XW\n{own}1 (Unlisted) XW\n", type_envelope(&arc_keys(0.3), &drawn));
        for (object, page) in [(look.clone(), page.as_str()), (format!("1 Xw\n{look}0 Xw\n"), "")] {
            let what = format!("live {live}, page {}", !page.is_empty());
            let art = native_with_text(&layer("Art", true, &format!("{}\n{object}", square(10, 10))), &doc);
            let r = import(&eps(&format!("{}\n{page}", page_square(10, 10)), &art)).unwrap();
            assert_eq!(names(&r.document), ["Art"], "{what}: {:?}", r.warnings);
            let (envelopes, loose) = envelopes_and_type(&r.document);
            let (expected, kept) = if live { (vec![vec!["FLUX".to_string()]], vec![]) } else { (vec![], vec![("FLUX".to_string(), false)]) };
            assert_eq!(envelopes, expected, "{what}: {:?}", r.warnings);
            assert_eq!(loose, kept, "{what}: {:?}", r.warnings);
        }
    }
}

/// White type in an envelope that draws apart from its drawn art keeps the drawn art too: the
/// envelope and its drawn art are each drawn on their own, where white shows only on black.
#[test]
fn an_envelope_of_white_type_that_draws_apart_from_its_drawn_art_keeps_it() {
    let family = installed_family();
    let doc = type_envelope_text(&family, Some("/0 << /0 1 /1 [ 1.0 1.0 1.0 1.0 ] >>"));
    let text = made_envelope_type(&doc);
    assert_eq!(text_fill(&text), Some(vectorcraft_color::Color::rgb(1.0, 1.0, 1.0)));
    let (drawn, page) = drawn_envelope(&arc_envelope(&text, -30.0));
    // A dark square under it, so the page shows the white type.
    let ground = "0 0 0 1 k\n0 0 m\n100 0 L\n100 100 L\n0 100 L\nf\n";
    let art = native_with_text(&layer("Art", true, &format!("{ground}{}", type_envelope(&arc_keys(0.3), &drawn))), &doc);
    let r = import(&eps(&format!("0 0 0 1 setcmykcolor 0 0 moveto 100 0 lineto 100 100 lineto 0 100 lineto closepath fill\n{page}"), &art)).unwrap();
    assert_eq!(names(&r.document), ["Art"], "{:?}", r.warnings);
    let (envelopes, loose) = envelopes_and_type(&r.document);
    assert!(envelopes.is_empty(), "{envelopes:?}");
    assert_eq!(loose, [("FLUX".to_string(), false)], "{:?}", r.warnings);
}

/// A `.ai` whose layers would open alone, without its PDF part, waits on the PDF part when an
/// envelope of type is in them, as for the other live envelopes: one opens live only where the
/// layers with it draw as the page. Where they don't, the page drawing nothing where the envelope
/// is, they open alone as before, the envelope keeping its drawn art and its type, hidden, with the
/// note, even though it would draw as that drawn art; where they do, it opens live (#3179).
#[test]
fn an_envelope_of_type_waits_on_the_page_of_layers_that_would_open_alone() {
    let family = installed_family();
    let stories = [("FLUX\r", 0, (8170.0, 8180.0), (0.0, 0.0), 0.0), ("Note\r", 0, (8170.0, 8220.0), (0.0, 0.0), 0.0)];
    let mut doc = text_document(&stories).replace("(Helvetica)", &format!("({family})"));
    // [`native_with_text`] writes 60 characters a line: the end of the data, `~>`, isn't split.
    while ascii85(doc.as_bytes()).len() % 60 == 1 {
        doc.push('\n');
    }
    let (drawn, _) = drawn_envelope(&arc_envelope(&made_envelope_type(&doc), 30.0));
    let art = format!("u\n{}U\n{}", text_object(1), type_envelope(&arc_keys(0.3), &drawn));
    let file = private(&native_with_text(&layer("Art", true, &art), &doc));
    let names = crate::NameEncoding::default();
    let Err(layers) = crate::ai_layers_alone(&file, &[(100.0, 100.0)], 1.0, names, Default::default()) else { panic!("opened without the page") };
    // A PDF part the layers don't draw as.
    let (d, notes, read) = crate::layered_ai_from(layers, pdf_part(80.0, 80.0), vec![], false, false, 1.0, names).unwrap();
    assert!(read, "{notes:?}");
    let (envelopes, loose) = envelopes_and_type(&d);
    assert!(envelopes.is_empty(), "{envelopes:?}");
    assert_eq!(loose, [("Note".to_string(), true), ("FLUX".to_string(), false)], "{notes:?}");
    assert!(notes.iter().any(|n| n == crate::import::ai::ENVELOPE_TYPE_DRAWN), "{notes:?}");
    // A PDF part that draws as those layers, with the drawn art: the envelope opens live.
    let Err(layers) = crate::ai_layers_alone(&file, &[(100.0, 100.0)], 1.0, names, Default::default()) else { panic!("opened without the page") };
    let (d, notes, read) = crate::layered_ai_from(layers, d, vec![], false, false, 1.0, names).unwrap();
    assert!(read, "{notes:?}");
    let (envelopes, loose) = envelopes_and_type(&d);
    assert_eq!(envelopes, [vec!["FLUX".to_string()]], "{notes:?}");
    assert_eq!(loose, [("Note".to_string(), true)], "{notes:?}");
}

/// Editing data with standalone layers that wait on the page for an envelope of type.
fn standalone_envelope_file(family: &str) -> Vec<u8> {
    let stories = [("FLUX\r", 0, (8170.0, 8180.0), (0.0, 0.0), 0.0), ("Note\r", 0, (8170.0, 8220.0), (0.0, 0.0), 0.0)];
    let mut doc = text_document(&stories).replace("(Helvetica)", &format!("({family})"));
    while ascii85(doc.as_bytes()).len() % 60 == 1 {
        doc.push('\n');
    }
    let (drawn, _) = drawn_envelope(&arc_envelope(&made_envelope_type(&doc), 30.0));
    let art = format!("u\n{}U\n{}", text_object(1), type_envelope(&arc_keys(0.3), &drawn));
    private(&native_with_text(&layer("Art", true, &art), &doc))
}

/// Selecting the PDF frame discards the saved standalone route, while the default can still
/// recover its editing layers when the page differs.
#[test]
fn an_explicit_crop_box_checks_layers_that_would_open_alone() {
    let family = installed_family();
    let file = standalone_envelope_file(&family);
    let names = crate::NameEncoding::default();
    let open = |page, crop| {
        let Err(layers) = crate::ai_layers_alone(&file, &[(100.0, 100.0)], 1.0, names, Default::default()) else { panic!("opened without the page") };
        let layers = if crop { layers.with_pdf_crop_box() } else { layers };
        crate::layered_ai_from(layers, page, vec![], false, false, 1.0, names).unwrap()
    };
    // Without an explicit frame, the standalone layers remain the recovery route.
    let (native, notes, read) = open(pdf_part(80.0, 80.0), false);
    assert!(read, "{notes:?}");
    // A matching page retains editable layers even with the explicit frame.
    let (matched, notes, read) = open(native.clone(), true);
    assert!(read, "{notes:?}");
    assert_eq!(matched.artboards, native.artboards);
    // A different Crop Box must keep the PDF frame and report the editing layers as unread.
    let mut page = pdf_part(80.0, 80.0);
    page.artboards[0].rect = craft_geom::Rect::new(0.0, 0.0, 120.0, 120.0);
    let expected = page.clone();
    let (cropped, notes, read) = open(page, true);
    assert!(!read, "{notes:?}");
    assert_eq!(cropped.artboards, expected.artboards);
    assert_eq!(cropped.layers, expected.layers);
    assert!(notes.iter().any(|n| n.contains("editing data is for a")), "{notes:?}");
    // Matching dimensions alone do not accept layers whose artwork differs from the page.
    let page = pdf_part(80.0, 80.0);
    let (fallback, notes, read) = open(page.clone(), true);
    assert!(!read, "{notes:?}");
    assert_eq!(fallback.layers, page.layers);
}

/// A painted-bounds frame also invalidates the saved standalone route. An absent source keeps
/// that route available, as it does for the default page frame.
#[test]
fn a_bounding_source_checks_layers_that_would_open_alone() {
    let family = installed_family();
    let file = standalone_envelope_file(&family);
    let names = crate::NameEncoding::default();
    let open = |page, source| {
        let Err(layers) = crate::ai_layers_alone(&file, &[(100.0, 100.0)], 1.0, names, Default::default()) else { panic!("opened without the page") };
        crate::layered_ai_from(layers.with_bounding_source(source), page, vec![], false, false, 1.0, names).unwrap()
    };
    let (native, notes, read) = open(pdf_part(80.0, 80.0), None);
    assert!(read, "{notes:?}");
    let source = native.artboards[0].rect;
    let crop = craft_geom::Rect::new(10.0, 10.0, 90.0, 90.0);
    let mut page = native;
    page.artboards[0].rect = crop;
    let (matched, notes, read) = open(page, Some(source));
    assert!(read, "{notes:?}");
    assert_eq!(matched.artboards[0].rect, crop);
    let mut page = pdf_part(80.0, 80.0);
    page.artboards[0].rect = crop;
    let (fallback, notes, read) = open(page.clone(), Some(source));
    assert!(!read, "{notes:?}");
    assert_eq!(fallback.artboards[0].rect, crop);
    assert_eq!(fallback.layers, page.layers);
}

/// What `f` returns, with how many times it read a text document and scanned the text objects'
/// frames of an editing copy on this thread; with `afresh`, each check and build reads them anew,
/// keeping nothing for the next.
fn text_reads<T>(afresh: bool, f: impl FnOnce() -> T) -> (T, u64, u64) {
    crate::import::ate::TEXTS_READS.set(0);
    crate::import::ai::TEXT_FRAME_SCANS.set(0);
    crate::import::native::READ_AFRESH.set(afresh);
    let out = f();
    crate::import::native::READ_AFRESH.set(false);
    (out, crate::import::ate::TEXTS_READS.get(), crate::import::ai::TEXT_FRAME_SCANS.get())
}

/// A `.ai` that opens without its PDF part reads its text document and scans its text objects'
/// frames once, for the check that its text document makes all of its type and for the build, and
/// comes in as it does when each reads them anew.
#[test]
fn layers_that_open_alone_read_their_text_once() {
    let doc = unsplit_text_document(&[("Hi there\r", 0, (8200.0, 8180.0), (0.0, 0.0), 0.0), ("Mid\r", 2, (8191.5, 8191.5), (0.0, 0.0), -10.0)]);
    let art = layer("Art", true, &format!("{}\n{}{}", square(10, 10), text_object(0), text_object(1)));
    let file = private(&native_with_text(&art, &doc));
    let open = || crate::ai_layers_alone(&file, &[(100.0, 100.0)], 1.0, crate::NameEncoding::default(), Default::default()).ok();
    let (opened, texts, frames) = text_reads(false, open);
    let Some((d, notes)) = opened else { panic!("didn't open without the page") };
    assert_eq!((texts, frames), (1, 1), "{notes:?}");
    assert_eq!(text_of(&d.layers[0]).iter().map(|t| t.plain_text()).collect::<Vec<_>>(), ["Hi there", "Mid"], "{notes:?}");
    let (afresh, texts, frames) = text_reads(true, open);
    assert_eq!((texts, frames), (2, 2));
    assert_eq!(afresh, Some((d, notes)));
}

/// Layers whose text document can't be read wait on the PDF part, which then doesn't read the text
/// document or scan the frames again, and come in as they do when each check and build reads them
/// anew.
#[test]
fn layers_whose_text_document_cannot_be_read_read_it_once_with_the_page() {
    let art = layer("Art", true, &format!("{}\n{}", square(10, 10), text_object(0)));
    let file = private(&native_with_text(&art, "not a text document"));
    let names = crate::NameEncoding::default();
    let open = || {
        let Err(layers) = crate::ai_layers_alone(&file, &[(100.0, 100.0)], 1.0, names, Default::default()) else { panic!("opened without the page") };
        crate::layered_ai_from(layers, pdf_part(10.0, 86.0), vec![], false, false, 1.0, names).unwrap()
    };
    let (opened, texts, frames) = text_reads(false, open);
    assert_eq!((texts, frames), (1, 1), "{:?}", opened.1);
    let (afresh, texts, frames) = text_reads(true, open);
    assert_eq!((texts, frames), (2, 2), "{:?}", afresh.1);
    assert_eq!(opened, afresh);
}

/// An envelope of type that waits on the PDF part reads the text document and scans the frames
/// once, for the check before the PDF part is imported, the build with it, and the build without it
/// that follows when the envelope doesn't open live, and the file comes in as it does when each of
/// them reads them anew.
#[test]
fn an_envelope_of_type_waiting_on_the_page_reads_the_text_once() {
    let family = installed_family();
    let stories = [("FLUX\r", 0, (8170.0, 8180.0), (0.0, 0.0), 0.0), ("Note\r", 0, (8170.0, 8220.0), (0.0, 0.0), 0.0)];
    let mut doc = text_document(&stories).replace("(Helvetica)", &format!("({family})"));
    while ascii85(doc.as_bytes()).len() % 60 == 1 {
        doc.push('\n');
    }
    let (drawn, _) = drawn_envelope(&arc_envelope(&made_envelope_type(&doc), 30.0));
    let art = format!("u\n{}U\n{}", text_object(1), type_envelope(&arc_keys(0.3), &drawn));
    let file = private(&native_with_text(&layer("Art", true, &art), &doc));
    let names = crate::NameEncoding::default();
    let open = |page: Document| {
        let Err(layers) = crate::ai_layers_alone(&file, &[(100.0, 100.0)], 1.0, names, Default::default()) else { panic!("opened without the page") };
        crate::layered_ai_from(layers, page, vec![], false, false, 1.0, names).unwrap()
    };
    // A PDF part the layers don't draw as: they open alone, after a build with the page and one without.
    let (opened, texts, frames) = text_reads(false, || open(pdf_part(80.0, 80.0)));
    assert_eq!((texts, frames), (1, 1), "{:?}", opened.1);
    let (afresh, texts, frames) = text_reads(true, || open(pdf_part(80.0, 80.0)));
    assert_eq!((texts, frames), (4, 4), "{:?}", afresh.1);
    assert_eq!(opened, afresh);
    let (envelopes, _) = envelopes_and_type(&opened.0);
    assert!(opened.2 && envelopes.is_empty(), "{envelopes:?} {:?}", opened.1);
    // A PDF part that draws as those layers, with the drawn art: the envelope opens live.
    let page = opened.0;
    let (opened, texts, frames) = text_reads(false, || open(page.clone()));
    assert_eq!((texts, frames), (1, 1), "{:?}", opened.1);
    let (afresh, texts, frames) = text_reads(true, || open(page));
    assert_eq!((texts, frames), (2, 2), "{:?}", afresh.1);
    assert_eq!(opened, afresh);
    let (envelopes, _) = envelopes_and_type(&opened.0);
    assert_eq!(envelopes, [vec!["FLUX".to_string()]], "{:?}", opened.1);
}

/// The hidden type outside envelopes in the layers of `d`: each text object's name.
fn loose_type_names(d: &Document) -> Vec<Option<String>> {
    let mut out = vec![];
    fn walk(n: &Node, out: &mut Vec<Option<String>>) {
        match &n.kind {
            NodeKind::Envelope { .. } => {}
            NodeKind::Text(_) => out.push(n.name.clone()),
            _ => n.children().into_iter().flatten().for_each(|c| walk(c, out)),
        }
    }
    d.layers.iter().for_each(|l| walk(l, &mut out));
    out
}

/// An envelope of type that draws as its drawn art doesn't open live where the page draws other art
/// there (the warp bent the other way): the page check weighs the live envelope as the art it draws,
/// not as type laid out again, so it sees the two differ. The file comes in as its page, as it does
/// with the drawn art (#3179).
#[test]
fn an_envelope_of_type_that_draws_apart_from_the_page_does_not_open_live() {
    let family = installed_family();
    let doc = type_envelope_text(&family, None);
    let text = made_envelope_type(&doc);
    let (drawn, _) = drawn_envelope(&arc_envelope(&text, 30.0));
    let (_, page) = drawn_envelope(&arc_envelope(&text, -30.0));
    let art = native_with_text(&layer("Art", true, &format!("{}\n{}", square(10, 10), type_envelope(&arc_keys(0.3), &drawn))), &doc);
    let r = import(&eps(&format!("{}\n{page}", page_square(10, 10)), &art)).unwrap();
    let (envelopes, _) = envelopes_and_type(&r.document);
    assert!(envelopes.is_empty(), "{envelopes:?} {:?}", r.warnings);
    assert!(r.warnings.iter().any(|n| n.contains("layers weren't read") && n.contains("differs from the page's")), "{:?}", r.warnings);
}

/// Layers used though they draw differently from the page (the editing data trusted) leave an
/// envelope of type its drawn art and its type, hidden, with the note, where the page draws
/// nothing where the envelope is, even where it draws as that drawn art: one opens live only where
/// the layers with it draw as the page there. A `.ai` whose layers would open alone then opens
/// alone, as it would without the envelope (#3179).
#[test]
fn trusted_layers_that_draw_apart_from_the_page_leave_an_envelope_of_type_its_drawn_art() {
    let family = installed_family();
    let doc = type_envelope_text(&family, None);
    let (drawn, _) = drawn_envelope(&arc_envelope(&made_envelope_type(&doc), 30.0));
    let art = native_with_text(&layer("Art", true, &format!("{}\n{}", square(10, 10), type_envelope(&arc_keys(0.3), &drawn))), &doc);
    // The page has the square only.
    let r = crate::import_trusting(&eps(&page_square(10, 10), &art), true, true).unwrap();
    assert_eq!(names(&r.document), ["Art"], "{:?}", r.warnings);
    let (envelopes, loose) = envelopes_and_type(&r.document);
    assert!(envelopes.is_empty(), "{envelopes:?}");
    assert_eq!(loose, [("FLUX".to_string(), false)], "{:?}", r.warnings);
    // The type put back is named as the file names it.
    assert_eq!(loose_type_names(&r.document), [None]);
    assert!(r.warnings.iter().any(|n| n == crate::import::ai::ENVELOPE_TYPE_DRAWN), "{:?}", r.warnings);
    assert!(r.warnings.iter().any(|n| n.ends_with("they come from its editing data all the same")), "{:?}", r.warnings);
    // A `.ai` whose layers would open alone, its PDF part drawn apart from them.
    let stories = [("FLUX\r", 0, (8170.0, 8180.0), (0.0, 0.0), 0.0), ("Note\r", 0, (8170.0, 8220.0), (0.0, 0.0), 0.0)];
    let mut doc = text_document(&stories).replace("(Helvetica)", &format!("({family})"));
    while ascii85(doc.as_bytes()).len() % 60 == 1 {
        doc.push('\n');
    }
    let art = format!("u\n{}U\n{}", text_object(1), type_envelope(&arc_keys(0.3), &drawn));
    let file = private(&native_with_text(&layer("Art", true, &art), &doc));
    let names = crate::NameEncoding::default();
    let Err(layers) = crate::ai_layers_alone(&file, &[(100.0, 100.0)], 1.0, names, Default::default()) else { panic!("opened without the page") };
    let (d, notes, read) = crate::layered_ai_from(layers, pdf_part(80.0, 80.0), vec![], false, true, 1.0, names).unwrap();
    assert!(read, "{notes:?}");
    let (envelopes, loose) = envelopes_and_type(&d);
    assert!(envelopes.is_empty(), "{envelopes:?}");
    assert_eq!(loose, [("Note".to_string(), true), ("FLUX".to_string(), false)], "{notes:?}");
    assert!(notes.iter().any(|n| n == crate::import::ai::ENVELOPE_TYPE_DRAWN), "{notes:?}");
    assert!(!notes.iter().any(|n| n.ends_with("they come from its editing data all the same")), "{notes:?}");
}

/// The layers and the page of a file with an envelope of type that draws as its drawn art, and a
/// square black in the layers and cyan on the page, away from the envelope; the page draws the
/// envelope bent by `page_bend` (percent).
fn envelope_beside_a_differing_square(family: &str, page_bend: f64) -> (String, String) {
    let doc = type_envelope_text(family, None);
    let text = made_envelope_type(&doc);
    let (drawn, _) = drawn_envelope(&arc_envelope(&text, 30.0));
    let (_, page) = drawn_envelope(&arc_envelope(&text, page_bend));
    let body = format!("{}\n{}\n{}", square(10, 10), square_16(76, BLACK), type_envelope(&arc_keys(0.3), &drawn));
    let cyan = "1 0 0 0 setcmykcolor 76 10 moveto 92 10 lineto 92 26 lineto 76 26 lineto closepath fill";
    (native_with_text(&layer("Art", true, &body), &doc), format!("{}\n{cyan}\n{page}", page_square(10, 10)))
}

/// An asset holding the type of an envelope that trusted layers leave its drawn art (the page
/// draws it bent the other way, and other art differs too) holds that type, put back hidden, not
/// the live envelope's (#9231).
#[test]
fn an_asset_holding_an_envelope_s_type_keeps_it_when_trusted_layers_leave_the_drawn_art() {
    let family = installed_family();
    let doc = type_envelope_text(&family, None);
    let text = made_envelope_type(&doc);
    let (drawn, _) = drawn_envelope(&arc_envelope(&text, 30.0));
    let (_, page) = drawn_envelope(&arc_envelope(&text, -30.0));
    let envelope = type_envelope_with(&arc_keys(0.3), &drawn, &asset_art_id(2).replace("%_", ""));
    let body = format!("{}\n{}\n{envelope}", square(10, 10), square_16(76, BLACK));
    let art = native_with_text(&(assets_record(&[("Flux", &[2])]) + &layer("Art", true, &body)), &doc);
    let cyan = "1 0 0 0 setcmykcolor 76 10 moveto 92 10 lineto 92 26 lineto 76 26 lineto closepath fill";
    let r = crate::import_trusting(&eps(&format!("{}\n{cyan}\n{page}", page_square(10, 10)), &art), true, true).unwrap();
    assert_eq!(envelopes_and_type(&r.document), (vec![], vec![("FLUX".to_string(), false)]), "{:?}", r.warnings);
    let mut text = vec![];
    r.document.walk(|n| {
        if matches!(n.kind, NodeKind::Text(_)) {
            text.push(n.id);
        }
    });
    let assets: Vec<(&str, Vec<vectorcraft_doc::NodeId>)> = r.document.assets.iter().map(|a| (a.name.as_str(), a.nodes.clone())).collect();
    assert_eq!(assets, [("Flux", text)], "{:?}", r.warnings);
}

/// Layers whose objects that draw differently from the page come in as its art keep an envelope of
/// type live where the envelope draws as the page: the art that differs isn't the envelope's, and
/// the layers with it then draw as the page (#3179).
#[test]
fn layers_with_objects_that_come_in_as_the_page_art_keep_an_envelope_of_type_that_draws_as_the_page_live() {
    let family = installed_family();
    let (art, page) = envelope_beside_a_differing_square(&family, 30.0);
    let r = import(&eps(&page, &art)).unwrap();
    assert_eq!(names(&r.document), ["Art"], "{:?}", r.warnings);
    assert!(
        r.warnings.iter().any(|n| n.starts_with("objects that drew differently from the file's own page came in as its art")),
        "{:?}",
        r.warnings
    );
    let (envelopes, loose) = envelopes_and_type(&r.document);
    assert_eq!(envelopes, [vec!["FLUX".to_string()]], "{:?}", r.warnings);
    assert!(loose.is_empty(), "{loose:?}");
    assert!(!r.warnings.iter().any(|n| n == crate::import::ai::ENVELOPE_TYPE_DRAWN), "{:?}", r.warnings);
}

/// Layers used though they draw differently from the page (the editing data trusted) leave an
/// envelope of type its drawn art and its type, hidden, with the note, where the page draws it
/// otherwise than they do (bent the other way), though other art differs too: the page holds the
/// envelope against them where it is (#3179).
#[test]
fn trusted_layers_leave_an_envelope_of_type_the_page_draws_otherwise_its_drawn_art() {
    let family = installed_family();
    let (art, page) = envelope_beside_a_differing_square(&family, -30.0);
    let r = crate::import_trusting(&eps(&page, &art), true, true).unwrap();
    assert_eq!(names(&r.document), ["Art"], "{:?}", r.warnings);
    assert!(r.warnings.iter().any(|n| n.ends_with("they come from its editing data all the same")), "{:?}", r.warnings);
    let (envelopes, loose) = envelopes_and_type(&r.document);
    assert!(envelopes.is_empty(), "{envelopes:?}");
    assert_eq!(loose, [("FLUX".to_string(), false)], "{:?}", r.warnings);
    assert!(r.warnings.iter().any(|n| n == crate::import::ai::ENVELOPE_TYPE_DRAWN), "{:?}", r.warnings);
}

/// Layers used though they draw differently from the page (the editing data trusted) keep an
/// envelope of type live where the page draws it as they do and the art that differs is elsewhere
/// (#3179).
#[test]
fn trusted_layers_keep_an_envelope_of_type_live_where_other_art_differs_from_the_page() {
    let family = installed_family();
    let (art, page) = envelope_beside_a_differing_square(&family, 30.0);
    let r = crate::import_trusting(&eps(&page, &art), true, true).unwrap();
    assert_eq!(names(&r.document), ["Art"], "{:?}", r.warnings);
    assert!(r.warnings.iter().any(|n| n.ends_with("they come from its editing data all the same")), "{:?}", r.warnings);
    let (envelopes, loose) = envelopes_and_type(&r.document);
    assert_eq!(envelopes, [vec!["FLUX".to_string()]], "{:?}", r.warnings);
    assert!(loose.is_empty(), "{loose:?}");
    assert!(!r.warnings.iter().any(|n| n == crate::import::ai::ENVELOPE_TYPE_DRAWN), "{:?}", r.warnings);
}

/// A `.ai` whose layers would open alone, and that waits on its PDF part for an envelope of type,
/// opens alone with the envelope live where the page draws it as the layers do, though the page
/// also draws art the layers don't have: the envelope's drawn art put back wouldn't make the layers
/// draw as the page (#3179).
#[test]
fn layers_that_would_open_alone_keep_an_envelope_of_type_live_where_other_art_differs_from_the_page() {
    let family = installed_family();
    let stories = [("FLUX\r", 0, (8170.0, 8180.0), (0.0, 0.0), 0.0), ("Note\r", 0, (8170.0, 8220.0), (0.0, 0.0), 0.0)];
    let mut doc = text_document(&stories).replace("(Helvetica)", &format!("({family})"));
    // [`native_with_text`] writes 60 characters a line: the end of the data, `~>`, isn't split.
    while ascii85(doc.as_bytes()).len() % 60 == 1 {
        doc.push('\n');
    }
    let (drawn, _) = drawn_envelope(&arc_envelope(&made_envelope_type(&doc), 30.0));
    let art = format!("u\n{}U\n{}", text_object(1), type_envelope(&arc_keys(0.3), &drawn));
    let file = private(&native_with_text(&layer("Art", true, &art), &doc));
    let names = crate::NameEncoding::default();
    let open = |page: Document| {
        let Err(layers) = crate::ai_layers_alone(&file, &[(100.0, 100.0)], 1.0, names, Default::default()) else { panic!("opened without the page") };
        crate::layered_ai_from(layers, page, vec![], false, false, 1.0, names).unwrap()
    };
    // The layers alone, with the envelope's drawn art: what the page draws.
    let (mut page, notes, _) = open(pdf_part(80.0, 80.0));
    assert!(envelopes_and_type(&page).0.is_empty(), "{notes:?}");
    // And a black square the layers don't have, away from the type.
    add_black_square(&mut page, 80.0, 4.0);
    let (d, notes, read) = open(page);
    assert!(read, "{notes:?}");
    let (envelopes, loose) = envelopes_and_type(&d);
    assert_eq!(envelopes, [vec!["FLUX".to_string()]], "{notes:?}");
    assert_eq!(loose, [("Note".to_string(), true)], "{notes:?}");
    assert!(!notes.iter().any(|n| n == crate::import::ai::ENVELOPE_TYPE_DRAWN), "{notes:?}");
}

/// A black square of 16 points at (`x`, `y`) put on top of `page`'s first layer.
fn add_black_square(page: &mut Document, x: f64, y: f64) {
    let paint = vectorcraft_color::Paint::solid(vectorcraft_color::Color::BLACK);
    let item = vectorcraft_doc::AppearanceItem::Fill(vectorcraft_doc::FillLayer::new(paint));
    let path = craft_geom::shapes::rectangle(craft_geom::Rect::new(x, y, x + 16.0, y + 16.0));
    let square = Node::path(page.alloc_id(), path, vectorcraft_doc::Appearance { items: vec![item], ..Default::default() });
    let layer = page.layers[0].id;
    page.insert(Some(layer), 0, square).unwrap();
}

/// A `.ai` whose layers would open alone, with the editing data trusted, opens alone with an
/// envelope of type live where the page draws it as the layers do, though the page also draws art
/// they don't have: not from the layers compared with the page, which would say they come from the
/// editing data all the same (#3179).
#[test]
fn trusted_layers_that_would_open_alone_open_alone_with_an_envelope_of_type_the_page_doesnt_hold_live() {
    let family = installed_family();
    let stories = [("FLUX\r", 0, (8170.0, 8180.0), (0.0, 0.0), 0.0), ("Note\r", 0, (8170.0, 8220.0), (0.0, 0.0), 0.0)];
    let mut doc = text_document(&stories).replace("(Helvetica)", &format!("({family})"));
    while ascii85(doc.as_bytes()).len() % 60 == 1 {
        doc.push('\n');
    }
    let (drawn, _) = drawn_envelope(&arc_envelope(&made_envelope_type(&doc), 30.0));
    let art = format!("u\n{}U\n{}", text_object(1), type_envelope(&arc_keys(0.3), &drawn));
    let file = private(&native_with_text(&layer("Art", true, &art), &doc));
    let names = crate::NameEncoding::default();
    let open = |page: Document, trust: bool| {
        let Err(layers) = crate::ai_layers_alone(&file, &[(100.0, 100.0)], 1.0, names, Default::default()) else { panic!("opened without the page") };
        crate::layered_ai_from(layers, page, vec![], false, trust, 1.0, names).unwrap()
    };
    let (mut page, _, _) = open(pdf_part(80.0, 80.0), false);
    add_black_square(&mut page, 80.0, 4.0);
    let (d, notes, read) = open(page, true);
    assert!(read, "{notes:?}");
    let (envelopes, loose) = envelopes_and_type(&d);
    assert_eq!(envelopes, [vec!["FLUX".to_string()]], "{notes:?}");
    assert_eq!(loose, [("Note".to_string(), true)], "{notes:?}");
    assert!(notes.is_empty(), "{notes:?}");
}

/// Of two envelopes of type in a `.ai` whose layers would open alone, the one the page holds
/// against the layers (it draws nothing where the envelope is) keeps its drawn art and its type,
/// hidden, with the note, and the other opens live: each by its place among the envelopes of type
/// as the layers are read, both times they are (#3179).
#[test]
fn layers_that_would_open_alone_keep_live_only_the_envelopes_of_type_the_page_doesnt_hold() {
    let family = installed_family();
    let stories = [
        ("FLUX\r", 0, (8170.0, 8180.0), (0.0, 0.0), 0.0),
        ("HILL\r", 0, (8170.0, 8200.0), (0.0, 0.0), 0.0),
        ("Note\r", 0, (8170.0, 8220.0), (0.0, 0.0), 0.0),
    ];
    let mut doc = text_document(&stories).replace("(Helvetica)", &format!("({family})"));
    while ascii85(doc.as_bytes()).len() % 60 == 1 {
        doc.push('\n');
    }
    let drawn = |story| drawn_envelope(&arc_envelope(&made_envelope_type_of(&doc, story), 30.0)).0;
    let art = format!(
        "u\n{}U\n{}{}",
        text_object(2),
        type_envelope_of(0, &arc_keys(0.3), &drawn(0), ""),
        type_envelope_of(1, &arc_keys(0.3), &drawn(1), "")
    );
    let file = private(&native_with_text(&layer("Art", true, &art), &doc));
    let names = crate::NameEncoding::default();
    let open = |page: Document| {
        let Err(layers) = crate::ai_layers_alone(&file, &[(100.0, 100.0)], 1.0, names, Default::default()) else { panic!("opened without the page") };
        crate::layered_ai_from(layers, page, vec![], false, false, 1.0, names).unwrap()
    };
    // The layers alone, with the drawn art of both envelopes, but the first's: the page draws
    // nothing where the first is.
    let (mut page, notes, _) = open(pdf_part(80.0, 80.0));
    let top = page.layers[0].clone();
    let first = top
        .children()
        .into_iter()
        .flatten()
        .filter(|n| matches!(n.kind, NodeKind::Group { .. }))
        .min_by(|a, b| a.visual_bounds().map_or(f64::MAX, |r| r.y0).total_cmp(&b.visual_bounds().map_or(f64::MAX, |r| r.y0)))
        .map(|n| n.id)
        .unwrap_or_else(|| panic!("no drawn art: {notes:?}"));
    page.remove(first).unwrap();
    let (d, notes, read) = open(page);
    assert!(read, "{notes:?}");
    let (envelopes, mut loose) = envelopes_and_type(&d);
    assert_eq!(envelopes, [vec!["HILL".to_string()]], "{notes:?}");
    loose.sort();
    assert_eq!(loose, [("FLUX".to_string(), false), ("Note".to_string(), true)], "{notes:?}");
    assert!(notes.iter().any(|n| n == crate::import::ai::ENVELOPE_TYPE_DRAWN), "{notes:?}");
}

/// An envelope of type whose type a text variable binds opens live, and the variable binds the type
/// in its contents, which took the place of the hidden text object the variable library names.
#[test]
fn an_envelope_of_type_bound_to_a_text_variable_opens_live_with_its_type_bound() {
    use vectorcraft_testkit::ai::{XmlValue, named, variable_library_data, xml_element, xml_node};
    let family = installed_family();
    let doc = type_envelope_text(&family, None);
    let (drawn, page) = drawn_envelope(&arc_envelope(&made_envelope_type(&doc), 30.0));
    let reference = "/XMLUIDREF : (type_x5F_1) ;";
    let attributes = [("trait", XmlValue::Str("textcontent")), ("varName", XmlValue::Unicode("v_text")), ("docRef", XmlValue::Raw(reference))];
    let declared = [xml_node(1, "variable", XmlValue::Str(""), &attributes, &[])];
    let set = xml_element("variableSet", &[("locked", "none")], &[xml_element("variables", &[], &declared)]);
    let library = variable_library_data(&xml_element("variableSets", &[], &[set]));
    let id = named("type_x5F_1").replace("%_", "");
    let envelope = type_envelope_with(&arc_keys(0.3), &drawn, &id);
    let art = native_with_text(&(library + &layer("Art", true, &format!("{}\n{envelope}", square(10, 10)))), &doc);
    let r = import(&eps(&format!("{}\n{page}", page_square(10, 10)), &art)).unwrap();
    let (envelopes, loose) = envelopes_and_type(&r.document);
    assert_eq!(envelopes, [vec!["FLUX".to_string()]], "{:?}", r.warnings);
    assert!(loose.is_empty(), "{loose:?}");
    let mut text = vec![];
    r.document.walk(|n| {
        if let NodeKind::Envelope { content, .. } = &n.kind {
            text.extend(content.iter().filter(|c| matches!(c.kind, NodeKind::Text(_))).map(|c| c.id));
        }
    });
    assert_eq!(r.document.variables.objects_of("v_text"), text, "{:?}", r.warnings);
    assert!(!r.warnings.iter().any(|n| n == crate::import::ai::ENVELOPE_TYPE_DRAWN), "{:?}", r.warnings);
    assert!(!r.warnings.iter().any(|n| n.contains("variable bindings")), "{:?}", r.warnings);
}

/// An asset holding the type of an envelope that opens live holds the type in its contents, which
/// took the place of the hidden text object the asset names (#9231).
#[test]
fn an_asset_holding_an_envelope_s_type_holds_its_type_when_it_opens_live() {
    let family = installed_family();
    let doc = type_envelope_text(&family, None);
    let (drawn, page) = drawn_envelope(&arc_envelope(&made_envelope_type(&doc), 30.0));
    let envelope = type_envelope_with(&arc_keys(0.3), &drawn, &asset_art_id(2).replace("%_", ""));
    let record = assets_record(&[("Flux", &[2])]);
    let art = native_with_text(&(record + &layer("Art", true, &format!("{}\n{envelope}", square(10, 10)))), &doc);
    let r = import(&eps(&format!("{}\n{page}", page_square(10, 10)), &art)).unwrap();
    assert_eq!(envelopes_and_type(&r.document).0, [vec!["FLUX".to_string()]], "{:?}", r.warnings);
    let mut text = vec![];
    r.document.walk(|n| {
        if let NodeKind::Envelope { content, .. } = &n.kind {
            text.extend(content.iter().filter(|c| matches!(c.kind, NodeKind::Text(_))).map(|c| c.id));
        }
    });
    let assets: Vec<(&str, Vec<vectorcraft_doc::NodeId>)> = r.document.assets.iter().map(|a| (a.name.as_str(), a.nodes.clone())).collect();
    assert_eq!(assets, [("Flux", text)], "{:?}", r.warnings);
}

/// Text variables bound to the type of two envelopes in a `.ai` whose layers would open alone, where
/// the page holds the first against the layers: the one whose envelope keeps its drawn art binds
/// the hidden type put back, and the other the type in the live envelope (#3179).
#[test]
fn a_text_variable_follows_its_type_into_a_live_envelope_and_back() {
    use vectorcraft_testkit::ai::{XmlValue, named, variable_library_data, xml_element, xml_node};
    let family = installed_family();
    let stories = [
        ("FLUX\r", 0, (8170.0, 8180.0), (0.0, 0.0), 0.0),
        ("HILL\r", 0, (8170.0, 8200.0), (0.0, 0.0), 0.0),
        ("Note\r", 0, (8170.0, 8220.0), (0.0, 0.0), 0.0),
    ];
    let mut doc = text_document(&stories).replace("(Helvetica)", &format!("({family})"));
    while ascii85(doc.as_bytes()).len() % 60 == 1 {
        doc.push('\n');
    }
    let declare = |name: &str, id: &str| {
        let reference = format!("/XMLUIDREF : ({id}) ;");
        let attributes = [("trait", XmlValue::Str("textcontent")), ("varName", XmlValue::Unicode(name)), ("docRef", XmlValue::Raw(&reference))];
        xml_node(1, "variable", XmlValue::Str(""), &attributes, &[])
    };
    let declared = [declare("v_flux", "flux_x5F_1"), declare("v_hill", "hill_x5F_1")];
    let set = xml_element("variableSet", &[("locked", "none")], &[xml_element("variables", &[], &declared)]);
    let library = variable_library_data(&xml_element("variableSets", &[], &[set]));
    let drawn = |story| drawn_envelope(&arc_envelope(&made_envelope_type_of(&doc, story), 30.0)).0;
    let id = |name: &str| named(name).replace("%_", "");
    let art = format!(
        "u\n{}U\n{}{}",
        text_object(2),
        type_envelope_of(0, &arc_keys(0.3), &drawn(0), &id("flux_x5F_1")),
        type_envelope_of(1, &arc_keys(0.3), &drawn(1), &id("hill_x5F_1"))
    );
    let file = private(&native_with_text(&(library + &layer("Art", true, &art)), &doc));
    let names = crate::NameEncoding::default();
    let open = |page: Document| {
        let Err(layers) = crate::ai_layers_alone(&file, &[(100.0, 100.0)], 1.0, names, Default::default()) else { panic!("opened without the page") };
        crate::layered_ai_from(layers, page, vec![], false, false, 1.0, names).unwrap()
    };
    // The page draws nothing where the first envelope is.
    let (mut page, notes, _) = open(pdf_part(80.0, 80.0));
    let top = page.layers[0].clone();
    let first = top
        .children()
        .into_iter()
        .flatten()
        .filter(|n| matches!(n.kind, NodeKind::Group { .. }))
        .min_by(|a, b| a.visual_bounds().map_or(f64::MAX, |r| r.y0).total_cmp(&b.visual_bounds().map_or(f64::MAX, |r| r.y0)))
        .map(|n| n.id)
        .unwrap_or_else(|| panic!("no drawn art: {notes:?}"));
    page.remove(first).unwrap();
    let (d, notes, read) = open(page);
    assert!(read, "{notes:?}");
    assert_eq!(envelopes_and_type(&d).0, [vec!["HILL".to_string()]], "{notes:?}");
    let (mut hidden, mut live) = (vec![], vec![]);
    d.walk(|n| match &n.kind {
        NodeKind::Text(t) if t.plain_text() == "FLUX" && !n.visible => hidden.push(n.id),
        NodeKind::Envelope { content, .. } => live.extend(content.iter().filter(|c| matches!(c.kind, NodeKind::Text(_))).map(|c| c.id)),
        _ => {}
    });
    assert_eq!(d.variables.objects_of("v_flux"), hidden, "{notes:?}");
    assert_eq!(d.variables.objects_of("v_hill"), live, "{notes:?}");
    assert!(!notes.iter().any(|n| n.contains("variable bindings")), "{notes:?}");
}

/// Assets holding the type of two envelopes in a `.ai` whose layers would open alone, where the
/// page holds the first against the layers: the asset whose envelope keeps its drawn art holds the
/// hidden type put back, and the other the type in the live envelope (#9231).
#[test]
fn an_asset_follows_its_type_into_a_live_envelope_and_back() {
    let family = installed_family();
    let stories = [
        ("FLUX\r", 0, (8170.0, 8180.0), (0.0, 0.0), 0.0),
        ("HILL\r", 0, (8170.0, 8200.0), (0.0, 0.0), 0.0),
        ("Note\r", 0, (8170.0, 8220.0), (0.0, 0.0), 0.0),
    ];
    let mut doc = text_document(&stories).replace("(Helvetica)", &format!("({family})"));
    while ascii85(doc.as_bytes()).len() % 60 == 1 {
        doc.push('\n');
    }
    let drawn = |story| drawn_envelope(&arc_envelope(&made_envelope_type_of(&doc, story), 30.0)).0;
    let id = |n: u32| asset_art_id(n).replace("%_", "");
    let art = format!(
        "u\n{}U\n{}{}",
        text_object(2),
        type_envelope_of(0, &arc_keys(0.3), &drawn(0), &id(2)),
        type_envelope_of(1, &arc_keys(0.3), &drawn(1), &id(3))
    );
    let record = assets_record(&[("Flux", &[2]), ("Hill", &[3])]);
    let file = private(&native_with_text(&(record + &layer("Art", true, &art)), &doc));
    let names = crate::NameEncoding::default();
    let open = |page: Document| {
        let Err(layers) = crate::ai_layers_alone(&file, &[(100.0, 100.0)], 1.0, names, Default::default()) else { panic!("opened without the page") };
        crate::layered_ai_from(layers, page, vec![], false, false, 1.0, names).unwrap()
    };
    // The page draws nothing where the first envelope is.
    let (mut page, notes, _) = open(pdf_part(80.0, 80.0));
    let top = page.layers[0].clone();
    let first = top
        .children()
        .into_iter()
        .flatten()
        .filter(|n| matches!(n.kind, NodeKind::Group { .. }))
        .min_by(|a, b| a.visual_bounds().map_or(f64::MAX, |r| r.y0).total_cmp(&b.visual_bounds().map_or(f64::MAX, |r| r.y0)))
        .map(|n| n.id)
        .unwrap_or_else(|| panic!("no drawn art: {notes:?}"));
    page.remove(first).unwrap();
    let (d, notes, read) = open(page);
    assert!(read, "{notes:?}");
    assert_eq!(envelopes_and_type(&d).0, [vec!["HILL".to_string()]], "{notes:?}");
    let (mut hidden, mut live) = (vec![], vec![]);
    d.walk(|n| match &n.kind {
        NodeKind::Text(t) if t.plain_text() == "FLUX" && !n.visible => hidden.push(n.id),
        NodeKind::Envelope { content, .. } => live.extend(content.iter().filter(|c| matches!(c.kind, NodeKind::Text(_))).map(|c| c.id)),
        _ => {}
    });
    let assets: Vec<(&str, Vec<vectorcraft_doc::NodeId>)> = d.assets.iter().map(|a| (a.name.as_str(), a.nodes.clone())).collect();
    assert_eq!(assets, [("Flux", hidden), ("Hill", live)], "{notes:?}");
}

/// An envelope of type whose type a visibility variable binds keeps its drawn art: the binding stays
/// the hidden type's, since in a live envelope it would show and hide only the type, not the
/// envelope (#3179).
#[test]
fn an_envelope_of_type_bound_to_a_visibility_variable_keeps_its_drawn_art() {
    use vectorcraft_testkit::ai::{XmlValue, named, variable_library_data, xml_element, xml_node};
    let family = installed_family();
    let doc = type_envelope_text(&family, None);
    let (drawn, page) = drawn_envelope(&arc_envelope(&made_envelope_type(&doc), 30.0));
    let reference = "/XMLUIDREF : (type_x5F_1) ;";
    let attributes = [("trait", XmlValue::Str("visibility")), ("varName", XmlValue::Unicode("v_shown")), ("docRef", XmlValue::Raw(reference))];
    let declared = [xml_node(1, "variable", XmlValue::Str(""), &attributes, &[])];
    let set = xml_element("variableSet", &[("locked", "none")], &[xml_element("variables", &[], &declared)]);
    let library = variable_library_data(&xml_element("variableSets", &[], &[set]));
    // The text object's XML id, on plain lines as `type_envelope_with` takes it.
    let id = named("type_x5F_1").replace("%_", "");
    let envelope = type_envelope_with(&arc_keys(0.3), &drawn, &id);
    let art = native_with_text(&(library + &layer("Art", true, &format!("{}\n{envelope}", square(10, 10)))), &doc);
    let r = import(&eps(&format!("{}\n{page}", page_square(10, 10)), &art)).unwrap();
    assert_eq!(names(&r.document), ["Art"], "{:?}", r.warnings);
    let (envelopes, loose) = envelopes_and_type(&r.document);
    assert!(envelopes.is_empty(), "{envelopes:?}");
    assert_eq!(loose, [("FLUX".to_string(), false)], "{:?}", r.warnings);
    let mut text = vec![];
    r.document.walk(|n| {
        if matches!(n.kind, NodeKind::Text(_)) {
            text.push(n.id);
        }
    });
    assert_eq!(r.document.variables.objects_of("v_shown"), text, "{:?}", r.warnings);
    assert!(r.warnings.iter().any(|n| n == crate::import::ai::ENVELOPE_TYPE_DRAWN), "{:?}", r.warnings);
    assert!(!r.warnings.iter().any(|n| n.contains("variable bindings")), "{:?}", r.warnings);
}

/// Both redirections of a binding in one file: hidden styled type that comes in as a group of its
/// look and the type, with a visibility and a text variable, and an envelope of type that opens
/// live, with a text variable. The visibility variable binds the group, the styled type's text
/// variable its type in the group, and the envelope's text variable the type in the live envelope.
#[test]
fn a_styled_type_s_group_and_a_live_envelope_s_type_are_bound_apart() {
    use vectorcraft_testkit::ai::{XmlValue, named, variable_library_data, xml_element, xml_node};
    let family = installed_family();
    let stories = [("FLUX\r", 0, (8170.0, 8180.0), (0.0, 0.0), 0.0), ("Bang\r", 0, (8200.0, 8180.0), (0.0, 0.0), 0.0)];
    let mut doc = text_document(&stories).replace("(Helvetica)", &format!("({family})"));
    while ascii85(doc.as_bytes()).len() % 60 == 1 {
        doc.push('\n');
    }
    let declare = |name: &str, t: &str, id: &str| {
        let reference = format!("/XMLUIDREF : ({id}) ;");
        let attributes = [("trait", XmlValue::Str(t)), ("varName", XmlValue::Unicode(name)), ("docRef", XmlValue::Raw(&reference))];
        xml_node(1, "variable", XmlValue::Str(""), &attributes, &[])
    };
    let declared = [
        declare("v_shown", "visibility", "styled_x5F_1"),
        declare("v_styled", "textcontent", "styled_x5F_1"),
        declare("v_flux", "textcontent", "flux_x5F_1"),
    ];
    let set = xml_element("variableSet", &[("locked", "none")], &[xml_element("variables", &[], &declared)]);
    let library = variable_library_data(&xml_element("variableSets", &[], &[set]));
    let (drawn, page) = drawn_envelope(&arc_envelope(&made_envelope_type_of(&doc, 0), 30.0));
    let envelope = type_envelope_of(0, &arc_keys(0.3), &drawn, &named("flux_x5F_1").replace("%_", ""));
    // Story 1's type, hidden and locked, its look at half opacity (as in
    // `a_visibility_variable_on_hidden_styled_type_binds_the_group_that_hides_it`).
    let drawing = "0 0 1 0 k\n54 56 m\n100 56 L\n100 80 L\n54 80 L\nf";
    let look = format!("0 Ae\nu\n/AI11Text :\n1 /FreeUndo ,\n0 /FrameIndex ,\n1 /StoryIndex ,\n;\n{drawing}\nU\n0 0.5 0 0 0 Xy\n0 0 Xd\n6 () XW\n");
    let own: String = text_object(1).lines().map(|l| format!("%_{l}\n")).collect();
    let styled = format!("{look}1 Xw\n1 A\n{own}{}1 (Unlisted) XW\n0 Xw\n0 A\n", named("styled_x5F_1"));
    let art = native_with_text(&(library + &layer("Art", true, &format!("{}\n{envelope}{styled}", square(10, 10)))), &doc);
    let r = import(&eps(&format!("{}\n{page}", page_square(10, 10)), &art)).unwrap();
    let (envelopes, _) = envelopes_and_type(&r.document);
    assert_eq!(envelopes, [vec!["FLUX".to_string()]], "{:?}", r.warnings);
    let (mut live, mut group, mut grouped) = (vec![], vec![], vec![]);
    r.document.walk(|n| match &n.kind {
        NodeKind::Envelope { content, .. } => live.extend(content.iter().filter(|c| matches!(c.kind, NodeKind::Text(_))).map(|c| c.id)),
        NodeKind::Group { .. } if !n.visible => {
            group.push(n.id);
            grouped.extend(n.children().into_iter().flatten().filter(|c| matches!(c.kind, NodeKind::Text(_))).map(|c| c.id));
        }
        _ => {}
    });
    let vars = &r.document.variables;
    assert_eq!(vars.objects_of("v_flux"), live, "the type in the live envelope: {:?}", r.warnings);
    assert_eq!(vars.objects_of("v_shown"), group, "the hidden group, not the type in it: {:?}", r.warnings);
    assert_eq!(vars.objects_of("v_styled"), grouped, "the type in the group: {:?}", r.warnings);
    assert!(!live.is_empty() && group.len() == 1 && grouped.len() == 1, "{:?}", r.warnings);
    assert!(!r.warnings.iter().any(|n| n.contains("variable bindings")), "{:?}", r.warnings);
}

/// A one-patch warp grid as the editing data saves it, which no warp style draws: its top edge
/// rises to the right and bulges up. In art space, corners (20, 40) (20, 73) (80, 61) (80, 40), each
/// with its handles towards the next corner and the previous one.
fn rising_grid() -> String {
    let corner = |x: f64, y: f64, nx: f64, ny: f64, px: f64, py: f64| format!("[0.8 1 {x} {y} {nx} {ny} 1 {px} {py} 1] /N X#\n");
    format!(
        "/Mesh X!\n2 /Version X#\n/Cartesian /Type X#\n[1 1] /Size X#\n/Data X#\n/DeviceGray /CS X#\n[0 0] /P X#\n{}{}{}{}/E X#\n/End X!\n",
        corner(20.0, 40.0, 20.0, 51.0, 40.0, 40.0),
        corner(20.0, 73.0, 40.0, 80.0, 20.0, 62.0),
        corner(80.0, 61.0, 80.0, 54.0, 60.0, 72.0),
        corner(80.0, 40.0, 60.0, 40.0, 80.0, 47.0),
    )
}

/// [`rising_grid`] on the page axes as a mesh envelope reads it: its points from the top left, row
/// by row, and their handles (towards the next column, the previous one, the next row and the
/// previous one; none out of the grid).
fn rising_kind() -> vectorcraft_doc::live::EnvelopeKind {
    use kurbo::{Point, Vec2};
    let z = Vec2::ZERO;
    vectorcraft_doc::live::EnvelopeKind::Mesh {
        rows: 1,
        cols: 1,
        points: vec![Point::new(20.0, 27.0), Point::new(80.0, 39.0), Point::new(20.0, 60.0), Point::new(80.0, 60.0)],
        handles: vec![
            [Vec2::new(20.0, -7.0), z, Vec2::new(0.0, 11.0), z],
            [z, Vec2::new(-20.0, -11.0), Vec2::new(0.0, 7.0), z],
            [Vec2::new(20.0, 0.0), z, z, Vec2::new(0.0, -11.0)],
            [z, Vec2::new(-20.0, 0.0), z, Vec2::new(0.0, -7.0)],
        ],
    }
}

/// The anchors of the paths `n` draws once its live art is expanded.
fn drawn_anchors(n: &Node) -> Vec<kurbo::Point> {
    fn walk(n: &Node, out: &mut Vec<kurbo::Point>) {
        match &n.kind {
            NodeKind::Path { path, .. } => out.extend(path.subpaths.iter().flat_map(|s| s.anchors.iter().map(|a| a.p))),
            _ => n.children().into_iter().flatten().for_each(|c| walk(c, out)),
        }
    }
    let mut out = vec![];
    walk(&vectorcraft_effects::expand_live_deep(None, n), &mut out);
    out
}

/// A warp of type whose own warp draws apart from its drawn art, where the grid the file saves for
/// it draws as that art, opens as a mesh envelope on that grid, its points and handles as saved:
/// the type is editable, and new text fills the same shape (#3179).
#[test]
fn a_warp_of_type_opens_as_a_mesh_on_its_saved_grid_and_keeps_its_shape_when_its_text_changes() {
    use vectorcraft_doc::live::EnvelopeKind;
    let family = installed_family();
    let doc = type_envelope_text(&family, None);
    let mut text = made_envelope_type(&doc);
    text.visible = true;
    let options = vectorcraft_doc::live::EnvelopeOptions::NEW;
    let shaped = |text: Node| {
        let content = vec![std::sync::Arc::new(text)];
        let kind = Box::new(rising_kind());
        Node::new(
            vectorcraft_doc::NodeId(1_000_000),
            NodeKind::Envelope { content, kind, fidelity: 50.0, editing: false, options, frame: Box::default() },
        )
    };
    let (drawn, page) = drawn_envelope(&shaped(text));
    let art =
        native_with_text(&layer("Art", true, &format!("{}\n{}", square(10, 10), type_envelope_on(&arc_keys(0.3), &rising_grid(), &drawn, ""))), &doc);
    let r = import(&eps(&format!("{}\n{page}", page_square(10, 10)), &art)).unwrap();
    assert_eq!(names(&r.document), ["Art"], "{:?}", r.warnings);
    let (envelopes, loose) = envelopes_and_type(&r.document);
    assert_eq!(envelopes, [vec!["FLUX".to_string()]], "{:?}", r.warnings);
    assert!(loose.is_empty(), "{loose:?}");
    assert!(super::tests::program_warnings(&r.warnings).is_empty(), "{:?}", r.warnings);
    let mut live = None;
    r.document.walk(|n| {
        if matches!(n.kind, NodeKind::Envelope { .. }) {
            live = Some(n.clone());
        }
    });
    let mut live = live.unwrap();
    let NodeKind::Envelope { kind, content, .. } = &mut live.kind else { panic!("not an envelope: {live:?}") };
    let (EnvelopeKind::Mesh { rows, cols, points, handles }, EnvelopeKind::Mesh { points: want, handles: want_h, .. }) = (&**kind, rising_kind())
    else {
        panic!("not a mesh envelope: {kind:?}")
    };
    assert_eq!((*rows, *cols), (1, 1));
    assert!(points.iter().zip(&want).all(|(p, q)| (*p - *q).hypot() < 1e-6), "{points:?}");
    assert!(handles.iter().flatten().zip(want_h.iter().flatten()).all(|(h, g)| (*h - *g).hypot() < 1e-6), "{handles:?}");
    // New text in the envelope fills the grid as the old did: "HIH", whose corners are its glyphs',
    // reaches each corner of the grid.
    let NodeKind::Text(t) = &mut std::sync::Arc::make_mut(&mut content[0]).kind else { panic!("type") };
    let style = t.runs[0].style.clone();
    t.runs = vec![vectorcraft_doc::TextRun::new("HIH", style)];
    (t.cached_bounds, t.cached_ink) = (None, None);
    t.cached_baselines.clear();
    let anchors = drawn_anchors(&live);
    for corner in want {
        let near = anchors.iter().map(|a| (*a - corner).hypot()).fold(f64::INFINITY, f64::min);
        assert!(near < 0.25, "{corner:?} is {near} from the new text");
    }
}

/// In the layers, type from the text document made a clipping mask (a clipping group with no
/// clipping path, the type last, or last in a group of its own) clips the group's art as the page
/// draws it: the type comes in as the group's clipping path, editable, and the art doesn't paint
/// past it.
#[test]
fn type_made_a_clipping_mask_clips_its_group_in_the_layers() {
    use vectorcraft_doc::live::{EnvelopeKind, EnvelopeOptions, envelope_content_bounds};
    let family = installed_family();
    let doc = type_envelope_text(&family, None);
    // The page: the type's glyphs in the yellow of the square they clip, which covers the page, and
    // drawn through a flat mesh over their box, which leaves them where they are.
    let mut yellow = made_envelope_type(&type_envelope_text(&family, Some("/0 << /0 2 /1 [ 1.0 0.0 0.0 1.0 0.0 ] >>")));
    yellow.visible = true;
    let content = vec![std::sync::Arc::new(yellow)];
    let g = envelope_content_bounds(&content).unwrap();
    let points = vec![kurbo::Point::new(g.x0, g.y0), kurbo::Point::new(g.x1, g.y0), kurbo::Point::new(g.x0, g.y1), kurbo::Point::new(g.x1, g.y1)];
    let kind = Box::new(EnvelopeKind::Mesh { rows: 1, cols: 1, points, handles: vec![[kurbo::Vec2::ZERO; 4]; 4] });
    let options = EnvelopeOptions::NEW;
    let flat = Node::new(
        vectorcraft_doc::NodeId(1_000_000),
        NodeKind::Envelope { content, kind, fidelity: 50.0, editing: false, options, frame: Box::default() },
    );
    let (_, page) = drawn_envelope(&flat);
    let text = text_object(0);
    // The type directly in the clipping group, tagged, and in a group of its own that is tagged.
    for (typed, tag) in [(format!("{text}/Kind (type) XT\n"), "type"), (format!("u\nH\n{text}U\n/Kind (group) XT\n"), "group")] {
        let clipped = format!("q\n0 0 1 0 k\n0 0 m\n100 0 L\n100 100 L\n0 100 L\nf\n{typed}Q\n");
        let art = native_with_text(&layer("Art", true, &clipped), &doc);
        let r = import(&eps(&page, &art)).unwrap();
        // The layers are used, none of their art replaced with the page's (the note on how the type
        // differs from the page is about the edges of its glyphs).
        assert_eq!(names(&r.document), ["Art"], "{typed}: {:?}", r.warnings);
        assert!(!r.warnings.iter().any(|w| w.contains("came in as its art") || w.contains("weren't read")), "{typed}: {:?}", r.warnings);
        let children = r.document.layers[0].children().unwrap();
        let [group] = children.as_slice() else { panic!("{typed}: {children:#?}") };
        let NodeKind::Group { children, clip: true } = &group.kind else { panic!("{typed}: not clipped: {group:#?}") };
        let (NodeKind::Text(t), NodeKind::Path { .. }) = (&children[0].kind, &children[1].kind) else { panic!("{typed}: {children:#?}") };
        assert_eq!(t.plain_text(), "FLUX", "{typed}");
        let data = children[0].extras().attrs.as_ref().map(|a| a.data.clone());
        assert_eq!(data, Some(vec![("Kind".to_string(), tag.to_string())]), "{typed}");
    }
}

/// Type made a clipping mask in an envelope's contents (a clipping group with no clipping path, the
/// type last) clips the art under it there, as the drawn art shows: the envelope opens live, its
/// type editable as the group's clipping path. The art it clips covers the type's glyphs and stays
/// inside their box, so the envelope maps from that box however the art past the type would count.
#[test]
fn an_envelope_whose_type_clips_its_contents_opens_live_with_the_type_clipping_them() {
    let family = installed_family();
    let doc = type_envelope_text(&family, None);
    // What it draws: the type in the yellow of the square it clips, which covers it.
    let yellow = made_envelope_type(&type_envelope_text(&family, Some("/0 << /0 2 /1 [ 1.0 0.0 0.0 1.0 0.0 ] >>")));
    let shaped = |text: Node| {
        let mut text = text;
        text.visible = true;
        let options = vectorcraft_doc::live::EnvelopeOptions::NEW;
        let content = vec![std::sync::Arc::new(text)];
        Node::new(
            vectorcraft_doc::NodeId(1_000_000),
            NodeKind::Envelope { content, kind: Box::new(rising_kind()), fidelity: 50.0, editing: false, options, frame: Box::default() },
        )
    };
    let glyphs = vectorcraft_doc::live::envelope_content_bounds(&[std::sync::Arc::new(yellow.clone())]).unwrap();
    let (drawn, page) = drawn_envelope(&shaped(yellow));
    // A yellow square over the glyphs' box, just inside it.
    let (x0, y0) = to_art(kurbo::Point::new(glyphs.x0 + 0.01, glyphs.y1 - 0.01));
    let (x1, y1) = to_art(kurbo::Point::new(glyphs.x1 - 0.01, glyphs.y0 + 0.01));
    let contents = format!("q\n0 0 1 0 k\n{x0} {y0} m\n{x1} {y0} L\n{x1} {y1} L\n{x0} {y1} L\nf\n{}Q\n", text_object(0));
    let envelope = type_envelope_holding(&arc_keys(0.3), &rising_grid(), &contents, &drawn);
    let art = native_with_text(&layer("Art", true, &format!("{}\n{envelope}", square(10, 10))), &doc);
    let r = import(&eps(&format!("{}\n{page}", page_square(10, 10)), &art)).unwrap();
    assert_eq!(names(&r.document), ["Art"], "{:?}", r.warnings);
    assert!(super::tests::program_warnings(&r.warnings).is_empty(), "{:?}", r.warnings);
    let mut live = vec![];
    r.document.walk(|n| {
        if let NodeKind::Envelope { content, .. } = &n.kind {
            live.push(content.clone());
        }
    });
    let [content] = live.as_slice() else { panic!("{:?}", r.warnings) };
    let [group] = content.as_slice() else { panic!("{content:#?}") };
    let NodeKind::Group { children, clip: true } = &group.kind else { panic!("not clipped: {group:#?}") };
    let (NodeKind::Text(t), NodeKind::Path { .. }) = (&children[0].kind, &children[1].kind) else { panic!("{children:#?}") };
    assert_eq!(t.plain_text(), "FLUX");
}

/// A warp of stroked type with Distort Appearance whose drawn art maps the type's bounds with its
/// strokes onto the grid the file saves (not its glyphs' bounds alone) opens live as a mesh envelope
/// mapping from that box (#3179). The drawn art strokes the bent outlines at the stroke's own weight,
/// as files draw it (#6644).
#[test]
fn a_warp_of_stroked_type_maps_from_its_bounds_with_strokes_where_its_drawn_art_does() {
    use vectorcraft_doc::live::{envelope_content_boxes, envelope_stroke_margin};
    let family = installed_family();
    // "FLUX" stroked 4 points wide in black.
    let stroked = "/53 << /99 /CAITextPaint /0 << /0 2 /1 [ 1.0 0.0 1.0 0.0 0.0 ] >> >> /54 << /99 /CAITextPaint /0 << /0 2 /1 [ 1.0 0.0 0.0 0.0 1.0 ] >> >> /57 true /63 4.0";
    let doc = type_envelope_text(&family, None).replace("/53 << /99 /CAITextPaint /0 << /0 2 /1 [ 1.0 0.0 1.0 0.0 0.0 ] >> >>", stroked);
    let mut text = made_envelope_type(&doc);
    text.visible = true;
    assert!(matches!(&text.kind, NodeKind::Text(t) if t.runs[0].style.stroke_width == 4.0), "{text:?}");
    let content = vec![std::sync::Arc::new(text)];
    let (with, without) = envelope_content_boxes(&content, kurbo::Affine::IDENTITY).unwrap();
    let mut options = vectorcraft_doc::live::EnvelopeOptions::NEW;
    options.bounds_margin = envelope_stroke_margin(with, without).unwrap();
    assert!(options.bounds_margin.iter().all(|m| *m > 0.0), "{options:?}");
    let shaped = Node::new(
        vectorcraft_doc::NodeId(1_000_000),
        NodeKind::Envelope { content, kind: Box::new(rising_kind()), fidelity: 50.0, editing: false, options, frame: Box::default() },
    );
    let (drawn, page) = drawn_stroked_envelope(&shaped);
    let art =
        native_with_text(&layer("Art", true, &format!("{}\n{}", square(10, 10), type_envelope_on(&arc_keys(0.3), &rising_grid(), &drawn, ""))), &doc);
    let r = import(&eps(&format!("{}\n{page}", page_square(10, 10)), &art)).unwrap();
    assert_eq!(names(&r.document), ["Art"], "{:?}", r.warnings);
    let (envelopes, loose) = envelopes_and_type(&r.document);
    assert_eq!(envelopes, [vec!["FLUX".to_string()]], "{:?}", r.warnings);
    assert!(loose.is_empty(), "{loose:?}");
    let mut margin = None;
    r.document.walk(|n| {
        if let NodeKind::Envelope { options, .. } = &n.kind {
            margin = Some(options.bounds_margin);
        }
    });
    assert_eq!(margin, Some(options.bounds_margin));
}

/// What the type in `content` paints, measured apart from the import: each piece of its outlines
/// filled, and outlined by kurbo's stroker with each of its strokes' weight, join and miter limit.
fn painted_by_kurbo(content: &[std::sync::Arc<Node>]) -> kurbo::Rect {
    use kurbo::Shape;
    let mut out: Option<kurbo::Rect> = None;
    for n in content {
        let outlines = vectorcraft_effects::outline_text(n).unwrap();
        for piece in outlines.children().unwrap() {
            let bp = piece.stroke_path().unwrap();
            out = craft_geom::union_opt(out, Some(bp.bounding_box()));
            for s in piece.appearance.painted_strokes() {
                let join = match s.join {
                    vectorcraft_doc::LineJoin::Miter => kurbo::Join::Miter,
                    vectorcraft_doc::LineJoin::Round => kurbo::Join::Round,
                    vectorcraft_doc::LineJoin::Bevel => kurbo::Join::Bevel,
                };
                let stroke = kurbo::Stroke::new(s.width).with_join(join).with_miter_limit(s.miter_limit);
                let outline = kurbo::stroke(bp.iter(), &stroke, &kurbo::StrokeOpts::default(), 1e-4);
                out = craft_geom::union_opt(out, Some(outline.bounding_box()));
            }
        }
    }
    out.unwrap()
}

/// A warp of type stroked with miter joins, Distort Appearance on, whose drawn art maps the type from
/// what it paints, the miter tips at the sharp corners of its X past half the stroke's weight
/// included, as users' files map some such type, opens live as a mesh envelope on its saved grid
/// mapping from that box, where its glyphs grown by half the weight don't draw as that art (#6824).
#[test]
fn a_warp_of_mitred_type_maps_from_what_its_stroke_paints_where_its_drawn_art_does() {
    use vectorcraft_doc::live::{envelope_content_boxes, envelope_stroke_margin};
    let family = installed_family();
    // "FLUX" stroked 4 points wide in black, with miter joins at a limit of 10.
    let stroked = "/53 << /99 /CAITextPaint /0 << /0 2 /1 [ 1.0 0.0 1.0 0.0 0.0 ] >> >> /54 << /99 /CAITextPaint /0 << /0 2 /1 [ 1.0 0.0 0.0 0.0 1.0 ] >> >> /57 true /62 0 /63 4.0 /64 10.0";
    let doc = type_envelope_text(&family, None).replace("/53 << /99 /CAITextPaint /0 << /0 2 /1 [ 1.0 0.0 1.0 0.0 0.0 ] >> >>", stroked);
    let mut text = made_envelope_type(&doc);
    text.visible = true;
    assert!(
        matches!(&text.kind, NodeKind::Text(t) if t.runs[0].style.stroke_join == vectorcraft_doc::LineJoin::Miter && t.runs[0].style.stroke_miter_limit == 10.0),
        "{text:?}"
    );
    let content = vec![std::sync::Arc::new(text)];
    let (half, glyphs) = envelope_content_boxes(&content, kurbo::Affine::IDENTITY).unwrap();
    let painted = painted_by_kurbo(&content);
    assert!(painted.x0 < half.x0 - 0.5 || painted.x1 > half.x1 + 0.5, "{painted:?} {half:?}");
    let mut options = vectorcraft_doc::live::EnvelopeOptions::NEW;
    options.bounds_margin = envelope_stroke_margin(painted, glyphs).unwrap();
    let shaped = Node::new(
        vectorcraft_doc::NodeId(1_000_000),
        NodeKind::Envelope { content, kind: Box::new(rising_kind()), fidelity: 50.0, editing: false, options, frame: Box::default() },
    );
    let (drawn, page) = drawn_stroked_envelope(&shaped);
    let art =
        native_with_text(&layer("Art", true, &format!("{}\n{}", square(10, 10), type_envelope_on(&arc_keys(0.3), &rising_grid(), &drawn, ""))), &doc);
    let r = import(&eps(&format!("{}\n{page}", page_square(10, 10)), &art)).unwrap();
    assert_eq!(names(&r.document), ["Art"], "{:?}", r.warnings);
    let (envelopes, loose) = envelopes_and_type(&r.document);
    assert_eq!(envelopes, [vec!["FLUX".to_string()]], "{:?}", r.warnings);
    assert!(loose.is_empty(), "{loose:?}");
    // It maps from what the type paints, within a hundredth of a point on each side.
    let mut margin = None;
    r.document.walk(|n| {
        if let NodeKind::Envelope { options, .. } = &n.kind {
            margin = Some(options.bounds_margin);
        }
    });
    let [top, bottom, left, right] = margin.unwrap().map(f64::from);
    let from = kurbo::Rect::new(
        glyphs.x0 - left * glyphs.width(),
        glyphs.y0 - top * glyphs.height(),
        glyphs.x1 + right * glyphs.width(),
        glyphs.y1 + bottom * glyphs.height(),
    );
    let off = [from.x0 - painted.x0, from.y0 - painted.y0, from.x1 - painted.x1, from.y1 - painted.y1];
    assert!(off.iter().all(|d| d.abs() < 0.01), "{from:?} {painted:?}");
}

/// The drawn art of `envelope` (on the page axes), an envelope of type stroked by its characters,
/// as the drawn art of `.ai` files strokes type in an envelope: the bent glyph outlines the envelope
/// draws of its type unstroked, each filled in its type's color, then each stroked with the type's
/// stroke (its weight, color, join and miter limit) whatever the grid does to it, and the page's
/// PostScript for them (#6644).
fn drawn_stroked_envelope(envelope: &Node) -> (String, String) {
    let NodeKind::Envelope { content, .. } = &envelope.kind else { panic!("an envelope") };
    let Some(NodeKind::Text(t)) = content.first().map(|c| &c.kind) else { panic!("type") };
    let stroke = t.runs[0].style.stroke_layer();
    let mut unstroked = envelope.clone();
    if let NodeKind::Envelope { content, .. } = &mut unstroked.kind {
        for c in content.iter_mut() {
            if let NodeKind::Text(t) = &mut std::sync::Arc::make_mut(c).kind {
                t.runs.iter_mut().for_each(|r| r.style.stroke = vectorcraft_color::Paint::None);
            }
        }
    }
    let (fills, fill_page) = drawn_envelope(&unstroked);
    let [r, g, b] = stroke.paint.color().map_or([0.0; 3], |c| c.to_rgb());
    let join = match stroke.join {
        vectorcraft_doc::LineJoin::Miter => 0,
        vectorcraft_doc::LineJoin::Round => 1,
        vectorcraft_doc::LineJoin::Bevel => 2,
    };
    let (w, limit) = (stroke.width, stroke.miter_limit);
    let mut art = format!("{fills}0 0 0 0 {r} {g} {b} XA\n{w} w\n{join} j\n{limit} M\n");
    let mut page = format!("{fill_page}{r} {g} {b} setrgbcolor {w} setlinewidth {join} setlinejoin {limit} setmiterlimit\n");
    let pt = |p: kurbo::Point| {
        let (x, y) = to_art(p);
        format!("{x} {y}")
    };
    vectorcraft_effects::expand_live_deep(None, &unstroked).walk(&mut |n| {
        let NodeKind::Path { path, .. } = &n.kind else { return };
        for el in path.to_bezpath().elements() {
            match *el {
                kurbo::PathEl::MoveTo(p) => {
                    art += &format!("{} m\n", pt(p));
                    page += &format!("newpath {} moveto ", pt(p));
                }
                kurbo::PathEl::LineTo(p) => {
                    art += &format!("{} L\n", pt(p));
                    page += &format!("{} lineto ", pt(p));
                }
                kurbo::PathEl::CurveTo(a, c, p) => {
                    art += &format!("{} {} {} C\n", pt(a), pt(c), pt(p));
                    page += &format!("{} {} {} curveto ", pt(a), pt(c), pt(p));
                }
                kurbo::PathEl::QuadTo(..) => {}
                kurbo::PathEl::ClosePath => {
                    art += "s\n";
                    page += "closepath stroke\n";
                }
            }
        }
    });
    (art, page)
}

/// An envelope of type with a character stroke, Distort Appearance on, whose drawn art strokes the
/// bent glyph outlines at the stroke's own weight (as `.ai` files draw the strokes of type in an
/// envelope, however much the grid squeezes or stretches it) opens live: VectorCraft draws the
/// stroke that way too (#6644).
#[test]
fn an_envelope_of_stroked_type_whose_drawn_art_strokes_the_bent_outlines_at_the_weight_opens_live() {
    let family = installed_family();
    // "FLUX" stroked 1.5 points wide in black with round joins.
    let stroked = "/53 << /99 /CAITextPaint /0 << /0 2 /1 [ 1.0 0.0 1.0 0.0 0.0 ] >> >> /54 << /99 /CAITextPaint /0 << /0 2 /1 [ 1.0 0.0 0.0 0.0 1.0 ] >> >> /57 true /62 1 /63 1.5";
    let doc = type_envelope_text(&family, None).replace("/53 << /99 /CAITextPaint /0 << /0 2 /1 [ 1.0 0.0 1.0 0.0 0.0 ] >> >>", stroked);
    let mut text = made_envelope_type(&doc);
    text.visible = true;
    assert!(
        matches!(&text.kind, NodeKind::Text(t) if t.runs[0].style.stroke_width == 1.5 && t.runs[0].style.stroke_join == vectorcraft_doc::LineJoin::Round),
        "{text:?}"
    );
    let shaped = Node::new(
        vectorcraft_doc::NodeId(1_000_000),
        NodeKind::Envelope {
            content: vec![std::sync::Arc::new(text)],
            kind: Box::new(rising_kind()),
            fidelity: 50.0,
            editing: false,
            options: vectorcraft_doc::live::EnvelopeOptions::NEW,
            frame: Box::default(),
        },
    );
    let (drawn, page) = drawn_stroked_envelope(&shaped);
    let art =
        native_with_text(&layer("Art", true, &format!("{}\n{}", square(10, 10), type_envelope_on(&arc_keys(0.3), &rising_grid(), &drawn, ""))), &doc);
    let r = import(&eps(&format!("{}\n{page}", page_square(10, 10)), &art)).unwrap();
    assert_eq!(names(&r.document), ["Art"], "{:?}", r.warnings);
    let (envelopes, loose) = envelopes_and_type(&r.document);
    assert_eq!(envelopes, [vec!["FLUX".to_string()]], "{:?}", r.warnings);
    assert!(loose.is_empty(), "{loose:?}");
}

/// A warp of type whose editing data saves no grid it can be shaped by keeps its drawn art and its
/// type, hidden, with the note, when its own warp draws apart from that art (#3179).
#[test]
fn a_warp_of_type_without_a_saved_grid_keeps_its_drawn_art() {
    let family = installed_family();
    let doc = type_envelope_text(&family, None);
    let mut text = made_envelope_type(&doc);
    text.visible = true;
    let content = vec![std::sync::Arc::new(text)];
    let options = vectorcraft_doc::live::EnvelopeOptions::NEW;
    let shaped = Node::new(
        vectorcraft_doc::NodeId(1_000_000),
        NodeKind::Envelope { content, kind: Box::new(rising_kind()), fidelity: 50.0, editing: false, options, frame: Box::default() },
    );
    let (drawn, page) = drawn_envelope(&shaped);
    let art = native_with_text(&layer("Art", true, &format!("{}\n{}", square(10, 10), type_envelope_on(&arc_keys(0.3), "", &drawn, ""))), &doc);
    let r = import(&eps(&format!("{}\n{page}", page_square(10, 10)), &art)).unwrap();
    assert_eq!(names(&r.document), ["Art"], "{:?}", r.warnings);
    let (envelopes, loose) = envelopes_and_type(&r.document);
    assert!(envelopes.is_empty(), "{envelopes:?}");
    assert_eq!(loose, [("FLUX".to_string(), false)], "{:?}", r.warnings);
    assert_eq!(super::tests::program_warnings(&r.warnings), [crate::import::ai::ENVELOPE_TYPE_DRAWN], "{:?}", r.warnings);
}

/// [`type_envelope_on`] while its contents are edited: the text object in the group before its
/// dictionary, and `shape` in its contents' block, where the editing data then saves the mesh.
fn type_envelope_editing(keys: &str, shape: &str, drawn: &str) -> String {
    let hidden = |s: &str| -> String { s.lines().map(|l| format!("%_{l}\n")).collect() };
    format!(
        "{}{}%_X=\n{}%_X+\n%_ (AIDeformArtKey) ,\n%_1 /Int (AIDeformStyle) ,\n%_;\n%_\n%_9 () XW\nu\n{drawn}U\n9 () XW\n(Adobe Deform Plugin) 1 0 0 XP\n",
        hidden(&format!("u\n{}U\n", text_object(0))),
        hidden(&format!("/ArtDictionary :\n{}", keys.replace("0 /Bool (AIDeformEditModeKey)", "1 /Bool (AIDeformEditModeKey)"))),
        hidden(&format!("0 g\n{shape}")),
    )
}

/// While the contents of an envelope of type are edited, its grid is kept in its dictionary, and in
/// some files it lies away from the drawn art by a move, the type with the drawn art. A warp of type
/// whose saved grid draws the type as large as its drawn art but elsewhere opens live as a mesh
/// envelope on that grid moved onto the drawn art (#3179). So does a hidden one (`1 Xw`), its type
/// shown in it.
#[test]
fn a_warp_of_type_in_edit_contents_whose_grid_stayed_behind_opens_on_its_drawn_art() {
    use vectorcraft_doc::live::EnvelopeKind;
    let family = installed_family();
    let doc = type_envelope_text(&family, None);
    let mut text = made_envelope_type(&doc);
    text.visible = true;
    // The drawn art is the grid's moved 10 points left and 25 down.
    let by = kurbo::Vec2::new(-10.0, 25.0);
    let EnvelopeKind::Mesh { rows, cols, points, handles } = rising_kind() else { panic!("a mesh") };
    let want: Vec<kurbo::Point> = points.iter().map(|p| *p + by).collect();
    let kind = EnvelopeKind::Mesh { rows, cols, points: want.clone(), handles };
    let options = vectorcraft_doc::live::EnvelopeOptions::NEW;
    let shaped = Node::new(
        vectorcraft_doc::NodeId(1_000_000),
        NodeKind::Envelope {
            content: vec![std::sync::Arc::new(text)],
            kind: Box::new(kind),
            fidelity: 50.0,
            editing: false,
            options,
            frame: Box::default(),
        },
    );
    let (drawn, page) = drawn_envelope(&shaped);
    let envelope = type_envelope_editing(&arc_keys(0.3), &rising_grid(), &drawn);
    // GUARDS: `1 Xw` hid the type and the drawn art alike, which then drew alike wherever they lay.
    for (envelope, page, shown) in [(envelope.clone(), page.as_str(), true), (format!("1 Xw\n{envelope}0 Xw\n"), "", false)] {
        let art = native_with_text(&layer("Art", true, &format!("{}\n{envelope}", square(10, 10))), &doc);
        let r = import(&eps(&format!("{}\n{page}", page_square(10, 10)), &art)).unwrap();
        assert_eq!(names(&r.document), ["Art"], "{:?}", r.warnings);
        let (envelopes, loose) = envelopes_and_type(&r.document);
        assert_eq!(envelopes, [vec!["FLUX".to_string()]], "{:?}", r.warnings);
        assert!(loose.is_empty(), "{loose:?}");
        assert!(super::tests::program_warnings(&r.warnings).is_empty(), "{:?}", r.warnings);
        let mut live = None;
        r.document.walk(|n| {
            if let NodeKind::Envelope { kind, editing, .. } = &n.kind {
                live = Some(((**kind).clone(), *editing, n.visible));
            }
        });
        let Some((EnvelopeKind::Mesh { points, .. }, true, visible)) = live else { panic!("not a mesh envelope in Edit Contents: {live:?}") };
        assert_eq!(visible, shown);
        assert_eq!(points.len(), want.len());
        assert!(points.iter().zip(&want).all(|(p, q)| (*p - *q).hypot() < 0.05), "{points:?}");
    }
}

/// A warp of type tried again on its saved grid leaves a check for each envelope of type still to
/// come: with one check too few for both, the next envelope, whose first try opens it, gets it.
#[test]
fn a_warp_of_type_tried_again_leaves_the_next_envelope_its_check() {
    use vectorcraft_doc::live::EnvelopeKind;
    let family = installed_family();
    let story = ("FLUX\r", 0, (8170.0, 8180.0), (0.0, 0.0), 0.0);
    let mut doc = text_document(&[story, story]).replace("(Helvetica)", &format!("({family})"));
    // [`native_with_text`] writes 60 characters a line: the end of the data, `~>`, isn't split.
    while ascii85(doc.as_bytes()).len() % 60 == 1 {
        doc.push('\n');
    }
    let text = made_envelope_type(&doc);
    // The first envelope, of story 0, draws as its saved grid and not as its warp: two checks.
    let mut shown = text.clone();
    shown.visible = true;
    let options = vectorcraft_doc::live::EnvelopeOptions::NEW;
    let shaped = Node::new(
        vectorcraft_doc::NodeId(1_000_000),
        NodeKind::Envelope {
            content: vec![std::sync::Arc::new(shown)],
            kind: Box::new(rising_kind()),
            fidelity: 50.0,
            editing: false,
            options,
            frame: Box::default(),
        },
    );
    let (drawn_grid, page_grid) = drawn_envelope(&shaped);
    let grid = type_envelope_on(&arc_keys(0.3), &rising_grid(), &drawn_grid, "");
    // The second, of story 1, draws as its warp: one check.
    let (drawn_arc, page_arc) = drawn_envelope(&arc_envelope(&text, 30.0));
    let arc = type_envelope(&arc_keys(0.3), &drawn_arc).replace("%_0 /StoryIndex", "%_1 /StoryIndex");
    // Envelopes of art before them use all but `left` of the import's checks.
    let hidden = |s: &str| -> String { s.lines().map(|l| format!("%_{l}\n")).collect() };
    let rect = "20 5 m\n20 95 L\n80 95 L\n80 5 L\n20 5 L\n";
    let corner = |x: f64, y: f64, nx: f64, ny: f64, px: f64, py: f64| format!("[0.8 1 {x} {y} {nx} {ny} 1 {px} {py} 1] /N X#\n");
    let mesh = format!(
        "/Mesh X!\n2 /Version X#\n/Cartesian /Type X#\n[1 1] /Size X#\n/Data X#\n/DeviceGray /CS X#\n[0 0] /P X#\n{}{}{}{}/E X#\n/End X!\n",
        corner(20.0, 5.0, 20.0, 35.0, 40.0, 5.0),
        corner(20.0, 95.0, 40.0, 95.0, 20.0, 65.0),
        corner(80.0, 95.0, 80.0, 65.0, 60.0, 95.0),
        corner(80.0, 5.0, 60.0, 5.0, 80.0, 35.0),
    );
    let red = "0 1 1 0 1 0 0 Xa\n";
    let filler = format!(
        "{}%_/ArtDictionary :\n%_131073 /Int (AIDeformOptionsKey) ,\n%_50 /Int (AIDeformFidelityKey) ,\n%_0 /Bool (AIDeformEditModeKey) ,\n%_X=\n{}%_X+\n%_ (AIDeformArtKey) ,\n%_2 /Int (AIDeformStyle) ,\n%_;\n%_\nu\n{red}{rect}f\nU\n(Adobe Deform Plugin) 1 0 0 XP\n",
        hidden(&format!("u\n{mesh}U\n")),
        hidden(&format!("u\n{red}{rect}f\nU\n")),
    );
    let page =
        format!("{}\n1 0 0 setrgbcolor 20 5 moveto 20 95 lineto 80 95 lineto 80 5 lineto closepath fill\n{page_grid}{page_arc}", page_square(10, 10));
    let file = |left: usize| {
        let body = format!("{}\n{}{grid}{arc}", square(10, 10), filler.repeat(crate::import::ai::MAX_CHECKED - left));
        eps(&page, &native_with_text(&layer("Art", true, &body), &doc))
    };
    // The live envelopes of type, by kind.
    let typed = |d: &Document| {
        let mut out = vec![];
        d.walk(|n| {
            if let NodeKind::Envelope { content, kind, .. } = &n.kind
                && content.iter().any(|c| matches!(c.kind, NodeKind::Text(_)))
            {
                out.push(if matches!(**kind, EnvelopeKind::Mesh { .. }) { "mesh" } else { "warp" });
            }
        });
        out
    };
    let r = import(&file(3)).unwrap();
    assert_eq!(names(&r.document), ["Art"], "{:?}", r.warnings);
    assert_eq!(typed(&r.document), ["mesh", "warp"], "{:?}", r.warnings);
    let r = import(&file(2)).unwrap();
    assert_eq!(names(&r.document), ["Art"], "{:?}", r.warnings);
    assert_eq!(typed(&r.document), ["warp"], "{:?}", r.warnings);
}

/// The fill of the first run of type `n`.
fn text_fill(n: &Node) -> Option<vectorcraft_color::Color> {
    let NodeKind::Text(t) = &n.kind else { return None };
    t.runs.first().and_then(|r| r.style.fill.color())
}

/// A live envelope that draws a little apart from its drawn art, in layers that already differ
/// from the page almost as much as the page check takes, would make them differ too much: its
/// drawn art is put back, so the file still opens from its layers.
#[test]
fn a_live_envelope_that_would_tip_the_page_check_keeps_its_drawn_art() {
    let rect = |x0: f64, y0: f64, x1: f64, y1: f64| format!("{x0} {y0} m\n{x0} {y1} L\n{x1} {y1} L\n{x1} {y0} L\n{x0} {y0} L\n");
    let hidden = |s: &str| -> String { s.lines().map(|l| format!("%_{l}\n")).collect() };
    let corner = |x: f64, y: f64, nx: f64, ny: f64, px: f64, py: f64| format!("[0.8 1 {x} {y} {nx} {ny} 1 {px} {py} 1] /N X#\n");
    let mesh = format!(
        "/Mesh X!\n2 /Version X#\n/Cartesian /Type X#\n[1 1] /Size X#\n/Data X#\n/DeviceGray /CS X#\n[0 0] /P X#\n{}{}{}{}/E X#\n/End X!\n",
        corner(20.0, 5.0, 20.0, 35.0, 40.0, 5.0),
        corner(20.0, 95.0, 40.0, 95.0, 20.0, 65.0),
        corner(80.0, 95.0, 80.0, 65.0, 60.0, 95.0),
        corner(80.0, 5.0, 60.0, 5.0, 80.0, 35.0),
    );
    let red = "0 1 1 0 1 0 0 Xa\n";
    let envelope = format!(
        "{}%_/ArtDictionary :\n%_131073 /Int (AIDeformOptionsKey) ,\n%_50 /Int (AIDeformFidelityKey) ,\n%_0 /Bool (AIDeformEditModeKey) ,\n%_X=\n{}%_X+\n%_ (AIDeformArtKey) ,\n%_2 /Int (AIDeformStyle) ,\n%_;\n%_\nu\n{red}{}f\nU\n(Adobe Deform Plugin) 1 0 0 XP\n",
        hidden(&format!("u\n{mesh}U\n")),
        hidden(&format!("u\n{red}{}f\nU\n", rect(20.0, 5.0, 80.0, 95.0))),
        rect(20.5, 5.0, 80.5, 95.0),
    );
    // Hairlines the page doesn't draw: about 4.5% of it differs before the envelope.
    let lines: String = [3, 6, 9, 12, 15, 85, 88, 91, 94].iter().map(|x| format!("0 0 0 1 K\n0.5 w\n{x} 0 m\n{x} 100 L\nS\n")).collect();
    let art = native(&layer("Art", true, &format!("{lines}{envelope}")));
    let page = "1 0 0 setrgbcolor 20.5 5 moveto 80.5 5 lineto 80.5 95 lineto 20.5 95 lineto closepath fill";
    let r = import(&eps(page, &art)).unwrap();
    assert_eq!(names(&r.document), ["Art"], "{:?}", r.warnings);
    let mut envelopes = 0;
    r.document.walk(|n| envelopes += usize::from(matches!(n.kind, NodeKind::Envelope { .. })));
    assert_eq!(envelopes, 0, "{:?}", r.warnings);
    assert!(r.warnings.iter().any(|w| w == crate::import::ai::ENVELOPE_DRAWN), "{:?}", r.warnings);
}

/// An art style section with style `Comic`: a white fill offset and repeated by Transform under a
/// red fill with its own blend mode, the characters at the bottom.
fn comic_style() -> String {
    let basic = |name: &str, body: &str| {
        format!("/BasicFilter :\n({name}) 0 0 /Filter ,\n1 /Visible ,\n/Dictionary : /NotRecorded ,\n{body}; /Dict ;\n /Part ,\n")
    };
    let fill = |paint: &str| basic("Fill Style Filter", &format!("/FillStyle : 0 O\n{paint}\n0 1 0 0 0 Xy\n0 1 Xd\n/Def ;\n (FillStyle) ,\n"));
    let compound = |name: &str, kids: &[String]| format!("/CompoundFilter :\n({name}) 0 0 /Filter ,\n1 /Visible ,\n{};\n /Part ,\n", kids.concat());
    let rim = compound(
        "Chain Style Filter",
        &[
            basic("Adobe Offset Path", "3 /Real (ofst) ,\n0 /Int (jntp) ,\n4 /Real (mlim) ,\n"),
            fill("0 0 0 0 1 1 1 Xa"),
            basic("Adobe Transform", "6 /Int (numCopies) ,\n1 /Real (moveH_Pts) ,\n"),
        ],
    );
    let red = compound(
        "Chain Style Filter",
        &[
            basic("Adobe Outline Type", ""),
            fill("0 1 1 0 1 0 0 Xa"),
            basic("Blend Style Filter", "/BlendStyle : 1 0.5 0 0 0 Xy\n/Def ;\n (BlendStyle) ,\n"),
        ],
    );
    let stack = compound("Stack Style Filter", &[red, rim, basic("Conduit Filter", "")]);
    format!("%AI9_BeginArtStyles\n/KnownStyle :\n(Comic) /Name ,\n/ActiveStyle :\n{}%AI9_EndArtStyles\n", compound("Chain Style Filter", &[stack]))
}

#[test]
fn type_with_a_stacked_art_style_comes_in_as_type_with_that_appearance() {
    // GUARDS: a style of more than one fill (or with effects on a fill) left the type as its drawn look,
    // outlines that can't be retyped (comic lettering made with Illustrator's Appearance panel).
    use vectorcraft_color::BlendMode;
    use vectorcraft_doc::AppearanceItem;
    let doc = text_document(&[("Bang\r", 0, (8200.0, 8180.0), (0.0, 0.0), 0.0)]);
    // The look: the style's drawing round where the type lies (its anchor is at (58.5, 61.5)).
    let drawing = "0 0 1 0 k\n54 56 m\n100 56 L\n100 80 L\n54 80 L\nf";
    let look = format!("u\n/AI11Text :\n1 /FreeUndo ,\n0 /FrameIndex ,\n0 /StoryIndex ,\n;\n{drawing}\nU\n9 () XW\n");
    let own: String = text_object(0).lines().map(|l| format!("%_{l}\n")).collect();
    let art = native_with_text(&(comic_style() + &layer("Art", true, &format!("{look}{own}1 (Comic) XW\n"))), &doc);
    let check = |d: &Document, notes: &[String]| {
        let mut texts = vec![];
        d.walk(|n| {
            if let NodeKind::Text(t) = &n.kind {
                texts.push((t.plain_text(), n.appearance.clone()));
            }
        });
        let [(text, a)] = texts.as_slice() else { panic!("{texts:?} {notes:?}") };
        assert_eq!(text, "Bang");
        // Bottom first: the white rim with its effects, then the red fill at half opacity, multiplied.
        let [AppearanceItem::Fill(rim), AppearanceItem::Fill(red)] = a.items.as_slice() else { panic!("{a:?}") };
        assert_eq!(rim.effects.iter().map(|e| e.id.as_str()).collect::<Vec<_>>(), ["path.offsetPath", "distort.transform"]);
        assert_eq!((red.blend, red.opacity), (BlendMode::Multiply, 0.5));
        assert_eq!(red.effects.iter().map(|e| e.id.as_str()).collect::<Vec<_>>(), ["path.outlineObject"]);
        assert!(!notes.iter().any(|w| w.contains("drawn look")), "{notes:?}");
    };
    let (d, notes) = crate::ai_alone(&private(&art)).unwrap();
    check(&d, &notes);
    // From an EPS whose page draws Illustrator's rendering of the style (here, its look's rectangle):
    // the layers are used all the same, the style's area not being held to look like the page.
    let page = "0 0 1 0 setcmykcolor 54 56 moveto 100 56 lineto 100 80 lineto 54 80 lineto closepath fill";
    let r = import(&eps(page, &art)).unwrap();
    assert_eq!(names(&r.document), ["Art"], "{:?}", r.warnings);
    check(&r.document, &r.warnings);
}

/// An art style section with style `Blend`: `effects` over a freeform gradient of a red point at a
/// quarter of the box's width and a fifth of its height, and a blue one at its top left corner.
fn freeform_style(effects: &[(&str, &str)]) -> String {
    let basic = |name: &str, body: &str| {
        format!("/BasicFilter :\n({name}) 0 0 /Filter ,\n1 /Visible ,\n/Dictionary : /NotRecorded ,\n{body}; /Dict ;\n /Part ,\n")
    };
    let gradient = basic(
        "Smooth Shading Style Filter",
        "0 /Bool (UseEvenOdd) ,\n/SmoothShadingStyle : (S) 2 /ColorPoints ,\n0 O\n0 1 1 0 1 0 0 Xa\n1 1 0.5 0.25 0.2\n/ColorPoint ,\n\
         1 1 0 0 0 0 1 Xa\n1 1 0 0 0\n/ColorPoint ,\n0 /ColorCurves ,\n0 /InterpolationType ,\n;\n (SmoothShadingStyle) ,\n",
    );
    let effects: String = effects.iter().map(|(name, keys)| basic(name, keys)).collect();
    format!(
        "%AI9_BeginArtStyles\n/KnownStyle :\n(Blend) /Name ,\n/ActiveStyle :\n/CompoundFilter :\n(Chain Style Filter) 0 0 /Filter ,\n1 /Visible ,\n{gradient}{effects};\n /Part ,\n%AI9_EndArtStyles\n"
    )
}

/// The gradient paints of `d`'s objects, and whether a yellow path (their drawn look) is in it.
fn gradients_and_look(d: &Document) -> (Vec<vectorcraft_color::GradientPaint>, bool) {
    use vectorcraft_color::Paint;
    let (mut paints, mut look) = (vec![], false);
    d.walk(|n| match n.appearance.fill().map(|f| &f.paint) {
        Some(Paint::Gradient(g)) => paints.push((**g).clone()),
        Some(p) => look |= p.color() == Some(vectorcraft_color::Color::cmyk(0.0, 0.0, 1.0, 0.0)),
        None => {}
    });
    (paints, look)
}

/// `path`'s object with style `Blend`, its look drawn in yellow, its dictionary holding `tags`.
fn freeform_object(path: &str, tags: &str) -> String {
    let own: String = path.lines().chain(["n"]).map(|l| format!("%_{l}\n")).collect();
    let tags = if tags.is_empty() { String::new() } else { format!("%_/ArtDictionary :\n%_{tags} ,\n%_;\n%_\n") };
    format!("u\n0 0 1 0 k\n{path}\nf\nU\n6 () XW\n{own}{tags}1 (Blend) XW\n")
}

#[test]
fn a_freeform_gradient_of_an_art_style_is_placed_on_the_objects_box() {
    // GUARDS: a style with a freeform gradient left the object as its drawn look, whose colors
    // can't be edited.
    let rect = "20 30 m\n60 30 L\n60 80 L\n20 80 L\n20 30 L";
    let diamond = "50 20 m\n80 50 L\n50 80 L\n20 50 L\n50 20 L";
    let quarter = std::f64::consts::FRAC_PI_2;
    let turned = |angle: f64| format!("({angle}) /String (BBAccumRotation)");
    // The object, its dictionary, where its red and blue points lie on the page, down from its top,
    // and the red one's spread there.
    let cases = [
        (rect, String::new(), [(30.0, 30.0), (20.0, 20.0)], 0.5),
        // Turned a quarter: the box's top left is the object's bottom left.
        (rect, turned(quarter), [(28.0, 57.5), (20.0, 70.0)], 0.5),
        // A square turned an eighth: its top left corner is the diamond's left one, and its side is
        // the page's box's by 1/√2, so the same disc is that much less of the page's box.
        (diamond, turned(quarter / 2.0), [(33.5, 48.5), (20.0, 50.0)], 0.5 * std::f32::consts::FRAC_1_SQRT_2),
    ];
    for (path, tags, [red, blue], spread) in cases {
        let art = native(&(freeform_style(&[]) + &layer("Art", true, &freeform_object(path, &tags))));
        let (d, notes) = crate::ai_alone(&private(&art)).unwrap();
        let (paints, look) = gradients_and_look(&d);
        let [paint] = paints.as_slice() else { panic!("{tags}: {paints:?} {notes:?}") };
        assert!(!look, "{tags}: the drawn look is still there");
        assert!(paint.is_placed(), "{tags}: {paint:?}");
        let points = &paint.freeform.as_ref().unwrap().points;
        assert_eq!(points.len(), 2, "{tags}");
        for (p, (x, y)) in points.iter().zip([red, blue]) {
            assert!(p.at.distance(craft_geom::Point::new(x, y)) < 1e-3, "{tags}: {p:?} isn't at ({x}, {y})");
        }
        assert_eq!(points[0].color, vectorcraft_color::Color::rgb(1.0, 0.0, 0.0));
        assert!((points[0].spread - spread).abs() < 1e-5, "{tags}: {:?}", points[0]);
    }
}

/// A symbol's art is written y down, unlike a layer's: its gradient is placed from the same corner.
#[test]
fn a_freeform_gradient_in_a_symbols_art_is_placed_from_the_top_of_the_box() {
    fn paints(n: &Node, out: &mut Vec<vectorcraft_color::GradientPaint>) {
        if let Some(vectorcraft_color::Paint::Gradient(g)) = n.appearance.fill().map(|f| &f.paint) {
            out.push((**g).clone());
        }
        for c in n.children().into_iter().flatten() {
            paints(c, out);
        }
    }
    let read = |tags: &str| {
        let object = freeform_object("20 30 m\n60 30 L\n60 80 L\n20 80 L\n20 30 L", tags);
        let instance = "/SymbolInstance :\n(Dot) /SymbolRef ,\n1 0 0 -1 50 90 /RTransformMatrix\n;\n9 () XW\n";
        let art = native(&(freeform_style(&[]) + &symbol_def("Dot", &object, 1) + &layer("Art", true, instance)));
        let (d, _) = crate::ai_alone(&private(&art)).unwrap();
        let mut read = vec![];
        paints(&d.symbols[0].art, &mut read);
        read
    };
    let upright = read("");
    let [paint] = upright.as_slice() else { panic!("{upright:?}") };
    let red = paint.freeform.as_ref().unwrap().points[0].at;
    assert!(red.distance(craft_geom::Point::new(30.0, 40.0)) < 1e-6, "{red:?}");
    // Which way a turned object is turned there isn't known: it keeps its drawn look.
    assert_eq!(read("(0.5) /String (BBAccumRotation)"), []);
}

#[test]
fn a_compound_paths_freeform_gradient_is_placed_on_the_box_of_all_its_paths() {
    let compound = "*u\n20 30 m\n30 30 L\n30 40 L\n20 40 L\n20 30 L\nf\n50 70 m\n60 70 L\n60 80 L\n50 80 L\n50 70 L\nf\n*U";
    let own: String = compound.lines().map(|l| format!("%_{l}\n")).collect();
    let object = format!("u\n0 0 1 0 k\n{compound}\nU\n6 () XW\n{own}1 (Blend) XW\n");
    let art = native(&(freeform_style(&[]) + &layer("Art", true, &object)));
    let (d, notes) = crate::ai_alone(&private(&art)).unwrap();
    let (paints, _) = gradients_and_look(&d);
    let [paint] = paints.as_slice() else { panic!("{paints:?} {notes:?}") };
    let red = paint.freeform.as_ref().unwrap().points[0].at;
    assert!(red.distance(craft_geom::Point::new(30.0, 30.0)) < 1e-6, "{red:?}");
}

#[test]
fn a_freeform_gradient_whose_place_isnt_known_keeps_the_drawn_look() {
    let rect = "20 30 m\n60 30 L\n60 80 L\n20 80 L\n20 30 L";
    let read = |effects: &[(&str, &str)], tags: &str| {
        let art = native(&(freeform_style(effects) + &layer("Art", true, &freeform_object(rect, tags))));
        let (d, _) = crate::ai_alone(&private(&art)).unwrap();
        let (paints, look) = gradients_and_look(&d);
        (paints.len(), look)
    };
    let feather = ("Adobe Fuzzy Mask", "5 /Real (Radius) ,\n"); // brand-ok: the filter's name in the files
    let offset = ("Adobe Offset Path", "3 /Real (ofst) ,\n0 /Int (jntp) ,\n4 /Real (mlim) ,\n"); // brand-ok: the filter's name in the files
    assert_eq!(read(&[feather], ""), (1, false), "an effect that keeps the outline");
    assert_eq!(read(&[offset], ""), (0, true), "an effect that draws another outline");
    assert_eq!(read(&[], "(left) /String (BBAccumRotation)"), (0, true), "a turn that isn't a number");
}

#[test]
fn type_with_a_freeform_gradient_style_stays_type_without_it() {
    // The gradient's points are fractions of the type's outlines' box, which the layers don't give.
    let body = format!("{}0 0 Xd\n6 () XW\n{}1 (Blend) XW\n", drawn_look(), on_comment_lines(&text_object(0)));
    let (found, paths, _, notes) = open_styled_type(&freeform_style(&[]), &body);
    assert!(matches!(found.as_slice(), [(t, _)] if t == "Bang"), "{found:?} {notes:?}");
    assert_eq!(paths, 1, "the style's drawing stays beside the type: {notes:?}");
}

#[test]
fn type_whose_art_style_has_a_pattern_stroke_keeps_its_whole_appearance() {
    // GUARDS: a stroke painting with a pattern swatch (`P`) made the whole style unread, and type
    // whose look is only copies of itself came in with no appearance and no note (#13175).
    use vectorcraft_color::Paint;
    use vectorcraft_doc::AppearanceItem;
    let basic = |name: &str, body: &str| {
        format!("/BasicFilter :\n({name}) 0 0 /Filter ,\n1 /Visible ,\n/Dictionary : /NotRecorded ,\n{body}; /Dict ;\n /Part ,\n")
    };
    let compound = |name: &str, kids: &[String]| format!("/CompoundFilter :\n({name}) 0 0 /Filter ,\n1 /Visible ,\n{};\n /Part ,\n", kids.concat());
    let style = |second: &str| {
        let fill = basic(
            "Fill Style Filter",
            "/FillStyle : 0 O\n0 0 0 0 1 1 1 Xa\n0 1 0 0 0 Xy\n0 J 0 j 1 w 10 M []0 d0 XR\n0 1 Xd\n/Def ;\n (FillStyle) ,\n",
        );
        let stroke = |paint: &str, w: f64| {
            basic(
                "Stroke Style Filter",
                &format!(
                    "2 /FillOrStroke ,\n/StrokeStyle : 0 R\n{paint}\n0 1 0 0 0 Xy\n0 J 0 j {w} w 4 M []0 d0 XR\n1 0 Xd\n/Def ;\n (StrokeStyle) ,\n"
                ),
            )
        };
        let stack = compound("Stack Style Filter", &[fill, stroke("0 0 0 1 0 0 0 XA", 3.0), stroke(second, 8.0), basic("Conduit Filter", "")]);
        format!("%AI9_BeginArtStyles\n/KnownStyle :\n(Rim) /Name ,\n/ActiveStyle :\n{}%AI9_EndArtStyles\n", compound("Chain Style Filter", &[stack]))
    };
    let dots = "%AI3_BeginPattern: (Dots)\n(Dots) 0 0 4 4\n%_0 0 0 1 k\n%_1 1 m\n%_3 1 L\n%_3 3 L\n%_1 3 L\n%_f\nE\n%AI3_EndPattern\n";
    let doc = text_document(&[("Bang\r", 0, (8200.0, 8180.0), (0.0, 0.0), 0.0)]);
    // The look: copies of the type, one for each fill and stroke, which the object's own type stands for.
    let copy = |s: u32| format!("/AI11Text :\n1 /FreeUndo ,\n0 /FrameIndex ,\n{s} /StoryIndex ,\n2 /TextAntialiasing ,\n;\n9 () XW\n");
    let look = format!("u\n{}{}{}U\n", copy(1), copy(2), copy(3));
    let own: String = text_object(0).lines().map(|l| format!("%_{l}\n")).collect();
    let read = |second: &str| {
        let body = format!("{look}0 0 Xd\n6 () XW\n{own}1 (Rim) XW\n");
        let art = native_with_text(&(dots.to_string() + &style(second) + &layer("Art", true, &body)), &doc);
        let (d, notes) = crate::ai_alone(&private(&art)).unwrap();
        let mut found = vec![];
        d.walk(|n| {
            if let NodeKind::Text(t) = &n.kind {
                found.push((t.plain_text(), n.appearance.items.clone()));
            }
        });
        let [(text, items)] = found.as_slice() else { panic!("{found:?} {notes:?}") };
        assert_eq!(text, "Bang");
        assert!(notes.is_empty(), "{second}: {notes:?}");
        items.clone()
    };
    let solid = read("0 0 1 0 0 0 0 XA");
    let patterned = read("(Dots) 0 0 1 1 0 0 0 0 0 [1 0 0 1 0 0] P");
    // As many fills and strokes as with a solid stroke in its place, the wide stroke in the pattern.
    assert_eq!(patterned.len(), solid.len(), "{patterned:?}");
    let strokes: Vec<_> = patterned.iter().filter_map(|i| if let AppearanceItem::Stroke(s) = i { Some(s) } else { None }).collect();
    let [narrow, wide] = strokes.as_slice() else { panic!("{patterned:?}") };
    let (narrow, wide) = if narrow.width < wide.width { (narrow, wide) } else { (wide, narrow) };
    assert!(matches!(&wide.paint, Paint::Pattern { pattern, .. } if pattern == "Dots"), "{wide:?}");
    assert!(matches!(narrow.paint, Paint::Solid { .. }), "{narrow:?}");
}

/// Art styles with one named Rim: a fill, a stroke and, unless it is empty, `effect`.
fn rim_style(effect: &str) -> String {
    let basic = |name: &str, body: &str| {
        format!("/BasicFilter :\n({name}) 0 0 /Filter ,\n1 /Visible ,\n/Dictionary : /NotRecorded ,\n{body}; /Dict ;\n /Part ,\n")
    };
    let compound = |name: &str, kids: &[String]| format!("/CompoundFilter :\n({name}) 0 0 /Filter ,\n1 /Visible ,\n{};\n /Part ,\n", kids.concat());
    let fill =
        basic("Fill Style Filter", "/FillStyle : 0 O\n0 0 0 0 1 1 1 Xa\n0 1 0 0 0 Xy\n0 J 0 j 1 w 10 M []0 d0 XR\n0 1 Xd\n/Def ;\n (FillStyle) ,\n");
    let stroke = basic(
        "Stroke Style Filter",
        "2 /FillOrStroke ,\n/StrokeStyle : 0 R\n0 0 0 1 0 0 0 XA\n0 1 0 0 0 Xy\n0 J 0 j 3 w 4 M []0 d0 XR\n1 0 Xd\n/Def ;\n (StrokeStyle) ,\n",
    );
    let stack = compound("Stack Style Filter", &[fill, stroke, basic("Conduit Filter", "")]);
    let chain: Vec<String> = [stack].into_iter().chain((!effect.is_empty()).then(|| basic(effect, ""))).collect();
    format!("%AI9_BeginArtStyles\n/KnownStyle :\n(Rim) /Name ,\n/ActiveStyle :\n{}%AI9_EndArtStyles\n", compound("Chain Style Filter", &chain))
}

/// A copy of type that a look draws, of story `s` of the looks' own text document.
fn look_copy(s: u32) -> String {
    format!("/AI11Text :\n1 /FreeUndo ,\n0 /FrameIndex ,\n{s} /StoryIndex ,\n2 /TextAntialiasing ,\n;\n9 () XW\n")
}

/// A look of two copies of its type, one for the fill and one for the stroke.
fn copies_look() -> String {
    format!("u\n{}{}U\n", look_copy(1), look_copy(2))
}

/// A look of one copy of its type beside a rectangle that the style draws.
fn drawn_look() -> String {
    format!("u\n{}0 0 1 0 k\n54 56 m\n100 56 L\n100 80 L\n54 80 L\nf\nU\n", look_copy(1))
}

/// The text document of the stories Bang (0) and Side (1).
fn bang_and_side() -> String {
    text_document(&[("Bang\r", 0, (8200.0, 8180.0), (0.0, 0.0), 0.0), ("Side\r", 0, (8200.0, 8210.0), (0.0, 0.0), 0.0)])
}

/// A layer of `body` read with `styles` and the stories of [`bang_and_side`]: each text object's
/// words and number of appearance items, the number of paths, whether type is noted as having lost
/// its appearance, and the notes.
fn open_styled_type(styles: &str, body: &str) -> (Vec<(String, usize)>, usize, bool, Vec<String>) {
    open_styled_type_in(&bang_and_side(), styles, body)
}

/// [`open_styled_type`] with the text document `doc`.
fn open_styled_type_in(doc: &str, styles: &str, body: &str) -> (Vec<(String, usize)>, usize, bool, Vec<String>) {
    let art = native_with_text(&(styles.to_string() + &layer("Art", true, body)), doc);
    let (d, notes) = crate::ai_alone(&private(&art)).unwrap();
    let (mut found, mut paths) = (vec![], 0);
    d.walk(|n| match &n.kind {
        NodeKind::Text(t) => found.push((t.plain_text(), n.appearance.items.len())),
        NodeKind::Path { .. } => paths += 1,
        _ => {}
    });
    let noted = notes.iter().any(|w| w == crate::import::ai::TYPE_STYLE_UNREAD);
    (found, paths, noted, notes)
}

/// [`open_styled_type`] of Bang in the style Rim with `effect`, after its `look`.
fn open_rim_type(effect: &str, look: &str) -> (Vec<(String, usize)>, usize, bool, Vec<String>) {
    open_styled_type(&rim_style(effect), &format!("{look}0 0 Xd\n6 () XW\n{}1 (Rim) XW\n", on_comment_lines(&text_object(0))))
}

#[test]
fn type_whose_art_style_is_not_read_comes_in_with_a_note() {
    // GUARDS: type whose look is only copies of itself lost that look when its art style wasn't
    // read (here for an effect the reader doesn't know), and came in plain with no note (#13218).
    // A look of one copy (the characters) beside the style's drawing keeps that drawing: no note.
    let (read, copy, copies, drawn) = (open_rim_type, look_copy, copies_look(), drawn_look());
    // The style read: the type has its fill and stroke, and nothing is noted.
    let (found, _, noted, notes) = read("", &copies);
    assert!(matches!(found.as_slice(), [(t, n)] if t == "Bang" && *n > 0), "{found:?}");
    assert!(!noted, "{notes:?}");
    // The style unread: the type still comes in, with fewer items, and the note says what went.
    let (unread, _, noted, notes) = read("Made Up Effect", &copies);
    assert!(matches!(unread.as_slice(), [(t, n)] if t == "Bang" && *n < found[0].1), "{unread:?}");
    assert!(noted, "{notes:?}");
    // One copy that is the whole look, alone or in a group of its own within it: noted too.
    for look in [format!("u\n{}U\n", copy(1)), format!("u\nu\n{}U\nU\n", copy(1))] {
        let (found, _, noted, notes) = read("Made Up Effect", &look);
        assert!(matches!(found.as_slice(), [(t, _)] if t == "Bang"), "{look} {found:?}");
        assert!(noted, "{look} {notes:?}");
    }
    // The same nested copy beside the style's drawing is the characters: not noted.
    let beside = format!("u\nu\n{}U\n0 0 1 0 k\n54 56 m\n100 56 L\n100 80 L\n54 80 L\nf\nU\n", copy(1));
    let (_, paths, noted, notes) = read("Made Up Effect", &beside);
    assert!(paths > 0 && !noted, "{paths} {notes:?}");
    // The style unread, its drawing beside the characters' copy: the drawing stays, nothing to note.
    let (kept, paths, noted, notes) = read("Made Up Effect", &drawn);
    assert!(matches!(kept.as_slice(), [(t, _)] if t == "Bang") && paths > 0, "{kept:?} {paths}");
    assert!(!noted, "{notes:?}");
}

#[test]
fn type_that_lost_its_look_is_noted_unless_other_type_beside_the_copy_comes_in() {
    // GUARDS: other type in the look kept the note away even when it was hidden or had no story.
    // One copy beside other type (a text object of its own, not a copy) is the characters: not noted.
    // Other type that doesn't show (it comes in hidden), or whose story the text document doesn't
    // have, draws nothing beside the copy: noted.
    for (other, texts, expected) in [
        (text_object(1), &["Bang", "Side"][..], false),
        (format!("1 Xw\n{}0 Xw\n", text_object(1)), &["Bang", "Side"], true),
        (text_object(5), &["Bang"], true),
    ] {
        let (found, _, noted, notes) = open_rim_type("Made Up Effect", &format!("u\n{}{other}U\n", look_copy(1)));
        let mut came_in: Vec<_> = found.iter().map(|(t, _)| t.as_str()).collect();
        came_in.sort_unstable();
        assert_eq!(came_in, texts, "{other} {notes:?}");
        assert_eq!(noted, expected, "{other} {notes:?}");
    }
    // Warped type beside the copy that comes in as its drawn look still draws there: not noted.
    let styles =
        rim_style("Made Up Effect").replace("%AI9_EndArtStyles\n", "") + &warped_style(40.0, WarpOn::Object).replace("%AI9_BeginArtStyles\n", "");
    let drawing = "0 1 1 0 1 0 0 Xa\n54 56 m\n100 56 L\n100 80 L\n54 80 L\nf";
    let other = format!("u\n{drawing}\nU\n9 () XW\n{}1 (Warped) XW\n", on_comment_lines(&text_object(1)));
    let body = format!("u\n{}{other}U\n0 0 Xd\n6 () XW\n{}1 (Rim) XW\n", look_copy(1), on_comment_lines(&text_object(0)));
    let (found, paths, noted, notes) = open_styled_type(&styles, &body);
    assert!(matches!(found.as_slice(), [(t, _)] if t == "Bang") && paths > 0, "{found:?} {paths} {notes:?}");
    assert!(!noted, "{notes:?}");
}

#[test]
fn type_in_a_styled_groups_contents_is_noted_when_the_contents_come_in() {
    // GUARDS: type that lost its look got no note when it was on `%_` lines with the contents of a
    // group whose own style (`outer`) is read, as those contents then come in.
    let styles = pathfinder_add_style().replace("%AI9_EndArtStyles\n", "") + &rim_style("Made Up Effect").replace("%AI9_BeginArtStyles\n", "");
    let nested = |outer: &str, look: &str| {
        let contents = format!("0 Ae\nu\n{look}0 0 Xd\n6 () XW\n{}1 (Rim) XW\n{}\nU\n", text_object(0), square(10, 10));
        open_styled_type(&styles, &format!("u\n{}\nU\n9 () XW\n{}1 ({outer}) XW\n", square(10, 10), on_comment_lines(&contents)))
    };
    let (copies, drawn) = (copies_look(), drawn_look());
    // The group's style read, its contents come in: the type without its own style is noted.
    let (found, _, noted, notes) = nested("Add", &copies);
    assert!(matches!(found.as_slice(), [(t, _)] if t == "Bang"), "{found:?} {notes:?}");
    assert!(noted, "{notes:?}");
    // The style's drawing beside the copy stays with the type: not noted.
    let (found, paths, noted, notes) = nested("Add", &drawn);
    assert!(matches!(found.as_slice(), [(t, _)] if t == "Bang") && paths > 1, "{found:?} {paths} {notes:?}");
    assert!(!noted, "{notes:?}");
    // The group's style unread, its look stands for it and the type goes with its contents: not noted.
    let (found, _, noted, notes) = nested("Rim", &copies);
    assert!(found.is_empty() && !noted, "{found:?} {notes:?}");
}

/// [`open_styled_type`] of a file whose symbol Tag has the art `body`, for the type and paths of
/// Tag's art, or `None` when the symbol was left out.
#[allow(clippy::type_complexity)]
fn open_symbol_type(styles: &str, body: &str) -> (Option<(Vec<(String, usize)>, usize)>, bool, Vec<String>) {
    open_symbol_type_in(&bang_and_side(), styles, body)
}

/// The art of the symbol Tag, read from `body` with `styles` and the text document `doc`, or `None`
/// when the symbol was left out, and the notes.
fn tag_art(doc: &str, styles: &str, body: &str) -> (Option<Arc<Node>>, Vec<String>) {
    let defs = format!("%AI5_Begin_NonPrinting\n{}%AI5_End_NonPrinting--\n", symbol_def("Tag", body, 5));
    let art = native_with_text(&format!("{styles}{defs}{}", layer("Art", true, &square(10, 10))), doc);
    let (d, notes) = crate::ai_alone(&private(&art)).unwrap();
    (d.symbols.iter().find(|s| s.name == "Tag").map(|s| s.art.clone()), notes)
}

/// [`open_symbol_type`] with the text document `doc`.
#[allow(clippy::type_complexity)]
fn open_symbol_type_in(doc: &str, styles: &str, body: &str) -> (Option<(Vec<(String, usize)>, usize)>, bool, Vec<String>) {
    let (art, notes) = tag_art(doc, styles, body);
    let tag = art.map(|art| {
        let (mut found, mut paths) = (vec![], 0);
        art.walk(&mut |n| match &n.kind {
            NodeKind::Text(t) => found.push((t.plain_text(), n.appearance.items.len())),
            NodeKind::Path { .. } => paths += 1,
            _ => {}
        });
        (found, paths)
    });
    let noted = notes.iter().any(|w| w == crate::import::ai::TYPE_STYLE_UNREAD);
    (tag, noted, notes)
}

#[test]
fn a_symbol_whose_styled_type_has_copies_in_its_look_is_kept() {
    // GUARDS: a copy of the type in its look left the whole symbol out, also when the copy was then
    // taken out of the look or went with it, and also when the art style was read.
    let body =
        |look: &str| format!("{}{look}0 0 Xd\n6 () XW\n{}1 (Rim) XW\n", symbol_square(-2.0, -2.0, 2.0, 2.0), on_comment_lines(&text_object(0)));
    let read = |effect: &str, look: &str| open_symbol_type(&rim_style(effect), &body(look));
    // The style read: the type has its fill and stroke, and nothing is noted.
    let (tag, noted, notes) = read("", &copies_look());
    let (styled, _) = tag.unwrap_or_else(|| panic!("the symbol was left out: {notes:?}"));
    assert!(matches!(styled.as_slice(), [(t, n)] if t == "Bang" && *n > 0), "{styled:?} {notes:?}");
    assert!(!noted, "{notes:?}");
    // The style unread: the type comes in without it, and the note says so. Saving over the file
    // would lose the style, as the note says.
    let (tag, noted, notes) = read("Made Up Effect", &copies_look());
    let (plain, _) = tag.unwrap_or_else(|| panic!("the symbol was left out: {notes:?}"));
    assert!(matches!(plain.as_slice(), [(t, n)] if t == "Bang" && *n < styled[0].1), "{plain:?} {notes:?}");
    assert!(noted && crate::is_loss(crate::import::ai::TYPE_STYLE_UNREAD), "{notes:?}");
    // Its characters keep their own fill, which isn't one of the object's items.
    let (art, _) = tag_art(&bang_and_side(), &rim_style("Made Up Effect"), &body(&copies_look()));
    let mut painted = vec![];
    art.unwrap().walk(&mut |n| {
        if let NodeKind::Text(t) = &n.kind {
            painted.extend(t.runs.iter().filter(|r| !r.text.is_empty()).map(|r| !r.style.fill.is_none()));
        }
    });
    assert!(!painted.is_empty() && painted.iter().all(|p| *p), "{painted:?}");
    let drawn = drawn_look();
    // If the rectangle is fully transparent, the type's lost style is noted.
    let transparent = drawn.replace("0 0 1 0 k\n", "0 0 0 0 0 Xy\n0 0 1 0 k\n") + "0 1 0 0 0 Xy\n";
    let (tag, noted, notes) = read("Made Up Effect", &transparent);
    let (kept, paths) = tag.unwrap_or_else(|| panic!("the symbol was left out: {notes:?}"));
    assert!(matches!(kept.as_slice(), [(t, _)] if t == "Bang") && paths == 2, "{kept:?} {paths} {notes:?}");
    assert!(noted, "{notes:?}");
    // The style unread, its drawing beside the characters' copy, also as a compound path that the copy
    // is in: the drawing stays with the square, and there is nothing to note.
    let compound = drawn.replacen("u\n", "u\n*u\n", 1).replacen("f\nU\n", "f\n*U\nU\n", 1);
    for look in [drawn, compound] {
        let (tag, noted, notes) = read("Made Up Effect", &look);
        let (kept, paths) = tag.unwrap_or_else(|| panic!("{look}: the symbol was left out: {notes:?}"));
        assert!(matches!(kept.as_slice(), [(t, _)] if t == "Bang") && paths == 2, "{look} {kept:?} {paths} {notes:?}");
        assert!(!noted, "{look} {notes:?}");
    }
}

#[test]
fn a_painted_text_frame_in_a_symbol_keeps_its_paint() {
    // GUARDS: a symbol came in with the type of a text object whose frame is painted, but without the
    // frame's paint and with no note, alone and beside styled type whose look has copies of it.
    let styled = format!("{}0 0 Xd\n6 () XW\n{}1 (Rim) XW\n", copies_look(), on_comment_lines(&text_object(0)));
    // Only type that the file lays out in lines gets a taller frame.
    let doc = laid_out_in_a_line(&symbol_text_document(false), 1, (10.0, 27.0), "Area type".len() + 1);
    // The second frame is too short for its type, which gets a taller one: the paint is on a path beside it.
    for (at, paths) in [([10.0, 20.0, 50.0, 40.0], 0), ([10.0, 20.0, 50.0, 23.0], 1)] {
        for (beside, texts) in [("", 1), (styled.as_str(), 2)] {
            let body = framed_object(1, 0, at, RED_FILL, "f") + beside;
            let (art, notes) = tag_art(&doc, &rim_style(""), &body);
            let art = art.unwrap_or_else(|| panic!("{at:?}: the symbol was left out: {notes:?}"));
            let (mut words, mut frames, mut paths_found) = (vec![], vec![], 0);
            art.walk(&mut |n| match &n.kind {
                NodeKind::Text(t) => {
                    words.push(t.plain_text());
                    frames.extend(n.type_path_shape());
                }
                NodeKind::Path { .. } => {
                    paths_found += 1;
                    frames.push(n.clone());
                }
                _ => {}
            });
            assert_eq!((words.len(), paths_found), (texts, paths), "{at:?}: {words:?} {notes:?}");
            let [frame] = frames.as_slice() else { panic!("{at:?}: one painted frame: {frames:?} {notes:?}") };
            // The symbol's space has y down, as the file writes its art.
            let bounds = frame.geometric_bounds().unwrap();
            let off = [bounds.x0, bounds.y0, bounds.x1, bounds.y1].iter().zip(at).map(|(a, b)| (a - b).abs()).fold(0.0, f64::max);
            assert!(off < 0.01, "{at:?}: {bounds:?}");
            assert_eq!(frame.appearance.fill_paint().color(), Some(vectorcraft_color::Color::rgb(1.0, 0.0, 0.0)), "{at:?}");
        }
    }
}

#[test]
fn type_in_a_symbol_that_lost_its_look_is_not_noted_beside_other_type_that_comes_in() {
    // GUARDS: which type is beside the copy is known by the ids of the symbol's art in the
    // document, not by those it was read with. Hidden or fully transparent type draws nothing beside it.
    let texts = ["Bang", "Side"];
    for (other, expected) in [
        (text_object(1), false),
        (format!("1 Xw\n{}0 Xw\n", text_object(1)), true),
        (format!("0 0 0 0 0 Xy\n{}", text_object(1)), true),
        (format!("0 0.5 0 0 0 Xy\n{}", text_object(1)), false),
    ] {
        let body = format!("u\n{}{other}U\n0 1 0 0 0 Xy\n0 0 Xd\n6 () XW\n{}1 (Rim) XW\n", look_copy(1), on_comment_lines(&text_object(0)));
        let (tag, noted, notes) = open_symbol_type(&rim_style("Made Up Effect"), &body);
        let (found, _) = tag.unwrap_or_else(|| panic!("{other}: the symbol was left out: {notes:?}"));
        let mut came_in: Vec<_> = found.iter().map(|(t, _)| t.as_str()).collect();
        came_in.sort_unstable();
        assert_eq!(came_in, texts, "{other} {notes:?}");
        assert_eq!(noted, expected, "{other} {notes:?}");
    }
}

/// The styles of [`rim_style`] with an effect that isn't read, and a style named Clear: a red fill
/// at `opacity`.
fn rim_and_clear_styles(opacity: f64) -> String {
    let basic = |name: &str, body: &str| {
        format!("/BasicFilter :\n({name}) 0 0 /Filter ,\n1 /Visible ,\n/Dictionary : /NotRecorded ,\n{body}; /Dict ;\n /Part ,\n")
    };
    let compound = |name: &str, kids: &[String]| format!("/CompoundFilter :\n({name}) 0 0 /Filter ,\n1 /Visible ,\n{};\n /Part ,\n", kids.concat());
    let fill = basic("Fill Style Filter", "/FillStyle : 0 O\n0 1 1 0 1 0 0 Xa\n0 1 0 0 0 Xy\n0 1 Xd\n/Def ;\n (FillStyle) ,\n");
    let blend = basic("Blend Style Filter", &format!("/BlendStyle : 0 {opacity} 0 0 0 Xy\n/Def ;\n (BlendStyle) ,\n"));
    let stack = compound("Stack Style Filter", &[compound("Chain Style Filter", &[fill, blend]), basic("Conduit Filter", "")]);
    let clear = format!("/KnownStyle :\n(Clear) /Name ,\n/ActiveStyle :\n{}%AI9_EndArtStyles\n", compound("Chain Style Filter", &[stack]));
    rim_style("Made Up Effect").replace("%AI9_EndArtStyles\n", &clear)
}

#[test]
fn type_that_lost_its_look_is_noted_beside_type_whose_paints_are_all_transparent() {
    // GUARDS: type beside the copy kept the note away when its style's fill was fully transparent
    // and its characters had no paint. Characters with a paint of their own draw all the same.
    let painted = bang_and_side();
    let side = painted.rfind("/53 <<").unwrap();
    let unpainted = format!("{}/56 false {}", &painted[..side], &painted[side..]);
    let drawing = "0 1 1 0 1 0 0 Xa\n54 26 m\n100 26 L\n100 50 L\n54 50 L\nf";
    let styled = format!("u\n{drawing}\nU\n9 () XW\n{}1 (Clear) XW\n", on_comment_lines(&text_object(1)));
    let plain = text_object(1);
    for (what, doc, opacity, other, items, expected) in [
        ("no paint shows", &unpainted, 0.0, &styled, 1, true),
        ("the fill shows", &unpainted, 0.5, &styled, 1, false),
        ("the characters show", &painted, 0.0, &styled, 1, false),
        ("no style and no paint", &unpainted, 0.0, &plain, 0, false),
    ] {
        let styles = rim_and_clear_styles(opacity);
        let body = format!("u\n{}{other}U\n0 0 Xd\n6 () XW\n{}1 (Rim) XW\n", look_copy(1), on_comment_lines(&text_object(0)));
        let (on_layer, _, layer_noted, layer_notes) = open_styled_type_in(doc, &styles, &body);
        let (tag, symbol_noted, symbol_notes) = open_symbol_type_in(doc, &styles, &body);
        let (in_symbol, _) = tag.unwrap_or_else(|| panic!("{what}: the symbol was left out: {symbol_notes:?}"));
        for (place, mut found, noted, notes) in [("layer", on_layer, layer_noted, layer_notes), ("symbol", in_symbol, symbol_noted, symbol_notes)] {
            found.sort_unstable();
            assert!(
                matches!(found.as_slice(), [(a, _), (b, n)] if a == "Bang" && b == "Side" && *n >= items),
                "{what}, {place}: {found:?} {notes:?}"
            );
            assert_eq!(noted, expected, "{what}, {place}: {notes:?}");
        }
    }
}

#[test]
fn type_that_lost_its_look_is_noted_beside_art_whose_fill_is_transparent() {
    // GUARDS: a path beside the copy kept the note away when its style's fill was fully transparent.
    let outline = "54 56 m\n100 56 L\n100 80 L\n54 80 L\nf\n";
    let path = format!("u\n0 1 1 0 1 0 0 Xa\n{outline}U\n9 () XW\n{}1 (Clear) XW\n", on_comment_lines(outline));
    for (opacity, expected) in [(0.0, true), (0.5, false)] {
        let body = format!("u\n{}{path}U\n0 0 Xd\n6 () XW\n{}1 (Rim) XW\n", look_copy(1), on_comment_lines(&text_object(0)));
        let (found, paths, noted, notes) = open_styled_type(&rim_and_clear_styles(opacity), &body);
        assert!(matches!(found.as_slice(), [(t, _)] if t == "Bang") && paths == 1, "{opacity}: {found:?} {paths} {notes:?}");
        assert_eq!(noted, expected, "{opacity}: {notes:?}");
    }
}

#[test]
fn a_symbol_with_a_groups_look_of_type_is_kept_only_when_the_contents_take_its_place() {
    // GUARDS: a group's look that draws type stays when the group's style isn't read, and the text
    // document doesn't have that type: keeping such a symbol would leave the whole file's layers unread.
    let group = |style: &str, copy: &str| {
        let contents = format!("0 Ae\nu\n{}{}\nU\n", text_object(0), square(10, 10));
        let body = format!("u\n{copy}{}\nU\n9 () XW\n{}1 ({style}) XW\n", square(10, 10), on_comment_lines(&contents));
        open_symbol_type(&pathfinder_add_style(), &body)
    };
    // The copy among the look's objects, and in a compound path with no path of its own.
    for copy in [look_copy(1), format!("*u\n{}*U\n", look_copy(1))] {
        // The group's style read: its contents come in, in place of the look and its copy.
        let (tag, noted, notes) = group("Add", &copy);
        let (found, paths) = tag.unwrap_or_else(|| panic!("{copy}: the symbol was left out: {notes:?}"));
        assert!(matches!(found.as_slice(), [(t, _)] if t == "Bang") && paths == 1, "{copy} {found:?} {paths} {notes:?}");
        assert!(!noted, "{copy} {notes:?}");
        // The group's style unread: the look stands for it, with type whose story isn't known.
        let (tag, noted, notes) = group("Unknown", &copy);
        assert!(tag.is_none() && !noted, "{copy} {tag:?} {notes:?}");
    }
}

/// Where [`warped_style`] puts its Warp.
#[derive(Clone, Copy)]
pub(super) enum WarpOn {
    Object,
    Fill,
    Stroke,
}

/// An art style section with style `Warped`: a red fill with Effect › Warp › Arc at `bend` percent on
/// `on`.
pub(super) fn warped_style(bend: f64, on: WarpOn) -> String {
    let basic = |name: &str, body: &str| {
        format!("/BasicFilter :\n({name}) 0 0 /Filter ,\n1 /Visible ,\n/Dictionary : /NotRecorded ,\n{body}; /Dict ;\n /Part ,\n")
    };
    let compound = |name: &str, kids: &[String]| format!("/CompoundFilter :\n({name}) 0 0 /Filter ,\n1 /Visible ,\n{};\n /Part ,\n", kids.concat());
    let fill = basic("Fill Style Filter", "/FillStyle : 0 O\n0 1 1 0 1 0 0 Xa\n0 1 0 0 0 Xy\n0 1 Xd\n/Def ;\n (FillStyle) ,\n");
    let warp = basic(
        "Adobe Deform",
        &format!(
            "1 /Int (DeformStyle) ,\n{} /Real (DeformValue) ,\n0 /Real (DeformHoriz) ,\n0 /Real (DeformVert) ,\n0 /Bool (Rotate) ,\n",
            bend / 100.0
        ),
    );
    let stroke = || {
        basic("Stroke Style Filter", "/StrokeStyle : 0 1 0 0 0 Xy\n0 J 0 j 2 w 10 M []0 d0 XR\n0 0 0 1 0 0 0 XA\n1 0 Xd\n/Def ;\n (StrokeStyle) ,\n")
    };
    let conduit = || basic("Conduit Filter", "");
    let chain = match on {
        WarpOn::Object => compound("Chain Style Filter", &[fill, warp]),
        WarpOn::Fill => {
            compound("Chain Style Filter", &[compound("Stack Style Filter", &[compound("Chain Style Filter", &[warp, fill]), conduit()])])
        }
        WarpOn::Stroke => {
            compound("Chain Style Filter", &[compound("Stack Style Filter", &[compound("Chain Style Filter", &[warp, stroke()]), fill, conduit()])])
        }
    };
    format!("%AI9_BeginArtStyles\n/KnownStyle :\n(Warped) /Name ,\n/ActiveStyle :\n{chain}%AI9_EndArtStyles\n")
}

/// `outline`, a path in the document's coordinates, as filled paths in a 100 × 100 file's art space,
/// in the red of [`warped_style`].
pub(super) fn drawn_as_operators(outline: &kurbo::BezPath) -> String {
    use kurbo::PathEl;
    let mut out = String::from("0 1 1 0 1 0 0 Xa\n");
    let y = |v: f64| 100.0 - v;
    let mut last = kurbo::Point::ZERO;
    for el in outline.elements() {
        match *el {
            PathEl::MoveTo(p) => out += &format!("{} {} m\n", p.x, y(p.y)),
            PathEl::LineTo(p) => out += &format!("{} {} L\n", p.x, y(p.y)),
            PathEl::QuadTo(c, p) => {
                let (a, b) = (last + (c - last) * (2.0 / 3.0), p + (c - p) * (2.0 / 3.0));
                out += &format!("{} {} {} {} {} {} C\n", a.x, y(a.y), b.x, y(b.y), p.x, y(p.y));
            }
            PathEl::CurveTo(a, b, p) => out += &format!("{} {} {} {} {} {} C\n", a.x, y(a.y), b.x, y(b.y), p.x, y(p.y)),
            PathEl::ClosePath => out += "f\n",
        }
        last = match *el {
            PathEl::MoveTo(p) | PathEl::LineTo(p) | PathEl::QuadTo(_, p) | PathEl::CurveTo(_, _, p) => p,
            PathEl::ClosePath => last,
        };
    }
    out
}

/// What `n` holds as art, its paths joined, in the document's coordinates.
fn outlines_of(n: &Node) -> kurbo::BezPath {
    let mut out = kurbo::BezPath::new();
    if let NodeKind::Path { path, .. } = &n.kind {
        out.extend(path.to_bezpath());
    }
    for c in n.children().into_iter().flatten() {
        out.extend(outlines_of(c));
    }
    out
}

/// The editing copy of `objects` text objects of `text` under style `style`, each with the look
/// `drawing`.
fn warped_file(style: &str, text: &str, objects: u32, drawing: &str) -> String {
    let stories: Vec<_> = (0..objects).map(|_| (text, 0u8, (8200.0, 8180.0), (0.0, 0.0), 0.0)).collect();
    let doc = text_document(&stories);
    let art: String = (0..objects)
        .map(|n| {
            let look = format!("u\n{drawing}\nU\n9 () XW\n");
            let own: String = text_object(n).lines().map(|l| format!("%_{l}\n")).collect();
            format!("{look}{own}1 (Warped) XW\n")
        })
        .collect();
    native_with_text(&(style.to_string() + &layer("Art", true, &art)), &doc)
}

/// The type of `doc`, and whether it has a warp.
fn warped_texts(doc: &Document) -> Vec<(String, bool)> {
    let mut out = vec![];
    doc.walk(|n| {
        if let NodeKind::Text(t) = &n.kind {
            out.push((
                t.plain_text(),
                n.appearance.effects.iter().chain(n.appearance.items.iter().flat_map(|i| i.effects())).any(|e| e.id.starts_with("warp.")),
            ));
        }
    });
    out
}

#[test]
fn warped_type_that_draws_as_its_look_stays_live_type() {
    let art = warped_file(&warped_style(40.0, WarpOn::Object), "TILT\r", 1, &plain_warped_look());
    let (d, notes) = crate::ai_alone(&private(&art)).unwrap();
    assert_eq!(warped_texts(&d), [("TILT".to_string(), true)], "{notes:?}");
    assert!(!notes.iter().any(|w| w.starts_with(crate::import::ai::WARPED_TYPE_DRAWN)), "{notes:?}");
}

/// Warped type with an opacity mask, which the file writes on the type and not on its look, stays
/// live type with its mask when it draws as the look without the mask.
#[test]
fn warped_type_with_an_opacity_mask_stays_live_type() {
    let mask = "%_/ArtDictionary :\n%_/Mask :\n%_X=\n%_1 g\n%_20 20 m\n%_20 60 L\n%_40 60 L\n%_40 20 L\n%_f\n%_X+\n%_(Art) ,\n%_1 /Bool (Clipping) ,\n%_1 /Bool (Linked) ,\n%_; (AI9_Mask) ,\n%_;\n";
    let art = warped_file(&warped_style(40.0, WarpOn::Object), "TILT\r", 1, &plain_warped_look());
    assert_eq!(art.matches("\n1 (Warped) XW\n").count(), 1);
    let art = art.replace("\n1 (Warped) XW\n", &format!("\n{mask}1 (Warped) XW\n"));
    let (d, notes) = crate::ai_alone(&private(&art)).unwrap();
    assert_eq!(warped_texts(&d), [("TILT".to_string(), true)], "{notes:?}");
    let mut masked = 0;
    d.walk(|n| masked += usize::from(matches!(n.kind, NodeKind::Text(_)) && n.extras().mask.is_some()));
    assert_eq!(masked, 1, "{notes:?}");
}

/// What the live Arc at 40% draws of the type `TILT` that [`warped_file`] places, as look operators.
fn plain_warped_look() -> String {
    let mut text = plain_tilt();
    text.appearance = warped_appearance().into();
    drawn_as_operators(&outlines_of(&vectorcraft_effects::expand_outlined(None, &text, None).unwrap()))
}

/// The type `TILT` that [`warped_file`] and [`dashed_type_file`] place, with no style.
fn plain_tilt() -> Node {
    let doc = text_document(&[("TILT\r", 0, (8200.0, 8180.0), (0.0, 0.0), 0.0)]);
    let plain = layer("Art", true, &text_object(0));
    let (d, notes) = crate::ai_alone(&private(&native_with_text(&plain, &doc))).unwrap();
    let mut text = None;
    d.walk(|n| {
        if matches!(n.kind, NodeKind::Text(_)) {
            text = Some(n.clone());
        }
    });
    text.unwrap_or_else(|| panic!("no type: {notes:?}"))
}

/// The appearance that [`warped_style`] at 40% on the object reads as.
fn warped_appearance() -> vectorcraft_doc::Appearance {
    let art = warped_file(&warped_style(40.0, WarpOn::Object), "TILT\r", 1, "");
    let (d, notes) = crate::ai_alone(&private(&art)).unwrap();
    let mut out = None;
    d.walk(|n| {
        if matches!(n.kind, NodeKind::Text(_)) {
            out = Some((*n.appearance).clone());
        }
    });
    out.unwrap_or_else(|| panic!("no type: {notes:?}"))
}

#[test]
fn warped_type_that_draws_apart_from_its_look_comes_in_as_the_look() {
    // GUARDS: a warp on type opened live with no check, so a live warp that draws another shape from
    // the file's moved and resized the type.
    let drawing = "0 1 1 0 1 0 0 Xa\n54 56 m\n100 56 L\n100 80 L\n54 80 L\nf";
    for on in [WarpOn::Object, WarpOn::Fill, WarpOn::Stroke] {
        let art = warped_file(&warped_style(40.0, on), "TILT\r", 2, drawing);
        let (d, notes) = crate::ai_alone(&private(&art)).unwrap();
        assert_eq!(warped_texts(&d), [], "{notes:?}");
        let looks = d.layers[0].children().unwrap();
        assert_eq!(looks.len(), 2, "{looks:#?}");
        assert!(looks.iter().all(|l| matches!(l.kind, NodeKind::Group { .. }) && l.visual_bounds().is_some()), "{looks:#?}");
        // One note, with how many, that counts as a loss.
        let noted: Vec<&String> = notes.iter().filter(|w| w.starts_with(crate::import::ai::WARPED_TYPE_DRAWN)).collect();
        assert_eq!(noted, ["warped text objects that came in as drawn art, not as editable type: 2"], "{notes:?}");
        assert!(crate::is_loss(noted[0]));
    }
}

/// A look that doesn't draw as the live warp of [`plain_warped_look`].
const APART_LOOK: &str = "0 1 1 0 1 0 0 Xa\n54 56 m\n100 56 L\n100 80 L\n54 80 L\nf\n";

/// A text object of story `story` under style `Warped` with the look `drawing`, as mask art has it:
/// with an opacity mask of the art `mask` where that isn't empty.
fn warped_in_mask(story: u32, drawing: &str, mask: &str) -> String {
    let mask = match mask {
        "" => String::new(),
        art => format!("/ArtDictionary :\n/Mask :\nX=\n{art}X+\n(Art) ,\n1 /Bool (Clipping) ,\n; (AI9_Mask) ,\n;\n"),
    };
    format!("u\n{drawing}U\n9 () XW\n{}{mask}1 (Warped) XW\n", text_object(story))
}

/// The document of a file with two stories `TILT` and a layer of `art`, the art of each opacity mask in
/// it, and the notes on warped type.
fn warped_masks(art: &str) -> (Vec<Arc<Node>>, Vec<String>) {
    let doc = text_document(&[("TILT\r", 0, (8200.0, 8180.0), (0.0, 0.0), 0.0); 2]);
    let file = native_with_text(&(warped_style(40.0, WarpOn::Object) + &layer("Art", true, art)), &doc);
    let (d, mut notes) = crate::ai_alone(&private(&file)).unwrap();
    let mut masks = vec![];
    for l in &d.layers {
        vectorcraft_doc::swatches::walk_with_masks(l, &mut |n| masks.extend(n.extras().mask.as_deref().map(|m| m.art.clone())));
    }
    notes.retain(|n| n.starts_with(crate::import::ai::WARPED_TYPE_DRAWN));
    (masks, notes)
}

/// The note that `n` warped text objects came in as their looks.
fn looks_noted(n: usize) -> Vec<String> {
    if n == 0 { vec![] } else { vec![format!("{}: {n}", crate::import::ai::WARPED_TYPE_DRAWN)] }
}

/// Warped type in the opacity mask of an object or a group stays live where its warp draws as its
/// look, and comes in as the look, with the note, where it doesn't.
#[test]
fn warped_type_in_an_opacity_mask_is_compared_with_its_look() {
    let alike = plain_warped_look();
    for (drawing, live) in [(alike.as_str(), true), (APART_LOOK, false)] {
        let object = masked_by(&warped_in_mask(0, drawing, ""));
        let group = object.replacen(&square(20, 20), &format!("u\n{}\nU", square(20, 20)), 1);
        for art in [object, group] {
            let (masks, notes) = warped_masks(&art);
            let [mask] = masks.as_slice() else { panic!("{masks:#?}") };
            assert_eq!(matches!(mask.kind, NodeKind::Text(_)), live, "{mask:#?}");
            assert!(mask.visual_bounds().is_some(), "{mask:#?}");
            assert_eq!(notes, looks_noted(usize::from(!live)));
        }
    }
}

/// Warped type in the mask of warped type in a mask is compared too, and the look that takes the outer
/// type's place has the outer type's mask.
#[test]
fn warped_type_in_a_mask_of_masked_type_is_compared_with_its_look() {
    let alike = plain_warped_look();
    let looks = [(alike.as_str(), true), (APART_LOOK, false)];
    for (outer, outer_live) in looks {
        for (inner, inner_live) in looks {
            let (masks, notes) = warped_masks(&masked_by(&warped_in_mask(0, outer, &warped_in_mask(1, inner, ""))));
            let live: Vec<bool> = masks.iter().map(|m| matches!(m.kind, NodeKind::Text(_))).collect();
            assert_eq!(live, [outer_live, inner_live], "{masks:#?}");
            assert_eq!(notes, looks_noted(live.iter().filter(|l| !**l).count()));
        }
    }
}

/// The fills of a compound clipping path whose subpaths paint differently are a compound path of their
/// own, with a copy of a subpath's mask. The copy has the looks of its warped type: both masks come in
/// alike, and their objects have ids of their own.
#[test]
fn warped_type_in_a_copied_opacity_mask_is_compared_with_its_look() {
    let alike = plain_warped_look();
    let (a, b) = ("20 20 m\n20 60 L\n60 60 L\n60 20 L\n", "25 25 m\n25 55 L\n70 55 L\n70 25 L\n");
    let (red, blue) = ("0 1 1 0 1 0 0 Xa\n", "1 1 0 0 0 0 1 Xa\n");
    for (drawing, live) in [(alike.as_str(), true), (APART_LOOK, false)] {
        let masked = masked_by(&warped_in_mask(0, drawing, ""));
        let mask = masked.strip_prefix(&format!("{}\n", square(20, 20))).unwrap();
        let (masks, notes) = warped_masks(&format!("0 Ae\nq\n*u\n{red}{a}h\nW\nf\n{mask}{blue}{b}h\nW\nf\n*U\n{red}{a}f\nQ\n"));
        assert_eq!(masks.iter().map(|m| matches!(m.kind, NodeKind::Text(_))).collect::<Vec<_>>(), [live; 2], "{masks:#?}");
        assert_eq!(notes, looks_noted(if live { 0 } else { 2 }));
        let mut ids = vec![];
        masks.iter().for_each(|m| vectorcraft_doc::swatches::walk_with_masks(m, &mut |n| ids.push(n.id)));
        let count = ids.len();
        ids.sort_unstable();
        ids.dedup();
        assert_eq!(ids.len(), count, "{masks:#?}");
    }
}

/// An art style section with style `Dashed`: a black stroke 2 units wide with butt caps, miter joins
/// and dashes of 6 and gaps of 4, aligned to corners and path ends (`BSDashAdj`).
fn aligned_dash_style() -> String {
    "%AI9_BeginArtStyles\n/KnownStyle :\n(Dashed) /Name ,\n/ActiveStyle :\n/CompoundFilter :\n(Chain Style Filter) 0 0 /Filter ,\n1 /Visible ,\n\
     /BasicFilter :\n(Stroke Style Filter) 0 0 /Filter ,\n1 /Visible ,\n2 /FillOrStroke ,\n/Dictionary : /NotRecorded ,\n\
     /Dictionary : /NotRecorded ,\n1 /Bool (BSDashAdj) ,\n; (kAIBeautifulStrokesParamsDictKey) ,\n\
     /StrokeStyle : 0 R\n0 0 0 1 0 0 0 XA\n0 J 0 j 2 w 10 M [6 4 ]0 d\n0 XR\n1 0 Xd\n/Def ;\n (StrokeStyle) ,\n; /Dict ;\n /Part ,\n;\n%AI9_EndArtStyles\n"
        .to_string()
}

/// The open path of [`aligned_dash_file`], a corner at (80, 20), in the document's coordinates.
fn aligned_dash_path() -> kurbo::BezPath {
    let mut bp = kurbo::BezPath::new();
    bp.move_to((20.0, 20.0));
    bp.line_to((80.0, 20.0));
    bp.line_to((80.0, 70.0));
    bp
}

/// What [`aligned_dash_style`] draws along [`aligned_dash_path`], with its dashes aligned to corners
/// and path ends by VectorCraft or (`aligned` false) not, as look operators in black.
fn aligned_dash_look(aligned: bool) -> String {
    use vectorcraft_color::{Color, Paint};
    use vectorcraft_doc::{Dash, LineCap, LineJoin, StrokeLayer};
    let mut stroke = StrokeLayer::new(Paint::solid(Color::BLACK), 2.0);
    (stroke.cap, stroke.join, stroke.miter_limit) = (LineCap::Butt, LineJoin::Miter, 10.0);
    stroke.dash = Some(Dash { pattern: vec![6.0, 4.0], offset: 0.0, align_corners: aligned });
    let outline = vectorcraft_effects::stroke::line_outline(&aligned_dash_path(), &stroke, 2.0, 0.01);
    assert!(!outline.elements().is_empty());
    drawn_as_operators(&outline).replace("0 1 1 0 1 0 0 Xa", "0 0 0 1 0 0 0 Xa")
}

/// The editing copy of [`aligned_dash_path`] under [`aligned_dash_style`], with the look `drawing`.
fn aligned_dash_file(drawing: &str) -> String {
    aligned_dash_files(drawing, 1)
}

/// [`aligned_dash_file`] with `n` such paths.
fn aligned_dash_files(drawing: &str, n: usize) -> String {
    let own = "%_0 0 0 1 0 0 0 XA\n%_2 w\n%_20 80 m\n%_80 80 L\n%_80 30 L\n%_S\n";
    let one = format!("u\n{drawing}\nU\n9 () XW\n{own}1 (Dashed) XW\n");
    native(&(aligned_dash_style() + &layer("Art", true, &one.repeat(n))))
}

/// The paths of `d` that stroke with dashes, each with whether its dashes are aligned to corners.
fn dashed_paths(d: &Document) -> Vec<bool> {
    let mut out = vec![];
    d.walk(|n| {
        if matches!(n.kind, NodeKind::Path { .. }) {
            for i in &n.appearance.items {
                if let vectorcraft_doc::AppearanceItem::Stroke(s) = i
                    && let Some(dash) = &s.dash
                {
                    out.push(dash.align_corners);
                }
            }
        }
    });
    out
}

/// A stroke whose dashes are aligned to corners and path ends comes in as the path with that stroke,
/// editable, where VectorCraft's fitting draws as its drawn look.
#[test]
fn dashes_aligned_to_corners_that_draw_as_the_look_come_in_live() {
    let (d, notes) = crate::ai_alone(&private(&aligned_dash_file(&aligned_dash_look(true)))).unwrap();
    assert_eq!(dashed_paths(&d), [true], "{notes:?}");
    assert!(!notes.iter().any(|w| w.contains("drawn look")), "{notes:?}");
}

/// Where the look draws the dashes elsewhere (here, not fitted), the path keeps its drawn look.
#[test]
fn dashes_aligned_to_corners_that_draw_apart_from_the_look_keep_it() {
    let (d, notes) = crate::ai_alone(&private(&aligned_dash_file(&aligned_dash_look(false)))).unwrap();
    assert!(dashed_paths(&d).is_empty(), "{notes:?}");
    let looks = d.layers[0].children().unwrap();
    assert!(matches!(looks.as_slice(), [l] if matches!(l.kind, NodeKind::Group { .. }) && l.visual_bounds().is_some()), "{looks:#?}");
}

/// The strokes with aligned dashes one import checks against their looks are limited
/// ([`crate::import::ai::MAX_DASH_CHECKS`]), apart from the envelopes' checks: past the
/// limit, a path that would draw as its look keeps the look.
#[test]
fn dashes_aligned_to_corners_past_their_checks_keep_the_look() {
    let n = crate::import::ai::MAX_DASH_CHECKS;
    let (d, notes) = crate::ai_alone(&private(&aligned_dash_files(&aligned_dash_look(true), n + 1))).unwrap();
    assert_eq!(dashed_paths(&d).len(), n, "{notes:?}");
    let looks = d.layers[0].children().unwrap().iter().filter(|c| matches!(c.kind, NodeKind::Group { .. })).count();
    assert_eq!(looks, 1);
}

/// The reads of a file apart from its layers check no stroke with dashes aligned to corners in its
/// layers against its look: the import's checks ([`crate::import::ai::MAX_DASH_CHECKS`]) are its
/// layers' reader's, though those reads go over all of the data. Its artboards and variable library
/// are read with no checks at all, and its swatches (and so its brushes, styles and symbols, read
/// the same way) with none once their reader reaches the layers. The layers' reader still checks
/// the one such stroke.
#[test]
fn the_reads_apart_from_the_layers_check_no_aligned_dashes() {
    use vectorcraft_testkit::ai::{sample_variable_sets, variable_library_data};
    let library = variable_library_data(&sample_variable_sets("variableAndTypes", &[]));
    let own = "%_0 0 0 1 0 0 0 XA\n%_2 w\n%_20 80 m\n%_80 80 L\n%_80 30 L\n%_S\n";
    let one = format!("u\n{}\nU\n9 () XW\n{own}1 (Dashed) XW\n", aligned_dash_look(true));
    let data = native(&(library + &aligned_dash_style() + &layer("Art", true, &one)));
    let checks = |f: &dyn Fn()| {
        crate::import::ai::DASH_CHECKS_MADE.set(0);
        f();
        crate::import::ai::DASH_CHECKS_MADE.get()
    };
    let names = crate::import::ai::Names::default;
    assert_eq!(checks(&|| drop(crate::ai_alone(&private(&data)))), 1);
    assert_eq!(checks(&|| drop(crate::import::ai::artboards(data.as_bytes(), &mut names()))), 0);
    assert_eq!(checks(&|| assert!(crate::import::ai::variables(data.as_bytes(), &mut names()).present)), 0);
    assert_eq!(checks(&|| drop(crate::import::ai::palette(data.as_bytes(), &[], Default::default(), &mut names()))), 0);
}

/// A black stroke `width` units wide with butt caps, miter joins and width points `points` (their
/// position along the path and both sides' share of the width), as VectorCraft holds it.
fn tapered_stroke(width: f64, points: &[(f64, f64)]) -> vectorcraft_doc::StrokeLayer {
    use vectorcraft_color::{Color, Paint};
    use vectorcraft_doc::{LineCap, LineJoin, StrokeLayer, WidthProfile};
    let mut stroke = StrokeLayer::new(Paint::solid(Color::BLACK), width);
    (stroke.cap, stroke.join, stroke.miter_limit) = (LineCap::Butt, LineJoin::Miter, 10.0);
    stroke.profile = (!points.is_empty()).then(|| WidthProfile { points: points.iter().map(|&(t, w)| (t, w, w)).collect() });
    stroke
}

/// An art style section with style `Tapered`: [`tapered_stroke`], its widths written as one centered
/// array, over a red stroke `under` units wide of one width when it is given.
fn tapered_style(width: f64, points: &[(f64, f64)], under: Option<f64>) -> String {
    tapered_stack(width, points, under, None)
}

/// [`tapered_style`], under another red stroke `over` units wide when it is given.
fn tapered_stack(width: f64, points: &[(f64, f64)], under: Option<f64>, over: Option<f64>) -> String {
    let array =
        |key: &str, values: Vec<f64>| format!("/Array :\n{}; ({key}) ,\n", values.iter().map(|v| format!("{v} /Real ,\n")).collect::<String>());
    let stroke = |color: &str, width: f64, entries: &str| {
        format!(
            "/BasicFilter :\n(Stroke Style Filter) 0 0 /Filter ,\n1 /Visible ,\n2 /FillOrStroke ,\n/Dictionary : /NotRecorded ,\n\
             /StrokeStyle : 0 R\n{color} XA\n0 J 0 j {width} w 10 M []0 d\n0 XR\n1 0 Xd\n/Def ;\n (StrokeStyle) ,\n{entries}; /Dict ;\n /Part ,\n"
        )
    };
    let widths = format!(
        "/Dictionary : /NotRecorded ,\n{}{}; (kAIBeautifulStrokesParamsDictKey) ,\n",
        array("BSVariableWidthTValuesArray", points.iter().map(|p| p.0).collect()),
        array("BSCenteredWidthsArray", points.iter().map(|p| p.1).collect())
    );
    // Listed top first.
    let red = |width: Option<f64>| width.map(|w| stroke("0 1 1 0 1 0 0", w, "")).unwrap_or_default();
    let strokes = red(over) + &stroke("0 0 0 1 0 0 0", width, &widths) + &red(under);
    format!(
        "%AI9_BeginArtStyles\n/KnownStyle :\n(Tapered) /Name ,\n/ActiveStyle :\n/CompoundFilter :\n(Chain Style Filter) 0 0 /Filter ,\n1 /Visible ,\n\
         /CompoundFilter :\n(Stack Style Filter) 0 0 /Filter ,\n1 /Visible ,\n{strokes}\
         /BasicFilter :\n(Conduit Filter) 0 0 /Filter ,\n1 /Visible ,\n;\n /Part ,\n;\n /Part ,\n;\n%AI9_EndArtStyles\n"
    )
}

/// What [`tapered_stroke`] draws along [`aligned_dash_path`], as look operators in black.
fn tapered_look(width: f64, points: &[(f64, f64)]) -> String {
    let outline = vectorcraft_effects::stroke::line_outline(&aligned_dash_path(), &tapered_stroke(width, points), width, 0.01);
    assert!(!outline.elements().is_empty());
    drawn_as_operators(&outline).replace("0 1 1 0 1 0 0 Xa", "0 0 0 1 0 0 0 Xa")
}

/// [`aligned_dash_path`] under the style `Tapered`, with the look `drawing`.
fn tapered_object(drawing: &str) -> String {
    let own = "%_0 0 0 1 0 0 0 XA\n%_8 w\n%_20 80 m\n%_80 80 L\n%_80 30 L\n%_S\n";
    format!("u\n{drawing}\nU\n9 () XW\n{own}1 (Tapered) XW\n")
}

/// A path's strokes, bottom first: each one's width and its width profile's points.
type Strokes = Vec<(f64, Option<Vec<(f64, f64, f64)>>)>;

/// The strokes of each path of `d` that has a stroke with a width profile.
fn tapered_paths(d: &Document) -> Vec<Strokes> {
    let mut out = vec![];
    d.walk(|n| {
        if matches!(n.kind, NodeKind::Path { .. }) {
            let strokes: Strokes = n
                .appearance
                .items
                .iter()
                .filter_map(|i| match i {
                    vectorcraft_doc::AppearanceItem::Stroke(s) => Some((s.width, s.profile.as_ref().map(|p| p.points.clone()))),
                    _ => None,
                })
                .collect();
            if strokes.iter().any(|(_, profile)| profile.is_some()) {
                out.push(strokes);
            }
        }
    });
    out
}

/// The width points of a stroke that narrows to a fifth of its width at the end of its path.
const TAPER: [(f64, f64); 2] = [(0.0, 1.0), (1.0, 0.2)];

/// A stroke whose variable widths are written as one centered array comes in as the path with that
/// stroke, editable, where VectorCraft draws it as its drawn look.
#[test]
fn centered_widths_that_draw_as_the_look_come_in_live() {
    // GUARDS: every object whose look draws something kept that look, its outline in place of the stroke.
    let file = native(&(tapered_style(8.0, &TAPER, None) + &layer("Art", true, &tapered_object(&tapered_look(8.0, &TAPER)))));
    let (d, notes) = crate::ai_alone(&private(&file)).unwrap();
    assert_eq!(tapered_paths(&d), [vec![(8.0, Some(vec![(0.0, 1.0, 1.0), (1.0, 0.2, 0.2)]))]], "{notes:?}");
    assert_eq!(d.layers[0].children().unwrap().len(), 1, "the path alone, without its look");
    assert!(!notes.iter().any(|w| w.contains("drawn look")), "{notes:?}");
}

/// So does one of several strokes on the path, over another stroke.
#[test]
fn centered_widths_in_a_stack_that_draws_as_the_look_come_in_live() {
    let under = {
        let outline = vectorcraft_effects::stroke::line_outline(&aligned_dash_path(), &tapered_stroke(14.0, &[]), 14.0, 0.01);
        drawn_as_operators(&outline)
    };
    let style = tapered_style(8.0, &TAPER, Some(14.0));
    let open = |drawing: &str| crate::ai_alone(&private(&native(&(style.clone() + &layer("Art", true, &tapered_object(drawing)))))).unwrap();
    let (d, notes) = open(&(under.clone() + &tapered_look(8.0, &TAPER)));
    assert_eq!(tapered_paths(&d), [vec![(14.0, None), (8.0, Some(vec![(0.0, 1.0, 1.0), (1.0, 0.2, 0.2)]))]], "{notes:?}");
    assert!(!notes.iter().any(|w| w.contains("drawn look")), "{notes:?}");
    // A look without the variable-width stroke isn't what the stack draws.
    let (d, notes) = open(&under);
    assert_eq!(tapered_paths(&d), Vec::<Strokes>::new(), "{notes:?}");
    assert!(notes.iter().any(|w| w.contains("drawn look")), "{notes:?}");
}

/// Where the look has other widths (here, narrow at the other end), the path keeps its drawn look.
#[test]
fn centered_widths_that_draw_apart_from_the_look_keep_it() {
    let look = tapered_look(8.0, &[(0.0, 0.2), (1.0, 1.0)]);
    let file = native(&(tapered_style(8.0, &TAPER, None) + &layer("Art", true, &tapered_object(&look))));
    let (d, notes) = crate::ai_alone(&private(&file)).unwrap();
    assert_eq!(tapered_paths(&d), Vec::<Strokes>::new(), "{notes:?}");
    let looks = d.layers[0].children().unwrap();
    assert!(matches!(looks.as_slice(), [l] if matches!(l.kind, NodeKind::Group { .. }) && l.visual_bounds().is_some()), "{looks:#?}");
}

/// The differences are weighed against the variable-width stroke alone: over a much wider stroke,
/// widths unlike the look's are a small share of all that the path draws, and it keeps its look.
#[test]
fn centered_widths_over_much_other_paint_are_still_told_apart() {
    // GUARDS: the reversed taper is about 3% of what this stack draws, within the comparison's limits.
    let under = {
        let outline = vectorcraft_effects::stroke::line_outline(&aligned_dash_path(), &tapered_stroke(40.0, &[]), 40.0, 0.01);
        drawn_as_operators(&outline)
    };
    for (look, live) in [(TAPER, 1), ([(0.0, 0.2), (1.0, 1.0)], 0)] {
        let object = tapered_object(&(under.clone() + &tapered_look(3.0, &look)));
        let file = native(&(tapered_style(3.0, &TAPER, Some(40.0)) + &layer("Art", true, &object)));
        let (d, notes) = crate::ai_alone(&private(&file)).unwrap();
        assert_eq!(tapered_paths(&d).len(), live, "{look:?}: {notes:?}");
    }
}

/// So are widths that show only past the edges of a stroke over them: only the pixels where the
/// variable-width stroke shows count.
#[test]
fn centered_widths_mostly_covered_are_still_told_apart() {
    // GUARDS: against all that the covered stroke inks, the reversed taper differs by about 8%.
    let over = {
        let outline = vectorcraft_effects::stroke::line_outline(&aligned_dash_path(), &tapered_stroke(8.0, &[]), 8.0, 0.01);
        drawn_as_operators(&outline)
    };
    for (look, live) in [(TAPER, 1), ([(0.0, 0.2), (1.0, 1.0)], 0)] {
        let object = tapered_object(&(tapered_look(10.0, &look) + &over));
        let file = native(&(tapered_stack(10.0, &TAPER, None, Some(8.0)) + &layer("Art", true, &object)));
        let (d, notes) = crate::ai_alone(&private(&file)).unwrap();
        assert_eq!(tapered_paths(&d).len(), live, "{look:?}: {notes:?}");
    }
}

/// A stroke too faint against what is under it for its edges to be compared keeps its drawn look.
#[test]
fn centered_widths_too_faint_to_compare_keep_the_look() {
    // GUARDS: light gray on white, a thin stroke's reversed taper differed nowhere by enough to count.
    let pale = |art: String| art.replace("0 1 1 0 1 0 0 X", "0 0 0 0 1 1 1 X").replace("0 0 0 1 0 0 0 X", "0 0 0 0.25 0.75 0.75 0.75 X");
    let outline = vectorcraft_effects::stroke::line_outline(&aligned_dash_path(), &tapered_stroke(40.0, &[]), 40.0, 0.01);
    let look = pale(drawn_as_operators(&outline) + &tapered_look(0.5, &[(0.0, 0.3), (1.0, 1.0)]));
    let style = pale(tapered_style(0.5, &[(0.0, 1.0), (1.0, 0.3)], Some(40.0)));
    let (d, notes) = crate::ai_alone(&private(&native(&(style + &layer("Art", true, &tapered_object(&look)))))).unwrap();
    assert_eq!(tapered_paths(&d), Vec::<Strokes>::new(), "{notes:?}");
}

/// A hidden path's look, hidden with it, is compared as a shown one is. A look that stays shows
/// what it draws once it is shown itself. What is hidden for itself in the look isn't compared.
#[test]
fn centered_widths_of_a_hidden_path_are_checked_against_its_look() {
    // GUARDS: a hidden look counted as empty, so the stroke came in live whatever the look draws.
    let own_states = |look: &str| format!("0 Xw\n{look}\n1 Xw\n0 0 0 1 0 0 0 Xa\n20 20 m\n20 70 L\n70 70 L\n70 20 L\n20 20 L\nf\n");
    let (alike, apart) = (tapered_look(8.0, &TAPER), tapered_look(8.0, &[(0.0, 0.2), (1.0, 1.0)]));
    for (look, live) in [(own_states(&alike), 1), (alike, 1), (own_states(&apart), 0), (apart, 0)] {
        let object = format!("1 Xw\n{}0 Xw\n", tapered_object(&look));
        let file = native(&(tapered_style(8.0, &TAPER, None) + &layer("Art", true, &object)));
        crate::import::ai::DASH_CHECKS_MADE.set(0);
        let (d, notes) = crate::ai_alone(&private(&file)).unwrap();
        assert_eq!((tapered_paths(&d).len(), crate::import::ai::DASH_CHECKS_MADE.get()), (live, 1), "{look:?}: {notes:?}");
        let [object] = d.layers[0].children().unwrap().as_slice() else { panic!("{look:?}: {notes:?}") };
        assert!(!object.visible && object.children().is_none_or(|c| c.iter().any(|c| c.visible)), "{look:?}: {object:#?}");
    }
}

/// A stroke too thin for the comparison to show its widths keeps its drawn look, and takes no check,
/// whatever its look draws.
#[test]
fn centered_widths_too_thin_to_compare_keep_the_look() {
    // At 4 pixels a point, 1.6 pixels across and 8.
    for (width, live, made) in [(0.4, 0, 0), (2.0, 1, 1)] {
        let file = native(&(tapered_style(width, &TAPER, None) + &layer("Art", true, &tapered_object(&tapered_look(width, &TAPER)))));
        crate::import::ai::DASH_CHECKS_MADE.set(0);
        let (d, notes) = crate::ai_alone(&private(&file)).unwrap();
        assert_eq!((tapered_paths(&d).len(), crate::import::ai::DASH_CHECKS_MADE.get()), (live, made), "{width}: {notes:?}");
    }
}

/// Strokes with one centered width array take the checks of the strokes with aligned dashes
/// ([`crate::import::ai::MAX_DASH_CHECKS`] in all): past them, a path that would draw as its look
/// keeps the look.
#[test]
fn centered_widths_share_the_checks_of_aligned_dashes() {
    let n = crate::import::ai::MAX_DASH_CHECKS;
    let styles = aligned_dash_style().replace("%AI9_EndArtStyles\n", "") + &tapered_style(8.0, &TAPER, None).replace("%AI9_BeginArtStyles\n", "");
    let own = "%_0 0 0 1 0 0 0 XA\n%_2 w\n%_20 80 m\n%_80 80 L\n%_80 30 L\n%_S\n";
    let dashed = format!("u\n{}\nU\n9 () XW\n{own}1 (Dashed) XW\n", aligned_dash_look(true));
    let art = dashed + &tapered_object(&tapered_look(8.0, &TAPER)).repeat(n);
    crate::import::ai::DASH_CHECKS_MADE.set(0);
    let (d, notes) = crate::ai_alone(&private(&native(&(styles + &layer("Art", true, &art))))).unwrap();
    assert_eq!((dashed_paths(&d).len(), tapered_paths(&d).len()), (1, n - 1), "{notes:?}");
    assert_eq!(crate::import::ai::DASH_CHECKS_MADE.get(), n as u64);
    let looks = d.layers[0].children().unwrap().iter().filter(|c| matches!(c.kind, NodeKind::Group { .. })).count();
    assert_eq!(looks, 1);
}

/// An art style section with the style `Tapered` ([`tapered_style`]) and the style `Bent`: effect
/// `name`, its dictionary holding `keys`, on the whole object, over a fill and stroke that paint
/// nothing.
fn tapered_and_bent_styles(name: &str, keys: &str) -> String {
    let bent = format!(
        "/KnownStyle :\n(Bent) /Name ,\n/ActiveStyle :\n/CompoundFilter :\n(Chain Style Filter) 0 0 /Filter ,\n1 /Visible ,\n\
         /BasicFilter :\n({name}) 1 0 /Filter ,\n1 /Visible ,\n/Dictionary : /NotRecorded ,\n{keys}; /Dict ;\n /Part ,\n\
         /CompoundFilter :\n(Stack Style Filter) 0 0 /Filter ,\n1 /Visible ,\n\
         /BasicFilter :\n(Stroke Style Filter) 0 0 /Filter ,\n1 /Visible ,\n/Dictionary : /NotRecorded ,\n/StrokeStyle : 0 1 0 0 0 Xy\n0 0 Xd\n/Def ;\n (StrokeStyle) ,\n; /Dict ;\n /Part ,\n\
         /BasicFilter :\n(Conduit Filter) 0 0 /Filter ,\n1 /Visible ,\n;\n /Part ,\n\
         /BasicFilter :\n(Fill Style Filter) 0 0 /Filter ,\n1 /Visible ,\n/Dictionary : /NotRecorded ,\n/FillStyle : 0 O\n0 0 Xd\n/Def ;\n (FillStyle) ,\n; /Dict ;\n /Part ,\n\
         ;\n /Part ,\n;\n%AI9_EndArtStyles\n"
    );
    tapered_style(8.0, &TAPER, None).replace("%AI9_EndArtStyles\n", &bent)
}

/// What the stroke of [`tapered_object`] draws, in the document's coordinates.
fn tapered_outline() -> kurbo::BezPath {
    vectorcraft_effects::stroke::line_outline(&aligned_dash_path(), &tapered_stroke(8.0, &TAPER), 8.0, 0.01)
}

/// A group under the style `Bent` that holds [`tapered_object`] alone, its drawn look `drawn` in black.
fn bent_group(drawn: &kurbo::BezPath) -> String {
    let none = kurbo::BezPath::new();
    bent_group_over(&none, &none, drawn)
}

/// [`bent_group`] with a red filled member `under` the other, which the group's look draws as
/// `under_drawn`.
fn bent_group_over(under: &kurbo::BezPath, under_drawn: &kurbo::BezPath, drawn: &kurbo::BezPath) -> String {
    let look = drawn_as_operators(under_drawn) + &drawn_as_operators(drawn).replace("0 1 1 0 1 0 0 Xa", "0 0 0 1 0 0 0 Xa");
    let group = format!("0 Ae\nu\n{}{}U\n", drawn_as_operators(under), tapered_object(&tapered_look(8.0, &TAPER)));
    let group: String = group.lines().map(|l| format!("%_{}\n", l.trim_start_matches("%_"))).collect();
    format!("0 Ae\nu\n{look}U\n9 () XW\n{group}1 (Bent) XW\n")
}

/// `path` scaled by `scale` and turned by `degrees`, clockwise on the page, about the center of `of`.
fn about_center(path: &kurbo::BezPath, of: &kurbo::BezPath, scale: f64, degrees: f64) -> kurbo::BezPath {
    let c = kurbo::Shape::bounding_box(of).center().to_vec2();
    kurbo::Affine::translate(c) * kurbo::Affine::rotate(degrees.to_radians()) * kurbo::Affine::scale(scale) * kurbo::Affine::translate(-c) * path
}

/// A group whose Twist or scaling or turning Transform isn't read over a member's live stroke comes
/// in with the effect over that member's drawn look, where that draws as the group's own look.
#[test]
fn a_group_with_a_moving_effect_opens_live_over_the_look_of_a_stroked_member() {
    // GUARDS: the member came in with its stroke live, and the group with that effect as its look.
    let outline = tapered_outline();
    let half = "0.5 /Real (scaleH_Factor) ,\n0.5 /Real (scaleV_Factor) ,\n1 /Bool (scaleLines) ,\n0 /Bool (transformPatterns) ,\n";
    let upside_down = format!("{} /Real (rotate_Radians) ,\n0 /Bool (transformPatterns) ,\n", std::f64::consts::PI);
    let twisted = {
        let twist = vectorcraft_doc::Effect { id: "distort.twist".into(), params: serde_json::json!({"angle": 45.0}), visible: true };
        let bounds = kurbo::Shape::bounding_box(&outline);
        vectorcraft_effects::apply_geometry(&[twist], &craft_geom::PathData::from_bezpath(&outline), bounds).to_bezpath()
    };
    for (name, keys, id, drawn) in [
        ("Adobe Transform", half, "distort.transform", about_center(&outline, &outline, 0.5, 0.0)),
        ("Adobe Transform", upside_down.as_str(), "distort.transform", about_center(&outline, &outline, 1.0, 180.0)),
        ("Adobe Twirl", "45 /Real (angle) ,\n", "distort.twist", twisted),
    ] {
        // A hidden group opens as a shown one does.
        for (before, after, shown) in [("", "", true), ("1 Xw\n", "0 Xw\n", false)] {
            let art = format!("{before}{}{after}", bent_group(&drawn));
            let file = native(&(tapered_and_bent_styles(name, keys) + &layer("Art", true, &art)));
            let (d, notes) = crate::ai_alone(&private(&file)).unwrap();
            let [group] = d.layers[0].children().unwrap().as_slice() else { panic!("{keys}: {:#?}", d.layers) };
            let effects: Vec<&str> = group.appearance.effects.iter().map(|e| e.id.as_str()).collect();
            assert_eq!((effects, group.visible), (vec![id], shown), "{keys}: {notes:?} {group:#?}");
            // The member is its look, at its own place: the effect moves it.
            let [member] = group.children().unwrap().as_slice() else { panic!("{keys}: {group:#?}") };
            assert!(matches!(member.kind, NodeKind::Group { .. }), "{keys}: {member:#?}");
            let (b, want) = (member.geometric_bounds().unwrap(), kurbo::Shape::bounding_box(&outline));
            assert!((b.origin() - want.origin()).hypot() < 0.01 && (b.width() - want.width()).abs() < 0.01, "{keys}: {b:?} {want:?}");
            assert_eq!(tapered_paths(&d), Vec::<Strokes>::new(), "{keys}");
            // The member's stroke isn't editable, and the note counts it.
            assert!(notes.iter().any(|w| w.contains("came in as their drawn look (1)")), "{keys}: {notes:?}");
        }
    }
}

/// The group keeps its look under a Transform that leaves its members' stroke widths as they are
/// (Scale Strokes & Effects is off), which outlines in their place don't follow, and where the
/// effect over the outlines draws unlike the look (here, a look at full size).
#[test]
fn a_group_whose_effect_draws_apart_from_its_look_keeps_the_look() {
    let keys = |lines: u8| {
        format!("0.5 /Real (scaleH_Factor) ,\n0.5 /Real (scaleV_Factor) ,\n{lines} /Bool (scaleLines) ,\n0 /Bool (transformPatterns) ,\n")
    };
    let line = about_center(&aligned_dash_path(), &tapered_outline(), 0.5, 0.0);
    let as_wide = vectorcraft_effects::stroke::line_outline(&line, &tapered_stroke(8.0, &TAPER), 8.0, 0.01);
    for (keys, drawn) in [(keys(0), as_wide), (keys(1), tapered_outline())] {
        let file = native(&(tapered_and_bent_styles("Adobe Transform", &keys) + &layer("Art", true, &bent_group(&drawn))));
        let (d, notes) = crate::ai_alone(&private(&file)).unwrap();
        let [look] = d.layers[0].children().unwrap().as_slice() else { panic!("{keys}: {:#?}", d.layers) };
        assert!(look.appearance.effects.is_empty(), "{keys}: {look:#?}");
        let (b, want) = (look.geometric_bounds().unwrap(), kurbo::Shape::bounding_box(&drawn));
        assert!((b.origin() - want.origin()).hypot() < 0.01 && (b.width() - want.width()).abs() < 0.01, "{keys}: {b:?} {want:?}");
        assert!(notes.iter().any(|w| w.contains("came in as their drawn look (1)")), "{keys}: {notes:?}");
    }
}

/// The differences are weighed against the look put back alone: over a much larger filled member,
/// a look unlike the file's is a small share of all that the group draws, and the group keeps its
/// own look.
#[test]
fn a_look_put_back_over_much_other_paint_is_still_told_apart() {
    // GUARDS: the reversed taper is about 4% of what this group draws, and its solid part about 2%,
    // both within the comparison's limits.
    let keys = "0.5 /Real (scaleH_Factor) ,\n0.5 /Real (scaleV_Factor) ,\n1 /Bool (scaleLines) ,\n0 /Bool (transformPatterns) ,\n";
    let under = kurbo::Shape::to_path(&kurbo::Rect::new(0.0, 0.0, 100.0, 100.0), 0.1);
    // The group's bounds are the filled member's, so all of it scales about that member's center.
    let half = |path: &kurbo::BezPath| about_center(path, &under, 0.5, 0.0);
    for (look, live) in [(TAPER, true), ([(0.0, 0.2), (1.0, 1.0)], false)] {
        let outline = vectorcraft_effects::stroke::line_outline(&aligned_dash_path(), &tapered_stroke(8.0, &look), 8.0, 0.01);
        let group = bent_group_over(&under, &half(&under), &half(&outline));
        let file = native(&(tapered_and_bent_styles("Adobe Transform", keys) + &layer("Art", true, &group)));
        let (d, notes) = crate::ai_alone(&private(&file)).unwrap();
        let [group] = d.layers[0].children().unwrap().as_slice() else { panic!("{look:?}: {:#?}", d.layers) };
        assert_eq!(group.appearance.effects.len(), usize::from(live), "{look:?}: {notes:?} {group:#?}");
        // Live, the filled member is at full size; in the look it is half as large.
        let (b, want) = (group.children().unwrap()[0].geometric_bounds().unwrap(), if live { 100.0 } else { 50.0 });
        assert!((b.width() - want).abs() < 0.01 && (b.height() - want).abs() < 0.01, "{look:?}: {b:?}");
    }
}

/// A group whose look holds something that isn't read keeps the look, which the page's art comes in
/// in place of, in another group too.
#[test]
fn a_group_whose_look_holds_unread_art_keeps_the_look() {
    let keys = "0.5 /Real (scaleH_Factor) ,\n0.5 /Real (scaleV_Factor) ,\n1 /Bool (scaleLines) ,\n0 /Bool (transformPatterns) ,\n";
    let outline = tapered_outline();
    let bent = bent_group(&about_center(&outline, &outline, 0.5, 0.0));
    let unread = bent.replacen("U\n9 () XW\n", "ZZ\nU\n9 () XW\n", 1);
    for (art, live) in [(&bent, 1), (&unread, 0)] {
        for art in [art.clone(), format!("0 Ae\nu\n{art}U\n")] {
            let file = native(&(tapered_and_bent_styles("Adobe Transform", keys) + &layer("Art", true, &art)));
            let read = crate::import::ai::read(file.as_bytes(), false).unwrap();
            let mut effects = 0;
            read.doc.walk(|n| effects += n.appearance.effects.len());
            assert_eq!((effects, read.unread.len()), (live, 1 - live), "{:?} {:#?}", read.unread, read.doc.layers);
        }
    }
}

/// So does a path whose stroke is checked against its look (widths in one centered array, dashes
/// aligned to corners), which then takes no check, and one whose stroke isn't.
#[test]
fn a_path_whose_look_holds_unread_art_keeps_the_look() {
    // GUARDS: the path came in live and its look went, with the object the page's art was to replace,
    // so the layers couldn't be used.
    let own = "%_0 0 0 1 0 0 0 XA\n%_2 w\n%_20 80 m\n%_80 80 L\n%_80 30 L\n%_S\n";
    let dashed = |aligned: bool| format!("u\n{}\nU\n9 () XW\n{own}1 (Dashed) XW\n", aligned_dash_look(aligned));
    for (what, styles, art, checks) in [
        ("widths", tapered_style(8.0, &TAPER, None), tapered_object(&tapered_look(8.0, &TAPER)), 1),
        ("aligned dashes", aligned_dash_style(), dashed(true), 1),
        ("dashes", aligned_dash_style().replace("1 /Bool (BSDashAdj)", "0 /Bool (BSDashAdj)"), dashed(false), 0),
    ] {
        let read = |art: &str| {
            crate::import::ai::DASH_CHECKS_MADE.set(0);
            let read = crate::import::ai::read(native(&(styles.clone() + &layer("Art", true, art))).as_bytes(), false).unwrap();
            (read, crate::import::ai::DASH_CHECKS_MADE.get())
        };
        let (live, made) = read(&art);
        assert_eq!((kinds(&live.doc.layers[0]), live.unread.len(), made), (vec!["path"], 0, checks), "{what}");
        let (kept, made) = read(&art.replacen("U\n9 () XW\n", "ZZ\nU\n9 () XW\n", 1));
        let [look] = kept.doc.layers[0].children().unwrap().as_slice() else { panic!("{what}: {:#?}", kept.doc.layers) };
        let unread: Vec<_> = kept.unread.iter().map(|(id, _)| *id).collect();
        assert!(matches!(look.kind, NodeKind::Group { .. }), "{what}: {look:#?}");
        assert_eq!((unread, made), (vec![look.id], 0), "{what}");
    }
}

/// A Transform that only moves is read over a live stroke, which then stays live.
#[test]
fn a_group_that_only_moves_keeps_its_members_stroke_live() {
    let keys = "5 /Real (moveH_Pts) ,\n0 /Bool (scaleLines) ,\n0 /Bool (transformPatterns) ,\n";
    let drawn = kurbo::Affine::translate((5.0, 0.0)) * tapered_outline();
    let file = native(&(tapered_and_bent_styles("Adobe Transform", keys) + &layer("Art", true, &bent_group(&drawn))));
    let (d, notes) = crate::ai_alone(&private(&file)).unwrap();
    assert_eq!(tapered_paths(&d), [vec![(8.0, Some(vec![(0.0, 1.0, 1.0), (1.0, 0.2, 0.2)]))]], "{notes:?}");
    assert_eq!(d.layers[0].children().unwrap()[0].appearance.effects.len(), 1, "{notes:?}");
}

/// `object` with a black box of `width` × `height` points in the corner of the page added to its drawn
/// look, which the object's appearance doesn't draw.
fn with_corner_box(object: &str, width: f64, height: f64) -> String {
    let (right, top) = (2.0 + width, 2.0 + height);
    object.replacen("u\n", &format!("u\n0 0 0 1 0 0 0 Xa\n2 2 m\n{right} 2 L\n{right} {top} L\n2 {top} L\nf\n"), 1)
}

/// The art of each opacity mask in the document of a file with the styles `styles` and a layer of `art`,
/// and the note on the objects in masks that came in as their drawn looks.
fn object_masks(styles: &str, art: &str) -> (Vec<Arc<Node>>, Vec<String>) {
    let (d, mut notes) = crate::ai_alone(&private(&native(&(styles.to_string() + &layer("Art", true, art))))).unwrap();
    let mut masks = vec![];
    for l in &d.layers {
        vectorcraft_doc::swatches::walk_with_masks(l, &mut |n| masks.extend(n.extras().mask.as_deref().map(|m| m.art.clone())));
    }
    notes.retain(|n| n.starts_with(crate::import::ai::MASKED_LOOKS_DRAWN));
    (masks, notes)
}

/// Is mask art `art` an object with its appearance (a path with its stroke, or a group with its effect)?
/// A drawn look is a plain group.
fn has_appearance(art: &Node) -> bool {
    matches!(art.kind, NodeKind::Path { .. }) || !art.appearance.effects.is_empty()
}

/// The note that `n` objects in masks came in as their drawn looks.
fn masked_looks_noted(n: usize) -> Vec<String> {
    if n == 0 { vec![] } else { vec![format!("{}: {n}", crate::import::ai::MASKED_LOOKS_DRAWN)] }
}

/// An art style section with style `Dashed`: a black stroke 2 units wide without dashes, under a Transform
/// that makes a copy 10 points to the right, and what it draws along [`aligned_dash_path`], as look
/// operators.
fn copied_stroke() -> (String, String) {
    let chain = "(Chain Style Filter) 0 0 /Filter ,\n1 /Visible ,\n";
    let transform = "/BasicFilter :\n(Adobe Transform) 1 0 /Filter ,\n1 /Visible ,\n/Dictionary : /NotRecorded ,\n\
         10 /Real (moveH_Pts) ,\n1 /Int (numCopies) ,\n0 /Bool (scaleLines) ,\n0 /Bool (transformPatterns) ,\n; /Dict ;\n /Part ,\n";
    let solid = aligned_dash_style().replace("1 /Bool (BSDashAdj)", "0 /Bool (BSDashAdj)").replace("[6 4 ]0 d", "[]0 d");
    let style = solid.replace(chain, &format!("{chain}{transform}"));
    let mut stroke = vectorcraft_doc::StrokeLayer::new(vectorcraft_color::Paint::solid(vectorcraft_color::Color::BLACK), 2.0);
    (stroke.cap, stroke.join, stroke.miter_limit) = (vectorcraft_doc::LineCap::Butt, vectorcraft_doc::LineJoin::Miter, 10.0);
    let outline = vectorcraft_effects::stroke::line_outline(&aligned_dash_path(), &stroke, 2.0, 0.01);
    // The copy, under the path.
    let drawn = [10.0, 0.0].map(|x| drawn_as_operators(&(kurbo::Affine::translate((x, 0.0)) * outline.clone())));
    (style, drawn.concat().replace("0 1 1 0 1 0 0 Xa", "0 0 0 1 0 0 0 Xa"))
}

/// Objects in masks that show share what they may differ from their drawn looks by on the page: each look
/// here has a box of 4 × 18 pixels more, 32 to 34 of which have neighbors that differ too, where the page
/// allows 80, so the third object comes in as its look, with the note. On a hidden object or in a disabled
/// mask the page doesn't show the difference, and all of them keep their appearance.
#[test]
fn objects_in_opacity_masks_share_what_the_page_allows() {
    let dashed = |look: &str| format!("u\n{look}\nU\n9 () XW\n0 0 0 1 0 0 0 XA\n2 w\n20 80 m\n80 80 L\n80 30 L\nS\n1 (Dashed) XW\n");
    let keys = "0.5 /Real (scaleH_Factor) ,\n0.5 /Real (scaleV_Factor) ,\n1 /Bool (scaleLines) ,\n0 /Bool (transformPatterns) ,\n";
    let outline = tapered_outline();
    let (copying, copied) = copied_stroke();
    for (what, styles, object) in [
        ("aligned dashes", aligned_dash_style(), dashed(&aligned_dash_look(true))),
        ("a Transform's copies", copying, dashed(&copied)),
        ("widths", tapered_style(8.0, &TAPER, None), tapered_object(&tapered_look(8.0, &TAPER))),
        ("a group's effect", tapered_and_bent_styles("Adobe Transform", keys), bent_group(&about_center(&outline, &outline, 0.5, 0.0))),
    ] {
        let masked = masked_by(&with_corner_box(&object.replace("%_", ""), 1.0, 4.5));
        let hidden = format!("1 Xw\n{masked}0 Xw\n");
        let disabled = masked.replace("(Clipping) ,\n", "(Clipping) ,\n%_1 /Bool (Disabled) ,\n");
        assert_ne!(disabled, masked);
        for (mask, one, live) in [("shown", &masked, [true, true, false]), ("hidden", &hidden, [true; 3]), ("disabled", &disabled, [true; 3])] {
            let (masks, notes) = object_masks(&styles, &one.repeat(3));
            assert_eq!(masks.iter().map(|m| has_appearance(m)).collect::<Vec<_>>(), live, "{what} {mask}: {masks:#?}");
            assert_eq!(notes, masked_looks_noted(live.iter().filter(|l| !**l).count()), "{what} {mask}");
        }
    }
}

/// An object in a mask whose drawn look can't be kept aside, as the import has no room left for such looks,
/// comes in as that look, and the note on drawn looks counts it.
#[test]
fn an_object_in_an_opacity_mask_without_room_for_its_look_comes_in_as_the_look() {
    let limit = &crate::import::ai::LOOKS_LIMIT;
    let art = masked_by(&tapered_object(&tapered_look(8.0, &TAPER)).replace("%_", ""));
    let file = private(&native(&(tapered_style(8.0, &TAPER, None) + &layer("Art", true, &art))));
    for (room, live) in [(limit.get(), true), (1, false)] {
        let was = limit.replace(room);
        let (d, notes) = crate::ai_alone(&file).unwrap();
        limit.set(was);
        let mask = &d.layers[0].children().unwrap()[0].extras().mask.as_ref().unwrap().art;
        assert_eq!(has_appearance(mask), live, "{room}: {mask:#?}");
        assert_eq!(notes.iter().any(|n| n.contains("came in as their drawn look (1)")), !live, "{room}: {notes:?}");
    }
}

/// An envelope is compared with its drawn art with the masks of what it bends in, so the objects in those
/// take nothing more of the page's share: three envelopes stay live with a stroke with aligned dashes in the
/// mask of what each bends, under a white square that hides what the stroke differs from its look by.
#[test]
fn objects_in_opacity_masks_in_an_envelope_are_compared_with_the_envelope() {
    let hidden = |s: &str| -> String { s.lines().map(|l| format!("%_{l}\n")).collect() };
    let rect = "20 5 m\n20 95 L\n80 95 L\n80 5 L\n20 5 L\n";
    let corner = |x: f64, y: f64, nx: f64, ny: f64, px: f64, py: f64| format!("[0.8 1 {x} {y} {nx} {ny} 1 {px} {py} 1] /N X#\n");
    let mesh = format!(
        "/Mesh X!\n2 /Version X#\n/Cartesian /Type X#\n[1 1] /Size X#\n/Data X#\n/DeviceGray /CS X#\n[0 0] /P X#\n{}{}{}{}/E X#\n/End X!\n",
        corner(20.0, 5.0, 20.0, 35.0, 40.0, 5.0),
        corner(20.0, 95.0, 40.0, 95.0, 20.0, 65.0),
        corner(80.0, 95.0, 80.0, 65.0, 60.0, 95.0),
        corner(80.0, 5.0, 60.0, 5.0, 80.0, 35.0),
    );
    let red = "0 1 1 0 1 0 0 Xa\n";
    let look = aligned_dash_look(true);
    let dashed = format!("u\n{look}\nU\n9 () XW\n0 0 0 1 0 0 0 XA\n2 w\n20 80 m\n80 80 L\n80 30 L\nS\n1 (Dashed) XW\n");
    let masked = masked_by(&format!("u\n{}1 g\n0 0 m\n0 100 L\n100 100 L\n100 0 L\n0 0 L\nf\nU\n", with_corner_box(&dashed, 1.0, 4.5)));
    let mask = masked.strip_prefix(&square(20, 20)).unwrap().trim_start().replace("%_", "");
    let envelope = format!(
        "{}%_/ArtDictionary :\n%_131073 /Int (AIDeformOptionsKey) ,\n%_50 /Int (AIDeformFidelityKey) ,\n%_0 /Bool (AIDeformEditModeKey) ,\n%_X=\n{}%_X+\n%_ (AIDeformArtKey) ,\n%_2 /Int (AIDeformStyle) ,\n%_;\n%_\nu\n{red}{rect}f\nU\n(Adobe Deform Plugin) 1 0 0 XP\n",
        hidden(&format!("u\n{mesh}U\n")),
        hidden(&format!("u\n{red}{rect}f\n{mask}U\n")),
    );
    let (masks, notes) = object_masks(&aligned_dash_style(), &envelope.repeat(3));
    let dashes = |art: &Arc<Node>| {
        let mut count = 0;
        art.walk(&mut |n| {
            let aligned = |i: &vectorcraft_doc::AppearanceItem| matches!(i, vectorcraft_doc::AppearanceItem::Stroke(s) if s.dash.is_some());
            count += n.appearance.items.iter().filter(|i| aligned(i)).count();
        });
        count
    };
    assert_eq!(masks.iter().map(dashes).collect::<Vec<_>>(), [1; 3], "{notes:?}: {masks:#?}");
    assert_eq!(notes, masked_looks_noted(0));
}

/// The masks in a symbol's art aren't compared with the page, so an object in one needs no room for its drawn
/// look and keeps its appearance.
#[test]
fn an_object_in_an_opacity_mask_of_a_symbol_needs_no_room_for_its_look() {
    let limit = &crate::import::ai::LOOKS_LIMIT;
    let art = masked_by(&tapered_object(&tapered_look(8.0, &TAPER)).replace("%_", ""));
    let defs = format!("%AI5_Begin_NonPrinting\n{}%AI5_End_NonPrinting--\n", symbol_def("Tag", &art, 5));
    let file = private(&native(&(tapered_style(8.0, &TAPER, None) + &defs + &layer("Art", true, &square(10, 10)))));
    let was = limit.replace(1);
    let (d, notes) = crate::ai_alone(&file).unwrap();
    limit.set(was);
    let symbol = d.symbols.iter().find(|s| s.name == "Tag").unwrap_or_else(|| panic!("{notes:?}"));
    let mut masks = vec![];
    vectorcraft_doc::swatches::walk_with_masks(&symbol.art, &mut |n| masks.extend(n.extras().mask.as_deref().map(|m| m.art.clone())));
    assert_eq!(masks.iter().map(|m| has_appearance(m)).collect::<Vec<_>>(), [true], "{masks:#?}");
}

/// The fills of a compound clipping path whose subpaths paint differently are a compound path of their
/// own, with a copy of a subpath's mask that has ids of its own. Neither mask shows, as each compound path
/// is drawn as one path: an object in them stays however much it differs from its look.
#[test]
fn an_object_in_the_opacity_mask_of_a_compound_paths_part_takes_none_of_the_share() {
    let object = tapered_object(&tapered_look(8.0, &TAPER)).replace("%_", "");
    let (a, b) = ("20 20 m\n20 60 L\n60 60 L\n60 20 L\n", "25 25 m\n25 55 L\n70 55 L\n70 25 L\n");
    let (red, blue) = ("0 1 1 0 1 0 0 Xa\n", "1 1 0 0 0 0 1 Xa\n");
    for object in [object.clone(), with_corner_box(&object, 3.0, 3.0)] {
        let masked = masked_by(&object);
        let mask = masked.strip_prefix(&format!("{}\n", square(20, 20))).unwrap();
        let art = format!("0 Ae\nq\n*u\n{red}{a}h\nW\nf\n{mask}{blue}{b}h\nW\nf\n*U\n{red}{a}f\nQ\n");
        let (masks, notes) = object_masks(&tapered_style(8.0, &TAPER, None), &art);
        assert_eq!(masks.iter().map(|m| has_appearance(m)).collect::<Vec<_>>(), [true; 2], "{masks:#?}");
        assert_eq!(notes, masked_looks_noted(0));
        let mut ids = vec![];
        masks.iter().for_each(|m| vectorcraft_doc::swatches::walk_with_masks(m, &mut |n| ids.push(n.id)));
        let count = ids.len();
        ids.sort_unstable();
        ids.dedup();
        assert_eq!(ids.len(), count, "{masks:#?}");
    }
}

/// An art style section with a style like [`aligned_dash_style`]'s for each of `styles`: its name, stroke
/// width and miter limit.
fn dash_styles(styles: &[(&str, f64, f64)]) -> String {
    let (start, end) = ("%AI9_BeginArtStyles\n", "%AI9_EndArtStyles\n");
    let one = aligned_dash_style();
    let one = one.strip_prefix(start).and_then(|s| s.strip_suffix(end)).unwrap();
    let named = |(name, width, miter): &(&str, f64, f64)| {
        let stroke = one.replace("0 J 0 j 2 w 10 M", &format!("0 J 0 j {width} w {miter} M"));
        assert!(stroke.contains(&format!("{width} w {miter} M")));
        stroke.replace("(Dashed)", &format!("({name})"))
    };
    format!("{start}{}{end}", styles.iter().map(named).collect::<String>())
}

/// What a stroke of `width` under a style of [`dash_styles`] draws along a line across the page at height `y`.
fn dashed_line_look(width: f64, y: f64) -> String {
    use vectorcraft_doc::{Dash, LineCap, LineJoin, StrokeLayer};
    let mut path = kurbo::BezPath::new();
    path.move_to((10.0, y));
    path.line_to((90.0, y));
    let mut stroke = StrokeLayer::new(vectorcraft_color::Paint::solid(vectorcraft_color::Color::BLACK), width);
    (stroke.cap, stroke.join, stroke.miter_limit) = (LineCap::Butt, LineJoin::Miter, 10.0);
    stroke.dash = Some(Dash { pattern: vec![6.0, 4.0], offset: 0.0, align_corners: true });
    let outline = vectorcraft_effects::stroke::line_outline(&path, &stroke, width, 0.01);
    assert!(!outline.elements().is_empty());
    drawn_as_operators(&outline).replace("0 1 1 0 1 0 0 Xa", "0 0 0 1 0 0 0 Xa")
}

/// A line across the page at height `y` under style `style` of [`dash_styles`], with the look that its stroke
/// of `width` draws.
fn dashed_line(style: &str, width: f64, y: f64) -> String {
    let (look, at) = (dashed_line_look(width, y), 100.0 - y);
    format!("u\n{look}\nU\n9 () XW\n%_0 0 0 1 0 0 0 XA\n%_{width} w\n%_10 {at} m\n%_90 {at} L\n%_S\n1 ({style}) XW\n")
}

/// A compound path whose parts each draw as their looks paints them all with one appearance. It stays where
/// that draws as the looks together, and else those come in, with the note on drawn looks. Parts painted
/// alike take no check but their own; any others take one more, and past the checks the looks come in.
#[test]
fn a_compound_path_that_draws_apart_from_the_looks_of_its_parts_comes_in_as_them() {
    // GUARDS: each part was compared alone, so a line drawn four times as wide in the compound path stayed.
    let styles = dash_styles(&[("Thin", 2.0, 10.0), ("Wide", 8.0, 10.0), ("Mitered", 8.0, 4.0)]);
    let compound = |first: &str, width: f64, second: &str| format!("*u\n{}{}*U\n", dashed_line(first, width, 20.0), dashed_line(second, 8.0, 70.0));
    let alike = compound("Wide", 8.0, "Wide");
    let most = crate::import::ai::MAX_DASH_CHECKS;
    for (what, before, last, stays, checks) in [
        ("painted alike", 0, alike.clone(), true, 2),
        ("another miter limit, which a line doesn't show", 0, compound("Mitered", 8.0, "Wide"), true, 3),
        ("another width", 0, compound("Thin", 2.0, "Wide"), false, 3),
        ("no check left", most / 2 - 1, compound("Mitered", 8.0, "Wide"), false, most),
    ] {
        let art = alike.repeat(before) + &last;
        crate::import::ai::DASH_CHECKS_MADE.set(0);
        let (d, notes) = crate::ai_alone(&private(&native(&(styles.clone() + &layer("Art", true, &art))))).unwrap();
        assert_eq!(crate::import::ai::DASH_CHECKS_MADE.get(), checks as u64, "{what}");
        let made = d.layers[0].children().unwrap();
        assert_eq!(made.len(), before + 1, "{what}");
        let last = &made[before];
        assert_eq!(matches!(last.kind, NodeKind::Compound { .. }), stays, "{what}: {last:#?}");
        assert_eq!(matches!(last.kind, NodeKind::Group { .. }), !stays, "{what}: {last:#?}");
        assert_eq!(last.children().map(Vec::len), Some(2), "{what}: {last:#?}");
        assert_eq!(notes.iter().any(|n| n.contains("came in as their drawn look (1)")), !stays, "{what}: {notes:?}");
    }
}

/// A compound path in an opacity mask takes of the page's share what it differs by from the looks of its
/// parts together, as in [`objects_in_opacity_masks_share_what_the_page_allows`]: the third comes in as those.
#[test]
fn compound_paths_in_opacity_masks_share_what_the_page_allows() {
    // GUARDS: the parts' looks were dropped, so what the compound path differed by never counted.
    let styles = dash_styles(&[("Wide", 4.0, 10.0)]);
    let line = |y: f64| dashed_line("Wide", 4.0, y).replace("%_", "");
    let masked = masked_by(&format!("*u\n{}{}*U\n", with_corner_box(&line(20.0), 1.0, 4.5), line(70.0)));
    let (masks, notes) = object_masks(&styles, &masked.repeat(3));
    let live: Vec<bool> = masks.iter().map(|m| matches!(m.kind, NodeKind::Compound { .. })).collect();
    assert_eq!(live, [true, true, false], "{masks:#?}");
    assert_eq!(notes, masked_looks_noted(1));
    assert_eq!(masks[2].children().map(Vec::len), Some(2), "{masks:#?}");
}

/// In an opacity mask the marker after a compound path says that it has a drawn look and a style of its own.
/// It has that style then, also where its parts' looks took its place when it ended.
#[test]
fn a_compound_path_in_an_opacity_mask_keeps_a_style_of_its_own() {
    // GUARDS: the group of its parts' looks took no stroke, so the drawn look came in.
    let styles = dash_styles(&[("Thin", 2.0, 10.0), ("Wide", 8.0, 10.0)]);
    let parts = (dashed_line("Thin", 2.0, 20.0) + &dashed_line("Wide", 8.0, 70.0)).replace("%_", "");
    let look = dashed_line_look(8.0, 20.0) + &dashed_line_look(8.0, 70.0);
    let own = format!("u\n{look}\nU\n9 () XW\n*u\n{parts}*U\n1 (Wide) XW\n");
    for (art, stays) in [(own, true), (format!("*u\n{parts}*U\n"), false)] {
        let (masks, notes) = object_masks(&styles, &masked_by(&art));
        let live: Vec<bool> = masks.iter().map(|m| matches!(m.kind, NodeKind::Compound { .. })).collect();
        assert_eq!(live, [stays], "{masks:#?}");
        assert_eq!(notes, masked_looks_noted(0));
    }
}

/// A hidden group whose Transform makes a copy, with all its members hidden, comes in with the effect
/// over a member's drawn look where its own look holds the group and the copy in groups written as
/// shown, whatever the look has on `%_` lines beside them. A look without the copy stays.
#[test]
fn a_hidden_group_with_a_copy_opens_live_over_the_look_of_a_stroked_member() {
    // GUARDS: the shown groups in the look kept their members hidden, so the look drew nothing.
    let keys =
        "0.5 /Real (scaleH_Factor) ,\n0.5 /Real (scaleV_Factor) ,\n1 /Int (numCopies) ,\n1 /Bool (scaleLines) ,\n0 /Bool (transformPatterns) ,\n";
    let outline = tapered_outline();
    let part = |path: &kurbo::BezPath| {
        let art = drawn_as_operators(path).replace("0 1 1 0 1 0 0 Xa", "0 0 0 1 0 0 0 Xa");
        format!("0 Xw\nu\n1 Xw\n{art}U\n1 Xw\n")
    };
    let (copy, original) = (part(&about_center(&outline, &outline, 0.5, 0.0)), part(&outline));
    let both = copy + &original;
    let beside: String = format!("0 Xw\n{}1 Xw\n", drawn_as_operators(&outline)).lines().map(|l| format!("%_{l}\n")).collect();
    for (look, live) in [(both.clone() + &beside, true), (both, true), (original, false)] {
        let group = bent_group(&kurbo::BezPath::new()).replacen("U\n9 () XW\n", &format!("{look}U\n9 () XW\n"), 1);
        let file = native(&(tapered_and_bent_styles("Adobe Transform", keys) + &layer("Art", true, &format!("1 Xw\n{group}0 Xw\n"))));
        let (d, notes) = crate::ai_alone(&private(&file)).unwrap();
        let [group] = d.layers[0].children().unwrap().as_slice() else { panic!("{:#?}", d.layers) };
        assert_eq!((group.appearance.effects.len(), group.visible), (usize::from(live), false), "{notes:?} {group:#?}");
    }
}

/// Under a Transform that makes copies, a stroke with one centered width array is checked against
/// the look as without it: it takes one of the same checks, and widths unlike the look's keep the
/// look, however much the fill of the path and its copy paints.
#[test]
fn centered_widths_of_a_path_with_copies_are_checked_against_its_look() {
    // GUARDS: compared as copies alone, the widths took none of the strokes' checks.
    let chain = "(Chain Style Filter) 0 0 /Filter ,\n1 /Visible ,\n";
    let transform = "/BasicFilter :\n(Adobe Transform) 1 0 /Filter ,\n1 /Visible ,\n/Dictionary : /NotRecorded ,\n\
         10 /Real (moveH_Pts) ,\n1 /Int (numCopies) ,\n0 /Bool (scaleLines) ,\n0 /Bool (transformPatterns) ,\n; /Dict ;\n /Part ,\n";
    // A red fill under the stroke. A style of several strokes isn't read with a Transform.
    let conduit = "/BasicFilter :\n(Conduit Filter)";
    let fill = "/BasicFilter :\n(Fill Style Filter) 0 0 /Filter ,\n1 /Visible ,\n/Dictionary : /NotRecorded ,\n\
         /FillStyle : 0 O\n0 1 1 0 1 0 0 Xa\n0 1 Xd\n/Def ;\n (FillStyle) ,\n; /Dict ;\n /Part ,\n";
    let style = tapered_style(2.0, &TAPER, None).replace(chain, &format!("{chain}{transform}")).replace(conduit, &format!("{fill}{conduit}"));
    let moved = |path: kurbo::BezPath, x: f64| drawn_as_operators(&(kurbo::Affine::translate((x, 0.0)) * path));
    for (widths, live) in [(TAPER, 1), ([(0.0, 0.2), (1.0, 1.0)], 0)] {
        let stroke = vectorcraft_effects::stroke::line_outline(&aligned_dash_path(), &tapered_stroke(2.0, &widths), 2.0, 0.01);
        // The copy, under the path.
        let look: String = [10.0, 0.0]
            .map(|x| {
                let stroke = moved(stroke.clone(), x).replace("0 1 1 0 1 0 0 Xa", "0 0 0 1 0 0 0 Xa");
                format!("{}f\n{stroke}", moved(aligned_dash_path(), x))
            })
            .concat();
        crate::import::ai::DASH_CHECKS_MADE.set(0);
        let file = native(&(style.clone() + &layer("Art", true, &tapered_object(&look))));
        let (d, notes) = crate::ai_alone(&private(&file)).unwrap();
        assert_eq!((tapered_paths(&d).len(), crate::import::ai::DASH_CHECKS_MADE.get()), (live, 1), "{widths:?}: {notes:?}");
    }
}

/// What a black stroke `width` units wide with dashes `dash` draws round the characters of the type
/// `TILT` that [`dashed_type_file`] places, as look operators, with the characters as type before it.
fn dashed_type_look(width: f64, dash: Option<vectorcraft_doc::Dash>) -> String {
    use vectorcraft_color::{Color, Paint};
    use vectorcraft_doc::{LineCap, LineJoin, StrokeLayer};
    let glyphs = outlines_of(&vectorcraft_effects::outline_text(&plain_tilt()).unwrap());
    let mut stroke = StrokeLayer::new(Paint::solid(Color::BLACK), width);
    (stroke.cap, stroke.join, stroke.miter_limit, stroke.dash) = (LineCap::Butt, LineJoin::Miter, 10.0, dash);
    let outline = vectorcraft_effects::stroke::line_outline(&glyphs, &stroke, width, 0.01);
    assert!(!outline.elements().is_empty());
    format!("{LOOK_TYPE}{}", drawn_as_operators(&outline).replace("0 1 1 0 1 0 0 Xa", "0 0 0 1 0 0 0 Xa"))
}

/// The dashes of [`aligned_dash_style`].
fn aligned_dashes() -> Option<vectorcraft_doc::Dash> {
    Some(vectorcraft_doc::Dash { pattern: vec![6.0, 4.0], offset: 0.0, align_corners: true })
}

/// The editing copy of `before`, then the type `TILT` under [`aligned_dash_style`] with its stroke
/// `width` units wide, with the look `drawing`.
fn dashed_type_file(width: f64, before: &str, drawing: &str) -> String {
    file_with_dashed_type(width, &format!("{before}{}", dashed_type_object(drawing, false)))
}

/// The type `TILT` that [`file_with_dashed_type`] places, under [`aligned_dash_style`], with the look
/// `drawing`, half opaque when `faded`.
fn dashed_type_object(drawing: &str, faded: bool) -> String {
    let own: String = text_object(0).lines().map(|l| format!("%_{l}\n")).collect();
    let state = if faded { "0 0.5 0 0 0 Xy\n0 0 Xd\n6 () XW\n" } else { "9 () XW\n" };
    format!("0 Ae\nu\n{drawing}\nU\n{state}{own}1 (Dashed) XW\n")
}

/// The editing copy of `art` in one layer, with the type `TILT` for its [`dashed_type_object`] and
/// [`aligned_dash_style`] with its stroke `width` units wide.
fn file_with_dashed_type(width: f64, art: &str) -> String {
    let doc = unsplit_text_document(&[("TILT\r", 0, (8200.0, 8180.0), (0.0, 0.0), 0.0)]);
    let style = aligned_dash_style().replace("0 j 2 w", &format!("0 j {width} w"));
    native_with_text(&(style + &layer("Art", true, art)), &doc)
}

/// The objects in `within`: for each, whether it is type, and the dashes of its strokes.
fn dashes_of_type(within: &Node) -> Vec<(bool, Vec<vectorcraft_doc::Dash>)> {
    let dashes = |n: &Node| {
        let dash = |i: &vectorcraft_doc::AppearanceItem| if let vectorcraft_doc::AppearanceItem::Stroke(s) = i { s.dash.clone() } else { None };
        n.appearance.items.iter().filter_map(dash).collect()
    };
    within.children().unwrap().iter().map(|n| (matches!(n.kind, NodeKind::Text(_)), dashes(n))).collect()
}

/// Type under a style with dashes aligned to corners comes in as type with that stroke, editable,
/// where it draws as its drawn look once it is laid out. The look goes.
#[test]
fn type_with_dashes_aligned_to_corners_that_draws_as_its_look_comes_in_live() {
    crate::import::ai::DASH_CHECKS_MADE.set(0);
    let file = dashed_type_file(2.0, "", &dashed_type_look(2.0, aligned_dashes()));
    let (d, notes) = crate::ai_alone(&private(&file)).unwrap();
    assert_eq!(dashes_of_type(&d.layers[0]), [(true, vec![aligned_dashes().unwrap()])], "{notes:?}");
    assert_eq!(crate::import::ai::DASH_CHECKS_MADE.get(), 1);
}

/// So does type in a clipping group, over the clipping path. A half opaque look and its type leave no
/// group behind there.
#[test]
fn type_with_aligned_dashes_in_a_clipping_group_comes_in_live() {
    for (faded, opacity) in [(false, 1.0), (true, 0.5)] {
        let object = dashed_type_object(&dashed_type_look(2.0, aligned_dashes()), faded);
        let art = format!("0 Ae\nq\n10 10 m\n95 10 L\n95 95 L\n10 95 L\nh\nW\nn\n{object}Q\n");
        crate::import::ai::DASH_CHECKS_MADE.set(0);
        let (d, notes) = crate::ai_alone(&private(&file_with_dashed_type(2.0, &art))).unwrap();
        assert_eq!(crate::import::ai::DASH_CHECKS_MADE.get(), 1, "{faded}: {notes:?}");
        let [group] = d.layers[0].children().unwrap().as_slice() else { panic!("{faded}: {notes:?}") };
        assert!(matches!(group.kind, NodeKind::Group { clip: true, .. }), "{faded}: {group:#?}");
        assert_eq!(dashes_of_type(group), [(false, vec![]), (true, vec![aligned_dashes().unwrap()])], "{faded}: {notes:?}");
        let [path, text] = group.children().unwrap().as_slice() else { panic!("{faded}: {group:#?}") };
        assert!(path.is_clipping_path(), "{faded}: {path:?}");
        assert_eq!(text.opacity, opacity, "{faded}");
    }
}

/// Hidden type is compared with its look, hidden with it, as shown type is, and opens live and hidden.
/// A look that stays shows all that it draws once the type or the group of both is shown.
#[test]
fn hidden_type_with_aligned_dashes_is_checked_against_its_look() {
    // GUARDS: each object of a hidden look is hidden, so the look counted as empty and stayed so.
    fn members(n: &Node) -> Vec<bool> {
        n.children().into_iter().flatten().flat_map(|c| std::iter::once(c.visible).chain(members(c))).collect()
    }
    let unfitted = || aligned_dashes().map(|d| vectorcraft_doc::Dash { align_corners: false, ..d });
    for (dash, faded, live) in [(aligned_dashes(), false, true), (unfitted(), false, false), (unfitted(), true, false)] {
        let art = format!("1 Xw\n{}0 Xw\n", dashed_type_object(&dashed_type_look(2.0, dash), faded));
        crate::import::ai::DASH_CHECKS_MADE.set(0);
        let (d, notes) = crate::ai_alone(&private(&file_with_dashed_type(2.0, &art))).unwrap();
        assert_eq!(crate::import::ai::DASH_CHECKS_MADE.get(), 1, "{live} {faded}: {notes:?}");
        let layer = &d.layers[0];
        if live {
            assert_eq!(dashes_of_type(layer), [(true, vec![aligned_dashes().unwrap()])], "{notes:?}");
            assert!(!layer.children().unwrap()[0].visible, "{notes:?}");
            continue;
        }
        // The group of both hides them, or each is hidden itself.
        let (holder, visible) = if faded { (&*layer.children().unwrap()[0], true) } else { (&**layer, false) };
        assert_eq!(holder.visible, !faded, "{faded}: {notes:?}");
        assert_eq!(dashes_of_type(holder), [(false, vec![]), (true, vec![])], "{faded}: {notes:?}");
        let [look, text] = holder.children().unwrap().as_slice() else { panic!("{faded}: {holder:#?}") };
        assert_eq!((look.visible, text.visible), (visible, visible), "{faded}: {notes:?}");
        let members = members(look);
        assert!(!members.is_empty() && !members.contains(&false), "{faded}: {look:#?}");
    }
}

/// Where the look draws the dashes elsewhere (here, not fitted), the type stays plain over its drawn
/// look. So it does, without a check, where the stroke is too thin to compare.
#[test]
fn type_with_dashes_aligned_to_corners_that_draws_apart_from_its_look_keeps_it() {
    let unfitted = aligned_dashes().map(|d| vectorcraft_doc::Dash { align_corners: false, ..d });
    for (width, dash, made) in [(2.0, unfitted, 1), (0.4, aligned_dashes(), 0)] {
        let file = dashed_type_file(width, "", &dashed_type_look(width, dash));
        crate::import::ai::DASH_CHECKS_MADE.set(0);
        let (d, notes) = crate::ai_alone(&private(&file)).unwrap();
        assert_eq!(dashes_of_type(&d.layers[0]), [(false, vec![]), (true, vec![])], "{width}: {notes:?}");
        assert!(d.layers[0].children().unwrap()[0].visual_bounds().is_some(), "{width}: {notes:?}");
        assert_eq!(crate::import::ai::DASH_CHECKS_MADE.get(), made, "{width}");
    }
}

/// Type takes its check from the same limit as paths ([`crate::import::ai::MAX_DASH_CHECKS`]), after
/// all of the paths: with none left, type that would draw as its look keeps the look.
#[test]
fn type_with_dashes_aligned_to_corners_shares_the_checks_of_paths() {
    let limit = crate::import::ai::MAX_DASH_CHECKS;
    let own = "%_0 0 0 1 0 0 0 XA\n%_2 w\n%_20 80 m\n%_80 80 L\n%_80 30 L\n%_S\n";
    let path = format!("u\n{}\nU\n9 () XW\n{own}1 (Dashed) XW\n", aligned_dash_look(true));
    let look = dashed_type_look(2.0, aligned_dashes());
    for (paths, live) in [(limit - 1, true), (limit, false)] {
        let file = dashed_type_file(2.0, &path.repeat(paths), &look);
        crate::import::ai::DASH_CHECKS_MADE.set(0);
        let (d, notes) = crate::ai_alone(&private(&file)).unwrap();
        assert_eq!(dashed_paths(&d).len(), paths, "{notes:?}");
        let all = dashes_of_type(&d.layers[0]);
        let kept = [(false, vec![]), (true, vec![])];
        let opened = [(true, vec![aligned_dashes().unwrap()])];
        assert_eq!(&all[paths..], if live { opened.as_slice() } else { kept.as_slice() }, "{notes:?}");
        assert_eq!(crate::import::ai::DASH_CHECKS_MADE.get(), limit as u64);
    }
}

/// A text object of story `story` under [`aligned_dash_style`] with the look `drawing`, half opaque when
/// `faded`, as mask art has it: with an opacity mask of the art `mask` where that isn't empty.
fn dashed_in_mask(story: u32, drawing: &str, faded: bool, mask: &str) -> String {
    let state = if faded { "0 0.5 0 0 0 Xy\n0 0 Xd\n6 () XW\n" } else { "9 () XW\n" };
    let mask = match mask {
        "" => String::new(),
        art => format!("/ArtDictionary :\n/Mask :\nX=\n{art}X+\n(Art) ,\n1 /Bool (Clipping) ,\n; (AI9_Mask) ,\n;\n"),
    };
    format!("u\n{drawing}\nU\n{state}{}{mask}1 (Dashed) XW\n", text_object(story))
}

/// The art of each opacity mask in the document of a file with two stories `TILT` and a layer of `art`,
/// and how many strokes with aligned dashes its import checked against their looks.
fn dashed_masks(art: &str) -> (Vec<Arc<Node>>, u64) {
    let doc = unsplit_text_document(&[("TILT\r", 0, (8200.0, 8180.0), (0.0, 0.0), 0.0); 2]);
    let file = native_with_text(&(aligned_dash_style() + &layer("Art", true, art)), &doc);
    crate::import::ai::DASH_CHECKS_MADE.set(0);
    let (d, _) = crate::ai_alone(&private(&file)).unwrap();
    let mut masks = vec![];
    for l in &d.layers {
        vectorcraft_doc::swatches::walk_with_masks(l, &mut |n| masks.extend(n.extras().mask.as_deref().map(|m| m.art.clone())));
    }
    (masks, crate::import::ai::DASH_CHECKS_MADE.get())
}

/// What [`aligned_dash_style`] draws round the type `TILT`, and a look with the same dashes that aren't
/// fitted, each with whether the type opens live.
fn dashed_mask_looks() -> [(String, bool); 2] {
    let unfitted = aligned_dashes().map(|d| vectorcraft_doc::Dash { align_corners: false, ..d });
    [(dashed_type_look(2.0, aligned_dashes()), true), (dashed_type_look(2.0, unfitted), false)]
}

/// Checks that mask art `mask` is the type with its style live, the opacity `opacity` and no look, or
/// (`live` false) the plain type over its look.
fn assert_dashed_mask(mask: &Node, live: bool, opacity: f32) {
    if !live {
        assert_eq!(dashes_of_type(mask), [(false, vec![]), (true, vec![])], "{mask:#?}");
        return;
    }
    assert!(matches!(mask.kind, NodeKind::Text(_)), "{mask:#?}");
    assert_eq!(mask.opacity, opacity);
    let alone = Node::group(mask.id, vec![Arc::new(mask.clone())]);
    assert_eq!(dashes_of_type(&alone), [(true, vec![aligned_dashes().unwrap()])]);
}

/// Type with dashes aligned to corners in the opacity mask of an object or a group opens with its style
/// live, as the mask's art itself, where it draws as its look, and stays plain over the look where it
/// doesn't. A half opaque look gives the type its opacity.
#[test]
fn type_with_aligned_dashes_in_an_opacity_mask_is_compared_with_its_look() {
    for (drawing, live) in dashed_mask_looks() {
        for (faded, opacity) in [(false, 1.0), (true, 0.5)] {
            let object = masked_by(&dashed_in_mask(0, &drawing, faded, ""));
            let group = object.replacen(&square(20, 20), &format!("u\n{}\nU", square(20, 20)), 1);
            for art in [object, group] {
                let (masks, checks) = dashed_masks(&art);
                let [mask] = masks.as_slice() else { panic!("{masks:#?}") };
                assert_dashed_mask(mask, live, opacity);
                assert_eq!(checks, 1, "{live} {faded}");
            }
        }
    }
}

/// Type in a mask whose opaque look ends with a state block of its own opens live as the mask's art, with
/// the knockout that block gives: the one in force where it has no transparency (`Xy`), or the one set.
#[test]
fn type_with_aligned_dashes_in_an_opacity_mask_keeps_its_knockout() {
    use vectorcraft_doc::Knockout;
    for (state, knockout) in [("0 0 Xd\n6 () XW\n", Knockout::Off), ("0 1 0 1 0 Xy\n0 0 Xd\n6 () XW\n", Knockout::On)] {
        for (drawing, live) in dashed_mask_looks() {
            let art = dashed_in_mask(0, &drawing, false, "").replacen("9 () XW\n", state, 1);
            assert!(art.contains(state), "{art}");
            let (masks, checks) = dashed_masks(&masked_by(&art));
            let [mask] = masks.as_slice() else { panic!("{masks:#?}") };
            assert_dashed_mask(mask, live, 1.0);
            let text = if live { &**mask } else { &*mask.children().unwrap()[1] };
            assert_eq!((text.knockout, text.locked), (knockout, false), "{state} {live}");
            assert_eq!(checks, 1, "{state} {live}");
        }
    }
}

/// Type whose own state block sets a knockout, over a half opaque look whose block sets none, has none once
/// it is live as the mask's art: the transparency is the look's.
#[test]
fn type_with_aligned_dashes_takes_the_knockout_of_its_half_opaque_look() {
    let art = dashed_in_mask(0, &dashed_type_look(2.0, aligned_dashes()), false, "");
    let faded = art.replacen("9 () XW\n", "0 0.5 0 2 0 Xy\n0 0 Xd\n6 () XW\n", 1);
    let object = faded.replacen(&text_object(0), &format!("{}0 1 0 1 0 Xy\n", text_object(0)), 1);
    assert!(object.contains("0 0.5 0 2 0 Xy\n") && object.contains(";\n0 1 0 1 0 Xy\n"), "{object}");
    let (masks, _) = dashed_masks(&masked_by(&object));
    let [mask] = masks.as_slice() else { panic!("{masks:#?}") };
    assert_dashed_mask(mask, true, 0.5);
    assert_eq!(mask.knockout, vectorcraft_doc::Knockout::Neutral);
}

/// Locked type in a mask opens live and locked as the mask's art, and stays locked over a look that it
/// doesn't draw as. So does type with a half opaque look.
#[test]
fn locked_type_with_aligned_dashes_in_an_opacity_mask_stays_locked() {
    for (faded, opacity) in [(false, 1.0), (true, 0.5)] {
        let locked = |drawing: &str| format!("1 A\n{}0 A\n", dashed_in_mask(0, drawing, faded, ""));
        for (drawing, live) in dashed_mask_looks() {
            let (masks, checks) = dashed_masks(&masked_by(&locked(&drawing)));
            let [mask] = masks.as_slice() else { panic!("{masks:#?}") };
            assert_dashed_mask(mask, live, opacity);
            // Half opaque, the group of the look and the type has the lock.
            let holder = if live || faded { &**mask } else { &*mask.children().unwrap()[1] };
            assert!(holder.locked, "{live} {faded}: {mask:#?}");
            assert_eq!(checks, 1, "{live} {faded}");
        }
    }
}

/// Hidden type in a mask opens live and hidden, in the group that keeps it from being drawn.
#[test]
fn hidden_type_with_aligned_dashes_in_an_opacity_mask_stays_hidden() {
    let hidden = format!("1 Xw\n{}0 Xw\n", dashed_in_mask(0, &dashed_type_look(2.0, aligned_dashes()), false, ""));
    let (masks, checks) = dashed_masks(&masked_by(&hidden));
    let [mask] = masks.as_slice() else { panic!("{masks:#?}") };
    assert_eq!(dashes_of_type(mask), [(true, vec![aligned_dashes().unwrap()])]);
    assert!(mask.visible && !mask.children().unwrap()[0].visible, "{mask:#?}");
    assert_eq!(checks, 1);
}

/// Type with aligned dashes in the mask of such type in a mask is compared too, and the outer type keeps
/// its mask.
#[test]
fn type_with_aligned_dashes_in_a_mask_of_masked_type_is_compared_with_its_look() {
    let looks = dashed_mask_looks();
    for (outer, outer_live) in &looks {
        for (inner, inner_live) in &looks {
            let (masks, checks) = dashed_masks(&masked_by(&dashed_in_mask(0, outer, false, &dashed_in_mask(1, inner, false, ""))));
            let [outside, inside] = masks.as_slice() else { panic!("{masks:#?}") };
            assert_dashed_mask(outside, *outer_live, 1.0);
            assert_dashed_mask(inside, *inner_live, 1.0);
            assert_eq!(checks, 2, "{outer_live} {inner_live}");
        }
    }
}

/// The fills of a compound clipping path whose subpaths paint differently are a compound path of their
/// own, with a copy of a subpath's mask. The copy has the looks and the styles of its type with aligned
/// dashes: both masks come in alike, each with a check of its own, and their objects have ids of their own.
#[test]
fn type_with_aligned_dashes_in_a_copied_opacity_mask_is_compared_with_its_look() {
    let (a, b) = ("20 20 m\n20 60 L\n60 60 L\n60 20 L\n", "25 25 m\n25 55 L\n70 55 L\n70 25 L\n");
    let (red, blue) = ("0 1 1 0 1 0 0 Xa\n", "1 1 0 0 0 0 1 Xa\n");
    for (drawing, live) in dashed_mask_looks() {
        for (faded, opacity) in [(false, 1.0), (true, 0.5)] {
            let masked = masked_by(&dashed_in_mask(0, &drawing, faded, ""));
            let mask = masked.strip_prefix(&format!("{}\n", square(20, 20))).unwrap();
            let (masks, checks) = dashed_masks(&format!("0 Ae\nq\n*u\n{red}{a}h\nW\nf\n{mask}{blue}{b}h\nW\nf\n*U\n{red}{a}f\nQ\n"));
            let [one, other] = masks.as_slice() else { panic!("{masks:#?}") };
            assert_dashed_mask(one, live, opacity);
            assert_dashed_mask(other, live, opacity);
            assert_eq!(checks, 2, "{live} {faded}");
            let mut ids = vec![];
            masks.iter().for_each(|m| vectorcraft_doc::swatches::walk_with_masks(m, &mut |n| ids.push(n.id)));
            let count = ids.len();
            ids.sort_unstable();
            ids.dedup();
            assert_eq!(ids.len(), count, "{masks:#?}");
        }
    }
}

/// Hidden, locked type with aligned dashes and a half opaque look opens live in place of the group of
/// its look and the type, with that opacity, hidden and locked. A visibility variable binds the type.
#[test]
fn type_with_aligned_dashes_takes_the_place_of_the_group_with_its_look() {
    use vectorcraft_testkit::ai::{XmlValue, named, variable_library_data, xml_element, xml_node};
    let reference = "/XMLUIDREF : (type_x5F_1) ;";
    let attributes = [("trait", XmlValue::Str("visibility")), ("varName", XmlValue::Unicode("v_shown")), ("docRef", XmlValue::Raw(reference))];
    let declared = [xml_node(1, "variable", XmlValue::Str(""), &attributes, &[])];
    let set = xml_element("variableSet", &[("locked", "none")], &[xml_element("variables", &[], &declared)]);
    let library = variable_library_data(&xml_element("variableSets", &[], &[set]));
    let doc = unsplit_text_document(&[("TILT\r", 0, (8200.0, 8180.0), (0.0, 0.0), 0.0)]);
    let look = format!("0 Ae\nu\n{}\nU\n0 0.5 0 0 0 Xy\n0 0 Xd\n6 () XW\n", dashed_type_look(2.0, aligned_dashes()));
    let own: String = text_object(0).lines().map(|l| format!("%_{l}\n")).collect();
    let styled = format!("{look}1 Xw\n1 A\n{own}{}1 (Dashed) XW\n0 Xw\n0 A\n", named("type_x5F_1"));
    let file = native_with_text(&(library + &aligned_dash_style() + &layer("Art", true, &styled)), &doc);
    let (d, notes) = crate::ai_alone(&private(&file)).unwrap();
    assert_eq!(dashes_of_type(&d.layers[0]), [(true, vec![aligned_dashes().unwrap()])], "{notes:?}");
    let text = &d.layers[0].children().unwrap()[0];
    assert_eq!((text.opacity, text.visible, text.locked), (0.5, false, true), "{notes:?}");
    assert_eq!(d.variables.objects_of("v_shown"), [text.id], "{notes:?}");
}

/// Warped type that a text variable binds stays type with the effect live and keeps its binding,
/// though its live warp draws apart from its look.
#[test]
fn warped_type_bound_to_a_text_variable_stays_bound_type() {
    use vectorcraft_testkit::ai::{XmlValue, named, variable_library_data, xml_element, xml_node};
    let attributes =
        [("trait", XmlValue::Str("textcontent")), ("varName", XmlValue::Unicode("v_text")), ("docRef", XmlValue::Raw("/XMLUIDREF : (type_x5F_1) ;"))];
    let declared = [xml_node(1, "variable", XmlValue::Str(""), &attributes, &[])];
    let set = xml_element("variableSet", &[("locked", "none")], &[xml_element("variables", &[], &declared)]);
    let library = variable_library_data(&xml_element("variableSets", &[], &[set]));
    let drawing = "0 1 1 0 1 0 0 Xa\n54 56 m\n100 56 L\n100 80 L\n54 80 L\nf";
    let own: String = text_object(0).lines().map(|l| format!("%_{l}\n")).collect();
    let art = format!("u\n{drawing}\nU\n9 () XW\n{own}{}1 (Warped) XW\n", named("type_x5F_1"));
    let doc = text_document(&[("TILT\r", 0, (8200.0, 8180.0), (0.0, 0.0), 0.0)]);
    let file = native_with_text(&(library + &warped_style(40.0, WarpOn::Object) + &layer("Art", true, &art)), &doc);
    let (d, notes) = crate::ai_alone(&private(&file)).unwrap();
    assert_eq!(warped_texts(&d), [("TILT".to_string(), true)], "{notes:?}");
    assert!(!notes.iter().any(|w| w.starts_with(crate::import::ai::WARPED_TYPE_DRAWN)), "{notes:?}");
    let mut text = None;
    d.walk(|n| {
        if matches!(n.kind, NodeKind::Text(_)) {
            text = Some(n.id);
        }
    });
    assert_eq!(d.variables.objects_of("v_text"), [text.unwrap()], "{notes:?}");
}

/// `operators` as the page's content: a red fill of the same paths.
fn page_of(operators: &str) -> String {
    let mut page = String::from("1 0 0 setrgbcolor\n");
    for line in operators.lines() {
        let (args, op) = line.rsplit_once(' ').unwrap_or(("", line));
        let op = match op {
            "m" => "moveto",
            "L" => "lineto",
            "C" => "curveto",
            "f" => "closepath fill",
            _ => continue,
        };
        page += &format!("{args} {op}\n");
    }
    page
}

/// Warped type that opens as its look is compared with the page again, as other art is.
#[test]
fn warped_type_that_comes_in_as_its_look_is_held_to_the_page() {
    let drawing = "0 1 1 0 1 0 0 Xa\n54 56 m\n100 56 L\n100 80 L\n54 80 L\nf";
    let art = warped_file(&warped_style(40.0, WarpOn::Object), "TILT\r", 1, drawing);
    let same = import(&eps(&page_of(drawing), &art)).unwrap();
    assert_eq!(warped_texts(&same.document), [], "{:?}", same.warnings);
    assert!(same.warnings.iter().any(|w| w.starts_with(crate::import::ai::WARPED_TYPE_DRAWN)), "{:?}", same.warnings);
    assert!(!same.warnings.iter().any(|w| w.contains("drew differently")), "{:?}", same.warnings);
    // A page that paints only part of the look's box: the box is compared, not left out.
    let other = page_of("60 60 m\n90 60 L\n90 75 L\n60 75 L\nf");
    let differs = import(&eps(&other, &art)).map(|r| r.warnings).unwrap_or_else(|why| vec![why.to_string()]);
    assert!(differs.iter().any(|w| w.contains("differs from the page") || w.contains("drew differently")), "{differs:?}");
}

/// Warped type spends the page's share of the budget one object after another: with enough of them
/// the later ones open as their looks, though each draws close enough on its own.
#[test]
fn warped_type_shares_the_page_budget() {
    let look = plain_warped_look();
    let style = warped_style(40.0, WarpOn::Object);
    let art = warped_file(&style, "TILT\r", 12, &look);
    let (d, notes) = crate::ai_alone(&private(&art)).unwrap();
    assert_eq!(warped_texts(&d).len(), 12, "{notes:?}");
    // The look draws a small square more than the live warp does.
    let art = warped_file(&style, "TILT\r", 12, &format!("{look}0 1 1 0 1 0 0 Xa\n2 2 m\n3.5 2 L\n3.5 3.5 L\n2 3.5 L\nf"));
    let (d, notes) = crate::ai_alone(&private(&art)).unwrap();
    let live = warped_texts(&d).len();
    assert!(live > 0 && live < 12, "{live}: {notes:?}");
    assert!(notes.iter().any(|w| w == &format!("{}: {}", crate::import::ai::WARPED_TYPE_DRAWN, 12 - live)), "{live}: {notes:?}");
}

/// Envelopes and warped type share one count of checks: past it, warped type that would pass opens
/// as its look.
#[test]
fn warped_type_past_the_envelopes_checks_comes_in_as_its_look() {
    let hidden = |s: &str| -> String { s.lines().map(|l| format!("%_{l}\n")).collect() };
    let rect = "20 5 m\n20 95 L\n80 95 L\n80 5 L\n20 5 L\n";
    let corner = |x: f64, y: f64, nx: f64, ny: f64, px: f64, py: f64| format!("[0.8 1 {x} {y} {nx} {ny} 1 {px} {py} 1] /N X#\n");
    let mesh = format!(
        "/Mesh X!\n2 /Version X#\n/Cartesian /Type X#\n[1 1] /Size X#\n/Data X#\n/DeviceGray /CS X#\n[0 0] /P X#\n{}{}{}{}/E X#\n/End X!\n",
        corner(20.0, 5.0, 20.0, 35.0, 40.0, 5.0),
        corner(20.0, 95.0, 40.0, 95.0, 20.0, 65.0),
        corner(80.0, 95.0, 80.0, 65.0, 60.0, 95.0),
        corner(80.0, 5.0, 60.0, 5.0, 80.0, 35.0),
    );
    let red = "0 1 1 0 1 0 0 Xa\n";
    let envelope = format!(
        "{}%_/ArtDictionary :\n%_131073 /Int (AIDeformOptionsKey) ,\n%_50 /Int (AIDeformFidelityKey) ,\n%_0 /Bool (AIDeformEditModeKey) ,\n%_X=\n{}%_X+\n%_ (AIDeformArtKey) ,\n%_2 /Int (AIDeformStyle) ,\n%_;\n%_\nu\n{red}{rect}f\nU\n(Adobe Deform Plugin) 1 0 0 XP\n",
        hidden(&format!("u\n{mesh}U\n")),
        hidden(&format!("u\n{red}{rect}f\nU\n")),
    );
    let look = format!("u\n{}\nU\n9 () XW\n", plain_warped_look());
    let own: String = text_object(0).lines().map(|l| format!("%_{l}\n")).collect();
    let doc = text_document(&[("TILT\r", 0, (8200.0, 8180.0), (0.0, 0.0), 0.0)]);
    let file = |envelopes: usize| {
        let body = format!("{}{look}{own}1 (Warped) XW\n", envelope.repeat(envelopes));
        native_with_text(&(warped_style(40.0, WarpOn::Object) + &layer("Art", true, &body)), &doc)
    };
    let (d, notes) = crate::ai_alone(&private(&file(1))).unwrap();
    assert_eq!(warped_texts(&d).len(), 1, "{notes:?}");
    let (d, notes) = crate::ai_alone(&private(&file(crate::import::ai::MAX_CHECKED))).unwrap();
    assert_eq!(warped_texts(&d), [], "{notes:?}");
    assert!(notes.iter().any(|w| w == &format!("{}: 1", crate::import::ai::WARPED_TYPE_DRAWN)), "{notes:?}");
}

#[test]
fn warped_type_with_a_look_that_draws_nothing_stays_type() {
    // The look only held the type, which the slot's text object replaces, or a path that paints
    // nothing: there is no art to stand in.
    for drawing in ["", LOOK_TYPE, "54 56 m\n100 56 L\n100 80 L\n54 80 L\nn"] {
        let art = warped_file(&warped_style(40.0, WarpOn::Object), "TILT\r", 1, drawing);
        let (d, notes) = crate::ai_alone(&private(&art)).unwrap();
        assert_eq!(warped_texts(&d), [("TILT".to_string(), true)], "{notes:?}");
        assert!(!notes.iter().any(|w| w.starts_with(crate::import::ai::WARPED_TYPE_DRAWN)), "{notes:?}");
    }
}

/// A look that draws type as well as art is missing the type once the slot's text object takes it,
/// so it can't stand in: the object stays type, and its letters stay on the page.
#[test]
fn warped_type_whose_look_also_draws_type_stays_type() {
    let drawing = format!("{LOOK_TYPE}0 1 1 0 1 0 0 Xa\n54 56 m\n100 56 L\n100 80 L\n54 80 L\nf");
    let art = warped_file(&warped_style(40.0, WarpOn::Fill), "TILT\r", 1, &drawing);
    let (d, notes) = crate::ai_alone(&private(&art)).unwrap();
    assert_eq!(warped_texts(&d), [("TILT".to_string(), true)], "{notes:?}");
    assert!(!notes.iter().any(|w| w.starts_with(crate::import::ai::WARPED_TYPE_DRAWN)), "{notes:?}");
}

/// A look with an object that wasn't read makes the file open from its page: the look isn't used.
#[test]
fn warped_type_whose_look_holds_an_unread_object_opens_from_the_page() {
    let drawing = "0 1 1 0 1 0 0 Xa\n54 56 m\n100 56 L\n100 80 L\n54 80 L\nf\nfrobnicate";
    let art = warped_file(&warped_style(40.0, WarpOn::Object), "TILT\r", 1, drawing);
    let page = page_of("54 56 m\n100 56 L\n100 80 L\n54 80 L\nf");
    let r = import(&eps(&page, &art)).unwrap();
    assert_eq!(warped_texts(&r.document), [], "{:?}", r.warnings);
    assert!(!r.warnings.iter().any(|w| w.starts_with(crate::import::ai::WARPED_TYPE_DRAWN)), "{:?}", r.warnings);
    assert!(r.warnings.iter().any(|w| w.contains("weren't read")), "{:?}", r.warnings);
}

/// Warped frames of threaded type stay type, and stay one thread, whatever their looks draw.
#[test]
fn warped_threaded_type_stays_threaded() {
    let frames = [
        format!("<< /0 << /0 [ 0 0 ] /1 << /0 [ {} ] >> /2 << /0 1 >> >> >>", canvas_rect(10.0, 60.0, 40.0, 80.0)),
        format!("<< /0 << /0 [ 0 0 ] /1 << /0 [ {} ] >> /2 << /0 1 >> >> >>", canvas_rect(50.0, 60.0, 80.0, 80.0)),
    ];
    let doc = document_of(&frames, &[story("A story in two frames\\r", &[0, 1], "/0 0", "/1 10.0")]);
    let body: String = (0..2)
        .map(|frame| {
            let own: String = frame_object(0, frame).lines().map(|l| format!("%_{l}\n")).collect();
            format!("u\n0 1 1 0 1 0 0 Xa\n2 2 m\n9 2 L\n9 9 L\n2 9 L\nf\nU\n9 () XW\n{own}1 (Warped) XW\n")
        })
        .collect();
    let art = native_with_text(&(warped_style(40.0, WarpOn::Object) + &layer("Art", true, &body)), &doc);
    let (d, notes) = crate::ai_alone(&private(&art)).unwrap();
    assert_eq!(d.text_threads.len(), 1, "{notes:?}");
    assert_eq!(warped_texts(&d).len(), 2, "{notes:?}");
    assert!(!notes.iter().any(|w| w.starts_with(crate::import::ai::WARPED_TYPE_DRAWN)), "{notes:?}");
}

/// An art style section with style `Add`: Effect › Pathfinder › Add in the object's chain, over a
/// fill and stroke that paint nothing.
fn pathfinder_add_style() -> String {
    let basic = |name: &str, body: &str| {
        format!("/BasicFilter :\n({name}) 0 0 /Filter ,\n1 /Visible ,\n/Dictionary : /NotRecorded ,\n{body}; /Dict ;\n /Part ,\n")
    };
    let compound = |name: &str, kids: &[String]| format!("/CompoundFilter :\n({name}) 0 0 /Filter ,\n1 /Visible ,\n{};\n /Part ,\n", kids.concat());
    let add = basic(
        "Adobe Pathfinder",
        "0 /Bool (RemovePoints) ,\n0.5 /Real (Mix) ,\n1 /Bool (ConvertCustom) ,\n0 /Int (Command) ,\n1 /Real (TrapMaxTint) ,\n1 /Real (TrapAspect) ,\n\
         0.4 /Real (TrapTint) ,\n0.25 /Real (TrapThickness) ,\n0 /Bool (TrapReverse) ,\n10 /Real (Precision) ,\n0 /Bool (TrapConvertCustom) ,\n\
         0.05 /Real (TrapTintTolerance) ,\n1 /Bool (ExtractUnpainted) ,\n",
    );
    let stack = compound(
        "Stack Style Filter",
        &[
            basic("Stroke Style Filter", "/StrokeStyle : 0 1 0 0 0 Xy\n0 0 Xd\n/Def ;\n (StrokeStyle) ,\n"),
            basic("Conduit Filter", ""),
            basic("Fill Style Filter", "/FillStyle : 0 1 0 0 0 Xy\n0 0 Xd\n/Def ;\n (FillStyle) ,\n"),
        ],
    );
    format!("%AI9_BeginArtStyles\n/KnownStyle :\n(Add) /Name ,\n/ActiveStyle :\n{}%AI9_EndArtStyles\n", compound("Chain Style Filter", &[add, stack]))
}

#[test]
fn type_in_a_group_with_a_pathfinder_effect_stays_type() {
    // GUARDS: the group's style was not read, and the group came in as its drawn look, the type's
    // outlines and the square, which can't be retyped.
    let doc = text_document(&[("Hi\r", 0, (8200.0, 8180.0), (0.0, 0.0), 0.0)]);
    // The look: the square, and the area round where the type lies (its anchor is at (58.5, 61.5)),
    // in the square's yellow.
    let drawing = "0 0 1 0 k\n54 56 m\n100 56 L\n100 80 L\n54 80 L\nf";
    let look = format!("u\n{}\n{drawing}\nU\n9 () XW\n", square(10, 10));
    let own: String = format!("0 Ae\nu\n{}{}\nU\n", text_object(0), square(10, 10)).lines().map(|l| format!("%_{l}\n")).collect();
    let art = native_with_text(&(pathfinder_add_style() + &layer("Art", true, &format!("{look}{own}1 (Add) XW\n"))), &doc);
    let check = |d: &Document, notes: &[String]| {
        assert_eq!(kinds(&d.layers[0]), ["group[2]"], "{notes:?}");
        let group = &d.layers[0].children().unwrap()[0];
        let mut kinds = kinds(group);
        kinds.sort_unstable();
        assert_eq!(kinds, ["path", "text"], "{notes:?}");
        assert_eq!(text_of(group).iter().map(|t| t.plain_text()).collect::<Vec<_>>(), ["Hi"]);
        let effects: Vec<_> = group.appearance.effects.iter().map(|e| e.id.as_str()).collect();
        assert_eq!(effects, ["pathfinder.add"], "{notes:?}");
        assert!(!notes.iter().any(|w| w.contains("drawn look")), "{notes:?}");
    };
    let (d, notes) = crate::ai_alone(&private(&art)).unwrap();
    check(&d, &notes);
    let page = format!("{}\n0 0 1 0 setcmykcolor 54 56 moveto 100 56 lineto 100 80 lineto 54 80 lineto closepath fill", page_square(10, 10));
    let r = import(&eps(&page, &art)).unwrap();
    check(&r.document, &r.warnings);
}

/// A layer holding `before`, then a group whose own style isn't read: its drawn look (`inner` and a
/// square) and its contents on `%_` lines. The document it opens as, with the styles `Add`
/// ([`pathfinder_add_style`]) and `Bent` (with an effect the reader doesn't know), and the story
/// Bang (0).
fn open_in_unread_group(before: &str, inner: &str) -> (Document, Vec<String>) {
    let doc = text_document(&[("Bang\r", 0, (8200.0, 8180.0), (0.0, 0.0), 0.0)]);
    let styles =
        pathfinder_add_style().replace("%AI9_EndArtStyles\n", "") + &whole_object_style("Made Up Effect", "").replace("%AI9_BeginArtStyles\n", "");
    let contents = on_comment_lines(&format!("0 Ae\nu\n{}{}\nU\n", text_object(0), square(10, 10)));
    let body = format!("{before}u\n{inner}{}\nU\n9 () XW\n{contents}1 (Bent) XW\n", square(10, 10));
    crate::ai_alone(&private(&native_with_text(&(styles + &layer("Art", true, &body)), &doc))).unwrap()
}

/// `lines` as `%_` lines.
fn on_comment_lines(lines: &str) -> String {
    lines.lines().map(|l| format!("%_{l}\n")).collect()
}

/// The words of each text object in `d`, and its number of paths.
fn words_and_paths(d: &Document) -> (Vec<String>, usize) {
    let (mut words, mut paths) = (vec![], 0);
    d.walk(|n| match &n.kind {
        NodeKind::Text(t) => words.push(t.plain_text()),
        NodeKind::Path { .. } => paths += 1,
        _ => {}
    });
    (words, paths)
}

/// The words of the text objects directly in `n`.
fn words_in(n: &Node) -> Vec<String> {
    text_of(n).iter().map(|t| t.plain_text()).collect()
}

#[test]
fn type_with_an_unread_style_stays_in_a_group_with_an_unread_style() {
    // GUARDS: the type was taken for a copy on `%_` lines and removed when the drawn look of the
    // group around it stayed, so the words were lost.
    let copy = "/AI11Text :\n1 /FreeUndo ,\n0 /FrameIndex ,\n0 /StoryIndex ,\n;\n";
    let drawing = "0 0 1 0 k\n54 56 m\n100 56 L\n100 80 L\n54 80 L\nf\n";
    let own = on_comment_lines(&text_object(0));
    // The type in place of a look of nothing else, over what else its look draws, and in a group
    // with its look that has the transparency.
    for (look, state, paths) in [(copy.to_string(), "", 1), (format!("{copy}{drawing}"), "", 2), (format!("{copy}{drawing}"), "0 0.5 0 0 0 Xy\n", 2)]
    {
        let styled = format!("u\n{look}U\n{state}0 0 Xd\n6 () XW\n{own}1 (Bent) XW\n");
        let (d, notes) = open_in_unread_group("", &styled);
        assert_eq!(words_and_paths(&d), (vec!["Bang".to_string()], paths), "{styled} {notes:?}");
        // Only the type whose look was nothing but its copy lost that look.
        let noted = notes.iter().any(|w| w == crate::import::ai::TYPE_STYLE_UNREAD);
        assert_eq!(noted, look == copy, "{styled} {notes:?}");
        let mut half = 0;
        d.walk(|n| half += usize::from((n.opacity - 0.5).abs() < 1e-6 && words_in(n) == ["Bang"]));
        assert_eq!(half, usize::from(!state.is_empty()), "the group of the look and the type has the transparency: {notes:?}");
        // The same story written plainly too: the copy on `%_` lines still goes.
        let (d, notes) = open_in_unread_group(&text_object(0), &styled);
        assert_eq!(words_and_paths(&d), (vec!["Bang".to_string()], paths), "{styled} {notes:?}");
        assert!(matches!(d.layers[0].children().unwrap()[0].kind, NodeKind::Text(_)), "the plain one stays: {notes:?}");
    }
}

#[test]
fn a_group_with_its_style_keeps_its_contents_in_a_group_with_an_unread_style() {
    // GUARDS: the inner group came in with its style and empty: its contents, on `%_` lines, were
    // removed as copies with those of the group around it.
    // Its type plain, and type with a look and a style of its own that isn't read, all on `%_` lines.
    let plain = text_object(0);
    let unread =
        format!("u\n/AI11Text :\n1 /FreeUndo ,\n0 /FrameIndex ,\n0 /StoryIndex ,\n;\n{}\nU\n0 0 Xd\n6 () XW\n{plain}1 (Bent) XW\n", square(50, 50));
    for (own, paths, want) in [(plain, 2, vec!["path", "text"]), (unread, 3, vec!["group[1]", "path", "text"])] {
        let contents = on_comment_lines(&format!("0 Ae\nu\n{own}{}\nU\n", square(30, 30)));
        let styled = format!("u\n{}\nU\n9 () XW\n{contents}1 (Add) XW\n", square(30, 30));
        let (d, notes) = open_in_unread_group("", &styled);
        assert_eq!(words_and_paths(&d), (vec!["Bang".to_string()], paths), "{own} {notes:?}");
        let mut added = vec![];
        d.walk(|n| {
            if n.appearance.effects.iter().any(|e| e.id == "pathfinder.add") {
                let mut held = kinds(n);
                held.sort_unstable();
                added.push(held);
            }
        });
        assert_eq!(added, [want], "{own} {notes:?}");
    }
}

/// An art style section with style `Bent`: a blue fill over the characters, and effect `name`, its
/// dictionary holding `keys`, on the whole object.
fn whole_object_style(name: &str, keys: &str) -> String {
    let basic = |name: &str, body: &str| {
        format!("/BasicFilter :\n({name}) 0 0 /Filter ,\n1 /Visible ,\n/Dictionary : /NotRecorded ,\n{body}; /Dict ;\n /Part ,\n")
    };
    let compound = |name: &str, kids: &[String]| format!("/CompoundFilter :\n({name}) 0 0 /Filter ,\n1 /Visible ,\n{};\n /Part ,\n", kids.concat());
    let fill = basic("Fill Style Filter", "/FillStyle : 0 O\n0 0 0 0 0 0 1 Xa\n0 1 Xd\n/Def ;\n (FillStyle) ,\n");
    let stack = compound("Stack Style Filter", &[fill, basic("Conduit Filter", "")]);
    let root = compound("Chain Style Filter", &[stack, basic(name, keys)]);
    format!("%AI9_BeginArtStyles\n/KnownStyle :\n(Bent) /Name ,\n/ActiveStyle :\n{root}%AI9_EndArtStyles\n")
}

#[test]
fn type_with_a_distort_effect_comes_in_as_type_with_it_live() {
    // GUARDS: Free Distort, Pucker & Bloat, Twist, Zig Zag and Tweak weren't read, and type with them came in
    // without its art style, the style's drawing beside it as paths.
    use serde_json::json;
    let doc = text_document(&[("Bang\r", 0, (8200.0, 8180.0), (0.0, 0.0), 0.0)]);
    let drawing = "0 0 1 0 k\n54 56 m\n100 56 L\n100 80 L\n54 80 L\nf";
    let look = format!("u\n/AI11Text :\n1 /FreeUndo ,\n0 /FrameIndex ,\n0 /StoryIndex ,\n;\n{drawing}\nU\n9 () XW\n");
    let own: String = text_object(0).lines().map(|l| format!("%_{l}\n")).collect();
    let open = |name: &str, keys: &str| {
        let art = native_with_text(&(whole_object_style(name, keys) + &layer("Art", true, &format!("{look}{own}1 (Bent) XW\n"))), &doc);
        let (d, _) = crate::ai_alone(&private(&art)).unwrap();
        let (mut texts, mut paths) = (vec![], 0);
        d.walk(|n| match &n.kind {
            NodeKind::Text(t) => texts.push((t.plain_text(), n.appearance.effects.clone())),
            NodeKind::Path { .. } => paths += 1,
            _ => {}
        });
        (texts, paths)
    };
    for (name, keys, id, param, want) in [
        ("Adobe Twirl", "45 /Real (angle) ,\n", "distort.twist", "angle", json!(45.0)),
        (
            "Adobe Transform",
            "5 /Real (moveH_Pts) ,\n-7 /Real (moveV_Pts) ,\n0 /Bool (transformPatterns) ,\n",
            "distort.transform",
            "moveV",
            json!(7.0),
        ),
        (
            "Adobe Scribble and Tweak",
            "30 /Real (horz) ,\n20 /Real (vert) ,\n0 /Bool (anch) ,\n0 /Bool (in) ,\n0 /Bool (out) ,\n",
            "distort.tweak",
            "h",
            json!(30.0),
        ),
        ("Adobe Punk and Bloat", "-50 /Real (d_factor) ,\n", "distort.puckerBloat", "amount", json!(-50.0)),
        ("Adobe Zigzag", "3 /Real (amount) ,\n1 /Real (absoluteness) ,\n7 /Real (ridges) ,\n", "distort.zigZag", "ridges", json!(7)),
        ("Adobe Free Distort", "", "distort.freeDistort", "corners", json!([[0.0, 0.0], [1.0, 0.0], [1.0, 1.0], [0.0, 1.0]])),
    ] {
        let (texts, paths) = open(name, keys);
        let [(text, effects)] = texts.as_slice() else { panic!("{name}: {texts:?}") };
        assert_eq!((text.as_str(), paths), ("Bang", 0), "{name}");
        let [e] = effects.as_slice() else { panic!("{name}: {effects:?}") };
        assert_eq!((e.id.as_str(), &e.params[param]), (id, &want), "{name}");
    }
    // An angle that isn't a number: the drawing as paths, and no effect on the type.
    let (texts, paths) = open("Adobe Twirl", "NaN /Real (angle) ,\n");
    assert_eq!(paths, 1, "{texts:?}");
    assert_eq!(texts.len(), 1, "{texts:?}");
    assert!(texts.iter().all(|(_, effects)| effects.is_empty()), "{texts:?}");
}

#[test]
fn type_with_convert_to_shape_comes_in_as_type_with_it_live() {
    // GUARDS: `Adobe Shape Effects` wasn't read, and type with it came in without its art style,
    // the style's drawing beside it as paths.
    let shape = "/BasicFilter :\n(Adobe Shape Effects) 1 0 /Filter ,\n1 /Visible ,\n/Dictionary : /NotRecorded ,\n\
        (RoundedRectangle) /UnicodeString (DisplayString) ,\n1 /Int (Shape) ,\n0 /Real (Absolute) ,\n4 /Real (RelWidth) ,\n\
        2 /Real (RelHeight) ,\n3 /Real (CornerRadius) ,\n; /Dict ;\n /Part ,\n";
    let stack = "/CompoundFilter :\n(Stack Style Filter) 0 0 /Filter ,\n1 /Visible ,\n/BasicFilter :\n(Fill Style Filter) 0 0 /Filter ,\n1 /Visible ,\n\
        /Dictionary : /NotRecorded ,\n/FillStyle : 0 O\n0 0 0 0 0 0 1 Xa\n0 1 Xd\n/Def ;\n (FillStyle) ,\n; /Dict ;\n /Part ,\n\
        /BasicFilter :\n(Conduit Filter) 0 0 /Filter ,\n1 /Visible ,\n;\n /Part ,\n;\n /Part ,\n";
    let styles = format!(
        "%AI9_BeginArtStyles\n/KnownStyle :\n(Boxed) /Name ,\n/ActiveStyle :\n/CompoundFilter :\n(Chain Style Filter) 0 0 /Filter ,\n1 /Visible ,\n\
        {shape}{stack};\n /Part ,\n%AI9_EndArtStyles\n"
    );
    let doc = text_document(&[("Bang\r", 0, (8200.0, 8180.0), (0.0, 0.0), 0.0)]);
    let drawing = "0 0 1 0 k\n54 56 m\n100 56 L\n100 80 L\n54 80 L\nf";
    let look = format!("u\n/AI11Text :\n1 /FreeUndo ,\n0 /FrameIndex ,\n0 /StoryIndex ,\n;\n{drawing}\nU\n9 () XW\n");
    let own: String = text_object(0).lines().map(|l| format!("%_{l}\n")).collect();
    let art = native_with_text(&(styles + &layer("Art", true, &format!("{look}{own}1 (Boxed) XW\n"))), &doc);
    let (d, notes) = crate::ai_alone(&private(&art)).unwrap();
    let (mut texts, mut paths) = (vec![], 0);
    d.walk(|n| match &n.kind {
        NodeKind::Text(t) => texts.push((t.plain_text(), n.appearance.effects.clone())),
        NodeKind::Path { .. } => paths += 1,
        _ => {}
    });
    let [(text, effects)] = texts.as_slice() else { panic!("{texts:?} {notes:?}") };
    assert_eq!((text.as_str(), paths), ("Bang", 0), "{notes:?}");
    let [e] = effects.as_slice() else { panic!("{effects:?}") };
    assert_eq!(
        (e.id.as_str(), &e.params),
        (
            "convertToShape.roundedRectangle",
            &serde_json::json!({"relative": true, "extraW": 8.0, "extraH": 4.0, "width": 36.0, "height": 36.0, "radius": 3.0})
        )
    );
}

#[test]
fn type_with_a_variable_width_stroke_keeps_it_live() {
    // GUARDS: other objects with a variable-width stroke come in as their drawn look; type keeps the
    // stroke, since its drawn look can't be retyped.
    use vectorcraft_doc::AppearanceItem;
    let doc = text_document(&[("Bang\r", 0, (8200.0, 8180.0), (0.0, 0.0), 0.0)]);
    let style = "%AI9_BeginArtStyles\n/KnownStyle :\n(Tapered) /Name ,\n/ActiveStyle :\n/CompoundFilter :\n(Chain Style Filter) 0 0 /Filter ,\n1 /Visible ,\n\
        /CompoundFilter :\n(Stack Style Filter) 0 0 /Filter ,\n1 /Visible ,\n/BasicFilter :\n(Stroke Style Filter) 0 0 /Filter ,\n1 /Visible ,\n\
        2 /FillOrStroke ,\n/Dictionary : /NotRecorded ,\n/StrokeStyle : 0 R\n0 0 0 1 0 0 0 XA\n0 J 0 j 2 w 10 M []0 d\n0 XR\n1 0 Xd\n/Def ;\n (StrokeStyle) ,\n\
        /Dictionary : /NotRecorded ,\n/Array :\n0 /Real ,\n0.5 /Real ,\n1 /Real ,\n; (BSVariableWidthTValuesArray) ,\n\
        /Array :\n0 /Real ,\n1 /Real ,\n0 /Real ,\n; (BSCenteredWidthsArray) ,\n; (kAIBeautifulStrokesParamsDictKey) ,\n; /Dict ;\n /Part ,\n\
        /BasicFilter :\n(Conduit Filter) 0 0 /Filter ,\n1 /Visible ,\n;\n /Part ,\n;\n /Part ,\n;\n%AI9_EndArtStyles\n";
    let drawing = "0 0 0 1 k\n54 56 m\n100 56 L\n100 80 L\n54 80 L\nf";
    let look = format!("u\n/AI11Text :\n1 /FreeUndo ,\n0 /FrameIndex ,\n0 /StoryIndex ,\n;\n{drawing}\nU\n9 () XW\n");
    let own: String = text_object(0).lines().map(|l| format!("%_{l}\n")).collect();
    let art = native_with_text(&(style.to_string() + &layer("Art", true, &format!("{look}{own}1 (Tapered) XW\n"))), &doc);
    let (d, notes) = crate::ai_alone(&private(&art)).unwrap();
    let mut texts = vec![];
    d.walk(|n| {
        if let NodeKind::Text(t) = &n.kind {
            texts.push((t.plain_text(), n.appearance.clone()));
        }
    });
    let [(text, a)] = texts.as_slice() else { panic!("{texts:?} {notes:?}") };
    assert_eq!(text, "Bang");
    let [AppearanceItem::Stroke(stroke)] = a.items.as_slice() else { panic!("{a:?}") };
    assert_eq!(stroke.profile.as_ref().map(|p| p.points.clone()), Some(vec![(0.0, 0.0, 0.0), (0.5, 1.0, 1.0), (1.0, 0.0, 0.0)]));
    assert!(!notes.iter().any(|w| w.contains("drawn look")), "{notes:?}");
}

#[test]
fn point_type_without_a_matrix_is_placed_by_its_layout() {
    // GUARDS: Illustrator 24 leaves an unturned, unscaled point type's matrix out of its frame; such
    // stories weren't read, and the type was left out.
    let with = text_document(&[("Hi there\r", 0, (8200.0, 8180.0), (0.0, 0.0), 0.0)]);
    let without = with.replace("/2 << /2 [ 1 0 0 1 0 0 ] >>", "/2 << >>");
    assert_ne!(with, without);
    let place = |doc: &str| {
        let art = native_with_text(&layer("Spare", false, &text_object(0)), doc);
        let (d, notes) = crate::ai_alone(&private(&art)).unwrap();
        let texts = text_of(&d.layers[0]);
        assert_eq!(texts.len(), 1, "{notes:?}");
        (texts[0].plain_text(), texts[0].xf)
    };
    assert_eq!(place(&without), place(&with));
}

/// A placed file is put where its matrix takes the canvas point of art space's origin (the
/// centre of `%AI3_TemplateBox` on the canvas); many files put it at the corner of the box it is
/// written with instead. When the layers don't draw as the page with the first, the second is
/// tried.
#[test]
fn a_placed_file_at_its_boxs_corner_matches_the_page() {
    // A 2 × 2 preview of half-transparent black (premultiplied ARGB), of a file whose box is
    // 8000 8000 8040 8040 on the canvas: 40 × 40 units, which the matrix takes to (30, 70)–(70,
    // 30) in art space, a square at (30, 30)–(70, 70) on the 100 × 100 page. The template box's
    // canvas point (8091.5, 8241.5) would put it off the page.
    let pixel = "\x7f\0\0\0";
    let place = format!(
        "%AI5_BeginPlace\n%%FileType: 1\n[1 0 0 -1 -7970 8070] 8000 8000 8040 8040 4 4 0\n(photo.png)`\n\
         %AI26_BeginPlacedObjectPreview\n2 2 8 32 17 {}\n%AI26_EndPlacedObjectPreview\n~\n%AI5_EndPlace\n",
        pixel.repeat(4)
    );
    let data = native(&layer("Jig", true, &place)).replace("%AI5_NumLayers", "%AI3_TemplateBox: 100 50 100 50\n%AI5_NumLayers");
    // The page: the square in 50% grey, as the PDF part draws the image.
    let mut page = Document::new(100.0, 100.0);
    let id = page.alloc_id();
    let path = craft_geom::shapes::rectangle(craft_geom::Rect::new(30.0, 30.0, 70.0, 70.0));
    let grey = vectorcraft_doc::FillLayer::new(vectorcraft_color::Paint::solid(vectorcraft_color::Color::gray(0.5)));
    let n = Node::path(id, path, vectorcraft_doc::Appearance { items: vec![vectorcraft_doc::AppearanceItem::Fill(grey)], ..Default::default() });
    let l = page.layers[0].id;
    page.insert(Some(l), 0, n).unwrap();
    let (d, w, read) = crate::layered_ai(&private(&data), page, vec![], false, false, 1.0).unwrap();
    assert!(read, "{w:?}");
    assert_eq!(names(&d), ["Jig"]);
    let image = &d.layers[0].children().unwrap()[0];
    assert!(matches!(image.kind, NodeKind::Image(_)), "{:?}", image.kind);
    let b = image.geometric_bounds().unwrap();
    assert!([b.x0 - 30.0, b.y0 - 30.0, b.x1 - 70.0, b.y1 - 70.0].iter().all(|v| v.abs() < 0.01), "on the page's square: {b:?}");
}

/// A placed file of [`a_placed_file_at_its_boxs_corner_matches_the_page`] whose dictionary names
/// page 2 and its media box: `%_` lines when `hidden` (art inside another object's dictionary).
fn placed_page_two(hidden: bool) -> String {
    let lines = [
        "%AI5_BeginPlace".to_string(),
        "%%FileType: 1".into(),
        "[1 0 0 -1 -7970 8070] 8000 8000 8040 8040 4 4 0".into(),
        "(/files/pages.pdf)`".into(),
        "%AI26_BeginPlacedObjectPreview".into(),
        format!("2 2 8 32 17 {}", "\x7f\0\0\0".repeat(4)),
        "%AI26_EndPlacedObjectPreview".into(),
        "~".into(),
        "%AI5_EndPlace".into(),
    ];
    let hide = if hidden { "%_" } else { "" };
    let place: String = lines.iter().map(|l| format!("{hide}{l}\n")).collect();
    format!(
        "{place}%_/ArtDictionary :\n%_/XMLUID : (pages) ; (AI10_ArtUID) ,\n%_2 /Int (AI11 PlacedPDFPageIndex) ,\n%_4 /Int (AI11 PlacedPDFCropTo) ,\n%_;\n%_\n"
    )
}

/// The placed document of `n`, with its bounds.
fn placed_document(n: &Node) -> (&vectorcraft_doc::PlacedDocument, craft_geom::Rect) {
    let NodeKind::PlacedDocument(p) = &n.kind else { panic!("{:?}", n.kind) };
    (p, n.geometric_bounds().unwrap())
}

/// A placed PDF page comes in as a placed document of its page and box, where its linked image
/// would have gone: at its box's corner when that is where the layers draw as the page does.
#[test]
fn a_placed_pdf_page_is_a_placed_document_where_its_image_would_be() {
    let data = native(&layer("Jig", true, &placed_page_two(false))).replace("%AI5_NumLayers", "%AI3_TemplateBox: 100 50 100 50\n%AI5_NumLayers");
    let mut page = Document::new(100.0, 100.0);
    let id = page.alloc_id();
    let path = craft_geom::shapes::rectangle(craft_geom::Rect::new(30.0, 30.0, 70.0, 70.0));
    let grey = vectorcraft_doc::FillLayer::new(vectorcraft_color::Paint::solid(vectorcraft_color::Color::gray(0.5)));
    let n = Node::path(id, path, vectorcraft_doc::Appearance { items: vec![vectorcraft_doc::AppearanceItem::Fill(grey)], ..Default::default() });
    let l = page.layers[0].id;
    page.insert(Some(l), 0, n).unwrap();
    let (d, w, read) = crate::layered_ai(&private(&data), page, vec![], false, false, 1.0).unwrap();
    assert!(read, "{w:?}");
    let (p, b) = placed_document(&d.layers[0].children().unwrap()[0]);
    assert_eq!((p.link.path.as_str(), p.link.page, p.page_box, p.bounding), ("/files/pages.pdf", Some(2), vectorcraft_doc::PageBox::Media, false));
    assert_eq!((p.width, p.height), (40.0, 40.0));
    assert!([b.x0 - 30.0, b.y0 - 30.0, b.x1 - 70.0, b.y1 - 70.0].iter().all(|v| v.abs() < 0.01), "on the page's square: {b:?}");
    assert!(d.images[&p.key].is_proxy(), "the preview until the file is read");
}

/// A placed PDF page in an object's opacity mask is a placed document there too.
#[test]
fn a_placed_pdf_page_in_an_opacity_mask_is_a_placed_document() {
    let mask = format!("%_/ArtDictionary :\n%_/Mask :\n%_X=\n{}%_X+\n%_ (Art) ,\n%_; (AI9_Mask) ,\n%_;\n%_\n", placed_page_two(true));
    let data = native(&layer("Masked", true, &format!("{}\n{mask}", square(10, 10))));
    let (d, notes) = crate::ai_alone(&private(&data)).unwrap();
    let square = &d.layers[0].children().unwrap()[0];
    let mask = square.extras().mask.clone().unwrap_or_else(|| panic!("{notes:?}"));
    let art = if let NodeKind::Group { children, .. } = &mask.art.kind { children[0].clone() } else { mask.art.clone() };
    let (p, _) = placed_document(&art);
    assert_eq!((p.link.page, p.page_box), (Some(2), vectorcraft_doc::PageBox::Media));
}

/// A placed file in an opacity mask is put where the page draws it, at its first point or at its box's
/// corner, as one on the layers is: in an object's mask, and in the mask of an object in mask art.
#[test]
fn a_placed_file_in_an_opacity_mask_at_its_boxs_corner_matches_the_page() {
    let masked_by =
        |art: &str| format!("%_/ArtDictionary :\n%_/Mask :\n%_X=\n{art}%_X+\n%_ (Art) ,\n%_1 /Bool (Clipping) ,\n%_; (AI9_Mask) ,\n%_;\n%_\n");
    // The whole page, in black for the object and in white for mask art.
    let whole = |gray: &str, hide: &str| [gray, "0 0 m", "100 0 L", "100 100 L", "0 100 L", "f"].map(|op| format!("{hide}{op}\n")).concat();
    // The file's preview in half-transparent white, which shows the object it masks at half strength.
    let place = placed_page_two(true).replace("\x7f\0\0\0", "\x7f\x7f\x7f\x7f");
    let once = whole("0 g", "") + &masked_by(&place);
    let nested = whole("0 g", "") + &masked_by(&(whole("1 g", "%_") + &masked_by(&place)));
    for (what, art) in [("an object's mask", once), ("a mask in a mask", nested)] {
        // The box's corner is at (30, 30) on the page, and with this template box the canvas point of art
        // space's origin, the first one, is 20 to the right of it.
        let data = native(&layer("Masked", true, &art)).replace("%AI5_NumLayers", "%AI3_TemplateBox: 171.5 -191.5 171.5 -191.5\n%AI5_NumLayers");
        for x in [30.0, 50.0] {
            let mut page = Document::new(100.0, 100.0);
            let square = craft_geom::shapes::rectangle(craft_geom::Rect::new(x, 30.0, x + 40.0, 70.0));
            let grey = vectorcraft_doc::FillLayer::new(vectorcraft_color::Paint::solid(vectorcraft_color::Color::gray(0.5)));
            let look = vectorcraft_doc::Appearance { items: vec![vectorcraft_doc::AppearanceItem::Fill(grey)], ..Default::default() };
            let square = Node::path(page.alloc_id(), square, look);
            page.insert(Some(page.layers[0].id), 0, square).unwrap();
            let (d, notes, read) = crate::layered_ai(&private(&data), page, vec![], false, false, 1.0).unwrap();
            assert!(read, "{what} at {x}: {notes:?}");
            let mut files = vec![];
            for l in &d.layers {
                vectorcraft_doc::swatches::walk_with_masks(l, &mut |n| {
                    if matches!(n.kind, NodeKind::PlacedDocument(_)) {
                        files.push(placed_document(n).1);
                    }
                });
            }
            let [b] = files[..] else { panic!("{what} at {x}: the masked file: {files:?} {notes:?}") };
            assert!([b.x0 - x, b.y0 - 30.0, b.x1 - x - 40.0, b.y1 - 70.0].iter().all(|v| v.abs() < 0.01), "{what} at {x}: {b:?}");
        }
    }
}

/// The boxes of the placed documents of `d`, those in opacity masks included.
fn placed_document_boxes(d: &Document) -> Vec<craft_geom::Rect> {
    let mut boxes = vec![];
    for l in &d.layers {
        vectorcraft_doc::swatches::walk_with_masks(l, &mut |n| {
            if matches!(n.kind, NodeKind::PlacedDocument(_)) {
                boxes.push(placed_document(n).1);
            }
        });
    }
    boxes
}

/// The dictionary of an object whose opacity mask, which clips, is a placed PDF page previewed in
/// half-transparent white. With the template box centered at (50, 50), its box's corner is at (30, 30) on
/// the page and its first point 20 to the right of it.
fn masked_by_a_placed_page() -> String {
    let place = placed_page_two(true)
        .replace("[1 0 0 -1 -7970 8070] 8000 8000 8040 8040", "[1 0 0 -1 -8091.5 8311.5] 8121.5 8241.5 8161.5 8281.5")
        .replace("\x7f\0\0\0", "\x7f\x7f\x7f\x7f");
    format!("%_/ArtDictionary :\n%_/Mask :\n%_X=\n{place}%_X+\n%_ (Art) ,\n%_1 /Bool (Clipping) ,\n%_; (AI9_Mask) ,\n%_;\n%_\n")
}

/// The opacity mask of a multi-layer mask's path goes to copies of the path: the one that clips the objects
/// of a layer, which paints its stroke, and the one that paints its fill. A placed file in it is a placed
/// document in each copy, put where the page draws it.
#[test]
fn a_placed_file_in_the_mask_of_a_multi_layer_mask_s_path_matches_the_page() {
    // A path filled over the page, and one with a stroke across the middle of the page.
    let filled = "0 g\n0 0 m\n100 0 L\n100 100 L\n0 100 L\n0 0 L\nh\nW\nf\n";
    let stroked = "0 G\n60 w\n-20 50 m\n120 50 L\n120 200 L\n-20 200 L\n-20 50 L\nh\nW\ns\n";
    for (what, path, copies) in [("the fill", filled, 2), ("the stroke", stroked, 1)] {
        // What it masks is white, where the page has nothing.
        let art = format!("Mb\n{path}{}Md\n1 g\n5 5 m\n15 5 L\n15 15 L\n5 15 L\n5 5 L\nf\nMB\n", masked_by_a_placed_page());
        let data = native(&layer("Masked", true, &art)).replace("%AI5_NumLayers", "%AI3_TemplateBox: 50 50 50 50\n%AI5_NumLayers");
        for x in [30.0, 50.0] {
            let mut page = Document::new(100.0, 100.0);
            let square = craft_geom::shapes::rectangle(craft_geom::Rect::new(x, 30.0, x + 40.0, 70.0));
            let grey = vectorcraft_doc::FillLayer::new(vectorcraft_color::Paint::solid(vectorcraft_color::Color::gray(0.5)));
            let look = vectorcraft_doc::Appearance { items: vec![vectorcraft_doc::AppearanceItem::Fill(grey)], ..Default::default() };
            let square = Node::path(page.alloc_id(), square, look);
            page.insert(Some(page.layers[0].id), 0, square).unwrap();
            let (d, notes, read) = crate::layered_ai(&private(&data), page, vec![], false, false, 1.0).unwrap();
            assert!(read, "{what} at {x}: {notes:?}");
            let boxes = placed_document_boxes(&d);
            assert_eq!(boxes.len(), copies, "{what} at {x}: {notes:?}");
            for b in boxes {
                assert!([b.x0 - x, b.y0 - 30.0, b.x1 - x - 40.0, b.y1 - 70.0].iter().all(|v| v.abs() < 0.01), "{what} at {x}: {b:?}");
            }
        }
    }
}

/// The parts of a text object that take its opacity mask each get a copy of it. A placed file in it is a
/// placed document in each copy, put where the page draws the parts through it.
#[test]
fn a_placed_file_in_a_text_object_s_mask_matches_the_page_for_each_part() {
    let grey = |v: f32| vectorcraft_color::Paint::solid(vectorcraft_color::Color::rgb(v, v, v));
    for x in [30.0, 50.0] {
        // The type starts 2 points into the file's box where the page draws it, and reaches past the end of
        // the box at the other place or starts before it.
        let doc = last_frame_unread(&text_document(&[("Hi\rthere\rnow\r", 0, (8143.5 + x, 8180.0), (0.0, 0.0), 0.0)]));
        let art = native_with_text(&layer("Art", true, &format!("{}{}", text_object(0), masked_by_a_placed_page())), &doc);
        // The page draws the story's three lines as three parts, the first with a mask of its own.
        let mut page = Document::new(100.0, 100.0);
        let style = vectorcraft_doc::CharStyle { size: 14.0, fill: grey(0.7), ..Default::default() };
        let first = page.layers[0].id;
        for (i, (s, y)) in [("Hi", 38.5), ("there", 53.0), ("now", 67.5)].into_iter().enumerate() {
            let t = vectorcraft_doc::TextObject::point(craft_geom::Point::new(x + 2.0, y), s, style.clone());
            let mut n = Node::new(page.alloc_id(), NodeKind::Text(Box::new(t)));
            if i == 0 {
                let fill = vectorcraft_doc::AppearanceItem::Fill(vectorcraft_doc::FillLayer::new(grey(0.5)));
                let whole = craft_geom::shapes::rectangle(craft_geom::Rect::new(-10.0, -10.0, 110.0, 110.0));
                let mask = Node::path(page.alloc_id(), whole, vectorcraft_doc::Appearance { items: vec![fill], ..Default::default() });
                n.extras_mut().mask = Some(Box::new(vectorcraft_doc::OpacityMask::new(mask, true)));
            }
            page.insert(Some(first), i, n).unwrap();
        }
        let (d, notes, read) = crate::layered_ai(&private(&art), page, vec![], false, false, 1.0).unwrap();
        assert!(read, "at {x}: {notes:?}");
        assert_eq!(all_texts(&d), ["Hi", "there", "now"], "at {x}: {notes:?}");
        let boxes = placed_document_boxes(&d);
        assert_eq!(boxes.len(), 2, "at {x}, one for each part without a mask of its own: {notes:?}");
        for b in boxes {
            assert!([b.x0 - x, b.y0 - 30.0, b.x1 - x - 40.0, b.y1 - 70.0].iter().all(|v| v.abs() < 0.01), "at {x}: {b:?}");
        }
    }
}

/// A placed PDF page whose box is too small for a finite placement stays a linked image.
#[test]
fn a_placed_pdf_page_too_small_to_place_stays_a_linked_image() {
    let place = placed_page_two(false).replace("[1 0 0 -1 -7970 8070] 8000 8000 8040 8040", "[1e308 0 0 -1 0 200] 0 0 1e-309 2");
    let data = native(&layer("Jig", true, &place));
    let (d, notes) = crate::ai_alone(&private(&data)).unwrap();
    let mut kinds = vec![];
    d.walk(|n| match &n.kind {
        NodeKind::Image(im) => kinds.push(("image", im.xf.as_coeffs().iter().all(|v| v.is_finite()))),
        NodeKind::PlacedDocument(p) => kinds.push(("placed", p.xf.as_coeffs().iter().all(|v| v.is_finite()))),
        _ => {}
    });
    assert_eq!(kinds, [("image", true)], "{notes:?}");
}

/// A placed PDF page bound to an image variable stays a linked image, the object an image variable
/// binds, so the binding is kept.
#[test]
fn a_placed_pdf_page_bound_to_an_image_variable_stays_a_linked_image() {
    use vectorcraft_testkit::ai::{XmlValue, variable_library_data, xml_element, xml_node};
    let declared = vec![xml_node(
        1,
        "variable",
        XmlValue::Str(""),
        &[("trait", XmlValue::Str("fileref")), ("varName", XmlValue::Unicode("v_file")), ("docRef", XmlValue::Raw("/XMLUIDREF : (pages) ;"))],
        &[],
    )];
    let set = xml_element("variableSet", &[("locked", "none")], &[xml_element("variables", &[], &declared)]);
    let library = variable_library_data(&xml_element("variableSets", &[], &[set]));
    let data = native(&(library + &layer("Jig", true, &placed_page_two(false))));
    let (d, notes) = crate::ai_alone(&private(&data)).unwrap();
    let n = &d.layers[0].children().unwrap()[0];
    assert!(matches!(&n.kind, NodeKind::Image(im) if im.link.as_ref().is_some_and(|l| l.page.is_none())), "{:?} {notes:?}", n.kind);
    assert_eq!(d.variables.objects_of("v_file"), [n.id], "{notes:?}");
}

/// An included EPS keeps its linked preview and binding when an image variable binds it.
#[test]
fn a_placed_eps_with_a_preview_preserves_its_image_variable_binding() {
    use vectorcraft_testkit::ai::{XmlValue, variable_library_data, xml_element, xml_node};
    let declared = vec![xml_node(
        1,
        "variable",
        XmlValue::Str(""),
        &[("trait", XmlValue::Str("fileref")), ("varName", XmlValue::Unicode("v_file")), ("docRef", XmlValue::Raw("/XMLUIDREF : (eps) ;"))],
        &[],
    )];
    let set = xml_element("variableSet", &[("locked", "none")], &[xml_element("variables", &[], &declared)]);
    let library = variable_library_data(&xml_element("variableSets", &[], &[set]));
    let eps = "%!PS-Adobe-3.0 EPSF-3.0\n%%BoundingBox: 0 0 40 40\n%%EndComments\n0 0 40 40 rectfill\n%%EOF\n";
    let place = format!(
        "%AI5_BeginPlace\n%%FileType: 0\n[1 0 0 -1 30 70] 0 0 40 40 4 4 0\n(/files/shape.eps)`\n\
         %%BeginDocument: /files/shape.eps\n{eps}\n%%EndDocument\n\
         %AI26_BeginPlacedObjectPreview\n2 2 8 32 17 {}\n%AI26_EndPlacedObjectPreview\n~\n%AI5_EndPlace\n\
         %_/ArtDictionary :\n%_/XMLUID : (eps) ; (AI10_ArtUID) ,\n%_;\n%_\n",
        "\x7f\0\0\0".repeat(4)
    );
    let art = layer("Jig", true, &place);
    let (bound, notes) = crate::ai_alone(&private(&native(&(library + &art)))).unwrap();
    let n = &bound.layers[0].children().unwrap()[0];
    let NodeKind::Image(im) = &n.kind else { panic!("{:?} {notes:?}", n.kind) };
    assert_eq!(im.link.as_ref().unwrap().path, "/files/shape.eps");
    assert_eq!((im.width, im.height), (2, 2));
    assert_eq!(bound.images[&im.key].mime, "image/png");
    assert!(bound.images.values().all(|b| b.mime != "application/postscript"));
    assert_eq!(bound.variables.objects_of("v_file"), [n.id], "{notes:?}");
    assert!(!notes.iter().any(|n| n.contains("variable bindings")), "{notes:?}");
    assert!(notes.iter().any(|n| n.contains("low-resolution preview")), "the preview it shows is noted: {notes:?}");
    let (unbound, notes) = crate::ai_alone(&private(&native(&art))).unwrap();
    assert!(!notes.iter().any(|n| n.contains("low-resolution preview")), "it draws its bytes: {notes:?}");
    let converted = &unbound.layers[0].children().unwrap()[0];
    assert_eq!(converted.id, n.id);
    let NodeKind::PlacedDocument(p) = &converted.kind else { panic!("{:?} {notes:?}", converted.kind) };
    assert_eq!(&*unbound.images[&p.key].bytes, eps.as_bytes());
    assert!(unbound.images[&p.key].proxy.is_none());
}

/// What reading an included EPS file warns of, such as art left out, is in the open result.
#[test]
fn a_placed_eps_read_in_part_warns_of_what_it_leaves_out() {
    let eps = "%!PS-Adobe-3.0 EPSF-3.0\n%%BoundingBox: 0 0 60 60\n%%EndComments\n0 0 30 30 rectfill\n0 0 60 60 nosuchoperator\n%%EOF\n";
    let own = crate::import_names(eps.as_bytes(), true, false, crate::NameEncoding::default()).unwrap().warnings;
    assert!(!own.is_empty(), "the file read alone warns");
    for place in [placed_eps_with_preview(eps), placed_eps_with_preview(eps).replace(&placed_eps_preview(), "")] {
        let (d, notes) = crate::ai_alone(&private(&native(&layer("Jig", true, &place)))).unwrap();
        let n = &d.layers[0].children().unwrap()[0];
        assert!(matches!(n.kind, NodeKind::PlacedDocument(_)), "{:?} {notes:?}", n.kind);
        for w in &own {
            assert!(notes.contains(&format!("a placed EPS file: {w}")), "{w}: {notes:?}");
        }
    }
}

/// An unreadable included EPS keeps the preview that the linked image can show.
#[test]
fn a_placed_eps_with_an_unreadable_program_keeps_its_preview() {
    let eps = "%!PS-Adobe-3.0 EPSF-3.0\n%%BoundingBox: 0 0 60 60\n%%EndComments\n0 0 60 60 nosuchoperator\n%%EOF\n";
    assert!(crate::import_names(eps.as_bytes(), true, false, crate::NameEncoding::default()).is_err());
    let place = placed_eps_with_preview(eps);
    let (d, notes) = crate::ai_alone(&private(&native(&layer("Jig", true, &place)))).unwrap();
    let n = &d.layers[0].children().unwrap()[0];
    let NodeKind::Image(im) = &n.kind else { panic!("{:?} {notes:?}", n.kind) };
    assert_eq!(im.link.as_ref().unwrap().path, "/files/shape.eps");
    assert_eq!((im.width, im.height), (2, 2));
    let preview = &d.images[&im.key];
    assert_eq!(preview.mime, "image/png");
    assert_eq!(preview.proxy.as_deref(), Some(&*preview.bytes));
    assert!(d.images.values().all(|b| b.mime != "application/postscript"));
    assert!(notes.iter().any(|n| n.contains("low-resolution preview")), "{notes:?}");
}

/// What the tile of `def` cuts: its art is one group clipped to the tile, and this is what the group
/// holds besides its clipping path.
pub(super) fn cut_art(def: &PatternDef) -> &[Arc<Node>] {
    let [group] = def.art.as_slice() else { panic!("one group: {:#?}", def.art) };
    let NodeKind::Group { children, clip: true } = &group.kind else { panic!("a clipping group: {group:#?}") };
    let Some((clip, art)) = children.split_first() else { panic!("an empty group") };
    assert!(matches!(clip.kind, NodeKind::Path { clipping: true, .. }), "{clip:#?}");
    assert_eq!(clip.geometric_bounds(), Some(def.tile));
    art
}

/// A pattern's included EPS keeps its bytes without waiting for image variable binding. The file
/// lies partly outside the tile, which cuts it.
#[test]
fn a_placed_eps_with_a_preview_in_a_pattern_keeps_its_bytes() {
    let eps = "%!PS-Adobe-3.0 EPSF-3.0\n%%BoundingBox: 0 0 40 40\n%%EndComments\n0 0 40 40 rectfill\n%%EOF\n";
    let place = placed_eps_with_preview(eps);
    let pattern = format!("%AI3_BeginPattern: (Pic)\n(Pic) 0 0 40 40\n{place}E\n%AI3_EndPattern\n");
    let (d, notes) = crate::ai_alone(&private(&native(&(pattern + &layer("Jig", true, &square(10, 10)))))).unwrap();
    let [placed] = cut_art(d.pattern("Pic").unwrap()) else { panic!("{notes:?}") };
    let NodeKind::PlacedDocument(p) = &placed.kind else { panic!("{placed:?} {notes:?}") };
    assert_eq!(&*d.images[&p.key].bytes, eps.as_bytes());
    assert_eq!(d.images[&p.key].mime, "application/postscript");
    assert!(d.images[&p.key].proxy.is_none());
    assert!(!notes.iter().any(|n| n.contains("low-resolution preview")), "{notes:?}");

    // One whose bytes can't be read keeps its preview there too.
    let broken = "%!PS-Adobe-3.0 EPSF-3.0\n%%BoundingBox: 0 0 40 40\n%%EndComments\n0 0 40 40 nosuchoperator\n%%EOF\n";
    let pattern = format!("%AI3_BeginPattern: (Pic)\n(Pic) 0 0 40 40\n{}E\n%AI3_EndPattern\n", placed_eps_with_preview(broken));
    let (d, notes) = crate::ai_alone(&private(&native(&(pattern + &layer("Jig", true, &square(10, 10)))))).unwrap();
    let art = cut_art(d.pattern("Pic").unwrap());
    assert!(matches!(art, [n] if matches!(&n.kind, NodeKind::Image(im) if im.link.is_some())), "{art:?} {notes:?}");
    assert!(notes.iter().any(|n| n.contains("low-resolution preview")), "{notes:?}");
}

#[test]
fn a_fallback_eps_style_uses_the_page_origin_and_keeps_its_tile_artwork() {
    let placed = "%!PS-Adobe-3.0 EPSF-3.0\n%%BoundingBox: 0 0 40 40\n%%EndComments\n0 0 40 40 rectfill\n%%EOF\n";
    let tile = placed_eps_with_preview(placed);
    let styles = "%AI9_BeginArtStyles\n/KnownStyle :\n(Tile Fill) /Name ,\n/SimpleStyle :\n0 O\n\
                  (Pic) 0 0 1 1 0 0 0 0 0 [1 0 0 1 0 0] p\n0 1 Xd\n/Paint ;\n/Def ;\n\
                  %AI9_EndArtStyles\n%AI9_BeginArtStyleList\n(Tile Fill)\n%AI9_EndArtStyleList\n";
    let data = native(&format!("%AI3_BeginPattern: (Pic)\n(Pic) 0 0 40 40\n{tile}E\n%AI3_EndPattern\n{styles}"));
    let file = String::from_utf8(eps(&page_square(50, 90), &data)).unwrap().replacen("%%BoundingBox: 0 0 100 100", "%%BoundingBox: 30 80 130 180", 1);
    let document = import(file.as_bytes()).unwrap().document;
    let style = document.graphic_style("Tile Fill").expect("the editing data provides the style");
    let vectorcraft_color::Paint::Pattern { pattern, xf } = style.appearance.fill_paint() else { panic!("expected a pattern fill") };
    assert_eq!(xf * craft_geom::Point::ZERO, craft_geom::Point::new(-30.0, 180.0 - 40.0));
    let tile = document.pattern(&pattern).expect("the style's tile comes along");
    let [node] = cut_art(tile) else { panic!("expected the placed EPS in the tile") };
    let NodeKind::PlacedDocument(p) = &node.kind else { panic!("expected the placed EPS in the tile") };
    assert_eq!(&*document.images[&p.key].bytes, placed.as_bytes());
}

/// A placed EPS file at `/files/shape.eps` whose bytes `eps` the data includes, with a 2 × 2 preview.
fn placed_eps_with_preview(eps: &str) -> String {
    format!(
        "%AI5_BeginPlace\n%%FileType: 0\n[1 0 0 -1 30 70] 0 0 40 40 4 4 0\n(/files/shape.eps)`\n\
         %%BeginDocument: /files/shape.eps\n{eps}\n%%EndDocument\n{}~\n%AI5_EndPlace\n",
        placed_eps_preview()
    )
}

/// The 2 × 2 preview of [`placed_eps_with_preview`].
fn placed_eps_preview() -> String {
    format!("%AI26_BeginPlacedObjectPreview\n2 2 8 32 17 {}\n%AI26_EndPlacedObjectPreview\n", "\x7f\0\0\0".repeat(4))
}

#[test]
fn a_small_placed_file_goes_where_it_draws_closer_to_the_page() {
    // A 2 × 2 placed file (a small logo on a large page) whose box corner the matrix takes to
    // (30, 30)–(32, 32), as the page draws it. The template box's canvas point puts it at
    // (10, 10)–(12, 12): on the page too, and small enough that the layers pass the comparison
    // there all the same.
    let place = format!(
        "%AI5_BeginPlace\n%%FileType: 1\n[1 0 0 -1 -7970 8070] 8000 8000 8002 8002 4 4 0\n(logo.png)`\n\
         %AI26_BeginPlacedObjectPreview\n2 2 8 32 17 {}\n%AI26_EndPlacedObjectPreview\n~\n%AI5_EndPlace\n",
        "\x7f\0\0\0".repeat(4)
    );
    let data = native(&layer("Jig", true, &place)).replace("%AI5_NumLayers", "%AI3_TemplateBox: 211.5 -211.5 211.5 -211.5\n%AI5_NumLayers");
    let mut page = Document::new(100.0, 100.0);
    let id = page.alloc_id();
    let path = craft_geom::shapes::rectangle(craft_geom::Rect::new(30.0, 30.0, 32.0, 32.0));
    let grey = vectorcraft_doc::FillLayer::new(vectorcraft_color::Paint::solid(vectorcraft_color::Color::gray(0.5)));
    let n = Node::path(id, path, vectorcraft_doc::Appearance { items: vec![vectorcraft_doc::AppearanceItem::Fill(grey)], ..Default::default() });
    let l = page.layers[0].id;
    page.insert(Some(l), 0, n).unwrap();
    let (d, w, read) = crate::layered_ai(&private(&data), page, vec![], false, false, 1.0).unwrap();
    assert!(read, "{w:?}");
    let b = d.layers[0].children().unwrap()[0].geometric_bounds().unwrap();
    assert!([b.x0 - 30.0, b.y0 - 30.0, b.x1 - 32.0, b.y1 - 32.0].iter().all(|v| v.abs() < 0.01), "on the page's square: {b:?}");
}

#[test]
fn text_a_placed_file_covers_only_at_its_first_placement_is_kept() {
    const OPAQUE: &str = "<opaque>";
    // An opaque black 2 × 2 preview of a file whose box corner the matrix takes to (30, 30)–(70,
    // 70), as the page draws it. The template box's canvas point puts it 10 to the left instead,
    // over the 8 pt text object "Hi" at (21, 48): there the text can't be seen, and the page has
    // no type for it (it draws it as outlines), so the text looks like type the app doesn't draw.
    // The layers then differ from the page by little more than `compare` allows, so that is
    // weighed. With the file at its box's corner the text shows, as the page has it.
    let place = format!(
        "%AI5_BeginPlace\n%%FileType: 1\n[1 0 0 -1 -7970 8070] 8000 8000 8040 8040 4 4 0\n(photo.png)`\n\
         %AI26_BeginPlacedObjectPreview\n2 2 8 32 17 {}\n%AI26_EndPlacedObjectPreview\n~\n%AI5_EndPlace\n",
        OPAQUE.repeat(4)
    );
    // Canvas centre 8191.5 is the template box's centre (201.5, -191.5): the anchor (8011, 7952) is
    // (21, 48) in art space.
    let document = text_document(&[("Hi\r", 0, (8011.0, 7952.0), (0.0, 0.0), 0.0)]).replace("/1 14.0", "/1 8.0");
    let data = native_with_text(&layer("Art", true, &(text_object(0) + &place)), &document)
        .replace("%AI3_TemplateBox: 50 50 50 50", "%AI3_TemplateBox: 201.5 -191.5 201.5 -191.5");
    // The page (y down): the image's black square, and the type's outlines, a magenta box where
    // its glyphs are.
    let mut page = Document::new(100.0, 100.0);
    let l = page.layers[0].id;
    for (rect, color) in [
        (craft_geom::Rect::new(30.0, 30.0, 70.0, 70.0), vectorcraft_color::Color::BLACK),
        (craft_geom::Rect::new(21.5, 46.5, 28.0, 52.0), vectorcraft_color::Color::Cmyk { c: 0.0, m: 1.0, y: 0.0, k: 0.0 }),
    ] {
        let id = page.alloc_id();
        let fill = vectorcraft_doc::FillLayer::new(vectorcraft_color::Paint::solid(color));
        let n = Node::path(
            id,
            craft_geom::shapes::rectangle(rect),
            vectorcraft_doc::Appearance { items: vec![vectorcraft_doc::AppearanceItem::Fill(fill)], ..Default::default() },
        );
        page.insert(Some(l), 0, n).unwrap();
    }
    // The preview's pixels are opaque black (ARGB `ff 00 00 00`), bytes a `str` can't hold.
    let bytes =
        data.replace(OPAQUE, "\u{1}").into_bytes().into_iter().flat_map(|b| if b == 1 { vec![0xff, 0, 0, 0] } else { vec![b] }).collect::<Vec<u8>>();
    let private =
        [b"%AI24_ZStandard_Data".as_slice(), &ruzstd::encoding::compress_to_vec(&bytes[..], ruzstd::encoding::CompressionLevel::Fastest)].concat();
    let (d, w, read) = crate::layered_ai(&private, page, vec![], false, false, 1.0).unwrap();
    assert!(read, "{w:?}");
    let art = d.layers[0].children().unwrap();
    let image = art.iter().find(|n| matches!(n.kind, NodeKind::Image(_))).expect("the image");
    let b = image.geometric_bounds().unwrap();
    assert!([b.x0 - 30.0, b.y0 - 30.0, b.x1 - 70.0, b.y1 - 70.0].iter().all(|v| v.abs() < 0.01), "on the page's square: {b:?}");
    assert_eq!(text_of(&d.layers[0]).iter().map(|t| t.plain_text()).collect::<Vec<_>>(), ["Hi"], "{w:?}");
    assert!(!w.iter().any(|w| w.contains("doesn't draw")), "{w:?}");
}

/// #6865: explicitly trusting editing data keeps an artboard larger than its PDF page.
#[test]
fn trusted_editing_data_keeps_an_artboard_taller_than_its_pdf_page() {
    let art = native(&layer("Oversized", true, &square(10, 10))).replace(" 0 0 100 100", " 0 0 12992.726 14637.147");
    let (d, w, read) = crate::layered_ai(&private(&art), Document::new(12992.7, 14400.0), vec![], false, true, 1.0).unwrap();
    assert!(read, "{w:?}");
    assert_eq!(names(&d), ["Oversized"], "{w:?}");
    assert!((d.artboards[0].rect.height() - 14637.147).abs() < 0.001);
    assert_eq!(kinds(&d.layers[0]), ["path"]);
    assert!(w.iter().any(|w| w.contains("artboard is larger than the PDF page")), "{w:?}");
    let child = &d.layers[0].children().unwrap()[0];
    assert!(child.visual_bounds().unwrap().y0 > 14400.0, "art beyond the PDF page is kept");
    let (_, w, read) = crate::layered_ai(&private(&art), Document::new(12992.7, 14400.0), vec![], false, false, 1.0).unwrap();
    assert!(!read, "default import still rejects the size mismatch: {w:?}");
    let (_, w, read) = crate::layered_ai(&private(&art), Document::new(12000.0, 14400.0), vec![], false, true, 1.0).unwrap();
    assert!(!read, "the uncapped dimension must still match: {w:?}");
}

/// A locked layer as the format writes it.
fn locked_layer(name: &str, body: &str) -> String {
    format!("%AI5_BeginLayer\n1 1 0 1 0 0 1 0 79 128 255 0 50 0 Lb\n({name}) Ln\n{body}\nLB\n%AI5_EndLayer--\n")
}

#[test]
fn ai_locked_layers_and_groups_preserve_locks() {
    let art_locked_group = format!("1 A\nu\n{}\nU\n0 A", square(10, 10));
    let plain_layer = layer("Unlocked Layer", true, &square(0, 0));
    let locked_l = locked_layer("Locked Layer", &art_locked_group);
    let n = native(&format!("{plain_layer}{locked_l}"));
    let file = private(&n);
    let (doc, notes, read) = crate::layered_ai(&file, pdf_part(10.0, 86.0), vec![], false, true, 1.0).unwrap();
    assert!(read, "{notes:?}");
    let unlocked = doc.layers.iter().find(|l| l.name.as_deref() == Some("Unlocked Layer")).unwrap();
    let locked = doc.layers.iter().find(|l| l.name.as_deref() == Some("Locked Layer")).unwrap();
    assert!(!unlocked.locked, "Unlocked Layer is not locked");
    assert!(locked.locked, "Locked Layer retains locked == true");
    let group = locked.children().and_then(|c| c.iter().find(|n| matches!(n.kind, NodeKind::Group { .. })));
    assert!(group.is_some_and(|g| g.locked), "group with 1 A retains locked == true");
}

#[test]
fn ai_fallback_to_pdf_part_preserves_private_stream_layer_and_group_locks() {
    use std::sync::Arc;
    let art_locked_group = format!("1 A\nu\n{}\nU\n%_/ArtDictionary :\n%_(Locked Subgroup) /String (AIArtName) ,\n%_;\n0 A", square(10, 10));
    let locked_l = locked_layer("Map Layer", &art_locked_group);
    let n = native(&locked_l);
    let file = private(&n);
    let mut pdf = Document::new(100.0, 100.0);
    pdf.layers.clear();
    let mut vis_layer = Node::layer(pdf.alloc_id(), "Map Layer", LayerColor::Preset(0));
    vis_layer.locked = false;
    let mut vis_group = Node::group(pdf.alloc_id(), vec![]);
    vis_group.name = Some("Locked Subgroup".to_string());
    vis_group.locked = false;
    if let NodeKind::Layer { children, .. } = &mut vis_layer.kind {
        children.push(Arc::new(vis_group));
    }
    pdf.layers.push(Arc::new(vis_layer));

    let layers = crate::AiLayers::decode(&file);
    let (doc, _notes, read) = crate::layered_ai_from(layers, pdf, vec![], false, false, 1.0, crate::NameEncoding::default()).unwrap();
    assert!(!read, "falls back to PDF part");
    let map_layer = doc.layers.iter().find(|l| l.name.as_deref() == Some("Map Layer")).unwrap();
    assert!(map_layer.locked, "Map Layer preserved locked == true from private stream metadata");
    let subgroup = map_layer.children().and_then(|c| c.iter().find(|n| n.name.as_deref() == Some("Locked Subgroup"))).unwrap();
    assert!(subgroup.locked, "Locked Subgroup preserved locked == true from private stream metadata");
}

#[test]
fn ai_duplicate_group_names_under_different_layers_preserve_individual_lock_states() {
    use std::sync::Arc;
    let art_locked_group = format!("1 A\nu\n{}\nU\n%_/ArtDictionary :\n%_(SharedGroup) /String (AIArtName) ,\n%_;\n0 A", square(10, 10));
    let art_unlocked_group = format!("0 A\nu\n{}\nU\n%_/ArtDictionary :\n%_(SharedGroup) /String (AIArtName) ,\n%_;\n0 A", square(10, 10));
    let layer_a = layer("Layer A", true, &art_locked_group);
    let layer_b = layer("Layer B", true, &art_unlocked_group);
    let n = native(&format!("{layer_a}{layer_b}"));
    let file = private(&n);

    let mut pdf = Document::new(100.0, 100.0);
    pdf.layers.clear();
    let mut vis_a = Node::layer(pdf.alloc_id(), "Layer A", LayerColor::Preset(0));
    let mut vis_grp_a = Node::group(pdf.alloc_id(), vec![]);
    vis_grp_a.name = Some("SharedGroup".to_string());
    vis_grp_a.locked = false;
    if let NodeKind::Layer { children, .. } = &mut vis_a.kind {
        children.push(Arc::new(vis_grp_a));
    }

    let mut vis_b = Node::layer(pdf.alloc_id(), "Layer B", LayerColor::Preset(1));
    let mut vis_grp_b = Node::group(pdf.alloc_id(), vec![]);
    vis_grp_b.name = Some("SharedGroup".to_string());
    vis_grp_b.locked = false;
    if let NodeKind::Layer { children, .. } = &mut vis_b.kind {
        children.push(Arc::new(vis_grp_b));
    }
    pdf.layers.push(Arc::new(vis_a));
    pdf.layers.push(Arc::new(vis_b));

    let layers = crate::AiLayers::decode(&file);
    let (doc, _notes, read) = crate::layered_ai_from(layers, pdf, vec![], false, false, 1.0, crate::NameEncoding::default()).unwrap();
    assert!(!read, "falls back to PDF part");

    let l_a = doc.layers.iter().find(|l| l.name.as_deref() == Some("Layer A")).unwrap();
    let l_b = doc.layers.iter().find(|l| l.name.as_deref() == Some("Layer B")).unwrap();
    let grp_a = l_a.children().and_then(|c| c.iter().find(|n| n.name.as_deref() == Some("SharedGroup"))).unwrap();
    let grp_b = l_b.children().and_then(|c| c.iter().find(|n| n.name.as_deref() == Some("SharedGroup"))).unwrap();

    assert!(grp_a.locked, "Layer A's SharedGroup is locked");
    assert!(!grp_b.locked, "Layer B's SharedGroup remains unlocked");
}

#[test]
fn ai_reordered_mixed_named_and_unnamed_children_preserve_locks() {
    use std::sync::Arc;
    let mut doc = Document::new(100.0, 100.0);
    let mut priv_layer = Node::layer(doc.alloc_id(), "Map", LayerColor::Preset(0));
    let mut priv_unnamed = Node::group(doc.alloc_id(), vec![]);
    priv_unnamed.locked = false;
    let mut priv_roads = Node::group(doc.alloc_id(), vec![]);
    priv_roads.name = Some("Roads".to_string());
    priv_roads.locked = true;
    if let NodeKind::Layer { children, .. } = &mut priv_layer.kind {
        children.push(Arc::new(priv_unnamed));
        children.push(Arc::new(priv_roads));
    }

    let mut vis_layer = Node::layer(doc.alloc_id(), "Map", LayerColor::Preset(0));
    let mut vis_roads = Node::group(doc.alloc_id(), vec![]);
    vis_roads.name = Some("Roads".to_string());
    vis_roads.locked = false;
    let mut vis_unnamed = Node::group(doc.alloc_id(), vec![]);
    vis_unnamed.locked = false;
    if let NodeKind::Layer { children, .. } = &mut vis_layer.kind {
        children.push(Arc::new(vis_roads));
        children.push(Arc::new(vis_unnamed));
    }

    let mut visible_layers = vec![Arc::new(vis_layer)];
    let private_layers = vec![super::native::layers::LockTree::from_node(&priv_layer)];
    super::native::layers::apply_private_layer_locks(&mut visible_layers, &private_layers);

    let roads = visible_layers[0].children().unwrap()[0].clone();
    let unnamed = visible_layers[0].children().unwrap()[1].clone();
    assert_eq!(roads.name.as_deref(), Some("Roads"));
    assert!(roads.locked, "Roads matched by unique name and preserved locked == true");
    assert!(!unnamed.locked, "unnamed child matched to unlocked private child");
}

#[test]
fn ai_reordered_three_children_roads_triangle_circle_preserve_locks() {
    use std::sync::Arc;
    let mut doc = Document::new(100.0, 100.0);
    // Private children: [Roads (unlocked), locked triangle (unnamed), unlocked circle (unnamed)]
    let mut priv_layer = Node::layer(doc.alloc_id(), "Layer", LayerColor::Preset(0));
    let mut priv_roads = Node::group(doc.alloc_id(), vec![]);
    priv_roads.name = Some("Roads".to_string());
    priv_roads.locked = false;
    let mut priv_triangle = Node::group(doc.alloc_id(), vec![]);
    priv_triangle.locked = true;
    let mut priv_circle = Node::group(doc.alloc_id(), vec![]);
    priv_circle.locked = false;
    if let NodeKind::Layer { children, .. } = &mut priv_layer.kind {
        children.push(Arc::new(priv_roads));
        children.push(Arc::new(priv_triangle));
        children.push(Arc::new(priv_circle));
    }

    // Visible children: [triangle (unnamed), circle (unnamed), Roads]
    let mut vis_layer = Node::layer(doc.alloc_id(), "Layer", LayerColor::Preset(0));
    let mut vis_triangle = Node::group(doc.alloc_id(), vec![]);
    vis_triangle.locked = false;
    let mut vis_circle = Node::group(doc.alloc_id(), vec![]);
    vis_circle.locked = false;
    let mut vis_roads = Node::group(doc.alloc_id(), vec![]);
    vis_roads.name = Some("Roads".to_string());
    vis_roads.locked = false;
    if let NodeKind::Layer { children, .. } = &mut vis_layer.kind {
        children.push(Arc::new(vis_triangle));
        children.push(Arc::new(vis_circle));
        children.push(Arc::new(vis_roads));
    }

    let mut visible_layers = vec![Arc::new(vis_layer)];
    let private_layers = vec![super::native::layers::LockTree::from_node(&priv_layer)];
    super::native::layers::apply_private_layer_locks(&mut visible_layers, &private_layers);

    let vis_tri = visible_layers[0].children().unwrap()[0].clone();
    let vis_circ = visible_layers[0].children().unwrap()[1].clone();
    let vis_rd = visible_layers[0].children().unwrap()[2].clone();

    assert!(!vis_tri.locked, "unnamed triangle does not pair blindly with private triangle");
    assert!(!vis_circ.locked, "unnamed circle remains unlocked");
    assert!(!vis_rd.locked, "Roads matched to unlocked private Roads by unique name");
}

/// The PDF part's one layer, named for its page because the PDF part has no layers, isn't the
/// editing data's one layer: nothing says the art on it is that layer's, so the layer's lock and
/// those of what it holds stay out of it.
#[test]
fn ai_fallback_with_generated_page_name_does_not_take_private_layer_lock() {
    use std::sync::Arc;
    let mut doc = Document::new(100.0, 100.0);
    let mut priv_layer = Node::layer(doc.alloc_id(), "Map", LayerColor::Preset(0));
    priv_layer.locked = true;
    let mut priv_roads = Node::group(doc.alloc_id(), vec![]);
    priv_roads.name = Some("Roads".to_string());
    priv_roads.locked = true;
    if let NodeKind::Layer { children, .. } = &mut priv_layer.kind {
        children.push(Arc::new(priv_roads));
    }
    let mut vis_layer = Node::layer(doc.alloc_id(), "Page 1", LayerColor::Preset(0));
    let mut vis_roads = Node::group(doc.alloc_id(), vec![]);
    vis_roads.name = Some("Roads".to_string());
    if let NodeKind::Layer { children, .. } = &mut vis_layer.kind {
        children.push(Arc::new(vis_roads));
    }

    let mut visible_layers = vec![Arc::new(vis_layer)];
    let private_layers = vec![super::native::layers::LockTree::from_node(&priv_layer)];
    super::native::layers::apply_private_layer_locks(&mut visible_layers, &private_layers);

    assert!(!visible_layers[0].locked, "the page's layer doesn't take the editing data's layer lock");
    assert!(!visible_layers[0].children().unwrap()[0].locked, "nor does what it holds");
}

/// An editing copy that doesn't fit the PDF part (a stale copy of another page size) is set aside,
/// and the PDF part without layers comes in on one layer named for its page: the editing copy's
/// locked layer doesn't lock that art, which nothing ties to it.
#[test]
fn a_stale_editing_copy_does_not_lock_the_pdf_parts_page_layer() {
    let art = native(&locked_layer("Map", &square(10, 10)));
    let mut page = Document::new(300.0, 300.0);
    std::sync::Arc::make_mut(&mut page.layers[0]).name = Some("Page 1".into());
    let (d, w, read) = crate::layered_ai(&private(&art), page, vec![], false, false, 1.0).unwrap();
    assert!(!read, "the editing copy of another page size is set aside: {w:?}");
    assert_eq!(names(&d), ["Page 1"], "{w:?}");
    assert!(!d.layers[0].locked, "the page's layer isn't locked: {w:?}");
}

#[test]
fn ai_unnamed_visible_child_does_not_pair_with_private_node() {
    use std::sync::Arc;
    let mut doc = Document::new(100.0, 100.0);
    let mut priv_layer = Node::layer(doc.alloc_id(), "Layer", LayerColor::Preset(0));
    let mut priv_unnamed = Node::group(doc.alloc_id(), vec![]);
    priv_unnamed.locked = false;
    let mut priv_roads = Node::group(doc.alloc_id(), vec![]);
    priv_roads.name = Some("Roads".to_string());
    priv_roads.locked = true;
    if let NodeKind::Layer { children, .. } = &mut priv_layer.kind {
        children.push(Arc::new(priv_unnamed));
        children.push(Arc::new(priv_roads));
    }

    let mut vis_layer = Node::layer(doc.alloc_id(), "Layer", LayerColor::Preset(0));
    let mut vis_first = Node::group(doc.alloc_id(), vec![]);
    vis_first.locked = false;
    let mut vis_second = Node::group(doc.alloc_id(), vec![]);
    vis_second.locked = false;
    if let NodeKind::Layer { children, .. } = &mut vis_layer.kind {
        children.push(Arc::new(vis_first));
        children.push(Arc::new(vis_second));
    }

    let mut visible_layers = vec![Arc::new(vis_layer)];
    let private_layers = vec![super::native::layers::LockTree::from_node(&priv_layer)];
    super::native::layers::apply_private_layer_locks(&mut visible_layers, &private_layers);

    let first = visible_layers[0].children().unwrap()[0].clone();
    let second = visible_layers[0].children().unwrap()[1].clone();
    assert!(!first.locked, "first unnamed visible group is unlocked");
    assert!(!second.locked, "second unnamed visible group does not pair positionally with locked Roads group");
}

#[test]
fn ai_multi_page_unlayered_pdf_does_not_blindly_pair_with_private_layers() {
    use std::sync::Arc;
    let mut doc = Document::new(100.0, 100.0);
    let mut priv_1 = Node::layer(doc.alloc_id(), "Layer 1", LayerColor::Preset(0));
    priv_1.locked = true;
    let mut priv_2 = Node::layer(doc.alloc_id(), "Layer 2", LayerColor::Preset(0));
    priv_2.locked = false;

    let vis_1 = Node::layer(doc.alloc_id(), "Page 1", LayerColor::Preset(0));
    let vis_2 = Node::layer(doc.alloc_id(), "Page 2", LayerColor::Preset(0));

    let mut visible_layers = vec![Arc::new(vis_1), Arc::new(vis_2)];
    let private_layers = vec![super::native::layers::LockTree::from_node(&priv_1), super::native::layers::LockTree::from_node(&priv_2)];
    super::native::layers::apply_private_layer_locks(&mut visible_layers, &private_layers);

    assert!(!visible_layers[0].locked, "Page 1 does not pair with private Layer 1");
    assert!(!visible_layers[1].locked, "Page 2 does not pair with private Layer 2");
}

#[test]
fn ai_duplicate_visible_name_does_not_lock_multiple_from_single_private_node() {
    use std::sync::Arc;
    let mut doc = Document::new(100.0, 100.0);
    let mut priv_layer = Node::layer(doc.alloc_id(), "Layer", LayerColor::Preset(0));
    let mut priv_roads = Node::group(doc.alloc_id(), vec![]);
    priv_roads.name = Some("Roads".to_string());
    priv_roads.locked = true;
    let mut priv_buildings = Node::group(doc.alloc_id(), vec![]);
    priv_buildings.name = Some("Buildings".to_string());
    priv_buildings.locked = false;
    if let NodeKind::Layer { children, .. } = &mut priv_layer.kind {
        children.push(Arc::new(priv_roads));
        children.push(Arc::new(priv_buildings));
    }

    let mut vis_layer = Node::layer(doc.alloc_id(), "Layer", LayerColor::Preset(0));
    let mut vis_roads1 = Node::group(doc.alloc_id(), vec![]);
    vis_roads1.name = Some("Roads".to_string());
    vis_roads1.locked = false;
    let mut vis_roads2 = Node::group(doc.alloc_id(), vec![]);
    vis_roads2.name = Some("Roads".to_string());
    vis_roads2.locked = false;
    if let NodeKind::Layer { children, .. } = &mut vis_layer.kind {
        children.push(Arc::new(vis_roads1));
        children.push(Arc::new(vis_roads2));
    }

    let mut visible_layers = vec![Arc::new(vis_layer)];
    let private_layers = vec![super::native::layers::LockTree::from_node(&priv_layer)];
    super::native::layers::apply_private_layer_locks(&mut visible_layers, &private_layers);

    let r1 = visible_layers[0].children().unwrap()[0].clone();
    let r2 = visible_layers[0].children().unwrap()[1].clone();
    assert!(!r1.locked, "ambiguous duplicate visible name does not receive private lock");
    assert!(!r2.locked, "second duplicate visible name remains unlocked");
}

/// #9176: a file with more text objects than the page's type can be matched with each, all but one
/// of them made from its text document, opens with its layers, and what is locked in it stays
/// locked. Only the one text object whose type isn't made is matched with the page's type; the made
/// ones are weighed by where they lie. (Our own minimized copy of the reported file's structure:
/// about two thousand text objects whose type the text document makes, a few it can't, and as many
/// pieces of type on the page, with locked groups.)
#[test]
fn a_file_with_many_made_text_objects_and_one_unread_keeps_its_layers_and_locks() {
    // Every text object against every piece of the page's type is past `MAX_PAIRS` (four million).
    let many = 2050;
    let doc =
        last_frame_unread(&text_document(&[("Hi there\r", 0, (8200.0, 8180.0), (0.0, 0.0), 0.0), ("Odd\r", 0, (8200.0, 8160.0), (0.0, 0.0), 0.0)]));
    let locked_group = format!("1 A\nu\n{}\nU\n0 A\n", square(10, 10));
    let art = native_with_text(&layer("Map", true, &(locked_group + &text_object(0).repeat(many) + &text_object(1))), &doc);
    // The PDF part: the square, the made type where the text document puts it, once per text object,
    // and as many small pieces of type apart from one another, which the one text object whose type
    // isn't made takes.
    let mut page = pdf_part(10.0, 86.0);
    let layer_id = page.layers[0].id;
    let put = |page: &mut Document, at: (f64, f64), text: &str, size: f64| {
        let style = vectorcraft_doc::CharStyle { size, ..Default::default() };
        let text = vectorcraft_doc::TextObject::point(craft_geom::Point::new(at.0, at.1), text, style);
        let id = page.alloc_id();
        let end = page.layers[0].children().map_or(0, |c| c.len());
        page.insert(Some(layer_id), end, Node::new(id, NodeKind::Text(Box::new(text)))).unwrap();
    };
    for _ in 0..many {
        put(&mut page, (58.5, 38.5), "Hi there", 14.0);
    }
    for k in 0..many {
        // Down each column, so that no two pieces painted one after the other are on one line.
        put(&mut page, (1.0 + (k / 46) as f64 * 2.1, 1.0 + (k % 46) as f64 * 2.1), "o", 1.0);
    }
    let (d, w, read) = crate::layered_ai(&private(&art), page, vec![], false, false, 1.0).unwrap();
    assert!(read, "{w:?}");
    assert_eq!(names(&d), ["Map"], "{w:?}");
    let group = d.layers[0].children().and_then(|c| c.iter().find(|n| matches!(n.kind, NodeKind::Group { .. })));
    assert!(group.is_some_and(|g| g.locked), "the group locked in the file stays locked: {w:?}");
    assert!(all_texts(&d).iter().filter(|t| *t == "Hi there").count() >= many, "{w:?}");
}

/// The page's "2014" drawn as one piece 20 points across the art, and two text objects "20" and
/// "14" anchored at `twenty` and `fourteen`, set in the bundled Source Sans 3 at 14 points (a digit
/// 6.958 points wide) so that where they draw doesn't hang on the fonts installed.
fn word_of_two_text_objects(fourteen: f64, twenty: f64) -> crate::import::Imported {
    let stories = [("20\r", 0, (twenty, 8180.0), (0.0, 0.0), 0.0), ("14\r", 0, (fourteen, 8180.0), (0.0, 0.0), 0.0)];
    let doc = text_document(&stories).replacen("/0 (Helvetica)", "/0 (SourceSans3-Regular)", 1);
    let art = native_with_text(&layer("Art", true, &(text_object(0) + &text_object(1))), &doc);
    let page = "0 1 0 0 setcmykcolor /SourceSans3-Regular findfont 14 scalefont setfont 20 61.5 moveto (2014) show";
    import(&eps(page, &art)).unwrap()
}

/// Two neighbouring pieces of editable type and a spare insertion point, drawn as
/// one string on the page. The page may carry extra characters of its own.
fn word_beside_blank_point(blank: &str, at: usize, drawn: &str) -> crate::import::Imported {
    let stories = [
        ("20\r", 0, (8161.5, 8180.0), (0.0, 0.0), 0.0),
        ("14\r", 0, (8175.416, 8180.0), (0.0, 0.0), 0.0),
        (blank, 0, (8200.0, 8220.0), (0.0, 0.0), 0.0),
    ];
    let doc = text_document(&stories).replacen("/0 (Helvetica)", "/0 (SourceSans3-Regular)", 1);
    let mut body = vec![text_object(0), text_object(1)];
    body.insert(at, text_object(2));
    let art = native_with_text(&layer("Art", true, &body.concat()), &doc);
    let page = format!("0 1 0 0 setcmykcolor /SourceSans3-Regular findfont 14 scalefont setfont 20 61.5 moveto ({drawn}) show");
    import(&eps(&page, &art)).unwrap()
}

// Each file needs just one spare slot to expose the duplicate. Trying all three
// positions for each blank takes nine imports and can exceed 0.1 s in a debug build.
#[test]
fn an_empty_point_does_not_import_a_joined_word_twice() {
    for blank in ["\r", " \r", "    \r"] {
        for at in 0..=2 {
            let r = word_beside_blank_point(blank, at, "2014");
            assert_eq!(all_texts(&r.document), ["20", "14"], "{blank:?} at {at}: {:?}", r.warnings);
            assert!(!r.warnings.iter().any(|w| crate::is_loss(w)), "{:?}", r.warnings);
        }
    }
}

#[test]
fn an_empty_point_does_not_hide_signs_or_punctuation_on_the_page() {
    for drawn in ["20.14", "-2014", "2014%", "- 2014", "20 - 14"] {
        let r = word_beside_blank_point("\r", 1, drawn);
        let text = all_texts(&r.document);
        assert!(text.iter().any(|s| s == drawn), "{drawn}: {text:?}, {:?}", r.warnings);
    }
}

/// A sign with spaces around it is counted with the same signs elsewhere in the page's type: one
/// that a text object has doesn't stand for both.
#[test]
fn an_empty_point_does_not_hide_a_second_sign_on_the_page() {
    let stories = [
        ("-20\r", 0, (8161.5, 8180.0), (0.0, 0.0), 0.0),
        ("14\r", 0, (8182.6, 8180.0), (0.0, 0.0), 0.0),
        ("\r", 0, (8200.0, 8220.0), (0.0, 0.0), 0.0),
    ];
    let doc = text_document(&stories).replacen("/0 (Helvetica)", "/0 (SourceSans3-Regular)", 1);
    let art = native_with_text(&layer("Art", true, &(text_object(0) + &text_object(1) + &text_object(2))), &doc);
    for (drawn, texts) in [("-20 14", &["-20", "14"][..]), ("-20 - 14", &["-20", "14", "-20 - 14"])] {
        let page = format!("0 1 0 0 setcmykcolor /SourceSans3-Regular findfont 14 scalefont setfont 20 61.5 moveto ({drawn}) show");
        let r = import(&eps(&page, &art)).unwrap();
        assert_eq!(all_texts(&r.document), texts, "{drawn}: {:?}", r.warnings);
    }
}

/// A sign with spaces around it beside the letters and digits of one text object is that object's,
/// spelled another way, also where the page draws another text object in the same piece: the blank
/// one takes no copy. The object's one sign doesn't stand for two on the page.
#[test]
fn an_empty_point_takes_no_copy_of_type_the_page_spells_with_another_sign() {
    let stories = [
        ("+ 5555\r", 0, (8161.5, 8180.0), (0.0, 0.0), 0.0),
        ("77\r", 0, (8202.0, 8180.0), (0.0, 0.0), 0.0),
        ("\r", 0, (8200.0, 8220.0), (0.0, 0.0), 0.0),
    ];
    let doc = text_document(&stories).replacen("/0 (Helvetica)", "/0 (SourceSans3-Regular)", 1);
    let art = native_with_text(&layer("Art", true, &(text_object(0) + &text_object(1) + &text_object(2))), &doc);
    for (drawn, texts) in [
        ("(- 5555) show 60.5 61.5 moveto (77) show", &["+ 5555", "77"][..]),
        ("(- 5555 77) show", &["+ 5555", "77"]),
        ("(- 5555 - 77) show", &["+ 5555", "77", "- 5555 - 77"]),
        // The "%" is beside "77", which has no sign. "+ " is 9.758 points wide: the page draws the
        // numbers where the text objects have them, as a text object that the page draws elsewhere is
        // left out.
        ("9.758 0 rmoveto (5555 77 %) show", &["+ 5555", "77", "5555 77 %"]),
    ] {
        let page = format!("0 1 0 0 setcmykcolor /SourceSans3-Regular findfont 14 scalefont setfont 20 61.5 moveto {drawn}");
        let r = import(&eps(&page, &art)).unwrap();
        assert_eq!(all_texts(&r.document), texts, "{drawn}: {:?}", r.warnings);
    }
}

/// Each sign the page spells another way is matched with a sign of the text object it stands with. A
/// neighbor's own sign isn't used up for it, other signs may stand between it and its word, and a
/// spare sign of one text object doesn't stand for a sign beside another.
#[test]
fn an_empty_point_takes_page_signs_only_where_their_own_text_object_has_none() {
    // A digit is 6.958 points wide. The second text object starts just past the first one, or, in the
    // last two, where the page draws it: a text object that the page draws elsewhere can be left out.
    for (made, at, drawn, copied) in [
        (["+ 5555\r", "+ 77\r"], 8202.0, "- 5555 + 77", false),
        (["+ $ 5555\r", "77\r"], 8212.0, "- $ 5555 77", false),
        (["++5555\r", "77\r"], 8206.0, "- 5555 77 %", true),
        // "7777" isn't the "77" the "%" stands with, though it spells it.
        (["7777+\r", "77 $\r"], 8192.1, "7777 77 $ %", true),
        // The one "-" of the layers is the one in "-20".
        (["-20+\r", "14\r"], 8182.6, "-20 14 -", true),
    ] {
        let stories = [
            (made[0], 0, (8161.5, 8180.0), (0.0, 0.0), 0.0),
            (made[1], 0, (at, 8180.0), (0.0, 0.0), 0.0),
            ("\r", 0, (8200.0, 8220.0), (0.0, 0.0), 0.0),
        ];
        let doc = text_document(&stories).replacen("/0 (Helvetica)", "/0 (SourceSans3-Regular)", 1);
        let art = native_with_text(&layer("Art", true, &(text_object(0) + &text_object(1) + &text_object(2))), &doc);
        let page = format!("0 1 0 0 setcmykcolor /SourceSans3-Regular findfont 14 scalefont setfont 20 61.5 moveto ({drawn}) show");
        let r = import(&eps(&page, &art)).unwrap();
        let mut texts = made.map(str::trim_end).to_vec();
        if copied {
            texts.push(drawn);
        }
        assert_eq!(all_texts(&r.document), texts, "{drawn}: {:?}", r.warnings);
    }
}

/// "55" under an orange bar, the page drawing its digits seven spaces apart and `extra` after them,
/// with a blank text object in `blank`, its frame, over the bar.
fn spaced_digits_under_a_bar(blank: Option<&str>, extra: &str) -> crate::import::Imported {
    let mut stories = vec![("55\r", 0, (8161.5, 8180.0), (0.0, 0.0), 0.0)];
    let mut body = text_object(0) + "0 .5 1 0 k\n10 58 m\n70 58 L\n70 64 L\n10 64 L\nf\n";
    if blank.is_some() {
        stories.push(("\r", 0, (8161.5, 8220.0), (0.0, 0.0), 0.0));
        body += &text_object(1);
    }
    let mut doc = text_document(&stories).replacen("/0 (Helvetica)", "/0 (SourceSans3-Regular)", 1);
    if let Some(frame) = blank {
        // The blank story's own frame, the last one, in place of the first that every story names.
        let at = doc.rfind("/1 << /0 [ << /0 0 >> ]").unwrap();
        doc.replace_range(at..at + 23, "/1 << /0 [ << /0 1 >> ]");
        let at = doc.rfind("<< /0 << /0 [ 0 0 ] /2 << /2 [ 1 0 0 1 0 0 ] >> >> >>").unwrap();
        doc.replace_range(at..at + "<< /0 << /0 [ 0 0 ] /2 << /2 [ 1 0 0 1 0 0 ] >> >> >>".len(), frame);
    }
    let page = format!(
        "0 1 0 0 setcmykcolor /SourceSans3-Regular findfont 14 scalefont setfont 20 61.5 moveto (5       5) show \
         0 .5 1 0 setcmykcolor 10 58 moveto 70 58 lineto 70 64 lineto 10 64 lineto closepath fill {extra}"
    );
    import(&eps(&page, &native_with_text(&layer("Art", true, &body), &doc))).unwrap()
}

/// #13834: type that the page spells another way, here with its digits far apart, is still the type
/// its text object makes. A blank text object over the art above that type doesn't take a copy
/// of it: the file opens as it does without the blank one.
#[test]
fn a_blank_text_object_takes_no_copy_of_made_type_the_page_spaces_apart() {
    let point = "<< /0 << /0 [ 0 0 ] /2 << /2 [ 1 0 0 1 0 0 ] >> >> >>";
    let area = area_frame(10.0, 5.0, 40.0, 30.0);
    for (blank, texts) in [(None, &["55"][..]), (Some(point), &["55"]), (Some(area.as_str()), &["55", ""])] {
        let r = spaced_digits_under_a_bar(blank, "");
        assert_eq!(names(&r.document), ["Art"], "{blank:?}: {:?}", r.warnings);
        assert_eq!(all_texts(&r.document), texts, "{blank:?}: {:?}", r.warnings);
        // The bar stays over the digits.
        let art = r.document.layers[0].children().unwrap();
        assert!(matches!(art[0].kind, NodeKind::Text(_)) && matches!(art[1].kind, NodeKind::Path { .. }), "{blank:?}: {:?}", r.warnings);
        assert!(!r.warnings.iter().any(|w| crate::is_loss(w) || w.contains("in the order the page paints it")), "{blank:?}: {:?}", r.warnings);
    }
}

/// Beside such type, type of the page that no text object has still shows: the blank text object
/// holds it, and only it.
#[test]
fn a_blank_text_object_takes_only_page_type_no_text_object_has() {
    let point = "<< /0 << /0 [ 0 0 ] /2 << /2 [ 1 0 0 1 0 0 ] >> >> >>";
    let r = spaced_digits_under_a_bar(Some(point), "0 1 0 0 setcmykcolor 20 21.5 moveto (Other) show");
    assert_eq!(names(&r.document), ["Art"], "{:?}", r.warnings);
    assert_eq!(all_texts(&r.document), ["55", "Other"], "{:?}", r.warnings);
    assert!(!r.warnings.iter().any(|w| crate::is_loss(w)), "{:?}", r.warnings);
}

/// The page can draw a row of text objects as one piece, of which each covers less than half: the
/// piece is still their type, and a blank text object takes no copy of it.
#[test]
fn a_blank_text_object_takes_no_copy_of_a_row_the_page_draws_as_one() {
    let numbers = ["20\r", "31\r", "42\r", "53\r"];
    // Each number is two digits of 6.958 points, and a space is 2.8.
    let mut stories: Vec<Story<'_>> =
        numbers.iter().enumerate().map(|(k, n)| (*n, 0, (8161.5 + 16.716 * k as f64, 8180.0), (0.0, 0.0), 0.0)).collect();
    stories.push(("\r", 0, (8161.5, 8220.0), (0.0, 0.0), 0.0));
    let doc = text_document(&stories).replacen("/0 (Helvetica)", "/0 (SourceSans3-Regular)", 1);
    let body: String = (0..5).map(text_object).collect();
    let page = "0 1 0 0 setcmykcolor /SourceSans3-Regular findfont 14 scalefont setfont 20 61.5 moveto (20 31 42 53) show";
    let r = import(&eps(page, &native_with_text(&layer("Art", true, &body), &doc))).unwrap();
    assert_eq!(names(&r.document), ["Art"], "{:?}", r.warnings);
    assert_eq!(all_texts(&r.document), ["20", "31", "42", "53"], "{:?}", r.warnings);
    assert!(!r.warnings.iter().any(|w| crate::is_loss(w)), "{:?}", r.warnings);
}

/// Two nearby pieces on the same line form one page text object. The second piece spells part of
/// the first, but lies beyond the made type. The blank text object takes that piece alone.
#[test]
fn a_blank_text_object_takes_only_the_piece_beyond_made_type() {
    let stories = [("1234567890\r", 0, (8151.5, 8180.0), (0.0, 0.0), 0.0), ("\r", 0, (8151.5, 8220.0), (0.0, 0.0), 0.0)];
    let doc = text_document(&stories).replacen("/0 (Helvetica)", "/0 (SourceSans3-Regular)", 1);
    let art = native_with_text(&layer("Art", true, &(text_object(0) + &text_object(1))), &doc);
    // The first piece is just under 70 points wide, leaving a gap of about 3 points.
    let page = "0 1 0 0 setcmykcolor /SourceSans3-Regular findfont 14 scalefont setfont 10 61.5 moveto (1234567890) show \
                83 61.5 moveto (12) show";
    let r = import(&eps(page, &art)).unwrap();
    assert_eq!(names(&r.document), ["Art"], "{:?}", r.warnings);
    assert_eq!(all_texts(&r.document), ["1234567890", "12"], "{:?}", r.warnings);
}

/// So does a second piece of nothing but signs, which spells no word.
#[test]
fn a_blank_text_object_takes_only_the_marks_beyond_made_type() {
    let stories = [("1234567890\r", 0, (8151.5, 8180.0), (0.0, 0.0), 0.0), ("\r", 0, (8151.5, 8220.0), (0.0, 0.0), 0.0)];
    let doc = text_document(&stories).replacen("/0 (Helvetica)", "/0 (SourceSans3-Regular)", 1);
    let art = native_with_text(&layer("Art", true, &(text_object(0) + &text_object(1))), &doc);
    // The first piece is just under 70 points wide, leaving a gap of about 3 points.
    let page = "0 1 0 0 setcmykcolor /SourceSans3-Regular findfont 14 scalefont setfont 10 61.5 moveto (1234567890) show \
                83 61.5 moveto (##) show";
    let r = import(&eps(page, &art)).unwrap();
    assert_eq!(names(&r.document), ["Art"], "{:?}", r.warnings);
    assert_eq!(all_texts(&r.document), ["1234567890", "##"], "{:?}", r.warnings);
}

/// A sign the page draws just past made type, nearer than strokes round type reach, is not that
/// type's when the type has no such sign: the blank text object takes it.
#[test]
fn a_blank_text_object_takes_the_mark_just_past_made_type() {
    let stories = [("ABC\r", 0, (8161.5, 8180.0), (0.0, 0.0), 0.0), ("\r", 0, (8161.5, 8220.0), (0.0, 0.0), 0.0)];
    let doc = text_document(&stories).replacen("/0 (Helvetica)", "/0 (SourceSans3-Regular)", 1);
    let art = native_with_text(&layer("Art", true, &(text_object(0) + &text_object(1))), &doc);
    let page = "0 1 0 0 setcmykcolor /SourceSans3-Regular findfont 14 scalefont setfont 20 61.5 moveto (ABC) show \
                1 0 rmoveto (#) show";
    let r = import(&eps(page, &art)).unwrap();
    assert_eq!(names(&r.document), ["Art"], "{:?}", r.warnings);
    assert_eq!(all_texts(&r.document), ["ABC", "#"], "{:?}", r.warnings);
}

/// A blank text object takes the page's signs even when the box of hidden made type holds them.
#[test]
fn a_blank_text_object_takes_the_marks_over_hidden_made_type() {
    let stories = [
        ("ABC\r", 0, (8161.5, 8180.0), (0.0, 0.0), 0.0),
        ("\r", 0, (8200.0, 8220.0), (0.0, 0.0), 0.0),
        ("##\r", 0, (8161.5, 8220.0), (0.0, 0.0), 0.0),
    ];
    let doc = text_document(&stories).replacen("/0 (Helvetica)", "/0 (SourceSans3-Regular)", 1);
    let layers = layer("Art", true, &(text_object(0) + &text_object(1))) + &layer("Hidden", false, &text_object(2));
    let page = "0 1 0 0 setcmykcolor /SourceSans3-Regular findfont 14 scalefont setfont 20 61.5 moveto (ABC) show \
                20 21.5 moveto (##) show";
    let r = import(&eps(page, &native_with_text(&layers, &doc))).unwrap();
    assert_eq!(names(&r.document), ["Art", "Hidden"], "{:?}", r.warnings);
    assert!(text_of(&r.document.layers[0]).iter().any(|t| t.plain_text() == "##"), "{:?}", r.warnings);
}

/// Page type taken by a blank text object keeps the stroke drawn around it.
#[test]
fn a_blank_text_object_keeps_the_stroke_of_its_page_type() {
    let stories = [("ABC\r", 0, (8161.5, 8180.0), (0.0, 0.0), 0.0), ("\r", 0, (8161.5, 8220.0), (0.0, 0.0), 0.0)];
    let doc = text_document(&stories).replacen("/0 (Helvetica)", "/0 (SourceSans3-Regular)", 1);
    let art = native_with_text(&layer("Art", true, &(text_object(0) + &text_object(1))), &doc);
    let page = "0 1 0 0 setcmykcolor /SourceSans3-Regular findfont 14 scalefont setfont 20 61.5 moveto (ABC) show \
                20 21.5 moveto (Other) show 0 0 0 1 setcmykcolor 20 21.5 moveto (Other) false charpath 2 setlinewidth stroke";
    let r = import(&eps(page, &art)).unwrap();
    assert_eq!(names(&r.document), ["Art"], "{:?}", r.warnings);
    assert_eq!(all_texts(&r.document), ["ABC", "Other"], "{:?}", r.warnings);
    assert_eq!(kinds(&r.document.layers[0]), ["text", "text", "path"], "{:?}", r.warnings);
}

/// Type of the page that no text object says it owns goes with the type of the one text object that
/// the page has to draw, as it does without a blank text object, and not into the blank one.
#[test]
fn page_type_beside_an_unmade_text_object_does_not_go_to_the_blank_one() {
    let mut doc = text_document(&[("Note\r", 0, (8161.5, 8180.0), (0.0, 0.0), 0.0), ("\r", 0, (8161.5, 8220.0), (0.0, 0.0), 0.0)]).replacen(
        "/0 (Helvetica)",
        "/0 (SourceSans3-Regular)",
        1,
    );
    // The layers hold the second point frame of "Note", which isn't made: the page's "Note" is its type.
    let at = doc.find("/1 << /0 [ << /0 0 >> ]").unwrap();
    doc.replace_range(at..at + 23, "/1 << /0 [ << /0 0 >> << /0 1 >> ]");
    let layers = layer("Blank", true, &(square(80, 80) + &text_object(1))) + &layer("Art", true, &frame_object(0, 1));
    let page = format!(
        "{} 0 1 0 0 setcmykcolor /SourceSans3-Regular findfont 14 scalefont setfont 20 61.5 moveto (Note) show 20 21.5 moveto (Extra) show",
        page_square(80, 80)
    );
    let r = import(&eps(&page, &native_with_text(&layers, &doc))).unwrap();
    assert_eq!(names(&r.document), ["Blank", "Art"], "{:?}", r.warnings);
    assert_eq!(all_texts(&r.document), ["Note", "Extra"], "{:?}", r.warnings);
    assert_eq!(r.document.layers[0].children().unwrap().len(), 1, "only the square: {:?}", r.warnings);
    assert!(r.warnings.iter().any(|w| w.contains("with another's")), "{:?}", r.warnings);
}

/// A file with a blank insertion can still need its PDF part. Read that part
/// before deciding whether the insertion really has no text to take.
#[test]
fn an_empty_point_does_not_hide_page_only_words() {
    let stories = [("ABC\r", 0, (8161.5, 8180.0), (0.0, 0.0), 0.0), ("\r", 0, (8161.5, 8220.0), (0.0, 0.0), 0.0)];
    let doc = text_document(&stories).replacen("/0 (Helvetica)", "/0 (SourceSans3-Regular)", 1);
    let art = native_with_text(&layer("Art", true, &(text_object(0) + &text_object(1))), &doc);
    let page = "0 1 0 0 setcmykcolor /SourceSans3-Regular findfont 14 scalefont setfont 20 61.5 moveto (ABC) show 20 21.5 moveto (Other) show";
    let names = crate::NameEncoding::default();
    let Err(layers) = crate::ai_layers_alone(&private(&art), &[(100.0, 100.0)], 1.0, names, Default::default()) else {
        panic!("the editing copy alone cannot account for the page");
    };
    let visible =
        import(format!("%!PS-Adobe-3.0 EPSF-3.0\n%%BoundingBox: 0 0 100 100\n%%EndComments\n{page}\nshowpage\n%%EOF\n").as_bytes()).unwrap();
    let (d, notes, read) = crate::layered_ai_from(layers, visible.document, vec![], false, false, 1.0, names).unwrap();
    let mut texts = all_texts(&d);
    texts.sort();
    assert!(read, "{notes:?}");
    assert_eq!(texts, ["ABC", "Other"], "{notes:?}");
    assert!(!notes.iter().any(|w| crate::is_loss(w)), "{notes:?}");
}

/// The page can draw two text objects as one word: "20" and "14" set one after the other come out
/// of the page as one piece, "2014", that neither spells. The word is the last word of the one
/// joined to the first word of the one after it, so the page's type is theirs and nothing is noted
/// as left out.
#[test]
fn a_word_the_page_draws_from_two_text_objects_in_a_row_is_their_type() {
    let r = word_of_two_text_objects(8161.5 + 13.916, 8161.5);
    assert_eq!(names(&r.document), ["Art"], "{:?}", r.warnings);
    let texts: Vec<String> = text_of(&r.document.layers[0]).iter().map(|t| t.plain_text()).collect();
    assert_eq!(texts, ["20", "14"], "{:?}", r.warnings);
    assert!(!r.warnings.iter().any(|w| crate::is_loss(w)), "{:?}", r.warnings);
}

/// The two text objects the other way round ("14" before "20") don't make the page's "2014": its
/// word keeps the loss note.
#[test]
fn two_text_objects_the_other_way_round_arent_the_word_the_page_draws() {
    let r = word_of_two_text_objects(8161.5, 8161.5 + 13.916);
    assert!(r.warnings.iter().any(|w| w.contains("some of the page's type has no text object in the layers")), "{:?}", r.warnings);
}
