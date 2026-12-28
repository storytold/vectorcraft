//! Files that open from disk through the readers of their formats.

use serde_json::json;
use vectorcraft_doc::cancel::{CancelToken, ProgressSink, scope};
use vectorcraft_doc::source::{HEAD, READ_STEP, Source, SourceError};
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

/// A folder with a plot file of two lines, a label of `len` bytes between them.
fn plot_file(len: usize) -> (TempDir, String) {
    let dir = TempDir::new("reader-plot");
    let path = dir.join("part.plt");
    std::fs::write(&path, format!("IN;SP1;PD1016,0;LB{}\u{3}PU0,508;PD0,1016;PU;", "x".repeat(len))).unwrap();
    let path = path.to_string_lossy().into_owned();
    (dir, path)
}

/// A plot longer than the first bytes that tell its format is read from disk to its end.
#[test]
fn a_plot_file_opens_from_disk_without_being_held_whole() {
    let (_dir, path) = plot_file(1 << 20);
    let mut s = Session::new();
    assert_eq!(read_whole(&mut s, "document.open", json!({"path": path})), [""; 0]);
    let file = OpenFile::open(std::path::Path::new(&path)).unwrap();
    let read = load_source_with(&path, reader::Source::File(&file), &LoadOptions::default()).unwrap();
    assert!(!file.is_held_whole());
    let memory = load_with(&path, &std::fs::read(&path).unwrap(), &LoadOptions::default()).unwrap();
    // The layer and the two lines.
    assert_eq!((read.format.id, read.doc.node_count(), &read.warnings), ("hpgl", 3, &memory.warnings));
    assert_eq!(serde_json::to_value(&read.doc).unwrap(), serde_json::to_value(&memory.doc).unwrap());
}

/// A plot has no signature. When the first bytes of a file end within the instructions that tell one,
/// after a long prolog, the whole file tells its format.
#[test]
fn a_plot_that_starts_at_the_end_of_the_first_bytes_is_told_by_the_whole_file() {
    let prolog = |len: usize| format!("\x1b%-12345X@PJL COMMENT {}\n@PJL ENTER LANGUAGE=HPGL2\nIN;", "x".repeat(len));
    let frame = prolog(0).len();
    let head = |text: String| text.into_bytes().into_iter().chain(b"SP1;PD1016,0;".repeat(HEAD)).take(HEAD).collect::<Vec<u8>>();
    let (short, long) = (head(prolog(100)), head(prolog(HEAD - frame)));
    assert!(short.len() == HEAD && long.len() == HEAD && long.ends_with(b"IN;"));
    for name in ["part.plt", "part.prn"] {
        assert!(opens_in_parts(name, &short, &Value::Null), "{name}");
        assert_eq!(detect(name, &long).map(|f| f.id), Some("hpgl"), "{name}");
        assert!(!opens_in_parts(name, &long, &Value::Null), "{name}");
        // White space goes on for longer than the instructions are checked, or a comment may start.
        for text in ["IN;", "IN;CO"] {
            let blank = head(format!("{text}{}", " ".repeat(HEAD)));
            assert_eq!(detect(name, &blank).map(|f| f.id), Some("hpgl"), "{name}: {text}");
            assert!(!opens_in_parts(name, &blank, &Value::Null), "{name}: {text}");
        }
    }
    // Only a plot file's own name lets any instruction come first.
    let scaled = head("SI0.2,0.3;".to_owned());
    assert!(opens_in_parts("part.plt", &scaled, &Value::Null) && !opens_in_parts("part.prn", &scaled, &Value::Null));
    assert!(opens_in_parts("part.plt", b"SI0.2,0.3;SP1;PD1016,0;", &Value::Null));
    assert!(!opens_in_parts("art.vectorcraft", b"IN;SP1;PD1016,0;", &Value::Null));
    assert!(!opens_in_parts("graph.plt", b"set terminal png\n", &Value::Null));
    let dir = TempDir::new("reader-prolog");
    for (rest, opens) in [("SP1;PD1016,0;", true), ("Hello, world;", false)] {
        let path = dir.join("part.prn");
        std::fs::write(&path, [&long, rest.as_bytes()].concat()).unwrap();
        let opened = Session::new().execute("document.open", &json!({"path": path.to_string_lossy()}));
        assert_eq!(opened.is_ok(), opens, "{rest}: {opened:?}");
    }
}

#[test]
fn a_canceled_plot_read_reports_cancellation_during_format_check_or_playback() {
    use vectorcraft_cad::hpgl::{ReadError, head_tells_hpgl, import_file};

    let (_plot_dir, plot) = plot_file(1 << 20);
    let dir = TempDir::new("reader-canceled-prolog");
    let prolog = dir.join("part.plt");
    let bytes = format!("\x1b%-12345X@PJL COMMENT {}\n@PJL ENTER LANGUAGE=HPGL2\nIN;SP1;PD1016,0;", "x".repeat(HEAD));
    std::fs::write(&prolog, bytes).unwrap();

    let token = CancelToken::new();
    token.cancel();
    for (path, told) in [(std::path::Path::new(&plot), true), (prolog.as_path(), false)] {
        let file = OpenFile::open(path).unwrap();
        assert_eq!(head_tells_hpgl(file.head()), told);
        let read = scope(&token, None, || import_file(Source::File(&file)));
        assert!(matches!(read, Err(ReadError::Source(SourceError::Cancelled))), "{:?}", read.err());
    }
}

/// A file that changes or goes while it is read opens nothing, and says why.
#[test]
fn a_file_that_changes_while_it_opens_opens_no_document() {
    type Change = fn(&str);
    type Make = fn() -> (TempDir, String);
    let shorten: Change = |p| std::fs::File::options().write(true).open(p).unwrap().set_len(1 << 20).unwrap();
    let remove: Change = |p| std::fs::remove_file(p).unwrap();
    let native: Make = || native_file("art.vectorcraft", 3 << 20);
    let plot: Make = || plot_file(3 << 20);
    for (make, change) in [(native, shorten), (native, remove), (plot, shorten), (plot, remove)] {
        let (_dir, path) = make();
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
