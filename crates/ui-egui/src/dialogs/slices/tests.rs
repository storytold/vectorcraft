use craft::draw::ui::slice::{DivideSlicesDialog, SliceOptionsDialog};
use serde_json::{Value, json};

use crate::VectorcraftApp;
use craft::ui::dialog::{DialogHost, DialogId, HeldOk};
use vectorcraft_doc::NodeId;
use vectorcraft_engine::Session;

fn app() -> VectorcraftApp {
    let mut app = crate::testing::windowed(VectorcraftApp::new(Session::new(), Default::default()));
    app.run("file.new", json!({"width": 200, "height": 200})).unwrap();
    app.session.paint.stroke = vectorcraft_color::Paint::None;
    let id = app.run("shape.rectangle", json!({"x": 0, "y": 0, "width": 60, "height": 40})).unwrap()["id"].as_u64().unwrap();
    app.run("object.slice.make", json!({"ids": [id]})).unwrap();
    app
}

fn host<R>(app: &VectorcraftApp, f: impl FnOnce(&mut DialogHost) -> R) -> R {
    app.dialogs().expect("a window").with(f)
}

/// The one open dialog: its id and its fields.
fn the_dialog(app: &VectorcraftApp) -> (DialogId, Value) {
    let d = host(app, |h| h.open_dialogs().into_iter().next()).expect("a dialog is open");
    (d.id, d.fields.unwrap_or(Value::Null))
}

fn set(app: &VectorcraftApp, field: &str, value: Value) {
    let (ctx, (id, _)) = (app.ui_ctx.clone().unwrap(), the_dialog(app));
    host(app, |h| h.set_json_field(&ctx, id, field, value)).unwrap();
}

/// OK on the open dialog, then the frame's pump runs its held answer, and an accepted answer closes the
/// dialog; whether OK was enabled.
fn ok(app: &mut VectorcraftApp) -> bool {
    let (ctx, (id, _)) = (app.ui_ctx.clone().unwrap(), the_dialog(app));
    let closed = host(app, |h| h.confirm_by_id(&ctx, id));
    if !closed && host(app, |h| h.held_state(id)) != Some(HeldOk::Waiting) {
        return false;
    }
    crate::dialogs::host::pump(app, &ctx);
    if host(app, |h| h.held_state(id)) == Some(HeldOk::Accepted) {
        host(app, |h| h.confirm_by_id(&ctx, id));
        crate::dialogs::host::pump(app, &ctx);
    }
    true
}

fn add_slice(app: &mut VectorcraftApp, x: f64) -> NodeId {
    let id = app.run("shape.rectangle", json!({"x": x, "y": 0, "width": 60, "height": 40})).unwrap()["id"].as_u64().unwrap();
    app.run("object.slice.make", json!({"ids": [id]})).unwrap();
    NodeId(id)
}

fn select_slice(app: &mut VectorcraftApp, id: NodeId) {
    app.run("object.slice.select", json!({"slices": [id.0]})).unwrap();
}

/// The reason the open dialog shows for its refused OK, if it has one.
fn refusal(app: &VectorcraftApp) -> Option<String> {
    let (id, _) = the_dialog(app);
    match host(app, |h| h.held_state(id)) {
        Some(HeldOk::Refused(reason)) => Some(reason.as_str().to_string()),
        _ => None,
    }
}

/// Whether either slice dialog is open.
fn slice_dialog_open(app: &VectorcraftApp) -> bool {
    host(app, |h| h.is_open::<SliceOptionsDialog>() || h.is_open::<DivideSlicesDialog>())
}

/// The field each dialog's test types into, and the value typed.
fn draft(divide: bool) -> (&'static str, Value) {
    if divide { ("columns", json!(3)) } else { ("name", json!("Original")) }
}

fn check_changed_selection(dialog: &str, divide: bool) {
    let mut app = app();
    let source = app.session.active().unwrap().doc.slice_ids()[0];
    let destination = add_slice(&mut app, 80.0);
    select_slice(&mut app, source);
    app.run(dialog, json!({})).unwrap();
    let (field, typed) = draft(divide);
    set(&app, field, typed.clone());
    select_slice(&mut app, destination);
    let st = app.session.active().unwrap();
    let undo = st.history.undo.len();
    let document = st.doc.clone();

    assert!(ok(&mut app));
    let st = app.session.active().unwrap();
    assert_eq!(*st.doc, *document, "the changed selection is untouched");
    assert_eq!(st.history.undo.len(), undo);
    assert!(slice_dialog_open(&app), "the refused dialog stays open");
    assert_eq!(refusal(&app).as_deref(), Some("The slice selection changed while the dialog was open."));
    assert_eq!(the_dialog(&app).1[field], typed, "the refused dialog keeps what was typed");

    // With the opening slice selected again, the same draft applies.
    select_slice(&mut app, source);
    assert!(ok(&mut app));
    assert!(!slice_dialog_open(&app), "the accepted dialog closes");
    let st = app.session.active().unwrap();
    assert_eq!(st.history.undo.len(), undo + 1, "the accepted OK is one undo step");
    if divide {
        assert_eq!(st.doc.slices.len(), document.slices.len() + 6, "the opening slice is divided into six cells");
    } else {
        assert_eq!(st.doc.slice_options(source).unwrap().name, "Original");
        assert_eq!(st.doc.slice_options(destination).unwrap().name, "", "the other slice keeps its options");
    }
}

#[test]
fn stale_slice_dialog_options_leaves_the_new_selection_untouched() {
    check_changed_selection("object.slice.options", false);
}

#[test]
fn stale_slice_dialog_divide_leaves_the_new_selection_untouched() {
    check_changed_selection("object.slice.divide", true);
}

/// Opens `dialog` on the saved document's slice, edits the document, reverts it and reselects the same slice id;
/// OK then leaves the restored document as it is and the dialog open with the reason. Returns the app and the slice.
fn check_refused_after_file_revert(dialog: &str, divide: bool, tag: &str) -> (VectorcraftApp, NodeId) {
    let mut app = app();
    let slice = app.session.active().unwrap().doc.slice_ids()[0];
    let dir = vectorcraft_testkit::TempDir::new(tag);
    app.services.read = Some(Box::new(|path| std::fs::read(path).map_err(|e| e.to_string())));
    app.services.write = Some(Box::new(|path, bytes| std::fs::write(path, bytes).map_err(|e| e.to_string())));
    app.run("file.saveAs", json!({"path": dir.join("Art.vectorcraft")})).unwrap();
    select_slice(&mut app, slice);
    app.run(dialog, json!({})).unwrap();
    if !divide {
        set(&app, "name", json!("Draft"));
    }
    app.run("shape.rectangle", json!({"x": 100, "y": 100, "width": 20, "height": 20})).unwrap();

    app.run("file.revert", json!({"confirmed": true})).unwrap();
    select_slice(&mut app, slice);
    let st = app.session.active().unwrap();
    assert!(st.doc.slice_options(slice).is_some(), "the same id names a slice of the restored document");
    let (restored, undo) = (st.doc.clone(), st.history.undo.len());

    assert!(ok(&mut app));
    let st = app.session.active().unwrap();
    assert_eq!(*st.doc, *restored, "OK leaves the restored document's slices unchanged");
    assert_eq!(st.history.undo.len(), undo);
    assert!(slice_dialog_open(&app), "the refused dialog stays open");
    assert_eq!(refusal(&app).as_deref(), Some("The document was reverted. Reopen this dialog to continue."));
    (app, slice)
}

#[test]
fn slice_options_refuses_its_draft_after_file_revert() {
    let (mut app, slice) = check_refused_after_file_revert("object.slice.options", false, "slice-options-revert");
    // Reopened on the restored document, the dialog applies again.
    app.run("object.slice.options", json!({})).unwrap();
    set(&app, "name", json!("Reopened"));
    assert!(ok(&mut app));
    assert_eq!(app.session.active().unwrap().doc.slice_options(slice).unwrap().name, "Reopened");
}

#[test]
fn divide_slices_refuses_its_draft_after_file_revert() {
    let (mut app, _) = check_refused_after_file_revert("object.slice.divide", true, "divide-slices-revert");
    let slices = app.session.active().unwrap().doc.slices.len();
    app.run("object.slice.divide", json!({})).unwrap();
    assert!(ok(&mut app));
    assert!(app.session.active().unwrap().doc.slices.len() > slices, "reopened, Divide Slices divides again");
}

#[test]
fn stale_slice_dialog_refuses_a_different_document_with_matching_selected_ids() {
    let mut app = app();
    let from = app.session.active().unwrap().doc.slice_ids()[0];
    app.run("object.slice.options", json!({})).unwrap();
    set(&app, "name", json!("Source"));
    app.run("file.new", json!({"width": 200, "height": 200})).unwrap();
    let to = add_slice(&mut app, 0.0);
    select_slice(&mut app, to);
    assert_eq!(from, to, "selection IDs are local to each document");
    let st = app.session.active().unwrap();
    let undo = st.history.undo.len();

    assert!(ok(&mut app));
    let st = app.session.active().unwrap();
    assert_eq!(st.doc.slice_options(to).unwrap().name, "");
    assert_eq!(st.history.undo.len(), undo);
    assert_eq!(refusal(&app).as_deref(), Some("The slice selection changed while the dialog was open."), "the refused dialog stays open");
    assert_eq!(the_dialog(&app).1["name"], "Source", "the refused dialog keeps what was typed");
}

#[test]
fn replacing_slice_options_keeps_the_new_dialogs_target() {
    let mut app = app();
    app.run("object.slice.options", json!({})).unwrap();
    let other = add_slice(&mut app, 80.0);
    select_slice(&mut app, other);
    app.run("object.slice.options", json!({})).unwrap();
    let ctx = app.ui_ctx.clone().unwrap();
    crate::dialogs::host::pump(&mut app, &ctx);
    set(&app, "name", json!("Replacement"));

    assert!(ok(&mut app));
    assert_eq!(app.session.active().unwrap().doc.slice_options(other).unwrap().name, "Replacement");
}

#[test]
fn confirming_slice_options_still_works_when_the_same_slices_are_selected_in_a_different_order() {
    let mut app = app();
    let first = app.session.active().unwrap().doc.slice_ids()[0];
    let second = add_slice(&mut app, 80.0);
    app.run("object.slice.select", json!({"slices": [first.0, second.0]})).unwrap();
    app.run("object.slice.options", json!({})).unwrap();
    set(&app, "alt", json!("Two slices"));
    app.run("object.slice.select", json!({"slices": [second.0, first.0]})).unwrap();

    assert!(ok(&mut app));
    let document = &app.session.active().unwrap().doc;
    assert_eq!(document.slice_options(first).unwrap().alt, "Two slices");
    assert_eq!(document.slice_options(second).unwrap().alt, "Two slices");
}

#[test]
fn slice_options_opens_on_the_selection_and_ok_sets_them() {
    let mut app = app();
    // The menu item (no params) opens the dialog through the app.
    app.run("object.slice.options", json!({})).unwrap();
    assert!(host(&app, |h| h.is_open::<SliceOptionsDialog>()));
    assert_eq!(the_dialog(&app).1["kind"], "image");
    set(&app, "kind", json!("noImage"));
    set(&app, "cellText", json!("Hello <i>cell</i>"));
    set(&app, "background", json!("#00ff00"));
    assert!(ok(&mut app));
    let l = app.run("slice.list", json!({})).unwrap();
    let own = l["slices"].as_array().unwrap().iter().find(|s| s["source"] == "object").unwrap().clone();
    assert_eq!(own["options"]["kind"], "noImage");
    assert_eq!(own["options"]["text"], "Hello <i>cell</i>");
    assert_eq!(own["options"]["background"], "#00ff00");
    // One undo step.
    app.run("edit.undo", json!({})).unwrap();
    let l = app.run("slice.list", json!({})).unwrap();
    assert!(l["slices"].as_array().unwrap().iter().any(|s| s["options"]["kind"] == "image" && s["source"] == "object"));
}

#[test]
fn divide_slices_cuts_by_count_or_size() {
    let mut app = app();
    app.run("object.slice.divide", json!({})).unwrap();
    assert!(host(&app, |h| h.is_open::<DivideSlicesDialog>()));
    set(&app, "columnsBy", json!("size"));
    assert_eq!(the_dialog(&app).1["columns"].as_f64(), Some(30.0), "half of the 60 pt slice");
    set(&app, "columnsBy", json!("count"));
    set(&app, "columns", json!(3));
    set(&app, "rowsBy", json!("size"));
    set(&app, "rows", json!(15));
    assert!(ok(&mut app));
    // 40 pt in 15 pt rows: 3 rows; 3 columns.
    let slices = app.session.active().unwrap().doc.slices.len();
    assert_eq!(slices, 9);
    app.run("object.slice.divide", json!({})).unwrap();
    set(&app, "rows", Value::Null);
    set(&app, "columns", Value::Null);
    assert!(!ok(&mut app), "no axis is on, so OK is off");
    assert_eq!(app.session.active().unwrap().doc.slices.len(), slices);
}

/// The two slice dialogs' key and fields in docs/control-protocol.md.
const CONTROL_SLICES: [&str; 3] = [
    "`ui.inspect` lists both with key null",
    "`alt`, `cellText`, `background`",
    "Divide Slices (fields `rows` and `columns`, a count or with `rowsBy` or `columnsBy` `size` a length in pt, null while the axis is off)",
];

/// The top dialog as `ui.inspect` lists it.
fn listed(app: &VectorcraftApp) -> Value {
    let ctx = app.ui_ctx.clone().unwrap();
    crate::control::inspect(app, &ctx)["dialogs"].as_array().and_then(|d| d.last().cloned()).expect("the dialog is listed")
}

/// The slice dialogs answered with the requests docs/control-protocol.md gives, sent through the control channel:
/// `cellText` sets a slice's cell text, `rows` and `columns` divide, and fields Divide Slices does not list are
/// refused.
#[test]
fn the_documented_slice_dialog_requests_set_their_fields() {
    crate::testing::assert_documented("docs/control-protocol.md", include_str!("../../../../../docs/control-protocol.md"), &CONTROL_SLICES);
    let mut app = app();
    app.run("object.slice.options", json!({})).unwrap();
    assert_eq!(listed(&app).get("key"), Some(&Value::Null), "{}", listed(&app));
    for (method, params) in [("ui.dialog.set", json!({"field": "cellText", "value": "Cell"})), ("ui.dialog.confirm", json!({}))] {
        let r = crate::testing::control_reply(&mut app, method, params.clone());
        assert_eq!(r["ok"], true, "Slice Options: {method} {params} is refused: {r}");
    }
    assert!(!slice_dialog_open(&app));
    let l = app.run("slice.list", json!({})).unwrap();
    assert!(l["slices"].as_array().unwrap().iter().any(|s| s["source"] == "object" && s["options"]["text"] == "Cell"), "{l}");
    app.run("object.slice.divide", json!({})).unwrap();
    assert_eq!(listed(&app).get("key"), Some(&Value::Null), "{}", listed(&app));
    for field in ["divideRows", "rowMode", "rowHeight", "divideColumns", "columnMode", "columnWidth"] {
        let r = crate::testing::control_reply(&mut app, "ui.dialog.set", json!({"field": field, "value": 2}));
        assert_eq!(r["ok"], false, "Divide Slices takes {field}: {r}");
        assert_eq!(r["error"], format!("unknown field `{field}`"), "{r}");
    }
    let fields = json!([
        {"field": "rowsBy", "value": "count"}, {"field": "rows", "value": 3},
        {"field": "columnsBy", "value": "count"}, {"field": "columns", "value": 4},
    ]);
    let r = crate::testing::control_reply(&mut app, "ui.dialog.set", json!({"fields": fields, "action": "confirm"}));
    assert_eq!(r["ok"], true, "Divide Slices: {r}");
    assert!(!slice_dialog_open(&app));
    let slices = &app.session.active().unwrap().doc.slices;
    assert_eq!(slices.len(), 12, "3 rows of 4 columns");
    let mut top_edges: Vec<_> = slices.iter().map(|s| s.rect.y0).collect();
    top_edges.sort_by(f64::total_cmp);
    top_edges.dedup();
    assert_eq!(top_edges.len(), 3, "3 distinct row top edges");
    let mut left_edges: Vec<_> = slices.iter().map(|s| s.rect.x0).collect();
    left_edges.sort_by(f64::total_cmp);
    left_edges.dedup();
    assert_eq!(left_edges.len(), 4, "4 distinct column left edges");
}
