//! Export for Screens' Assets tab and File → Export Selection…, driven through the dialog host
//! headlessly: collecting the selection, the checked assets, desktop folders and web downloads.

use serde_json::{Value, json};
use vectorcraft_engine::Session;

use super::export_for_screens;
use super::tests_export::{cancel, frame, kind, set, try_confirm};
use super::tests_screens::{Log, Window, field, files_under, zip_names};
use crate::tests::panel_harness::Panel;
use crate::{Services, VectorcraftApp};

/// An app with two unstroked squares (selected); `web` gives it a download service (recorded in
/// the log) instead of a file manager.
fn app(web: bool) -> (VectorcraftApp, Log, [u64; 2]) {
    let log = Log::default();
    let l = log.clone();
    let mut services = Services::default();
    if web {
        services.download = Some(Box::new(move |name: &str, bytes: &[u8]| {
            l.borrow_mut().push((name.to_string(), bytes.to_vec()));
            Ok(())
        }));
    } else {
        services.reveal = Some(Box::new(move |path: &str| {
            l.borrow_mut().push((path.to_string(), vec![]));
            Ok(())
        }));
    }
    let mut app = crate::testing::windowed(VectorcraftApp::new(Session::new(), services));
    app.run("file.new", json!({"width": 200, "height": 100})).unwrap();
    app.session.paint.stroke = vectorcraft_color::Paint::None;
    let mut rect = |x: f64| app.run("shape.rectangle", json!({"x": x, "y": 10, "width": 30, "height": 20})).unwrap()["id"].as_u64().unwrap();
    let ids = [rect(10.0), rect(100.0)];
    app.run("select.set", json!({"ids": ids})).unwrap();
    (app, log, ids)
}

fn assets(app: &mut VectorcraftApp) -> Vec<Value> {
    app.run("assets.list", json!({})).unwrap()["assets"].as_array().unwrap().clone()
}

#[test]
fn export_selection_collects_the_selection_and_opens_the_assets_tab() {
    let (mut app, log, _) = app(true);
    assert!(crate::menus::enabled(&app, "file.exportSelection"));
    let r = app.run("file.exportSelection", json!({"multiple": true})).unwrap();
    let list = assets(&mut app);
    assert_eq!(list.len(), 2, "one asset per object");
    let ids: Vec<Value> = list.iter().map(|a| a["id"].clone()).collect();
    assert_eq!(r["assets"], json!(ids));
    assert_eq!(kind(&app).as_deref(), Some(export_for_screens::KIND));
    assert_eq!((field(&app, "tab"), field(&app, "assets")), (json!("assets"), json!(ids)));
    // Collecting the same art again opens on the same assets.
    cancel(&mut app);
    app.run("file.exportSelection", json!({"multiple": true})).unwrap();
    assert_eq!(assets(&mut app).len(), 2);
    assert_eq!(field(&app, "assets"), json!(ids));
    let names = Window::default().names(&mut app);
    assert!(["Asset 1", "Asset 2", "Clear Selection"].iter().all(|n| names.iter().any(|s| s == n)), "{names:?}");
    // The web downloads both as one zip, in the 1x sub-folder Create Sub-folders makes by default.
    try_confirm(&mut app).unwrap();
    {
        let log = log.borrow();
        let [(_, zip)] = log.as_slice() else { panic!("one download") };
        assert_eq!(zip_names(zip), ["1x/Asset-1.png", "1x/Asset-2.png"]);
    }
    assert_eq!(kind(&app), None);
    // Nothing selected: Export Selection is off; document.exportSelection still exports in one go.
    app.run("select.set", json!({"ids": []})).unwrap();
    assert!(!crate::menus::enabled(&app, "file.exportSelection"));
    app.run("select.set", json!({"ids": [list[0]["nodes"][0]]})).unwrap();
    assert!(app.session.execute("document.exportSelection", &json!({"format": "png"})).unwrap()["dataBase64"].is_string());
}

#[test]
fn export_selection_as_one_asset() {
    // By default the selection, ungrouped, becomes one asset of it all; `multiple: false` says so too.
    for p in [json!({}), json!({"multiple": false})] {
        let (mut app, _, ids) = app(true);
        app.run("file.exportSelection", p.clone()).unwrap();
        let list = assets(&mut app);
        assert_eq!(list.len(), 1, "{p}");
        assert_eq!(list[0]["nodes"], json!(ids), "{p}");
        assert_eq!(field(&app, "assets"), json!([list[0]["id"]]), "{p}");
    }
}

#[test]
fn the_assets_tab_exports_the_checked_assets_into_the_folder() {
    let (mut app, log, _) = app(false);
    app.run("assets.add", json!({})).unwrap();
    let ids: Vec<u64> = assets(&mut app).iter().map(|a| a["id"].as_u64().unwrap()).collect();
    app.run("file.exportForScreens", json!({})).unwrap();
    assert_eq!((field(&app, "tab"), field(&app, "assets")), (json!("artboards"), json!(ids)), "every asset checked");
    set(&mut app, "tab", json!("assets"));
    frame(&mut app);
    // Nothing checked keeps the dialog open.
    set(&mut app, "assets", json!([]));
    let _ = try_confirm(&mut app);
    assert_eq!(kind(&app).as_deref(), Some(export_for_screens::KIND));
    let dir = std::env::temp_dir().join(format!("vc-efs-assets-{}", std::process::id()));
    let folder = dir.to_string_lossy().replace('\\', "/");
    set(&mut app, "folder", json!(folder));
    set(&mut app, "assets", json!([ids[1], 999]));
    set(&mut app, "formats", json!([{"format": "png", "scale": "2x", "suffix": "@2x"}]));
    try_confirm(&mut app).unwrap();
    // Create Sub-folders is on by default: a folder per scale.
    assert_eq!(files_under(&dir), ["2x/Asset-2@2x.png"]);
    let png = craft_image_codecs::decode(&std::fs::read(dir.join("2x").join("Asset-2@2x.png")).unwrap())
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
        .unwrap();
    assert_eq!((png.width(), png.height()), (60, 40), "the asset's art at 2x");
    assert_eq!(log.borrow().len(), 1, "Open Location shows the file");
    // The rows are remembered for the dialog and the Asset Export panel alike.
    assert_eq!(app.run("document.exportSettings", json!({})).unwrap()["settings"]["formats"][0]["scale"], "2x");
    let _ = std::fs::remove_dir_all(dir);
}

/// [`app`] with a 3D asset named Solid in mesh format `format` and a picture asset named Flat.
fn solid_and_flat(web: bool, format: &str) -> (VectorcraftApp, Log, [u64; 2]) {
    let (mut app, log, [a, b]) = app(web);
    app.run("select.set", json!({"ids": [a]})).unwrap();
    app.run("effect.apply", json!({"effect": "threeD.extrude", "params": {}})).unwrap();
    let solid = app.run("assets.add3D", json!({"ids": [a], "format": format})).unwrap()["assets"][0].as_u64().unwrap();
    let flat = app.run("assets.add", json!({"ids": [b], "name": "Flat"})).unwrap()["assets"][0].as_u64().unwrap();
    app.run("assets.rename", json!({"asset": solid, "name": "Solid"})).unwrap();
    (app, log, [solid, flat])
}

/// Opens Export for Screens on its Assets tab, with every asset checked.
fn open_assets_tab(app: &mut VectorcraftApp) {
    let ids: Vec<Value> = assets(app).iter().map(|a| a["id"].clone()).collect();
    app.run("file.exportForScreens", json!({})).unwrap();
    assert_eq!(field(app, "assets"), json!(ids), "every asset checked");
    set(app, "tab", json!("assets"));
}

/// The window's dialogs over `app`, with Export for Screens open on its Assets tab. The panel's window has a dialog
/// host of its own, so the dialog opens once the panel holds the app.
fn assets_tab_panel(app: VectorcraftApp) -> Panel {
    let mut panel = Panel::new(app, crate::tests::picks::dialogs);
    panel.room(egui::vec2(1100.0, 1000.0));
    open_assets_tab(&mut panel.app());
    panel.frame();
    panel
}

/// The Assets tab lists 3D assets beside the others, marked 3D with their mesh format, in both views.
#[test]
fn the_assets_tab_lists_3d_assets_with_their_mesh_format() {
    let (app, ..) = solid_and_flat(false, "usdz");
    let mut panel = assets_tab_panel(app);
    let paints = |panel: &Panel, text: &str| !panel.painted(text).is_empty();
    assert!(["Solid", "Flat", "3D", "USDZ"].iter().all(|text| paints(&panel, text)), "{:?}", panel.texts());
    set(&mut panel.app(), "view", json!("list"));
    panel.frame();
    assert!(["Solid", "Flat", "3D USDZ"].iter().all(|text| paints(&panel, text)), "{:?}", panel.texts());
}

/// A mixed export writes the 3D assets' mesh files beside the pictures. The dialog and the status bar count both, and
/// the document remembers the settings.
#[test]
fn the_assets_tab_exports_meshes_beside_pictures() {
    let (mut app, log, _) = solid_and_flat(false, "obj");
    open_assets_tab(&mut app);
    let dir = vectorcraft_testkit::TempDir::new("screens-mixed-assets");
    set(&mut app, "folder", json!(dir.to_string_lossy().replace('\\', "/")));
    set(&mut app, "openLocation", json!(false));
    // The picture, the OBJ and its MTL.
    let names = Window::default().names(&mut app);
    assert!(names.iter().any(|n| n == "Selected: 2, Total number of files to export: 3"), "{names:?}");
    try_confirm(&mut app).unwrap();
    assert_eq!(kind(&app), None, "{}", app.ui.status);
    assert_eq!(files_under(&dir), ["1x/Flat.png", "Solid.mtl", "Solid.obj"]);
    assert!(app.ui.status.starts_with("Exported 3 files"), "{}", app.ui.status);
    assert!(log.borrow().is_empty(), "Open Location is off");
    let saved = app.run("document.exportSettings", json!({})).unwrap()["settings"].clone();
    assert_eq!((&saved["folders"], &saved["openLocation"]), (&json!("rows"), &json!(false)), "{saved}");
}

/// With 3D assets alone checked, the format rows and the pictures' names and sub-folders are off, the presets menu stays
/// on, and the export writes the mesh files without remembering picture settings. Checking a picture turns them on again.
#[test]
fn only_3d_assets_turn_the_picture_settings_off() {
    let (app, _, [solid, flat]) = solid_and_flat(false, "usda");
    let dir = vectorcraft_testkit::TempDir::new("screens-only-3d");
    let mut panel = assets_tab_panel(app);
    set(&mut panel.app(), "subfolders", json!(true));
    panel.frame();
    let text = craft::ui::contract::Role::TEXT_INPUT;
    let rows = ["iOS", "Android", "Format Settings", "+ Add Scale"];
    let names = |panel: &Panel| {
        let check = panel.enabled_role("Create Sub-folders", craft::ui::contract::Role::CHECK_BOX);
        [panel.enabled_role("Prefix:", text), panel.enabled_role("Filename Pattern", text), check]
    };
    assert!(rows.iter().all(|name| panel.enabled(name)));
    assert_eq!(names(&panel), [true; 3]);
    set(&mut panel.app(), "assets", json!([solid]));
    panel.frame();
    assert!(rows.iter().all(|name| !panel.enabled(name)));
    assert_eq!(names(&panel), [false; 3]);
    assert!(!panel.enabled_role("Format", craft::ui::contract::Role::COMBO_BOX));
    assert!(panel.enabled("Format Presets"));
    set(&mut panel.app(), "assets", json!([solid, flat]));
    panel.frame();
    assert!(rows.iter().all(|name| panel.enabled(name)));
    assert_eq!(names(&panel), [true; 3]);
    // Open Format Settings close once no picture is left checked.
    set(&mut panel.app(), "__settings", json!("jpg"));
    panel.frame();
    assert_eq!(field(&panel.app(), "__settings"), "jpg");
    set(&mut panel.app(), "assets", json!([solid]));
    panel.frame();
    assert_eq!(field(&panel.app(), "__settings"), "");
    assert!(!panel.enabled("Format Settings"));
    // The format rows do not matter to a mesh file, so an export without any works.
    set(&mut panel.app(), "formats", json!([]));
    set(&mut panel.app(), "folder", json!(""));
    try_confirm(&mut panel.app()).unwrap_err();
    assert_eq!(kind(&panel.app()).as_deref(), Some(export_for_screens::KIND), "a folder is still needed");
    let field_folder = json!(dir.to_string_lossy().replace('\\', "/"));
    set(&mut panel.app(), "folder", field_folder.clone());
    set(&mut panel.app(), "openLocation", json!(false));
    try_confirm(&mut panel.app()).unwrap();
    assert_eq!(files_under(&dir), ["Solid.usda"], "{}", panel.app().ui.status);
    // The document remembers where the files went, and nothing about pictures.
    let saved = panel.app().run("document.exportSettings", json!({})).unwrap()["settings"].clone();
    assert_eq!((&saved["folder"], &saved["openLocation"]), (&field_folder, &json!(false)), "{saved}");
    assert!(saved.get("formats").is_none() && saved.get("prefix").is_none(), "{saved}");
    panel.app().run("file.exportForScreens", json!({})).unwrap();
    let opened = ["folder", "openLocation", "subfolders"].map(|key| field(&panel.app(), key));
    assert_eq!(opened, [field_folder, json!(false), json!(true)]);
}

/// The web downloads the mesh file and the picture, each as itself.
#[test]
fn the_web_downloads_meshes_and_pictures() {
    let (mut app, log, _) = solid_and_flat(true, "usda");
    open_assets_tab(&mut app);
    try_confirm(&mut app).unwrap();
    assert_eq!(log.borrow().iter().map(|(name, _)| name.clone()).collect::<Vec<_>>(), ["Solid.usda", "Flat.png"]);
    assert_eq!((kind(&app), app.ui.status.as_str()), (None, "Downloaded 2 files"));
}

/// On the web, pictures that cannot be made keep the mesh files from downloading too.
#[test]
fn a_web_export_downloads_nothing_when_a_half_fails() {
    let (mut app, log, [solid, flat]) = solid_and_flat(true, "usda");
    let pictures = |format: &str| ("document.exportForScreens", json!({"assets": [flat], "formats": [{"format": format}]}));
    let mut write = |format| crate::panels::asset_export::write_assets(&mut app, Some(json!({"assets": [solid]})), Some(pictures(format)));
    write("nope").unwrap_err();
    assert!(log.borrow().is_empty(), "nothing downloaded");
    write("png").unwrap();
    assert_eq!(log.borrow().len(), 2);
}

/// The mesh files of an asset are counted once, not again after it or an artboard is renamed or the export settings change.
/// A new format, a change to the art or a document setting that changes how it draws counts them again.
#[test]
fn renaming_an_asset_does_not_count_its_mesh_files_again() {
    let (mut app, _, [solid, _]) = solid_and_flat(false, "obj");
    let mut counts = export_for_screens::MeshCounts::default();
    let mut count = |app: &VectorcraftApp| {
        let st = app.session.active().unwrap();
        (counts.files((st.uid, st.revision), &st.doc, vec![solid]), counts.counted)
    };
    assert_eq!(count(&app), (2, 1));
    app.run("assets.rename", json!({"asset": solid, "name": "Cube"})).unwrap();
    assert_eq!(count(&app), (2, 1), "a new name");
    app.run("artboard.rename", json!({"indices": [0], "name": "Cover"})).unwrap();
    assert_eq!(count(&app), (2, 1), "a new artboard name");
    app.run("assets.settings.set", json!({"formats": [{"format": "jpg"}]})).unwrap();
    assert_eq!(count(&app), (2, 1), "new export settings");
    app.run("assets.set3DFormat", json!({"assets": [solid], "format": "usdz"})).unwrap();
    assert_eq!(count(&app), (1, 2), "a new format");
    app.run("shape.rectangle", json!({"x": 1, "y": 1, "width": 5, "height": 5})).unwrap();
    assert_eq!(count(&app), (1, 3), "changed art");
    app.run("document.setup", json!({"dontFillOpenPaths": true})).unwrap();
    assert_eq!(count(&app), (1, 4), "open paths without their fills");
}

/// On the web, a prefix that would give the pictures' ZIP the name of the mesh files' ZIP leaves both under names of their
/// own.
#[test]
fn a_web_export_keeps_its_two_zips_apart() {
    let (mut app, log, [solid, flat]) = solid_and_flat(true, "usda");
    std::sync::Arc::make_mut(&mut app.session.active_mut().unwrap().doc).title = "3D".into();
    let meshes = json!({"assets": [solid], "zip": true});
    let pictures = json!({"assets": [flat], "zip": true, "prefix": "3D-", "formats": [{"format": "png"}]});
    crate::panels::asset_export::write_assets(&mut app, Some(meshes), Some(("document.exportForScreens", pictures))).unwrap();
    let log = log.borrow();
    assert_eq!(log.iter().map(|(name, _)| name.as_str()).collect::<Vec<_>>(), ["3D-3D.zip", "Pictures-3D-3D.zip"]);
    assert_eq!(zip_names(&log[0].1), ["Solid.usda"]);
}

/// With Background Export off, an export of 3D assets alone waits for a save being written without holding the interface.
/// Picture settings changed meanwhile stay, and the document remembers the folder and Open Location beside them.
#[test]
fn a_queued_mesh_export_keeps_the_picture_settings_changed_meanwhile() {
    use crate::tests::background::{Gate, threaded};
    let (mut app, _, [solid, _]) = solid_and_flat(false, "usda");
    let dir = vectorcraft_testkit::TempDir::new("meshes-behind-save");
    let folder = dir.to_string_lossy().replace('\\', "/");
    let gate = Gate::default();
    let writer = gate.clone();
    app.services.write_shared = Some(std::sync::Arc::new(move |_, _| {
        writer.wait();
        Ok(())
    }));
    app.services.write = Some(Box::new(|path, bytes| std::fs::write(path, bytes).map_err(|error| error.to_string())));
    app.services.write_new = Some(std::sync::Arc::new(|path, bytes| std::fs::write(path, bytes).map(|()| true).map_err(|error| error.to_string())));
    threaded(&mut app);
    assert_eq!(app.run("file.save", json!({"path": "/docs/meshes.vectorcraft"})).unwrap()["background"], true);
    let waited = gate.open_on_wait();
    app.session.prefs.background_export = false;
    let params = json!({"assets": [solid], "folder": folder, "openLocation": false});
    let reply = crate::io::export::export_screen_meshes(&mut app, params).unwrap();
    assert_eq!(reply, json!({"background": true, "queued": true}));
    assert!(!waited.get(), "the interface waited for the save");
    assert!(files_under(&dir).is_empty());
    app.run("assets.settings.set", json!({"formats": [{"format": "jpg", "scale": "2x"}]})).unwrap();
    gate.open();
    crate::background::wait_all(&mut app);
    assert_eq!(files_under(&dir), ["Solid.usda"], "{}", app.ui.status);
    let saved = app.run("document.exportSettings", json!({})).unwrap()["settings"].clone();
    assert_eq!((&saved["folder"], &saved["openLocation"]), (&json!(folder), &json!(false)), "{saved}");
    assert_eq!(saved["formats"][0]["format"], "jpg", "{saved}");
}

/// With Background Export off, an export of 3D assets alone that cannot be written after the save before it says so in a
/// dialog, since its own has closed by then, and the document does not remember the folder.
#[test]
fn a_queued_mesh_export_that_fails_says_so_in_a_dialog() {
    use crate::tests::background::{Gate, threaded};
    let (mut app, _, [solid, _]) = solid_and_flat(false, "usda");
    let dir = vectorcraft_testkit::TempDir::new("meshes-not-written");
    // A file is where the folder's parent would be.
    std::fs::write(dir.join("taken"), b"a file").unwrap();
    let folder = dir.join("taken").join("out").to_string_lossy().replace('\\', "/");
    let gate = Gate::default();
    let writer = gate.clone();
    app.services.write_shared = Some(std::sync::Arc::new(move |_, _| {
        writer.wait();
        Ok(())
    }));
    threaded(&mut app);
    assert_eq!(app.run("file.save", json!({"path": "/docs/meshes.vectorcraft"})).unwrap()["background"], true);
    app.session.prefs.background_export = false;
    let params = json!({"assets": [solid], "folder": folder, "openLocation": false});
    let reply = crate::io::export::export_screen_meshes(&mut app, params).unwrap();
    assert_eq!(reply, json!({"background": true, "queued": true}));
    assert_eq!(crate::dialogs::confirm::open_message(&app), None);
    gate.open();
    crate::background::wait_all(&mut app);
    let (message, _) = crate::dialogs::confirm::open_message(&app).expect("a dialog says the export failed");
    assert_eq!(message, "Can't export “out”.");
    let saved = app.run("document.exportSettings", json!({})).unwrap()["settings"].clone();
    assert_ne!(saved["folder"], json!(folder), "{saved}");
}

/// Without assets the tab says where to collect them.
#[test]
fn the_assets_tab_says_when_it_has_nothing_to_list() {
    let (app, ..) = app(false);
    let mut panel = assets_tab_panel(app);
    for view in ["grid", "list"] {
        set(&mut panel.app(), "view", json!(view));
        panel.frame();
        assert!(panel.texts().iter().any(|(text, _)| text.contains("No assets to export")), "{view}: {:?}", panel.texts());
    }
}

/// A saved opt-in controls collection across different groups, while an explicit command
/// parameter takes precedence in either direction.
#[test]
fn export_selection_per_object_preference_and_explicit_override() {
    for (saved, params, multiple) in [
        (false, json!({}), false),
        (true, json!({}), true),
        (true, json!({"multiple": false}), false),
        (false, json!({"multiple": true}), true),
        (true, json!({"multiple": null}), false),
    ] {
        let (mut app, _, ids) = app(true);
        for id in ids {
            app.run("select.set", json!({"ids": [id]})).unwrap();
            app.run("object.group", json!({})).unwrap();
        }
        app.run("select.set", json!({"ids": ids})).unwrap();
        let mut prefs = serde_json::to_value(&app.session.prefs).unwrap();
        prefs["exportSelectionPerObject"] = json!(saved);
        app.session.prefs = serde_json::from_value(prefs).unwrap();
        let reply = app.run("file.exportSelection", params.clone()).unwrap();
        let list = assets(&mut app);
        let expected: Vec<Value> = if multiple { ids.iter().map(|id| json!([id])).collect() } else { vec![json!(ids)] };
        let members: Vec<Value> = list.iter().map(|asset| asset["nodes"].clone()).collect();
        assert_eq!(members, expected, "saved={saved}, params={params}: collected artwork grouping");
        let collected: Vec<Value> = list.iter().map(|asset| asset["id"].clone()).collect();
        assert_eq!(reply["assets"], json!(collected));
        assert_eq!(field(&app, "assets"), json!(collected), "every collected asset is checked");
        assert_eq!(kind(&app).as_deref(), Some(export_for_screens::KIND));
        cancel(&mut app);
    }
}

/// Export Selection as Multiple Assets makes one asset of each selected group, in one undo step, and opens the Assets tab
/// with them checked, whether `exportSelectionPerObject` is saved off or on. Run again on the same art, it opens on
/// the same assets.
#[test]
fn export_selection_as_multiple_assets_makes_one_per_object() {
    for saved in [false, true] {
        let (mut app, _, ids) = app(true);
        let groups = ids.map(|id| {
            app.run("select.set", json!({"ids": [id]})).unwrap();
            app.run("object.group", json!({})).unwrap()["id"].as_u64().unwrap()
        });
        app.run("select.set", json!({"ids": groups})).unwrap();
        app.run("prefs.set", json!({"key": "exportSelectionPerObject", "value": saved})).unwrap();
        assert!(crate::menus::enabled(&app, "file.exportSelectionMultiple"));
        let reply = app.run("file.exportSelectionMultiple", json!({})).unwrap();
        let list = assets(&mut app);
        let members: Vec<Value> = list.iter().map(|asset| asset["nodes"].clone()).collect();
        assert_eq!(members, groups.map(|id| json!([id])), "saved={saved}: one asset per group");
        let collected: Vec<Value> = list.iter().map(|asset| asset["id"].clone()).collect();
        assert_eq!(reply, json!({"assets": collected}));
        assert_eq!(kind(&app).as_deref(), Some(export_for_screens::KIND));
        assert_eq!((field(&app, "tab"), field(&app, "assets")), (json!("assets"), json!(collected)), "saved={saved}: every asset is checked");
        cancel(&mut app);
        assert_eq!(app.run("file.exportSelectionMultiple", json!({})).unwrap(), reply, "saved={saved}: the same assets");
        assert_eq!(field(&app, "assets"), json!(collected));
        cancel(&mut app);
        app.run("edit.undo", json!({})).unwrap();
        assert!(assets(&mut app).is_empty(), "saved={saved}: the assets are one undo step");
    }
}

/// With one object selected, Export Selection as Multiple Assets makes one asset. With nothing selected it is dimmed, as
/// Export Selection is, and gives the same error; with a param it is refused. Neither makes an asset or opens a dialog.
#[test]
fn export_selection_as_multiple_assets_needs_a_selection_and_takes_no_params() {
    let (mut app, _, [first, _]) = app(true);
    let error = app.run("file.exportSelectionMultiple", json!({"multiple": false})).unwrap_err();
    assert_eq!(error, "file.exportSelectionMultiple takes no parameters");
    app.run("select.none", json!({})).unwrap();
    assert!(!crate::menus::enabled(&app, "file.exportSelectionMultiple"));
    let error = app.run("file.exportSelectionMultiple", json!({})).unwrap_err();
    assert_eq!(error, app.run("file.exportSelection", json!({})).unwrap_err());
    assert!(assets(&mut app).is_empty());
    assert_eq!(kind(&app), None);
    app.run("select.set", json!({"ids": [first]})).unwrap();
    app.run("file.exportSelectionMultiple", Value::Null).unwrap();
    let members: Vec<Value> = assets(&mut app).iter().map(|asset| asset["nodes"].clone()).collect();
    assert_eq!(members, [json!([first])]);
}

/// Changing the preference through the registry affects the next export and survives saving and
/// restoring preferences in another app.
#[test]
fn export_selection_per_object_prefs_set_and_roundtrip() {
    for enabled in [true, false] {
        let (mut live, _, live_ids) = app(true);
        live.run("prefs.set", json!({"key": "exportSelectionPerObject", "value": true})).unwrap();
        live.run("prefs.set", json!({"key": "exportSelectionPerObject", "value": enabled})).unwrap();
        let saved = serde_json::to_string(&live.session.prefs).unwrap();
        let (mut restored, _, restored_ids) = app(true);
        restored.session.prefs = serde_json::from_str(&saved).unwrap();
        for (mut app, ids) in [(live, live_ids), (restored, restored_ids)] {
            let error = app.run("file.exportSelection", json!({"multiple": "true"})).unwrap_err();
            assert!(error.contains("`multiple` must be true or false"), "{error}");
            assert!(assets(&mut app).is_empty());
            assert_eq!(kind(&app), None);
            let reply = app.run("file.exportSelection", json!({})).unwrap();
            let list = assets(&mut app);
            let expected: Vec<Value> = if enabled { ids.iter().map(|id| json!([id])).collect() } else { vec![json!(ids)] };
            let members: Vec<Value> = list.iter().map(|asset| asset["nodes"].clone()).collect();
            assert_eq!(members, expected, "enabled={enabled}");
            assert_eq!(field(&app, "assets"), reply["assets"]);
            cancel(&mut app);
        }
    }
}

/// A legacy or malformed saved value leaves export combined without discarding other settings.
#[test]
fn export_selection_per_object_missing_or_malformed_saved_preference() {
    for saved in [None, Some(Value::Null), Some(json!("true")), Some(json!(1)), Some(json!([])), Some(json!({}))] {
        let (mut app, _, ids) = app(true);
        let mut prefs = json!({"keyboardIncrement": 7});
        if let Some(value) = saved {
            prefs["exportSelectionPerObject"] = value;
        }
        app.session.prefs = serde_json::from_value(prefs.clone()).unwrap();
        assert_eq!(app.run("prefs.get", json!({"key": "keyboardIncrement"})).unwrap().as_f64(), Some(7.0));
        app.run("file.exportSelection", json!({})).unwrap();
        let list = assets(&mut app);
        assert_eq!(list.len(), 1, "{prefs}");
        assert_eq!(list[0]["nodes"], json!(ids), "{prefs}");
        assert_eq!(field(&app, "assets"), json!([list[0]["id"]]));
        cancel(&mut app);
    }
}
