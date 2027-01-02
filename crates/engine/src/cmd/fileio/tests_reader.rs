//! Files that open from disk through the readers of their formats.

use craft_cdr::synth;
use serde_json::json;
use vectorcraft_doc::cancel::{CancelToken, ProgressSink, scope};
use vectorcraft_doc::source::{HEAD, READ_STEP, Source, SourceError};
use vectorcraft_doc::{ColorMode, ImageBlob, ImageObject, Node, NodeKind};
use vectorcraft_metafile::ReadError;
use vectorcraft_testkit::TempDir;

use super::access::FILES_READ;
use super::imagepolicy::ImageProfile;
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

/// A native file with the name of a text file is placed as text, and a zipped drawing with the name of a
/// native file as that drawing, as their bytes are.
#[test]
fn only_a_native_file_is_placed_from_disk_as_one() {
    let (_dir, text) = native_file("art.txt", 1 << 10);
    let (_dir_2, native) = native_file("art.vectorcraft", 1 << 10);
    let (_dir_3, drawing) = native_file("drawing.vectorcraft", 1 << 10);
    let zipped = synth::zip(&[synth::Member { name: "content/riffData.cdr".into(), data: synth::sample(1500, true), deflate: true }], b"");
    assert!(zipped.len() as u64 <= MAX_HELD_DRAWING, "a larger one stays on disk as a drawing");
    std::fs::write(&drawing, zipped).unwrap();
    for (path, in_parts) in [(text, false), (native, true), (drawing, false)] {
        let file = super::importer::place_in_parts(&json!({"path": path, "link": false}), "file.place", true).unwrap();
        assert_eq!(file.is_some(), in_parts, "{path}");
    }
}

/// A placed native file longer than one chunk is read when the free memory has room for it. Otherwise
/// it is refused before it is read, and the error names what ran out.
#[test]
fn a_native_file_longer_than_a_chunk_needs_the_free_memory_for_it() {
    use crate::cmd::place::document::{MAX_FILE, file_room};
    use vectorcraft_doc::source::{SPARE_MEMORY, with_free};
    let (_dir, path) = native_file("art.vectorcraft", 1 << 10);
    let max = MAX_FILE as u64;
    let room = |len, free| with_free(Some(free), None, || file_room(len));
    assert_eq!(room(max, 0), MAX_FILE);
    assert_eq!(room(max + 1, SPARE_MEMORY + max), MAX_FILE);
    assert_eq!(room(max + 1, SPARE_MEMORY + max + 1), MAX_FILE + 1);

    std::fs::File::options().write(true).open(&path).unwrap().set_len(max + 1).unwrap();
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 200, "height": 200})).unwrap();
    let nodes = s.doc().unwrap().doc.node_count();

    for link in [false, true] {
        FILES_READ.with(|r| r.borrow_mut().clear());
        let place = || s.execute("file.place", &json!({"path": path, "link": link}));
        let error = with_free(Some(SPARE_MEMORY + max), None, place).unwrap_err().to_string();
        assert!(error.contains(&SourceError::Memory.to_string()), "link {link}: {error}");
        assert_eq!(FILES_READ.with(|r| r.take()), [""; 0], "link {link}");
        assert_eq!(s.doc().unwrap().doc.node_count(), nodes);
    }
}

/// An embedded PDF page and a DCS file on disk whose reader takes the whole file need the free memory for it
/// when it is longer than a chunk.
#[test]
fn a_file_on_disk_longer_than_a_chunk_is_held_whole_only_in_the_free_memory() {
    use crate::cmd::place::document::MAX_FILE;
    use vectorcraft_doc::source::{SPARE_MEMORY, with_free};
    let dir = TempDir::new("place-room");
    let max = MAX_FILE as u64;
    // A PDF whose cross-reference table isn't at its end has no parts to take.
    let plates = b"%!PS-Adobe-3.0 EPSF-3.0\n%%BoundingBox: 0 0 9 9\n%%CyanPlate: art.C\n%%EndComments\n0 0 9 9 rectfill\n".to_vec();
    for (name, bytes, id, p) in
        [("art.pdf", pdf_with_images(100), "file.place", json!({"link": false, "page": 1})), ("art.eps", plates, "file.place.info", json!({}))]
    {
        let path = dir.join(name);
        std::fs::write(&path, bytes).unwrap();
        std::fs::File::options().write(true).open(&path).unwrap().set_len(max + 1).unwrap();
        let mut s = Session::new();
        s.execute("file.new", &json!({"width": 200, "height": 200})).unwrap();
        let p = merged(json!({"path": path.to_string_lossy()}), &p);
        let refused = with_free(Some(SPARE_MEMORY + max), None, || s.execute(id, &p)).unwrap_err().to_string();
        assert!(refused.contains(&SourceError::Memory.to_string()), "{name}: {refused}");
    }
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
fn a_file_for_an_importer_or_linked_pages_is_read_whole() {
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
    assert!(opens_in_parts("art.txt", &head, &Value::Null), "a text file");
    assert!(opens_in_parts("art.txt", &head, &json!({"text": {"removeLineReturns": true}})));
    assert!(!opens_in_parts("art.txt", &head, &json!({"text": {"removeLineReturns": true}, "params": {"a": 1}})));
    assert!(!opens_in_parts("art.vectorcraft", &head, &json!({"importer": "plugin.any"})));
    assert!(opens_in_parts("art.vectorcraft", &head, &json!({"importer": null, "colorMode": "cmyk"})));
    assert!(!opens_in_parts("art.vectorcraft", &head, &json!({"linkPages": true})));
    assert!(opens_in_parts("art.vectorcraft", &head, &json!({"linkPages": false})));
    assert!(opens_in_parts("art.svg", b"<svg xmlns=\"http://www.w3.org/2000/svg\"/>", &Value::Null));
    assert!(opens_in_parts("art.svgz", &vectorcraft_svg::compress("<svg/>"), &Value::Null));
    assert!(!opens_in_parts("art.svg", b"no markup", &Value::Null), "the name alone does not tell the format");
    // A layered image or a drawing named as a text document asks for its options or has a size limit.
    assert!(!opens_in_parts("art.rtf", b"8BPS\x00\x01", &Value::Null));
    assert!(opens_in_parts("art.rtf", br" {\rtf1 words}", &Value::Null));
    assert!(opens_in_parts("art.rtf", &[b' '; HEAD], &Value::Null), "its first word comes later");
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

/// An SVG and an SVGZ on disk give the document, warnings and links that their bytes give, both for art
/// and for a native document that the file carries, and aren't held whole.
#[test]
fn an_svg_opens_from_disk_as_from_memory_without_being_held_whole() {
    let dir = TempDir::new("reader-svg");
    let art = r#"<svg xmlns="http://www.w3.org/2000/svg" width="90" height="70"><title>Poster</title><path d="M0 0H9V9Z"/><image href="gone.png" width="9" height="9"/></svg>"#;
    let doc = vectorcraft_doc::Document::new(216.0, 144.0);
    let options = vectorcraft_svg::ExportOptions { preserve_editing: true, units: Some(vectorcraft_svg::SizeUnit::Pt), ..Default::default() };
    let carrying = vectorcraft_svg::export_full(&doc, &options, Some(&vectorcraft_format::save(&doc, false))).svg;
    for (text, restored) in [(art, false), (carrying.as_str(), true)] {
        for (format, bytes) in [("svg", text.as_bytes().to_vec()), ("svgz", vectorcraft_svg::compress(text))] {
            let path = dir.join(format!("art.{format}"));
            std::fs::write(&path, &bytes).unwrap();
            let name = path.to_string_lossy();
            let file = OpenFile::open(&path).unwrap();
            let read = load_source_with(&name, reader::Source::File(&file), &LoadOptions::default()).unwrap();
            assert!(!file.is_held_whole(), "{format}");
            let memory = load_with(&name, &bytes, &LoadOptions::default()).unwrap();
            assert_eq!((read.format.id, read.restored), (format, restored));
            assert_eq!((read.restored, read.svg_physical_size), (memory.restored, memory.svg_physical_size), "{format}");
            assert_eq!((read.svg_placeholders.len(), &read.warnings), (usize::from(!restored), &memory.warnings), "{format}");
            assert_eq!(read.svg_placeholders, memory.svg_placeholders, "{format}");
            assert_eq!(serde_json::to_value(&read.doc).unwrap(), serde_json::to_value(&memory.doc).unwrap(), "{format}");
        }
    }
}

/// Open, New from Template and Revert leave an SVG on disk.
#[test]
fn an_svg_opens_reverts_and_starts_a_document_without_being_read_whole() {
    let dir = TempDir::new("reader-svg-open");
    let path = dir.join("art.svgz").to_string_lossy().into_owned();
    std::fs::write(&path, vectorcraft_svg::compress(r#"<svg xmlns="http://www.w3.org/2000/svg" width="90" height="70"><path d="M0 0H9V9Z"/></svg>"#))
        .unwrap();
    let mut s = Session::new();
    assert_eq!(read_whole(&mut s, "file.newFromTemplate", json!({"path": path})), [""; 0]);
    assert_eq!(read_whole(&mut s, "document.open", json!({"path": path})), [""; 0]);
    let opened = s.doc().unwrap().doc.node_count();
    s.execute("shape.rectangle", &json!({"x": 10, "y": 10, "width": 40, "height": 40})).unwrap();
    assert_eq!(s.doc().unwrap().doc.node_count(), opened + 1);
    assert_eq!(read_whole(&mut s, "file.revert", json!({})), [""; 0]);
    assert_eq!(s.doc().unwrap().doc.node_count(), opened);
}

/// A file whose first bytes don't tell its format is read whole, and opens from disk as it does from memory.
#[test]
fn a_file_that_is_read_whole_opens_from_disk_as_from_memory() {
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

/// A PCX file of 300 × 300 pixels, each an index stored in two bytes, with the palette `colors`.
fn pcx_with_palette(colors: impl Fn(u8) -> [u8; 3]) -> Vec<u8> {
    let mut out = vec![0x0a, 5, 1, 8];
    out.extend([0u16, 0, 299, 299, 72, 72].iter().flat_map(|v| v.to_le_bytes()));
    out.resize(128, 0);
    // One plane of lines of 300 bytes.
    out[65..68].copy_from_slice(&[1, 0x2c, 1]);
    out.extend((0..90_000u32).flat_map(|i| [0xc1, (i % 251) as u8]));
    out.push(0x0c);
    out.extend((0..=255).flat_map(colors));
    out
}

/// A Pixar picture of 300 × 300 RGB pixels in one tile.
fn pixar_picture() -> Vec<u8> {
    let mut out = vec![0x80, 0xe8, 0, 0];
    out.resize(416, 0);
    out.extend([300u16, 300, 300, 300, 0b1110, 2, 0, 1].iter().flat_map(|v| v.to_le_bytes()));
    out.resize(512, 0);
    out.extend(520u32.to_le_bytes());
    out.extend(270_000u32.to_le_bytes());
    out.extend((0..270_000u32).map(|i| (i % 241) as u8));
    out
}

#[test]
fn bmp_targa_pcx_and_pixar_files_open_without_being_read_whole() {
    let picture = image::RgbImage::from_fn(300, 300, |x, y| image::Rgb([x as u8, y as u8, (x * y) as u8]));
    let encoded = |format| {
        let mut out = std::io::Cursor::new(vec![]);
        picture.write_to(&mut out, format).unwrap();
        out.into_inner()
    };
    let dir = TempDir::new("reader-in-order");
    let mut s = Session::new();
    for (name, format, bytes) in [
        ("art.bmp", "bmp", encoded(image::ImageFormat::Bmp)),
        ("art.tga", "tga", encoded(image::ImageFormat::Tga)),
        ("art.pcx", "pcx", pcx_with_palette(|i| [i, 0, 255 - i])),
        ("art.pxr", "pxr", pixar_picture()),
    ] {
        assert!(bytes.len() > HEAD, "{name}");
        let path = dir.join(name);
        std::fs::write(&path, &bytes).unwrap();
        let path = path.to_string_lossy().into_owned();
        assert_eq!(read_whole(&mut s, "document.open", json!({"path": path})), [""; 0], "{name}");

        let file = OpenFile::open(std::path::Path::new(&path)).unwrap();
        let read = load_source_with(&path, reader::Source::File(&file), &LoadOptions::default()).unwrap();
        assert!(!file.is_held_whole(), "{name}");
        assert_eq!(read.format.id, format);
        let memory = load_with(&path, &bytes, &LoadOptions::default()).unwrap();
        let image = |doc: &vectorcraft_doc::Document| doc.images.values().map(|blob| blob.bytes.clone()).collect::<Vec<_>>();
        assert!(!image(&read.doc).is_empty() && image(&read.doc) == image(&memory.doc), "{name}: the pixels differ");
        assert!(image(&s.doc().unwrap().doc) == image(&memory.doc), "{name}: the opened pixels differ");
    }
}

/// A Targa file has no signature. Its header alone doesn't tell its format when its pixels are 16-bit
/// indices, but does together with its name.
#[test]
fn only_a_targa_header_opens_a_file_of_that_name_in_parts() {
    let targa = [0, 1, 1, 0, 0, 1, 0, 24, 0, 0, 0, 0, 1, 0, 1, 0, 16, 0, 1, 2, 3, 0, 0];
    assert!(detect("", &targa).is_none(), "the header alone tells the format");
    assert!(opens_in_parts("art.tga", &targa, &Value::Null));
    assert!(!opens_in_parts("art.bin", &targa, &Value::Null));
    assert!(!opens_in_parts("art.tga", b"PK\x03\x04 a zipped drawing", &Value::Null));
}

/// The palette that tells whether a PCX file is gray is at its end, past the first bytes that a file on
/// disk gives.
#[test]
fn a_pcx_file_on_disk_is_asked_about_as_one_in_memory() {
    use super::imagepolicy::ImageProfile;
    let dir = TempDir::new("reader-pcx");
    type Palette = fn(u8) -> [u8; 3];
    let cases: [(&str, Palette, bool); 2] = [("grays", |i| [i; 3], false), ("colors", |i| [i, 0, 255 - i], true)];
    for (what, colors, asked) in cases {
        let path = dir.join("art.pcx");
        std::fs::write(&path, pcx_with_palette(colors)).unwrap();
        let file = OpenFile::open(&path).unwrap();
        let read = load_source_with("art.pcx", reader::Source::File(&file), &LoadOptions::default()).unwrap();
        assert_eq!(matches!(read.image_profile, Some(ImageProfile::Missing(vectorcraft_doc::ColorMode::Rgb))), asked, "{what}");
        assert!(!file.is_held_whole(), "{what}");
    }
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
        // The end of the read is reported, again when its profile is told, and before it no more than the
        // first part of the file.
        let mut reported = reported.take();
        let end = Some(bytes.len() as u64);
        assert_eq!((reported.pop(), reported.pop()), (end, end), "{name}");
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

/// A 24-bit BMP of `side` by `side` pixels that do not compress. `side` is a multiple of 4.
fn noisy_bmp(side: u32) -> Vec<u8> {
    let pixels = side * side * 3;
    let mut bmp = b"BM".to_vec();
    for n in [54 + pixels, 0, 54, 40, side, side, 1 | (24 << 16), 0, pixels, 0, 0, 0, 0] {
        bmp.extend(n.to_le_bytes());
    }
    bmp.extend(noise(pixels));
    bmp
}

/// A lossless JPEG XL codestream of `side` by `side` pixels that do not compress.
fn noisy_jxl(side: u32) -> Vec<u8> {
    use craft_jxl::{EncodeOptions, ImageRef, Layout, Metadata, Samples};
    let pixels: Vec<u8> = noise(side * side * 3).collect();
    let image = ImageRef { width: side, height: side, layout: Layout::Rgb, samples: Samples::U8(&pixels) };
    craft_jxl::encode(&image, EncodeOptions { lossless: true, ..EncodeOptions::default() }, &Metadata::default()).unwrap()
}

/// `len` bytes that do not compress, the same ones each time.
fn noise(len: u32) -> impl Iterator<Item = u8> {
    let mut x = 1u32;
    (0..len).map(move |_| {
        x = x.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
        (x >> 24) as u8
    })
}

/// FreeHand 8 stores its records raw and later versions compress them.
#[test]
fn a_freehand_drawing_opens_from_disk_without_being_read_whole() {
    let dir = TempDir::new("reader-freehand");
    for version in [8, 11] {
        let bytes = vectorcraft_freehand::synth::placed_image(&noisy_bmp(200), version);
        assert!(bytes.len() > HEAD, "v{version}: the dictionary is past the first bytes");
        let path = dir.join(format!("art.fh{version}"));
        std::fs::write(&path, &bytes).unwrap();
        let name = path.to_string_lossy().into_owned();
        let file = OpenFile::open(&path).unwrap();
        let read = load_source_with(&name, reader::Source::File(&file), &LoadOptions::default()).unwrap();
        assert!(!file.is_held_whole(), "v{version}");
        let memory = load_with(&name, &bytes, &LoadOptions::default()).unwrap();
        assert_eq!((read.format.id, read.doc.images.len()), ("freehand", 1), "v{version}");
        assert_eq!(read.warnings, memory.warnings, "v{version}");
        assert_eq!(serde_json::to_value(&read.doc).unwrap(), serde_json::to_value(&memory.doc).unwrap(), "v{version}");
        assert_eq!(read_whole(&mut Session::new(), "document.open", json!({"path": name})), [""; 0], "v{version}");
    }
}

#[test]
fn a_cancel_while_the_records_of_a_freehand_drawing_are_read_stops_the_read() {
    let dir = TempDir::new("reader-freehand-cancel");
    for version in [8, 11] {
        let bytes = vectorcraft_freehand::synth::placed_image(&noisy_bmp(1200), version);
        assert!(bytes.len() > 3 << 20, "v{version}: several steps of the progress");
        let path = dir.join(format!("art.fh{version}"));
        std::fs::write(&path, &bytes).unwrap();
        let file = OpenFile::open(&path).unwrap();
        let token = CancelToken::new();
        let steps = std::rc::Rc::new(std::cell::Cell::new(0));
        let (seen, raised) = (steps.clone(), token.clone());
        let sink: ProgressSink = std::rc::Rc::new(move |_, _, what| {
            if what == READ_STEP {
                seen.set(seen.get() + 1);
                raised.cancel();
            }
        });
        let name = path.to_string_lossy();
        let read = scope(&token, Some(sink), || load_source_with(&name, reader::Source::File(&file), &LoadOptions::default()));
        assert!(matches!(read, Err(EngineError::Cancelled)), "v{version}: {:?}", read.err());
        assert_eq!(steps.get(), 1, "v{version}");
    }
}

/// A drawing that needs more memory than is free is not opened as the picture beside it.
#[test]
fn only_an_error_of_the_file_lets_it_be_another_format() {
    let blames = |error: EngineError| super::load::blames_the_file(&error);
    assert!(blames(EngineError::Other("the FreeHand file is cut off in a record".into())));
    assert!(!blames(SourceError::Memory.into()));
    assert!(!blames(EngineError::Cancelled));
}

/// A PICT with a painted inversion warns only when placed in a CMYK document.
#[test]
fn placing_a_pict_warns_about_transfer_colors_only_in_cmyk() {
    let words = |v: &[i16]| v.iter().flat_map(|w| w.to_be_bytes()).collect::<Vec<u8>>();
    for color_mode in ["rgb", "cmyk"] {
        for invert in [false, true] {
            let mut picture = vec![0xA5; 512];
            picture.extend(words(&[0, 0, 0, 50, 50, 0x11, 0x02FF, 0x0C00, -1, 0]));
            picture.extend([0; 20]);
            picture.extend(words(&[0x1A, -1, 0, 0, 0x31, 0, 0, 20, 20]));
            if invert {
                picture.extend(words(&[0x33, 10, 10, 30, 30]));
            }
            picture.extend(words(&[0xFF]));
            let mut s = Session::new();
            s.execute("file.new", &json!({"colorMode": color_mode})).unwrap();
            let art = s.execute("file.place", &json!({"name": "transfer.pict", "dataBase64": vectorcraft_format::base64_encode(&picture)})).unwrap();
            assert_eq!(art["format"], "pict");
            assert_eq!(
                art["warnings"].as_array().unwrap().iter().any(|w| w == "PICT transfer modes can change colors in a CMYK document"),
                invert && color_mode == "cmyk"
            );
        }
    }
}

/// A file on disk that looks like a FreeHand drawing and can't be read as one opens as the picture it is.
#[test]
fn a_picture_that_looks_like_a_freehand_drawing_opens_from_disk() {
    let words = |v: &[i16]| v.iter().flat_map(|x| x.to_be_bytes()).collect::<Vec<u8>>();
    let mut picture = words(&[0, 0, 0, 100, 200]);
    picture.extend([0x00, 0x11, 0x02, 0xFF, 0x0C, 0x00]);
    picture.extend(words(&[-1, 0]));
    picture.extend([0; 20]);
    picture.extend(words(&[0x1A, -1, 0, 0, 0x31, 10, 20, 50, 80, 0xFF]));
    let mut bytes = vectorcraft_freehand::synth::with_pict_header(&picture).unwrap();
    // The length of the first record.
    bytes[12..16].fill(0xff);
    let dir = TempDir::new("reader-picture");
    let path = dir.join("art.fh8");
    std::fs::write(&path, &bytes).unwrap();
    let name = path.to_string_lossy();
    assert!(opens_in_parts(&name, &bytes, &Value::Null));
    let file = OpenFile::open(&path).unwrap();
    let read = |token: &CancelToken| scope(token, None, || load_source_with(&name, reader::Source::File(&file), &LoadOptions::default()));
    let canceled = CancelToken::new();
    canceled.cancel();
    assert!(matches!(read(&canceled), Err(EngineError::Cancelled)));
    let opened = read(&CancelToken::new()).unwrap();
    let memory = load_with(&name, &bytes, &LoadOptions::default()).unwrap();
    assert_eq!((opened.format.id, memory.format.id), ("pict", "pict"));
    assert_eq!(serde_json::to_value(&opened.doc).unwrap(), serde_json::to_value(&memory.doc).unwrap());
}

/// Loads the file `name` that holds `bytes` from disk, where it stays, and from memory, and returns the
/// first after a check that both give the same document and notes.
fn loaded_in_parts(name: &str, bytes: &[u8]) -> Loaded {
    let dir = TempDir::new("reader-parts");
    let path = dir.join(name);
    std::fs::write(&path, bytes).unwrap();
    let name = path.to_string_lossy();
    let file = OpenFile::open(&path).unwrap();
    let read = load_source_with(&name, reader::Source::File(&file), &LoadOptions::default()).unwrap();
    assert!(!file.is_held_whole(), "{name}");
    let memory = load_with(&name, bytes, &LoadOptions::default()).unwrap();
    assert_eq!(serde_json::to_value(&read.doc).unwrap(), serde_json::to_value(&memory.doc).unwrap(), "{name}");
    assert_eq!((&read.warnings, read.restored, read.eps_preview), (&memory.warnings, memory.restored, memory.eps_preview), "{name}");
    read
}

#[test]
fn a_postscript_file_opens_from_disk_without_being_read_whole() {
    let program = b"%!PS-Adobe-3.0 EPSF-3.0\n%%BoundingBox: 0 0 100 100\n%%EndComments\n10 10 30 30 rectfill\nshowpage\n%%EOF\n";
    for (name, id) in [("art.eps", "eps"), ("art.ps", "ps"), ("art.ai", "ai"), ("art.ait", "ait"), ("renamed.svg", "eps")] {
        assert!(opens_in_parts(name, program, &Value::Null), "{name}");
        let read = loaded_in_parts(name, program);
        assert_eq!((read.format.id, read.restored), (id, false));
        assert_eq!(read.doc.layers[0].children().unwrap().len(), 1, "{name}");
    }
}

/// An EPS file we wrote opens as the document it carries, and keeps its editing copy when saved.
#[test]
fn our_eps_file_on_disk_opens_as_the_document_it_carries() {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 180, "height": 120})).unwrap();
    s.execute("shape.rectangle", &json!({"x": 10, "y": 10, "width": 80, "height": 60})).unwrap();
    let dir = TempDir::new("reader-eps");
    for editable in [false, true] {
        let path = dir.join("art.eps").to_string_lossy().into_owned();
        s.execute("document.export", &json!({"path": path, "format": "eps", "editableEps": editable})).unwrap();
        let read = loaded_in_parts("art.eps", &std::fs::read(&path).unwrap());
        assert!(read.restored && !read.eps_preview);
        assert_eq!(read.native_editable_eps, editable);
        assert_eq!(read.doc.node_count(), s.doc().unwrap().doc.node_count());
        assert_eq!(read_whole(&mut Session::new(), "document.open", json!({"path": path})), [""; 0]);
    }
}

/// A DCS file is only placed linked, and a file that isn't PostScript after its header says so.
#[test]
fn an_eps_file_on_disk_that_can_t_open_says_why() {
    let dir = TempDir::new("reader-refused");
    let plates = b"%!PS-Adobe-3.0 EPSF-3.0\n%%BoundingBox: 0 0 9 9\n%%CyanPlate: art.C\n%%EndComments\n0 0 9 9 rectfill\n".to_vec();
    let mut outside = vec![0xC5, 0xD0, 0xD3, 0xC6];
    outside.extend([0xFF; 26]);
    for (bytes, why) in [(plates, crate::cmd::place::dcs::LINK_ONLY), (outside, "the file's preview header points outside the file")] {
        let path = dir.join("art.eps");
        std::fs::write(&path, &bytes).unwrap();
        let file = OpenFile::open(&path).unwrap();
        for source in [reader::Source::File(&file), reader::Source::Borrowed(&bytes)] {
            let refused = load_source_with("art.eps", source, &LoadOptions::default()).err().unwrap().to_string();
            assert!(refused.contains("can't open `art.eps`") && refused.contains(why), "{refused}");
        }
    }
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

/// Printer commands with a comment of `len` bytes, which end where a plot's instructions start.
fn plot_prolog(len: usize) -> String {
    format!("\x1b%-12345X@PJL COMMENT {}\n@PJL ENTER LANGUAGE=HPGL2\n", "x".repeat(len))
}

/// A plot has no signature. When the first bytes of a file end within the instructions that tell one,
/// after a long prolog, the bytes after them tell its format.
#[test]
fn a_plot_that_starts_at_the_end_of_the_first_bytes_is_told_by_the_bytes_after_them() {
    let prolog = |len: usize| plot_prolog(len) + "IN;";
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
    let past = plot_prolog(HEAD) + "SI0.2,0.3;";
    // The prolog spans more than four 256 KiB reads.
    let multi_read = prolog(16 * HEAD);
    for (start, rest, names) in [
        (&long[..], "SP1;PD1016,0;", &["part.plt", "part.prn"][..]),
        (&long[..], "Hello, world;", &[][..]),
        (past.as_bytes(), "SP1;PD1016,0;", &["part.plt"][..]),
        (multi_read.as_bytes(), "SP1;PD1016,0;", &["part.plt", "part.prn"][..]),
    ] {
        for name in ["part.plt", "part.prn"] {
            let path = dir.join(name);
            std::fs::write(&path, [start, rest.as_bytes()].concat()).unwrap();
            let opens = names.contains(&name);
            let path = path.to_string_lossy();
            let file = OpenFile::open(std::path::Path::new(&*path)).unwrap();
            assert_eq!(file_opens_in_parts(&path, &file, &Value::Null).unwrap(), opens, "{name}: {rest}");
            assert!(!file.is_held_whole(), "{name}: {rest}");
            let on_disk = |held: Source<'_>| Ok(matches!(held, Source::File(_)));
            assert_eq!(read_library_file(&path, None, on_disk).unwrap(), opens, "{name}: {rest}");
            FILES_READ.with(|r| r.borrow_mut().clear());
            let mut s = Session::new();
            let opened = s.execute("document.open", &json!({"path": path}));
            assert_eq!(opened.is_ok(), opens, "{name}: {rest}: {opened:?}");
            // Only a file that isn't a plot is read whole.
            assert_eq!(FILES_READ.with(|r| r.take()).is_empty(), opens, "{name}: {rest}");
            // The layer and the line.
            assert_eq!(s.doc().map_or(0, |d| d.doc.node_count()), if opens { 2 } else { 0 }, "{name}: {rest}");
        }
    }
}

/// A plot whose format check is canceled, or whose file is cut short by then, is not taken for another file.
/// The plot check skips files with headers or extensions that identify other formats.
#[test]
fn a_plot_that_changes_or_is_canceled_during_its_format_check_is_an_error() {
    let dir = TempDir::new("reader-prolog-changed");
    let token = CancelToken::new();
    token.cancel();
    let pdf = dir.join("art.plt");
    std::fs::write(&pdf, [&b"%PDF-1.7\n"[..], &[b' '; HEAD]].concat()).unwrap();
    let file = OpenFile::open(&pdf).unwrap();
    let opens = scope(&token, None, || file_opens_in_parts(&pdf.to_string_lossy(), &file, &Value::Null));
    assert!(matches!(opens, Ok(false)), "{opens:?}");

    let plot = plot_prolog(HEAD) + "IN;SP1;PD1016,0;";
    for (name, in_parts) in [("part.txt", true), ("part.pmd", false)] {
        let path = dir.join(name);
        std::fs::write(&path, &plot).unwrap();
        let file = OpenFile::open(&path).unwrap();
        let opens = scope(&token, None, || file_opens_in_parts(name, &file, &Value::Null));
        assert_eq!(opens.unwrap(), in_parts, "{name}");
    }

    let path = dir.join("part.prn");
    std::fs::write(&path, plot).unwrap();
    let name = path.to_string_lossy();
    let file = OpenFile::open(&path).unwrap();
    let opens = scope(&token, None, || file_opens_in_parts(&name, &file, &Value::Null));
    assert!(matches!(opens, Err(EngineError::Cancelled)), "{opens:?}");
    std::fs::File::options().write(true).open(&path).unwrap().set_len(HEAD as u64).unwrap();
    let error = file_opens_in_parts(&name, &file, &Value::Null).unwrap_err();
    assert_eq!(error.to_string(), SourceError::Changed.to_string());
}

#[test]
fn a_plot_check_reports_cancellation_from_its_last_read() {
    let dir = TempDir::new("reader-prolog-last-read");
    let path = dir.join("part.prn");
    std::fs::write(&path, plot_prolog(HEAD) + "IN;SP1;PD1016,0;").unwrap();
    let file = OpenFile::open(&path).unwrap();
    let token = CancelToken::new();
    let raised = token.clone();
    // The plot fits in one read of the check.
    let check = scope(&token, Some(at_first_read(move || raised.cancel())), || vectorcraft_cad::hpgl::file_is_hpgl(Source::File(&file), false));
    assert!(matches!(check, Err(SourceError::Cancelled)), "{check:?}");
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
        let path = dir.join(format!("{id}.bin"));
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
        let path = dir.join(format!("art.{id}"));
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
        let path = dir.join(format!("{what}.pct"));
        std::fs::write(&path, &bytes).unwrap();
        let file = OpenFile::open(&path).unwrap();
        let read = load_source_with(&path.to_string_lossy(), reader::Source::File(&file), &LoadOptions::default()).unwrap();
        assert_eq!((read.format.id, file.is_held_whole()), ("freehand", true), "{what}");
    }
}

/// The read of a picture that looks like a drawing passes on why it stopped, and only a file that is no
/// picture gives none.
#[test]
fn a_picture_that_looks_like_a_drawing_says_why_its_read_stopped() {
    let picture = metafiles().into_iter().find_map(|(id, bytes)| (id == "pict").then_some(bytes)).unwrap();
    let read = |bytes: &[u8]| load::picture_in(reader::Source::Borrowed(bytes)).map(|read| read.map(|(format, _)| format.id));
    assert_eq!(read(&picture).unwrap(), Some("pict"));
    assert_eq!(read(b"no picture").unwrap(), None);
    let token = CancelToken::new();
    token.cancel();
    let canceled = scope(&token, None, || read(&picture));
    assert!(matches!(canceled, Err(EngineError::Cancelled)), "{canceled:?}");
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

/// What an image file says about its profile is read after its pixels, and the file is checked again
/// after that.
#[test]
fn an_image_file_that_changes_after_its_pixels_are_read_opens_no_document() {
    let dir = TempDir::new("reader-changed-image");
    let path = dir.join("art.bmp");
    let mut out = std::io::Cursor::new(vec![]);
    image::RgbImage::new(300, 300).write_to(&mut out, image::ImageFormat::Bmp).unwrap();
    let mut bytes = out.into_inner();
    // The reader leaves these out, so only the check at the end of the read reports all of the file.
    bytes.resize(bytes.len() + (1 << 20), 0);
    std::fs::write(&path, bytes).unwrap();
    let (changes, at) = (std::rc::Rc::new(std::cell::Cell::new(0)), path.clone());
    let changed = changes.clone();
    let sink: ProgressSink = std::rc::Rc::new(move |done, total, what| {
        if what == READ_STEP && done == total && changed.replace(1) == 0 {
            std::fs::File::options().write(true).open(&at).unwrap().set_len(1 << 10).unwrap();
        }
    });
    let mut s = Session::new();
    let opened = scope(&CancelToken::new(), Some(sink), || s.execute("document.open", &json!({"path": path.to_string_lossy()})));
    assert_eq!(changes.get(), 1, "the file was changed");
    assert_eq!(opened.unwrap_err().to_string(), SourceError::Changed.to_string());
    assert_eq!(s.documents().len(), 0);
}

#[test]
fn an_image_that_changes_during_its_partial_read_opens_no_document() {
    let dir = TempDir::new("reader-changed-image");
    let path = dir.join("art.jxl");
    // Of the Exif box only the resolution is read, and the free box is skipped, so the pixels are more
    // than the 1 MiB after which a read reports its progress. They do not compress.
    let codestream = noisy_jxl(700);
    assert!(codestream.len() > (1 << 20) + HEAD, "{} bytes", codestream.len());
    let file = [JXL_HEADER, &boxed(b"jxlc", &codestream), &boxed(b"Exif", &jxl_exif()), &boxed(b"free", &vec![0; 2 * HEAD])].concat();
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

/// The first bytes hold all of these files, so a change after they are read shows only at the end.
#[test]
fn a_text_file_that_changes_after_it_is_read_opens_no_document() {
    let dir = TempDir::new("reader-text");
    // The second one has no text, which is not its error once the file has changed.
    for words in [r"{\rtf1 words}", r"{\rtf1 }"] {
        let path = dir.join("art.rtf");
        std::fs::write(&path, words).unwrap();
        let file = OpenFile::open(&path).unwrap();
        std::fs::File::options().write(true).open(&path).unwrap().set_len(1 << 10).unwrap();
        let read = read_input_for_open("art.rtf", file.into(), ReadFrom::default(), &Value::Null, false, false, false);
        assert_eq!(read.map(drop).unwrap_err().to_string(), SourceError::Changed.to_string());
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

/// A folder with the drawing of the DXF import tests as `plan.dxf` and, where this build converts DWG
/// drawings, as `plan.dwg` and `plan.dwt`.
fn drawings() -> (TempDir, Vec<String>) {
    let dxf = super::tests_dxfimport::plan();
    let mut files = vec![("plan.dxf", dxf.clone())];
    if vectorcraft_cad::dwg::DECODES {
        vectorcraft_cad::dwg::allow_in_process();
        let (dwg, _) = vectorcraft_cad::dwg::from_dxf(&dxf, vectorcraft_cad::DxfVersion::R2000).unwrap();
        files.extend([("plan.dwg", dwg.clone()), ("plan.dwt", dwg)]);
    }
    let dir = TempDir::new("reader-drawings");
    let paths = files.into_iter().map(|(name, bytes)| {
        let path = dir.join(name);
        std::fs::write(&path, bytes).unwrap();
        path.to_string_lossy().into_owned()
    });
    let paths = paths.collect();
    (dir, paths)
}

#[test]
fn a_drawing_opens_from_disk_as_from_memory_without_being_read_whole() {
    let (_dir, paths) = drawings();
    let mut s = Session::new();
    for path in &paths {
        let read = |source| load_source_with(path, source, &LoadOptions::default()).unwrap();
        let bytes = std::fs::read(path).unwrap();
        let file = OpenFile::open(std::path::Path::new(path)).unwrap();
        let (disk, memory) = (read(reader::Source::File(&file)), read(reader::Source::Borrowed(&bytes)));
        assert!(!file.is_held_whole(), "{path}");
        assert!(disk.doc.node_count() > 1, "{path}");
        assert_eq!(serde_json::to_value(&disk.doc).unwrap(), serde_json::to_value(&memory.doc).unwrap(), "{path}");
        assert_eq!((disk.format.id, &disk.warnings), (memory.format.id, &memory.warnings), "{path}");

        assert_eq!(read_whole(&mut s, "document.open", json!({"path": path})), [""; 0]);
        assert_eq!(read_whole(&mut s, "document.dxfInfo", json!({"path": path})), [""; 0]);
        assert_eq!(read_whole(&mut s, "document.open", json!({"path": path, "dxf": {"fit": true}})), [""; 0]);
    }
}

/// A drawing larger than Place holds stays on disk, and comes in as the same drawing does from memory. One left
/// on disk by import options that changes before it is placed is an error.
#[test]
fn a_large_drawing_is_placed_from_disk_as_from_memory() {
    let small = super::tests_dxfimport::plan();
    let mut large = small.clone();
    // The reader stops at the end-of-file marker, before these lines.
    large.resize(MAX_HELD_DRAWING as usize + 1, b'\n');
    let dir = TempDir::new("reader-large-drawing");
    let path = dir.join("plan.dxf");
    std::fs::write(&path, &large).unwrap();
    let name = path.to_string_lossy().into_owned();
    let placed = |p: Value| {
        let mut s = Session::new();
        s.execute("file.new", &json!({"width": 200, "height": 200})).unwrap();
        let read = read_whole(&mut s, "file.place", p);
        (read, serde_json::to_value(&s.doc().unwrap().doc.layers).unwrap())
    };
    for dxf in [json!({}), json!({"fit": true})] {
        let (read, disk) = placed(json!({"path": name, "dxf": dxf}));
        assert_eq!(read, [""; 0]);
        let (_, memory) = placed(json!({"name": "plan.dxf", "dataBase64": vectorcraft_format::base64_encode(&small), "dxf": dxf}));
        assert_eq!(disk, memory);
    }

    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 200, "height": 200})).unwrap();
    let comp = s.execute("file.place", &json!({"path": name, "layerComp": 1})).unwrap_err().to_string();
    assert!(comp.contains(crate::cmd::place::LAYER_COMP_ONLY), "{comp}");
    let job = || s.prepare_place(&json!({"path": name})).unwrap().with_file(std::sync::Arc::new(OpenFile::open(&path).unwrap()));
    assert!(job().read().is_ok());
    let kept = job();
    std::fs::write(&path, &small).unwrap();
    assert_eq!(kept.read().err().map(|e| e.to_string()), Some(SourceError::Changed.to_string()));
}

/// A large drawing that is gone when the changed artboard has it laid out again comes in as it was first read,
/// as a small one does.
#[test]
fn a_large_drawing_that_is_gone_is_laid_out_again_as_it_was_read() {
    let mut large = super::tests_dxfimport::plan();
    large.resize(MAX_HELD_DRAWING as usize + 1, b'\n');
    let dir = TempDir::new("reader-large-drawing-gone");
    let path = dir.join("plan.dxf");
    let params = json!({"path": path.to_string_lossy(), "dxf": {"fit": true}});
    let placed = |gone: bool, given: bool| {
        std::fs::write(&path, &large).unwrap();
        let mut s = Session::new();
        s.execute("file.new", &json!({"width": 200, "height": 200})).unwrap();
        let job = s.prepare_place(&params).unwrap();
        // The import options give the file they read, and any other place opens it by its path.
        let job = if given { job.with_file(std::sync::Arc::new(OpenFile::open(&path).unwrap())) } else { job };
        let read = job.read().unwrap();
        s.execute("artboard.setProps", &json!({"index": 0, "width": 1200, "height": 800})).unwrap();
        if gone {
            std::fs::remove_file(&path).unwrap();
        }
        let r = s.place_read(read).unwrap();
        let notes = r["warnings"].as_array().map_or(0, |w| w.iter().filter(|w| *w == crate::cmd::place::KEPT_FILES).count());
        (notes, serde_json::to_value(&s.doc().unwrap().doc.layers).unwrap())
    };
    let (none, there) = placed(false, false);
    let (one, gone) = placed(true, false);
    assert_eq!((none, one), (0, 1));
    assert_eq!(gone, there);
    // The file that was given is still the one that is open.
    assert_eq!(placed(true, true), (0, there));
}

/// A plot and a metafile larger than Place holds stay on disk, and come in as from memory, a plot that is
/// read again for the object it replaces and one whose first bytes are all prolog too.
#[test]
fn a_large_plot_or_metafile_is_placed_from_disk_as_from_memory() {
    let (dir, plot) = plot_file(1 << 20);
    let plot = std::fs::read(plot).unwrap();
    let after_prolog = [plot_prolog(HEAD).as_bytes(), &plot].concat();
    for (id, bytes) in metafiles().into_iter().chain([("plt", plot), ("prn", after_prolog)]) {
        assert!(bytes.len() as u64 > MAX_HELD_DRAWING, "{id}: {} bytes", bytes.len());
        let name = format!("art.{id}");
        let path = dir.join(&name);
        std::fs::write(&path, &bytes).unwrap();
        for replace in [false, true] {
            let placed = |mut p: Value| {
                let mut s = Session::new();
                s.execute("file.new", &json!({"width": 200, "height": 200})).unwrap();
                if replace {
                    s.execute("shape.rectangle", &json!({"x": 10, "y": 10, "width": 20, "height": 20})).unwrap();
                    p["replace"] = json!(true);
                }
                let read = read_whole(&mut s, "file.place", p);
                let doc = &s.doc().unwrap().doc;
                (read, doc.node_count(), serde_json::to_value(&doc.layers).unwrap())
            };
            let (read, objects, disk) = placed(json!({"path": path.to_string_lossy()}));
            assert_eq!(read, [""; 0], "{id}, replace {replace}");
            // The layer, the group and at least the two lines of the plot.
            assert!(objects > 3, "{id}: {objects}");
            let (_, _, memory) = placed(json!({"name": name, "dataBase64": vectorcraft_format::base64_encode(&bytes)}));
            assert_eq!(disk, memory, "{id}, replace {replace}");
        }
    }
}

/// A plot with a long prolog that no longer fits where the artboard moved is refused, not placed as it was
/// first read.
#[test]
fn a_plot_with_a_long_prolog_that_does_not_fit_when_read_again_is_refused() {
    let dir = TempDir::new("reader-prolog-again");
    let path = dir.join("part.prn");
    let write = |plot: &str| std::fs::write(&path, plot_prolog(HEAD) + plot).unwrap();
    write("IN;SP1;PD1016,0;");
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 300, "height": 200})).unwrap();
    let read = s.prepare_place(&json!({"path": path.to_string_lossy()})).unwrap().read().unwrap();
    // About 708,661 pt square, which extends past the canvas at the moved artboard.
    write("IN;SP1;PA0,0;PD10000000,10000000;PU;");
    std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().doc).artboards[0].rect = craft_geom::Rect::new(3_899_850.0, -100.0, 3_900_150.0, 100.0);
    let nodes = s.doc().unwrap().doc.node_count();
    let refused = s.place_read(read).unwrap_err().to_string();
    assert!(refused.contains("no art to place"), "{refused}");
    assert_eq!(s.doc().unwrap().doc.node_count(), nodes);
}

/// A file larger than Place holds for each reader that takes parts of one: its name, and the file.
fn large_files() -> Vec<(&'static str, Vec<u8>)> {
    let long = "x".repeat(MAX_HELD_DRAWING as usize);
    let svg = format!(r#"<svg xmlns="http://www.w3.org/2000/svg" width="90" height="70"><path d="M0 0H9V9Z"/><desc>{long}</desc></svg>"#);
    let eps = format!(
        "%!PS-Adobe-3.0 EPSF-3.0\n%%BoundingBox: 0 0 100 100\n%%EndComments\n10 10 30 30 rectfill\nshowpage\n{}%%EOF\n",
        "%x\n".repeat(30_000)
    );
    let samples = [90u8, 20, 200].repeat(300 * 300);
    let picture = craft_image_codecs::Image::from_u8(300, 300, craft_image_codecs::ChannelLayout::Rgb, samples).unwrap();
    let tiff = craft_image_codecs::encode(&picture, craft_image_codecs::Format::Tiff, &Default::default()).unwrap();
    let mut files = vec![
        ("art.bmp", noisy_bmp(200)),
        ("art.pcx", pcx_with_palette(|i| [i, 0, 255 - i])),
        ("art.pxr", pixar_picture()),
        ("art.tif", tiff),
        ("art.pdf", pdf_with_images(1200)),
        ("art.eps", eps.into_bytes()),
        ("art.svg", svg.into_bytes()),
        ("art.fh8", vectorcraft_freehand::synth::placed_image(&noisy_bmp(200), 8)),
        ("art.cdr", zipped_drawing()),
        ("art.txt", b"some words\n".repeat(6000)),
    ];
    files.extend(images_with_other_data().into_iter().map(|(_, name, file)| (name, file)));
    files
}

/// A file of any format larger than Place holds stays on disk, for the reader that File › Open uses to take
/// parts of it, and comes in as from memory.
#[test]
fn a_large_file_of_each_format_is_placed_from_disk_as_from_memory() {
    let dir = TempDir::new("place-large");
    for (name, bytes) in large_files() {
        assert!(bytes.len() as u64 > MAX_HELD_DRAWING, "{name}: {} bytes", bytes.len());
        let path = dir.join(name);
        std::fs::write(&path, &bytes).unwrap();
        // The last page that each file has.
        let page = if name == "art.pdf" { json!({"link": false, "page": 2}) } else { json!({"link": false}) };
        let from_disk = merged(json!({"path": path.to_string_lossy()}), &page);
        let placed = |p: Value| {
            let mut s = Session::new();
            s.execute("file.new", &json!({"width": 200, "height": 200})).unwrap();
            let read = read_whole(&mut s, "file.place", p);
            let doc = &s.doc().unwrap().doc;
            assert_eq!(s.doc().unwrap().selection.objects.len(), 1, "{name}: one object is placed");
            let images: Vec<_> = doc.images.iter().map(|(key, blob)| (key.clone(), blob.bytes.to_vec())).collect();
            (read, serde_json::to_value(&doc.layers).unwrap(), images)
        };
        let (read, objects, images) = placed(from_disk.clone());
        assert_eq!(read, [""; 0], "{name}");
        let data = vectorcraft_format::base64_encode(&bytes);
        let (_, held, held_images) = placed(merged(json!({"name": name, "dataBase64": data}), &page));
        assert_eq!(objects, held, "{name}");
        assert!(images == held_images, "{name}: the images differ");

        let file = std::sync::Arc::new(OpenFile::open(&path).unwrap());
        let mut s = Session::new();
        s.execute("file.new", &json!({"width": 200, "height": 200})).unwrap();
        assert!(s.prepare_place(&from_disk).unwrap().with_file(file.clone()).read().is_ok(), "{name}");
        // The text file and the TIFF with one image are decoded as whole files.
        assert_eq!(file.is_held_whole(), matches!(name, "art.txt" | "art.tif"), "{name}");
        assert_eq!(read_whole(&mut Session::new(), "file.place.info", from_disk), [""; 0], "{name}");
    }
}

/// An image placed from disk is linked to its file as one placed from memory is. A linked document holds its
/// whole file, however large.
#[test]
fn large_images_and_documents_placed_from_disk_keep_their_links() {
    let dir = TempDir::new("place-linked");
    let (_dir, native) = native_file("art.vectorcraft", MAX_HELD_DRAWING as usize);
    let mut files = large_files();
    files.retain(|(name, _)| matches!(*name, "art.bmp" | "art.tif" | "art.pdf" | "art.eps"));
    files.push(("art.png", image_file(image::ImageFormat::Png, HEAD + 1000)));
    files.push(("art.vectorcraft", std::fs::read(native).unwrap()));
    for (name, bytes) in files {
        assert!(bytes.len() as u64 > MAX_HELD_DRAWING, "{name}: {} bytes", bytes.len());
        let path = dir.join(name).to_string_lossy().into_owned();
        std::fs::write(&path, &bytes).unwrap();
        let mut s = Session::new();
        s.execute("file.new", &json!({"width": 200, "height": 200})).unwrap();
        let completed = std::rc::Rc::new(std::cell::Cell::new(0));
        let reported = completed.clone();
        let sink: ProgressSink = std::rc::Rc::new(move |read, total, what| {
            if what == READ_STEP && read == total {
                reported.set(reported.get() + 1);
            }
        });
        let read = scope(&CancelToken::new(), Some(sink), || read_whole(&mut s, "file.place", json!({"path": path})));
        if name == "art.tif" {
            // One read and the final file checks report completion. Hashing from disk would report it for each chunk read.
            assert!((1..=4).contains(&completed.get()), "{} completion reports for {name}", completed.get());
        }
        let st = s.doc().unwrap();
        let [id] = st.selection.objects[..] else { panic!("{name}: one object is placed") };
        let link = match &st.doc.node(id).unwrap().kind {
            NodeKind::Image(image) => {
                assert_eq!(read, [""; 0], "{name}");
                image.link.clone().unwrap()
            }
            NodeKind::PlacedDocument(placed) => {
                let read: Vec<_> = read.iter().map(vectorcraft_testkit::portable_path).collect();
                assert_eq!(read, [vectorcraft_testkit::portable_path(&path)], "{name}");
                placed.link.clone()
            }
            _ => panic!("{name}: not linked"),
        };
        let whole = crate::cmd::links::link_info(&path, &bytes);
        assert_eq!((link.path, link.size, link.hash), (whole.path, whole.size, whole.hash), "{name}");
    }
}

#[test]
fn linked_image_place_info_reads_less_than_half_the_file() {
    let dir = TempDir::new("place-info-linked");
    let path = dir.join("art.jp2");
    let bytes = [JP2, &boxed(b"free", &vec![0; OTHER_DATA])].concat();
    std::fs::write(&path, &bytes).unwrap();
    let reported = std::rc::Rc::new(std::cell::RefCell::new(vec![]));
    let seen = reported.clone();
    let sink: ProgressSink = std::rc::Rc::new(move |read, _, what| {
        if what == READ_STEP {
            seen.borrow_mut().push(read);
        }
    });
    let p = json!({"path": path.to_string_lossy(), "link": true});
    let files = scope(&CancelToken::new(), Some(sink), || read_whole(&mut Session::new(), "file.place.info", p));
    assert!(files.is_empty());
    let reported = reported.take();
    let end = bytes.len() as u64;
    assert_eq!(reported.last(), Some(&end));
    assert!(reported.iter().copied().filter(|&read| read < end).all(|read| read < end / 2), "{reported:?}");
}

/// A large DCS file is an error without its link, as a small one is.
#[test]
fn a_large_dcs_file_is_not_placed_without_its_link() {
    let dir = TempDir::new("place-dcs");
    let head = "%!PS-Adobe-3.0 EPSF-3.0\n%%BoundingBox: 0 0 9 9\n%%CyanPlate: art.C\n%%EndComments\n0 0 9 9 rectfill\n";
    let path = dir.join("art.eps").to_string_lossy().into_owned();
    std::fs::write(&path, format!("{head}{}", "%x\n".repeat(30_000))).unwrap();
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 200, "height": 200})).unwrap();
    let nodes = s.doc().unwrap().doc.node_count();
    let refused = s.execute("file.place", &json!({"path": path, "link": false})).unwrap_err().to_string();
    assert!(refused.contains(crate::cmd::place::dcs::LINK_ONLY), "{refused}");
    assert_eq!(s.doc().unwrap().doc.node_count(), nodes);
}

/// An image, a picked page and an image linked to its file place nothing when the file changes during their
/// read.
#[test]
fn a_large_file_that_changes_while_it_is_placed_places_nothing() {
    let dir = TempDir::new("place-changed");
    let files = [
        ("art.bmp", noisy_bmp(1100), json!({"link": false})),
        ("art.pdf", pdf_with_images(1200), json!({"link": false, "page": 1})),
        ("linked.bmp", noisy_bmp(1100), json!({})),
    ];
    for (name, bytes, options) in files {
        let path = dir.join(name);
        std::fs::write(&path, bytes).unwrap();
        let place = merged(json!({"path": path.to_string_lossy()}), &options);
        let mut s = Session::new();
        s.execute("file.new", &json!({"width": 200, "height": 200})).unwrap();
        let nodes = s.doc().unwrap().doc.node_count();
        let change = move || std::fs::File::options().write(true).open(&path).unwrap().set_len(1 << 10).unwrap();
        let placed = scope(&CancelToken::new(), Some(at_first_read(change)), || s.execute("file.place", &place));
        assert_eq!(placed.unwrap_err().to_string(), SourceError::Changed.to_string(), "{name}");
        assert_eq!(s.doc().unwrap().doc.node_count(), nodes, "{name}");
    }
}

/// A plot that changes while Place reads it from disk places nothing.
#[test]
fn a_large_plot_that_changes_while_it_is_placed_places_nothing() {
    let (_dir, path) = plot_file(3 << 20);
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 200, "height": 200})).unwrap();
    let nodes = s.doc().unwrap().doc.node_count();
    let changed = path.clone();
    let change = move || std::fs::File::options().write(true).open(&changed).unwrap().set_len(1 << 20).unwrap();
    let placed = scope(&CancelToken::new(), Some(at_first_read(change)), || s.execute("file.place", &json!({"path": path})));
    assert_eq!(placed.unwrap_err().to_string(), SourceError::Changed.to_string());
    assert_eq!(s.doc().unwrap().doc.node_count(), nodes);
}

/// A plot on disk that is gone when it has to be read again comes in as it was first read, with a note.
#[test]
fn a_large_plot_that_is_gone_when_it_is_read_again_is_placed_as_it_was_read() {
    let (_dir, path) = plot_file(1 << 20);
    let placed = |gone: bool| {
        let mut s = Session::new();
        s.execute("file.new", &json!({"width": 200, "height": 200})).unwrap();
        s.execute("shape.rectangle", &json!({"x": 10, "y": 10, "width": 20, "height": 20})).unwrap();
        let read = s.prepare_place(&json!({"path": path, "replace": true})).unwrap().read().unwrap();
        if gone {
            std::fs::remove_file(&path).unwrap();
        }
        let r = s.place_read(read).unwrap();
        let notes = r["warnings"].as_array().map_or(0, |w| w.iter().filter(|w| *w == crate::cmd::place::KEPT_FILES).count());
        (notes, serde_json::to_value(&s.doc().unwrap().doc.layers).unwrap())
    };
    let (none, there) = placed(false);
    let (one, gone) = placed(true);
    assert_eq!((none, one), (0, 1));
    assert_eq!(gone, there);
}

#[test]
fn a_large_plot_that_changes_during_the_replacement_read_is_an_error() {
    let (_dir, path) = plot_file(3 << 20);
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 200, "height": 200})).unwrap();
    s.execute("shape.rectangle", &json!({"x": 10, "y": 10, "width": 20, "height": 20})).unwrap();
    let nodes = s.doc().unwrap().doc.node_count();
    let read = s.prepare_place(&json!({"path": path, "replace": true})).unwrap().read().unwrap();
    let change = move || std::fs::File::options().write(true).open(&path).unwrap().set_len(1 << 20).unwrap();
    let placed = scope(&CancelToken::new(), Some(at_first_read(change)), || s.place_read(read));
    assert_eq!(placed.unwrap_err().to_string(), SourceError::Changed.to_string());
    assert_eq!(s.doc().unwrap().doc.node_count(), nodes);
}

#[test]
fn a_drawing_that_changes_or_is_canceled_while_it_opens_opens_no_document() {
    let (_dir, paths) = drawings();
    for path in &paths {
        let bytes = std::fs::read(path).unwrap();
        let mut s = Session::new();
        // The change and the cancel both come with the first bytes read.
        let at = path.clone();
        let sink: ProgressSink = std::rc::Rc::new(move |_, _, what| {
            if what == READ_STEP {
                std::fs::write(&at, b"0\nEOF\n").unwrap();
            }
        });
        let opened = scope(&CancelToken::new(), Some(sink), || s.execute("document.open", &json!({"path": path})));
        assert_eq!(opened.unwrap_err().to_string(), SourceError::Changed.to_string(), "{path}");

        let token = CancelToken::new();
        let stop = token.clone();
        let sink: ProgressSink = std::rc::Rc::new(move |_, _, what| {
            if what == READ_STEP {
                stop.cancel();
            }
        });
        let read = scope(&token, Some(sink), || load_source_with(path, reader::Source::Borrowed(&bytes), &LoadOptions::default()));
        assert!(matches!(read, Err(EngineError::Cancelled)), "{path}: {:?}", read.err());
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

/// An image file of 8 × 6 pixels in `format`, with bytes after its image that make it at least `len` long.
fn image_file(format: image::ImageFormat, len: usize) -> Vec<u8> {
    let mut file = std::io::Cursor::new(vec![]);
    image::RgbImage::from_pixel(8, 6, image::Rgb([90, 20, 200])).write_to(&mut file, format).unwrap();
    let mut file = file.into_inner();
    file.resize(file.len().max(len), 0);
    file
}

/// The document's image is the buffer that the file on disk was read into.
#[test]
fn an_image_file_opens_from_disk_and_keeps_the_buffer_it_was_read_into() {
    use image::ImageFormat as F;
    let dir = TempDir::new("reader-images");
    for (id, format, len) in [("png", F::Png, HEAD + 1000), ("jpg", F::Jpeg, 0), ("gif", F::Gif, 0), ("webp", F::WebP, 0)] {
        let bytes = image_file(format, len);
        let path = dir.join(format!("art.{id}"));
        std::fs::write(&path, &bytes).unwrap();
        let name = path.to_string_lossy().into_owned();

        let file = OpenFile::open(&path).unwrap();
        let source = reader::Source::File(&file);
        let read = load_source_with(&name, source, &LoadOptions::default()).unwrap();
        let memory = load_with(&name, &bytes, &LoadOptions::default()).unwrap();
        assert_eq!((read.format.id, read.doc.images.len()), (id, 1));
        assert_eq!(serde_json::to_value(&read.doc).unwrap(), serde_json::to_value(&memory.doc).unwrap(), "{id}");
        let image = read.doc.images.values().next().unwrap();
        assert_eq!(image.bytes.as_slice(), bytes, "{id}");
        assert!(std::ptr::eq(image.bytes.as_slice(), source.whole().unwrap().head()), "{id}: one buffer");

        let mut s = Session::new();
        for command in ["document.open", "file.newFromTemplate"] {
            assert_eq!(read_whole(&mut s, command, json!({"path": name})), [""; 0], "{id}, {command}");
            assert_eq!(s.doc().unwrap().doc.images.values().next().unwrap().bytes.as_slice(), bytes, "{id}, {command}");
        }
    }
}

/// A file with the signature of an image and nothing to decode gives the error it gives from memory.
#[test]
fn a_damaged_image_file_on_disk_opens_no_document() {
    let dir = TempDir::new("reader-damaged");
    let path = dir.join("art.png");
    let mut bytes = b"\x89PNG\r\n\x1a\n".to_vec();
    bytes.resize(200, 0);
    std::fs::write(&path, &bytes).unwrap();
    let name = path.to_string_lossy();
    let expected = load_with(&name, &bytes, &LoadOptions::default()).err().map(|e| e.to_string()).unwrap();
    let mut s = Session::new();
    let error = s.execute("document.open", &json!({"path": name})).unwrap_err().to_string();
    assert!(error.contains(&expected), "{error}");
    assert_eq!(s.documents().len(), 0);
}

/// JPEG and JPEG-LS files start alike, up to a frame header that can come after the first bytes. An
/// importer plug-in may read JPEG-LS, so without that header only the name of a JPEG file is enough.
#[test]
fn a_jpeg_whose_frame_header_is_not_in_the_first_bytes_is_told_by_its_name() {
    let mut head = vec![0; HEAD];
    // An application segment that ends past the first bytes.
    head[..6].copy_from_slice(&[0xFF, 0xD8, 0xFF, 0xE1, 0xFF, 0xFF]);
    for (name, in_parts) in [("photo.jpg", true), ("photo.JFIF", true), ("scan.jls", false), ("scan", false)] {
        assert_eq!(opens_in_parts(name, &head, &Value::Null), in_parts, "{name}");
        assert!(opens_in_parts(name, &image_file(image::ImageFormat::Jpeg, 0), &Value::Null), "{name}: with its frame header");
    }
}

/// An image file that changes while it is read, or whose read is canceled, opens nothing.
#[test]
fn an_image_file_that_changes_or_is_canceled_while_it_is_read_opens_no_document() {
    for cancels in [false, true] {
        let dir = TempDir::new("reader-image-stops");
        let path = dir.join("art.png");
        std::fs::write(&path, image_file(image::ImageFormat::Png, 1 << 20)).unwrap();
        let token = CancelToken::new();
        let (at, raised) = (path.clone(), token.clone());
        let sink: ProgressSink = std::rc::Rc::new(move |_, _, what| {
            if what == READ_STEP {
                if cancels {
                    raised.cancel();
                } else {
                    std::fs::File::options().write(true).open(&at).unwrap().set_len(2 << 20).unwrap();
                }
            }
        });
        let mut s = Session::new();
        let error = scope(&token, Some(sink), || s.execute("document.open", &json!({"path": path.to_string_lossy()}))).unwrap_err();
        if cancels {
            assert!(matches!(error, EngineError::Cancelled), "{error}");
        } else {
            assert_eq!(error.to_string(), SourceError::Changed.to_string());
        }
        assert_eq!(s.documents().len(), 0);
    }
}

/// Single-image TIFFs are read whole and open as they do from memory, with the same profile information.
#[test]
fn a_tiff_opens_from_disk_as_from_memory() {
    use craft_image_codecs::ChannelLayout as L;
    const SIDE: u32 = 300;
    let dir = TempDir::new("reader-tiff");
    // The inks of the last one become RGB, which the file doesn't store.
    for (layout, expected) in [(L::Rgb, Some(ColorMode::Rgb)), (L::Gray, None), (L::Cmyk, Some(ColorMode::Cmyk)), (L::CmykA, None)] {
        let samples = [90u8, 20, 200, 10, 128][..layout.channels()].repeat((SIDE * SIDE) as usize);
        let image = craft_image_codecs::Image::from_u8(SIDE, SIDE, layout, samples).unwrap();
        let bytes = craft_image_codecs::encode(&image, craft_image_codecs::Format::Tiff, &Default::default()).unwrap();
        assert!(bytes.len() > HEAD, "{layout:?}");
        let path = dir.join(format!("{layout:?}.tif"));
        std::fs::write(&path, &bytes).unwrap();
        let name = path.to_string_lossy().into_owned();

        let file = OpenFile::open(&path).unwrap();
        let source = reader::Source::File(&file);
        let read = load_source_with(&name, source, &LoadOptions::default()).unwrap();
        let memory = load_with(&name, &bytes, &LoadOptions::default()).unwrap();
        assert_eq!((read.format.id, read.doc.images.len()), ("tiff", 1));
        assert_eq!(serde_json::to_value(&read.doc).unwrap(), serde_json::to_value(&memory.doc).unwrap(), "{layout:?}");
        assert_eq!(read.inks.is_some(), layout == L::CmykA, "{layout:?}");
        for loaded in [&read, &memory] {
            let asked = match loaded.image_profile.as_ref().unwrap() {
                ImageProfile::Missing(model) => Some(*model),
                ImageProfile::Unasked => None,
                ImageProfile::Embedded { .. } => panic!("{layout:?}: no profile is embedded"),
            };
            assert_eq!(asked, expected, "{layout:?}");
        }
        assert!(file.is_held_whole(), "{layout:?}");
        if layout == L::Cmyk {
            let image = read.doc.images.values().next().unwrap();
            assert!(std::ptr::eq(image.bytes.as_slice(), source.whole().unwrap().head()), "one buffer");
        }

        let mut s = Session::new();
        assert_eq!(read_whole(&mut s, "document.open", json!({"path": name})), [""; 0], "{layout:?}");
    }
}

#[test]
fn an_rgb_tiff_reports_a_cmyk_profile_left_out_from_disk_and_memory() {
    use craft_image_codecs::{ChannelLayout, EncodeOptions, Format, Image, encode};
    use vectorcraft_color::cms::{FOGRA52_CMYK, icc_bytes};

    let profile = icc_bytes(FOGRA52_CMYK).unwrap();
    let image = Image::from_u8(1, 1, ChannelLayout::Rgb, vec![90, 20, 200]).unwrap().with_icc(Some(profile.to_vec()));
    let bytes = encode(&image, Format::Tiff, &EncodeOptions { embed_icc: true, ..Default::default() }).unwrap();
    let dir = TempDir::new("reader-tiff-profile");
    let path = dir.join("art.tif");
    std::fs::write(&path, &bytes).unwrap();
    let name = path.to_string_lossy();
    let file = OpenFile::open(&path).unwrap();
    let disk = load_source_with(&name, reader::Source::File(&file), &LoadOptions::default()).unwrap();
    let memory = load_with(&name, &bytes, &LoadOptions::default()).unwrap();
    assert!(file.is_held_whole());
    assert_eq!((disk.icc_left_out, memory.icc_left_out), (true, true));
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
