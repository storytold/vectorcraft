//! Files that open from disk through the readers of their formats.

use craft_cdr::synth;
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

/// More bytes than the reads of a small drawing take, for the parts of a file that no reader needs.
const UNUSED: usize = 4 << 20;

/// RIFF file `file` with a chunk of [`UNUSED`] bytes that no reader uses before the others.
fn with_unused_chunk(file: &[u8]) -> Vec<u8> {
    let mut out = [&file[..12], b"JUNK", &(UNUSED as u32).to_le_bytes()].concat();
    out.resize(out.len() + UNUSED, 0);
    out.extend(&file[12..]);
    let size = u32::try_from(out.len() - 8).unwrap();
    out[4..8].copy_from_slice(&size.to_le_bytes());
    out
}

/// A zipped drawing of version 15 with a preview of [`UNUSED`] bytes.
fn zipped_drawing() -> Vec<u8> {
    let member = |name: &str, data, deflate| synth::Member { name: name.into(), data, deflate };
    let drawing = member("content/riffData.cdr", synth::sample(1500, true), true);
    synth::zip(&[member("previews/thumbnail.png", vec![7; UNUSED], false), drawing], b"")
}

/// A version 1 drawing whose records are said to end past the first bytes a file on disk gives.
fn long_drawing_of_version_1() -> Vec<u8> {
    let mut wl = synth::wl_sample(b'e');
    wl.resize(HEAD * 2, 0);
    let end = u32::try_from(wl.len()).unwrap();
    wl[12..16].copy_from_slice(&end.to_le_bytes());
    wl
}

/// The content tells the format, of a zipped drawing the directory at its end, and the name only tells
/// a template from a drawing.
#[test]
fn cdr_and_cmx_files_open_from_disk_without_being_read_whole() {
    let dir = TempDir::new("reader-cdr");
    let cmx = with_unused_chunk(&craft_cdr::synth_cmx::sample());
    let files = [
        ("art.cdr", "cdr", with_unused_chunk(&synth::sample(1300, true))),
        ("zipped.cdr", "cdr", zipped_drawing()),
        ("template.cdt", "cdt", zipped_drawing()),
        ("renamed.svg", "cdr", zipped_drawing()),
        ("old.cdr", "cdr", long_drawing_of_version_1()),
        ("art.cmx", "cmx", cmx),
    ];
    for (name, format, bytes) in files {
        let path = dir.join(name);
        std::fs::write(&path, &bytes).unwrap();
        let path = path.to_string_lossy();
        let file = OpenFile::open(std::path::Path::new(&*path)).unwrap();
        assert!(file_opens_in_parts(&path, &file, &Value::Null).unwrap(), "{name}");
        let read = load_source_with(&path, reader::Source::File(&file), &LoadOptions::default()).unwrap();
        assert!(!file.is_held_whole(), "{name}");
        let memory = load_with(&path, &bytes, &LoadOptions::default()).unwrap();
        assert_eq!((read.format.id, memory.format.id), (format, format), "{name}");
        assert_eq!(read.warnings, memory.warnings, "{name}");
        assert_eq!(serde_json::to_value(&read.doc).unwrap(), serde_json::to_value(&memory.doc).unwrap(), "{name}");
        assert!(read.doc.node_count() > 1, "{name}");
        let mut s = Session::new();
        assert_eq!(read_whole(&mut s, "document.open", json!({"path": path})), [""; 0], "{name}");
        let title = &s.doc().unwrap().doc.title;
        assert_eq!(title.starts_with("Untitled"), format == "cdt", "{name}: only a template opens untitled, not {title}");
    }
}

#[test]
fn a_zip_file_that_is_no_drawing_is_read_whole() {
    let dir = TempDir::new("reader-zip");
    let path = dir.join("art.cdr");
    let member = synth::Member { name: "notes.txt".into(), data: b"notes".to_vec(), deflate: false };
    std::fs::write(&path, synth::zip(&[member], b"")).unwrap();
    let name = path.to_string_lossy();
    let opens = |p: &Value| file_opens_in_parts(&name, &OpenFile::open(&path).unwrap(), p).unwrap();
    assert!(!opens(&Value::Null));
    std::fs::write(&path, zipped_drawing()).unwrap();
    assert!(opens(&Value::Null));
    assert!(!opens(&json!({"importer": "plugin.any"})), "an importer plug-in is handed the whole file");
}

#[test]
fn a_damaged_or_canceled_drawing_on_disk_fails_as_it_does_in_memory() {
    let dir = TempDir::new("reader-cdr-damaged");
    let mut package = zipped_drawing();
    // The first place that names the drawing is its local header, which its packed data follows.
    let packed = package.windows(20).position(|w| w == b"content/riffData.cdr").unwrap() + 20;
    package[packed..packed + 40].fill(0xff);
    let cut = craft_cdr::synth_cmx::sample()[..40].to_vec();
    for (name, bytes) in [("art.cdr", package), ("art.cmx", cut)] {
        let path = dir.join(name);
        std::fs::write(&path, &bytes).unwrap();
        let path = path.to_string_lossy();
        let file = OpenFile::open(std::path::Path::new(&*path)).unwrap();
        let read = load_source_with(&path, reader::Source::File(&file), &LoadOptions::default()).err().unwrap();
        let memory = load_with(&path, &bytes, &LoadOptions::default()).err().unwrap();
        assert_eq!(read.to_string(), memory.to_string(), "{name}");
        assert!(!file.is_held_whole(), "{name}");
    }

    let path = dir.join("canceled.cdr");
    std::fs::write(&path, synth::sample(1300, true)).unwrap();
    let file = OpenFile::open(&path).unwrap();
    let token = CancelToken::new();
    token.cancel();
    let read = scope(&token, None, || cdr::import_from(reader::Source::File(&file)));
    assert!(matches!(read, Err(EngineError::Cancelled)), "{:?}", read.err());
}

#[test]
fn a_zipped_drawing_that_changes_or_is_canceled_is_not_taken_for_another_file() {
    let dir = TempDir::new("reader-cdr-changed");
    let path = dir.join("art.cdr");
    std::fs::write(&path, zipped_drawing()).unwrap();
    let name = path.to_string_lossy();
    let file = OpenFile::open(&path).unwrap();
    let token = CancelToken::new();
    token.cancel();
    let opens = scope(&token, None, || file_opens_in_parts(&name, &file, &Value::Null));
    assert!(matches!(opens, Err(EngineError::Cancelled)), "{opens:?}");
    std::fs::File::options().write(true).open(&path).unwrap().set_len(1 << 20).unwrap();
    let error = file_opens_in_parts(&name, &file, &Value::Null).unwrap_err();
    assert_eq!(error.to_string(), SourceError::Changed.to_string());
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
