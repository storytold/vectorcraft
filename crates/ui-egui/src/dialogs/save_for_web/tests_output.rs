//! Output Settings over Save for Web: what it opens on, what OK and Cancel leave, and what Save then writes.

use craft::ui::dialog::{DialogId, dialog_id};
use craft::ui::patterns::form_dialogs::{HostedParamDialog, SaveForWebOptions, WebPreset, WebPresetEvent};
use egui::accesskit::Role;
use serde_json::{Value, json};

use super::output_settings::KIND;
use super::tests::{app, close, frame, host, is_open, save, set, settle};
use crate::VectorcraftApp;
use crate::dialogs::tests_screens::Window;

fn output_id() -> DialogId {
    dialog_id(KIND)
}

/// The open dialog's values; `None` while it is closed.
fn fields(app: &VectorcraftApp) -> Option<Value> {
    host(app).with(|h| h.get_mut_by_id::<HostedParamDialog>(output_id()).and_then(|d| craft::ui::dialog::StackDialog::json_fields(d)))
}

fn edit(app: &mut VectorcraftApp, key: &str, value: Value) {
    let ctx = app.ui_ctx.clone().expect("the app has a window");
    host(app).with(|h| h.set_json_field(&ctx, output_id(), key, value)).unwrap_or_else(|e| panic!("{key}: {e}"));
}

/// Save for Web on an HTML page, with Output Settings open over it.
fn opened(dir: &std::path::Path, web: bool) -> VectorcraftApp {
    let (mut app, _) = app(dir, web);
    app.run("file.saveForWeb", json!({})).unwrap();
    set(&mut app, "html", json!(true));
    set(&mut app, "outputSettingsOpen", json!(true));
    settle(&mut app);
    app
}

fn confirm(app: &mut VectorcraftApp) {
    let ctx = app.ui_ctx.clone().expect("the app has a window");
    host(app).with(|h| h.confirm_by_id(&ctx, output_id()));
    settle(app);
}

/// The remembered value of the output setting `key`.
fn remembered(app: &VectorcraftApp, key: &str) -> Value {
    app.session.last_web_settings().to_json()["outputSettings"][key].clone()
}

/// The dialog has a field for every output setting, each with the remembered value.
#[test]
fn the_dialog_opens_on_every_remembered_output_setting() {
    let dir = vectorcraft_testkit::TempDir::new("sfw-output-open");
    let (mut app, _) = app(&dir, false);
    app.run("webExport.settings", json!({"outputSettings": {"imagesFolder": "art", "indent": "tab", "backgroundColor": "#102030"}})).unwrap();
    app.run("file.saveForWeb", json!({})).unwrap();
    set(&mut app, "outputSettingsOpen", json!(true));
    settle(&mut app);
    let shown = fields(&app).expect("Output Settings is open");
    for (key, value) in app.session.last_web_settings().to_json()["outputSettings"].as_object().unwrap() {
        assert_eq!(&shown[key], value, "{key}");
    }
}

/// OK keeps the settings for the export, and Save writes the page, the names and the folder with them.
#[test]
fn ok_keeps_the_settings_save_writes_with() {
    let dir = vectorcraft_testkit::TempDir::new("sfw-output-save");
    let mut app = opened(&dir, false);
    edit(&mut app, "tagCase", json!("upper"));
    edit(&mut app, "fileName", json!("<name>-web"));
    edit(&mut app, "imagesFolder", json!("art"));
    confirm(&mut app);
    assert!(fields(&app).is_none() && is_open(&app), "OK goes back to Save for Web");
    save(&mut app);
    let page = std::fs::read_to_string(dir.join("Untitled-1.html")).unwrap();
    assert!(page.contains("<IMG src=\"art/Untitled-1-web.gif\""), "{page}");
    assert!(dir.join("art/Untitled-1-web.gif").exists());
    assert_eq!(remembered(&app, "imagesFolder"), "art", "Save keeps them remembered");
}

/// The settings OK kept stay when Save for Web is canceled; Cancel in Output Settings keeps none.
#[test]
fn cancel_leaves_the_settings_as_they_were() {
    let dir = vectorcraft_testkit::TempDir::new("sfw-output-cancel");
    let mut app = opened(&dir, false);
    edit(&mut app, "comments", json!(true));
    let ctx = app.ui_ctx.clone().unwrap();
    host(&app).with(|h| h.cancel_by_id(&ctx, output_id()));
    settle(&mut app);
    assert!(fields(&app).is_none() && is_open(&app));
    assert_eq!(remembered(&app, "comments"), false);
    set(&mut app, "outputSettingsOpen", json!(true));
    settle(&mut app);
    edit(&mut app, "comments", json!(true));
    confirm(&mut app);
    close(&mut app);
    assert_eq!(remembered(&app, "comments"), true);
}

/// A value the export cannot use keeps the dialog open, and nothing is remembered.
#[test]
fn a_refused_value_keeps_the_dialog_open() {
    let dir = vectorcraft_testkit::TempDir::new("sfw-output-refused");
    let mut app = opened(&dir, false);
    edit(&mut app, "comments", json!(true));
    edit(&mut app, "imagesFolder", json!("a/b"));
    confirm(&mut app);
    assert!(fields(&app).is_some(), "the dialog stays open");
    assert_eq!((remembered(&app, "comments"), remembered(&app, "imagesFolder")), (json!(false), json!("images")));
    edit(&mut app, "imagesFolder", json!("ab"));
    confirm(&mut app);
    assert!(fields(&app).is_none());
    assert_eq!((remembered(&app, "comments"), remembered(&app, "imagesFolder")), (json!(true), json!("ab")));
}

/// The button, the Background tab and Browse…, clicked: the picked file fills the row.
#[test]
fn browse_fills_the_background_image() {
    let dir = vectorcraft_testkit::TempDir::new("sfw-output-browse");
    let (mut app, _) = app(&dir, false);
    // GIF's color table pushes the button out of the scrolled column.
    app.run("webExport.settings", json!({"format": "png24"})).unwrap();
    app.run("file.saveForWeb", json!({})).unwrap();
    let picker = crate::tests_picks::scripted(&mut app);
    let mut window = Window::default();
    window.press(&mut app, "Output Settings…", Role::Button);
    assert!(fields(&app).is_some(), "the button opens Output Settings");
    window.press(&mut app, "Background", Role::Tab);
    window.press(&mut app, "Browse…", Role::Button);
    assert_eq!(picker.requests().len(), 1);
    let tile = dir.join("tile.png").to_string_lossy().into_owned();
    picker.answer(&[tile.as_str()]);
    let ctx = app.ui_ctx.clone().unwrap();
    crate::tests_picks::poll(&mut app, &ctx);
    frame(&mut app);
    assert_eq!(fields(&app).expect("the dialog is open")["backgroundImage"], tile.as_str());
}

/// A preset saved in Save for Web holds the output settings too, for the exports that name it.
#[test]
fn a_saved_preset_holds_the_output_settings() {
    let dir = vectorcraft_testkit::TempDir::new("sfw-output-preset");
    let mut app = opened(&dir, false);
    edit(&mut app, "imagesFolder", json!("art"));
    confirm(&mut app);
    let dialogs = host(&app);
    let saved = WebPresetEvent::Saved(WebPreset::new("Site", SaveForWebOptions::default()));
    super::update_presets(&mut app, &dialogs, vec![saved], false);
    let preset = app.session.prefs.web_export_presets.last().expect("the preset is saved");
    assert_eq!((preset.name.as_str(), preset.settings.output_settings.images_folder.as_str()), ("Site", "art"));
}

/// `ui.inspect` leaves out a page background the request may not read, remembered, in a preset and in the open dialog, and
/// `ui.dialog.set` leaves it out of the dialog it answers with.
#[test]
fn inspect_leaves_out_a_background_outside_the_read_roots() {
    use vectorcraft_engine::file_access::{AutomationRoots, confine};

    let dir = vectorcraft_testkit::TempDir::new("sfw-output-roots");
    let (inside, outside) = (dir.join("in"), dir.join("clients"));
    for folder in [&inside, &outside] {
        std::fs::create_dir_all(folder).unwrap();
        std::fs::write(folder.join("backdrop.png"), b"").unwrap();
    }
    let roots = AutomationRoots::new(&[inside.as_path()], &[]).unwrap();
    for (folder, shown) in [(&outside, 0), (&inside, 3)] {
        let (mut app, _) = app(&dir, false);
        let o = json!({"backgroundImage": folder.join("backdrop.png").to_string_lossy()});
        app.run("webExport.settings", json!({ "outputSettings": o })).unwrap();
        app.run("webExport.presets.save", json!({"name": "Tiled", "outputSettings": o})).unwrap();
        app.ui.engine_prefs = app.session.prefs.to_json();
        app.run("file.saveForWeb", json!({})).unwrap();
        set(&mut app, "outputSettingsOpen", json!(true));
        settle(&mut app);
        let inspected = confine(roots.as_ref(), || crate::testing::control_reply(&mut app, "ui.inspect", json!({})));
        assert_eq!(inspected["ok"], true, "{inspected}");
        assert_eq!(inspected.to_string().matches("backdrop.png").count(), shown);
        // A set of another field answers with the whole dialog.
        let reply = confine(roots.as_ref(), || crate::testing::control_reply(&mut app, "ui.dialog.set", json!({"field": "comments", "value": true})));
        assert_eq!((reply["ok"].clone(), reply.to_string().contains("backdrop.png")), (json!(true), shown > 0), "{reply}");
        let kept = fields(&app).expect("the dialog is open")["backgroundImage"].clone();
        assert_eq!(kept, o["backgroundImage"], "the dialog keeps the file");
        // OK of such a request keeps it as well.
        confine(roots.as_ref(), || confirm(&mut app));
        assert_eq!((remembered(&app, "comments"), remembered(&app, "backgroundImage")), (json!(true), o["backgroundImage"].clone()));
    }
}

/// The web build has no file to copy: a background given by path is one the page refers to.
#[test]
fn the_web_build_refers_to_the_background_image() {
    let dir = vectorcraft_testkit::TempDir::new("sfw-output-web");
    let mut app = opened(&dir, true);
    edit(&mut app, "backgroundImage", json!("tiles/a.png"));
    confirm(&mut app);
    assert!(fields(&app).is_none());
    assert_eq!((remembered(&app, "backgroundImage"), remembered(&app, "copyBackground")), (json!("tiles/a.png"), json!(false)));
}
