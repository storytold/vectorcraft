use std::cell::RefCell;
use std::rc::Rc;

use craft::ui::testing::Fixture;
use vectorcraft_engine::Session;

use crate::{Services, VectorcraftApp};

include!("../tests/support/app/tests.rs");

/// The app's state can lie on the stack, once for each window a test makes, so a file that waits for
/// its profile question is kept behind a pointer, and a read file holds one document by value: the
/// copies it keeps to apply Color Settings' policies again lie on the heap.
#[test]
fn a_file_that_waits_for_its_question_adds_no_document_to_the_app_state() {
    use std::mem::{size_of, size_of_val};
    let app = app_with_a_document();
    assert_eq!(size_of_val(&app.pending_profile_open), size_of::<usize>(), "the waiting file lies in the app's state");
    let (file, document) = (size_of::<vectorcraft_engine::cmd::fileio::ReadFile>(), size_of::<vectorcraft_doc::Document>());
    assert!(file < 2 * document, "a read file of {file} bytes holds more than one document of {document} bytes");
}

/// The status bar translates the sentence of a failed font command and shows the glyph on its detail line as it is.
#[test]
fn a_failed_font_command_that_names_a_glyph_is_translated_in_the_status_bar() {
    use crate::chrome::status_message;
    use crate::i18n::{Lang, LangExt, in_language, tr_ctx_row};

    let german = Lang::from_code("de").unwrap();
    let sentence = "an inline graphic has no glyphs";
    let translated = tr_ctx_row(german, "@msg", sentence).unwrap();
    assert_ne!(translated, sentence);
    let mut app = app_with_a_document();
    let ids = [
        "document.installFont",
        "document.exportFont",
        "document.setFontSettings",
        "document.addGlyphArtboard",
        "document.groupKerning",
        "document.addSelectionAsCharacters",
    ];
    for id in ids {
        app.set_command_error(id, &format!("invalid parameters for `{id}`: {sentence}\nA"));
        let shown = in_language(german, || status_message(&app));
        assert!(shown.contains(translated) && shown.contains(id) && shown.ends_with(" A"), "{shown}");
        assert!(!shown.contains('\n') && !shown.contains(sentence), "{shown}");
    }
    app.set_command_error("text.setGlyphAlternate", "an error of another command\nA");
    assert!(app.ui.status_font_error.is_none());
}

/// The smoke trial: a debug assert or a panic anywhere in the whole frame (the shell, the dock,
/// the canvas, the dialogs and the messages) shows only when the whole window runs, which no
/// component trial does.
#[test]
fn the_whole_window_shows_for_three_frames() {
    let app = Rc::new(RefCell::new(app_with_a_document()));
    let shown = Rc::clone(&app);
    let mut fixture = Fixture::new(move |ui| shown.borrow_mut().ui(ui));
    crate::testing::install(fixture.ctx());
    let host = app.borrow().host.clone();
    fixture.room(egui::vec2(1440.0, 900.0)).host(host);
    for _ in 0..3 {
        app.borrow_mut().tick(fixture.ctx());
        fixture.frame(Vec::new());
    }
    let area = app.borrow().canvas.windows.area;
    assert!(area.is_some_and(|r| r.width() > 0.0 && r.height() > 0.0), "the document got no room in the window: {area:?}");
}
