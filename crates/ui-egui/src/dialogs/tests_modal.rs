//! The Simplify and Smooth sliders' strip and the Simplify dialog it opens, driven through the window's frame.

use egui::Event;
use serde_json::json;
use vectorcraft_engine::Session;

use super::tests::{confirm, frame, set, settle, window};
use super::*;
use crate::VectorcraftApp;

include!("../tests/support/dialogs/tests_modal.rs");

#[test]
fn path_sliders_close_on_a_drawing_switch() {
    for (kind, command) in
        [(simplify_slider::StripKind::Simplify, "object.path.simplify"), (simplify_slider::StripKind::Smooth, "object.path.smooth")]
    {
        let mut app = app_with_dense_path();
        let original = app.session.doc().unwrap().doc.clone();
        app.run("file.new", json!({"width": 400, "height": 300})).unwrap();
        let anchors: Vec<_> = (0..20).map(|i| json!({"x": 30 + i * 15, "y": 120.0 + (i % 2) as f64 * 0.2})).collect();
        let id = app.run("path.create", json!({"anchors": anchors})).unwrap()["id"].as_u64().unwrap();
        app.run("select.anchors", json!({"id": id, "anchors": [[0, 19]]})).unwrap();
        let second = app.session.doc().unwrap().doc.clone();
        app.run("document.activate", json!({"index": 0})).unwrap();
        crate::menus::invoke(&mut app, command, json!({}));
        settle(&mut app);
        assert!(simplify_slider::showing_of(&app, kind));
        assert!(app.session.in_interaction());

        app.run("document.activate", json!({"index": 1})).unwrap();
        assert!(simplify_slider::auto_of(&mut app, kind).is_err(), "Auto must not use the second drawing");
        frame(&mut app, vec![]);
        assert!(!simplify_slider::showing_of(&app, kind));
        assert!(!app.session.in_interaction());
        assert_eq!(app.session.doc().unwrap().doc, second);
        assert_eq!(app.session.documents()[0].doc, original);
    }
}

/// With anchors 10 to 30 of a 41-anchor wave direct-selected, the Simplify slider previews and Enter keeps a refit of only
/// the segments between them, as one undo step: the anchors before and after the run stay exactly as they were. The
/// Simplify dialog (More Options) does the same.
#[test]
fn simplify_slider_and_dialog_simplify_only_the_direct_selected_part_of_a_path() {
    let mut app = window(VectorcraftApp::new(Session::new(), Default::default()));
    app.run("file.new", json!({"width": 400, "height": 300})).unwrap();
    let anchors: Vec<_> = (0..=40).map(|i| json!({"x": 20 + i * 8, "y": 150.0 + 60.0 * (f64::from(i) / 6.0).sin()})).collect();
    let id = app.run("path.create", json!({"anchors": anchors})).unwrap()["id"].as_u64().unwrap();
    let path = |app: &VectorcraftApp| {
        app.session.doc().unwrap().doc.node(vectorcraft_doc::NodeId(id)).and_then(|n| n.path_data()).expect("a path").subpaths[0].anchors.to_vec()
    };
    let original = path(&app);
    let run: Vec<_> = (10..=30).map(|i| json!([0, i])).collect();
    app.run("select.anchors", json!({"id": id, "anchors": run})).unwrap();
    let undo_len = app.session.doc().unwrap().history.undo.len();
    let kept = |app: &VectorcraftApp, how: &str| {
        let now = path(app);
        assert!(now.len() < 41, "{how}: the run loses anchors");
        assert_eq!(now[..10], original[..10], "{how}: the anchors before the run");
        assert_eq!(now[10].p, original[10].p, "{how}: the run's start anchor");
        assert_eq!(now[now.len() - 10..], original[31..], "{how}: the anchors after the run");
        assert_eq!(now[now.len() - 11].p, original[30].p, "{how}: the run's end anchor");
    };
    crate::menus::invoke(&mut app, "object.path.simplify", json!({}));
    app.object_dialogs.strip.as_mut().expect("the slider is open").level = 20.0;
    settle(&mut app);
    assert_eq!(simplify_preview(&app), json!({"level": 20.0}));
    kept(&app, "the slider's preview");
    frame(&mut app, vec![key(egui::Key::Enter)]);
    assert!(!simplify_slider::showing(&app) && !app.session.in_interaction());
    assert_eq!(app.session.doc().unwrap().history.undo.len(), undo_len + 1);
    kept(&app, "the slider");
    app.run("edit.undo", json!({})).unwrap();
    assert_eq!(path(&app), original);
    open_simplify_dialog(&mut app);
    set(&mut app, "tolerance", json!(4));
    settle(&mut app);
    assert!(confirm(&mut app));
    assert_eq!(app.session.doc().unwrap().history.undo.len(), undo_len + 1);
    kept(&app, "the dialog");
}

#[test]
fn path_sliders_close_when_file_revert_restores_the_artwork() {
    for (kind, command) in
        [(simplify_slider::StripKind::Simplify, "object.path.simplify"), (simplify_slider::StripKind::Smooth, "object.path.smooth")]
    {
        let mut app = app_with_dense_path();
        let id = app.session.active().unwrap().selection.objects[0];
        let dir = vectorcraft_testkit::TempDir::new("path-slider-revert");
        app.services.read = Some(Box::new(|path| std::fs::read(path).map_err(|e| e.to_string())));
        app.services.write = Some(Box::new(|path, bytes| std::fs::write(path, bytes).map_err(|e| e.to_string())));
        app.run("file.saveAs", json!({"path": dir.join("Art.vectorcraft")})).unwrap();
        app.run("object.move", json!({"dx": 10, "dy": 0})).unwrap();
        app.run("select.anchors", json!({"id": id.0, "anchors": [[0, 19]]})).unwrap();
        crate::menus::invoke(&mut app, command, json!({}));
        settle(&mut app);
        assert!(simplify_slider::showing_of(&app, kind));
        assert!(app.session.in_interaction());

        app.run("file.revert", json!({"confirmed": true})).unwrap();
        app.run("select.anchors", json!({"id": id.0, "anchors": [[0, 19]]})).unwrap();
        let restored = app.session.active().unwrap().doc.clone();
        frame(&mut app, vec![]);
        assert!(!simplify_slider::showing_of(&app, kind), "{command}");
        assert!(!app.session.in_interaction());
        assert_eq!(app.session.active().unwrap().doc, restored);

        crate::menus::invoke(&mut app, command, json!({}));
        settle(&mut app);
        assert!(simplify_slider::showing_of(&app, kind));
        assert!(app.session.in_interaction());
    }
}

/// The two sliders: the dialog key `ui.inspect` lists, the menu command that opens it and its undo step's name.
const PATH_SLIDERS: [(&str, &str, &str); 2] =
    [("simplifySlider", "object.path.simplify", "Simplify"), ("smoothSlider", "object.path.smooth", "Smooth")];

/// Both sliders show in `ui.inspect` as the dialog their params text names, with field `level`. `ui.dialog.set`
/// moves the slider and previews the level, and `ui.dialog.confirm` keeps the result as one undo step.
#[test]
fn path_sliders_show_in_ui_inspect_and_ui_dialog_confirm_keeps_the_level() {
    for (key, command, label) in PATH_SLIDERS {
        let mut app = app_with_dense_path();
        let undo_len = app.session.doc().unwrap().history.undo.len();
        crate::menus::invoke(&mut app, command, json!({}));
        settle(&mut app);
        let open = inspected_dialog(&mut app, key).unwrap_or_else(|| panic!("{key} in ui.inspect"));
        assert!(open["fields"]["level"].is_number(), "{open}");

        let r = control(&mut app, "ui.dialog.set", json!({"dialog": key, "field": "level", "value": 20}));
        assert_eq!(r["ok"], true, "{r}");
        assert_eq!(r["result"]["fields"]["level"], 20.0, "{r}");
        let preview = app.session.doc().unwrap().interaction.as_ref().and_then(|it| it.preview.clone()).map(|p| p.1);
        assert_eq!(preview, Some(json!({"level": 20.0})), "{key}");
        settle(&mut app);
        assert_eq!(inspected_dialog(&mut app, key).map(|d| d["fields"]["level"].clone()), Some(json!(20.0)), "{key}");

        let r = control(&mut app, "ui.dialog.confirm", json!({"dialog": key}));
        assert_eq!(r["ok"], true, "{r}");
        assert!(inspected_dialog(&mut app, key).is_none(), "{key}");
        assert!(!app.session.in_interaction(), "{key}");
        let history = &app.session.doc().unwrap().history;
        assert_eq!(history.undo.len(), undo_len + 1, "{key}");
        assert_eq!(history.undo.last().map(|step| step.label.as_str()), Some(label), "{key}");
    }
}

/// A repeated level succeeds, but another active edit blocks a set and leaves the slider's level unchanged.
#[test]
fn path_sliders_refuse_a_set_when_another_edit_owns_the_interaction() {
    for (key, command, _) in PATH_SLIDERS {
        let mut app = app_with_dense_path();
        crate::menus::invoke(&mut app, command, json!({}));
        settle(&mut app);
        for _ in 0..2 {
            let r = control(&mut app, "ui.dialog.set", json!({"dialog": key, "field": "level", "value": 30}));
            assert_eq!(r["ok"], true, "{key}: {r}");
        }
        let level = inspected_dialog(&mut app, key).unwrap_or_else(|| panic!("{key} in ui.inspect"))["fields"]["level"].clone();
        app.session.cancel_interaction().unwrap();
        app.begin_interaction("Other").unwrap();

        let r = control(&mut app, "ui.dialog.set", json!({"dialog": key, "field": "level", "value": 20}));
        assert_eq!(r["ok"], false, "{key}: {r}");
        assert_eq!(inspected_dialog(&mut app, key).map(|d| d["fields"]["level"].clone()), Some(level.clone()), "{key}");
        settle(&mut app);
        assert_eq!(inspected_dialog(&mut app, key).map(|d| d["fields"]["level"].clone()), Some(level), "{key}");
    }
}

/// `ui.dialog.set` with `action` sets the level and answers in one request, replying `{dialog, result}` with the
/// slider as the set left it: `confirm` keeps the level as one undo step, and `cancel` puts the paths back.
#[test]
fn path_sliders_answer_a_set_with_an_action_in_one_request() {
    for (key, command, label) in PATH_SLIDERS {
        for action in ["confirm", "cancel"] {
            let mut app = app_with_dense_path();
            let before = app.session.active().unwrap().doc.clone();
            let undo_len = app.session.doc().unwrap().history.undo.len();
            crate::menus::invoke(&mut app, command, json!({}));
            settle(&mut app);
            let r = control(&mut app, "ui.dialog.set", json!({"dialog": key, "fields": [{"field": "level", "value": 30}], "action": action}));
            assert_eq!(r["ok"], true, "{key} {action}: {r}");
            assert_eq!(r["result"]["dialog"]["key"], key, "{r}");
            assert_eq!(r["result"]["dialog"]["fields"]["level"], 30.0, "{r}");
            assert!(r["result"].get("result").is_some(), "{r}");
            assert!(inspected_dialog(&mut app, key).is_none(), "{key} {action}");
            assert!(!app.session.in_interaction(), "{key} {action}");
            let history = &app.session.doc().unwrap().history;
            if action == "confirm" {
                assert_eq!(history.undo.len(), undo_len + 1, "{key}");
                assert_eq!(history.undo.last().map(|step| step.label.as_str()), Some(label), "{key}");
            } else {
                assert_eq!(history.undo.len(), undo_len, "{key}");
                assert_eq!(app.session.active().unwrap().doc, before, "{key}");
            }
        }
    }
}

/// `ui.dialog.cancel` on the top dialog puts the paths back, as Escape does. A level outside 0..100, a value that
/// isn't a number and another field are refused, and the slider keeps its level.
#[test]
fn path_sliders_answer_ui_dialog_cancel_and_refuse_bad_fields() {
    for (key, command, _) in PATH_SLIDERS {
        let mut app = app_with_dense_path();
        let before = app.session.active().unwrap().doc.clone();
        let undo_len = app.session.doc().unwrap().history.undo.len();
        crate::menus::invoke(&mut app, command, json!({}));
        settle(&mut app);
        let level = inspected_dialog(&mut app, key).unwrap_or_else(|| panic!("{key} in ui.inspect"))["fields"]["level"].clone();
        for bad in [json!({"field": "level", "value": 101}), json!({"field": "level", "value": "20"}), json!({"field": "tolerance", "value": 2})] {
            let mut params = bad.clone();
            params["dialog"] = json!(key);
            let r = control(&mut app, "ui.dialog.set", params);
            assert_eq!(r["ok"], false, "{key} {bad}: {r}");
            assert_eq!(inspected_dialog(&mut app, key).map(|d| d["fields"]["level"].clone()), Some(level.clone()), "{key} {bad}");
        }

        let r = control(&mut app, "ui.dialog.cancel", json!({}));
        assert_eq!(r["ok"], true, "{r}");
        assert!(inspected_dialog(&mut app, key).is_none(), "{key}");
        assert!(!app.session.in_interaction(), "{key}");
        assert_eq!(app.session.active().unwrap().doc, before, "{key}");
        assert_eq!(app.session.doc().unwrap().history.undo.len(), undo_len, "{key}");
    }
}
