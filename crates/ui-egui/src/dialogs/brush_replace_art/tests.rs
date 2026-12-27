use serde_json::json;
use vectorcraft_doc::NodeId;

use super::super::brush_delete::tests::{answer, app, save_for_revert};
use super::*;
use crate::VectorcraftApp;

/// The module's `pump`, on the interface's own app.
fn pump(app: &mut VectorcraftApp, ctx: &egui::Context) {
    super::pump(app, ctx);
}

include!("../../tests/support/dialogs/brush_replace_art/tests.rs");

/// Each answer of the question runs its command: Apply to Strokes gives the brush the new art and
/// the strokes redraw with it, Leave Strokes adds a copy and keeps the brush, Cancel changes nothing.
#[test]
fn each_answer_runs_its_command() {
    // (answer, undo steps added, height of Bar, height of Bar copy)
    let table = [(Some("proceed"), 1, 20.0, None), (Some("alternate"), 1, 8.0, Some(20.0)), (None, 0, 8.0, None)];
    for (choice, steps, bar, copy) in table {
        let mut app = app();
        let (path, tall) = used_brush(&mut app);
        let before = app.session.active().unwrap().history.undo.len();
        replace(&mut app, "Bar", &[tall]);
        assert!(asks(&app), "strokes use Bar: it asks");
        answer::<ReplaceArtQuestion>(&mut app, choice, pump);
        assert!(!asks(&app));
        assert_eq!(app.session.active().unwrap().history.undo.len(), before + steps, "{choice:?}");
        assert!((art_height(&mut app, "Bar") - bar).abs() < 1e-6, "{choice:?}");
        if let Some(copy) = copy {
            assert!((art_height(&mut app, "Bar copy") - copy).abs() < 1e-6);
        }
        let stroke = app.session.active().unwrap().doc.node(path).and_then(|n| n.appearance.stroke()).unwrap();
        assert_eq!(stroke.brush.as_deref(), Some("Bar"), "{choice:?}");
    }
}

#[test]
fn a_button_changes_no_brush_after_another_document_became_active() {
    let mut app = app();
    let (_, tall) = used_brush(&mut app);
    replace(&mut app, "Bar", &[tall]);
    app.run("file.new", json!({"width": 200, "height": 100})).unwrap();
    app.run("document.activate", json!({"index": 0})).unwrap();
    app.run("document.activate", json!({"index": 1})).unwrap();
    answer::<ReplaceArtQuestion>(&mut app, Some("proceed"), pump);
    assert!(!asks(&app));
    app.run("document.activate", json!({"index": 0})).unwrap();
    assert!((art_height(&mut app, "Bar") - 8.0).abs() < 1e-6);
}

#[test]
fn stale_replace_approval_keeps_the_saved_brush_art_after_revert() {
    let mut app = app();
    let (_, tall) = used_brush(&mut app);
    let thick = rect(&mut app, 10.0, 65.0, 40.0, 30.0);
    let file = save_for_revert(&mut app, "replace-revert");
    let st = app.session.active().unwrap();
    let (uid, reverts) = (st.uid, st.reverts);

    app.run("brush.replaceArt", json!({"name": "Bar", "ids": [tall], "applyToStrokes": true})).unwrap();
    assert!((art_height(&mut app, "Bar") - 20.0).abs() < 1e-6);
    replace(&mut app, "Bar", &[thick]);
    assert!(asks(&app));
    app.run("file.revert", json!({"confirmed": true})).unwrap();
    let _ = std::fs::remove_file(file);
    let st = app.session.active().unwrap();
    assert_eq!((st.uid, st.reverts), (uid, reverts + 1));
    assert!(st.doc.node(NodeId(thick)).is_some(), "the restored drawing shares the same local source ID");
    assert!((art_height(&mut app, "Bar") - 8.0).abs() < 1e-6);

    let undo = app.session.active().unwrap().history.undo.len();
    answer::<ReplaceArtQuestion>(&mut app, Some("proceed"), pump);
    assert!((art_height(&mut app, "Bar") - 8.0).abs() < 1e-6, "the stale answer leaves the restored brush intact");
    assert_eq!(app.session.active().unwrap().history.undo.len(), undo);
    assert_eq!(app.ui.status, "The document was reverted. Reopen this dialog to continue.");
}
