use craft::ui::dialog::{DialogId, HeldOk};
use craft::ui::patterns::form_dialogs::{DialogFields, HostedParamDialog};
use serde_json::{Value, json};
use vectorcraft_doc::NodeKind;
use vectorcraft_engine::Session;

use crate::tests_synthetic::key_frame;
use crate::{VectorcraftApp, menus};

/// Clicks the Object › Plug-ins › `group` item `label`.
pub(crate) fn open_item(app: &mut VectorcraftApp, group: &str, label: &str) {
    let entries = menus::menu_entries(app);
    let item = entries.iter().find(|e| e.path == ["Object", "Plug-ins", group] && e.label == label).expect(label);
    let (id, p) = menus::click_target(&item.label, item.command.as_deref().unwrap(), &item.params);
    menus::invoke(app, &id, p);
}

/// The window context of `app`, which its dialogs live on.
pub(crate) fn ctx(app: &VectorcraftApp) -> egui::Context {
    app.ui_ctx.clone().expect("the test window's context")
}

/// The id of the one dialog open.
pub(crate) fn dialog_id(app: &VectorcraftApp) -> DialogId {
    app.dialogs().unwrap().with(|h| h.open_dialogs().first().map(|d| d.id)).unwrap()
}

/// Reads the values of the hosted dialog `id`.
pub(crate) fn read<R>(app: &VectorcraftApp, id: DialogId, f: impl FnOnce(&DialogFields) -> R) -> R {
    app.dialogs().unwrap().with(|h| f(h.get_by_id::<HostedParamDialog>(id).unwrap().fields()))
}

/// Sets a value of dialog `id` as automation does.
pub(crate) fn set(app: &VectorcraftApp, id: DialogId, key: &str, value: Value) {
    let ctx = ctx(app);
    app.dialogs().unwrap().with(|h| h.set_json_field(&ctx, id, key, value)).unwrap();
}

/// Presses OK of dialog `id`; whether it was enabled. A held OK reports `false` and files its answer for the app.
pub(crate) fn confirm(app: &VectorcraftApp, id: DialogId) -> bool {
    let ctx = ctx(app);
    app.dialogs().unwrap().with(|h| h.confirm_by_id(&ctx, id) || h.held_state(id) == Some(HeldOk::Waiting))
}

/// Presses Cancel of dialog `id`.
pub(crate) fn cancel(app: &VectorcraftApp, id: DialogId) {
    let ctx = ctx(app);
    app.dialogs().unwrap().with(|h| h.cancel_by_id(&ctx, id));
}

/// One frame, then the pump that answers what the dialogs filed.
pub(crate) fn frame(app: &mut VectorcraftApp) {
    let ctx = ctx(app);
    key_frame(app, &ctx, vec![]);
    crate::dialogs::host::pump(app, &ctx);
}

fn undo_len(app: &VectorcraftApp) -> usize {
    app.session.doc().unwrap().history.undo.len()
}

fn count(app: &VectorcraftApp) -> usize {
    app.session.doc().unwrap().doc.layers[0].children().map_or(0, Vec::len)
}

fn x0(app: &VectorcraftApp, i: usize) -> f64 {
    app.session.doc().unwrap().doc.layers[0].children().unwrap()[i].geometric_bounds().unwrap().x0
}

fn new_app() -> VectorcraftApp {
    let mut app = crate::testing::windowed(VectorcraftApp::new(Session::new(), Default::default()));
    app.run("file.new", json!({"width": 600, "height": 400})).unwrap();
    app
}

/// Two rectangles without a stroke, both selected.
fn two_rects() -> VectorcraftApp {
    let mut app = new_app();
    select_two_rects(&mut app);
    app
}

fn select_two_rects(app: &mut VectorcraftApp) {
    app.run("paint.setStroke", json!({"none": true})).unwrap();
    app.run("shape.rectangle", json!({"x": 0, "y": 0, "width": 20, "height": 10})).unwrap();
    app.run("shape.rectangle", json!({"x": 100, "y": 100, "width": 40, "height": 40})).unwrap();
    app.run("select.all", json!({})).unwrap();
}

/// Two filled rectangles, both selected.
fn two_rects_filled() -> VectorcraftApp {
    let mut app = two_rects();
    app.run("paint.setFill", json!({"color": "#336699"})).unwrap();
    app
}

fn two_drawings() -> VectorcraftApp {
    let mut app = two_rects();
    app.run("file.new", json!({"width": 700, "height": 500})).unwrap();
    select_two_rects(&mut app);
    activate(&mut app, 0);
    app
}

fn activate(app: &mut VectorcraftApp, index: usize) {
    app.run("document.activate", json!({"index": index})).unwrap();
}

fn two_circles() -> VectorcraftApp {
    let mut app = new_app();
    let ids: Vec<u64> = [100.0, 160.0]
        .iter()
        .map(|x| app.run("shape.ellipse", json!({"x": x - 20.0, "y": 80, "width": 40, "height": 40})).unwrap()["id"].as_u64().unwrap())
        .collect();
    app.run("select.set", json!({ "ids": ids })).unwrap();
    app
}

fn a_path() -> VectorcraftApp {
    let mut app = new_app();
    let anchors = json!([{"x": 0, "y": 0}, {"x": 100, "y": 0}]);
    let id = app.run("path.create", json!({"anchors": anchors})).unwrap()["id"].as_u64().unwrap();
    app.run("select.set", json!({"ids": [id]})).unwrap();
    app
}

fn a_text() -> VectorcraftApp {
    let mut app = new_app();
    let id = app.run("text.create", json!({"x": 40, "y": 100, "text": "abc", "size": 20})).unwrap()["id"].as_u64().unwrap();
    app.run("select.set", json!({"ids": [id]})).unwrap();
    app
}

fn a_swatch() -> VectorcraftApp {
    let mut app = new_app();
    app.run("swatch.new", json!({"name": "Ink", "color": "#123456"})).unwrap();
    app
}

/// One dialog of the family: where its menu item is, the document it opens on, the values set before OK, and what
/// OK must have done.
struct Row {
    group: &'static str,
    label: &'static str,
    setup: fn() -> VectorcraftApp,
    /// Values that turn OK off, set first.
    refused: fn() -> Vec<(&'static str, Value)>,
    values: fn() -> Vec<(&'static str, Value)>,
    check: fn(&VectorcraftApp),
}

fn rows() -> Vec<Row> {
    vec![
        Row {
            group: "Arrange Tools",
            label: "Arrange in Grid…",
            setup: two_rects,
            refused: Vec::new,
            values: || vec![("layout", json!("row"))],
            check: |app| assert_eq!((x0(app, 0), x0(app, 1)), (0.0, 30.0)),
        },
        Row {
            group: "Arrange Tools",
            label: "Randomize Opacity…",
            setup: two_rects,
            refused: || vec![("min", json!(80)), ("max", json!(20))],
            values: || vec![("min", json!(40)), ("max", json!(60))],
            check: |app| {
                for i in 0..2 {
                    let opacity = app.session.doc().unwrap().doc.layers[0].children().unwrap()[i].opacity;
                    assert!((0.4..=0.6).contains(&opacity), "{opacity}");
                }
            },
        },
        Row {
            group: "Arrange Tools",
            label: "Sort Objects…",
            setup: two_rects,
            refused: Vec::new,
            // Large to small along x: the larger b takes the left edge 0, a the left edge 100.
            values: || vec![("apply", json!("x")), ("order", json!("descending"))],
            check: |app| assert_eq!((x0(app, 1), x0(app, 0)), (0.0, 100.0)),
        },
        Row {
            group: "Path Precision Tools",
            label: "Common Tangents…",
            setup: two_circles,
            refused: Vec::new,
            values: || vec![("tangents", json!("external")), ("sides", json!("curved")), ("keepOriginals", json!(true))],
            check: |app| assert_eq!(count(app), 3, "the circles and the outline above them"),
        },
        Row {
            group: "Path Precision Tools",
            label: "Divide into Dashes…",
            setup: a_path,
            refused: Vec::new,
            values: || vec![("gap", json!(10))],
            // 10 + 10 + … over 100: five dashes, the gaps left empty.
            check: |app| assert_eq!(count(app), 5),
        },
        Row {
            group: "Type Tools",
            label: "Text Tweaker…",
            setup: a_text,
            refused: Vec::new,
            values: Vec::new,
            check: |app| {
                let sizes: Vec<f64> = match &app.session.doc().unwrap().doc.layers[0].children().unwrap()[0].kind {
                    NodeKind::Text(t) => t.runs.iter().flat_map(|r| r.text.chars().map(|_| r.style.size)).collect(),
                    _ => vec![],
                };
                assert_eq!(sizes, [12.0, 24.0, 36.0]);
            },
        },
        Row {
            group: "Color Effects",
            label: "Create Swatch Legend…",
            setup: a_swatch,
            refused: Vec::new,
            values: || vec![("hex", json!(true)), ("cmyk", json!(true)), ("columns", json!(2))],
            check: |app| {
                let doc = &app.session.doc().unwrap().doc;
                let group = doc.layers[0].children().unwrap().last().unwrap();
                let label = group.children().unwrap().iter().find_map(|c| match &c.kind {
                    NodeKind::Text(t) if t.plain_text().starts_with("Ink") => Some(t.plain_text()),
                    _ => None,
                });
                let label = label.expect("Ink's label");
                assert!(label.contains("#123456") && label.contains("C="), "{label}");
            },
        },
        Row {
            group: "Type Tools",
            label: "Create Font Sheet…",
            setup: new_app,
            refused: || vec![("text", json!("  "))],
            values: || vec![("text", json!("Sample")), ("filter", json!("JetBrains Mono"))],
            check: |app| {
                let doc = &app.session.doc().unwrap().doc;
                let sheet = doc.layers[0].children().unwrap().last().unwrap();
                assert_eq!(sheet.name.as_deref(), Some("Font Sheet"));
                let texts: Vec<String> = sheet
                    .children()
                    .unwrap()
                    .iter()
                    .filter_map(|c| match &c.kind {
                        NodeKind::Text(t) => Some(t.plain_text()),
                        _ => None,
                    })
                    .collect();
                assert!(texts.contains(&"JetBrains Mono\nSample".to_string()), "{texts:?}");
            },
        },
        Row {
            group: "Color Effects",
            label: "Randomize Fill Colors…",
            setup: two_rects_filled,
            refused: || vec![("scheme", json!("gray")), ("min", json!(80)), ("max", json!(20))],
            values: || vec![("min", json!(40)), ("max", json!(60))],
            check: |app| {
                for i in 0..2 {
                    let fill = app.session.doc().unwrap().doc.layers[0].children().unwrap()[i].appearance.fill_paint();
                    let Some(vectorcraft_color::Color::Gray { k }) = fill.color() else { panic!("not a gray: {fill:?}") };
                    assert!((0.4..=0.6).contains(&k), "{k}");
                }
            },
        },
    ]
}

#[test]
fn add_on_dialogs_preview_cancel_and_run_their_command() {
    // Preview and Cancel, on the first dialog.
    let mut app = two_rects();
    open_item(&mut app, "Arrange Tools", "Arrange in Grid…");
    let id = dialog_id(&app);
    set(&app, id, "layout", json!("row"));
    set(&app, id, "preview", json!(true));
    frame(&mut app);
    assert_eq!(x0(&app, 1), 30.0, "previewed");
    cancel(&app, id);
    frame(&mut app);
    assert_eq!(x0(&app, 1), 100.0, "rolled back");
    assert!(app.dialogs().unwrap().with(|h| h.open_dialogs().is_empty()));

    for row in rows() {
        let mut app = (row.setup)();
        open_item(&mut app, row.group, row.label);
        let id = dialog_id(&app);
        let undo = undo_len(&app);
        let refused = (row.refused)();
        if !refused.is_empty() {
            for (key, value) in refused {
                set(&app, id, key, value);
            }
            assert!(!confirm(&app, id), "{}: OK is off", row.label);
        }
        for (key, value) in (row.values)() {
            set(&app, id, key, value);
        }
        assert!(confirm(&app, id), "{}: OK is on", row.label);
        frame(&mut app);
        assert_eq!(undo_len(&app), undo + 1, "{}: one undo step", row.label);
        assert!(app.dialogs().unwrap().with(|h| h.open_dialogs().is_empty()), "{}: closed", row.label);
        (row.check)(&app);
    }
}

#[test]
fn keeping_an_add_on_preview_records_the_command_name() {
    let mut app = two_rects();
    let undo = undo_len(&app);
    open_item(&mut app, "Arrange Tools", "Arrange in Grid…");
    let id = dialog_id(&app);
    set(&app, id, "layout", json!("row"));
    set(&app, id, "preview", json!(true));
    frame(&mut app);
    assert_eq!(x0(&app, 1), 30.0, "previewed");
    assert_eq!(undo_len(&app), undo, "the preview is still temporary");

    assert!(confirm(&app, id));
    frame(&mut app);
    let history = &app.session.doc().unwrap().history;
    assert_eq!(history.undo.len(), undo + 1);
    assert_eq!(history.undo.last().unwrap().label, "Arrange in Grid");
}

#[test]
fn opening_a_second_add_on_dialog_closes_the_first_and_rolls_back_its_preview() {
    let mut app = two_rects();
    open_item(&mut app, "Arrange Tools", "Arrange in Grid…");
    let id = dialog_id(&app);
    set(&app, id, "layout", json!("row"));
    set(&app, id, "preview", json!(true));
    frame(&mut app);
    assert_eq!(x0(&app, 1), 30.0, "previewed");
    open_item(&mut app, "Arrange Tools", "Randomize Opacity…");
    frame(&mut app);
    assert_eq!(app.dialogs().unwrap().with(|h| h.open_dialogs().len()), 1);
    assert_eq!(x0(&app, 1), 100.0, "the first preview rolled back");
}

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
fn an_add_on_preview_keeps_an_edit_made_outside_the_dialog() {
    let mut app = two_rects();
    open_item(&mut app, "Arrange Tools", "Arrange in Grid…");
    let id = dialog_id(&app);
    set(&app, id, "layout", json!("row"));
    set(&app, id, "preview", json!(true));
    frame(&mut app);
    assert_eq!(x0(&app, 1), 30.0, "previewed");
    let undo = undo_len(&app);
    app.run("shape.rectangle", json!({"x": 300, "y": 300, "width": 10, "height": 10})).unwrap();
    assert_eq!(undo_len(&app), undo + 1, "the rectangle is a step of its own");
    set(&app, id, "layout", json!("column"));
    frame(&mut app);
    assert_eq!(count(&app), 3, "the next preview keeps the rectangle");
    cancel(&app, id);
    frame(&mut app);
    assert!(!app.session.in_interaction());
    assert_eq!(count(&app), 3, "Cancel keeps the rectangle");
    assert_eq!(x0(&app, 1), 100.0, "Cancel rolls the preview back");
    assert_eq!(undo_len(&app), undo + 1);
}

#[test]
fn an_add_on_preview_keeps_a_file_placed_outside_the_dialog() {
    let dir = std::env::temp_dir().join(format!("vectorcraft-addon-place-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("placed.vectorcraft");
    std::fs::write(&path, vectorcraft_format::save_file(&vectorcraft_doc::Document::new(80.0, 40.0))).unwrap();
    let mut app = two_rects();
    open_item(&mut app, "Arrange Tools", "Arrange in Grid…");
    let id = dialog_id(&app);
    set(&app, id, "layout", json!("row"));
    set(&app, id, "preview", json!(true));
    frame(&mut app);
    assert_eq!(x0(&app, 1), 30.0, "previewed");
    let undo = undo_len(&app);
    app.run("file.place", json!({"path": path.to_string_lossy(), "at": [300, 300]})).unwrap();
    std::fs::remove_dir_all(&dir).unwrap();
    assert_eq!(undo_len(&app), undo + 1, "the placed file is a step of its own");
    cancel(&app, id);
    frame(&mut app);
    assert!(!app.session.in_interaction());
    assert_eq!(count(&app), 3, "Cancel keeps the placed file");
    assert_eq!(x0(&app, 1), 100.0, "Cancel rolls the preview back");
}

#[test]
fn an_add_on_preview_waits_for_its_opening_drawing() {
    let mut app = two_drawings();
    open_item(&mut app, "Arrange Tools", "Arrange in Grid…");
    let id = dialog_id(&app);
    set(&app, id, "layout", json!("row"));
    set(&app, id, "preview", json!(true));
    frame(&mut app);
    assert_eq!(x0(&app, 1), 30.0, "previewed in the opening drawing");

    activate(&mut app, 1);
    let undo = undo_len(&app);
    frame(&mut app);
    assert_eq!((x0(&app, 1), undo_len(&app)), (100.0, undo), "the other drawing never shows the preview");
    assert!(!app.session.in_interaction());

    activate(&mut app, 0);
    assert_eq!(x0(&app, 1), 100.0, "the old preview rolled back when leaving the drawing");
    frame(&mut app);
    assert_eq!(x0(&app, 1), 30.0, "the retained settings preview again on the original drawing");
    cancel(&app, id);
    frame(&mut app);
    assert_eq!(x0(&app, 1), 100.0);
}

#[test]
fn an_add_on_confirmation_does_not_edit_another_drawing_before_the_pump() {
    let mut app = two_drawings();
    let source_undo = undo_len(&app);
    open_item(&mut app, "Arrange Tools", "Arrange in Grid…");
    let id = dialog_id(&app);
    set(&app, id, "layout", json!("row"));
    set(&app, id, "preview", json!(false));
    assert!(confirm(&app, id));
    activate(&mut app, 1);
    let target_undo = undo_len(&app);
    frame(&mut app);
    assert_eq!((x0(&app, 1), undo_len(&app)), (100.0, target_undo), "the other drawing is never rearranged or given an undo step");
    assert_eq!(app.session.active_index(), Some(1));
    activate(&mut app, 0);
    assert_eq!((x0(&app, 1), undo_len(&app)), (100.0, source_undo));
}

/// Saves the two rectangles of [`two_rects`] to a file in the returned directory, so File › Revert has a copy to restore.
fn two_saved_rects(tag: &str) -> (VectorcraftApp, vectorcraft_testkit::TempDir) {
    let mut app = two_rects();
    let dir = vectorcraft_testkit::TempDir::new(tag);
    app.services.read = Some(Box::new(|path| std::fs::read(path).map_err(|e| e.to_string())));
    app.services.write = Some(Box::new(|path, bytes| std::fs::write(path, bytes).map_err(|e| e.to_string())));
    app.run("file.saveAs", json!({"path": dir.join("Art.vectorcraft")})).unwrap();
    (app, dir)
}

#[test]
fn an_add_on_draft_from_before_file_revert_leaves_the_restored_drawing_alone() {
    let (mut app, _dir) = two_saved_rects("addon-revert");
    open_item(&mut app, "Arrange Tools", "Arrange in Grid…");
    let id = dialog_id(&app);
    set(&app, id, "layout", json!("row"));
    set(&app, id, "preview", json!(true));
    frame(&mut app);
    assert_eq!(x0(&app, 1), 30.0, "previewed before the revert");

    app.run("file.revert", json!({"confirmed": true})).unwrap();
    app.run("select.all", json!({})).unwrap();
    let restored = app.session.doc().unwrap().doc.clone();
    let undo = undo_len(&app);
    frame(&mut app);
    assert_eq!(app.session.doc().unwrap().doc, restored, "the draft does not preview on the restored drawing");
    assert!(!app.session.in_interaction());
    assert!(confirm(&app, id));
    frame(&mut app);
    assert_eq!(app.session.doc().unwrap().doc, restored, "OK leaves the restored drawing unchanged");
    assert_eq!(undo_len(&app), undo, "OK records no undo step");
    assert_eq!(app.ui.status, "The document was reverted. Reopen this dialog to continue.");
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
