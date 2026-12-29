//! The Asset Export panel driven by control name: the shared export settings rows, the panel menu's
//! `ui.assetExport.*` commands, presets, Create Sub-folders and Open Location, and Export.

use std::cell::RefCell;
use std::rc::Rc;

use serde_json::{Value, json};
use vectorcraft_engine::Session;

use crate::tests::panel_harness::Panel;
use crate::{Services, VectorcraftApp};

include!("../../../ui-egui/src/tests/support/panels/tests_asset_export.rs");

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
