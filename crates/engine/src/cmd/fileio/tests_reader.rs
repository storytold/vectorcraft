//! Files that open from disk through the readers of their formats.

use serde_json::json;
use vectorcraft_doc::cancel::{CancelToken, ProgressSink, scope};
use vectorcraft_doc::source::{HEAD, READ_STEP, SourceError};
use vectorcraft_doc::{ImageBlob, ImageObject, Node, NodeKind};
use vectorcraft_metafile::ReadError;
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

/// Metafiles of 3000 rectangles, or 10,000 in the CGM, each longer than the first bytes that a file on disk gives.
fn metafiles() -> Vec<(&'static str, Vec<u8>)> {
    use vectorcraft_metafile::Kind;
    let mut d = vectorcraft_doc::Document::new(600.0, 600.0);
    let layer = d.layers[0].id;
    for i in 0..3000 {
        let (x, y) = (f64::from(i % 60) * 10.0, f64::from(i / 60) * 10.0);
        let square = craft_geom::shapes::rectangle(craft_geom::Rect::new(x, y, x + 6.0, y + 6.0));
        let fill = vectorcraft_color::Paint::solid(vectorcraft_color::Color::rgb8((i % 200) as u8, 90, 30));
        let look = vectorcraft_doc::Appearance::basic(fill, vectorcraft_color::Paint::None, 1.0);
        let id = d.alloc_id();
        d.insert(Some(layer), i as usize, Node::path(id, square, look)).unwrap();
    }
    let page = d.artboards[0].rect;
    let mut files: Vec<_> =
        [Kind::Emf, Kind::Wmf, Kind::Pict].map(|kind| (kind.id(), vectorcraft_metafile::export(&d, page, kind).unwrap().bytes)).into();

    // Elements of the binary encoding: a header of class, id and length, then the parameters.
    let element = |class: u16, id: u16, params: &[i16]| {
        let head = (class << 12) | (id << 5) | (params.len() * 2) as u16;
        [head.to_be_bytes().to_vec(), params.iter().flat_map(|v| v.to_be_bytes()).collect()].concat()
    };
    let mut cgm = [element(0, 1, &[0]), element(1, 1, &[1]), element(0, 3, &[0]), element(2, 6, &[0, 0, 6000, 6000]), element(0, 4, &[])].concat();
    cgm.extend((0..10_000).flat_map(|i| element(4, 11, &[i % 100 * 55, i / 100 * 50, i % 100 * 55 + 40, i / 100 * 50 + 30])));
    cgm.extend([element(0, 5, &[]), element(0, 2, &[])].concat());
    files.push(("cgm", cgm));
    files
}

#[test]
fn a_metafile_opens_from_disk_in_parts_as_from_memory() {
    let dir = TempDir::new("reader-metafile");
    for (id, bytes) in metafiles() {
        assert!(bytes.len() > HEAD + (HEAD / 8), "{id}: {} bytes", bytes.len());
        // Its bytes tell the format, whatever the name says.
        let path = dir.join(&format!("{id}.bin"));
        let mut objects = vec![];
        // The second file ends inside a record.
        for bytes in [&bytes[..], &bytes[..HEAD + 1001]] {
            std::fs::write(&path, bytes).unwrap();
            let name = path.to_string_lossy();
            let file = OpenFile::open(&path).unwrap();
            let read = load_source_with(&name, reader::Source::File(&file), &LoadOptions::default()).unwrap();
            assert!(!file.is_held_whole(), "{id}");
            let memory = load_with(&name, bytes, &LoadOptions::default()).unwrap();
            assert_eq!((read.format.id, &read.warnings), (id, &memory.warnings));
            objects.push(read.doc.node_count());
            assert_eq!(serde_json::to_value(&read.doc).unwrap(), serde_json::to_value(&memory.doc).unwrap(), "{id}");
        }
        assert!(objects[0] > 3000 && (100..objects[0]).contains(&objects[1]), "{id}: {objects:?}");
    }
}

#[test]
fn a_cut_cgm_reports_all_bytes_read_after_reading_its_tail() {
    let bytes = metafiles().into_iter().find_map(|(id, bytes)| (id == "cgm").then_some(bytes)).unwrap();
    let bytes = &bytes[..HEAD + 1001];
    let dir = TempDir::new("reader-cgm-progress");
    let path = dir.join("cut.cgm");
    std::fs::write(&path, bytes).unwrap();

    let reports = std::rc::Rc::new(std::cell::RefCell::new(Vec::new()));
    let seen = reports.clone();
    let sink: ProgressSink = std::rc::Rc::new(move |done, total, what| {
        if what == READ_STEP {
            seen.borrow_mut().push((done, total));
        }
    });
    scope(&CancelToken::new(), Some(sink), || {
        let file = OpenFile::open(&path).unwrap();
        load_source_with(&path.to_string_lossy(), reader::Source::File(&file), &LoadOptions::default()).unwrap();
    });

    // The tail read and the two finish calls each report completion.
    let end = bytes.len() as u64;
    assert_eq!(*reports.borrow(), [(end, end); 3]);
}

#[test]
fn a_damaged_emf_opens_no_document() {
    let damaged = [&1u32.to_le_bytes()[..], &[0; 36], b" EMF", &[0; 60]].concat();
    let dir = TempDir::new("reader-damaged-emf");
    let path = dir.join("damaged.emf");
    std::fs::write(&path, damaged).unwrap();

    let mut s = Session::new();
    let error = s.execute("document.open", &json!({"path": path.to_string_lossy()})).unwrap_err().to_string();
    assert!(error.contains("the EMF file holds no records"), "{error}");
    assert!(s.documents().is_empty());
}

/// Commands read a metafile in parts too, and a read that fails gives no part of the picture.
#[test]
fn a_metafile_that_changes_or_is_canceled_opens_no_document() {
    let dir = TempDir::new("reader-metafile-fails");
    for (id, bytes) in metafiles() {
        let path = dir.join(&format!("art.{id}"));
        std::fs::write(&path, &bytes).unwrap();
        let name = path.to_string_lossy().into_owned();
        let mut s = Session::new();
        assert_eq!(read_whole(&mut s, "document.open", json!({"path": name})), [""; 0], "{id}");

        let file = OpenFile::open(&path).unwrap();
        let token = CancelToken::new();
        token.cancel();
        let read = scope(&token, None, || load_source_with(&name, reader::Source::File(&file), &LoadOptions::default()));
        assert!(matches!(read, Err(EngineError::Cancelled)), "{id}: {:?}", read.err());

        // The import says the same without the check of `load_source_with`.
        let import = || {
            let source = reader::Source::File(&file);
            match id {
                "pict" => vectorcraft_metafile::import_pict_from(source).map(|p| p.document),
                "cgm" => vectorcraft_metafile::import_cgm_from(source).map(|p| p.document),
                _ => vectorcraft_metafile::import_from(source).map(|i| i.document),
            }
        };
        assert!(import().unwrap().node_count() > 3000, "{id}");
        let error = scope(&token, None, import).unwrap_err();
        assert!(matches!(error, ReadError::Source(SourceError::Cancelled)), "{id}: {error:?}");
        std::fs::write(&path, &bytes[..HEAD]).unwrap();
        let error = import().unwrap_err();
        assert!(matches!(error, ReadError::Source(SourceError::Changed)), "{id}: {error:?}");
        std::fs::write(&path, &bytes).unwrap();

        let at = path.clone();
        let changed = std::cell::Cell::new(false);
        let sink: ProgressSink = std::rc::Rc::new(move |_, _, what| {
            if what == READ_STEP && !changed.replace(true) {
                std::fs::File::options().write(true).open(&at).unwrap().set_len(HEAD as u64 + 1).unwrap();
            }
        });
        let mut s = Session::new();
        let opened = scope(&CancelToken::new(), Some(sink), || s.execute("document.open", &json!({"path": name})));
        assert_eq!(opened.unwrap_err().to_string(), SourceError::Changed.to_string(), "{id}");
        assert_eq!(s.documents().len(), 0, "{id}");
    }
}

/// A FreeHand drawing can hold a whole picture before its own structure is complete, and a zipped
/// drawing has its signature at its end. A `WL` drawing gives the offset of its records.
#[test]
fn a_picture_that_may_belong_to_a_drawing_is_read_whole() {
    let picture = metafiles().into_iter().find_map(|(id, bytes)| (id == "pict").then_some(bytes)).unwrap();
    assert!(opens_in_parts("art.pct", &picture, &Value::Null));
    for start in [&b"PK\x03\x04"[..], b"WLm"] {
        let drawing = [start, &picture[start.len()..]].concat();
        assert!(vectorcraft_metafile::is_pict(&drawing), "{start:?}");
        assert!(!opens_in_parts("art.pct", &drawing, &Value::Null), "{start:?}");
    }
    // The drawing comes after the picture, in a chunk of its own.
    let chunk = |op: [u8; 2], bytes: &[u8]| [&[0x1C, op[0], op[1], 0x80, 4], &(bytes.len() as u32).to_be_bytes()[..], bytes].concat();
    let mut wrapped = chunk([0, 1], &picture[9..]);
    wrapped.extend(chunk([8, 10], &vectorcraft_freehand::synth::demo_at(11)));
    // The picture is in the drawing's first record.
    let inside = vectorcraft_freehand::synth::with_pict_header(&picture[512..]).unwrap();
    let dir = TempDir::new("reader-drawing");
    for (what, bytes) in [("wrapped", wrapped), ("inside", inside)] {
        assert!(vectorcraft_metafile::is_pict(&bytes[..HEAD]), "{what}");
        let path = dir.join(&format!("{what}.pct"));
        std::fs::write(&path, &bytes).unwrap();
        let file = OpenFile::open(&path).unwrap();
        let read = load_source_with(&path.to_string_lossy(), reader::Source::File(&file), &LoadOptions::default()).unwrap();
        assert_eq!((read.format.id, file.is_held_whole()), ("freehand", true), "{what}");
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
