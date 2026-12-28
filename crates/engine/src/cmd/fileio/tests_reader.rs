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

/// How much data that no decoder uses [`images_with_other_data`] adds.
const OTHER_DATA: usize = 8 << 20;

const JXL_HEADER: &[u8] = b"\0\0\0\x0cJXL \r\n\x87\n\0\0\0\x14ftypjxl \0\0\0\0jxl ";
const JP2: &[u8] = include_bytes!("../../../tests/fixtures/jpeg2000/checker-300ppi.jp2");

fn boxed(kind: &[u8; 4], data: &[u8]) -> Vec<u8> {
    [&(data.len() as u32 + 8).to_be_bytes()[..], kind, data].concat()
}

/// A 30 by 20 pixel JPEG XL codestream.
fn jxl_codestream() -> Vec<u8> {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 30, "height": 20})).unwrap();
    s.execute("shape.rectangle", &json!({"x": 5, "y": 5, "width": 10, "height": 10})).unwrap();
    let jxl = s.execute("document.serialize", &json!({"format": "jxl", "scale": 1})).unwrap();
    vectorcraft_format::base64_decode(jxl["dataBase64"].as_str().unwrap()).unwrap()
}

/// An image file of each format whose decoder is given parts of it, with [`OTHER_DATA`] in a box after
/// the image: its format and name, and the file.
fn images_with_other_data() -> Vec<(&'static str, &'static str, Vec<u8>)> {
    let bare = jxl_codestream();
    let contained = [JXL_HEADER, &boxed(b"jxlc", &bare)].concat();
    let mut files = vec![("jpeg2000", "art.jp2", JP2.to_vec()), ("jxl", "bare.jxl", bare), ("jxl", "art.jxl", contained)];
    if cfg!(feature = "heif") {
        files.push(("heif", "art.heic", include_bytes!("../../../tests/fixtures/heif/wide-rotated-300x150.heic").to_vec()));
        files.push(("heif", "grid.heic", include_bytes!("../../../tests/fixtures/heif/quadrants-grid.heic").to_vec()));
    }
    if cfg!(feature = "avif") {
        files.push(("avif", "art.avif", include_bytes!("../../../tests/fixtures/avif/wide-rotated-300x150.avif").to_vec()));
        files.push(("avif", "alpha.avif", include_bytes!("../../../tests/fixtures/avif/quadrants-alpha.avif").to_vec()));
    }
    for (.., file) in &mut files {
        file.extend(boxed(b"free", &vec![0; OTHER_DATA]));
    }
    files
}

/// An image opens from disk as it does from memory, without the data its decoder doesn't use.
#[test]
fn images_open_from_disk_without_the_data_after_them() {
    let dir = TempDir::new("reader-images");
    for (id, name, bytes) in images_with_other_data() {
        let path = dir.join(name);
        std::fs::write(&path, &bytes).unwrap();
        let path = path.to_string_lossy();
        let reported = std::rc::Rc::new(std::cell::RefCell::new(vec![]));
        let seen = reported.clone();
        let sink: ProgressSink = std::rc::Rc::new(move |read, _, what| {
            if what == READ_STEP {
                seen.borrow_mut().push(read);
            }
        });
        let mut s = Session::new();
        let files = scope(&CancelToken::new(), Some(sink), || read_whole(&mut s, "document.open", json!({"path": path})));
        assert_eq!(files, [""; 0], "{name}");
        // The end of the read is reported, and before it no more than the first part of the file.
        let mut reported = reported.take();
        assert_eq!(reported.pop(), Some(bytes.len() as u64), "{name}");
        assert!(reported.iter().max() < Some(&(OTHER_DATA as u64 / 2)), "{name}: {reported:?}");

        let memory = load_with(&path, &bytes, &LoadOptions::default()).unwrap();
        assert_eq!(memory.format.id, id, "{name}");
        let (disk, memory) = (&s.doc().unwrap().doc, &memory.doc);
        assert_eq!(disk.artboards[0].rect, memory.artboards[0].rect, "{name}");
        assert_eq!(disk.images.keys().collect::<Vec<_>>(), memory.images.keys().collect::<Vec<_>>(), "{name}");
    }
}

/// JPEG XL Exif data for 144 by 72 pixels per inch.
fn jxl_exif() -> Vec<u8> {
    let mut exif = vec![0, 0, 0, 0, b'I', b'I', b'*', 0, 8, 0, 0, 0, 3, 0];
    for (tag, kind, value) in [(282u16, 5u16, 50u32), (283, 5, 58), (296, 3, 2)] {
        exif.extend(tag.to_le_bytes());
        exif.extend(kind.to_le_bytes());
        exif.extend(1u32.to_le_bytes());
        exif.extend(value.to_le_bytes());
    }
    for value in [0u32, 144, 1, 72, 1] {
        exif.extend(value.to_le_bytes());
    }
    exif
}

#[test]
fn jpeg_xl_resolution_after_a_skipped_box_sizes_the_document() {
    let file = [JXL_HEADER, &boxed(b"free", &vec![0; HEAD]), &boxed(b"Exif", &jxl_exif()), &boxed(b"jxlc", &jxl_codestream())].concat();
    let dir = TempDir::new("reader-jxl-exif");
    let path = dir.join("resolved.jxl");
    std::fs::write(&path, file).unwrap();
    let mut s = Session::new();
    assert_eq!(read_whole(&mut s, "document.open", json!({"path": path.to_string_lossy()})), [""; 0]);
    let rect = s.doc().unwrap().doc.artboards[0].rect;
    assert_eq!((rect.width(), rect.height()), (15.0, 20.0));
}

#[test]
fn a_raw_jpeg_2000_codestream_opens_from_disk_as_from_memory() {
    let bytes = include_bytes!("../../../tests/fixtures/jpeg2000/checker-raw.j2k");
    let dir = TempDir::new("reader-j2k");
    let path = dir.join("checker-raw.j2k");
    std::fs::write(&path, bytes).unwrap();
    let path = path.to_string_lossy();
    let mut s = Session::new();
    let opened = s.execute("document.open", &json!({"path": path})).unwrap();
    let memory = load_with(&path, bytes, &LoadOptions::default()).unwrap();
    assert_eq!(opened["format"], "jpeg2000");
    let disk = &s.doc().unwrap().doc;
    assert_eq!(disk.images.len(), 1);
    assert_eq!(disk.images.keys().collect::<Vec<_>>(), memory.doc.images.keys().collect::<Vec<_>>());
}

/// A damaged image file is refused from disk and from memory.
#[test]
fn a_damaged_image_file_is_refused_from_disk() {
    let dir = TempDir::new("reader-damaged");
    for (id, name, mut bytes) in images_with_other_data() {
        // The last quarter of the image is missing.
        bytes.truncate((bytes.len() - OTHER_DATA - 8) / 4 * 3);
        let path = dir.join(name);
        std::fs::write(&path, &bytes).unwrap();
        let file = OpenFile::open(&path).unwrap();
        let read = load_source_with(name, reader::Source::File(&file), &LoadOptions::default());
        let error = read.err().unwrap_or_else(|| panic!("{id}: {name} opened from disk"));
        let memory = load_with(name, &bytes, &LoadOptions::default());
        assert_ne!(error.to_string(), SourceError::Changed.to_string(), "{id}: {name}");
        assert!(memory.is_err(), "{id}: {name}");
    }
}

#[test]
fn a_canceled_read_of_an_image_on_disk_is_a_cancel() {
    let dir = TempDir::new("reader-cancel");
    let token = CancelToken::new();
    token.cancel();
    for (_, name, bytes) in images_with_other_data() {
        let path = dir.join(name);
        std::fs::write(&path, &bytes).unwrap();
        let file = OpenFile::open(&path).unwrap();
        let read = scope(&token, None, || load_source_with(name, reader::Source::File(&file), &LoadOptions::default()));
        assert!(matches!(read, Err(EngineError::Cancelled)), "{name}: {:?}", read.err());
        assert!(!file.is_held_whole(), "{name}");
    }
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
fn an_image_that_changes_during_its_partial_read_opens_no_document() {
    let dir = TempDir::new("reader-changed-image");
    let path = dir.join("art.jxl");
    // Exif is read before decoding. The free box is skipped.
    let mut exif = jxl_exif();
    exif.resize(2 << 20, 0);
    let file = [JXL_HEADER, &boxed(b"jxlc", &jxl_codestream()), &boxed(b"Exif", &exif), &boxed(b"free", &vec![0; 2 * HEAD])].concat();
    std::fs::write(&path, &file).unwrap();
    let changed = std::rc::Rc::new(std::cell::Cell::new(false));
    let seen = changed.clone();
    let at = path.clone();
    let sink: ProgressSink = std::rc::Rc::new(move |read, total, what| {
        if what == READ_STEP && read < total && !seen.replace(true) {
            std::fs::File::options().write(true).open(&at).unwrap().set_len(total - 1).unwrap();
        }
    });
    let mut s = Session::new();
    let opened = scope(&CancelToken::new(), Some(sink), || s.execute("document.open", &json!({"path": path.to_string_lossy()})));
    assert!(changed.get());
    assert_eq!(opened.unwrap_err().to_string(), SourceError::Changed.to_string());
    assert_eq!(s.documents().len(), 0);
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
