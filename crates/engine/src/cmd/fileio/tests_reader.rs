//! Files that open from disk through the readers of their formats.

use serde_json::json;
use vectorcraft_doc::cancel::{CancelToken, ProgressSink, scope};
use vectorcraft_doc::source::{HEAD, READ_STEP, SourceError};
use vectorcraft_doc::{ImageBlob, ImageObject, Node, NodeKind};
use vectorcraft_testkit::TempDir;

use super::access::FILES_READ;
use super::load::load_source_with;
use super::*;
use crate::EngineError;

/// A folder with a native file `name` that shows an image of `len` bytes.
fn native_file(name: &str, len: usize) -> (TempDir, String) {
    let mut d = vectorcraft_doc::Document::new(100.0, 100.0);
    d.images.insert("k".into(), ImageBlob::new("image/png", vec![7; len]));
    let id = d.alloc_id();
    let image = ImageObject {
        key: "k".into(),
        width: 1,
        height: 1,
        xf: craft_geom::Affine::IDENTITY,
        link: None,
        placement: Default::default(),
        pixels: None,
    };
    let layer = d.layers[0].id;
    d.insert(Some(layer), 0, Node::new(id, NodeKind::Image(Box::new(image)))).unwrap();
    let dir = TempDir::new("reader");
    let path = dir.join(name);
    std::fs::write(&path, vectorcraft_format::save(&d, false)).unwrap();
    let path = path.to_string_lossy().into_owned();
    (dir, path)
}

/// Runs command `id` → the files it read whole.
fn read_whole(s: &mut Session, id: &str, p: Value) -> Vec<String> {
    FILES_READ.with(|r| r.borrow_mut().clear());
    s.execute(id, &p).unwrap();
    FILES_READ.with(|r| r.take())
}

#[test]
fn a_native_file_opens_reverts_and_starts_a_document_without_being_read_whole() {
    let (_dir, path) = native_file("art.vectorcraft", 1 << 10);
    let mut s = Session::new();
    assert_eq!(read_whole(&mut s, "file.newFromTemplate", json!({"path": path})), [""; 0]);
    assert_eq!(s.doc().unwrap().doc.images["k"].bytes.as_slice(), [7; 1 << 10]);
    assert_eq!(s.doc().unwrap().path, None);

    assert_eq!(read_whole(&mut s, "document.open", json!({"path": path})), [""; 0]);
    assert_eq!(s.doc().unwrap().path.as_deref(), Some(path.as_str()));
    s.execute("shape.rectangle", &json!({"x": 10, "y": 10, "width": 40, "height": 40})).unwrap();
    assert_eq!(s.doc().unwrap().doc.node_count(), 3);
    assert_eq!(read_whole(&mut s, "file.revert", json!({})), [""; 0]);
    assert_eq!(s.doc().unwrap().doc.node_count(), 2);
    assert_eq!(s.doc().unwrap().doc.images["k"].bytes.as_slice(), [7; 1 << 10]);
}

#[test]
fn a_file_with_options_or_the_name_of_a_text_file_is_read_whole() {
    let (_dir, path) = native_file("art.vectorcraft", 1 << 10);
    let mut s = Session::new();
    let read_in_parts = std::rc::Rc::new(std::cell::Cell::new(false));
    let reported = read_in_parts.clone();
    let sink: ProgressSink = std::rc::Rc::new(move |_, _, what| {
        if what == READ_STEP {
            reported.set(true);
        }
    });
    let files = scope(&CancelToken::new(), Some(sink), || read_whole(&mut s, "document.open", json!({"path": path, "colorMode": "cmyk"})));
    assert_eq!(files, [path.as_str()]);
    assert!(!read_in_parts.get(), "import options bypass the initial read for format detection");
    let head = std::fs::read(&path).unwrap();
    assert!(head.len() <= HEAD, "the initial read would report progress for this file");
    let within = |limit: usize| super::access::with_read_limit(limit, || super::access::open_document_file(&path).unwrap().is_some());
    assert!(within(head.len()) && !within(head.len() - 1), "a file past the limit of the command is not opened");
    // The directory at the end of a zipped drawing tells its format, whatever its name says.
    assert!(!opens_in_parts("art.vectorcraft", b"PK\x03\x04", &Value::Null));
    assert!(opens_in_parts("art.vectorcraft", &head, &Value::Null));
    assert!(opens_in_parts("renamed.svg", &head, &Value::Null), "the content tells the format");
    assert!(!opens_in_parts("art.txt", &head, &Value::Null));
    assert!(!opens_in_parts("art.vectorcraft", &head, &json!({"importer": "plugin.any"})));
    assert!(!opens_in_parts("art.svg", b"<svg xmlns=\"http://www.w3.org/2000/svg\"/>", &Value::Null));
}

/// A two-page PDF with a square RGB image on each page.
fn pdf_with_images(first_side: usize) -> Vec<u8> {
    use vectorcraft_testkit::pdf::{PdfPage, first_extra, pdf_with};
    let image = |fill: &str, side: usize| {
        let data = fill.repeat(side * side * 3);
        let size = format!("/Width {side} /Height {side} /ColorSpace /DeviceRGB /BitsPerComponent 8");
        format!("<< /Type /XObject /Subtype /Image {size} /Length {} >>\nstream\n{data}\nendstream", data.len())
    };
    let page = |image: usize| {
        let mut page = PdfPage::new(100.0, 100.0, "q 50 0 0 50 10 10 cm /Im Do Q");
        page.resources = format!("/XObject << /Im {image} 0 R >>");
        page
    };
    let first = first_extra(2);
    pdf_with(&[page(first), page(first + 1)], &[&image("a", first_side), &image("b", 700)], None)
}

/// The picked page of a PDF, `.ai` or `.ait` opens without the file being read whole, as the same page
/// of the file in memory does.
#[test]
fn a_picked_page_of_a_pdf_opens_without_the_file_being_read_whole() {
    // A whole-file read reports an intermediate step at 4 MiB.
    let bytes = pdf_with_images(1200);
    let options = LoadOptions { pages: Some("2".into()), ..Default::default() };
    for name in ["art.pdf", "art.ai", "art.ait", "art"] {
        let dir = TempDir::new("reader-pdf");
        let path = dir.join(name);
        std::fs::write(&path, &bytes).unwrap();
        let file = OpenFile::open(&path).unwrap();
        let path = path.to_string_lossy();
        let part = load_source_with(&path, reader::Source::File(&file), &options).unwrap();
        assert!(!file.is_held_whole(), "{name}");
        let whole = load_with(&path, &bytes, &options).unwrap();
        assert_eq!(part.doc.images.len(), 1, "{name}: the image of page 2");
        assert_eq!((part.format.id, part.warnings), (whole.format.id, whole.warnings));
        assert_eq!(serde_json::to_value(&part.doc).unwrap(), serde_json::to_value(&whole.doc).unwrap(), "{name}");

        for p in [json!({"path": path, "pages": "2"}), json!({"path": path, "page": 2})] {
            let mut s = Session::new();
            let read = std::rc::Rc::new(std::cell::Cell::new(0));
            let reported = read.clone();
            let sink: ProgressSink = std::rc::Rc::new(move |done, total, what| {
                if what == READ_STEP && done < total {
                    reported.set(reported.get().max(done));
                }
            });
            let whole = scope(&CancelToken::new(), Some(sink), || read_whole(&mut s, "document.open", p));
            assert_eq!(whole, [""; 0], "{name}");
            assert!((1..bytes.len() as u64 / 2).contains(&read.get()), "{name}: read {} bytes before completion", read.get());
            assert_eq!(s.doc().unwrap().doc.artboards.len(), 1);
        }
    }
}

/// Without pages to pick, with a reader that takes the whole file, and with an error to report, the
/// whole file is read.
#[test]
fn a_pdf_whose_parts_do_not_do_is_read_whole() {
    let dir = TempDir::new("reader-pdf-whole");
    let path = dir.join("art.pdf");
    std::fs::write(&path, pdf_with_images(700)).unwrap();
    let head = b"%PDF-1.4\n";
    assert!(opens_in_parts("art.pdf", head, &json!({"page": 1, "cropTo": "media", "linkPages": false})));
    assert!(opens_in_parts("art.pdf", head, &json!({"pages": "1", "params": {}})));
    for p in [
        json!({}),
        json!({"cropTo": "media"}),
        json!({"pages": "1", "linkPages": true}),
        json!({"pages": "1", "importer": "plugin.any"}),
        json!({"pages": "1", "params": {"a": 1}}),
    ] {
        assert!(!opens_in_parts("art.pdf", head, &p), "{p}");
    }
    let open = |pages: &str| {
        let file = OpenFile::open(&path).unwrap();
        let read = load_source_with("art.pdf", reader::Source::File(&file), &LoadOptions { pages: Some(pages.into()), ..Default::default() });
        (read.map(|read| read.doc.artboards.len()).map_err(|e| e.to_string()), file.is_held_whole())
    };
    assert_eq!(open("1-2"), (Ok(2), true));
    let (read, whole) = open("3");
    assert_eq!(read.unwrap_err(), "pages: range `3`: `3` is not a number from 1 to 2");
    assert!(whole);
}

/// A file whose reader takes all of it opens from disk as it does from memory.
#[test]
fn a_format_that_is_read_whole_opens_from_disk_as_from_memory() {
    let dir = TempDir::new("reader-whole");
    let path = dir.join("art.svg");
    // The root element comes after the first bytes that a file on disk gives, so they don't tell its format.
    let comment = "x".repeat(100 << 10);
    let svg = format!(
        "<?xml version=\"1.0\"?><!--{comment}--><svg xmlns=\"http://www.w3.org/2000/svg\" width=\"90\" height=\"70\"><path d=\"M0 0H9V9Z\"/></svg>"
    );
    std::fs::write(&path, &svg).unwrap();
    let name = path.to_string_lossy();
    let file = OpenFile::open(&path).unwrap();
    let read = load_source_with(&name, reader::Source::File(&file), &LoadOptions::default()).unwrap();
    assert!(file.is_held_whole());
    let memory = load_with(&name, svg.as_bytes(), &LoadOptions::default()).unwrap();
    assert_eq!((read.format.id, read.doc.node_count()), ("svg", memory.doc.node_count()));
    assert_eq!(serde_json::to_value(&read.doc).unwrap(), serde_json::to_value(&memory.doc).unwrap());
}

/// A file that changes or goes while it is read opens nothing, and says why.
#[test]
fn a_file_that_changes_while_it_opens_opens_no_document() {
    type Change = fn(&str);
    let changes: [Change; 2] =
        [|p| std::fs::File::options().write(true).open(p).unwrap().set_len(1 << 20).unwrap(), |p| std::fs::remove_file(p).unwrap()];
    for change in changes {
        let (_dir, path) = native_file("art.vectorcraft", 3 << 20);
        let changed = std::cell::Cell::new(false);
        let at = path.clone();
        let sink: ProgressSink = std::rc::Rc::new(move |_, _, what| {
            if what == READ_STEP && !changed.replace(true) {
                change(&at);
            }
        });
        let mut s = Session::new();
        let opened = scope(&CancelToken::new(), Some(sink), || s.execute("document.open", &json!({"path": path})));
        assert_eq!(opened.unwrap_err().to_string(), SourceError::Changed.to_string());
        assert_eq!(s.documents().len(), 0);
    }
}

#[test]
fn a_pdf_that_changes_during_a_picked_page_read_opens_no_document() {
    let dir = TempDir::new("reader-pdf-changed");
    let path = dir.join("art.pdf");
    let bytes = pdf_with_images(700);
    std::fs::write(&path, &bytes).unwrap();
    let changed = std::cell::Cell::new(false);
    let at = path.clone();
    let len = bytes.len() as u64;
    let sink: ProgressSink = std::rc::Rc::new(move |done, total, what| {
        if what == READ_STEP && done < total && !changed.replace(true) {
            std::fs::File::options().write(true).open(&at).unwrap().set_len(len + 1).unwrap();
        }
    });
    let mut s = Session::new();
    let opened = scope(&CancelToken::new(), Some(sink), || s.execute("document.open", &json!({"path": path.to_string_lossy(), "pages": "1"})));
    assert_eq!(opened.unwrap_err().to_string(), SourceError::Changed.to_string());
    assert_eq!(s.documents().len(), 0);
}

#[test]
fn a_canceled_picked_page_read_opens_no_document() {
    let dir = TempDir::new("reader-pdf-canceled");
    let path = dir.join("art.pdf");
    std::fs::write(&path, pdf_with_images(700)).unwrap();
    let token = CancelToken::new();
    let cancel = token.clone();
    let sink: ProgressSink = std::rc::Rc::new(move |done, total, what| {
        if what == READ_STEP && done < total {
            cancel.cancel();
        }
    });
    let mut s = Session::new();
    FILES_READ.with(|r| r.borrow_mut().clear());
    let opened = scope(&token, Some(sink), || s.execute("document.open", &json!({"path": path.to_string_lossy(), "pages": "1"})));
    assert!(matches!(opened, Err(EngineError::Cancelled)), "{opened:?}");
    assert_eq!(s.documents().len(), 0);
    assert_eq!(FILES_READ.with(|r| r.take()), [""; 0]);
}

#[test]
fn a_canceled_read_of_a_file_on_disk_is_a_cancel() {
    let (_dir, path) = native_file("art.vectorcraft", 1 << 10);
    let file = OpenFile::open(std::path::Path::new(&path)).unwrap();
    let token = CancelToken::new();
    token.cancel();
    let read = scope(&token, None, || load_source_with(&path, reader::Source::File(&file), &LoadOptions::default()));
    assert!(matches!(read, Err(EngineError::Cancelled)), "{:?}", read.err());

    // A canceled Revert leaves the document, and doesn't read the file whole instead.
    let mut s = Session::new();
    s.execute("document.open", &json!({"path": path})).unwrap();
    s.execute("shape.rectangle", &json!({"x": 10, "y": 10, "width": 40, "height": 40})).unwrap();
    FILES_READ.with(|r| r.borrow_mut().clear());
    let reverted = scope(&token, None, || s.execute("file.revert", &json!({})));
    assert!(matches!(reverted, Err(EngineError::Cancelled)), "{reverted:?}");
    assert_eq!(FILES_READ.with(|r| r.take()), [""; 0]);
    assert_eq!(s.doc().unwrap().doc.node_count(), 3);
}

/// The crates that only describe a format get each row's description.
#[test]
fn a_format_is_described_without_its_reader() {
    for id in ["vectorcraft", "emf", "png8"] {
        let format = format(id).unwrap();
        let described = described(format).unwrap();
        assert_eq!((described.id, described.label, described.mime), (id, format.label, format.mime));
        assert_eq!(described.to_json(), format.to_json());
    }
}
