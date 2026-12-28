//! Files that open from disk through the readers of their formats.

use serde_json::json;
use vectorcraft_doc::cancel::{CancelToken, ProgressSink, scope};
use vectorcraft_doc::source::{HEAD, READ_STEP, SourceError};
use vectorcraft_doc::{ColorMode, ImageBlob, ImageObject, Node, NodeKind};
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

/// An RGB or gray TIFF on disk isn't read whole, and a CMYK one, whose image keeps the file, is read into
/// one buffer. All of them open as they do from memory, with the same question about their profile.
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
        assert_eq!(file.is_held_whole(), layout.is_cmyk(), "{layout:?}");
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
    assert!(!file.is_held_whole());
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
