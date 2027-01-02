//! Export for Screens, driven through the dialog host headlessly: the fields it opens on (defaults,
//! then the document's last settings, and the artboards the Artboard tool has selected), the
//! artboard choice, Format Settings, desktop folders, the export on the background thread and web
//! downloads.

use std::cell::RefCell;
use std::rc::Rc;
use std::sync::Arc;

use craft::host::PickKind;
use egui::accesskit::Role;
use serde_json::{Map, Value, json};
use vectorcraft_engine::Session;
use vectorcraft_engine::cmd::fileio;

use super::export_for_screens;
use super::screen_formats::{self, PresetPick};
use super::tests_export::{fields, frame, kind, set, try_confirm};
use crate::tests_background::{Files, Gate, written};
use crate::{Services, VectorcraftApp, background};

include!("../tests/support/dialogs/tests_screens.rs");

/// Without More Options the strip has no Layers tab, except while Layers is the tab shown.
#[test]
fn the_layers_tab_shows_with_more_options_or_while_it_is_the_tab() {
    let layers_shown = |tab: &'static str, layers: bool| {
        let app = VectorcraftApp::new(Session::new(), Services::default());
        let mut fields = Map::from_iter([("tab".to_string(), json!(tab))]);
        let mut panel = crate::tests::panel_harness::Panel::showing(app, move |_, ui| {
            export_for_screens::item_tabs(ui, &mut fields, false, layers);
        });
        panel.room(egui::vec2(600.0, 200.0)).frame();
        panel.frame();
        panel.shows("Layers")
    };
    assert!(!layers_shown("artboards", false));
    assert!(layers_shown("artboards", true));
    assert!(layers_shown("layers", false), "a tab set by a script stays in the strip");
}

/// In a pane too narrow for both tabs, the More tabs menu opens the tab that does not fit.
#[test]
fn the_more_tabs_menu_opens_the_assets_tab() {
    let fields = Rc::new(RefCell::new(Map::new()));
    let drawn = Rc::clone(&fields);
    let app = VectorcraftApp::new(Session::new(), Services::default());
    let mut panel = crate::tests::panel_harness::Panel::showing(app, move |_, ui| {
        export_for_screens::item_tabs(ui, &mut drawn.borrow_mut(), false, false);
    });
    panel.pick_hidden_tab("Assets");
    assert_eq!(fields.borrow().get("tab"), Some(&json!("assets")));
}

#[test]
fn export_presets_keep_explicit_dates_and_ignore_an_old_invalid_document_counter() {
    let (mut app, log) = app(1, true);
    let saved = app
        .run(
            "document.exportPresets.save",
            json!({
                "name": "Dated",
                "settings": {"name": "<date>-<name>-#", "date": "2022-04-09", "counterStart": 50, "counterPer": "file"},
            }),
        )
        .unwrap();
    assert_eq!(saved["settings"]["date"], "2022-04-09");
    let active = app.session.active_mut().unwrap();
    Arc::make_mut(&mut active.doc).export_settings =
        Map::from_iter([("name".into(), json!("<name>-#")), ("counterPer".into(), json!("future")), ("folders".into(), json!("none"))]);
    open(&mut app);
    assert_eq!(field(&app, "name"), "<name>-#");
    try_confirm(&mut app).unwrap();
    assert_eq!(log.borrow().last().unwrap().0, "Artboard 1-1.png");

    open(&mut app);
    let mut dialog = values(&app);
    let saved = preset(&mut app, "Dated");
    screen_formats::preset_pick(&mut app, &mut dialog, PresetPick::Apply(saved));
    assert_eq!(dialog["date"], "2022-04-09");
    assert_eq!(dialog["counterStart"], 50);

    let defaults = json!({"name": "Default numbering", "settings": {"name": "<date>-<name>-#"}});
    screen_formats::preset_pick(&mut app, &mut dialog, PresetPick::Apply(defaults));
    assert_eq!(dialog["name"], "<date>-<name>-#");
    for field in ["date", "counterStart", "counterPer"] {
        assert!(!dialog.contains_key(field), "{field} should use the new preset's default");
    }

    let clears_pattern = json!({"name": "Original filenames", "settings": {"name": null}});
    screen_formats::preset_pick(&mut app, &mut dialog, PresetPick::Apply(clears_pattern));
    assert_eq!(dialog["name"], "");
}

#[test]
fn invalid_preset_counter_is_rejected_by_the_menu_and_dialog_set() {
    use craft::automation::{ControlRequest, Reply};
    let (mut app, _) = app(1, false);
    let invalid = json!({"name": "Old counter", "settings": {"counterPer": "row", "name": "<name>-#"}});
    assert!(app.run("document.exportPresets.save", invalid.clone()).unwrap_err().contains("counterPer"));
    // An older copy may still exist in preferences.
    app.session
        .prefs
        .screen_export_presets
        .push(fileio::ScreenExportPreset { name: "Old counter".into(), settings: invalid["settings"].as_object().unwrap().clone() });
    open(&mut app);
    let initial = values(&app);
    let mut menu_fields = initial.clone();
    screen_formats::preset_pick(&mut app, &mut menu_fields, PresetPick::Apply(invalid));
    assert_eq!(menu_fields, initial);
    assert!(app.ui.status.contains("counterPer"));

    let ctx = crate::testing::ui_context();
    let (req, _rx) = ControlRequest::new("ui.dialog.set", json!({"field": "exportPreset", "value": "Old counter"}));
    let Reply::Done(reply) = crate::control::handle(&mut app, &ctx, &req) else { panic!("not done") };
    assert_eq!(reply["ok"], false, "{reply}");
    assert_eq!(values(&app), initial);
}

#[test]
fn a_queued_download_requires_fresh_confirmation_after_file_revert() {
    use craft::ui::dialog::{HeldOk, dialog_id};

    for artboards in [1, 2] {
        let dir = vectorcraft_testkit::TempDir::new("screens-held-revert");
        let path = dir.join("saved.vectorcraft").to_string_lossy().into_owned();
        let (mut app, log) = app(artboards, true);
        app.run("artboard.rename", json!({"indices": [0], "name": "Saved"})).unwrap();
        app.session.execute("document.save", &json!({"path": path})).unwrap();
        app.run("artboard.rename", json!({"indices": [0], "name": "Edited"})).unwrap();
        let uid = app.session.active().unwrap().uid;
        let reverts = app.session.active().unwrap().reverts;
        open(&mut app);
        let ctx = app.ui_ctx.clone().unwrap();
        let dialogs = app.dialogs().unwrap();
        let id = dialog_id(export_for_screens::KIND);
        assert!(!dialogs.with(|host| host.confirm_by_id(&ctx, id)));
        assert_eq!(dialogs.with(|host| host.held_state(id)), Some(HeldOk::Waiting));

        app.run("file.revert", json!({"confirmed": true})).unwrap();
        assert_eq!(app.session.active().unwrap().uid, uid);
        assert!(app.session.active().unwrap().reverts > reverts, "the actual file was loaded back into its tab");
        let settings = app.session.active().unwrap().doc.export_settings.clone();
        export_for_screens::pump(&mut app, &ctx);
        assert!(log.borrow().is_empty(), "the retired drawing's approval exports no restored content");
        assert_eq!(app.session.active().unwrap().doc.export_settings, settings);
        assert!(matches!(dialogs.with(|host| host.held_state(id)), Some(HeldOk::Refused(_))));
        try_confirm(&mut app).unwrap();
        let log = log.borrow();
        let [(name, bytes)] = log.as_slice() else { panic!("one download") };
        if artboards == 1 {
            assert_eq!(name, "Saved.png");
        } else {
            let names = zip_names(bytes);
            assert!(names.iter().any(|name| name.ends_with("Saved.png")));
            assert!(!names.iter().any(|name| name.contains("Edited")));
        }
    }
}

#[test]
fn a_queued_download_still_uses_ordinary_edits_in_the_same_loaded_drawing() {
    use craft::ui::dialog::dialog_id;

    let (mut app, log) = app(1, true);
    open(&mut app);
    let ctx = app.ui_ctx.clone().unwrap();
    let dialogs = app.dialogs().unwrap();
    let id = dialog_id(export_for_screens::KIND);
    assert!(!dialogs.with(|host| host.confirm_by_id(&ctx, id)));
    app.run("artboard.rename", json!({"indices": [0], "name": "Current"})).unwrap();
    export_for_screens::pump(&mut app, &ctx);
    assert_eq!(log.borrow().iter().map(|(name, _)| name.as_str()).collect::<Vec<_>>(), ["Current.png"]);
}

#[test]
fn a_queued_export_requires_fresh_confirmation_after_switching_documents() {
    use craft::ui::dialog::{HeldOk, dialog_id};

    let (mut app, log) = app(1, true);
    let source = app.session.active().unwrap().uid;
    app.run("file.new", json!({"width": 40, "height": 30})).unwrap();
    app.run("artboard.rename", json!({"indices": [0], "name": "Destination"})).unwrap();
    let destination = app.session.active().unwrap().uid;
    app.run("window.previousDocument", json!({})).unwrap();
    assert_eq!(app.session.active().unwrap().uid, source);
    open(&mut app);

    let ctx = app.ui_ctx.clone().unwrap();
    let dialogs = app.dialogs().unwrap();
    let id = dialog_id(export_for_screens::KIND);
    dialogs.with(|host| {
        assert!(!host.confirm_by_id(&ctx, id));
        assert_eq!(host.held_state(id), Some(HeldOk::Waiting));
    });
    app.run("window.nextDocument", json!({})).unwrap();
    assert_eq!(app.session.active().unwrap().uid, destination);
    export_for_screens::pump(&mut app, &ctx);

    assert!(log.borrow().is_empty(), "the earlier OK cannot download from the destination tab");
    assert!(matches!(dialogs.with(|host| host.held_state(id)), Some(HeldOk::Refused(_))));
    try_confirm(&mut app).unwrap();
    assert_eq!(log.borrow().iter().map(|(name, _)| name.as_str()).collect::<Vec<_>>(), ["Destination.png"]);
}

/// The saved or built-in format preset `name`.
fn preset(app: &mut VectorcraftApp, name: &str) -> Value {
    export_for_screens::export_presets(app).as_array().unwrap().iter().find(|p| p["name"] == name).cloned().unwrap()
}

/// The dialog's own request, with a row of every format its Format menu offers and every format's
/// settings as it opens, gets no note about an option a file doesn't read.
#[test]
fn the_dialogs_own_rows_and_settings_get_no_unused_option_notes() {
    let (mut app, _) = app(1, true);
    open(&mut app);
    let rows: Vec<Value> = [
        json!({"format": "png"}),
        json!({"format": "png8"}),
        json!({"format": "jpg", "quality": 100}),
        json!({"format": "webp"}),
        json!({"format": "gif"}),
        json!({"format": "jxl"}),
        json!({"format": "tiff"}),
        json!({"format": "svg"}),
        json!({"format": "pdf"}),
        json!({"format": "pdf", "marks": {"trim": true}, "suffix": "-print"}),
        json!({"format": "eps"}),
        json!({"format": "ai"}),
        json!({"format": "vectorcraft"}),
    ]
    .into_iter()
    .map(|mut r| {
        r["scale"] = json!("1x");
        r
    })
    .collect();
    set(&mut app, "formats", json!(rows));
    let p = export_for_screens::params(&app, &values(&app)).unwrap().pictures.unwrap();
    let r = app.session.execute("document.exportForScreens", &p).unwrap();
    let unused: Vec<&str> = r["warnings"].as_array().unwrap().iter().filter_map(Value::as_str).filter(|w| w.contains("was not used")).collect();
    assert!(unused.is_empty(), "{unused:?}");
}

/// A resolution kept in a format's settings, which no file uses, is left out of the dialog, from the
/// document's settings and from a preset. The format's other settings and the row's resolution stay.
#[test]
fn a_resolution_in_kept_format_settings_is_left_out_of_the_dialog() {
    let (mut app, _) = app(1, true);
    let kept = json!({"formats": [{"format": "png", "scale": "300ppi"}], "settings": {"png": {"ppi": 150, "interlaced": true}}});
    app.run("assets.settings.set", kept.clone()).unwrap();
    app.run("document.exportPresets.save", json!({"name": "Print", "settings": kept})).unwrap();
    open(&mut app);
    let opened = values(&app);
    let mut applied = opened.clone();
    applied.insert("formats".into(), json!([{"format": "png", "scale": "1x", "suffix": ""}]));
    applied.insert("settings".into(), json!({}));
    screen_formats::apply_preset(&mut applied, &preset(&mut app, "Print")).unwrap();
    for (from, fields) in [("document", &opened), ("preset", &applied)] {
        let png = &fields["settings"]["png"];
        assert_eq!((png.get("ppi"), &png["interlaced"]), (None, &json!(true)), "{from}: {png}");
        assert_eq!(fields["formats"][0]["scale"], "300ppi", "{from}");
    }
}

#[test]
fn checked_artboards_read_as_a_range() {
    let (mut app, _) = app(5, false);
    open(&mut app);
    set(&mut app, "boards", json!([true, false, true, true, false]));
    frame(&mut app);
    // Nothing clicked: the fields stay as set.
    assert_eq!(field(&app, "boards"), json!([true, false, true, true, false]));
    for (boards, text) in [
        (vec![true, true, true], "1-3"),
        (vec![false, true, false, true], "2, 4"),
        (vec![true, false, true, true, false, true], "1, 3-4, 6"),
        (vec![false], ""),
    ] {
        assert_eq!(export_for_screens::range_text(&boards), text);
    }
}

#[test]
fn the_asset_export_panel_writes_in_the_background_as_at_once() {
    let gate = Gate::default();
    let (mut app, _, files) = app_with_worker(1, &gate);
    app.run("select.all", json!({})).unwrap();
    app.run("assets.add", json!({"multiple": false})).unwrap();
    let dir = temp_folder("assets-background");
    let folder = dir.to_string_lossy().replace('\\', "/");
    let p = json!({"folder": folder, "formats": [{"format": "png", "scale": "2x", "suffix": "@2x"}, {"format": "svg"}]});
    background_export(&mut app, false);
    let want = on_disk(&crate::io::export_files(&mut app, "assets.export", p.clone()).unwrap());
    assert_eq!(want.len(), 2);
    let status = app.ui.status.clone();
    std::fs::remove_dir_all(&dir).unwrap();
    background_export(&mut app, true);
    assert_eq!(crate::io::export_files(&mut app, "assets.export", p).unwrap()["background"], true);
    assert!(written(&files).is_empty(), "nothing written yet");
    gate.open();
    background::wait_all(&mut app);
    assert_eq!((files.lock().unwrap().clone(), app.ui.status.clone()), (want, status));
    let _ = std::fs::remove_dir_all(&dir);
}

/// Two exports written in the background one after the other each journal their step, except an asset
/// export behind an Export for Screens: it would play with the settings that one leaves in the document.
#[test]
fn a_background_export_behind_another_keeps_its_step() {
    let (screens, assets) = ("document.exportForScreens", "assets.export");
    for (first, second, kept) in [(screens, screens, true), (assets, screens, true), (assets, assets, true), (screens, assets, false)] {
        let gate = Gate::default();
        let (mut app, _, files) = app_with_worker(1, &gate);
        app.run("select.all", json!({})).unwrap();
        app.run("assets.add", json!({"multiple": false})).unwrap();
        background_export(&mut app, true);
        let dir = temp_folder("two-steps");
        let folders = ["first", "second"].map(|name| dir.join(name).to_string_lossy().replace('\\', "/"));
        let start = app.session.journal.len();
        for (id, folder) in [first, second].into_iter().zip(&folders) {
            let p = json!({"folder": folder, "formats": [{"format": "svg"}]});
            assert_eq!(crate::io::export_files(&mut app, id, p).unwrap()["background"], true);
        }
        assert_eq!(app.session.journal.len(), start, "no file is finished yet");
        gate.open();
        background::wait_all(&mut app);
        assert_eq!(written(&files).len(), 2, "{first}, {second}");
        let steps: Vec<_> = app.session.journal.since(start).iter().map(|(id, p)| (id.as_str(), p["folder"].as_str().unwrap())).collect();
        let want = [(first, folders[0].as_str()), (second, folders[1].as_str())];
        assert_eq!(steps, want[..if kept { 2 } else { 1 }], "{first}, {second}");
        let _ = std::fs::remove_dir_all(&dir);
    }
}

#[test]
fn the_status_bar_says_when_an_image_could_not_be_decoded() {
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
    let place = |app: &mut VectorcraftApp| vectorcraft_testkit::fixtures::place_cut_png(&mut app.session, &png, json!({"at": [10, 10]}));
    let rows = json!([{"format": "png", "scale": "1x", "suffix": ""}, {"format": "jpg", "scale": "2x", "suffix": "@2x"}]);
    let dir = temp_folder("undecoded");
    let folder = dir.to_string_lossy().replace('\\', "/");
    let (mut desktop, log) = app(1, false);
    desktop.run("file.exportForScreens", json!({"folder": folder, "formats": rows})).unwrap();
    assert_eq!(desktop.ui.status, format!("Exported 2 files to {folder}"));
    place(&mut desktop);
    desktop.run("file.exportForScreens", json!({"folder": folder, "formats": rows, "openLocation": true})).unwrap();
    assert_eq!(desktop.ui.status, format!("Saved {folder} {NOTE}"));
    assert_eq!(log.borrow().len(), 1, "Open Location still shows the first file");
    let r = desktop.run("file.exportForScreens", json!({"folder": folder, "formats": rows, "zip": true})).unwrap();
    assert_eq!(desktop.ui.status, format!("Saved {} {NOTE}", r["path"].as_str().unwrap()));
    // The Asset Export panel's export goes the same way.
    desktop.run("select.all", json!({})).unwrap();
    desktop.run("assets.add", json!({"multiple": false})).unwrap();
    crate::io::export_files(&mut desktop, "assets.export", json!({"folder": folder, "formats": rows})).unwrap();
    assert_eq!(desktop.ui.status, format!("Saved {folder} {NOTE}"), "assets.export");
    let (mut web, _) = app(1, true);
    place(&mut web);
    web.run("file.exportForScreens", json!({"zip": true, "formats": rows})).unwrap();
    assert_eq!(web.ui.status, format!("Saved Untitled-1.zip {NOTE}"));
    let _ = std::fs::remove_dir_all(dir);
}

/// An export into a folder with several notes, from Export for Screens and from the Asset Export
/// panel: the status bar names the first, counts them, and keeps every one of them for its hover.
#[test]
fn an_export_into_a_folder_keeps_every_note_for_the_hover() {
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
    let dir = temp_folder("notes");
    let folder = dir.to_string_lossy().replace('\\', "/");
    let rows = json!([{"format": "png", "scale": "1x", "suffix": ""}]);
    let (mut app, _) = app(1, false);
    vectorcraft_testkit::fixtures::place_cut_png(&mut app.session, &png, json!({"at": [10, 10]}));
    app.run("text.create", json!({"x": 5, "y": 20, "text": "Ab", "font": "Nonexistent Sans Probe"})).unwrap();
    let r = app.run("file.exportForScreens", json!({"folder": folder, "formats": rows})).unwrap();
    let notes = crate::io::notes_of(&r);
    assert_eq!(notes.len(), 2, "{r}");
    assert!(app.ui.status.starts_with(&format!("Saved {folder} with 2 notes: {}", notes[0])), "{}", app.ui.status);
    assert_eq!(app.ui.status_notes, Some((app.ui.status.clone(), notes)));
    app.ui.status_notes = None;
    app.run("select.all", json!({})).unwrap();
    app.run("assets.add", json!({"multiple": false})).unwrap();
    let r = crate::io::export_files(&mut app, "assets.export", json!({"folder": folder, "formats": rows})).unwrap();
    let notes = crate::io::notes_of(&r);
    assert_eq!(notes.len(), 2, "{r}");
    assert_eq!(app.ui.status_notes, Some((app.ui.status.clone(), notes)), "assets.export");
    let _ = std::fs::remove_dir_all(dir);
}

/// The gear opens Format Settings on the format of the saved first row, whatever its spelling, and
/// edits there keep the saved rows and reach the file.
fn saved_tiff_alias_gear(alias: &str, asset_panel: bool) {
    let (mut app, log) = app(1, true);
    app.run("paint.setStroke", json!({"none": true})).unwrap();
    app.run("object.convertDocumentColorMode", json!({"mode": "cmyk"})).unwrap();
    let asset = asset_panel.then(|| app.run("assets.add", json!({"name": "Badge"})).unwrap()["assets"][0].as_u64().unwrap());
    let rows = json!([{"format": alias, "scale": "2x", "suffix": "@2x", "antiAlias": "none"}]);
    app.run(
        "assets.settings.set",
        json!({
            "formats": rows.clone(),
            "settings": {
                "tiff": {"colorModel": "rgb", "byteOrder": "little", "lzw": false, "embedIcc": false, "antiAlias": "type"},
                "png": {"interlaced": true}
            }
        }),
    )
    .unwrap();
    let saved_before = app.session.active().unwrap().doc.export_settings.clone();
    let mut w = Window::default();
    match asset {
        // The Asset Export panel's gear opens the dialog on its Assets tab with the rows' Format Settings.
        Some(id) => {
            export_for_screens::open_assets(&mut app, Some(&[id]));
            set(&mut app, "__settings", json!(screen_formats::settings_format(rows.as_array().unwrap())));
        }
        None => {
            open(&mut app);
            w.press(&mut app, "Format Settings", Role::Button);
        }
    }
    assert_eq!(field(&app, "__settings"), "tiff", "gear for {alias}, asset panel={asset_panel}");
    assert_eq!(field(&app, "tab"), if asset_panel { "assets" } else { "artboards" });
    assert_eq!(field(&app, "formats"), rows, "opening the gear preserves the saved spelling and row options");
    assert_eq!(app.session.active().unwrap().doc.export_settings, saved_before, "opening settings does not save them");
    let mut expected = field(&app, "settings");
    assert_eq!(expected["tiff"]["colorModel"], "rgb", "saved RGB overrides the CMYK document default");
    assert_eq!(expected["tiff"]["lzw"], false);
    assert_eq!(expected["tiff"]["embedIcc"], false);
    assert_eq!(expected["tiff"]["antiAlias"], "type");
    assert_eq!(expected["png"]["interlaced"], true);
    expected["tiff"]["byteOrder"] = json!("big");
    set(&mut app, "settings", expected.clone());
    set(&mut app, "__settings", json!(""));
    assert_eq!(field(&app, "formats"), rows);
    try_confirm(&mut app).unwrap();
    assert_eq!(kind(&app), None, "{}", app.ui.status);
    {
        let log = log.borrow();
        let [(name, bytes)] = log.as_slice() else { panic!("expected one TIFF download for {alias}") };
        assert_eq!(name, if asset_panel { "Badge@2x.tif" } else { "Artboard-1@2x.tif" });
        let tags = big_tiff_tags(bytes); // The edited canonical settings reach the aliased row.
        assert!(tags.contains(&(259, 3, 1, 1)), "saved uncompressed option survives");
        assert!(tags.contains(&(262, 3, 1, 2)), "saved RGB survives");
        assert!(!tags.iter().any(|t| t.0 == 34675), "saved profile-off option survives");
    }
    let saved = app.run("document.exportSettings", json!({})).unwrap()["settings"].clone();
    assert_eq!(saved["formats"], rows, "export preserves the alias, scale, suffix and row override");
    assert_eq!(saved["settings"], expected, "canonical TIFF edits and other format settings persist");
    open(&mut app);
    assert_eq!(field(&app, "formats"), rows);
    assert_eq!(field(&app, "settings"), expected);
}

#[test]
fn tiff_saved_alias_gear_opens_and_edits_settings_in_screens() {
    for alias in ["tiff", "tif", "TIFF", ".tif"] {
        saved_tiff_alias_gear(alias, false);
    }
}

#[test]
fn tiff_saved_alias_gear_opens_and_edits_settings_in_asset_export() {
    for alias in ["tiff", "tif", "TIFF", ".tif"] {
        saved_tiff_alias_gear(alias, true);
    }
}

/// iOS and Android, and a saved preset made of the mobile rows, set the rows those platforms use, in
/// sub-folders by scale.
#[test]
fn a_mobile_button_or_preset_sets_the_rows() {
    let mobile = json!(fileio::screen_preset_rows("mobile").unwrap());
    let density = json!(fileio::screen_preset_rows("density").unwrap());
    for (how, preset, rows) in [("iOS", "mobile", &mobile), ("Android", "density", &density), ("Phones", "mobile", &mobile)] {
        let (mut app, _) = app(1, false);
        app.run("document.exportPresets.save", json!({"name": "Phones", "settings": {"preset": "mobile", "subfolders": true}})).unwrap();
        let mut w = Window::default();
        w.names(&mut app);
        open(&mut app);
        set(&mut app, "subfolders", json!(false));
        set(&mut app, "subfolderBy", json!("format"));
        if how == "Phones" {
            set(&mut app, "exportPreset", json!("Phones"));
        } else {
            w.press(&mut app, how, Role::Button);
        }
        assert_eq!(&field(&app, "formats"), rows, "{how}");
        assert_eq!(
            (field(&app, "preset"), field(&app, "subfolders"), field(&app, "subfolderBy")),
            (json!(preset), json!(true), json!("scale")),
            "{how}"
        );
    }
}

/// Create Sub-folders sorts the files into a folder per scale or per format; Export PDFs As ›
/// Single file writes the chosen artboards as one PDF named after the document.
#[test]
fn sub_folders_and_single_file_pdfs() {
    let (mut app, _) = app(3, false);
    let dir = temp_folder("subfolders");
    let _ = std::fs::remove_dir_all(&dir);
    let folder = dir.to_string_lossy().to_string();
    let title = app.session.active().unwrap().doc.title.clone();
    let rows = json!([
        {"format": "png", "scale": "1x", "suffix": ""},
        {"format": "png", "scale": "2x", "suffix": "@2x"},
        {"format": "pdf", "scale": "1x", "suffix": ""}
    ]);
    let files = |app: &mut VectorcraftApp, extra: &[(&str, Value)]| -> Vec<String> {
        let _ = std::fs::remove_dir_all(&dir);
        open(app);
        let base = [("folder", json!(folder)), ("select", json!("range")), ("range", json!("1-2")), ("formats", rows.clone())];
        for (k, v) in base.into_iter().chain(extra.iter().cloned()) {
            set(app, k, v);
        }
        frame(app);
        try_confirm(app).unwrap();
        files_under(&dir)
    };
    let by_scale = files(&mut app, &[("subfolders", json!(true)), ("subfolderBy", json!("scale"))]);
    assert!(by_scale.contains(&"1x/Artboard-1.png".to_string()) && by_scale.contains(&"2x/Artboard-1@2x.png".to_string()), "{by_scale:?}");
    let by_format = files(&mut app, &[("subfolders", json!(true)), ("subfolderBy", json!("format")), ("pdfs", json!("single"))]);
    let pdf = format!("pdf/{title}.pdf");
    assert_eq!(by_format, [pdf.as_str(), "png/Artboard-1.png", "png/Artboard-1@2x.png", "png/Artboard-2.png", "png/Artboard-2@2x.png"]);
    let flat = files(&mut app, &[("subfolders", json!(false)), ("pdfs", json!("multiple"))]);
    assert_eq!(flat.len(), 6);
    assert!(flat.contains(&"Artboard-2.pdf".to_string()), "{flat:?}");
    // The status line counts the files Single file writes.
    open(&mut app);
    for (k, v) in [("select", json!("range")), ("range", json!("1-2")), ("formats", rows.clone()), ("pdfs", json!("single"))] {
        set(&mut app, k, v);
    }
    let names = Window::default().names(&mut app);
    assert!(names.iter().any(|n| n.contains("Selected: 2, Total number of files to export: 5")), "{names:?}");
    // A format preset sets the rows, their settings and the sub-folders, not a prefix it lacks.
    let mut f = values(&app);
    f.insert("prefix".into(), json!("x-"));
    screen_formats::apply_preset(&mut f, &preset(&mut app, "Logo Package")).unwrap();
    assert_eq!(f["formats"].as_array().unwrap().len(), 5);
    assert_eq!(
        (&f["subfolders"], &f["subfolderBy"], &f["exportPreset"], &f["prefix"]),
        (&json!(true), &json!("format"), &json!("Logo Package"), &json!("x-"))
    );
    let _ = std::fs::remove_dir_all(&dir);
}

/// Save Preset… updates the visible naming pattern and keeps the preset's script-only settings.
#[test]
fn saving_an_applied_preset_keeps_the_keys_the_dialog_does_not_show() {
    let (mut app, _) = app(2, false);
    app.run(
        "document.exportPresets.save",
        json!({
            "name": "Repeat",
            "settings": {"formats": [{"format": "png"}], "name": "<name>-###", "counterPer": "file", "antiAlias": "none", "prefix": "a-"}
        }),
    )
    .unwrap();
    open(&mut app);
    set(&mut app, "exportPreset", json!("Repeat"));
    assert_eq!(field(&app, "name"), "<name>-###");
    set(&mut app, "name", json!("<name>-####"));
    set(&mut app, "prefix", json!("b-"));
    set(&mut app, "subfolders", json!(true));
    set(&mut app, "subfolderBy", json!("format"));
    let mut f = values(&app);
    screen_formats::preset_pick(&mut app, &mut f, PresetPick::Save("Repeat".into()));
    let saved = app.session.prefs.screen_export_presets.iter().find(|p| p.name == "Repeat").unwrap_or_else(|| panic!("{}", app.ui.status));
    let s = &saved.settings;
    assert_eq!((s.get("counterPer"), s.get("antiAlias"), s.get("name")), (Some(&json!("file")), Some(&json!("none")), Some(&json!("<name>-####"))));
    assert_eq!((s.get("prefix"), s.get("folders")), (Some(&json!("b-")), Some(&json!("format"))));
    assert_eq!(f["exportPreset"], "Repeat");
}

/// Save Preset… on an applied preset saves the dialog's Include Bleed and Include Artboard Fill.
#[test]
fn saving_an_applied_preset_keeps_its_bleed_and_fill() {
    let (mut app, _) = app(2, false);
    let settings = json!({"formats": [{"format": "png"}], "includeBleed": true, "includeArtboardFill": false});
    app.run("document.exportPresets.save", json!({"name": "Bleed", "settings": settings})).unwrap();
    open(&mut app);
    set(&mut app, "exportPreset", json!("Bleed"));
    let mut f = values(&app);
    screen_formats::preset_pick(&mut app, &mut f, PresetPick::Save("Bleed".into()));
    let saved = app.session.prefs.screen_export_presets.iter().find(|p| p.name == "Bleed").unwrap_or_else(|| panic!("{}", app.ui.status));
    let s = &saved.settings;
    assert_eq!((s.get("includeBleed"), s.get("includeArtboardFill")), (Some(&json!(true)), Some(&json!(false))));
}

#[test]
fn saved_row_with_a_numeric_suffix_opens_without_it() {
    let (mut app, _) = app(1, false);
    let doc = &mut app.session.active_mut().unwrap().doc;
    Arc::make_mut(doc).export_settings.insert("formats".into(), json!([{"format": "png", "suffix": 2}]));
    open(&mut app);
    set(&mut app, "folder", json!(std::env::temp_dir().to_string_lossy()));
    let p = export_for_screens::params(&app, &values(&app)).unwrap().pictures.unwrap();
    assert_eq!(p["formats"][0]["format"], "png");
    assert_eq!(p["formats"][0].get("suffix"), None);
}

/// Remembered settings and a preset that hold keys the export no longer reads, in a row, in a
/// format's settings and inside an object option, and settings for a format it doesn't write, open
/// without them, so the dialog's export is not refused.
#[test]
fn saved_keys_no_longer_read_are_left_out_of_the_dialog_s_export() {
    let (mut app, _) = app(1, false);
    let stale = json!({
        "formats": [{"format": "png", "scale": "2x", "noSuchOption": 1}, {"format": "pdf", "marks": {"trim": true, "noSuchMark": 1}}],
        "settings": {"png": {"noSuchSetting": true}, "dxf": {}, "pdf": {"bleed": {"top": 1, "inner": 2}}}
    });
    let Value::Object(saved) = stale.clone() else { panic!("an object") };
    std::sync::Arc::make_mut(&mut app.session.active_mut().unwrap().doc).export_settings = saved;
    let folder = temp_folder("stale");
    let check = |app: &VectorcraftApp, fields: &Map<String, Value>| {
        let p = export_for_screens::params(app, fields).unwrap().pictures.unwrap();
        app.session.check_params("document.exportForScreens", &p).unwrap_or_else(|e| panic!("{e}: {p}"));
        p
    };
    open(&mut app);
    set(&mut app, "folder", json!(folder.to_string_lossy()));
    let mut f = values(&app);
    let p = check(&app, &f);
    assert_eq!(p["formats"][0]["scale"], json!("2x"));
    assert_eq!(p["formats"][1]["marks"]["trim"], json!(true));
    screen_formats::apply_preset(&mut f, &json!({"name": "Old", "settings": stale})).unwrap();
    check(&app, &f);
    let _ = std::fs::remove_dir_all(&folder);
}

/// A preset that puts each item in its own folder (`item` or `itemFormat`, which the dialog has no
/// control for) keeps that folder mode when it is exported or saved again from the dialog, until
/// the sub-folder controls change (in the dialog or by `ui.dialog.set`).
#[test]
fn an_applied_preset_keeps_its_item_folders() {
    use craft::automation::{ControlRequest, Reply};
    for mode in ["item", "itemFormat"] {
        let (mut app, _) = app(2, false);
        app.run("document.exportPresets.save", json!({"name": "Items", "settings": {"formats": [{"format": "png"}], "folders": mode}})).unwrap();
        open(&mut app);
        let mut f = values(&app);
        screen_formats::apply_preset(&mut f, &preset(&mut app, "Items")).unwrap();
        f.insert("folder".into(), json!("out"));
        let p = export_for_screens::params(&app, &f).unwrap().pictures.unwrap();
        assert_eq!(p["folders"], json!(mode), "exported");
        screen_formats::preset_pick(&mut app, &mut f, PresetPick::Save("Items".into()));
        let saved = app.session.prefs.screen_export_presets.iter().find(|p| p.name == "Items").unwrap_or_else(|| panic!("{}", app.ui.status));
        assert_eq!(saved.settings.get("folders"), Some(&json!(mode)), "saved");

        // `ui.dialog.set` of the sub-folder controls, as a change in the dialog, ends the item folders:
        // the files go where the controls say, not into a folder per item.
        for (on, first) in [(false, "Artboard-1.png"), (true, "1x/Artboard-1.png")] {
            let dir = temp_folder(&format!("items-{mode}-{on}"));
            let _ = std::fs::remove_dir_all(&dir);
            open(&mut app);
            set(&mut app, "exportPreset", json!("Items"));
            set(&mut app, "folder", json!(dir.to_string_lossy()));
            let (req, _rx) = ControlRequest::new("ui.dialog.set", json!({"field": "subfolders", "value": on}));
            let Reply::Done(r) = crate::control::handle(&mut app, &crate::testing::ui_context(), &req) else { panic!("not done") };
            assert_eq!(r["ok"], true, "{r}");
            try_confirm(&mut app).unwrap();
            assert_eq!(files_under(&dir).first().map(String::as_str), Some(first), "subfolders {on}");
            let _ = std::fs::remove_dir_all(&dir);
        }
    }
}

/// A preset whose settings of a format are null leaves the dialog's settings of that format as they are.
#[test]
fn a_preset_with_null_format_settings_keeps_the_dialogs_own() {
    let (mut app, _) = app(1, false);
    open(&mut app);
    let mut f = values(&app);
    f.insert("settings".into(), json!({"png": {"background": "black"}}));
    let settings = json!({"formats": [{"format": "png"}], "settings": {"png": null}});
    screen_formats::apply_preset(&mut f, &json!({"name": "Null", "settings": settings})).unwrap();
    assert_eq!(f["settings"]["png"]["background"], json!("black"));
}

/// A preset whose `folders` is empty turns Create Sub-folders off whatever its `subfolders`, as
/// the export command puts every file in the folder itself; without `folders` it uses its
/// `subfolders`, and without either it keeps the dialog's sub-folders.
#[test]
fn a_preset_with_empty_folders_exports_into_the_folder() {
    let (mut app, _) = app(2, false);
    open(&mut app);
    let mut f = values(&app);
    let apply =
        |f: &mut Map<String, Value>, settings: Value| screen_formats::apply_preset(f, &json!({"name": "Empty", "settings": settings})).unwrap();
    for settings in [json!({"folders": ""}), json!({"folders": "", "subfolders": true})] {
        f.insert("subfolders".into(), json!(true));
        apply(&mut f, settings.clone());
        assert_eq!(f["subfolders"], json!(false), "{settings}");
    }
    apply(&mut f, json!({"subfolders": true}));
    assert_eq!(f["subfolders"], json!(true));
    f.insert("subfolderBy".into(), json!("format"));
    apply(&mut f, json!({}));
    assert_eq!((&f["subfolders"], &f["subfolderBy"]), (&json!(true), &json!("format")));
}

/// The Asset Export panel menu's Export Preset… writes a preset to a file and its Import Preset… adds
/// the presets of a file, which the open dialog then offers, as it does after opening the file (the
/// web's Import).
#[cfg(not(target_arch = "wasm32"))]
#[test]
fn export_preset_and_import_preset_go_through_files() {
    let dir = temp_folder("preset-files");
    std::fs::create_dir_all(&dir).unwrap();
    let file = dir.join("pack.vcexportpresets").to_string_lossy().to_string();
    let services = Services { write: Some(Box::new(|p: &str, b: &[u8]| std::fs::write(p, b).map_err(|e| e.to_string()))), ..Default::default() };
    let mut app = VectorcraftApp::new(Session::new(), services);
    let picker = crate::tests_picks::scripted(&mut app);
    app.services.read = Some(Box::new(|p: &str| std::fs::read(p).map_err(|e| e.to_string())));
    let ctx = app.ui_ctx.clone().expect("a window");
    app.run("file.new", json!({"width": 60, "height": 40})).unwrap();
    app.run("document.exportPresets.save", json!({"name": "Pack", "settings": {"formats": [{"format": "svg"}], "folders": "format"}})).unwrap();
    open(&mut app);
    let names = |app: &mut VectorcraftApp| -> Vec<String> {
        export_for_screens::export_presets(app).as_array().unwrap().iter().filter_map(|p| p["name"].as_str().map(str::to_string)).collect()
    };
    let exported = Rc::new(RefCell::new(None));
    let to = exported.clone();
    screen_formats::export_preset(&mut app, "Pack", move |_, r| *to.borrow_mut() = Some(r));
    // The save panel suggests the preset's name, not the document's.
    assert!(picker.requests().last().and_then(|p| p.file_name.as_deref()).is_some_and(|name| crate::io::has_dated_settings_filename(
        name,
        "Pack",
        "vcexportpresets"
    )));
    picker.answer_saved(&file, None);
    crate::tests_picks::poll(&mut app, &ctx);
    assert!(std::fs::metadata(&file).is_ok(), "{:?}", exported.borrow());
    app.run("document.exportPresets.delete", json!({"name": "Pack"})).unwrap();
    assert_eq!(names(&mut app), ["Logo Package", "Print-Ready PDF"]);
    let imported = Rc::new(RefCell::new(None));
    let to = imported.clone();
    screen_formats::import_presets(&mut app, move |_, r| *to.borrow_mut() = Some(r));
    picker.answer(&[&file]);
    crate::tests_picks::poll(&mut app, &ctx);
    assert_eq!(imported.borrow_mut().take(), Some(Ok(vec!["Pack".to_string()])));
    assert_eq!(app.ui.status, "Imported export presets: Pack");
    frame(&mut app);
    assert_eq!(names(&mut app), ["Logo Package", "Print-Ready PDF", "Pack"]);
    set(&mut app, "exportPreset", json!("Pack"));
    assert_eq!((field(&app, "formats")[0]["format"].clone(), field(&app, "subfolderBy")), (json!("svg"), json!("format")));
    // The file opened again: a second copy, numbered, which the open dialog offers.
    let bytes = std::fs::read(&file).unwrap();
    crate::io::open_bytes(&mut app, &file, &bytes, Some(file.clone())).unwrap();
    frame(&mut app);
    assert_eq!(kind(&app).as_deref(), Some(export_for_screens::KIND));
    assert_eq!(names(&mut app), ["Logo Package", "Print-Ready PDF", "Pack", "Pack 2"]);
    set(&mut app, "exportPreset", json!("Pack 2"));
    let _ = std::fs::remove_dir_all(&dir);
}

/// Export Preset… suggests the preset's name as a file name, as Export Library… does a library's.
#[test]
fn an_exported_preset_file_is_named_after_the_preset() {
    let name = screen_formats::preset_file_name;
    for (original, stem) in
        [("Logo Package 2", "Logo Package 2"), ("Print-Ready PDF", "Print-Ready PDF"), ("Web/App: v1.2", "Web-App- v1-2"), ("CON", "CON-")]
    {
        let file = name(original);
        assert!(crate::io::has_dated_settings_filename(&file, stem, "vcexportpresets"), "{file}");
    }
}

#[test]
fn a_non_boolean_open_location_is_refused() {
    use craft::ui::dialog::FieldRefusal;

    let (mut app, _) = app(1, false);
    open(&mut app);
    let initial = values(&app);
    let value = json!("true");
    let refusal = super::batch::refused_in::<super::export_for_screens::ExportForScreensDialog>(&app, &[("openLocation", value.clone())]);
    assert_eq!(refusal, FieldRefusal::Rejects(&value).message("openLocation"));
    assert_eq!(values(&app), initial);
}

/// A refused batch keeps the choice of folder per item, which the older field for it would replace.
#[test]
fn a_refused_batch_keeps_a_folder_per_item() {
    let (mut app, _) = app(1, false);
    open(&mut app);
    set(&mut app, "folders", json!("item"));
    let prefix = field(&app, "prefix");
    let batch = [("prefix", json!("x")), ("exportPreset", json!("Never saved"))];
    super::batch::refused_in::<super::export_for_screens::ExportForScreensDialog>(&app, &batch);
    assert_eq!((field(&app, "folders"), field(&app, "prefix")), (json!("item"), prefix));
}

/// The Asset Export panel menu's Import Preset… and Export Preset… show their file dialogs off the UI
/// thread (as sheets on macOS) and read or write the file when the dialog answers.
#[cfg(not(target_arch = "wasm32"))]
#[test]
fn preset_files_ask_off_the_ui_thread() {
    use crate::panels::asset_export;
    let mut app = VectorcraftApp::new(Session::new(), Services::default());
    let picker = crate::tests_picks::scripted_sheets(&mut app, true);
    let ctx = app.ui_ctx.clone().expect("a window");
    app.run("file.new", json!({"width": 60, "height": 40})).unwrap();
    app.run("document.exportPresets.save", json!({"name": "Pack", "settings": {"formats": [{"format": "svg"}]}})).unwrap();
    let dir = temp_folder("preset-sheets");
    std::fs::create_dir_all(&dir).unwrap();
    let file = dir.join("pack.vcexportpresets");
    std::fs::write(&file, app.run("document.exportPresets.export", json!({"names": ["Pack"]})).unwrap()["data"].as_str().unwrap()).unwrap();
    let file = file.to_string_lossy().to_string();
    app.services.read = Some(Box::new(|p: &str| std::fs::read(p).map_err(|e| e.to_string())));
    let names = |app: &VectorcraftApp| app.session.prefs.screen_export_presets.iter().map(|p| p.name.clone()).collect::<Vec<_>>();
    let doc = app.session.active().unwrap().uid;
    asset_export::preset(&mut app, doc, PresetPick::Export("Pack".into()));
    let asked = picker.requests();
    assert!(
        matches!(asked.as_slice(), [p] if p.kind == PickKind::Save && p.file_name.as_deref().is_some_and(|name| crate::io::has_dated_settings_filename(name, "Pack", "vcexportpresets"))),
        "{asked:?}"
    );
    assert!(picker.written().is_empty() && app.ui.status.is_empty(), "{}", app.ui.status);
    picker.answer_saved("/presets/pack.vcexportpresets", None);
    crate::tests_picks::poll(&mut app, &ctx);
    assert_eq!(picker.written(), ["/presets/pack.vcexportpresets"], "{}", app.ui.status);
    asset_export::preset(&mut app, doc, PresetPick::Import);
    assert!(picker.requests().last().is_some_and(|p| p.kind == PickKind::Open), "{:?}", picker.requests());
    assert_eq!(names(&app), ["Pack"]);
    picker.answer(&[&file]);
    crate::tests_picks::poll(&mut app, &ctx);
    assert_eq!(names(&app), ["Pack", "Pack 2"], "{}", app.ui.status);
    let _ = std::fs::remove_dir_all(&dir);
}
