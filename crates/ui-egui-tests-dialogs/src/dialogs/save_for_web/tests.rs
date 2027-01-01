//! Save for Web (Legacy), driven through the hosted dialog and its pump as an agent drives it.

use std::cell::RefCell;
use std::rc::Rc;
use vectorcraft_ui_egui::testing::steps::AppSteps;

use craft::host::PickKind;
use craft::ui::dialog::{DialogId, StackDialog};
use craft::ui::patterns::form_dialogs::HostedSaveForWeb;
use craft::ui::shell::WindowDialogs;
use serde_json::{Value, json};
use vectorcraft_engine::Session;

use super::*;
use crate::dialogs::tests_export::{answer_saves, save_panel};
use crate::{Services, VectorcraftApp};

include!("../../../../ui-egui/src/tests/support/dialogs/save_for_web/tests.rs");

/// Closes the dialog with Cancel.
pub(super) fn close(app: &mut VectorcraftApp) {
    let ctx = app.ui_ctx().clone().expect("the app has a window");
    let id = id(app);
    host(app).with(|h| h.cancel_by_id(&ctx, id));
    frame(app);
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
    let ctx = app.ui_ctx().clone().unwrap();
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
    let ctx = app.ui_ctx().clone().unwrap();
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

/// In a drawing whose working space is wider than sRGB, the dialog shows the matte that the file gets. Save keeps the
/// text of a matte that nobody edits. The file gets another matte as it was set, to the nearest of the 256 steps a
/// channel that the setting's `#rrggbb` has.
#[test]
fn the_file_gets_the_matte_that_the_dialog_shows() {
    use vectorcraft_color::{Color, cms};

    if !crate::testing::in_own_process("dialogs::save_for_web::tests::the_file_gets_the_matte_that_the_dialog_shows") {
        return;
    }
    let dir = vectorcraft_testkit::temp_dir("sfw-matte-space");
    let (mut app, _) = app(&dir, false);
    app.run("edit.assignProfile", json!({"rgb": cms::DISPLAY_P3})).unwrap();
    app.run("webExport.settings", json!({"format": "png24", "transparency": false, "matte": "#2a7b9d"})).unwrap();
    let mut saved = |matte: Option<[u8; 3]>| {
        app.run("file.saveForWeb", json!({})).unwrap();
        let shown = fields(&app)["matte"].clone();
        if let Some(matte) = matte {
            set(&mut app, "matte", json!(matte));
        }
        frame(&mut app);
        save(&mut app);
        let path = dir.join("Untitled-1.png");
        let [r, g, b, _] = pixels(&path).get_pixel(0, 0).0;
        std::fs::remove_file(&path).unwrap();
        (shown, [r, g, b], app.session.last_web_settings().matte)
    };
    let [r, g, b, _] = Color::from_hex("#2a7b9d").unwrap().to_rgba8(1.0);
    assert_ne!([r, g, b], [0x2a, 0x7b, 0x9d], "the stored numbers are not the numbers of the color on screen");
    assert_eq!(saved(None), (json!([r, g, b]), [r, g, b], "#2a7b9d".to_owned()));
    let (_, [r, g, b], text) = saved(Some([0x33, 0x66, 0x99]));
    let apart = r.abs_diff(0x33).max(g.abs_diff(0x66)).max(b.abs_diff(0x99));
    assert!(apart <= 2, "the file has {r}, {g}, {b} for {text}");

    app.run("webExport.settings", json!({"matte": "#2a7b9d"})).unwrap();
    app.run("file.saveForWeb", json!({})).unwrap();
    set(&mut app, "optimizeOpen", json!(true));
    settle(&mut app);
    set(&mut app, "optimizeStart", json!("auto"));
    set(&mut app, "optimizeK", json!(64));
    set(&mut app, "optimizeGo", json!(true));
    settle(&mut app);
    let optimized = fields(&app);
    assert!(optimized.get("optimizeK").is_none(), "the optimizer closed");
    assert_ne!(optimized["format"], "png24", "the dialog took the settings found");
    set(&mut app, "choice", json!("done"));
    confirm(&mut app);
    assert_eq!(app.session.last_web_settings().matte, "#2a7b9d");

    app.run("webExport.settings", json!({"format": "png24", "transparency": false})).unwrap();
    app.run("file.saveForWeb", json!({})).unwrap();
    app.run("edit.assignProfile", json!({"rgb": cms::SRGB})).unwrap();
    let shown = fields(&app)["matte"].clone();
    assert_ne!(shown, json!([0x2a, 0x7b, 0x9d]));
    save(&mut app);
    let [r, g, b, _] = pixels(dir.join("Untitled-1.png")).get_pixel(0, 0).0;
    assert_eq!(json!([r, g, b]), shown);
}

/// Done remembers the matte of the picked preset, also when the matte that the dialog had before looks the same on
/// screen, as two greens outside sRGB do.
#[test]
fn a_picked_preset_brings_its_own_matte() {
    use vectorcraft_color::{Color, cms};

    const GREENS: [&str; 2] = ["#00ff00", "#00fc00"];
    if !crate::testing::in_own_process("dialogs::save_for_web::tests::a_picked_preset_brings_its_own_matte") {
        return;
    }
    let dir = vectorcraft_testkit::temp_dir("sfw-matte-presets");
    let (mut app, _) = app(&dir, false);
    app.run("edit.assignProfile", json!({"rgb": cms::DISPLAY_P3})).unwrap();
    let [first, second] = GREENS.map(|green| Color::from_hex(green).unwrap().to_rgba8(1.0));
    assert_eq!(first, second, "the same color on screen");
    for green in GREENS {
        app.run("webExport.presets.save", json!({"name": green, "format": "png24", "matte": green})).unwrap();
    }
    for green in GREENS {
        app.run("file.saveForWeb", json!({})).unwrap();
        set(&mut app, "preset", json!(green));
        settle(&mut app);
        set(&mut app, "choice", json!("done"));
        confirm(&mut app);
        assert_eq!(app.session.last_web_settings().matte, green);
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

/// A document with slices opens on All Slices, whichever of all slices and one image is remembered, and saves a file
/// for each slice. All User Slices saves the slices that were made and leaves out the ones that fill the rest of the
/// artboard.
#[test]
fn a_document_with_slices_saves_a_file_for_each_slice() {
    for (tag, remembered, picked) in [
        ("all", None, Some("all")),
        ("opened", None, None),
        ("one-image", Some("none"), None),
        ("user", None, Some("user")),
        ("user-remembered", Some("user"), None),
    ] {
        let dir = vectorcraft_testkit::TempDir::new(&format!("sfw-slices-{tag}"));
        let (mut app, _) = app(dir.as_ref(), false);
        app.run("object.slice.create", json!({"x": 0, "y": 0, "width": 30, "height": 20})).unwrap();
        if let Some(slices) = remembered {
            app.run("webExport.settings", json!({"slices": slices})).unwrap();
        }
        app.run("file.saveForWeb", json!({})).unwrap();
        let user = remembered == Some("user") || picked == Some("user");
        if let Some(slices) = picked {
            set(&mut app, "slices", json!(slices));
        }
        assert_eq!(fields(&app)["slices"], json!(if user { "user" } else { "all" }), "{tag}");
        frame(&mut app);
        save(&mut app);

        let listed = app.session.execute("slice.list", &json!({})).unwrap()["slices"].as_array().unwrap().clone();
        assert!(listed.iter().any(|slice| slice["source"] == "auto"), "{tag}: {listed:?}");
        let mut wanted: Vec<String> = listed
            .iter()
            .filter(|slice| !user || slice["source"] == "user")
            .map(|slice| format!("{}.gif", slice["name"].as_str().unwrap()))
            .collect();
        wanted.sort();
        let mut written: Vec<String> =
            std::fs::read_dir(dir.join("images")).unwrap().map(|entry| entry.unwrap().file_name().into_string().unwrap()).collect();
        written.sort();
        assert_eq!(written, wanted, "{tag}");
        assert!(!dir.join("Untitled-1.gif").exists(), "{tag}: no image of the whole artboard");
        if user {
            assert!(app.ui.status.ends_with(&format!("images/{}", wanted[0])), "the status names the file written: {}", app.ui.status);
        }
    }
}

/// The save panel's answer in a Flatpak sandbox: the document portal keeps only this name in its folder.
const PORTAL: &str = "/run/user/1000/doc/a1b2c3d4";

/// Makes `app`'s save panel answer the suggested name in [`PORTAL`] and its folder panel `folder` (`None`: Cancel).
/// Returns the kinds of the panels asked for.
fn portal_panels(app: &mut VectorcraftApp, folder: Option<&std::path::Path>) -> Rc<RefCell<Vec<PickKind>>> {
    let kinds = Rc::new(RefCell::new(vec![]));
    let (asked, folder) = (kinds.clone(), folder.map(|folder| folder.to_string_lossy().into_owned()));
    save_panel(app, move |request| {
        asked.borrow_mut().push(request.kind);
        if request.kind == PickKind::Folder { folder.clone() } else { Some(format!("{PORTAL}/{}", request.file_name.as_deref().unwrap())) }
    });
    kinds
}

/// A save panel's answer in the document portal gives access to one file. An export that writes others asks for a folder
/// and writes all its files there, from the dialog and from `file.saveForWeb` with settings.
#[test]
fn an_export_of_several_files_into_the_document_portal_asks_for_a_folder() {
    for (dialog, html) in [(true, false), (true, true), (false, false)] {
        let dir = vectorcraft_testkit::TempDir::new(&format!("sfw-portal-{dialog}-{html}"));
        let (mut app, _) = app(dir.as_ref(), false);
        app.run("object.slice.create", json!({"x": 0, "y": 0, "width": 30, "height": 20})).unwrap();
        let kinds = portal_panels(&mut app, Some(dir.as_ref()));
        if dialog {
            app.run("file.saveForWeb", json!({})).unwrap();
            set(&mut app, "html", json!(html));
            frame(&mut app);
            save(&mut app);
        } else {
            app.run("file.saveForWeb", json!({"format": "gif"})).unwrap();
            answer_saves(&mut app);
        }
        assert!(app.ui.status.contains("choose a folder"), "{dialog} {html}: {}", app.ui.status);
        assert!(!dir.join("images").exists(), "{dialog} {html}: nothing is written before the folder is picked");
        // The folder panel waits: it is listed once it answers.
        assert_eq!(*kinds.borrow(), [PickKind::Save], "{dialog} {html}");
        answer_saves(&mut app);
        assert_eq!(*kinds.borrow(), [PickKind::Save, PickKind::Folder], "{dialog} {html}");
        settle(&mut app);

        let slices = app.session.execute("slice.list", &json!({})).unwrap()["slices"].as_array().unwrap().len();
        assert_eq!(std::fs::read_dir(dir.join("images")).unwrap().count(), slices, "{dialog} {html}: {}", app.ui.status);
        assert_eq!(dir.join("Untitled-1.html").exists(), html, "{dialog} {html}");
    }
}

/// Cancel in the folder panel writes nothing. A path the request names in the document portal is refused without a panel,
/// and an export of one file is written at the save panel's answer without a folder panel.
#[test]
fn the_document_portal_asks_for_a_folder_only_after_a_save_panel_and_for_several_files() {
    let dir = vectorcraft_testkit::TempDir::new("sfw-portal-one");
    let (mut app, _) = app(dir.as_ref(), false);
    let written = Rc::new(RefCell::new(vec![]));
    let log = written.clone();
    app.services.write = Some(Box::new(move |path: &str, _: &[u8]| {
        log.borrow_mut().push(path.to_string());
        Ok(())
    }));
    let kinds = portal_panels(&mut app, None);
    app.run("file.saveForWeb", json!({"format": "gif"})).unwrap();
    answer_saves(&mut app);
    assert_eq!(*kinds.borrow(), [PickKind::Save]);
    assert_eq!(*written.borrow(), [format!("{PORTAL}/Untitled-1.gif")]);

    written.borrow_mut().clear();
    app.run("object.slice.create", json!({"x": 0, "y": 0, "width": 30, "height": 20})).unwrap();
    app.run("file.saveForWeb", json!({"format": "gif"})).unwrap();
    answer_saves(&mut app);
    answer_saves(&mut app);
    assert_eq!(*kinds.borrow(), [PickKind::Save, PickKind::Save, PickKind::Folder]);
    assert!(written.borrow().is_empty(), "Cancel writes nothing: {:?}", written.borrow());

    let error = app.run("file.saveForWeb", json!({"path": format!("{PORTAL}/art.gif"), "format": "gif"})).unwrap_err();
    assert!(error.contains("only “art.gif”"), "{error}");
    assert_eq!(kinds.borrow().len(), 3, "a named path opens no panel");
    assert!(written.borrow().is_empty(), "{:?}", written.borrow());
}

#[test]
fn a_portal_export_asks_before_replacing_an_image_in_the_picked_folder() {
    let dir = vectorcraft_testkit::TempDir::new("sfw-portal-replace");
    let (mut app, _) = app(&dir, false);
    app.services.exists = Some(Arc::new(|p: &str| std::path::Path::new(p).exists()));
    let image = dir.join("images/Untitled-1.gif");
    std::fs::create_dir(dir.join("images")).unwrap();
    std::fs::write(&image, b"other art").unwrap();
    let kinds = portal_panels(&mut app, Some(dir.as_ref()));
    app.run("file.saveForWeb", json!({"output": "html", "format": "gif"})).unwrap();
    answer_saves(&mut app);
    answer_saves(&mut app);
    assert_eq!(*kinds.borrow(), [PickKind::Save, PickKind::Folder]);
    let asked = crate::dialogs::confirm::open_replace_files(&app).unwrap();
    assert_eq!(asked.iter().map(std::path::Path::new).collect::<Vec<_>>(), [image.as_path()]);
    assert!(!dir.join("Untitled-1.html").exists());
    assert_eq!(std::fs::read(&image).unwrap(), b"other art");
    crate::tests::picks::answer_replace(&mut app, false);
    settle(&mut app);
    assert!(!dir.join("Untitled-1.html").exists());
    assert_eq!(std::fs::read(&image).unwrap(), b"other art");
}

#[test]
fn a_failed_portal_folder_pick_reports_its_error_without_writing() {
    let dir = vectorcraft_testkit::TempDir::new("sfw-portal-pick-failed");
    let (mut app, _) = app(&dir, false);
    let picker = crate::tests::picks::scripted(&mut app);
    let ctx = app.ui_ctx().clone().unwrap();
    app.run("file.saveForWeb", json!({"output": "html", "format": "gif"})).unwrap();
    picker.answer_saved(&format!("{PORTAL}/art.html"), None);
    crate::tests::picks::poll(&mut app, &ctx);
    assert_eq!(picker.requests().iter().map(|request| request.kind).collect::<Vec<_>>(), [PickKind::Save, PickKind::Folder]);
    picker.fail("folder picker refused");
    crate::tests::picks::poll(&mut app, &ctx);
    assert_eq!(app.ui.status, "folder picker refused");
    assert_eq!(picker.written(), Vec::<String>::new());
}

#[cfg(unix)]
#[test]
fn a_portal_save_from_the_dialog_keeps_a_backslash_in_the_page_name() {
    let dir = vectorcraft_testkit::TempDir::new("sfw-portal-backslash");
    let (mut app, _) = app(&dir, false);
    let folder = dir.to_str().unwrap().to_owned();
    let name = r"art\proof.html";
    save_panel(&mut app, move |request| match request.kind {
        PickKind::Save => Some(format!("{PORTAL}/{name}")),
        PickKind::Folder => Some(folder.clone()),
        _ => None,
    });
    app.run("file.saveForWeb", json!({})).unwrap();
    set(&mut app, "html", json!(true));
    frame(&mut app);
    save(&mut app);
    assert_eq!(app.ui.status, format!("The file chooser can only save “{name}”: choose a folder for all the files of this export"));
    assert_eq!(std::fs::read_dir(dir.as_ref()).unwrap().count(), 0);
    answer_saves(&mut app);
    settle(&mut app);
    assert!(std::fs::read_to_string(dir.join(name)).unwrap().contains("images/art%5Cproof.gif"));
    assert!(std::fs::read(dir.join(r"images/art\proof.gif")).unwrap().starts_with(b"GIF89a"));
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
fn preview_in_browser_opens_the_page() {
    let dir = vectorcraft_testkit::temp_dir("sfw-browser");
    let (mut app, _) = app(&dir, false);
    std::sync::Arc::make_mut(&mut app.session.doc_mut().unwrap().doc).title = "project.v2".into();
    let r = app.run("file.saveForWeb.browser", json!({"format": "jpg"})).unwrap();
    let page = r["path"].as_str().unwrap().to_string();
    assert!(page.ends_with("/project.v2.html"));
    assert!(std::fs::read_to_string(&page).unwrap().contains("images/project.v2.jpg"));
    let urls = opened(&mut app);
    assert!(urls.last().is_some_and(|u| u.starts_with("file://") && u.ends_with("project.v2.html")), "{urls:?}");
}

/// The page and the images of a document whose title is longer than a file name can be are written
/// under a shorter name, which an unnamed slice's number still follows.
#[test]
fn preview_in_browser_shortens_a_long_title() {
    let dir = vectorcraft_testkit::temp_dir("sfw-browser-long");
    let (mut app, _) = app(&dir, false);
    std::sync::Arc::make_mut(&mut app.session.doc_mut().unwrap().doc).title = format!("project.{}", "a".repeat(250));
    let short = format!("project.{}", "a".repeat(192));
    app.run("object.slice.create", json!({"x": 0, "y": 0, "width": 30, "height": 20})).unwrap();
    let r = app.run("file.saveForWeb.browser", json!({"format": "jpg"})).unwrap();
    let page = std::path::Path::new(r["path"].as_str().unwrap());
    assert_eq!(page.file_name().unwrap().to_string_lossy(), format!("{short}.html"));
    assert!(page.with_file_name("images").join(format!("{short}_01.jpg")).is_file(), "{r}");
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
    let ctx = app.ui_ctx().clone().unwrap();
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
        let ctx = app.ui_ctx().clone().unwrap();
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

/// A page that another program creates after the dialog's save panel closed was not approved in it: the export asks,
/// and Cancel keeps that page.
#[test]
fn the_hosted_web_dialog_asks_about_a_page_created_after_its_save_panel_closed() {
    let dir = vectorcraft_testkit::TempDir::new("web-hosted-late-page");
    let (mut app, _) = app(&dir, false);
    let picker = crate::tests::picks::scripted_unasked(&mut app);
    let ctx = app.ui_ctx().clone().unwrap();
    let page = dir.join("Untitled-1.html");
    std::fs::write(&page, b"late page").unwrap();
    app.services.exists = Some(Arc::new(|p| std::path::Path::new(p).exists()));
    app.run("file.saveForWeb", json!({})).unwrap();
    set(&mut app, "html", json!(true));
    let id = id(&app);
    host(&app).with(|h| h.confirm_by_id(&ctx, id));
    settle(&mut app);
    picker.answer_saved(&page.to_string_lossy(), None);
    crate::tests::picks::poll(&mut app, &ctx);
    settle(&mut app);
    assert!(crate::dialogs::confirm::open_replace_files(&app).unwrap().iter().map(std::path::Path::new).eq([page.as_path()]));
    crate::tests::picks::answer_replace(&mut app, false);
    settle(&mut app);
    assert_eq!(std::fs::read(&page).unwrap(), b"late page");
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
