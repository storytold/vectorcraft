//! Synthetic page-content regressions for the shared reader's windowed input.

use std::io::Write;

use crate::{ImportOptions, ImportReport, import_with_report};
use vectorcraft_doc::NodeKind;

fn stream(entries: &str, bytes: &[u8]) -> Vec<u8> {
    let mut out = format!("<< /Length {} {entries} >>\nstream\n", bytes.len()).into_bytes();
    out.extend_from_slice(bytes);
    out.extend_from_slice(b"\nendstream");
    out
}

/// A classic xref keeps the fixture's content-stream policy independent of xref decoding.
fn pdf(contents: &[Vec<u8>], resources: &str, catalog: &str, extra: &[Vec<u8>]) -> Vec<u8> {
    let refs = (0..contents.len()).map(|i| format!("{} 0 R", i + 4)).collect::<Vec<_>>().join(" ");
    let mut objects = vec![
        format!("<< /Type /Catalog /Pages 2 0 R {catalog} >>").into_bytes(),
        b"<< /Type /Pages /Kids [3 0 R] /Count 1 >>".to_vec(),
        format!("<< /Type /Page /Parent 2 0 R /MediaBox [0 0 100 100] /Resources << {resources} >> /Contents [{refs}] >>").into_bytes(),
    ];
    objects.extend_from_slice(contents);
    objects.extend_from_slice(extra);
    let mut out = b"%PDF-1.7\n".to_vec();
    let mut offsets = vec![0];
    for (i, object) in objects.iter().enumerate() {
        offsets.push(out.len());
        out.extend(format!("{} 0 obj\n", i + 1).bytes());
        out.extend_from_slice(object);
        out.extend_from_slice(b"\nendobj\n");
    }
    let xref = out.len();
    out.extend(format!("xref\n0 {}\n0000000000 65535 f \n", offsets.len()).bytes());
    for offset in offsets.iter().skip(1) {
        out.extend(format!("{offset:010} 00000 n \n").bytes());
    }
    out.extend(format!("trailer\n<< /Size {} /Root 1 0 R >>\nstartxref\n{xref}\n%%EOF\n", offsets.len()).bytes());
    out
}

fn open(bytes: &[u8]) -> ImportReport {
    import_with_report(bytes, &ImportOptions::default()).unwrap()
}

fn fills(report: &ImportReport) -> Vec<bool> {
    let mut fills = vec![];
    report.document.walk(|n| {
        if matches!(n.kind, NodeKind::Path { .. }) {
            fills.extend(n.appearance.fill().map(|f| f.overprint));
        }
    });
    fills
}

fn assert_incomplete(bytes: &[u8]) {
    let error = import_with_report(bytes, &ImportOptions::default()).expect_err("known incomplete content must fail");
    assert!(error.to_string().contains("PDF content is incomplete"), "{error}");
    assert!(error.to_string().contains("no document was imported"), "{error}");
}

#[test]
fn content_windows_preserve_layers_and_saved_overprint_state() {
    let mut content = b"/OC /Layer BDC q /On gs ".to_vec();
    // Force both the marked-content and graphics states to cross several 64 KiB windows.
    content.extend("q Q ".repeat(40_000).bytes());
    content.extend_from_slice(b"10 10 20 20 re f Q 40 10 20 20 re f EMC");
    let report = open(&pdf(
        &[stream("", &content)],
        "/Properties << /Layer 5 0 R >> /ExtGState << /On << /OP true /op true /OPM 1 >> >>",
        "/OCProperties << /OCGs [5 0 R] /D << /Order [5 0 R] >> >>",
        &[b"<< /Type /OCG /Name (Across windows) >>".to_vec()],
    ));
    assert_eq!(report.document.layers.len(), 1);
    assert_eq!(report.document.layers[0].name.as_deref(), Some("Across windows"));
    assert_eq!(fills(&report), [true, false]);
    assert!(report.warnings.is_empty(), "{:?}", report.warnings);
}

#[test]
fn long_operands_and_contents_array_boundaries_are_read_whole() {
    let mut first = b"/Span << /ActualText (".to_vec();
    first.extend(std::iter::repeat_n(b'a', 96_000));
    first.extend_from_slice(b") >> BDC 10 10");
    let report = open(&pdf(&[stream("", &first), stream("", b" 20 20 re f EMC\0 % trailing comment")], "", "", &[]));
    assert_eq!(fills(&report), [false]);
}

#[test]
fn inline_image_crossing_a_content_window_preserves_the_next_path() {
    let mut content = b"q 10 0 0 10 0 0 cm BI /W 300 /H 100 /CS /RGB /BPC 8 ID ".to_vec();
    content.extend(std::iter::repeat_n(127, 90_000));
    content.extend_from_slice(b" EI Q 20 20 30 30 re f");
    let report = open(&pdf(&[stream("", &content)], "", "", &[]));
    let mut images = 0;
    report.document.walk(|n| images += usize::from(matches!(n.kind, NodeKind::Image(_))));
    assert_eq!(images, 1);
    assert_eq!(fills(&report), [false]);
}

#[test]
fn undecidable_final_operands_are_rejected() {
    for tail in [b" 10 20".as_slice(), b" (unfinished", b" [1 2", b" << /Key"] {
        let mut content = b"10 10 20 20 re f".to_vec();
        content.extend_from_slice(tail);
        assert_incomplete(&pdf(&[stream("", &content)], "", "", &[]));
    }
}

#[test]
fn incomplete_instruction_window_limit_is_an_error() {
    let mut content = b"/Span << /ActualText (".to_vec();
    content.extend(std::iter::repeat_n(b'a', 4096));
    content.extend_from_slice(b") >> BDC 10 10 20 20 re f EMC");
    let bytes = pdf(&[stream("", &content)], "", "", &[]);
    assert_eq!(fills(&open(&bytes)), [false]);
    let old = crate::import_scan::TEST_MAX_WINDOW.replace(1024);
    // The override belongs to this thread; the public entry point uses a dedicated stack.
    let result = crate::import::read(&bytes, &ImportOptions::default());
    crate::import_scan::TEST_MAX_WINDOW.set(old);
    let error = result.unwrap_err().to_string();
    assert!(error.contains("one instruction or comment of a page takes 1024 bytes or more"), "{error}");
    assert!(error.contains("no document was imported"), "{error}");
}

/// The bytes stored for a page's content raise its operator limit: those of all its streams, one
/// listed again counted once, and neither what they decompress to nor the rest of the file.
#[cfg(target_pointer_width = "64")]
#[test]
fn only_the_stored_content_of_a_page_raises_its_operator_limit() {
    let read = |bytes: &[u8]| {
        let old = crate::import_scan::TEST_MAX_OPS.replace(60);
        let result = crate::import::read(bytes, &ImportOptions::default());
        crate::import_scan::TEST_MAX_OPS.set(old);
        result.map(|report| fills(&report)).map_err(|error| error.to_string())
    };
    // 402 operators in about 800 bytes.
    let content = format!("{}10 10 20 20 re f", "q Q ".repeat(200)).into_bytes();
    let part = stream("", &content);
    let parts = pdf(&[part.clone(), part.clone(), part], "", "", &[]);
    assert_eq!(read(&parts), Ok(vec![false; 3]));

    let listed = b"[4 0 R 5 0 R 6 0 R]";
    let at = parts.windows(listed.len()).position(|w| w == listed).unwrap();
    let mut again = parts;
    again[at..at + listed.len()].copy_from_slice(b"[4 0 R 4 0 R 4 0 R]");
    let error = read(&again).unwrap_err();
    assert!(error.contains(&format!("more than {} operators", content.len())), "{error}");

    let mut encoder = flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::default());
    encoder.write_all(&content).unwrap();
    let packed = encoder.finish().unwrap();
    assert!(packed.len() < 402, "{} bytes", packed.len());
    let error = read(&pdf(&[stream("/Filter /FlateDecode", &packed)], "", "", &[stream("", &[b' '; 4096])])).unwrap_err();
    assert!(error.contains(&format!("more than {} operators", packed.len().max(60))), "{error}");
}

/// The content of an encrypted page counts too.
#[cfg(target_pointer_width = "64")]
#[test]
fn the_content_of_an_encrypted_page_raises_its_operator_limit() {
    use vectorcraft_testkit::pdf::{PdfPage, pdf};

    let content = format!("{}10 10 20 20 re f", "q Q ".repeat(200));
    let bytes = pdf(&[PdfPage::new(100.0, 100.0, &content)], Some("pw"));
    let options = ImportOptions { password: Some("pw".into()), ..Default::default() };
    let old = crate::import_scan::TEST_MAX_OPS.replace(60);
    let result = crate::import::read(&bytes, &options);
    crate::import_scan::TEST_MAX_OPS.set(old);
    assert_eq!(fills(&result.unwrap()), [false]);
}

/// The limits on what a page's forms and marked content hold are for each chunk of the file: a file of more
/// chunks is read where there is memory for it, and else the error names the memory. A file of one
/// chunk, and one read where the free memory isn't known, keeps the limit of one chunk.
#[cfg(not(target_family = "wasm"))]
#[test]
fn the_limits_of_a_page_hold_for_each_chunk_of_the_file() {
    use crate::import_scan::{TEST_FORM_CONTENT_LIMIT, TEST_MAX_OPS, TEST_MAX_TAGS};
    use vectorcraft_doc::source::{with_art_chunk, with_free};

    let form = "/XObject << /Fm 5 0 R >>";
    let drawn = format!("{}10 10 20 20 re f", "q Q ".repeat(100));
    let forms = pdf(&[stream("", b"/Fm Do")], form, "", &[stream("/Type /XObject /Subtype /Form /BBox [0 0 100 100]", drawn.as_bytes())]);
    let tagged = format!("{}10 10 20 20 re f", "/Span BMC EMC ".repeat(20));
    let tags = pdf(&[stream("", tagged.as_bytes())], "", "", &[]);
    let read = |bytes: &[u8], chunk, free| {
        let result = with_free(free, None, || with_art_chunk(chunk, || crate::import::read(bytes, &ImportOptions::default())));
        result.map(|report| fills(&report)).map_err(|error| error.to_string())
    };
    let refused = |what: &str, bytes: &[u8], limit: &str| {
        for (chunk, free) in [(1 << 20, Some(1 << 40)), (10, None)] {
            let error = read(bytes, chunk, free).unwrap_err();
            assert!(error.contains(limit), "{what}, chunks of {chunk} bytes: {error}");
        }
        assert_eq!(read(bytes, 10, Some(1 << 40)), Ok(vec![false]), "{what}");
    };

    let old = TEST_MAX_OPS.replace(60);
    refused("operators", &forms, "more than 60 operators");
    let error = read(&forms, 10, Some(0)).unwrap_err();
    TEST_MAX_OPS.set(old);
    assert!(error.contains("not enough memory"), "{error}");

    let old = TEST_MAX_TAGS.replace(5);
    refused("marked content", &tags, "5 or more marked-content sequences");
    TEST_MAX_TAGS.set(old);

    let old = TEST_FORM_CONTENT_LIMIT.replace(Some(50));
    refused("form content", &forms, "more than 50 bytes of content");
    TEST_FORM_CONTENT_LIMIT.set(old);
}

/// Makes a form whose decoded content is owned by the reader.
#[cfg(not(target_family = "wasm"))]
fn filtered_form(entries: &str, content: &str) -> Vec<u8> {
    let mut encoder = flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::default());
    encoder.write_all(content.as_bytes()).unwrap();
    stream(&format!("/Type /XObject /Subtype /Form /BBox [0 0 100 100] /Filter /FlateDecode {entries}"), &encoder.finish().unwrap())
}

/// Nested forms need room for their content together. Successive forms can reuse that memory.
#[cfg(not(target_family = "wasm"))]
#[test]
fn nested_form_content_needs_free_memory() {
    use crate::import_scan::TEST_FORM_CONTENT_LIMIT;
    use vectorcraft_doc::source::{with_art_chunk, with_free};

    let form = |content: &str| filtered_form("", content);
    let outer = "q Q ".repeat(9);
    let inner = form("10 10 20 20 re f");
    let resources = "/XObject << /Outer 5 0 R /Inner 6 0 R >>";
    let nested = pdf(&[stream("", b"/Outer Do")], resources, "", &[form(&format!("{outer}/Inner Do")), inner.clone()]);
    let successive = pdf(&[stream("", b"/Outer Do /Inner Do")], resources, "", &[form(&outer), inner]);
    // Each form fits on its own, and both fixtures walk more than 50 bytes of form content.
    let old = TEST_FORM_CONTENT_LIMIT.replace(Some(50));
    let read = |bytes: &[u8], free| {
        with_free(Some(free), None, || with_art_chunk(10, || crate::import::read(bytes, &ImportOptions::default())))
            .map(|report| fills(&report))
            .map_err(|error| error.to_string())
    };
    assert_eq!(read(&nested, 1 << 40), Ok(vec![false]));
    assert_eq!(read(&successive, 0), Ok(vec![false]));
    let error = read(&nested, 0).unwrap_err();
    TEST_FORM_CONTENT_LIMIT.set(old);
    assert!(error.contains("not enough memory"), "{error}");
}

/// Hidden forms and mask artwork need room for nested decoded streams too.
#[cfg(not(target_family = "wasm"))]
#[test]
fn auxiliary_walks_need_free_memory_for_nested_content() {
    use crate::import_scan::{Ocgs, TEST_FORM_CONTENT_LIMIT, reopen_changes_visibility};
    use vectorcraft_doc::source::{Chunks, with_free};

    let resources = concat!(
        "/XObject << /Outer 5 0 R /Inner 6 0 R >> /Properties << /Hidden 7 0 R >> ",
        "/ExtGState << /GS << /SMask << /S /Alpha /G 5 0 R >> >> >>",
    );
    let catalog = "/OCProperties << /OCGs [7 0 R] /D << /OFF [7 0 R] >> >>";
    let outer = filtered_form("/Group << /S /Transparency /CS /DeviceGray >>", &format!("{}/Inner Do", "q Q ".repeat(9)));
    let inner = filtered_form("", "10 10 20 20 re f");
    let extras = [outer, inner, b"<< /Type /OCG /Name (Hidden) >>".to_vec()];
    for content in [b"/OC /Hidden BDC /Outer Do EMC".as_slice(), b"/GS gs 0 0 20 20 re f"] {
        let bytes = pdf(&[stream("", content)], resources, catalog, &extras);
        let file = crate::pages::open(&bytes, None).unwrap();
        let scan = |free| {
            with_free(Some(free), None, || {
                let mut ocgs = Ocgs::read(&file);
                reopen_changes_visibility(&file.pages()[0], &mut ocgs, file.decode_limits().max_decoded_stream(), Chunks::of(2, 1))
            })
        };
        let old = TEST_FORM_CONTENT_LIMIT.replace(Some(50));
        let with_room = scan(1 << 40);
        let without_room = scan(0);
        TEST_FORM_CONTENT_LIMIT.set(old);
        assert!(with_room.is_ok(), "{with_room:?}");
        let error = without_room.unwrap_err().to_string();
        assert!(error.contains("not enough memory"), "{error}");
    }
}

/// Borrowed form content counts against the work limit and needs no memory for a decoded buffer.
#[cfg(not(target_family = "wasm"))]
#[test]
fn borrowed_form_content_counts_as_work() {
    use crate::import_scan::TEST_FORM_CONTENT_LIMIT;
    use vectorcraft_doc::source::{with_art_chunk, with_free};

    let outer = format!("{}/Inner Do", "q Q ".repeat(9));
    let bytes = pdf(
        &[stream("", b"/Outer Do")],
        "/XObject << /Outer 5 0 R /Inner 6 0 R >>",
        "",
        &[stream("/Subtype /Form /BBox [0 0 100 100]", outer.as_bytes()), filtered_form("", "10 10 20 20 re f")],
    );
    let read = |chunk| with_free(Some(0), None, || with_art_chunk(chunk, || crate::import::read(&bytes, &ImportOptions::default())));
    let old = TEST_FORM_CONTENT_LIMIT.replace(Some(50));
    let multiple = read(10);
    let single = read(bytes.len() as u64);
    TEST_FORM_CONTENT_LIMIT.set(old);
    assert_eq!(fills(&multiple.unwrap()), [false]);
    let error = single.unwrap_err().to_string();
    assert!(error.contains("more than 50 bytes of content"), "{error}");
}

/// The same of the objects an import makes, except that a file of one chunk opens without those past the limit.
#[cfg(not(target_family = "wasm"))]
#[test]
fn the_objects_of_an_import_are_limited_for_each_chunk_of_the_file() {
    use vectorcraft_doc::source::{with_art_chunk, with_free};

    let squares: String = (0..20).map(|i| format!("0.{i:02} 0 0 rg {} 10 3 3 re f ", 4 * i)).collect();
    let bytes = pdf(&[stream("", squares.as_bytes())], "", "", &[]);
    let read = |chunk, free| {
        let old = crate::import::TEST_MAX_OBJECTS.replace(8);
        let result = with_free(free, None, || with_art_chunk(chunk, || crate::import::read(&bytes, &ImportOptions::default())));
        crate::import::TEST_MAX_OBJECTS.set(old);
        result.map(|report| (fills(&report).len(), report.warnings.iter().any(|w| w == crate::import::TOO_MANY_OBJECTS)))
    };
    assert_eq!(read(1 << 20, Some(1 << 40)).unwrap(), (8, true));
    assert_eq!(read(10, None).unwrap(), (8, true));
    assert_eq!(read(10, Some(1 << 40)).unwrap(), (20, false));
    let error = read(10, Some(0)).unwrap_err().to_string();
    assert!(error.contains("not enough memory"), "{error}");
}

/// The same pages have the same object limit when the reader takes an excerpt.
#[cfg(not(target_family = "wasm"))]
#[test]
fn an_excerpt_uses_the_object_limit_of_the_whole_file() {
    use vectorcraft_doc::source::{OpenFile, Source, with_art_chunk, with_free};
    use vectorcraft_testkit::pdf::{PdfPage, first_extra, pdf_with};

    let squares: String = (0..20).map(|i| format!("0.{i:02} 0 0 rg {} 10 3 3 re f ", 4 * i)).collect();
    let mut other = PdfPage::new(100.0, 100.0, "/Im Do");
    other.resources = format!("/XObject << /Im {} 0 R >>", first_extra(2));
    let image = format!(
        "<< /Subtype /Image /Width 1024 /Height 1024 /ColorSpace /DeviceGray /BitsPerComponent 8 /Length 1048576 >>\nstream\n{}\nendstream",
        "a".repeat(1 << 20),
    );
    let bytes = pdf_with(&[PdfPage::new(100.0, 100.0, &squares), other], &[&image], None);
    let dir = vectorcraft_testkit::TempDir::new("excerpt-object-limit");
    let path = dir.join("art.pdf");
    std::fs::write(&path, &bytes).unwrap();
    let file = OpenFile::open(&path).unwrap();
    let part = crate::excerpt(Source::File(&file), |_| Some(vec![0])).unwrap().unwrap();
    assert!(part.len() < bytes.len());

    let read = |bytes: &[u8], original_len| {
        let opts = ImportOptions { pages: Some(vec![0]), original_len, ..Default::default() };
        with_free(Some(1 << 40), None, || with_art_chunk(part.len() as u64, || crate::import::read(bytes, &opts))).map(|report| fills(&report).len())
    };
    let old = crate::import::TEST_MAX_OBJECTS.replace(8);
    let whole = read(&bytes, Some(1));
    let excerpt = read(&part, Some(bytes.len() as u64));
    let excerpt_alone = read(&part, None);
    crate::import::TEST_MAX_OBJECTS.set(old);
    assert_eq!(whole.unwrap(), 20);
    assert_eq!(excerpt.unwrap(), 20);
    assert_eq!(excerpt_alone.unwrap(), 8);
}

/// The limit reached is named, not what is left unread after it.
#[test]
fn a_form_that_draws_itself_is_refused_for_its_depth() {
    let bytes = pdf(
        &[stream("", b"/Fm Do")],
        "/XObject << /Fm 5 0 R >>",
        "",
        &[stream("/Type /XObject /Subtype /Form /BBox [0 0 100 100]", b"10 10 20 20 re f /Fm Do 40 40 20 20 re f")],
    );
    let error = import_with_report(&bytes, &ImportOptions::default()).unwrap_err().to_string();
    assert!(error.contains("draws forms more than 50 levels deep"), "{error}");
}

#[test]
fn failed_content_and_form_decoders_are_errors() {
    assert_incomplete(&pdf(&[stream("/Filter /ASCIIHexDecode", b"ZZ>")], "", "", &[]));
    assert_incomplete(&pdf(
        &[stream("", b"/Fm Do")],
        "/XObject << /Fm 5 0 R >>",
        "",
        &[stream("/Type /XObject /Subtype /Form /BBox [0 0 100 100] /Filter /ASCIIHexDecode", b"ZZ>")],
    ));
}

#[test]
fn truncated_flate_does_not_return_a_partial_document() {
    let mut encoder = flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::default());
    encoder.write_all(b"10 10 20 20 re f ").unwrap();
    let mut compressed = encoder.finish().unwrap();
    compressed.truncate(compressed.len() - 6);
    assert_incomplete(&pdf(&[stream("/Filter /FlateDecode", &compressed)], "", "", &[]));
}

#[test]
fn lower_document_decode_limit_rejects_run_length_prefixes() {
    let content = b"10 10 20 20 re f 40 40 20 20 re f";
    let mut encoded = vec![(content.len() - 1) as u8];
    encoded.extend_from_slice(content);
    encoded.push(128);
    for is_form in [false, true] {
        let bytes = if is_form {
            pdf(
                &[stream("", b"/Fm Do")],
                "/XObject << /Fm 5 0 R >>",
                "",
                &[stream("/Type /XObject /Subtype /Form /BBox [0 0 100 100] /Filter /RunLengthDecode", &encoded)],
            )
        } else {
            pdf(&[stream("/Filter /RunLengthDecode", &encoded)], "", "", &[])
        };
        assert_eq!(fills(&open(&bytes)), [false, false]);
        let mut options = crate::pages::open_options(bytes.len());
        options.decode_limits = options.decode_limits.with_max_decoded_stream(16);
        let error = crate::import::import_with_reader_options(&bytes, &ImportOptions::default(), &options).unwrap_err();
        assert!(error.to_string().contains("no document was imported"), "is_form={is_form}: {error}");
        assert_eq!(error.to_string().contains("a form of a page decodes to 16 bytes or more"), is_form, "{error}");
    }
}
#[test]
fn lowered_materialization_limit_rejects_incomplete_nested_content() {
    let content = format!("/Span << /A {}0{} >> BDC 10 10 20 20 re f EMC", "[".repeat(300), "]".repeat(300));
    let mut encoder = flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::default());
    encoder.write_all(content.as_bytes()).unwrap();
    let bytes = pdf(&[stream("/Filter /FlateDecode", &encoder.finish().unwrap())], "", "", &[]);
    let error = vectorcraft_testkit::with_stack(1 << 20, || {
        let mut options = crate::pages::open_options(bytes.len());
        options.decode_limits = options.decode_limits.with_max_decoded_stream(16);
        crate::import::import_with_reader_options(&bytes, &ImportOptions::default(), &options)
            .expect_err("bounded operand parsing must reject incomplete streamed content")
    });
    assert!(
        matches!(error, crate::PdfError::Parse(ref message) if message == "PDF content is incomplete or exceeds the reader's limits; no document was imported"),
        "{error}"
    );
}

#[test]
fn decoded_dictionary_delimiter_split_at_content_window_is_checked() {
    let mut content = vec![b' '; (64 << 10) - 1];
    content.extend(format!("{}0{} DP", "<< /A ".repeat(300), ">> ".repeat(300)).bytes());
    let mut encoder = flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::default());
    encoder.write_all(&content).unwrap();
    let bytes = pdf(&[stream("/Filter /FlateDecode", &encoder.finish().unwrap())], "", "", &[]);
    let error = import_with_report(&bytes, &ImportOptions::default()).unwrap_err();
    assert!(
        matches!(error, crate::PdfError::Parse(ref message) if message == "PDF content is incomplete or exceeds the reader's limits; no document was imported"),
        "{error}"
    );
}

/// An external image used by imported art warns once, including on a hidden layer the import recovers.
#[test]
fn an_image_whose_data_is_in_another_file_is_left_out_with_a_warning() {
    let image = "/Type /XObject /Subtype /Image /Width 1 /Height 1 /BitsPerComponent 8 /ColorSpace /DeviceGray /F (art.raw)";
    let external = stream(image, b"");
    let form = stream("/Type /XObject /Subtype /Form /BBox [0 0 100 100]", b"/Ext Do");
    let hidden = stream(&format!("{image} /OC 6 0 R"), b"");
    let group = b"<< /Type /OCG /Name (Off) >>".to_vec();
    let layers = "/OCProperties << /OCGs [6 0 R] /D << /Order [6 0 R] /OFF [6 0 R] >> >>";
    // A form with its own resources, in which `/Empty` is the image and not the page's empty form.
    let own = stream("/Type /XObject /Subtype /Form /BBox [0 0 100 100] /Resources << /XObject << /Empty 5 0 R >> >>", b"/Empty Do");
    let empty = stream("/Type /XObject /Subtype /Form /BBox [0 0 100 100]", b"");
    let xobjects = "/XObject << /Ext 5 0 R /Form 7 0 R /Hidden 8 0 R /Own 9 0 R /Empty 10 0 R /ExtForm 11 0 R >> /Properties << /Off 6 0 R >>";
    let external_form = stream("/Type /XObject /Subtype /Form /BBox [0 0 100 100] /F (art.raw)", b"");
    let extra = [external, group, form, hidden, own, empty, external_form];
    let square = "10 10 20 20 re f";
    for (content, with_layers, without_layers) in [
        ("q 50 0 0 50 0 0 cm /Ext Do /Ext Do Q", 1, 1),
        ("/Form Do", 1, 1),
        ("/Own Do", 1, 1),
        ("/Empty Do", 0, 0),
        ("/Hidden Do", 1, 0),
        ("/OC /Off BDC /Ext Do EMC", 1, 0),
        ("/ExtForm Do", 1, 1),
        // In clips that leave no area a form is skipped and an image is read.
        ("q 10 10 10 10 re W n 100 100 10 10 re W n /ExtForm Do Q", 0, 0),
        ("q 10 10 10 10 re W n 100 100 10 10 re W n /Ext Do Q", 1, 1),
        ("/Missing Do", 0, 0),
        ("", 0, 0),
    ] {
        let contents = [stream("", format!("{square} {content}").as_bytes())];
        let bytes = pdf(&contents, xobjects, layers, &extra);
        for (options, told) in
            [(ImportOptions::default(), with_layers), (ImportOptions { layers: false, ..ImportOptions::default() }, without_layers)]
        {
            let report = import_with_report(&bytes, &options).unwrap();
            assert_eq!(
                report.warnings.iter().filter(|w| *w == crate::import_image::EXTERNAL_DATA).count(),
                told,
                "{content}, layers={}: {:?}",
                options.layers,
                report.warnings
            );
            assert_eq!(fills(&report), [false], "{content}");
        }
    }
}

/// A tiling pattern whose cell has its data in another file.
const EXTERNAL_TILE: &str =
    "/Type /Pattern /PatternType 1 /PaintType 1 /TilingType 1 /BBox [0 0 5 5] /XStep 5 /YStep 5 /Resources << >> /F (tile.raw)";

/// External masks and tiling cells warn when used to draw. A cell finds images in its own resources only,
/// so one without any draws no image of the page and gives no warning. A stencil draws with the fill
/// pattern, and no other image does.
#[test]
fn external_masks_and_patterns_used_to_draw_warn() {
    let image = "/Type /XObject /Subtype /Image /Width 1 /Height 1 /ColorSpace /DeviceGray /BitsPerComponent 8";
    let stencil = "/Type /XObject /Subtype /Image /Width 1 /Height 1 /ImageMask true /BitsPerComponent 1";
    let group = "/Type /XObject /Subtype /Form /BBox [0 0 100 100] /Group << /S /Transparency /CS /DeviceGray >> /F (mask.raw)";
    let resources = "/ExtGState << /GS << /SMask << /S /Alpha /G 5 0 R >> >> >> /Pattern << /Tile 10 0 R /Bare 11 0 R >> \
        /XObject << /Soft 6 0 R /Hard 8 0 R /Raw 7 0 R /Stencil 12 0 R /Plain 13 0 R /Form 14 0 R >>";
    let bare = "/Type /Pattern /PatternType 1 /PaintType 1 /TilingType 1 /BBox [0 0 5 5] /XStep 5 /YStep 5";
    let extra = [
        stream(group, b""),
        stream(&format!("{image} /SMask 7 0 R"), &[127]),
        stream(&format!("{image} /F (soft.raw)"), b""),
        stream(&format!("{image} /Mask 9 0 R"), &[127]),
        stream(&format!("{stencil} /F (hard.raw)"), b""),
        stream(EXTERNAL_TILE, b""),
        stream(bare, b"0 0 2 2 re f /Raw Do"),
        stream(stencil, &[0]),
        stream(image, &[127]),
        stream("/Type /XObject /Subtype /Form /BBox [0 0 1 1]", b"/Stencil Do"),
    ];
    for (draw, warned) in [
        ("/GS gs 30 30 20 20 re f", true),
        ("20 0 0 20 30 30 cm /Soft Do", true),
        ("20 0 0 20 30 30 cm /Hard Do", true),
        ("/Pattern cs /Tile scn 30 30 20 20 re f", true),
        ("20 0 0 20 30 30 cm /Raw Do", true),
        ("/Pattern cs /Tile scn 20 0 0 20 30 30 cm /Stencil Do", true),
        ("/Pattern cs /Tile scn 20 0 0 20 30 30 cm /Form Do", true),
        ("/Pattern cs /Bare scn 30 30 20 20 re f 50 50 20 20 re f", false),
        // The fill color paints an image mask, and no other image.
        ("/Pattern cs /Tile scn 20 0 0 20 30 30 cm BI /W 1 /H 1 /IM true /BPC 1 /F /AHx ID 00> EI", true),
        ("/Pattern cs /Tile scn 20 0 0 20 30 30 cm BI /W 1 /H 1 /CS /G /BPC 8 /F /AHx ID 80> EI", false),
        ("/GS gs", false),
        ("/Pattern cs /Tile scn", false),
        ("/Pattern cs /Tile scn 20 0 0 20 30 30 cm /Plain Do", false),
        ("/Pattern CS /Tile SCN 20 0 0 20 30 30 cm /Stencil Do", false),
    ] {
        let contents = [stream("", format!("10 10 10 10 re f q {draw} Q").as_bytes())];
        let report = open(&pdf(&contents, resources, "", &extra));
        assert_eq!(external_data_notes(&report), usize::from(warned), "{draw}");
    }
}

/// A Type 3 glyph that sets its own colors strokes with the stroke pattern of its text until it sets a
/// stroke color. Any other glyph is painted in the fill paint of its text.
#[test]
fn glyphs_that_stroke_with_the_external_pattern_of_their_text_warn() {
    let font = "<< /Type /Font /Subtype /Type3 /FontBBox [0 0 10 10] /FontMatrix [0.1 0 0 0.1 0 0] \
        /FirstChar 97 /LastChar 102 /Widths [10 10 10 10 10 10] /Encoding << /Differences [97 /line /square /red /shape /form /nested] >> \
        /CharProcs << /line 7 0 R /square 8 0 R /red 9 0 R /shape 10 0 R /form 11 0 R /nested 12 0 R >> \
        /Resources << /Font << /U 14 0 R >> /XObject << /Line 13 0 R >> >> >>";
    let inner_font = "<< /Type /Font /Subtype /Type3 /FontBBox [0 0 10 10] /FontMatrix [0.1 0 0 0.1 0 0] \
        /FirstChar 97 /LastChar 97 /Widths [10] /Encoding << /Differences [97 /line] >> /CharProcs << /line 7 0 R >> >>";
    let extra = [
        stream(EXTERNAL_TILE, b""),
        font.as_bytes().to_vec(),
        stream("", b"10 0 d0 0 0 m 10 10 l S"),
        stream("", b"10 0 d0 0 0 10 10 re f"),
        stream("", b"10 0 d0 1 0 0 RG 0 0 m 10 10 l S"),
        stream("", b"10 0 0 0 10 10 d1 0 0 m 10 10 l S"),
        stream("", b"10 0 d0 /Line Do"),
        stream("", b"10 0 d0 BT /U 5 Tf (a) Tj ET"),
        stream("/Type /XObject /Subtype /Form /BBox [0 0 10 10]", b"0 0 m 10 10 l S"),
        inner_font.as_bytes().to_vec(),
    ];
    let pattern = "/Pattern CS /Tile SCN";
    for (before, glyphs, warned) in [
        (pattern, "a", 1),
        (pattern, "ba", 1),
        (pattern, "e", 1),
        (pattern, "f", 1),
        // The glyph was read before the pattern is set.
        ("BT /T 10 Tf 30 30 Td (a) Tj ET /Pattern CS /Tile SCN", "a", 1),
        ("", "a", 0),
        (pattern, "b", 0),
        (pattern, "c", 0),
        (pattern, "d", 0),
    ] {
        let contents = [stream("", format!("{before} BT /T 10 Tf 50 50 Td ({glyphs}) Tj ET").as_bytes())];
        let report = open(&pdf(&contents, "/Font << /T 6 0 R >> /Pattern << /Tile 5 0 R >>", "", &extra));
        assert_eq!(external_data_notes(&report), warned, "{before} ({glyphs})");
    }
}

/// How many warnings say that the file keeps data in other files.
fn external_data_notes(report: &ImportReport) -> usize {
    report.warnings.iter().filter(|w| *w == crate::import_image::EXTERNAL_DATA).count()
}

#[test]
fn a_readable_soft_mask_takes_priority_over_an_external_hard_mask() {
    let image = "/Type /XObject /Subtype /Image /Width 1 /Height 1 /ColorSpace /DeviceGray /BitsPerComponent 8";
    let hard = "/Type /XObject /Subtype /Image /Width 1 /Height 1 /ImageMask true /BitsPerComponent 1 /F (hard.raw)";
    let extra = [stream(&format!("{image} /SMask 6 0 R /Mask 7 0 R"), &[127]), stream(image, &[127]), stream(hard, b"")];
    let contents = [stream("", b"20 0 0 20 30 30 cm /Image Do")];
    let report = open(&pdf(&contents, "/XObject << /Image 5 0 R >>", "", &extra));
    assert!(!report.document.images.is_empty());
    assert!(!report.warnings.iter().any(|w| w == crate::import_image::EXTERNAL_DATA), "{:?}", report.warnings);
}

#[test]
fn empty_flate_stream_in_a_content_array_opens() {
    let flate = |content: &[u8]| {
        let mut encoder = flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::default());
        encoder.write_all(content).unwrap();
        stream("/Filter /FlateDecode", &encoder.finish().unwrap())
    };
    // A `/Length 0` Flate stream between the streams that draw: it holds no content.
    let contents = [flate(b"q 10 10 20 20 re f"), stream("/Filter /FlateDecode", b""), flate(b"Q 40 40 20 20 re f")];
    let bytes = pdf(&contents, "", "", &[]);
    assert_eq!(fills(&open(&bytes)), [false, false]);
    // A Flate stream whose `/Length` of 40 does not end at its `endstream`, leaving no data, is still refused.
    let missing = b"<< /Length 40 /Filter /FlateDecode >>\nstream\nendstream".to_vec();
    assert_incomplete(&pdf(&[flate(b"10 10 20 20 re f"), missing], "", "", &[]));
}
