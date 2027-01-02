//! The Asset Export panel driven by control name: the shared export settings rows, the panel menu's
//! `ui.assetExport.*` commands, presets, Create Sub-folders and Open Location, and Export.

use std::cell::RefCell;
use std::rc::Rc;

use serde_json::{Value, json};
use vectorcraft_engine::Session;

use crate::tests::panel_harness::Panel;
use crate::{Services, VectorcraftApp};

include!("../../../ui-egui/src/tests/support/panels/tests_asset_export.rs");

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

#[test]
fn a_dxf_asset_downloads_with_its_image_as_one_zip() {
    let (mut app, log, _) = app(true);
    let mut png = std::io::Cursor::new(vec![]);
    image::RgbaImage::from_pixel(8, 8, image::Rgba([200, 40, 40, 255])).write_to(&mut png, image::ImageFormat::Png).unwrap();
    let placed = app
        .run("file.place", json!({"name": "photo.png", "dataBase64": vectorcraft_format::base64_encode(&png.into_inner()), "link": false}))
        .unwrap();
    app.run("assets.add", json!({"ids": placed["ids"], "name": "Photo"})).unwrap();
    app.run("assets.settings.set", json!({"formats": [{"format": "dxf"}], "subfolders": false})).unwrap();
    let mut p = panel(app);
    p.click("Export");
    let log = log.borrow();
    let [(name, bytes)] = log.as_slice() else { panic!("expected one download: {}", p.app().ui.status) };
    assert_eq!(name, "Photo.zip");
    let zip = vectorcraft_engine::cmd::fileio::zip::Archive::open(bytes, 2).unwrap();
    let dxf = zip.read("Photo.dxf", 1_000_000).unwrap().unwrap();
    let dxf = std::str::from_utf8(&dxf).unwrap();
    let image = dxf.lines().map(str::trim).find(|line| line.ends_with(".png")).unwrap();
    let png = zip.read(image, 1_000_000).unwrap().unwrap();
    assert!(png.starts_with(b"\x89PNG"));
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
        let ctx = app.ui_ctx().clone().unwrap();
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
        let ctx = app.ui_ctx().clone().unwrap();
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
        let ctx = app.ui_ctx().clone().unwrap();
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
        let ctx = app.ui_ctx().clone().unwrap();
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

/// In a short panel, the row that Add Scale adds scrolls into view with the button, and the rows a platform
/// button sets leave the settings where they were.
#[test]
fn add_scale_scrolls_its_row_into_view_in_a_short_panel() {
    use craft::ui::contract::Role;
    let (mut app, _, [a, _]) = app(true);
    app.run("assets.add", json!({"ids": [a]})).unwrap();
    let mut p = panel(app);
    p.room(egui::vec2(300.0, 1600.0));
    p.frame();
    for _ in 0..7 {
        p.click("+ Add Scale");
    }
    p.room(egui::vec2(300.0, 280.0));
    p.frame();
    p.frame();
    let scale = p.rect_role("Scale", Role::COMBO_BOX);
    for _ in 0..20 {
        p.scroll_at(scale.center(), -120.0);
        p.frame();
    }
    // The frames until nothing moves, of at most 200.
    let settled = |p: &mut Panel, name: &str| {
        let mut last = p.rect(name);
        for _ in 0..200 {
            p.frame();
            p.frame();
            let now = p.rect(name);
            if now == last {
                return now;
            }
            last = now;
        }
        panic!("{name} still moves");
    };
    settled(&mut p, "+ Add Scale");
    p.click("+ Add Scale");
    p.frame();
    let add = settled(&mut p, "+ Add Scale");
    assert_eq!(settings(&p)["formats"].as_array().unwrap().len(), 9);
    assert!(p.in_view("+ Add Scale") && add.bottom() <= 280.5, "Add Scale at {add:?} left the view");

    // From the top, iOS sets three rows and stays in view.
    for _ in 0..20 {
        p.scroll_at(scale.center(), 120.0);
        p.frame();
    }
    let ios = settled(&mut p, "iOS");
    p.click("iOS");
    p.frame();
    assert_eq!(settled(&mut p, "iOS"), ios, "the platform button moved");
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
        let ctx = app.ui_ctx().clone().unwrap();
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
        let ctx = app.ui_ctx().clone().unwrap();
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
        let ctx = app.ui_ctx().clone().unwrap();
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
