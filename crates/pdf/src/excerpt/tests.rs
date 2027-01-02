//! Excerpts of files on disk, compared with the whole files.

use std::io::Write as _;

use vectorcraft_doc::cancel::{CancelToken, ProgressSink, scope};
use vectorcraft_doc::source::OpenFile;
use vectorcraft_testkit::TempDir;
use vectorcraft_testkit::pdf::{PdfPage, first_extra, pdf_with};

use super::*;
use crate::{ImportOptions, import_with_report};

/// The side in pixels of the square images of [`image`].
const SIDE: usize = 700;

/// The bytes of such an image, with no filter.
const DATA: usize = SIDE * SIDE * 3;

/// An RGB image XObject of [`DATA`] bytes, all of them the letter `fill`, whose dictionary gives `length`.
fn image(fill: &str, length: &str) -> String {
    rgb_image(fill, length, "")
}

fn rgb_image(fill: &str, length: &str, entries: &str) -> String {
    let dict = format!(
        "<< /Type /XObject /Subtype /Image /Width {SIDE} /Height {SIDE} /ColorSpace /DeviceRGB /BitsPerComponent 8 /Length {length} {entries}>>"
    );
    format!("{dict}\nstream\n{}\nendstream", fill.repeat(DATA))
}

/// A page that draws image XObject `number`.
fn page(number: usize) -> PdfPage {
    let mut page = PdfPage::new(100.0, 100.0, "q 50 0 0 50 10 10 cm /Im Do Q");
    page.resources = format!("/XObject << /Im {number} 0 R >>");
    page
}

/// Two pages, each with an image of its own. The length of the second image is an object.
fn two_pages() -> Vec<u8> {
    let first = first_extra(2);
    pdf_with(&[page(first), page(first + 1)], &[&image("a", &DATA.to_string()), &image("b", &format!("{} 0 R", first + 2)), &DATA.to_string()], None)
}

/// What `use_file` gives for a file on disk that holds `bytes`.
fn on_disk<T>(bytes: &[u8], use_file: impl FnOnce(&OpenFile) -> T) -> T {
    let dir = TempDir::new("pdf-excerpt");
    let path = dir.join("file.pdf");
    std::fs::write(&path, bytes).unwrap();
    use_file(&OpenFile::open(&path).unwrap())
}

/// The excerpt of a file with `bytes` for `pages`.
fn excerpt_of(bytes: &[u8], pages: &[usize]) -> Option<Vec<u8>> {
    on_disk(bytes, |file| {
        let source = Source::File(file);
        let excerpt = excerpt(source, |_| Some(pages.to_vec())).unwrap();
        source.finish().unwrap();
        assert!(!file.is_held_whole());
        excerpt
    })
}

/// Counts the pages of a PDF on disk without holding the file whole.
fn count_of(bytes: &[u8]) -> Option<usize> {
    on_disk(bytes, |file| {
        let source = Source::File(file);
        let count = page_count(source).unwrap();
        source.finish().unwrap();
        assert!(!file.is_held_whole());
        count
    })
}

#[test]
fn the_pages_of_a_small_pdf_with_a_cross_reference_table_are_counted() {
    let bytes = pdf_with(&[PdfPage::new(9.0, 9.0, ""), PdfPage::new(9.0, 9.0, "")], &[], None);
    assert!((bytes.len() as u64) < MIN_FILE);
    assert_eq!(count_of(&bytes), Some(2));
}

#[test]
fn counting_pages_skips_a_damaged_object_outside_the_page_tree() {
    let mut bytes = two_pages();
    let table = Table::read(Source::Borrowed(&bytes), MAX_ENTRIES).unwrap();
    let Place::At { offset, .. } = table.places[&(first_extra(2) as u32)] else { panic!("the image has no offset") };
    bytes[offset as usize] = b'x';
    assert_eq!(count_of(&bytes), Some(2));
    assert_eq!(excerpt_of(&bytes, &[0]), None);
}

/// `page` of the PDF `bytes` as a document, with the notes of its import.
fn imported(bytes: &[u8], page: usize) -> (serde_json::Value, Vec<String>) {
    let report = import_with_report(bytes, &ImportOptions { pages: Some(vec![page]), ..Default::default() }).unwrap();
    assert_eq!(report.document.images.len(), 1, "the page draws its image");
    (serde_json::to_value(&report.document).unwrap(), report.warnings)
}

fn holds(bytes: &[u8], text: &str) -> bool {
    bytes.windows(text.len()).any(|w| w == text.as_bytes())
}

/// Each page opens from its excerpt as from the whole file, which has the data of both images.
#[test]
fn a_page_opens_from_the_part_of_the_file_that_it_needs() {
    let file = two_pages();
    for (page, (own, other)) in [("aaaa", "bbbb"), ("bbbb", "aaaa")].into_iter().enumerate() {
        let part = excerpt_of(&file, &[page]).unwrap();
        assert_eq!(&part[..8], b"%PDF-1.5");
        assert!(part.len() < file.len() * 2 / 3, "{} of {} bytes", part.len(), file.len());
        assert!(holds(&part, own) && !holds(&part, other));
        assert_eq!(crate::info(&part, None).unwrap().pages.len(), 2);
        assert_eq!(imported(&part, page), imported(&file, page));
    }
}

/// The data of many small images that a page doesn't draw is not read to find where they end.
#[test]
fn the_data_of_small_images_is_left_unread() {
    const TILES: usize = 1000;
    let data = "a".repeat(64 * 64);
    let dict =
        format!("<< /Type /XObject /Subtype /Image /Width 64 /Height 64 /ColorSpace /DeviceGray /BitsPerComponent 8 /Length {} >>", data.len());
    let tile = format!("{dict}\nstream\n{data}\nendstream");
    let mut tiled = page(0);
    let tiles: Vec<String> = (0..TILES).map(|i| format!("/Im{i} {} 0 R", first_extra(2) + i)).collect();
    tiled.resources = format!("/XObject << {} >>", tiles.join(" "));
    let bytes = pdf_with(&[PdfPage::new(100.0, 100.0, "0 0 9 9 re f"), tiled], &[tile.as_str(); TILES], None);
    let read = std::rc::Rc::new(std::cell::Cell::new(0));
    let reported = std::rc::Rc::clone(&read);
    let sink: ProgressSink = std::rc::Rc::new(move |done, _, _| reported.set(done));
    let part = on_disk(&bytes, |file| scope(&CancelToken::new(), Some(sink), || excerpt(Source::File(file), |_| Some(vec![0])))).unwrap().unwrap();
    assert!(!holds(&part, "aaaa"));
    // Reported at each megabyte.
    assert!(read.get() < bytes.len() as u64 / 2, "{} of {} bytes", read.get(), bytes.len());
}

/// Appends a revision with the given objects.
fn updated(mut file: Vec<u8>, objects: &[(usize, String)]) -> Vec<u8> {
    let previous = last_section(Source::Borrowed(&file)).unwrap();
    let mut rows = String::new();
    for (number, object) in objects {
        let at = file.len();
        rows += &format!("{number} 1\n{at:010} 00000 n \n");
        write!(file, "{number} 0 obj\n{object}\nendobj\n").unwrap();
    }
    let xref = file.len();
    let size = objects.iter().map(|(number, _)| number + 1).max().unwrap().max(20);
    write!(file, "xref\n{rows}trailer\n<< /Size {size} /Root 1 0 R /Prev {previous} >>\nstartxref\n{xref}\n%%EOF\n").unwrap();
    file
}

#[test]
fn an_inherited_form_keeps_its_image_and_soft_mask() {
    let first = first_extra(2);
    let content = "q 50 0 0 50 10 10 cm /Im Do Q";
    let form = format!(
        "<< /Type /XObject /Subtype /Form /BBox [0 0 100 100] /Resources << /XObject << /Im {} 0 R >> >> /Length {} >>\nstream\n{content}\nendstream",
        first + 1,
        content.len()
    );
    let rgb = rgb_image("a", &DATA.to_string(), &format!("/SMask {} 0 R ", first + 2));
    let alpha = "m".repeat(SIDE * SIDE);
    let mask = format!(
        "<< /Type /XObject /Subtype /Image /Width {SIDE} /Height {SIDE} /ColorSpace /DeviceGray /BitsPerComponent 8 /Length {} >>\nstream\n{alpha}\nendstream",
        alpha.len()
    );
    let small = format!(
        "<< /Type /XObject /Subtype /Image /Width 101 /Height 10 /ColorSpace /DeviceGray /BitsPerComponent 8 /Length 1010 >>\nstream\n{}\nendstream",
        "s".repeat(1010)
    );
    let skipped = PdfPage { resources: format!("/XObject << /Im {} 0 R /Small {} 0 R >>", first + 3, first + 4), ..page(first + 3) };
    let file = pdf_with(&[PdfPage::new(100.0, 100.0, "/Fm Do"), skipped], &[&form, &rgb, &mask, &image("b", &DATA.to_string()), &small], None);
    let file = updated(
        file,
        &[
            (2, format!("<< /Type /Pages /Kids [3 0 R 5 0 R] /Count 2 /Resources << /XObject << /Fm {first} 0 R >> >> >>")),
            (3, "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 100 100] /Contents 4 0 R >>".into()),
        ],
    );
    let part = excerpt_of(&file, &[0]).unwrap();
    assert_eq!([holds(&part, "aaaa"), holds(&part, "mmmm"), holds(&part, "bbbb"), holds(&part, "ssss")], [true, true, false, true]);
    assert_eq!(imported(&part, 0), imported(&file, 0));
}

/// The newest revision of an object counts, and an image that only an older one drew is left out also
/// when all the pages are asked for.
#[test]
fn the_newest_revision_of_a_page_is_read() {
    let image = first_extra(2) + 1;
    let page = format!("<< /Type /Page /Parent 2 0 R /MediaBox [0 0 100 100] /Contents 4 0 R /Resources << /XObject << /Im {image} 0 R >> >> >>");
    let file = updated(two_pages(), &[(3, page)]);
    let part = excerpt_of(&file, &[0, 1]).unwrap();
    assert!(holds(&part, "bbbb") && !holds(&part, "aaaa"));
    assert_eq!(imported(&part, 0), imported(&file, 0));
}

/// An escaped structural key can change the meaning of a dictionary in the whole-file reader.
#[test]
fn escaped_page_tree_keys_have_no_excerpt() {
    let tree = |keys: &str| updated(two_pages(), &[(2, format!("<< /Type /Pages {keys} /Count 2 >>"))]);
    let plain = tree("/Kids [3 0 R 5 0 R] /Extra#20Name null");
    let part = excerpt_of(&plain, &[0]).unwrap();
    assert_eq!(imported(&part, 0), imported(&plain, 0));

    let escaped = tree("/Kids [3 0 R 5 0 R] /Ki#64s [5 0 R 3 0 R]");
    assert_eq!(excerpt_of(&escaped, &[0]), None);
}

/// The excerpt's cross-reference stream leaves a missing content reference unresolved.
#[test]
fn a_missing_content_object_keeps_its_number_free() {
    let first = first_extra(2);
    let missing = first + 3;
    let page = format!(
        "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 100 100] /Contents [4 0 R {missing} 0 R] /Resources << /XObject << /Im {first} 0 R >> >> >>"
    );
    let file = updated(two_pages(), &[(3, page)]);
    let part = excerpt_of(&file, &[0]).unwrap();
    let table = Table::read(Source::Borrowed(&part), MAX_ENTRIES).unwrap();
    assert_eq!(table.places.get(&(missing as u32)), None);
    assert_eq!(table.places.keys().next_back().copied(), Some(missing as u32 + 1));
}

/// An object that a revision frees stays out of the excerpt, until a later revision uses its number
/// again (ISO 32000-2, 7.5.4).
#[test]
fn an_object_that_a_revision_frees_is_not_brought_back() {
    let file = two_pages();
    let previous = last_section(Source::Borrowed(&file)).unwrap();
    let used = |file: &[u8]| Table::read(Source::Borrowed(file), MAX_ENTRIES).unwrap().places.into_keys().collect::<Vec<u32>>();
    // The last number is that of the excerpt's own cross-reference stream.
    let excerpt_uses = |file: &[u8]| {
        let mut numbers = used(&excerpt_of(file, &[0]).unwrap());
        numbers.pop();
        numbers
    };
    let all = used(&file);
    let without: Vec<u32> = all.iter().copied().filter(|number| *number != 4).collect();
    assert_eq!((all.len(), excerpt_uses(&file)), (without.len() + 1, all.clone()));
    for stream in [false, true] {
        let mut freed = file.clone();
        let xref = freed.len();
        let trailer = format!("/Size 20 /Root 1 0 R /Prev {previous}");
        if stream {
            let dict = format!("<< /Type /XRef /Index [0 1 4 1] /W [1 0 0] /Length 2 {trailer} >>");
            write!(freed, "19 0 obj\n{dict}\nstream\n\0\0\nendstream\nendobj\n").unwrap();
        } else {
            write!(freed, "xref\n0 1\n0000000004 65535 f \n4 1\n0000000000 00001 f \ntrailer\n<< {trailer} >>\n").unwrap();
        }
        write!(freed, "startxref\n{xref}\n%%EOF\n").unwrap();
        assert_eq!(excerpt_uses(&freed), without, "in a stream: {stream}");

        let again = updated(freed, &[(4, "<< /Length 6 >>\nstream\n/Im Do\nendstream".into())]);
        assert_eq!(excerpt_uses(&again), all, "in a stream: {stream}");
    }
}

/// The size of a classic section covers every object number listed in that section.
#[test]
fn a_classic_table_needs_a_valid_size() {
    let mut file = two_pages();
    let size = b"/Size 10";
    let at = file.windows(size.len()).position(|bytes| bytes == size).unwrap();
    file.splice(at..at + size.len(), b"/Size 1".iter().copied());
    assert_eq!(excerpt_of(&file, &[0]), None);
}

/// A repeated section offset or a new generation of an existing object requires a whole-file read.
#[test]
fn repeated_sections_and_conflicting_generations_have_no_excerpt() {
    let mut file = two_pages();
    let older = last_section(Source::Borrowed(&file)).unwrap();
    let trailer_end = rfind(&file, b">>").unwrap();
    let newer = file.len() + "/Prev 0000000000 ".len();
    file.splice(trailer_end..trailer_end, format!("/Prev {newer:010} ").bytes());
    append_free_section(&mut file, true, 10, &format!("/Prev {older}"));
    write!(file, "startxref\n{newer}\n%%EOF\n").unwrap();
    assert_eq!(excerpt_of(&file, &[0]), None);

    let mut file = updated(two_pages(), &[(20, "(older)".into())]);
    assert!(excerpt_of(&file, &[0]).is_some());
    let previous = last_section(Source::Borrowed(&file)).unwrap();
    let offset = file.len();
    file.extend_from_slice(b"20 1 obj\n(newer)\nendobj\n");
    let xref = file.len();
    write!(file, "xref\n20 1\n{offset:010} 00001 n \ntrailer\n<< /Size 21 /Root 1 0 R /Prev {previous} >>\nstartxref\n{xref}\n%%EOF\n").unwrap();
    assert_eq!(excerpt_of(&file, &[0]), None);
}

/// A length reference must name the generation of the number in the table.
#[test]
fn a_stream_length_must_reference_the_right_generation() {
    let first = first_extra(2);
    let file = |generation| {
        let length = format!("{} {generation} R", first + 1);
        pdf_with(&[PdfPage::new(100.0, 100.0, "0 0 9 9 re f"), page(first)], &[&image("b", &length), &DATA.to_string()], None)
    };
    assert!(excerpt_of(&file(0), &[0]).is_some());
    assert_eq!(excerpt_of(&file(1), &[0]), None);
}

#[test]
fn a_page_tree_must_have_unique_kids_and_a_bounded_depth() {
    let file = two_pages();
    let tree = |kids: &str| format!("<< /Type /Pages /Kids [{kids}] /Count 2 >>");
    for (why, kids) in [("repeated kid", "3 0 R 3 0 R"), ("cycle", "2 0 R 3 0 R")] {
        assert_eq!(excerpt_of(&updated(file.clone(), &[(2, tree(kids))]), &[0]), None, "{why}");
    }

    let first = 20;
    let mut chain = vec![(2, tree(&format!("{first} 0 R")))];
    chain.extend((first..first + MAX_TREE_DEPTH).map(|node| {
        let kid = if node + 1 == first + MAX_TREE_DEPTH { 3 } else { node + 1 };
        (node, tree(&format!("{kid} 0 R")))
    }));
    assert_eq!(excerpt_of(&updated(file, &chain), &[0]), None, "too deep");
}

fn deflated(data: &[u8]) -> Vec<u8> {
    let mut encoder = flate2::write::ZlibEncoder::new(vec![], flate2::Compression::default());
    encoder.write_all(data).unwrap();
    encoder.finish().unwrap()
}

#[test]
fn counting_pages_limits_the_combined_decoded_size_of_object_streams() {
    let first = b"3 0 << /Type /Page >>";
    let second = b"4 0 << /Type /Page >>";
    let mut bytes = Vec::new();
    let mut table = Table { places: BTreeMap::new(), bounds: BTreeSet::new(), root: (1, 0), info: None };
    for (number, data) in [(5, first), (6, second)] {
        let offset = bytes.len() as u64;
        table.places.insert(number, Place::At { offset, generation: 0 });
        table.bounds.insert(offset);
        let compressed = deflated(data);
        write!(bytes, "{number} 0 obj\n<< /Type /ObjStm /N 1 /First 4 /Filter /FlateDecode /Length {} >>\nstream\n", compressed.len()).unwrap();
        bytes.extend_from_slice(&compressed);
        bytes.extend_from_slice(b"\nendstream\nendobj\n");
    }
    table.bounds.insert(bytes.len() as u64);
    let file = Source::Borrowed(&bytes);
    let mut objects = PageObjects { file, table: &table, packs: HashMap::new(), room: first.len() + second.len() - 1, list_room: MAX_DECODED };
    assert!(matches!(objects.packed(5, 3, 0).unwrap().kind, Kind::Page));
    assert!(matches!(objects.packed(5, 3, 0).unwrap().kind, Kind::Page));
    assert_eq!(objects.room, second.len() - 1);
    assert!(matches!(objects.packed(6, 4, 0), Err(Stop::Whole)));
    objects.room += 1;
    assert!(matches!(objects.packed(6, 4, 0).unwrap().kind, Kind::Page));
    assert_eq!(objects.room, 0);
}

const PNG_XREF: &str = "/Filter /FlateDecode /DecodeParms << /Predictor 12 /Columns 6 >>";

/// A PDF whose dictionaries are in an object stream, and whose cross-reference stream has the predictor
/// that writers use. Its two pages draw an image each.
fn compressed(parms: &str, encode_xref: impl FnOnce(&[u8]) -> Vec<u8>) -> Vec<u8> {
    compressed_with_length(parms, encode_xref, None)
}

fn compressed_with_length(parms: &str, encode_xref: impl FnOnce(&[u8]) -> Vec<u8>, length_generation: Option<u16>) -> Vec<u8> {
    let packed = [
        "<< /Type /Catalog /Pages 2 0 R >>",
        "<< /Type /Pages /Kids [3 0 R 4 0 R] /Count 2 >>",
        "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 100 100] /Contents 6 0 R /Resources << /XObject << /Im 7 0 R >> >> >>",
        "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 100 100] /Contents 6 0 R /Resources << /XObject << /Im 8 0 R >> >> >>",
    ];
    let (mut index, mut objects) = (String::new(), String::new());
    for (i, object) in packed.iter().enumerate() {
        index += &format!("{} {} ", i + 1, objects.len());
        objects += &format!("{object} ");
    }
    let data = deflated(format!("{index}{objects}").as_bytes());
    let length = length_generation.map_or_else(|| data.len().to_string(), |generation| format!("9 {generation} R"));
    let mut stream = format!("<< /Type /ObjStm /N {} /First {} /Filter /FlateDecode /Length {length} >>\nstream\n", packed.len(), index.len());
    let mut file = b"%PDF-1.5\n".to_vec();
    let mut rows: Vec<[u8; 6]> = vec![[0; 6]];
    rows.extend((0..4u8).map(|i| [2, 0, 0, 0, 5, i]));
    let content = "q 50 0 0 50 10 10 cm /Im Do Q";
    let content = format!("<< /Length {} >>\nstream\n{content}\nendstream", content.len());
    let bodies = [content, image("a", &DATA.to_string()), image("b", &DATA.to_string())];
    let place = |file: &Vec<u8>| {
        let [a, b, c, d] = u32::try_from(file.len()).unwrap().to_be_bytes();
        [1, a, b, c, d, 0]
    };
    rows.push(place(&file));
    stream.insert_str(0, "5 0 obj\n");
    file.extend_from_slice(stream.as_bytes());
    file.extend_from_slice(&data);
    file.extend_from_slice(b"\nendstream\nendobj\n");
    for (i, body) in bodies.iter().enumerate() {
        rows.push(place(&file));
        write!(file, "{} 0 obj\n{body}\nendobj\n", i + 6).unwrap();
    }
    if length_generation.is_some() {
        rows.push(place(&file));
        write!(file, "9 0 obj\n{}\nendobj\n", data.len()).unwrap();
    }
    let xref = file.len();
    let xref_number = rows.len();
    rows.push(place(&file));
    let mut above = [0; 6];
    let mut predicted = vec![];
    for row in &rows {
        predicted.push(2);
        predicted.extend(row.iter().zip(above).map(|(byte, up)| byte.wrapping_sub(up)));
        above = *row;
    }
    let data = encode_xref(&predicted);
    write!(file, "{xref_number} 0 obj\n<< /Type /XRef /Size {} /W [1 4 1] /Root 1 0 R {parms} /Length {} >>\nstream\n", rows.len(), data.len())
        .unwrap();
    file.extend_from_slice(&data);
    write!(file, "\nendstream\nendobj\nstartxref\n{xref}\n%%EOF\n").unwrap();
    file
}

#[test]
fn pages_in_an_object_stream_are_read() {
    let mut file = compressed(PNG_XREF, deflated);
    file[..8].copy_from_slice(b"%PDF-1.7");
    assert_eq!(count_of(&file), Some(2));
    let part = excerpt_of(&file, &[1]).unwrap();
    assert_eq!(&part[..8], b"%PDF-1.7");
    assert!(holds(&part, "bbbb") && !holds(&part, "aaaa"));
    assert_eq!(imported(&part, 1), imported(&file, 1));
}

#[test]
fn pages_in_an_object_stream_with_an_indirect_length_are_counted() {
    let file = compressed_with_length(PNG_XREF, deflated, Some(0));
    assert_eq!(count_of(&file), Some(2));
}

#[test]
fn an_object_stream_whose_length_reference_names_another_generation_has_no_page_count() {
    let file = compressed_with_length(PNG_XREF, deflated, Some(1));
    assert_eq!(count_of(&file), None);
}

/// A compressed entry must point to the index of its own object.
#[test]
fn a_compressed_entry_at_another_objects_index_has_no_excerpt() {
    let file = compressed(PNG_XREF, |rows| {
        let mut rows = rows.to_vec();
        // The last byte of each predicted row gives the change in the index.
        rows[3 * 7 + 6] = 2;
        rows[4 * 7 + 6] = 0;
        deflated(&rows)
    });
    assert_eq!(excerpt_of(&file, &[0]), None);
    assert_eq!(count_of(&file), None);
}

/// An explicit cross-reference index still needs a valid size that covers its rows.
#[test]
fn an_explicit_index_needs_a_valid_size() {
    let file = compressed(&format!("{PNG_XREF} /Index [0 10]"), deflated);
    assert!(excerpt_of(&file, &[0]).is_some());
    let size = b"/Size 10";
    let at = file.windows(size.len()).position(|bytes| bytes == size).unwrap();
    for value in ["", "/Size -1", "/Size /Ten", "/Size 9"] {
        let mut file = file.clone();
        file.splice(at..at + size.len(), value.bytes());
        assert_eq!(excerpt_of(&file, &[0]), None, "{value:?}");
    }
}

#[test]
fn an_unreadable_structural_stream_has_no_excerpt() {
    let cases = [
        ("another filter", compressed("/Filter /ASCIIHexDecode", deflated)),
        ("another predictor", compressed("/Filter /FlateDecode /DecodeParms << /Predictor 2 /Columns 6 >>", deflated)),
        (
            "damaged Flate data",
            compressed(PNG_XREF, |rows| {
                let mut data = deflated(rows);
                data.pop();
                data
            }),
        ),
        ("incomplete predictor row", compressed(PNG_XREF, |rows| deflated(&rows[..rows.len() - 1]))),
        ("surplus decoded row", compressed(PNG_XREF, |rows| deflated(&[rows, &[0; 7]].concat()))),
    ];
    for (why, file) in cases {
        assert_eq!(excerpt_of(&file, &[0]), None, "{why}");
    }
}

#[test]
fn png_filters_restore_each_row() {
    let data = [0, 10, 21, 32, 1, 40, 216, 55, 2, 230, 21, 200, 3, 31, 252, 23, 4, 241, 27, 241];
    assert_eq!(without_predictor(&data, 3).unwrap(), [10, 21, 32, 40, 0, 55, 14, 21, 255, 38, 25, 163, 23, 50, 148]);
}

#[test]
fn free_rows_count_toward_the_limit_across_sections() {
    for (older_stream, newer_stream) in [(false, false), (true, true), (false, true), (true, false)] {
        let mut file = b"%PDF-1.5\n".to_vec();
        let older = file.len();
        append_free_section(&mut file, older_stream, 4, "");
        let newer = file.len();
        append_free_section(&mut file, newer_stream, 4, &format!("/Prev {older}"));
        write!(file, "startxref\n{newer}\n%%EOF\n").unwrap();
        let read = |limit| Table::read(Source::Borrowed(&file), limit).ok().map(|table| table.places.len());
        assert_eq!((read(1), read(3), read(4)), (None, None, Some(0)), "{older_stream}, {newer_stream}");
    }
}

fn append_free_section(file: &mut Vec<u8>, stream: bool, size: u32, prev: &str) {
    if stream {
        write!(
            file,
            "3 0 obj\n<< /Type /XRef /Size {size} /Index [0 1 2 1] /W [1 0 0] /Root 1 0 R /Length 2 {prev} >>\nstream\n\0\0\nendstream\nendobj\n"
        )
        .unwrap();
    } else {
        write!(file, "xref\n0 1\n0000000000 65535 f \n2 1\n0000000000 00000 f \ntrailer\n<< /Size {size} /Root 1 0 R {prev} >>\n").unwrap();
    }
}

/// Files that are read whole: the reader repairs them or tells what is wrong with them.
#[test]
fn a_file_without_an_excerpt_is_read_whole() {
    let file = two_pages();
    assert_eq!(excerpt_of(&file, &[0, 1]), None, "all of it is needed");
    assert_eq!(excerpt_of(&file, &[2]), None, "there is no such page");
    assert_eq!(excerpt_of(&file[..file.len() - 40], &[0]), None, "cut short");
    assert_eq!(excerpt_of(&[&file[..], b"% more"].concat(), &[0]), None, "more after the end");
    assert_eq!(excerpt_of(&[b"\n", &file[..]].concat(), &[0]), None, "every offset is off by one");
    let first = first_extra(2);
    let extra = [image("a", &DATA.to_string()), image("b", &(DATA - 9).to_string())];
    let damaged = pdf_with(&[page(first), page(first + 1)], &[&extra[0], &extra[1]], None);
    assert_eq!(excerpt_of(&damaged, &[0]), None, "a length that is wrong");
    let locked = pdf_with(&[page(first), page(first + 1)], &[&extra[0], &extra[0]], Some("pw"));
    assert_eq!(excerpt_of(&locked, &[0]), None, "encrypted");
    assert_eq!(count_of(&locked), None, "encrypted");
    // A `Pages` of another generation refers to nothing, and the reader then takes the pages in file order.
    let mut astray = file.clone();
    let pages = b"/Pages 2 0 R";
    let at = astray.windows(pages.len()).position(|w| w == pages).unwrap();
    astray[at + pages.len() - 3] = b'1';
    assert_eq!(excerpt_of(&astray, &[0]), None, "a catalog that refers to no page tree");
    assert_eq!(count_of(&astray), None, "a catalog that refers to no page tree");
    let small = pdf_with(&[PdfPage::new(9.0, 9.0, ""), PdfPage::new(9.0, 9.0, "")], &[], None);
    assert_eq!(excerpt_of(&small, &[0]), None, "short");
}

#[test]
fn a_canceled_read_is_an_error() {
    let token = CancelToken::new();
    token.cancel();
    let read = on_disk(&two_pages(), |file| scope(&token, None, || excerpt(Source::File(file), |_| Some(vec![0]))));
    assert!(matches!(read, Err(SourceError::Cancelled)));
}

/// Numbers that name one offset of an object stream share one read of it and one list of its references.
#[test]
fn objects_at_one_offset_are_read_once() {
    let pack = Pack { count: 3, first: 12, coding: Coding { flate: false, row: None } };
    let data = b"1 0 2 0 3 8 [4 0 R] [5 0 R]";
    let of_file: Vec<Object> = pack.objects(data, &[(1, 0), (2, 1), (3, 2)]).unwrap().into_iter().map(|(_, object)| object).collect();
    let mut decoded = DecodedPack { pack, data: data.to_vec(), index: pack.index(data).unwrap(), read: AtOffsets::new() };
    let mut room = MAX_DECODED;
    let of_pages: Vec<Object> = [(1, 0), (2, 1), (3, 2)].into_iter().map(|(number, at)| decoded.object(number, at, &mut room).unwrap()).collect();
    for objects in [of_file, of_pages] {
        let [first, same, other] = &objects[..] else { panic!("three objects are read") };
        assert_eq!([&first.refs[..], &same.refs[..], &other.refs[..]], [[4], [4], [5]]);
        assert!(Rc::ptr_eq(&first.refs, &same.refs) && !Rc::ptr_eq(&first.refs, &other.refs));
        let all = Objects::from([(1, first.clone()), (2, same.clone()), (3, other.clone())]);
        assert_eq!(reference_lists(&all).count(), 2);
    }
}

/// Offsets in the space before an object all lead to it. The lists read at each are held up to a limit, and
/// past it an object is read each time it is asked for.
#[test]
fn the_lists_of_objects_at_many_offsets_are_held_up_to_a_limit() {
    let pack = Pack { count: 3, first: 12, coding: Coding { flate: false, row: None } };
    let data = b"1 0 2 1 3 2   <</Type /Pages /Kids [4 0 R 5 0 R]>>";
    let mut decoded = DecodedPack { pack, data: data.to_vec(), index: pack.index(data).unwrap(), read: AtOffsets::new() };
    let one = decoded.object(1, 0, &mut 0).unwrap().list_bytes();
    assert_eq!(one, 4 * size_of::<u32>(), "the kids and the references");
    assert_eq!(decoded.read.len(), 0);
    let mut room = 2 * one + 1;
    for _ in 0..2 {
        for (number, at) in [(1, 0), (2, 1), (3, 2)] {
            assert_eq!(decoded.object(number, at, &mut room).unwrap().refs[..], [4, 5]);
        }
        assert_eq!((decoded.read.len(), room), (2, 1));
    }
}

/// Cancellation stops both reading a pack's index and looking up the wanted objects.
#[test]
fn a_canceled_pack_read_is_an_error() {
    let token = CancelToken::new();
    token.cancel();
    let coding = Coding { flate: false, row: None };
    for (pack, data) in [(Pack { count: 1, first: 4, coding }, b"1 0 2".as_slice()), (Pack { count: 0, first: 0, coding }, b"")] {
        let result = scope(&token, None, || pack.objects(data, &[(1, 0)]));
        assert!(matches!(result, Err(Stop::Source(SourceError::Cancelled))), "{result:?}");
    }
}
