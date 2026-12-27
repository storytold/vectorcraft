//! VectorCraft Options after Save As: each artboard to a separate file (All or a range), Include
//! Linked Files, Embed ICC Profiles, Create PDF-Compatible File, Use Compression and Preview; the
//! web's Save As dialog shows them too.

use craft::ui::dialog::OpenDialog;
use serde_json::{Value, json};

use crate::tests_svg::app;
use crate::{VectorcraftApp, dialogs};

include!("../tests/support/tests/nativeoptions.rs");

/// A question asked when a Background Save or Export ends waits for a dialog open then to close.
#[test]
fn the_question_waits_for_an_open_dialog() {
    let (mut app, _) = app("/tmp/doc.vectorcraft");
    host(&mut app);
    let uid = app.session.active().unwrap().uid;
    dialogs::confirm::tell(&mut app, "Open", "");
    dialogs::confirm::ask_replace_files(&mut app, uid, &["/tmp/doc-B.vectorcraft".into()], &[], "", "file.save", json!({}));
    pass(&mut app);
    let keys: Vec<_> = open_dialogs(&app).into_iter().map(|o| o.key).collect();
    assert_eq!(keys, [Some(dialogs::confirm::MESSAGE.to_string())]);
    assert_eq!(replace_files(&app), None);
    answer(&mut app, &[], false);
    assert_eq!(replace_files(&app), Some(vec!["/tmp/doc-B.vectorcraft".to_string()]));
}
