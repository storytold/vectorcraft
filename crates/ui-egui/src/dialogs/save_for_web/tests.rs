//! Save for Web (Legacy), driven through the hosted dialog and its pump as an agent drives it.

use std::cell::RefCell;
use std::rc::Rc;

use craft::ui::dialog::{DialogId, StackDialog};
use craft::ui::patterns::form_dialogs::HostedSaveForWeb;
use craft::ui::shell::WindowDialogs;
use serde_json::{Value, json};
use vectorcraft_engine::Session;

use super::*;
use crate::dialogs::tests_export::{answer_saves, save_panel};
use crate::{Services, VectorcraftApp};

pub(super) type Log = Rc<RefCell<Vec<String>>>;

/// An app with a 60×40 pt document (an ellipse), whose save panel answers `<dir>/<suggested name>`; `web`
/// downloads instead (into the log). Its window context is the one [`frame`] runs.
pub(super) fn app(dir: &std::path::Path, web: bool) -> (VectorcraftApp, Log) {
    let log = Log::default();
    let l = log.clone();
    let mut services = Services::default();
    if web {
        services.download = Some(Box::new(move |name: &str, b: &[u8]| {
            l.borrow_mut().push(format!("download {name} {}", b.len()));
            Ok(())
        }));
    }
    let mut app = crate::testing::windowed(VectorcraftApp::new(Session::new(), services));
    #[cfg(not(target_arch = "wasm32"))]
    {
        app.services.write_new = Some(crate::testing::new_file_writer());
    }
    // The files go to disk, where the tests read them back.
    app.services.write = Some(Box::new(|path: &str, bytes: &[u8]| std::fs::write(path, bytes).map_err(|e| e.to_string())));
    let dir = dir.to_path_buf();
    save_panel(&mut app, move |p| Some(dir.join(p.file_name.as_deref().unwrap_or_default()).to_string_lossy().into_owned()));
    app.run("file.new", json!({"width": 60, "height": 40})).unwrap();
    app.run("paint.setStroke", json!({"none": true})).unwrap();
    app.run("shape.ellipse", json!({"x": 5, "y": 4, "width": 30, "height": 20})).unwrap();
    app.run("paint.setFill", json!({"color": "#cc3300"})).unwrap();
    (app, log)
}

/// Two distinct export regions: 60×40 red and 32×24 blue, with no antialiased edges at the sample.
fn two_artboards(dir: &std::path::Path) -> VectorcraftApp {
    let (mut app, _) = app(dir, false);
    app.run("shape.rectangle", json!({"x": 0, "y": 0, "width": 60, "height": 40})).unwrap();
    app.run("paint.setFill", json!({"color": "#ff0000"})).unwrap();
    app.run("artboard.new", json!({"x": 100, "y": 0, "width": 32, "height": 24})).unwrap();
    app.run("shape.rectangle", json!({"x": 100, "y": 0, "width": 32, "height": 24})).unwrap();
    app.run("paint.setFill", json!({"color": "#0000ff"})).unwrap();
    app
}

pub(super) fn host(app: &VectorcraftApp) -> WindowDialogs {
    app.dialogs().expect("the app has a window")
}

pub(super) fn is_open(app: &VectorcraftApp) -> bool {
    host(app).with(|h| h.get::<HostedSaveForWeb>().is_some())
}

pub(super) fn id(app: &VectorcraftApp) -> DialogId {
    host(app).with(|h| h.get::<HostedSaveForWeb>().map(StackDialog::id)).expect("Save for Web is open")
}

/// The open dialog's values, as automation lists them.
fn fields(app: &VectorcraftApp) -> Value {
    host(app).with(|h| h.get::<HostedSaveForWeb>().and_then(StackDialog::json_fields)).expect("the dialog lists its values")
}

/// Sets the field `key` as the user editing that control would.
pub(super) fn set(app: &mut VectorcraftApp, key: &str, value: Value) {
    let ctx = app.ui_ctx.clone().expect("the app has a window");
    let id = id(app);
    host(app).with(|h| h.set_json_field(&ctx, id, key, value)).unwrap();
}

/// The dialog's options and its colour table give every setting the engine has but the output settings, which
/// [`export_of`] adds: Save and Done lose none.
#[test]
fn the_dialog_gives_every_engine_setting() {
    let engine = WebSettings { include_artboard_fill: false, ..WebSettings::default() };
    let given = settings_of(&options_of(&engine, None), &serde_json::to_value(&engine.color_table).unwrap(), None);
    let settings = engine.to_json();
    let missing: Vec<&String> = settings.as_object().unwrap().keys().filter(|key| given.get(key.as_str()).is_none()).collect();
    assert_eq!(missing, ["outputSettings"], "missing from {given}");
    assert_eq!(given["includeArtboardFill"], false, "the value is the engine's, not the dialog's default");
}

/// One frame of the host and the pump; returns what the frame asked the platform to open.
fn frame_opened(app: &mut VectorcraftApp) -> Vec<String> {
    let ctx = app.ui_ctx.clone().expect("the app has a window");
    let host = host(app);
    let mut out = ctx.run_ui(Default::default(), |ui| {
        // The app's tick sends the URLs it was asked to open, as the hosts run it before the window draws.
        app.tick(ui.ctx());
        host.with(|h| h.run(ui));
        crate::dialogs::host::pump(app, ui.ctx());
    });
    out.textures_delta.clear();
    out.platform_output
        .commands
        .iter()
        .filter_map(|c| match c {
            egui::OutputCommand::OpenUrl(o) => Some(o.url.clone()),
            _ => None,
        })
        .collect()
}

pub(super) fn frame(app: &mut VectorcraftApp) {
    frame_opened(app);
}

/// Enough frames for a request to be filed, answered and shown.
pub(super) fn settle(app: &mut VectorcraftApp) {
    for _ in 0..4 {
        frame(app);
    }
}

/// The URLs the next frame asks the platform to open.
fn opened(app: &mut VectorcraftApp) -> Vec<String> {
    frame_opened(app)
}

/// Presses Save… (the dialog asks for a path, the scripted panel answers, the dialog closes and the
/// pump writes the files).
pub(super) fn confirm(app: &mut VectorcraftApp) {
    let ctx = app.ui_ctx.clone().expect("the app has a window");
    let id = id(app);
    host(app).with(|h| h.confirm_by_id(&ctx, id));
    settle(app);
    answer_saves(app);
    settle(app);
}

pub(super) fn save(app: &mut VectorcraftApp) {
    confirm(app);
    assert!(!is_open(app), "Save closes the dialog");
}

/// Closes the dialog with Cancel.
pub(super) fn close(app: &mut VectorcraftApp) {
    let ctx = app.ui_ctx.clone().expect("the app has a window");
    let id = id(app);
    host(app).with(|h| h.cancel_by_id(&ctx, id));
    frame(app);
}

fn pixels(path: impl AsRef<std::path::Path>) -> image::RgbaImage {
    image::open(path).unwrap().to_rgba8()
}

#[test]
fn opens_on_the_artboard_tools_active_artboard_and_exports_it() {
    let mut outputs = Vec::new();
    for remembered in [false, true] {
        let dir = vectorcraft_testkit::temp_dir(if remembered { "sfw-active-remembered" } else { "sfw-active-default" });
        let mut app = two_artboards(&dir);
        if remembered {
            app.run("webExport.settings", json!({"artboard": 0, "quality": 70})).unwrap();
        }
        app.run("tool.select", json!({"tool": "artboard"})).unwrap();
        app.run("tool.setOption", json!({"key": "active", "value": 1})).unwrap();
        assert_eq!(app.view().unwrap().artboard, 1);
        app.run("file.saveForWeb", json!({})).unwrap();
        let initial = fields(&app)["artboard"].clone();
        set(&mut app, "format", json!("png24"));
        frame(&mut app);
        save(&mut app);
        let image = pixels(dir.join("Untitled-1.png"));
        outputs.push((remembered, initial, image.dimensions(), image.get_pixel(8, 8).0));
    }
    assert_eq!(outputs, [(false, json!(1), (32, 24), [0, 0, 255, 255]), (true, json!(1), (32, 24), [0, 0, 255, 255]),]);
}

#[test]
fn opens_on_the_active_artboard_with_the_selection_tool_and_exports_it() {
    for (active, size, color) in [(1, (32, 24), [0, 0, 255, 255]), (0, (60, 40), [255, 0, 0, 255])] {
        let dir = vectorcraft_testkit::temp_dir(&format!("sfw-selection-active-{active}"));
        let mut app = two_artboards(&dir);
        app.run("webExport.settings", json!({"artboard": 1 - active, "format": "png24", "quality": 73})).unwrap();
        let saved = app.session.last_web_settings().to_json();
        app.run("tool.select", json!({"tool": "selection"})).unwrap();
        app.run("view.goToArtboard", json!({"index": active})).unwrap();
        assert_eq!(app.session.tool_id(), "selection");
        assert_eq!(app.view().unwrap().artboard, active);
        app.run("file.saveForWeb", json!({})).unwrap();
        assert_eq!(fields(&app)["artboard"], json!(active));
        assert_eq!(app.session.last_web_settings().to_json(), saved, "opening does not overwrite the remembered settings");
        frame(&mut app);
        save(&mut app);
        let image = pixels(dir.join("Untitled-1.png"));
        assert_eq!(image.dimensions(), size);
        assert_eq!(image.get_pixel(8, 8).0, color);
    }
}

/// The preview and saved pixels follow the chosen artboard, including an Original refresh after a trim toggle.
#[test]
fn explicit_artboard_changes_update_the_preview_and_saved_pixels() {
    let dir = vectorcraft_testkit::temp_dir("sfw-explicit-artboard");
    let mut app = two_artboards(&dir);
    app.run("tool.select", json!({"tool": "artboard"})).unwrap();
    app.run("tool.setOption", json!({"key": "active", "value": 1})).unwrap();
    app.run("file.saveForWeb", json!({})).unwrap();
    set(&mut app, "format", json!("png24"));
    for (index, size, color) in [(0, (60, 40), [255, 0, 0, 255]), (1, (32, 24), [0, 0, 255, 255])] {
        set(&mut app, "artboard", json!(index));
        settle(&mut app);
        let render = match &app.web_export.render {
            Some((_, Ok(r))) => r.clone(),
            other => panic!("the pane pictures are rendered again for artboard {index}: {:?}", other.as_ref().map(|(k, _)| k)),
        };
        assert_eq!((render.width, render.height), (size.0, size.1), "artboard {index}");
        assert!(render.rgba.as_chunks::<4>().0.iter().all(|pixel| *pixel == color));
        // Save through the same dialog: the file holds the pixels the panes were made from.
        save(&mut app);
        let image = pixels(dir.join("Untitled-1.png"));
        assert_eq!(image.dimensions(), size);
        assert_eq!(image.as_raw(), &render.rgba);
        if index == 0 {
            app.run("file.saveForWeb", json!({})).unwrap();
        }
    }

    with_trim_inner_lobes(false, || {
        app.run("file.saveForWeb", json!({})).unwrap();
        set(&mut app, "view", json!("twoUp"));
        set(&mut app, "artboard", json!(0));
        settle(&mut app);
        assert!(!app.web_export.variants.is_empty());
        set(&mut app, "view", json!("original"));
        set(&mut app, "artboard", json!(1));
        with_trim_inner_lobes(true, || settle(&mut app));
        let (_, render) = app.web_export.render.as_ref().unwrap();
        let render = render.as_ref().unwrap();
        assert_eq!((render.width, render.height), (32, 24));
        assert!(render.rgba.as_chunks::<4>().0.iter().all(|pixel| *pixel == [0, 0, 255, 255]));
        assert_eq!(app.web_export.original.unwrap().size, egui::vec2(32.0, 24.0));
    });
}

#[test]
fn opening_uses_the_active_artboard_in_a_multiselection_and_preserves_other_settings() {
    let dir = vectorcraft_testkit::temp_dir("sfw-settings-artboard");
    let mut app = two_artboards(&dir);
    app.run("webExport.settings", json!({"preset": "JPEG, quality 50", "artboard": 0, "quality": 73, "width": 96, "metadata": "all"})).unwrap();
    let saved = app.session.last_web_settings();
    app.run("tool.select", json!({"tool": "artboard"})).unwrap();
    app.run("tool.setOption", json!({"key": "selected", "value": [1, 0]})).unwrap();
    assert_eq!(app.view().unwrap().artboard, 1);
    assert_eq!(crate::panels::artboards::picked(&app, 2), [0, 1]);
    // The remembered settings as the dialog names them, on the active artboard.
    let expected = json!({"quality": 73, "width": 96, "metadata": "all", "artboard": 1});
    app.run("file.saveForWeb", json!({})).unwrap();
    for key in ["quality", "width", "metadata", "artboard"] {
        assert_eq!(fields(&app)[key], expected[key], "{key}");
    }
    assert_eq!(app.session.last_web_settings(), saved, "opening does not overwrite the remembered settings");
    close(&mut app);
    app.run("tool.select", json!({"tool": "selection"})).unwrap();
    assert_eq!(app.view().unwrap().artboard, 1);
    app.run("file.saveForWeb", json!({})).unwrap();
    for key in ["quality", "width", "metadata", "artboard"] {
        assert_eq!(fields(&app)[key], expected[key], "Selection tool keeps {key}");
    }
    assert_eq!(app.session.last_web_settings(), saved, "opening still does not overwrite the remembered settings");
}

#[test]
fn a_remembered_artboard_missing_from_another_document_falls_back_to_its_first() {
    let dir = vectorcraft_testkit::temp_dir("sfw-other-document");
    let mut app = two_artboards(&dir);
    app.run("webExport.settings", json!({"artboard": 1, "format": "png24"})).unwrap();
    app.run("file.new", json!({"width": 20, "height": 12})).unwrap();
    app.run("shape.rectangle", json!({"x": 0, "y": 0, "width": 20, "height": 12})).unwrap();
    app.run("paint.setFill", json!({"color": "#00ff00"})).unwrap();
    app.run("file.saveForWeb", json!({})).unwrap();
    assert_eq!(fields(&app)["artboard"], json!(0));
    frame(&mut app);
    save(&mut app);
    // The file the save wrote, named after the second document.
    let written: Vec<_> =
        std::fs::read_dir(&dir).unwrap().filter_map(|e| e.ok().map(|e| e.path())).filter(|p| p.extension().is_some_and(|x| x == "png")).collect();
    assert_eq!(written.len(), 1, "{written:?}");
    let image = pixels(&written[0]);
    assert_eq!(image.dimensions(), (20, 12));
    assert_eq!(image.get_pixel(8, 8).0, [0, 255, 0, 255]);
}

#[test]
fn explicit_command_artboards_override_the_ui_active_artboard() {
    let dir = vectorcraft_testkit::temp_dir("sfw-api-artboard");
    let mut app = two_artboards(&dir);
    app.run("tool.select", json!({"tool": "artboard"})).unwrap();
    for (active, explicit, size, color) in [(0, 1, (32, 24), [0, 0, 255, 255]), (1, 0, (60, 40), [255, 0, 0, 255])] {
        app.run("tool.setOption", json!({"key": "active", "value": active})).unwrap();
        assert_eq!(app.view().unwrap().artboard, active);
        for command in ["file.saveForWeb", "document.exportForWeb"] {
            let path = dir.join("explicit.png").to_string_lossy().replace('\\', "/");
            app.run(command, json!({"format": "png24", "artboard": explicit, "path": path})).unwrap();
            let image = image::open(&path).unwrap().to_rgba8();
            assert_eq!(image.dimensions(), size, "{command}: UI active {active}, explicit {explicit}");
            assert_eq!(image.get_pixel(8, 8).0, color);
            assert!(!is_open(&app));
        }
    }
}

#[test]
fn save_remembers_and_writes_and_done_only_remembers() {
    let dir = vectorcraft_testkit::temp_dir("sfw-save");
    let (mut app, _) = app(&dir, false);
    app.run("file.saveForWeb", json!({})).unwrap();
    // A preset field loads the preset; the keys set after it win.
    set(&mut app, "preset", json!("JPEG, quality 50"));
    frame(&mut app);
    assert_eq!(fields(&app)["quality"].as_f64(), Some(50.0));
    set(&mut app, "quality", json!(70));
    save(&mut app);
    let path = dir.join("Untitled-1.jpg");
    assert!(std::fs::read(&path).unwrap().starts_with(&[0xFF, 0xD8]));
    assert_eq!(app.session.last_web_settings().quality, 70, "remembered");
    // It reopens on them; Done remembers without writing.
    app.run("file.saveForWeb", json!({})).unwrap();
    assert_eq!(fields(&app)["quality"].as_f64(), Some(70.0));
    set(&mut app, "format", json!("png24"));
    set(&mut app, "choice", json!("done"));
    confirm(&mut app);
    assert!(!is_open(&app));
    assert_eq!(app.session.last_web_settings().format, vectorcraft_engine::cmd::webexport::WebFormat::Png24);
    assert!(!dir.join("Untitled-1.png").exists());
    // Bad settings keep the dialog open, with nothing written and the reason in the status line.
    app.run("file.saveForWeb", json!({})).unwrap();
    app.web_export.table = json!({"locked": ["nope"]});
    app.status("");
    confirm(&mut app);
    assert!(is_open(&app));
    assert!(!app.ui.status.is_empty(), "the reason shows in the status line");
    assert!(!dir.join("Untitled-1.png").exists());
}

const CONTROL_VIEW: [&str; 2] = ["`view` (`original`, `optimized`, `twoUp`, `fourUp`)", "`zoom` (`fit` or a scale, 1 for 100%)"];
const CONTROL_DONE: &str = r#"ui.dialog.set {field: "choice", value: "done"}"#;

#[test]
fn the_documented_view_fields_and_done_answer_save_for_web() {
    crate::testing::assert_documented(
        "docs/control-protocol.md",
        include_str!("../../../../../docs/control-protocol.md"),
        &CONTROL_VIEW.into_iter().chain([CONTROL_DONE]).collect::<Vec<_>>(),
    );
    let dir = vectorcraft_testkit::temp_dir("sfw-documented");
    let (mut app, _) = app(&dir, false);
    app.run("file.saveForWeb", json!({})).unwrap();
    frame(&mut app);
    let send = |app: &mut VectorcraftApp, method: &str, params: Value| {
        let r = crate::testing::control_reply(app, method, params.clone());
        assert_eq!(r["ok"], true, "{method} {params} is refused: {r}");
    };
    assert_ne!(fields(&app)["view"], json!("fourUp"));
    for (field, value) in [("view", json!("fourUp")), ("zoom", json!(1)), ("format", json!("png24"))] {
        send(&mut app, "ui.dialog.set", json!({"field": field, "value": value}));
    }
    frame(&mut app);
    assert_eq!((fields(&app)["view"].clone(), fields(&app)["zoom"].as_f64()), (json!("fourUp"), Some(1.0)), "the dialog shows the view and zoom set");
    let path = dir.join("done.png");
    send(&mut app, "ui.dialog.set", json!({"field": "path", "value": path}));
    send(&mut app, "ui.dialog.set", json!({"field": "choice", "value": "done"}));
    send(&mut app, "ui.dialog.confirm", json!({}));
    settle(&mut app);
    assert!(!is_open(&app), "Done closes the dialog");
    assert_eq!(app.session.last_web_settings().format, vectorcraft_engine::cmd::webexport::WebFormat::Png24, "Done remembers the settings");
    assert!(!path.exists(), "Done writes no file at the explicit path");
    assert!(!dir.join("Untitled-1.png").exists(), "Done writes no file");
}

#[test]
fn save_for_web_download_waits_for_the_original_drawing() {
    let dir = vectorcraft_testkit::temp_dir("sfw-original-download");
    let (mut app, downloads) = app(&dir, true);
    app.run("file.saveForWeb", json!({})).unwrap();
    set(&mut app, "format", json!("png24"));
    app.run("file.new", json!({"width": 26, "height": 20, "name": "Other drawing"})).unwrap();
    app.run("shape.rectangle", json!({"x": 0, "y": 0, "width": 26, "height": 20})).unwrap();
    app.run("paint.setFill", json!({"color": "#0000ff"})).unwrap();
    confirm(&mut app);

    assert!(downloads.borrow().is_empty(), "the other drawing is never downloaded");
    assert!(is_open(&app));
    assert_eq!(fields(&app)["format"], "png24");
    app.run("document.activate", json!({"index": 0})).unwrap();
    save(&mut app);
    assert_eq!(downloads.borrow().len(), 1);
}

#[test]
fn save_for_web_does_not_write_another_drawing_when_the_picker_returns() {
    let dir = vectorcraft_testkit::temp_dir("sfw-original-picker");
    let (mut app, _) = app(&dir, false);
    app.run("file.new", json!({"width": 26, "height": 20, "name": "Other drawing"})).unwrap();
    app.run("shape.rectangle", json!({"x": 0, "y": 0, "width": 26, "height": 20})).unwrap();
    app.run("document.activate", json!({"index": 0})).unwrap();
    app.run("file.saveForWeb", json!({})).unwrap();
    set(&mut app, "format", json!("png24"));
    let ctx = app.ui_ctx.clone().unwrap();
    let dialog = id(&app);
    host(&app).with(|h| h.confirm_by_id(&ctx, dialog));
    settle(&mut app);
    app.run("document.activate", json!({"index": 1})).unwrap();
    answer_saves(&mut app);
    settle(&mut app);

    assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 0);
    assert!(is_open(&app));
    app.run("document.activate", json!({"index": 0})).unwrap();
    save(&mut app);
    assert!(dir.join("Untitled-1.png").exists());
}

#[test]
fn save_for_web_requires_a_fresh_approval_after_file_revert() {
    let dir = vectorcraft_testkit::TempDir::new("sfw-revert-output");
    let source = vectorcraft_testkit::TempDir::new("sfw-revert-drawing");
    let (mut app, _) = app(dir.as_ref(), false);
    app.services.read = Some(Box::new(|path| std::fs::read(path).map_err(|e| e.to_string())));
    let path = source.join("Source.vectorcraft");
    app.run("file.saveAs", json!({"path": path})).unwrap();
    app.run("shape.rectangle", json!({"x": 5, "y": 5, "width": 10, "height": 10})).unwrap();
    let original = app.session.active().unwrap();
    let (uid, reverts) = (original.uid, original.reverts);
    app.run("file.saveForWeb", json!({})).unwrap();
    set(&mut app, "format", json!("png24"));
    let ctx = app.ui_ctx.clone().unwrap();
    let dialog = id(&app);
    host(&app).with(|h| h.confirm_by_id(&ctx, dialog));
    settle(&mut app);

    app.run("file.revert", json!({"confirmed": true})).unwrap();
    let current = app.session.active().unwrap();
    assert_eq!((current.uid, current.reverts), (uid, reverts + 1));
    answer_saves(&mut app);
    settle(&mut app);
    assert_eq!(std::fs::read_dir(dir.as_ref()).unwrap().count(), 0);
    assert_eq!(app.ui.status, "The document was reverted. Reopen this dialog to continue.");

    close(&mut app);
    settle(&mut app);
    app.run("file.saveForWeb", json!({})).unwrap();
    set(&mut app, "format", json!("png24"));
    save(&mut app);
    let outputs: Vec<_> = std::fs::read_dir(dir.as_ref()).unwrap().map(|entry| entry.unwrap().path()).collect();
    assert_eq!(outputs.len(), 1);
    assert!(std::fs::read(&outputs[0]).unwrap().starts_with(b"\x89PNG"));
}

/// The remembered Transparency Dither reaches the file Save writes and stays remembered after Done.
#[test]
fn save_keeps_the_remembered_transparency_dither() {
    let dir = vectorcraft_testkit::temp_dir("sfw-tdither");
    let (mut app, _) = app(&dir, false);
    let mut written = vec![];
    for method in ["none", "noise"] {
        app.run("webExport.settings", json!({"format": "gif", "transparency": true, "transparencyDither": method})).unwrap();
        app.run("file.saveForWeb", json!({})).unwrap();
        save(&mut app);
        let path = dir.join("Untitled-1.gif");
        written.push(std::fs::read(&path).unwrap());
        std::fs::remove_file(&path).unwrap();
        assert_eq!(app.session.last_web_settings().transparency_dither.id(), method, "remembered");
        let expected = app.session.execute("document.exportForWeb", &json!({"format": "gif", "transparencyDither": method})).unwrap();
        assert_eq!(expected["files"][0]["dataBase64"].as_str().and_then(vectorcraft_format::base64_decode).as_ref(), written.last());
    }
    assert_ne!(written[0], written[1], "the partly transparent edge is dithered");
    app.run("file.saveForWeb", json!({})).unwrap();
    set(&mut app, "choice", json!("done"));
    confirm(&mut app);
    assert_eq!(app.session.last_web_settings().transparency_dither.id(), "noise");
}

/// The panes and the saved file show the artboard's background color, and the remembered
/// `includeArtboardFill: false` leaves it out of both.
#[test]
fn the_panes_and_the_file_follow_the_remembered_artboard_fill() {
    let dir = vectorcraft_testkit::temp_dir("sfw-artboard-fill");
    let (mut app, _) = app(&dir, false);
    app.run("artboard.setProps", json!({"index": 0, "color": "#0000ff"})).unwrap();
    for (include, corner) in [(true, [0, 0, 255, 255]), (false, [0, 0, 0, 0])] {
        app.run("webExport.settings", json!({"format": "png24", "includeArtboardFill": include})).unwrap();
        app.run("file.saveForWeb", json!({})).unwrap();
        set(&mut app, "view", json!("twoUp"));
        settle(&mut app);
        assert!(!app.web_export.variants.is_empty(), "the panes asked for their pictures");
        let (_, render) = app.web_export.render.as_ref().unwrap();
        assert_eq!(render.as_ref().unwrap().rgba[..4], corner, "panes, includeArtboardFill {include}");
        save(&mut app);
        let path = dir.join("Untitled-1.png");
        assert_eq!(pixels(&path).get_pixel(0, 0).0, corner, "file, includeArtboardFill {include}");
        std::fs::remove_file(&path).unwrap();
        assert_eq!(app.session.last_web_settings().include_artboard_fill, include, "remembered");
    }
}

/// Include Artboard Fill, under Clip to Artboard, opens on the remembered value and Done remembers
/// the one it shows. It is disabled while Clip to Artboard is off, and keeps its value.
#[test]
fn the_include_artboard_fill_checkbox_sets_the_remembered_value() {
    use craft::behavior::Mixed;

    const FILL: &str = "Include Artboard Fill";
    const CLIP: &str = "Clip to Artboard";
    let dir = vectorcraft_testkit::temp_dir("sfw-artboard-fill-checkbox");
    let (app, _) = app(&dir, false);
    let mut panel = crate::tests::panel_harness::Panel::new(app, crate::tests::picks::dialogs);
    panel.room(egui::vec2(1400.0, 1000.0));
    panel.app().run("webExport.settings", json!({"format": "png24", "includeArtboardFill": true})).unwrap();
    panel.app().run("file.saveForWeb", json!({})).unwrap();
    panel.frame();
    panel.reveal(FILL);
    assert_eq!(panel.toggled(FILL), Some(Mixed::Same(true)), "the remembered value");
    panel.click(FILL);
    assert_eq!(panel.toggled(FILL), Some(Mixed::Same(false)));
    assert_eq!(fields(&panel.app())["includeArtboardFill"], false);
    panel.click(CLIP);
    assert!(!panel.enabled(FILL), "the art's own bounds have no artboard");
    panel.click(CLIP);
    assert!(panel.enabled(FILL));
    assert_eq!(panel.toggled(FILL), Some(Mixed::Same(false)), "Clip to Artboard keeps the value");
    panel.click("Done");
    panel.frame();
    assert!(!is_open(&panel.app()), "Done closes the dialog");
    assert!(!panel.app().session.last_web_settings().include_artboard_fill, "remembered");
}

/// The Original view asks for no encodes, and its picture still follows Include Artboard Fill.
#[test]
fn the_original_view_follows_the_artboard_fill() {
    let dir = vectorcraft_testkit::temp_dir("sfw-artboard-fill-original");
    let (mut app, _) = app(&dir, false);
    app.run("artboard.setProps", json!({"index": 0, "color": "#0000ff"})).unwrap();
    app.run("webExport.settings", json!({"format": "png24", "includeArtboardFill": true})).unwrap();
    app.run("file.saveForWeb", json!({})).unwrap();
    set(&mut app, "view", json!("original"));
    settle(&mut app);
    for (include, corner) in [(false, [0, 0, 0, 0]), (true, [0, 0, 255, 255])] {
        set(&mut app, "includeArtboardFill", json!(include));
        settle(&mut app);
        let (_, render) = app.web_export.render.as_ref().unwrap();
        assert_eq!(render.as_ref().unwrap().rgba[..4], corner, "includeArtboardFill {include}");
        assert!(app.web_export.original.is_some(), "the Original pane has the new picture");
    }
}

/// A preset picked in the dialog puts its own artboard fill and transparency dither in the panes, the
/// saved file and the remembered settings: the file is the one `document.exportForWeb` writes with
/// the preset.
#[test]
fn a_picked_preset_exports_its_artboard_fill_and_transparency_dither() {
    let dir = vectorcraft_testkit::temp_dir("sfw-artboard-fill-preset");
    let (mut app, _) = app(&dir, false);
    app.run("artboard.setProps", json!({"index": 0, "color": "#0000ff"})).unwrap();
    app.run("webExport.settings", json!({"format": "gif", "transparencyDither": "none", "includeArtboardFill": true})).unwrap();
    app.run(
        "webExport.presets.save",
        json!({"name": "No fill", "transparencyDither": "diffusion", "transparencyDitherAmount": 42, "includeArtboardFill": false}),
    )
    .unwrap();
    app.run("file.saveForWeb", json!({})).unwrap();
    assert_eq!(fields(&app)["includeArtboardFill"], true, "the dialog opens on the remembered value");
    set(&mut app, "preset", json!("No fill"));
    let picked = fields(&app);
    assert_eq!(picked["includeArtboardFill"], false);
    assert_eq!(picked["transparencyDither"], "diffusion");
    assert_eq!(picked["transparencyDitherAmount"], 42);
    set(&mut app, "view", json!("twoUp"));
    settle(&mut app);
    let (_, render) = app.web_export.render.as_ref().unwrap();
    assert_eq!(render.as_ref().unwrap().rgba[..4], [0, 0, 0, 0], "the panes have no background color");
    save(&mut app);
    let written = std::fs::read(dir.join("Untitled-1.gif")).unwrap();
    let expected = app.session.execute("document.exportForWeb", &json!({"preset": "No fill"})).unwrap();
    assert_eq!(expected["files"][0]["dataBase64"].as_str().and_then(vectorcraft_format::base64_decode), Some(written));
    let remembered = app.session.last_web_settings();
    assert!(!remembered.include_artboard_fill, "remembered");
    assert_eq!((remembered.transparency_dither.id(), remembered.transparency_dither_amount), ("diffusion", 42));
}

/// A preset saved without `includeArtboardFill` includes the fill when it is picked, as it does in
/// `document.exportForWeb`, whatever the dialog holds. `ui.dialog.set` changes the value, alone or in a list.
#[test]
fn a_preset_saved_without_the_artboard_fill_setting_includes_the_fill() {
    let dir = vectorcraft_testkit::temp_dir("sfw-artboard-fill-older-preset");
    let (mut app, _) = app(&dir, false);
    app.run("artboard.setProps", json!({"index": 0, "color": "#0000ff"})).unwrap();
    app.run("webExport.settings", json!({"format": "gif", "includeArtboardFill": false})).unwrap();
    let older = serde_json::from_value(json!({"name": "Older", "settings": {"format": "png24"}})).unwrap();
    app.session.prefs.web_export_presets.push(older);
    app.run("file.saveForWeb", json!({})).unwrap();
    for (params, include) in [
        (json!({"field": "includeArtboardFill", "value": true}), true),
        (json!({"fields": [{"field": "quality", "value": 40}, {"field": "includeArtboardFill", "value": false}]}), false),
    ] {
        let reply = crate::testing::control_reply(&mut app, "ui.dialog.set", params);
        assert_eq!(reply["ok"], true, "{reply}");
        assert_eq!(fields(&app)["includeArtboardFill"], include);
    }
    set(&mut app, "preset", json!("Older"));
    assert_eq!(fields(&app)["includeArtboardFill"], true);
    settle(&mut app);
    save(&mut app);
    assert_eq!(pixels(dir.join("Untitled-1.png")).get_pixel(0, 0).0, [0, 0, 255, 255], "the file has the background color");
    assert!(app.session.last_web_settings().include_artboard_fill, "remembered");
}

/// The panes and the saved file draw pure CMYK black as Appearance of Black › Printing / Exporting
/// says. A change of that preference while the dialog is open draws the panes and the Original
/// picture again and drops the Optimize to File Size result.
#[test]
fn the_panes_and_the_file_follow_the_black_output_preference() {
    let dir = vectorcraft_testkit::temp_dir("sfw-black-output");
    let (mut app, _) = app(&dir, false);
    app.run("file.new", json!({"width": 60, "height": 40, "colorMode": "cmyk", "name": "Black"})).unwrap();
    app.run("shape.rectangle", json!({"x": 0, "y": 0, "width": 60, "height": 40})).unwrap();
    app.run("paint.setFill", json!({"color": {"c": 0, "m": 0, "y": 0, "k": 1}})).unwrap();
    app.run("webExport.settings", json!({"format": "png24"})).unwrap();
    let pane = |app: &VectorcraftApp| {
        let (_, render) = app.web_export.render.as_ref().unwrap();
        render.as_ref().unwrap().rgba[..3] == [0, 0, 0]
    };
    for (value, rich) in [("accurate", false), ("rich", true)] {
        app.run("prefs.set", json!({"key": "blackOutput", "value": value})).unwrap();
        app.run("file.saveForWeb", json!({})).unwrap();
        set(&mut app, "view", json!("twoUp"));
        settle(&mut app);
        assert_eq!(pane(&app), rich, "panes, {value}");
        save(&mut app);
        let path = dir.join("Black.png");
        assert_eq!(pixels(&path).get_pixel(30, 20).0[..3] == [0, 0, 0], rich, "file, {value}");
        std::fs::remove_file(&path).unwrap();
    }

    app.run("file.saveForWeb", json!({})).unwrap();
    set(&mut app, "view", json!("twoUp"));
    settle(&mut app);
    assert!(pane(&app));
    app.web_export.optimized = Some(json!({"art": art_key(&app)}));
    frame(&mut app);
    assert!(app.web_export.optimized.is_some(), "the result holds for the art it measured");
    app.run("prefs.set", json!({"key": "blackOutput", "value": "accurate"})).unwrap();
    frame(&mut app);
    assert!(!pane(&app), "the open dialog's panes follow the preference");
    assert!(app.web_export.original.is_some(), "the Original pane has the new picture");
    assert!(app.web_export.optimized.is_none(), "the size measured with the other black is dropped");
}

#[test]
fn html_output_with_slices_saves_the_page_and_images() {
    let dir = vectorcraft_testkit::temp_dir("sfw-html");
    let (mut app, _) = app(&dir, false);
    app.run("object.slice.create", json!({"x": 0, "y": 0, "width": 30, "height": 20})).unwrap();
    app.run("file.saveForWeb", json!({})).unwrap();
    set(&mut app, "html", json!(true));
    frame(&mut app);
    save(&mut app);
    let n = app.session.execute("slice.list", &json!({})).unwrap()["slices"].as_array().unwrap().len();
    assert!(std::fs::read_to_string(dir.join("Untitled-1.html")).unwrap().contains("images/Untitled-1_01.gif"));
    assert!(dir.join("images/Untitled-1_01.gif").exists());
    assert_eq!(std::fs::read_dir(dir.join("images")).unwrap().count(), n);
}

/// The dialog's image and slices hold the brush art of a placed file that has not been read when the
/// dialog opens, as the files Save writes do.
#[test]
fn opening_holds_the_brush_art_of_a_placed_file_not_read_yet() {
    use vectorcraft_color::{Color, Paint};
    // The file: a line drawn with a 20 pt nib, placed by its bounds, which are 1 pt wide.
    let mut file = Document::new(100.0, 100.0);
    let mut lib = vectorcraft_brush::library(&file);
    let Some(vectorcraft_brush::BrushKind::Calligraphic(nib)) = lib.iter_mut().find(|b| b.name == "3 pt. Round").map(|b| &mut b.kind) else {
        panic!("the 3 pt. Round brush")
    };
    nib.size = 20.0;
    vectorcraft_brush::store(&mut file, &lib);
    let mut look = vectorcraft_doc::Appearance::basic(Paint::None, Paint::solid(Color::BLACK), 1.0);
    look.stroke_mut().unwrap().brush = Some("3 pt. Round".into());
    let line = craft_geom::shapes::line(craft_geom::Point::new(50.0, 40.0), craft_geom::Point::new(50.0, 60.0));
    let (id, layer) = (file.alloc_id(), file.layers[0].id);
    file.insert(Some(layer), 0, vectorcraft_doc::Node::path(id, line, look)).unwrap();
    let dir = vectorcraft_testkit::TempDir::new("sfw-placed-nib");
    let path = dir.join("nib.vectorcraft");
    std::fs::write(&path, vectorcraft_format::save_file(&file)).unwrap();

    let (mut app, _) = app(&dir, false);
    app.run("file.new", json!({"width": 400, "height": 300})).unwrap();
    app.run("file.place", json!({"path": path.to_string_lossy(), "at": [200, 150], "crop": "bounding"})).unwrap();
    app.run("object.slice.create", json!({"x": 198, "y": 148, "width": 4, "height": 4})).unwrap();
    app.run("object.slice.clipToArtboard", json!({"on": false})).unwrap();
    // Placing the file read it. Preparing the document with previews only lets the read go.
    let doc = app.session.active().unwrap().doc.clone();
    drop(vectorcraft_doc::placed_document::with_previews(|| doc.with_placed_art().into_owned()));
    assert!(vectorcraft_render::encode::output_bounds(&doc).unwrap().x0 > 195.0, "only the line's box is measured");

    let natural = WebSettings { clip_to_artboard: false, ..WebSettings::default() };
    let (render, slices) = opening(&mut app, &natural);
    let (_, image) = render.unwrap();
    // The nib paints 10 pt to each side of the line, from 130 to 170 pt down.
    assert!(image.width.abs_diff(20) <= 1 && image.height.abs_diff(40) <= 1, "{} × {}", image.width, image.height);
    let covered = slices.iter().map(|s| s.rect).reduce(egui::Rect::union).unwrap();
    let nib = egui::Rect::from_min_max(egui::pos2(190.0, 130.0), egui::pos2(210.0, 170.0));
    assert!((covered.min - nib.min).length() < 1.0 && (covered.max - nib.max).length() < 1.0, "{covered:?}");
}

/// The slices the dialog opens with are those of the art in its image. While the Dimension tool waits
/// for its second point, both are made from the type laid out in the fonts now, and the open document
/// stays.
#[test]
fn opening_has_the_slices_of_type_laid_out_in_the_fonts_now_between_a_tools_clicks() {
    use vectorcraft_doc::{NodeId, NodeKind, TextKind};
    use vectorcraft_engine::ViewInfo;
    use vectorcraft_engine::tools::{PointerEvent, PointerKind};
    let dir = vectorcraft_testkit::TempDir::new("sfw-slices-fonts");
    let (mut app, _) = app(&dir, false);
    app.run("file.new", json!({"width": 600, "height": 600})).unwrap();
    let area = json!({"width": 170, "height": 40, "fit": "autoHeight"});
    let story = json!({"x": 10, "y": 10, "text": "word ".repeat(40), "size": 13, "area": area});
    let id = NodeId(app.run("text.create", story).unwrap()["id"].as_u64().unwrap());
    app.run("object.slice.create", json!({"x": 20, "y": 20, "width": 30, "height": 20})).unwrap();
    app.run("object.slice.clipToArtboard", json!({"on": false})).unwrap();
    let natural = WebSettings { clip_to_artboard: false, ..WebSettings::default() };
    let covered = |slices: &[WebSlice]| slices.iter().map(|s| s.rect).reduce(egui::Rect::union).unwrap();
    let (render, slices) = opening(&mut app, &natural);
    let (laid_out, image) = (covered(&slices), render.unwrap().1);

    let view = ViewInfo::default();
    app.session.select_tool("dimension", view).unwrap();
    for kind in [PointerKind::Down, PointerKind::Drag, PointerKind::Up] {
        app.session.pointer(&PointerEvent::new(kind, 400.0, 400.0), view).unwrap();
    }
    assert!(app.session.tool_busy(), "the first point waits for the second");
    // A frame as other fonts sized it.
    let doc = Arc::make_mut(&mut app.session.doc_mut().unwrap().doc);
    if let Some(NodeKind::Text(text)) = doc.node_mut(id).map(|node| &mut node.kind)
        && let TextKind::Area { frame } = &mut text.kind
    {
        let b = frame.bounds().unwrap();
        let sized = craft_geom::Rect::new(b.x0, b.y0, b.x1, b.y0 + 500.0);
        *frame = craft_geom::PathData::from_bezpath(&craft_geom::Shape::to_path(&sized, 0.1));
        text.cached_bounds = Some(sized);
    }
    doc.type_measured.set(0);
    let open = app.session.doc().unwrap().doc.clone();
    let bottom = vectorcraft_render::encode::slice_layout(&open).iter().map(|a| a.rect.y1).fold(0.0, f64::max);
    assert!(bottom > f64::from(laid_out.max.y) + 100.0, "the open document has the other fonts' frame: {bottom} and {laid_out:?}");

    let (render, slices) = opening(&mut app, &natural);
    let drawn = render.unwrap().1;
    assert_eq!((drawn.width, drawn.height), (image.width, image.height));
    let now = covered(&slices);
    assert!((now.min - laid_out.min).length() < 0.01 && (now.max - laid_out.max).length() < 0.01, "{now:?} is not {laid_out:?}");
    assert!(app.session.tool_busy() && Arc::ptr_eq(&app.session.doc().unwrap().doc, &open), "the open document was replaced");
}

/// A page's image that is there already, which the save panel did not ask about, is asked about
/// before anything is written: Cancel leaves it as it is and writes no page, OK writes both. The
/// explicit path is also checked before replacement.
#[test]
fn save_asks_before_replacing_the_images_beside_the_page() {
    let dir = vectorcraft_testkit::TempDir::new("sfw-replace");
    let (mut app, _) = app(&dir, false);
    app.services.exists = Some(Arc::new(|p: &str| std::path::Path::new(p).exists()));
    let (page, image) = (dir.join("Untitled-1.html"), dir.join("images/Untitled-1.gif"));
    std::fs::create_dir(dir.join("images")).unwrap();
    std::fs::write(&image, b"other art").unwrap();
    let asks_about_the_image = |app: &VectorcraftApp| {
        let files = crate::dialogs::confirm::open_replace_files(app).unwrap_or_default();
        files.iter().map(std::path::Path::new).eq([image.as_path()])
    };
    let exports = |app: &VectorcraftApp| app.session.journal.since(0).iter().filter(|(id, _)| id == "document.exportForWeb").count();
    app.run("file.saveForWeb", json!({})).unwrap();
    set(&mut app, "html", json!(true));
    frame(&mut app);
    save(&mut app);
    assert!(asks_about_the_image(&app));
    assert_eq!(std::fs::read(&image).unwrap(), b"other art", "nothing is written while it asks");
    crate::tests::picks::answer_replace(&mut app, false);
    settle(&mut app);
    assert!(!page.exists(), "Cancel writes no page");
    assert_eq!(std::fs::read(&image).unwrap(), b"other art", "Cancel keeps the image");
    assert_eq!(exports(&app), 0, "a canceled export is not journaled");
    std::fs::write(&page, b"old page").unwrap();
    let path = page.to_string_lossy().into_owned();
    let r = app.run("file.saveForWeb", json!({"path": path, "output": "html", "format": "gif"})).unwrap();
    assert_eq!(r["pending"], crate::dialogs::confirm::REPLACE_FILES, "{r}");
    let files = crate::dialogs::confirm::open_replace_files(&app).unwrap();
    assert!(files.iter().any(|f| std::path::Path::new(f) == page));
    assert!(files.iter().any(|f| std::path::Path::new(f) == image));
    crate::tests::picks::answer_replace(&mut app, true);
    settle(&mut app);
    assert!(std::fs::read_to_string(&page).unwrap().contains("images/Untitled-1.gif"), "OK writes the page");
    assert!(std::fs::read(&image).unwrap().starts_with(b"GIF89a"), "OK replaces the image");
    assert_eq!(exports(&app), 1);
}

/// A request before a window is ready must fail explicitly rather than lose its continuation.
#[test]
fn an_early_web_export_refuses_a_replacement_without_a_window() {
    for exists in [false, true] {
        let dir = vectorcraft_testkit::TempDir::new("sfw-early-request");
        let mut app = VectorcraftApp::new(Session::new(), Services::default());
        app.run("file.new", json!({})).unwrap();
        app.services.exists = Some(Arc::new(move |_| exists));
        let path = dir.join("page.gif");
        let result = app.run("file.saveForWeb", json!({"path": path.to_string_lossy(), "format": "gif"}));
        if exists {
            assert!(result.unwrap_err().contains("window is not ready"));
            assert!(!path.exists());
        } else {
            result.unwrap();
            assert!(std::fs::read(path).unwrap().starts_with(b"GIF89a"));
        }
    }
}

/// OK of the replace question writes nothing once the drawing was reverted.
#[test]
fn save_asks_again_after_file_revert() {
    let dir = vectorcraft_testkit::TempDir::new("sfw-replace-revert");
    let (mut app, _) = app(&dir, false);
    app.services.exists = Some(Arc::new(|p: &str| std::path::Path::new(p).exists()));
    let at = |name: &str| dir.join(name).to_string_lossy().into_owned();
    app.session.execute("document.save", &json!({"path": at("saved.vectorcraft")})).unwrap();
    app.run("shape.rectangle", json!({"x": 5, "y": 5, "width": 10, "height": 10})).unwrap();
    let (page, image) = (dir.join("page.html"), dir.join("images/page.gif"));
    std::fs::create_dir(dir.join("images")).unwrap();
    std::fs::write(&image, b"other art").unwrap();
    let r = app.run("file.saveForWeb", json!({"path": at("page.html"), "output": "html", "format": "gif"})).unwrap();
    assert_eq!(r["pending"], crate::dialogs::confirm::REPLACE_FILES, "{r}");
    app.run("file.revert", json!({"confirmed": true})).unwrap();
    crate::tests::picks::answer_replace(&mut app, true);
    settle(&mut app);
    assert_eq!(std::fs::read(&image).unwrap(), b"other art");
    assert!(!page.exists());
    assert_eq!(app.ui.status, "The document was reverted. Reopen this dialog to continue.");
}

#[test]
fn the_web_downloads_and_has_no_browser_preview() {
    let dir = vectorcraft_testkit::temp_dir("sfw-web");
    let (mut app, log) = app(&dir, true);
    let r = app.run("file.saveForWeb", json!({"format": "png8", "output": "html"})).unwrap();
    assert_eq!(r["files"], json!(["Untitled-1.html", "images/Untitled-1.png"]));
    let log = log.borrow().clone();
    assert!(log[0].starts_with("download Untitled-1.html ") && log[1].starts_with("download Untitled-1.png "), "{log:?}");
    assert!(app.run("file.saveForWeb.browser", json!({})).is_err());
    assert!(crate::menus::enabled(&app, "file.saveForWeb"));
    assert!(!crate::menus::enabled(&app, "file.saveForWeb.browser"), "the command palette and menus show it disabled on the web");
}

#[test]
fn preview_in_browser_stays_in_its_folder_and_is_the_persons_to_open() {
    // The document title "../..", joined from its two steps.
    let parents = ["..", ".."].join("/");
    for (title, name) in
        [("Poster", "Poster"), (parents.as_str(), "Untitled"), ("..", "Untitled"), ("a/..", "Untitled"), ("..\\x", "Untitled"), (" ", "Untitled")]
    {
        assert_eq!(preview_folders::preview_name(title), name, "{title}");
    }
    let dir = vectorcraft_testkit::temp_dir("sfw-browser-automation");
    let (mut app, _) = app(&dir, false);
    app.ui.answering_control = true;
    assert!(app.run("file.saveForWeb.browser", json!({"format": "jpg"})).unwrap_err().contains("opens another app"));
    app.ui.answering_control = false;
    assert!(opened(&mut app).is_empty());
}

#[test]
fn preview_in_browser_opens_the_page() {
    let dir = vectorcraft_testkit::temp_dir("sfw-browser");
    let (mut app, _) = app(&dir, false);
    let r = app.run("file.saveForWeb.browser", json!({"format": "jpg"})).unwrap();
    let page = r["path"].as_str().unwrap().to_string();
    assert!(page.ends_with("/Untitled-1.html"));
    assert!(std::fs::read_to_string(&page).unwrap().contains("images/Untitled-1.jpg"));
    let urls = opened(&mut app);
    assert!(urls.last().is_some_and(|u| u.starts_with("file://") && u.ends_with("Untitled-1.html")), "{urls:?}");
}

/// A preview whose export fails opens nothing and removes the folder made for it.
#[test]
fn a_failed_browser_preview_removes_its_folder() {
    let tmp = vectorcraft_testkit::temp_dir("sfw-browser-failed");
    preview_folders::TEST_TMP.set(Some(tmp.clone()));
    let (mut app, _) = app(&tmp, false);
    assert!(app.run("file.saveForWeb.browser", json!({"format": "bogus"})).is_err());
    assert!(opened(&mut app).is_empty());
    let left: Vec<_> =
        std::fs::read_dir(tmp.join("VectorCraft Save for Web")).map(|d| d.flatten().map(|e| e.file_name()).collect()).unwrap_or_default();
    assert!(left.is_empty(), "{left:?}");
}

/// Each preview has its own folder: a second one, from another app or the same one, leaves the
/// first page and its image as they were.
#[test]
fn a_later_browser_preview_leaves_an_earlier_one_alone() {
    let dir = vectorcraft_testkit::temp_dir("sfw-browser-two");
    let (mut first, _) = app(&dir, false);
    let (mut second, _) = app(&dir, false);
    let page = |r: serde_json::Value| r["path"].as_str().unwrap().to_string();
    let jpg = page(first.run("file.saveForWeb.browser", json!({"format": "jpg"})).unwrap());
    let gif = page(second.run("file.saveForWeb.browser", json!({"format": "gif"})).unwrap());
    let png = page(first.run("file.saveForWeb.browser", json!({"format": "png24"})).unwrap());
    assert!(jpg != gif && jpg != png && gif != png, "{jpg} {gif} {png}");
    let root = std::env::temp_dir().join("VectorCraft Save for Web").to_string_lossy().replace('\\', "/");
    for (page, image) in [(&jpg, "images/Untitled-1.jpg"), (&gif, "images/Untitled-1.gif"), (&png, "images/Untitled-1.png")] {
        assert!(page.starts_with(&root) && page.ends_with("/Untitled-1.html"), "{page}");
        assert!(std::fs::read_to_string(page).unwrap().contains(image), "{page}");
        let folder = std::path::Path::new(page).parent().unwrap();
        assert!(folder.join(image).exists(), "{page}");
    }
}

/// Making a preview's folder removes the preview folders in its root that are `keep` old or
/// older, and keeps younger ones.
#[test]
fn a_browser_preview_removes_old_previews() {
    let root = vectorcraft_testkit::temp_dir("sfw-browser-old").join("previews");
    let _ = std::fs::remove_dir_all(&root);
    let earlier = preview_folders::preview_folder(&root, std::time::Duration::from_secs(3600)).unwrap();
    std::fs::create_dir_all(format!("{earlier}/images")).unwrap();
    std::fs::write(format!("{earlier}/images/Untitled-1.gif"), b"GIF89a").unwrap();
    std::fs::write(root.join("Untitled-1.html"), b"<html>").unwrap();
    // The folder and the page are younger than an hour, so both stay.
    let kept = preview_folders::preview_folder(&root, std::time::Duration::from_secs(3600)).unwrap();
    assert!(std::path::Path::new(&earlier).exists() && root.join("Untitled-1.html").exists());
    // With a `keep` of zero every entry is old enough: both preview folders go, and the page, which
    // no preview made, stays beside the new folder.
    let next = preview_folders::preview_folder(&root, std::time::Duration::ZERO).unwrap();
    assert!(!std::path::Path::new(&earlier).exists() && !std::path::Path::new(&kept).exists() && root.join("Untitled-1.html").exists());
    assert!(std::path::Path::new(&next).is_dir());
    assert_eq!(std::fs::read_dir(&root).unwrap().count(), 2);
}

/// Old entries of the root that aren't preview folders stay: a file, folders whose names aren't
/// `<digits>-<digits>`, and a file with a preview folder's name.
#[test]
fn a_browser_preview_removes_only_preview_folders() {
    let root = vectorcraft_testkit::temp_dir("sfw-browser-filter").join("previews");
    let _ = std::fs::remove_dir_all(&root);
    let earlier = preview_folders::preview_folder(&root, std::time::Duration::from_secs(3600)).unwrap();
    let folders = ["notes", "12-", "-3", "12-3a", "a12-3", "12_3"];
    for name in folders {
        std::fs::create_dir(root.join(name)).unwrap();
    }
    let files = ["Untitled-1.html", "12-3"];
    for name in files {
        std::fs::write(root.join(name), b"kept").unwrap();
    }
    let next = preview_folders::preview_folder(&root, std::time::Duration::ZERO).unwrap();
    assert!(!std::path::Path::new(&earlier).exists() && std::path::Path::new(&next).is_dir());
    for name in folders {
        assert!(root.join(name).is_dir(), "{name}");
    }
    for name in files {
        assert_eq!(std::fs::read(root.join(name)).unwrap(), b"kept", "{name}");
    }
    assert_eq!(std::fs::read_dir(&root).unwrap().count(), folders.len() + files.len() + 1);
}

/// When `VectorCraft Save for Web` in the temporary folder is a file, the preview goes to a new
/// folder of its own in the temporary folder, and the file stays as it was.
#[test]
fn a_browser_preview_goes_beside_a_root_that_is_not_a_folder() {
    let tmp = vectorcraft_testkit::temp_dir("sfw-browser-file-root");
    let root = tmp.join("VectorCraft Save for Web");
    std::fs::write(&root, b"a file").unwrap();
    let keep = std::time::Duration::ZERO;
    let e = preview_folders::preview_folder(&root, keep).unwrap_err();
    assert!(e.ends_with(": it is not a folder"), "{e}");
    let dir = preview_folders::preview_folder_in(&tmp, keep).unwrap();
    let dir = std::path::Path::new(&dir);
    assert!(dir.is_dir() && dir.parent() == Some(tmp.as_path()), "{}", dir.display());
    assert!(dir.file_name().unwrap().to_string_lossy().starts_with("VectorCraft Save for Web "), "{}", dir.display());
    assert_eq!(std::fs::read(&root).unwrap(), b"a file");
}

/// The folders that previews made beside a root they couldn't use are removed once they are
/// `keep` old, both while the root still can't be used and once it can be used again; younger
/// ones and other entries stay.
#[test]
fn a_browser_preview_removes_old_folders_made_beside_the_root() {
    let tmp = vectorcraft_testkit::temp_dir("sfw-browser-beside-old");
    let root = tmp.join("VectorCraft Save for Web");
    let _ = std::fs::remove_dir_all(&root);
    std::fs::write(&root, b"a file").unwrap();
    let hour = std::time::Duration::from_secs(3600);
    let first = preview_folders::preview_folder_in(&tmp, hour).unwrap();
    let second = preview_folders::preview_folder_in(&tmp, hour).unwrap();
    assert!(std::path::Path::new(&first).is_dir() && std::path::Path::new(&second).is_dir(), "{first} {second}");
    let others = ["VectorCraft Save for Web 7-7", "VectorCraft Save for Web 7-7.html", "VectorCraft Save for Web notes"];
    std::fs::write(tmp.join(others[0]), b"kept").unwrap();
    std::fs::write(tmp.join(others[1]), b"kept").unwrap();
    std::fs::create_dir_all(tmp.join(others[2])).unwrap();
    let third = preview_folders::preview_folder_in(&tmp, std::time::Duration::ZERO).unwrap();
    assert_eq!(std::path::Path::new(&third).parent(), Some(tmp.as_path()), "{third}");
    assert!(!std::path::Path::new(&first).exists() && !std::path::Path::new(&second).exists(), "{first} {second}");
    std::fs::remove_file(&root).unwrap();
    let dir = preview_folders::preview_folder_in(&tmp, std::time::Duration::ZERO).unwrap();
    assert_eq!(std::path::Path::new(&dir).parent(), Some(root.as_path()), "{dir}");
    assert!(!std::path::Path::new(&third).exists(), "{third}");
    for name in others {
        assert!(tmp.join(name).exists(), "{name}");
    }
}

/// The unix mode bits of `path`, not following a link.
#[cfg(unix)]
fn mode(path: impl AsRef<std::path::Path>) -> u32 {
    std::os::unix::fs::MetadataExt::mode(&std::fs::symlink_metadata(path).unwrap()) & 0o777
}

/// A root and a preview folder that a preview makes are open to their owner only (0o700).
#[cfg(unix)]
#[test]
fn a_browser_preview_makes_private_folders() {
    use std::os::unix::fs::PermissionsExt;
    let tmp = vectorcraft_testkit::temp_dir("sfw-browser-private");
    let root = tmp.join("previews");
    let _ = std::fs::remove_dir_all(&root);
    let dir = preview_folders::preview_folder(&root, std::time::Duration::from_secs(3600)).unwrap();
    assert_eq!((mode(&root), mode(&dir)), (0o700, 0o700));
    // Beside a root it can't use, too.
    std::fs::set_permissions(&root, std::fs::Permissions::from_mode(0o777)).unwrap();
    let shared = tmp.join("VectorCraft Save for Web");
    let _ = std::fs::remove_dir_all(&shared);
    std::fs::rename(&root, &shared).unwrap();
    let own = preview_folders::preview_folder_in(&tmp, std::time::Duration::from_secs(3600)).unwrap();
    assert_eq!(std::path::Path::new(&own).parent(), Some(tmp.as_path()), "{own}");
    assert_eq!(mode(&own), 0o700);
}

/// A root that is a link is refused: nothing in the folder it points to is removed or added, and
/// the preview goes to a new folder of its own in the temporary folder.
#[cfg(unix)]
#[test]
fn a_browser_preview_refuses_a_linked_root() {
    use std::os::unix::fs::symlink;
    let tmp = vectorcraft_testkit::temp_dir("sfw-browser-linked-root");
    let elsewhere = tmp.join("elsewhere");
    std::fs::create_dir_all(elsewhere.join("5-1")).unwrap();
    let root = tmp.join("VectorCraft Save for Web");
    let _ = std::fs::remove_file(&root);
    symlink(&elsewhere, &root).unwrap();
    let keep = std::time::Duration::ZERO;
    let e = preview_folders::preview_folder(&root, keep).unwrap_err();
    assert!(e.ends_with(": it is a link"), "{e}");
    let dir = preview_folders::preview_folder_in(&tmp, keep).unwrap();
    assert_eq!(std::path::Path::new(&dir).parent(), Some(tmp.as_path()));
    let left: Vec<String> = std::fs::read_dir(&elsewhere).unwrap().map(|e| e.unwrap().file_name().to_string_lossy().into_owned()).collect();
    assert_eq!(left, ["5-1"]);
}

/// A root that users other than its owner can write to is refused, and the old preview folder in
/// it stays.
#[cfg(unix)]
#[test]
fn a_browser_preview_refuses_a_root_others_can_write_to() {
    use std::os::unix::fs::PermissionsExt;
    let root = vectorcraft_testkit::temp_dir("sfw-browser-shared-root").join("previews");
    let keep = std::time::Duration::ZERO;
    for bits in [0o777, 0o770, 0o703] {
        let _ = std::fs::remove_dir_all(&root);
        let earlier = preview_folders::preview_folder(&root, keep).unwrap();
        std::fs::set_permissions(&root, std::fs::Permissions::from_mode(bits)).unwrap();
        let e = preview_folders::preview_folder(&root, keep).unwrap_err();
        assert!(e.ends_with(": other users can write to it"), "{bits:o}: {e}");
        assert!(std::path::Path::new(&earlier).is_dir(), "{bits:o}");
        assert_eq!(std::fs::read_dir(&root).unwrap().count(), 1, "{bits:o}");
    }
}

/// An old link named like a preview folder stays, and so does the folder it points to, with what
/// it holds.
#[cfg(unix)]
#[test]
fn a_browser_preview_leaves_a_link_named_like_a_preview_folder() {
    use std::os::unix::fs::symlink;
    let tmp = vectorcraft_testkit::temp_dir("sfw-browser-link-entry");
    let root = tmp.join("previews");
    let _ = std::fs::remove_dir_all(&root);
    let outside = tmp.join("outside");
    std::fs::create_dir_all(&outside).unwrap();
    std::fs::write(outside.join("page.html"), b"kept").unwrap();
    preview_folders::preview_folder(&root, std::time::Duration::from_secs(3600)).unwrap();
    symlink(&outside, root.join("9-9")).unwrap();
    preview_folders::preview_folder(&root, std::time::Duration::ZERO).unwrap();
    assert!(std::fs::symlink_metadata(root.join("9-9")).unwrap().file_type().is_symlink());
    assert_eq!(std::fs::read(outside.join("page.html")).unwrap(), b"kept");
}

/// A root and a preview folder that another user owns are refused and left alone. Only root can
/// give a folder to another user, so the test skips itself for other users.
#[cfg(unix)]
#[test]
fn a_browser_preview_leaves_what_another_user_owns() {
    let root = vectorcraft_testkit::temp_dir("sfw-browser-other-user").join("previews");
    let _ = std::fs::remove_dir_all(&root);
    let keep = std::time::Duration::ZERO;
    let theirs = preview_folders::preview_folder(&root, keep).unwrap();
    let other = std::os::unix::fs::MetadataExt::uid(&std::fs::metadata(&root).unwrap()) + 1;
    if std::os::unix::fs::chown(&theirs, Some(other), None).is_err() {
        eprintln!("skipped: only root can give a folder to another user");
        return;
    }
    preview_folders::preview_folder(&root, keep).unwrap();
    assert!(std::path::Path::new(&theirs).is_dir());
    std::os::unix::fs::chown(&root, Some(other), None).unwrap();
    let e = preview_folders::preview_folder(&root, keep).unwrap_err();
    assert!(e.ends_with(": it belongs to another user"), "{e}");
}

/// A folder that an earlier process with the same id left, younger than `keep`, is not reused:
/// the preview makes a new, empty one.
#[test]
fn a_browser_preview_skips_a_folder_an_earlier_process_left() {
    let root = vectorcraft_testkit::temp_dir("sfw-browser-reused").join("previews");
    let _ = std::fs::remove_dir_all(&root);
    let keep = std::time::Duration::from_secs(3600);
    let earlier = preview_folders::preview_folder(&root, keep).unwrap();
    let count: u64 = earlier.rsplit('-').next().unwrap().parse().unwrap();
    // The next 200 names, as an earlier process with the same id would have left them.
    for n in count + 1..=count + 200 {
        let left = root.join(format!("{}-{n}", std::process::id()));
        std::fs::create_dir_all(left.join("images")).unwrap();
        std::fs::write(left.join("Untitled-1.html"), b"<html>").unwrap();
    }
    let next = preview_folders::preview_folder(&root, keep).unwrap();
    assert_ne!(next, earlier);
    assert_eq!(std::fs::read_dir(&next).unwrap().count(), 0, "{next}");
    assert_eq!(std::fs::read_dir(&root).unwrap().count(), 202);
}

/// Save for Web reports a missing image when saving, previewing in the browser or optimizing.
#[test]
fn saving_says_in_the_status_bar_when_an_image_could_not_be_decoded() {
    const NOTE: &str = "with 1 note: an image couldn't be decoded and is missing from the picture";
    // A PNG whose header reads but whose pixel data is cut short: the renderer draws nothing for it.
    let mut png = Vec::new();
    {
        let __dyn: image::DynamicImage = (image::RgbaImage::from_pixel(64, 32, image::Rgba([200, 30, 30, 255]))).into();
        let (__w, __h) = (__dyn.width(), __dyn.height());
        let (__layout, __sample, __raw) = match __dyn {
            image::DynamicImage::ImageLuma8(b) => (craft_image_codecs::ChannelLayout::Gray, craft_image_codecs::SampleType::U8, b.into_raw()),
            image::DynamicImage::ImageLumaA8(b) => (craft_image_codecs::ChannelLayout::GrayA, craft_image_codecs::SampleType::U8, b.into_raw()),
            image::DynamicImage::ImageRgb8(b) => (craft_image_codecs::ChannelLayout::Rgb, craft_image_codecs::SampleType::U8, b.into_raw()),
            image::DynamicImage::ImageRgba8(b) => (craft_image_codecs::ChannelLayout::Rgba, craft_image_codecs::SampleType::U8, b.into_raw()),
            image::DynamicImage::ImageLuma16(b) => (
                craft_image_codecs::ChannelLayout::Gray,
                craft_image_codecs::SampleType::U16,
                b.into_raw().into_iter().flat_map(|s| s.to_ne_bytes()).collect(),
            ),
            image::DynamicImage::ImageLumaA16(b) => (
                craft_image_codecs::ChannelLayout::GrayA,
                craft_image_codecs::SampleType::U16,
                b.into_raw().into_iter().flat_map(|s| s.to_ne_bytes()).collect(),
            ),
            image::DynamicImage::ImageRgb16(b) => (
                craft_image_codecs::ChannelLayout::Rgb,
                craft_image_codecs::SampleType::U16,
                b.into_raw().into_iter().flat_map(|s| s.to_ne_bytes()).collect(),
            ),
            image::DynamicImage::ImageRgba16(b) => (
                craft_image_codecs::ChannelLayout::Rgba,
                craft_image_codecs::SampleType::U16,
                b.into_raw().into_iter().flat_map(|s| s.to_ne_bytes()).collect(),
            ),
            other => (craft_image_codecs::ChannelLayout::Rgba, craft_image_codecs::SampleType::U8, other.into_rgba8().into_raw()),
        };
        let __cimg = craft_image_codecs::Image::from_raw(__w, __h, __layout, __sample, __raw).unwrap();
        craft_image_codecs::encode(&__cimg, craft_image_codecs::Format::Png, &craft_image_codecs::EncodeOptions::default())
            .map(|__b| png.extend_from_slice(&__b))
    }
    .unwrap();
    let place = |app: &mut VectorcraftApp| vectorcraft_testkit::fixtures::place_cut_png(&mut app.session, &png, json!({"at": [30, 20]}));
    let dir = vectorcraft_testkit::temp_dir("sfw-undecoded");
    let (mut desktop, _) = app(&dir, false);
    desktop.run("file.saveForWeb", json!({"format": "png24"})).unwrap();
    // The save panel answers on the next poll.
    answer_saves(&mut desktop);
    // The path is last: a note would follow it.
    assert!(desktop.ui.status.starts_with("Saved ") && desktop.ui.status.ends_with(".png"), "{}", desktop.ui.status);
    place(&mut desktop);
    for p in [json!({"format": "png24"}), json!({"format": "jpg", "output": "html"})] {
        desktop.status("");
        desktop.run("file.saveForWeb", p.clone()).unwrap();
        answer_saves(&mut desktop);
        assert!(desktop.ui.status.starts_with("Saved ") && desktop.ui.status.ends_with(NOTE), "{p}: {}", desktop.ui.status);
    }
    desktop.status("");
    desktop.run("file.saveForWeb.browser", json!({"format": "gif"})).unwrap();
    assert!(desktop.ui.status.ends_with(NOTE), "Preview in Browser: {}", desktop.ui.status);
    let warning = NOTE.strip_prefix("with 1 note: ").unwrap();
    desktop.run("file.saveForWeb", json!({})).unwrap();
    settle(&mut desktop);
    set(&mut desktop, "optimizeOpen", json!(true));
    settle(&mut desktop);
    desktop.status("");
    set(&mut desktop, "optimizeK", json!(64));
    set(&mut desktop, "optimizeGo", json!(true));
    settle(&mut desktop);
    assert!(desktop.web_export.optimized.is_some());
    assert_eq!(desktop.ui.status, warning);
    assert_eq!(desktop.ui.status_notes.as_ref().unwrap().1.as_slice(), &[warning]);
    let (mut web, _) = app(&dir, true);
    place(&mut web);
    web.run("file.saveForWeb", json!({"format": "png8"})).unwrap();
    assert!(web.ui.status.ends_with(NOTE), "download: {}", web.ui.status);
}

/// The bytes of the `document.exportForWeb.preview` encode of `params`.
fn encoded_bytes(app: &mut VectorcraftApp, params: Value) -> u64 {
    app.session.execute("document.exportForWeb.preview", &params).unwrap()["bytes"].as_u64().unwrap()
}

#[test]
fn optimize_to_file_size_takes_the_settings_that_fit() {
    let dir = vectorcraft_testkit::temp_dir("sfw-optimize");
    let (mut app, _) = app(&dir, false);
    app.run("file.saveForWeb", json!({})).unwrap();
    set(&mut app, "format", json!("jpeg"));
    set(&mut app, "quality", json!(100));
    settle(&mut app);
    let full = encoded_bytes(&mut app, json!({"format": "jpg", "quality": 100}));
    set(&mut app, "optimizeOpen", json!(true));
    settle(&mut app);
    // A size of 0 is refused: the settings and the rows stay.
    let start = fields(&app)["optimizeK"].as_f64();
    let ctx = app.ui_ctx.clone().expect("the app has a window");
    let dialog = id(&app);
    assert!(host(&app).with(|h| h.set_json_field(&ctx, dialog, "optimizeK", json!(0))).is_err());
    set(&mut app, "optimizeStart", json!("current"));
    settle(&mut app);
    assert_eq!(fields(&app)["quality"].as_f64(), Some(100.0));
    assert_eq!(fields(&app)["optimizeK"].as_f64(), start);
    assert!(app.web_export.optimized.is_none());
    // OK takes the settings found and closes the rows.
    set(&mut app, "optimizeK", json!(full as f64 * 0.8 / 1024.0));
    set(&mut app, "optimizeGo", json!(true));
    settle(&mut app);
    let found = app.web_export.optimized.clone().expect("the search ran");
    assert_eq!(found["achieved"], json!(true), "{found}");
    let quality = fields(&app)["quality"].as_u64().unwrap();
    assert!(quality < 100, "{found}");
    assert!(fields(&app).get("optimizeK").is_none(), "the rows closed");
    assert!(optimized_result(&app.web_export.optimized, &art_key(&app)).is_some());
    // Save writes the size found.
    save(&mut app);
    let written = std::fs::read(dir.join("Untitled-1.jpg")).unwrap();
    assert_eq!(written.len() as u64, found["bytes"].as_u64().unwrap());
    assert!(written.len() as u64 <= found["targetBytes"].as_u64().unwrap());
    assert_eq!(app.session.last_web_settings().quality as u64, quality);
    // The result drops when the art it measured changes: a new shape, a cleared selection (which
    // decides the slices Save writes, and leaves the revision as it is) or a selected slice.
    let plant = |app: &mut VectorcraftApp| {
        let mut current = found.clone();
        current["art"] = json!(art_key(app));
        app.web_export.optimized = Some(current);
        frame(app);
        assert!(app.web_export.optimized.is_some(), "the result holds for the art it measured");
    };
    app.run("file.saveForWeb", json!({})).unwrap();
    plant(&mut app);
    app.run("shape.rectangle", json!({"x": 0, "y": 0, "width": 5, "height": 5})).unwrap();
    frame(&mut app);
    assert!(app.web_export.optimized.is_none(), "a new shape drops it");
    plant(&mut app);
    let st = app.session.active_mut().unwrap();
    assert!(!st.selection.objects.is_empty());
    st.selection.objects.clear();
    frame(&mut app);
    assert!(app.web_export.optimized.is_none(), "a cleared selection drops it");
    plant(&mut app);
    let st = app.session.active_mut().unwrap();
    let any = st.doc.layers[0].id;
    st.selection.slices.push(any);
    frame(&mut app);
    assert!(app.web_export.optimized.is_none(), "a selected slice drops it");
}

#[test]
fn optimize_to_file_size_starts_at_the_size_of_the_slices_files() {
    let dir = vectorcraft_testkit::temp_dir("sfw-optimize-slices");
    let (mut app, _) = app(&dir, false);
    app.run("object.slice.create", json!({"x": 0, "y": 0, "width": 30, "height": 20})).unwrap();
    app.run("file.saveForWeb", json!({})).unwrap();
    set(&mut app, "format", json!("png24"));
    settle(&mut app);
    let slices = app.session.execute("webExport.optimizeToFileSize", &json!({"format": "png24", "desiredK": 1048576})).unwrap();
    let whole = encoded_bytes(&mut app, json!({"format": "png24"}));
    let b = slices["bytes"].as_u64().unwrap();
    assert_ne!(b, whole, "{slices}");
    set(&mut app, "optimizeOpen", json!(true));
    settle(&mut app);
    let f = fields(&app);
    // The size asked for holds the files measured, and is not the whole image's.
    let bytes = f["optimizeK"].as_f64().unwrap() * 1024.0;
    assert!(bytes >= b as f64 && bytes < b as f64 + 2.0, "{bytes} for {b}");
    assert!((bytes - whole as f64).abs() > 1.0);
    assert_eq!(f["optimizeUse"], json!("allSlices"));
}

#[test]
fn optimize_to_file_size_starts_at_the_size_of_the_art_as_it_is_now() {
    let dir = vectorcraft_testkit::temp_dir("sfw-optimize-revision");
    let (mut app, _) = app(&dir, false);
    app.run("file.saveForWeb", json!({})).unwrap();
    set(&mut app, "format", json!("png24"));
    settle(&mut app);
    let before = encoded_bytes(&mut app, json!({"format": "png24"}));
    // The art changes after the panes were drawn and before the button's click is handled.
    app.run("shape.rectangle", json!({"x": 0, "y": 0, "width": 60, "height": 40})).unwrap();
    app.run("paint.setFill", json!({"color": "#3366ff"})).unwrap();
    let after = encoded_bytes(&mut app, json!({"format": "png24"}));
    assert_ne!(before, after);
    set(&mut app, "optimizeOpen", json!(true));
    settle(&mut app);
    let bytes = fields(&app)["optimizeK"].as_f64().unwrap() * 1024.0;
    assert!(bytes >= after as f64 && bytes < after as f64 + 2.0, "{bytes} for {after}");
}

/// `file.saveForWeb` without settings opens the dialog whose `key` its params text names, as `ui.inspect` lists it.
#[test]
fn params_text_names_the_dialog_key_ui_inspect_lists() {
    const COMMAND: &str = "file.saveForWeb";
    let doc = crate::menus::UI_COMMANDS.iter().find(|c| c.0 == COMMAND).expect("registered").3;
    let dir = vectorcraft_testkit::temp_dir("sfw-dialog-key");
    let (mut app, _) = app(&dir, false);
    app.run(COMMAND, json!({})).unwrap();
    let ctx = app.ui_ctx.clone().unwrap();
    let ui = crate::control::inspect(&app, &ctx);
    let key = ui["dialogs"].as_array().and_then(|d| d.last()).and_then(|d| d["key"].as_str()).expect("a dialog with a key");
    assert_eq!(key, "save-for-web");
    assert!(doc.contains(&format!("dialog `{key}`")), "{COMMAND} opens `{key}`, which its params text does not name");
}

/// Picker approval covers an existing page, while image approval never approves a newly created page.
#[test]
fn a_picked_page_appearing_during_confirmation_is_checked() {
    for (existing, outcome) in [(false, "cancel"), (false, "accept"), (false, "fail"), (true, "accept")] {
        let dir = vectorcraft_testkit::TempDir::new("sfw-picked-late-page");
        let (mut app, _) = app(&dir, false);
        let picker = crate::tests::picks::scripted(&mut app);
        app.services.exists = Some(Arc::new(|p: &str| std::path::Path::new(p).exists()));
        let (page, image) = (dir.join("page.html"), dir.join("images/page.gif"));
        std::fs::create_dir(dir.join("images")).unwrap();
        std::fs::write(&image, b"other art").unwrap();
        if existing {
            std::fs::write(&page, b"old page").unwrap();
        }
        let r = app.run("file.saveForWeb", json!({"output": "html", "format": "gif"})).unwrap();
        assert_eq!(r["pending"], "fileDialog");
        picker.answer_saved(&page.to_string_lossy(), None);
        let ctx = app.ui_ctx.clone().unwrap();
        crate::tests::picks::poll(&mut app, &ctx);
        let asked = crate::dialogs::confirm::open_replace_files(&app).unwrap();
        assert_eq!(asked.len(), 1);
        assert!(asked.iter().any(|p| std::path::Path::new(p) == image));
        assert!(!asked.iter().any(|p| std::path::Path::new(p) == page));
        if !existing {
            std::fs::write(&page, b"late page").unwrap();
        }
        crate::tests::picks::answer_replace(&mut app, true);
        if !existing {
            assert_eq!(std::fs::read(&page).unwrap(), b"late page");
            assert_eq!(std::fs::read(&image).unwrap(), b"other art");
            assert!(crate::dialogs::confirm::open_replace_files(&app).unwrap().iter().map(std::path::Path::new).eq([page.as_path()]));
            if outcome == "fail" {
                std::fs::remove_file(&page).unwrap();
                std::fs::create_dir(&page).unwrap();
                app.services.write = Some(Box::new(|_, _| Err("page write refused".into())));
            }
            crate::tests::picks::answer_replace(&mut app, outcome != "cancel");
        }
        if outcome == "accept" {
            assert!(std::fs::read_to_string(&page).unwrap().contains("images/page.gif"));
            assert!(std::fs::read(&image).unwrap().starts_with(b"GIF89a"));
        } else {
            assert_eq!(std::fs::read(&image).unwrap(), b"other art");
            if outcome == "cancel" {
                assert_eq!(std::fs::read(&page).unwrap(), b"late page");
            } else {
                assert!(app.ui.status.contains("page write refused"), "{}", app.ui.status);
            }
        }
    }
}

/// A companion arriving during commit pauses without replacing it or rewriting the page on OK.
#[test]
fn web_exports_resume_the_retained_companion_after_a_commit_collision() {
    for outcome in ["accept", "cancel", "fail"] {
        let dir = vectorcraft_testkit::TempDir::new("web-commit-collision");
        let (mut app, _) = app(&dir, false);
        let page = dir.join("page.html");
        let image = dir.join("images/page.gif");
        app.services.exists = Some(Arc::new(|p| std::path::Path::new(p).exists()));
        let create = app.services.write_new.clone().unwrap();
        app.services.write_new = Some(Arc::new(move |path, bytes| {
            if path.ends_with("page.gif") {
                std::fs::write(path, b"late image").map_err(|e| e.to_string())?;
                return Ok(false);
            }
            create(path, bytes)
        }));
        let r = app.run("file.saveForWeb", json!({"path": page, "output": "html", "format": "gif"})).unwrap();
        assert_eq!(r["pending"], "replaceFiles");
        assert!(std::fs::read_to_string(&page).unwrap().contains("images/page.gif"));
        assert_eq!(std::fs::read(&image).unwrap(), b"late image");
        std::fs::write(&page, b"completed page changed").unwrap();
        app.run("edit.clear", json!({})).unwrap();
        if outcome == "fail" {
            app.services.write = Some(Box::new(|_, _| Err("companion write refused".into())));
        }
        crate::tests::picks::answer_replace(&mut app, outcome != "cancel");
        assert_eq!(std::fs::read(&page).unwrap(), b"completed page changed");
        if outcome == "accept" {
            assert!(std::fs::read(&image).unwrap().starts_with(b"GIF89a"));
        } else {
            assert_eq!(std::fs::read(&image).unwrap(), b"late image");
            if outcome == "fail" {
                assert!(app.ui.status.contains("companion write refused"));
            }
        }
    }
}

/// Only a native save-panel answer exempts the selected page; setting path alone grants no approval.
#[test]
fn the_hosted_web_dialog_keeps_only_native_panel_approval() {
    for (picked, fails) in [(false, false), (true, false), (true, true)] {
        let dir = vectorcraft_testkit::TempDir::new("web-hosted-approval");
        let (mut app, _) = app(&dir, false);
        let page = dir.join("Untitled-1.html");
        std::fs::write(&page, b"old page").unwrap();
        let selected = page.clone();
        save_panel(&mut app, move |_| Some(selected.to_string_lossy().into_owned()));
        app.services.exists = Some(Arc::new(|p| std::path::Path::new(p).exists()));
        app.run("file.saveForWeb", json!({})).unwrap();
        set(&mut app, "html", json!(true));
        if !picked {
            set(&mut app, "path", json!(page));
        }
        if fails {
            app.services.write = Some(Box::new(|_, _| Err("native page write refused".into())));
        }
        save(&mut app);
        if fails {
            assert!(crate::dialogs::confirm::open_replace_files(&app).is_none());
            assert_eq!(std::fs::read(&page).unwrap(), b"old page");
            assert!(app.ui.status.contains("native page write refused"), "{}", app.ui.status);
        } else if picked {
            assert!(crate::dialogs::confirm::open_replace_files(&app).is_none());
            assert!(std::fs::read_to_string(&page).unwrap().contains("images/Untitled-1.gif"));
        } else {
            assert_eq!(std::fs::read(&page).unwrap(), b"old page");
            assert!(crate::dialogs::confirm::open_replace_files(&app).unwrap().iter().map(std::path::Path::new).eq([page.as_path()]));
            crate::tests::picks::answer_replace(&mut app, false);
            assert_eq!(std::fs::read(&page).unwrap(), b"old page");
        }
    }
}
