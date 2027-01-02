//! File → Place of a text file (Text Import Options), an RTF file or a Word document: the text set
//! as area type.

use craft_geom::Rect;
use serde_json::{Value, json};
use vectorcraft_doc::source::{SPARE_MEMORY, SourceError, with_free};
use vectorcraft_doc::{NodeKind, TextKind};

use crate::*;

mod doc_lists;
mod doc_merged_cells;
pub(crate) mod doc_pictures;

include!("../../../engine/src/tests/support/textimport.rs");

fn place_text(s: &mut Session, text: &[u8], extra: Value) -> Value {
    let mut p = json!({"name": "notes.txt", "dataBase64": vectorcraft_format::base64_encode(text)});
    if let (Some(o), Value::Object(e)) = (p.as_object_mut(), extra) {
        o.extend(e);
    }
    s.execute("file.place", &p).unwrap()
}

/// The placed type's text and frame bounds.
fn placed(s: &Session, r: &Value) -> (String, Rect) {
    let n = s.doc().unwrap().doc.node(NodeId(r["ids"][0].as_u64().unwrap())).unwrap().clone();
    let NodeKind::Text(t) = &n.kind else { panic!("not type: {:?}", n.kind) };
    assert!(matches!(t.kind, TextKind::Area { .. }), "area type");
    (t.plain_text(), n.geometric_bounds().unwrap())
}

fn close(a: Rect, b: Rect) -> bool {
    [a.x0 - b.x0, a.y0 - b.y0, a.x1 - b.x1, a.y1 - b.y1].iter().all(|d| d.abs() < 1e-6)
}

#[test]
fn crlf_with_returns_removed_places_one_paragraph_per_block_as_area_type() {
    let mut s = session();
    let text = b"Dear reader,\r\nthis is the first\r\nparagraph.\r\n\r\nAnd   here\r\nthe second.\r\n";
    let opts = json!({"text": {"removeLineReturns": true, "removeParagraphReturns": true, "replaceSpaces": 3}});
    let r = place_text(&mut s, text, opts);
    assert_eq!((r["format"].as_str(), r["name"].as_str(), r["linked"].as_bool()), (Some("txt"), Some("notes.txt"), Some(false)));
    let (body, frame) = placed(&s, &r);
    assert_eq!(body, "Dear reader, this is the first paragraph.\nAnd\there the second.");
    assert!(close(frame, Rect::new(36.0, 36.0, 364.0, 264.0)), "the artboard less a 36 pt margin: {frame:?}");
    let st = s.doc().unwrap();
    assert_eq!((st.history.undo.len(), st.selection.objects.len()), (1, 1), "one undo step, selected");
    // Without options each line is a paragraph; `rect` sets the frame.
    let r = place_text(&mut s, text, json!({"rect": [10, 20, 100, 50]}));
    let (body, frame) = placed(&s, &r);
    assert_eq!(body, "Dear reader,\nthis is the first\nparagraph.\n\nAnd   here\nthe second.");
    assert!(close(frame, Rect::new(10.0, 20.0, 110.0, 70.0)), "{frame:?}");
}

/// A paragraph that can be read but not set in the memory that is free is refused, and the document stays
/// as it was.
#[test]
fn a_paragraph_too_long_for_the_free_memory_is_not_placed() {
    let mut s = session();
    let text = vec![b'a'; (4 << 20) + 1];
    let params = json!({"name": "notes.txt", "dataBase64": vectorcraft_format::base64_encode(&text)});
    let before = s.doc().unwrap().doc.clone();
    let refused = with_free(Some(SPARE_MEMORY + (256 << 20)), None, || s.execute("file.place", &params)).unwrap_err();
    assert_eq!(refused.to_string(), SourceError::Memory.to_string());
    let st = s.doc().unwrap();
    assert!(st.doc == before && st.history.undo.is_empty(), "nothing is placed");
}

/// Placed at a point on an artboard's right or bottom edge, the frame takes that artboard's size less
/// a 36 pt margin on each side; on the edge two artboards share, away from its ends, it takes the
/// size of the artboard to the right of it.
#[test]
fn type_placed_on_an_artboard_edge_takes_that_artboards_frame() {
    let mut s = session();
    let mut wide = s.doc().unwrap().doc.artboards[0].clone();
    wide.rect = Rect::new(400.0, 0.0, 600.0, 200.0);
    std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().doc).artboards.push(wide);
    for at in [[600.0, 100.0], [500.0, 200.0], [400.0, 100.0]] {
        let r = place_text(&mut s, b"Edge", json!({ "at": at }));
        let frame = placed(&s, &r).1;
        assert!(close(frame, Rect::from_center_size((at[0], at[1]), (128.0, 128.0))), "{at:?}: {frame:?}");
    }
}

/// `text` as UTF-16 without a byte-order mark, little-endian when `le` is set.
fn utf16(text: &str, le: bool) -> Vec<u8> {
    text.encode_utf16().flat_map(|u| if le { u.to_le_bytes() } else { u.to_be_bytes() }).collect()
}

/// Unicode text in UTF-16 without a byte-order mark is read as UTF-16 when at least half of its
/// two-byte units hold a NUL byte, in the byte order that reads a line break, or for one line, the
/// order its NUL bytes give. Other bytes keep today's reading.
#[test]
fn utf16_without_a_byte_order_mark_places_by_its_nul_bytes_and_line_breaks() {
    let mut s = session();
    for le in [true, false] {
        let r = place_text(&mut s, &utf16("Hello, 世界 café!\r\nSecond line", le), json!({}));
        assert_eq!(placed(&s, &r).0, "Hello, 世界 café!\nSecond line", "little-endian: {le}");
        let r = place_text(&mut s, &utf16("One line, 世界", le), json!({}));
        assert_eq!(placed(&s, &r).0, "One line, 世界", "little-endian: {le}");
    }
    // One line with NUL bytes in both places (U+4E00 ends in a zero byte) takes the order more of
    // its units give, and a tie is little-endian.
    let r = place_text(&mut s, &utf16("一AB", false), json!({}));
    assert_eq!(placed(&s, &r).0, "一AB");
    let r = place_text(&mut s, &utf16("一A", true), json!({}));
    assert_eq!(placed(&s, &r).0, "一A");
    // Not read as UTF-16, so read as UTF-8 or else Windows-1252 with NUL bytes dropped: an odd
    // length, an unpaired surrogate, a NUL character, and line breaks in both byte orders (U+0A00).
    let r = place_text(&mut s, b"A\0B", json!({}));
    assert_eq!(placed(&s, &r).0, "AB");
    let r = place_text(&mut s, b"\0a\0b\xd8\0", json!({}));
    assert_eq!(placed(&s, &r).0, "abØ");
    let r = place_text(&mut s, b"\0\0\xc3\xa9", json!({}));
    assert_eq!(placed(&s, &r).0, "é");
    let r = place_text(&mut s, &utf16("A\u{0A00}\nB", true), json!({}));
    assert_eq!(placed(&s, &r).0, "A\n\nB");
    // Fewer than half of the two-byte units hold a NUL byte: UTF-8, and Windows-1252.
    let r = place_text(&mut s, "Fünf\0 Zeilen!".as_bytes(), json!({}));
    assert_eq!(placed(&s, &r).0, "Fünf Zeilen!");
    let r = place_text(&mut s, b"caf\xe9\0x", json!({}));
    assert_eq!(placed(&s, &r).0, "caféx");
    // ANSI reads each byte as a character of the 8-bit set; NUL and other control bytes are dropped.
    let r = place_text(&mut s, &utf16("Hi, 世界", true), json!({"text": {"characterSet": "ansi"}}));
    assert_eq!(placed(&s, &r).0, "Hi, NLu");
}

#[test]
fn text_files_report_and_queue_with_their_options() {
    let mut s = session();
    let file = json!({"name": "a.txt", "dataBase64": vectorcraft_format::base64_encode(b"caf\xe9")});
    let info = s.execute("file.place.info", &file).unwrap();
    assert_eq!((info["format"].as_str(), info["width"].as_f64(), info["height"].as_f64()), (Some("txt"), Some(468.0), Some(648.0)));
    // Not UTF-8: read as Windows-1252, or Mac Roman for a Mac file.
    let r = place_text(&mut s, b"caf\x8e", json!({"text": {"characterSet": "ansi", "platform": "mac"}}));
    assert_eq!(placed(&s, &r).0, "café");
    let r = s.execute("file.place.queue", &json!({"files": [file], "text": {"characterSet": "ansi"}})).unwrap();
    assert_eq!((r["count"].as_u64(), r["files"][0]["format"].as_str()), (Some(1), Some("txt")));
    assert_eq!(s.tool_options()["name"], "a.txt");
    let bad = json!({"name": "a.txt", "dataBase64": "YQ==", "text": {"platform": "beos"}});
    assert!(s.execute("file.place", &bad).is_err());
    let blank = json!({"name": "blank.txt", "dataBase64": vectorcraft_format::base64_encode(b" \r\n\t\r\n")});
    assert!(s.execute("file.place", &blank).is_err(), "no text to place");
    // Replace: the frame takes the replaced object's bounds.
    s.execute("shape.rectangle", &json!({"x": 50, "y": 60, "width": 80, "height": 40})).unwrap();
    let r = place_text(&mut s, b"Swap", json!({"replace": true}));
    let (body, frame) = placed(&s, &r);
    assert_eq!(body, "Swap");
    assert!(close(frame, Rect::new(50.0, 60.0, 130.0, 100.0)), "{frame:?}");
}

/// Text Import Options' other character sets place their text as area type, and an unknown
/// character set is refused with the list of sets and places nothing.
#[test]
fn text_files_place_in_the_other_character_sets() {
    let mut s = session();
    let cases: [(&str, &str, &[u8], &str); 11] = [
        ("shiftJis", "windows", &[0x93, 0xFA, 0x96, 0x7B], "日本"),
        ("gb2312", "windows", &[0xD6, 0xD0, 0xCE, 0xC4], "中文"),
        ("chineseBig5", "mac", &[0xA4, 0xA4, 0xA4, 0xE5], "中文"),
        ("cyrillic", "windows", &[0xCF, 0xF0, 0xE8, 0xE2, 0xE5, 0xF2], "Привет"),
        ("cyrillic", "mac", &[0x8F, 0xF0, 0xE8, 0xE2, 0xE5, 0xF2], "Привет"),
        ("gb18030", "windows", &[0x95, 0x32, 0x82, 0x36], "\u{20000}"),
        ("greek", "windows", &[0xC5, 0xEB, 0xEB, 0xDC, 0xE4, 0xE1], "Ελλάδα"),
        ("turkish", "mac", &[0xDD, 0x73, 0x74], "İst"),
        ("baltic", "windows", &[0x52, 0xEE, 0x67, 0x61], "Rīga"),
        ("centralEuropean", "windows", &[0xA3, 0xF3, 0x64, 0x9F, b'\r', b'\n', 0xA3], "Łódź\nŁ"),
        ("shiftJis", "windows", &[0x82, 0x22], "\u{FFFD}\""),
    ];
    for (set, platform, bytes, text) in cases {
        let r = place_text(&mut s, bytes, json!({"text": {"characterSet": set, "platform": platform}}));
        assert_eq!(placed(&s, &r).0, text, "{set} on {platform}");
    }
    let undo = s.doc().unwrap().history.undo.len();
    let bad = json!({"name": "a.txt", "dataBase64": "YQ==", "text": {"characterSet": "latin9"}});
    let err = s.execute("file.place", &bad).unwrap_err().to_string();
    let list = r#""unicode", "ansi", "shiftJis", "gb2312", "chineseBig5", "cyrillic", "gb18030", "greek", "turkish", "baltic" or "centralEuropean""#;
    assert!(err.contains(&format!("text.characterSet `latin9`: use {list}")), "{err}");
    assert_eq!(s.doc().unwrap().history.undo.len(), undo, "nothing placed");
}

/// An RTF file with a font table, a color table, a bold run, an italic run, a superscript and a
/// centered, indented second paragraph.
const LETTER_RTF: &str = concat!(
    r"{\rtf1\ansi\deff0{\fonttbl{\f0\froman Times New Roman;}{\f1\fswiss Arial;}}",
    r"{\colortbl;\red255\green0\blue0;}{\*\generator Some Writer;}{\info{\title Notes}}",
    "\r\n",
    r"\pard\plain\fs24 Plain and {\b bold} words{\super 2}.\par",
    "\r\n",
    r"\pard\qc\li720\sa240\f1\fs36\cf1 Centered {\i caf\'e9}\par",
    "\r\n}"
);

#[test]
fn rtf_places_as_area_type_with_its_character_and_paragraph_formatting() {
    let mut s = session();
    s.execute("document.setup", &json!({"superscript": {"size": 50, "position": 40}})).unwrap();
    let r = s.execute("file.place", &json!({"name": "letter.rtf", "dataBase64": vectorcraft_format::base64_encode(LETTER_RTF.as_bytes())})).unwrap();
    assert_eq!((r["format"].as_str(), r["name"].as_str()), (Some("rtf"), Some("letter.rtf")));
    let (body, frame) = placed(&s, &r);
    assert_eq!(body, "Plain and bold words2.\nCentered café");
    assert!(close(frame, Rect::new(36.0, 36.0, 364.0, 264.0)), "the artboard less a 36 pt margin: {frame:?}");
    let n = s.doc().unwrap().doc.node(NodeId(r["ids"][0].as_u64().unwrap())).unwrap().clone();
    let NodeKind::Text(t) = &n.kind else { panic!("not type") };
    let runs: Vec<_> = t.runs.iter().map(|r| (r.text.as_str(), r.style.font_family.as_str(), r.style.font_style.as_str(), r.style.size)).collect();
    assert_eq!(
        runs,
        [
            ("Plain and ", "Times New Roman", "Regular", 12.0),
            ("bold", "Times New Roman", "Bold", 12.0),
            (" words", "Times New Roman", "Regular", 12.0),
            ("2", "Times New Roman", "Regular", 12.0),
            (".\n", "Times New Roman", "Regular", 12.0),
            ("Centered ", "Arial", "Regular", 18.0),
            ("café", "Arial", "Italic", 18.0),
        ]
    );
    let superscript = vectorcraft_doc::ScriptMetrics { size: 50.0, position: 40.0 };
    assert_eq!(t.runs[3].style.position, vectorcraft_doc::CharPosition::Superscript(superscript), "in Document Setup's proportions");
    let red = vectorcraft_color::Paint::solid(vectorcraft_color::Color::rgb8(255, 0, 0));
    assert_eq!((t.runs[0].style.fill == red, t.runs[5].style.fill == red, t.runs[6].style.fill == red), (false, true, true));
    let paras = t.paragraph_styles();
    let summary: Vec<_> = paras.iter().map(|p| (p.justify, p.left_indent, p.space_after)).collect();
    assert_eq!(summary, [(vectorcraft_doc::Justify::Left, 0.0, 0.0), (vectorcraft_doc::Justify::Center, 36.0, 12.0)]);
    let st = s.doc().unwrap();
    assert_eq!((st.history.undo.len(), st.selection.objects.len()), (2, 1), "Document Setup and Place, each one undo step");
    // Info and the place cursor report it as RTF.
    let file = json!({"name": "letter.rtf", "dataBase64": vectorcraft_format::base64_encode(LETTER_RTF.as_bytes())});
    let info = s.execute("file.place.info", &file).unwrap();
    assert_eq!((info["format"].as_str(), info["width"].as_f64()), (Some("rtf"), Some(468.0)));
    let q = s.execute("file.place.queue", &json!({"files": [file]})).unwrap();
    assert_eq!((q["count"].as_u64(), q["files"][0]["format"].as_str()), (Some(1), Some("rtf")));
}

/// The bytes of an RTF file's text read in the code page its font or the document names, when it is
/// placed and when it is opened.
#[test]
fn rtf_text_reads_in_the_files_code_pages() {
    let rtf = concat!(
        r"{\rtf1\ansi\ansicpg932\deff0{\fonttbl{\f0\fcharset128 Mincho;}{\f1\fcharset0 Arial;}{\f2\fcharset204 Arial;}}",
        r"\'93\'fa\'96\'7b {\f1 Caf\'e9} {\f2\'c8\'ec\'ff}\par}"
    );
    let mut s = session();
    let r = s.execute("file.place", &json!({"name": "a.rtf", "dataBase64": vectorcraft_format::base64_encode(rtf.as_bytes())})).unwrap();
    assert_eq!(placed(&s, &r).0, "日本 Café Имя");
    open_text(&mut s, "a.rtf", rtf.as_bytes(), json!({})).unwrap();
    assert_eq!(opened_text(&s).0, "日本 Café Имя");
}

#[test]
fn rtf_notes_place_and_open_after_the_text_with_a_warning_for_ones_left_out() {
    let rtf = br"{\rtf1 Text\chftn{\footnote\ftnalt\chftn  end}\chftn{\footnote\chftn  foot}{\v{\footnote hidden}}.\par}";
    let (text, warnings) = ("Texti1.\n1 foot\ni end", json!(["the RTF file's notes in hidden or deleted text were left out"]));
    let mut s = session();
    let r = s.execute("file.place", &json!({"name": "a.rtf", "dataBase64": vectorcraft_format::base64_encode(rtf)})).unwrap();
    assert_eq!((placed(&s, &r).0.as_str(), &r["warnings"]), (text, &warnings));
    let r = open_text(&mut s, "a.rtf", rtf, json!({})).unwrap();
    assert_eq!((opened_text(&s).0.as_str(), &r["warnings"]), (text, &warnings));
}

#[test]
fn rtf_headers_place_and_open_after_the_text_without_deleted_text() {
    let rtf = br"{\rtf1{\header Head {\deleted old}{\revised new}\par}{\headerf First}Text{\deleted  gone}\chftn{\footnote foot}.\par}";
    let (text, warnings) = (
        "Text1.\nfoot\nHead new",
        json!([
            "the RTF file's tracked changes were accepted: deleted text was left out and inserted text kept",
            "the RTF file's headers and footers were placed after its text, each one once",
            "the RTF file's headers and footers for first or even pages that no section uses were left out",
        ]),
    );
    let mut s = session();
    let r = s.execute("file.place", &json!({"name": "a.rtf", "dataBase64": vectorcraft_format::base64_encode(rtf)})).unwrap();
    assert_eq!((placed(&s, &r).0.as_str(), &r["warnings"]), (text, &warnings));
    let r = open_text(&mut s, "a.rtf", rtf, json!({})).unwrap();
    assert_eq!((opened_text(&s).0.as_str(), &r["warnings"]), (text, &warnings));
}

#[test]
fn malformed_rtf_fails_cleanly() {
    let mut s = session();
    let place = |s: &mut Session, name: &str, bytes: &[u8]| {
        s.execute("file.place", &json!({"name": name, "dataBase64": vectorcraft_format::base64_encode(bytes)}))
    };
    assert!(place(&mut s, "a.rtf", b"Plain words, not RTF").is_err(), "an .rtf file that isn't RTF");
    assert!(place(&mut s, "a.rtf", br"{\rtf1{\fonttbl{\f0 Arial;}}\par\par }").is_err(), "no text to place");
    assert!(place(&mut s, "a.rtf", br"{\rtf1 {\pict\bin999999 ").is_err(), "binary data past the end of the file");
    // Text, a stray brace and a cut-off escape after the closing brace are ignored.
    let r = place(&mut s, "a.rtf", br"{\rtf1 Cut {\b off}} after}\'9").unwrap();
    assert_eq!(placed(&s, &r).0, "Cut off");
    // A .txt file is plain text even when it holds RTF.
    let r = place(&mut s, "a.txt", br"{\rtf1 x}").unwrap();
    assert_eq!((r["format"].as_str(), placed(&s, &r).0.as_str()), (Some("txt"), r"{\rtf1 x}"));
    assert_eq!(s.doc().unwrap().history.undo.len(), 2, "failed places leave no undo step");
}

/// A ZIP archive of `files`, each deflated, its headers declaring each file's size, or `declared`
/// for every file.
fn deflated_zip(files: &[(&str, &[u8])], declared: Option<u32>) -> Vec<u8> {
    let (mut out, mut central) = (vec![], vec![]);
    for (name, data) in files {
        let mut e = flate2::write::DeflateEncoder::new(vec![], flate2::Compression::default());
        std::io::Write::write_all(&mut e, data).unwrap();
        let packed = e.finish().unwrap();
        // Flags, method (8: deflated), time, date, CRC, sizes and the name's length.
        let mut shared = vec![];
        for v in [0u16, 8, 0, 0] {
            shared.extend(v.to_le_bytes());
        }
        for v in [crc32fast::hash(data), packed.len() as u32, declared.unwrap_or(data.len() as u32)] {
            shared.extend(v.to_le_bytes());
        }
        shared.extend((name.len() as u16).to_le_bytes());
        let offset = out.len() as u32;
        out.extend(0x0403_4b50u32.to_le_bytes());
        out.extend(20u16.to_le_bytes());
        out.extend(&shared);
        out.extend(0u16.to_le_bytes());
        out.extend(name.as_bytes());
        out.extend(&packed);
        central.extend(0x0201_4b50u32.to_le_bytes());
        central.extend([20u16, 20].map(u16::to_le_bytes).concat());
        central.extend(&shared);
        central.extend([0u8; 12]);
        central.extend(offset.to_le_bytes());
        central.extend(name.as_bytes());
    }
    let start = out.len() as u32;
    out.extend(&central);
    out.extend(0x0605_4b50u32.to_le_bytes());
    out.extend([0u8; 4]);
    out.extend([files.len() as u16; 2].map(u16::to_le_bytes).concat());
    out.extend((central.len() as u32).to_le_bytes());
    out.extend(start.to_le_bytes());
    out.extend(0u16.to_le_bytes());
    out
}

const W_NS: &str = "http://schemas.openxmlformats.org/wordprocessingml/2006/main";

/// A Word document's package: its main part `body` (the inside of `w:body`), with a styles part
/// and a theme part named through the main part's relationships.
pub(super) fn docx(body: &str, styles: &str) -> Vec<u8> {
    let rel = "http://schemas.openxmlformats.org/officeDocument/2006/relationships";
    let rels = "http://schemas.openxmlformats.org/package/2006/relationships";
    let types = r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types"><Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/><Default Extension="xml" ContentType="application/xml"/></Types>"#;
    let root =
        format!(r#"<Relationships xmlns="{rels}"><Relationship Id="rId1" Type="{rel}/officeDocument" Target="word/document.xml"/></Relationships>"#);
    let doc_rels = format!(
        r#"<Relationships xmlns="{rels}"><Relationship Id="rId1" Type="{rel}/styles" Target="styles.xml"/><Relationship Id="rId2" Type="{rel}/theme" Target="theme/theme1.xml"/><Relationship Id="rId3" Type="{rel}/hyperlink" Target="https://example.com/" TargetMode="External"/></Relationships>"#
    );
    let document = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><w:document xmlns:w="{W_NS}"><w:body>{body}<w:sectPr/></w:body></w:document>"#
    );
    let styles = format!(r#"<w:styles xmlns:w="{W_NS}">{styles}</w:styles>"#);
    let theme = r#"<a:theme xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main" name="Test"><a:themeElements><a:fontScheme name="Test"><a:majorFont><a:latin typeface="Arial"/></a:majorFont><a:minorFont><a:latin typeface="Georgia"/></a:minorFont></a:fontScheme></a:themeElements></a:theme>"#;
    let files: [(&str, &[u8]); 6] = [
        ("[Content_Types].xml", types.as_bytes()),
        ("_rels/.rels", root.as_bytes()),
        ("word/document.xml", document.as_bytes()),
        ("word/_rels/document.xml.rels", doc_rels.as_bytes()),
        ("word/styles.xml", styles.as_bytes()),
        ("word/theme/theme1.xml", theme.as_bytes()),
    ];
    deflated_zip(&files, None)
}

/// Document defaults in the theme's minor font at 11 pt with 8 pt after each paragraph, a default
/// Normal style, a centered, bold Heading 1 in the theme's major font at 16 pt and in a color, a
/// bold character style and a default character style in all caps.
pub(super) const STYLES: &str = concat!(
    r#"<w:docDefaults><w:rPrDefault><w:rPr><w:rFonts w:asciiTheme="minorHAnsi" w:hAnsiTheme="minorHAnsi"/><w:sz w:val="22"/></w:rPr></w:rPrDefault>"#,
    r#"<w:pPrDefault><w:pPr><w:spacing w:after="160"/></w:pPr></w:pPrDefault></w:docDefaults>"#,
    r#"<w:style w:type="paragraph" w:default="1" w:styleId="Normal"><w:name w:val="Normal"/></w:style>"#,
    r#"<w:style w:type="paragraph" w:styleId="Heading1"><w:basedOn w:val="Normal"/><w:pPr><w:jc w:val="center"/><w:spacing w:before="240" w:after="0"/></w:pPr>"#,
    r#"<w:rPr><w:rFonts w:asciiTheme="majorHAnsi"/><w:b/><w:sz w:val="32"/><w:color w:val="1F3864"/></w:rPr></w:style>"#,
    r#"<w:style w:type="character" w:styleId="Strong"><w:rPr><w:b/></w:rPr></w:style>"#,
    r#"<w:style w:type="character" w:default="1" w:styleId="Plain"><w:rPr><w:caps/></w:rPr></w:style>"#,
);

#[test]
fn docx_places_as_area_type_with_its_styles_and_formatting() {
    let body = concat!(
        r#"<w:p><w:pPr><w:pStyle w:val="Heading1"/></w:pPr><w:r><w:t xml:space="preserve">Report </w:t></w:r>"#,
        r#"<w:r><w:rPr><w:rStyle w:val="Strong"/></w:rPr><w:t>notes</w:t></w:r></w:p>"#,
        r#"<w:p><w:pPr><w:ind w:left="720" w:hanging="360"/><w:jc w:val="both"/></w:pPr><w:r><w:t xml:space="preserve">Plain and </w:t></w:r>"#,
        r#"<w:r><w:rPr><w:rFonts w:ascii="Courier New"/><w:i/><w:u w:val="single"/></w:rPr><w:t>styled</w:t></w:r>"#,
        r#"<w:r><w:rPr><w:vertAlign w:val="superscript"/></w:rPr><w:t>2</w:t></w:r><w:r><w:rPr><w:vanish/></w:rPr><w:t>hidden</w:t></w:r>"#,
        r#"<w:del w:id="1" w:author="A"><w:r><w:delText>gone</w:delText></w:r></w:del><w:ins w:id="2" w:author="A"><w:r><w:t xml:space="preserve"> page </w:t></w:r></w:ins>"#,
        r#"<w:r><w:fldChar w:fldCharType="begin"/></w:r><w:r><w:instrText xml:space="preserve"> PAGE </w:instrText></w:r>"#,
        r#"<w:r><w:fldChar w:fldCharType="separate"/></w:r><w:r><w:t>7</w:t></w:r><w:r><w:fldChar w:fldCharType="end"/></w:r></w:p>"#,
    );
    let mut s = session();
    s.execute("document.setup", &json!({"superscript": {"size": 50, "position": 40}})).unwrap();
    let file = json!({"name": "report.docx", "dataBase64": vectorcraft_format::base64_encode(&docx(body, STYLES))});
    let r = s.execute("file.place", &file).unwrap();
    assert_eq!((r["format"].as_str(), r["name"].as_str()), (Some("docx"), Some("report.docx")));
    let (text, frame) = placed(&s, &r);
    assert_eq!(text, "Report notes\nPlain and styled2 page 7", "hidden and deleted text and the field's instructions are left out");
    assert!(close(frame, Rect::new(36.0, 36.0, 364.0, 264.0)), "the artboard less a 36 pt margin: {frame:?}");
    let n = s.doc().unwrap().doc.node(NodeId(r["ids"][0].as_u64().unwrap())).unwrap().clone();
    let NodeKind::Text(t) = &n.kind else { panic!("not type") };
    let runs: Vec<_> = t.runs.iter().map(|r| (r.text.as_str(), r.style.font_family.as_str(), r.style.font_style.as_str(), r.style.size)).collect();
    assert_eq!(
        runs,
        [
            ("Report ", "Arial", "Bold", 16.0),
            // Bold in the character style reverses the paragraph style's bold.
            ("notes", "Arial", "Regular", 16.0),
            ("\n", "Arial", "Bold", 16.0),
            ("Plain and ", "Georgia", "Regular", 11.0),
            ("styled", "Courier New", "Italic", 11.0),
            ("2", "Georgia", "Regular", 11.0),
            (" page 7", "Georgia", "Regular", 11.0),
        ]
    );
    let navy = vectorcraft_color::Paint::solid(vectorcraft_color::Color::rgb8(0x1F, 0x38, 0x64));
    assert_eq!((t.runs[0].style.fill == navy, t.runs[1].style.fill == navy, t.runs[3].style.fill == navy), (true, true, false));
    assert_eq!((t.runs[3].style.underline, t.runs[4].style.underline), (false, true));
    let caps: Vec<_> = t.runs.iter().map(|r| r.style.all_caps).collect();
    assert_eq!(caps, [true, false, false, true, true, true, true], "runs without a character style take the default one");
    let superscript = vectorcraft_doc::ScriptMetrics { size: 50.0, position: 40.0 };
    assert_eq!(t.runs[5].style.position, vectorcraft_doc::CharPosition::Superscript(superscript), "in Document Setup's proportions");
    let paras = t.paragraph_styles();
    let summary: Vec<_> = paras.iter().map(|p| (p.justify, p.left_indent, p.first_line_indent, p.space_before, p.space_after)).collect();
    assert_eq!(summary, [(vectorcraft_doc::Justify::Center, 0.0, 0.0, 12.0, 0.0), (vectorcraft_doc::Justify::JustifyLeft, 36.0, -18.0, 0.0, 8.0)]);
    let st = s.doc().unwrap();
    assert_eq!((st.history.undo.len(), st.selection.objects.len()), (2, 1), "Document Setup and Place, each one undo step");
    // Info and the place cursor report it as a Word document.
    let info = s.execute("file.place.info", &file).unwrap();
    assert_eq!((info["format"].as_str(), info["width"].as_f64()), (Some("docx"), Some(468.0)));
    let q = s.execute("file.place.queue", &json!({"files": [file]})).unwrap();
    assert_eq!((q["count"].as_u64(), q["files"][0]["format"].as_str()), (Some(1), Some("docx")));
}

#[test]
fn docx_double_strikethrough_is_not_a_toggle_property() {
    // A paragraph style and a character style that both set double strikethrough, and a run that
    // turns it off directly.
    let styles = concat!(
        r#"<w:style w:type="paragraph" w:styleId="Struck"><w:rPr><w:dstrike/></w:rPr></w:style>"#,
        r#"<w:style w:type="character" w:styleId="AlsoStruck"><w:rPr><w:dstrike/></w:rPr></w:style>"#,
    );
    let body = concat!(
        r#"<w:p><w:pPr><w:pStyle w:val="Struck"/></w:pPr><w:r><w:t xml:space="preserve">one </w:t></w:r>"#,
        r#"<w:r><w:rPr><w:rStyle w:val="AlsoStruck"/></w:rPr><w:t xml:space="preserve">two </w:t></w:r>"#,
        r#"<w:r><w:rPr><w:rStyle w:val="AlsoStruck"/><w:dstrike w:val="0"/></w:rPr><w:t>three</w:t></w:r></w:p>"#,
    );
    let mut s = session();
    let r = s.execute("file.place", &json!({"name": "struck.docx", "dataBase64": vectorcraft_format::base64_encode(&docx(body, styles))})).unwrap();
    let n = s.doc().unwrap().doc.node(NodeId(r["ids"][0].as_u64().unwrap())).unwrap().clone();
    let NodeKind::Text(t) = &n.kind else { panic!("not type") };
    let struck: Vec<_> = t.runs.iter().map(|r| (r.text.as_str(), r.style.strikethrough)).collect();
    assert_eq!(struck, [("one two ", true), ("three", false)], "the character style keeps the paragraph style's double strikethrough");
}

#[test]
fn docx_tables_breaks_and_fields_place_as_paragraphs_and_tabs() {
    // The Strict namespace, a package without relationships or styles, stored without compression
    // and named without `.docx`.
    let document = concat!(
        r#"<w:document xmlns:w="http://purl.oclc.org/ooxml/wordprocessingml/main"><w:body>"#,
        r#"<w:p><w:r><w:t>Line one</w:t><w:br/><w:t>line two</w:t><w:br/><w:br w:type="page"/></w:r></w:p>"#,
        r#"<w:tbl><w:tblPr/><w:tr><w:tc><w:p><w:r><w:t>a</w:t></w:r></w:p></w:tc><w:tc><w:p><w:r><w:t>b</w:t></w:r></w:p></w:tc></w:tr>"#,
        r#"<w:tr><w:tc><w:p><w:r><w:t>c</w:t></w:r></w:p></w:tc><w:tc><w:p/></w:tc>"#,
        r#"<w:sdt><w:sdtContent><w:tc><w:p><w:hyperlink><w:r><w:t>d</w:t></w:r></w:hyperlink></w:p></w:tc></w:sdtContent></w:sdt></w:tr>"#,
        r#"<w:tr><w:tc><w:p><w:r><w:t>e</w:t></w:r></w:p></w:tc><w:tc><w:p/><w:p><w:r><w:t>f</w:t></w:r></w:p></w:tc></w:tr></w:tbl>"#,
        r#"<w:p><w:fldSimple w:instr=" DATE "><w:r><w:t>today</w:t></w:r></w:fldSimple><w:r><w:tab/><w:t>end</w:t></w:r>"#,
        r#"<w:r><w:drawing><w:t>not text</w:t></w:drawing></w:r></w:p>"#,
        r#"<w:p><w:pPr><w:bidi/><w:jc w:val="both"/></w:pPr><w:r><w:t><!-- a comment -->justi<?pi x?>fied</w:t></w:r></w:p>"#,
        r#"<w:p><w:pPr><w:bidi/><w:jc w:val="end"/><w:ind w:start="400"/></w:pPr><w:r><w:t>rtl</w:t></w:r></w:p><w:p/><w:p/>"#,
        "</w:body></w:document>"
    );
    let mut zip = cmd::fileio::zip::store(&[("word/document.xml", document)]).unwrap();
    // An archive comment holding the end record's signature.
    let comment = b"note PK\x05\x06 and 22 more bytes after it, at least";
    let length = zip.len() - 2;
    zip[length..].copy_from_slice(&(comment.len() as u16).to_le_bytes());
    zip.extend(comment);
    let mut s = session();
    let r = s.execute("file.place", &json!({"name": "notes.bin", "dataBase64": vectorcraft_format::base64_encode(&zip)})).unwrap();
    assert_eq!(r["format"].as_str(), Some("docx"));
    assert_eq!(
        placed(&s, &r).0,
        "Line one\nline two\n\na\tb\nc\t\td\ne\t\nf\ntoday\tend\njustified\nrtl",
        "blank paragraphs at the end are left out"
    );
    let n = s.doc().unwrap().doc.node(NodeId(r["ids"][0].as_u64().unwrap())).unwrap().clone();
    let NodeKind::Text(t) = &n.kind else { panic!("not type") };
    let paras = t.paragraph_styles();
    assert_eq!(paras[paras.len() - 2].justify, vectorcraft_doc::Justify::JustifyRight, "the last line of right-to-left justified text at the right");
    let last = paras.last().cloned().unwrap();
    // The start indent of a right-to-left paragraph is its right indent.
    assert_eq!(
        (last.justify, last.left_indent, last.right_indent, last.direction),
        (vectorcraft_doc::Justify::Left, 0.0, 20.0, Some(vectorcraft_doc::ParaDirection::RightToLeft))
    );
}

#[test]
fn docx_kashida_justification_places_with_insert_kashidas() {
    use vectorcraft_doc::Justify;
    use vectorcraft_doc::text::Kashida;
    // The document holds right-to-left paragraphs justified with each kashida length and with `both`, a paragraph style
    // that sets `mediumKashida`, that style under direct formatting, and a left-to-right paragraph.
    let styles = r#"<w:style w:type="paragraph" w:styleId="Kashidas"><w:pPr><w:bidi/><w:jc w:val="mediumKashida"/></w:pPr></w:style>"#;
    let para = |ppr: &str| format!(r#"<w:p><w:pPr>{ppr}</w:pPr><w:r><w:t>كتاب جميل</w:t></w:r></w:p>"#);
    let body: String = [
        r#"<w:bidi/><w:jc w:val="lowKashida"/>"#,
        r#"<w:bidi/><w:jc w:val="mediumKashida"/>"#,
        r#"<w:bidi/><w:jc w:val="highKashida"/>"#,
        r#"<w:bidi/><w:jc w:val="both"/>"#,
        r#"<w:pStyle w:val="Kashidas"/>"#,
        r#"<w:pStyle w:val="Kashidas"/><w:jc w:val="both"/>"#,
        r#"<w:jc w:val="highKashida"/>"#,
        r#"<w:pStyle w:val="Kashidas"/><w:jc w:val="center"/>"#,
    ]
    .map(para)
    .concat();
    let mut s = session();
    let r = s.execute("file.place", &json!({"name": "kashida.docx", "dataBase64": vectorcraft_format::base64_encode(&docx(&body, styles))})).unwrap();
    let n = s.doc().unwrap().doc.node(NodeId(r["ids"][0].as_u64().unwrap())).unwrap().clone();
    let NodeKind::Text(t) = &n.kind else { panic!("not type") };
    let paras: Vec<_> = t.paragraph_styles().iter().map(|p| (p.justify, p.kashida)).collect();
    assert_eq!(
        paras,
        [
            (Justify::JustifyRight, Kashida::Short),
            (Justify::JustifyRight, Kashida::Medium),
            (Justify::JustifyRight, Kashida::Long),
            (Justify::JustifyRight, Kashida::None),
            (Justify::JustifyRight, Kashida::Medium),
            (Justify::JustifyRight, Kashida::None),
            (Justify::JustifyLeft, Kashida::Long),
            (Justify::Center, Kashida::None),
        ],
        "low, medium and high kashida lengths are Short, Medium and Long; other alignments have none"
    );
}

#[test]
fn malformed_docx_fails_cleanly() {
    let mut s = session();
    let place = |s: &mut Session, name: &str, bytes: &[u8]| {
        s.execute("file.place", &json!({"name": name, "dataBase64": vectorcraft_format::base64_encode(bytes)})).map_err(|e| e.to_string())
    };
    let store = |files: &[(&str, &[u8])]| cmd::fileio::zip::store(files).unwrap();
    let document = |body: &str| format!(r#"<w:document xmlns:w="{W_NS}"><w:body>{body}</w:body></w:document>"#);
    assert!(place(&mut s, "a.docx", b"Plain words, not a package").is_err(), "a .docx file that isn't a ZIP archive");
    // A .docx file that starts with a local file header and has no end record.
    let e = place(&mut s, "a.docx", b"PK\x03\x04 and nothing after the first header").unwrap_err();
    assert!(e.contains("isn't a ZIP package"), "{e}");
    let e = place(&mut s, "a.docx", &store(&[("readme.txt", b"x")])).unwrap_err();
    assert!(e.contains("no main document part"), "{e}");
    let e = place(&mut s, "a.zip", &store(&[("readme.txt", b"x")])).unwrap_err();
    assert!(e.contains("not a format VectorCraft reads"), "a ZIP archive of something else isn't read as a Word document: {e}");
    let sheet = r#"<worksheet xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main"/>"#;
    let e = place(&mut s, "a.docx", &store(&[("word/document.xml", sheet.as_bytes())])).unwrap_err();
    assert!(e.contains("not a WordprocessingML document"), "{e}");
    let e = place(&mut s, "a.docx", &store(&[("word/document.xml", b"<w:document><w:body>")])).unwrap_err();
    assert!(e.contains("not well-formed XML"), "{e}");
    for xml in [
        format!(r#"<w:document xmlns:w="{W_NS}"><w:body><w:p><w:r><w:t>partial text</w:t></w:r></w:p>"#),
        document("<w:p><w:r><w:t>A&missing;B</w:t></w:r></w:p>"),
        document("<w:p><w:r><w:t xml:space=\"preserve\" xml:space=\"default\">text</w:t></w:r></w:p>"),
        document("<w:p xmlns:a=\"urn:test\" xmlns:b=\"urn:test\" a:id=\"1\" b:id=\"2\"><w:r><w:t>text</w:t></w:r></w:p>"),
    ] {
        let e = place(&mut s, "a.docx", &store(&[("word/document.xml", xml.as_bytes())])).unwrap_err();
        assert!(e.contains("not well-formed XML"), "{e}");
    }
    let e = place(&mut s, "a.docx", &store(&[("word/document.xml", document("<w:p/>").as_bytes())])).unwrap_err();
    assert!(e.contains("no text to place"), "{e}");
    // A file whose headers understate what it unpacks to, and one whose headers say it is too large.
    let bomb = vec![b' '; (16 << 20) + 1];
    let e = place(&mut s, "a.docx", &deflated_zip(&[("word/document.xml", &bomb)], Some(100))).unwrap_err();
    assert!(e.contains("too large to place"), "{e}");
    let e = place(&mut s, "a.docx", &deflated_zip(&[("word/document.xml", b"<w:document/>")], Some(17 << 20))).unwrap_err();
    assert!(e.contains("too large to place"), "{e}");
    let many: Vec<(String, &[u8])> = (0..10_001).map(|i| (format!("f{i}"), &b""[..])).collect();
    let e = place(&mut s, "a.docx", &store(&many.iter().map(|(n, b)| (n.as_str(), *b)).collect::<Vec<_>>())).unwrap_err();
    assert!(e.contains("more than 10000 files"), "{e}");
    // A changed byte fails the file's CRC.
    let mut changed = store(&[("word/document.xml", document("<w:p><w:r><w:t>words</w:t></w:r></w:p>").as_bytes())]);
    let at = changed.windows(5).position(|w| w == b"words").unwrap();
    changed[at] = b'W';
    let e = place(&mut s, "a.docx", &changed).unwrap_err();
    assert!(e.contains("damaged"), "{e}");
    // A stored file whose directory record gives more packed bytes than unpacked ones.
    let mut longer = store(&[("word/document.xml", document("<w:p><w:r><w:t>words</w:t></w:r></w:p>").as_bytes()), ("pad", &[0; 64])]);
    let central = longer.windows(4).position(|w| w == 0x0201_4b50u32.to_le_bytes()).unwrap();
    let packed = u32::from_le_bytes(longer[central + 20..central + 24].try_into().unwrap()) + 64;
    longer[central + 20..central + 24].copy_from_slice(&packed.to_le_bytes());
    let e = place(&mut s, "a.docx", &longer).unwrap_err();
    assert!(e.contains("damaged"), "{e}");
    // A file whose directory record sets the encryption flag (bit 0) or names a compression method other than stored
    // or deflated.
    let words = || store(&[("word/document.xml", document("<w:p><w:r><w:t>words</w:t></w:r></w:p>").as_bytes())]);
    let record = |zip: &[u8]| zip.windows(4).position(|w| w == 0x0201_4b50u32.to_le_bytes()).unwrap();
    let mut encrypted = words();
    let at = record(&encrypted);
    encrypted[at + 8] |= 1;
    let e = place(&mut s, "a.docx", &encrypted).unwrap_err();
    assert!(e.contains("`word/document.xml` in the Word document is encrypted"), "{e}");
    let mut method = words();
    let at = record(&method);
    method[at + 10..at + 12].copy_from_slice(&99u16.to_le_bytes());
    let e = place(&mut s, "a.docx", &method).unwrap_err();
    assert!(e.contains("uses compression method 99"), "{e}");
    // A package whose sizes, offsets and file count are in ZIP64 records is placed; one whose locator, which ends
    // where the 22-byte end record starts, gives another offset is damaged.
    let mut zip64 = crate::cmd::fileio::zip::with_zip64_records(&words(), 0).unwrap();
    let mut other = session();
    let r = place(&mut other, "a.docx", &zip64).unwrap();
    assert_eq!(placed(&other, &r).0, "words");
    let locator = zip64.len() - 22 - 20;
    zip64[locator + 8] ^= 1;
    let e = place(&mut s, "a.docx", &zip64).unwrap_err();
    assert!(e.contains("package is damaged"), "{e}");
    // One paragraph more than placed type takes.
    let e = place(&mut s, "a.docx", &store(&[("word/document.xml", document(&"<w:p/>".repeat(100_001)).as_bytes())])).unwrap_err();
    assert!(e.contains("too much text or formatting"), "{e}");
    // Containers nested past the depth read are skipped, and a part nested deeper still is refused.
    let nested = |n: usize| {
        let deep = format!("{}<w:p><w:r><w:t>deep</w:t></w:r></w:p>{}", "<w:sdt><w:sdtContent>".repeat(n), "</w:sdtContent></w:sdt>".repeat(n));
        store(&[("word/document.xml", document(&format!("{deep}<w:p><w:r><w:t>shallow</w:t></w:r></w:p>")).as_bytes())])
    };
    let (text, e, steps) = vectorcraft_testkit::with_stack(1 << 20, || {
        let mut s = session();
        let r = place(&mut s, "a.docx", &nested(100)).unwrap();
        let text = placed(&s, &r).0;
        let e = place(&mut s, "a.docx", &nested(5000)).unwrap_err();
        (text, e, s.doc().unwrap().history.undo.len())
    });
    assert_eq!(text, "shallow");
    assert!(e.contains("nests elements more than 256 deep"), "{e}");
    assert_eq!(steps, 1, "only the placed file's undo step");
    // A font name is cut to 256 bytes.
    let long = format!(r#"<w:p><w:r><w:rPr><w:rFonts w:ascii="{}"/></w:rPr><w:t>font</w:t></w:r></w:p>"#, "é".repeat(1000));
    let r = place(&mut s, "a.docx", &store(&[("word/document.xml", document(&long).as_bytes())])).unwrap();
    let n = s.doc().unwrap().doc.node(NodeId(r["ids"][0].as_u64().unwrap())).unwrap().clone();
    let NodeKind::Text(t) = &n.kind else { panic!("not type") };
    assert_eq!(t.runs[0].style.font_family, "é".repeat(128));
    assert_eq!(s.doc().unwrap().history.undo.len(), 1, "failed places leave no undo step");
}

#[test]
fn docx_parts_in_utf16_with_a_byte_order_mark_place_their_text() {
    let mut s = session();
    let xml = format!(r#"<w:document xmlns:w="{W_NS}"><w:body><w:p><w:r><w:t>Grüße 東京</w:t></w:r></w:p></w:body></w:document>"#);
    for (bom, le) in [([0xFF, 0xFE], true), ([0xFE, 0xFF], false)] {
        let part = [&bom[..], &utf16(&xml, le)].concat();
        let zip = cmd::fileio::zip::store(&[("word/document.xml", &part[..])]).unwrap();
        let r = s.execute("file.place", &json!({"name": "a.docx", "dataBase64": vectorcraft_format::base64_encode(&zip)})).unwrap();
        assert_eq!(placed(&s, &r).0, "Grüße 東京", "little-endian: {le}");
    }
}

/// A style's `w:basedOn` chain stops at a style already in it, and takes in at most 32 styles.
#[test]
fn docx_based_on_chains_stop_at_a_cycle_and_after_32_styles() {
    let mut styles = String::from(concat!(
        r#"<w:style w:type="paragraph" w:styleId="A"><w:basedOn w:val="B"/><w:pPr><w:jc w:val="center"/></w:pPr></w:style>"#,
        r#"<w:style w:type="paragraph" w:styleId="B"><w:basedOn w:val="A"/><w:rPr><w:sz w:val="40"/></w:rPr></w:style>"#,
    ));
    // S0 is based on S1, S1 on S2, and so on to S32, the only one that sets a size.
    for i in 0..32 {
        styles += &format!(r#"<w:style w:type="paragraph" w:styleId="S{i}"><w:basedOn w:val="S{}"/></w:style>"#, i + 1);
    }
    styles += r#"<w:style w:type="paragraph" w:styleId="S32"><w:rPr><w:sz w:val="40"/></w:rPr></w:style>"#;
    let para = |style: &str, text: &str| format!(r#"<w:p><w:pPr><w:pStyle w:val="{style}"/></w:pPr><w:r><w:t>{text}</w:t></w:r></w:p>"#);
    let body = [para("A", "cycle"), para("S1", "thirty-two"), para("S0", "thirty-three"), "<w:p><w:r><w:t>plain</w:t></w:r></w:p>".into()].concat();
    let mut s = session();
    let r = s.execute("file.place", &json!({"name": "styles.docx", "dataBase64": vectorcraft_format::base64_encode(&docx(&body, &styles))})).unwrap();
    let n = s.doc().unwrap().doc.node(NodeId(r["ids"][0].as_u64().unwrap())).unwrap().clone();
    let NodeKind::Text(t) = &n.kind else { panic!("not type") };
    let size = |word: &str| t.runs.iter().find(|r| r.text.contains(word)).map(|r| r.style.size);
    assert_eq!(t.paragraph_styles()[0].justify, vectorcraft_doc::Justify::Center, "A takes its own alignment");
    assert_eq!(size("cycle"), Some(20.0), "A takes the size of B, which is based on A");
    assert_eq!(size("thirty-two"), Some(20.0), "a chain of 32 styles takes in the last one");
    assert_ne!(size("thirty-three"), Some(20.0), "a chain of 33 styles leaves the last one out");
    assert_eq!(size("thirty-three"), size("plain"));
}

/// The type placed from a Word document whose body, styles part and numbering part hold `body`,
/// `styles` and `numbering`, the numbering part named by a relationship, and the warnings.
fn placed_lists(body: &str, styles: &str, numbering: &str) -> (Box<vectorcraft_doc::TextObject>, Value) {
    let document = format!(r#"<w:document xmlns:w="{W_NS}"><w:body>{body}</w:body></w:document>"#);
    let styles = format!(r#"<w:styles xmlns:w="{W_NS}">{styles}</w:styles>"#);
    let numbering = format!(r#"<w:numbering xmlns:w="{W_NS}">{numbering}</w:numbering>"#);
    let rels = concat!(
        r#"<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="rId1" "#,
        r#"Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/numbering" Target="lists.xml"/></Relationships>"#
    );
    let files = [
        ("word/document.xml", document.as_str()),
        ("word/_rels/document.xml.rels", rels),
        ("word/styles.xml", styles.as_str()),
        ("word/lists.xml", numbering.as_str()),
    ];
    let zip = cmd::fileio::zip::store(&files).unwrap();
    let mut s = session();
    let r = s.execute("file.place", &json!({"name": "lists.docx", "dataBase64": vectorcraft_format::base64_encode(&zip)})).unwrap();
    let n = s.doc().unwrap().doc.node(NodeId(r["ids"][0].as_u64().unwrap())).unwrap().clone();
    let NodeKind::Text(t) = n.kind else { panic!("not type") };
    (t, r["warnings"].clone())
}

/// The marker the layout draws before each paragraph of `t`.
fn list_markers(t: &vectorcraft_doc::TextObject) -> Vec<Option<String>> {
    let (text, mut counts) = (t.plain_text(), vectorcraft_doc::text::ListCounts::default());
    let paras = t.paragraph_styles();
    assert_eq!(text.split('\n').count(), paras.len());
    text.split('\n').zip(&paras).map(|(line, p)| vectorcraft_doc::text::ParaList::next_marker(p.list, line.is_empty(), &mut counts)).collect()
}

/// A list level: its index, number format and text, and `rest` after them.
fn lvl(index: usize, format: &str, text: &str, rest: &str) -> String {
    format!(r#"<w:lvl w:ilvl="{index}"><w:start w:val="1"/><w:numFmt w:val="{format}"/><w:lvlText w:val="{text}"/>{rest}</w:lvl>"#)
}

/// List definition `id` holding `inside`, and the list instance of the same number.
fn list_definition(id: usize, inside: &str) -> String {
    format!(r#"<w:abstractNum w:abstractNumId="{id}">{inside}</w:abstractNum><w:num w:numId="{id}"><w:abstractNumId w:val="{id}"/></w:num>"#)
}

/// A paragraph holding `runs` at level `level` of list instance `num`, with `rest` in its properties.
fn list_para(num: usize, level: usize, rest: &str, runs: &str) -> String {
    format!(r#"<w:p><w:pPr><w:numPr><w:ilvl w:val="{level}"/><w:numId w:val="{num}"/></w:numPr>{rest}</w:pPr>{runs}</w:p>"#)
}

fn word_run(text: &str) -> String {
    format!("<w:r><w:t>{text}</w:t></w:r>")
}

#[test]
fn docx_numbers_and_bullets_place_as_lists() {
    let indent = |left: u32, hanging: u32| format!(r#"<w:pPr><w:ind w:left="{left}" w:hanging="{hanging}"/></w:pPr>"#);
    let levels = [
        lvl(0, "decimal", "%1.", &indent(720, 360)),
        lvl(1, "lowerLetter", "%2.", &indent(1440, 360)),
        lvl(2, "lowerRoman", "%3.", &format!(r#"<w:lvlJc w:val="right"/>{}"#, indent(2160, 180))),
        lvl(3, "bullet", "\u{F0B7}", &format!(r#"{}<w:rPr><w:rFonts w:ascii="Symbol"/></w:rPr>"#, indent(2880, 360))),
    ]
    .concat();
    // The second instance starts its first level at 5.
    let five = r#"<w:num w:numId="2"><w:abstractNumId w:val="1"/><w:lvlOverride w:ilvl="0"><w:startOverride w:val="5"/></w:lvlOverride></w:num>"#;
    let body = [
        list_para(1, 0, "", &word_run("one")),
        list_para(1, 1, "", &word_run("one a")),
        list_para(1, 1, "", &word_run("one b")),
        list_para(1, 2, "", &word_run("one b i")),
        list_para(1, 0, "", &word_run("two")),
        format!("<w:p>{}</w:p>", word_run("plain")),
        list_para(1, 0, "", &word_run("three")),
        list_para(2, 0, "", &word_run("five")),
        list_para(2, 0, "", &word_run("six")),
        list_para(1, 3, "", &word_run("bullet")),
    ]
    .concat();
    let (t, _) = placed_lists(&body, "", &format!("{}{five}", list_definition(1, &levels)));
    assert_eq!(t.plain_text(), "one\none a\none b\none b i\ntwo\nplain\nthree\nfive\nsix\nbullet", "the markers are not text");
    let markers = list_markers(&t);
    let markers: Vec<_> = markers.iter().map(|m| m.as_deref().unwrap_or("none")).collect();
    assert_eq!(markers, ["1.", "a.", "b.", "i.", "2.", "none", "3.", "5.", "6.", "\u{2022}"]);
    let paras = t.paragraph_styles();
    let starts: Vec<_> = paras.iter().map(|p| p.list.and_then(|l| l.start)).collect();
    assert_eq!(starts, [None, None, None, None, None, None, Some(3), Some(5), None, None], "only the numbers a list does not count to are given");
    let levels: Vec<_> = paras.iter().map(|p| p.list.map_or(0, |l| l.level)).collect();
    assert_eq!(levels, [1, 2, 2, 3, 1, 0, 1, 1, 1, 4]);
    let indents: Vec<_> = [0, 1, 3, 5, 9].map(|i: usize| (paras[i].laid_out_left_indent(), paras[i].first_line_indent)).into();
    // The right-aligned third level hangs 9 pt in the document and 18 pt in the list.
    assert_eq!(indents, [(36.0, -18.0), (72.0, -18.0), (108.0, -18.0), (0.0, 0.0), (144.0, -18.0)]);
}

/// An RTF file's lists, from its list tables, place with the markers and indents of a Word
/// document's: the third level's numbers end where the first line starts.
#[test]
fn rtf_numbers_and_bullets_place_as_lists() {
    let level = |format: usize, jc: usize, indents: &str, text: &str| {
        format!(r"{{\listlevel\levelnfc{format}\leveljc{jc}\levelfollow0\levelstartat1{{\leveltext{text};}}{{\levelnumbers;}}{indents}}}")
    };
    let levels = [
        level(0, 0, r"\fi-360\li720", r"\'02\'00."),
        level(23, 0, r"\f1\fi-360\li1440", r"\'01\u-3913 ?"),
        level(2, 2, r"\fi-180\li2160", r"\'02\'02."),
        level(23, 0, r"\f2\fi-360\li2880", r"\'01\u-3880 ?"),
    ]
    .concat();
    let rtf = [
        r"{\rtf1\ansi\deff0{\fonttbl{\f0 Arial;}{\f1\fcharset2 Symbol;}{\f2\fcharset2 Wingdings;}}{\*\listtable{\list",
        &levels,
        r"\listid7}}{\*\listoverridetable{\listoverride\listid7\listoverridecount0\ls1}}",
        r"\pard{\listtext 1.\tab}\ls1\ilvl0 one\par\pard{\listtext\f1\'b7\tab}\ls1\ilvl1 dot\par",
        r"\pard\ls1\ilvl2 third\par\pard\ls1\ilvl3 arrow\par\pard\ls1\ilvl0 two\par}",
    ]
    .concat();
    let mut s = session();
    let r = s.execute("file.place", &json!({"name": "lists.rtf", "dataBase64": vectorcraft_format::base64_encode(rtf.as_bytes())})).unwrap();
    let n = s.doc().unwrap().doc.node(NodeId(r["ids"][0].as_u64().unwrap())).unwrap().clone();
    let NodeKind::Text(t) = n.kind else { panic!("not type") };
    assert_eq!(t.plain_text(), "one\ndot\nthird\narrow\ntwo", "the markers are not text");
    let markers = list_markers(&t);
    let markers: Vec<_> = markers.iter().map(|m| m.as_deref().unwrap_or("none")).collect();
    assert_eq!(markers, ["1.", "\u{2022}", "i.", "\u{2022}", "2."]);
    let paras = t.paragraph_styles();
    let indents: Vec<_> = paras.iter().map(|p| (p.laid_out_left_indent(), p.first_line_indent)).collect();
    // The right-aligned third level hangs 9 pt in the document and 18 pt in the list.
    assert_eq!(indents, [(36.0, -18.0), (72.0, -18.0), (108.0, -18.0), (144.0, -18.0), (36.0, -18.0)]);
    assert_eq!(r["warnings"], json!(["the RTF file's list bullets from a symbol font that no list bullet is like were placed as dots"]));
}

#[test]
fn docx_list_markers_without_a_list_of_their_own_place_as_text() {
    let indent = |left: u32, hanging: u32| format!(r#"<w:pPr><w:ind w:left="{left}" w:hanging="{hanging}"/></w:pPr>"#);
    let numbering = [
        list_definition(1, &[lvl(0, "decimal", "%1)", &indent(720, 360)), lvl(1, "decimal", "%1.%2", &indent(1440, 720))].concat()),
        list_definition(2, &lvl(0, "decimal", "Step %1:", r#"<w:suff w:val="space"/><w:rPr><w:b/></w:rPr>"#)),
        list_definition(3, r#"<w:lvl w:ilvl="0"><w:start w:val="0"/><w:lvlText w:val="%1."/></w:lvl>"#),
        list_definition(4, &lvl(0, "decimal", "%1.", &indent(720, 360))),
        list_definition(5, &lvl(0, "decimal", "%1-", r#"<w:suff w:val="space"/><w:lvlJc w:val="right"/>"#)),
    ]
    .concat();
    let row = |text: &str| format!("<w:tr><w:tc><w:p>{}</w:p></w:tc><w:tc>{}</w:tc></w:tr>", word_run(text), list_para(4, 0, "", ""));
    let body = [
        list_para(1, 0, "", "<w:r><w:t>alpha</w:t><w:br/><w:t>beta</w:t></w:r>"),
        list_para(1, 1, "", &word_run("gamma")),
        list_para(2, 0, "", &word_run("go")),
        list_para(3, 0, "", &word_run("zero")),
        list_para(3, 0, "", &word_run("one")),
        format!("<w:tbl>{}{}</w:tbl>", row("x"), row("y")),
        list_para(4, 0, "", ""),
        list_para(4, 0, "", &word_run("after")),
        list_para(1, 0, "<w:bidi/>", &word_run("שלום")),
        list_para(5, 0, "", &word_run("right")),
    ]
    .concat();
    let (t, _) = placed_lists(&body, "", &numbering);
    assert_eq!(t.plain_text(), "1)\talpha\nbeta\n1.1\tgamma\nStep 1: go\n0.\tzero\none\nx\t1.\ny\t2.\n\nafter\n2) שלום\n1- right");
    let markers = list_markers(&t);
    let markers: Vec<_> = markers.iter().map(|m| m.as_deref().unwrap_or("none")).collect();
    assert_eq!(
        markers,
        ["none", "none", "none", "none", "none", "1.", "none", "none", "none", "4.", "none", "none"],
        "numbers from 1 with a period are a list's, and an empty paragraph is counted"
    );
    let step = t.runs.iter().find(|r| r.text == "Step 1: ").map(|r| r.style.font_style.as_str());
    assert_eq!(step, Some("Bold"), "the marker takes its level's formatting");
    let paras = t.paragraph_styles();
    let lines: Vec<_> =
        paras[..3].iter().map(|p| (p.left_indent, p.first_line_indent, p.tabs.iter().map(|t| t.position).collect::<Vec<_>>())).collect();
    assert_eq!(
        lines,
        [(36.0, -18.0, vec![36.0]), (36.0, 0.0, vec![]), (72.0, -36.0, vec![72.0])],
        "a tab after a marker goes to the left indent, where the text after a line break starts"
    );
    let indents = |i: usize| (paras[i].left_indent, paras[i].right_indent, paras[i].first_line_indent);
    assert_eq!(indents(6), (0.0, 0.0, 0.0), "a list in a cell doesn't indent the row");
    assert_eq!(indents(10), (0.0, 36.0, 0.0), "the first line of a right-to-left paragraph stays inside the frame");
    assert_eq!(indents(11), (0.0, 0.0, 0.0), "a right-aligned marker without a tab after it starts at the indent");
}

#[test]
fn docx_list_markers_the_lists_have_no_like_of_place_with_warnings() {
    let levels = [lvl(0, "chineseCounting", "%1.", ""), lvl(1, "bullet", "\u{F0D8}", r#"<w:rPr><w:rFonts w:ascii="Wingdings"/></w:rPr>"#)].concat();
    let numbering = list_definition(1, &levels);
    let (number, bullet) = (list_para(1, 0, "", &word_run("number")), list_para(1, 1, "", &word_run("bullet")));
    let (t, warnings) = placed_lists(&format!("{number}{bullet}"), "", &numbering);
    assert_eq!(t.plain_text(), "number\nbullet");
    assert_eq!(list_markers(&t), [Some("1.".to_string()), Some("\u{2022}".to_string())]);
    assert_eq!(warnings.as_array().map(Vec::len), Some(2), "{warnings}");
    let told: Vec<_> = ["Arabic digits", "dots"].into_iter().enumerate().map(|(i, w)| warnings[i].as_str().is_some_and(|s| s.contains(w))).collect();
    assert_eq!(told, [true, true], "{warnings}");
}

#[test]
fn docx_list_markers_that_are_left_out_give_no_warnings() {
    let space = r#"<w:suff w:val="space"/>"#;
    let numbering = list_definition(1, &[lvl(0, "chineseCounting", "%1)", space), lvl(1, "chineseCounting", "%2.", "")].concat());
    let hidden = format!("<w:p><w:pPr><w:rPr><w:vanish/></w:rPr></w:pPr>{}</w:p>", word_run("plain "));
    let after = format!("<w:p>{}</w:p>", word_run("after"));
    let empty = |level: usize| list_para(1, level, "", "");
    let joined = |level: usize| hidden.clone() + &list_para(1, level, "", &word_run("joined"));
    let cell = format!("<w:tbl><w:tr><w:tc>{}</w:tc></w:tr></w:tbl>", empty(0));
    for (body, text, told) in [
        (empty(0), "\nafter", false),
        (empty(1), "\nafter", false),
        (joined(0), "plain joined\nafter", false),
        // A list draws its number before the line, and an empty cell has its number as text.
        (joined(1), "plain joined\nafter", true),
        (cell, "1)\nafter", true),
        (empty(0) + &list_para(1, 0, "", &word_run("x")), "\n2) x\nafter", true),
    ] {
        let (t, warnings) = placed_lists(&(body + &after), "", &numbering);
        assert_eq!(t.plain_text(), text);
        assert_eq!(warnings.to_string().contains("Arabic digits"), told, "{text:?}: {warnings}");
    }
}

#[test]
fn docx_symbol_bullets_are_read_in_the_font_of_their_level_or_paragraph_mark() {
    let symbol = r#"<w:rPr><w:rFonts w:ascii="Symbol"/></w:rPr>"#;
    let numbering = list_definition(1, &[lvl(0, "bullet", "\u{F0A7}", ""), lvl(1, "bullet", "\u{F0A7}", symbol)].concat());
    let wingdings = r#"<w:rPr><w:rFonts w:ascii="Wingdings"/></w:rPr>"#;
    let (square, club) = (list_para(1, 0, wingdings, &word_run("square")), list_para(1, 1, wingdings, &word_run("club")));
    let (t, warnings) = placed_lists(&square, "", &numbering);
    assert_eq!(list_markers(&t), [Some("\u{25AA}".to_string())], "a level without a font has the paragraph mark's");
    assert!(!warnings.to_string().contains("dots"), "{warnings}");
    let (t, warnings) = placed_lists(&club, "", &numbering);
    assert_eq!(list_markers(&t), [Some("\u{2022}".to_string())]);
    assert!(warnings.to_string().contains("dots"), "{warnings}");
    let (t, _) = placed_lists(&format!("<w:tbl><w:tr><w:tc>{square}</w:tc></w:tr></w:tbl>"), "", &numbering);
    assert_eq!(t.plain_text(), "\u{25AA} square");
    assert_eq!(t.runs.len(), 1, "the bullet placed as text is in the text's font, not the symbol font of the paragraph mark");

    // A check mark isn't at a symbol font's codes, also when the font is the paragraph style's or
    // the level's, and a space draws nothing in one.
    let levels =
        [lvl(0, "bullet", "\u{2713}", ""), lvl(1, "bullet", "\u{2713}", symbol), lvl(2, "bullet", " ", ""), lvl(3, "bullet", "\u{A0}", "")].concat();
    let style = format!(r#"<w:style w:type="paragraph" w:styleId="W">{wingdings}</w:style>"#);
    let calibri = r#"<w:r><w:rPr><w:rFonts w:ascii="Calibri"/></w:rPr><w:t>text</w:t></w:r>"#;
    let body: String = (0..4).map(|level| list_para(1, level, r#"<w:pStyle w:val="W"/>"#, calibri)).collect();
    let (t, warnings) = placed_lists(&body, &style, &list_definition(1, &levels));
    assert_eq!(t.plain_text(), "\u{2713}\ttext\n\u{2713}\ttext\ntext\ntext");
    let marked: Vec<_> = t.runs.iter().filter(|r| r.text.contains('\u{2713}')).map(|r| r.style.font_family.as_str()).collect();
    assert!(!marked.is_empty() && !marked.contains(&"Wingdings") && !marked.contains(&"Symbol"), "{marked:?}");
    assert!(!warnings.to_string().contains("dots"), "{warnings}");
}

#[test]
fn docx_legal_numbering_writes_every_number_in_arabic_digits() {
    let levels = [lvl(0, "upperRoman", "%1.", ""), lvl(1, "lowerRoman", "%1.%2.", "<w:isLgl/>"), lvl(2, "lowerLetter", "%3.", "<w:isLgl/>")];
    let body: String = (0..3).map(|level| list_para(1, level, "", &word_run("x"))).collect();
    let (t, _) = placed_lists(&body, "", &list_definition(1, &levels.concat()));
    assert_eq!(t.plain_text(), "x\n1.1.\tx\nx");
    assert_eq!(list_markers(&t), [Some("I.".to_string()), None, Some("1.".into())]);
}

#[test]
fn docx_styles_put_paragraphs_in_lists() {
    let indent = r#"<w:pPr><w:ind w:left="720" w:hanging="360"/></w:pPr>"#;
    let numbering = [
        list_definition(
            1,
            &[
                lvl(0, "decimal", "%1.", &format!(r#"<w:pStyle w:val="H1"/>{indent}"#)),
                // Its numbers never start again.
                lvl(1, "decimal", "%2.", &format!(r#"<w:lvlRestart w:val="0"/><w:pStyle w:val="H2"/>{indent}"#)),
            ]
            .concat(),
        ),
        list_definition(2, r#"<w:numStyleLink w:val="Outline"/>"#),
        list_definition(3, &format!(r#"<w:styleLink w:val="Outline"/>{}"#, lvl(0, "upperRoman", "%1.", ""))),
    ]
    .concat();
    let styles = concat!(
        r#"<w:style w:type="paragraph" w:styleId="H1"><w:pPr><w:numPr><w:numId w:val="1"/></w:numPr></w:pPr></w:style>"#,
        r#"<w:style w:type="paragraph" w:styleId="H2"><w:pPr><w:numPr><w:numId w:val="1"/></w:numPr></w:pPr></w:style>"#,
    );
    let para = |style: &str, rest: &str, text: &str| format!(r#"<w:p><w:pPr><w:pStyle w:val="{style}"/>{rest}</w:pPr>{}</w:p>"#, word_run(text));
    let body = [
        para("H1", "", "A"),
        para("H2", "", "B"),
        para("H1", "", "C"),
        para("H2", "", "D"),
        para("H1", r#"<w:numPr><w:numId w:val="0"/></w:numPr>"#, "E"),
        para("H1", r#"<w:ind w:left="1000"/>"#, "F"),
        list_para(2, 0, "", &word_run("G")),
    ]
    .concat();
    let (t, _) = placed_lists(&body, styles, &numbering);
    let markers = list_markers(&t);
    let markers: Vec<_> = markers.iter().map(|m| m.as_deref().unwrap_or("none")).collect();
    assert_eq!(markers, ["1.", "1.", "2.", "2.", "none", "3.", "I."]);
    let paras = t.paragraph_styles();
    let indents: Vec<_> = [0, 1, 4, 5].map(|i: usize| paras[i].laid_out_left_indent()).into();
    assert_eq!(indents, [36.0, 36.0, 0.0, 50.0], "a paragraph's own indent wins over its list's, and number 0 takes it out of the list");
}

#[test]
fn docx_hidden_and_deleted_paragraph_marks_and_line_ends_in_the_xml_keep_lists_in_step() {
    let hidden = "<w:rPr><w:vanish/></w:rPr>";
    let deleted = r#"<w:rPr><w:del w:id="1" w:author="A"/></w:rPr>"#;
    let body = [
        list_para(1, 0, hidden, &word_run("run ")),
        list_para(1, 0, "", &word_run("in\nhere")),
        list_para(1, 0, hidden, &format!("<w:r>{hidden}<w:t>unseen</w:t></w:r>")),
        list_para(1, 0, "", &word_run("next")),
        list_para(1, 0, deleted, r#"<w:del w:id="2" w:author="A"><w:r><w:delText>gone</w:delText></w:r></w:del>"#),
        list_para(1, 0, "", &word_run("last")),
        format!("<w:p><w:pPr>{hidden}</w:pPr>{}</w:p>", word_run("plain ")),
        list_para(1, 0, "", &word_run("joined")),
        list_para(1, 0, deleted, "<w:r><w:t>end</w:t><w:br/></w:r>"),
        list_para(1, 0, "", &word_run("broken")),
        list_para(1, 0, "", &word_run("six")),
    ]
    .concat();
    let (t, _) = placed_lists(&body, "", &list_definition(1, &lvl(0, "decimal", "%1.", "")));
    assert_eq!(t.plain_text(), "run in here\nnext\nlast\nplain joined\nend\nbroken\nsix");
    let markers = list_markers(&t);
    let markers: Vec<_> = markers.iter().map(|m| m.as_deref().unwrap_or("none")).collect();
    assert_eq!(markers, ["1.", "2.", "3.", "4.", "5.", "none", "6."]);

    let cell = |rest: &str, text: &str| format!("<w:tc><w:p><w:pPr>{rest}</w:pPr>{}</w:p></w:tc>", word_run(text));
    let row = [cell("", "a"), format!("<w:tc><w:p><w:pPr>{deleted}</w:pPr></w:p></w:tc>"), cell(deleted, "c")].concat();
    let body = format!("<w:p><w:pPr>{deleted}</w:pPr>{}</w:p><w:tbl><w:tr>{row}</w:tr></w:tbl><w:p>{}</w:p>", word_run("Intro"), word_run("end"));
    let (t, _) = placed_lists(&body, "", "");
    assert_eq!(t.plain_text(), "Intro\na\t\tc\nend", "a deleted mark doesn't join a paragraph to a table or a cell to another");

    // A numbered cell without text has its number whether or not its paragraph's mark is hidden.
    let rows: String =
        ["", deleted, hidden, ""].iter().map(|rest| format!("<w:tr><w:tc>{}</w:tc>{}</w:tr>", list_para(1, 0, rest, ""), cell("", "x"))).collect();
    let (t, _) = placed_lists(&format!("<w:tbl>{rows}</w:tbl>"), "", &list_definition(1, &lvl(0, "decimal", "%1.", "")));
    assert_eq!(t.plain_text(), "1.\tx\n2.\tx\n3.\tx\n4.\tx");
}

/// A list starts again in each of the document's text boxes, also in one that is in another.
#[test]
fn docx_lists_start_again_in_each_text_box() {
    let boxed = |runs: &str| {
        let items = [list_para(1, 0, "", runs), list_para(1, 0, "", &word_run("next"))].concat();
        format!("<w:r><w:pict><w:txbxContent>{items}</w:txbxContent></w:pict></w:r>")
    };
    let first = [word_run("one"), boxed(&[word_run("outer"), boxed(&word_run("inner"))].concat()), boxed(&word_run("last"))].concat();
    let body = [list_para(1, 0, "", &first), list_para(1, 0, "", &word_run("two"))].concat();
    let (t, _) = placed_lists(&body, "", &list_definition(1, &lvl(0, "decimal", "%1.", "")));
    assert_eq!(t.plain_text(), "one\ntwo\nouter\nnext\ninner\nnext\nlast\nnext");
    let markers: Vec<_> = list_markers(&t).into_iter().flatten().collect();
    assert_eq!(markers, ["1.", "2.", "1.", "2.", "1.", "2.", "1.", "2."]);
}

#[test]
fn docx_deleted_table_rows_and_cells_are_left_out_and_not_counted() {
    let numbered = format!("<w:tc>{}</w:tc>", list_para(1, 0, "", ""));
    let cell = |props: &str, text: &str| format!("<w:tc>{props}<w:p>{}</w:p></w:tc>", word_run(text));
    let row = |props: &str, cells: &str| format!("<w:tr>{props}{cells}</w:tr>");
    let deleted_row = r#"<w:trPr><w:del w:id="1" w:author="A"/></w:trPr>"#;
    let deleted_cell = r#"<w:tcPr><w:cellDel w:id="2" w:author="A"/></w:tcPr>"#;
    let rows = [
        row("", &format!("{numbered}{}", cell("", "a"))),
        row(deleted_row, &format!("{numbered}{}", cell("", "row"))),
        row("", &format!("{numbered}{}{}", cell(deleted_cell, "cell"), cell("", "b"))),
        // Every cell of a row that isn't deleted itself.
        row("", &cell(deleted_cell, "cells")),
        row("", &format!("{numbered}{}", cell("", "c"))),
    ]
    .concat();
    let (t, _) = placed_lists(&format!("<w:tbl>{rows}</w:tbl>"), "", &list_definition(1, &lvl(0, "decimal", "%1.", "")));
    assert_eq!(t.plain_text(), "1.\ta\n2.\tb\n3.\tc");

    // The text around a deleted table is one paragraph when the mark before it is deleted too, and a
    // deleted table in a cell leaves the cell in its row.
    let deleted_mark = r#"<w:pPr><w:rPr><w:del w:id="3" w:author="A"/></w:rPr></w:pPr>"#;
    let table = |rows: &str| format!("<w:tbl>{rows}</w:tbl>");
    let gone = table(&row(deleted_row, &cell("", "row")));
    let body = [
        format!("<w:p>{deleted_mark}{}</w:p>{gone}<w:p>{}</w:p>", word_run("start "), word_run("end")),
        table(&row("", &format!("{}<w:tc>{}<w:p>{}</w:p></w:tc>", cell("", "a"), table(&row("", &cell(deleted_cell, "cell"))), word_run("b")))),
    ]
    .concat();
    let (t, _) = placed_lists(&body, "", "");
    assert_eq!(t.plain_text(), "start end\na\tb");
}

#[test]
fn docx_text_that_goes_on_in_a_list_paragraph_has_no_hanging_indent_without_a_marker() {
    let numbering = list_definition(1, &lvl(0, "decimal", "%1)", r#"<w:pPr><w:ind w:left="720" w:hanging="360"/></w:pPr>"#));
    let plain = format!("<w:p><w:pPr><w:rPr><w:vanish/></w:rPr></w:pPr>{}</w:p>", word_run("plain "));
    let body = [plain, list_para(1, 0, "", &word_run("joined")), list_para(1, 0, "", &word_run("next"))].concat();
    let (t, _) = placed_lists(&body, "", &numbering);
    assert_eq!(t.plain_text(), "plain joined\n2)\tnext");
    let indents: Vec<_> = t.paragraph_styles().iter().map(|p| (p.left_indent, p.first_line_indent)).collect();
    assert_eq!(indents, [(36.0, 0.0), (36.0, -18.0)]);
    let directions: Vec<_> = t.paragraph_styles().iter().map(|p| p.direction).collect();
    assert_eq!(directions, [None, Some(vectorcraft_doc::text::ParaDirection::LeftToRight)], "only a marker sets the direction");
}

#[test]
fn docx_numbers_count_on_from_a_level_that_was_skipped() {
    let levels = [lvl(0, "decimal", "%1", ""), lvl(1, "decimal", "%1.%2", ""), lvl(2, "decimal", "%1.%2.%3", "")].concat();
    // The second instance starts its second level at 5.
    let five = r#"<w:num w:numId="2"><w:abstractNumId w:val="1"/><w:lvlOverride w:ilvl="1"><w:startOverride w:val="5"/></w:lvlOverride></w:num>"#;
    let body: String =
        [(1, 0), (1, 2), (1, 1), (1, 2), (2, 0), (2, 2), (2, 1)].map(|(num, level)| list_para(num, level, "", &word_run("x"))).concat();
    let (t, _) = placed_lists(&body, "", &format!("{}{five}", list_definition(1, &levels)));
    assert_eq!(t.plain_text(), "1\tx\n1.1.1\tx\n1.2\tx\n1.2.1\tx\n2\tx\n2.5.1\tx\n2.6\tx");
    let body = [list_para(1, 1, "", &word_run("x")), list_para(1, 0, "", &word_run("x"))].concat();
    let (t, _) = placed_lists(&body, "", &list_definition(1, &levels));
    assert_eq!(t.plain_text(), "1.1\tx\n2\tx", "also at the start of the list");
}

#[test]
fn docx_a_replaced_level_starts_a_list_but_does_not_restart_it() {
    // The second instance replaces the level with one that starts at 5, without `w:startOverride`.
    let replaced = concat!(
        r#"<w:num w:numId="2"><w:abstractNumId w:val="1"/><w:lvlOverride w:ilvl="0"><w:lvl w:ilvl="0"><w:start w:val="5"/>"#,
        r#"<w:numFmt w:val="decimal"/><w:lvlText w:val="%1:"/></w:lvl></w:lvlOverride></w:num>"#
    );
    let numbering = format!("{}{replaced}", list_definition(1, &lvl(0, "decimal", "%1)", "")));
    let markers = |nums: &[usize]| {
        let body: String = nums.iter().map(|&num| list_para(num, 0, "", &word_run("x"))).collect();
        placed_lists(&body, "", &numbering).0.plain_text()
    };
    assert_eq!(markers(&[1, 2, 2]), "1)\tx\n2:\tx\n3:\tx", "the list has started, so it counts on");
    assert_eq!(markers(&[2, 1]), "5:\tx\n6)\tx", "the list starts at the replaced level's start");
}

#[test]
fn docx_list_markers_stay_beside_their_text() {
    let indent = r#"<w:pPr><w:ind w:left="720" w:hanging="360"/></w:pPr>"#;
    let numbering = [
        list_definition(1, &[lvl(0, "decimal", "%1.", indent), lvl(1, "none", "", indent)].concat()),
        list_definition(2, &lvl(0, "decimal", "%1)", indent)),
    ]
    .concat();
    let body = [
        list_para(1, 0, "", &word_run("كتاب")),
        list_para(1, 1, "", &word_run("blank")),
        list_para(2, 0, r#"<w:jc w:val="right"/>"#, &word_run("right")),
    ]
    .concat();
    let (t, _) = placed_lists(&body, "", &numbering);
    assert_eq!(t.plain_text(), "كتاب\nblank\n1) right", "a marker in right-aligned type has a space after it, not a tab");
    let paras = t.paragraph_styles();
    assert_eq!(paras[0].direction, Some(vectorcraft_doc::text::ParaDirection::LeftToRight), "the marker is at the left whatever the text's script");
    assert_eq!((paras[1].left_indent, paras[1].first_line_indent), (36.0, 0.0), "the first line after a blank marker starts at the indent");
}

/// Where the layout sets the first character of `word` in `t` and the glyph before it, from the
/// frame's left edge.
fn word_and_glyph_before(t: &vectorcraft_doc::TextObject, word: &str) -> (f64, Option<f64>) {
    let at = t.plain_text().find(word).unwrap();
    let glyphs = vectorcraft_text::layout(vectorcraft_text::FontDb::global(), t).glyphs;
    let i = glyphs.iter().position(|g| g.len > 0 && g.byte == at).unwrap();
    (glyphs[i].origin.x, i.checked_sub(1).map(|before| glyphs[before].origin.x))
}

/// Where the layout sets the first character of `word` in `t`, from the frame's left edge.
fn word_starts(t: &vectorcraft_doc::TextObject, word: &str) -> f64 {
    word_and_glyph_before(t, word).0
}

/// Where the list marker before `word` ends in `t`, from the frame's left edge: where the tab
/// between them starts.
fn marker_ends(t: &vectorcraft_doc::TextObject, word: &str) -> f64 {
    word_and_glyph_before(t, word).1.unwrap()
}

#[test]
fn docx_text_after_a_wide_right_aligned_marker_starts_at_the_left_indent() {
    let level = |index: usize, format: &str, text: &str| {
        let start = r#"<w:start w:val="88"/>"#;
        let rest = r#"<w:lvlJc w:val="right"/><w:pPr><w:ind w:left="2160" w:hanging="180"/></w:pPr>"#;
        format!(r#"<w:lvl w:ilvl="{index}">{start}<w:numFmt w:val="{format}"/><w:lvlText w:val="{text}"/>{rest}</w:lvl>"#)
    };
    let numbering = list_definition(1, &[level(0, "lowerRoman", "%1."), level(1, "decimal", "(%1.%2.%2.%2)")].concat());
    let runs = |first: &str, second: &str| format!("<w:r><w:t>{first}</w:t><w:br/><w:t>{second}</w:t></w:r>");
    let body = [list_para(1, 0, "", &runs("listed", "below")), list_para(1, 1, "", &runs("typed", "under"))].concat();
    let (t, _) = placed_lists(&body, "", &numbering);
    assert_eq!(t.plain_text(), "listed\nbelow\n(lxxxviii.88.88.88)\ttyped\nunder");
    assert_eq!(list_markers(&t).first().cloned().flatten().as_deref(), Some("lxxxviii."));
    let paras = t.paragraph_styles();
    assert!(paras[0].first_line_indent < -18.0 && paras[2].first_line_indent < -18.0, "both markers are wider than 18 pt");
    for word in ["listed", "below", "typed", "under"] {
        let x = word_starts(&t, word);
        assert!((x - 108.0).abs() < 1e-6, "{word} starts at {x}");
    }
}

#[test]
fn docx_right_aligned_marker_without_a_hanging_indent_ends_where_the_first_line_starts() {
    let level = |index: usize, text: &str, first: i32| {
        let rest = format!(r#"<w:lvlJc w:val="right"/><w:pPr><w:ind w:left="720" w:firstLine="{first}"/></w:pPr>"#);
        lvl(index, "decimal", text, &rest)
    };
    // A list and a marker placed as text, at the left indent of 36 pt and half an inch after it.
    let levels = [level(0, "%1.", 0), level(1, "%2)", 0), level(2, "%3.", 720), level(3, "%4)", 720)].concat();
    let body: String = ["one", "two", "three", "four"].iter().enumerate().map(|(i, word)| list_para(1, i, "", &word_run(word))).collect();
    let (t, _) = placed_lists(&body, "", &list_definition(1, &levels));
    assert_eq!(t.plain_text(), "one\n1)\ttwo\nthree\n1)\tfour");
    for (word, first, stop) in [("one", 36.0, 72.0), ("two", 36.0, 72.0), ("three", 72.0, 108.0), ("four", 72.0, 108.0)] {
        let end = marker_ends(&t, word);
        assert!((end - first).abs() < 0.01, "the marker before {word} ends at {end}");
        let x = word_starts(&t, word);
        assert!((x - stop).abs() < 1e-6, "{word} starts at {x}");
    }
}

#[test]
fn docx_text_after_a_marker_placed_as_text_goes_to_a_left_indent_of_0() {
    let numbering = list_definition(1, &lvl(0, "decimal", "%1)", r#"<w:pPr><w:ind w:left="0" w:hanging="720"/></w:pPr>"#));
    let (t, _) = placed_lists(&list_para(1, 0, "", &word_run("word")), "", &numbering);
    assert_eq!(t.plain_text(), "1)\tword");
    let x = word_starts(&t, "word");
    assert!(x.abs() < 1e-6, "the text starts at {x}");
}

#[test]
fn docx_text_after_a_marker_placed_as_text_starts_at_the_frames_edge_when_the_left_indent_is_before_it() {
    let numbering = list_definition(1, &lvl(0, "decimal", "%1)", r#"<w:pPr><w:ind w:left="-360" w:hanging="720"/></w:pPr>"#));
    let (t, _) = placed_lists(&list_para(1, 0, "", &word_run("word")), "", &numbering);
    assert_eq!(t.plain_text(), "1)\tword");
    let paras = t.paragraph_styles();
    assert_eq!((paras[0].left_indent, paras[0].first_line_indent), (-18.0, -36.0));
    let x = word_starts(&t, "word");
    assert!(x.abs() < 1e-6, "the text starts at {x}");
}

#[test]
fn docx_whose_numbering_part_cannot_be_read_places_without_its_lists() {
    // Cut short, and nested more than 256 deep.
    let parts = [("<w:num>".to_string(), "well-formed"), (format!("{}{}", "<w:num>".repeat(300), "</w:num>".repeat(300)), "deep")];
    vectorcraft_testkit::with_stack(1 << 20, || {
        for (numbering, why) in &parts {
            let (t, warnings) = placed_lists(&list_para(1, 0, "", &word_run("kept")), "", numbering);
            assert_eq!(t.plain_text(), "kept");
            assert_eq!(list_markers(&t), [None]);
            let warnings = warnings.to_string();
            assert!(warnings.contains("were left out") && warnings.contains(why), "{warnings}");
        }
    });
}

/// A document whose relationships name parts that its package doesn't have is placed with a warning
/// for each, and one without such parts or relationships is placed without warnings.
#[test]
fn docx_names_the_parts_its_package_does_not_have() {
    let document = format!(r#"<w:document xmlns:w="{W_NS}"><w:body>{}</w:body></w:document>"#, list_para(1, 0, "", &word_run("kept")));
    let place = |rels: &str| {
        let rels = format!("<Relationships>{rels}</Relationships>");
        let files = [("word/document.xml", document.as_str()), ("word/_rels/document.xml.rels", rels.as_str())];
        let zip = cmd::fileio::zip::store(&files).unwrap();
        let mut s = session();
        let r = s.execute("file.place", &json!({"name": "a.docx", "dataBase64": vectorcraft_format::base64_encode(&zip)})).unwrap();
        assert_eq!(placed(&s, &r).0, "kept");
        r["warnings"].clone()
    };
    let rel = |kind: &str, target: &str| format!(r#"<Relationship Id="{kind}" Type="officeDocument/{kind}" Target="{target}"/>"#);
    assert_eq!(place(""), json!([]));
    let lists = |name: &str| format!("the Word document's list numbers, bullets and list indents were left out: its package has no `{name}`");
    let all = [rel("theme", "theme/theme1.xml"), rel("numbering", "lists.xml"), rel("styles", "/word/styles.xml")].concat();
    assert_eq!(
        place(&all),
        json!([
            "the Word document's theme fonts were left out: its package has no `word/theme/theme1.xml`",
            lists("word/lists.xml"),
            "the Word document's styles were left out: its package has no `word/styles.xml`",
        ])
    );
    // A long name is cut to 256 bytes.
    assert_eq!(place(&rel("numbering", &"x".repeat(1000))), json!([lists(&format!("word/{}", "x".repeat(251)))]));
}

#[test]
fn docx_paragraph_that_names_only_its_list_keeps_its_styles_level() {
    let two = [lvl(0, "decimal", "%1.", ""), lvl(1, "lowerLetter", "%2.", "")].concat();
    let numbering = [list_definition(1, &two), list_definition(2, &two), list_definition(3, &lvl(0, "upperRoman", "%1.", ""))].concat();
    let styles = r#"<w:style w:type="paragraph" w:styleId="S"><w:pPr><w:numPr><w:ilvl w:val="1"/><w:numId w:val="1"/></w:numPr></w:pPr></w:style>"#;
    let para =
        |num: usize| format!(r#"<w:p><w:pPr><w:pStyle w:val="S"/><w:numPr><w:numId w:val="{num}"/></w:numPr></w:pPr>{}</w:p>"#, word_run("item"));
    let (t, _) = placed_lists(&[para(2), para(3)].concat(), styles, &numbering);
    assert_eq!(list_markers(&t), [Some("a.".to_string()), Some("I.".to_string())], "a list without the style's level takes its first");
    let levels: Vec<_> = t.paragraph_styles().iter().map(|p| p.list.map_or(0, |l| l.level)).collect();
    assert_eq!(levels, [2, 1]);
}

/// Run containers and table rows nested more than 64 deep are left out; ones nested 60 deep are placed.
#[test]
fn docx_run_containers_and_table_rows_nested_past_the_depth_read_are_left_out() {
    let wrap = |n: usize, open: &str, close: &str, inner: &str| format!("{}{inner}{}", open.repeat(n), close.repeat(n));
    let run = |text: &str| format!("<w:r><w:t>{text}</w:t></w:r>");
    let tagged = |n: usize, text: &str| wrap(n, "<w:smartTag>", "</w:smartTag>", &run(text));
    let row = |n: usize, text: &str| {
        let tr = format!("<w:tr><w:tc><w:p>{}</w:p></w:tc></w:tr>", run(text));
        format!("<w:tbl>{}</w:tbl>", wrap(n, "<w:sdt><w:sdtContent>", "</w:sdtContent></w:sdt>", &tr))
    };
    let body = format!("<w:p>{}{}{}</w:p>{}{}", tagged(70, "deep "), tagged(60, "kept "), run("shallow"), row(70, "deep row"), row(60, "kept row"));
    let mut s = session();
    let r = s.execute("file.place", &json!({"name": "nested.docx", "dataBase64": vectorcraft_format::base64_encode(&docx(&body, ""))})).unwrap();
    assert_eq!(placed(&s, &r).0, "kept shallow\nkept row");
}

#[test]
fn doc_places_as_area_type_with_its_styles_and_formatting() {
    let navy: &[u8] = &[0x1F, 0x38, 0x64, 0];
    // Normal: 11 pt with 8 pt after; Heading (based on Normal): centered, 12 pt before and none
    // after, in Arial, bold, 16 pt and navy; Emphasis, a character style: italic.
    let mut styles = vec![
        Some((1, 0x0FFF, prls(&[(0xA414, &[160, 0])]), prls(&[(0x4A43, &[22, 0])]))),
        Some((
            1,
            0,
            prls(&[(0x2403, &[1]), (0xA413, &[240, 0]), (0xA414, &[0, 0])]),
            prls(&[(0x4A4F, &[1, 0]), (0x0835, &[1]), (0x4A43, &[32, 0]), (0x6870, navy)]),
        )),
    ];
    styles.resize_with(10, || None);
    styles.push(Some((2, 0x0FFF, vec![], prls(&[(0x0836, &[1])]))));
    // The first piece holds characters 0 to 24 ("notes" at 7, the first paragraph mark at 12), the
    // second "styled" at 25, "2" at 31, "hidden" at 32, "gone" at 38, " café ✓ " at 42, the field
    // at 50 (its result "7" at 58) and the paragraph mark at 60.
    let doc = Word97 {
        pieces: vec![("Report notes\r“Plain” and ", true), ("styled2hiddengone café ✓ \u{13} PAGE \u{14}7\u{15}\r", false)],
        chpx: vec![
            (7, 12, prls(&[(0x4A30, &[10, 0])])),
            (25, 31, prls(&[(0x4A4F, &[2, 0]), (0x0836, &[1]), (0x2A3E, &[1])])),
            (31, 32, prls(&[(0x2A48, &[1])])),
            (32, 38, prls(&[(0x083C, &[1])])),
            (38, 42, prls(&[(0x0800, &[1])])),
            (42, 50, prls(&[(0x0801, &[1])])),
        ],
        papx: vec![(12, 1, vec![]), (60, 0, prls(&[(0x840F, &[0xD0, 0x02]), (0x8411, &(-360i16).to_le_bytes()), (0x2403, &[3])]))],
        styles,
        fonts: vec!["Times New Roman", "Arial", "Courier New"],
        ..Word97::default()
    };
    let mut s = session();
    s.execute("document.setup", &json!({"superscript": {"size": 50, "position": 40}})).unwrap();
    let file = json!({"name": "report.doc", "dataBase64": vectorcraft_format::base64_encode(&doc.build())});
    let r = s.execute("file.place", &file).unwrap();
    assert_eq!((r["format"].as_str(), r["name"].as_str()), (Some("doc"), Some("report.doc")));
    let (text, frame) = placed(&s, &r);
    assert_eq!(text, "Report notes\n“Plain” and styled2 café ✓ 7", "hidden and deleted text and the field's instructions are left out");
    assert!(close(frame, Rect::new(36.0, 36.0, 364.0, 264.0)), "the artboard less a 36 pt margin: {frame:?}");
    let n = s.doc().unwrap().doc.node(NodeId(r["ids"][0].as_u64().unwrap())).unwrap().clone();
    let NodeKind::Text(t) = &n.kind else { panic!("not type") };
    let runs: Vec<_> = t.runs.iter().map(|r| (r.text.as_str(), r.style.font_family.as_str(), r.style.font_style.as_str(), r.style.size)).collect();
    assert_eq!(
        runs,
        [
            ("Report ", "Arial", "Bold", 16.0),
            ("notes", "Arial", "Bold Italic", 16.0),
            ("\n", "Arial", "Bold", 16.0),
            ("“Plain” and ", "Times New Roman", "Regular", 11.0),
            ("styled", "Courier New", "Italic", 11.0),
            ("2", "Times New Roman", "Regular", 11.0),
            (" café ✓ 7", "Times New Roman", "Regular", 11.0),
        ]
    );
    let navy = vectorcraft_color::Paint::solid(vectorcraft_color::Color::rgb8(0x1F, 0x38, 0x64));
    assert_eq!((t.runs[0].style.fill == navy, t.runs[1].style.fill == navy, t.runs[3].style.fill == navy), (true, true, false));
    assert_eq!((t.runs[3].style.underline, t.runs[4].style.underline), (false, true));
    let superscript = vectorcraft_doc::ScriptMetrics { size: 50.0, position: 40.0 };
    assert_eq!(t.runs[5].style.position, vectorcraft_doc::CharPosition::Superscript(superscript), "in Document Setup's proportions");
    let paras = t.paragraph_styles();
    let summary: Vec<_> = paras.iter().map(|p| (p.justify, p.left_indent, p.first_line_indent, p.space_before, p.space_after)).collect();
    assert_eq!(summary, [(vectorcraft_doc::Justify::Center, 0.0, 0.0, 12.0, 0.0), (vectorcraft_doc::Justify::JustifyLeft, 36.0, -18.0, 0.0, 8.0)]);
    let fields = "the Word document's fields were placed as the text of their results";
    let revisions = "the Word document's tracked changes were accepted: deleted text was left out and inserted text kept";
    assert_eq!(r["warnings"], json!([fields, revisions]));
    let st = s.doc().unwrap();
    assert_eq!((st.history.undo.len(), st.selection.objects.len()), (2, 1), "Document Setup and Place, each one undo step");
    // Info and the place cursor report it as a Word 97-2003 document, with the same warnings.
    let info = s.execute("file.place.info", &file).unwrap();
    assert_eq!((info["format"].as_str(), info["width"].as_f64(), &info["warnings"]), (Some("doc"), Some(468.0), &json!([fields, revisions])));
    let q = s.execute("file.place.queue", &json!({"files": [file]})).unwrap();
    assert_eq!((q["count"].as_u64(), q["files"][0]["format"].as_str()), (Some(1), Some("doc")));
}

/// The Prm0 of the sprm `isprm` stands for, with operand `val`.
fn prm0(isprm: u8, val: u8) -> u16 {
    u16::from_le_bytes([isprm << 1, val])
}

#[test]
fn doc_saved_with_fast_save_places_with_the_properties_of_its_pieces() {
    use vectorcraft_doc::Justify;
    // Normal: 11 pt with 8 pt after; Heading 1: centered, bold, 16 pt; Heading 2, based on Normal:
    // italic; a character style: italic.
    let mut styles = vec![
        Some((1, 0x0FFF, prls(&[(0xA414, &[160, 0])]), prls(&[(0x4A43, &[22, 0])]))),
        Some((1, 0x0FFF, prls(&[(0x2403, &[1])]), prls(&[(0x0835, &[1]), (0x4A43, &[32, 0])]))),
        Some((1, 0, vec![], prls(&[(0x0836, &[1])]))),
    ];
    styles.resize_with(10, || None);
    styles.push(Some((2, 0x0FFF, vec![], prls(&[(0x0836, &[1])]))));
    let doc = |flags| Word97 {
        pieces: vec![
            ("Old ", true),      // 0 to 3
            ("words\r", true),   // 4 to 9
            ("Title\r", true),   // 10 to 15
            ("gone", true),      // 16 to 19
            ("right\r", false),  // 20 to 25
            ("a", true),         // 26
            ("b\r", true),       // 27 and 28
            ("Sub\r", true),     // 29 to 32
            ("plain\r", true),   // 33 to 38
            ("the end\r", true), // 39 to 46
        ],
        prms: vec![
            prm0(0x55, 1), // sprmCFBold
            0,
            prm1(0),
            prm0(0x41, 1), // sprmCFRMarkDel
            prm1(1),
            prm0(0x05, 2), // sprmPJc, in a piece that holds no paragraph mark
            prm0(0x05, 1),
            prm0(0x04, 1),    // sprmPIncLvl
            prm0(0x55, 0x80), // bold as the styles give it
            prm1(9),          // no such list
        ],
        prcs: vec![
            // Heading 1, and no direct character formatting.
            prls(&[(0x4600, &[1, 0]), (0x2A33, &[0])]),
            // Aligned to the end, 36 pt from the start; the character style, at 24 pt.
            prls(&[(0x2461, &[2]), (0x845E, &720i16.to_le_bytes()), (0x4A30, &[10, 0]), (0x4A43, &[48, 0])]),
        ],
        chpx: vec![(10, 16, prls(&[(0x4A43, &[20, 0])])), (20, 26, prls(&[(0x0835, &[1]), (0x2A3E, &[1])])), (33, 39, prls(&[(0x0835, &[1])]))],
        // "Sub" is in Heading 1, aligned right: its piece makes it Heading 2 and keeps the alignment.
        papx: [9, 15, 25, 28, 32, 38, 46].map(|mark| if mark == 32 { (mark, 1, prls(&[(0x2403, &[2])])) } else { (mark, 0, vec![]) }).to_vec(),
        styles: styles.clone(),
        fonts: vec!["Arial"],
        flags,
        ..Word97::default()
    };
    // fComplex with three fast saves (cQuickSaves), then the same pieces after a full save.
    for flags in [0x0034, 0] {
        let mut s = session();
        let file = json!({"name": "fast.doc", "dataBase64": vectorcraft_format::base64_encode(&doc(flags).build())});
        let r = s.execute("file.place", &file).unwrap();
        let n = s.doc().unwrap().doc.node(NodeId(r["ids"][0].as_u64().unwrap())).unwrap().clone();
        let NodeKind::Text(t) = &n.kind else { panic!("not type") };
        let runs: Vec<_> = t.runs.iter().map(|r| (r.text.as_str(), r.style.font_style.as_str(), r.style.size, r.style.underline)).collect();
        assert_eq!(
            runs,
            [
                ("Old ", "Bold", 11.0, false),
                ("words\n", "Regular", 11.0, false),
                ("Title\n", "Bold", 16.0, false),
                ("right\n", "Italic", 24.0, false),
                ("ab\n", "Regular", 11.0, false),
                ("Sub\n", "Italic", 11.0, false),
                ("plain\nthe end", "Regular", 11.0, false),
            ],
            "flags {flags:#x}"
        );
        let paras: Vec<_> = t.paragraph_styles().iter().map(|p| (p.justify, p.left_indent, p.space_after)).collect();
        assert_eq!(
            paras,
            [
                (Justify::Left, 0.0, 8.0),
                (Justify::Center, 0.0, 0.0),
                (Justify::Right, 36.0, 8.0),
                (Justify::Center, 0.0, 8.0),
                (Justify::Right, 0.0, 8.0),
                (Justify::Left, 0.0, 8.0),
                (Justify::Left, 0.0, 8.0),
            ],
            "flags {flags:#x}"
        );
        let revisions = "the Word document's tracked changes were accepted: deleted text was left out and inserted text kept";
        assert_eq!(r["warnings"], json!([revisions]));
    }
}

#[test]
fn doc_piece_properties_that_depend_on_the_text_are_applied_to_it() {
    use vectorcraft_doc::Justify;
    // Normal: 11 pt; style 1: bold; style 2: centered, 20 pt; character styles 11: italic, 12: bold.
    let mut styles = vec![
        Some((1, 0x0FFF, vec![], prls(&[(0x4A43, &[22, 0])]))),
        Some((1, 0x0FFF, vec![], prls(&[(0x0835, &[1])]))),
        Some((1, 0x0FFF, prls(&[(0x2403, &[1])]), prls(&[(0x4A43, &[40, 0])]))),
    ];
    styles.resize_with(11, || None);
    styles.push(Some((2, 0x0FFF, vec![], prls(&[(0x0836, &[1])]))));
    styles.push(Some((2, 0x0FFF, vec![], prls(&[(0x0835, &[1])]))));
    let doc = Word97 {
        pieces: vec![
            ("one\r", true),    // 0 to 3
            ("two\r", true),    // 4 to 7
            ("word ", true),    // 8 to 12
            ("own ", true),     // 13 to 16
            ("styled\r", true), // 17 to 23
        ],
        prms: vec![prm1(0), prm1(0), prm1(1), prm1(2), prm1(2)],
        prcs: vec![
            // sprmPIstdPermute: styles 1 and 2 become 2 and 0.
            prls(&[(0xC601, &[9, 0, 1, 0, 2, 0, 2, 0, 0, 0])]),
            // sprmCIstdPermute: style 11 becomes 12.
            prls(&[(0xCA31, &[7, 0, 11, 0, 11, 0, 12, 0])]),
            // sprmCMajority: bold, 14 pt and a double underline.
            prls(&[(0xCA47, &[&[10][..], &prls(&[(0x0835, &[1]), (0x4A43, &[28, 0]), (0x2A3E, &[3])])].concat())]),
        ],
        chpx: vec![
            (8, 13, prls(&[(0x4A30, &[11, 0]), (0x4A43, &[28, 0])])),
            // Bold, 14 pt and a single underline.
            (13, 17, prls(&[(0x0835, &[1]), (0x4A43, &[28, 0]), (0x2A3E, &[1])])),
            (17, 23, prls(&[(0x4A30, &[11, 0]), (0x4A43, &[28, 0])])),
        ],
        papx: vec![(3, 1, vec![]), (7, 0, vec![]), (23, 0, vec![])],
        styles,
        fonts: vec!["Arial"],
        ..Word97::default()
    };
    let mut s = session();
    let r = s.execute("file.place", &json!({"name": "a.doc", "dataBase64": vectorcraft_format::base64_encode(&doc.build())})).unwrap();
    let n = s.doc().unwrap().doc.node(NodeId(r["ids"][0].as_u64().unwrap())).unwrap().clone();
    let NodeKind::Text(t) = &n.kind else { panic!("not type") };
    let runs: Vec<_> = t.runs.iter().map(|r| (r.text.as_str(), r.style.font_style.as_str(), r.style.size, r.style.underline)).collect();
    assert_eq!(
        runs,
        [
            ("one\n", "Regular", 20.0, false),
            ("two\n", "Regular", 11.0, false),
            ("word ", "Bold", 14.0, false),
            ("own ", "Regular", 11.0, true),
            ("styled", "Italic", 14.0, false),
        ]
    );
    let paras: Vec<_> = t.paragraph_styles().iter().map(|p| p.justify).collect();
    assert_eq!(paras, [Justify::Center, Justify::Left, Justify::Left]);
}

#[test]
fn doc_indents_set_later_hold_over_the_styles_physical_or_logical_ones() {
    let twips = |v: i16| v.to_le_bytes();
    // Normal sets a logical start indent of 36 pt. The first paragraph sets only a physical left
    // indent of 18 pt; the second sets a logical start indent of 9 pt over a style with a physical
    // left indent; the third sets a physical right indent of 27 pt and then right-to-left.
    let styles = vec![Some((1, 0x0FFF, prls(&[(0x845E, &twips(720))]), vec![])), Some((1, 0, prls(&[(0x840F, &twips(540))]), vec![]))];
    let doc = Word97 {
        pieces: vec![("one\rtwo\rthree\r", true)],
        papx: vec![
            (3, 0, prls(&[(0x840F, &twips(360))])),
            (7, 1, prls(&[(0x845E, &twips(180))])),
            (13, 0, prls(&[(0x840E, &twips(540)), (0x2441, &[1])])),
        ],
        styles,
        fonts: vec!["Arial"],
        ..Word97::default()
    };
    let mut s = session();
    let file = json!({"name": "indents.doc", "dataBase64": vectorcraft_format::base64_encode(&doc.build())});
    let r = s.execute("file.place", &file).unwrap();
    let n = s.doc().unwrap().doc.node(NodeId(r["ids"][0].as_u64().unwrap())).unwrap().clone();
    let NodeKind::Text(t) = &n.kind else { panic!("not type") };
    let summary: Vec<_> = t.paragraph_styles().iter().map(|p| (p.left_indent, p.right_indent)).collect();
    assert_eq!(summary, [(18.0, 0.0), (9.0, 0.0), (0.0, 27.0)]);
}

#[test]
fn doc_pieces_add_to_the_indents_of_their_paragraphs() {
    let nest80 = |twips: i16| prls(&[(0x4610, &twips.to_le_bytes())]);
    let nest = |twips: i16| prls(&[(0x465F, &twips.to_le_bytes())]);
    let rtl = prls(&[(0x2441, &[1])]);
    let doc = Word97 {
        pieces: ["one\r", "two\r", "three\r", "four\r", "five\r", "six\r"].map(|text| (text, true)).to_vec(),
        prms: (0..6).map(prm1).collect(),
        prcs: vec![
            nest80(200),
            // The logical one holds instead of the physical one.
            [nest80(200), nest(360)].concat(),
            nest(-900),
            [rtl.clone(), nest(360)].concat(),
            [rtl, nest80(200)].concat(),
            [nest(100), nest(100)].concat(),
        ],
        // A logical start indent of 36 pt.
        styles: vec![Some((1, 0x0FFF, prls(&[(0x845E, &720i16.to_le_bytes())]), vec![]))],
        ..Word97::default()
    };
    let (t, _) = doc_pictures::place(&mut session(), &doc);
    let indents: Vec<_> = t.paragraph_styles().iter().map(|p| (p.left_indent, p.right_indent)).collect();
    assert_eq!(indents, [(46.0, 0.0), (54.0, 0.0), (0.0, 0.0), (0.0, 54.0), (10.0, 36.0), (46.0, 0.0)]);
}

/// The properties of a list are applied in order: an indent set after an addition replaces it, also one that
/// the style made, and each `sprmPNest80` stops at 0. Additions to a side stay when the other one is set.
#[test]
fn doc_indents_and_additions_to_them_hold_in_their_order() {
    let of = |props: &[(u16, i16)]| props.iter().flat_map(|(sprm, twips)| prls(&[(*sprm, &twips.to_le_bytes())])).collect::<Vec<u8>>();
    let (nest80, nest, left, right, start) = (0x4610, 0x465F, 0x840F, 0x840E, 0x845E);
    let paras = [
        of(&[(nest80, 200), (left, 400)]),
        of(&[(nest80, 200), (start, 400)]),
        of(&[(nest, 200), (start, 400)]),
        of(&[(start, 400), (nest80, 200)]),
        of(&[(nest80, -900), (nest80, 200)]),
        of(&[(nest80, 200), (right, 400)]),
        vec![],
    ];
    let texts = ["a\r", "b\r", "c\r", "d\r", "e\r", "f\r", "g\r"];
    // The style sets a start indent of 36 pt and adds 5 pt to it.
    let style = [prls(&[(0x845E, &720i16.to_le_bytes())]), prls(&[(0x4610, &100i16.to_le_bytes())])].concat();
    let doc = Word97 {
        pieces: texts.map(|text| (text, true)).to_vec(),
        papx: (0..).step_by(2).zip(&paras).map(|(at, grpprl)| (at + 1, 0, grpprl.clone())).collect(),
        styles: vec![Some((1, 0x0FFF, style, vec![]))],
        fonts: vec!["Arial"],
        ..Word97::default()
    };
    let (t, _) = doc_pictures::place(&mut session(), &doc);
    let indents: Vec<_> = t.paragraph_styles().iter().map(|p| (p.left_indent, p.right_indent)).collect();
    assert_eq!(indents, [(20.0, 0.0), (20.0, 0.0), (20.0, 0.0), (30.0, 0.0), (10.0, 0.0), (51.0, 20.0), (41.0, 0.0)]);
}

/// `sprmPNest` holds instead of `sprmPNest80` in a right-to-left paragraph too, also when the right indent,
/// its start one, is set after both.
#[test]
fn doc_additions_to_a_right_to_left_start_indent_that_is_set_later_add_nothing_on_the_left() {
    let of = |props: &[(u16, i16)]| props.iter().flat_map(|(sprm, twips)| prls(&[(*sprm, &twips.to_le_bytes())])).collect::<Vec<u8>>();
    let (nest80, nest, right) = (0x4610, 0x465F, 0x840E);
    let rtl = prls(&[(0x2441, &[1])]);
    let paras = [of(&[(nest80, 200), (nest, 100), (right, 400)]), of(&[(nest80, 200), (right, 400)]), of(&[(nest80, 200), (nest, 100)])];
    let doc = Word97 {
        pieces: ["a\r", "b\r", "c\r"].map(|text| (text, true)).to_vec(),
        papx: (0..).step_by(2).zip(&paras).map(|(at, grpprl)| (at + 1, 0, [rtl.clone(), grpprl.clone()].concat())).collect(),
        fonts: vec!["Arial"],
        ..Word97::default()
    };
    let (t, _) = doc_pictures::place(&mut session(), &doc);
    let indents: Vec<_> = t.paragraph_styles().iter().map(|p| (p.left_indent, p.right_indent)).collect();
    assert_eq!(indents, [(0.0, 20.0), (10.0, 20.0), (0.0, 5.0)]);
}

#[test]
fn doc_pieces_of_word_97_give_their_text_sizes_and_positions() {
    let bold = prls(&[(0x0835, &[1])]);
    let doc = Word97 {
        pieces: ["a ", "b ", "c ", "d ", "e ", "f ", "g\r"].map(|text| (text, true)).to_vec(),
        prms: (0..7).map(prm1).collect(),
        prcs: vec![
            // sprmCSizePos: 20 pt, raised 3 pt; then neither.
            prls(&[(0xEA3F, &[40, 0, 6])]),
            prls(&[(0xEA3F, &[0, 0, 0x80])]),
            // sprmCHpsPosAdj: lowered 3 pt.
            prls(&[(0x2A46, &[0xFA])]),
            // sprmCHpsInc1: 2 pt larger, and 50 pt smaller.
            prls(&[(0xCA4A, &[2, 4, 0])]),
            prls(&[(0xCA4A, &[2, 0x9C, 0xFF])]),
            // sprmCHpsNew50: 15 pt.
            prls(&[(0xCA49, &[2, 30, 0])]),
            // sprmCMajority50: bold.
            prls(&[(0xCA4C, &[&[bold.len() as u8][..], &bold].concat())]),
        ],
        chpx: vec![(12, 14, bold)],
        styles: vec![Some((1, 0x0FFF, vec![], prls(&[(0x4A43, &[24, 0])])))],
        fonts: vec!["Arial"],
        ..Word97::default()
    };
    let (t, _) = doc_pictures::place(&mut session(), &doc);
    let runs: Vec<_> = t.runs.iter().map(|r| (r.text.as_str(), r.style.size, r.style.baseline_shift, r.style.font_style.as_str())).collect();
    assert_eq!(
        runs,
        [
            ("a ", 20.0, 3.0, "Regular"),
            ("b ", 12.0, 0.0, "Regular"),
            ("c ", 12.0, -3.0, "Regular"),
            ("d ", 14.0, 0.0, "Regular"),
            ("e ", 4.0, 0.0, "Regular"),
            ("f ", 15.0, 0.0, "Regular"),
            ("g", 12.0, 0.0, "Regular"),
        ]
    );
}

/// Adds the properties `grpprl` to the `Data` stream `data`, and gives the paragraph properties that stand
/// for them.
fn in_data(data: &mut Vec<u8>, grpprl: &[u8]) -> Vec<u8> {
    let at = data.len() as u32;
    data.extend((grpprl.len() as u16).to_le_bytes());
    data.extend(grpprl);
    prls(&[(0x6646, &at.to_le_bytes())])
}

#[test]
fn doc_paragraph_properties_in_the_data_stream_are_read() {
    use vectorcraft_doc::Justify;
    let styles = vec![Some((1, 0x0FFF, vec![], vec![])), Some((1, 0x0FFF, prls(&[(0xA414, &[160, 0])]), prls(&[(0x0835, &[1])])))];
    let warning = "the Word document's paragraphs whose formatting can't be read were placed in its default paragraph style";
    // A small stream, and one that takes sectors of its own.
    for before in [0, 5_000] {
        let mut data = vec![0xFF; before];
        // Centered, which the style replaces, then an indent of 18 pt over it.
        let own = in_data(&mut data, &prls(&[(0x2403, &[1]), (0x4600, &[1, 0]), (0x845E, &360i16.to_le_bytes())]));
        let chained = in_data(&mut data, &own);
        // A list whose last property has no operand, one that names itself, one whose size is too large and one
        // outside the stream.
        let cut = in_data(&mut data, &prls(&[(0x2403, &[1]), (0x845E, &[])]));
        let itself = prls(&[(0x6646, &(data.len() as u32).to_le_bytes())]);
        let looped = in_data(&mut data, &itself);
        assert_eq!(looped, itself);
        // A page's property whose operand is cut short.
        let half = prls(&[(0x6646, &[0, 0])]);
        let large = prls(&[(0x6646, &(data.len() as u32).to_le_bytes())]);
        data.extend([0xFF; 4]);
        let outside = prls(&[(0x6646, &u32::MAX.to_le_bytes())]);
        let doc = Word97 {
            pieces: vec![("one\rtwo\rthree\rfour\rfive\rsix\rseven\r", true)],
            papx: vec![(3, 0, own), (7, 0, chained), (13, 1, looped), (18, 0, large), (23, 0, outside), (27, 0, cut), (33, 0, half)],
            styles: styles.clone(),
            fonts: vec!["Arial"],
            data,
            ..Word97::default()
        };
        let read = |doc: &Word97| {
            let (t, warnings) = doc_pictures::place(&mut session(), doc);
            let runs: Vec<_> = t.runs.iter().map(|r| (r.text.clone(), r.style.font_style.clone())).collect();
            let paras: Vec<_> = t.paragraph_styles().iter().map(|p| (p.justify, p.left_indent, p.space_after)).collect();
            (runs, paras, warnings)
        };
        let (plain, styled) = ((Justify::Left, 0.0, 0.0), (Justify::Left, 18.0, 8.0));
        let (runs, paras, warnings) = read(&doc);
        let expected =
            [("one\ntwo\n", "Bold"), ("three\nfour\nfive\nsix\nseven", "Regular")].map(|(text, style)| (text.to_string(), style.to_string()));
        assert_eq!(runs, expected, "after {before} bytes");
        assert_eq!(paras, [styled, styled, plain, plain, plain, plain, plain], "after {before} bytes");
        assert_eq!(warnings, [warning]);
        // Without the stream no paragraph has its formatting.
        let (_, paras, warnings) = read(&Word97 { data: vec![], ..doc });
        assert_eq!((paras, warnings), (vec![plain; 7], vec![warning.to_string()]));
    }
}

#[test]
fn doc_paragraph_properties_in_the_data_stream_count_toward_the_limit() {
    // 1,100 paragraphs that share a list of 16,200 bytes: more than 16 MB.
    let mut data = vec![];
    let shared = in_data(&mut data, &prls(&[(0x2403, &[1])]).repeat(5_400));
    let doc = |n: u32| Word97 {
        pieces: vec![("x\r".repeat(n as usize).leak(), true)],
        papx: (0..n).map(|i| (2 * i + 1, 0, shared.clone())).collect(),
        data: data.clone(),
        ..Word97::default()
    };
    // One run of headings with the list, whose level the piece changes.
    let mut heading_data = vec![];
    let heading = prls(&[(0x4600, &[1, 0])]);
    let headings = in_data(&mut heading_data, &[heading, prls(&[(0x2403, &[1])]).repeat(5_400)].concat());
    let raised = |n: u32| Word97 {
        pieces: vec![("x\r".repeat(n as usize).leak(), true)],
        prms: vec![prm1(0)],
        prcs: vec![prls(&[(0x2602, &[1])])],
        papx: vec![(2 * n - 1, 0, headings.clone())],
        data: heading_data.clone(),
        ..Word97::default()
    };
    for doc in [&doc as &dyn Fn(u32) -> Word97, &raised] {
        assert_eq!(place_doc(&mut session(), &doc(2)).map(|r| r.0), Ok("x\nx".into()));
        let e = place_doc(&mut session(), &doc(1_100)).unwrap_err();
        assert!(e.contains("more than 16 MB of formatting properties"), "{e}");
    }
    let aligned = Word97 { prcs: vec![prls(&[(0x2403, &[2])])], ..raised(1_100) };
    assert_eq!(place_doc(&mut session(), &aligned).map(|r| r.0), Ok(format!("{}x", "x\n".repeat(1_099))));
}

#[test]
fn doc_tables_breaks_and_other_stories_place_as_paragraphs_and_tabs_with_warnings() {
    let in_table = prls(&[(0x2416, &[1])]);
    // A line break; a table row of two cells; a page break inside a paragraph and a section break
    // that ends one; a picture that names no picture data, a tab and a nonbreaking hyphen;
    // right-to-left justified text.
    let text = "Line one\u{B}line two\ra\u{7}b\u{7}\u{7}x\u{C}y\rsec\u{C}next\rpic\u{1}ture\tend\u{1E}ok\rrtl\r";
    let doc = Word97 {
        pieces: vec![(text, true)],
        // Marks: the first paragraph's at 17, the cells' at 19 and 21, the row's at 22, the page
        // break at 24 inside the paragraph that ends at 26, the section break at 30, and the
        // paragraph marks at 35, 51 and 55.
        papx: vec![
            (17, 0, vec![]),
            (19, 0, in_table.clone()),
            (21, 0, in_table),
            (22, 0, prls(&[(0x2416, &[1]), (0x2417, &[1])])),
            (26, 0, vec![]),
            (30, 0, vec![]),
            (35, 0, vec![]),
            (51, 0, vec![]),
            (55, 0, prls(&[(0x2441, &[1]), (0x2461, &[3])])),
        ],
        zero_table: true,
        stories: [5, 0, 2, 0, 0, 0],
        ..Word97::default()
    };
    let mut s = session();
    // Recognized by its WordDocument stream whatever its name says.
    let r = s.execute("file.place", &json!({"name": "notes.bin", "dataBase64": vectorcraft_format::base64_encode(&doc.build())})).unwrap();
    assert_eq!(r["format"].as_str(), Some("doc"));
    assert_eq!(placed(&s, &r).0, "Line one\nline two\na\tb\nxy\nsec\nnext\npicture\tend\u{2011}ok\nrtl");
    let n = s.doc().unwrap().doc.node(NodeId(r["ids"][0].as_u64().unwrap())).unwrap().clone();
    let NodeKind::Text(t) = &n.kind else { panic!("not type") };
    let last = t.paragraph_styles().last().cloned().unwrap();
    assert_eq!((last.justify, last.direction), (vectorcraft_doc::Justify::JustifyRight, Some(vectorcraft_doc::ParaDirection::RightToLeft)));
    assert_eq!(
        r["warnings"],
        json!([
            "the Word document's tables were placed as paragraphs with their cells separated by tabs",
            "the Word document's footnotes and comments were left out",
            "1 picture in the Word document was left out: missing from the document or damaged",
        ])
    );
}

#[test]
fn doc_text_boxes_place_after_the_main_text_in_the_order_of_their_anchors() {
    // The main text is characters 0 to 14, with the anchors of shapes 5 and 7 at 3 and 8. A footnote
    // is 15 to 20. The text boxes' text starts at 21: shape 7's in characters 0 to 11 of it, a
    // reusable structure's in 12, shape 5's in 13 to 23, and the last structure's, which is no text
    // box whatever its flag says, from 24.
    let doc = Word97 {
        pieces: vec![("One\u{8} and\u{8}\rtwo\r\r\u{2}note\rSec", true), ("ond box\r\r\r", false), ("First\rbox\r\rgone\r\r", true)],
        // The last piece's text is italic.
        prms: vec![0, 0, prm0(0x56, 1)],
        ccp_text: Some(15),
        stories: [6, 0, 0, 0, 29, 0],
        box_cps: vec![0, 12, 13, 24, 29],
        boxes: vec![(0, 7), (1, 0), (0, 5), (0, 0)],
        anchors: vec![(3, 5), (8, 7)],
        // "Second box" is bold, and "First" (its mark at 39) centered.
        chpx: vec![(21, 31, prls(&[(0x0835, &[1])]))],
        papx: vec![(33, 0, vec![]), (39, 0, prls(&[(0x2403, &[1])]))],
        ..Word97::default()
    };
    let mut s = session();
    let r = s.execute("file.place", &json!({"name": "a.doc", "dataBase64": vectorcraft_format::base64_encode(&doc.build())})).unwrap();
    let n = s.doc().unwrap().doc.node(NodeId(r["ids"][0].as_u64().unwrap())).unwrap().clone();
    let NodeKind::Text(t) = &n.kind else { panic!("not type") };
    let runs: Vec<_> = t.runs.iter().map(|r| (r.text.as_str(), r.style.font_style.as_str())).collect();
    assert_eq!(runs, [("One and\ntwo\n", "Regular"), ("First\nbox\n", "Italic"), ("Second box", "Bold")]);
    let justify: Vec<_> = t.paragraph_styles().iter().map(|p| p.justify).collect();
    let (left, center) = (vectorcraft_doc::Justify::Left, vectorcraft_doc::Justify::Center);
    assert_eq!(justify, [left, left, center, left, left]);
    // The two anchors are not named as pictures.
    assert_eq!(r["warnings"], json!(["the Word document's text boxes were placed after its text", "the Word document's footnotes were left out"]));
}

/// Tracked changes that delete some of a field's characters leave the text after the field in place.
#[test]
fn a_doc_field_with_deleted_characters_hides_no_text_after_it() {
    let results = "the Word document's fields were placed as the text of their results";
    let without = "the Word document's fields without a result that could be read were left out";
    let changes = "the Word document's tracked changes were accepted: deleted text was left out and inserted text kept";
    // The text, the characters deleted in it, and what is placed.
    for (text, deleted, expected, warnings) in [
        // The end of a field without a result.
        ("a\u{13} PAGE \u{15}b\r", 8..9, "ab", vec![without, changes]),
        // The separator, the separator with the result, and with the end too.
        ("a\u{13} X \u{14}7\u{15}b\r", 5..6, "a7b", vec![results, changes]),
        ("a\u{13} X \u{14}7\u{15}b\r", 5..7, "ab", vec![results, changes]),
        ("a\u{13} X \u{14}7\u{15}b\r", 5..8, "ab", vec![results, changes]),
        // The start alone, which hides nothing.
        ("a\u{13} X \u{14}7\u{15}b\r", 1..2, "a X 7b", vec![changes]),
        // The start of a field that has no end, in the instructions of another one.
        ("a\u{13} X \u{13} Y \u{14}7\u{15}b\r", 5..9, "a7b", vec![results, changes]),
        // The same with its separator.
        ("a\u{13} X \u{13} Y \u{14}7\u{15}b\r", 5..10, "a7b", vec![results, changes]),
        // One in the instructions of a field that is in the result of another one.
        ("a\u{13} X \u{14}y\u{13} Z \u{13} W \u{14}7\u{15}z\u{15}b\r", 11..15, "ay7zb", vec![results, changes]),
        // An unfinished field follows a balanced field with a deleted nested start in its instructions.
        ("a\u{13} X \u{13} Y \u{14}7\u{15} Z \u{14}8\u{15}b\u{13}c\r", 5..6, "a8bc", vec![results, changes]),
    ] {
        let doc = Word97 { pieces: vec![(text, true)], chpx: vec![(deleted.start, deleted.end, prls(&[(0x0800, &[1])]))], ..Word97::default() };
        assert_eq!(place_doc(&mut session(), &doc), Ok((expected.into(), json!(warnings))), "{text:?} {deleted:?}");
    }
}

/// The result of the 64th field in the results of others is placed, and that of the next one isn't.
#[test]
fn a_doc_field_nested_too_deep_is_left_out_up_to_its_end() {
    let results = "the Word document's fields were placed as the text of their results";
    let without = "the Word document's fields without a result that could be read were left out";
    for (fields, expected, warnings) in [(64, "axb", vec![results]), (65, "ab", vec![results, without])] {
        let text = format!("a{}x{}b\r", "\u{13}\u{14}".repeat(fields), "\u{15}".repeat(fields));
        let doc = Word97 { pieces: vec![(text.leak(), true)], ..Word97::default() };
        assert_eq!(place_doc(&mut session(), &doc), Ok((expected.into(), json!(warnings))), "{fields}");
    }
}

#[test]
fn a_doc_text_box_ends_its_own_fields_and_table_cells_and_a_blank_one_places_nothing() {
    // A blank main text; then text boxes with a field that never ends (its mark at 9), blank centered
    // paragraphs (marks at 12 and 13), 65 starts of fields that never end, a table cell whose row
    // never ends, and a picture, none of them anchored in the main text. The table's text box is
    // right before one with text, which a tab left over from the cell would separate from it.
    let text = format!("\ra\u{13} PAGE \r  \r\rb{}\rc\u{7}\rd\u{1}\r\r", "\u{13}".repeat(65));
    let doc = Word97 {
        pieces: vec![(text.leak(), true)],
        ccp_text: Some(1),
        stories: [0, 0, 0, 0, 87, 0],
        box_cps: vec![0, 9, 13, 80, 83, 86, 87],
        boxes: vec![(0, 1), (0, 2), (0, 3), (0, 4), (0, 5), (1, 0)],
        papx: vec![(9, 0, vec![]), (12, 0, prls(&[(0x2403, &[1])])), (13, 0, prls(&[(0x2403, &[1])]))],
        ..Word97::default()
    };
    let mut s = session();
    let r = s.execute("file.place", &json!({"name": "a.doc", "dataBase64": vectorcraft_format::base64_encode(&doc.build())})).unwrap();
    assert_eq!(placed(&s, &r).0, "a PAGE \nb\nc\nd");
    let n = s.doc().unwrap().doc.node(NodeId(r["ids"][0].as_u64().unwrap())).unwrap().clone();
    let NodeKind::Text(t) = &n.kind else { panic!("not type") };
    let justify: Vec<_> = t.paragraph_styles().iter().map(|p| p.justify).collect();
    assert_eq!(justify, [vectorcraft_doc::Justify::Left; 4], "the blank text box leaves no paragraph's alignment behind");
    assert_eq!(
        r["warnings"],
        json!([
            "the Word document's tables were placed as paragraphs with their cells separated by tabs",
            "the Word document's text boxes were placed after its text",
            "1 picture in the Word document was left out: missing from the document or damaged",
        ])
    );
}

#[test]
fn a_doc_text_box_anchored_in_text_that_is_left_out_is_left_out_with_it() {
    // Shapes 1 to 4 are anchored at 1 in shown text, at 3 in hidden text, at 5 in deleted text and
    // at 9 in a field's instructions. Shape 5 has no anchor.
    let doc = Word97 {
        pieces: vec![("a\u{8}b\u{8}c\u{8}\u{13} X\u{8}\u{14}d\u{15}\rp\rq\rr\rs\rt\r\r", true)],
        ccp_text: Some(14),
        stories: [0, 0, 0, 0, 11, 0],
        box_cps: vec![0, 2, 4, 6, 8, 10, 11],
        boxes: vec![(0, 1), (0, 2), (0, 3), (0, 4), (0, 5), (1, 0)],
        anchors: vec![(1, 1), (3, 2), (5, 3), (9, 4)],
        chpx: vec![(3, 4, prls(&[(0x083C, &[1])])), (5, 6, prls(&[(0x0800, &[1])]))],
        ..Word97::default()
    };
    let mut s = session();
    let r = s.execute("file.place", &json!({"name": "a.doc", "dataBase64": vectorcraft_format::base64_encode(&doc.build())})).unwrap();
    assert_eq!(placed(&s, &r).0, "abcd\np\nt");
    assert_eq!(
        r["warnings"],
        json!([
            "the Word document's fields were placed as the text of their results",
            "the Word document's tracked changes were accepted: deleted text was left out and inserted text kept",
            "the Word document's text boxes were placed after its text",
            "the Word document's text boxes anchored in hidden or deleted text or in a field's instructions were left out",
        ])
    );
}

#[test]
fn a_doc_text_box_takes_its_first_anchor_and_none_from_a_damaged_list_of_anchors() {
    let mut s = session();
    let mut place = |doc: &Word97| {
        let r = s.execute("file.place", &json!({"name": "a.doc", "dataBase64": vectorcraft_format::base64_encode(&doc.build())})).unwrap();
        (placed(&s, &r).0, r["warnings"].clone())
    };
    // The anchor at 1 is in shown text, the one at 3 in hidden text.
    let doc = |anchors: Vec<(u32, u32)>, anchors_tail: Vec<u8>| Word97 {
        pieces: vec![("a\u{8}b\u{8}\rp\rq\r\r", true)],
        ccp_text: Some(5),
        stories: [0, 0, 0, 0, 5, 0],
        box_cps: vec![0, 2, 4, 5],
        boxes: vec![(0, 1), (0, 2), (1, 0)],
        anchors,
        anchors_tail,
        chpx: vec![(3, 4, prls(&[(0x083C, &[1])]))],
        ..Word97::default()
    };
    let after = "the Word document's text boxes were placed after its text";
    // Shape 1 is listed at both anchors, shape 2 at none.
    assert_eq!(place(&doc(vec![(1, 1), (3, 1)], vec![])), ("ab\np\nq".into(), json!([after])));
    let hidden = "the Word document's text boxes anchored in hidden or deleted text or in a field's instructions were left out";
    assert_eq!(place(&doc(vec![(1, 2), (3, 1)], vec![])), ("ab\nq".into(), json!([after, hidden])));
    // With a byte too many, the same list gives no anchors: both text boxes place, in the order they
    // are listed, and the shown anchor counts as that of a shape that can't be read.
    let pictures = "the Word document's floating pictures and shapes that can't be read were left out";
    let unread = "the Word document's text boxes whose anchors can't be read were placed, hidden or deleted ones included";
    assert_eq!(place(&doc(vec![(1, 2), (3, 1)], vec![0])), ("ab\np\nq".into(), json!([pictures, after, unread])));
    // No list at all does the same.
    assert_eq!(place(&doc(vec![], vec![])), ("ab\np\nq".into(), json!([pictures, after, unread])));
    // An entry whose position holds no anchor (the "b" at 2, or past the main text) leaves its own
    // shape without one, and shape 1's hidden anchor at 3 still leaves its text box out.
    for anchors in [vec![(2, 2), (3, 1)], vec![(3, 1), (9, 2)]] {
        assert_eq!(place(&doc(anchors.clone(), vec![])), ("ab\nq".into(), json!([pictures, after, hidden, unread])), "{anchors:?}");
    }
    // Such an entry of a shape that is no text box changes nothing for the text boxes.
    assert_eq!(place(&doc(vec![(1, 2), (2, 3), (3, 1)], vec![])), ("ab\nq".into(), json!([after, hidden])));
    // A main text with no anchors: a list that names one for shape 1 is damaged, no list is not.
    let plain = |anchors, tail| Word97 { pieces: vec![("a-b-\rp\rq\r\r", true)], chpx: vec![], ..doc(anchors, tail) };
    assert_eq!(place(&plain(vec![(1, 1)], vec![])), ("a-b-\np\nq".into(), json!([after, unread])));
    assert_eq!(place(&plain(vec![], vec![])), ("a-b-\np\nq".into(), json!([after])));
    // A list of four bytes has no entries. A shorter one has a wrong size, so it is damaged.
    assert_eq!(place(&plain(vec![], vec![0; 4])), ("a-b-\np\nq".into(), json!([after])));
    assert_eq!(place(&doc(vec![], vec![0; 4])), ("ab\np\nq".into(), json!([pictures, after, unread])));
    for len in 1..4 {
        assert_eq!(place(&plain(vec![], vec![0; len])), ("a-b-\np\nq".into(), json!([after, unread])), "{len} bytes");
    }
    // A blank text box whose anchor can't be read places nothing, so no warning says it was placed.
    let blank = Word97 { pieces: vec![("a\u{8}b\u{8}\r \r \r\r", true)], ..doc(vec![], vec![]) };
    assert_eq!(place(&blank), ("ab".into(), json!([pictures])));
}

#[test]
fn a_doc_whose_text_boxes_are_damaged_places_its_main_text() {
    let mut s = session();
    let mut place = |doc: &Word97| {
        let r = s.execute("file.place", &json!({"name": "a.doc", "dataBase64": vectorcraft_format::base64_encode(&doc.build())})).unwrap();
        (placed(&s, &r).0, r["warnings"].clone())
    };
    let doc = || Word97 {
        pieces: vec![("Main\r", true), ("Box\r\r\r", false)],
        ccp_text: Some(5),
        stories: [0, 0, 0, 0, 6, 0],
        box_cps: vec![0, 5, 6],
        boxes: vec![(0, 9), (1, 0)],
        ..Word97::default()
    };
    assert_eq!(place(&doc()), ("Main\nBox".into(), json!(["the Word document's text boxes were placed after its text"])));
    let boxes = "text boxes";
    for (case, doc, left_out) in [
        ("character positions that don't rise", Word97 { box_cps: vec![0, 0, 6], ..doc() }, boxes),
        ("a list that starts late", Word97 { box_cps: vec![1, 5, 6], ..doc() }, boxes),
        ("a list that ends early", Word97 { box_cps: vec![0, 3, 4], ..doc() }, boxes),
        ("a list of no text box", Word97 { box_cps: vec![0, 6], boxes: vec![(0, 9)], ..doc() }, boxes),
        ("a text box past the end of the text boxes", Word97 { box_cps: vec![0, 7, 8], ..doc() }, boxes),
        ("no list of text boxes", Word97 { box_cps: vec![], ..doc() }, boxes),
        ("a list that is cut short", Word97 { boxes: vec![(0, 9)], ..doc() }, boxes),
        ("text boxes past the last piece", Word97 { stories: [0, 0, 0, 0, 60, 0], ..doc() }, boxes),
        ("lengths that overflow", Word97 { stories: [0, 0, 0, u32::MAX, 6, 0], ..doc() }, "endnotes and text boxes"),
        ("half of a surrogate pair", Word97 { pieces: vec![("Main\r", true), ("Bo\u{FFFF}\r\r\r", false)], ..doc() }, boxes),
        (
            "half of a surrogate pair in the second text box",
            Word97 {
                pieces: vec![("Main\r", true), ("Bo\rx\u{FFFF}\r", false)],
                box_cps: vec![0, 3, 5, 6],
                boxes: vec![(0, 9), (0, 8), (1, 0)],
                ..doc()
            },
            boxes,
        ),
        ("text boxes of headers alone", Word97 { stories: [0, 0, 0, 0, 0, 6], ..doc() }, "text boxes in headers and footers"),
    ] {
        assert_eq!(place(&doc), ("Main".into(), json!([format!("the Word document's {left_out} were left out")])), "{case}");
    }
}

#[test]
fn doc_text_boxes_count_toward_the_limits_of_the_main_text() {
    let mut s = session();
    let mut place = |doc: &Word97| {
        s.execute("file.place", &json!({"name": "a.doc", "dataBase64": vectorcraft_format::base64_encode(&doc.build())}))
            .map(|r| placed(&s, &r).0)
            .map_err(|e| e.to_string())
    };
    // The main text's 5 characters and a text box of `len`, whose piece lies outside the stream.
    let long = |len: u32| {
        let cps = [0, 5, 5 + len + 1].map(u32::to_le_bytes).concat();
        let pcd = |fc: u32| [&[0, 0][..], &fc.to_le_bytes(), &[0, 0]].concat();
        // The builder stores the first piece at 900, compressed.
        let plc = [cps, pcd((900 * 2) | 0x4000_0000), pcd(0x00FF_0000)].concat();
        Word97 {
            pieces: vec![("Main\r", true)],
            ccp_text: Some(5),
            stories: [0, 0, 0, 0, len + 1, 0],
            box_cps: vec![0, len, len + 1],
            boxes: vec![(0, 9), (1, 0)],
            clx: Some([&[0x02][..], &(plc.len() as u32).to_le_bytes(), &plc].concat()),
            ..Word97::default()
        }
    };
    let most = 4 << 20;
    let e = place(&long(most - 4)).unwrap_err();
    assert!(e.contains("too much text to place as type (at most 4 MB)"), "{e}");
    assert_eq!(place(&long(most - 5)), Ok("Main".into()), "one character less is within the limit, and this text box can't be read");
    // 60,000 paragraphs in the main text and 40,000 or 40,001 in a text box, all but the last of
    // each hidden.
    let hidden = prls(&[(0x083C, &[1])]);
    let paragraphs = |in_box: u32| {
        let text = format!("{}x\r{}y\r\r", "\r".repeat(59_999), "\r".repeat(in_box as usize - 1));
        Word97 {
            pieces: vec![(text.leak(), true)],
            ccp_text: Some(60_001),
            stories: [0, 0, 0, 0, in_box + 2, 0],
            box_cps: vec![0, in_box + 1, in_box + 2],
            boxes: vec![(0, 9), (1, 0)],
            chpx: vec![(0, 59_999, hidden.clone()), (60_001, 60_000 + in_box, hidden.clone())],
            ..Word97::default()
        }
    };
    let e = place(&paragraphs(40_001)).unwrap_err();
    assert!(e.contains("at most 100000 paragraphs"), "{e}");
    assert_eq!(place(&paragraphs(40_000)), Ok("x\ny".into()));
}

/// Places `doc`: its text and its warnings.
fn place_doc(s: &mut Session, doc: &Word97) -> std::result::Result<(String, Value), String> {
    let r = s.execute("file.place", &json!({"name": "a.doc", "dataBase64": vectorcraft_format::base64_encode(&doc.build())}));
    r.map(|r| (placed(s, &r).0, r["warnings"].clone())).map_err(|e| e.to_string())
}

#[test]
fn doc_notes_place_after_the_text_boxes_with_their_numbers_at_their_references() {
    // The main text is characters 0 to 18: automatic footnotes at 3 and 16, one marked "*" at 9, an
    // automatic endnote at 8 and a text box's anchor at 17. The footnotes are 19 to 46, a comment
    // 47 and 48, the endnote 49 to 55 and the text box from 56.
    let text = "One\u{2} two\u{2}* three\u{2}\u{8}\r\u{2} first\r* star\r\u{2} last\rmore\r\rc\r\u{2} end\r\rBox\r\r";
    let raised = prls(&[(0x2A48, &[1])]);
    let doc = Word97 {
        pieces: vec![(text, true)],
        ccp_text: Some(19),
        stories: [28, 0, 2, 7, 5, 0],
        note_refs: [vec![(3, 1), (9, 0), (16, 1)], vec![(8, 1)]],
        note_cps: [vec![0, 8, 15, 27, 28], vec![0, 6, 7]],
        box_cps: vec![0, 4, 5],
        boxes: vec![(0, 1), (1, 0)],
        anchors: vec![(17, 1)],
        // The first footnote's reference and number are raised and the endnote's number is bold; the
        // footnote marked "*" (its mark at 33) is centered.
        chpx: vec![(3, 4, raised.clone()), (19, 20, raised), (49, 50, prls(&[(0x0835, &[1])]))],
        papx: vec![(26, 0, vec![]), (33, 0, prls(&[(0x2403, &[1])]))],
        ..Word97::default()
    };
    let mut s = session();
    let r = s.execute("file.place", &json!({"name": "a.doc", "dataBase64": vectorcraft_format::base64_encode(&doc.build())})).unwrap();
    let n = s.doc().unwrap().doc.node(NodeId(r["ids"][0].as_u64().unwrap())).unwrap().clone();
    let NodeKind::Text(t) = &n.kind else { panic!("not type") };
    let raised = |r: &vectorcraft_doc::TextRun| matches!(r.style.position, vectorcraft_doc::CharPosition::Superscript(_));
    let runs: Vec<_> = t.runs.iter().map(|r| (r.text.as_str(), raised(r), r.style.font_style.as_str())).collect();
    assert_eq!(
        runs,
        [
            ("One", false, "Regular"),
            ("1", true, "Regular"),
            (" twoi* three2\nBox\n", false, "Regular"),
            ("1", true, "Regular"),
            (" first\n* star\n2 last\nmore\n", false, "Regular"),
            ("i", false, "Bold"),
            (" end", false, "Regular"),
        ]
    );
    let justify: Vec<_> = t.paragraph_styles().iter().map(|p| p.justify).collect();
    let (left, center) = (vectorcraft_doc::Justify::Left, vectorcraft_doc::Justify::Center);
    assert_eq!(justify, [left, left, left, center, left, left, left]);
    assert_eq!(
        r["warnings"],
        json!([
            "the Word document's text boxes were placed after its text",
            "the Word document's footnotes were placed after its text, numbered from 1",
            "the Word document's endnotes were placed after its text, numbered from i",
            "the Word document's comments were left out",
        ])
    );
}

#[test]
fn a_doc_text_box_whose_anchor_cant_be_read_is_warned_about_before_the_notes() {
    let mut s = session();
    // The main text refers to a footnote at 1 and an endnote at 2 and has an anchor at 3, but no list
    // of anchors. The footnote is 5 to 9, the endnote 10 to 14 and the text box from 15.
    let doc = |text| Word97 {
        pieces: vec![(text, true)],
        ccp_text: Some(5),
        stories: [5, 0, 0, 5, 5, 0],
        note_refs: [vec![(1, 1)], vec![(2, 1)]],
        note_cps: [vec![0, 4, 5], vec![0, 4, 5]],
        box_cps: vec![0, 4, 5],
        boxes: vec![(0, 1), (1, 0)],
        ..Word97::default()
    };
    let pictures = "the Word document's floating pictures and shapes that can't be read were left out";
    let footnotes = "the Word document's footnotes were placed after its text, numbered from 1";
    let endnotes = "the Word document's endnotes were placed after its text, numbered from i";
    let warnings = json!([
        pictures,
        "the Word document's text boxes were placed after its text",
        "the Word document's text boxes whose anchors can't be read were placed, hidden or deleted ones included",
        footnotes,
        endnotes,
    ]);
    let boxed = doc("a\u{2}\u{2}\u{8}\r\u{2} n\r\r\u{2} e\r\rBox\r\r");
    assert_eq!(place_doc(&mut s, &boxed), Ok(("a1i\nBox\n1 n\ni e".into(), warnings)));
    // A blank text box places nothing, and the notes after it give no warning about its anchor.
    let blank = doc("a\u{2}\u{2}\u{8}\r\u{2} n\r\r\u{2} e\r\r   \r\r");
    assert_eq!(place_doc(&mut s, &blank), Ok(("a1i\n1 n\ni e".into(), json!([pictures, footnotes, endnotes]))));
}

#[test]
fn a_doc_note_referred_to_in_text_that_is_left_out_is_left_out_and_not_counted() {
    let mut s = session();
    for (kind, story, name, first, numbered) in [(0, 0, "footnotes", "1", "a1bcd2\n1p\n2t"), (1, 3, "endnotes", "i", "aibcdii\nip\niit")] {
        // Notes are referred to at 1 in shown text, at 3 in hidden text, at 5 in deleted text, at 9
        // in a field's instructions and at 12 in its result.
        let mut doc = Word97 {
            pieces: vec![("a\u{2}b\u{2}c\u{2}\u{13} X\u{2}\u{14}d\u{2}\u{15}\r\u{2}p\r\u{2}q\r\u{2}r\r\u{2}s\r\u{2}t\r\r", true)],
            ccp_text: Some(15),
            chpx: vec![(3, 4, prls(&[(0x083C, &[1])])), (5, 6, prls(&[(0x0800, &[1])]))],
            ..Word97::default()
        };
        doc.stories[story] = 16;
        doc.note_refs[kind] = vec![(1, 1), (3, 1), (5, 1), (9, 1), (12, 1)];
        doc.note_cps[kind] = vec![0, 3, 6, 9, 12, 15, 16];
        let warnings = json!([
            "the Word document's fields were placed as the text of their results",
            "the Word document's tracked changes were accepted: deleted text was left out and inserted text kept",
            format!("the Word document's {name} were placed after its text, numbered from {first}"),
            format!("the Word document's {name} referred to in hidden or deleted text or in a field's instructions were left out"),
        ]);
        assert_eq!(place_doc(&mut s, &doc), Ok((numbered.into(), warnings)), "{name}");
    }
}

#[test]
fn a_doc_note_whose_own_text_is_hidden_keeps_the_number_of_its_reference() {
    // Two footnotes; the text of the first one, its number included, is hidden at 5 to 7.
    let doc = Word97 {
        pieces: vec![("a\u{2}b\u{2}\r\u{2}x\r\u{2}y\r\r", true)],
        ccp_text: Some(5),
        stories: [7, 0, 0, 0, 0, 0],
        note_refs: [vec![(1, 1), (3, 1)], vec![]],
        note_cps: [vec![0, 3, 6, 7], vec![]],
        chpx: vec![(5, 8, prls(&[(0x083C, &[1])]))],
        ..Word97::default()
    };
    let warnings = json!(["the Word document's footnotes were placed after its text, numbered from 1"]);
    assert_eq!(place_doc(&mut session(), &doc), Ok(("a1b2\n2y".into(), warnings)));
}

#[test]
fn a_doc_note_ends_its_own_fields_and_table_cells_and_a_blank_one_places_nothing() {
    // Three footnotes marked "*": a blank one, one with a field that never ends, and one with a
    // table cell whose row never ends and a number's place, which a note marked with text has no
    // number for.
    let doc = Word97 {
        pieces: vec![("x*y*z*\r  \ra\u{13} PAGE \rb\u{2}\u{7}c\r\r", true)],
        ccp_text: Some(7),
        stories: [18, 0, 0, 0, 0, 0],
        note_refs: [vec![(1, 0), (3, 0), (5, 0)], vec![]],
        note_cps: [vec![0, 3, 12, 17, 18], vec![]],
        ..Word97::default()
    };
    let warnings = json!([
        "the Word document's tables were placed as paragraphs with their cells separated by tabs",
        "the Word document's footnotes were placed after its text",
    ]);
    assert_eq!(place_doc(&mut session(), &doc), Ok(("x*y*z*\na PAGE \nb\tc".into(), warnings)));
}

#[test]
fn a_doc_note_marked_with_a_symbol_or_a_field_places_with_its_mark() {
    // The first footnote's mark is a symbol, at 1 and at 16 in the note; the second's reference is
    // the start of the field at 3, whose result is "*".
    let symbol = symbol_prls(1, 0xF02A);
    let doc = Word97 {
        fonts: vec!["Times New Roman", "Wingdings"],
        pieces: vec![("a(b\u{13} SYMBOL \u{14}*\u{15}\r( p\r* q\r\r", true)],
        ccp_text: Some(16),
        stories: [9, 0, 0, 0, 0, 0],
        note_refs: [vec![(1, 0), (3, 0)], vec![]],
        note_cps: [vec![0, 4, 8, 9], vec![]],
        chpx: vec![(1, 2, symbol.clone()), (16, 17, symbol)],
        ..Word97::default()
    };
    let warnings =
        json!(["the Word document's fields were placed as the text of their results", "the Word document's footnotes were placed after its text"]);
    assert_eq!(place_doc(&mut session(), &doc), Ok(("a\u{F02A}b*\n\u{F02A} p\n* q".into(), warnings)));
}

/// The character properties of a symbol: character `code` of font `font` of the font table
/// (`sprmCSymbol`), marked as a special character (`sprmCFSpec`).
fn symbol_prls(font: u16, code: u16) -> Vec<u8> {
    let operand = [font.to_le_bytes(), code.to_le_bytes()].concat();
    prls(&[(0x6A09, &operand), (0x0855, &[1])])
}

#[test]
fn doc_symbols_place_as_their_characters_in_the_fonts_they_name() {
    // Two symbols of a symbol font, by the codes 0xF0A7 and 0x85, one in bold by the code 0xA7, a
    // symbol of another font at 5, and a parenthesis at 6. The "a" is in all caps, and so is the
    // symbol at 5, which is in small caps too: U+03B1, whose capital is another character.
    let doc = Word97 {
        pieces: vec![("a(((b((\r", true)],
        chpx: vec![
            (0, 1, prls(&[(0x083B, &[1])])),
            (1, 2, symbol_prls(1, 0xF0A7)),
            (2, 3, symbol_prls(1, 0x85)),
            (3, 4, [symbol_prls(1, 0xA7), prls(&[(0x0835, &[1])])].concat()),
            (5, 6, [symbol_prls(2, 0x03B1), prls(&[(0x083B, &[1]), (0x083A, &[1])])].concat()),
        ],
        fonts: vec!["Times New Roman", "Wingdings", "Arial"],
        symbol_fonts: vec![1],
        ..Word97::default()
    };
    let mut s = session();
    let r = s.execute("file.place", &json!({"name": "a.doc", "dataBase64": vectorcraft_format::base64_encode(&doc.build())})).unwrap();
    let n = s.doc().unwrap().doc.node(NodeId(r["ids"][0].as_u64().unwrap())).unwrap().clone();
    let NodeKind::Text(t) = &n.kind else { panic!("not type") };
    let runs: Vec<_> = t.runs.iter().map(|r| (r.text.as_str(), r.style.font_family.as_str(), r.style.font_style.as_str())).collect();
    assert_eq!(
        runs,
        [
            ("a", "Times New Roman", "Regular"),
            ("\u{F0A7}\u{F085}", "Wingdings", "Regular"),
            ("\u{F0A7}", "Wingdings", "Bold"),
            ("b", "Times New Roman", "Regular"),
            ("α", "Arial", "Regular"),
            ("(", "Times New Roman", "Regular"),
        ]
    );
    let caps: Vec<_> = t.runs.iter().filter(|r| r.style.all_caps || r.style.small_caps.is_some()).map(|r| r.text.as_str()).collect();
    assert_eq!(caps, ["a"]);
    assert_eq!(r["warnings"], json!([]));
}

#[test]
fn doc_symbols_are_read_wherever_character_properties_are() {
    let mut s = session();
    let symbol = || symbol_prls(1, 0xF0A7);
    let doc = || Word97 { pieces: vec![("(", true), ("\r", true)], fonts: vec!["Times New Roman", "Wingdings"], ..Word97::default() };
    // Character style 10 is a symbol, style 11 says nothing, style 12 is a symbol by the reverse of
    // the paragraph's flag, and style 13 only marks text as special.
    let mut styles = vec![Some((1, 0x0FFF, vec![], vec![]))];
    styles.resize_with(10, || None);
    let reversed = [symbol(), prls(&[(0x0855, &[0x81])])].concat();
    styles.extend([symbol(), vec![], reversed, prls(&[(0x0855, &[1])])].map(|chpx| Some((2, 0x0FFF, vec![], chpx))));
    // A piece's sprmCMajority, which gives bold text its paragraph's weight.
    let majority = prls(&[(0xCA47, &[3, 0x35, 0x08, 1])]);
    let (styled, plain) = (prls(&[(0x4A30, &[10, 0])]), prls(&[(0x2A33, &[0])]));
    let made_plain = [styled.clone(), plain.clone()].concat();
    // Text of character style `own` in a piece whose sprmCFSpec takes or reverses what that style
    // says, before a property that replaces the style.
    let flagged = |own: u8, flag: u8, replaced: &[u8]| Word97 {
        chpx: vec![(0, 1, prls(&[(0x4A30, &[own, 0])]))],
        styles: styles.clone(),
        prms: vec![prm1(0)],
        prcs: vec![[prls(&[(0x0855, &[flag])]), replaced.to_vec()].concat()],
        ..doc()
    };
    let (other, special) = (prls(&[(0x4A30, &[11, 0])]), prls(&[(0x4A30, &[13, 0])]));
    let unmarked = json!(["the Word document's text that names a symbol but isn't marked as one was placed as it is"]);
    for (case, replaced) in [("made plain", &plain), ("given another style", &other), ("given a style of special text", &special)] {
        for own in [10, 12] {
            let placed = place_doc(&mut s, &flagged(own, 0x80, replaced));
            assert_eq!(placed, Ok(("\u{F0A7}".into(), json!([]))), "the flag of style {own}, {case}");
            let placed = place_doc(&mut s, &flagged(own, 0x81, replaced));
            assert_eq!(placed, Ok(("(".into(), unmarked.clone())), "the reverse of the flag of style {own}, {case}");
        }
    }
    for (case, doc) in [
        ("a run with a character style, made plain", Word97 { chpx: vec![(0, 1, made_plain.clone())], styles: styles.clone(), ..doc() }),
        (
            "a run with a character style in a piece made plain",
            Word97 { chpx: vec![(0, 1, styled)], styles: styles.clone(), prms: vec![prm1(0)], prcs: vec![plain], ..doc() },
        ),
        ("a piece given a character style, made plain", Word97 { styles: styles.clone(), prms: vec![prm1(0)], prcs: vec![made_plain], ..doc() }),
        ("a run", Word97 { chpx: vec![(0, 1, symbol())], ..doc() }),
        ("a run made plain", Word97 { chpx: vec![(0, 1, [symbol(), prls(&[(0x2A33, &[0])])].concat())], ..doc() }),
        ("a run given a style", Word97 { chpx: vec![(0, 1, [symbol(), prls(&[(0x4A30, &[10, 0])])].concat())], ..doc() }),
        ("a character style", Word97 { chpx: vec![(0, 1, prls(&[(0x4A30, &[10, 0])]))], styles, ..doc() }),
        ("a paragraph style", Word97 { styles: vec![Some((1, 0x0FFF, vec![], symbol()))], ..doc() }),
        ("a piece", Word97 { prms: vec![prm1(0)], prcs: vec![symbol()], ..doc() }),
        ("a piece with sprmCMajority", Word97 { prms: vec![prm1(0)], prcs: vec![[symbol(), majority].concat()], ..doc() }),
    ] {
        assert_eq!(place_doc(&mut s, &doc), Ok(("\u{F0A7}".into(), json!([]))), "{case}");
    }
}

#[test]
fn doc_symbols_place_in_tables_text_boxes_and_headers() {
    let mut s = session();
    // Every character has the properties of a symbol, and only the U+0028s stand for one.
    let doc = |doc| Word97 { chpx_fn: Some(|_| symbol_prls(1, 0xF02A)), fonts: vec!["Times New Roman", "Wingdings"], ..doc };
    let table = doc(with_headers("(\u{7}(\r", &[["", "(\r", "", "", "", ""]]));
    let warnings = json!(["the Word document's tables were placed as paragraphs with their cells separated by tabs", HEADERS_PLACED]);
    assert_eq!(place_doc(&mut s, &table), Ok(("\u{F02A}\t\u{F02A}\n\u{F02A}".into(), warnings)));
    // The main text has the anchor of shape 5 at 1, and the text box is characters 3 and 4.
    let boxed = doc(Word97 {
        pieces: vec![("(\u{8}\r(\r\r", true)],
        ccp_text: Some(3),
        stories: [0, 0, 0, 0, 3, 0],
        box_cps: vec![0, 2, 3],
        boxes: vec![(0, 5), (1, 0)],
        anchors: vec![(1, 5)],
        ..Word97::default()
    });
    let warnings = json!(["the Word document's text boxes were placed after its text"]);
    assert_eq!(place_doc(&mut s, &boxed), Ok(("\u{F02A}\n\u{F02A}".into(), warnings)));
}

#[test]
fn doc_symbols_that_cant_be_read_are_left_out_with_a_warning() {
    let mut s = session();
    let doc = |text, properties| Word97 {
        pieces: vec![(text, true)],
        chpx: vec![(1, 2, properties)],
        fonts: vec!["Times New Roman", "Wingdings", ""],
        symbol_fonts: vec![1],
        ..Word97::default()
    };
    let warnings = json!(["the Word document's symbols whose font or character can't be read were left out"]);
    for (case, properties) in [
        ("a font past the table", symbol_prls(3, 0xF0A7)),
        ("the last number of a font", symbol_prls(u16::MAX, 0xF0A7)),
        ("a font without a name", symbol_prls(2, 0xF0A7)),
        ("a control character", symbol_prls(1, 0x0A)),
        ("a control character past 0x7F", symbol_prls(0, 0x85)),
        ("half of a surrogate pair", symbol_prls(1, 0xD800)),
        ("no font and character", prls(&[(0x0855, &[1])])),
    ] {
        assert_eq!(place_doc(&mut s, &doc("a(b\r", properties)), Ok(("ab".into(), warnings.clone())), "{case}");
    }
    // Other text with a symbol's font and character is placed as it is.
    let warnings = json!(["the Word document's text that names a symbol but isn't marked as one was placed as it is"]);
    let unmarked = prls(&[(0x6A09, &[1, 0, 0xA7, 0xF0])]);
    assert_eq!(place_doc(&mut s, &doc("a(b\r", unmarked)), Ok(("a(b".into(), warnings.clone())), "a parenthesis that is not special");
    for (text, placed) in [("a*b\r", "a*b"), ("a\tb\r", "a\tb"), ("a\u{B}b\r", "a\nb"), ("a\u{1E}b\r", "a\u{2011}b"), ("a\u{1F}b\r", "a\u{AD}b")] {
        let special = doc(text, symbol_prls(1, 0xF0A7));
        assert_eq!(place_doc(&mut s, &special), Ok((placed.into(), warnings.clone())), "a special character of another kind: {text:?}");
    }
    // Hidden, it is left out like other hidden text.
    let hidden = [symbol_prls(3, 0xF0A7), prls(&[(0x083C, &[1])])].concat();
    assert_eq!(place_doc(&mut s, &doc("a(b\r", hidden)), Ok(("ab".into(), json!([]))));
}

#[test]
fn a_doc_note_referred_to_at_the_start_of_a_field_without_a_result_is_left_out() {
    // The footnotes are referred to at the start of a field that has no result, at 1, of the field
    // around one with none, at 7, and of a character that starts no field, as none ends, at 20; the text
    // before the last one is numbered.
    let doc = Word97 {
        pieces: vec![("a\u{13} X \u{15}b\u{13} Y\u{13} Z\u{15}\u{14}*\u{15}c\u{2}d\u{13} E\r* p\r* q\r\u{2} r\r* s\r\r", true)],
        ccp_text: Some(24),
        stories: [17, 0, 0, 0, 0, 0],
        note_refs: [vec![(1, 0), (7, 0), (18, 1), (20, 0)], vec![]],
        note_cps: [vec![0, 4, 8, 12, 16, 17], vec![]],
        ..Word97::default()
    };
    let warnings = json!([
        "the Word document's fields were placed as the text of their results",
        "the Word document's fields without a result that could be read were left out",
        "the Word document's footnotes were placed after its text, numbered from 1",
        "the Word document's footnotes referred to in hidden or deleted text or in a field's instructions were left out",
    ]);
    assert_eq!(place_doc(&mut session(), &doc), Ok(("ab*c1d E\n* q\n1 r\n* s".into(), warnings)));
}

/// A document of one paragraph for each section, which refers to as many automatically numbered notes
/// of `kind` (0: footnotes, 1: endnotes) as `counts` says, each with a comma after it. The notes' text
/// is their number. The sections have the default properties, and `nFibNew` is that of Word 2002.
fn numbered(kind: usize, counts: &[usize]) -> Word97 {
    let (mut main, mut section_cps) = (String::new(), vec![]);
    for n in counts {
        section_cps.push(main.len() as u32);
        main.push_str(&"\u{2},".repeat(*n));
        main.push('\r');
    }
    let notes = counts.iter().sum::<usize>() as u32;
    let mut doc = Word97 {
        pieces: vec![(format!("{main}{}\r", "\u{2}\r".repeat(notes as usize)).leak(), true)],
        ccp_text: Some(main.len() as u32),
        sections: vec![None; counts.len()],
        section_cps,
        nfib_new: 0x0101,
        ..Word97::default()
    };
    doc.stories[[0, 3][kind]] = 2 * notes + 1;
    doc.note_refs[kind] = (0u32..).zip(main.chars()).filter(|(_, c)| *c == '\u{2}').map(|(cp, _)| (cp, 1)).collect();
    doc.note_cps[kind] = (0..=notes).map(|i| 2 * i).chain([2 * notes + 1]).collect();
    doc
}

/// Places `doc`, which [`numbered`] built with `sections` sections: the notes' numbers, which are the
/// same at the references and in the notes, and the warnings.
fn numbers_of(s: &mut Session, doc: &Word97, sections: usize) -> (String, Value) {
    let (text, warnings) = place_doc(s, doc).unwrap();
    let lines: Vec<&str> = text.split('\n').collect();
    let (main, notes) = lines.split_at(sections);
    let references: Vec<&str> = main.iter().flat_map(|line| line.split_terminator(',')).collect();
    assert_eq!(references, notes);
    (notes.join(" "), warnings)
}

/// How a section or a document numbers the notes of one kind: the format, the starting number and
/// where the numbers restart.
type NoteNumbers = (u16, u16, u8);

/// Sections that number the notes of one kind: how many notes each refers to, and its numbers.
type NoteSections = &'static [(usize, NoteNumbers)];

/// The section properties that number the notes of `kind`.
fn number_prls(kind: usize, (format, start, restart): NoteNumbers) -> Vec<u8> {
    let [nfc, n, rnc] = [[0x5040, 0x503F, 0x303C], [0x5042, 0x5041, 0x303E]][kind];
    prls(&[(nfc, &format.to_le_bytes()), (n, &start.to_le_bytes()), (rnc, &[restart])])
}

/// The warning that the notes `name` were placed, numbered from `from` when their numbers run on.
fn notes_placed(name: &str, from: Option<&str>) -> String {
    let numbered = from.map(|n| format!(", numbered from {n}")).unwrap_or_default();
    format!("the Word document's {name} were placed after its text{numbered}")
}

const NOTE_KINDS: [&str; 2] = ["footnotes", "endnotes"];

#[test]
fn doc_notes_have_the_numbers_their_sections_give_them() {
    let mut s = session();
    let cases: [(&str, NoteSections, &str, Option<&str>); _] = [
        ("formats", &[(2, (1, 1, 0)), (2, (3, 1, 0)), (1, (4, 1, 0)), (2, (0x16, 1, 0))], "I II C D e 06 07", None),
        ("a starting number", &[(2, (0, 5, 0)), (1, (0, 5, 0))], "5 6 7", Some("5")),
        ("a starting number in the second section", &[(2, (0, 1, 0)), (1, (0, 5, 0))], "1 2 7", None),
        ("restarts, which ignore the starting number", &[(2, (0, 9, 1)), (1, (0, 9, 1))], "1 2 1", None),
        ("a restart, then numbers that run on from it", &[(1, (0, 1, 0)), (2, (0, 1, 1)), (1, (0, 3, 0))], "1 1 2 5", None),
        ("a starting number of 0", &[(2, (0, 0, 0)), (1, (0, 0, 0))], "0 1 2", Some("0")),
        ("a starting number of 0 in letters", &[(2, (4, 0, 0))], "0 a", Some("0")),
        ("starting numbers out of range", &[(1, (0, 16_384, 0)), (1, (0, 16_384, 0))], "1 2", Some("1")),
        ("the largest starting number", &[(1, (0, 16_383, 0)), (1, (0, 16_383, 0))], "16383 16384", Some("16383")),
        ("a restart of no kind", &[(1, (0, 1, 3)), (1, (0, 1, 3))], "1 2", Some("1")),
        ("page restarts with one note", &[(0, (0, 1, 2)), (1, (0, 1, 2))], "1", Some("1")),
    ];
    for (kind, name) in NOTE_KINDS.into_iter().enumerate() {
        let doc = |sections: &[(usize, NoteNumbers)]| Word97 {
            sections: sections.iter().map(|(_, n)| Some(number_prls(kind, *n))).collect(),
            ..numbered(kind, &sections.iter().map(|(count, _)| *count).collect::<Vec<_>>())
        };
        for (case, sections, numbers, from) in cases {
            let warnings = json!([notes_placed(name, from)]);
            assert_eq!(numbers_of(&mut s, &doc(sections), sections.len()), (numbers.into(), warnings), "{name}: {case}");
        }
        // Without settings, and with settings for the other kind.
        let (first, both) = [("1", "1 2"), ("i", "i ii")][kind];
        let warnings = json!([notes_placed(name, Some(first))]);
        let other = Word97 { sections: vec![Some(number_prls(1 - kind, (3, 7, 1))); 2], ..numbered(kind, &[1, 1]) };
        for doc in [numbered(kind, &[1, 1]), other] {
            assert_eq!(numbers_of(&mut s, &doc, 2), (both.into(), warnings.clone()), "{name}");
        }
        // Ordinals, and no numbers at all.
        let style = ["1, 2, 3", "i, ii, iii"][kind];
        let replaced = format!("the Word document's {name} in a number format VectorCraft doesn't have were numbered {style}");
        let warnings = json!([notes_placed(name, Some(first)), replaced]);
        for format in [0x05, 0xFF] {
            assert_eq!(numbers_of(&mut s, &doc(&[(2, (format, 1, 0))]), 1), (both.into(), warnings.clone()), "{name}: {format}");
        }
    }
}

/// The notes of a section, and the `sprmSBkc` it has, if any.
type PagedSections = &'static [(usize, Option<u8>)];

/// Sections whose notes restart their numbers on each page, the notes' numbers, and whether an earlier note
/// can be on the page of a later one.
const PAGED_SECTIONS: &[(PagedSections, &str, bool)] = &[
    (&[(1, None), (1, None)], "1 1", false),
    (&[(2, None), (1, None)], "1 2 1", true),
    (&[(1, None), (2, None)], "1 1 2", true),
    // New pages, even pages and odd pages.
    (&[(1, Some(2)), (1, Some(3)), (1, Some(4))], "1 1 1", false),
    // A continuous break and one to a new column, whichever of the two sections has it.
    (&[(1, None), (1, Some(0))], "1 1", true),
    (&[(1, Some(0)), (1, None)], "1 1", true),
    (&[(1, None), (1, Some(1))], "1 1", true),
    (&[(1, None), (1, Some(9))], "1 1", true),
    // A section without notes between the two.
    (&[(1, None), (0, None), (1, Some(0))], "1 1", false),
    (&[(1, None), (0, Some(0)), (1, Some(0))], "1 1", true),
    (&[(1, Some(0)), (0, Some(0)), (1, None)], "1 1", true),
];

/// The warning about notes `name` that restart their numbers on each page.
fn paged_warning(name: &str) -> String {
    format!("the Word document's {name} that restart their numbers on each page were numbered through each section instead")
}

#[test]
fn doc_notes_that_restart_on_each_page_are_warned_about_only_when_a_page_can_hold_two() {
    let mut s = session();
    for (kind, name) in NOTE_KINDS.into_iter().enumerate() {
        // The numbers of the sections, and those of the document in one of Word 2000.
        let mut dop = vec![0; 500];
        dop[[2, 52][kind]] = (1 << 2) | 2;
        for (nfib_new, dop) in [(0x0101, None), (0x00D9, Some(dop))] {
            for (case, &(sections, numbers, warned)) in PAGED_SECTIONS.iter().enumerate() {
                let properties = |bkc: Option<u8>| {
                    let own = if dop.is_none() { number_prls(kind, (0, 1, 2)) } else { vec![] };
                    [own, bkc.map(|bkc| prls(&[(0x3009, &[bkc])])).unwrap_or_default()].concat()
                };
                let doc = Word97 {
                    sections: sections.iter().map(|(_, bkc)| Some(properties(*bkc))).collect(),
                    nfib_new,
                    dop: dop.clone(),
                    ..numbered(kind, &sections.iter().map(|(count, _)| *count).collect::<Vec<_>>())
                };
                let warnings: Vec<String> = [notes_placed(name, None)].into_iter().chain(warned.then(|| paged_warning(name))).collect();
                let expected = (numbers.to_string(), json!(warnings));
                assert_eq!(numbers_of(&mut s, &doc, sections.len()), expected, "{name}, {nfib_new:#x}, case {case}");
            }
        }
    }
}

#[test]
fn notes_of_docs_up_to_word_2000_have_the_numbers_of_the_document_properties() {
    let mut s = session();
    let dop = |kind: usize, (format, start, restart): NoteNumbers| {
        let mut dop = vec![0; 500];
        // nfcEdnRef: lower roman numerals.
        dop[494] = 2;
        let (numbers, nfc) = [(2, 492), (52, 494)][kind];
        dop[numbers..numbers + 2].copy_from_slice(&((start << 2) | u16::from(restart)).to_le_bytes());
        dop[nfc..nfc + 2].copy_from_slice(&format.to_le_bytes());
        Some(dop)
    };
    for (kind, name) in NOTE_KINDS.into_iter().enumerate() {
        let (first, both) = [("1", "1 2 3"), ("i", "i ii iii")][kind];
        // Sections that say otherwise, which these documents don't use.
        let sections = vec![Some(number_prls(kind, (1, 9, 0))); 2];
        for nfib_new in [0, 0x00D9] {
            let old = || Word97 { sections: sections.clone(), nfib_new, ..numbered(kind, &[2, 1]) };
            for (case, numbers, expected, from) in [
                ("a format and a starting number", (3, 4, 0), "D E F", Some("D")),
                ("restarts at the starting number", (0, 4, 1), "4 5 4", None),
                ("a starting number of 0", (0, 0, 0), "1 2 3", Some("1")),
            ] {
                let doc = Word97 { dop: dop(kind, numbers), ..old() };
                let warnings = json!([notes_placed(name, from)]);
                assert_eq!(numbers_of(&mut s, &doc, 2), (expected.into(), warnings), "{name}, {nfib_new:#x}: {case}");
            }
            let paged = paged_warning(name);
            let doc = Word97 { dop: dop(kind, (0, 4, 2)), ..old() };
            assert_eq!(numbers_of(&mut s, &doc, 2), ("4 5 4".into(), json!([notes_placed(name, None), paged])), "{name}, {nfib_new:#x}");
            let warnings = json!([notes_placed(name, Some(first))]);
            assert_eq!(numbers_of(&mut s, &old(), 2), (both.into(), warnings), "{name}, {nfib_new:#x}: no document properties");
        }
        // Newer documents don't use the document's.
        let new = Word97 { dop: dop(kind, (3, 4, 1)), ..numbered(kind, &[2, 1]) };
        assert_eq!(numbers_of(&mut s, &new, 2), (both.into(), json!([notes_placed(name, Some(first))])), "{name}");
    }
}

#[test]
fn doc_notes_whose_number_settings_cant_be_read_are_numbered_with_a_warning() {
    let mut s = session();
    let dop = |restart: u8| {
        let mut dop = vec![0; 500];
        dop[2] = (5 << 2) | restart;
        Some(dop)
    };
    let new = || Word97 { sections: vec![Some(number_prls(0, (1, 9, 1))); 2], ..numbered(0, &[2, 1]) };
    let old = |restart| Word97 { nfib_new: 0, dop: dop(restart), ..new() };
    let outside = Some(0x00FF_0000);
    // The format of the sections' numbers is there, and the starting number after it is cut short.
    let cut = |doc: Word97| {
        let section = [prls(&[(0x5040, &[1, 0])]), vec![0x3F, 0x50, 9]].concat();
        Word97 { sections: vec![Some(section); 2], ..doc }
    };
    let unread = "the Word document's settings for the numbers of its footnotes can't all be read, so its own numbers may be others";
    for (case, doc, numbers, from, warned) in [
        ("no list of sections", Word97 { sections: vec![], ..new() }, "1 2 3", "1", false),
        ("section properties outside the file", Word97 { fc_sepx: outside, ..new() }, "1 2 3", "1", true),
        ("sections that fall", Word97 { section_cps: vec![5, 0], ..new() }, "1 2 3", "1", true),
        ("sections that start together", Word97 { section_cps: vec![0, 0], ..new() }, "1 2 3", "1", true),
        ("sections that start after the text does", Word97 { section_cps: vec![1, 5], ..new() }, "1 2 3", "1", true),
        ("sections that end before the text does", Word97 { section_cps: vec![0, 5, 7], ..new() }, "1 2 3", "1", true),
        ("section properties cut short", cut(new()), "I II III", "I", true),
        ("a document's own numbers, and section properties cut short", cut(old(0)), "5 6 7", "5", false),
        ("document properties cut short", Word97 { dop: Some(vec![0x15; 495]), ..old(0) }, "1 2 3", "1", true),
        ("a document's own numbers, which need no sections", Word97 { fc_sepx: outside, ..old(0) }, "5 6 7", "5", false),
        ("a document's own restarts, which need to know where they start", Word97 { section_cps: vec![5, 0], ..old(1) }, "5 6 7", "5", true),
    ] {
        let warnings = [notes_placed("footnotes", Some(from))].into_iter().chain(warned.then(|| unread.to_string())).collect::<Vec<_>>();
        assert_eq!(numbers_of(&mut s, &doc, 2), (numbers.into(), json!(warnings)), "{case}");
    }
    // A section whose properties have a size below 0 has the default numbers, and the other keeps its own.
    let (damaged, good) = (Some(vec![0; 0x8000]), Some(number_prls(0, (1, 9, 1))));
    let warnings = json!([notes_placed("footnotes", None), unread]);
    for (sections, numbers) in [(vec![damaged.clone(), good.clone()], "1 2 I"), (vec![good, damaged], "I II 3")] {
        assert_eq!(numbers_of(&mut s, &Word97 { sections, ..new() }, 2), (numbers.into(), warnings.clone()));
    }
    // A document's own restarts don't need the sections' properties.
    let restarts = Word97 { fc_sepx: outside, ..old(1) };
    assert_eq!(numbers_of(&mut s, &restarts, 2), ("5 6 5".into(), json!([notes_placed("footnotes", None)])));
    // Neither do its numbers: more than 16 MB of properties, in 513 sections that share one list, refuse
    // only a document that takes its numbers from them.
    let properties = [&[0x08, 0xD6, 0xFC, 0x7F][..], &[0; 32_763]].concat();
    let counts = [vec![0; 512], vec![1]].concat();
    let shared = |nfib_new| Word97 { sections: vec![Some(properties.clone()); 513], nfib_new, dop: dop(0), ..numbered(0, &counts) };
    assert_eq!(place_doc(&mut s, &shared(0)).map(|r| r.0.trim_start().to_string()), Ok("5,\n5".into()));
    let paged = Word97 { dop: dop(2), ..shared(0) };
    assert_eq!(place_doc(&mut s, &paged).map(|r| r.0.trim_start().to_string()), Ok("5,\n5".into()));
    let e = place_doc(&mut s, &shared(0x0101)).unwrap_err();
    assert!(e.contains("more than 16 MB of formatting properties"), "{e}");
    // Neither do they when the places of the sections can't be read.
    let unplaced = Word97 { section_cps: vec![0; 513], ..shared(0x0101) };
    assert_eq!(place_doc(&mut s, &unplaced).map(|r| r.0.trim_start().to_string()), Ok("1,\n1".into()));
    // Notes whose lists or text are damaged or that are marked with text of their own don't take numbers
    // either.
    let mut own_marks = shared(0x0101);
    own_marks.note_refs[0].iter_mut().for_each(|r| r.1 = 0);
    let main: &str = format!("{}\u{2},\r", "\r".repeat(512)).leak();
    let half = Word97 { pieces: vec![(main, true), ("\u{2}\u{FFFF}\r", false)], ..shared(0x0101) };
    for doc in [Word97 { note_cps: Default::default(), ..shared(0x0101) }, half, own_marks] {
        assert!(place_doc(&mut s, &doc).is_ok_and(|r| r.0.trim_start().starts_with(',')));
    }
    // Notes marked with text of their own have no numbers to warn about.
    let mut marked = Word97 { fc_sepx: outside, ..new() };
    marked.note_refs[0].iter_mut().for_each(|r| r.1 = 0);
    let warnings = place_doc(&mut s, &Word97 { pieces: vec![("*,*,\r*,\r*\r*\r*\r\r", true)], ..marked }).unwrap().1;
    assert_eq!(warnings, json!([notes_placed("footnotes", None)]));
}

#[test]
fn a_doc_whose_notes_are_damaged_places_its_other_text() {
    let mut s = session();
    let doc = || Word97 {
        pieces: vec![("Main\u{2}\r", true), ("\u{2} Note\r\r", false)],
        ccp_text: Some(6),
        stories: [8, 0, 0, 0, 0, 0],
        note_refs: [vec![(4, 1)], vec![]],
        note_cps: [vec![0, 7, 8], vec![]],
        ..Word97::default()
    };
    let placed_after = "the Word document's footnotes were placed after its text, numbered from 1";
    assert_eq!(place_doc(&mut s, &doc()), Ok(("Main1\n1 Note".into(), json!([placed_after]))));
    let refs = |refs: &[(u32, u16)]| [refs.to_vec(), vec![]];
    let cps = |cps: &[u32]| [cps.to_vec(), vec![]];
    for (case, doc) in [
        ("a note without text", Word97 { note_cps: cps(&[0, 0, 8]), ..doc() }),
        ("text that starts late", Word97 { note_cps: cps(&[1, 7, 8]), ..doc() }),
        ("text that ends early", Word97 { note_cps: cps(&[0, 6, 8]), ..doc() }),
        ("text past the end of the footnotes", Word97 { note_cps: cps(&[0, 9, 10]), ..doc() }),
        ("a list of text that is cut short", Word97 { note_cps: cps(&[0, 7]), ..doc() }),
        ("no list of text", Word97 { note_cps: cps(&[]), ..doc() }),
        ("no lists", Word97 { note_refs: refs(&[]), ..doc() }),
        ("a number at an ordinary character", Word97 { note_refs: refs(&[(0, 1)]), ..doc() }),
        ("a reference past the main text", Word97 { note_refs: refs(&[(6, 1)]), ..doc() }),
        ("references that don't rise", Word97 { note_refs: refs(&[(4, 1), (4, 1)]), note_cps: cps(&[0, 3, 7, 8]), ..doc() }),
        ("footnotes past the last piece", Word97 { stories: [80, 0, 0, 0, 0, 0], note_cps: cps(&[0, 79, 80]), ..doc() }),
        ("half of a surrogate pair", Word97 { pieces: vec![("Main\u{2}\r", true), ("\u{2} No\u{FFFF}e\r\r", false)], ..doc() }),
        (
            "a note that starts inside a surrogate pair",
            Word97 {
                pieces: vec![("Main\u{2}\r", true), ("a\u{1D11E}b\r\r", false)],
                stories: [6, 0, 0, 0, 0, 0],
                note_refs: refs(&[(0, 0), (4, 1)]),
                note_cps: cps(&[0, 2, 5, 6]),
                ..doc()
            },
        ),
    ] {
        assert_eq!(place_doc(&mut s, &doc), Ok(("Main".into(), json!(["the Word document's footnotes were left out"]))), "{case}");
    }
    // Damaged footnotes leave the endnotes, and endnotes that can't be found leave the footnotes.
    let both = |stories: [u32; 6], footnote_cps: Vec<u32>| Word97 {
        pieces: vec![("Main\u{2}\u{2}\r\u{2} Note\r\r\u{2} End\r\r", true)],
        ccp_text: Some(7),
        stories,
        note_refs: [vec![(4, 1)], vec![(5, 1)]],
        note_cps: [footnote_cps, vec![0, 6, 7]],
        ..Word97::default()
    };
    let warnings = json!(["the Word document's endnotes were placed after its text, numbered from i", "the Word document's footnotes were left out"]);
    assert_eq!(place_doc(&mut s, &both([8, 0, 0, 7, 0, 0], vec![1, 7, 8])), Ok(("Maini\ni End".into(), warnings)));
    let warnings = json!([placed_after, "the Word document's comments and endnotes were left out"]);
    assert_eq!(place_doc(&mut s, &both([8, 0, u32::MAX, 7, 0, 0], vec![0, 7, 8])), Ok(("Main1\n1 Note".into(), warnings)));
}

#[test]
fn doc_notes_count_toward_the_limits_of_the_main_text() {
    let mut s = session();
    // The main text's 6 characters, a footnote of `len` and an endnote of `end` unless that is 0. The
    // notes' piece lies outside the stream.
    let long_with = |len: u32, end: u32| {
        let endnote = (end > 0).then_some(end);
        let cps = [0, 6, 6 + len + 1 + endnote.map_or(0, |n| n + 1)].map(u32::to_le_bytes).concat();
        let pcd = |fc: u32| [&[0, 0][..], &fc.to_le_bytes(), &[0, 0]].concat();
        // The builder stores the first piece at 900, compressed.
        let plc = [cps, pcd((900 * 2) | 0x4000_0000), pcd(0x00FF_0000)].concat();
        Word97 {
            pieces: vec![("Main\u{2}\r", true)],
            ccp_text: Some(6),
            stories: [len + 1, 0, 0, endnote.map_or(0, |n| n + 1), 0, 0],
            note_refs: [vec![(4, 1)], endnote.map(|_| (0, 0)).into_iter().collect()],
            note_cps: [vec![0, len, len + 1], endnote.map_or(vec![], |n| vec![0, n, n + 1])],
            clx: Some([&[0x02][..], &(plc.len() as u32).to_le_bytes(), &plc].concat()),
            ..Word97::default()
        }
    };
    let long = |len: u32| long_with(len, 0);
    let most = 4 << 20;
    let e = place_doc(&mut s, &long(most - 5)).unwrap_err();
    assert!(e.contains("too much text to place as type (at most 4 MB)"), "{e}");
    let left_out = json!(["the Word document's footnotes were left out"]);
    let within = place_doc(&mut s, &long(most - 6));
    assert_eq!(within, Ok(("Main".into(), left_out.clone())), "one character less is within the limit, and this footnote can't be read");
    // Its characters count all the same when the endnotes are read.
    let e = place_doc(&mut s, &long_with(most - 8, 3)).unwrap_err();
    assert!(e.contains("too much text to place as type (at most 4 MB)"), "{e}");
    assert_eq!(place_doc(&mut s, &long_with(most - 8, 2)).map(|r| r.0), Ok("Main".into()));
    // Two footnotes that start at the same character are damaged, so they are not counted.
    let len = most - 5;
    let damaged = Word97 { note_refs: [vec![(0, 0), (4, 1)], vec![]], note_cps: [vec![0, 0, len, len + 1], vec![]], ..long(len) };
    assert_eq!(place_doc(&mut s, &damaged), Ok(("Main".into(), left_out)), "footnotes whose starts don't rise");
    // 60,000 paragraphs in the main text and 40,000 or 40,001 in a footnote, all but the last of
    // each hidden, and the footnote's reference too when `left_out`.
    let hidden = prls(&[(0x083C, &[1])]);
    let paragraphs = |in_note: u32, left_out: bool| {
        let text = format!("{}x\u{2}\r{}y\r\r", "\r".repeat(59_999), "\r".repeat(in_note as usize - 1));
        let reference = left_out.then(|| (60_000, 60_001, hidden.clone()));
        Word97 {
            pieces: vec![(text.leak(), true)],
            ccp_text: Some(60_002),
            stories: [in_note + 2, 0, 0, 0, 0, 0],
            note_refs: [vec![(60_000, 1)], vec![]],
            note_cps: [vec![0, in_note + 1, in_note + 2], vec![]],
            chpx: [Some((0, 59_999, hidden.clone())), reference, Some((60_002, 60_001 + in_note, hidden.clone()))].into_iter().flatten().collect(),
            ..Word97::default()
        }
    };
    for (left_out, text) in [(false, "x1\ny"), (true, "x")] {
        let e = place_doc(&mut s, &paragraphs(40_001, left_out)).unwrap_err();
        assert!(e.contains("at most 100000 paragraphs"), "{e}");
        assert_eq!(place_doc(&mut s, &paragraphs(40_000, left_out)).map(|r| r.0), Ok(text.into()));
    }
}

/// The section property that gives a first page its own header and footer (`sprmSFTitlePage`).
fn title_page() -> Option<Vec<u8>> {
    Some(prls(&[(0x300A, &[1])]))
}

/// A document of the main text `main` whose sections, with the default properties, have the headers
/// and footers `sections`: each section's in the order the file stores them, the headers of even and
/// of odd pages, the footers of even and of odd pages, and the header and the footer of the first
/// page. The text of the footnotes' separator comes before them, in characters 0 to 4 of the header
/// document.
fn with_headers(main: &str, sections: &[[&str; 6]]) -> Word97 {
    let len = |s: &str| s.encode_utf16().count() as u32;
    let (mut text, mut cps) = (String::new(), vec![]);
    for story in ["sep\r", "", "", "", "", ""].iter().chain(sections.iter().flatten()) {
        cps.push(len(&text));
        text.push_str(story);
        // The mark that guards a story with text.
        text.push_str(if story.is_empty() { "" } else { "\r" });
    }
    let end = len(&text);
    // The last position is ignored.
    cps.extend([end, 0]);
    Word97 {
        pieces: vec![(format!("{main}{text}\r").leak(), false)],
        ccp_text: Some(len(main)),
        stories: [0, end + 1, 0, 0, 0, 0],
        header_cps: cps,
        sections: vec![None; sections.len()],
        ..Word97::default()
    }
}

const HEADERS_PLACED: &str = "the Word document's headers and footers were placed after its text, each one once";
const HEADERS_UNUSED: &str = "the Word document's headers and footers for first or even pages that no section uses were left out";

#[test]
fn doc_headers_and_footers_place_once_after_the_text_with_their_formatting() {
    // The second section has an odd page header of its own and takes its other headers and footers
    // from the first.
    let sections = [["e1\r", "o1\r", "E1\r", "O1\r", "f1\r", "F1\r"], ["", "o2\r", "", "", "", ""]];
    // The header document starts at 5: "e1" is 10 to 13 and "o1" 14 to 17.
    let doc = Word97 {
        sections: vec![title_page(), None],
        facing: true,
        chpx: vec![(14, 16, prls(&[(0x0835, &[1])]))],
        papx: vec![(13, 0, vec![]), (16, 0, prls(&[(0x2403, &[1])]))],
        ..with_headers("Main\r", &sections)
    };
    let mut s = session();
    let r = s.execute("file.place", &json!({"name": "a.doc", "dataBase64": vectorcraft_format::base64_encode(&doc.build())})).unwrap();
    let n = s.doc().unwrap().doc.node(NodeId(r["ids"][0].as_u64().unwrap())).unwrap().clone();
    let NodeKind::Text(t) = &n.kind else { panic!("not type") };
    let runs: Vec<_> = t.runs.iter().map(|r| (r.text.as_str(), r.style.font_style.as_str())).collect();
    assert_eq!(runs, [("Main\nf1\n", "Regular"), ("o1", "Bold"), ("\ne1\nF1\nO1\nE1\no2", "Regular")]);
    let justify: Vec<_> = t.paragraph_styles().iter().map(|p| p.justify).collect();
    let (left, center) = (vectorcraft_doc::Justify::Left, vectorcraft_doc::Justify::Center);
    assert_eq!(justify, [left, left, center, left, left, left, left, left]);
    assert_eq!(r["warnings"], json!([HEADERS_PLACED]));
}

#[test]
fn doc_headers_of_first_and_even_pages_place_only_when_a_section_uses_them() {
    let mut s = session();
    let one = [["e1\r", "o1\r", "", "O1\r", "f1\r", ""], [""; 6]];
    let two = [["", "o1\r", "", "", "f1\r", ""], ["", "", "", "", "f2\r", ""]];
    let off = || Some(prls(&[(0x300A, &[1]), (0x300A, &[0])]));
    let (all, some) = (json!([HEADERS_PLACED]), json!([HEADERS_PLACED, HEADERS_UNUSED]));
    for (case, stories, sections, facing, text, warnings) in [
        ("neither", one, [None, None], false, "Main\no1\nO1", &some),
        ("even pages", one, [None, None], true, "Main\no1\ne1\nO1", &some),
        ("both", one, [title_page(), None], true, "Main\nf1\no1\ne1\nO1", &all),
        ("a later section's first page", one, [None, title_page()], true, "Main\nf1\no1\ne1\nO1", &all),
        ("a first page turned off again", one, [off(), None], true, "Main\no1\ne1\nO1", &some),
        ("a first page header only the second section uses", two, [None, title_page()], false, "Main\no1\nf2", &some),
        ("a first page header for each section", two, [title_page(), title_page()], false, "Main\nf1\no1\nf2", &all),
    ] {
        let doc = Word97 { sections: sections.to_vec(), facing, ..with_headers("Main\r", &stories) };
        assert_eq!(place_doc(&mut s, &doc), Ok((text.into(), warnings.clone())), "{case}");
    }
    // A blank header that no section uses is not named, and neither are separators.
    let blank = with_headers("Main\r", &[["", "o1\r", "", "", " \r", ""]]);
    assert_eq!(place_doc(&mut s, &blank), Ok(("Main\no1".into(), all)));
    let separators = with_headers("Main\r", &[[""; 6]]);
    assert_eq!(place_doc(&mut s, &separators), Ok(("Main".into(), json!([]))));
}

#[test]
fn a_doc_header_places_its_page_number_and_ends_its_own_fields_and_table_cells() {
    // A page number with the result 7, one that never ends, a table cell whose row never ends, then
    // text a tab left over from the cell would come before.
    let sections = [["", "Page \u{13} PAGE \u{14}7\u{15}\r", "", "x\u{13} PAGE \r", "", ""], ["", "b\u{7}", "", "c\r", "", ""]];
    let warnings = json!([
        "the Word document's fields were placed as the text of their results",
        "the Word document's tables were placed as paragraphs with their cells separated by tabs",
        HEADERS_PLACED,
    ]);
    assert_eq!(place_doc(&mut session(), &with_headers("Main\r", &sections)), Ok(("Main\nPage 7\nx PAGE \nb\nc".into(), warnings)));
}

#[test]
fn text_boxes_of_doc_headers_place_after_them_in_the_order_of_their_anchors() {
    let mut s = session();
    let shown = "the Word document's text boxes were placed after its text";
    let hidden = "the Word document's text boxes anchored in hidden or deleted text or in a field's instructions were left out";
    let pictures = "the Word document's floating pictures and shapes that can't be read were left out";
    let doc = || {
        // In the header document, the odd page header is 5 to 8 with an anchor at 6, the footer 9 to
        // 14 with anchors at 10 and, in hidden text, 12, and the first page's header 15 to 18 with
        // one at 16. The header document starts at 6 in the text.
        let mut doc = with_headers("Ma\u{8}in\r", &[["", "o\u{8}\r", "", "O\u{8}h\u{8}\r", "f\u{8}\r", ""]]);
        // The main text's text box, then the headers' and footers'; shape 5 has no anchor.
        doc.pieces.push(("M\r\rB3\rB1\rB2\rB4\rB5\r\r", true));
        doc.stories[4] = 3;
        doc.stories[5] = 16;
        Word97 {
            box_cps: vec![0, 2, 3],
            boxes: vec![(0, 9), (1, 0)],
            anchors: vec![(2, 9)],
            header_box_cps: vec![0, 3, 6, 9, 12, 15, 16],
            header_boxes: vec![(0, 3), (0, 1), (0, 2), (0, 4), (0, 5), (1, 0)],
            header_anchors: vec![(6, 1), (10, 3), (12, 2), (16, 4)],
            chpx: vec![(18, 19, prls(&[(0x083C, &[1])]))],
            ..doc
        }
    };
    // The first page's header is not used, and its text box is left out with it.
    let warnings = json!([shown, hidden, HEADERS_PLACED, HEADERS_UNUSED]);
    assert_eq!(place_doc(&mut s, &doc()), Ok(("Main\nM\no\nOh\nB1\nB3\nB5".into(), warnings)));
    // Entries whose positions, 7 and 9, hold no anchor don't count for shapes that have one elsewhere:
    // B4 is still left out with the first page's header, and B3 is still placed at its anchor.
    let twice = Word97 { header_anchors: vec![(6, 1), (7, 4), (9, 3), (10, 3), (12, 2), (16, 4)], ..doc() };
    let warnings = json!([shown, hidden, HEADERS_PLACED, HEADERS_UNUSED]);
    assert_eq!(place_doc(&mut s, &twice), Ok(("Main\nM\no\nOh\nB1\nB3\nB5".into(), warnings)));
    // It is placed before the odd pages' header, and so is its text box.
    let first = Word97 { sections: vec![title_page()], ..doc() };
    let warnings = json!([shown, hidden, HEADERS_PLACED]);
    assert_eq!(place_doc(&mut s, &first), Ok(("Main\nM\nf\no\nOh\nB4\nB1\nB3\nB5".into(), warnings)));
    // Without a list of the headers' anchors, their text boxes place in the order they are listed.
    let unread = "the Word document's text boxes whose anchors can't be read were placed, hidden or deleted ones included";
    let warnings = json!([pictures, shown, unread, HEADERS_PLACED, HEADERS_UNUSED]);
    let no_anchors = Word97 { header_anchors: vec![], ..doc() };
    assert_eq!(place_doc(&mut s, &no_anchors), Ok(("Main\nM\no\nOh\nB3\nB1\nB2\nB4\nB5".into(), warnings)));
    // Damaged text boxes leave the headers and footers, and the main text's text box.
    let damaged = Word97 { header_box_cps: vec![1, 3, 6, 9, 12, 15, 16], ..doc() };
    let left_out = "the Word document's text boxes in headers and footers were left out";
    let warnings = json!([pictures, shown, HEADERS_PLACED, HEADERS_UNUSED, left_out]);
    assert_eq!(place_doc(&mut s, &damaged), Ok(("Main\nM\no\nOh".into(), warnings.clone())));
    // So does damage in the text of B4, which is anchored in the header that is not used.
    let mut unused = doc();
    *unused.pieces.last_mut().unwrap() = ("M\r\rB3\rB1\rB2\rB\u{FFFF}\rB5\r\r", false);
    assert_eq!(place_doc(&mut s, &unused), Ok(("Main\nM\no\nOh".into(), warnings)));
    // Damaged headers and footers take their text boxes with them.
    let no_headers = Word97 { header_cps: vec![], ..doc() };
    let warnings = json!([shown, "the Word document's headers and footers were left out"]);
    assert_eq!(place_doc(&mut s, &no_headers), Ok(("Main\nM".into(), warnings)));
}

#[test]
fn a_doc_whose_headers_are_damaged_places_its_other_text() {
    let mut s = session();
    let headers = |text| with_headers("Main\r", &[["", text, "", "", "", ""]]);
    let doc = || headers("Top\r");
    assert_eq!(place_doc(&mut s, &doc()), Ok(("Main\nTop".into(), json!([HEADERS_PLACED]))));
    // The separator is 0 to 4 of the header document and the header 5 to 9.
    assert_eq!(doc().header_cps, [0, 5, 5, 5, 5, 5, 5, 5, 10, 10, 10, 10, 10, 0]);
    let cps = |edit: fn(&mut Vec<u32>)| {
        let mut cps = doc().header_cps;
        edit(&mut cps);
        cps
    };
    let mut cut_short = doc().header_cps;
    cut_short.remove(7);
    for (case, doc) in [
        ("no list of stories", Word97 { header_cps: vec![], ..doc() }),
        ("a list that starts late", Word97 { header_cps: cps(|c| c[0] = 1), ..doc() }),
        ("a list that falls", Word97 { header_cps: cps(|c| c[6] = 4), ..doc() }),
        ("a list that ends early", Word97 { header_cps: cps(|c| c[8..13].fill(9)), ..doc() }),
        ("a list that ends past the headers", Word97 { header_cps: cps(|c| c[12] = 12), ..doc() }),
        ("a list that is cut short", Word97 { header_cps: cut_short, ..doc() }),
        (
            "a list of more sections than the document has",
            Word97 { sections: vec![None], ..with_headers("Main\r", &[[""; 6], ["", "Top\r", "", "", "", ""]]) },
        ),
        ("no list of sections", Word97 { sections: vec![], ..doc() }),
        ("section properties outside the file", Word97 { fc_sepx: Some(0x00FF_0000), ..doc() }),
        ("section properties of a negative size", Word97 { sections: vec![Some(vec![0; 0x8000])], ..doc() }),
        // `sprmSFTitlePage` without its operand, and its first byte alone after a whole one.
        ("a section property without its operand", Word97 { sections: vec![Some(vec![0x0A, 0x30])], ..doc() }),
        ("half of a section property", Word97 { sections: vec![Some(vec![0x0A, 0x30, 1, 0x0A])], ..doc() }),
        ("headers past the last piece", Word97 { stories: [0, 60, 0, 0, 0, 0], header_cps: cps(|c| c[12] = 59), ..doc() }),
        ("half of a surrogate pair", headers("T\u{FFFF}p\r")),
        ("a header that starts inside a surrogate pair", Word97 { header_cps: cps(|c| c[8] = 6), ..headers("\u{1D11E}x\r") }),
    ] {
        assert_eq!(place_doc(&mut s, &doc), Ok(("Main".into(), json!(["the Word document's headers and footers were left out"]))), "{case}");
    }
    // A whole property that is not read, and a zero byte after it, are no damage.
    let unknown = Word97 { sections: vec![Some(vec![0xFF, 0x3F, 1, 0])], ..doc() };
    assert_eq!(place_doc(&mut s, &unknown), Ok(("Main\nTop".into(), json!([HEADERS_PLACED]))));
}

#[test]
fn doc_headers_count_toward_the_limits_of_the_main_text() {
    let mut s = session();
    // The list of stories of a document whose only one with text is an odd page header of `len`
    // characters.
    let cps = |len: u32| [vec![0; 8], vec![len; 5], vec![0]].concat();
    // The main text's 5 characters and a header whose piece lies outside the stream.
    let long = |len: u32| {
        let ends = [0, 5, 5 + len + 1].map(u32::to_le_bytes).concat();
        let pcd = |fc: u32| [&[0, 0][..], &fc.to_le_bytes(), &[0, 0]].concat();
        // The builder stores the first piece at 900, compressed.
        let plc = [ends, pcd((900 * 2) | 0x4000_0000), pcd(0x00FF_0000)].concat();
        Word97 {
            pieces: vec![("Main\r", true)],
            ccp_text: Some(5),
            stories: [0, len + 1, 0, 0, 0, 0],
            header_cps: cps(len),
            sections: vec![None],
            clx: Some([&[0x02][..], &(plc.len() as u32).to_le_bytes(), &plc].concat()),
            ..Word97::default()
        }
    };
    let most = 4 << 20;
    let e = place_doc(&mut s, &long(most - 4)).unwrap_err();
    assert!(e.contains("too much text to place as type (at most 4 MB)"), "{e}");
    let left_out = json!(["the Word document's headers and footers were left out"]);
    let within = place_doc(&mut s, &long(most - 5));
    assert_eq!(within, Ok(("Main".into(), left_out)), "one character less is within the limit, and this header can't be read");
    // A header that no section uses counts too, and so does the footnotes' separator: 12 characters
    // of a header document that places nothing, then a text box of `len` in it, whose piece lies
    // outside the stream.
    let boxed = |len: u32| {
        let doc = with_headers("Main\r", &[["", "", "", "", "First\r", ""]]);
        let ends = [0, 18, 18 + len + 1].map(u32::to_le_bytes).concat();
        let pcd = |fc: u32| [&[0, 0][..], &fc.to_le_bytes(), &[0, 0]].concat();
        // The builder stores the first piece at 900, in 16-bit text.
        let plc = [ends, pcd(900), pcd(0x00FF_0000)].concat();
        Word97 {
            stories: [0, 13, 0, 0, 0, len + 1],
            header_box_cps: vec![0, len, len + 1],
            header_boxes: vec![(0, 9), (1, 0)],
            clx: Some([&[0x02][..], &(plc.len() as u32).to_le_bytes(), &plc].concat()),
            ..doc
        }
    };
    let e = place_doc(&mut s, &boxed(most - 16)).unwrap_err();
    assert!(e.contains("too much text to place as type (at most 4 MB)"), "{e}");
    let left_out = json!([HEADERS_UNUSED, "the Word document's text boxes in headers and footers were left out"]);
    let within = place_doc(&mut s, &boxed(most - 17));
    assert_eq!(within, Ok(("Main".into(), left_out)), "one character less is within the limit, and this text box can't be read");
    // 60,000 paragraphs in the main text and 40,000 or 40,001 in a header, all but the last of each
    // hidden. The mark that guards the header is not a paragraph of it, and it ends the last one when
    // that has no mark of its own.
    let hidden = prls(&[(0x083C, &[1])]);
    let paragraphs = |in_header: u32, last: &str| {
        let text = format!("{}x\r{}{last}\r\r", "\r".repeat(59_999), "\r".repeat(in_header as usize - 1));
        let len = in_header + last.len() as u32;
        Word97 {
            pieces: vec![(text.leak(), true)],
            ccp_text: Some(60_001),
            stories: [0, len + 1, 0, 0, 0, 0],
            header_cps: cps(len),
            sections: vec![None],
            chpx: vec![(0, 59_999, hidden.clone()), (60_001, 60_000 + in_header, hidden.clone())],
            ..Word97::default()
        }
    };
    for last in ["y\r", "y"] {
        let e = place_doc(&mut s, &paragraphs(40_001, last)).unwrap_err();
        assert!(e.contains("at most 100000 paragraphs"), "{last:?}: {e}");
        assert_eq!(place_doc(&mut s, &paragraphs(40_000, last)).map(|r| r.0), Ok("x\ny".into()), "{last:?}");
    }
    // The headers and footers of up to 100,000 sections are read.
    let sections = |sections: usize| {
        let mut stories = vec![[""; 6]; sections];
        stories[0][1] = "Top\r";
        with_headers("Main\r", &stories)
    };
    let left_out = json!(["the Word document's headers and footers were left out"]);
    assert_eq!(place_doc(&mut s, &sections(100_001)), Ok(("Main".into(), left_out)));
    assert_eq!(place_doc(&mut s, &sections(100_000)), Ok(("Main\nTop".into(), json!([HEADERS_PLACED]))));
    // Sections that share one list of 32,767 bytes of properties, which counts for each of them: 512
    // of them are within 16 MB. The list is one property the reader doesn't use (sprmTDefTable).
    let properties = [&[0x08, 0xD6, 0xFC, 0x7F][..], &[0; 32_763]].concat();
    let shared = |sections: usize| {
        let mut stories = vec![[""; 6]; sections];
        stories[0][1] = "Top\r";
        Word97 { sections: vec![Some(properties.clone()); sections], ..with_headers("Main\r", &stories) }
    };
    let e = place_doc(&mut s, &shared(513)).unwrap_err();
    assert!(e.contains("more than 16 MB of formatting properties"), "{e}");
    assert_eq!(place_doc(&mut s, &shared(512)), Ok(("Main\nTop".into(), json!([HEADERS_PLACED]))));
    // The properties aren't read when the list of the headers and footers can't be, or after ones that
    // are cut short.
    let unlisted = Word97 { header_cps: vec![], ..shared(513) };
    let cut = [vec![Some(vec![0x0A, 0x30])], vec![Some(properties.clone()); 513]].concat();
    for doc in [unlisted, Word97 { sections: cut, ..shared(514) }] {
        let left_out = json!(["the Word document's headers and footers were left out"]);
        assert_eq!(place_doc(&mut s, &doc), Ok(("Main".into(), left_out)));
    }
}

#[test]
fn a_renamed_doc_needs_a_word_document_stream_in_the_directory() {
    let mut s = session();
    let place = |s: &mut Session, bytes: &[u8]| {
        s.execute("file.place", &json!({"name": "letter.dot", "dataBase64": vectorcraft_format::base64_encode(bytes)}))
    };
    let doc = Word97 { pieces: vec![("Letter\r", true)], ..Word97::default() }.build();
    let r = place(&mut s, &doc).unwrap();
    assert_eq!(r["format"], "doc");
    let unrelated = compound_file(&[("WordDocumentSuffix", &utf16("WordDocument", true))]);
    let e = place(&mut s, &unrelated).unwrap_err().to_string();
    assert!(e.contains("not a format VectorCraft reads"), "{e}");
}

#[test]
fn malformed_doc_fails_cleanly() {
    let mut s = session();
    let place = |s: &mut Session, name: &str, bytes: &[u8]| {
        s.execute("file.place", &json!({"name": name, "dataBase64": vectorcraft_format::base64_encode(bytes)})).map_err(|e| e.to_string())
    };
    let words = || Word97 { pieces: vec![("words\r", true)], ..Word97::default() };
    let e = place(&mut s, "a.doc", b"Plain words, not a compound file").unwrap_err();
    assert!(e.contains("not a format VectorCraft reads"), "{e}");
    // An RTF file named `.doc` is still placed as RTF.
    let r = place(&mut s, "a.doc", br"{\rtf1 Rich}").unwrap();
    assert_eq!((r["format"].as_str(), placed(&s, &r).0.as_str()), (Some("rtf"), "Rich"));
    let e = place(&mut s, "a.doc", &compound_file(&[("Other", b"x")])).unwrap_err();
    assert!(e.contains("no WordDocument stream"), "{e}");
    let e = place(&mut s, "a.bin", &compound_file(&[("Other", b"x")])).unwrap_err();
    assert!(e.contains("not a format VectorCraft reads"), "a compound file of something else isn't read as a Word document: {e}");
    let e = place(&mut s, "a.doc", &[&[0xD0, 0xCF, 0x11, 0xE0, 0xA1, 0xB1, 0x1A, 0xE1][..], &[0; 600]].concat()).unwrap_err();
    assert!(e.contains("compound file structure is damaged"), "{e}");
    let e = place(&mut s, "a.doc", &compound_file(&[("WordDocument", &[0; 900])])).unwrap_err();
    assert!(e.contains("doesn't start with a file information block"), "{e}");
    // A WordDocument stream whose directory entry gives one byte more than 64 MB is refused from that length, before
    // any of it is read. The stream length is at byte 120 of the entry, which starts with the stream's name.
    let mut large = compound_file(&[("WordDocument", &[0; 4096])]);
    let name = utf16("WordDocument", true);
    let entry = large.windows(name.len()).position(|w| w == name).unwrap();
    large[entry + 120..entry + 128].copy_from_slice(&((64u64 << 20) + 1).to_le_bytes());
    let e = place(&mut s, "a.doc", &large).unwrap_err();
    assert!(e.contains("too large to place (its WordDocument stream holds more than 64 MB)"), "{e}");
    let e = place(&mut s, "a.doc", &Word97 { nfib: 0x0065, ..words() }.build()).unwrap_err();
    assert!(e.contains("Word 6.0 or Word 95"), "{e}");
    let e = place(&mut s, "a.doc", &Word97 { flags: 0x0100, ..words() }.build()).unwrap_err();
    assert!(e.contains("encrypted"), "{e}");
    let e = place(&mut s, "a.doc", &Word97 { ccp_extra: 3, ..words() }.build()).unwrap_err();
    assert!(e.contains("doesn't cover its text"), "{e}");
    // A piece stored past the end of the WordDocument stream.
    let far = [&0u32.to_le_bytes()[..], &6u32.to_le_bytes(), &[0, 0], &0x00FF_0000u32.to_le_bytes(), &[0, 0]].concat();
    let clx = [&[0x02][..], &(far.len() as u32).to_le_bytes(), &far].concat();
    let e = place(&mut s, "a.doc", &Word97 { clx: Some(clx), ..words() }.build()).unwrap_err();
    assert!(e.contains("lies outside its WordDocument stream"), "{e}");
    // A piece table shorter than its size, and a list of piece properties shorter than its own.
    for clx in [vec![0x02, 0xFF, 0xFF, 0, 0], vec![0x01, 0x10, 0, 0x35, 0x08, 1]] {
        let e = place(&mut s, "a.doc", &Word97 { flags: 0x0004, clx: Some(clx), ..words() }.build()).unwrap_err();
        assert!(e.contains("piece table is damaged"), "{e}");
    }
    let e = place(&mut s, "a.doc", &Word97 { pieces: vec![("\r\r", true)], ..Word97::default() }.build()).unwrap_err();
    assert!(e.contains("no text to place"), "{e}");
    // 16-bit text with half of a surrogate pair is refused rather than placed with a stand-in.
    let e = place(&mut s, "a.doc", &Word97 { pieces: vec![("bad \u{FFFF} text\r", false)], ..Word97::default() }.build()).unwrap_err();
    assert!(e.contains("half of a UTF-16 surrogate pair"), "{e}");
    // A surrogate pair split between two pieces is one character.
    let r = place(&mut s, "a.doc", &Word97 { pieces: vec![("x\u{FFFF}", false), ("\u{FFFE}y\r", false)], ..Word97::default() }.build()).unwrap();
    assert_eq!(placed(&s, &r).0, "x\u{10200}y");
    // A field that ends without a result is left out, with its own warning.
    let r = place(&mut s, "a.doc", &Word97 { pieces: vec![("a\u{13} PAGE \u{15}b\r", true)], ..Word97::default() }.build()).unwrap();
    assert_eq!(placed(&s, &r).0, "ab");
    assert_eq!(r["warnings"], json!(["the Word document's fields without a result that could be read were left out"]));
    // One that never ends is no field.
    let r = place(&mut s, "a.doc", &Word97 { pieces: vec![("a\rb\u{13} PAGE c\r", true)], ..Word97::default() }.build()).unwrap();
    assert_eq!(placed(&s, &r).0, "a\nb PAGE c");
    assert_eq!(r["warnings"], json!([]));
    // A bin table whose file positions don't rise, and one that lists a property page twice.
    let e = place(&mut s, "a.doc", &Word97 { chpx_bin: Some(|b| b.swap(0, 1)), ..words() }.build()).unwrap_err();
    assert!(e.contains("properties are damaged"), "{e}");
    let twice = |b: &mut Vec<u32>| *b = vec![b[0], b[1], b[1] + 1, b[2], b[2]];
    let e = place(&mut s, "a.doc", &Word97 { chpx_bin: Some(twice), ..words() }.build()).unwrap_err();
    assert!(e.contains("properties are damaged"), "{e}");
    // Styles based on each other.
    let styles = vec![Some((1, 1, vec![], vec![])), Some((1, 0, vec![], vec![]))];
    let e = place(&mut s, "a.doc", &Word97 { styles, ..words() }.build()).unwrap_err();
    assert!(e.contains("style sheet is damaged"), "{e}");
    // A style sheet with fewer styles than its count, and one with 0x0FFE styles (`cstd` "MUST be
    // less than 0x0FFE", Stshif).
    let styles = vec![Some((1, 0x0FFF, vec![], vec![]))];
    let e = place(&mut s, "a.doc", &Word97 { styles, cstd: Some(2), ..words() }.build()).unwrap_err();
    assert!(e.contains("style sheet is damaged"), "{e}");
    let e = place(&mut s, "a.doc", &Word97 { styles: vec![None; 0x0FFE], ..words() }.build()).unwrap_err();
    assert!(e.contains("style sheet is damaged"), "{e}");
    let r = place(&mut s, "a.doc", &words().build()).unwrap();
    assert_eq!(placed(&s, &r).0, "words");
    assert_eq!(s.doc().unwrap().history.undo.len(), 5, "failed places leave no undo step");
}

#[test]
fn doc_property_runs_paragraphs_and_properties_read_are_limited() {
    let mut s = session();
    let place = |s: &mut Session, doc: &Word97| {
        s.execute("file.place", &json!({"name": "a.doc", "dataBase64": vectorcraft_format::base64_encode(&doc.build())})).map_err(|e| e.to_string())
    };
    // 100,001 hidden characters whose properties alternate between two lists that give the same
    // formatting: more than 100,000 runs of character properties, though the type placed is one run.
    let text: &'static str = format!("{}x\r", "a".repeat(100_001)).leak();
    let alternate = |cp: u32| match cp {
        100_001.. => vec![],
        cp if cp % 2 == 0 => prls(&[(0x083C, &[1])]),
        _ => prls(&[(0x083C, &[1]), (0x0835, &[0])]),
    };
    let e = place(&mut s, &Word97 { pieces: vec![(text, true)], chpx_fn: Some(alternate), ..Word97::default() }).unwrap_err();
    assert!(e.contains("more than 100000 runs of character or paragraph properties"), "{e}");
    // More than 100,000 paragraphs that are hidden, deleted or in a field's instructions.
    let marks = "\r".repeat(100_001);
    for (text, chpx) in [
        (format!("{marks}x\r"), vec![(0, 100_001, prls(&[(0x083C, &[1])]))]),
        (format!("{marks}x\r"), vec![(0, 100_001, prls(&[(0x0800, &[1])]))]),
        (format!("\u{13}{marks}\u{14}x\u{15}\r"), vec![]),
    ] {
        let e = place(&mut s, &Word97 { pieces: vec![(text.leak(), true)], chpx, ..Word97::default() }).unwrap_err();
        assert!(e.contains("at most 100000 paragraphs"), "{e}");
    }
    assert_eq!(s.doc().unwrap().history.undo.len(), 0, "failed places leave no undo step");
    // 270 character styles of 64,800 bytes of properties each: more than 16 MB, which a file that long
    // may have while there is the memory for them.
    let filler = prls(&[(0x0835, &[0])]).repeat(21_600);
    let styles = (0..270).map(|_| Some((2, 0x0FFF, vec![], filler.clone()))).collect();
    let styled = Word97 { pieces: vec![("words\r", true)], styles, ..Word97::default() };
    let refused = with_free(Some(0), None, || place(&mut s, &styled)).unwrap_err();
    assert_eq!(refused, SourceError::Memory.to_string());
    assert_eq!(s.doc().unwrap().history.undo.len(), 0, "a refused place leaves no undo step");
    with_free(Some(1 << 40), None, || place(&mut s, &styled)).unwrap();
    assert_eq!(s.doc().unwrap().history.undo.len(), 1);
}

#[test]
fn place_reads_what_open_reads_and_text_files() {
    use cmd::fileio::{DOC_EXTS, DOCX_EXTS, OPEN_EXTS, PLACE_EXTS, RTF_EXTS, TEXT_EXTS};
    assert_eq!(PLACE_EXTS, [OPEN_EXTS, TEXT_EXTS, RTF_EXTS, DOCX_EXTS, DOC_EXTS].concat());
    let filters: Vec<_> = cmd::fileio::place_filters().collect();
    assert_eq!(filters.first(), Some(&("All placeable files", cmd::fileio::place_exts())));
    // File › Open lists them in "All readable files", after the formats it reads, and both dialogs
    // in filters of their own, sorted among the format filters; the documents File › Open reads
    // (Batch's source files, `openExtensions`) leave them out.
    let open: Vec<_> = cmd::fileio::open_filters().collect();
    assert_eq!(open[0].0, "All readable files");
    assert!(open[0].1.starts_with(cmd::fileio::place_exts()), "{:?}", open[0].1);
    for filters in [&filters, &open] {
        let at = |label: &str| filters.iter().position(|f| f.0 == label).unwrap_or_else(|| panic!("no {label} filter: {filters:?}"));
        assert_eq!((filters[at("Text")].1, filters[at("RTF")].1, filters[at("Word")].1), (TEXT_EXTS, RTF_EXTS, &["docx", "doc"][..]));
        assert!(at("PSD") < at("RTF") && at("RTF") < at("SVG"), "{filters:?}");
        assert!(at("Targa") < at("Text") && at("Text") < at("TIFF") && at("WMF") < at("Word"), "{filters:?}");
    }
    assert!(!cmd::fileio::open_extensions().iter().any(|e| ["txt", "rtf", "docx", "doc"].contains(e)));
}

fn open_text(s: &mut Session, name: &str, bytes: &[u8], extra: Value) -> crate::Result<Value> {
    let mut p = json!({"name": name, "dataBase64": vectorcraft_format::base64_encode(bytes)});
    if let (Some(o), Value::Object(e)) = (p.as_object_mut(), extra) {
        o.extend(e);
    }
    s.execute("document.open", &p)
}

/// The opened document's one object: its text and frame bounds.
fn opened_text(s: &Session) -> (String, Rect) {
    let st = s.doc().unwrap();
    let layer = &st.doc.layers[0];
    let [n] = layer.children().map_or(&[][..], Vec::as_slice) else { panic!("one object on the first layer: {:?}", layer.children()) };
    let NodeKind::Text(t) = &n.kind else { panic!("not type: {:?}", n.kind) };
    assert!(matches!(t.kind, TextKind::Area { .. }), "area type");
    (t.plain_text(), n.geometric_bounds().unwrap())
}

/// File › Open of a text file makes a new letter-size document whose text, read with the Text
/// Import Options given, is area type 36 pt inside the artboard; it has no path, so Save asks for a
/// name, and nothing to undo.
#[test]
fn open_makes_a_new_document_of_a_text_file_with_its_options() {
    let mut s = Session::new();
    let text = b"Caf\xE9 au lait,\r\nplease.\r\n\r\nThanks";
    let opts = json!({"text": {"characterSet": "cyrillic", "removeLineReturns": true, "removeParagraphReturns": true}});
    let r = open_text(&mut s, "order.txt", text, opts).unwrap();
    assert_eq!((r["format"].as_str(), r["title"].as_str()), (Some("txt"), Some("order.txt")));
    let (body, frame) = opened_text(&s);
    assert_eq!(body, "Cafй au lait, please.\nThanks", "decoded as Cyrillic, lines joined, blank lines dropped");
    assert!(close(frame, Rect::new(36.0, 36.0, 576.0, 756.0)), "a letter page less a 36 pt margin: {frame:?}");
    let st = s.doc().unwrap();
    assert_eq!(st.doc.artboards.iter().map(|a| a.rect).collect::<Vec<_>>(), [Rect::new(0.0, 0.0, 612.0, 792.0)]);
    assert_eq!((st.path.as_deref(), st.history.undo.len()), (None, 0));
    // Without options each line is a paragraph, read as UTF-8.
    open_text(&mut s, "order.txt", "Café\r\nau lait".as_bytes(), json!({})).unwrap();
    assert_eq!(opened_text(&s).0, "Café\nau lait");
    assert_eq!(s.documents().len(), 2, "each open is a document of its own");
}

#[test]
fn a_doc_extension_still_allows_rtf_and_docx_content() {
    let mut s = Session::new();
    let r = open_text(&mut s, "letter.doc", LETTER_RTF.as_bytes(), json!({})).unwrap();
    assert_eq!(r["format"], "rtf");
    let body = "<w:p><w:r><w:t>Minutes</w:t></w:r></w:p>";
    let r = open_text(&mut s, "minutes.doc", &docx(body, STYLES), json!({})).unwrap();
    assert_eq!(r["format"], "docx");
    assert_eq!(opened_text(&s).0, "Minutes");
}

#[test]
fn open_makes_a_new_document_of_an_rtf_or_word_file() {
    let mut s = Session::new();
    let r = open_text(&mut s, "letter.rtf", LETTER_RTF.as_bytes(), json!({})).unwrap();
    assert_eq!(r["format"], "rtf");
    assert_eq!(opened_text(&s).0, "Plain and bold words2.\nCentered café");
    let body = r#"<w:p><w:r><w:t>Minutes</w:t></w:r></w:p><w:p><w:r><w:rPr><w:b/></w:rPr><w:t>Agreed</w:t></w:r></w:p>"#;
    let r = open_text(&mut s, "minutes.docx", &docx(body, STYLES), json!({})).unwrap();
    assert_eq!(r["format"], "docx");
    assert_eq!(opened_text(&s).0, "Minutes\nAgreed");
    let doc = Word97 { pieces: vec![("Old memo\r", true)], ..Word97::default() }.build();
    let r = open_text(&mut s, "memo.doc", &doc, json!({})).unwrap();
    assert_eq!(r["format"], "doc");
    assert_eq!(opened_text(&s).0, "Old memo");
}

/// Text, RTF and Word files on disk open as from memory, each through the reader of its format,
/// which reads only the parts of a Word document that are placed.
#[test]
fn text_files_on_disk_open_as_from_memory() {
    use vectorcraft_doc::cancel::{CancelToken, ProgressSink, scope};
    use vectorcraft_doc::source::READ_STEP;

    const UNUSED: usize = 1 << 20;
    let main = format!(r#"<w:document xmlns:w="{W_NS}"><w:body><w:p><w:r><w:t>Minutes</w:t></w:r></w:p></w:body></w:document>"#);
    let docx = vectorcraft_zip::store(&[("word/embeddings/unused.bin", vec![7; UNUSED]), ("word/document.xml", main.into_bytes())]).unwrap();
    let doc = Word97 { pieces: vec![("Old memo\r", true)], ..Word97::default() }.build();
    let files = [
        ("notes.txt", "txt", b"one\r\ntwo".to_vec()),
        ("letter.rtf", "rtf", LETTER_RTF.as_bytes().to_vec()),
        ("minutes.docx", "docx", docx),
        ("memo.doc", "doc", doc),
        ("renamed.doc", "rtf", LETTER_RTF.as_bytes().to_vec()),
    ];
    let dir = vectorcraft_testkit::TempDir::new("open-text");
    for (name, format, bytes) in files {
        let path = dir.join(name);
        std::fs::write(&path, &bytes).unwrap();
        assert!(cmd::fileio::opens_in_parts(name, &bytes, &Value::Null), "{name}");
        let mut memory = Session::new();
        open_text(&mut memory, name, &bytes, json!({})).unwrap();
        let reports = std::rc::Rc::new(std::cell::RefCell::new(vec![]));
        let reported = std::rc::Rc::clone(&reports);
        let sink: ProgressSink = std::rc::Rc::new(move |done, _, what| {
            if what == READ_STEP {
                reported.borrow_mut().push(done);
            }
        });
        let mut disk = Session::new();
        let r = scope(&CancelToken::new(), Some(sink), || disk.execute("document.open", &json!({"path": path.to_string_lossy()}))).unwrap();
        assert_eq!(r["format"], format, "{name}");
        assert_eq!(opened_text(&disk), opened_text(&memory), "{name}");
        // The last report says that the read is at its end, whatever was left out.
        let reports = reports.take();
        let Some((end, parts)) = reports.split_last() else { panic!("{name}: no part was read") };
        assert_eq!(*end, bytes.len() as u64, "{name}");
        let read = parts.iter().copied().max().unwrap_or(0);
        assert!(read < UNUSED as u64 / 2, "{name}: {read} bytes were read");
    }

    // The options of a text file apply to one on disk too.
    let mut s = Session::new();
    let path = dir.join("notes.txt").to_string_lossy().into_owned();
    s.execute("document.open", &json!({"path": path, "text": {"removeLineReturns": true}})).unwrap();
    assert_eq!(opened_text(&s).0, "one two");
}

/// A file without text, bad Text Import Options and a damaged file open nothing.
#[test]
fn text_files_that_cant_be_read_open_no_document() {
    let mut s = Session::new();
    let e = open_text(&mut s, "blank.txt", b" \r\n\t\r\n", json!({})).unwrap_err().to_string();
    assert!(e.contains("`blank.txt` has no text to open"), "{e}");
    let e = open_text(&mut s, "notes.txt", b"words", json!({"text": {"characterSet": "klingon"}})).unwrap_err().to_string();
    assert!(e.contains("text.characterSet `klingon`"), "{e}");
    assert!(open_text(&mut s, "broken.docx", b"PK\x03\x04 not a package", json!({})).is_err());
    assert!(open_text(&mut s, "plain.rtf", b"Plain words, not RTF", json!({})).is_err(), "an .rtf file that isn't RTF");
    let e = open_text(&mut s, "broken.rtf", br"{\rtf1 unclosed {\b group", json!({})).unwrap_err().to_string();
    assert!(e.contains("`broken.rtf` is damaged"), "a truncated RTF file: {e}");
    assert_eq!(s.documents().len(), 0);
    open_text(&mut s, "escaped.rtf", br"{\rtf1 a \{ brace \} and \\ slash}", json!({})).unwrap();
    assert_eq!(s.documents().len(), 1, "escaped braces don't count as groups");
}

/// A file whose content is a format File › Open reads (a PDF file) opens as that format even when
/// it is named `.txt`, as it did before text files opened.
#[test]
fn a_pdf_named_txt_opens_as_a_pdf() {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 100, "height": 80})).unwrap();
    s.execute("shape.rectangle", &json!({"x": 10, "y": 10, "width": 40, "height": 30})).unwrap();
    let pdf = s.execute("document.exportPdf", &json!({})).unwrap();
    let pdf = vectorcraft_format::base64_decode(pdf["dataBase64"].as_str().expect("dataBase64")).unwrap();
    assert!(pdf.starts_with(b"%PDF"));
    let r = open_text(&mut s, "drawing.txt", &pdf, json!({})).unwrap();
    assert_eq!(r["format"], "pdf", "{r}");
    let st = s.doc().unwrap();
    assert!(!st.doc.layers.iter().flat_map(|l| l.children().into_iter().flatten()).any(|n| matches!(n.kind, NodeKind::Text(_))), "no text");
    assert!(!cmd::place::opens_as_text("drawing.txt", &pdf), "File › Open asks no Text Import Options for it");
    // Text that only looks like the start of a drawing is still text.
    open_text(&mut s, "notes.txt", b"<svg is the opening tag", json!({})).unwrap();
    assert_eq!(opened_text(&s).0, "<svg is the opening tag");
    open_text(&mut s, "notes.txt", b"%PDF is the marker to look for", json!({})).unwrap();
    assert_eq!(opened_text(&s).0, "%PDF is the marker to look for");
    open_text(&mut s, "notes.txt", b"%PDF-1 is the prefix to look for", json!({})).unwrap();
    assert_eq!(opened_text(&s).0, "%PDF-1 is the prefix to look for");
}
