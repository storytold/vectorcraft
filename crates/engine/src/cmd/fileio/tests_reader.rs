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
