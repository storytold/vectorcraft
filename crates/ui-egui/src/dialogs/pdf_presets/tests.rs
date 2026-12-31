use super::*;
use crate::VectorcraftApp;
use crate::dialogs::preset_manager::{ManagerAction, ManagerEvent};
use crate::dialogs::save_pdf::open_preset;
use craft::ui::dialog::{DialogHost, StackDialog as _, dialog_id};
use craft::ui::patterns::form_dialogs::HostedPdfExport;
use serde_json::{Value, json};
use vectorcraft_engine::Session;

use super::super::preset_manager::PresetManager;

fn app() -> VectorcraftApp {
    crate::testing::windowed(VectorcraftApp::new(Session::new(), Default::default()))
}

fn ctx(app: &VectorcraftApp) -> egui::Context {
    app.ui_ctx.clone().expect("the test app has a window")
}

/// Runs `f` on the window's dialog host.
fn host<R>(app: &VectorcraftApp, f: impl FnOnce(&mut DialogHost) -> R) -> R {
    app.dialogs().expect("the test app has a window").with(f)
}

/// One frame: the host's pump carries out what the manager queued.
fn frame(app: &mut VectorcraftApp) {
    let ctx = ctx(app);
    super::super::host::pump(app, &ctx);
}

/// Press a manager button as the user does: the manager queues it and the pump carries it out.
fn press(app: &mut VectorcraftApp, action: ManagerAction) {
    host(app, |h| h.get_mut_by_id::<PresetManager>(dialog_id(KEY)).expect("manager is open").queue(ManagerEvent::Action(action)));
    frame(app);
}

fn manager_fields(app: &mut VectorcraftApp) -> Value {
    host(app, |h| h.get_by_id::<PresetManager>(dialog_id(KEY)).and_then(|m| m.json_fields())).expect("manager is open")
}

fn manager_open(app: &VectorcraftApp) -> bool {
    host(app, |h| h.get_by_id::<PresetManager>(dialog_id(KEY)).is_some())
}

fn editor_open(app: &VectorcraftApp) -> bool {
    host(app, |h| h.get::<HostedPdfExport>().is_some())
}

fn editor_fields(app: &mut VectorcraftApp) -> Value {
    host(app, |h| h.get::<HostedPdfExport>().and_then(|e| e.json_fields())).expect("editor is open")
}

fn set_editor(app: &mut VectorcraftApp, field: &str, value: Value) -> Result<(), String> {
    let ctx = ctx(app);
    host(app, |h| {
        let id = h.get::<HostedPdfExport>().map(|e| e.id()).expect("editor is open");
        h.set_json_field(&ctx, id, field, value)
    })
}

/// OK in the editor, then the pump that saves it and reopens the manager.
/// OK of the editor; true once it closed. Its OK is held: the pump answers it, and the press after the answer
/// closes the dialog.
fn confirm_editor(app: &mut VectorcraftApp) -> bool {
    let ctx = ctx(app);
    for _ in 0..2 {
        let closed = host(app, |h| h.confirm::<HostedPdfExport>(&ctx));
        super::super::host::pump(app, &ctx);
        if closed {
            return true;
        }
    }
    false
}

#[test]
fn new_edit_and_delete_go_through_the_preset_editor() {
    let mut app = app();
    open(&mut app, Some("Press Quality")).unwrap();
    assert_eq!(manager_fields(&mut app)["selected"], "Press Quality");
    // New… opens the editor on a copy of the selected preset; its OK saves it and comes back.
    press(&mut app, ManagerAction::New);
    assert!(!manager_open(&app), "the manager makes room for the editor");
    let fields = editor_fields(&mut app);
    assert_eq!((fields["name"].clone(), fields["compatibility"].clone()), (json!("PDF Preset 1"), json!("1.6")));
    set_editor(&mut app, "name", json!("Press 1.5")).unwrap();
    set_editor(&mut app, "compatibility", json!("1.5")).unwrap();
    set_editor(&mut app, "description", json!("Mine")).unwrap();
    assert!(confirm_editor(&mut app));
    assert_eq!(manager_fields(&mut app)["selected"], "Press 1.5");
    let saved = &app.session.prefs.pdf_presets[0];
    assert_eq!((saved.settings.compatibility.id(), saved.description.as_str()), ("1.5", "Mine"));
    assert!(saved.settings.bleed.use_document, "the rest comes from Press Quality");
    // Edit… renames it; a new preset can't take a taken name.
    press(&mut app, ManagerAction::Edit);
    set_editor(&mut app, "name", json!("Press")).unwrap();
    assert!(confirm_editor(&mut app));
    assert_eq!(app.session.prefs.pdf_presets[0].name, "Press");
    press(&mut app, ManagerAction::New);
    set_editor(&mut app, "name", json!("press")).unwrap();
    assert!(!confirm_editor(&mut app));
    assert!(editor_open(&app), "stays open on a taken name");
    // Built-in presets can't be edited; Delete selects the preset above.
    assert!(open_preset(&mut app, &json!({"name": "Press Quality"})).is_err());
    open(&mut app, Some("Press")).unwrap();
    press(&mut app, ManagerAction::Delete);
    assert!(app.session.prefs.pdf_presets.is_empty());
    assert_eq!(manager_fields(&mut app)["selected"], "PDF/X-4:2010");
    let ctx = ctx(&app);
    host(&app, |h| h.confirm_by_id(&ctx, dialog_id(KEY)));
    assert!(!manager_open(&app), "Close");
}

#[test]
fn a_late_preset_import_keeps_the_reopened_managers_selection() {
    let mut app = app();
    let picker = crate::tests_picks::scripted(&mut app);
    app.run("pdf.preset.save", json!({"name": "Mine", "thumbnails": true})).unwrap();
    let exported = app.run("pdf.preset.export", json!({"names": ["Mine"]})).unwrap();
    let bytes = exported["data"].as_str().unwrap().as_bytes();

    open(&mut app, Some("PDF/X-4:2010")).unwrap();
    press(&mut app, ManagerAction::Import);
    assert_eq!(picker.requests().len(), 1, "Import requested a file");
    host(&app, |h| h.cancel_by_id(&ctx(&app), dialog_id(KEY)));
    open(&mut app, Some("Press Quality")).unwrap();
    let ctx = ctx(&app);
    picker.answer_contents(&[("mine.vcpdfpresets", bytes)]);
    crate::tests_picks::poll(&mut app, &ctx);
    frame(&mut app);
    assert!(app.session.prefs.pdf_presets.iter().any(|preset| preset.name == "Mine 2"), "the late reply still imports: {}", app.ui.status);
    assert_eq!(manager_fields(&mut app)["selected"], "Press Quality");

    press(&mut app, ManagerAction::Import);
    picker.answer_contents(&[("mine.vcpdfpresets", bytes)]);
    crate::tests_picks::poll(&mut app, &ctx);
    frame(&mut app);
    assert_eq!(manager_fields(&mut app)["selected"], "Mine 3", "the original manager selects its own import");
}

#[test]
fn import_and_export_go_through_files() {
    let dir = std::env::temp_dir().join(format!("vc-pdfpresets-ui-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let file = dir.join("mine.vcpdfpresets").to_string_lossy().to_string();
    let mut app = app();
    let picker = crate::tests_picks::scripted(&mut app);
    app.services.write = Some(Box::new(|p: &str, b: &[u8]| std::fs::write(p, b).map_err(|e| e.to_string())));
    app.run("pdf.preset.save", json!({"name": "Mine", "thumbnails": true})).unwrap();
    open(&mut app, Some("Mine")).unwrap();
    press(&mut app, ManagerAction::Export);
    // The save panel suggests the preset's name.
    let suggested = picker.requests().last().and_then(|r| r.file_name.clone()).unwrap();
    assert!(crate::io::has_dated_settings_filename(&suggested, "Mine", "vcpdfpresets"), "{suggested}");
    picker.answer_saved(&file, None);
    let ctx = ctx(&app);
    crate::tests_picks::poll(&mut app, &ctx);
    // Opening the file imports it (also how the web's picked file arrives).
    let bytes = std::fs::read(&file).unwrap();
    crate::io::open_bytes(&mut app, &file, &bytes, Some(file.clone())).unwrap();
    let names: Vec<&str> = app.session.prefs.pdf_presets.iter().map(|p| p.name.as_str()).collect();
    assert_eq!(names, ["Mine", "Mine 2"]);
    assert!(app.session.prefs.pdf_presets[1].settings.thumbnails);
    assert!(app.ui.status.contains("PDF presets"), "{}", app.ui.status);
    let _ = std::fs::remove_dir_all(dir);
}
