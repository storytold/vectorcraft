use craft::ui::dialog::{DialogId, HeldOk};
use craft::ui::patterns::form_dialogs::{DialogFields, HostedParamDialog};
use serde_json::{Value, json};
use vectorcraft_engine::Session;

use crate::tests_synthetic::key_frame;
use crate::{VectorcraftApp, menus};

include!("../../tests/support/addons/dialogs/tests.rs");

#[test]
fn clearing_a_dialog_preview_uses_only_the_shown_base_objects() {
    for include_base_object in [false, true] {
        let mut app = two_rects_filled();
        let original = app.session.active().unwrap().doc.clone();
        let selected = app.session.active().unwrap().selection.objects.clone();
        let undo = undo_len(&app);
        let mut preview = crate::dialogs::preview::LivePreview::default();
        let params = json!({});
        assert!(preview.run(&mut app, true, "Flood Fill Artboards", "addon.document.floodFillArtboards", &params).unwrap().is_ok());
        preview.keep_outside_edits(&mut app);
        assert!(!app.session.active().unwrap().selection.objects.is_empty());
        assert!(app.session.active().unwrap().selection.objects.iter().all(|id| original.node(*id).is_none()));
        if include_base_object {
            app.session.active_mut().unwrap().selection.add(selected[0]);
        }

        let result = app.run("edit.clear", json!({}));
        if include_base_object {
            result.unwrap();
        }
        preview.cancel(&mut app);
        let state = app.session.active().unwrap();
        assert!(state.doc.node(selected[1]).is_some(), "Clear must keep hidden selected artwork");
        if include_base_object {
            assert!(state.doc.node(selected[0]).is_none(), "Clear deletes a shown object present in the base document");
            assert_eq!(undo_len(&app), undo + 1);
            app.run("edit.undo", json!({})).unwrap();
            assert_eq!(app.session.active().unwrap().doc, original);
        } else {
            assert_eq!(state.doc, original, "Cancel keeps all artwork when only preview objects were selected");
            assert_eq!(undo_len(&app), undo);
        }
    }
}

#[test]
fn clearing_anchors_of_a_path_the_preview_recut_keeps_the_base_path() {
    let mut app = two_rects_filled();
    let original = app.session.active().unwrap().doc.clone();
    let ids = app.session.active().unwrap().selection.objects.clone();
    app.run("select.anchors", json!({"id": ids[0].0, "anchors": [[0, 1]], "mode": "set"})).unwrap();
    let mut preview = crate::dialogs::preview::LivePreview::default();
    assert!(preview.run(&mut app, true, "Set Corners", "addon.pathtools.cornerSet", &json!({"radius": 2, "kind": "chamfer"})).unwrap().is_ok());
    preview.keep_outside_edits(&mut app);
    assert!(!app.session.active().unwrap().selection.anchors.is_empty(), "anchors on the recut path are on show");
    let _refused = app.run("edit.clear", json!({}));
    preview.cancel(&mut app);
    assert_eq!(app.session.active().unwrap().doc, original, "Clear deletes no anchor of the base path");
}

#[test]
fn a_refused_outside_command_keeps_the_dialog_selection() {
    let mut app = two_rects_filled();
    let selected = app.session.active().unwrap().selection.objects.clone();
    let mut preview = crate::dialogs::preview::LivePreview::default();
    assert!(preview.run(&mut app, true, "Flood Fill Artboards", "addon.document.floodFillArtboards", &json!({})).unwrap().is_ok());
    preview.keep_outside_edits(&mut app);
    let shown = app.session.active().unwrap().selection.clone();
    assert!(app.run("edit.clear", json!({})).is_err(), "only preview objects are selected");
    let state = app.session.active().unwrap();
    assert_eq!(state.interaction.as_ref().unwrap().selection.objects, selected, "the dialog keeps its own selection");
    assert_eq!(state.selection, shown, "the preview's selection is on show again");
    app.run("select.none", json!({})).unwrap();
    assert!(app.session.active().unwrap().interaction.as_ref().unwrap().selection.objects.is_empty(), "Deselect still deselects");
    preview.cancel(&mut app);
}

#[test]
fn an_outside_command_journals_the_selection_it_acts_on() {
    let mut app = two_rects_filled();
    let selected = app.session.active().unwrap().selection.objects.clone();
    let mut preview = crate::dialogs::preview::LivePreview::default();
    assert!(preview.run(&mut app, true, "Flood Fill Artboards", "addon.document.floodFillArtboards", &json!({})).unwrap().is_ok());
    preview.keep_outside_edits(&mut app);
    app.session.active_mut().unwrap().selection.add(selected[0]);
    let start = app.session.journal_for_action(0).len();
    app.run("edit.clear", json!({})).unwrap();
    let action = app.session.journal_for_action(start);
    let clear = action.iter().position(|(id, _)| id == "edit.clear").unwrap();
    assert!(action[..clear].iter().any(|(id, _)| id.starts_with("select.")), "Clear replays on the shown selection: {action:?}");
    preview.cancel(&mut app);
}

#[test]
fn a_failed_dialog_preview_retries_after_an_outside_selection_change() {
    let mut app = two_rects();
    app.run("select.none", json!({})).unwrap();
    let mut preview = crate::dialogs::preview::LivePreview::default();
    let params = json!({"offset": 5});
    assert!(preview.run(&mut app, true, "Contour", "addon.contour.set", &params).unwrap().is_err());
    preview.keep_outside_edits(&mut app);
    assert!(preview.run(&mut app, true, "Contour", "addon.contour.set", &params).is_none());
    let document = app.session.active().unwrap().doc.clone();
    app.run("select.all", json!({})).unwrap();
    assert!(std::sync::Arc::ptr_eq(&app.session.active().unwrap().doc, &document));
    assert!(preview.run(&mut app, true, "Contour", "addon.contour.set", &params).unwrap().is_ok());
    assert!(count(&app) > 2);
    preview.cancel(&mut app);
    assert_eq!(app.session.active().unwrap().doc, document);
}

#[test]
fn an_outside_dialog_selection_keeps_its_paints_after_cancel() {
    let mut app = two_rects();
    let ids = app.session.active().unwrap().selection.objects.clone();
    app.run("select.set", json!({"ids": [ids[0].0]})).unwrap();
    app.run("paint.setFill", json!({"color": "#ff0000"})).unwrap();
    app.run("select.set", json!({"ids": [ids[1].0]})).unwrap();
    app.run("paint.setFill", json!({"color": "#0000ff"})).unwrap();
    let expected = app.session.paint.clone();
    app.run("select.set", json!({"ids": [ids[0].0]})).unwrap();
    assert_ne!(app.session.paint, expected);

    let mut preview = crate::dialogs::preview::LivePreview::default();
    assert!(preview.run(&mut app, true, "Move", "object.move", &json!({"dx": 10, "dy": 0})).unwrap().is_ok());
    preview.keep_outside_edits(&mut app);
    app.run("select.set", json!({"ids": [ids[1].0]})).unwrap();
    assert_eq!(app.session.active().unwrap().selection.objects, vec![ids[1]]);
    assert_eq!(app.session.paint, expected);
    preview.cancel(&mut app);
    assert_eq!(app.session.active().unwrap().selection.objects, vec![ids[1]]);
    assert_eq!(app.session.paint, expected);
}

#[test]
fn an_add_on_cancel_leaves_the_other_drawings_interaction_running() {
    let mut app = two_drawings();
    open_item(&mut app, "Arrange Tools", "Arrange in Grid…");
    let id = dialog_id(&app);
    set(&app, id, "layout", json!("row"));
    set(&app, id, "preview", json!(true));
    frame(&mut app);
    assert_eq!(x0(&app, 1), 30.0);

    activate(&mut app, 1);
    app.session.begin_interaction("Other drawing's edit").unwrap();
    app.session.preview("paint.setFill", &json!({"color": "#00a000"})).unwrap();
    let other = app.session.active().unwrap().doc.clone();
    cancel(&app, id);
    let context = ctx(&app);
    super::pump(&mut app, &context);
    let active = app.session.active().unwrap();
    assert_eq!(active.interaction.as_ref().map(|edit| edit.label.as_str()), Some("Other drawing's edit"));
    assert_eq!(active.doc, other);
}

#[test]
fn unchanged_failed_font_sheet_preview_keeps_its_error() {
    let mut app = new_app();
    super::super::typetools::font_sheet::open(&mut app).unwrap();
    let id = dialog_id(&app);
    set(&app, id, "sizes", json!("12, 12"));
    set(&app, id, "preview", json!(true));
    frame(&mut app);
    let error = app.ui.status.clone();
    assert!(error.contains("sizes"), "{error}");
    frame(&mut app);
    assert_eq!(app.ui.status, error, "an unchanged failed preview still owns its error");
    set(&app, id, "preview", json!(false));
    frame(&mut app);
    assert_eq!(app.ui.status, error, "turning Preview off does not validate the command");
    cancel(&app, id);
    frame(&mut app);
}
