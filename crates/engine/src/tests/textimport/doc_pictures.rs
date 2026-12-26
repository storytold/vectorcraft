//! The inline and floating pictures of a placed Word 97-2003 document (File → Place), as inline
//! graphics of its text.

use std::io::Write;

use craft_geom::Rect;
use serde_json::{Value, json};
use vectorcraft_doc::{ImageObject, NodeKind, TextObject};

use super::super::docx_pictures::{ART, assert_near, assert_size, drawn, images, picture_symbols, shown, symbol};
use super::super::links::png;
use super::{HEADERS_PLACED, HEADERS_UNUSED, Word97, prls, prm0, session, with_headers};
use crate::*;

const RED: [u8; 3] = [220, 30, 30];
const DAMAGED: &str = "1 picture in the Word document was left out: missing from the document or damaged";
const LINKED: &str = "1 picture in the Word document was left out: linked to a file outside the document";
const FORMAT: &str = "1 picture in the Word document was left out: in a format that isn't placed from a Word document";
const SHAPES: &str = "the Word document's drawn shapes, and floating pictures in a group or filling a shape, were left out";
const UNREAD: &str = "the Word document's floating pictures and shapes that can't be read were left out";
const BLUE: [u8; 3] = [30, 60, 220];

/// The shape property that says which BLIP the picture is.
pub(crate) const PIB: (u16, i32) = (0x4104, 1);

/// A picture of the `Data` stream (a PICFAndOfficeArtData), built as \[MS-DOC\] and \[MS-ODRAW\] lay
/// one out.
#[derive(Clone)]
pub(crate) struct Stored {
    /// `mfpf.mm`: 0x64, or 0x66 for a picture that names a linked file, `name`.
    pub(crate) mm: u16,
    pub(crate) name: &'static str,
    /// `dxaGoal` and `dyaGoal`, and `mx` and `my`.
    pub(crate) goal: [i16; 2],
    pub(crate) scale: [u16; 2],
    /// The shape's flags.
    pub(crate) flags: u32,
    /// The properties of its first and its tertiary table.
    pub(crate) props: Vec<(u16, i32)>,
    pub(crate) tertiary: Vec<(u16, i32)>,
    /// Other records of the shape.
    pub(crate) records: Vec<Vec<u8>>,
    /// The BLIPs or FBSEs after the shape.
    pub(crate) files: Vec<Vec<u8>>,
}

impl Stored {
    /// A picture 72 by 36 points of the record `file`.
    pub(crate) fn of(file: Vec<u8>) -> Self {
        Self {
            mm: 0x64,
            name: "",
            goal: [1440, 720],
            scale: [1000, 1000],
            flags: 0,
            props: vec![PIB],
            tertiary: vec![],
            records: vec![],
            files: vec![file],
        }
    }

    pub(crate) fn bytes(&self) -> Vec<u8> {
        let table = |kind: u16, props: &[(u16, i32)]| {
            let entries: Vec<u8> = props.iter().flat_map(|(id, op)| [&id.to_le_bytes()[..], &op.to_le_bytes()].concat()).collect();
            record(props.len() as u16, kind, &entries)
        };
        let shape = record(75, 0xF00A, &[1025u32.to_le_bytes(), self.flags.to_le_bytes()].concat());
        let mut inside = [shape, table(0xF00B, &self.props), self.records.concat()].concat();
        if !self.tertiary.is_empty() {
            inside.extend(table(0xF122, &self.tertiary));
        }
        let name = if self.mm == 0x66 { [&[self.name.len() as u8], self.name.as_bytes()].concat() } else { vec![] };
        let rest = [name, record(0, 0xF004, &inside), self.files.concat()].concat();
        let mut picf = vec![0; 0x44];
        let mut put = |at: usize, bytes: &[u8]| picf[at..at + bytes.len()].copy_from_slice(bytes);
        put(0, &(0x44 + rest.len() as u32).to_le_bytes());
        put(4, &[0x44, 0]);
        put(6, &self.mm.to_le_bytes());
        put(28, &self.goal.map(i16::to_le_bytes).concat());
        put(32, &self.scale.map(u16::to_le_bytes).concat());
        [picf, rest].concat()
    }
}

/// A record of \[MS-ODRAW\]: its instance, type and body.
pub(crate) fn record(instance: u16, kind: u16, body: &[u8]) -> Vec<u8> {
    [&(instance << 4).to_le_bytes()[..], &kind.to_le_bytes(), &(body.len() as u32).to_le_bytes(), body].concat()
}

/// The BLIP of an image file: two unique identifiers if `instance` is odd, else one, a tag, and the
/// file.
pub(crate) fn blip(instance: u16, kind: u16, file: &[u8]) -> Vec<u8> {
    let ids = vec![0xAB; 16 + 16 * usize::from(instance & 1)];
    record(instance, kind, &[&ids[..], &[0xFF], file].concat())
}

/// The BLIP of the PNG `file`.
pub(crate) fn png_blip(file: &[u8]) -> Vec<u8> {
    blip(0x6E0, 0xF01E, file)
}

/// The BLIP of a metafile that gives its unpacked size as `size` and holds `stored`, compressed
/// with zlib (`compression` 0) or not (0xFE).
pub(crate) fn metafile_blip((instance, kind): (u16, u16), size: usize, compression: u8, stored: &[u8]) -> Vec<u8> {
    let header = [&(size as u32).to_le_bytes()[..], &[0; 24], &(stored.len() as u32).to_le_bytes(), &[compression, 0xFE]].concat();
    record(instance, kind, &[&[0xAB; 16][..], &header, stored].concat())
}

pub(crate) const EMF: (u16, u16) = (0x3D4, 0xF01A);
pub(crate) const WMF: (u16, u16) = (0x216, 0xF01B);
const PICT: (u16, u16) = (0x542, 0xF01C);

pub(crate) fn zlib(bytes: &[u8]) -> Vec<u8> {
    let mut packed = flate2::write::ZlibEncoder::new(vec![], flate2::Compression::default());
    packed.write_all(bytes).unwrap();
    packed.finish().unwrap()
}

/// A metafile 60 by 40 points with one rectangle.
pub(crate) fn metafile(kind: vectorcraft_metafile::Kind) -> Vec<u8> {
    let mut s = session();
    s.execute("shape.rectangle", &json!({"x": 0, "y": 0, "width": 60, "height": 40})).unwrap();
    vectorcraft_metafile::export(&s.doc().unwrap().doc, Rect::new(0.0, 0.0, 60.0, 40.0), kind).unwrap().bytes
}

/// The properties of a picture character whose picture is at `at` of the `Data` stream.
fn picture_at(at: i32) -> Vec<u8> {
    prls(&[(0x0855, &[1]), (0x6A03, &at.to_le_bytes())])
}

/// A document whose main text is `text`, each U+0001 of it with the next of `pictures`.
fn letter(text: &'static str, pictures: &[Stored]) -> Word97 {
    let (mut data, mut chpx) = (vec![], vec![]);
    for ((at, _), picture) in text.chars().enumerate().filter(|(_, c)| *c == '\u{1}').zip(pictures) {
        chpx.push((at as u32, at as u32 + 1, picture_at(data.len() as i32)));
        data.extend(picture.bytes());
    }
    assert_eq!(chpx.len(), pictures.len(), "each picture has a character");
    Word97 { pieces: vec![(text, true)], chpx, data, ..Word97::default() }
}

/// A shape with the identifier `id`, the flags `flags`, the properties `props` and the data `held` of
/// those whose value is its size.
pub(crate) fn shape(id: u32, flags: u32, props: &[(u16, i32)], held: &[u8]) -> Vec<u8> {
    let entries: Vec<u8> = props.iter().flat_map(|(id, op)| [&id.to_le_bytes()[..], &op.to_le_bytes()].concat()).collect();
    let table = record(props.len() as u16, 0xF00B, &[&entries[..], held].concat());
    record(0, 0xF004, &[record(75, 0xF00A, &[id.to_le_bytes(), flags.to_le_bytes()].concat()), table].concat())
}

/// An FBSE that holds `file` and gives the place `place` in the WordDocument stream.
fn entry(place: u32, file: &[u8]) -> Vec<u8> {
    record(6, 0xF007, &[&[0; 28][..], &place.to_le_bytes(), &[0; 4], file].concat())
}

/// The OfficeArtContent of a document whose drawings share the files `store`: one of the headers and
/// footers with a shape that has the identifier 1025, then the main text's with `shapes`.
pub(crate) fn drawing(store: &[Vec<u8>], shapes: &[Vec<u8>]) -> Vec<u8> {
    drawings(store, &[shape(1025, 0, &[(0x4104, 9)], &[])], shapes)
}

/// The OfficeArtContent of a document whose drawings share the files `store`: the one of the headers
/// and footers with the shapes `headers`, then the main text's with `shapes`.
fn drawings(store: &[Vec<u8>], headers: &[Vec<u8>], shapes: &[Vec<u8>]) -> Vec<u8> {
    let of = |shapes: &[Vec<u8>]| {
        // The group of all shapes, whose first shape stands for it.
        let all = record(0, 0xF003, &[shape(1024, 5, &[], &[]), shapes.concat()].concat());
        record(0, 0xF002, &[record(1, 0xF008, &[0; 8]), all].concat())
    };
    let files = record(store.len() as u16, 0xF001, &store.concat());
    let all = record(0, 0xF000, &[record(0, 0xF006, &[0; 16]), files].concat());
    [all, vec![1], of(headers), vec![0], of(shapes)].concat()
}

/// A document whose main text is `text`, each U+0008 of it the anchor of a shape 72 by 36 points, whose
/// identifiers go from 1025 on, with the drawing of `store` and `shapes`.
pub(super) fn floating(text: &'static str, store: &[Vec<u8>], shapes: &[Vec<u8>]) -> Word97 {
    let places = text.chars().enumerate().filter(|(_, c)| *c == '\u{8}').map(|(at, _)| at as u32);
    let anchors: Vec<_> = places.zip(1025..).collect();
    Word97 {
        pieces: vec![(text, true)],
        rects: vec![[-100, 200, 1340, 920]; anchors.len()],
        anchors,
        drawing: drawing(store, shapes),
        ..Word97::default()
    }
}

/// The type `doc` places in `s`, and the command's warnings.
pub(super) fn place(s: &mut Session, doc: &Word97) -> (TextObject, Vec<String>) {
    let r = s.execute("file.place", &json!({"name": "a.doc", "dataBase64": vectorcraft_format::base64_encode(&doc.build())})).unwrap();
    let warnings = r["warnings"].as_array().map_or(vec![], |w| w.iter().filter_map(Value::as_str).map(str::to_string).collect());
    let node = s.doc().unwrap().doc.node(NodeId(r["ids"][0].as_u64().unwrap())).unwrap().clone();
    let NodeKind::Text(t) = node.kind else { panic!("not type") };
    (*t, warnings)
}

/// An inline picture is one character of the text where it is in the file, at the size its PICF
/// gives, standing on the baseline; the text, the symbol and the image are one undo step.
#[test]
fn an_inline_picture_of_a_doc_is_an_inline_graphic_of_the_text() {
    let mut s = session();
    let picture = Stored { scale: [1000, 500], ..Stored::of(png_blip(&png(20, 10, RED))) };
    let (t, warnings) = place(&mut s, &letter("Before \u{1} after\r", &[picture]));
    assert_eq!(t.plain_text(), format!("Before {ART} after"));
    assert_eq!(shown(&t), ["Picture"]);
    assert_eq!(warnings, Vec::<String>::new());
    let art = drawn(&t);
    let [(bounds, baseline)] = art[..] else { panic!("one graphic: {art:?}") };
    assert_size(bounds, (72.0, 18.0));
    assert_near(bounds.y1, baseline);
    let pictures = images(&symbol(&s, "Picture"));
    let [image] = &pictures[..] else { panic!("one image: {pictures:?}") };
    assert_eq!((image.width, image.height), (20, 10));
    assert!(image.link.is_none(), "embedded");
    s.execute("edit.undo", &json!({})).unwrap();
    assert_eq!(picture_symbols(&s), 0, "one undo step takes the symbol out");
    let mut left = 0;
    s.doc().unwrap().doc.walk(|n| left += usize::from(matches!(n.kind, NodeKind::Text(_))));
    assert_eq!(left, 0, "and the text");
}

/// A crop shows part of the image at the picture's size, a turn turns the box, and a flip mirrors
/// it.
#[test]
fn a_picture_of_a_doc_is_cropped_turned_and_flipped() {
    let mut s = session();
    let of = |flags: u32, props: &[(u16, i32)]| Stored {
        goal: [1200, 400],
        flags,
        props: [&[PIB], props].concat(),
        ..Stored::of(png_blip(&png(20, 10, RED)))
    };
    // A quarter off the left and half off the bottom; a quarter turn; fFlipH.
    let pictures = [of(0, &[(0x0102, 0x4000), (0x0101, 0x8000)]), of(0, &[(0x0004, 90 << 16)]), of(0x40, &[])];
    let (t, warnings) = place(&mut s, &letter("\u{1}\r\u{1}\r\u{1}\r", &pictures));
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
    // Turned clockwise, the image's left side is at the top; flipped, it is on the right.
    let turned = image("Picture 2").xf;
    assert_near((turned * craft_geom::Point::new(0.0, 5.0)).y, -30.0);
    let flipped = image("Picture 3").xf;
    assert_near((flipped * craft_geom::Point::new(0.0, 5.0)).x, 30.0);
}

/// `sprmCPlain` keeps the picture of the character it is applied to. A picture in hidden or deleted
/// text or in a field's instructions is left out with the text, and the data of a form field is no
/// picture.
#[test]
fn only_the_pictures_of_a_doc_that_show_are_placed() {
    let picture = Stored::of(png_blip(&png(20, 10, RED)));
    let with = |more: &[(u16, &[u8])]| [picture_at(0), prls(more)].concat();
    let doc = Word97 {
        // Pictures at 1, at 5 in a field's instructions, at 7 in its result, at 10 in hidden and at
        // 12 in deleted text; data at 14 by the run's properties and at 15 by its piece's.
        pieces: vec![("a\u{1}\u{13} X\u{1}\u{14}\u{1}\u{15}b\u{1}c\u{1}d\u{1}", true), ("\u{1}e\r", true)],
        prms: vec![0, prm0(0x47, 1)],
        chpx: vec![
            (1, 2, with(&[(0x2A33, &[0])])),
            (5, 6, with(&[])),
            (7, 8, with(&[])),
            (10, 11, with(&[(0x083C, &[1])])),
            (12, 13, with(&[(0x0800, &[1])])),
            (14, 15, with(&[(0x0806, &[1])])),
            (15, 16, with(&[])),
        ],
        data: picture.bytes(),
        ..Word97::default()
    };
    let mut s = session();
    let (t, warnings) = place(&mut s, &doc);
    let art = ART.to_string();
    let runs: Vec<_> = t.runs.iter().map(|r| r.text.as_str()).collect();
    assert_eq!(runs, ["a", &art, &art, "bcde"], "the text around what is left out stays one run");
    assert_eq!(shown(&t), ["Picture", "Picture"], "a picture shown twice is one symbol");
    assert_eq!(
        warnings,
        [
            "the Word document's fields were placed as the text of their results",
            "the Word document's tracked changes were accepted: deleted text was left out and inserted text kept",
        ]
    );
}

#[test]
fn a_picture_of_a_doc_in_a_footnote_is_placed_in_the_note() {
    let picture = Stored::of(png_blip(&png(20, 10, RED)));
    let doc = Word97 {
        ccp_text: Some(3),
        stories: [5, 0, 0, 0, 0, 0],
        note_refs: [vec![(1, 1)], vec![]],
        note_cps: [vec![0, 4, 5], vec![]],
        ..letter("a\u{2}\r\u{2} \u{1}\r\r", &[picture])
    };
    let mut s = session();
    let (t, warnings) = place(&mut s, &doc);
    assert_eq!(t.plain_text(), format!("a1\n1 {ART}"));
    assert_eq!(shown(&t), ["Picture"]);
    assert_eq!(warnings, ["the Word document's footnotes were placed after its text, numbered from 1"]);
}

/// A picture alone in a table cell is separated from the cell before it, and one that ends a
/// paragraph stays in it.
#[test]
fn a_picture_of_a_doc_in_a_table_cell_or_at_the_end_of_a_paragraph_stays_there() {
    let in_table = prls(&[(0x2416, &[1])]);
    let picture = Stored::of(png_blip(&png(20, 10, RED)));
    let mut doc = letter("a\u{7}\u{1}\u{7}\u{7}end\u{1}\rlast\r", &[picture.clone(), Stored { goal: [400, 200], ..picture }]);
    // Marks: the cells' at 1 and 3, the row's at 4, and the paragraphs' at 9 and 14.
    let row = prls(&[(0x2416, &[1]), (0x2417, &[1])]);
    doc.papx = vec![(1, 0, in_table.clone()), (3, 0, in_table), (4, 0, row), (9, 0, vec![]), (14, 0, vec![])];
    let mut s = session();
    let (t, warnings) = place(&mut s, &doc);
    assert_eq!(t.plain_text(), format!("a\t{ART}\nend{ART}\nlast"));
    assert_eq!(shown(&t), ["Picture", "Picture 2"]);
    assert_eq!(warnings, ["the Word document's tables were placed as paragraphs with their cells separated by tabs"]);
}

/// A picture's file is a BLIP, or a BLIP inside an FBSE, with one or two identifiers; a bitmap has no
/// file header, and a metafile is compressed or not.
#[test]
fn the_pictures_of_a_doc_are_read_in_each_form_they_are_stored_in() {
    use vectorcraft_metafile::Kind;
    let red = png(20, 10, RED);
    // The name's size, 4 bytes, is the 34th byte before it.
    let mut entry = [0; 36];
    entry[33] = 4;
    let entry = record(6, 0xF007, &[&entry[..], b"a\0\0\0", &png_blip(&red)].concat());
    // A bitmap of 4 by 2 pixels: a BITMAPINFOHEADER and two rows.
    let mut bitmap: Vec<u8> = [40u32, 4, 2, 1 | (24 << 16), 0, 24, 0, 0, 0, 0].iter().flat_map(|v| v.to_le_bytes()).collect();
    bitmap.extend([90; 24]);
    let (emf, wmf, pict) = (metafile(Kind::Emf), metafile(Kind::Wmf), metafile(Kind::Pict));
    // Without the 512 bytes a PICT file starts with.
    let pict = &pict[512..];
    let files = [
        blip(0x6E1, 0xF01E, &red),
        entry,
        blip(0x7A8, 0xF01F, &bitmap),
        metafile_blip(EMF, emf.len(), 0, &zlib(&emf)),
        // Without the 22 bytes of the placeable header, as a BLIP holds one.
        metafile_blip(WMF, wmf.len() - 22, 0xFE, &wmf[22..]),
        metafile_blip(PICT, pict.len(), 0, &zlib(pict)),
    ];
    let widths = [20.0, 30.0, 40.0, 50.0, 60.0, 70.0];
    let pictures: Vec<_> = files.into_iter().zip(widths).map(|(file, w)| Stored { goal: [w as i16 * 20, 400], ..Stored::of(file) }).collect();
    let mut s = session();
    let (t, warnings) = place(&mut s, &letter("\u{1}\u{1}\u{1}\u{1}\u{1}\u{1}\r", &pictures));
    assert_eq!(warnings.iter().filter(|w| w.contains("left out")).count(), 0, "{warnings:?}");
    let names = shown(&t);
    assert_eq!(names, ["Picture", "Picture 2", "Picture 3", "Picture 4", "Picture 5", "Picture 6"]);
    let art = drawn(&t);
    assert_eq!(art.len(), 6);
    for ((bounds, _), w) in art.iter().zip(widths) {
        assert_size(*bounds, (w, 20.0));
    }
    let sizes: Vec<Vec<_>> = names.iter().map(|name| images(&symbol(&s, name)).iter().map(|im| (im.width, im.height)).collect()).collect();
    assert_eq!(sizes, [vec![(20, 10)], vec![(20, 10)], vec![(4, 2)], vec![], vec![], vec![]]);
    for name in &names[3..] {
        let mut paths = 0;
        symbol(&s, name).walk(&mut |n| paths += usize::from(matches!(&n.kind, NodeKind::Path { clipping: false, .. })));
        assert!(paths > 0, "{name}: the rectangle is a path");
    }
}

/// A picture that can't be placed is left out with a warning that says why, and the text is placed.
#[test]
fn pictures_of_a_doc_that_cant_be_read_are_left_out() {
    let good = Stored::of(png_blip(&png(20, 10, RED)));
    let one = |picture: Stored| letter("a\u{1}b\r", &[picture]);
    let at = |location: i32| Word97 { chpx: vec![(1, 2, picture_at(location))], ..one(good.clone()) };
    let mut longer = one(good.clone());
    longer.data[0] += 1;
    let mut s = session();
    for (case, doc, warning) in [
        ("only linked", one(Stored { mm: 0x66, name: "C:\\logo.png", files: vec![], ..good.clone() }), LINKED),
        ("only linked, with an FBSE", one(Stored { mm: 0x66, name: "C:\\logo.png", ..Stored::of(record(6, 0xF007, &[0; 36])) }), LINKED),
        ("an FBSE without a BLIP", one(Stored::of(record(6, 0xF007, &[0; 36]))), DAMAGED),
        ("linked by its flags", one(Stored { props: vec![PIB, (0x0106, 0xC)], files: vec![], ..good.clone() }), LINKED),
        ("another kind of PICF", one(Stored { mm: 8, ..good.clone() }), FORMAT),
        ("a PDF file", one(Stored::of(png_blip(b"%PDF-1.4"))), FORMAT),
        ("an SVG file", one(Stored::of(png_blip(br#"<svg xmlns="http://www.w3.org/2000/svg" width="9" height="9"/>"#))), FORMAT),
        ("no file", one(Stored { files: vec![], ..good.clone() }), DAMAGED),
        ("a size past the end of the stream", longer, DAMAGED),
        ("a place before the stream", at(-1), DAMAGED),
        ("a place after the stream", at(i32::MAX), DAMAGED),
        ("no Data stream", Word97 { data: vec![], ..one(good.clone()) }, DAMAGED),
        ("no place", Word97 { chpx: vec![(1, 2, prls(&[(0x0855, &[1])]))], ..one(good.clone()) }, DAMAGED),
    ] {
        let (t, warnings) = place(&mut s, &doc);
        assert_eq!((t.plain_text().as_str(), warnings), ("ab", vec![warning.to_string()]), "{case}");
    }
    // A picture character that has its place but not the mark of a special character is placed.
    let unmarked = Word97 { chpx: vec![(1, 2, prls(&[(0x6A03, &[0; 4])]))], ..one(good.clone()) };
    let (t, warnings) = place(&mut s, &unmarked);
    assert_eq!((t.plain_text(), warnings), (format!("a{ART}b"), vec![]));
    // The embedded copy of a linked picture is the one placed.
    let (t, warnings) = place(&mut s, &one(Stored { mm: 0x66, name: "C:\\logo.png", ..good }));
    assert_eq!((t.plain_text(), warnings), (format!("a{ART}b"), vec![]));
}

/// A picture whose crop leaves less than a thousandth of its image is left out without a warning,
/// whether its file is in the document, linked or missing. With a larger part left, a linked or
/// missing one has its warning.
#[test]
fn a_picture_of_a_doc_cropped_away_is_left_out_without_a_warning() {
    // Half of the picture is cut from its top, and `bottom` from its bottom.
    fn cropped(bottom: i32) -> Stored {
        Stored { props: vec![PIB, (0x0100, 0x8000), (0x0101, bottom)], ..Stored::of(png_blip(&png(20, 10, RED))) }
    }
    let linked = |bottom: i32| Stored { mm: 0x66, name: "C:\\logo.png", files: vec![], ..cropped(bottom) };
    let missing = |bottom: i32| Stored { files: vec![], ..cropped(bottom) };
    let mut s = session();
    for (picture, part, warnings) in [
        (cropped as fn(i32) -> Stored, format!("a{ART}b"), vec![]),
        (linked, "ab".to_string(), vec![LINKED.to_string()]),
        (missing, "ab".to_string(), vec![DAMAGED.to_string()]),
    ] {
        // Nothing is left of its height, or 0.05% is.
        for bottom in [0x8000, 0x7FE0] {
            let (t, none) = place(&mut s, &letter("a\u{1}b\r", &[picture(bottom)]));
            assert_eq!((t.plain_text().as_str(), none), ("ab", vec![]), "{bottom:#x}");
        }
        let (t, found) = place(&mut s, &letter("a\u{1}b\r", &[picture(0x4000)]));
        assert_eq!((t.plain_text(), found), (part, warnings));
    }
}

/// A floating picture is one character of the text where its anchor is, as large as the anchor's
/// rectangle. Its shape is that of the main text's drawing, not the one of the headers with the same
/// identifier.
#[test]
fn a_floating_picture_of_a_doc_is_placed_where_its_anchor_is() {
    let mut s = session();
    let doc = floating("Before \u{8} after\r", &[entry(u32::MAX, &png_blip(&png(20, 10, RED)))], &[shape(1025, 0, &[PIB], &[])]);
    let (t, warnings) = place(&mut s, &doc);
    assert_eq!((t.plain_text(), warnings), (format!("Before {ART} after"), vec![]));
    assert_eq!(shown(&t), ["Picture"]);
    let art = drawn(&t);
    let [(bounds, baseline)] = art[..] else { panic!("one graphic: {art:?}") };
    assert_size(bounds, (72.0, 36.0));
    assert_near(bounds.y1, baseline);
    let pictures = images(&symbol(&s, "Picture"));
    let [image] = &pictures[..] else { panic!("one image: {pictures:?}") };
    assert_eq!((image.width, image.height), (20, 10));
    // Without a rectangle, the picture has the size of its file: 20 by 10 pixels.
    let inline = letter("\u{1}\r", &[Stored { goal: [0, 0], ..Stored::of(png_blip(&png(20, 10, RED))) }]);
    let natural = drawn(&place(&mut s, &inline).0)[0].0;
    let (t, warnings) = place(&mut s, &Word97 { rects: vec![], ..doc });
    assert_eq!(warnings, Vec::<String>::new());
    assert_size(drawn(&t)[0].0, (natural.width(), natural.height()));
}

/// The document's store has a picture's file itself, in an FBSE or at the place in the WordDocument
/// stream that an FBSE gives; several pictures can show one of them. A shape can also hold its file.
#[test]
fn the_floating_pictures_of_a_doc_are_read_from_each_place_they_are_stored_in() {
    let (red, blue) = (png_blip(&png(20, 10, RED)), png_blip(&png(8, 4, BLUE)));
    // The stream has the files from its byte 900 on, the second one inside another FBSE.
    let store = [entry(900, &[]), blue.clone(), entry(900 + red.len() as u32, &[])];
    let held = (0xC104, blue.len() as i32);
    let shapes = [
        shape(1025, 0, &[(0x4104, 1)], &[]),
        shape(1026, 0, &[(0x4104, 2)], &[]),
        shape(1027, 0, &[(0x4104, 1)], &[]),
        shape(1028, 0, &[(0x4104, 3)], &[]),
        // Other data comes before the file.
        shape(1029, 0, &[(0x8080, 3), held], &[&[1, 2, 3][..], &blue].concat()),
    ];
    let widths = [20.0, 30.0, 40.0, 50.0, 60.0];
    let doc = Word97 {
        delayed: [&red[..], &entry(u32::MAX, &png_blip(&png(6, 3, RED)))].concat(),
        rects: widths.iter().map(|w| [0, 0, *w as i32 * 20, 400]).collect(),
        ..floating("a\u{8}b\u{8}c\u{8}\u{8}d\u{8}\r", &store, &shapes)
    };
    let mut s = session();
    let (t, warnings) = place(&mut s, &doc);
    assert_eq!((t.plain_text(), warnings), (format!("a{ART}b{ART}c{ART}{ART}d{ART}"), vec![]));
    let names = shown(&t);
    assert_eq!(names, ["Picture", "Picture 2", "Picture 3", "Picture 4", "Picture 5"]);
    let art = drawn(&t);
    assert_eq!(art.len(), 5);
    for ((bounds, _), w) in art.iter().zip(widths) {
        assert_size(*bounds, (w, 20.0));
    }
    let sizes: Vec<Vec<_>> = names.iter().map(|name| images(&symbol(&s, name)).iter().map(|im| (im.width, im.height)).collect()).collect();
    assert_eq!(sizes, [vec![(20, 10)], vec![(8, 4)], vec![(20, 10)], vec![(6, 3)], vec![(8, 4)]]);
}

/// A crop shows part of the image at the size of the anchor's rectangle, a turn turns the rectangle,
/// and a flip mirrors it.
#[test]
fn a_floating_picture_of_a_doc_is_cropped_turned_and_flipped() {
    let shapes = [
        // A quarter off the left and half off the bottom; a quarter turn; fFlipH.
        shape(1025, 0, &[(0x0102, 0x4000), (0x0101, 0x8000), PIB], &[]),
        shape(1026, 0, &[(0x0004, 90 << 16), PIB], &[]),
        shape(1027, 0x40, &[PIB], &[]),
    ];
    let mut s = session();
    let (t, warnings) = place(&mut s, &floating("\u{8}\r\u{8}\r\u{8}\r", &[png_blip(&png(20, 10, RED))], &shapes));
    assert_eq!(warnings, Vec::<String>::new());
    assert_eq!(shown(&t), ["Picture", "Picture 2", "Picture 3"]);
    let art = drawn(&t);
    assert_eq!(art.len(), 3);
    for ((bounds, _), size) in art.iter().zip([(72.0, 36.0), (36.0, 72.0), (72.0, 36.0)]) {
        assert_size(*bounds, size);
    }
    let image = |name: &str| images(&symbol(&s, name))[0].clone();
    // The picture shows three quarters of the image's width and half its height.
    let cropped = image("Picture");
    let whole = cropped.xf.transform_rect_bbox(Rect::new(0.0, 0.0, f64::from(cropped.width), f64::from(cropped.height)));
    assert_size(whole, (96.0, 72.0));
    assert_near(whole.x1, 36.0);
    assert_near(whole.y0, -18.0);
    // Turned clockwise, the image's left side is at the top; flipped, it is on the right.
    assert_near((image("Picture 2").xf * craft_geom::Point::new(0.0, 5.0)).y, -36.0);
    assert_near((image("Picture 3").xf * craft_geom::Point::new(0.0, 5.0)).x, 36.0);
}

/// Of two anchors next to each other, that of a text box places it after the text and that of a picture
/// places the picture in the text.
#[test]
fn a_floating_picture_of_a_doc_next_to_the_anchor_of_a_text_box_is_placed() {
    let shapes = [shape(1025, 0, &[], &[]), shape(1026, 0, &[PIB], &[])];
    let doc = Word97 {
        ccp_text: Some(5),
        stories: [0, 0, 0, 0, 5, 0],
        box_cps: vec![0, 4, 5],
        boxes: vec![(0, 1025), (1, 0)],
        ..floating("a\u{8}\u{8}b\rBox\r\r", &[png_blip(&png(20, 10, RED))], &shapes)
    };
    let (t, warnings) = place(&mut session(), &doc);
    assert_eq!(t.plain_text(), format!("a{ART}b\nBox"));
    assert_eq!(warnings, ["the Word document's text boxes were placed after its text"]);
}

/// The floating pictures of headers and footers are placed in their text. Their anchors and shapes have
/// lists of their own, whose identifiers can be those of the main text's shapes.
#[test]
fn the_floating_pictures_of_the_headers_and_footers_of_a_doc_are_placed_in_them() {
    let store = [png_blip(&png(20, 10, RED)), png_blip(&png(8, 4, BLUE))];
    let of = |id: u32, file: i32| shape(id, 0, &[(0x4104, file)], &[]);
    // In the header document, the odd pages' header is 5 to 9 with an anchor at 6, their footer 9 to 12
    // with one at 9, and the first page's header, which is not used, starts at 12 with one at 13.
    let doc = Word97 {
        anchors: vec![(2, 1025)],
        header_anchors: vec![(6, 1025), (9, 1026), (13, 1027)],
        rects: vec![[0, 0, 1440, 720], [0, 0, 1200, 400], [0, 0, 600, 200]],
        drawing: drawings(&store, &[of(1025, 2), of(1026, 1), of(1027, 1)], &[of(1025, 1)]),
        ..with_headers("Ma\u{8}in\r", &[["", "o\u{8}\r", "", "\u{8}\r", "f\u{8}\r", ""]])
    };
    let mut s = session();
    let (t, warnings) = place(&mut s, &doc);
    assert_eq!(t.plain_text(), format!("Ma{ART}in\no{ART}\n{ART}"));
    assert_eq!(warnings, [HEADERS_PLACED, HEADERS_UNUSED]);
    let names = shown(&t);
    assert_eq!(names, ["Picture", "Picture 2", "Picture 3"]);
    let art = drawn(&t);
    assert_eq!(art.len(), 3);
    for ((bounds, _), size) in art.iter().zip([(72.0, 36.0), (60.0, 20.0), (30.0, 10.0)]) {
        assert_size(*bounds, size);
    }
    let sizes: Vec<Vec<_>> = names.iter().map(|name| images(&symbol(&s, name)).iter().map(|im| (im.width, im.height)).collect()).collect();
    assert_eq!(sizes, [vec![(20, 10)], vec![(8, 4)], vec![(20, 10)]]);
    // Without the list of their anchors, only the main text's is placed.
    let (t, warnings) = place(&mut s, &Word97 { header_anchors: vec![], ..doc });
    assert_eq!(t.plain_text(), format!("Ma{ART}in\no"));
    assert_eq!(warnings, [UNREAD, HEADERS_PLACED, HEADERS_UNUSED]);
}

/// A shape of the main text and one of a header that have the same identifier and each hold a file show
/// their own.
#[test]
fn floating_pictures_of_a_doc_that_hold_their_files_show_their_own_in_a_header() {
    let of = |color: [u8; 3], width: u32| {
        let file = png_blip(&png(width, 4, color));
        shape(1025, 0, &[(0xC104, file.len() as i32)], &file)
    };
    let doc = Word97 {
        anchors: vec![(1, 1025)],
        header_anchors: vec![(6, 1025)],
        rects: vec![[0, 0, 1440, 720]; 2],
        drawing: drawings(&[], &[of(BLUE, 8)], &[of(RED, 20)]),
        ..with_headers("M\u{8}\r", &[["", "o\u{8}\r", "", "", "", ""]])
    };
    let mut s = session();
    let (t, warnings) = place(&mut s, &doc);
    assert_eq!((t.plain_text(), warnings), (format!("M{ART}\no{ART}"), vec![HEADERS_PLACED.to_string()]));
    let names = shown(&t);
    assert_eq!(names, ["Picture", "Picture 2"]);
    let widths: Vec<Vec<_>> = names.iter().map(|name| images(&symbol(&s, name)).iter().map(|im| im.width).collect()).collect();
    assert_eq!(widths, [[20], [8]]);
}

/// A floating picture anchored in hidden or deleted text or in a field's instructions is left out with
/// the text, without a warning of its own.
#[test]
fn only_the_floating_pictures_of_a_doc_that_show_are_placed() {
    // Anchors at 1 in hidden text, at 3 in deleted text, at 7 in a field's instructions, at 9 in its
    // result and at 12.
    let shapes: Vec<_> = (1025..1030).map(|id| shape(id, 0, &[PIB], &[])).collect();
    let doc = Word97 {
        chpx: vec![(1, 2, prls(&[(0x083C, &[1])])), (3, 4, prls(&[(0x0800, &[1])]))],
        ..floating("a\u{8}b\u{8}\u{13} X\u{8}\u{14}\u{8}\u{15}c\u{8}\r", &[png_blip(&png(20, 10, RED))], &shapes)
    };
    let (t, warnings) = place(&mut session(), &doc);
    assert_eq!(t.plain_text(), format!("ab{ART}c{ART}"));
    assert_eq!(shown(&t), ["Picture", "Picture"], "a picture shown twice is one symbol");
    assert_eq!(
        warnings,
        [
            "the Word document's fields were placed as the text of their results",
            "the Word document's tracked changes were accepted: deleted text was left out and inserted text kept",
        ]
    );
}

/// A floating shape that can't be placed is left out with a warning that says why, and the text is
/// placed.
#[test]
fn floating_shapes_of_a_doc_that_cant_be_placed_are_left_out() {
    let good = png_blip(&png(20, 10, RED));
    let of = |props: &[(u16, i32)]| shape(1025, 0, props, &[]);
    let linked = (0x0106, 0xC);
    let group = record(0, 0xF003, &[shape(1025, 1, &[], &[]), shape(1026, 2, &[PIB], &[])].concat());
    // The shape's own two records and 255 after them: one more than are read.
    let long = [of(&[PIB]), record(0, 0xF011, &[]).repeat(255)].concat();
    let mut s = session();
    for (case, file, shape, warning) in [
        ("only linked", good.clone(), of(&[(0x4104, 0), linked]), Some(LINKED)),
        ("only linked, without a pib", good.clone(), of(&[linked]), Some(LINKED)),
        ("only linked, with an FBSE", entry(u32::MAX, &[]), of(&[PIB, linked]), Some(LINKED)),
        ("a pib of 0", good.clone(), of(&[(0x4104, 0)]), Some(SHAPES)),
        ("a pib one past the store", good.clone(), of(&[(0x4104, 2)]), Some(DAMAGED)),
        ("a negative pib", good.clone(), of(&[(0x4104, -1)]), Some(DAMAGED)),
        ("a pib that holds more than there is", good.clone(), of(&[(0xC104, 90)]), Some(DAMAGED)),
        ("an FBSE without a file", entry(u32::MAX, &[]), of(&[PIB]), Some(DAMAGED)),
        ("a file past the end of the stream", entry(1 << 30, &[]), of(&[PIB]), Some(DAMAGED)),
        ("a place without a file", entry(0, &[]), of(&[PIB]), Some(DAMAGED)),
        ("another record in the store", record(0, 0xF00A, &[0; 40]), of(&[PIB]), Some(DAMAGED)),
        ("a PDF file", png_blip(b"%PDF-1.4"), of(&[PIB]), Some(FORMAT)),
        ("a drawn shape", good.clone(), of(&[]), Some(SHAPES)),
        ("a shape that a picture fills", good.clone(), of(&[(0x4186, 1)]), Some(SHAPES)),
        ("a group with a picture", good.clone(), group, Some(SHAPES)),
        ("a hidden picture", good.clone(), of(&[PIB, (0x03BF, 0x2_0002)]), None),
        ("a picture cropped away", good.clone(), of(&[(0x0100, 0x8000), (0x0101, 0x8000), PIB]), None),
        ("a deleted shape", good.clone(), shape(1025, 8, &[PIB], &[]), Some(UNREAD)),
        ("a shape of another anchor", good.clone(), shape(1026, 0, &[PIB], &[]), Some(UNREAD)),
        ("a shape of too many records", good.clone(), record(0, 0xF004, &long[8..]), Some(UNREAD)),
    ] {
        let (t, warnings) = place(&mut s, &floating("a\u{8}b\r", &[file], &[shape]));
        let expected: Vec<String> = warning.into_iter().map(str::to_string).collect();
        assert_eq!((t.plain_text().as_str(), warnings), ("ab", expected), "{case}");
    }
    // With one record less the shape is read.
    let fits = record(0, 0xF004, &long[8..long.len() - 8]);
    let (t, warnings) = place(&mut s, &floating("a\u{8}b\r", &[good], &[fits]));
    assert_eq!((t.plain_text(), warnings), (format!("a{ART}b"), vec![]));
}

/// A shape that is no picture and the anchor of one that the document doesn't have are left out with
/// a warning, and a hidden picture without any.
#[test]
fn drawn_shapes_and_anchors_without_a_shape_of_a_doc_are_left_out() {
    let good = Stored::of(png_blip(&png(20, 10, RED)));
    let drawn = Stored { props: vec![], files: vec![], ..good.clone() };
    // fUsefHidden and fHidden, and then another flag alone.
    let hidden = Stored { props: vec![PIB, (0x03BF, 0x2_0002)], tertiary: vec![(0x03BF, 0x1_0001)], ..good };
    let mut s = session();
    for (text, pictures, expected) in
        [("a\u{1}b\r", vec![drawn], vec![SHAPES]), ("a\u{8}b\r", vec![], vec![UNREAD]), ("a\u{1}b\r", vec![hidden], vec![])]
    {
        let (t, warnings) = place(&mut s, &letter(text, &pictures));
        assert_eq!((t.plain_text().as_str(), warnings), ("ab", expected.into_iter().map(str::to_string).collect()), "{text:?}");
    }
}
