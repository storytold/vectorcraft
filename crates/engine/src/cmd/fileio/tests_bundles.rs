//! Affinity files that open from disk with only the parts that their documents use read.

use vectorcraft_affinity::synth::{F, Method, container, stream, tag};
use vectorcraft_doc::cancel::{CancelToken, scope};
use vectorcraft_doc::source::SourceError;
use vectorcraft_testkit::TempDir;

use super::load::{load_source_with, load_with};
use super::pdfimport::LoadOptions;
use super::reader::{OpenFile, Source};
use crate::EngineError;

/// `bytes` as a file on disk, open for reading, with its folder.
fn on_disk(name: &str, bytes: &[u8]) -> (TempDir, OpenFile) {
    let dir = TempDir::new("affinity-parts");
    let path = dir.join(name);
    std::fs::write(&path, bytes).unwrap();
    let file = OpenFile::open(&path).unwrap();
    (dir, file)
}

/// The object stream of a document that shows a rectangle.
fn rectangle() -> Vec<u8> {
    let shape = F::Def(
        10,
        vec![tag(b"ShpN")],
        vec![(tag(b"ShpB"), F::F64s(vec![0.0, 0.0, 20.0, 20.0])), (tag(b"Shpe"), F::Def(11, vec![tag(b"ShNR")], vec![]))],
    );
    let spread = F::Def(2, vec![tag(b"Sprd")], vec![(tag(b"SprB"), F::F64s(vec![0.0, 0.0, 40.0, 40.0])), (tag(b"Chld"), F::Shared(vec![shape]))]);
    stream(&[(tag(b"DocR"), F::Def(1, vec![tag(b"DocN")], vec![(tag(b"Chld"), F::Shared(vec![spread]))]))])
}

/// A `side` × `side` PNG preview.
fn preview(side: u32) -> Vec<u8> {
    let mut png = Vec::new();
    let image = image::RgbaImage::from_pixel(side, side, image::Rgba([10, 20, 30, 255]));
    image.write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png).unwrap();
    png
}

/// A file whose document is `doc`, with an entry that the document doesn't use and that is larger than
/// what is read of a file to find its format.
fn with_unused(doc: &[u8]) -> Vec<u8> {
    container(&[("d/1", &vec![7; 1 << 20], Method::Stored), ("doc.dat", doc, Method::Zlib)], Some(&preview(3)))
}

#[test]
fn an_affinity_file_on_disk_opens_without_being_read_whole() {
    // The second document doesn't read, so its preview opens.
    for (doc, preview_only) in [(rectangle(), false), (b"not a document".to_vec(), true)] {
        let bytes = with_unused(&doc);
        let (_dir, file) = on_disk("art.af", &bytes);
        let read = load_source_with("art.af", Source::File(&file), &LoadOptions::default()).unwrap();
        assert!(!file.is_held_whole(), "preview: {preview_only}");
        let whole = load_with("art.af", &bytes, &LoadOptions::default()).unwrap();
        assert_eq!((read.preview_only, whole.preview_only), (preview_only, preview_only));
        assert_eq!(read.warnings, whole.warnings);
        assert_eq!(read.doc.images.len(), usize::from(preview_only));
        assert_eq!(serde_json::to_value(&read.doc).unwrap(), serde_json::to_value(&whole.doc).unwrap(), "preview: {preview_only}");
    }
}

/// A file cut short after it was opened, and a canceled read, are errors: the preview doesn't open in
/// place of the document.
#[test]
fn an_affinity_file_on_disk_that_isnt_read_says_why() {
    let bytes = with_unused(&rectangle());
    let (dir, file) = on_disk("art.af", &bytes);
    let read = || load_source_with("art.af", Source::File(&file), &LoadOptions::default());
    let token = CancelToken::new();
    token.cancel();
    let canceled = scope(&token, None, read);
    assert!(matches!(canceled, Err(EngineError::Cancelled)), "{:?}", canceled.err());

    std::fs::OpenOptions::new().write(true).open(dir.join("art.af")).unwrap().set_len(bytes.len() as u64 / 2).unwrap();
    assert_eq!(read().err().unwrap().to_string(), SourceError::Changed.to_string());
}
