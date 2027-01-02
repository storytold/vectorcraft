use craft::ui::dialog::DialogId;
use egui_kittest::kittest::Queryable;
use serde_json::{Value, json};

use super::*;
use crate::VectorcraftApp;
use crate::testing::panel_harness::Panel;

type Harness = egui_kittest::Harness<'static, VectorcraftApp>;

/// An app with a 300 by 200 pt document.
fn document() -> VectorcraftApp {
    let mut app = VectorcraftApp::new(vectorcraft_engine::Session::new(), Default::default());
    app.run("file.new", json!({"width": 300, "height": 200})).unwrap();
    app
}

/// Guide Grid open on [`document`], as the menu item opens it.
fn start() -> Harness {
    let mut h = window(document());
    h.state_mut().run("ui.menuDialog", json!({"command": CMD})).unwrap();
    h.run_steps(3);
    h
}

/// A window that shows the dialogs of `app` and runs this module's pump each frame.
fn window(app: VectorcraftApp) -> Harness {
    let mut ready = false;
    let mut h = egui_kittest::Harness::builder().with_size(egui::vec2(900.0, 900.0)).build_ui_state(
        move |ui, app: &mut VectorcraftApp| {
            if !std::mem::replace(&mut ready, true) {
                crate::testing::install(ui.ctx());
                app.adopt_context(ui.ctx());
                return;
            }
            if let Some(dialogs) = app.dialogs() {
                dialogs.with(|host| host.run(ui));
            }
            pump(app, ui.ctx());
            crate::dialogs::host::pump(app, ui.ctx());
        },
        app,
    );
    h.run_steps(2);
    h
}

fn id(h: &Harness) -> DialogId {
    h.state().object_dialogs.guide_grid.as_ref().expect("Guide Grid is open").id
}

fn set(h: &mut Harness, key: &str, value: Value) {
    let (ctx, id) = (h.ctx.clone(), id(h));
    h.state().dialogs().unwrap().with(|host| host.set_json_field(&ctx, id, key, value)).unwrap();
    h.run_steps(2);
}

fn confirm(h: &mut Harness) {
    let (ctx, id) = (h.ctx.clone(), id(h));
    h.state().dialogs().unwrap().with(|host| host.confirm_by_id(&ctx, id));
    h.run_steps(3);
}

fn cancel(h: &mut Harness) {
    let id = id(h);
    crate::testing::picks::cancel_dialog(h.state_mut(), id);
    h.run_steps(2);
}

/// How many vertical and horizontal guides the document has.
fn guides(h: &Harness) -> (usize, usize) {
    let all = h.state().session.doc().unwrap().doc.ruler_guides();
    let vertical = all.iter().filter(|g| g.vertical).count();
    (vertical, all.len() - vertical)
}

fn undo_len(h: &Harness) -> usize {
    h.state().session.doc().unwrap().history.undo.len()
}

#[test]
fn the_values_preview_and_ok_makes_one_undo_step() {
    let mut h = start();
    let steps = undo_len(&h);
    assert_eq!(guides(&h), (6, 2), "three columns with gutters, previewed");
    set(&mut h, "rowsBy", json!("count"));
    set(&mut h, "rows", json!(2));
    assert_eq!(guides(&h), (6, 3), "two rows without a gutter share a guide");
    confirm(&mut h);
    assert!(h.state().object_dialogs.guide_grid.is_none());
    assert_eq!((guides(&h), undo_len(&h)), ((6, 3), steps + 1));
    h.state_mut().run("edit.undo", json!({})).unwrap();
    assert_eq!(guides(&h), (0, 0));
}

#[test]
fn cancel_keeps_a_guide_added_outside_the_preview() {
    let mut h = start();
    let steps = undo_len(&h);
    h.state_mut().run("guide.add", json!({"vertical": true, "pos": 33})).unwrap();
    cancel(&mut h);
    let all = h.state().session.doc().unwrap().doc.ruler_guides();
    assert_eq!(all.len(), 1);
    assert_eq!(all[0].pos, 33.0);
    assert_eq!(undo_len(&h), steps + 1);
}

#[test]
fn preview_can_restart_after_an_outside_edit() {
    let mut h = start();
    let steps = undo_len(&h);
    set(&mut h, "preview", json!(false));
    assert_eq!((guides(&h), undo_len(&h)), ((0, 0), steps));
    h.state_mut().run("guide.add", json!({"vertical": true, "pos": 33})).unwrap();
    assert_eq!(guides(&h), (1, 0));
    set(&mut h, "preview", json!(true));
    assert_eq!((guides(&h), undo_len(&h)), ((7, 2), steps + 1));
    cancel(&mut h);
    let all = h.state().session.doc().unwrap().doc.ruler_guides();
    assert_eq!(all.len(), 1);
    assert_eq!(all[0].pos, 33.0);
    assert_eq!(undo_len(&h), steps + 1);
}

#[test]
fn ok_refuses_a_different_active_document() {
    let mut h = start();
    set(&mut h, "preview", json!(false));
    let opening_steps = undo_len(&h);
    h.state_mut().run("file.new", json!({"width": 100, "height": 100})).unwrap();
    let steps = undo_len(&h);
    confirm(&mut h);
    assert!(h.state().object_dialogs.guide_grid.is_some());
    assert!(h.state().ui.status.contains("Return to the document"));
    assert_eq!((guides(&h), undo_len(&h)), ((0, 0), steps));
    let opening = &h.state().session.documents()[0];
    assert!(opening.doc.ruler_guides().is_empty());
    assert_eq!(opening.history.undo.len(), opening_steps);
}

#[test]
fn ok_refuses_the_opening_document_after_revert() {
    let dir = vectorcraft_testkit::TempDir::new("guide-grid-revert");
    let mut app = document();
    app.services.read = Some(Box::new(|path| std::fs::read(path).map_err(|e| e.to_string())));
    app.services.write = Some(Box::new(|path, bytes| std::fs::write(path, bytes).map_err(|e| e.to_string())));
    app.run("file.saveAs", json!({"path": dir.join("Art.vectorcraft")})).unwrap();
    app.run("shape.rectangle", json!({"x": 20, "y": 20, "width": 30, "height": 30})).unwrap();
    let mut h = window(app);
    h.state_mut().run("ui.menuDialog", json!({"command": CMD})).unwrap();
    h.run_steps(3);
    assert_eq!(guides(&h), (6, 2));
    h.state_mut().run("file.revert", json!({"confirmed": true})).unwrap();
    let steps = undo_len(&h);
    confirm(&mut h);
    assert!(h.state().object_dialogs.guide_grid.is_some());
    assert!(h.state().ui.status.contains(REVERTED));
    assert_eq!((guides(&h), undo_len(&h)), ((0, 0), steps));
}

#[test]
fn lock_guides_refreshes_the_replacement_preview() {
    let mut app = document();
    app.run("guide.add", json!({"vertical": true, "pos": 33, "artboard": 0})).unwrap();
    let mut h = window(app);
    h.state_mut().run("ui.menuDialog", json!({"command": CMD})).unwrap();
    h.run_steps(3);
    set(&mut h, "replace", json!(true));
    assert_eq!(guides(&h), (6, 2));
    h.state_mut().run("view.guides.lock", json!({"locked": true})).unwrap();
    h.run_steps(2);
    assert_eq!(guides(&h), (1, 0), "locking restores the guide the preview replaced");
    h.state_mut().run("view.guides.lock", json!({"locked": false})).unwrap();
    h.run_steps(2);
    assert_eq!(guides(&h), (6, 2), "unlocking previews the replacement again");
}

#[test]
fn values_that_do_not_fit_keep_the_dialog_open() {
    let mut h = start();
    set(&mut h, "columnGutter", json!(200.0));
    confirm(&mut h);
    assert!(h.state().object_dialogs.guide_grid.is_some());
    set(&mut h, "columnGutter", json!(0.0));
    confirm(&mut h);
    assert!(h.state().object_dialogs.guide_grid.is_none());
    assert_eq!(guides(&h), (4, 2));
}

#[test]
fn a_preset_sets_the_fields_and_shows_the_rows_it_uses() {
    let mut h = start();
    let shown = |h: &Harness| ["Column Gutter", "Units per Gutter"].map(|label| h.query_all_by_label(label).next().is_some());
    assert_eq!(shown(&h), [true, false]);
    set(&mut h, "preset", json!("Gerstner Grid 4×4"));
    assert_eq!(guides(&h), (8, 8));
    assert_eq!(shown(&h), [false, true]);
    // A width of the columns' own takes the place of the units.
    set(&mut h, "columnsBy", json!("size"));
    assert_eq!(shown(&h), [true, false]);
}

#[test]
fn preset_events_create_refuse_a_duplicate_rename_and_delete() {
    let mut app = document();
    app.session.prefs.guide_grid_presets = serde_json::from_value(json!([{"name": "Magazine", "columns": {"size": 0.0005}}])).unwrap();
    let mut panel = Panel::new(app, |app, ui| {
        if let Some(dialogs) = app.dialogs() {
            dialogs.with(|host| host.run(ui));
        }
        pump(app, ui.ctx());
        crate::dialogs::host::pump(app, ui.ctx());
    });
    panel.room(egui::vec2(900.0, 900.0));
    panel.app().run("ui.menuDialog", json!({"command": CMD})).unwrap();
    panel.frame();
    let type_name = |panel: &mut Panel, name| {
        panel.click("New…");
        panel.type_text(name);
    };
    type_name(&mut panel, "Magazine");
    panel.key(egui::Key::Enter, egui::Modifiers::NONE);
    assert!(panel.app().session.has_guide_grid_preset("Magazine"));
    assert_eq!(panel.app().session.prefs.guide_grid_presets.len(), 1);

    type_name(&mut panel, "Book");
    // Save the name after the prompt has checked it, before it sends Create.
    panel.app().run("guide.gridPresets.save", json!({"name": "Book", "columns": 2})).unwrap();
    panel.key(egui::Key::Enter, egui::Modifiers::NONE);
    assert!(panel.app().ui.status.contains("A preset with that name exists."));
    let saved = panel.app().session.guide_grid_presets();
    assert_eq!(saved.iter().find(|p| p.name == "Book").unwrap().grid.columns.count, Some(2));

    panel.rename_preset_row("Preset", "Magazine", "Journal");
    assert!(panel.app().session.has_guide_grid_preset("Journal"));
    assert!(!panel.app().session.has_guide_grid_preset("Magazine"));
    panel.delete_preset_row("Preset", "Journal");
    assert!(!panel.app().session.has_guide_grid_preset("Journal"));
}

#[test]
fn the_preview_and_ok_use_the_artboard_the_dialog_opened_on() {
    let mut app = document();
    app.run("artboard.new", json!({"x": 1000, "y": 0, "width": 100, "height": 100})).unwrap();
    let mut h = window(app);
    h.state_mut().run("ui.menuDialog", json!({"command": CMD})).unwrap();
    let state = h.state_mut().session.active_mut().unwrap();
    let opened_on = state.active_artboard;
    let other = state.doc.artboards.iter().map(|a| Some(a.id)).find(|id| *id != opened_on).unwrap();
    state.active_artboard = other;
    h.run_steps(3);
    let boards = |h: &Harness| h.state().session.doc().unwrap().doc.ruler_guides().iter().map(|g| g.artboard).collect::<Vec<_>>();
    assert_eq!(boards(&h), [opened_on; 8]);
    confirm(&mut h);
    assert_eq!(boards(&h), [opened_on; 8]);
}

#[test]
fn a_deleted_opening_artboard_is_not_replaced_by_another() {
    let mut app = document();
    app.run("artboard.new", json!({"x": 1000, "y": 0, "width": 100, "height": 100})).unwrap();
    let mut h = window(app);
    h.state_mut().run("ui.menuDialog", json!({"command": CMD})).unwrap();
    let state = h.state_mut().session.active_mut().unwrap();
    let opened_on = state.active_artboard;
    std::sync::Arc::make_mut(&mut state.doc).artboards.retain(|a| Some(a.id) != opened_on);
    h.run_steps(3);
    assert_eq!(guides(&h), (0, 0), "no preview");
    confirm(&mut h);
    assert_eq!(guides(&h), (0, 0));
    assert!(h.state().object_dialogs.guide_grid.is_some());
}

#[test]
fn hidden_guides_show_for_the_dialog_and_trim_view_refuses_it() {
    let open = |app: &mut VectorcraftApp| app.run("ui.menuDialog", json!({"command": CMD}));
    let mut h = window(document());
    h.state_mut().ui.view.guides = false;
    h.state_mut().ui.view.trim_view = true;
    h.state_mut().run("shape.rectangle", json!({"x": 20, "y": 20, "width": 30, "height": 30})).unwrap();
    let states = |h: &Harness| {
        let dialog = crate::menus::shown_state(h.state(), "ui.menuDialog", &json!({"command": CMD}));
        (crate::menus::shown_state(h.state(), CMD, &json!({})), dialog)
    };
    assert_eq!(states(&h), (Some((false, None)), Some((false, None))));
    assert_eq!(open(h.state_mut()).unwrap_err(), crate::menus::TRIM_VIEW_HIDES);
    assert!(h.state().object_dialogs.guide_grid.is_none() && !h.state().ui.view.guides);
    assert_eq!(h.state_mut().run(CMD, json!({"columns": 2})).unwrap()["added"], 5);
    h.state_mut().ui.view.trim_view = false;
    h.state_mut().run("select.none", json!({})).unwrap();
    assert_eq!(states(&h), (Some((true, None)), Some((true, None))));
    open(h.state_mut()).unwrap();
    assert!(h.state().ui.view.guides_shown());
    assert!(!crate::settings::from_app(h.state()).ui.view.guides, "the settings keep the guides hidden");
}

#[test]
fn closing_restores_hidden_guides_unless_applied_or_changed() {
    let open = |h: &mut Harness| {
        h.state_mut().run("ui.menuDialog", json!({"command": CMD})).unwrap();
        h.run_steps(3);
        assert!(h.state().ui.view.guides);
    };
    let mut h = window(document());
    h.state_mut().ui.view.guides = false;
    open(&mut h);
    open(&mut h);
    cancel(&mut h);
    assert!(!h.state().ui.view.guides, "cancel after reopening restores hidden guides");

    open(&mut h);
    for _ in 0..2 {
        h.state_mut().run("view.guides", json!({})).unwrap();
    }
    cancel(&mut h);
    assert!(h.state().ui.view.guides, "cancel keeps an explicit choice to show guides");

    h.state_mut().ui.view.guides = false;
    open(&mut h);
    confirm(&mut h);
    assert!(h.state().ui.view.guides, "OK keeps guides shown");

    h.state_mut().ui.view.guides = false;
    open(&mut h);
    assert!(h.state_mut().session.close_document(0));
    h.run_steps(3);
    assert!(h.state().object_dialogs.guide_grid.is_none() && !h.state().ui.view.guides);
}

#[test]
fn opening_without_a_document_is_an_error() {
    let mut h = window(VectorcraftApp::new(vectorcraft_engine::Session::new(), Default::default()));
    assert_eq!(crate::menus::shown_state(h.state(), CMD, &json!({})), Some((false, None)));
    assert!(open(h.state_mut()).is_err());
    assert!(h.state().object_dialogs.guide_grid.is_none());
}

#[test]
fn a_grid_on_the_selection_crosses_the_canvas() {
    let mut h = start();
    set(&mut h, "area", json!("selection"));
    let app = h.state();
    let scope = app.dialogs().unwrap().with(|host| {
        let dialog = host.get_by_id::<craft::ui::patterns::form_dialogs::HostedParamDialog>(id(&h)).unwrap();
        dialog.fields().text("scope").map(String::from)
    });
    assert_eq!(scope.as_deref(), Some("canvas"));
}
