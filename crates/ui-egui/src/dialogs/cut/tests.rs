//! Tests for File › Cut…: opened from the menu, driven through the dialog host by field key.

use craft::ui::dialog::DialogHost;
use vectorcraft_engine::Session;

use super::*;

fn app() -> VectorcraftApp {
    let mut app = crate::testing::windowed(VectorcraftApp::new(Session::new(), Default::default()));
    app.services.write = Some(Box::new(|path, bytes| std::fs::write(path, bytes).map_err(|e| e.to_string())));
    app
}

/// One app frame: the pumps run and the dialogs draw.
fn frame(app: &mut VectorcraftApp) {
    let ctx = app.ui_ctx.clone().unwrap();
    crate::testing::app_frame(app, &ctx, egui::RawInput::default());
}

fn with<R>(app: &VectorcraftApp, f: impl FnOnce(&mut DialogHost) -> R) -> R {
    app.dialogs().unwrap().with(f)
}

fn fields(app: &VectorcraftApp) -> DialogFields {
    fields_of(app).expect("Cut is open")
}

fn set(app: &mut VectorcraftApp, key: &str, value: Value) {
    let ctx = app.ui_ctx.clone().unwrap();
    with(app, |h| h.set_json_field(&ctx, dialog_id(KIND), key, value)).unwrap();
    frame(app);
}

fn confirm(app: &mut VectorcraftApp) {
    let ctx = app.ui_ctx.clone().unwrap();
    with(app, |h| h.confirm_by_id(&ctx, dialog_id(KIND)));
    frame(app);
    frame(app);
}

fn reply(app: &VectorcraftApp, key: &str) -> Value {
    match fields(app).get(key) {
        Some(FieldValue::Json(v)) => v.clone(),
        other => panic!("{key} is {other:?}"),
    }
}

/// A document with a 72 pt (25.4 mm) square selected, and Cut opened from the File menu.
fn opened() -> VectorcraftApp {
    let mut app = app();
    app.run("file.new", json!({"width": 300, "height": 300})).unwrap();
    app.run("shape.rectangle", json!({"x": 10, "y": 10, "width": 72, "height": 72})).unwrap();
    crate::menus::invoke(&mut app, "ui.cutDialog", json!({}));
    frame(&mut app);
    app
}

#[test]
fn the_preview_follows_the_fields_and_the_selection() {
    let mut app = opened();
    assert!(is_open(&app));
    let first = reply(&app, PREVIEW);
    assert_eq!(first["pathCount"], 1);
    // More copies: more paths cut, further along the media.
    set(&mut app, "copies", json!(3));
    let copies = reply(&app, PREVIEW);
    assert_eq!(copies["pathCount"], 3);
    assert!(copies["bounds"][2].as_f64().unwrap() > first["bounds"][2].as_f64().unwrap(), "{copies}");
    // A new object, selected in place of the square: the preview cuts it alone.
    app.run("shape.rectangle", json!({"x": 100, "y": 100, "width": 36, "height": 36})).unwrap();
    frame(&mut app);
    assert_eq!(reply(&app, PREVIEW)["pathCount"], 3);
    // A change of the selection alone makes the preview again.
    app.run("select.all", json!({})).unwrap();
    frame(&mut app);
    assert_eq!(reply(&app, PREVIEW)["pathCount"], 6);
}

#[test]
fn a_refused_setting_shows_why_and_ok_keeps_the_dialog_open() {
    let mut app = opened();
    let dir = vectorcraft_testkit::TempDir::new("cut-dialog-refused");
    let file = dir.join("never.plt");
    set(&mut app, PATH, json!(file.to_string_lossy()));
    // Left of the media's corner.
    set(&mut app, "positionX", json!(-50.0));
    assert!(fields(&app).text(ERROR).is_some_and(|e| e.contains("left of")), "{:?}", fields(&app).text(ERROR));
    assert!(fields(&app).get(PREVIEW).is_none());
    confirm(&mut app);
    assert!(is_open(&app));
    assert!(!file.exists());
    // Back on the media, the reason goes and the preview returns.
    set(&mut app, "positionX", json!(5.0));
    assert!(fields(&app).text(ERROR).is_none());
    assert_eq!(reply(&app, PREVIEW)["pathCount"], 1);
}

#[test]
fn ok_writes_the_cut_file_and_remembers_the_settings() {
    let mut app = opened();
    let dir = vectorcraft_testkit::TempDir::new("cut-dialog-export");
    let file = dir.join("square.gpgl");
    set(&mut app, "machine", json!("generic-gpgl"));
    set(&mut app, "toolSpeed", json!(4));
    set(&mut app, "copies", json!(2));
    set(&mut app, PATH, json!(file.to_string_lossy()));
    confirm(&mut app);
    assert!(!is_open(&app));
    let written = std::fs::read(&file).unwrap();
    // GP-GL with the speed set, two copies of the square.
    assert!(written.starts_with(b"!4\x03"), "{:?}", String::from_utf8_lossy(&written));
    assert_eq!(written.iter().filter(|&&b| b == b'M').count(), 3, "two squares and the park");
    // Opened again: the machine, its speed and the copies are back.
    crate::menus::invoke(&mut app, "ui.cutDialog", json!({}));
    frame(&mut app);
    let f = fields(&app);
    assert_eq!(f.text("machine"), Some("generic-gpgl"));
    assert_eq!(f.int("toolSpeed"), Some(4));
    assert_eq!(f.int("copies"), Some(2));
    assert!(f.get(PATH).is_none());
}

#[test]
fn an_encoding_warning_reaches_the_status_line() {
    let mut app = opened();
    let dir = vectorcraft_testkit::TempDir::new("cut-dialog-warning");
    let file = dir.join("far.plt");
    // HP-GL measures y up from the bottom of 1,000 mm of media: past what older devices read.
    set(&mut app, "mediaLength", json!(1000.0));
    set(&mut app, PATH, json!(file.to_string_lossy()));
    confirm(&mut app);
    assert!(file.exists());
    assert!(app.ui.status.contains("older HP-GL devices"), "{}", app.ui.status);
}

#[test]
fn choosing_a_machine_loads_its_tool_settings() {
    let mut app = opened();
    set(&mut app, "machine", json!("silhouette-cameo-4"));
    let f = fields(&app);
    // The machine's own language and first tool.
    assert_eq!(f.text("language"), Some("silhouetteCameo4"));
    assert_eq!(f.text("tool"), Some("autoblade"));
    set(&mut app, "toolForce", json!(12));
    let dry = app.run("ui.cutDryRun", json!({})).unwrap();
    assert!(dry["transcript"].as_array().unwrap().iter().any(|l| l == "FX12,1"), "{dry}");
    assert_eq!(reply(&app, TRANSCRIPT)["lines"], dry["lines"]);
    // Another machine brings its own settings; the force it does not take goes.
    set(&mut app, "machine", json!("generic-hpgl"));
    let f = fields(&app);
    assert_eq!(f.text("language"), Some("hpgl"));
    assert!(f.get("toolForce").is_none());
    assert!(f.get(TRANSCRIPT).is_none(), "the program shown was for the other settings");
    // Back on the first machine, the force its Dry Run remembered returns.
    set(&mut app, "machine", json!("silhouette-cameo-4"));
    assert_eq!(fields(&app).int("toolForce"), Some(12));
    // A program made for another selection is not shown.
    app.run("ui.cutDryRun", json!({})).unwrap();
    frame(&mut app);
    assert!(fields(&app).get(TRANSCRIPT).is_some());
    app.run("select.none", json!({})).unwrap();
    frame(&mut app);
    assert!(fields(&app).get(TRANSCRIPT).is_none());
}
