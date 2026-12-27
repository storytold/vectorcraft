//! Export for Screens' Assets tab and File → Export Selection…, driven through the dialog host
//! headlessly: collecting the selection, the checked assets, desktop folders and web downloads.

use serde_json::json;
use vectorcraft_engine::Session;

use super::export_for_screens;
use super::tests_screens::{Log, files_under, zip_names};
use crate::{Services, VectorcraftApp};

include!("../tests/support/dialogs/tests_screen_assets.rs");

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
