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
    let dict =
        format!("<< /Type /XObject /Subtype /Image /Width {SIDE} /Height {SIDE} /ColorSpace /DeviceRGB /BitsPerComponent 8 /Length {length} >>");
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
        let excerpt = excerpt(Source::File(file), |_| Some(pages.to_vec())).unwrap();
        assert!(!file.is_held_whole());
        excerpt
    })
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

/// `file` with an update that writes its page `number` again to draw image `image`.
fn updated(mut file: Vec<u8>, number: usize, image: usize) -> Vec<u8> {
    let previous = rfind(&file, b"startxref").and_then(|at| Lexer::at(&file, at + 9).next()).map(|t| t.1).unwrap();
    let previous = String::from_utf8(file[previous..].iter().copied().take_while(u8::is_ascii_digit).collect()).unwrap();
    let at = file.len();
    write!(
        file,
        "{number} 0 obj\n<< /Type /Page /Parent 2 0 R /MediaBox [0 0 100 100] /Contents {} 0 R /Resources << /XObject << /Im {image} 0 R >> >> >>\nendobj\n",
        number + 1
    )
    .unwrap();
    let xref = file.len();
    write!(file, "xref\n{number} 1\n{at:010} 00000 n \ntrailer\n<< /Size 20 /Root 1 0 R /Prev {previous} >>\nstartxref\n{xref}\n%%EOF\n").unwrap();
    file
}

/// The newest revision of an object counts, and an image that only an older one drew is left out also
/// when all the pages are asked for.
#[test]
fn the_newest_revision_of_a_page_is_read() {
    let first = first_extra(2);
    let file = updated(two_pages(), 3, first + 1);
    let part = excerpt_of(&file, &[0, 1]).unwrap();
    assert!(holds(&part, "bbbb") && !holds(&part, "aaaa"));
    assert_eq!(imported(&part, 0), imported(&file, 0));
}

/// A PDF whose dictionaries are in an object stream, and whose cross-reference stream has the predictor
/// that writers use. Its two pages draw an image each.
fn compressed() -> Vec<u8> {
    let packed = [
        "<< /Type /Catalog /Pages 2 0 R >>",
        "<< /Type /Pages /Kids [3 0 R 4 0 R] /Count 2 >>",
        "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 100 100] /Contents 6 0 R /Resources << /XObject << /Im 7 0 R >> >> >>",
        "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 100 100] /Contents 6 0 R /Resources << /XObject << /Im 8 0 R >> >> >>",
    ];
    let deflated = |data: &[u8]| {
        let mut encoder = flate2::write::ZlibEncoder::new(vec![], flate2::Compression::default());
        encoder.write_all(data).unwrap();
        encoder.finish().unwrap()
    };
    let (mut index, mut objects) = (String::new(), String::new());
    for (i, object) in packed.iter().enumerate() {
        index += &format!("{} {} ", i + 1, objects.len());
        objects += &format!("{object} ");
    }
    let data = deflated(format!("{index}{objects}").as_bytes());
    let mut stream = format!("<< /Type /ObjStm /N {} /First {} /Filter /FlateDecode /Length {} >>\nstream\n", packed.len(), index.len(), data.len());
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
    let xref = file.len();
    rows.push(place(&file));
    let mut above = [0; 6];
    let mut predicted = vec![];
    for row in &rows {
        predicted.push(2);
        predicted.extend(row.iter().zip(above).map(|(byte, up)| byte.wrapping_sub(up)));
        above = *row;
    }
    let data = deflated(&predicted);
    let parms = "/Filter /FlateDecode /DecodeParms << /Predictor 12 /Columns 6 >>";
    write!(file, "9 0 obj\n<< /Type /XRef /Size 10 /W [1 4 1] /Root 1 0 R {parms} /Length {} >>\nstream\n", data.len()).unwrap();
    file.extend_from_slice(&data);
    write!(file, "\nendstream\nendobj\nstartxref\n{xref}\n%%EOF\n").unwrap();
    file
}

#[test]
fn pages_in_an_object_stream_are_read() {
    let file = compressed();
    let part = excerpt_of(&file, &[1]).unwrap();
    assert!(holds(&part, "bbbb") && !holds(&part, "aaaa"));
    assert_eq!(imported(&part, 1), imported(&file, 1));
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
    // A `Pages` of another generation refers to nothing, and the reader then takes the pages in file order.
    let mut astray = file.clone();
    let pages = b"/Pages 2 0 R";
    let at = astray.windows(pages.len()).position(|w| w == pages).unwrap();
    astray[at + pages.len() - 3] = b'1';
    assert_eq!(excerpt_of(&astray, &[0]), None, "a catalog that refers to no page tree");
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
