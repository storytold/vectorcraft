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
