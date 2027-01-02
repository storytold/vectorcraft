//! `document.open` PDF options (pages, Crop To, password) and `document.pdfInfo`.

use vectorcraft_testkit::pdf::{PdfPage, pdf};

use super::*;

include!("../../tests/support/cmd/fileio/tests_pdfimport.rs");

/// `linkPages` takes a PDF up to the largest file placed, and nothing else.
#[test]
fn pages_can_link_a_pdf_up_to_the_largest_file_placed() {
    let small = three_pages();
    let can_link = |name: &str, bytes: &[u8]| pages_can_link(name, reader::Source::Borrowed(bytes));
    assert!(can_link("pages.pdf", &small));
    assert!(!can_link("pages.svg", b"<svg xmlns=\"http://www.w3.org/2000/svg\"/>"));
    let mut big = vec![0u8; crate::cmd::place::document::MAX_FILE + 1];
    big[..small.len()].copy_from_slice(&small);
    assert!(!can_link("pages.pdf", &big), "over the limit");
    big.pop();
    assert!(can_link("pages.pdf", &big), "at the limit");
}

/// A `.ai` whose PDF part can't be read opens from its editing data, unless the open was
/// cancelled: then nothing is read from the editing data.
#[test]
fn a_cancelled_open_does_not_recover_from_editing_data() {
    use vectorcraft_doc::cancel::{self, CancelToken};
    use vectorcraft_testkit::ai;
    let bytes = ai::ai(&ai::sample_data(), "0 0 1 rg 10 10 20 20 re f (unfinished");
    let pdf_error = vectorcraft_pdf::import(&bytes).unwrap_err();
    assert!(matches!(pdf_error, vectorcraft_pdf::PdfError::Parse(_)), "{pdf_error:?}");
    let opts = LoadOptions::default();
    assert!(super::load::without_pdf_part((&bytes).into(), &opts, super::err(&pdf_error)).is_ok());
    let token = CancelToken::new();
    token.cancel();
    let read = cancel::scope(&token, None, || super::load::without_pdf_part((&bytes).into(), &opts, super::err(&pdf_error)));
    assert!(matches!(read, Err(crate::EngineError::Cancelled)), "{read:?}");
}

/// A shared `.ai` whose PDF part can't be read gives the same art from its editing data as a
/// borrowed one, and is let go once it is read.
#[test]
fn a_shared_file_recovers_from_its_editing_data_as_a_borrowed_one() {
    use std::sync::Arc;
    use vectorcraft_testkit::ai;
    let bytes = Arc::new(ai::ai(&ai::sample_data(), "0 0 1 rg 10 10 20 20 re f (unfinished"));
    let recover = |file: FileBytes<'_>| super::load::without_pdf_part(file, &LoadOptions::default(), super::err("unread")).unwrap();
    let (shared, notes) = recover((&bytes).into());
    let (borrowed, borrowed_notes) = recover(bytes.as_slice().into());
    assert!(shared.layers.iter().any(|l| l.children().is_some_and(|c| !c.is_empty())), "the editing data has art");
    assert_eq!((shared.layers, notes), (borrowed.layers, borrowed_notes));
    assert_eq!(Arc::strong_count(&bytes), 1);
}

/// A page of a shared PDF reads as the page of a borrowed one, with its password, and the file is let
/// go once it is read.
#[test]
fn a_page_of_a_shared_file_reads_as_of_a_borrowed_one() {
    use std::sync::Arc;
    let bytes = Arc::new(pdf(&[PdfPage::new(100.0, 50.0, ""), PdfPage::new(80.0, 40.0, "1 0 0 rg 5 5 20 20 re f")], Some("pw")));
    let opts = LoadOptions { password: Some("pw".into()), ..Default::default() };
    let (shared, notes) = shared_page_document(&bytes, 1, &opts).unwrap();
    let (borrowed, borrowed_notes) = page_document(&bytes, 1, &opts).unwrap();
    assert_eq!(shared.artboards[0].rect.width(), 80.0);
    assert_eq!((shared.layers, notes), (borrowed.layers, borrowed_notes));
    assert_eq!(Arc::strong_count(&bytes), 1);
    let locked = shared_page_document(&bytes, 1, &LoadOptions::default()).unwrap_err();
    assert_eq!(locked.to_string(), page_document(&bytes, 1, &LoadOptions::default()).unwrap_err().to_string());
}

/// Place's preview of a shared `.ai` whose page can't be read shows its editing data, as that of a
/// borrowed one, and lets the file go.
#[test]
fn a_preview_of_a_shared_file_recovers_as_of_a_borrowed_one() {
    use crate::cmd::place::pdf_preview_document;
    use std::sync::Arc;
    use vectorcraft_testkit::ai;
    let bytes = Arc::new(ai::ai(&ai::sample_data(), "0 0 1 rg 10 10 20 20 re f (unfinished"));
    let opts = LoadOptions::default();
    let shared = pdf_preview_document("art.ai", &bytes, None, 0, &opts).expect("the editing data's art");
    let borrowed = pdf_preview_document("art.ai", bytes.as_slice(), None, 0, &opts).unwrap();
    assert_eq!((shared.artboards[0].rect, shared.layers), (borrowed.artboards[0].rect, borrowed.layers));
    assert_eq!(Arc::strong_count(&bytes), 1);
}

/// A canceled preview of a shared file ends before the file is read as a PDF.
#[test]
fn a_canceled_page_of_a_shared_file_is_not_read() {
    use std::sync::Arc;
    use vectorcraft_doc::cancel::{self, CancelToken};
    let bytes = Arc::new(three_pages());
    let token = CancelToken::new();
    token.cancel();
    let mark = vectorcraft_pdf::read_mark();
    let opts = LoadOptions::default();
    let read = cancel::scope(&token, None, || shared_page_document(&bytes, 0, &opts));
    assert!(matches!(read, Err(crate::EngineError::Cancelled)), "{read:?}");
    let preview = cancel::scope(&token, None, || crate::cmd::place::pdf_preview_document("three.pdf", &bytes, None, 0, &opts));
    assert!(matches!(preview, Err(crate::EngineError::Cancelled)), "{preview:?}");
    assert_eq!(vectorcraft_pdf::reads_of_since(&bytes, mark), 0);
}

/// Place's preview of a page that can't be read gives the error `file.place` gives for that page.
#[test]
fn a_preview_of_an_unreadable_page_gives_the_error_of_place() {
    let bytes = pdf(&[PdfPage::new(100.0, 50.0, "1 0 0 rg 5 5 20 20 re f"), PdfPage::new(80.0, 40.0, "0 g (unfinished")], None);
    let preview = |page| crate::cmd::place::pdf_preview_document("two.pdf", &bytes, None, page, &LoadOptions::default());
    assert_eq!(preview(0).unwrap().artboards[0].rect.width(), 100.0);
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 200, "height": 200})).unwrap();
    let place = json!({"name": "two.pdf", "dataBase64": vectorcraft_format::base64_encode(&bytes), "page": 2, "link": false});
    let refused = s.execute("file.place", &place).unwrap_err().to_string();
    assert_eq!(preview(1).unwrap_err().to_string(), refused);
    assert!(preview(usize::MAX).unwrap_err().to_string().contains("page must be a whole number from 1"));
}

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn pdf_page_bytes_rejects_non_pdf_and_overflow_before_reading() {
    use crate::cmd::place::{pdf_page_bytes, pdf_preview_document};

    let dir = vectorcraft_testkit::TempDir::new("pdf-page-bytes-validation");
    let opts = LoadOptions::default();
    let bytes = three_pages();
    let overflow = pdf_preview_document("three.pdf", bytes.as_slice(), None, usize::MAX, &opts).unwrap_err().to_string();
    for (name, bytes, page, expected) in [
        ("drawing.ai", b"%!PS-Adobe-3.0\n".as_slice(), 0, "`drawing.ai` is not a PDF"),
        ("three.pdf", bytes.as_slice(), usize::MAX, overflow.as_str()),
    ] {
        let path = dir.join(name);
        std::fs::write(&path, bytes).unwrap();
        let file = OpenFile::open(&path).unwrap();
        // A read from this source would report that the file changed.
        std::fs::write(&path, b"changed").unwrap();
        let error = pdf_page_bytes(name, &file, page, &opts).unwrap_err().to_string();
        assert!(error.contains(expected), "{error}");
        assert!(!file.is_held_whole());
    }
}

/// A PDF page and a VectorCraft document placed linked from a file read already have the buffer the
/// place was given. An embedded copy of the page lets the file go.
#[test]
fn a_placed_file_keeps_the_buffer_it_was_given_only_when_linked() {
    use std::sync::Arc;
    let place = |path: &str, link: bool, bytes: &Arc<Vec<u8>>| {
        let mut s = crate::Session::new();
        s.execute("file.new", &json!({"width": 200, "height": 200})).unwrap();
        let job = s.prepare_place(&json!({"path": path, "link": link})).unwrap();
        let read = job.with_bytes(Arc::clone(bytes)).read().unwrap();
        s.place_read(read).unwrap();
        s
    };
    let page = share_file(pdf(&[PdfPage::new(90.0, 45.0, "1 0 0 rg 5 5 20 20 re f")], None));
    let embedded = place("placed-buffer.pdf", false, &page);
    assert_eq!(Arc::strong_count(&page), 1);
    assert!(embedded.doc().unwrap().doc.images.is_empty());
    let card = share_file(vectorcraft_format::save_file(&vectorcraft_doc::Document::new(90.0, 45.0)));
    for (path, bytes) in [("placed-buffer.pdf", &page), ("placed-buffer.vectorcraft", &card)] {
        let linked = place(path, true, bytes);
        let images = &linked.doc().unwrap().doc.images;
        assert!(images.values().any(|blob| Arc::ptr_eq(&blob.bytes, bytes)), "{path}");
    }
    // A buffer with much spare room is cut to size.
    let file = pdf(&[PdfPage::new(70.0, 35.0, "0 1 0 rg 5 5 20 20 re f")], None);
    let mut roomy = Vec::with_capacity(file.len() * 2);
    roomy.extend_from_slice(&file);
    let linked = place("placed-roomy.pdf", true, &Arc::new(roomy));
    let kept = &linked.doc().unwrap().doc.images.values().next().unwrap().bytes;
    assert_eq!(**kept, file);
    assert_eq!(kept.capacity(), kept.len());
}

/// The linked pages of a PDF opened with `linkPages` all have the shared buffer it was read from, or
/// one copy cut to size of a buffer with much spare room.
#[test]
fn linked_pages_keep_one_buffer_without_much_spare_room() {
    use std::sync::Arc;
    let open = |file: &Arc<Vec<u8>>| {
        let params = json!({"linkPages": true});
        let read = read_shared_for_open("linked-buffer.pdf", file, Some("linked-buffer.pdf".into()), &params, false, false, false).unwrap();
        read.document().images.values().map(|blob| Arc::clone(&blob.bytes)).collect::<Vec<_>>()
    };
    // Each file has contents of its own: a page read before keeps the buffer of that read.
    let two_pages =
        |width: f64| pdf(&[PdfPage::new(width, 41.0, "1 0 0 rg 5 5 20 20 re f"), PdfPage::new(width, 43.0, "0 0 1 rg 5 5 20 20 re f")], None);
    let file = share_file(two_pages(81.0));
    let kept = open(&file);
    assert_eq!(kept.len(), 2);
    assert!(kept.iter().all(|bytes| Arc::ptr_eq(bytes, &file)), "the pages have the file's own buffer");

    let file = two_pages(83.0);
    let mut roomy = Vec::with_capacity(file.len() * 2);
    roomy.extend_from_slice(&file);
    let roomy = Arc::new(roomy);
    let kept = open(&roomy);
    assert_eq!(kept.len(), 2);
    assert_eq!(*kept[0], file);
    assert_eq!(kept[0].capacity(), kept[0].len());
    assert!(kept.iter().all(|bytes| Arc::ptr_eq(bytes, &kept[0])), "one copy for every page");
    assert_eq!(Arc::strong_count(&roomy), 1);
}

/// A canceled read of the editing data of a `.ai` saved without PDF compatibility is a cancel, not
/// editing data that can't be read.
#[test]
fn a_canceled_read_of_editing_data_alone_is_a_cancel() {
    use vectorcraft_doc::cancel::{self, CancelToken};
    let decoded = Ok(vectorcraft_testkit::ai::sample_data());
    let read = || super::load::editing_copy_alone(&decoded, &LoadOptions::default(), Default::default(), None, true);
    assert!(read().is_ok());
    let token = CancelToken::new();
    token.cancel();
    let canceled = cancel::scope(&token, None, read);
    assert!(matches!(canceled, Err(crate::EngineError::Cancelled)), "{canceled:?}");
}

#[test]
fn a_canceled_page_read_does_not_retry_the_file() {
    use crate::EngineError;
    use vectorcraft_doc::cancel::{self, CancelToken};

    let bytes = three_pages();
    let opts = LoadOptions::default();
    let recover = |error| {
        let mark = vectorcraft_pdf::read_mark();
        let read = page_or_editing_data("pages.pdf", (&bytes).into(), None, &opts, 0, Err(error));
        assert_eq!(vectorcraft_pdf::reads_of_since(&bytes, mark), 0);
        assert!(matches!(read, Err(EngineError::Cancelled)), "{read:?}");
    };
    recover(EngineError::Cancelled);

    let token = CancelToken::new();
    token.cancel();
    cancel::scope(&token, None, || recover(super::err(vectorcraft_pdf::PdfError::PlaceholderOnly)));
}

#[test]
fn cancellation_during_a_page_retry_replaces_the_original_page_error() {
    use std::rc::Rc;
    use vectorcraft_doc::cancel::{self, CancelToken, ProgressSink};

    let bytes = three_pages();
    let opts = LoadOptions::default();
    let retry = || page_or_editing_data("pages.pdf", (&bytes).into(), None, &opts, 0, Err(super::err("original page error")));
    assert_eq!(retry().unwrap_err().to_string(), "original page error");

    let token = CancelToken::new();
    let stop = token.clone();
    let sink: ProgressSink = Rc::new(move |_, _, what| {
        if what == vectorcraft_pdf::PAGE_STEP {
            stop.cancel();
        }
    });
    let read = cancel::scope(&token, Some(sink), retry);
    assert!(token.is_cancelled());
    assert!(matches!(read, Err(crate::EngineError::Cancelled)), "{read:?}");
}
