use super::*;
use crate::VectorcraftApp;
use crate::dialogs::preset_manager::{ManagerAction, ManagerEvent};
use craft::ui::dialog::{StackDialog as _, dialog_id};
use serde_json::{Value, json};
use vectorcraft_engine::Session;
use vectorcraft_engine::cmd::FlattenOptions;

use super::super::preset_manager::PresetManager;

/// An app with a window, whose dialog host the manager opens on.
fn app() -> VectorcraftApp {
    crate::testing::windowed(VectorcraftApp::new(Session::new(), Default::default()))
}

fn ctx(app: &VectorcraftApp) -> egui::Context {
    app.ui_ctx.clone().expect("a window")
}

fn host(app: &VectorcraftApp) -> craft::ui::shell::WindowDialogs {
    app.dialogs().expect("a window")
}

/// One app frame: the host's pump carries out what the manager queued, and answered panels are taken.
fn frame(app: &mut VectorcraftApp) {
    let ctx = ctx(app);
    crate::testing::app_frame(app, &ctx, egui::RawInput::default());
}

/// Press a manager button as the user does: the manager queues it and the pump carries it out.
fn press(app: &mut VectorcraftApp, action: ManagerAction) {
    host(app).with(|h| h.get_mut_by_id::<PresetManager>(dialog_id(KEY)).expect("manager is open").queue(ManagerEvent::Action(action)));
    frame(app);
}

fn fields(app: &mut VectorcraftApp) -> Value {
    host(app).with(|h| h.get_by_id::<PresetManager>(dialog_id(KEY)).and_then(|m| m.json_fields())).expect("manager is open")
}

/// `ui.dialog.set` on the open manager, then a frame.
fn set(app: &mut VectorcraftApp, field: &str, value: Value) -> Result<(), String> {
    let ctx = ctx(app);
    let set = host(app).with(|h| h.set_json_field(&ctx, dialog_id(KEY), field, value));
    frame(app);
    set
}

#[test]
fn edits_save_saved_presets_and_leave_built_in_ones() {
    let mut app = app();
    open(&mut app, None).unwrap();
    let shown = fields(&mut app);
    assert_eq!((shown["selected"].clone(), shown["lineArtPpi"].as_f64()), (json!("High Resolution"), Some(1200.0)));
    // Built-in presets refuse edits and keep their values.
    assert!(set(&mut app, "balance", json!(10)).is_err());
    assert_eq!(fields(&mut app)["balance"].as_f64(), Some(100.0));
    assert!(app.session.prefs.flattener_presets.is_empty());
    // New makes an editable copy of the selected preset and selects it.
    press(&mut app, ManagerAction::New);
    assert_eq!(fields(&mut app)["selected"], "Flattener Preset 1");
    assert_eq!(app.session.prefs.flattener_presets[0].options, FlattenOptions::preset("high").unwrap());
    // Its options and name save as they change.
    set(&mut app, "balance", json!(10)).unwrap();
    assert_eq!(app.session.prefs.flattener_presets[0].options.balance, 10.0);
    set(&mut app, "name", json!("Coarse")).unwrap();
    assert_eq!(app.session.prefs.flattener_presets[0].name, "Coarse");
    let shown = fields(&mut app);
    assert_eq!((shown["selected"].clone(), shown["balance"].as_f64()), (json!("Coarse"), Some(10.0)));
    // A taken name is refused and the name goes back.
    set(&mut app, "name", json!("Low Resolution")).unwrap();
    assert_eq!(fields(&mut app)["name"], "Coarse");
    // Delete selects the preset above it; Close keeps what was saved.
    press(&mut app, ManagerAction::Delete);
    assert_eq!(fields(&mut app)["selected"], "Low Resolution");
    assert!(app.session.prefs.flattener_presets.is_empty());
    let (id, ctx) = (dialog_id(KEY), ctx(&app));
    host(&app).with(|h| h.confirm_by_id(&ctx, id));
    assert!(host(&app).with(|h| h.get_by_id::<PresetManager>(id).is_none()), "Close");
}

#[test]
fn import_and_export_go_through_files() {
    let dir = std::env::temp_dir().join(format!("vc-flattener-ui-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let file = dir.join("mine.vcflattener").to_string_lossy().to_string();
    let services =
        crate::Services { write: Some(Box::new(|p: &str, b: &[u8]| std::fs::write(p, b).map_err(|e| e.to_string()))), ..Default::default() };
    let mut app = VectorcraftApp::new(Session::new(), services);
    app.run("flattener.presets.save", json!({"name": "Mine", "balance": 20})).unwrap();
    // The scripted file service gives the app its window too.
    let picker = crate::tests::picks::scripted(&mut app);
    open(&mut app, Some("Mine")).unwrap();
    press(&mut app, ManagerAction::Export);
    // The save panel suggests the preset's name.
    let suggested = picker.requests().last().and_then(|r| r.file_name.clone()).unwrap();
    assert!(crate::io::has_dated_settings_filename(&suggested, "Mine", "vcflattener"), "{suggested}");
    // The answered save panel writes the file in the next frame.
    picker.answer_saved(&file, None);
    frame(&mut app);
    // Opening the file imports it (also how the web's picked file arrives).
    let bytes = std::fs::read(&file).unwrap();
    crate::io::open_bytes(&mut app, &file, &bytes, Some(file.clone())).unwrap();
    let names: Vec<&str> = app.session.prefs.flattener_presets.iter().map(|p| p.name.as_str()).collect();
    assert_eq!(names, ["Mine", "Mine 2"]);
    assert_eq!(app.session.prefs.flattener_presets[1].options.balance, 20.0);
    let _ = std::fs::remove_dir_all(dir);
}
