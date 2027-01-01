use std::collections::BTreeSet;
use vectorcraft_ui_egui::testing::steps::AppSteps;

use serde_json::json;
use vectorcraft_doc::NodeId;
use vectorcraft_engine::Session;

use crate::VectorcraftApp;
use crate::addons::dialogs::tests as host;
use crate::tests::panel_harness::Panel as Harness;

/// An app with a window and two rectangles: anchors 0 and 1 of the first selected, and segment 1
/// of the second (whose ends are its anchors 1 and 2) beside its anchor 3.
fn app() -> (VectorcraftApp, NodeId, NodeId) {
    let mut app = crate::testing::windowed(VectorcraftApp::new(Session::new(), Default::default()));
    app.run("file.new", json!({"width": 400, "height": 300})).unwrap();
    let mut rect = |x| NodeId(app.run("shape.rectangle", json!({"x": x, "y": 10, "width": 50, "height": 50})).unwrap()["id"].as_u64().unwrap());
    let (a, b) = (rect(10), rect(100));
    let items = json!([{"id": a.0, "anchors": [[0, 0], [0, 1]]}, {"id": b.0, "anchors": [[0, 3]]}]);
    app.run("select.anchorsMany", json!({"items": items})).unwrap();
    app.run("select.segments", json!({"id": b.0, "segments": [[0, 1]], "mode": "add"})).unwrap();
    (app, a, b)
}

fn refs(v: &[(usize, usize)]) -> BTreeSet<(usize, usize)> {
    v.iter().copied().collect()
}

/// The selected anchors of `id`, and whether any segment is selected.
fn points(app: &VectorcraftApp, id: NodeId) -> (Option<BTreeSet<(usize, usize)>>, bool) {
    let sel = &app.session.doc().unwrap().selection;
    (sel.anchors.get(&id).cloned(), !sel.segments.is_empty())
}

#[test]
fn the_dialog_previews_keeps_on_ok_and_takes_the_segment_ends_from_the_keyboard() {
    let (app, a, b) = app();
    let undo = app.session.doc().unwrap().history.undo.len();
    let mut panel = Harness::new(app, crate::tests::picks::dialogs);
    host::open_item(&mut panel.app(), "Selection Tools", "Edit Points Only…");
    panel.frame();
    let id = host::dialog_id(&panel.app());
    assert_eq!(host::read(&panel.app(), id, |f| f.bool("segmentEnds")), Some(false));
    assert_eq!(points(&panel.app(), b), (Some(refs(&[(0, 3)])), false), "the preview drops the segment and its ends");
    assert_eq!(points(&panel.app(), a).0, Some(refs(&[(0, 0), (0, 1)])));
    panel.focus("Keep Ends of Selected Segments");
    panel.key(egui::Key::Space, egui::Modifiers::NONE);
    panel.frame();
    assert_eq!(host::read(&panel.app(), id, |f| f.bool("segmentEnds")), Some(true));
    assert_eq!(points(&panel.app(), b), (Some(refs(&[(0, 1), (0, 2), (0, 3)])), false), "the ends are kept as anchor points");
    panel.click("OK");
    panel.frame();
    let app = panel.app();
    assert!(!app.any_dialog_open());
    assert_eq!(points(&app, b), (Some(refs(&[(0, 1), (0, 2), (0, 3)])), false));
    assert_eq!(app.session.doc().unwrap().history.undo.len(), undo, "a selection change is not an undo step");
}

#[test]
fn ok_drops_puppet_pins_without_an_undo_step() {
    for previewing in [true, false] {
        let (mut app, a, b) = app();
        app.run("select.set", json!({"ids": [a.0, b.0]})).unwrap();
        app.run("object.group", json!({})).unwrap();
        app.run("object.puppetWarp", json!({"pins": [[35, 35]], "moved": [[35, 35]], "rest": true})).unwrap();
        assert!(app.session.doc().unwrap().doc.puppet.is_some());
        let undo = app.session.doc().unwrap().history.undo.len();
        host::open_item(&mut app, "Selection Tools", "Edit Points Only…");
        let id = host::dialog_id(&app);
        if previewing {
            host::frame(&mut app);
            assert!(app.session.doc().unwrap().doc.puppet.is_none());
        }
        assert!(host::confirm(&app, id));
        host::frame(&mut app);
        assert!(!app.any_dialog_open());
        let st = app.session.doc().unwrap();
        assert!(st.doc.puppet.is_none());
        assert_eq!(st.selection.objects, vec![a, b]);
        assert!(!app.session.in_interaction());
        assert_eq!(st.history.undo.len(), undo, "pin cleanup does not add an undo step");
    }
}

#[test]
fn cancel_puts_the_selection_back() {
    let (app, _, b) = app();
    let before = app.session.doc().unwrap().selection.clone();
    let mut panel = Harness::new(app, crate::tests::picks::dialogs);
    host::open_item(&mut panel.app(), "Selection Tools", "Edit Points Only…");
    panel.frame();
    assert_eq!(points(&panel.app(), b), (Some(refs(&[(0, 3)])), false));
    panel.click("Cancel");
    panel.frame();
    let app = panel.app();
    assert!(!app.any_dialog_open());
    assert_eq!(app.session.doc().unwrap().selection, before);
}

/// Clear while the dialog previews deletes the anchors on show, without the segment the preview dropped, as an undo step
/// that Cancel keeps.
#[test]
fn clear_during_the_preview_deletes_the_shown_points_and_survives_cancel() {
    let (mut app, _, b) = app();
    let undo = app.session.doc().unwrap().history.undo.len();
    host::open_item(&mut app, "Selection Tools", "Edit Points Only…");
    let id = host::dialog_id(&app);
    host::frame(&mut app);
    assert_eq!(points(&app, b), (Some(refs(&[(0, 3)])), false));
    app.run("edit.clear", json!({})).unwrap();
    host::frame(&mut app);
    host::cancel(&app, id);
    host::frame(&mut app);
    assert!(!app.any_dialog_open() && !app.session.in_interaction());
    let state = app.session.doc().unwrap();
    assert_eq!(state.history.undo.len(), undo + 1);
    let mut left: Vec<usize> = state.doc.layers[0].children().unwrap().iter().map(|path| path.path_data().unwrap().anchor_count()).collect();
    left.sort_unstable();
    assert_eq!(left, [2, 3], "the first rectangle loses two anchors and the second one");
}

#[test]
fn successful_preview_and_confirmation_preserve_another_status() {
    for previewing in [true, false] {
        let (mut app, _, _) = app();
        host::open_item(&mut app, "Selection Tools", "Edit Points Only…");
        let id = host::dialog_id(&app);
        app.status("The active text edit reported a warning.");
        if previewing {
            host::frame(&mut app);
            assert_eq!(app.ui.status, "The active text edit reported a warning.");
        }
        assert!(host::confirm(&app, id));
        host::frame(&mut app);
        assert_eq!(app.ui.status, "The active text edit reported a warning.");
        assert!(!app.any_dialog_open());
    }
}

#[test]
fn recovering_from_a_preview_error_preserves_a_later_status() {
    for previewing in [true, false] {
        for same_text in [true, false] {
            let (mut app, a, _) = app();
            app.run("select.segments", json!({"id": a.0, "segments": [[0, 0]]})).unwrap();
            host::open_item(&mut app, "Selection Tools", "Edit Points Only…");
            let id = host::dialog_id(&app);
            host::frame(&mut app);
            assert!(app.ui.status.contains("no anchor points are selected"));
            let status = if same_text { app.ui.status.clone() } else { "Another command reported a warning.".to_owned() };
            app.status(status.clone());
            host::set(&app, id, "segmentEnds", json!(true));
            if previewing {
                host::frame(&mut app);
                assert_eq!(app.ui.status, status);
            }
            assert!(host::confirm(&app, id));
            host::frame(&mut app);
            assert_eq!(app.ui.status, status);
        }
    }
}

#[test]
fn keeping_segment_ends_clears_the_preview_error() {
    for previewing in [true, false] {
        let (mut app, a, _) = app();
        app.run("select.segments", json!({"id": a.0, "segments": [[0, 0]]})).unwrap();
        host::open_item(&mut app, "Selection Tools", "Edit Points Only…");
        let id = host::dialog_id(&app);
        host::frame(&mut app);
        assert!(app.ui.status.contains("no anchor points are selected"), "{}", app.ui.status);
        host::set(&app, id, "segmentEnds", json!(true));
        if previewing {
            host::frame(&mut app);
            assert!(app.ui.status.is_empty(), "{}", app.ui.status);
            assert_eq!(points(&app, a), (Some(refs(&[(0, 0), (0, 1)])), false));
        }
        assert!(host::confirm(&app, id));
        host::frame(&mut app);
        assert!(app.ui.status.is_empty(), "{}", app.ui.status);
        assert!(!app.any_dialog_open());
    }
}

#[test]
fn ok_with_nothing_to_keep_says_why_and_leaves_the_selection() {
    let (mut app, a, _) = app();
    app.run("select.segments", json!({"id": a.0, "segments": [[0, 0]]})).unwrap();
    let before = app.session.doc().unwrap().selection.clone();
    host::open_item(&mut app, "Selection Tools", "Edit Points Only…");
    let id = host::dialog_id(&app);
    assert!(host::confirm(&app, id));
    host::frame(&mut app);
    assert!(!app.any_dialog_open());
    assert_eq!(app.session.doc().unwrap().selection, before);
    assert!(app.ui.status.contains("no anchor points are selected"), "{}", app.ui.status);
}
