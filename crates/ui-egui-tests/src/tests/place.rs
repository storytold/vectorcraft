//! File → Place in the app: the Place dialog, files dropped on the window, the loaded place
//! cursor and the Control bar's image details.

use serde_json::{Value, json};
use vectorcraft_doc::NodeKind;
use vectorcraft_engine::Session;

use super::picks::{answer_dialog, open_dialogs};
use crate::VectorcraftApp;
use crate::tests_folder::Folder;

include!("../../../ui-egui/src/tests/support/tests/place.rs");

/// Automation already supplies each file's bytes directly; the same names retain their order too.
#[test]
fn an_automated_place_queue_keeps_same_named_file_bytes_in_order() {
    let mut app = app();
    let (a, b) = (png(8, 5, 72.0), png(3, 2, 72.0));
    app.run(
        "file.place.queue",
        json!({"link": false, "files": [
            {"name": "same.png", "dataBase64": vectorcraft_format::base64_encode(&a)},
            {"name": "same.png", "dataBase64": vectorcraft_format::base64_encode(&b)}
        ]}),
    )
    .unwrap();
    for size in [(8, 5), (3, 2)] {
        click(&mut app);
        let NodeKind::Image(image) = selected_image(&app).kind else { panic!("Place selects the raster just placed") };
        assert_eq!((image.width, image.height), size);
    }
}

/// The Control bar's label is read from the first selected object each frame, so it follows an
/// edit, Undo, a switch to another document and back, and a selection change.
#[test]
fn the_control_bar_label_follows_edits_undo_documents_and_selection() {
    let mut app = app();
    let dir = Folder::new("ui-place-label");
    let path = dir.file("label.png", &png(30, 30, 72.0));
    app.run("file.place", json!({"path": path})).unwrap();
    let text = |app: &mut VectorcraftApp| crate::tests_labels::painted_text(app, crate::chrome::control_bar);
    assert!(text(&mut app).contains("Linked File"));
    app.run("links.embed", json!({})).unwrap();
    let embedded = text(&mut app);
    assert!(embedded.contains("Embedded") && !embedded.contains("Linked File"), "{embedded}");
    app.run("edit.undo", json!({})).unwrap();
    assert!(text(&mut app).contains("Linked File"));
    app.run("file.new", json!({"width": 100, "height": 100})).unwrap();
    assert!(!text(&mut app).contains("Linked File"), "the new document has nothing selected");
    app.session.set_active(0);
    assert!(text(&mut app).contains("Linked File"));
    app.run("shape.rectangle", json!({"x": 10, "y": 10, "width": 40, "height": 30})).unwrap();
    let rect = text(&mut app);
    assert!(!rect.contains("Linked File") && !rect.contains("Embedded"), "{rect}");
}

/// #734: Crop Image shows a crop box on the image instead of cropping to the artboard at once (an
/// image inside the artboard had nothing to cut); Apply crops to the box in one undo step, Cancel
/// leaves the image whole, and both go back to the Selection tool.
#[test]
fn crop_image_shows_a_box_that_apply_crops_to() {
    use vectorcraft_tools::ToolKey;
    let mut app = app();
    let dir = Folder::new("ui-place-crop");
    app.run("file.place", json!({"path": dir.file("crop.png", &png(100, 50, 72.0)), "link": false})).unwrap();
    let whole = selected_image(&app).geometric_bounds().unwrap();
    assert!(crate::menus::enabled(&app, "ui.cropImage"));
    app.run("ui.cropImage", json!({})).unwrap();
    assert_eq!(app.session.tool_id(), "cropImage");
    tool_key(&mut app, ToolKey::Escape);
    assert_eq!(app.session.tool_id(), "selection");
    assert_eq!(selected_image(&app).geometric_bounds(), Some(whole), "Cancel leaves it whole");
    // The box set to the image's left half, as the Control bar's fields set it, then Apply.
    app.run("ui.cropImage", json!({})).unwrap();
    app.run("tool.setOption", json!({"key": "rect", "value": [whole.x0, whole.y0, whole.width() / 2.0, whole.height()]})).unwrap();
    tool_key(&mut app, ToolKey::Enter);
    assert_eq!(app.session.tool_id(), "selection");
    let b = selected_image(&app).geometric_bounds().unwrap();
    assert!(
        (b.x0 - whole.x0).abs() < 1e-6 && (b.width() - whole.width() / 2.0).abs() < 1e-6 && (b.height() - whole.height()).abs() < 1e-6,
        "{b:?} of {whole:?}"
    );
    app.run("edit.undo", json!({})).unwrap();
    assert_eq!(selected_image(&app).geometric_bounds(), Some(whole), "one undo step");
    // Without an image selected there's nothing to crop.
    app.run("select.none", json!({})).unwrap();
    assert!(!crate::menus::enabled(&app, "ui.cropImage") && app.run("ui.cropImage", json!({})).is_err());
}

/// Crop Image's Apply and Object › Rasterize say in the status bar when the image couldn't be
/// decoded, as raster exports do.
#[test]
fn crop_and_rasterize_say_in_the_status_bar_when_an_image_could_not_be_decoded() {
    const WARNING: &str = "an image couldn't be decoded and is missing from the picture";
    // A PNG whose header reads but whose pixel data is cut short.
    let mut app = app();
    vectorcraft_testkit::fixtures::place_cut_png(&mut app.session, &png(100, 50, 72.0), json!({}));
    let whole = selected_image(&app).geometric_bounds().unwrap();
    app.run("ui.cropImage", json!({})).unwrap();
    app.run("tool.setOption", json!({"key": "rect", "value": [whole.x0, whole.y0, whole.width() / 2.0, whole.height()]})).unwrap();
    app.status("");
    tool_key(&mut app, vectorcraft_tools::ToolKey::Enter);
    assert_eq!(app.ui.status, WARNING, "Crop Image's Apply");
    // Undo puts the image back as placed; then Rasterize runs on it.
    app.run("edit.undo", json!({})).unwrap();
    app.status("");
    app.run("object.rasterize", json!({"ppi": 72})).unwrap();
    assert_eq!(app.ui.status, WARNING, "Rasterize");
}

/// A cursor loaded again after the Place dialog loaded it with Show Import Options on (a queue set
/// on the Place tool) places its files at once.
#[test]
fn a_place_cursor_loaded_again_no_longer_asks_for_import_options() {
    let mut app = app();
    let dir = Folder::new("ui-place-cursor-reloaded");
    let a = dir.file("a.png", &png(10, 10, 72.0));
    let notes = dir.file("notes.txt", NOTES);
    app.run("file.place", json!({"paths": [notes, a]})).unwrap();
    answer(&mut app, &[]);
    let entries: Vec<Value> = [(&notes, "notes.txt"), (&a, "a.png")]
        .iter()
        .map(|(path, name)| json!({"params": {"path": path}, "name": name, "width": 190, "height": 90}))
        .collect();
    assert_eq!(app.session.tool_id(), "place");
    app.run("tool.setOption", json!({"values": {"queue": {"entries": entries}}})).unwrap();
    click(&mut app);
    assert_eq!(dialog_kind(&app), None);
    assert!(selected_text(&app).contains("three"));
}
