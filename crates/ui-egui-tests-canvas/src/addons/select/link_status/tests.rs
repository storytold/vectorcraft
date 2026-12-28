use serde_json::{Value, json};

use super::{COMMAND, refresh};
use crate::addons::select::tests::new_app;
use crate::{VectorcraftApp, menus};

include!("../../../../../ui-egui/src/tests/support/addons/select/link_status/tests.rs");

#[test]
fn linked_files_are_still_rechecked_when_the_drawing_does_not_change() {
    let dir = Folder::new("cached-linked-file");
    let mut app = new_app();
    app.run("file.new", json!({"width": 400, "height": 300})).unwrap();
    let path = dir.file("linked.png", &png(20, 20));
    app.run("file.place", json!({"path": path, "at": [100, 100], "link": true})).unwrap();
    refresh(&mut app, 0.0);
    assert_eq!(app.ui.link_statuses.has, [true, false, false, false]);

    std::fs::remove_file(&path).unwrap();
    app.run("select.none", json!({})).unwrap();
    refresh(&mut app, 1.0);
    assert_eq!(app.ui.link_statuses.has, [true, false, false, false], "selection does not advance the disk recheck");
    refresh(&mut app, 3.0);
    assert_eq!(app.ui.link_statuses.has, [false, false, true, false], "the linked file disappearing is noticed");
}

#[test]
fn edit_original_tracks_a_missing_link_until_its_file_returns() {
    let dir = Folder::new("edit-original-link-availability");
    let (mut app, healthy, missing, _) = app(&dir);
    refresh(&mut app, 1.0);

    app.run("select.set", json!({"ids": [healthy]})).unwrap();
    assert!(menus::enabled(&app, "links.editOriginal"));
    refresh(&mut app, 1.0);
    assert!(menus::enabled(&app, "links.editOriginal"));
    app.run("select.set", json!({"ids": [missing]})).unwrap();
    assert!(!menus::enabled(&app, "links.editOriginal"));
    refresh(&mut app, 1.0);
    assert!(!menus::enabled(&app, "links.editOriginal"));
    let error = app.run("links.editOriginal", json!({"id": missing})).unwrap_err();
    assert!(error.contains("relink it first"), "{error}");

    let replacement = dir.file("replacement.png", &png(30, 20));
    app.run("links.relink", json!({"ids": [missing], "path": replacement})).unwrap();
    refresh(&mut app, 1.1);
    assert!(menus::enabled(&app, "links.editOriginal"));
    app.run("edit.undo", json!({})).unwrap();
    refresh(&mut app, 1.2);
    assert!(!menus::enabled(&app, "links.editOriginal"));

    dir.file("harbour.png", &png(30, 20));
    refresh(&mut app, 5.0);
    assert!(menus::enabled(&app, "links.editOriginal"));
}

#[test]
fn edit_original_rechecks_a_file_found_beside_the_document() {
    let original = Folder::new("edit-original-stored-path");
    let relocated = Folder::new("edit-original-document-folder");
    let (mut app, _, harbour, _) = app(&original);
    app.session.doc_mut().unwrap().path = Some(relocated.0.join("drawing.vectorcraft").to_string_lossy().into_owned());
    app.run("select.set", json!({"ids": [harbour]})).unwrap();
    refresh(&mut app, 1.0);
    assert!(!menus::enabled(&app, "links.editOriginal"));

    let path = relocated.file("harbour.png", &png(30, 20));
    refresh(&mut app, 4.0);
    assert!(menus::enabled(&app, "links.editOriginal"));

    std::fs::remove_file(path).unwrap();
    assert!(menus::enabled(&app, "links.editOriginal"));
    refresh(&mut app, 7.0);
    assert!(!menus::enabled(&app, "links.editOriginal"));
}

#[test]
fn links_menu_refreshes_when_tabs_switch_and_when_undo_restores_art() {
    let dir = Folder::new("cached-tabs-undo");
    let (mut app, _, harbour, _) = app(&dir);
    let original = [true, true, true, false];
    refresh(&mut app, 1.0);
    assert_eq!(app.ui.link_statuses.has, original);

    app.run("file.new", json!({"width": 400, "height": 300})).unwrap();
    refresh(&mut app, 1.1);
    assert_eq!(app.ui.link_statuses.has, [false; 4], "switching tabs clears the old tab's menu statuses immediately");
    app.run("document.activate", json!({"index": 0})).unwrap();
    refresh(&mut app, 1.2);
    assert_eq!(app.ui.link_statuses.has, original);

    app.run("select.set", json!({"ids": [harbour]})).unwrap();
    app.run("edit.clear", json!({})).unwrap();
    refresh(&mut app, 2.0);
    assert_eq!(app.ui.link_statuses.has, [true, true, false, false]);
    app.run("edit.undo", json!({})).unwrap();
    refresh(&mut app, 3.0);
    assert_eq!(app.ui.link_statuses.has, original, "Undo restores the omitted linked artwork and its menu status");
}

#[test]
fn links_menu_refreshes_when_either_link_base_changes() {
    let original = Folder::new("cached-links-original");
    let relocated = Folder::new("cached-links-relocated");
    let (mut app, _, _, _) = app(&original);
    let drawing = |folder: &Folder| folder.0.join("drawing.vectorcraft").to_string_lossy().into_owned();
    let current = drawing(&original);
    let other = drawing(&relocated);
    relocated.file("harbour.png", &png(30, 20));
    app.session.doc_mut().unwrap().path = Some(current.clone());
    refresh(&mut app, 1.0);
    assert!(app.ui.link_statuses.has[2]);

    app.session.doc_mut().unwrap().path = Some(other.clone());
    refresh(&mut app, 1.75);
    assert!(!app.ui.link_statuses.has[2], "the current document's folder can resolve the link");
    app.session.doc_mut().unwrap().path = Some(current);
    refresh(&mut app, 2.5);
    assert!(app.ui.link_statuses.has[2]);

    app.session.doc_mut().unwrap().links_from = Some(other);
    refresh(&mut app, 3.25);
    assert!(!app.ui.link_statuses.has[2], "the link source folder can resolve the link too");
}

#[test]
fn the_dialog_draws_its_images_and_buttons() {
    let dir = Folder::new("drawn");
    let (app, ..) = app(&dir);
    let mut p = crate::tests::panel_harness::Panel::new(app, crate::tests::picks::dialogs);
    menus::invoke(&mut p.app(), COMMAND, Value::Null);
    p.frame();
    for name in ["river.png", "harbour.png", "Select", "Cancel"] {
        assert!(p.shows(name), "{name} is drawn");
    }
}
