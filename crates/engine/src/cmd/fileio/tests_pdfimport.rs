//! `document.open` PDF options (pages, Crop To, password) and `document.pdfInfo`.

use vectorcraft_testkit::pdf::{PdfPage, pdf};

use super::*;

include!("../../tests/support/cmd/fileio/tests_pdfimport.rs");

/// `linkPages` takes a PDF up to the largest file placed, and nothing else.
#[test]
fn pages_can_link_a_pdf_up_to_the_largest_file_placed() {
    let small = three_pages();
    assert!(pages_can_link("pages.pdf", &small));
    assert!(!pages_can_link("pages.svg", b"<svg xmlns=\"http://www.w3.org/2000/svg\"/>"));
    let mut big = vec![0u8; crate::cmd::place::document::MAX_FILE + 1];
    big[..small.len()].copy_from_slice(&small);
    assert!(!pages_can_link("pages.pdf", &big), "over the limit");
    big.pop();
    assert!(pages_can_link("pages.pdf", &big), "at the limit");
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
    assert!(super::load::without_pdf_part(&bytes, &opts, super::err(&pdf_error)).is_ok());
    let token = CancelToken::new();
    token.cancel();
    let read = cancel::scope(&token, None, || super::load::without_pdf_part(&bytes, &opts, super::err(&pdf_error)));
    assert!(matches!(read, Err(crate::EngineError::Cancelled)), "{read:?}");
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
        let read = page_or_editing_data("pages.pdf", &bytes, None, &opts, 0, Err(error));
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
    let retry = || page_or_editing_data("pages.pdf", &bytes, None, &opts, 0, Err(super::err("original page error")));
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
