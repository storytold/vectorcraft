//! Windows metafiles another app copied paste as vector art (M4.95, through the system clipboard
//! service of M4.57), and so do copied EPS, `.ai` and CAD drawing files. The cells a spreadsheet
//! copies beside such a picture paste in its place.

use craft::platform::clipboard::Flavor;
use serde_json::json;
use vectorcraft_engine::cmd::clipboard::{EPS, TEXT};

use crate::VectorcraftApp;
use crate::sysclip::ClipboardReadError;
use crate::tests_sysclip::{app, copy_elsewhere, copy_rect, count};

include!("../../../ui-egui/src/tests/support/tests/sysclip_emf.rs");

/// A clipboard replaced while the worker looks for better art stops the paste: the preview of the
/// old copy is not pasted.
#[test]
fn a_clipboard_replaced_during_the_search_pastes_nothing() {
    let (mut app, board) = app();
    copy_rect(&mut app);
    // Another app's copy, so that Paste reads it instead of pasting the app's own.
    copy_elsewhere(&board, vec![(EPS, PREVIEW_EPS.to_vec())]);
    app.services.clipboard_read_later = Some(Box::new(|_| {
        let mut first = true;
        Some(Box::new(move |mimes: &[&str]| {
            if std::mem::take(&mut first) {
                return Ok(Some(Flavor::new(EPS, PREVIEW_EPS.to_vec())));
            }
            // The copy has no text beside the EPS. It is replaced before the search for better art.
            if mimes == [TEXT] { Ok(None) } else { Err(ClipboardReadError::OfferChanged) }
        }))
    }));
    user_pastes(&mut app);
    assert_eq!(count(&app), 1, "only the copied rectangle");
    assert!(app.ui.status.starts_with("Couldn't paste from the clipboard: the system clipboard changed"), "{}", app.ui.status);
}
