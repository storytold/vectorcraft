use craft::ui::dialog::{DialogId, HeldOk};
use craft::ui::patterns::form_dialogs::{DialogFields, HostedParamDialog};
use serde_json::{Value, json};
use vectorcraft_doc::NodeKind;
use vectorcraft_engine::Session;
use vectorcraft_ui_egui::testing::steps::AppSteps;

use crate::tests_synthetic::key_frame;
use crate::{VectorcraftApp, menus};

include!("../../../../ui-egui/src/tests/support/addons/dialogs/tests.rs");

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
