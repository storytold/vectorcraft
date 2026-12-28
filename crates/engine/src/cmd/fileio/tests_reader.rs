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

/// Import options of the built-in readers leave a native file on disk.
#[test]
fn a_native_file_opens_with_options_without_being_read_whole() {
    let (_dir, path) = native_file("art.vectorcraft", 1 << 10);
    let mut s = Session::new();
    assert_eq!(read_whole(&mut s, "document.open", json!({"path": path, "colorMode": "cmyk"})), [""; 0]);
    assert_eq!(s.doc().unwrap().doc.color_mode, vectorcraft_doc::ColorMode::Cmyk);
    assert_eq!(s.doc().unwrap().doc.images["k"].bytes.as_slice(), [7; 1 << 10]);
}

/// An editable copy of a native file is placed from the parts its reader takes; a placement that
/// stays linked holds the whole file.
#[test]
fn a_native_file_placed_as_a_copy_is_not_read_whole() {
    let (_dir, path) = native_file("art.vectorcraft", 1 << 10);
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 200, "height": 200})).unwrap();
    assert_eq!(read_whole(&mut s, "file.place.info", json!({"path": path, "link": false})), [""; 0]);
    assert_eq!(read_whole(&mut s, "file.place", json!({"path": path, "link": false})), [""; 0]);
    let doc = &s.doc().unwrap().doc;
    assert_eq!(doc.images.values().map(|blob| blob.bytes.len()).collect::<Vec<_>>(), [1 << 10]);
    let refused = |s: &mut Session, p: Value| s.execute("file.place", &p).unwrap_err().to_string();
    for p in [json!({"page": 2}), json!({"page": 0}), json!({"crop": "trim"}), json!({"layerComp": "One"})] {
        let from_disk = refused(&mut s, merged(json!({"path": path, "link": false}), &p));
        let data = vectorcraft_format::base64_encode(&std::fs::read(&path).unwrap());
        assert_eq!(from_disk, refused(&mut s, merged(json!({"dataBase64": data, "name": "art.vectorcraft"}), &p)), "{p}");
    }
    assert_eq!(read_whole(&mut s, "file.place", json!({"path": path})), [path.as_str()]);
}

#[test]
fn an_oversized_native_file_is_refused_without_being_read_whole() {
    let (_dir, path) = native_file("art.vectorcraft", 1 << 10);
    let max = crate::cmd::place::document::MAX_FILE as u64;
    std::fs::File::options().write(true).open(&path).unwrap().set_len(max + 1).unwrap();
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 200, "height": 200})).unwrap();
    let nodes = s.doc().unwrap().doc.node_count();

    FILES_READ.with(|r| r.borrow_mut().clear());
    let error = s.execute("file.place", &json!({"path": path, "link": false})).unwrap_err().to_string();
    assert!(error.contains("is over 256 MB"), "{error}");
    assert_eq!(FILES_READ.with(|r| r.take()), [""; 0]);
    assert_eq!(s.doc().unwrap().doc.node_count(), nodes);
}

/// `p` with the keys of `more`.
fn merged(mut p: Value, more: &Value) -> Value {
    p.as_object_mut().unwrap().extend(more.as_object().unwrap().clone());
    p
}

/// The load command of each kind of library reads a native document from disk as it does from data.
#[test]
fn libraries_load_from_a_native_file_without_reading_it_whole() {
    let dir = TempDir::new("reader-library");
    let path = dir.join("Poster.vectorcraft").to_string_lossy().into_owned();
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 100, "height": 100})).unwrap();
    s.execute("swatch.new", &json!({"name": "Signal", "color": "#ff3300"})).unwrap();
    s.execute("brush.new", &json!({"name": "Ink", "type": "calligraphic"})).unwrap();
    let rect = s.execute("shape.rectangle", &json!({"x": 10, "y": 10, "width": 40, "height": 40})).unwrap();
    s.execute("graphicStyle.new", &json!({"name": "Frame", "id": rect["id"]})).unwrap();
    s.execute("symbol.new", &json!({"name": "Tile", "ids": [rect["id"]], "keepArt": true})).unwrap();
    s.execute("document.save", &json!({"path": path})).unwrap();
    let data = vectorcraft_format::base64_encode(&std::fs::read(&path).unwrap());
    for id in ["swatch.library.load", "brush.loadLibrary", "symbol.loadLibrary", "graphicStyle.loadLibrary"] {
        let mut load = |p: Value| {
            let r = s.execute(id, &p).unwrap_or_else(|e| panic!("{id}: {e}"));
            (r["name"].clone(), r["count"].as_u64().unwrap(), r["warnings"].clone())
        };
        let from_data = load(json!({"dataBase64": data, "name": "Poster.vectorcraft"}));
        assert!(from_data.1 > 0, "{id}");
        FILES_READ.with(|r| r.borrow_mut().clear());
        assert_eq!(load(json!({"path": path})), from_data, "{id}");
        assert_eq!(FILES_READ.with(|r| r.take()), [""; 0], "{id}");
    }
    let (_, lib) = crate::cmd::swatchlib::library(&s, &format!("loaded/{path}")).unwrap();
    assert!(lib.swatch("Signal").is_some());

    let file = OpenFile::open(std::path::Path::new(&path)).unwrap();
    let loaded = load_library_document(&path, reader::Source::File(&file), &json!({"path": path}), "swatch.library.load").unwrap();
    assert_eq!((loaded.format.id, file.is_held_whole()), ("vectorcraft", false));
    // The contents tell a document, also under the name of a text file.
    let text = dir.join("Poster.txt").to_string_lossy().into_owned();
    std::fs::copy(&path, &text).unwrap();
    assert_eq!(read_whole(&mut s, "swatch.library.load", json!({"path": text})), [""; 0]);
}

/// Runs `then` at the first report of a file read from disk.
fn at_first_read(then: impl Fn() + 'static) -> ProgressSink {
    let done = std::cell::Cell::new(false);
    std::rc::Rc::new(move |_, _, what| {
        if what == READ_STEP && !done.replace(true) {
            then();
        }
    })
}

/// A load of a library that is canceled, or whose file changes, lists nothing and says why.
#[test]
fn a_library_whose_read_is_cut_short_is_not_listed() {
    let (_dir, path) = native_file("art.vectorcraft", 3 << 20);
    let mut s = Session::new();
    for id in ["swatch.library.load", "brush.loadLibrary", "symbol.loadLibrary", "graphicStyle.loadLibrary"] {
        let token = CancelToken::new();
        let raised = token.clone();
        let read = scope(&token, Some(at_first_read(move || raised.cancel())), || s.execute(id, &json!({"path": path})));
        assert!(matches!(read, Err(EngineError::Cancelled)), "{id}: {read:?}");
    }
    let changed = path.clone();
    let change = move || std::fs::File::options().write(true).open(&changed).unwrap().set_len(9).unwrap();
    let read = scope(&CancelToken::new(), Some(at_first_read(change)), || s.execute("swatch.library.load", &json!({"path": path})));
    let error = read.unwrap_err().to_string();
    assert!(error.contains(&SourceError::Changed.to_string()), "{error}");
    assert!(crate::cmd::swatchlib::library(&s, &format!("loaded/{path}")).is_none());
}

/// A file that changes while it is placed as a copy leaves the document as it was.
#[test]
fn a_file_that_changes_while_it_is_placed_places_nothing() {
    let (_dir, path) = native_file("art.vectorcraft", 3 << 20);
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 200, "height": 200})).unwrap();
    let nodes = s.doc().unwrap().doc.node_count();
    let changed = path.clone();
    let change = move || std::fs::File::options().write(true).open(&changed).unwrap().set_len(9).unwrap();
    let placed = scope(&CancelToken::new(), Some(at_first_read(change)), || s.execute("file.place", &json!({"path": path, "link": false})));
    assert_eq!(placed.unwrap_err().to_string(), SourceError::Changed.to_string());
    assert_eq!(s.doc().unwrap().doc.node_count(), nodes);
}

/// A listing of the user library folder reads whole only the files that are new or changed.
#[test]
fn an_unchanged_user_library_is_not_read_whole_again() {
    use vectorcraft_doc::{StyleLibrary, style_libs};

    let dir = TempDir::new("reader-user-library");
    let write = |file: &str, name: &str| {
        let path = dir.join(file);
        std::fs::write(&path, style_libs::write(&StyleLibrary { name: name.into(), ..StyleLibrary::default() })).unwrap();
        path.to_string_lossy().into_owned()
    };
    let (kept, changed) = (write("Kept.vcstyles", "Warm"), write("Other.vcstyles", "Cool"));
    let mut libraries = crate::cmd::swatchlib::Libraries::<StyleLibrary>::default();
    let mut read = |step: &mut dyn FnMut(&mut crate::cmd::swatchlib::Libraries<StyleLibrary>)| {
        FILES_READ.with(|r| r.borrow_mut().clear());
        step(&mut libraries);
        FILES_READ.with(|r| r.take())
    };
    let folder = dir.join("").to_string_lossy().into_owned();
    assert_eq!(read(&mut |l| l.set_user_dir(Some(folder.clone()))).len(), 2);
    assert_eq!(read(&mut |l| l.rescan()), [""; 0]);
    write("Other.vcstyles", "Dark");
    let again = read(&mut |l| l.rescan());
    assert!(again.len() == 1 && again[0].ends_with("Other.vcstyles"), "{again:?} of {kept} and {changed}");
    assert_eq!(libraries.infos().map(|l| l.name.as_str()).collect::<Vec<_>>(), ["Warm", "Dark"]);
}

#[test]
fn a_copy_of_a_user_brush_library_loads_as_that_library_without_being_read_whole() {
    let user = TempDir::new("reader-user-brushes");
    let outside = TempDir::new("reader-brush-copy");
    let mut s = Session::new();
    s.brush_libraries.set_user_dir(Some(user.join("").to_string_lossy().into_owned()));
    s.execute("file.new", &json!({"width": 100, "height": 100})).unwrap();
    s.execute("brush.new", &json!({"name": "Ink", "type": "calligraphic"})).unwrap();
    let saved = s.execute("brush.saveLibrary", &json!({"name": "Brushes", "names": ["Ink"], "user": true})).unwrap();
    let copy = outside.join("Copy.vectorcraft");
    std::fs::copy(saved["path"].as_str().unwrap(), &copy).unwrap();

    FILES_READ.with(|r| r.borrow_mut().clear());
    let loaded = s.execute("brush.loadLibrary", &json!({"path": copy.to_string_lossy()})).unwrap();
    assert_eq!(loaded["library"], "user/Brushes.vectorcraft");
    assert_eq!(loaded["count"], 1);
    assert_eq!(FILES_READ.with(|r| r.take()), [""; 0]);
}

/// A file is compared with another one, or with bytes, to the end and by its size.
#[test]
fn files_with_the_same_contents_are_told_from_others() {
    let dir = TempDir::new("reader-same");
    let write = |name: &str, bytes: &[u8]| {
        let path = dir.join(name);
        std::fs::write(&path, bytes).unwrap();
        path.to_string_lossy().into_owned()
    };
    let art: Vec<u8> = (0..(3 * HEAD + 5)).map(|i| (i % 251) as u8).collect();
    let last = [&art[..art.len() - 1], &[255]].concat();
    let original = write("art", &art);
    let held = OpenFile::open(std::path::Path::new(&original)).unwrap();
    let files = [("copy", art.clone(), true), ("last", last, false), ("short", art[1..].to_vec(), false), ("empty", vec![], false)];
    for (name, bytes, same) in files {
        let path = write(name, &bytes);
        for held in [reader::Source::File(&held), reader::Source::Borrowed(&art)] {
            assert_eq!(same_contents(&path, held).unwrap(), same, "{name}");
        }
        assert_eq!(file_sha256(&path) == file_sha256(&original), same, "{name}");
    }
    assert!(!same_contents(&dir.join("missing").to_string_lossy(), reader::Source::Borrowed(&art)).unwrap());
    let hash_within = |limit: usize| super::access::with_read_limit(limit, || file_sha256(&original));
    assert_eq!(hash_within(art.len()), file_sha256(&original));
    assert_eq!(hash_within(art.len() - 1), None, "a file past the limit of the command is not read");
    // What is held was written to, also where the files differ anyway.
    let other = write("last", &[&art[..art.len() - 1], &[254]].concat());
    let rewritten = write("rewritten", &art);
    let rewritten_held = OpenFile::open(std::path::Path::new(&rewritten)).unwrap();
    let time = std::time::SystemTime::UNIX_EPOCH + std::time::Duration::from_secs(1_000_000_000);
    std::fs::File::options().write(true).open(&rewritten).unwrap().set_modified(time).unwrap();
    assert_eq!(same_contents(&other, reader::Source::File(&rewritten_held)).unwrap_err().to_string(), SourceError::Changed.to_string());
    // What is held can't be read to its end any more.
    let copy = write("copy", &art);
    std::fs::File::options().write(true).open(&original).unwrap().set_len(9).unwrap();
    assert_eq!(same_contents(&copy, reader::Source::File(&held)).unwrap_err().to_string(), SourceError::Changed.to_string());
}

#[test]
fn a_file_for_an_importer_or_the_name_of_a_text_file_is_read_whole() {
    let (_dir, path) = native_file("art.vectorcraft", 1 << 10);
    let read_in_parts = std::rc::Rc::new(std::cell::Cell::new(false));
    let reported = read_in_parts.clone();
    let sink: ProgressSink = std::rc::Rc::new(move |_, _, what| {
        if what == READ_STEP {
            reported.set(true);
        }
    });
    for p in [json!({"importer": "plugin.any"}), json!({"linkPages": true})] {
        let given = scope(&CancelToken::new(), Some(sink.clone()), || reader::input(&path, &p, || Ok(b"whole".to_vec())));
        assert_eq!(given.unwrap().head(), b"whole", "{p}");
        assert!(!read_in_parts.get(), "{p} bypasses the initial read for format detection");
    }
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
    assert!(opens_in_parts("art.vectorcraft", &head, &json!({"importer": null, "colorMode": "cmyk"})));
    assert!(!opens_in_parts("art.vectorcraft", &head, &json!({"linkPages": true})));
    assert!(opens_in_parts("art.vectorcraft", &head, &json!({"linkPages": false})));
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
