//! The Concept to Vector panel drawn headless: its routes (Window, Object, the context menu,
//! Properties and the Control bar), why it can't run, the style limit, the disabled prompt,
//! Generate at once and off the UI thread, Cancel, and Insert Selected as one undo step.

use serde_json::json;
use vectorcraft_engine::Session;

use super::{generate, insert, show};
use crate::VectorcraftApp;
use crate::tests_labels::painted_text;

include!("../../../../ui-egui/src/tests/support/panels/concept_vector/tests.rs");

/// The panel says its styles are offline Image Trace styles, disables the prompt, allows 1 to 8
/// styles, and shows why it can't run with nothing to use.
#[test]
fn the_panel_shows_offline_styles_a_disabled_prompt_and_why_it_cannot_run() {
    let mut app = app();
    let text = painted_text(&mut app, show);
    // The provider's first and last styles stand for the check box of each.
    let shown = [
        "Offline Image Trace styles, made on this computer",
        "Offline styles do not use prompts",
        "Outline",
        "Gray Tones",
        "Detail",
        "5 / 8",
        "Generate",
    ];
    for s in shown {
        assert!(text.contains(s), "{s}: {text}");
    }
    app.run("select.none", json!({})).unwrap();
    let text = painted_text(&mut app, show);
    assert!(text.contains("select one image or an unexpanded Image Trace object"), "{text}");
}

/// The results show only while the document they were made in is the active one: in another
/// document neither they nor Insert Selected show, and they show again on going back.
#[test]
fn results_show_only_in_the_document_they_were_made_in() {
    let mut app = app();
    generate(&mut app).unwrap();
    assert!(painted_text(&mut app, show).contains("Insert Selected"));
    app.run("file.new", json!({"width": 400, "height": 300})).unwrap();
    let text = painted_text(&mut app, show);
    assert!(!text.contains("Insert Selected"), "{text}");
    assert!(app.concept_runs.job().is_some(), "the job is kept");
    assert!(app.session.set_active(0));
    assert!(painted_text(&mut app, show).contains("Insert Selected"));
}

/// Insert Selected after the image moved: the job no longer applies, and nothing changes.
#[test]
fn insert_after_the_image_moved_changes_nothing() {
    let mut app = app();
    generate(&mut app).unwrap();
    app.run("object.transform", json!({"matrix": [1, 0, 0, 1, 5, 0]})).unwrap();
    let (steps, roots) = (undo_steps(&app), root_count(&app));
    let e = insert(&mut app).unwrap_err();
    assert!(e.contains("no longer applies"), "{e}");
    assert_eq!((undo_steps(&app), root_count(&app)), (steps, roots));
}
