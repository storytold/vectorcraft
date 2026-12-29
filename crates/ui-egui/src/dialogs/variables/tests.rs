use craft::ui::dialog::{DialogId, StackDialog};
use serde_json::json;
use vectorcraft_engine::Session;

use super::*;
use crate::VectorcraftApp;
use craft::ui::patterns::form_dialogs::HostedParamDialog;
use serde_json::Value;
use vectorcraft_doc::VariableKind;

include!("../../tests/support/dialogs/variables/tests.rs");

fn ctx(app: &VectorcraftApp) -> egui::Context {
    app.ui_ctx.clone().unwrap()
}

/// The id of the open dialog.
fn open_id(app: &VectorcraftApp) -> DialogId {
    app.dialogs().unwrap().with(|h| h.open_dialogs().into_iter().find(|d| d.key.as_deref() == Some(KEY)).map(|d| d.id)).unwrap()
}

/// Sets `key` on the open dialog the way `ui.dialog.set` does.
fn set(app: &mut VectorcraftApp, key: &str, value: Value) {
    let (ctx, id) = (ctx(app), open_id(app));
    app.dialogs().unwrap().with(|h| h.set_json_field(&ctx, id, key, value)).unwrap();
}

/// The open dialog's fields.
fn fields(app: &VectorcraftApp) -> Value {
    let id = open_id(app);
    app.dialogs().unwrap().with(|h| h.get_by_id::<HostedParamDialog>(id).and_then(|d| d.json_fields())).unwrap()
}

fn is_open(app: &VectorcraftApp) -> bool {
    app.dialogs().unwrap().with(|h| h.open_dialogs().iter().any(|d| d.key.as_deref() == Some(KEY)))
}

/// Presses OK on the open dialog, runs the host pass that answers it and the frame that closes it.
fn ok(app: &mut VectorcraftApp) {
    let (ctx, id) = (ctx(app), open_id(app));
    app.dialogs().unwrap().with(|h| h.confirm_by_id(&ctx, id));
    crate::dialogs::host::pump(app, &ctx);
    crate::testing::app_frame(app, &ctx, Default::default());
}

#[test]
fn defining_a_variable_from_the_dialog_works() {
    let mut app = app_with_variables();
    assert!(open(&mut app, "variable.define", None));
    assert!(is_open(&app));
    let f = fields(&app);
    assert_eq!(f["name"], "");
    assert_eq!(f["kind"], "text", "text is the default kind");
    set(&mut app, "name", json!("Price"));
    ok(&mut app);
    let vars = app.run("variable.list", json!({})).unwrap();
    assert!(vars["variables"].as_array().unwrap().iter().any(|v| v["name"] == "Price"));
}

#[test]
fn a_new_dataset_carries_the_dialogs_values_and_omits_the_empty_ones() {
    let mut app = app_with_variables();
    open(&mut app, "dataset.new", None);
    set(&mut app, "name", json!("Row 1"));
    set(&mut app, &value_key("Title"), json!("Hello"));
    set(&mut app, &value_key("Badge"), json!(false));
    ok(&mut app);
    let sets = app.run("dataset.list", json!({})).unwrap();
    assert_eq!(sets["datasets"][0]["name"], "Row 1");
    assert_eq!(sets["datasets"][0]["values"]["Title"], json!({"text": "Hello"}));
    assert_eq!(sets["datasets"][0]["values"]["Badge"], json!({"visible": false}));
}

#[test]
fn an_untouched_edit_keeps_an_empty_text_value() {
    let mut app = app_with_variables();
    let id = app.run("text.create", json!({"x": 10, "y": 10, "text": "x"})).unwrap()["id"].as_u64().unwrap();
    app.run("variable.bind", json!({"variable": "Title", "ids": [id]})).unwrap();
    app.run("dataset.new", json!({"name": "Row 1", "values": {"Title": "", "Badge": true}})).unwrap();
    app.run("dataset.new", json!({"name": "Row 2", "values": {"Title": "Bob", "Badge": true}})).unwrap();
    app.run("dataset.select", json!({"name": "Row 1"})).unwrap();
    open(&mut app, "dataset.set", None);
    assert_eq!(fields(&app)[value_key("Title")], "");
    ok(&mut app);
    let sets = app.run("dataset.list", json!({})).unwrap();
    assert_eq!(sets["datasets"][0]["values"]["Title"], json!({"text": ""}), "OK with nothing changed keeps the empty text");
    app.run("dataset.select", json!({"name": "Row 2"})).unwrap();
    app.run("dataset.select", json!({"name": "Row 1"})).unwrap();
    assert_eq!(app.run("text.getRange", json!({"id": id})).unwrap()["text"], "", "the row still empties the text");
    // A field the user empties on a row that had a value still leaves the variable unset.
    app.run("dataset.select", json!({"name": "Row 2"})).unwrap();
    open(&mut app, "dataset.set", None);
    set(&mut app, &value_key("Title"), json!(""));
    ok(&mut app);
    let sets = app.run("dataset.list", json!({})).unwrap();
    assert_eq!(sets["datasets"][1]["values"]["Title"], json!(null));
    // Typing into the empty text value's field and emptying it again unsets it too.
    app.run("dataset.set", json!({"name": "Row 1", "values": {"Title": "", "Badge": true}})).unwrap();
    app.run("dataset.select", json!({"name": "Row 1"})).unwrap();
    open(&mut app, "dataset.set", None);
    for s in ["a", ""] {
        set(&mut app, &value_key("Title"), json!(s));
    }
    ok(&mut app);
    let sets = app.run("dataset.list", json!({})).unwrap();
    assert_eq!(sets["datasets"][0]["values"]["Title"], json!(null));
}

#[test]
fn a_data_set_draft_does_not_overwrite_values_restored_by_revert() {
    let mut app = app_with_variables();
    let dir = vectorcraft_testkit::TempDir::new("variable-draft-revert");
    app.services.read = Some(Box::new(|path| std::fs::read(path).map_err(|e| e.to_string())));
    app.services.write = Some(Box::new(|path, bytes| std::fs::write(path, bytes).map_err(|e| e.to_string())));
    app.run("dataset.new", json!({"name": "Row", "values": {"Title": "Saved", "Badge": false}})).unwrap();
    app.run("dataset.select", json!({"name": "Row"})).unwrap();
    app.run("file.saveAs", json!({"path": dir.join("data-set.vectorcraft")})).unwrap();
    let uid = app.session.active().unwrap().uid;
    let reverts = app.session.active().unwrap().reverts;
    app.run("dataset.set", json!({"name": "Row", "values": {"Title": "In memory", "Badge": true}})).unwrap();
    assert!(open(&mut app, "dataset.set", None));
    set(&mut app, &value_key("Title"), json!("Stale draft"));

    app.run("file.revert", json!({"confirmed": true})).unwrap();
    let state = app.session.active().unwrap();
    assert_eq!(state.uid, uid);
    assert_ne!(state.reverts, reverts);
    let undo = state.history.undo.len();
    let saved = app.run("dataset.list", json!({})).unwrap();
    assert_eq!(saved["datasets"][0]["values"]["Title"], json!({"text": "Saved"}));
    ok(&mut app);
    assert_eq!(app.run("dataset.list", json!({})).unwrap(), saved, "the old draft leaves the restored row intact");
    assert_eq!(app.session.active().unwrap().history.undo.len(), undo);
    assert!(is_open(&app));

    let (ctx, id) = (ctx(&app), open_id(&app));
    assert!(app.dialogs().unwrap().with(|host| host.cancel_by_id(&ctx, id)));
    crate::dialogs::host::pump(&mut app, &ctx);
    assert!(open(&mut app, "dataset.set", None));
    set(&mut app, &value_key("Title"), json!("Fresh draft"));
    ok(&mut app);
    let edited = app.run("dataset.list", json!({})).unwrap();
    assert_eq!(edited["datasets"][0]["values"]["Title"], json!({"text": "Fresh draft"}));
    assert_eq!(edited["datasets"][0]["values"]["Badge"], json!({"visible": false}));
}

#[test]
fn editing_a_dataset_opens_with_the_rows_own_values() {
    let mut app = app_with_variables();
    app.run("dataset.new", json!({"name": "Row 1", "values": {"Title": "Hello", "Badge": false}})).unwrap();
    app.run("dataset.set", json!({"name": "Row 1", "values": {"Badge": true}})).unwrap();
    open(&mut app, "dataset.set", None);
    let f = fields(&app);
    assert_eq!(f["name"], "Row 1");
    assert_eq!(f[value_key("Title")], "", "the row carries no value for it");
    assert_eq!(f[value_key("Badge")], true, "the row's own value");
    set(&mut app, &value_key("Title"), json!("Changed"));
    ok(&mut app);
    let sets = app.run("dataset.list", json!({})).unwrap();
    assert_eq!(sets["datasets"][0]["values"]["Title"], json!({"text": "Changed"}));
    assert_eq!(sets["datasets"][0]["values"]["Badge"], json!({"visible": true}));
}

#[test]
fn a_data_set_edit_stays_with_the_drawing_that_opened_it() {
    let mut app = app_with_variables();
    app.run("dataset.new", json!({"name": "Row 1", "values": {"Title": "Source"}})).unwrap();
    app.run("file.new", json!({"width": 240, "height": 220})).unwrap();
    app.run("variable.define", json!({"name": "Title", "kind": "text"})).unwrap();
    app.run("dataset.new", json!({"name": "Row 1", "values": {"Title": "Other"}})).unwrap();
    let activate = |app: &mut VectorcraftApp, index| app.run("document.activate", json!({"index": index})).unwrap();
    let other = app.run("dataset.list", json!({})).unwrap();
    let undo = app.session.active().unwrap().history.undo.len();

    activate(&mut app, 0);
    assert!(open(&mut app, "dataset.set", None));
    set(&mut app, "name", json!("Revised"));
    set(&mut app, &value_key("Title"), json!("New value"));
    activate(&mut app, 1);
    ok(&mut app);

    assert_eq!(app.run("dataset.list", json!({})).unwrap(), other);
    assert_eq!(app.session.active().unwrap().history.undo.len(), undo);
    assert!(is_open(&app));
    assert_eq!(fields(&app)[value_key("Title")], "New value");

    activate(&mut app, 0);
    ok(&mut app);
    assert!(!is_open(&app));
    let source = app.run("dataset.list", json!({})).unwrap();
    assert_eq!(source["datasets"][0]["name"], "Revised");
    assert_eq!(source["datasets"][0]["values"]["Title"], json!({"text": "New value"}));
}

#[test]
fn edit_data_sets_name_field_renames_the_row_it_edits() {
    let mut app = app_with_variables();
    app.run("dataset.new", json!({"name": "Row 1", "values": {"Title": "Hello"}})).unwrap();
    app.run("dataset.new", json!({"name": "Row 2", "values": {"Title": "Other"}})).unwrap();
    app.run("dataset.select", json!({"name": "Row 1"})).unwrap();
    let undo = app.session.active().unwrap().history.undo.len();
    open(&mut app, "dataset.set", None);
    set(&mut app, "name", json!("Spring"));
    set(&mut app, &value_key("Title"), json!("Changed"));
    ok(&mut app);
    assert!(!is_open(&app));
    let sets = app.run("dataset.list", json!({})).unwrap();
    assert_eq!((sets["datasets"][0]["name"].clone(), sets["active"].clone()), (json!("Spring"), json!("Spring")));
    assert_eq!(sets["datasets"][0]["values"]["Title"], json!({"text": "Changed"}));
    assert_eq!(sets["datasets"][1]["values"]["Title"], json!({"text": "Other"}), "the other row is untouched");
    assert_eq!(app.session.active().unwrap().history.undo.len(), undo + 1, "one undo step");

    // Another row's name, or no name, is refused: neither row changes and the dialog keeps
    // what was typed.
    for taken in ["Row 2", " "] {
        open(&mut app, "dataset.set", None);
        set(&mut app, "name", json!(taken));
        set(&mut app, &value_key("Title"), json!("Meant for Spring"));
        ok(&mut app);
        assert!(is_open(&app), "{taken:?}");
        assert_eq!(fields(&app)[value_key("Title")], "Meant for Spring");
        let sets = app.run("dataset.list", json!({})).unwrap();
        assert_eq!(sets["datasets"][0]["values"]["Title"], json!({"text": "Changed"}));
        assert_eq!(sets["datasets"][1]["values"]["Title"], json!({"text": "Other"}));
    }
}

#[test]
fn new_data_set_keeps_its_values_when_the_name_is_taken() {
    let mut app = app_with_variables();
    app.run("dataset.new", json!({"name": "Row 1", "values": {"Title": "Hello"}})).unwrap();
    open(&mut app, "dataset.new", None);
    set(&mut app, "name", json!("Row 1"));
    set(&mut app, &value_key("Title"), json!("Typed"));
    ok(&mut app);
    assert!(is_open(&app));
    assert_eq!(fields(&app)[value_key("Title")], "Typed");
    assert_eq!(app.run("dataset.list", json!({})).unwrap()["datasets"].as_array().map(Vec::len), Some(1));
}

#[test]
fn rename_dialogs_start_on_the_preselected_row() {
    let mut app = app_with_variables();
    app.run("dataset.new", json!({"name": "Row 1", "values": {"Title": "Hello"}})).unwrap();
    open(&mut app, "variable.rename", Some("Badge"));
    assert_eq!(fields(&app)["variable"], "Badge");
    // A preselect the document no longer has falls back to the first row.
    open(&mut app, "variable.rename", Some("Gone"));
    assert_eq!(fields(&app)["variable"], "Title");
    open(&mut app, "dataset.rename", Some("Row 1"));
    assert_eq!(fields(&app)["name"], "Row 1");
}

#[test]
fn variable_options_shows_the_name_and_kind_and_changes_either() {
    let mut app = app_with_variables();
    open(&mut app, "variable.rename", Some("Badge"));
    let f = fields(&app);
    assert_eq!((f["newName"].clone(), f["kind"].clone()), (json!("Badge"), json!("visibility")));
    set(&mut app, "kind", json!("text"));
    ok(&mut app);
    assert_eq!(kind_of(&app, "Badge"), Some(VariableKind::Text));

    // OK with nothing changed adds no undo step, and an emptied Name is refused.
    let undo = app.session.active().unwrap().history.undo.len();
    open(&mut app, "variable.rename", Some("Title"));
    ok(&mut app);
    assert_eq!(app.session.active().unwrap().history.undo.len(), undo);
    open(&mut app, "variable.rename", Some("Title"));
    set(&mut app, "newName", json!(""));
    ok(&mut app);
    assert!(kind_of(&app, "Title").is_some(), "Title keeps its name");

    // Picking another variable keeps that variable's own name and kind until Name or Kind is set.
    open(&mut app, "variable.rename", Some("Title"));
    set(&mut app, "variable", json!("Badge"));
    ok(&mut app);
    assert_eq!((kind_of(&app, "Title"), kind_of(&app, "Badge")), (Some(VariableKind::Text), Some(VariableKind::Text)));
    open(&mut app, "variable.rename", Some("Title"));
    set(&mut app, "variable", json!("Badge"));
    set(&mut app, "newName", json!("Flag"));
    set(&mut app, "kind", json!("visibility"));
    ok(&mut app);
    assert_eq!((kind_of(&app, "Flag"), kind_of(&app, "Title")), (Some(VariableKind::Visibility), Some(VariableKind::Text)));
}

#[test]
fn variable_options_fills_the_field_left_unset_after_the_variable_changes() {
    // Kind alone: Name is the newly picked variable's name.
    let mut app = app_with_variables();
    open(&mut app, "variable.rename", Some("Title"));
    set(&mut app, "variable", json!("Badge"));
    set(&mut app, "kind", json!("text"));
    ok(&mut app);
    assert_eq!((kind_of(&app, "Badge"), kind_of(&app, "Title")), (Some(VariableKind::Text), Some(VariableKind::Text)));

    // Name alone: Kind is the newly picked variable's kind, and OK renames Badge keeping it.
    let mut app = app_with_variables();
    open(&mut app, "variable.rename", Some("Title"));
    set(&mut app, "variable", json!("Badge"));
    set(&mut app, "newName", json!("Flag"));
    ok(&mut app);
    assert_eq!((kind_of(&app, "Flag"), kind_of(&app, "Badge")), (Some(VariableKind::Visibility), None));
}
