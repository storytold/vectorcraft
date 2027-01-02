//! Output Settings over Save for Web: what it opens on, what OK and Cancel leave, and what Save then writes.

use std::sync::Arc;

use craft::ui::dialog::{DialogId, HeldOk, dialog_id};
use craft::ui::patterns::form_dialogs::HostedParamDialog;
use egui::accesskit::Role;
use serde_json::{Value, json};
use vectorcraft_engine::file_access::{AutomationRoots, confine};

use super::output_settings::KIND;
use super::tests::{app, close, frame, host, is_open, save, set, settle};
use crate::VectorcraftApp;
use crate::dialogs::tests_screens::Window;

include!("../../../../ui-egui/src/tests/support/dialogs/save_for_web/tests_output.rs");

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
    let ctx = app.ui_ctx().clone().unwrap();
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

/// In a drawing whose working space is wider than sRGB, the swatch of the page's background shows the color that the page
/// gets. OK keeps the text of a color that nobody edits. The page gets a picked color to the nearest of the 256 steps a
/// channel that the setting's `#rrggbb` has.
#[test]
fn the_page_gets_the_background_color_that_its_swatch_shows() {
    use crate::tests::picks::{answer_dialog, open_dialogs};
    use vectorcraft_color::{Color, cms};

    /// Opens Output Settings, presses the swatch, answers the color picker with `picked` or Cancel, and presses OK.
    /// Returns the color that the picker opened with and the text that the setting then holds.
    fn answer(app: &mut VectorcraftApp, window: &mut Window, picked: Option<&str>) -> (Value, String) {
        window.press(app, "Output Settings…", Role::Button);
        window.press(app, "Background", Role::Tab);
        window.press(app, "Color:", Role::ColorWell);
        let picker = open_dialogs(app).pop().expect("the swatch opens the color picker");
        if let Some(hex) = picked {
            answer_dialog(app, picker.id, &[("color", json!(hex))], true);
        } else {
            let ctx = app.ui_ctx().clone().unwrap();
            assert!(host(app).with(|h| h.cancel_by_id(&ctx, picker.id)), "the picker takes Cancel");
        }
        settle(app);
        confirm(app);
        assert!(fields(app).is_none(), "OK closes Output Settings");
        let kept = remembered(app, "backgroundColor");
        (picker.fields.expect("the picker lists its values")["color"].clone(), kept.as_str().expect("the setting is text").to_owned())
    }

    if !crate::testing::in_own_process("dialogs::save_for_web::tests_output::the_page_gets_the_background_color_that_its_swatch_shows") {
        return;
    }
    let dir = vectorcraft_testkit::TempDir::new("sfw-output-color");
    let (mut app, _) = app(&dir, false);
    app.run("edit.assignProfile", json!({"rgb": cms::DISPLAY_P3})).unwrap();
    app.run("webExport.settings", json!({"format": "png24", "outputSettings": {"backgroundColor": "#2a7b9d"}})).unwrap();
    app.run("file.saveForWeb", json!({})).unwrap();
    let mut window = Window::default();

    let drawn = Color::from_hex("#2a7b9d").unwrap().to_hex();
    assert_ne!(drawn, "#2a7b9d", "the stored numbers are not the numbers of the color on screen");
    assert_eq!(answer(&mut app, &mut window, None), (json!(drawn), "#2a7b9d".to_owned()));
    let (_, kept) = answer(&mut app, &mut window, Some("#336699"));
    let [r, g, b, _] = Color::from_hex(&kept).expect("a color").to_rgba8(1.0);
    let apart = r.abs_diff(0x33).max(g.abs_diff(0x66)).max(b.abs_diff(0x99));
    assert!(apart <= 2, "{kept} shows as {r}, {g}, {b}");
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
    let ctx = app.ui_ctx().clone().unwrap();
    crate::tests_picks::poll(&mut app, &ctx);
    frame(&mut app);
    assert_eq!(fields(&app).expect("the dialog is open")["backgroundImage"], tile.as_str());
}

/// `ui.inspect` leaves out a page background the request may not read, remembered, in a preset and in the open dialog, and
/// `ui.dialog.set` and `ui.dialogReset` leave it out of the dialog they answer with.
#[test]
fn inspect_leaves_out_a_background_outside_the_read_roots() {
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
        // So does a reset, which puts the changed field back.
        let reset = confine(roots.as_ref(), || app.run("ui.dialogReset", json!({}))).unwrap();
        assert_eq!((reset["fields"]["comments"].clone(), reset.to_string().contains("backdrop.png")), (json!(false), shown > 0), "{reset}");
        let kept = fields(&app).expect("the dialog is open")["backgroundImage"].clone();
        assert_eq!(kept, o["backgroundImage"], "the dialog keeps the file");
        edit(&mut app, "comments", json!(true));
        // OK of such a request keeps it as well.
        confine(roots.as_ref(), || confirm(&mut app));
        assert_eq!((remembered(&app, "comments"), remembered(&app, "backgroundImage")), (json!(true), o["backgroundImage"].clone()));
    }
}

/// Answers the control request `method` within `roots` and runs the next passes without them, as the app does. Returns
/// the reply when the request is answered at once.
fn request(app: &mut VectorcraftApp, roots: Option<&Arc<AutomationRoots>>, method: &str, params: Value) -> Option<Value> {
    let ctx = app.ui_ctx().clone().expect("the app has a window");
    let (req, _answer) = craft::automation::ControlRequest::new(method, params);
    let reply = confine(roots, || crate::control::handle(app, &ctx, &req));
    settle(app);
    match reply {
        craft::automation::Reply::Done(reply) => Some(reply),
        _ => None,
    }
}

/// Two folders with a `backdrop.png` each, and read and write roots that hold the first.
fn two_backdrops(dir: &std::path::Path) -> (Option<Arc<AutomationRoots>>, [String; 2]) {
    let files = ["in", "clients"].map(|folder| {
        std::fs::create_dir_all(dir.join(folder)).unwrap();
        let file = dir.join(folder).join("backdrop.png");
        std::fs::write(&file, b"tile").unwrap();
        file.to_string_lossy().into_owned()
    });
    let root = dir.join("in");
    (AutomationRoots::new(&[root.as_path()], &[root.as_path()]).unwrap(), files)
}

/// OK of Output Settings runs at a later pass than the request that confirms it, still within the request's read roots:
/// it refuses a new background outside them, with a confirm and with a set that confirms.
#[test]
fn a_confirm_refuses_a_new_background_outside_the_read_roots() {
    let dir = vectorcraft_testkit::TempDir::new("sfw-output-confirm-roots");
    let (roots, [inside, outside]) = two_backdrops(&dir);
    for (image, seen) in [(&outside, false), (&inside, true)] {
        for at_once in [false, true] {
            let mut app = opened(&dir, false);
            let mut p = json!({"field": "backgroundImage", "value": image});
            if at_once {
                p["action"] = json!("confirm");
                request(&mut app, roots.as_ref(), "ui.dialog.set", p);
            } else {
                request(&mut app, roots.as_ref(), "ui.dialog.set", p);
                request(&mut app, roots.as_ref(), "ui.dialog.confirm", json!({}));
            }
            assert_eq!(remembered(&app, "backgroundImage"), json!(if seen { image.as_str() } else { "" }));
            assert_eq!(fields(&app).is_none(), seen, "a refused confirm leaves the dialog open");
            if !seen {
                let reason = refusal(&app);
                assert!(reason.contains("outside the read roots") && !reason.contains("clients"), "{reason}");
            }
        }
    }
    // The refusal of another setting does not name the folders of a remembered background either.
    let (mut app, _) = app(&dir, false);
    app.run("webExport.settings", json!({"outputSettings": {"backgroundImage": "../clients/logo.png", "copyBackground": false}})).unwrap();
    app.run("file.saveForWeb", json!({})).unwrap();
    set(&mut app, "outputSettingsOpen", json!(true));
    settle(&mut app);
    request(&mut app, roots.as_ref(), "ui.dialog.set", json!({"field": "copyBackground", "value": true}));
    request(&mut app, roots.as_ref(), "ui.dialog.confirm", json!({}));
    let reason = refusal(&app);
    assert!(reason.contains("logo.png") && !reason.contains("clients"), "{reason}");
}

/// Why the app refused the last OK of Output Settings.
fn refusal(app: &VectorcraftApp) -> String {
    match host(app).with(|h| h.held_state(output_id())) {
        Some(HeldOk::Refused(reason)) => reason.as_str().to_owned(),
        state => panic!("no refusal: {state:?}"),
    }
}

/// A request that saves a page from the dialog does not get a copy of a remembered background outside its read roots.
/// Done, and Save of the image alone, use no background.
#[test]
fn a_confirmed_page_does_not_copy_a_background_outside_the_read_roots() {
    let dir = vectorcraft_testkit::TempDir::new("sfw-output-save-roots");
    let (roots, [inside, outside]) = two_backdrops(&dir);
    // `choice` is the dialog's, and `confirm` the params of the confirm, whose own choice counts.
    for (image, html, choice, confirm, accepted) in [
        (&outside, true, "save", json!({}), false),
        (&outside, true, "done", json!({"choice": "save"}), false),
        (&outside, true, "done", json!({}), true),
        (&outside, true, "save", json!({"choice": "done"}), true),
        (&outside, false, "save", json!({}), true),
        (&inside, true, "save", json!({}), true),
    ] {
        let (mut app, _) = app(&dir, false);
        app.run("webExport.settings", json!({"outputSettings": {"backgroundImage": image}})).unwrap();
        app.run("file.saveForWeb", json!({})).unwrap();
        set(&mut app, "html", json!(html));
        set(&mut app, "path", json!(dir.join("in").join(format!("{choice}-{html}.html")).to_string_lossy()));
        set(&mut app, "choice", json!(choice));
        settle(&mut app);
        let answer = request(&mut app, roots.as_ref(), "ui.dialog.confirm", confirm);
        assert_eq!(is_open(&app), !accepted, "{image} {html} {choice}: {answer:?}");
        let copied = dir.join("in").join("images").join("backdrop.png").exists();
        assert_eq!(copied, image == &inside, "{image} {html} {choice}: {answer:?}");
        assert_eq!(remembered(&app, "backgroundImage"), image.as_str());
    }
}

/// A save goes on at later passes, which have no roots, within the roots of the pass or the request that asked for it:
/// it copies no background outside them and writes no page outside them.
#[test]
fn a_save_keeps_the_roots_of_what_asked_for_it() {
    let dir = vectorcraft_testkit::TempDir::new("sfw-output-later-roots");
    let (roots, [inside, outside]) = two_backdrops(&dir);
    // Save… asks for a file, which the panel answers after the pass.
    for (image, written) in [(&outside, false), (&inside, true)] {
        let (mut app, _) = app(&dir.join("in"), false);
        app.run("webExport.settings", json!({"output": "html", "outputSettings": {"backgroundImage": image}})).unwrap();
        app.run("file.saveForWeb", json!({})).unwrap();
        settle(&mut app);
        let (ctx, id) = (app.ui_ctx().clone().expect("the app has a window"), super::tests::id(&app));
        confine(roots.as_ref(), || {
            host(&app).with(|h| h.confirm_by_id(&ctx, id));
            settle(&mut app);
        });
        crate::dialogs::tests_export::answer_saves(&mut app);
        settle(&mut app);
        assert!(!is_open(&app));
        let page = dir.join("in").join("Untitled-1.html");
        assert_eq!((page.exists(), dir.join("in").join("images").join("backdrop.png").exists()), (written, written), "{}", app.ui.status);
    }
    let (mut app, _) = app(&dir, false);
    app.run("file.saveForWeb", json!({})).unwrap();
    let page = dir.join("clients").join("page.gif");
    set(&mut app, "path", json!(page.to_string_lossy()));
    settle(&mut app);
    let answer = request(&mut app, roots.as_ref(), "ui.dialog.confirm", json!({})).expect("a refusal is answered at once");
    assert_eq!((&answer["ok"], is_open(&app), page.exists()), (&json!(false), true, false), "{answer}");
    // The next OK, by the person at the keyboard, has no roots.
    super::tests::confirm(&mut app);
    assert!(page.exists(), "{}", app.ui.status);
}

/// Done in a pass within the read roots, as an injected click's, remembers the settings beside a background outside them.
#[test]
fn done_keeps_a_remembered_background_outside_the_read_roots() {
    let dir = vectorcraft_testkit::TempDir::new("sfw-output-done-roots");
    let (roots, [_, outside]) = two_backdrops(&dir);
    let (mut app, _) = app(&dir, false);
    app.run("webExport.settings", json!({"outputSettings": {"backgroundImage": outside}})).unwrap();
    app.run("file.saveForWeb", json!({})).unwrap();
    set(&mut app, "html", json!(true));
    set(&mut app, "choice", json!("done"));
    settle(&mut app);
    let (ctx, id) = (app.ui_ctx().clone().expect("the app has a window"), super::tests::id(&app));
    confine(roots.as_ref(), || {
        host(&app).with(|h| h.confirm_by_id(&ctx, id));
        settle(&mut app);
    });
    assert!(!is_open(&app));
    let kept = app.session.last_web_settings().to_json();
    assert_eq!((&kept["output"], &kept["outputSettings"]["backgroundImage"]), (&json!("html"), &json!(outside)), "{}", app.ui.status);
}

/// Preview in Browser writes its page to a temporary folder, where a path from the saved page's folder names no image:
/// the preview warns about it.
#[test]
fn a_browser_preview_warns_about_a_background_beside_the_page() {
    let dir = vectorcraft_testkit::TempDir::new("sfw-output-preview");
    for (image, warned) in [("tiles/a.png", true), ("https://example.com/a.png", false), ("", false)] {
        let (mut app, _) = app(&dir, false);
        let r = app.run("file.saveForWeb.browser", json!({"outputSettings": {"backgroundImage": image, "copyBackground": false}})).unwrap();
        assert_eq!(r["warnings"].to_string().contains("does not show the background image"), warned, "{image}: {r}");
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
