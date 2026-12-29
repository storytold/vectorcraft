use std::cell::Cell;
use std::rc::Rc;

use vectorcraft_doc::cancel::{self, CancelToken};
use vectorcraft_doc::source::{OpenFile, READ_STEP, Source, SourceError, with_art_chunk, with_free};
use vectorcraft_testkit::TempDir;

use super::{BufRead as _, DataLines, EpsFile, LINE_PIECE, Marks, ReadError, STEP};
use crate::ps::{deflate, push_ascii85_comments};
use crate::{BEGIN_DATA, END_DATA, NATIVE, THUMBNAIL};

const HEADER: &str = "%!PS-Adobe-3.0 EPSF-3.0\n%%BoundingBox: 0 0 100 100\n%%EndComments\n";

/// `bytes` in a file on disk.
fn on_disk(bytes: &[u8]) -> (TempDir, OpenFile) {
    let dir = TempDir::new("eps-file");
    let path = dir.join("art.eps");
    std::fs::write(&path, bytes).unwrap();
    let file = OpenFile::open(&path).unwrap();
    (dir, file)
}

/// A data section `name` that carries `bytes`.
fn section(name: &str, bytes: &[u8]) -> String {
    let mut text = format!("{BEGIN_DATA}{name}\n");
    push_ascii85_comments(&mut text, bytes);
    text + END_DATA + "\n"
}

/// A binary header with these offsets and lengths of the program, the metafile and the TIFF preview,
/// then `rest`.
fn with_header(ranges: [(u32, u32); 3], rest: &[u8]) -> Vec<u8> {
    let mut file = vec![0xC5, 0xD0, 0xD3, 0xC6];
    for (at, len) in ranges {
        file.extend(at.to_le_bytes());
        file.extend(len.to_le_bytes());
    }
    file.extend([0xFF, 0xFF]);
    file.extend(rest);
    file
}

#[test]
fn a_binary_header_gives_the_ranges_of_the_program_and_the_previews() {
    let file = with_header([(30, 4), (34, 3), (37, 2)], b"%!PSwmfTI");
    let (_dir, open) = on_disk(&file);
    for source in [Source::Borrowed(&file), Source::File(&open)] {
        let eps = EpsFile::open(source).unwrap();
        assert_eq!(eps.program().unwrap().as_ref(), b"%!PS");
        assert_eq!(eps.metafile().unwrap().as_deref(), Some(b"wmf".as_slice()));
        assert_eq!(eps.tiff().unwrap().as_deref(), Some(b"TI".as_slice()));
    }
    assert!(!open.is_held_whole());
    // A preview without an offset or a length isn't there.
    let eps = with_header([(30, 4), (34, 0), (0, 2)], b"%!PS");
    let eps = EpsFile::open(Source::Borrowed(&eps)).unwrap();
    assert_eq!((eps.metafile().unwrap(), eps.tiff().unwrap()), (None, None));
    for outside in [with_header([(30, 5), (0, 0), (0, 0)], b"%!PS"), with_header([(30, 4), (0, 0), (u32::MAX, 9)], b"%!PS"), file[..12].to_vec()] {
        let refused = EpsFile::open(Source::Borrowed(&outside)).unwrap_err();
        assert!(matches!(&refused, ReadError::File(why) if why.contains("outside the file")), "{refused}");
    }
}

#[test]
fn a_mark_is_found_wherever_a_step_ends_in_it() {
    let end = "%AI9_PrintingDataEnd";
    let private = "%AI9_PrivateDataBegin";
    let programs = [
        format!("{HEADER}{}{end}\n{private}\nx", section(NATIVE, b"doc")),
        format!("{HEADER}{end}\r\n{private}\r\nx"),
        format!("{HEADER}{end}\n{private}"),
        // The private data has to follow the end of the printing program, each on a line of its own.
        format!("{HEADER}{end}\n\n{private}\nx"),
        format!("{HEADER}x{end}\n{private}\nx"),
        format!("{HEADER}{end}\n{private}s\nx"),
        format!("{HEADER}%%BeginPreview: 8 1 1 1\n%AI5_BeginLayer\n"),
        // A bitmap starts a line.
        format!("{HEADER}x%%BeginPreview: 8 1 1 1\n"),
        HEADER.to_string(),
        // Blanks before a section's name.
        format!("{HEADER}{BEGIN_DATA} \t{NATIVE}\n"),
        format!("{HEADER}{BEGIN_DATA}\n{NATIVE}\n"),
        // As many blanks as a step can end in, and one more.
        format!("{HEADER}{BEGIN_DATA}{}{NATIVE}\n", " ".repeat(34)),
        format!("{HEADER}{BEGIN_DATA}{}{NATIVE}\n", " ".repeat(35)),
    ];
    let mut found = vec![];
    for program in &programs {
        let mut whole = Marks::default();
        whole.look(program.as_bytes(), 0, true);
        let (_dir, open) = on_disk(program.as_bytes());
        let eps = EpsFile::open(Source::File(&open)).unwrap();
        for step in [1, 3, 64, 100, STEP] {
            assert_eq!(eps.marks_by(step).unwrap(), whole, "{program}, {step} bytes at a time");
        }
        found.push((whole.native.is_some(), whole.private, whole.editable, whole.layers, whole.bitmap.is_some()));
    }
    let expected = [
        (true, true, true, false, false),
        (false, true, true, false, false),
        (false, true, true, false, false),
        (false, true, false, false, false),
        (false, true, false, false, false),
        (false, true, false, false, false),
        (false, false, false, true, true),
        (false, false, false, false, false),
        (false, false, false, false, false),
        (true, false, false, false, false),
        (false, false, false, false, false),
        (true, false, false, false, false),
        (false, false, false, false, false),
    ];
    assert_eq!(found, expected);
}

/// The bitmap is read from its line on, past the first step when it is longer, without the rest.
#[test]
fn a_preview_bitmap_is_read_without_the_program_around_it() {
    for rows in [1, 10_000] {
        let bitmap = format!("%%BeginPreview: 8 1 1 1\n{}%%EndPreview\n", format!("% {}\n", "0".repeat(60)).repeat(rows));
        let program = format!("{HEADER}x{bitmap}{bitmap}{}", "0 pop\n".repeat(1 << 18));
        let (_dir, open) = on_disk(program.as_bytes());
        for source in [Source::Borrowed(program.as_bytes()), Source::File(&open)] {
            let text =
                EpsFile::open(source).unwrap().with_bitmap(|text| text.starts_with(bitmap.as_bytes()).then(|| text.to_vec())).unwrap().unwrap();
            assert!(text.starts_with(bitmap.as_bytes()), "{rows} rows");
            if matches!(source, Source::File(_)) {
                assert!(text.len() < program.len() / 2, "{} bytes for {rows} rows", text.len());
            }
        }
    }
    assert_eq!(EpsFile::open(Source::Borrowed(HEADER.as_bytes())).unwrap().with_bitmap(|text| Some(text.len())).unwrap(), None);
}

#[test]
fn a_bitmap_without_an_end_comment_leaves_the_program_on_disk() {
    for (samples, complete) in [("% f0\n% 0f\n", true), ("% f0\n% 0\n", false)] {
        let bitmap = format!("%%BeginPreview: 8 2 1 2\n{samples}");
        let program = format!("{HEADER}{bitmap}{}", "0 pop\n".repeat(1 << 18));
        let (_dir, open) = on_disk(program.as_bytes());
        let eps = EpsFile::open(Source::File(&open)).unwrap();
        let held = Cell::new(0);
        let decoded = eps
            .with_bitmap(|text| {
                held.set(held.get().max(text.len()));
                craft_eps::epsi(text)
            })
            .unwrap();
        assert_eq!(decoded, craft_eps::epsi(bitmap.as_bytes()));
        assert_eq!(decoded.is_some(), complete);
        assert!(held.get() < program.len() / 2, "{} bytes held", held.get());
    }
}

#[test]
fn a_native_document_is_unpacked_from_its_section() {
    let document = b"a native document ".repeat(5000);
    let packed = deflate(&document);
    let whole = format!("{HEADER}{}{}", section(THUMBNAIL, b"png"), section(NATIVE, &packed));
    let crlf = whole.replace('\n', "\r\n");
    let no_end = whole.replace(END_DATA, "%end");
    let damaged = format!("{HEADER}{}", section(NATIVE, packed.get(..packed.len() / 2).unwrap()));
    let not_a_line = format!("{HEADER}x{}", section(NATIVE, &packed));
    let spaced = whole.replace(&format!("{BEGIN_DATA}{NATIVE}"), &format!("{BEGIN_DATA} {NATIVE}"));
    assert_ne!(spaced, whole);
    let cases = [
        (&whole, true, true),
        (&crlf, true, true),
        (&spaced, true, true),
        (&no_end, true, false),
        (&damaged, true, false),
        (&not_a_line, true, false),
    ];
    for (program, has, reads) in cases {
        let (_dir, open) = on_disk(program.as_bytes());
        let eps = EpsFile::open(Source::File(&open)).unwrap();
        let native = eps.native().unwrap();
        assert_eq!((eps.has_native().unwrap(), native.is_some()), (has, reads));
        assert!(native.is_none_or(|native| native == document));
        assert_eq!(crate::native(program.as_bytes()).is_some(), reads, "from memory");
        assert!(!open.is_held_whole());
    }
    assert_eq!(crate::thumbnail(whole.as_bytes()).as_deref(), Some(b"png".as_slice()));
    assert_eq!(crate::thumbnail(no_end.as_bytes()), None);
    assert_eq!(EpsFile::open(Source::Borrowed(HEADER.as_bytes())).unwrap().native().unwrap(), None);
}

/// The largest native document is one for each chunk of the program. One larger than a chunk's needs free
/// memory, and a file without it isn't one with a damaged document.
#[cfg(not(target_family = "wasm"))]
#[test]
fn a_native_document_larger_than_one_chunk_holds_needs_memory() {
    let document = b"a native document ".repeat(5000);
    let program = format!("{HEADER}{}", section(NATIVE, &deflate(&document)));
    let read = |chunk, free, most| {
        let old = super::TEST_MAX_NATIVE.replace(most);
        let native = with_free(free, None, || with_art_chunk(chunk, || EpsFile::open(Source::Borrowed(program.as_bytes())).unwrap().native()));
        super::TEST_MAX_NATIVE.set(old);
        native.map(|native| native.map(|native| native == document))
    };
    let size = document.len() as u64;
    assert!(matches!(read(1 << 20, Some(1 << 40), size), Ok(Some(true))), "all that one chunk holds");
    assert!(matches!(read(1 << 20, Some(1 << 40), size - 1), Ok(None)), "one chunk");
    assert!(matches!(read(10, None, size - 1), Ok(None)), "memory that isn't known");
    assert!(matches!(read(10, Some(1 << 40), size / 5), Ok(Some(true))), "several chunks");
    assert!(matches!(read(10, Some(0), size - 1), Err(SourceError::Memory)), "no memory");
}

/// A file that can't be read isn't one with a damaged document.
#[test]
fn a_native_document_in_a_file_that_changed_is_an_error() {
    let program = format!("{HEADER}{}", section(NATIVE, &deflate(&(0..200_000u32).flat_map(u32::to_le_bytes).collect::<Vec<_>>())));
    let (dir, open) = on_disk(program.as_bytes());
    let eps = EpsFile::open(Source::File(&open)).unwrap();
    assert!(eps.has_native().unwrap());
    std::fs::File::options().write(true).open(dir.join("art.eps")).unwrap().set_len(1000).unwrap();
    assert!(matches!(eps.native(), Err(SourceError::Changed)));
}

/// The header of a DCS file can be longer than what is read of it at first.
#[test]
fn the_plates_of_a_dcs_file_are_found_in_a_long_header() {
    let comments = format!("%%Creator: {}\n", "x".repeat(200)).repeat(2000);
    let dcs = format!("%!PS-Adobe-3.0 EPSF-3.0\n{comments}%%CyanPlate: art.C\n%%EndComments\n{}", "0 0 moveto\n".repeat(100));
    let (_dir, open) = on_disk(dcs.as_bytes());
    assert!(EpsFile::open(Source::File(&open)).unwrap().is_dcs().unwrap());
    // A comment after the header names no plate.
    let plain = format!("{HEADER}%%CyanPlate: art.C\n");
    let (_dir, open) = on_disk(plain.as_bytes());
    for source in [Source::Borrowed(plain.as_bytes()), Source::File(&open)] {
        assert!(!EpsFile::open(source).unwrap().is_dcs().unwrap());
    }
}

/// A data section on one long line is read in pieces. Only the start of a line can hold its `%` or
/// end the section.
#[test]
fn a_long_data_line_is_held_in_pieces() {
    // The second piece starts with what would end the section, and the third with a `%`.
    let filler = LINE_PIECE - 1;
    let line = format!("{}{END_DATA}{}", "!".repeat(filler), "%".repeat(3 * LINE_PIECE));
    let text = format!("{HEADER}{BEGIN_DATA}{NATIVE}\n%{line}\r\n{END_DATA}\nafter");
    let mut lines = DataLines::find(text.as_bytes(), NATIVE).unwrap().unwrap();
    let (mut read, mut longest) = (vec![], 0);
    loop {
        let piece = lines.fill_buf().unwrap();
        if piece.is_empty() {
            break;
        }
        longest = piece.len().max(longest);
        read.extend_from_slice(piece);
        let used = piece.len();
        lines.consume(used);
    }
    assert!(lines.ended);
    assert_eq!(longest, LINE_PIECE);
    assert!(read == line.as_bytes(), "{} of {} bytes", read.len(), line.len());

    // The line that starts a section is matched whole, however many blanks are around the name.
    let blanks = " ".repeat(LINE_PIECE);
    let first_line = |name: &str| {
        let text = format!("{BEGIN_DATA}{name}\n%one\n{END_DATA}\n{BEGIN_DATA}{NATIVE}\n%two\n{END_DATA}\n");
        let mut lines = DataLines::find(text.as_bytes(), NATIVE).unwrap().unwrap();
        String::from_utf8(lines.fill_buf().unwrap().to_vec()).unwrap()
    };
    for (name, line) in [
        (format!("{blanks}{NATIVE}{blanks}"), "one"),
        (format!("{NATIVE}{blanks}x"), "two"),
        (format!("nat{blanks}ive"), "two"),
        (THUMBNAIL.to_string(), "two"),
    ] {
        assert_eq!(first_line(&name), line, "{}", name.trim());
    }

    // The document of a section whose lines were joined still opens.
    let bytes: Vec<u8> = (0..200_000u32).map(|i| (i.wrapping_mul(2_654_435_761) >> 24) as u8).collect();
    let joined = crate::ps::ascii85(&bytes).replace(['\n', '\r'], "");
    assert!(joined.len() > 3 * LINE_PIECE);
    let text = format!("{BEGIN_DATA}{NATIVE}\n%{joined}\n{END_DATA}\n");
    assert_eq!(super::section(text.as_bytes(), NATIVE), Some(bytes));
}

/// DCS detection reads a long header once and stops before the program body.
#[test]
fn dcs_detection_reads_header_lines_in_order() {
    let head = format!("%!PS\r%%Title: {}\r\n%%PlateFile\r\n\r%%+ (Cyan) EPS #00042 +00013\r", "x".repeat(2 << 20));
    let program = format!("{head}0 {}\n%%BlackPlate: too-late\n", "pop ".repeat(1 << 20));
    let (_dir, open) = on_disk(program.as_bytes());
    let read = Rc::new(Cell::new(0));
    let count = Rc::clone(&read);
    let yes = cancel::scope(
        &CancelToken::new(),
        Some(Rc::new(move |done, _, step| {
            if step == READ_STEP {
                count.set(done);
            }
        })),
        || EpsFile::open(Source::File(&open)).unwrap().is_dcs().unwrap(),
    );
    assert!(yes);
    assert_eq!(yes, crate::dcs::read(program.as_bytes()).is_some());
    assert!((2 << 20..3 << 20).contains(&read.get()), "{} bytes reported read", read.get());

    for (program, expected) in [
        (b"%!PS\n0 pop\r%%BlackPlate: late".to_vec(), false),
        (b"%!PS\r%%EndComments extra\r%%BlackPlate: late".to_vec(), false),
        (b"% PS\n%%CyanPlate: art.C".to_vec(), false),
        (b"%!PS\n%%CyanPlate:\xa0art.C".to_vec(), true),
        (b"%!PS\n%%CyanPlate:\xc2\xa0".to_vec(), false),
        (b"%!PS\n%%CyanPlate:\xc2\xa0\xa0".to_vec(), true),
        (format!("%!PS\n%%PlateFile:{}(Cyan) EPS Local art.C\n", " ".repeat(5000)).into_bytes(), true),
        (format!("%!PS\n%%PlateFile:{}(Cyan) EPS Local art.C\n", " ".repeat(64 << 10)).into_bytes(), true),
        (format!("%!PS\n%%PlateFile: (Cyan){}EPS Local art.C\n", "\t ".repeat(1 << 20)).into_bytes(), true),
        (format!("%!PS\r{}%%CyanPlate: art.C", "%\n\n".repeat(9998)).into_bytes(), true),
        (format!("%!PS\r{}%%CyanPlate: art.C", "%\n\n".repeat(9999)).into_bytes(), false),
    ] {
        let (_dir, open) = on_disk(&program);
        assert_eq!(crate::dcs::read(&program).is_some(), expected);
        assert_eq!(EpsFile::open(Source::File(&open)).unwrap().is_dcs().unwrap(), expected);
    }
}
