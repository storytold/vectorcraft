//! Untrusted text files placed with File → Place never crash: any bytes, with any Text Import
//! Options, place as area type or fail with an error, and so do hostile RTF files, Word documents
//! and Word 97-2003 documents, including ones whose compound file container is damaged.
//!
//! `PROPTEST_CASES=20000 cargo test -p vectorcraft-engine --test text_import_fuzz` runs a deeper search.
// Integration tests: unwrapping and panicking on failure is fine here, unlike in shipped code (AGENTS.md › Robustness).
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use proptest::prelude::*;
use serde_json::json;
use vectorcraft_testkit::catch_quiet;

proptest! {
    #![proptest_config(ProptestConfig { cases: 64, failure_persistence: None, ..ProptestConfig::default() })]

    #[test]
    fn any_bytes_place_as_text_without_panics(
        bytes in prop::collection::vec(prop_oneof![any::<u8>(), Just(b'\r'), Just(b'\n'), Just(b' ')], 0..400),
        bom in prop::sample::select(vec![&b""[..], b"\xEF\xBB\xBF", b"\xFF\xFE", b"\xFE\xFF"]),
        set in prop::sample::select(vec![
            "unicode", "ansi", "shiftJis", "gb2312", "chineseBig5", "cyrillic", "gb18030", "greek", "turkish", "baltic", "centralEuropean",
        ]),
        mac in any::<bool>(),
        lines in any::<bool>(),
        paras in any::<bool>(),
        spaces in prop::option::of(0u64..8),
    ) {
        // Exercise import/options/thumbnails with bundled fonts, independently of host font collections.
        // Font lookup and fallback have dedicated tests in vectorcraft-text.
        vectorcraft_text::FontDb::global().set_system_fallback(false);
        let data = [bom, &bytes[..]].concat();
        let r = catch_quiet(|| {
            let mut s = vectorcraft_engine::Session::new();
            s.execute("file.new", &json!({"width": 100, "height": 100})).unwrap();
            let text = json!({
                "characterSet": set,
                "platform": if mac { "mac" } else { "windows" },
                "removeLineReturns": lines,
                "removeParagraphReturns": paras,
                "replaceSpaces": spaces,
            });
            let p = json!({"name": "fuzz.txt", "dataBase64": vectorcraft_format::base64_encode(&data), "text": text, "thumbnail": 8});
            let _ = no_panic(s.execute("file.place.info", &p));
            let _ = no_panic(s.execute("file.place", &p));
        });
        prop_assert!(r.is_ok(), "panicked: {:?}", r.err());
    }

    #[test]
    fn any_rtf_places_without_panics(
        lists in prop_oneof![3 => Just(vec![]), 2 => arb_rtf_lists()],
        rows in prop::collection::vec(arb_rtf_row(), 0..8),
        tokens in prop::collection::vec(arb_rtf_token(), 0..200),
        name in prop::sample::select(vec!["fuzz.rtf", "fuzz.doc"]),
    ) {
        vectorcraft_text::FontDb::global().set_system_fallback(false);
        let data = [&b"{\\rtf1"[..], &lists, &rows.concat(), &tokens.concat()].concat();
        let r = catch_quiet(|| {
            let mut s = vectorcraft_engine::Session::new();
            s.execute("file.new", &json!({"width": 100, "height": 100})).unwrap();
            let p = json!({"name": name, "dataBase64": vectorcraft_format::base64_encode(&data), "thumbnail": 8});
            let _ = no_panic(s.execute("file.place.info", &p));
            let _ = no_panic(s.execute("file.place", &p));
        });
        prop_assert!(r.is_ok(), "panicked: {:?}", r.err());
    }

    #[test]
    fn any_docx_places_without_panics(
        body in prop_oneof![1 => prop::collection::vec(arb_docx_token(), 0..120), 3 => prop::collection::vec(arb_docx_paragraph(), 0..12)],
        styles in prop_oneof![1 => prop::collection::vec(arb_docx_token(), 0..40), 3 => prop::collection::vec(arb_docx_style(), 0..6)],
        numbering in prop_oneof![1 => prop::collection::vec(arb_docx_token(), 0..40), 6 => prop::collection::vec(arb_docx_list(), 0..4)],
        footnotes in arb_docx_notes("footnote"),
        endnotes in arb_docx_notes("endnote"),
        (note_settings, note_sections) in (arb_docx_note_numbers(), prop::collection::vec((arb_docx_note_mark(), arb_docx_note_numbers()), 0..4)),
        (sections, header, footer, settings) in arb_docx_headers(),
        (bullets, background, theme_fill) in arb_docx_bullets(),
        changes in prop_oneof![
            3 => Just(vec![]),
            1 => prop::collection::vec((any::<prop::sample::Index>(), any::<u8>()), 1..3),
        ],
        name in prop::sample::select(vec!["fuzz.docx", "fuzz.bin"]),
    ) {
        vectorcraft_text::FontDb::global().set_system_fallback(false);
        let w = "xmlns:w=\"http://schemas.openxmlformats.org/wordprocessingml/2006/main\"";
        let note_sections: String = note_sections
            .iter()
            .map(|(mark, numbers)| format!("<w:p><w:pPr><w:sectPr>{numbers}</w:sectPr></w:pPr><w:r>{mark}</w:r></w:p>"))
            .collect();
        let body = body.concat();
        let document = format!("<w:document {w} {DOCX_PICTURE_NS}>{background}<w:body>{note_sections}{body}{sections}</w:body></w:document>");
        let document_rels = DOCX_PICTURE_RELS.replace("</Relationships>", &format!("{DOCX_HEADER_RELS}</Relationships>"));
        let theme_rels = DOCX_PICTURE_RELS.replace("media/", "../media/");
        let header = format!("<w:hdr {w} {DOCX_PICTURE_NS}>{header}</w:hdr>");
        let footer = format!("<w:ftr {w} {DOCX_PICTURE_NS}>{footer}</w:ftr>");
        let settings = format!("<w:settings {w}>{settings}{note_settings}</w:settings>");
        let styles = format!("<w:styles {w}>{}</w:styles>", styles.concat());
        let fonts = format!("<w:fonts {w}><w:font w:name=\"Marks\"><w:charset w:val=\"02\"/></w:font></w:fonts>");
        let numbering = format!("<w:numbering {w} {DOCX_PICTURE_NS}>{bullets}{}</w:numbering>", numbering.concat());
        let theme = format!(
            "<a:theme {DOCX_PICTURE_NS}><a:themeElements><a:fmtScheme><a:fillStyleLst><a:solidFill/>{theme_fill}</a:fillStyleLst>\
             <a:bgFillStyleLst>{theme_fill}</a:bgFillStyleLst></a:fmtScheme></a:themeElements></a:theme>"
        );
        let footnotes = format!("<w:footnotes {w} {DOCX_PICTURE_NS}>{footnotes}</w:footnotes>");
        let endnotes = format!("<w:endnotes {w} {DOCX_PICTURE_NS}>{endnotes}</w:endnotes>");
        let page = craft_geom::Rect::new(0.0, 0.0, 20.0, 10.0);
        let wmf = vectorcraft_metafile::export(&vectorcraft_doc::Document::new(20.0, 10.0), page, vectorcraft_metafile::Kind::Wmf).unwrap().bytes;
        let bmp = bmp();
        let mut wmz = flate2::write::GzEncoder::new(vec![], flate2::Compression::fast());
        std::io::Write::write_all(&mut wmz, &wmf).unwrap();
        let wmz = wmz.finish().unwrap();
        let files = [
            ("word/document.xml", document.as_bytes()),
            ("word/_rels/document.xml.rels", document_rels.as_bytes()),
            ("word/header1.xml", header.as_bytes()),
            ("word/_rels/header1.xml.rels", DOCX_PICTURE_RELS.as_bytes()),
            ("word/footer1.xml", footer.as_bytes()),
            ("word/settings.xml", settings.as_bytes()),
            ("word/styles.xml", styles.as_bytes()),
            ("word/numbering.xml", numbering.as_bytes()),
            ("word/fontTable.xml", fonts.as_bytes()),
            ("word/_rels/numbering.xml.rels", DOCX_PICTURE_RELS.as_bytes()),
            ("word/theme/theme1.xml", theme.as_bytes()),
            ("word/theme/_rels/theme1.xml.rels", theme_rels.as_bytes()),
            ("word/footnotes.xml", footnotes.as_bytes()),
            ("word/_rels/footnotes.xml.rels", DOCX_PICTURE_RELS.as_bytes()),
            ("word/endnotes.xml", endnotes.as_bytes()),
            ("word/media/image1.bmp", bmp.as_slice()),
            ("word/media/image2.wmf", wmf.as_slice()),
            ("word/media/image4.wmz", wmz.as_slice()),
        ];
        let mut data = vectorcraft_engine::cmd::fileio::zip::store(&files).unwrap();
        // A changed byte anywhere: in a header, a size, the directory, the XML or a picture.
        for (at, byte) in changes {
            let i = at.index(data.len());
            data[i] = byte;
        }
        let r = catch_quiet(|| {
            let mut s = vectorcraft_engine::Session::new();
            s.execute("file.new", &json!({"width": 100, "height": 100})).unwrap();
            let p = json!({"name": name, "dataBase64": vectorcraft_format::base64_encode(&data), "thumbnail": 8});
            let _ = no_panic(s.execute("file.place.info", &p));
            let _ = no_panic(s.execute("file.place", &p));
        });
        prop_assert!(r.is_ok(), "panicked: {:?}", r.err());
    }

    #[test]
    fn any_doc_places_without_panics(
        text in prop::collection::vec(prop::sample::select(DOC_CHARS.chars().collect::<Vec<_>>()), 1..60),
        compressed in any::<bool>(),
        chpx in arb_grpprl(),
        papx in arb_grpprl(),
        // The piece's properties: any Prm, or one that names a list of the Clx or the one past them.
        (prm, prcs) in (prop_oneof![any::<u16>(), (0u16..4).prop_map(|i| i * 2 + 1)], prop::collection::vec(arb_grpprl(), 0..4)),
        istd in 0u16..4,
        stsh in prop_oneof![1 => prop::collection::vec(any::<u8>(), 0..120), 3 => arb_stsh()],
        ffn in prop::collection::vec(any::<u8>(), 0..80),
        boxes in prop::option::of(arb_text_boxes()),
        notes in prop::option::of(arb_notes()),
        headers in prop::option::of(arb_headers()),
        changes in prop_oneof![
            3 => Just(vec![]),
            1 => prop::collection::vec((any::<bool>(), any::<prop::sample::Index>(), any::<u8>()), 1..4),
        ],
        (pictures, drawing) in (prop_oneof![1 => Just(vec![]), 3 => arb_doc_picture()], prop::option::of(arb_doc_drawing())),
        name in prop::sample::select(vec!["fuzz.doc", "fuzz.bin"]),
    ) {
        vectorcraft_text::FontDb::global().set_system_fallback(false);
        let text: String = text.into_iter().collect();
        let (mut wd, mut table) = word97((&text, compressed, prm), &prcs, &chpx, istd, &papx, &stsh, &ffn);
        if let Some(boxes) = &boxes {
            boxes.add(&mut wd, &mut table, text.encode_utf16().count());
        }
        if let Some(drawing) = &drawing {
            drawing.add(&mut wd, &mut table, &text, boxes.is_none());
        }
        // Before the notes, which take their characters from what is left of the main text.
        if let Some(headers) = &headers {
            headers.add(&mut wd, &mut table);
        }
        if let Some(notes) = &notes {
            let main: Vec<u16> = text.encode_utf16().collect();
            notes.add(&mut wd, &mut table, &main);
        }
        // A changed byte anywhere in either stream: in the FIB, the text, a property page or a
        // table.
        for (in_table, at, byte) in changes {
            let stream = if in_table { &mut table } else { &mut wd };
            let i = at.index(stream.len());
            stream[i] = byte;
        }
        let data = compound_file(&wd, &table, &pictures, cfb::Version::V4);
        let r = catch_quiet(|| {
            let mut s = vectorcraft_engine::Session::new();
            s.execute("file.new", &json!({"width": 100, "height": 100})).unwrap();
            let p = json!({"name": name, "dataBase64": vectorcraft_format::base64_encode(&data), "thumbnail": 8});
            let _ = no_panic(s.execute("file.place.info", &p));
            let _ = no_panic(s.execute("file.place", &p));
        });
        prop_assert!(r.is_ok(), "panicked: {:?}", r.err());
    }

    #[test]
    fn any_damaged_doc_container_places_without_panics(
        text in prop::collection::vec(prop::sample::select(DOC_CHARS.chars().collect::<Vec<_>>()), 1..60),
        compressed in any::<bool>(),
        v3 in any::<bool>(),
        large in any::<bool>(),
        damage in prop::collection::vec(arb_cfb_damage(), 1..4),
        name in prop::sample::select(vec!["fuzz.doc", "fuzz.bin"]),
    ) {
        vectorcraft_text::FontDb::global().set_system_fallback(false);
        // A letter first, so that the undamaged document has text to place.
        let text: String = std::iter::once('a').chain(text).collect();
        let (mut wd, table) = word97((&text, compressed, 0), &[], &[], 0, &[], &[], &[]);
        // Past the mini stream cutoff (4,096 bytes) the WordDocument stream is kept in sectors the
        // FAT chains; below it, both streams are kept in the mini stream the mini FAT chains.
        if large {
            wd.resize(9000, 0);
        }
        let mut data = compound_file(&wd, &table, &[], if v3 { cfb::Version::V3 } else { cfb::Version::V4 });
        let mut s = vectorcraft_engine::Session::new();
        s.execute("file.new", &json!({"width": 100, "height": 100})).unwrap();
        let p = json!({"name": "fuzz.doc", "dataBase64": vectorcraft_format::base64_encode(&data)});
        let placed = s.execute("file.place", &p);
        prop_assert!(placed.is_ok(), "the undamaged document doesn't place: {:?}", placed.err());
        let layout = CfbLayout::of(&data);
        for d in &damage {
            d.apply(&mut data, &layout);
        }
        let r = catch_quiet(|| {
            let mut s = vectorcraft_engine::Session::new();
            s.execute("file.new", &json!({"width": 100, "height": 100})).unwrap();
            let p = json!({"name": name, "dataBase64": vectorcraft_format::base64_encode(&data), "thumbnail": 8});
            let _ = no_panic(s.execute("file.place.info", &p));
            let _ = no_panic(s.execute("file.place", &p));
        });
        prop_assert!(r.is_ok(), "panicked: {:?}", r.err());
    }
}

/// `r`, after failing the case if the command panicked. The engine's guard reports a panic as
/// `EngineError::Internal`.
fn no_panic(r: Result<serde_json::Value, vectorcraft_engine::EngineError>) -> Result<serde_json::Value, vectorcraft_engine::EngineError> {
    if let Err(vectorcraft_engine::EngineError::Internal { cmd, msg }) = &r {
        panic!("{cmd} panicked: {msg}");
    }
    r
}

/// A compound file of `version` holding the WordDocument stream `wd`, the table stream `table` and,
/// unless it is empty, the Data stream `pictures`.
fn compound_file(wd: &[u8], table: &[u8], pictures: &[u8], version: cfb::Version) -> Vec<u8> {
    let mut cf = cfb::CompoundFile::create_with_version(version, std::io::Cursor::new(Vec::new())).unwrap();
    std::io::Write::write_all(&mut cf.create_stream("WordDocument").unwrap(), wd).unwrap();
    std::io::Write::write_all(&mut cf.create_stream("1Table").unwrap(), table).unwrap();
    if !pictures.is_empty() {
        std::io::Write::write_all(&mut cf.create_stream("Data").unwrap(), pictures).unwrap();
    }
    cf.flush().unwrap();
    cf.into_inner().into_inner()
}

/// The compound file header's fields (\[MS-CFB\] §2.2) a damage changes: their offset and width.
const CFB_HEADER: [(usize, usize); 17] = [
    (0, 4),  // signature
    (24, 2), // minor version
    (26, 2), // major version
    (28, 2), // byte order
    (30, 2), // sector shift
    (32, 2), // mini sector shift
    (40, 4), // directory sectors
    (44, 4), // FAT sectors
    (48, 4), // first directory sector
    (52, 4), // transaction signature
    (56, 4), // mini stream cutoff
    (60, 4), // first mini FAT sector
    (64, 4), // mini FAT sectors
    (68, 4), // first DIFAT sector
    (72, 4), // DIFAT sectors
    (76, 4), // DIFAT[0]
    (80, 4), // DIFAT[1]
];

/// A directory entry's fields (\[MS-CFB\] §2.6.1) a damage changes: their offset and width.
const CFB_ENTRY: [(usize, usize); 10] = [
    (0, 2),   // first character of the name
    (64, 2),  // name length
    (66, 1),  // object type
    (67, 1),  // color
    (68, 4),  // left sibling
    (72, 4),  // right sibling
    (76, 4),  // child
    (116, 4), // starting sector
    (120, 4), // stream size, low
    (124, 4), // stream size, high
];

/// Where an undamaged compound file keeps its directory, FAT and mini FAT.
struct CfbLayout {
    /// The bytes of one sector.
    sector: usize,
    /// The offsets of the first directory sector, the first FAT sector and the first mini FAT
    /// sector.
    directory: usize,
    fat: usize,
    mini_fat: usize,
}

impl CfbLayout {
    fn of(data: &[u8]) -> Self {
        let u32_at = |at: usize| u32::from_le_bytes(data[at..at + 4].try_into().unwrap()) as usize;
        let sector = 1 << u16::from_le_bytes(data[30..32].try_into().unwrap());
        let at = |n: usize| (n + 1) * sector;
        let layout = Self { sector, directory: at(u32_at(48)), fat: at(u32_at(76)), mini_fat: at(u32_at(60)) };
        // The root entry's name opens the directory, the FAT marks its own sector, and the mini FAT
        // has a sector.
        assert_eq!(&data[layout.directory..layout.directory + 4], b"R\0o\0");
        assert_eq!(u32_at(layout.fat + 4 * u32_at(76)), 0xFFFF_FFFD);
        assert!(u32_at(64) >= 1);
        layout
    }
}

/// A change to the container of a compound file rather than to the bytes of its streams.
#[derive(Clone, Debug)]
enum CfbDamage {
    /// A header field set to a value.
    Header(prop::sample::Index, u32),
    /// A field of one of the first directory sector's entries set to a value.
    Entry(prop::sample::Index, prop::sample::Index, u32),
    /// An entry of the first FAT sector (the next sector of a chain) set to a value.
    Fat(prop::sample::Index, u32),
    /// An entry of the first mini FAT sector set to a value.
    MiniFat(prop::sample::Index, u32),
    /// A byte anywhere set to a value.
    Byte(prop::sample::Index, u8),
    /// The file cut short.
    Truncate(prop::sample::Index),
}

impl CfbDamage {
    fn apply(&self, data: &mut Vec<u8>, layout: &CfbLayout) {
        let mut put = |at: usize, width: usize, value: u32| {
            if let Some(b) = data.get_mut(at..at + width) {
                b.copy_from_slice(&value.to_le_bytes()[..width]);
            }
        };
        match self {
            Self::Header(field, value) => {
                let (at, width) = CFB_HEADER[field.index(CFB_HEADER.len())];
                put(at, width, *value);
            }
            Self::Entry(entry, field, value) => {
                let (at, width) = CFB_ENTRY[field.index(CFB_ENTRY.len())];
                put(layout.directory + 128 * entry.index(layout.sector / 128) + at, width, *value);
            }
            Self::Fat(entry, value) => put(layout.fat + 4 * entry.index(layout.sector / 4), 4, *value),
            Self::MiniFat(entry, value) => put(layout.mini_fat + 4 * entry.index(layout.sector / 4), 4, *value),
            // A file cut to nothing has no byte to change and nothing to cut.
            Self::Byte(..) | Self::Truncate(_) if data.is_empty() => {}
            Self::Byte(at, value) => {
                let i = at.index(data.len());
                data[i] = *value;
            }
            Self::Truncate(at) => data.truncate(at.index(data.len())),
        }
    }
}

/// A sector number, size, count or shift: the special sector numbers (\[MS-CFB\] §2.1), small and
/// huge values, or any.
fn arb_cfb_value() -> impl Strategy<Value = u32> {
    prop_oneof![
        3 => prop::sample::select(vec![
            0,
            1,
            2,
            3,
            6,
            7,
            9,
            12,
            13,
            16,
            31,
            64,
            0x1000,
            0x1001,
            0x7FFF_FFFF,
            0xFFFF_FFFA,
            0xFFFF_FFFB,
            0xFFFF_FFFC,
            0xFFFF_FFFD,
            0xFFFF_FFFE,
            0xFFFF_FFFF,
        ]),
        1 => any::<u32>(),
    ]
}

/// A [`CfbDamage`].
fn arb_cfb_damage() -> impl Strategy<Value = CfbDamage> {
    let index = any::<prop::sample::Index>;
    prop_oneof![
        3 => (index(), arb_cfb_value()).prop_map(|(f, v)| CfbDamage::Header(f, v)),
        3 => (index(), index(), arb_cfb_value()).prop_map(|(e, f, v)| CfbDamage::Entry(e, f, v)),
        2 => (index(), arb_cfb_value()).prop_map(|(e, v)| CfbDamage::Fat(e, v)),
        2 => (index(), arb_cfb_value()).prop_map(|(e, v)| CfbDamage::MiniFat(e, v)),
        1 => (index(), any::<u8>()).prop_map(|(at, v)| CfbDamage::Byte(at, v)),
        1 => index().prop_map(CfbDamage::Truncate),
    ]
}

/// Characters of a Word document's text: letters, marks of paragraphs, cells and breaks, fields,
/// pictures, note references, hyphens and surrogate-free Unicode.
const DOC_CHARS: &str = "ab \r\u{2}\u{7}\u{B}\u{C}\u{13}\u{14}\u{15}\u{1}\u{8}\t\u{1E}\u{1F}(é“✓";

/// Character and paragraph properties: Prls the Word 97-2003 reader knows, with operands in and out
/// of range, and raw bytes.
fn arb_grpprl() -> impl Strategy<Value = Vec<u8>> {
    let prl = prop_oneof![
        prop::sample::select(vec![
            &[0x35, 0x08, 0x81][..],
            &[0x35, 0x08, 0x80],
            &[0x3C, 0x08, 0x01],
            &[0x00, 0x08, 0x01],
            &[0x01, 0x08, 0x01],
            &[0x55, 0x08, 0x01],
            // The picture at the start of the `Data` stream, ones elsewhere, and binary data.
            &[0x55, 0x08, 0x01, 0x03, 0x6A, 0x00, 0x00, 0x00, 0x00],
            &[0x55, 0x08, 0x01, 0x03, 0x6A, 0x44, 0x00, 0x00, 0x00],
            &[0x03, 0x6A, 0xFF, 0xFF, 0xFF, 0xFF],
            &[0x06, 0x08, 0x01],
            &[0x30, 0x4A, 0x0A, 0x00],
            &[0x30, 0x4A, 0xFF, 0xFF],
            &[0x33, 0x2A, 0x00],
            &[0x00, 0x46, 0x02, 0x00],
            &[0x00, 0x46, 0xFF, 0xFF],
            &[0x02, 0x26, 0x80],
            &[0x01, 0xC6, 0x09, 0x00, 0x00, 0x00, 0x01, 0x00, 0x02, 0x00, 0x00, 0x00],
            &[0x31, 0xCA, 0x07, 0x00, 0x0A, 0x00, 0x0A, 0x00, 0x02, 0x00],
            &[0x47, 0xCA, 0x03, 0x35, 0x08, 0x01],
            &[0x43, 0x4A, 0xFF, 0xFF],
            &[0x4F, 0x4A, 0x07, 0x00],
            &[0x09, 0x6A, 0x00, 0x00, 0x2A, 0xF0],
            &[0x09, 0x6A, 0xFF, 0xFF, 0x00, 0xD8],
            &[0x42, 0x2A, 0x63],
            &[0x70, 0x68, 1, 2, 3, 0xFF],
            &[0x45, 0x48, 0x00, 0x80],
            &[0x03, 0x24, 0x09],
            &[0x61, 0x24, 0x08],
            &[0x17, 0x24, 0x01],
            &[0x4B, 0x24, 0x01],
            &[0x41, 0x24, 0x01],
            &[0x0F, 0x84, 0x00, 0x80],
            &[0x13, 0xA4, 0xFF, 0xFF],
            &[0x08, 0xD6, 0xFF, 0xFF],
            // Paragraphs in tables, how deep, and the cells of their rows, merged down and across.
            &[0x16, 0x24, 0x01],
            &[0x4C, 0x24, 0x01],
            &[0x49, 0x66, 0x02, 0x00, 0x00, 0x00],
            &[0x4A, 0x66, 0xFF, 0xFF, 0xFF, 0x7F],
            &[0x08, 0xD6, 0x08, 0x00, 0x02, 0x00, 0x00, 0x00, 0x80, 0xFF, 0x7F],
            &[0x21, 0x76, 0x00, 0x01, 0xE8, 0x03],
            &[0x21, 0x76, 0x01, 0xFF, 0xFF, 0xFF],
            &[0x22, 0x56, 0x00, 0x01],
            &[0x23, 0x76, 0x00, 0x02, 0xFF, 0x7F],
            &[0x24, 0x56, 0x00, 0x02],
            &[0x25, 0x56, 0x02, 0x01],
            &[0x2B, 0xD6, 0x02, 0x00, 0x03],
            &[0x2B, 0xD6, 0x02, 0x00, 0x01],
            &[0x15, 0xC6, 0xFF, 0x7F],
            &[0x2A, 0xC6, 0xFF],
        ])
        .prop_map(<[u8]>::to_vec),
        prop::collection::vec(any::<u8>(), 0..4),
    ];
    prop::collection::vec(prl, 0..6).prop_map(|p| p.concat())
}

/// A style sheet of up to four styles (paragraph or character, based on another or none) with
/// properties of [`arb_grpprl`], or empty slots.
fn arb_stsh() -> impl Strategy<Value = Vec<u8>> {
    let style = prop::option::of((1u16..3, prop_oneof![Just(0x0FFFu16), 0u16..5], arb_grpprl(), arb_grpprl()));
    prop::collection::vec(style, 0..5).prop_map(|styles| {
        let words = |v: &[u16]| v.iter().flat_map(|w| w.to_le_bytes()).collect::<Vec<u8>>();
        let mut stsh = words(&[18, styles.len() as u16, 10, 1, 0, 15, 0, 0, 0, 0]);
        for s in styles {
            let Some((stk, base, papx, chpx)) = s else {
                stsh.extend([0, 0]);
                continue;
            };
            let upx = |b: Vec<u8>| [words(&[b.len() as u16]), b.clone(), vec![0; b.len() % 2]].concat();
            let (cupx, grlpupx) = if stk == 1 { (2, [upx([vec![0, 0], papx].concat()), upx(chpx)].concat()) } else { (1, upx(chpx)) };
            let mut std = words(&[0x0FFE, stk | (base << 4), cupx | (0x0FFF << 4), 0, 0, 1, u16::from(b'S'), 0]);
            std.extend(grlpupx);
            stsh.extend((std.len() as u16).to_le_bytes());
            stsh.extend(std);
        }
        stsh
    })
}

/// The WordDocument and table streams of a Word 97-2003 document last saved with fast save whose
/// main text is one piece (its text, whether it is compressed, and its Prm), with the lists of
/// piece properties `prcs`, one page of character properties `chpx` and one of paragraph properties
/// `papx` of style `istd` covering it, and the style sheet `stsh` and font table `ffn`.
fn word97(
    (text, compressed, prm): (&str, bool, u16),
    prcs: &[Vec<u8>],
    chpx: &[u8],
    istd: u16,
    papx: &[u8],
    stsh: &[u8],
    ffn: &[u8],
) -> (Vec<u8>, Vec<u8>) {
    let mut wd = vec![0u8; 1024];
    let at = wd.len() as u32;
    if compressed {
        wd.extend(text.chars().map(|c| if c == '“' { 0x93 } else { u32::from(c).min(0xFF) as u8 }));
    } else {
        wd.extend(text.encode_utf16().flat_map(u16::to_le_bytes));
    }
    let ccp = text.encode_utf16().count() as u32;
    let end = wd.len() as u32;
    // One page each: a run of every character, its properties near the page's end.
    let page = |props: Vec<u8>, papx: bool| {
        let mut p = vec![0u8; 512];
        p[0..4].copy_from_slice(&at.to_le_bytes());
        p[4..8].copy_from_slice(&end.to_le_bytes());
        let blob = if papx { [vec![0, (props.len() / 2) as u8], props].concat() } else { [vec![props.len() as u8], props].concat() };
        let top = (511 - blob.len().min(400)) & !1;
        let n = blob.len().min(511 - top);
        p[top..top + n].copy_from_slice(&blob[..n]);
        p[8] = (top / 2) as u8;
        p[511] = 1;
        p
    };
    let papx_props = [istd.to_le_bytes().to_vec(), papx.to_vec(), vec![0; papx.len() % 2]].concat();
    wd.resize(wd.len().div_ceil(512) * 512, 0);
    let chpx_page = (wd.len() / 512) as u32;
    wd.extend(page(chpx.iter().copied().take(200).collect(), false));
    wd.extend(page(papx_props.into_iter().take(400).collect(), true));
    let bte = |pn: u32| [at, end, pn].into_iter().flat_map(u32::to_le_bytes).collect::<Vec<u8>>();
    let fc = if compressed { (at * 2) | 0x4000_0000 } else { at };
    let plc = [&0u32.to_le_bytes()[..], &ccp.to_le_bytes(), &[0, 0], &fc.to_le_bytes(), &prm.to_le_bytes()].concat();
    let prcs: Vec<u8> = prcs.iter().flat_map(|p| [&[0x01][..], &(p.len() as u16).to_le_bytes(), p].concat()).collect();
    let clx = [&prcs[..], &[0x02], &(plc.len() as u32).to_le_bytes(), &plc].concat();
    let mut table = vec![];
    let mut pairs = vec![(0u32, 0u32); 0x5D];
    for (index, part) in [(1, stsh.to_vec()), (12, bte(chpx_page)), (13, bte(chpx_page + 1)), (15, ffn.to_vec()), (33, clx)] {
        pairs[index] = (table.len() as u32, part.len() as u32);
        table.extend(part);
    }
    let words = |v: &[u16]| v.iter().flat_map(|w| w.to_le_bytes()).collect::<Vec<u8>>();
    let mut put = |at: usize, bytes: &[u8]| wd[at..at + bytes.len()].copy_from_slice(bytes);
    put(0, &words(&[0xA5EC, 0x00C1]));
    // fWhichTblStm, fComplex and one fast save (cQuickSaves).
    put(10, &words(&[0x0214, 0x00BF]));
    put(32, &words(&[14]));
    put(62, &words(&[22]));
    put(76, &ccp.to_le_bytes());
    put(80, &1u32.to_le_bytes());
    put(152, &words(&[0x5D]));
    for (i, (fc, lcb)) in pairs.iter().enumerate() {
        put(154 + 8 * i, &[fc.to_le_bytes(), lcb.to_le_bytes()].concat());
    }
    (wd, table)
}

/// Text boxes that take the last characters of a [`word97`] document's text.
#[derive(Debug)]
struct TextBoxes {
    /// How many characters are left to the main text.
    main: prop::sample::Index,
    /// The PlcftxbxTxt's CPs, and each FTXBXS's `fReusable` and `lid`.
    cps: Vec<u32>,
    entries: Vec<(u16, u32)>,
    /// The CPs end where the text does.
    whole: bool,
    /// The PlcfSpa's anchors: a CP and a shape's identifier each.
    anchors: Vec<(u32, u32)>,
}

impl TextBoxes {
    /// Writes them into the streams of a document whose text is `len` characters long.
    fn add(&self, wd: &mut [u8], table: &mut Vec<u8>, len: usize) {
        let main = self.main.index(len + 1) as u32;
        let mut put = |at: usize, v: u32| wd[at..at + 4].copy_from_slice(&v.to_le_bytes());
        // ccpText, ccpFtn and ccpTxbx.
        put(76, main);
        put(80, 0);
        put(100, len as u32 - main);
        let mut cps = self.cps.clone();
        if self.whole {
            cps.retain(|cp| *cp < len as u32 - main);
            cps.push(len as u32 - main);
        }
        let mut text: Vec<u8> = cps.iter().flat_map(|cp| cp.to_le_bytes()).collect();
        for (reusable, shape) in self.entries.iter().take(cps.len() - 1) {
            text.extend([&[0; 8][..], &reusable.to_le_bytes(), &[0; 4], &shape.to_le_bytes(), &[0; 4]].concat());
        }
        let mut anchors: Vec<u8> = self.anchors.iter().map(|a| a.0).chain([main]).flat_map(u32::to_le_bytes).collect();
        for (_, shape) in &self.anchors {
            anchors.extend([&shape.to_le_bytes()[..], &[0; 22]].concat());
        }
        for (index, part) in [(40, anchors), (56, text)] {
            put(154 + 8 * index, table.len() as u32);
            put(158 + 8 * index, part.len() as u32);
            table.extend(part);
        }
    }
}

/// Text boxes with CPs mostly in order, shapes that repeat and anchors anywhere.
fn arb_text_boxes() -> impl Strategy<Value = TextBoxes> {
    let cps = (prop::collection::vec(0u32..30, 2..8), prop::bool::weighted(0.8)).prop_map(|(mut cps, in_order)| {
        if in_order {
            cps.sort_unstable();
            cps.dedup();
            // The first text box starts the text boxes' text.
            cps[0] = 0;
        }
        cps
    });
    // An entry for each CP but the last, the text's end included.
    let entries = prop::collection::vec((prop_oneof![4 => Just(0u16), 1 => any::<u16>()], 0u32..4), 8);
    let anchors = prop::collection::vec((0u32..30, 0u32..4), 0..4);
    (any::<prop::sample::Index>(), cps, entries, prop::bool::weighted(0.8), anchors).prop_map(|(main, cps, entries, whole, anchors)| TextBoxes {
        main,
        cps,
        entries,
        whole,
        anchors,
    })
}

/// Footnotes and endnotes that take the last characters of a [`word97`] document's main text.
#[derive(Debug)]
struct Notes {
    /// How many characters are left to the main text, and then to the footnotes.
    split: [prop::sample::Index; 2],
    kinds: [NoteList; 2],
}

/// The lists of the notes of one kind.
#[derive(Debug)]
struct NoteList {
    /// The references' CPs, and whether each note is numbered automatically. None: the note
    /// references of the main text, all numbered.
    refs: Option<Vec<(u32, u16)>>,
    /// The CPs the notes' text starts at.
    cps: Vec<u32>,
    /// A CP starts each note's text, and the last note ends where the notes do.
    whole: bool,
}

impl Notes {
    /// Writes them into the streams of a document whose text is `text`.
    fn add(&self, wd: &mut [u8], table: &mut Vec<u8>, text: &[u16]) {
        let main = u32::from_le_bytes(wd[76..80].try_into().unwrap()) as usize;
        let left = self.split[0].index(main + 1);
        let footnotes = self.split[1].index(main - left + 1);
        let mut put = |at: usize, v: u32| wd[at..at + 4].copy_from_slice(&v.to_le_bytes());
        put(76, left as u32);
        // ccpFtn and ccpEdn, and the pairs of their references and text.
        for (kind, (at, len, index)) in self.kinds.iter().zip([(80, footnotes, 2), (96, main - left - footnotes, 46)]) {
            put(at, len as u32);
            let own = || (0u32..).zip(&text[..left]).filter(|(_, c)| **c == 2).map(|(cp, _)| (cp, 1)).collect();
            let mut refs = kind.refs.clone().unwrap_or_else(own);
            let mut cps = kind.cps.clone();
            if kind.whole {
                cps.retain(|cp| (*cp as usize) < len);
                refs.truncate(cps.len());
                cps.truncate(refs.len());
                cps.extend([len as u32, 0]);
            }
            let mut list: Vec<u8> = refs.iter().map(|r| r.0).chain([left as u32]).flat_map(u32::to_le_bytes).collect();
            list.extend(refs.iter().flat_map(|r| r.1.to_le_bytes()));
            let cps: Vec<u8> = cps.iter().flat_map(|cp| cp.to_le_bytes()).collect();
            for (index, part) in [(index, list), (index + 1, cps)] {
                put(154 + 8 * index, table.len() as u32);
                put(158 + 8 * index, part.len() as u32);
                table.extend(part);
            }
        }
    }
}

/// Footnotes and endnotes with CPs mostly in order and references at the main text's or anywhere.
fn arb_notes() -> impl Strategy<Value = Notes> {
    let list = || {
        let refs = prop_oneof![3 => Just(None), 1 => prop::collection::vec((0u32..30, 0u16..2), 0..4).prop_map(Some)];
        let cps = (prop::collection::vec(0u32..20, 1..6), prop::bool::weighted(0.8)).prop_map(|(mut cps, in_order)| {
            if in_order {
                cps.sort_unstable();
                cps.dedup();
                // The first note starts the notes' text.
                cps[0] = 0;
            }
            cps
        });
        (refs, cps, prop::bool::weighted(0.8)).prop_map(|(refs, cps, whole)| NoteList { refs, cps, whole })
    };
    (any::<[prop::sample::Index; 2]>(), [list(), list()]).prop_map(|(split, kinds)| Notes { split, kinds })
}

/// Headers and footers, and their text boxes, that take characters of a [`word97`] document's main
/// text.
#[derive(Debug)]
struct Headers {
    /// How many characters are left to the main text, and then to the headers and footers.
    split: [prop::sample::Index; 2],
    /// Each section's properties: whether its first page has its own headers and footers, and the
    /// Prls of the numbers of its notes; or None for the default ones.
    sections: Vec<Option<(bool, Vec<u8>)>>,
    /// `nFibNew`, or 0 for none, and the values the Dop has at 2, 52, 492 and 494: the numbers of the
    /// document's notes.
    nfib_new: u16,
    numbers: [u16; 4],
    /// The CPs the stories start at.
    cps: Vec<u32>,
    /// A CP starts each story of every section, and the last one ends where the stories do.
    whole: bool,
    /// Even pages have their own.
    facing: bool,
    /// The PlcfHdrtxbxTxt's CPs, its last one replaced with the text boxes' end, and the shapes.
    box_cps: Vec<u32>,
    shapes: Vec<u32>,
    /// The PlcfSpa's anchors: a CP and a shape's identifier each.
    anchors: Vec<(u32, u32)>,
}

impl Headers {
    /// Writes them into the streams of a document before its notes are.
    fn add(&self, wd: &mut Vec<u8>, table: &mut Vec<u8>) {
        let main = u32::from_le_bytes(wd[76..80].try_into().unwrap()) as usize;
        let left = self.split[0].index(main + 1);
        let headers = self.split[1].index(main - left + 1);
        let boxes = main - left - headers;
        let dwords = |v: &[u32]| v.iter().flat_map(|v| v.to_le_bytes()).collect::<Vec<u8>>();
        // The sections, and their properties: a Sepx with sprmSFTitlePage and the notes' numbers.
        let mut sections = dwords(&(0..=self.sections.len() as u32).collect::<Vec<_>>());
        for properties in &self.sections {
            let at = properties.as_ref().map_or(u32::MAX, |_| wd.len() as u32);
            if let Some((title_page, numbers)) = properties {
                wd.extend((3 + numbers.len() as u16).to_le_bytes());
                wd.extend([0x0A, 0x30, u8::from(*title_page)]);
                wd.extend(numbers);
            }
            sections.extend([&[0; 2][..], &at.to_le_bytes(), &[0; 6]].concat());
        }
        let mut cps = self.cps.clone();
        if self.whole {
            cps.resize(6 * (self.sections.len() + 1), 0);
            cps.iter_mut().for_each(|cp| *cp %= headers as u32 + 1);
            cps.sort_unstable();
            cps[0] = 0;
            cps.extend([headers as u32, 0]);
        }
        let mut box_cps = self.box_cps.clone();
        box_cps.retain(|cp| (*cp as usize) < boxes);
        box_cps.push(boxes as u32);
        let mut texts = dwords(&box_cps);
        for shape in self.shapes.iter().take(box_cps.len() - 1) {
            texts.extend([&[0; 14][..], &shape.to_le_bytes(), &[0; 4]].concat());
        }
        let mut anchors = dwords(&self.anchors.iter().map(|a| a.0).chain([headers as u32]).collect::<Vec<_>>());
        for (_, shape) in &self.anchors {
            anchors.extend([&shape.to_le_bytes()[..], &[0; 22]].concat());
        }
        let mut put = |at: usize, v: u32| wd[at..at + 4].copy_from_slice(&v.to_le_bytes());
        // ccpText, ccpFtn, ccpHdd and ccpHdrTxbx.
        put(76, left as u32);
        put(80, 0);
        put(84, headers as u32);
        put(104, boxes as u32);
        // cswNew and nFibNew.
        put(898, if self.nfib_new == 0 { 0 } else { 2 | (u32::from(self.nfib_new) << 16) });
        let mut dop = vec![0; 500];
        dop[0] = u8::from(self.facing);
        for (at, value) in [2, 52, 492, 494].into_iter().zip(self.numbers) {
            dop[at..at + 2].copy_from_slice(&value.to_le_bytes());
        }
        for (index, part) in [(6, sections), (11, dwords(&cps)), (31, dop), (41, anchors), (58, texts)] {
            put(154 + 8 * index, table.len() as u32);
            put(158 + 8 * index, part.len() as u32);
            table.extend(part);
        }
    }
}

/// Headers and footers of up to three sections, with CPs mostly in order.
fn arb_headers() -> impl Strategy<Value = Headers> {
    // Numbers in the formats of the MSONFC or in any, from any number.
    let format = || prop_oneof![3 => 0u16..0x3C, 1 => any::<u16>()];
    let prl = prop_oneof![
        (prop::sample::select(vec![0x303Cu16, 0x303E]), 0u8..4).prop_map(|(sprm, rnc)| [&sprm.to_le_bytes()[..], &[rnc]].concat()),
        (prop::sample::select(vec![0x503Fu16, 0x5041]), any::<u16>()).prop_map(|(sprm, n)| [sprm.to_le_bytes(), n.to_le_bytes()].concat()),
        (prop::sample::select(vec![0x5040u16, 0x5042]), format()).prop_map(|(sprm, nfc)| [sprm.to_le_bytes(), nfc.to_le_bytes()].concat()),
    ];
    let numbers = prop::collection::vec(prl, 0..5).prop_map(|prls| prls.concat());
    let sections = prop::collection::vec(prop::option::of((any::<bool>(), numbers)), 1..4);
    let document = (prop::sample::select(vec![0u16, 0x00D9, 0x0101]), (any::<[u16; 2]>(), [format(), format()]));
    let document = document.prop_map(|(nfib_new, ([footnotes, endnotes], [f, e]))| (nfib_new, [footnotes, endnotes, f, e]));
    let stories = (prop::collection::vec(0u32..60, 1..26), prop::bool::weighted(0.8), any::<bool>());
    let box_cps = prop::collection::vec(0u32..30, 1..6).prop_map(|mut cps| {
        cps.sort_unstable();
        cps.dedup();
        // The first text box starts the text boxes' text.
        cps[0] = 0;
        cps
    });
    let boxes = (box_cps, prop::collection::vec(0u32..4, 6), prop::collection::vec((0u32..30, 0u32..4), 0..4));
    (any::<[prop::sample::Index; 2]>(), (sections, document), stories, boxes).prop_map(
        |(split, (sections, (nfib_new, numbers)), (cps, whole, facing), (box_cps, shapes, anchors))| Headers {
            split,
            sections,
            nfib_new,
            numbers,
            cps,
            whole,
            facing,
            box_cps,
            shapes,
            anchors,
        },
    )
}

/// A well-formed paragraph, or a table row of two such paragraphs.
fn arb_docx_paragraph() -> impl Strategy<Value = String> {
    // The table has two such rows, whose cells may say that they are merged, in agreement with each other
    // or not.
    let merge = prop::sample::select(vec![
        "",
        "<w:vMerge w:val=\"restart\"/>",
        "<w:vMerge/>",
        "<w:hMerge w:val=\"restart\"/>",
        "<w:hMerge/>",
        "<w:gridSpan w:val=\"4294967295\"/><w:vMerge w:val=\"x\"/>",
        "<w:cellDel/><w:vMerge w:val=\"restart\"/>",
    ]);
    let cell = (merge, arb_docx_para()).prop_map(|(merge, para)| format!("<w:tc><w:tcPr>{merge}</w:tcPr>{para}</w:tc>"));
    let props = prop::sample::select(vec![
        "",
        "<w:trPr><w:gridBefore w:val=\"1\"/></w:trPr>",
        "<w:trPr><w:gridBefore w:val=\"4294967295\"/></w:trPr>",
        "<w:trPr><w:del/></w:trPr>",
    ]);
    let row = (props, prop::collection::vec(cell, 2)).prop_map(|(props, cells)| format!("<w:tr>{props}{}</w:tr>", cells.concat()));
    prop_oneof![
        3 => arb_docx_para(),
        1 => prop::collection::vec(row, 2).prop_map(|rows| format!("<w:tbl>{}</w:tbl>", rows.concat())),
    ]
}

/// A well-formed paragraph: properties and runs of empty elements and text.
fn arb_docx_para() -> impl Strategy<Value = String> {
    let leaves = || prop::collection::vec(arb_docx_leaf(), 0..4);
    let inside = prop_oneof![
        4 => arb_docx_leaf().prop_map(|t| format!("<w:t>{t}</w:t>")),
        1 => arb_docx_picture(),
        1 => arb_docx_group(),
        2 => arb_docx_note_mark(),
        2 => arb_docx_symbol(),
    ];
    let inside = inside.prop_recursive(3, 8, 3, arb_docx_forms);
    let run = prop_oneof![
        6 => (leaves(), inside).prop_map(|(rpr, inside)| format!("<w:r><w:rPr>{}</w:rPr>{inside}</w:r>", rpr.concat())),
        1 => arb_docx_forms(arb_docx_leaf().prop_map(|t| format!("<w:r><w:t>{t}</w:t></w:r>"))),
    ];
    (leaves(), prop::collection::vec(run, 0..6)).prop_map(|(ppr, runs)| format!("<w:p><w:pPr>{}</w:pPr>{}</w:p>", ppr.concat(), runs.concat()))
}

/// Alternate content of up to three forms of up to two pieces of `inside`, whose namespaces are read,
/// aren't read or aren't declared.
fn arb_docx_forms(inside: impl Strategy<Value = String>) -> impl Strategy<Value = String> {
    let tag = prop::sample::select(vec![
        ("Choice", " Requires=\"w16se\""),
        ("Choice", " Requires=\"wps w16se\""),
        ("Choice", " Requires=\"none\""),
        ("Choice", " xmlns:new=\"urn:new\" Requires=\"new\""),
        ("Choice", ""),
        ("Fallback", ""),
    ]);
    let form =
        (tag, prop::collection::vec(inside, 0..3)).prop_map(|((tag, attrs), inside)| format!("<mc:{tag}{attrs}>{}</mc:{tag}>", inside.concat()));
    prop::collection::vec(form, 0..4).prop_map(|forms| format!("<mc:AlternateContent>{}</mc:AlternateContent>", forms.concat()))
}

/// A reference to a footnote or an endnote that there may be, with or without a mark of its own, or
/// a note's mark.
fn arb_docx_note_mark() -> impl Strategy<Value = String> {
    let kind = || prop::sample::select(vec!["footnote", "endnote"]);
    let custom = prop::sample::select(vec!["", " w:customMarkFollows=\"1\"", " w:customMarkFollows=\"0\""]);
    prop_oneof![
        3 => (kind(), arb_docx_note_id(), custom).prop_map(|(kind, id, custom)| format!("<w:{kind}Reference{custom} w:id=\"{id}\"/>")),
        1 => kind().prop_map(|kind| format!("<w:{kind}Ref/>")),
    ]
}

/// A symbol of a font that is known, in the font table, in neither or without a name, with any code
/// or one that can't be read, or an extended symbol.
fn arb_docx_symbol() -> impl Strategy<Value = String> {
    let font = prop::sample::select(vec!["Wingdings", "Marks", "Arial", ""]);
    let code = prop_oneof![
        6 => any::<u16>().prop_map(|c| format!("{c:04X}")),
        2 => (0x20u8..).prop_map(|c| format!("{c:X}")),
        1 => "[0-9G+]{0,6}",
        2 => (0x10000u32..0x120000).prop_map(|c| format!("{c:X}")),
    ];
    let name = prop::sample::select(vec![("w", "sym"), ("w16se", "symEx")]);
    (font, code, name).prop_map(|(font, code, (ns, name))| format!("<{ns}:{name} {ns}:font=\"{font}\" {ns}:char=\"{code}\"/>"))
}

/// The id of a note, in or out of range.
fn arb_docx_note_id() -> impl Strategy<Value = &'static str> {
    prop::sample::select(vec!["1", "2", "3", "0", "-1", "99999999999999999999", "x"])
}

/// How the settings or a section number the notes: formats, starting numbers and restarts that the
/// standard lists or doesn't.
fn arb_docx_note_numbers() -> impl Strategy<Value = String> {
    let kind = prop::sample::select(vec!["footnote", "endnote"]);
    let format = prop::sample::select(vec!["decimal", "lowerLetter", "upperRoman", "chicago", "custom", "none", ""]);
    let start = prop::sample::select(vec!["0", "1", "3999", "65535", "65536", "-1", "x"]);
    let restart = prop::sample::select(vec!["continuous", "eachSect", "eachPage", "x"]);
    let one = (kind, format, start, restart).prop_map(|(kind, format, start, restart)| {
        format!("<w:{kind}Pr><w:numFmt w:val=\"{format}\"/><w:numStart w:val=\"{start}\"/><w:numRestart w:val=\"{restart}\"/></w:{kind}Pr>")
    });
    prop::collection::vec(one, 0..3).prop_map(|v| v.concat())
}

/// The inside of a notes part of `kind`: notes and separators, whose ids can be the same, or pieces
/// that are not well-formed.
fn arb_docx_notes(kind: &'static str) -> impl Strategy<Value = String> {
    let separator = prop::sample::select(vec!["", "", "", " w:type=\"normal\"", " w:type=\"separator\""]);
    let note = (arb_docx_note_id(), separator, prop::collection::vec(arb_docx_paragraph(), 0..3))
        .prop_map(move |(id, separator, inside)| format!("<w:{kind}{separator} w:id=\"{id}\">{}</w:{kind}>", inside.concat()));
    prop_oneof![
        1 => prop::collection::vec(arb_docx_token(), 0..20).prop_map(|v| v.concat()),
        6 => prop::collection::vec(note, 0..4).prop_map(|v| v.concat()),
    ]
}

/// The ends of the document's sections, what its header and its footer hold, and its settings. The
/// sections refer to the two and to parts that are missing or something else, for any pages.
fn arb_docx_headers() -> impl Strategy<Value = (String, String, String, &'static str)> {
    let kind = prop::sample::select(vec!["header", "footer"]);
    let page = prop::sample::select(vec![" w:type=\"first\"", " w:type=\"default\"", " w:type=\"even\"", " w:type=\"x\"", ""]);
    let id = prop::sample::select(vec!["rIdH", "rIdF", "rIdH", "rIdF", "rIdGone", "rIdMain", "rId1", "rId3", "none", ""]);
    let reference = (kind, page, id).prop_map(|(kind, page, id)| format!("<w:{kind}Reference{page} r:id=\"{id}\"/>"));
    let title = prop::sample::select(vec!["", "<w:titlePg/>", "<w:titlePg w:val=\"0\"/>"]);
    let section = (prop::collection::vec(reference, 0..6), title)
        .prop_map(|(references, title)| format!("<w:sectPr>{}{title}</w:sectPr>", references.concat()));
    let sections = (prop::collection::vec(section.clone(), 0..3), section).prop_map(|(ends, last)| {
        let ends: String = ends.iter().map(|end| format!("<w:p><w:pPr>{end}</w:pPr></w:p>")).collect();
        format!("{ends}{last}")
    });
    let inside = || {
        prop_oneof![
            1 => prop::collection::vec(arb_docx_token(), 0..20).prop_map(|v| v.concat()),
            6 => prop::collection::vec(arb_docx_paragraph(), 0..3).prop_map(|v| v.concat()),
        ]
    };
    let settings = prop::sample::select(vec![
        "",
        "<w:evenAndOddHeaders/>",
        "<w:evenAndOddHeaders w:val=\"off\"/>",
        "<w:evenAndOddHeaders>",
        "<w:displayBackgroundShape/>",
        "<w:displayBackgroundShape/><w:evenAndOddHeaders/>",
    ]);
    (sections, inside(), inside(), settings)
}

/// Up to three picture bullets, whose numbers can be the same; a page background of a color, a VML fill
/// or a drawing; and a fill of the theme: none, or a picture stretched or in tiles.
fn arb_docx_bullets() -> impl Strategy<Value = (String, String, String)> {
    let number = prop::sample::select(vec!["0", "1", "2", "4294967295", "-1", "x"]);
    let bullet = (number, arb_docx_picture(), any::<bool>()).prop_map(|(n, p, alternate)| {
        let bullet = format!("<w:numPicBullet w:numPicBulletId=\"{n}\">{p}</w:numPicBullet>");
        if alternate {
            format!("<mc:AlternateContent><mc:Choice>{bullet}</mc:Choice><mc:Fallback>{bullet}</mc:Fallback></mc:AlternateContent>")
        } else {
            bullet
        }
    });
    let color = || prop::sample::select(vec!["", "FFFFFF", "C0504D", "auto", "white [3212]", "#", "\u{E9}"]);
    let inside = prop_oneof![
        Just(String::new()),
        arb_docx_picture(),
        (color(), prop::sample::select(vec!["", "solid", "frame", "x"]))
            .prop_map(|(color, kind)| format!("<v:background fillcolor=\"{color}\"><v:fill r:id=\"rId1\" type=\"{kind}\"/></v:background>")),
    ];
    let background = prop_oneof![
        1 => Just(String::new()),
        3 => (color(), color(), inside)
            .prop_map(|(color, theme, inside)| format!("<w:background w:color=\"{color}\" w:themeColor=\"{theme}\">{inside}</w:background>")),
    ];
    let mode = prop::sample::select(vec!["", "<a:stretch/>", "<a:tile/>"]);
    let theme = (prop::sample::select(vec!["rId1", "rId2", "rId3", "none", ""]), mode)
        .prop_map(|(id, mode)| if id.is_empty() { String::new() } else { format!("<a:blipFill><a:blip r:embed=\"{id}\"/>{mode}</a:blipFill>") });
    (prop::collection::vec(bullet, 0..4).prop_map(|b| b.concat()), background, theme)
}

/// The relationships of the parts that [`arb_docx_headers`] refers to.
const DOCX_HEADER_RELS: &str = r#"<Relationship Id="rIdH" Type="header" Target="header1.xml"/><Relationship Id="rIdF" Type="footer" Target="footer1.xml"/><Relationship Id="rIdGone" Type="header" Target="header2.xml"/><Relationship Id="rIdMain" Type="header" Target="document.xml"/>"#;

/// The namespaces of the drawings [`arb_docx_picture`] and [`arb_docx_group`] make, and of extended
/// symbols.
const DOCX_PICTURE_NS: &str = r#"xmlns:w16se="http://schemas.microsoft.com/office/word/2015/wordml/symex" xmlns:wp="http://schemas.openxmlformats.org/drawingml/2006/wordprocessingDrawing" xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main" xmlns:pic="http://schemas.openxmlformats.org/drawingml/2006/picture" xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships" xmlns:mc="http://schemas.openxmlformats.org/markup-compatibility/2006" xmlns:v="urn:schemas-microsoft-com:vml" xmlns:wpg="http://schemas.microsoft.com/office/word/2010/wordprocessingGroup" xmlns:wps="http://schemas.microsoft.com/office/word/2010/wordprocessingShape""#;

/// The relationships those pictures name: an image, a metafile, a file outside the package and a
/// compressed metafile.
const DOCX_PICTURE_RELS: &str = r#"<Relationships><Relationship Id="rId1" Type="image" Target="media/image1.bmp"/><Relationship Id="rId2" Type="image" Target="media/image2.wmf"/><Relationship Id="rId3" Type="image" Target="file:///logo.png" TargetMode="External"/><Relationship Id="rId4" Type="image" Target="media/image4.wmz"/></Relationships>"#;

/// A BMP image of 4 by 2 pixels.
fn bmp() -> Vec<u8> {
    let mut out = b"BM".to_vec();
    out.extend([78u32, 0, 54, 40, 4, 2].iter().flat_map(|v| v.to_le_bytes()));
    out.extend([1u16, 24].iter().flat_map(|v| v.to_le_bytes()));
    out.extend([0u32, 24, 0, 0, 0, 0].iter().flat_map(|v| v.to_le_bytes()));
    out.extend([90; 24]);
    out
}

/// A record of a Word 97-2003 document's drawings: its instance, type and body.
fn drawing_record(instance: u16, kind: u16, body: &[u8]) -> Vec<u8> {
    [&(instance << 4).to_le_bytes()[..], &kind.to_le_bytes(), &(body.len() as u32).to_le_bytes(), body].concat()
}

/// A property of a shape and its value, in or out of range.
fn arb_doc_property() -> impl Strategy<Value = (u16, i32)> {
    (
        prop::sample::select(vec![
            0x4104u16, 0x4104, 0x4104, 0x0004, 0x0100, 0x0101, 0x0102, 0x0103, 0x0106, 0x03BF, 0x4186, 0x410F, 0x0180, 0x0182, 0x0195, 0x01BF,
        ]),
        prop::sample::select(vec![0, 1, 3, 0x4000, 0x1_0000, 0x5A_0000, -0x8000, 0x2_0002, 0x30_0030, i32::MAX, i32::MIN]),
    )
}

/// A picture's file whose headers and compression say what its bytes are or not.
fn arb_doc_file() -> impl Strategy<Value = Vec<u8>> {
    let kind = prop::sample::select(vec![0xF01Au16, 0xF01B, 0xF01C, 0xF01D, 0xF01E, 0xF01F, 0xF029]);
    (kind, any::<bool>(), 0u8..4).prop_map(|(kind, two, form)| {
        let ids = vec![0; if two { 32 } else { 16 }];
        let image = bmp();
        let body = if kind > 0xF01C {
            // A tag, then an image with or without its file header.
            [&[0xFF][..], if form == 0 { &image[..] } else { &image[14..] }].concat()
        } else {
            let mut packed = flate2::write::ZlibEncoder::new(vec![], flate2::Compression::fast());
            std::io::Write::write_all(&mut packed, &image).unwrap();
            let packed = if form == 0 { image.clone() } else { packed.finish().unwrap() };
            let (size, compression) = [(78u32, 0xFE), (78, 0), (77, 0), (u32::MAX, 0)][usize::from(form)];
            [&size.to_le_bytes()[..], &[0; 24], &(packed.len() as u32).to_le_bytes(), &[compression, 0xFE], &packed].concat()
        };
        let blip = drawing_record(u16::from(two), kind, &[ids, body].concat());
        // Half of them inside an FBSE.
        if form % 2 == 0 { blip } else { drawing_record(0, 0xF007, &[&[0; 36][..], &blip].concat()) }
    })
}

/// The shape with the identifier `id`, the flags `flags` and `properties`, and a file it holds itself.
/// Its flags are also the width of its rectangle in a group and of the group it stands for.
fn doc_shape(id: u32, flags: u8, properties: &[(u16, i32)], held: Option<&[u8]>) -> Vec<u8> {
    let held_property = held.map(|file| (0xC104u16, file.len() as i32));
    let all = properties.iter().copied().chain(held_property);
    let entries: Vec<u8> = all.flat_map(|(id, op)| [&id.to_le_bytes()[..], &op.to_le_bytes()].concat()).collect();
    let table = [&entries[..], held.unwrap_or_default()].concat();
    let shape = drawing_record(75, 0xF00A, &[id, u32::from(flags)].map(u32::to_le_bytes).concat());
    let rect = [0, 0, i32::from(flags), 2].map(i32::to_le_bytes).concat();
    let (units, anchor) = (drawing_record(0, 0xF009, &rect), drawing_record(0, 0xF00F, &rect));
    drawing_record(0, 0xF004, &[units, shape, drawing_record((entries.len() / 6) as u16, 0xF00B, &table), anchor].concat())
}

/// The drawing of a [`word97`] document's main text.
#[derive(Debug)]
struct DocDrawing {
    /// The BLIP store's files, before one that is in the WordDocument stream.
    store: Vec<Vec<u8>>,
    delayed: Vec<u8>,
    shapes: Vec<Vec<u8>>,
    /// Bytes of it that are changed.
    changes: Vec<(prop::sample::Index, u8)>,
}

impl DocDrawing {
    /// Writes it into the streams of a document whose text is `text`, and a shape for each anchor of
    /// the text if `anchors`.
    fn add(&self, wd: &mut Vec<u8>, table: &mut Vec<u8>, text: &str, anchors: bool) {
        let place = wd.len() as u32;
        wd.extend(&self.delayed);
        let delayed = drawing_record(0, 0xF007, &[&[0; 28][..], &place.to_le_bytes(), &[0; 4]].concat());
        let store = drawing_record(0, 0xF001, &[self.store.concat(), delayed].concat());
        let shapes = drawing_record(0, 0xF002, &drawing_record(0, 0xF003, &self.shapes.concat()));
        // The headers and footers and the main text have the same shapes.
        let mut content = [&drawing_record(0, 0xF000, &store)[..], &[1], &shapes, &[0], &shapes].concat();
        for (at, byte) in &self.changes {
            let at = at.index(content.len());
            content[at] = *byte;
        }
        let mut parts = vec![(50, content)];
        if anchors {
            let places: Vec<u32> = (0u32..).zip(text.chars()).filter(|(_, c)| *c == '\u{8}').map(|(at, _)| at).collect();
            let last = text.chars().count() as u32;
            let mut spa: Vec<u8> = places.iter().copied().chain([last]).flat_map(u32::to_le_bytes).collect();
            for (shape, _) in (0u32..4).cycle().zip(&places) {
                spa.extend([shape, 0, 0, 1440, 720].map(u32::to_le_bytes).concat());
                spa.extend([0; 6]);
            }
            parts.push((40, spa));
        }
        for (index, part) in parts {
            let pair = [table.len() as u32, part.len() as u32].map(u32::to_le_bytes).concat();
            wd[154 + 8 * index..162 + 8 * index].copy_from_slice(&pair);
            table.extend(part);
        }
    }
}

/// A drawing whose shapes, in groups or not, show files of the store, of their own or none.
fn arb_doc_drawing() -> impl Strategy<Value = DocDrawing> {
    let properties = prop::collection::vec(arb_doc_property(), 0..5);
    let held = prop::option::weighted(0.2, arb_doc_file());
    let shape = (0u32..4, any::<u8>(), properties, held, prop::bool::weighted(0.2)).prop_map(|(id, flags, properties, held, group)| {
        let shape = doc_shape(id, flags, &properties, held.as_deref());
        // A group of the shape and a group, both of whose own shapes are the same one.
        let of = |members: &[u8]| drawing_record(0, 0xF003, &[&shape[..], &shape, members].concat());
        if group { of(&of(&[])) } else { shape }
    });
    (
        prop::collection::vec(arb_doc_file(), 0..3),
        arb_doc_file(),
        prop::collection::vec(shape, 1..6),
        prop::collection::vec((any::<prop::sample::Index>(), any::<u8>()), 0..3),
    )
        .prop_map(|(store, delayed, shapes, changes)| DocDrawing { store, delayed, shapes, changes })
}

/// A `Data` stream of one picture: a shape with properties in and out of range and files of
/// [`arb_doc_file`], some bytes of it changed.
fn arb_doc_picture() -> impl Strategy<Value = Vec<u8>> {
    (
        prop::sample::select(vec![0x64u16, 0x64, 0x66, 8]),
        any::<[i16; 4]>(),
        any::<u8>(),
        prop::collection::vec(arb_doc_property(), 0..6),
        prop::collection::vec(arb_doc_file(), 0..3),
        prop::collection::vec((any::<prop::sample::Index>(), any::<u8>()), 0..3),
    )
        .prop_map(|(mm, sizes, flags, properties, files, changes)| {
            let shape = doc_shape(1024, flags, &properties, None);
            let name = if mm == 0x66 { b"\x05a.png".to_vec() } else { vec![] };
            let rest = [name, shape, files.concat()].concat();
            let mut data = (0x44 + rest.len() as u32).to_le_bytes().to_vec();
            data.extend([0x44, 0]);
            data.extend(mm.to_le_bytes());
            data.extend([0; 20]);
            data.extend(sizes.iter().flat_map(|v| v.to_le_bytes()));
            data.resize(0x44, 0);
            data.extend(rest);
            for (at, byte) in changes {
                let at = at.index(data.len());
                data[at] = byte;
            }
            data
        })
}

/// A picture of the package's image parts or of another relationship: a drawing, a VML shape (a
/// picture's or an embedded object's) or both as alternate content, its size, crop, turn and flip
/// in or out of range, or the fill of a shape of either kind, with an opacity or without.
fn arb_docx_picture() -> impl Strategy<Value = String> {
    let alpha = || {
        prop::sample::select(vec![
            "",
            "<a:alphaModFix/>",
            "<a:alphaModFix amt=\"35000\"/>",
            "<a:alphaModFix amt=\"50%\"/><a:alphaModFix amt=\"-1e300\"/>",
            "<a:alphaModFix amt=\"99999999999\"/>",
            "<a:alphaModFix amt=\"NaN\"/>",
        ])
    };
    let id = prop::sample::select(vec!["rId1", "rId2", "rId3", "rId4", "none", ""]);
    let length = || prop::sample::select(vec!["127000", "0", "-5", "9999999999999", "2in", "1e999", "x"]);
    let part = || prop::sample::select(vec!["0", "25000", "50%", "100000", "-900000", "99999999999", "x"]);
    let turn = prop::sample::select(vec!["0", "5400000", "123456", "-99999999999999", "1e999"]);
    let image = || (id.clone(), alpha()).prop_map(|(id, alpha)| format!("<a:blip r:embed=\"{id}\">{alpha}</a:blip>"));
    let drawing = (image(), any::<bool>(), (length(), length()), (part(), part(), part(), part()), turn.clone(), any::<bool>()).prop_map(
        |(image, anchored, (cx, cy), (l, t, r, b), turn, flip)| {
            let kind = if anchored { "anchor" } else { "inline" };
            format!(
                "<w:drawing><wp:{kind}><wp:extent cx=\"{cx}\" cy=\"{cy}\"/><a:graphic><a:graphicData><pic:pic><pic:blipFill>{image}\
                 <a:srcRect l=\"{l}\" t=\"{t}\" r=\"{r}\" b=\"{b}\"/></pic:blipFill><pic:spPr><a:xfrm rot=\"{turn}\" flipH=\"{flip}\">\
                 <a:ext cx=\"{cy}\" cy=\"{cx}\"/></a:xfrm></pic:spPr></pic:pic></a:graphicData></a:graphic></wp:{kind}></w:drawing>"
            )
        },
    );
    // The fill of a shape, with text in it or not: stretched over part of the shape or past it, tiled,
    // or that of the group around it.
    let mode = prop::sample::select(vec!["stretch", "tile", ""]);
    let rect = || (part(), part(), part(), part()).prop_map(|(l, t, r, b)| format!("l=\"{l}\" t=\"{t}\" r=\"{r}\" b=\"{b}\""));
    let filled = (image(), (length(), length()), rect(), rect(), mode, turn, any::<(bool, bool, bool)>()).prop_map(
        |(image, (cx, cy), source, rect, mode, turn, (fixed, own, text))| {
            let mode = if mode.is_empty() { String::new() } else { format!("<a:{mode}><a:fillRect {rect}/></a:{mode}>") };
            // One without a fill of its own has the theme's.
            let (fill, style) = match (own, fixed) {
                (true, _) => (format!("<a:blipFill rotWithShape=\"{fixed}\">{image}<a:srcRect {source}/>{mode}</a:blipFill>"), ""),
                (false, true) => ("<a:grpFill/>".to_string(), ""),
                (false, false) => (String::new(), "<wps:style><a:fillRef idx=\"1001\"/></wps:style>"),
            };
            let text = if text { "<wps:txbx><w:txbxContent><w:p><w:r><w:t>text</w:t></w:r></w:p></w:txbxContent></wps:txbx>" } else { "" };
            format!(
                "<w:drawing><wp:inline><wp:extent cx=\"{cx}\" cy=\"{cy}\"/><a:graphic><a:graphicData><wps:wsp><wps:spPr><a:xfrm rot=\"{turn}\">\
                 <a:ext cx=\"{cy}\" cy=\"{cx}\"/></a:xfrm>{fill}</wps:spPr>{style}{text}</wps:wsp></a:graphicData></a:graphic></wp:inline></w:drawing>"
            )
        },
    );
    let drawing = prop_oneof![2 => drawing, 1 => filled];
    let side = || prop::sample::select(vec!["72pt", "1in", "96", "-3px", "1e999", "auto"]);
    let crop = prop::sample::select(vec!["0", "16384f", ".5", "120%", "-1e300", "x"]);
    let holder = prop::sample::select(vec!["pict", "object"]);
    let kind = prop::sample::select(vec!["frame", "tile", "pattern", "solid"]);
    let vml_filled = (id.clone(), side(), side(), kind, side(), (crop.clone(), crop.clone()), any::<bool>()).prop_map(
        |(id, w, h, kind, turn, (size, opacity), rotate)| {
            format!(
                "<w:pict><v:oval style=\"width:{w};height:{h};rotation:{turn}\"><v:fill r:id=\"{id}\" type=\"{kind}\" size=\"0,{size}\" opacity=\"{opacity}\" \
                 rotate=\"{rotate}\"/></v:oval></w:pict>"
            )
        },
    );
    let vml = (id, side(), side(), crop, side(), holder).prop_map(|(id, w, h, crop, turn, holder)| {
        format!(
            "<w:{holder}><v:shape style=\"width:{w};height:{h};rotation:{turn};flip:x y\"><v:imagedata r:id=\"{id}\" cropleft=\"{crop}\"/></v:shape></w:{holder}>"
        )
    });
    let vml = prop_oneof![2 => vml, 1 => vml_filled];
    prop_oneof![
        drawing.clone(),
        vml.clone(),
        (drawing, vml).prop_map(|(d, v)| format!(
            "<mc:AlternateContent><mc:Choice Requires=\"wps\">{d}</mc:Choice><mc:Fallback>{v}</mc:Fallback></mc:AlternateContent>"
        )),
    ]
}

/// The DrawingML text of a shape in a locked canvas: runs, breaks and fields of paragraphs at a level of
/// the shape's list styles, with properties in or out of range.
fn arb_docx_shape_text() -> impl Strategy<Value = String> {
    let run = prop::sample::select(vec![
        "sz=\"1800\" b=\"1\"",
        "sz=\"-5\" i=\"x\"",
        "sz=\"1e300\" baseline=\"-1e300%\"",
        "u=\"sng\" strike=\"dblStrike\" cap=\"small\"",
        "",
    ]);
    let font = prop::sample::select(vec!["+mn-lt", "+mj-lt", "", "Arial"]);
    let value = || prop::sample::select(vec!["457200", "-99999999999999", "1e308", "2in", "x"]);
    let level = prop::sample::select(vec!["0", "1", "8", "9", "-1", "99999999999999999999"]);
    let part = prop::sample::select(vec!["r", "fld", "br", "pPr"]);
    (run, font, (value(), value(), value()), level, part, "[a-z \n]{0,6}").prop_map(|(run, font, (margin, indent, space), level, part, text)| {
        let paragraph = format!("lvl=\"{level}\" marL=\"{margin}\" indent=\"{indent}\" algn=\"just\" rtl=\"1\"");
        let props = format!("{run}><a:solidFill><a:srgbClr val=\"0{level}FF00\"/></a:solidFill><a:latin typeface=\"{font}\"/>");
        format!(
            "<a:sp><a:txSp><a:txBody><a:lstStyle><a:defPPr {paragraph}/><a:lvl{level}pPr><a:spcBef><a:spcPts val=\"{space}\"/></a:spcBef>\
             <a:defRPr {props}</a:defRPr></a:lvl{level}pPr></a:lstStyle><a:p><a:pPr {paragraph}/><a:r><a:t>{text}</a:t></a:r>\
             <a:{part}><a:rPr {props}</a:rPr><a:t>{text}</a:t></a:{part}><a:endParaRPr {props}</a:endParaRPr></a:p><a:p/></a:txBody></a:txSp></a:sp>"
        )
    })
}

/// A DrawingML table: up to three rows of up to three cells, blank ones and merged ones among them, their
/// marks in agreement with each other or not.
fn arb_docx_shape_table() -> impl Strategy<Value = String> {
    let merge = prop::sample::select(vec!["", "gridSpan=\"2\"", "rowSpan=\"-9\"", "hMerge=\"1\"", "vMerge=\"true\"", "hMerge=\"1\" vMerge=\"x\""]);
    let align = prop::sample::select(vec!["ctr", "r", "x"]);
    let cell = (merge, align, prop::option::of("[a-z \n]{0,4}")).prop_map(|(merge, align, text)| {
        let body = text.map(|t| format!("<a:txBody><a:p/><a:p><a:pPr algn=\"{align}\"/><a:r><a:t>{t}</a:t></a:r><a:br/></a:p></a:txBody>"));
        format!("<a:tc {merge}>{}</a:tc>", body.unwrap_or_default())
    });
    let row = prop::collection::vec(cell, 0..4).prop_map(|cells| format!("<a:tr>{}</a:tr>", cells.concat()));
    prop::collection::vec(row, 0..4).prop_map(|rows| {
        let table = format!("<a:tbl><a:tblPr/>{}</a:tbl>", rows.concat());
        format!("<a:graphicFrame><a:graphic><a:graphicData>{table}</a:graphicData></a:graphic></a:graphicFrame>")
    })
}

/// Pictures, tables and text boxes in up to four levels of DrawingML or VML groups, locked canvases, embedded
/// objects or text boxes in the text of text boxes, the groups' sizes, units, turns and flips in or out of range.
fn arb_docx_group() -> impl Strategy<Value = String> {
    let leaves = (arb_docx_leaf(), arb_docx_leaf(), arb_docx_leaf());
    let text = leaves.prop_map(|(ppr, rpr, t)| {
        format!("<w:txbxContent><w:p><w:pPr>{ppr}</w:pPr><w:r><w:rPr>{rpr}</w:rPr><w:t>{t}</w:t></w:r></w:p></w:txbxContent>")
    });
    prop_oneof![arb_docx_picture(), text, arb_docx_shape_text(), arb_docx_shape_table()].prop_recursive(4, 16, 3, |inside| {
        let length = || prop::sample::select(vec!["127000", "0", "-5", "9999999999999", "2in", "1e999", "x"]);
        let turn = prop::sample::select(vec!["0", "5400000", "-99999999999999", "1e308"]);
        let units = prop::sample::select(vec!["1000,1000", "21600", "0,-1", "1e-300,1e300", "x"]);
        let shapes = prop::collection::vec(inside, 1..3).prop_map(|s| s.concat());
        (0..5, (length(), length(), length(), length()), turn, any::<bool>(), units, shapes).prop_map(
            |(kind, (cx, cy, across, down), turn, flip, units, shapes)| match kind {
                0 => format!(
                    "<w:drawing><wp:anchor><a:graphic><a:graphicData><wpg:wgp><wpg:grpSpPr><a:xfrm rot=\"{turn}\" flipV=\"{flip}\"><a:ext cx=\"{cx}\" cy=\"{cy}\"/>\
                     <a:chExt cx=\"{across}\" cy=\"{down}\"/></a:xfrm></wpg:grpSpPr>{shapes}</wpg:wgp></a:graphicData></a:graphic></wp:anchor></w:drawing>"
                ),
                1 => format!("<w:pict><v:group style=\"width:{cx};height:{cy};rotation:{turn};flip:y\" coordsize=\"{units}\">{shapes}</v:group></w:pict>"),
                2 => format!("<w:object>{shapes}</w:object>"),
                3 => format!(
                    "<w:drawing><wp:inline><a:graphic><a:graphicData><lc:lockedCanvas xmlns:lc=\"http://schemas.openxmlformats.org/drawingml/2006/lockedCanvas\">\
                     <a:grpSpPr><a:xfrm rot=\"{turn}\"><a:ext cx=\"{cx}\" cy=\"{cy}\"/><a:chExt cx=\"{across}\" cy=\"{down}\"/></a:xfrm></a:grpSpPr>\
                     <a:pic><a:blipFill><a:blip r:embed=\"rId1\"/></a:blipFill><a:spPr><a:xfrm><a:ext cx=\"{cy}\" cy=\"{cx}\"/></a:xfrm></a:spPr></a:pic>\
                     {shapes}</lc:lockedCanvas></a:graphicData></a:graphic></wp:inline></w:drawing>"
                ),
                _ => format!("<w:pict><v:shape><v:textbox><w:txbxContent><w:p><w:r>{shapes}</w:r></w:p></w:txbxContent></v:textbox></v:shape></w:pict>"),
            },
        )
    })
}

/// Elements the Word document reader knows that hold others, opened or closed by
/// [`arb_docx_token`].
const DOCX_TAGS: &str = "p r t pPr rPr tbl tr tc sdt sdtContent hyperlink del ins style docDefaults rPrDefault pPrDefault pict txbxContent";

/// Empty elements the Word document reader knows.
const DOCX_EMPTY: &str = "b i caps smallCaps strike dstrike vanish tab ptab br cr noBreakHyphen softHyphen bidi p";

/// Well-formed document defaults, or a paragraph or character style `S` or `C` (based on `S` or
/// not), with properties of empty elements.
fn arb_docx_style() -> impl Strategy<Value = String> {
    let leaves = || prop::collection::vec(arb_docx_leaf(), 0..4).prop_map(|l| l.concat());
    let kind = prop::sample::select(vec![("paragraph", "S"), ("character", "C"), ("paragraph", "Normal\" w:default=\"1")]);
    prop_oneof![
        (leaves(), leaves()).prop_map(|(r, p)| format!(
            "<w:docDefaults><w:rPrDefault><w:rPr>{r}</w:rPr></w:rPrDefault><w:pPrDefault><w:pPr>{p}</w:pPr></w:pPrDefault></w:docDefaults>"
        )),
        (kind, any::<bool>(), leaves(), leaves()).prop_map(|((t, id), based, r, p)| {
            let based = if based { "<w:basedOn w:val=\"S\"/>" } else { "" };
            format!("<w:style w:type=\"{t}\" w:styleId=\"{id}\">{based}<w:rPr>{r}</w:rPr><w:pPr>{p}</w:pPr></w:style>")
        }),
    ]
}

/// A list definition of up to four levels, and an instance of it that may start a level at a number
/// of its own, their numbers in or out of range.
fn arb_docx_list() -> impl Strategy<Value = String> {
    let value = || prop::sample::select(vec!["0", "1", "2", "8", "9", "3999", "999999999", "4294967295", "99999999999", "-1", "x"]);
    let format = prop::sample::select(vec!["decimal", "bullet", "none", "upperLetter", "lowerRoman", "decimalZero", "custom", "chicago"]);
    let text = prop::sample::select(vec!["%1.", "%2.", "%1.%2.%3", "%9%0%", "", "o", "\u{F0B7}", "&#10;%1)&#9;", "\u{2713}"]);
    let suffix = prop::sample::select(vec!["tab", "space", "nothing"]);
    let leaves = || prop::collection::vec(arb_docx_leaf(), 0..3).prop_map(|l| l.concat());
    let bullet = prop::option::of(value());
    let level = ((value(), value(), value()), format, text, (suffix, bullet), any::<bool>(), leaves(), leaves()).prop_map(
        |((index, start, restart), format, text, (suffix, bullet), legal, ppr, rpr)| {
            let bullet = bullet.map(|n| format!("<w:lvlPicBulletId w:val=\"{n}\"/>")).unwrap_or_default();
            let legal = if legal { "<w:isLgl/><w:lvlJc w:val=\"right\"/>" } else { "" };
            format!(
                "<w:lvl w:ilvl=\"{index}\"><w:start w:val=\"{start}\"/><w:numFmt w:val=\"{format}\"/><w:lvlRestart w:val=\"{restart}\"/>\
                 <w:pStyle w:val=\"S\"/>{legal}<w:suff w:val=\"{suffix}\"/><w:lvlText w:val=\"{text}\"/>{bullet}<w:pPr>{ppr}</w:pPr><w:rPr>{rpr}</w:rPr></w:lvl>"
            )
        },
    );
    (value(), value(), value(), value(), prop::collection::vec(level, 0..4)).prop_map(|(definition, num, index, start, levels)| {
        format!(
            "<w:abstractNum w:abstractNumId=\"{definition}\">{}</w:abstractNum><w:num w:numId=\"{num}\"><w:abstractNumId w:val=\"{definition}\"/>\
             <w:lvlOverride w:ilvl=\"{index}\"><w:startOverride w:val=\"{start}\"/></w:lvlOverride></w:num>",
            levels.concat()
        )
    })
}

/// Pieces of WordprocessingML the Word document reader knows (paragraphs, runs, properties,
/// tables, fields, styles), a cut-off tag, entities and text.
fn arb_docx_token() -> impl Strategy<Value = String> {
    let tags = prop::sample::select(DOCX_TAGS.split_whitespace().collect::<Vec<_>>());
    let open = (tags, any::<bool>()).prop_map(|(t, end)| format!("<{}w:{t}>", if end { "/" } else { "" }));
    let styles = prop::sample::select(vec!["<w:style w:type=\"paragraph\" w:styleId=\"S\">", "<w:style w:type=\"character\" w:styleId=\"C\">"]);
    prop_oneof![open, styles.prop_map(str::to_string), arb_docx_leaf(), Just("<w:t".to_string())]
}

/// An empty WordprocessingML element the reader knows, with or without a value in or out of
/// range, entities or text.
fn arb_docx_leaf() -> impl Strategy<Value = String> {
    let empty = prop::sample::select(DOCX_EMPTY.split_whitespace().collect::<Vec<_>>());
    let valued = prop::sample::select(vec![
        ("pStyle", "val", "S"),
        ("rStyle", "val", "C"),
        ("basedOn", "val", "S"),
        ("sz", "val", "-7"),
        ("sz", "val", "1e400"),
        ("sz", "val", "12pt"),
        ("position", "val", "99999999999"),
        ("color", "val", "FF00"),
        ("color", "val", "auto"),
        ("u", "val", "none"),
        ("vertAlign", "val", "superscript"),
        ("jc", "val", "distribute"),
        ("jc", "val", "end"),
        ("ind", "hanging", "-360"),
        ("ind", "left", "3in"),
        ("spacing", "after", "x"),
        ("fldChar", "fldCharType", "begin"),
        ("fldChar", "fldCharType", "separate"),
        ("fldChar", "fldCharType", "end"),
        ("rFonts", "asciiTheme", "majorHAnsi"),
        ("rFonts", "ascii", ""),
        ("br", "type", "page"),
        ("b", "val", "0"),
    ]);
    prop_oneof![
        empty.prop_map(|e| format!("<w:{e}/>")),
        valued.prop_map(|(e, a, v)| format!("<w:{e} w:{a}=\"{v}\"/>")),
        (0u8..10, 0u8..4).prop_map(|(level, num)| format!("<w:numPr><w:ilvl w:val=\"{level}\"/><w:numId w:val=\"{num}\"/></w:numPr>")),
        Just("&amp;&#x1F600;&lt;".to_string()),
        "[a-z ]{0,6}",
    ]
}

/// Control words the RTF reader knows, and one it doesn't.
const RTF_WORDS: &str = "par line pard plain b i ul ulnone fs f cf u uc qc qj li fi sb sa rtlpar cell row tab fonttbl colortbl red blue \
                         pict bin deff super sub up dn scaps caps ansi ansicpg mac pc pca fcharset cpg stylesheet upr ud zzunknown \
                         footnote ftnalt chftn v header headerl \
                         headerr headerf footer footerf facingp titlepg sectd sect deleted revised chpgn field fldinst fldrslt \
                         line intbl ls ilvl listtext pntext pn pnlvl pnlvlblt pnlvlcont pnseclvl pndec pnprev \
                         pnrestart pnstart pnhang pnindent pnf pntxta pntxtb listtable list listlevel listid listoverridetable \
                         listoverride lfolevel levelstartat levelnfcn levellegal leveltext \
                         trowd trleft tcelld cellx clmgf clmrg clvmgf clvmrg cldel itap nestcell nestrow nesttableprops nonesttables";

/// A row of a table or of a nested one: its cells, some hidden or with several paragraphs or a note, and
/// their definitions before them, after them or both, with merged and deleted cells and edges in or out of order.
fn arb_rtf_row() -> impl Strategy<Value = Vec<u8>> {
    let merge = prop::sample::select(vec![
        "",
        "",
        "\\clmgf",
        "\\clmrg",
        "\\clvmgf",
        "\\clvmrg",
        "\\clmgf\\clvmgf",
        "\\clmrg\\clvmrg",
        "\\cldel",
        "\\cldel\\clmgf",
        "\\cldel\\clvmgf",
    ]);
    let edge = prop_oneof![6 => (1i64..5).prop_map(|n| n * 100), 1 => prop::sample::select(vec![-1, i64::from(i32::MAX), i64::from(i32::MIN)])];
    let cell = (merge, edge).prop_map(|(words, right)| format!("{words}\\cellx{right}"));
    let definitions = || {
        let left = prop::sample::select(vec!["", "\\trleft100", "\\trleft-2147483648"]);
        (left, prop::collection::vec(cell.clone(), 0..5)).prop_map(|(left, cells)| format!("\\trowd{left}{}", cells.concat()))
    };
    let text = prop::sample::select(vec![
        "",
        "a",
        "b\\par c",
        "d\\line ",
        "\\ls1 e",
        "{\\listtext 1.\\tab}f",
        "{\\v g}",
        "\\'93",
        "\\chftn{\\footnote\\trowd\\clmgf\\cellx1\\clmrg\\cellx2\\intbl\\chftn h\\cell i\\cell\\row}",
        "{\\header\\trowd\\clmgf\\cellx1\\clmrg\\cellx2\\intbl j\\cell k\\cell\\row}",
    ]);
    let depth = prop::sample::select(vec![1, 1, 2, 2, 3, 65]);
    (depth, prop::option::of(definitions()), prop::collection::vec((text, any::<bool>()), 0..5), prop::option::of(definitions())).prop_map(
        |(depth, before, texts, after)| {
            let (before, after) = (before.unwrap_or_default(), after.unwrap_or_default());
            let mark = if depth > 1 { "\\nestcell" } else { "\\cell" };
            let cell = |(text, hidden): &(&str, bool)| if *hidden { format!("{text}{{\\v{mark}}}") } else { format!("{text}{mark} ") };
            let cells: String = texts.iter().map(cell).collect();
            let row = if depth > 1 { format!("{{\\*\\nesttableprops{after}\\nestrow}}") } else { format!("{after}\\row ") };
            format!("{before}\\pard\\intbl\\itap{depth} {cells}{row}").into_bytes()
        },
    )
}

/// A pair of list tables, whose levels have number formats, starts, indents and texts in or out of
/// range, and paragraphs in their lists, some in table cells, in notes or headers, or with hidden
/// marks.
fn arb_rtf_lists() -> impl Strategy<Value = Vec<u8>> {
    let number = || prop_oneof![4 => 0i64..12, 1 => prop::sample::select(vec![-1, 23, 62, 255, i64::from(i32::MAX), i64::from(i32::MIN)])];
    let text = prop::collection::vec(prop::sample::select(vec!["\\'00", "\\'01", "\\'08", "%", "1", ".", "\\'b7", "\\u-3913 ?", "\\tab "]), 0..5);
    let level = (number(), number(), number(), number(), text).prop_map(|(format, start, jc, indent, text)| {
        let (length, text) = (text.len(), text.concat());
        format!(
            "{{\\listlevel\\levelnfcn{format}\\levelstartat{start}\\leveljcn{jc}{{\\leveltext\\'{length:02}{text};}}\\f1\\li{indent}\\fi-{indent}}}"
        )
    });
    let list = prop::collection::vec(level.clone(), 0..11).prop_map(|levels| format!("{{\\list{}\\listid1}}", levels.concat()));
    let change =
        (number(), level).prop_map(|(start, level)| format!("{{\\lfolevel\\listoverridestartat\\listoverrideformat\\levelstartat{start}{level}}}"));
    let given = (1..4, prop::collection::vec(change, 0..11))
        .prop_map(|(ls, changes): (i32, _)| format!("{{\\listoverride\\listid1{}\\ls{ls}}}", changes.concat()));
    let end = prop::sample::select(vec!["\\par ", "\\line ", "{\\v\\par}", "\\cell ", "\\row ", "\\sect "]);
    let marker = prop::sample::select(vec![
        "",
        "{\\listtext 1.\\tab}",
        "{\\*\\pn\\pnlvl2\\pndec\\pnprev{\\pntxta .}}",
        "{\\*\\pn\\pnlvlblt\\pnf1{\\pntxtb\\'b7}}",
        "{\\listtext 1.\\tab}\\chftn{\\footnote\\ls1\\chftn n\\par\\ls1 m}",
        "{\\header{\\listtext 1.\\tab}\\ls1 h\\chftn{\\footnote\\ls2 n}\\par}",
    ]);
    let para = (0..4, number(), marker, any::<bool>(), any::<bool>(), end).prop_map(|(ls, level, marker, table, rtl, end): (i32, _, _, _, _, _)| {
        let (table, rtl) = (if table { "\\intbl" } else { "" }, if rtl { "\\rtlpar" } else { "" });
        format!("\\pard{table}{rtl}\\ls{ls}\\ilvl{level}{marker} text{end}")
    });
    (prop::collection::vec(list, 1..3), prop::collection::vec(given, 0..4), prop::collection::vec(para, 0..12)).prop_map(|(lists, given, paras)| {
        let fonts = "{\\fonttbl{\\f0 Arial;}{\\f1\\fcharset2 Symbol;}}";
        let (lists, given, paras) = (lists.concat(), given.concat(), paras.concat());
        format!("{fonts}{{\\*\\listtable{lists}}}{{\\*\\listoverridetable{given}}}{paras}").into_bytes()
    })
}

/// A piece of an RTF file: a brace, a control word the reader knows or doesn't (with a parameter
/// in or out of range, or none), a control symbol, text or raw bytes.
fn arb_rtf_token() -> impl Strategy<Value = Vec<u8>> {
    let words = prop::sample::select(RTF_WORDS.split_whitespace().collect::<Vec<_>>());
    let param = prop::option::of(prop_oneof![-70_000i64..70_000, Just(i64::from(i32::MAX)), Just(-99_999_999_999)]);
    let word = |(w, p, space): (&str, Option<i64>, bool)| {
        let p = p.map(|v| v.to_string()).unwrap_or_default();
        format!("\\{w}{p}{}", if space { " " } else { "" }).into_bytes()
    };
    prop_oneof![
        Just(b"{".to_vec()),
        Just(b"}".to_vec()),
        Just(b"\\*".to_vec()),
        Just(b";".to_vec()),
        (words, param, any::<bool>()).prop_map(word),
        // Code pages the reader knows, with lead and trail bytes of the double-byte ones.
        prop::sample::select(vec!["\\ansicpg932 ", "\\ansicpg1251 ", "\\fcharset128 ", "\\fcharset0 ", "\\cpg950 ", "\\'93", "\\'93\\'fa"])
            .prop_map(|s| s.as_bytes().to_vec()),
        prop::sample::select(vec!["\\'e9", "\\'9", "\\~", "\\-", "\\_", "\\\\", "\\{", "\\}", "\\\r\n", "\\|"]).prop_map(|s| s.as_bytes().to_vec()),
        "[a-z ]{0,6}".prop_map(String::into_bytes),
        prop::collection::vec(any::<u8>(), 0..4),
    ]
}
