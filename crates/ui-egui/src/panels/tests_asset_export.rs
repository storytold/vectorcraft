//! The Asset Export panel driven by control name: the shared export settings rows, the panel menu's
//! `ui.assetExport.*` commands, presets, Create Sub-folders and Open Location, and Export.

use std::cell::RefCell;
use std::rc::Rc;

use craft::keymap::CommandRef;
use craft::ui::dialog::StackDialog;
use craft::ui::menu::PanelRow;
use craft::ui::runtime::commands::CommandStates;
use serde_json::{Value, json};
use vectorcraft_engine::Session;

use super::asset_export::{menu_rows, menu_states, thumb_image};
use crate::dialogs::ExportForScreensDialog;
use crate::tests::panel_harness::Panel;
use crate::{Services, VectorcraftApp};

type Log = Rc<RefCell<Vec<(String, Vec<u8>)>>>;

const SUBFOLDERS: &str = "ui.assetExport.subfolders";
const OPEN_LOCATION: &str = "ui.assetExport.openLocation";
const APPLY_PRESET: &str = "ui.assetExport.applyPreset";

/// An app with two unstroked squares; `web` gives it a download service (recorded in the log).
fn app(web: bool) -> (VectorcraftApp, Log, [u64; 2]) {
    let log = Log::default();
    let l = log.clone();
    let mut services = Services::default();
    if web {
        services.download = Some(Box::new(move |name: &str, bytes: &[u8]| {
            l.borrow_mut().push((name.to_string(), bytes.to_vec()));
            Ok(())
        }));
    }
    #[cfg(not(target_arch = "wasm32"))]
    {
        services.write_new = Some(std::sync::Arc::new(|p, b| {
            use std::io::Write;
            match vectorcraft_engine::cmd::fileio::write_new_file_with(p, |f| f.write_all(b)) {
                Ok(()) => Ok(true),
                Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => Ok(false),
                Err(e) => Err(e.to_string()),
            }
        }));
    }
    services.write = Some(Box::new(|path, bytes| std::fs::write(path, bytes).map_err(|error| error.to_string())));
    let mut app = VectorcraftApp::new(Session::new(), services);
    app.run("file.new", json!({"width": 200, "height": 100})).unwrap();
    app.session.paint.stroke = vectorcraft_color::Paint::None;
    let mut rect = |x: f64| app.run("shape.rectangle", json!({"x": x, "y": 10, "width": 30, "height": 20})).unwrap()["id"].as_u64().unwrap();
    let ids = [rect(10.0), rect(100.0)];
    (app, log, ids)
}

/// The panel over `app`, drawn once so its document state exists.
fn panel(app: VectorcraftApp) -> Panel {
    let mut p = Panel::new(app, super::asset_export::show);
    p.frame();
    p
}

fn run(p: &Panel, id: &str, params: Value) -> Value {
    p.app().run(id, params).unwrap()
}

fn assets(app: &mut VectorcraftApp) -> Vec<Value> {
    app.run("assets.list", json!({})).unwrap()["assets"].as_array().unwrap().clone()
}

/// Draws a row carrying the selected artwork's payload above the Asset Export panel.
fn art_and_assets(app: &mut VectorcraftApp, ui: &mut egui::Ui) {
    use craft::ui::contract::{ListDrag, ShowCollection as _};
    use craft::ui::list::{List, ListRow};

    let st = app.session.active().unwrap();
    let payload = crate::panel_drag::PanelDrag::Art { document: st.uid, reverts: st.reverts, ids: st.selection.objects.clone() };
    ui.allocate_ui(egui::vec2(ui.available_width(), 80.0), |ui| {
        let keys = craft::behavior::keyed(&[0_usize], |key: &usize| *key);
        List::<usize>::new("Artwork")
            .drag_payload(move |_: &ListDrag<usize>| Some(payload.clone()))
            .show_items(ui, &keys, &mut |_, _| ListRow::new("Dragged artwork"));
    });
    super::asset_export::show(app, ui);
}

#[test]
fn asset_export_accepts_artwork_only_from_its_document() {
    let mut app = VectorcraftApp::new(Session::new(), Services::default());
    let mut rectangle = |x| {
        app.run("file.new", json!({"width": 200, "height": 100})).unwrap();
        app.run("shape.rectangle", json!({"x": x, "y": 10, "width": 30, "height": 20})).unwrap()["id"].as_u64().unwrap()
    };
    let first = rectangle(10);
    let second = rectangle(70);
    assert_eq!(first, second, "the two documents have different artwork with the same local ID");
    assert!(app.session.set_active(0));
    let source = app.session.active().unwrap().uid;

    let mut p = Panel::new(app, art_and_assets);
    let from = p.rect("Dragged artwork").center();
    let to = p.rect("No assets").center();
    p.drag_hold_role("Dragged artwork", craft::ui::contract::Role::LIST_ITEM, to - from);
    let drag = craft::ui::runtime::drag::active::<crate::panel_drag::PanelDrag>(p.ctx());
    assert!(matches!(drag.as_deref(), Some(crate::panel_drag::PanelDrag::Art { document, .. }) if *document == source));
    assert!(craft::ui::runtime::drag::mark(p.ctx()).is_some(), "Asset Export accepts the artwork before switching documents");
    assert!(p.app().session.set_active(1));
    p.frame();
    let drag = craft::ui::runtime::drag::active::<crate::panel_drag::PanelDrag>(p.ctx());
    assert!(matches!(drag.as_deref(), Some(crate::panel_drag::PanelDrag::Art { document, .. }) if *document == source));
    assert!(craft::ui::runtime::drag::mark(p.ctx()).is_none(), "Asset Export withdraws the drop indicator when the artwork is foreign");
    p.release();
    assert!(assets(&mut p.app()).is_empty(), "the foreign drag must never collect the active document's same-ID artwork");

    p.drag("Dragged artwork", "No assets", egui::Modifiers::NONE);
    let list = assets(&mut p.app());
    assert_eq!(list.len(), 1, "dropping artwork from the active document still collects it");
    assert_eq!(list[0]["nodes"], json!([second]));
}

/// The document's export settings, which the panel and Export for Screens share.
fn settings(p: &Panel) -> Value {
    run(p, "document.exportSettings", json!({}))["settings"].clone()
}

/// The settings of the saved export preset `name`.
fn saved_preset(p: &Panel, name: &str) -> Value {
    let app = p.app();
    let preset = app.session.prefs.screen_export_presets.iter().find(|x| x.name == name).expect("saved");
    serde_json::to_value(&preset.settings).unwrap()
}

/// The check of the panel-menu row `id` with `params`; `None` for a row without a check or without a state.
fn check(p: &Panel, id: &str, params: Value) -> Option<bool> {
    let mut states = CommandStates::new();
    menu_states(&p.app(), &mut states);
    // States match their rows by id and params, and a row without params holds `Null`, not `{}`.
    let command = if params == json!({}) { CommandRef::new(id) } else { CommandRef::with_params(id, params) };
    states.get(&command).and_then(|s| s.is_checked())
}

/// Whether the panel menu lists the row `id` with `params`.
fn has_row(p: &Panel, id: &str, params: Value) -> bool {
    fn walk(rows: &[PanelRow], key: &str) -> bool {
        rows.iter().any(|row| match row {
            PanelRow::Command(c) | PanelRow::Alternated(c, _) => c.key() == key,
            PanelRow::Submenu(_, rows) => walk(rows, key),
            _ => false,
        })
    }
    walk(&menu_rows(&p.app()), &CommandRef::with_params(id, params).key())
}

fn apply_preset(p: &Panel, name: &str) {
    run(p, APPLY_PRESET, json!({"name": name}));
}

/// The params of the panel menu's row for the preset `name` ("" for Custom).
fn preset_row(name: &str) -> Value {
    if name.is_empty() { json!({"name": ""}) } else { json!({"name": name, "toggle": true}) }
}

/// Picks the panel menu's row for the preset `name` ("" for Custom).
fn pick_preset(p: &Panel, name: &str) {
    assert!(has_row(p, APPLY_PRESET, preset_row(name)), "the menu lists {name:?}");
    run(p, APPLY_PRESET, preset_row(name));
}

fn preset_checked(p: &Panel, name: &str) -> bool {
    check(p, APPLY_PRESET, preset_row(name)) == Some(true)
}

fn save_changes(p: &Panel) {
    run(p, "ui.assetExport.saveChanges", json!({}));
}

/// Save As Preset…: the panel's name row, typed into.
fn save_preset_as(p: &mut Panel, name: &str) {
    run(p, "ui.assetExport.savePresetAs", json!({}));
    p.frame();
    assert!(p.shows("Name:"));
    p.type_into("Name:", name);
    if p.shows("Save") {
        p.click("Save");
    }
}

/// The values of the open Export for Screens dialog.
fn screens(app: &VectorcraftApp) -> Option<Value> {
    app.dialogs()?.with(|host| host.get::<ExportForScreensDialog>().and_then(|d| d.json_fields()))
}

/// Closes Export for Screens with OK (and runs its result) or Cancel; whether it was open.
fn close_screens(p: &Panel, ok: bool) -> bool {
    let ctx = p.ctx().clone();
    let host = p.app().dialogs().expect("a window");
    let closed = host.with(|h| if ok { h.confirm::<ExportForScreensDialog>(&ctx) } else { h.cancel::<ExportForScreensDialog>(&ctx) });
    if !ok {
        return closed;
    }
    crate::dialogs::host::pump(&mut p.app(), &ctx);
    // The dialog holds its OK: the pump accepts the filed answer, and OK then closes it with it.
    if closed || !host.with(|h| h.confirm::<ExportForScreensDialog>(&ctx)) {
        return closed;
    }
    crate::dialogs::host::pump(&mut p.app(), &ctx);
    true
}

/// Delivers the scripted pick's answer to the panel's pending export.
#[cfg(not(target_arch = "wasm32"))]
fn finish_pick(p: &Panel) {
    let ctx = p.ctx().clone();
    crate::tests::picks::poll(&mut p.app(), &ctx);
}

/// Picks `to` in the format select named `select` (the first row's "Format", or "3D Format:").
fn pick_format(p: &mut Panel, select: &str, to: &str) {
    p.click(select);
    p.click(to);
}

fn decoded(format: craft_image_codecs::Format, bytes: &[u8]) -> image::DynamicImage {
    craft_image_codecs::decode_as(format, bytes)
        .map(|__cimg| {
            let (__w, __h) = __cimg.dimensions();
            match (__cimg.layout(), __cimg.sample_type()) {
                (craft_image_codecs::ChannelLayout::Gray, craft_image_codecs::SampleType::U8) => {
                    image::DynamicImage::ImageLuma8(image::GrayImage::from_raw(__w, __h, __cimg.into_data()).unwrap())
                }
                (craft_image_codecs::ChannelLayout::GrayA, craft_image_codecs::SampleType::U8) => {
                    image::DynamicImage::ImageLumaA8(image::GrayAlphaImage::from_raw(__w, __h, __cimg.into_data()).unwrap())
                }
                (craft_image_codecs::ChannelLayout::Rgb, craft_image_codecs::SampleType::U8) => {
                    image::DynamicImage::ImageRgb8(image::RgbImage::from_raw(__w, __h, __cimg.into_data()).unwrap())
                }
                _ => image::DynamicImage::ImageRgba8(image::RgbaImage::from_raw(__w, __h, __cimg.to_rgba8()).unwrap()),
            }
        })
        .unwrap()
}

#[test]
fn the_rows_are_the_shared_export_settings() {
    let (mut app, log, [a, b]) = app(true);
    app.run("assets.add", json!({"ids": [a, b]})).unwrap();
    let mut p = panel(app);
    // + Add Scale adds a 2x row to the document's export settings (Export for Screens' too).
    p.click("+ Add Scale");
    let saved = settings(&p);
    assert_eq!(saved["formats"].as_array().unwrap().len(), 2);
    assert_eq!(saved["formats"][1]["scale"], "2x");
    run(&p, "file.exportForScreens", json!({}));
    assert_eq!(screens(&p.app()).unwrap()["formats"][1]["scale"], "2x");
    assert!(close_screens(&p, false));
    // A preset set by an agent shows as its rows.
    run(&p, "assets.settings.set", json!({"preset": "mobile"}));
    p.frame();
    // "@3x" is the third row's Suffix: a field's text, not a name.
    assert!(p.shows("iOS") && p.shows_value("@3x"));
    // Export (nothing selected: every asset) downloads one zip on the web.
    p.click("Export");
    let log = log.borrow();
    assert_eq!(log.len(), 1);
    assert_eq!(log[0].0, "Untitled-1.zip");
}

/// Two identical rows write one file of an asset: the web downloads it as itself, not as a ZIP.
#[test]
fn identical_rows_download_one_asset_as_itself() {
    let (mut app, log, [a, _]) = app(true);
    app.run("assets.add", json!({"ids": [a]})).unwrap();
    let row = json!({"format": "png", "scale": "1x", "suffix": ""});
    app.run("assets.settings.set", json!({"formats": [row.clone(), row], "subfolders": false})).unwrap();
    let mut p = panel(app);
    p.click("Export");
    let log = log.borrow();
    let downloads: Vec<&str> = log.iter().map(|(n, _)| n.as_str()).collect();
    assert_eq!(downloads.len(), 1, "{downloads:?}");
    assert!(downloads[0].ends_with(".png"), "{downloads:?}");
}

/// The panel menu applies and saves presets, and lists presets imported while it is open.
#[test]
fn the_preset_menu_applies_saves_and_lists_presets() {
    let (mut app, _, [a, _]) = app(true);
    app.run("assets.add", json!({"ids": [a]})).unwrap();
    let mut p = panel(app);
    assert!(!p.shows("Export Preset:"));
    apply_preset(&p, "Logo Package");
    let applied = settings(&p);
    assert_eq!(applied["formats"].as_array().map(Vec::len), Some(5), "{applied}");
    assert!(preset_checked(&p, "Logo Package"), "the menu checks the applied preset");
    // Save: the shared settings under a name of their own.
    save_preset_as(&mut p, "Mine");
    let mine = saved_preset(&p, "Mine");
    assert_eq!(mine["formats"], applied["formats"]);
    // Create Sub-folders, off after a preset that sorts by format, is saved with it.
    assert_eq!((mine.get("folders"), mine.get("subfolders")), (Some(&json!("format")), Some(&json!(false))), "{mine:?}");
    assert!(preset_checked(&p, "Mine"), "the menu checks the saved preset");
    // A preset file opened while the panel shows (the web's Import) is in its menu.
    let data = run(&p, "document.exportPresets.export", json!({"names": ["Mine"]}))["data"].as_str().unwrap().to_string();
    crate::io::open_bytes(&mut p.app(), "pack.vcexportpresets", data.as_bytes(), None).unwrap();
    assert!(has_row(&p, APPLY_PRESET, preset_row("Mine 2")));
    // A mobile preset with no sub-folders is saved again with no sub-folders.
    run(&p, "document.exportPresets.save", json!({"name": "Flat", "settings": {"preset": "mobile", "folders": "none"}}));
    apply_preset(&p, "Flat");
    save_preset_as(&mut p, "Flat Again");
    let again = saved_preset(&p, "Flat Again");
    assert_eq!(
        (again.get("preset"), again.get("folders"), again.get("subfolders")),
        (Some(&json!("mobile")), Some(&json!("none")), Some(&json!(false))),
        "{again:?}"
    );
}

/// With the framework's comfortable gaps between items on a line and between stacked rows, the panel's format rows
/// and its Save As Preset name field stay inside the panel, and the name typed there saves the preset.
#[test]
fn save_as_preset_stays_in_the_panel_with_the_comfortable_gaps() {
    use crate::tests::panel_harness::ROOM;
    use craft::ui::contract::Role;
    crate::theme::with_comfortable_gaps(|| {
        let (mut app, _, [a, _]) = app(true);
        app.run("assets.add", json!({"ids": [a]})).unwrap();
        let mut p = panel(app);
        apply_preset(&p, "Logo Package");
        let applied = settings(&p);
        run(&p, "ui.assetExport.savePresetAs", json!({}));
        p.frame();
        let name = p.rect_role("Name:", Role::TEXT_INPUT);
        assert!(name.right() <= ROOM.x, "the name field {name:?} runs past the panel");
        let format = p.rect_role("Format", Role::COMBO_BOX);
        assert!(format.right() <= ROOM.x, "the first format row's Format {format:?} runs past the panel");
        save_preset_as(&mut p, "Mine");
        assert_eq!(saved_preset(&p, "Mine")["formats"], applied["formats"]);
    });
}

#[test]
fn the_panel_saves_mobile_preset_without_subfolders() {
    let (mut app, _, [a, _]) = app(true);
    app.run("assets.add", json!({"ids": [a]})).unwrap();
    let asset = app.run("assets.list", json!({})).unwrap()["assets"][0]["id"].as_u64().unwrap();
    app.run("assets.settings.set", json!({"preset": "mobile", "subfolders": false})).unwrap();
    let mut p = panel(app);
    save_preset_as(&mut p, "Flat Mobile");

    let saved = saved_preset(&p, "Flat Mobile");
    assert_eq!(saved.get("folders"), Some(&json!("none")));
    assert_eq!(saved.get("subfolders"), Some(&json!(false)));

    let out = run(&p, "document.exportForScreens", json!({"exportPreset": "Flat Mobile", "assets": [asset]}));
    let files = out["files"].as_array().unwrap();
    assert_eq!(files.len(), 3, "{out}");
    assert!(files.iter().all(|f| !f["name"].as_str().unwrap().contains('/')), "{out}");

    run(&p, "assets.settings.set", json!({"exportPreset": "Flat Mobile"}));
    let shared = settings(&p);
    assert_eq!(shared["folders"], "none");
    assert_eq!(shared["subfolders"], false);
}

#[test]
fn asset_export_preserves_applied_preset_naming_and_folders_when_saving() {
    let (mut app, _, [a, _]) = app(true);
    app.run("assets.add", json!({"ids": [a]})).unwrap();
    let asset = app.run("assets.list", json!({})).unwrap()["assets"][0]["id"].as_u64().unwrap();
    let original = json!({
        "formats": [{"format": "svg"}],
        "name": "<name>-###",
        "folders": "format",
        "counterStart": 7,
        "counterPer": "file",
        "includeBleed": true,
    });
    app.run("document.exportPresets.save", json!({"name": "Named Assets", "settings": original})).unwrap();
    let before = app.run("document.exportForScreens", json!({"exportPreset": "Named Assets", "assets": [asset]})).unwrap();

    let p = panel(app);
    apply_preset(&p, "Named Assets");
    assert!(preset_checked(&p, "Named Assets"));
    save_changes(&p);

    let saved = saved_preset(&p, "Named Assets");
    for key in ["name", "folders", "counterStart", "counterPer", "includeBleed"] {
        assert_eq!(saved.get(key), original.get(key), "{key}: {saved:?}");
    }
    let file = run(&p, "document.exportPresets.export", json!({"names": ["Named Assets"]}));
    let data: Value = serde_json::from_str(file["data"].as_str().unwrap()).unwrap();
    for key in ["name", "folders", "counterStart", "counterPer", "includeBleed"] {
        assert_eq!(data["presets"][0]["settings"].get(key), original.get(key), "{key}: {data}");
    }
    let after = run(&p, "document.exportForScreens", json!({"exportPreset": "Named Assets", "assets": [asset]}));
    assert_eq!(after["files"][0]["name"], before["files"][0]["name"]);
}

#[test]
fn asset_export_replaces_applied_format_choice_when_saving() {
    let (mut app, _, _) = app(true);
    app.run(
        "document.exportPresets.save",
        json!({
            "name": "Named Rows",
            "settings": {"formats": [{"format": "svg"}], "name": "<name>-###"}
        }),
    )
    .unwrap();
    let p = panel(app);
    apply_preset(&p, "Named Rows");
    run(&p, "assets.settings.set", json!({"preset": "mobile"}));
    save_changes(&p);

    let saved = saved_preset(&p, "Named Rows");
    assert_eq!(saved.get("preset"), Some(&json!("mobile")));
    assert!(saved.get("formats").is_none(), "{saved:?}");
    assert_eq!(saved.get("name"), Some(&json!("<name>-###")));

    run(&p, "assets.settings.set", json!({"exportPreset": "Named Rows"}));
    run(&p, "file.exportForScreens", json!({}));
    assert_eq!(screens(&p.app()).unwrap()["formats"], json!(vectorcraft_engine::cmd::fileio::screen_preset_rows("mobile").unwrap()));
    assert!(close_screens(&p, false));

    run(&p, "document.exportPresets.save", json!({"name": "Mobile First", "settings": {"preset": "mobile", "name": "<name>-###"}}));
    apply_preset(&p, "Mobile First");
    run(&p, "assets.settings.set", json!({"formats": [{"format": "svg"}]}));
    save_changes(&p);
    let saved = saved_preset(&p, "Mobile First");
    assert_eq!(saved.get("formats"), Some(&json!([{"format": "svg"}])));
    assert!(saved.get("preset").is_none(), "{saved:?}");
    assert_eq!(saved.get("name"), Some(&json!("<name>-###")));
}

#[test]
fn asset_export_saves_changed_rows_with_applied_preset_fields() {
    let (mut app, _, _) = app(true);
    let original = json!({
        "formats": [{"format": "svg"}],
        "name": "<name>-###",
        "counterStart": 7,
        "counterPer": "file",
        "folder": "exports",
        "includeBleed": true,
    });
    app.run("document.exportPresets.save", json!({"name": "Named Rows", "settings": original})).unwrap();
    let p = panel(app);
    apply_preset(&p, "Named Rows");
    run(&p, "assets.settings.set", json!({"formats": [{"format": "png", "scale": "2x"}]}));
    save_changes(&p);

    let saved = saved_preset(&p, "Named Rows");
    assert_eq!(saved["formats"], json!([{"format": "png", "scale": "2x"}]));
    for key in ["name", "counterStart", "counterPer", "folder", "includeBleed"] {
        assert_eq!(saved.get(key), original.get(key), "{key}: {saved:?}");
    }
}

#[test]
fn asset_export_saves_changed_subfolders_from_applied_preset() {
    let (mut app, _, _) = app(true);
    app.run("document.exportPresets.save", json!({"name": "Grouped Mobile", "settings": {"preset": "mobile", "folders": "format"}})).unwrap();
    let p = panel(app);
    apply_preset(&p, "Grouped Mobile");
    run(&p, "assets.settings.set", json!({"subfolders": true}));
    assert_eq!(settings(&p)["folders"], "rows");
    save_changes(&p);

    let saved = saved_preset(&p, "Grouped Mobile");
    assert_eq!(saved.get("folders"), Some(&json!("rows")));
    assert_eq!(saved.get("subfolders"), Some(&json!(true)));
    run(&p, "assets.settings.set", json!({"exportPreset": "Grouped Mobile"}));
    assert_eq!(settings(&p)["folders"], "rows");
}

#[test]
fn asset_export_preserves_applied_mobile_preset_folder_choice() {
    let (mut app, _, _) = app(true);
    app.run("document.exportPresets.save", json!({"name": "Mobile by Format", "settings": {"preset": "mobile", "folders": "format"}})).unwrap();
    let p = panel(app);
    apply_preset(&p, "Mobile by Format");
    assert!(preset_checked(&p, "Mobile by Format"));
    save_changes(&p);
    let saved = saved_preset(&p, "Mobile by Format");
    assert_eq!(saved.get("folders"), Some(&json!("format")));
    assert_eq!(saved.get("subfolders"), Some(&json!(false)));
}

/// Custom, and the checked preset chosen again, turn the preset off: Custom is then the checked row, the commands
/// that act on the preset are off, and the settings stay as they are, later changes included.
#[test]
fn custom_or_the_checked_preset_turns_the_preset_off() {
    let (mut app, _, _) = app(true);
    app.run("document.exportPresets.save", json!({"name": "Pack", "settings": {"formats": [{"format": "svg"}]}})).unwrap();
    let p = panel(app);
    let enabled = |name: &str| {
        let mut states = CommandStates::new();
        menu_states(&p.app(), &mut states);
        states.get(&CommandRef::new(format!("ui.assetExport.{name}"))).is_some_and(|s| s.is_enabled())
    };
    assert!(preset_checked(&p, ""), "no preset is applied at first");
    for (name, off) in [("Logo Package", "Logo Package"), ("Pack", "Pack"), ("Logo Package", ""), ("Pack", "")] {
        pick_preset(&p, name);
        assert!(preset_checked(&p, name) && !preset_checked(&p, ""), "{name} is applied");
        assert!(enabled("exportPreset"), "{name} can be exported");
        run(&p, "assets.settings.set", json!({"formats": [{"format": "png", "scale": "3x"}]}));
        let before = settings(&p);
        pick_preset(&p, off);
        assert!(preset_checked(&p, "") && !preset_checked(&p, name), "{name} is turned off by {off:?}");
        assert_eq!(settings(&p), before, "turning {name} off by {off:?} keeps the settings");
        for command in ["saveChanges", "deletePreset", "exportPreset"] {
            assert!(!enabled(command), "{command} has no preset to act on");
        }
    }
}

/// Without `toggle`, `ui.assetExport.applyPreset` applies the preset it names again and sets its rows back.
#[test]
fn applying_the_applied_preset_again_restores_its_settings() {
    let (app, _, _) = app(true);
    let p = panel(app);
    apply_preset(&p, "Logo Package");
    let applied = settings(&p);
    run(&p, "assets.settings.set", json!({"formats": [{"format": "png", "scale": "3x"}]}));
    assert_ne!(settings(&p), applied);
    apply_preset(&p, "Logo Package");
    assert!(preset_checked(&p, "Logo Package"));
    assert_eq!(settings(&p), applied);
}

/// Deleting a saved preset turns it off in every document that had it applied, so a preset saved later under the same
/// name is not checked there and picking it applies it.
#[test]
fn a_deleted_preset_is_turned_off_in_every_document() {
    let (mut app, _, _) = app(true);
    let pack = |format: &str| json!({"name": "Pack", "settings": {"formats": [{"format": format}]}});
    app.run("document.exportPresets.save", pack("svg")).unwrap();
    let p = panel(app);
    let first = p.app().session.active_index().unwrap();
    pick_preset(&p, "Pack");
    run(&p, "file.new", json!({"width": 200, "height": 100}));
    pick_preset(&p, "Pack");
    run(&p, "document.exportPresets.delete", json!({"name": "Pack"}));
    assert!(preset_checked(&p, ""));
    run(&p, "document.exportPresets.save", pack("pdf"));
    assert!(preset_checked(&p, "") && !preset_checked(&p, "Pack"), "the active document has no preset applied");
    p.app().session.set_active(first);
    assert!(preset_checked(&p, "") && !preset_checked(&p, "Pack"), "nor has the other one");
    pick_preset(&p, "Pack");
    assert!(preset_checked(&p, "Pack"));
    assert_eq!(settings(&p)["formats"][0]["format"], "pdf", "the pick applies the new preset");
}

/// A batch that deletes the applied preset and saves another under its name turns the preset off, so the next pick
/// applies the new one. So does a batch that ran straight on the session before that pick.
#[test]
fn a_preset_replaced_in_a_batch_is_turned_off() {
    let (mut app, _, _) = app(true);
    let pack = |format: &str| json!({"name": "Pack", "settings": {"formats": [{"format": format}]}});
    let replace = |format: &str| {
        json!({"commands": [
            {"command": "document.exportPresets.delete", "params": {"name": "Pack"}},
            {"command": "document.exportPresets.save", "params": pack(format)}
        ]})
    };
    app.run("document.exportPresets.save", pack("svg")).unwrap();
    let p = panel(app);
    pick_preset(&p, "Pack");
    run(&p, "command.batch", replace("pdf"));
    assert!(preset_checked(&p, "") && !preset_checked(&p, "Pack"), "the new preset is not applied yet");
    pick_preset(&p, "Pack");
    assert!(preset_checked(&p, "Pack"));
    assert_eq!(settings(&p)["formats"][0]["format"], "pdf", "the pick applies the new preset");

    p.app().session.execute("command.batch", &replace("jpg")).unwrap();
    pick_preset(&p, "Pack");
    assert!(preset_checked(&p, "Pack"));
    assert_eq!(settings(&p)["formats"][0]["format"], "jpg", "the pick after a batch outside the app's own run");
}

/// The menu command refuses params without a preset name, a name that is no preset's and a `toggle` that is not a
/// boolean (null included), and keeps the applied preset.
#[test]
fn applying_a_preset_with_bad_params_is_an_error() {
    let (app, _, _) = app(true);
    let p = panel(app);
    apply_preset(&p, "Logo Package");
    for bad in [
        json!({}),
        json!({"name": 3}),
        json!({"name": "Never saved"}),
        json!({"name": "Logo Package", "toggle": "yes"}),
        json!({"name": "Logo Package", "toggle": null}),
        json!({"name": "", "toggle": null}),
    ] {
        assert!(p.app().run(APPLY_PRESET, bad.clone()).is_err(), "{bad}");
        assert!(preset_checked(&p, "Logo Package"), "{bad} keeps the preset");
    }
}

#[test]
fn the_preset_menu_saves_changes_and_opens_import_and_export() {
    let (mut app, log, _) = app(true);
    app.run("document.exportPresets.save", json!({"name": "Pack", "settings": {"formats": [{"format": "svg"}]}})).unwrap();
    let picker = crate::tests::picks::scripted(&mut app);
    let p = panel(app);
    apply_preset(&p, "Pack");
    assert!(preset_checked(&p, "Pack"));
    run(&p, "assets.settings.set", json!({"formats": [{"format": "png", "scale": "2x"}]}));
    save_changes(&p);
    assert_eq!(saved_preset(&p, "Pack")["formats"][0]["format"], "png");
    run(&p, "ui.assetExport.exportPreset", json!({}));
    assert!(crate::io::has_dated_settings_filename(&log.borrow()[0].0, "Pack", "vcexportpresets"));
    run(&p, "ui.assetExport.importPreset", json!({}));
    assert_eq!(picker.requests().len(), 1, "Import Preset… asks for a file");
}

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn export_writes_into_the_picked_folder() {
    let dir = vectorcraft_testkit::TempDir::new("asset-panel");
    let folder = dir.to_string_lossy().replace('\\', "/");
    let (mut app, _, [a, _]) = app(false);
    let picker = crate::tests::picks::scripted(&mut app);
    app.run("assets.add", json!({"ids": [a], "name": "Badge"})).unwrap();
    let mut p = panel(app);
    p.click("Export");
    picker.answer(&[&folder]);
    finish_pick(&p);
    // Create Sub-folders is on by default: the 1x row's folder.
    assert!(dir.join("1x").join("Badge.png").is_file(), "{:?}", std::fs::read_dir(&dir).map(|d| d.count()));
}

/// The panel menu's Create Sub-folders and Open Location after Export are check rows, on by
/// default, that change the settings the panel shares with Export for Screens, and the panel's
/// Export follows them.
#[cfg(not(target_arch = "wasm32"))]
#[test]
fn the_menu_sets_create_subfolders_and_open_location_and_export_follows_them() {
    let dir = vectorcraft_testkit::TempDir::new("asset-panel-menu");
    let folder = dir.to_string_lossy().replace('\\', "/");
    let (mut app, _, [a, _]) = app(false);
    let picker = crate::tests::picks::scripted(&mut app);
    let shown = Rc::new(RefCell::new(Vec::<String>::new()));
    let s = shown.clone();
    app.services.reveal = Some(Box::new(move |path: &str| {
        s.borrow_mut().push(path.to_string());
        Ok(())
    }));
    app.run("assets.add", json!({"ids": [a], "name": "Badge"})).unwrap();
    let mut p = panel(app);
    assert_eq!((check(&p, SUBFOLDERS, json!({})), check(&p, OPEN_LOCATION, json!({}))), (Some(true), Some(true)));
    assert!(has_row(&p, "ui.assetExport.formatSettings", json!({})));
    let export = |p: &mut Panel| {
        p.click("Export");
        picker.answer(&[&folder]);
        finish_pick(p);
    };
    // Both on: the 1x row's folder, and the file manager shows the file.
    export(&mut p);
    assert!(dir.join("1x").join("Badge.png").is_file());
    assert_eq!(shown.borrow().len(), 1);
    // Both turned off.
    run(&p, SUBFOLDERS, json!({}));
    run(&p, OPEN_LOCATION, json!({}));
    let shared = settings(&p);
    assert_eq!((&shared["subfolders"], &shared["openLocation"]), (&json!(false), &json!(false)), "{shared}");
    assert_eq!((check(&p, SUBFOLDERS, json!({})), check(&p, OPEN_LOCATION, json!({}))), (Some(false), Some(false)));
    // Export for Screens opens on the same choices.
    run(&p, "file.exportForScreens", json!({}));
    let d = screens(&p.app()).unwrap();
    assert_eq!((&d["subfolders"], &d["openLocation"]), (&json!(false), &json!(false)));
    assert!(close_screens(&p, false));
    let _ = std::fs::remove_dir_all(&dir);
    export(&mut p);
    assert!(dir.join("Badge.png").is_file() && !dir.join("1x").exists());
    assert_eq!(shown.borrow().len(), 1, "no file manager after export");
    // Create Sub-folders on again: a folder per row.
    run(&p, SUBFOLDERS, json!({}));
    let shared = settings(&p);
    assert_eq!((&shared["subfolders"], &shared["folders"]), (&json!(true), &json!("rows")), "{shared}");
    // Only true and false are taken.
    for bad in [json!({"openLocation": "yes"}), json!({"subfolders": 1})] {
        assert!(p.app().run("assets.settings.set", bad.clone()).is_err(), "{bad}");
    }
}

/// A folder per format, remembered by Export for Screens or a preset, is used by the panel's Export
/// too.
#[cfg(not(target_arch = "wasm32"))]
#[test]
fn export_uses_a_remembered_folder_per_format() {
    let dir = vectorcraft_testkit::TempDir::new("asset-panel-format");
    let folder = dir.to_string_lossy().replace('\\', "/");
    let (mut app, _, [a, _]) = app(false);
    let picker = crate::tests::picks::scripted(&mut app);
    let asset = app.run("assets.add", json!({"ids": [a], "name": "Badge"})).unwrap()["assets"][0].clone();
    // An export as Export for Screens sends it with Create Sub-folders by Format, which the
    // document remembers.
    let formats = json!([{"format": "png"}, {"format": "svg"}]);
    app.run("document.exportForScreens", json!({"assets": [asset], "formats": formats, "folders": "format", "subfolders": false})).unwrap();
    let mut p = panel(app);
    assert_eq!(check(&p, SUBFOLDERS, json!({})), Some(true));
    p.click("Export");
    picker.answer(&[&folder]);
    finish_pick(&p);
    assert!(dir.join("png").join("Badge.png").is_file() && dir.join("svg").join("Badge.svg").is_file());
}

/// Remembered empty folders are none, as an export reads them: Create Sub-folders is off in the
/// panel menu and in Export for Screens.
#[test]
fn empty_remembered_folders_are_create_subfolders_off() {
    let (mut app, _, [a, _]) = app(true);
    let asset = app.run("assets.add", json!({"ids": [a]})).unwrap()["assets"][0].clone();
    app.run("document.exportForScreens", json!({"assets": [asset], "formats": [{"format": "svg"}], "folders": "", "subfolders": true})).unwrap();
    let p = panel(app);
    assert_eq!(check(&p, SUBFOLDERS, json!({})), Some(false));
    run(&p, "file.exportForScreens", json!({}));
    assert_eq!(screens(&p.app()).unwrap()["subfolders"], false);
}

/// Open Location after Export turned off in a document without settings leaves Create Sub-folders
/// on, in the panel menu and in Export for Screens.
#[test]
fn open_location_off_leaves_create_subfolders_on() {
    let (app, _, _) = app(false);
    let p = panel(app);
    run(&p, OPEN_LOCATION, json!({}));
    assert_eq!((check(&p, SUBFOLDERS, json!({})), check(&p, OPEN_LOCATION, json!({}))), (Some(true), Some(false)));
    run(&p, "file.exportForScreens", json!({}));
    let d = screens(&p.app()).unwrap();
    assert_eq!((&d["subfolders"], &d["openLocation"]), (&json!(true), &json!(false)));
}

/// Editing the rows of a document without a Create Sub-folders choice keeps it on, in Export for
/// Screens too; a preset that turns it off shows it off, and the menu turns it on again.
#[test]
fn row_edits_keep_create_subfolders_on_and_a_preset_can_turn_it_off() {
    let (mut app, _, [a, _]) = app(true);
    app.run("assets.add", json!({"ids": [a]})).unwrap();
    let mut p = panel(app);
    p.click("+ Add Scale");
    assert_eq!(check(&p, SUBFOLDERS, json!({})), Some(true));
    run(&p, "file.exportForScreens", json!({}));
    assert_eq!(screens(&p.app()).unwrap()["subfolders"], true);
    assert!(close_screens(&p, false));
    // Logo Package sorts by format: checked, as in Export for Screens. Turned off, the sorting
    // ends; turned on again, a folder per row.
    run(&p, "assets.settings.set", json!({"exportPreset": "Logo Package"}));
    assert_eq!(check(&p, SUBFOLDERS, json!({})), Some(true));
    run(&p, SUBFOLDERS, json!({}));
    let shared = settings(&p);
    assert_eq!((&shared["subfolders"], &shared["folders"]), (&json!(false), &json!("none")), "{shared}");
    run(&p, "file.exportForScreens", json!({}));
    assert_eq!(screens(&p.app()).unwrap()["subfolders"], false);
    assert!(close_screens(&p, false));
    run(&p, SUBFOLDERS, json!({}));
    let shared = settings(&p);
    assert_eq!((&shared["subfolders"], &shared["folders"]), (&json!(true), &json!("rows")), "{shared}");
    assert_eq!(check(&p, SUBFOLDERS, json!({})), Some(true));
    // The web downloads the files: the menu has no Open Location after Export.
    assert!(!has_row(&p, OPEN_LOCATION, json!({})));
}

/// Format Settings… in the panel menu opens Export for Screens on its Assets tab, showing the
/// first row's format settings.
#[test]
fn format_settings_opens_the_first_rows_format_settings() {
    let (mut app, _, [a, b]) = app(true);
    app.run("assets.add", json!({"ids": [a, b], "multiple": true})).unwrap();
    app.run("assets.settings.set", json!({"formats": [{"format": "jpeg"}, {"format": "svg"}]})).unwrap();
    let p = panel(app);
    run(&p, "ui.assetExport.formatSettings", json!({}));
    let d = screens(&p.app()).expect("Export for Screens");
    assert_eq!((&d["tab"], &d["__settings"]), (&json!("assets"), &json!("jpg")));
    assert_eq!(d["assets"].as_array().map(Vec::len), Some(2));
}

/// The gear, the screen button and the menu's Format Settings… open Export for Screens with the panel's 3D assets
/// checked beside the others, and its OK downloads both. For 3D assets alone the format rows and both ways to Format
/// Settings are off, and the screen button still exports them.
#[test]
fn export_for_screens_takes_the_panels_3d_assets() {
    let (mut app, log, [a, b]) = app(true);
    app.run("select.set", json!({"ids": [a]})).unwrap();
    app.run("effect.apply", json!({"effect": "threeD.extrude", "params": {"depth": 20}})).unwrap();
    app.run("layer.setProps", json!({"id": a, "name": "Box"})).unwrap();
    app.run("assets.add3D", json!({"ids": [a]})).unwrap();
    let mut p = panel(app);
    const FORMAT_SETTINGS: &str = "ui.assetExport.formatSettings";
    let menu_on = |p: &Panel| {
        let mut states = CommandStates::new();
        menu_states(&p.app(), &mut states);
        states.get(&CommandRef::new(FORMAT_SETTINGS)).expect("a state").is_enabled()
    };
    let downloads = || log.borrow_mut().drain(..).map(|(name, _)| name).collect::<Vec<_>>();
    // The document's only asset is 3D.
    assert!(["Format Settings", "iOS", "Android", "+ Add Scale"].iter().all(|name| !p.enabled(name)));
    assert!(!menu_on(&p));
    assert!(p.app().run(FORMAT_SETTINGS, json!({})).unwrap_err().contains("3D Format"));
    assert!(screens(&p.app()).is_none());
    p.click("Export for Screens…");
    let mesh = asset_ids(&mut p.app());
    assert_eq!(screens(&p.app()).expect("Export for Screens")["assets"], json!(mesh));
    assert!(close_screens(&p, true));
    assert_eq!(downloads(), ["Box.usda"]);

    run(&p, "assets.add", json!({"ids": [b], "name": "Flat"}));
    p.frame();
    assert!(p.enabled("Format Settings") && menu_on(&p));
    let ids = asset_ids(&mut p.app());
    for way in ["Format Settings", "Export for Screens…", FORMAT_SETTINGS] {
        if way == FORMAT_SETTINGS {
            run(&p, way, json!({}));
        } else {
            p.click(way);
        }
        assert_eq!(screens(&p.app()).expect("Export for Screens")["assets"], json!(ids), "{way}");
        assert!(close_screens(&p, true), "{way}");
        assert_eq!(downloads(), ["Box.usda", "Flat.png"], "{way}");
    }
    // Without the picture asset the rows are off again.
    run(&p, "assets.remove", json!({"assets": [ids[1]]}));
    p.frame();
    assert!(!p.enabled("Format Settings"));
}

#[test]
fn tiff_dropdown_exports_only_the_selected_asset_and_shares_settings() {
    let (mut app, log, [a, b]) = app(true);
    app.run("paint.setFill", json!({"ids": [a], "color": "#c03020"})).unwrap();
    app.run("paint.setFill", json!({"ids": [b], "color": "#2040c0"})).unwrap();
    app.run("assets.add", json!({"ids": [a], "name": "Badge"})).unwrap();
    app.run("assets.add", json!({"ids": [b], "name": "Other"})).unwrap();
    app.run(
        "assets.settings.set",
        json!({
            "formats": [{"format": "png", "scale": "2x", "suffix": "@2x"}],
            "settings": {"tiff": {"byteOrder": "big", "lzw": false, "embedIcc": false}}
        }),
    )
    .unwrap();
    let mut p = panel(app);
    pick_format(&mut p, "Format", "TIFF");
    let saved = settings(&p);
    assert_eq!(saved["formats"], json!([{"format": "tiff", "scale": "2x", "suffix": "@2x"}]));
    p.click("Badge");
    p.click("Export 1 Selected");
    {
        let log = log.borrow();
        let [(name, bytes)] = log.as_slice() else { panic!("expected only the selected asset") };
        assert_eq!(name, "Badge@2x.tif");
        assert_eq!(&bytes[..4], b"MM\0*", "the saved TIFF byte order reaches asset export");
        let img = decoded(craft_image_codecs::Format::Tiff, bytes).to_rgba8();
        assert_eq!(img.dimensions(), (60, 40), "the selected 30x20 asset at 2x");
        let pixel = img.get_pixel(30, 20).0;
        assert!(pixel[0] > pixel[1] && pixel[0] > pixel[2] && pixel[3] == 255, "the red Badge, not the blue Other asset: {pixel:?}");
    }
    run(&p, "file.exportForScreens", json!({}));
    let d = screens(&p.app()).unwrap();
    assert_eq!(d["formats"], saved["formats"]);
    assert_eq!(d["settings"]["tiff"]["byteOrder"], "big");
    assert_eq!(d["settings"]["tiff"]["lzw"], false);
    assert_eq!(d["settings"]["tiff"]["embedIcc"], false);
}

/// TIFF tag 262 identifies RGB (2) or separated CMYK (5), independently of a decoder's conversion.
fn tiff_photometric(bytes: &[u8]) -> u16 {
    let big = match &bytes[..4] {
        b"II*\0" => false,
        b"MM\0*" => true,
        magic => panic!("not TIFF: {magic:?}"),
    };
    let short = |at: usize| {
        let b = bytes[at..at + 2].try_into().unwrap();
        if big { u16::from_be_bytes(b) } else { u16::from_le_bytes(b) }
    };
    let long = |at: usize| {
        let b = bytes[at..at + 4].try_into().unwrap();
        if big { u32::from_be_bytes(b) } else { u32::from_le_bytes(b) }
    };
    let dir = long(4) as usize;
    let entry = (0..usize::from(short(dir))).map(|i| dir + 2 + 12 * i).find(|&at| short(at) == 262).expect("PhotometricInterpretation");
    assert_eq!((short(entry + 2), long(entry + 4)), (3, 1), "one SHORT");
    short(entry + 8)
}

/// Remembered format settings that hold keys the export no longer reads, and settings for a format
/// it doesn't write, are left out of the panel's export, so it is not refused.
#[test]
fn export_leaves_out_remembered_keys_no_longer_read() {
    let (mut app, log, [a, _]) = app(true);
    app.run("assets.add", json!({"ids": [a], "name": "Badge"})).unwrap();
    let serde_json::Value::Object(saved) = json!({
        "formats": [{"format": "tiff", "scale": "1x", "noSuchOption": 1}],
        "settings": {"png": {"noSuchSetting": true}, "dxf": {}, "tiff": {"lzw": false, "noSuchSetting": 1}}
    }) else {
        panic!("an object")
    };
    std::sync::Arc::make_mut(&mut app.session.active_mut().unwrap().doc).export_settings = saved;
    let mut p = panel(app);
    p.click("Export");
    let log = log.borrow();
    let [(name, _)] = log.as_slice() else { panic!("expected one TIFF: {}", p.app().ui.status) };
    assert_eq!(name, "Badge.tif");
}

#[test]
fn tiff_cmyk_defaults_match_screens_and_preserve_explicit_rgb() {
    for rgb_override in [false, true] {
        let mut models = vec![];
        for screens in [false, true] {
            let (mut app, log, [a, _]) = app(true);
            app.run("object.convertDocumentColorMode", json!({"mode": "cmyk"})).unwrap();
            app.run("assets.add", json!({"ids": [a], "name": "Badge"})).unwrap();
            assert!(app.session.active().unwrap().doc.export_settings.get("settings").is_none(), "fresh format settings");
            if rgb_override {
                app.run("assets.settings.set", json!({"settings": {"tiff": {"colorModel": "rgb"}}})).unwrap();
            }
            let mut p = panel(app);
            pick_format(&mut p, "Format", "TIFF");
            if !rgb_override {
                assert!(p.app().session.active().unwrap().doc.export_settings.get("settings").and_then(|s| s.get("tiff")).is_none());
            }
            if screens {
                // The row's Settings edit opens Format Settings on the Assets tab.
                p.click("Format Settings");
                let d = super::tests_asset_export::screens(&p.app()).expect("the panel gear opens Format Settings");
                assert_eq!((&d["tab"], &d["__settings"]), (&json!("assets"), &json!("tiff")));
                assert_eq!(d["settings"]["tiff"]["colorModel"], if rgb_override { "rgb" } else { "cmyk" });
                assert!(close_screens(&p, true));
                assert!(super::tests_asset_export::screens(&p.app()).is_none());
            } else {
                p.click("Export");
            }
            let log = log.borrow();
            let [(name, bytes)] = log.as_slice() else { panic!("expected one TIFF: screens={screens}, rgb_override={rgb_override}") };
            assert_eq!(name, "Badge.tif");
            models.push(tiff_photometric(bytes));
        }
        assert_eq!(models, vec![if rgb_override { 2 } else { 5 }; 2], "direct panel and screens; explicit RGB={rgb_override}");
    }
}

#[test]
fn tiff_panel_preserves_shared_antialias_and_explicit_overrides() {
    for (format_aa, row_aa, effective_aa) in [(None, None, "none"), (Some("art"), None, "art"), (Some("art"), Some("none"), "none")] {
        let (mut app, log, _) = app(true);
        // The fractional ellipse reuses the raster-export hard/smooth edge oracle.
        let id = app.run("shape.ellipse", json!({"x": 5.3, "y": 4.7, "width": 25.8, "height": 21.5})).unwrap()["id"].clone();
        app.run("assets.add", json!({"ids": [id], "name": "Edge"})).unwrap();
        let mut row = json!({"format": "png", "scale": "1x", "suffix": ""});
        if let Some(aa) = row_aa {
            row["antiAlias"] = json!(aa);
        }
        let other_settings = json!({"png": {"antiAlias": "type", "interlaced": true}, "jpg": {"quality": 80}});
        let mut shared_settings = other_settings.clone();
        if let Some(aa) = format_aa {
            shared_settings["tiff"] = json!({"antiAlias": aa});
        }
        app.run("assets.settings.set", json!({"formats": [row], "antiAlias": "none", "settings": shared_settings})).unwrap();
        let mut p = panel(app);
        pick_format(&mut p, "Format", "TIFF");
        p.click("Export");
        {
            let log = log.borrow();
            let [(name, bytes)] = log.as_slice() else { panic!("expected one TIFF: format={format_aa:?}, row={row_aa:?}") };
            assert_eq!(name, "Edge.tif");
            let img = decoded(craft_image_codecs::Format::Tiff, bytes).to_rgba8();
            assert!(img.pixels().any(|p| p[3] == 255), "the ellipse is present");
            assert!(img.pixels().any(|p| p[3] == 0), "transparent outside the ellipse");
            let hard = img.pixels().all(|p| p[3] == 0 || p[3] == 255);
            assert_eq!(hard, effective_aa == "none", "effective anti-aliasing: format={format_aa:?}, row={row_aa:?}");
        }
        let saved = settings(&p);
        assert_eq!(saved["antiAlias"], "none", "the shared choice stays saved");
        assert_eq!(saved["settings"], shared_settings, "direct export preserves saved format options, including an absent TIFF map");
        assert_eq!(saved["formats"][0]["format"], "tiff");
        assert_eq!(saved["formats"][0].get("antiAlias").and_then(Value::as_str), row_aa, "row overrides stay on the row");
        for format in ["png", "jpg"] {
            assert_eq!(saved["settings"][format], other_settings[format], "other format choices survive");
        }
    }
}

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn tiff_saved_aliases_use_document_defaults_and_explicit_rgb() {
    let dir = vectorcraft_testkit::TempDir::new("asset-tiff-aliases");
    // The first case is the historical control: saved tif without an explicit model must be CMYK.
    // Native picked folders let the mixed-row case inspect each file without introducing a ZIP decoder.
    for (case, (alias, rgb_override, mixed)) in
        [("tif", false, false), ("TIFF", false, false), (".tif", false, true), ("tif", true, false)].into_iter().enumerate()
    {
        let folder = dir.join(case.to_string());
        let picked = folder.to_string_lossy().replace('\\', "/");
        let (mut app, _, [a, _]) = app(false);
        let picker = crate::tests::picks::scripted(&mut app);
        app.run("object.convertDocumentColorMode", json!({"mode": "cmyk"})).unwrap();
        app.run("assets.add", json!({"ids": [a], "name": "Badge"})).unwrap();
        let mut rows = vec![json!({"format": alias, "scale": "2x", "suffix": "@2x"})];
        if mixed {
            rows.push(json!({"format": "png", "scale": "1x", "suffix": ""}));
        }
        let mut shared = json!({"png": {"interlaced": true}});
        if rgb_override {
            shared["tiff"] = json!({"colorModel": "rgb"});
        }
        let saved = json!({"formats": rows, "settings": shared});
        app.run("assets.settings.set", saved.clone()).unwrap();
        let mut p = panel(app);
        // Keep the valid saved spelling; choosing the TIFF dropdown would hide the alias bug.
        p.click("Export");
        picker.answer(&[&picked]);
        finish_pick(&p);
        let bytes = std::fs::read(folder.join("Badge@2x.tif")).unwrap();
        assert_eq!(tiff_photometric(&bytes), if rgb_override { 2 } else { 5 }, "saved alias {alias}, explicit RGB={rgb_override}");
        if rgb_override {
            let img = decoded(craft_image_codecs::Format::Tiff, &bytes);
            assert_eq!((img.width(), img.height()), (60, 40), "the saved TIFF row is still 2x");
        }
        if mixed {
            let png = std::fs::read(folder.join("Badge.png")).unwrap();
            let img = decoded(craft_image_codecs::Format::Png, &png);
            assert_eq!((img.width(), img.height()), (30, 20), "the PNG row keeps its own 1x scale");
            assert_eq!(png.get(28), Some(&1), "the saved PNG interlace option survives the TIFF defaults");
        }
        assert_eq!(std::fs::read_dir(&folder).unwrap().count(), if mixed { 2 } else { 1 });
        assert_eq!(settings(&p), saved, "direct export preserves saved aliases and explicit options");
    }
}

/// Export 3D Object in the panel menu collects the selected 3D object; its tile is marked 3D, the
/// Format row sets its mesh format, and Export writes it as a mesh file beside the pictures.
#[test]
fn a_3d_asset_takes_its_format_from_the_row_and_exports_as_a_mesh() {
    let (mut app, log, [a, b]) = app(true);
    app.run("select.set", json!({"ids": [a]})).unwrap();
    app.run("effect.apply", json!({"effect": "threeD.extrude", "params": {"depth": 20}})).unwrap();
    app.run("layer.setProps", json!({"id": a, "name": "Box"})).unwrap();
    app.run("assets.add", json!({"ids": [b], "name": "Flat"})).unwrap();
    let mut p = panel(app);
    // Without a 3D asset there is no 3D Format row.
    assert!(!p.shows("3D Format:"));
    run(&p, "ui.assetExport.add3D", json!({}));
    p.frame();
    let list = assets(&mut p.app());
    assert_eq!((list[1]["name"].clone(), list[1]["format3D"].clone()), (json!("Box"), json!("usda")));
    assert!(p.shows("3D Format:"));
    pick_format(&mut p, "3D Format:", "OBJ");
    assert_eq!(assets(&mut p.app())[1]["format3D"], "obj");
    // The menu left the new 3D asset selected: Export writes its OBJ and MTL alone, as one zip.
    p.click("Export 1 Selected");
    {
        let log = log.borrow();
        let [(name, zip)] = log.as_slice() else { panic!("{:?} {}", log.iter().map(|f| &f.0).collect::<Vec<_>>(), p.app().ui.status) };
        assert!(name.ends_with(".zip"), "{name}");
        let has_name = |n: &str| zip.windows(n.len()).any(|w| w == n.as_bytes());
        assert!(has_name("Box.obj") && has_name("Box.mtl"));
    }
    // Every asset: the 3D asset's files first, since they are written at once, then the picture
    // asset as before.
    log.borrow_mut().clear();
    run(&p, "ui.assetExport.selectAll", json!({}));
    p.frame();
    p.click("Export");
    let log = log.borrow();
    assert_eq!(log.iter().map(|f| f.0.ends_with(".zip")).collect::<Vec<_>>(), [true, false], "{:?}", log.iter().map(|f| &f.0).collect::<Vec<_>>());
    assert!(log[1].0.starts_with("Flat"), "{}", log[1].0);
}

/// The web downloads the mesh file of an object with a library material and the material's pictures
/// as one zip.
#[test]
fn a_library_materials_pictures_download_with_the_mesh_as_one_zip() {
    let (mut app, log, [a, _]) = app(true);
    let mut png = std::io::Cursor::new(vec![]);
    image::RgbaImage::from_pixel(2, 2, image::Rgba([200, 40, 40, 255])).write_to(&mut png, image::ImageFormat::Png).unwrap();
    app.run("material.new", json!({"name": "Brick"})).unwrap();
    app.run("material.setMap", json!({"name": "Brick", "role": "baseColor", "dataBase64": vectorcraft_format::base64_encode(&png.into_inner())}))
        .unwrap();
    app.run("material.apply", json!({"name": "Brick", "ids": [a]})).unwrap();
    app.run("layer.setProps", json!({"id": a, "name": "Box"})).unwrap();
    app.run("assets.add3D", json!({"ids": [a], "format": "usda"})).unwrap();
    let ids = asset_ids(&mut app);
    super::asset_export::export(&mut app, ids);
    let log = log.borrow();
    let [(name, zip)] = log.as_slice() else { panic!("{:?} {}", log.iter().map(|f| &f.0).collect::<Vec<_>>(), app.ui.status) };
    assert!(name.ends_with(".zip"), "{name}");
    let has_name = |n: &str| zip.windows(n.len()).any(|w| w == n.as_bytes());
    assert!(has_name("Box.usda") && has_name("Box-texture-1.png"));
}

/// The web downloads the USDA of an object painted with a gradient and the gradient's picture as one
/// zip.
#[test]
fn a_gradients_picture_downloads_with_the_mesh_as_one_zip() {
    let (mut app, log, [a, _]) = app(true);
    app.run("select.set", json!({"ids": [a]})).unwrap();
    app.run("paint.setFill", json!({"gradient": {"stops": [{"offset": 0, "color": "#ff0000"}, {"offset": 1, "color": "#0000ff"}]}})).unwrap();
    app.run("effect.apply", json!({"effect": "threeD.extrude", "params": {"depth": 20}})).unwrap();
    app.run("layer.setProps", json!({"id": a, "name": "Box"})).unwrap();
    app.run("assets.add3D", json!({"ids": [a], "format": "usda"})).unwrap();
    let ids = asset_ids(&mut app);
    super::asset_export::export(&mut app, ids);
    let log = log.borrow();
    let [(name, zip)] = log.as_slice() else { panic!("{:?} {}", log.iter().map(|f| &f.0).collect::<Vec<_>>(), app.ui.status) };
    assert!(name.ends_with(".zip"), "{name}");
    let has_name = |n: &str| zip.windows(n.len()).any(|w| w == n.as_bytes());
    assert!(has_name("Box.usda") && has_name("Box-texture-1.png"));
}

/// Collects object `a` as the 3D asset Box, whose OBJ export has one warning, and `b` as the picture
/// asset Flat.
#[cfg(not(target_arch = "wasm32"))]
fn a_mesh_with_a_warning_and_a_picture(app: &mut VectorcraftApp, [a, b]: [u64; 2]) -> Vec<u64> {
    let mut png = std::io::Cursor::new(vec![]);
    image::RgbaImage::from_pixel(2, 2, image::Rgba([90, 90, 90, 255])).write_to(&mut png, image::ImageFormat::Png).unwrap();
    let map = vectorcraft_format::base64_encode(&png.into_inner());
    app.run("material.new", json!({"name": "Brick"})).unwrap();
    // An OBJ has no place for this map, which the export warns of.
    app.run("material.setMap", json!({"name": "Brick", "role": "ambientOcclusion", "dataBase64": map})).unwrap();
    app.run("material.apply", json!({"name": "Brick", "ids": [a]})).unwrap();
    app.run("layer.setProps", json!({"id": a, "name": "Box"})).unwrap();
    app.run("assets.add3D", json!({"ids": [a], "format": "obj"})).unwrap();
    app.run("assets.add", json!({"ids": [b], "name": "Flat"})).unwrap();
    asset_ids(app)
}

/// A 3D asset's warnings stay when its files are written and the pictures exported with it are not:
/// they are listed after the failure or the cancellation, and shown with the question about a
/// picture's file that appeared meanwhile, whose Cancel leaves them.
#[cfg(not(target_arch = "wasm32"))]
#[test]
fn a_3d_assets_warnings_stay_when_the_pictures_are_not_written() {
    use std::sync::Arc;
    for outcome in ["web", "foreground", "background", "cancel", "taken"] {
        let dir = vectorcraft_testkit::TempDir::new("joint-mesh-warnings-stopped");
        let folder = dir.to_string_lossy().replace('\\', "/");
        let (mut app, _, objects) = app(outcome == "web");
        crate::tests::background::with_jobs(&mut app, Arc::new(craft::host::InlineJobs));
        app.session.prefs.background_export = outcome != "foreground";
        app.services.exists = Some(Arc::new(|p: &str| std::path::Path::new(p).exists()));
        app.services.write_shared = Some(Arc::new(|p, _| Err(format!("{p}: not a new file"))));
        let new_file = crate::testing::new_file_writer();
        app.services.write_new = Some(Arc::new(move |p, b| match (p.ends_with("Flat.png"), outcome) {
            (true, "taken") => Ok(false),
            (true, _) => Err("disk full".into()),
            (false, _) => new_file(p, b),
        }));
        if outcome == "web" {
            app.services.download = Some(Box::new(|name, _| if name.ends_with("-3D.zip") { Ok(()) } else { Err("disk full".into()) }));
        }
        let ids = a_mesh_with_a_warning_and_a_picture(&mut app, objects);
        let doc = &mut app.session.active_mut().unwrap().doc;
        Arc::make_mut(doc).export_settings.insert("folder".into(), json!(folder));
        super::asset_export::export(&mut app, ids);
        if outcome == "cancel" {
            crate::io::export::cancel_exports(&mut app);
        }
        crate::background::wait_all(&mut app);
        assert_eq!(dir.join("Box.obj").exists(), outcome != "web", "{outcome}: {}", app.ui.status);
        if outcome == "taken" {
            assert!(crate::dialogs::confirm::open_replace_files(&app).is_some(), "{}", app.ui.status);
            crate::tests::picks::answer_replace(&mut app, false);
        }
        let status = app.ui.status.clone();
        let (noted, notes) = app.ui.status_notes.clone().unwrap_or_default();
        assert_eq!(noted, status, "{outcome}");
        let shown = match outcome {
            "cancel" => crate::io::EXPORT_CANCELLED,
            "taken" => "ambient occlusion",
            _ => "disk full",
        };
        assert!(status.contains(shown), "{outcome}: {status}");
        // A question is no failure: its status names the warning itself.
        let first = usize::from(outcome != "taken");
        assert_eq!(notes.len(), first + 1, "{outcome}: {notes:?}");
        assert!(notes[first].contains("ambient occlusion"), "{outcome}: {notes:?}");
        if outcome == "cancel" {
            // A later export without 3D assets, cancelled too, does not show them again.
            app.run("file.exportForScreens", json!({"folder": folder, "formats": [{"format": "svg"}]})).unwrap();
            assert_eq!(crate::io::export::cancel_exports(&mut app)["cancelled"], 1);
            assert_eq!(app.ui.status, crate::io::EXPORT_CANCELLED);
            assert_eq!(app.ui.status_notes, None);
            crate::background::wait_all(&mut app);
        }
        if matches!(outcome, "web" | "foreground" | "background") {
            // The picture alone, failing with the same text, does not show them again.
            let picture = assets(&mut app).iter().find(|a| a["name"] == "Flat").unwrap()["id"].as_u64().unwrap();
            super::asset_export::export(&mut app, vec![picture]);
            crate::background::wait_all(&mut app);
            assert_eq!((app.ui.status.clone(), app.ui.status_notes.clone()), (status, None), "{outcome}");
        }
    }
}

/// Cancelled after the mesh's files and before the picture, a joint export writes no picture and
/// lists the mesh's warnings after the cancellation. A line set after the Cancel stays, with its
/// notes.
#[cfg(not(target_arch = "wasm32"))]
#[test]
fn a_joint_export_cancelled_between_its_halves_leaves_a_newer_status_line() {
    use std::sync::{Arc, Mutex, mpsc};
    /// How long either thread waits for the other before the test fails.
    const WAIT: std::time::Duration = std::time::Duration::from_secs(300);
    for newer in [false, true] {
        let dir = vectorcraft_testkit::TempDir::new("joint-cancelled-between");
        let folder = dir.to_string_lossy().replace('\\', "/");
        let (mut app, _, objects) = app(false);
        crate::tests::background::threaded(&mut app);
        app.session.prefs.background_export = true;
        app.services.exists = Some(Arc::new(|p: &str| std::path::Path::new(p).exists()));
        app.services.write_shared = Some(Arc::new(|p, _| Err(format!("{p}: not a new file"))));
        // The worker stops after the mesh's last file until the export is cancelled.
        let (wrote, mesh_written) = mpsc::channel();
        let (resume, resumed) = mpsc::channel::<()>();
        let resumed = Mutex::new(resumed);
        let new_file = crate::testing::new_file_writer();
        app.services.write_new = Some(Arc::new(move |p, b| {
            let made = new_file(p, b)?;
            if p.ends_with("Box.mtl") {
                wrote.send(()).map_err(|e| e.to_string())?;
                resumed.lock().unwrap().recv_timeout(WAIT).map_err(|e| e.to_string())?;
            }
            Ok(made)
        }));
        let ids = a_mesh_with_a_warning_and_a_picture(&mut app, objects);
        let doc = &mut app.session.active_mut().unwrap().doc;
        Arc::make_mut(doc).export_settings.insert("folder".into(), json!(folder));
        super::asset_export::export(&mut app, ids);
        mesh_written.recv_timeout(WAIT).expect("the mesh is written first");
        assert_eq!(crate::io::export::cancel_exports(&mut app)["cancelled"], 1);
        let later = vec!["one".to_string(), "two".to_string()];
        if newer {
            crate::io::show_with_notes(&mut app, "Newer".into(), later.clone());
        }
        resume.send(()).unwrap();
        crate::background::wait_all(&mut app);
        assert!(dir.join("Box.obj").exists() && dir.join("Box.mtl").exists(), "newer {newer}");
        assert!(!dir.join("Flat.png").exists() && !dir.join("1x/Flat.png").exists(), "newer {newer}");
        let (noted, notes) = app.ui.status_notes.clone().unwrap_or_default();
        assert_eq!(noted, app.ui.status, "newer {newer}");
        if newer {
            assert_eq!((noted.as_str(), notes), ("Newer", later));
        } else {
            assert_eq!(noted, crate::io::EXPORT_CANCELLED);
            assert_eq!(notes.len(), 2, "{notes:?}");
            assert!(notes[1].contains("ambient occlusion"), "{notes:?}");
        }
    }
}

/// An export of one file drops the notes that a stopped export of 3D assets left: its own message
/// can have the same text.
#[cfg(not(target_arch = "wasm32"))]
#[test]
fn an_export_of_one_file_drops_the_notes_of_a_stopped_export() {
    use std::sync::Arc;
    let dir = vectorcraft_testkit::TempDir::new("one-file-after-stopped");
    // Its folder does not exist, so writing there fails.
    let at = |ext: &str| dir.join("missing").join(format!("a.{ext}")).to_string_lossy().replace('\\', "/");
    for command in ["file.exportAs", "file.export.pdf", "document.export"] {
        let (mut app, ..) = app(false);
        crate::tests::background::with_jobs(&mut app, Arc::new(craft::host::InlineJobs));
        app.session.prefs.background_export = true;
        app.services.write_shared = Some(Arc::new(|_, _| Err("disk full".into())));
        crate::io::export::stop_after_meshes(&mut app, crate::io::EXPORT_CANCELLED.into(), vec!["a map left out".into()]);
        assert!(app.ui.status_notes.is_some());
        match command {
            "file.exportAs" => {
                crate::io::export(&mut app, Some("svg"), Some(at("svg")), &json!({})).unwrap();
                assert_eq!(app.ui.status_notes, None, "{command}");
                assert_eq!(crate::io::export::cancel_exports(&mut app)["cancelled"], 1);
                crate::background::wait_all(&mut app);
                assert_eq!(app.ui.status, crate::io::EXPORT_CANCELLED);
            }
            "file.export.pdf" => assert!(crate::io::export_pdf(&mut app, json!({"path": at("pdf")})).is_err()),
            _ => {
                let params = json!({"format": "svg", "path": at("svg")});
                assert!(crate::io::save_command_output(&mut app, command, "svg", params, |_, _| Ok(json!({}))).is_err());
            }
        }
        assert_eq!(app.ui.status_notes, None, "{command}");
    }
}

/// Exported with picture assets, 3D assets keep their warnings: the web's status bar names them
/// after both downloads, and a joint export into a folder lists them before the pictures' own.
#[cfg(not(target_arch = "wasm32"))]
#[test]
fn a_3d_assets_warnings_stay_when_pictures_are_exported_with_it() {
    let dir = vectorcraft_testkit::TempDir::new("joint-mesh-warnings");
    let folder = dir.to_string_lossy().replace('\\', "/");
    for web in [true, false] {
        let (mut app, log, objects) = app(web);
        let ids = a_mesh_with_a_warning_and_a_picture(&mut app, objects);
        if web {
            super::asset_export::export(&mut app, ids);
            assert_eq!(log.borrow().len(), 2, "{}", app.ui.status);
        } else {
            let [mesh, picture] = ids[..] else { panic!("{ids:?}") };
            let staged = crate::io::export::stage_joint_assets(
                &mut app,
                json!({"folder": folder, "assets": [mesh]}),
                ("assets.export", json!({"folder": folder, "assets": [picture], "formats": [{"format": "png", "quality": 50}]})),
            )
            .unwrap();
            let asking = crate::io::save::ReplaceAsk::new(&mut app, "");
            staged.write(&mut app, asking).unwrap();
            crate::background::wait_all(&mut app);
            assert!(dir.join("Box.obj").exists() && dir.join("Flat.png").exists(), "{}", app.ui.status);
        }
        let (status, notes) = app.ui.status_notes.clone().unwrap_or_default();
        assert_eq!(status, app.ui.status, "web: {web}");
        assert!(notes.first().is_some_and(|n| n.contains("ambient occlusion")), "web: {web}, {notes:?}, {status}");
        let own: Vec<bool> = notes[1..].iter().map(|n| n.contains("quality")).collect();
        assert_eq!(own, if web { vec![] } else { vec![true] }, "web: {web}, {notes:?}");
    }
}

/// When the 3D assets fail to export, Export leaves the picture assets unexported and the status
/// bar keeps the 3D error.
#[test]
fn a_failed_3d_export_stops_the_picture_export() {
    let (mut app, log, [a, b]) = app(true);
    app.run("select.set", json!({"ids": [a]})).unwrap();
    app.run("effect.apply", json!({"effect": "threeD.extrude", "params": {"depth": 20}})).unwrap();
    app.run("layer.setProps", json!({"id": a, "name": "Box"})).unwrap();
    app.run("assets.add3D", json!({"ids": [a]})).unwrap();
    app.run("select.set", json!({"ids": [a]})).unwrap();
    app.run("effect.remove", json!({"index": 0})).unwrap();
    app.run("assets.add", json!({"ids": [b], "name": "Flat"})).unwrap();
    let mut p = panel(app);
    run(&p, "ui.assetExport.selectAll", json!({}));
    p.frame();
    p.click("Export");
    assert!(log.borrow().is_empty(), "{:?}", log.borrow().iter().map(|f| &f.0).collect::<Vec<_>>());
    assert!(p.app().ui.status.contains("Box"), "{}", p.app().ui.status);
}

/// Export asks before it replaces files that are in the folder, about the 3D assets' files and the
/// pictures' at once: Cancel writes neither, and OK writes both.
#[cfg(not(target_arch = "wasm32"))]
#[test]
fn export_asks_before_replacing_files_that_are_there() {
    use crate::dialogs::confirm::open_replace_files;
    use crate::tests::picks::answer_replace;

    let dir = vectorcraft_testkit::TempDir::new("asset-panel-replace");
    let folder = dir.to_string_lossy().replace('\\', "/");
    let (mut app, _, [a, b]) = app(false);
    let picker = crate::tests::picks::scripted(&mut app);
    app.services.exists = Some(std::sync::Arc::new(|p: &str| std::path::Path::new(p).exists()));
    app.run("select.set", json!({"ids": [a]})).unwrap();
    app.run("effect.apply", json!({"effect": "threeD.extrude", "params": {"depth": 20}})).unwrap();
    app.run("layer.setProps", json!({"id": a, "name": "Box"})).unwrap();
    app.run("assets.add3D", json!({"ids": [a]})).unwrap();
    app.run("assets.add", json!({"ids": [b], "name": "Flat"})).unwrap();
    let ids: Vec<u64> = assets(&mut app).iter().map(|a| a["id"].as_u64().unwrap()).collect();
    let (mesh, picture) = (dir.join("Box.usda"), dir.join("1x").join("Flat.png"));
    std::fs::create_dir(dir.join("1x")).unwrap();
    let named = |app: &VectorcraftApp| open_replace_files(app).map(|f| f.iter().map(|f| f.replace(&folder, "")).collect::<Vec<_>>());
    for (proceed, there) in [(false, &["/1x/Flat.png"][..]), (true, &["/Box.usda", "/1x/Flat.png"])] {
        std::fs::write(&picture, b"other art").unwrap();
        if there.len() > 1 {
            std::fs::write(&mesh, b"other mesh").unwrap();
        }
        super::asset_export::export(&mut app, ids.clone());
        picker.answer(&[&folder]);
        let ctx = app.ui_ctx.clone().unwrap();
        crate::tests::picks::poll(&mut app, &ctx);
        assert_eq!(named(&app).unwrap_or_default(), there, "{}", app.ui.status);
        answer_replace(&mut app, proceed);
        assert_eq!(named(&app), None);
        if !proceed {
            assert!(!mesh.exists(), "Cancel writes nothing");
            assert_eq!(std::fs::read(&picture).unwrap(), b"other art");
        }
    }
    assert!(std::fs::read(&mesh).unwrap().starts_with(b"#usda"), "OK replaces the mesh");
    assert!(std::fs::read(&picture).unwrap().starts_with(b"\x89PNG"), "OK replaces the picture");
}

/// Joint exports reject overlapping paths before writing, including in a folder not yet created.
#[test]
fn joint_exports_reject_overlapping_paths_before_writing() {
    for (subfolders, mesh_name, picture_name) in
        [(false, "Box", "Box-texture-1"), (true, "Box", "Box-texture-1"), (false, "ΟΣ", "οσ-texture-1"), (true, "ΟΣ", "οσ-texture-1")]
    {
        let dir = vectorcraft_testkit::TempDir::new("joint-export-overlap");
        let folder = dir.join("new").to_string_lossy().replace('\\', "/");
        let (mut app, _, [a, b]) = app(false);
        let picker = crate::tests::picks::scripted(&mut app);
        app.services.exists = Some(std::sync::Arc::new(|p: &str| std::path::Path::new(p).exists()));
        app.run("threeD.addGraphic", json!({"name": "Mark", "ids": [b]})).unwrap();
        app.run("select.set", json!({"ids": [a]})).unwrap();
        app.run("effect.apply", json!({"effect": "threeD.extrude", "params": {"depth": 20}})).unwrap();
        app.run("threeD.mapGraphic", json!({"symbol": "Mark", "ids": [a]})).unwrap();
        app.run("layer.setProps", json!({"id": a, "name": mesh_name})).unwrap();
        app.run("assets.add3D", json!({"ids": [a], "format": "obj"})).unwrap();
        app.run("assets.add", json!({"ids": [b], "name": picture_name})).unwrap();
        app.run("assets.settings.set", json!({"subfolders": subfolders})).unwrap();
        let ids = asset_ids(&mut app);
        super::asset_export::export(&mut app, ids);
        picker.answer(&[&folder]);
        let ctx = app.ui_ctx.clone().unwrap();
        crate::tests::picks::poll(&mut app, &ctx);
        crate::background::wait_all(&mut app);
        if subfolders {
            assert!(std::path::Path::new(&folder).join(format!("{mesh_name}.obj")).exists(), "{}", app.ui.status);
            assert!(std::path::Path::new(&folder).join(format!("1x/{picture_name}.png")).exists());
        } else {
            assert!(app.ui.status.contains("same file"), "{}", app.ui.status);
            assert!(!std::path::Path::new(&folder).exists(), "a refused joint export creates nothing");
        }
    }
}

/// A subfolder alias cannot make the picture replace a newly written mesh texture.
#[cfg(unix)]
#[test]
fn joint_exports_reject_aliased_destinations_before_writing() {
    for alias in ["1x", "pics"] {
        let (subfolders, mesh_name, picture_name) = (true, "Box", "Box-texture-1");
        let dir = vectorcraft_testkit::TempDir::new("joint-export-overlap");
        let folder = dir.join("new").to_string_lossy().replace('\\', "/");
        std::fs::create_dir(&folder).unwrap();
        std::os::unix::fs::symlink(".", std::path::Path::new(&folder).join(alias)).unwrap();
        let (mut app, _, [a, b]) = app(false);
        let picker = crate::tests::picks::scripted(&mut app);
        app.services.exists = Some(std::sync::Arc::new(|p: &str| std::path::Path::new(p).exists()));
        app.run("threeD.addGraphic", json!({"name": "Mark", "ids": [b]})).unwrap();
        app.run("select.set", json!({"ids": [a]})).unwrap();
        app.run("effect.apply", json!({"effect": "threeD.extrude", "params": {"depth": 20}})).unwrap();
        app.run("threeD.mapGraphic", json!({"symbol": "Mark", "ids": [a]})).unwrap();
        app.run("layer.setProps", json!({"id": a, "name": mesh_name})).unwrap();
        app.run("assets.add3D", json!({"ids": [a], "format": "obj"})).unwrap();
        app.run("assets.add", json!({"ids": [b], "name": picture_name})).unwrap();
        app.run("assets.settings.set", json!({"subfolders": subfolders, "formats": [{"format": "png", "folder": alias}]})).unwrap();
        let ids = asset_ids(&mut app);
        super::asset_export::export(&mut app, ids);
        picker.answer(&[&folder]);
        let ctx = app.ui_ctx.clone().unwrap();
        crate::tests::picks::poll(&mut app, &ctx);
        crate::background::wait_all(&mut app);
        assert!(app.ui.status.contains("same file"), "{}", app.ui.status);
        assert!(!std::path::Path::new(&folder).join("Box.obj").exists());
        assert!(!std::path::Path::new(&folder).join("Box-texture-1.png").exists());
    }
}

/// A mesh appearing during the picture question is asked about before either half writes.
#[test]
fn joint_exports_recheck_late_mesh_collisions_and_stop_on_failure() {
    for (outcome, between_checks) in [
        ("cancel", false),
        ("accept", false),
        ("fail", false),
        ("invalid", false),
        ("cancel", true),
        ("accept", true),
        ("fail", true),
        ("late-invalid", true),
        ("encoded-invalid", true),
    ] {
        let dir = vectorcraft_testkit::TempDir::new("joint-export-late");
        let folder = dir.to_string_lossy().replace('\\', "/");
        let (mut app, _, [a, b]) = app(false);
        let picker = crate::tests::picks::scripted(&mut app);
        let mesh_checks = std::sync::atomic::AtomicUsize::new(0);
        let missed_check = usize::from(outcome != "late-invalid");
        app.services.exists = Some(std::sync::Arc::new(move |p: &str| {
            if p.ends_with("/Box.usda") && between_checks && mesh_checks.fetch_add(1, std::sync::atomic::Ordering::SeqCst) == missed_check {
                // Miss the initial check for late-invalid, so the second question precedes
                // picture encoding. The other cases miss the worker check before encoding.
                return false;
            }
            std::path::Path::new(p).exists()
        }));
        app.run("select.set", json!({"ids": [a]})).unwrap();
        app.run("effect.apply", json!({"effect": "threeD.extrude", "params": {"depth": 20}})).unwrap();
        app.run("layer.setProps", json!({"id": a, "name": "Box"})).unwrap();
        app.run("assets.add3D", json!({"ids": [a]})).unwrap();
        app.run("assets.add", json!({"ids": [b], "name": "Flat"})).unwrap();
        let ids = asset_ids(&mut app);
        std::fs::create_dir(dir.join("1x")).unwrap();
        let picture = dir.join("1x/Flat.png");
        let mesh = dir.join("Box.usda");
        std::fs::write(&picture, b"old picture").unwrap();
        super::asset_export::export(&mut app, ids);
        picker.answer(&[&folder]);
        let ctx = app.ui_ctx.clone().unwrap();
        crate::tests::picks::poll(&mut app, &ctx);
        assert_eq!(crate::dialogs::confirm::open_replace_files(&app), Some(vec![format!("{folder}/1x/Flat.png")]));
        if outcome == "invalid" {
            let picture_id = assets(&mut app).iter().find(|a| a["name"] == "Flat").unwrap()["id"].clone();
            app.run("assets.remove", json!({"assets": [picture_id]})).unwrap();
            crate::tests::picks::answer_replace(&mut app, true);
            assert!(!mesh.exists(), "invalid pictures stop the joint export before mesh writes");
            assert_eq!(std::fs::read(&picture).unwrap(), b"old picture");
            continue;
        }
        std::fs::write(&mesh, b"late mesh").unwrap();
        crate::tests::picks::answer_replace(&mut app, true);
        assert_eq!(crate::dialogs::confirm::open_replace_files(&app), Some(vec![format!("{folder}/Box.usda")]));
        assert_eq!(std::fs::read(&picture).unwrap(), b"old picture", "the picture waits for the mesh");
        if matches!(outcome, "late-invalid" | "encoded-invalid") {
            let picture_id = assets(&mut app).iter().find(|a| a["name"] == "Flat").unwrap()["id"].clone();
            app.run("assets.remove", json!({"assets": [picture_id]})).unwrap();
        }
        if outcome == "fail" {
            std::fs::remove_file(&mesh).unwrap();
            std::fs::create_dir(&mesh).unwrap();
        }
        crate::tests::picks::answer_replace(&mut app, outcome != "cancel");
        crate::background::wait_all(&mut app);
        if outcome == "late-invalid" {
            assert_eq!(std::fs::read(&mesh).unwrap(), b"late mesh", "invalid pictures stop the mesh retry");
        }
        if matches!(outcome, "accept" | "encoded-invalid") {
            assert!(std::fs::read(&mesh).unwrap().starts_with(b"#usda"), "{outcome}: approval writes the retained mesh");
            assert!(std::fs::read(&picture).unwrap().starts_with(b"\x89PNG"), "{outcome}: approval writes the retained picture");
        } else {
            assert_eq!(std::fs::read(&picture).unwrap(), b"old picture", "cancellation or mesh failure stops pictures");
        }
    }
}

/// The panel over `app`'s assets, with the tiles `picked` picked by clicks (Cmd adding after the first).
fn picking(app: VectorcraftApp, picked: &[&str]) -> Panel {
    let mut p = panel(app);
    for (i, name) in picked.iter().enumerate() {
        p.click_with(name, if i == 0 { egui::Modifiers::NONE } else { egui::Modifiers::COMMAND });
    }
    p
}

/// The assets picked in the panel, in id order.
fn picked(p: &Panel) -> Vec<u64> {
    let mut ids = super::asset_export::selected(&p.app());
    ids.sort_unstable();
    ids
}

fn asset_ids(app: &mut VectorcraftApp) -> Vec<u64> {
    assets(app).iter().map(|v| v["id"].as_u64().unwrap()).collect()
}

/// A right-click on a tile outside the picked assets picks it alone; on a picked tile it keeps every picked asset,
/// which the menu's Export and Remove then name. Opening the menu leaves the canvas selection alone.
#[test]
fn right_click_selects_an_unselected_tile_and_preserves_a_multi_selection() {
    for selected_tile in [false, true] {
        let (mut app, _, [a, b]) = app(true);
        app.run("assets.add", json!({"ids": [a, b]})).unwrap();
        let ids = asset_ids(&mut app);
        let mut p = picking(app, if selected_tile { &["Asset 1", "Asset 2"][..] } else { &["Asset 2"][..] });
        let canvas = p.app().session.active().unwrap().selection.objects.clone();
        p.secondary_click("Asset 1");
        assert_eq!(picked(&p), if selected_tile { ids.clone() } else { vec![ids[0]] });
        assert!(p.shows(if selected_tile { "Export 2 Assets…" } else { "Export Asset…" }));
        assert!(p.shows(if selected_tile { "Remove 2 Assets" } else { "Remove Asset" }));
        for name in ["Rename", "Select Artwork on Canvas", "Add Selected Artwork as One Asset", "Add Selected Artwork as Multiple Assets"] {
            assert!(p.shows(name), "the menu has {name}");
        }
        assert_eq!(p.app().session.active().unwrap().selection.objects, canvas, "opening a menu leaves canvas art alone");
    }
}

/// The menu's Remove removes the tile's asset, or every picked one, in one undo step, and keeps the artwork.
#[test]
fn tile_menu_remove_uses_one_undo_step_for_one_or_multiple_assets() {
    for multiple in [false, true] {
        let (mut app, _, [a, b]) = app(true);
        app.run("assets.add", json!({"ids": [a, b]})).unwrap();
        let before = assets(&mut app);
        let mut p = picking(app, if multiple { &["Asset 1", "Asset 2"][..] } else { &[] });
        p.secondary_click("Asset 1");
        p.click(if multiple { "Remove 2 Assets" } else { "Remove Asset" });
        let remaining = assets(&mut p.app());
        assert_eq!(remaining.len(), if multiple { 0 } else { 1 });
        if !multiple {
            assert_eq!(remaining[0]["name"], "Asset 2");
        }
        assert!(!p.shows("Asset 1"));
        assert!(picked(&p).is_empty());
        assert!(p.app().session.active().unwrap().doc.node(vectorcraft_doc::NodeId(a)).is_some(), "removing an asset keeps the artwork");
        run(&p, "edit.undo", json!({}));
        assert_eq!(assets(&mut p.app()), before, "one undo restores every removed asset");
        run(&p, "edit.redo", json!({}));
        assert_eq!(assets(&mut p.app()), remaining);
    }
}

/// Select Artwork on Canvas selects the tile's asset's objects only, and keeps the picked assets.
#[test]
fn tile_menu_select_artwork_selects_only_the_clicked_assets_nodes() {
    let (mut app, _, [a, b]) = app(true);
    let c = app.run("shape.rectangle", json!({"x": 50, "y": 60, "width": 10, "height": 10})).unwrap()["id"].as_u64().unwrap();
    app.run("assets.add", json!({"ids": [a, b], "multiple": false, "name": "Pair"})).unwrap();
    app.run("assets.add", json!({"ids": [c], "name": "Other"})).unwrap();
    app.run("select.set", json!({"ids": [c]})).unwrap();
    let ids = asset_ids(&mut app);
    let mut p = picking(app, &["Pair", "Other"]);
    p.secondary_click("Pair");
    p.click("Select Artwork on Canvas");
    let mut selection: Vec<u64> = p.app().session.active().unwrap().selection.objects.iter().map(|id| id.0).collect();
    selection.sort_unstable();
    assert_eq!(selection, vec![a, b]);
    assert_eq!(picked(&p), ids, "the canvas selection leaves the picked assets alone");
}

/// The menu's Export writes the tile's asset, or every picked one, and nothing else.
#[test]
fn tile_menu_exports_only_its_targets() {
    for multiple in [false, true] {
        let (mut app, log, [a, b]) = app(true);
        app.run("assets.add", json!({"ids": [a], "name": "Badge"})).unwrap();
        app.run("assets.add", json!({"ids": [b], "name": "Other"})).unwrap();
        let mut p = picking(app, if multiple { &["Badge", "Other"][..] } else { &[] });
        p.secondary_click("Badge");
        p.click(if multiple { "Export 2 Assets…" } else { "Export Asset…" });
        let log = log.borrow();
        let [(name, bytes)] = log.as_slice() else { panic!("expected one download: {}", p.app().ui.status) };
        if multiple {
            assert!(name.ends_with(".zip"));
            assert!(bytes.windows(9).any(|w| w == b"Badge.png"));
            assert!(bytes.windows(9).any(|w| w == b"Other.png"));
        } else {
            assert_eq!(name, "Badge.png");
        }
    }
}

/// The menu's Rename opens the tile's name field.
#[test]
fn tile_menu_rename_opens_the_clicked_assets_inline_field() {
    let (mut app, _, [a, _]) = app(true);
    app.run("assets.add", json!({"ids": [a], "name": "Badge"})).unwrap();
    let mut p = panel(app);
    p.secondary_click("Badge");
    p.click("Rename");
    p.key(egui::Key::A, egui::Modifiers::COMMAND);
    p.type_text("Renamed");
    p.key(egui::Key::Enter, egui::Modifiers::NONE);
    assert_eq!(assets(&mut p.app())[0]["name"], "Renamed");
}

/// A rename that a double click started ends without a focus ring around the assets (#14275). The next arrow key shows
/// the ring.
#[test]
fn a_rename_a_double_click_started_leaves_no_ring_around_the_assets() {
    use craft::ui::contract::Role;
    let (mut app, _, [a, b]) = app(true);
    app.run("assets.add", json!({"ids": [a], "name": "Badge"})).unwrap();
    app.run("assets.add", json!({"ids": [b], "name": "Other"})).unwrap();
    let mut p = panel(app);
    // Whether a focus ring, a stroke at least two points wide, is drawn around the whole grid.
    let ringed = |p: &mut Panel| {
        let shapes = p.clipped_shapes();
        let grid = p.rect_role("Assets", Role::LIST_BOX);
        shapes
            .iter()
            .any(|(_, shape)| matches!(shape, egui::Shape::Rect(ring) if ring.stroke.width >= 2.0 && ring.rect.expand(1.0).contains_rect(grid)))
    };
    p.double_click("Badge");
    p.frame();
    assert!(p.focused_role("Badge", Role::TEXT_INPUT), "the double click opens the asset's name field");
    p.key(egui::Key::A, egui::Modifiers::COMMAND);
    p.type_text("Renamed");
    p.key(egui::Key::Enter, egui::Modifiers::NONE);
    let names: Vec<Value> = assets(&mut p.app()).iter().map(|asset| asset["name"].clone()).collect();
    assert_eq!(names, ["Renamed", "Other"]);
    assert!(!ringed(&mut p), "the rename leaves no ring around the assets");
    p.key(egui::Key::ArrowDown, egui::Modifiers::NONE);
    assert!(ringed(&mut p), "the assets have the focus, and an arrow key shows the ring");
}

#[test]
fn save_as_preset_scrolls_to_its_name_field_in_a_short_panel() {
    let (app, _, _) = app(true);
    let mut p = Panel::new(app, art_and_assets);
    p.room(egui::vec2(244.0, 280.0));
    p.frame();
    p.frame();
    run(&p, "ui.assetExport.savePresetAs", json!({}));
    for _ in 0..60 {
        p.frame();
    }
    let label = p.painted("Name:");
    assert_eq!(label.len(), 1, "the name row is drawn once");
    let clips = p.painted_clips("Name:");
    assert_eq!(clips.len(), 1, "the name label has one paint clip");
    assert!(clips[0].contains_rect(label[0]), "the name row {:?} is scrolled inside the column's clip {:?}", label[0], clips[0]);
    p.type_text("Mine");
    p.frame();
    let (typed, reveal) = crate::panels::asset_export::doc_panel(&mut p.app()).map(|d| (d.saving.clone(), d.reveal_save)).unwrap_or_default();
    assert_eq!(typed.as_deref(), Some("Mine"), "the name field has the focus, so typing goes into it");
    assert_eq!(reveal, (false, false), "the scroll and focus requests end once the field has the focus");
}

#[test]
fn the_empty_panel_accepts_artwork_below_the_notice() {
    let (app, _, [_, b]) = app(true);
    let mut p = Panel::new(app, art_and_assets);
    p.room(egui::vec2(244.0, 700.0));
    p.frame();
    p.frame();
    let hint = p.painted("Drag art here, or select it and click +. Hold Alt for one asset of several objects.");
    assert_eq!(hint.len(), 1);
    let settings = p.painted("Export Settings");
    assert_eq!(settings.len(), 1);
    let to = egui::pos2(122.0, settings[0].top() - 40.0);
    assert!(to.y > hint[0].bottom() + 40.0, "the drop at {to:?} is well below the notice {:?}", hint[0]);
    p.drag_to("Dragged artwork", to, egui::Modifiers::NONE);
    let list = assets(&mut p.app());
    assert_eq!(list.len(), 1, "dropping below the notice collects artwork");
    assert_eq!(list[0]["nodes"], json!([b]));
}

/// With no assets, a panel too short for the empty state and the settings under it draws the whole hint, above the
/// settings, and scrolls; in a small floating panel and in a narrow one alike.
#[test]
fn the_empty_state_hint_is_whole_in_a_short_panel() {
    const HINT: &str = "Drag art here, or select it and click +. Hold Alt for one asset of several objects.";
    for room in [egui::vec2(244.0, 280.0), egui::vec2(214.0, 360.0), egui::vec2(244.0, 600.0)] {
        let (app, _, _) = app(true);
        let mut p = panel(app);
        p.room(room);
        p.frame();
        p.frame();
        assert!(p.shows_role("Asset Export", craft::ui::contract::Role::GROUP), "the scroll region is named at {room:?}");
        p.scroll_at(egui::pos2(room.x / 2.0, 60.0), 2000.0);
        let shapes = p.clipped_shapes();
        let hint = p.painted(HINT);
        assert_eq!(hint.len(), 1, "the hint is drawn once at {room:?}: {:?}", p.texts());
        let (viewport, ink) = shapes
            .into_iter()
            .find_map(|(clip, shape)| match shape {
                egui::Shape::Text(text) if text.galley.text() == HINT => Some((clip, text.visual_bounding_rect())),
                _ => None,
            })
            .expect("the full hint is painted");
        assert!(viewport.contains_rect(ink), "the hint ink {ink:?} is inside the column's clip {viewport:?} at {room:?}");
        assert!(viewport.top() <= hint[0].top() && hint[0].bottom() <= viewport.bottom(), "all hint lines fit vertically at {room:?}");
        assert_eq!(p.painted("No assets").len(), 1, "the title is drawn at {room:?}");
        let settings = p.painted("Export Settings");
        assert_eq!(settings.len(), 1, "the settings heading is drawn at {room:?}");
        assert!(hint[0].bottom() <= settings[0].top(), "the hint {:?} ends above the settings {:?} at {room:?}", hint[0], settings[0]);
        if room.y < 300.0 {
            // The column is taller than the panel: the wheel brings Export into view, and the footer bar stays put.
            let bar = p.rect("Export for Screens…");
            assert!(p.rect("Export").bottom() > bar.top(), "Export starts under the footer bar at {room:?}");
            let viewport = p.painted_clips("Export");
            assert_eq!(viewport.len(), 1, "the Export label is drawn once at {room:?}");
            assert!(!viewport[0].contains_rect(p.rect("Export")), "the column's viewport cuts Export at {room:?}");
            p.scroll_at(egui::pos2(room.x / 2.0, 60.0), -2000.0);
            p.frame();
            let viewport = p.painted_clips("Export");
            assert!(viewport[0].contains_rect(p.rect("Export")), "the wheel scrolls all of Export into the viewport at {room:?}");
            assert!(p.rect("Export").bottom() <= bar.top(), "Export ends above the footer bar at {room:?}");
            assert!(p.painted("Export Settings")[0].top() < settings[0].top(), "the settings scroll up at {room:?}");
            assert!(p.in_view("Export for Screens…"), "the footer bar stays in view at {room:?}");
            assert_eq!(p.rect("Export for Screens…"), bar, "the footer bar does not scroll at {room:?}");
        }
    }
}

/// In a panel narrower than the scale row's fields at their full length, the row's Scale, Suffix, Format and Remove
/// share the panel's width, and the Save As Preset row under them stays inside it too.
#[test]
fn the_scale_row_fits_the_panel_width() {
    use craft::ui::contract::Role;
    for width in [300.0, 440.0] {
        let (mut app, _, [a, b]) = app(true);
        app.run("assets.add", json!({"ids": [a, b]})).unwrap();
        let mut p = panel(app);
        p.room(egui::vec2(width, 1600.0));
        p.frame();
        run(&p, "ui.assetExport.savePresetAs", json!({}));
        p.frame();
        let controls = [
            ("Scale", p.rect_role("Scale", Role::COMBO_BOX)),
            ("Suffix", p.rect("Suffix")),
            ("Format", p.rect_role("Format", Role::COMBO_BOX)),
            ("Remove", p.rect("Remove")),
            ("Name:", p.rect_role("Name:", Role::TEXT_INPUT)),
            ("Cancel", p.rect("Cancel")),
        ];
        // The four controls of the scale row are on one line.
        assert_eq!(controls[0].1.center().y, controls[3].1.center().y, "one row at {width}");
        for (name, rect) in controls {
            assert!(rect.left() >= -0.5 && rect.right() <= width + 0.5, "{name} at {rect:?} is outside a {width} pt panel");
        }
    }
}

/// In a short panel with many format rows, the Export Settings heading and the first row stay inside the panel, and
/// the settings scroll above Export and the footer bar.
#[test]
fn the_settings_scroll_inside_a_short_panel() {
    use craft::ui::contract::Role;
    let (mut app, _, [a, _]) = app(true);
    app.run("assets.add", json!({"ids": [a]})).unwrap();
    let mut p = panel(app);
    p.room(egui::vec2(300.0, 1600.0));
    p.frame();
    for _ in 0..7 {
        p.click("+ Add Scale");
    }
    assert_eq!(settings(&p)["formats"].as_array().unwrap().len(), 8);
    p.room(egui::vec2(300.0, 280.0));
    p.frame();
    p.frame();
    let heading = p.painted("Export Settings");
    assert!(!heading.is_empty(), "the Export Settings heading is painted");
    for rect in heading {
        assert!(rect.top() >= -0.5 && rect.bottom() <= 280.5, "the Export Settings heading at {rect:?} is outside a 280 pt panel");
    }
    let scale = p.rect_role("Scale", Role::COMBO_BOX);
    assert!(p.in_view("Scale") && scale.top() >= -0.5, "the first format row at {scale:?} is outside the panel");
    let export = p.rect("Export");
    assert!(export.top() >= -0.5 && export.bottom() <= 280.5, "Export at {export:?} is outside a 280 pt panel");
    // The wheel over the settings brings the last row's Add Scale into view, and Export stays where it was.
    for _ in 0..20 {
        p.scroll_at(scale.center(), -120.0);
        p.frame();
    }
    let add = p.rect("+ Add Scale");
    assert!(p.in_view("+ Add Scale") && add.bottom() <= 280.5, "Add Scale at {add:?} is not reachable");
    assert_eq!(p.rect("Export"), export, "Export moved while the settings scrolled");
}

/// The menu adds the selected artwork as one asset or one per object (an object that is an asset already keeps its
/// asset), and is off with no artwork selected.
#[test]
fn tile_menu_collects_canvas_art_as_one_or_multiple_assets_and_disables_empty_selection() {
    for (selected, single) in [(true, true), (true, false), (false, true), (false, false)] {
        let (mut app, _, [a, b]) = app(true);
        app.run("assets.add", json!({"ids": [a], "name": "Existing"})).unwrap();
        app.run("select.set", json!({"ids": if selected { vec![a, b] } else { vec![] }})).unwrap();
        let mut p = panel(app);
        p.secondary_click("Existing");
        let label = if single { "Add Selected Artwork as One Asset" } else { "Add Selected Artwork as Multiple Assets" };
        assert_eq!(p.enabled(label), selected, "{label}");
        if !selected {
            continue;
        }
        p.click(label);
        let list = assets(&mut p.app());
        assert_eq!(list.len(), 2);
        assert_eq!(list[1]["nodes"], if single { json!([a, b]) } else { json!([b]) });
        assert_eq!(picked(&p).len(), if single { 1 } else { 2 });
    }
}

/// A tile's image is made in the words its objects were rendered into, for one object and for several.
#[test]
fn an_assets_tile_image_holds_the_rendered_words_without_a_copy() {
    let (app, _, [a, b]) = app(false);
    let doc = &app.session.active().unwrap().doc;
    let node = |id: u64| doc.node(vectorcraft_doc::NodeId(id)).expect("the square");
    let mut r = vectorcraft_render::Renderer::new();
    for (what, art) in [("one object", vec![node(a)]), ("two objects", vec![node(a), node(b)])] {
        crate::canvas::clear_handed_over();
        let image = thumb_image(&mut r, doc, &art, 40).expect("the squares draw");
        assert_eq!(image.size, [40, 40], "{what}: the tile's size");
        // The fixture's squares are white, on the tile's white paper.
        assert_eq!(image.pixels.iter().filter(|p| **p != egui::Color32::WHITE).count(), 0, "{what}: the tile shows the art on its paper");
        crate::canvas::assert_handed_over(&image, what);
    }
}

/// A translucent Gray object's tile in a CMYK document shows the color the page shows on white
/// paper, and the paper around it stays white.
#[test]
fn a_cmyk_assets_tile_shows_translucent_art_as_the_page_does() {
    use vectorcraft_color::{Color, Paint};
    use vectorcraft_doc::{Appearance, ColorMode, Document, Node};
    let mut doc = Document::new_with_mode(20.0, 20.0, ColorMode::Cmyk);
    let shape = craft_geom::shapes::rectangle(craft_geom::Rect::new(5.0, 5.0, 15.0, 15.0));
    let mut n = Node::path(doc.alloc_id(), shape, Appearance::basic(Paint::solid(Color::gray(0.9)), Paint::None, 0.0));
    n.opacity = 0.5;
    let (id, layer) = (n.id, doc.layers[0].id);
    doc.insert(Some(layer), 0, n).unwrap();
    let page = vectorcraft_render::Renderer::new().render_region(&doc, doc.artboards[0].rect, 1.0, true).pixel(10, 10);
    let image = thumb_image(&mut vectorcraft_render::Renderer::new(), &doc, &[doc.node(id).unwrap()], 40).expect("the square draws");
    let got = image.pixels[20 * 40 + 20].to_array();
    let off = (0..4).map(|i| got[i].abs_diff(page[i])).max();
    assert!(off <= Some(1), "{got:?} vs the page's {page:?}");
    assert_eq!(image.pixels[0], egui::Color32::WHITE, "the paper around the art");
}

/// Encoding both halves precedes the final collision check, so a late picture can be canceled.
#[test]
fn joint_exports_check_late_pictures_before_writing_the_mesh() {
    for outcome in ["cancel", "accept", "fail"] {
        let dir = vectorcraft_testkit::TempDir::new("joint-late-picture");
        let folder = dir.to_string_lossy().replace('\\', "/");
        let (mut app, _, [a, b]) = app(false);
        let picker = crate::tests::picks::scripted(&mut app);
        let checks = std::sync::atomic::AtomicUsize::new(0);
        app.services.exists = Some(std::sync::Arc::new(move |p| {
            if p.ends_with("/Flat.png") && checks.fetch_add(1, std::sync::atomic::Ordering::SeqCst) == 0 {
                std::fs::create_dir_all(std::path::Path::new(p).parent().unwrap()).unwrap();
                std::fs::write(p, b"late picture").unwrap();
            }
            std::path::Path::new(p).exists()
        }));
        app.run("select.set", json!({"ids": [a]})).unwrap();
        app.run("effect.apply", json!({"effect": "threeD.extrude", "params": {"depth": 20}})).unwrap();
        app.run("layer.setProps", json!({"id": a, "name": "Box"})).unwrap();
        app.run("assets.add3D", json!({"ids": [a]})).unwrap();
        app.run("assets.add", json!({"ids": [b], "name": "Flat"})).unwrap();
        app.run("select.set", json!({"ids": [b]})).unwrap();
        app.run("paint.setFill", json!({"color": "#ff0000"})).unwrap();
        let ids = asset_ids(&mut app);
        super::asset_export::export(&mut app, ids);
        picker.answer(&[&folder]);
        let ctx = app.ui_ctx.clone().unwrap();
        crate::tests::picks::poll(&mut app, &ctx);
        let mesh = dir.join("Box.usda");
        let picture = dir.join("1x").join("Flat.png");
        assert!(!mesh.exists(), "no mesh is written before the late picture question");
        assert_eq!(std::fs::read(&picture).unwrap(), b"late picture");
        assert!(crate::dialogs::confirm::open_replace_files(&app).unwrap().iter().map(std::path::Path::new).eq([picture.as_path()]));
        app.run("paint.setFill", json!({"color": "#0000ff"})).unwrap();
        if outcome == "fail" {
            app.services.write_new = Some(std::sync::Arc::new(|_, _| Err("disk full".into())));
        }
        crate::tests::picks::answer_replace(&mut app, outcome != "cancel");
        crate::background::wait_all(&mut app);
        if outcome == "accept" {
            assert!(std::fs::read(&mesh).unwrap().starts_with(b"#usda"));
            let pixels = image::open(&picture).unwrap().to_rgba8();
            let center = pixels.get_pixel(pixels.width() / 2, pixels.height() / 2);
            assert!(center[0] > 200 && center[2] < 50 && center[3] == 255, "the retained picture remains red: {center:?}");
        } else {
            assert_eq!(std::fs::read(&picture).unwrap(), b"late picture");
            assert!(!mesh.exists());
            if outcome == "fail" {
                assert!(app.ui.status.contains("disk full"), "{}", app.ui.status);
            }
        }
    }
}

/// A collision during commit resumes the staged picture without rewriting completed mesh files.
#[test]
fn joint_exports_resume_only_unwritten_files_after_a_commit_collision() {
    for outcome in ["cancel", "accept", "fail"] {
        let dir = vectorcraft_testkit::TempDir::new("joint-commit-collision");
        let folder = dir.to_string_lossy().replace('\\', "/");
        let (mut app, _, [a, b]) = app(false);
        let picker = crate::tests::picks::scripted(&mut app);
        app.services.exists = Some(std::sync::Arc::new(|p| std::path::Path::new(p).exists()));
        let create = app.services.write_new.clone().unwrap();
        app.services.write_new = Some(std::sync::Arc::new(move |p, bytes| {
            if p.ends_with("/Flat.png") {
                std::fs::write(p, b"late picture").map_err(|e| e.to_string())?;
                Ok(false)
            } else {
                create(p, bytes)
            }
        }));
        app.run("select.set", json!({"ids": [a]})).unwrap();
        app.run("effect.apply", json!({"effect": "threeD.extrude", "params": {"depth": 20}})).unwrap();
        app.run("layer.setProps", json!({"id": a, "name": "Box"})).unwrap();
        app.run("assets.add3D", json!({"ids": [a]})).unwrap();
        app.run("assets.add", json!({"ids": [b], "name": "Flat"})).unwrap();
        let ids = asset_ids(&mut app);
        let before = app.session.journal.len();
        super::asset_export::export(&mut app, ids);
        picker.answer(&[&folder]);
        let ctx = app.ui_ctx.clone().unwrap();
        crate::tests::picks::poll(&mut app, &ctx);
        let mesh = dir.join("Box.usda");
        let picture = dir.join("1x").join("Flat.png");
        assert!(std::fs::read(&mesh).unwrap().starts_with(b"#usda"));
        let mesh_bytes = b"mesh changed while confirmation was open";
        std::fs::write(&mesh, mesh_bytes).unwrap();
        assert_eq!(std::fs::read(&picture).unwrap(), b"late picture");
        assert!(crate::dialogs::confirm::open_replace_files(&app).unwrap().iter().map(std::path::Path::new).eq([picture.as_path()]));
        let asset = assets(&mut app).into_iter().find(|a| a["name"] == "Flat").unwrap()["id"].clone();
        app.run("assets.remove", json!({"assets": [asset]})).unwrap();
        if outcome == "fail" {
            std::fs::remove_file(&picture).unwrap();
            std::fs::create_dir(&picture).unwrap();
        }
        crate::tests::picks::answer_replace(&mut app, outcome != "cancel");
        assert!(crate::dialogs::confirm::open_replace_files(&app).is_none(), "completed outputs need no second approval");
        assert_eq!(std::fs::read(&mesh).unwrap(), mesh_bytes);
        if outcome == "accept" {
            assert!(std::fs::read(&picture).unwrap().starts_with(b"\x89PNG"));
        }
        if outcome == "cancel" {
            assert_eq!(std::fs::read(&picture).unwrap(), b"late picture");
        }
        if outcome == "fail" {
            assert!(picture.is_dir() && !app.ui.status.is_empty());
        }
        assert!(app.session.journal.since(before).iter().all(|(id, _)| id != "assets.export" && id != "assets.export3D"));
    }
}

/// A folder alias created after destination planning is checked again after encoding, before any write.
#[cfg(unix)]
#[test]
fn joint_exports_recheck_aliases_created_during_preparation() {
    for mode in ["separate", "alias", "dangling"] {
        let dir = vectorcraft_testkit::TempDir::new("joint-late-alias");
        let folder = dir.to_string_lossy().into_owned();
        let alias = dir.join("1x");
        let (mut app, _, [a, b]) = app(false);
        let picker = crate::tests::picks::scripted(&mut app);
        app.services.exists = Some(std::sync::Arc::new(move |p| {
            if mode != "separate" && p.contains("/1x/") && std::fs::symlink_metadata(&alias).is_err() {
                std::os::unix::fs::symlink(if mode == "alias" { "." } else { "missing" }, &alias).unwrap();
            }
            std::path::Path::new(p).exists()
        }));
        app.run("threeD.addGraphic", json!({"name": "Mark", "ids": [b]})).unwrap();
        app.run("select.set", json!({"ids": [a]})).unwrap();
        app.run("effect.apply", json!({"effect": "threeD.extrude", "params": {"depth": 20}})).unwrap();
        app.run("threeD.mapGraphic", json!({"symbol": "Mark", "ids": [a]})).unwrap();
        app.run("layer.setProps", json!({"id": a, "name": "Box"})).unwrap();
        app.run("assets.add3D", json!({"ids": [a], "format": "obj"})).unwrap();
        app.run("assets.add", json!({"ids": [b], "name": "Box-texture-1"})).unwrap();
        app.run("assets.settings.set", json!({"subfolders": true})).unwrap();
        let ids = asset_ids(&mut app);
        super::asset_export::export(&mut app, ids);
        picker.answer(&[&folder]);
        let ctx = app.ui_ctx.clone().unwrap();
        crate::tests::picks::poll(&mut app, &ctx);
        assert!(crate::dialogs::confirm::open_replace_files(&app).is_none(), "shared destinations are refused before writes");
        if mode == "separate" {
            assert!(dir.join("Box.obj").exists());
            assert!(dir.join("1x").join("Box-texture-1.png").exists());
        } else {
            assert!(!dir.join("Box.obj").exists());
            assert!(!dir.join("Box-texture-1.png").exists());
            assert!(!app.ui.status.is_empty());
            if mode == "alias" {
                assert!(app.ui.status.contains("same file"), "{}", app.ui.status);
            }
        }
    }
}

/// Mixed exports defer picture encoding as well as writes, and cancellation can stop the batch.
#[test]
fn joint_exports_encode_pictures_on_the_background_lane() {
    use std::sync::{Arc, Mutex};
    type DeferredJob = Box<dyn FnOnce() + Send>;
    #[derive(Default)]
    struct Deferred(Mutex<Option<DeferredJob>>);
    impl craft::host::Jobs for Deferred {
        fn spawn(&self, _: &str, job: Box<dyn FnOnce() + Send>) {
            *self.0.lock().unwrap() = Some(job);
        }
    }
    for outcome in ["foreground", "success", "cancel", "collision", "retry", "failure", "late-cancel"] {
        let dir = vectorcraft_testkit::TempDir::new("joint-background-encoding");
        let folder = dir.to_string_lossy().replace('\\', "/");
        let (mut app, _, [a, b]) = app(false);
        let jobs = Arc::new(Deferred::default());
        crate::tests::background::with_jobs(&mut app, jobs.clone());
        app.session.prefs.background_export = outcome != "foreground";
        app.services.write_shared = Some(Arc::new(|p, b| {
            vectorcraft_engine::cmd::fileio::write_file_with(p, &mut |f| std::io::Write::write_all(f, b)).map_err(|e| e.to_string())
        }));
        app.services.exists = Some(Arc::new(|p| std::path::Path::new(p).exists()));
        if outcome == "failure" {
            app.services.write_new = Some(Arc::new(|_, _| Err("disk full".into())));
        }
        app.run("select.set", json!({"ids": [a]})).unwrap();
        app.run("effect.apply", json!({"effect": "threeD.extrude", "params": {"depth": 20}})).unwrap();
        app.run("layer.setProps", json!({"id": a, "name": "Box"})).unwrap();
        app.run("assets.add3D", json!({"ids": [a]})).unwrap();
        app.run("assets.add", json!({"ids": [b], "name": "Flat"})).unwrap();
        let list = assets(&mut app);
        let mesh_id = list.iter().find(|a| a["name"] == "Box").unwrap()["id"].clone();
        let picture_id = list.iter().find(|a| a["name"] == "Flat").unwrap()["id"].clone();
        let staged = crate::io::export::stage_joint_assets(
            &mut app,
            json!({"folder": folder, "assets": [mesh_id]}),
            ("assets.export", json!({"folder": folder, "assets": [picture_id], "subfolders": true})),
        )
        .unwrap();
        let asking = crate::io::save::ReplaceAsk::new(&mut app, "");
        staged.write(&mut app, asking).unwrap();
        let mesh = dir.join("Box.usda");
        let picture = dir.join("1x/Flat.png");
        if outcome != "foreground" {
            assert_eq!(app.background.jobs.len(), 1, "mixed picture encoding must be scheduled");
            assert!(!picture.parent().unwrap().exists(), "the encoder has not run on the UI thread");
            assert!(!mesh.exists(), "neither half is committed before the worker runs");
            if outcome == "cancel" {
                assert_eq!(crate::io::export::cancel_exports(&mut app)["cancelled"], 1);
            }
            if matches!(outcome, "collision" | "retry") {
                std::fs::create_dir(picture.parent().unwrap()).unwrap();
                std::fs::write(&picture, b"late picture").unwrap();
            }
            let job = jobs.0.lock().unwrap().take().unwrap();
            job();
            if outcome == "late-cancel" {
                crate::io::export::cancel_exports(&mut app);
            }
            crate::background::wait_all(&mut app);
        }
        match outcome {
            "cancel" => assert!(!mesh.exists() && !picture.exists()),
            "collision" | "retry" => {
                assert!(!mesh.exists());
                assert_eq!(std::fs::read(&picture).unwrap(), b"late picture");
                assert!(crate::dialogs::confirm::open_replace_files(&app).is_some());
                if outcome == "retry" {
                    // The retry must use staged bytes even after the source asset is removed.
                    app.run("assets.remove", json!({"assets": [picture_id]})).unwrap();
                    crate::tests::picks::answer_replace(&mut app, true);
                    assert_eq!(app.background.jobs.len(), 1);
                    let job = jobs.0.lock().unwrap().take().unwrap();
                    job();
                    crate::background::wait_all(&mut app);
                    assert!(std::fs::read(&mesh).unwrap().starts_with(b"#usda"));
                    assert!(std::fs::read(&picture).unwrap().starts_with(b"\x89PNG"));
                } else {
                    crate::tests::picks::answer_replace(&mut app, false);
                }
            }
            "failure" => {
                assert!(!mesh.exists() && !picture.exists());
                assert!(app.ui.status.contains("disk full"), "{}", app.ui.status);
                let (message, detail) = crate::dialogs::confirm::open_message(&app).expect("a dialog says the export failed");
                assert!(message.starts_with("Can't export") && detail.contains("disk full"), "{message} {detail}");
            }
            _ => {
                assert!(std::fs::read(mesh).unwrap().starts_with(b"#usda"));
                assert!(std::fs::read(picture).unwrap().starts_with(b"\x89PNG"));
                assert_ne!(app.ui.status, crate::io::export::EXPORT_CANCELLED);
            }
        }
    }
}

/// Mesh and picture assets exported while a save is written follow it, and the interface does not wait.
#[test]
fn joint_exports_follow_a_save_being_written() {
    use crate::tests::background::{Gate, threaded};
    let dir = vectorcraft_testkit::TempDir::new("joint-behind-save");
    let folder = dir.to_string_lossy().replace('\\', "/");
    let (mut app, _, [a, b]) = app(false);
    let gate = Gate::default();
    let writer = gate.clone();
    app.services.write_shared = Some(std::sync::Arc::new(move |path, bytes| {
        if path.ends_with(".vectorcraft") {
            writer.wait();
            return Ok(());
        }
        std::fs::write(path, bytes).map_err(|error| error.to_string())
    }));
    threaded(&mut app);
    app.session.prefs.background_export = false;
    app.run("select.set", json!({"ids": [a]})).unwrap();
    app.run("effect.apply", json!({"effect": "threeD.extrude", "params": {"depth": 20}})).unwrap();
    app.run("layer.setProps", json!({"id": a, "name": "Box"})).unwrap();
    app.run("assets.add3D", json!({"ids": [a]})).unwrap();
    app.run("assets.add", json!({"ids": [b], "name": "Flat"})).unwrap();
    let list = assets(&mut app);
    let [mesh, picture] = ["Box", "Flat"].map(|name| list.iter().find(|a| a["name"] == name).unwrap()["id"].clone());
    assert_eq!(app.run("file.save", json!({"path": "/docs/joint.vectorcraft"})).unwrap()["background"], true);
    let waited = gate.open_on_wait();
    app.services.exists = Some(std::sync::Arc::new(|path| std::path::Path::new(path).exists()));
    let meshes = json!({"folder": folder, "assets": [mesh]});
    let pictures = json!({"folder": folder, "assets": [picture]});
    super::asset_export::write_assets(&mut app, Some(meshes), Some(("assets.export", pictures))).unwrap();
    assert!(!waited.get(), "the interface waited for the save");
    let written = || ["Box.usda", "Flat.png"].map(|name| dir.join(name).is_file());
    assert_eq!((written(), app.background.queued_labels().count()), ([false; 2], 1));
    // The files hold what the assets were at the request, also when one is removed since.
    app.run("assets.remove", json!({"assets": [picture]})).unwrap();
    let older = b"older".to_vec();
    std::fs::write(dir.join("Flat.png"), &older).unwrap();
    gate.open();
    crate::background::wait_all(&mut app);
    assert!(crate::dialogs::confirm::open_replace_files(&app).is_some(), "{}", app.ui.status);
    crate::tests::picks::answer_replace(&mut app, true);
    crate::background::wait_all(&mut app);
    assert_eq!(written(), [true; 2], "{}", app.ui.status);
    assert_ne!(std::fs::read(dir.join("Flat.png")).unwrap(), older);
}

/// A CMYK Gray asset, kept unchanged while its rendering inputs vary.
fn thumbnail_fixture() -> (vectorcraft_doc::Document, vectorcraft_doc::ExportAsset) {
    use vectorcraft_color::{Color, Paint};
    use vectorcraft_doc::{Appearance, ColorMode, Document, ExportAsset, Node};
    let mut doc = Document::new_with_mode(20.0, 20.0, ColorMode::Cmyk);
    let node = Node::path(
        doc.alloc_id(),
        craft_geom::shapes::rectangle(craft_geom::Rect::new(0.0, 0.0, 20.0, 20.0)),
        Appearance::basic(Paint::solid(Color::gray(0.9)), Paint::None, 0.0),
    );
    let asset = ExportAsset { id: 99, name: "Tile".into(), nodes: vec![node.id], format_3d: None };
    doc.insert(Some(doc.layers[0].id), 0, node).unwrap();
    (doc, asset)
}

/// Texture uploads for one asset frame, consumed as the drawing host consumes them.
fn thumbnail_uploads(ctx: &egui::Context, doc: &vectorcraft_doc::Document, asset: &vectorcraft_doc::ExportAsset, revision: u64) -> usize {
    let raw = egui::RawInput { screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(100.0, 100.0))), ..Default::default() };
    let mut out = ctx.run_ui(raw, |ui| {
        let painter = ui.ctx().layer_painter(egui::LayerId::background());
        let rect = egui::Rect::from_min_size(egui::pos2(10.0, 10.0), egui::vec2(40.0, 40.0));
        super::asset_export::paint_thumb(&painter, (808, revision), doc, asset, rect);
    });
    let uploads = out.textures_delta.set.len();
    out.textures_delta.clear();
    uploads
}

/// Profile changes upload a fresh asset texture; idle frames reuse it and missing art stays blank.
#[test]
fn asset_thumbnail_cache_follows_color_settings() {
    use vectorcraft_color::cms::{Cms, ColorSettings, FOGRA51_CMYK, with_active};
    let (doc, mut asset) = thumbnail_fixture();
    let ctx = egui::Context::default();
    let draw = |asset: &vectorcraft_doc::ExportAsset, revision| thumbnail_uploads(&ctx, &doc, asset, revision);
    assert!(draw(&asset, 1) > 0, "the first frame uploads the asset");
    assert_eq!(draw(&asset, 1), 0, "idle frames reuse the texture");
    let settings = ColorSettings { cmyk: FOGRA51_CMYK.into(), ..Default::default() };
    with_active(std::sync::Arc::new(Cms::new(&settings).unwrap()), || {
        assert!(draw(&asset, 1) > 0, "changed settings upload a fresh texture without editing the art");
        assert_eq!(draw(&asset, 2), 0, "unrelated edits reuse the texture");
    });
    asset.nodes = vec![vectorcraft_doc::NodeId(u64::MAX)];
    assert_eq!(draw(&asset, 3), 0, "missing art uploads no stale image");
}

/// Reloaded profile contents invalidate images even when the active settings stay equal.
#[test]
fn asset_thumbnail_cache_follows_profile_generation() {
    // Registry changes must not invalidate other tests' cached pictures between frames.
    if !crate::testing::in_own_process("panels::tests_asset_export::asset_thumbnail_cache_follows_profile_generation") {
        return;
    }
    use vectorcraft_color::cms;
    let (doc, asset) = thumbnail_fixture();
    let ctx = egui::Context::default();
    let draw = || thumbnail_uploads(&ctx, &doc, &asset, 1);
    assert!(draw() > 0, "the asset has an image");
    assert_eq!(draw(), 0, "unchanged profiles reuse the texture");
    assert!(cms::register_icc(b"invalid profile", None).is_err());
    assert_eq!(draw(), 0, "a failed profile load keeps the texture");
    let bytes = cms::icc_bytes(cms::DISPLAY_P3).unwrap();
    let profile = cms::register_icc(&bytes, Some("Asset thumbnail test profile".into())).unwrap();
    assert!(draw() > 0, "registering profile contents refreshes the texture");
    assert_eq!(draw(), 0, "the new generation reuses its texture");
    assert!(cms::unregister_icc(&profile.name));
}

type HeldJob = Box<dyn FnOnce() + Send>;

/// Background jobs that wait until the test runs them.
#[derive(Default)]
struct HeldJobs(std::sync::Mutex<Vec<HeldJob>>);

impl craft::host::Jobs for HeldJobs {
    fn spawn(&self, _: &str, job: HeldJob) {
        self.0.lock().unwrap().push(job);
    }
}

impl HeldJobs {
    /// Runs the work queued so far, whose results wait for the app.
    fn work(&self) {
        let jobs = std::mem::take(&mut *self.0.lock().unwrap());
        assert!(!jobs.is_empty(), "work is queued");
        for job in jobs {
            job();
        }
    }

    /// Runs the work queued so far, then applies its results.
    fn run(&self, app: &mut VectorcraftApp) {
        self.work();
        crate::background::wait_all(app);
    }
}

/// An app that exports in the background, on jobs the test runs, with the 3D assets Box and Crate →
/// the app, its jobs, and the ids of the two objects and the two assets.
fn held_meshes() -> (VectorcraftApp, std::sync::Arc<HeldJobs>, [u64; 2], Vec<u64>) {
    let (mut app, _, nodes) = app(false);
    let jobs = std::sync::Arc::new(HeldJobs::default());
    crate::tests::background::with_jobs(&mut app, jobs.clone());
    app.services.write_shared = Some(std::sync::Arc::new(|p, b| std::fs::write(p, b).map_err(|e| e.to_string())));
    app.services.exists = Some(std::sync::Arc::new(|p| std::path::Path::new(p).exists()));
    for (node, name) in nodes.iter().zip(["Box", "Crate"]) {
        app.run("select.set", json!({"ids": [node]})).unwrap();
        app.run("effect.apply", json!({"effect": "threeD.extrude", "params": {"depth": 20}})).unwrap();
        app.run("layer.setProps", json!({"id": node, "name": name})).unwrap();
        app.run("assets.add3D", json!({"ids": [node]})).unwrap();
    }
    let ids = asset_ids(&mut app);
    (app, jobs, nodes, ids)
}

/// `(name, bytes)` of each file that `assets.export3D` returns now.
fn meshes_now(app: &mut VectorcraftApp, ids: &[u64]) -> Vec<(String, Vec<u8>)> {
    let reply = app.session.execute("assets.export3D", &json!({"assets": ids})).unwrap();
    let files = reply["files"].as_array().unwrap().iter();
    files.map(|f| (f["name"].as_str().unwrap().into(), vectorcraft_format::base64_decode(f["dataBase64"].as_str().unwrap()).unwrap())).collect()
}

/// An export of 3D assets is made on the background thread from the document as it was: nothing is
/// written before its turn comes, an edit meanwhile does not change its files, and the export is
/// journaled once they are written, unless the document has changed.
#[test]
fn a_3d_export_is_made_in_the_background_from_the_document_as_it_was() {
    for edited in [false, true] {
        let dir = vectorcraft_testkit::TempDir::new("mesh-background");
        let out = dir.join("new");
        let (mut app, jobs, nodes, ids) = held_meshes();
        let want = meshes_now(&mut app, &ids);
        assert_eq!(want.iter().map(|(name, _)| name.as_str()).collect::<Vec<_>>(), ["Box.usda", "Crate.usda"]);
        let (before, undo) = (app.session.journal.len(), app.session.doc().unwrap().history.undo.len());
        let r = crate::io::export_files(&mut app, "assets.export3D", json!({"assets": ids, "folder": out.to_str().unwrap()})).unwrap();
        assert_eq!(r["background"], true);
        assert_eq!(app.session.journal.len(), before);
        assert_eq!(app.session.doc().unwrap().history.undo.len(), undo);
        if edited {
            app.run("select.set", json!({"ids": [nodes[0]]})).unwrap();
            app.run("effect.setParams", json!({"index": 0, "params": {"depth": 60}})).unwrap();
            assert_ne!(meshes_now(&mut app, &ids), want, "the edit changes the files of a later export");
            app.run("assets.remove", json!({"assets": [ids[1]]})).unwrap();
        }
        assert!(!out.exists(), "nothing is written before the job runs");
        jobs.run(&mut app);
        for (name, bytes) in &want {
            assert_eq!(&std::fs::read(out.join(name)).unwrap(), bytes, "{name}: {}", app.ui.status);
        }
        let journaled = app.session.journal.since(before).iter().filter(|(id, p)| id == "assets.export3D" && p.get("folder").is_some()).count();
        assert_eq!(journaled, usize::from(!edited));
    }
}

/// Cancel before an export of 3D assets puts its first file in place leaves no file: waiting or
/// with its meshes made, which leaves no folder either, or while it writes that file. Once the first
/// file is there, every file is written.
#[test]
fn a_canceled_3d_export_writes_none_of_its_files_or_all() {
    use std::sync::{Arc, Mutex};
    use vectorcraft_engine::cmd::fileio::progress::Progress;
    for (joint, when) in [false, true].into_iter().flat_map(|joint| ["waiting", "made", "writing", "written"].map(|when| (joint, when))) {
        let case = format!("joint: {joint}, {when}");
        let dir = vectorcraft_testkit::TempDir::new("mesh-cancel");
        let out = dir.join("new");
        let (mut app, jobs, nodes, ids) = held_meshes();
        let running: Arc<Mutex<Option<Arc<Progress>>>> = Arc::default();
        let cancel = {
            let running = running.clone();
            move || {
                if let Some(progress) = running.lock().unwrap().as_ref() {
                    progress.cancel();
                }
            }
        };
        if when == "made" {
            // The files that are there are looked at once the meshes' names are known.
            let cancel = cancel.clone();
            app.services.exists = Some(Arc::new(move |p| {
                if p.ends_with(".usda") {
                    cancel();
                }
                std::path::Path::new(p).exists()
            }));
        }
        if when == "writing" || when == "written" {
            let create = app.services.write_new.clone().unwrap();
            app.services.write_new = Some(Arc::new(move |p, b| {
                if when == "writing" {
                    cancel();
                }
                let made = create(p, b);
                cancel();
                made
            }));
        }
        if joint {
            app.run("assets.add", json!({"ids": [nodes[1]], "name": "Flat"})).unwrap();
            let flat = asset_ids(&mut app).into_iter().find(|id| !ids.contains(id)).unwrap();
            let folder = out.to_str().unwrap();
            let staged = crate::io::export::stage_joint_assets(
                &mut app,
                json!({"folder": folder, "assets": ids}),
                ("assets.export", json!({"folder": folder, "assets": [flat], "subfolders": true})),
            )
            .unwrap();
            let asking = crate::io::save::ReplaceAsk::new(&mut app, "");
            staged.write(&mut app, asking).unwrap();
        } else {
            crate::io::export_files(&mut app, "assets.export3D", json!({"assets": ids, "folder": out.to_str().unwrap()})).unwrap();
        }
        let steps = app.session.journal.len();
        *running.lock().unwrap() = app.background.jobs[0].progress.clone();
        if when == "waiting" {
            assert_eq!(crate::io::export::cancel_exports(&mut app)["cancelled"], 1, "{case}");
        }
        jobs.run(&mut app);
        let there = ["Box.usda", "Crate.usda"].map(|name| out.join(name).exists());
        assert_eq!(there, [when == "written"; 2], "{case}: {}", app.ui.status);
        assert!(!out.join("1x").join("Flat.png").exists(), "{case}");
        assert_eq!(out.exists(), when.starts_with("writ"), "{case}");
        // Only the meshes alone are the whole export, which a cancel once their first file is there does not stop.
        let canceled = joint || when != "written";
        assert_eq!(app.ui.status == crate::io::EXPORT_CANCELLED, canceled, "{case}: {}", app.ui.status);
        let journaled = app.session.journal.since(steps).iter().filter(|(id, _)| id.starts_with("assets.export")).count();
        assert_eq!(journaled, usize::from(!canceled), "{case}");
    }
}

/// A mesh file that comes to be there once others are written is asked about, and OK writes the
/// rest of the meshes, with a cancel before the question and one after it.
#[test]
fn a_cancel_between_mesh_files_does_not_leave_some_of_them() {
    use std::sync::{Arc, Mutex};
    use vectorcraft_engine::cmd::fileio::progress::Progress;
    for joint in [false, true] {
        let case = format!("joint: {joint}");
        let dir = vectorcraft_testkit::TempDir::new("mesh-cancel-between");
        let folder = dir.to_string_lossy().replace('\\', "/");
        let (mut app, jobs, nodes, ids) = held_meshes();
        let want = meshes_now(&mut app, &ids);
        let running: Arc<Mutex<Option<Arc<Progress>>>> = Arc::default();
        let (first, create) = (running.clone(), app.services.write_new.clone().unwrap());
        app.services.write_new = Some(Arc::new(move |p, b| {
            if p.ends_with("/Crate.usda")
                && let Some(progress) = first.lock().unwrap().take()
            {
                progress.cancel();
                std::fs::write(p, b"other mesh").unwrap();
            }
            create(p, b)
        }));
        if joint {
            app.run("assets.add", json!({"ids": [nodes[1]], "name": "Flat"})).unwrap();
            let flat = asset_ids(&mut app).into_iter().find(|id| !ids.contains(id)).unwrap();
            let staged = crate::io::export::stage_joint_assets(
                &mut app,
                json!({"folder": folder, "assets": ids}),
                ("assets.export", json!({"folder": folder, "assets": [flat], "subfolders": false})),
            )
            .unwrap();
            let asking = crate::io::save::ReplaceAsk::new(&mut app, "");
            staged.write(&mut app, asking).unwrap();
        } else {
            crate::io::export_files(&mut app, "assets.export3D", json!({"assets": ids, "folder": folder})).unwrap();
        }
        *running.lock().unwrap() = app.background.jobs[0].progress.clone();
        jobs.run(&mut app);
        assert_eq!(crate::dialogs::confirm::open_replace_files(&app), Some(vec![format!("{folder}/Crate.usda")]), "{case}: {}", app.ui.status);
        assert!(dir.join("Box.usda").exists(), "{case}");
        crate::tests::picks::answer_replace(&mut app, true);
        assert_eq!(crate::io::export::cancel_exports(&mut app)["cancelled"], 1, "{case}");
        jobs.run(&mut app);
        for (name, bytes) in &want {
            assert_eq!(&std::fs::read(dir.join(name)).unwrap(), bytes, "{case}, {name}: {}", app.ui.status);
        }
        assert!(!dir.join("Flat.png").exists(), "{case}: the cancel stops the pictures");
    }
}

/// Draws `n` frames of the whole app, which apply the finished work and go on with a close that waits.
fn frames(app: &mut VectorcraftApp, n: usize) {
    let ctx = app.ui_ctx.clone().unwrap();
    for _ in 0..n {
        crate::testing::app_frame(app, &ctx, egui::RawInput::default());
    }
}

/// Close and Quit wait for the answer when an export that ends asks about replacing a mesh file, also
/// when it asks under the prompt of the close that waits for it, and go on once the files are written.
/// A control client gets the question as its reply, and its close is given up.
#[test]
fn closing_waits_for_the_question_of_a_background_3d_export() {
    use crate::dialogs::confirm::{REPLACE_FILES, open_replace_files};
    let hows = ["file.close", "file.closeAll", "app.quit", "window"];
    for (how, by) in hows.into_iter().flat_map(|how| ["person", "prompt", "client"].map(|by| (how, by))) {
        // The window's close button is a person's.
        if (how, by) == ("window", "client") {
            continue;
        }
        let case = format!("{how}, {by}");
        let dir = vectorcraft_testkit::TempDir::new("mesh-background-close");
        let folder = dir.to_string_lossy().replace('\\', "/");
        let (mut app, jobs, _, ids) = held_meshes();
        app.now_override = Some(0.0);
        let want = meshes_now(&mut app, &ids);
        app.run("file.save", json!({"path": format!("{folder}/art.vectorcraft")})).unwrap();
        jobs.run(&mut app);
        assert!(!app.session.active().unwrap().is_dirty(), "{case}: {}", app.ui.status);
        std::fs::write(dir.join("Box.usda"), b"other mesh").unwrap();
        crate::io::export_files(&mut app, "assets.export3D", json!({"assets": ids, "folder": folder})).unwrap();
        if by == "client" {
            jobs.work();
            app.ui.answering_control = true;
        }
        if how == "window" {
            assert!(matches!(app.close_decision(), craft::ui::shell::embed::CloseDecision::Hold), "{case}");
        } else {
            let pending = if by == "client" { REPLACE_FILES } else { "saving" };
            // Asking again gives the same reply: the question has no answer yet, or the files are not written.
            for _ in 0..2 {
                assert_eq!(app.run(how, json!({})).unwrap(), json!({"pending": pending}), "{case}");
            }
        }
        app.ui.answering_control = false;
        if by == "prompt" {
            for job in &mut app.background.jobs {
                job.started -= 2.0 * crate::export_progress::DELAY;
            }
            frames(&mut app, 1);
            assert!(app.dialogs().unwrap().with(|h| h.is_open::<crate::unsaved::WaitPrompt>()), "{case}");
        }
        if by != "client" {
            jobs.work();
        }
        frames(&mut app, 3);
        assert_eq!(open_replace_files(&app), Some(vec![format!("{folder}/Box.usda")]), "{case}: {}", app.ui.status);
        assert_ne!(app.ui.status, "quit", "{case}");
        assert_eq!(app.session.documents().len(), 1, "{case}");
        crate::tests::picks::answer_replace(&mut app, true);
        jobs.run(&mut app);
        for (name, bytes) in &want {
            assert_eq!(&std::fs::read(dir.join(name)).unwrap(), bytes, "{case}, {name}: {}", app.ui.status);
        }
        frames(&mut app, 2);
        let closed = if matches!(how, "app.quit" | "window") { app.ui.status == "quit" } else { app.session.documents().is_empty() };
        assert_eq!(closed, by != "client", "{case}: {}", app.ui.status);
    }
}

/// Quit asked for while an export of 3D assets runs in the background and another one is queued behind it
/// waits for both, and for the question that the first asks: it goes on once both have written their files.
#[test]
fn quit_waits_for_a_running_and_a_queued_3d_export() {
    let dir = vectorcraft_testkit::TempDir::new("mesh-quit-queued");
    let folder = |name: &str| dir.join(name).to_string_lossy().replace('\\', "/");
    let (mut app, jobs, _, ids) = held_meshes();
    let want = meshes_now(&mut app, &ids);
    app.run("file.save", json!({"path": folder("art.vectorcraft")})).unwrap();
    jobs.run(&mut app);
    std::fs::create_dir(dir.join("first")).unwrap();
    std::fs::write(dir.join("first/Box.usda"), b"other mesh").unwrap();
    crate::io::export_files(&mut app, "assets.export3D", json!({"assets": ids, "folder": folder("first")})).unwrap();
    app.session.prefs.background_export = false;
    let r = crate::io::export_files(&mut app, "assets.export3D", json!({"assets": ids, "folder": folder("second")})).unwrap();
    assert_eq!(r["queued"], true, "the second export waits for its turn without holding the interface: {r}");
    assert_eq!((app.background.jobs.len(), app.background.queued_labels().count()), (1, 1));
    assert_eq!(app.run("app.quit", json!({})).unwrap(), json!({"pending": "saving"}));
    frames(&mut app, 2);
    assert_ne!(app.ui.status, "quit", "the files are not written yet");
    assert!(!dir.join("second").exists());
    jobs.work();
    frames(&mut app, 3);
    assert!(crate::dialogs::confirm::open_replace_files(&app).is_some(), "{}", app.ui.status);
    assert_ne!(app.ui.status, "quit", "the first export asks about its files");
    crate::tests::picks::answer_replace(&mut app, true);
    jobs.run(&mut app);
    for (name, bytes) in &want {
        for export in ["first", "second"] {
            assert_eq!(&std::fs::read(dir.join(export).join(name)).unwrap(), bytes, "{export}, {name}: {}", app.ui.status);
        }
    }
    frames(&mut app, 2);
    assert_eq!(app.ui.status, "quit");
}

/// The worker asks about a mesh file that is there, once the meshes' names are known, and a joint
/// export's meshes are made there too: Cancel keeps the file, and OK writes the assets of the
/// document as it was, one removed since among them.
#[test]
fn a_background_3d_export_asks_about_the_files_that_are_there() {
    for (joint, proceed) in [(false, false), (false, true), (true, false), (true, true)] {
        let case = format!("joint: {joint}, OK: {proceed}");
        let dir = vectorcraft_testkit::TempDir::new("mesh-background-replace");
        let folder = dir.to_string_lossy().replace('\\', "/");
        let (mut app, jobs, nodes, mut ids) = held_meshes();
        let want = meshes_now(&mut app, &ids);
        std::fs::write(dir.join("Box.usda"), b"other mesh").unwrap();
        if joint {
            app.run("assets.add", json!({"ids": [nodes[1]], "name": "Flat"})).unwrap();
            ids = asset_ids(&mut app);
        }
        let doc = &mut app.session.active_mut().unwrap().doc;
        let settings = &mut std::sync::Arc::make_mut(doc).export_settings;
        settings.insert("folder".into(), json!(folder));
        settings.insert("subfolders".into(), json!(false));
        let last = *ids.last().unwrap();
        super::asset_export::export(&mut app, ids);
        assert!(crate::dialogs::confirm::open_replace_files(&app).is_none(), "{case}: the meshes are not made yet");
        app.run("assets.remove", json!({"assets": [last]})).unwrap();
        jobs.run(&mut app);
        assert_eq!(crate::dialogs::confirm::open_replace_files(&app), Some(vec![format!("{folder}/Box.usda")]), "{case}");
        assert_eq!(app.ui.status, "", "{case}: it does not go on until the question is answered");
        assert_eq!(std::fs::read(dir.join("Box.usda")).unwrap(), b"other mesh", "{case}");
        assert!(!dir.join("Crate.usda").exists(), "{case}: nothing is written while it asks");
        app.run("select.set", json!({"ids": [nodes[0]]})).unwrap();
        app.run("effect.setParams", json!({"index": 0, "params": {"depth": 60}})).unwrap();
        crate::tests::picks::answer_replace(&mut app, proceed);
        if proceed {
            jobs.run(&mut app);
            for (name, bytes) in &want {
                assert_eq!(&std::fs::read(dir.join(name)).unwrap(), bytes, "{case}, {name}: {}", app.ui.status);
            }
        } else {
            assert_eq!(std::fs::read(dir.join("Box.usda")).unwrap(), b"other mesh", "{case}");
            assert!(!dir.join("Crate.usda").exists(), "{case}");
        }
        assert_eq!(dir.join("Flat.png").exists(), joint && proceed, "{case}");
    }
}

/// Two exports of 3D assets can wait at once and both are written, the progress window counts the
/// assets, and a write that fails is reported.
#[test]
fn background_3d_exports_wait_in_turn_and_report_a_failed_write() {
    use vectorcraft_engine::cmd::fileio::progress;
    let dir = vectorcraft_testkit::TempDir::new("mesh-background-two");
    let (mut app, jobs, _, ids) = held_meshes();
    let create = app.services.write_new.clone().unwrap();
    app.services.write_new = Some(std::sync::Arc::new(move |p, b| if p.contains("refused") { Err("disk full".into()) } else { create(p, b) }));
    let export = |app: &mut VectorcraftApp, folder: &str| {
        crate::io::export_files(app, "assets.export3D", json!({"assets": ids, "folder": dir.join(folder).to_str().unwrap()})).unwrap();
    };
    export(&mut app, "first");
    export(&mut app, "second");
    assert_eq!(app.background.jobs.len(), 2);
    let first = app.background.jobs[0].progress.clone().unwrap();
    progress::scope(&first, || vectorcraft_doc::cancel::progress(1, 2, vectorcraft_engine::cmd::ASSET_STEP));
    assert_eq!(crate::background::shown(&app).unwrap().counts.as_deref(), Some("Asset 2 of 2"));
    jobs.run(&mut app);
    let there = |folder: &str| ["Box.usda", "Crate.usda"].map(|name| dir.join(folder).join(name).exists());
    assert_eq!(there("first"), [true; 2], "{}", app.ui.status);
    assert_eq!(there("second"), [true; 2], "{}", app.ui.status);
    export(&mut app, "refused");
    jobs.run(&mut app);
    assert_eq!(there("refused"), [false; 2]);
    assert!(app.ui.status.contains("disk full"), "{}", app.ui.status);
}

/// An export of 3D assets and pictures that fails in the background says so in a message, also when
/// the status bar shows something else by then.
#[test]
fn a_failed_background_joint_export_is_told_over_another_status() {
    let dir = vectorcraft_testkit::TempDir::new("joint-background-told");
    let (mut app, jobs, nodes, ids) = held_meshes();
    app.services.write_new = Some(std::sync::Arc::new(|_, _| Err("disk full".into())));
    app.run("assets.add", json!({"ids": [nodes[1]], "name": "Flat"})).unwrap();
    let flat = asset_ids(&mut app).into_iter().find(|id| !ids.contains(id)).unwrap();
    let staged = crate::io::export::stage_joint_assets(
        &mut app,
        json!({"folder": dir.to_str().unwrap(), "assets": ids}),
        ("assets.export", json!({"folder": dir.to_str().unwrap(), "assets": [flat]})),
    )
    .unwrap();
    let asking = crate::io::save::ReplaceAsk::new(&mut app, "");
    staged.write(&mut app, asking).unwrap();
    app.status("something else");
    jobs.run(&mut app);
    assert_eq!(app.ui.status, "something else");
    assert_eq!(app.told.0.len(), 1);
    assert!(app.told.0[0].1.contains("disk full"), "{:?}", app.told.0);
}

/// With Background Export off, an export of 3D assets and pictures is journaled after the
/// background save it waits for.
#[test]
fn a_joint_export_is_journaled_after_the_save_it_waits_for() {
    let dir = vectorcraft_testkit::TempDir::new("joint-after-save");
    let folder = dir.to_string_lossy().replace('\\', "/");
    let (mut app, jobs, nodes, _) = held_meshes();
    app.session.prefs.background_export = false;
    app.run("assets.add", json!({"ids": [nodes[1]], "name": "Flat"})).unwrap();
    let settings = &mut std::sync::Arc::make_mut(&mut app.session.active_mut().unwrap().doc).export_settings;
    settings.insert("folder".into(), json!(folder));
    settings.insert("subfolders".into(), json!(false));
    let r = app.run("file.save", json!({"path": format!("{folder}/art.vectorcraft")})).unwrap();
    assert_eq!(r["background"], true, "{r}");
    jobs.work();
    let before = app.session.journal.len();
    let ids = asset_ids(&mut app);
    super::asset_export::export(&mut app, ids);
    crate::background::wait_all(&mut app);
    assert!(dir.join("Box.usda").exists() && dir.join("Flat.png").exists(), "{}", app.ui.status);
    let journaled: Vec<_> = app.session.journal.since(before).iter().map(|(id, _)| id.clone()).filter(|id| id.starts_with("assets.")).collect();
    assert_eq!(journaled, ["assets.export3D", "assets.export"]);
}

/// A mesh-only export retains its encoded payload through approval, including ZIP output.
#[test]
fn mesh_only_exports_retain_prepared_output_through_confirmation() {
    for zip in [false, true] {
        for outcome in ["accept", "cancel", "fail"] {
            let dir = vectorcraft_testkit::TempDir::new("mesh-only-confirmation");
            let (mut app, _, [node, _]) = app(false);
            crate::tests::picks::scripted(&mut app);
            app.services.exists = Some(std::sync::Arc::new(|p| std::path::Path::new(p).exists()));
            app.run("select.set", json!({"ids": [node]})).unwrap();
            app.run("effect.apply", json!({"effect": "threeD.extrude", "params": {"depth": 20}})).unwrap();
            app.run("layer.setProps", json!({"id": node, "name": "Box"})).unwrap();
            app.run("assets.add3D", json!({"ids": [node]})).unwrap();
            let ids = asset_ids(&mut app);
            let expected = app.session.execute("assets.export3D", &json!({"assets": ids, "zip": zip})).unwrap();
            let (name, data) = if zip {
                (expected["name"].as_str().unwrap(), expected["dataBase64"].as_str().unwrap())
            } else {
                (expected["files"][0]["name"].as_str().unwrap(), expected["files"][0]["dataBase64"].as_str().unwrap())
            };
            let target = dir.join(name);
            let bytes = vectorcraft_format::base64_decode(data).unwrap();
            std::fs::write(&target, b"other mesh").unwrap();
            let r =
                crate::io::export_files(&mut app, "assets.export3D", json!({"assets": ids, "zip": zip, "folder": dir.to_str().unwrap()})).unwrap();
            assert_eq!(r["pending"], "replaceFiles");
            app.run("paint.setFill", json!({"color": "#ff0000"})).unwrap();
            if outcome == "fail" {
                app.services.write = Some(Box::new(|_, _| Err("mesh write refused".into())));
            }
            crate::tests::picks::answer_replace(&mut app, outcome != "cancel");
            if outcome == "accept" {
                assert_eq!(std::fs::read(&target).unwrap(), bytes);
            } else {
                assert_eq!(std::fs::read(&target).unwrap(), b"other mesh");
                if outcome == "fail" {
                    assert!(app.ui.status.contains("mesh write refused"));
                }
            }
        }
    }
}
