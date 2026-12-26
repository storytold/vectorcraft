//! Export for Screens' Assets tab and File → Export Selection…, driven through the dialog host
//! headlessly: collecting the selection, the checked assets, desktop folders and web downloads.

use serde_json::{Value, json};
use vectorcraft_engine::Session;

use super::export_for_screens;
use super::tests_export::{cancel, frame, kind, set, try_confirm};
use super::tests_screens::{Log, Window, field, files_under, zip_names};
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

/// 3D assets export as mesh files from the Asset Export panel: the Assets tab lists and checks the
/// picture assets alone.
#[test]
fn the_assets_tab_leaves_3d_assets_out() {
    let (mut app, _, [a, b]) = app(false);
    app.run("select.set", json!({"ids": [a]})).unwrap();
    app.run("effect.apply", json!({"effect": "threeD.extrude", "params": {}})).unwrap();
    let three_d = app.run("assets.add3D", json!({"ids": [a]})).unwrap()["assets"][0].as_u64().unwrap();
    let picture = app.run("assets.add", json!({"ids": [b], "name": "Flat"})).unwrap()["assets"][0].as_u64().unwrap();
    app.run("assets.rename", json!({"asset": three_d, "name": "Solid"})).unwrap();
    app.run("file.exportForScreens", json!({})).unwrap();
    assert_eq!(field(&app, "assets"), json!([picture]));
    set(&mut app, "tab", json!("assets"));
    let shows = |names: &[String], name: &str| names.iter().any(|n| n == name);
    let names = Window::default().names(&mut app);
    assert!(shows(&names, "Flat") && !shows(&names, "Solid"), "{names:?}");
    // Opened from the panel with both checked, the tab still shows the picture asset alone.
    export_for_screens::open_assets(&mut app, Some(&[three_d, picture]));
    let names = Window::default().names(&mut app);
    assert!(shows(&names, "Flat") && !shows(&names, "Solid"), "{names:?}");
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
