//! The Links panel, its menu rows, Link Info, Edit Original / Show in Folder, the Placement Options
//! dialog and the Properties panel's image section, drawn headless.

use std::cell::{Cell, RefCell};
use std::rc::Rc;
use vectorcraft_ui_egui::testing::steps::AppSteps;

use egui::vec2;
use egui_kittest::Harness;
use egui_kittest::kittest::Queryable;
use serde_json::json;
use vectorcraft_engine::Session;

use crate::VectorcraftApp;
use crate::i18n::LangExt as _;
use crate::tests::panel_harness::Panel;
use crate::tests_labels::painted_text;

include!("../../../ui-egui/src/tests/support/panels/tests_links.rs");

#[test]
fn the_panel_lists_the_images_with_link_info_for_the_selected_one() {
    let dir = Folder::new("panel");
    let (app, linked, _) = app(&dir);
    let mut h = rig(app);
    assert!(shown(&h, "linked.png") && shown(&h, "embedded.png"));
    // The selection is the embedded image.
    assert!(shown(&h, "Embedded") && shown(&h, "Effective PPI"));
    h.state_mut().run("select.set", json!({"ids": [linked]})).unwrap();
    h.run_steps(2);
    assert!(shown(&h, "Linked") && shown(&h, "300 × 200 px") && shown(&h, "Location"));
}

#[test]
fn edit_original_and_show_in_folder_hand_the_file_to_the_system() {
    let dir = Folder::new("open");
    let (mut app, linked, embedded) = app(&dir);
    let opened: Rc<RefCell<Vec<(String, bool)>>> = Rc::default();
    let (o, r) = (opened.clone(), opened.clone());
    app.services.open_file = Some(Box::new(move |p: &str| {
        o.borrow_mut().push((p.to_string(), false));
        Ok(())
    }));
    app.services.reveal = Some(Box::new(move |p: &str| {
        r.borrow_mut().push((p.to_string(), true));
        Ok(())
    }));
    assert!(!crate::menus::enabled(&app, "links.editOriginal"), "the embedded image is selected");
    for selected in [vec![embedded], vec![]] {
        app.run("select.set", json!({"ids": selected})).unwrap();
        for command in ["links.reveal", "links.editOriginal"] {
            let error = app.run(command, json!({})).unwrap_err();
            assert!(error.contains("select a linked image"), "{command}, {selected:?}: {error}");
            assert_eq!(error.contains("embedded one has no file"), !selected.is_empty(), "{command}, {selected:?}: {error}");
        }
    }
    app.run("select.set", json!({"ids": [linked, embedded]})).unwrap();
    assert!(crate::menus::enabled(&app, "links.editOriginal"));
    for command in ["links.reveal", "links.editOriginal"] {
        for id in [json!("1"), json!(-1), json!(1.5)] {
            let error = app.run(command, json!({"id": id})).unwrap_err();
            assert!(error.contains(&format!("`id` is {id},")), "{command}: {error}");
        }
    }
    assert!(opened.borrow().is_empty());
    let r = app.run("links.editOriginal", json!({})).unwrap();
    let path = r["path"].as_str().unwrap().to_string();
    assert!(path.ends_with("linked.png"));
    app.run("links.reveal", json!({"id": linked})).unwrap();
    assert_eq!(*opened.borrow(), [(path.clone(), false), (path, true)]);
    // Without the services (the web): an error, nothing opened.
    (app.services.open_file, app.services.reveal) = (None, None);
    assert!(app.run("links.reveal", json!({"id": linked})).is_err());
    assert!(app.run("links.editOriginal", json!({"id": linked})).is_err());
}

/// Show in Folder and Edit Original hand over the file beside the document that the link's status is
/// about, and nothing when there is none, whatever path the link stores.
#[test]
fn edit_original_and_show_in_folder_use_the_file_the_link_was_found_at() {
    let dir = Folder::new("found");
    let (mut app, linked, _) = app(&dir);
    let handed: Rc<RefCell<Vec<std::path::PathBuf>>> = Rc::default();
    let (o, r) = (handed.clone(), handed.clone());
    app.services.open_file = Some(Box::new(move |p: &str| {
        o.borrow_mut().push(p.into());
        Ok(())
    }));
    app.services.reveal = Some(Box::new(move |p: &str| {
        r.borrow_mut().push(p.into());
        Ok(())
    }));
    app.session.doc_mut().unwrap().path = Some(dir.0.join("doc.vectorcraft").to_string_lossy().into_owned());
    app.run("select.set", json!({"ids": [linked]})).unwrap();
    let found = dir.0.join("linked.png");
    let url = format!("file:///{}", found.to_string_lossy().replace('\\', "/").trim_start_matches('/'));
    let gone = dir.0.join("gone").join("linked.png").to_string_lossy().into_owned();
    let stored = [r"\\192.0.2.1\share\linked.png".to_string(), "file://192.0.2.1/share/linked.png".to_string(), "linked.png".to_string(), url, gone];
    let store = |app: &mut VectorcraftApp, path: &str| {
        let doc = std::sync::Arc::make_mut(&mut app.session.doc_mut().unwrap().doc);
        let node = doc.node_mut(vectorcraft_doc::NodeId(linked)).unwrap();
        let vectorcraft_doc::NodeKind::Image(image) = &mut node.kind else { panic!("not an image") };
        image.link = Some(vectorcraft_doc::LinkInfo::new(path));
    };
    for path in &stored {
        store(&mut app, path);
        assert!(crate::menus::enabled(&app, "links.editOriginal"), "{path}");
        for command in ["links.reveal", "links.editOriginal"] {
            let reply = app.run(command, json!({"id": linked})).unwrap();
            assert_eq!(reply["path"].as_str().map(std::path::Path::new), Some(found.as_path()), "{command} {path}");
            assert_eq!(handed.borrow_mut().pop(), Some(found.clone()), "{command} {path}");
        }
    }
    std::fs::remove_file(&found).unwrap();
    for path in &stored {
        store(&mut app, path);
        assert!(!crate::menus::enabled(&app, "links.editOriginal"), "{path}");
        for command in ["links.reveal", "links.editOriginal"] {
            let error = app.run(command, json!({"id": linked})).unwrap_err();
            assert!(error.contains("relink it first"), "{command} {path}: {error}");
        }
    }
    assert!(handed.borrow().is_empty(), "nothing is handed over without a file");
}

/// Show in Folder and Edit Original hand over no file that can't be read, also before its contents
/// have been compared with the link.
#[cfg(unix)]
#[test]
fn edit_original_and_show_in_folder_refuse_a_file_that_cannot_be_read() {
    use std::os::unix::fs::PermissionsExt as _;
    let dir = Folder::new("unreadable");
    let (mut app, linked, _) = app(&dir);
    let handed: Rc<RefCell<Vec<String>>> = Rc::default();
    let (o, r) = (handed.clone(), handed.clone());
    app.services.open_file = Some(Box::new(move |p: &str| {
        o.borrow_mut().push(p.into());
        Ok(())
    }));
    app.services.reveal = Some(Box::new(move |p: &str| {
        r.borrow_mut().push(p.into());
        Ok(())
    }));
    let path = dir.0.join("linked.png");
    std::fs::write(&path, png(31, 21)).unwrap();
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o000)).unwrap();
    if std::fs::read(&path).is_ok() {
        return; // The superuser reads every file.
    }
    for command in ["links.reveal", "links.editOriginal"] {
        let error = app.run(command, json!({"id": linked})).unwrap_err();
        assert!(error.contains("relink it first"), "{command}: {error}");
    }
    assert_eq!(*handed.borrow(), Vec::<String>::new());
}

/// Edit Original of a placed document opens the file found beside the document in a tab.
#[test]
fn edit_original_opens_a_placed_document_where_it_was_found() {
    let dir = Folder::new("found-document");
    let mut source = Session::new();
    source.execute("file.new", &json!({"width": 100, "height": 50})).unwrap();
    source.execute("shape.rectangle", &json!({"x": 0, "y": 0, "width": 100, "height": 50})).unwrap();
    let badge = dir.file("badge.vectorcraft", &vectorcraft_format::save_file(&source.active().unwrap().doc));
    let (mut app, ..) = app(&dir);
    let placed = app.run("file.place", json!({"path": badge, "at": [100, 100], "link": true})).unwrap()["ids"][0].as_u64().unwrap();
    app.session.doc_mut().unwrap().path = Some(dir.0.join("doc.vectorcraft").to_string_lossy().into_owned());
    let doc = std::sync::Arc::make_mut(&mut app.session.doc_mut().unwrap().doc);
    let vectorcraft_doc::NodeKind::PlacedDocument(document) = &mut doc.node_mut(vectorcraft_doc::NodeId(placed)).unwrap().kind else {
        panic!("not a placed document")
    };
    document.link.path = r"\\192.0.2.1\share\badge.vectorcraft".into();
    let reply = app.run("links.editOriginal", json!({"id": placed})).unwrap();
    assert_eq!(reply["path"].as_str().map(std::path::Path::new), Some(std::path::Path::new(&badge)));
    assert_eq!(app.session.active().unwrap().path.as_deref().map(std::path::Path::new), Some(std::path::Path::new(&badge)));
    // Saving it there updates the document that places it.
    let shown = |app: &VectorcraftApp| {
        let node = app.session.documents()[0].doc.node(vectorcraft_doc::NodeId(placed)).unwrap();
        let vectorcraft_doc::NodeKind::PlacedDocument(document) = &node.kind else { panic!("not a placed document") };
        document.key.clone()
    };
    let before = shown(&app);
    app.run("shape.ellipse", json!({"x": 10, "y": 10, "width": 20, "height": 20})).unwrap();
    app.session.execute("document.save", &json!({})).unwrap();
    assert_ne!(shown(&app), before, "the placed art is read again");
}

#[test]
fn a_long_link_location_fits_the_minimum_width_float() {
    use crate::panel_docking::PANEL_MIN_WIDTH;
    use crate::tests::panel_harness::{Place, floated};

    let folder = Folder::new("location-width");
    let subfolder = folder.0.join("Überlagerung".repeat(5));
    std::fs::create_dir_all(&subfolder).unwrap();
    let path = subfolder.join("Éléments.png");
    std::fs::write(&path, png(30, 20)).unwrap();
    for locale in ["en", "fr", "de"] {
        let mut app = VectorcraftApp::new(Session::new(), Default::default());
        app.run("file.new", json!({"width": 400, "height": 300})).unwrap();
        let placed = app.run("file.place", json!({"path": path, "at": [100, 100]})).unwrap();
        let info = app.run("links.info", json!({"id": placed["ids"][0]})).unwrap();
        let location = info["location"].as_str().unwrap();
        let names = ["Location", location, "Show in Folder"];
        app.services.reveal = Some(Box::new(|_| Ok(())));
        let panel = floated(app, "links", locale, Place::Floating(PANEL_MIN_WIDTH), &names);
        let past = panel.past_named(&names);
        assert!(past.is_empty(), "{locale} location row outside {:?}: {past:?}", panel.body);
    }
}

/// The Location row of Link Info has a Show in Folder button that shows the file of the image Link
/// Info shows. An embedded image has no Location row; the button is off while the file is missing
/// and without a file manager (the web).
#[test]
fn link_infos_location_row_shows_the_file_in_its_folder() {
    crate::i18n::set_current(crate::i18n::Lang::EN);
    let dir = Folder::new("location-reveal");
    let (mut app, linked, embedded) = app(&dir);
    let other = dir.file("other.png", &png(30, 20));
    let other = app.run("file.place", json!({"path": other, "at": [50, 50]})).unwrap()["ids"][0].as_u64().unwrap();
    app.run("select.set", json!({"ids": [embedded]})).unwrap();
    let revealed: Rc<RefCell<Vec<String>>> = Rc::default();
    let r = revealed.clone();
    app.services.reveal = Some(Box::new(move |p: &str| {
        r.borrow_mut().push(p.to_string());
        Ok(())
    }));
    let path = |app: &mut VectorcraftApp, id: u64| app.run("links.info", json!({"id": id})).unwrap()["path"].as_str().unwrap().to_string();
    let (linked_path, other_path) = (path(&mut app, linked), path(&mut app, other));
    let mut h = Panel::new(app, super::links::show);
    let select = |h: &mut Panel, ids: &[u64]| {
        h.app().run("select.set", json!({ "ids": ids })).unwrap();
        h.frame();
    };
    // The button is pressed as a keyboard or screen-reader user presses it: focus, then Enter.
    let press = |h: &mut Panel| {
        h.focus("Show in Folder");
        h.key(egui::Key::Enter, egui::Modifiers::NONE);
    };
    // An embedded image has no file to show.
    assert!(!h.shows("Show in Folder"));
    select(&mut h, &[linked]);
    assert!(h.enabled("Show in Folder"));
    press(&mut h);
    select(&mut h, &[other]);
    assert!(h.enabled("Show in Folder"));
    press(&mut h);
    assert_eq!(*revealed.borrow(), [linked_path.clone(), other_path.clone()]);
    // Both images selected: Link Info shows the first selected, `linked`, while the list has `other`
    // (on top) first. Only the file of the image Link Info shows is handed over.
    select(&mut h, &[linked, other]);
    press(&mut h);
    assert_eq!(*revealed.borrow(), [linked_path.clone(), other_path.clone(), linked_path]);
    // A missing file: the row stays, the button is off once the panel looks at the files again.
    select(&mut h, &[other]);
    std::fs::remove_file(&other_path).unwrap();
    h.advance(3.0);
    h.frame();
    assert!(h.shows("Location") && !h.enabled("Show in Folder"));
    // Without a file manager (the web): off.
    select(&mut h, &[linked]);
    h.app().services.reveal = None;
    h.frame();
    assert!(!h.enabled("Show in Folder"));
    assert_eq!(revealed.borrow().len(), 3, "nothing more was shown");
}

#[test]
fn edit_original_with_chosen_editor_still_refuses_automation() {
    let dir = Folder::new("chosen-automation");
    let (mut app, linked, _) = app(&dir);
    app.ui.original_editor = serde_json::from_value(json!({"path": "/Apps/Editor.exe"})).unwrap();
    app.session.prefs.edit_original_system_defaults = false;
    app.services.open_in_application = Some(Box::new(|_, _| panic!("automation must not launch an editor")));
    app.ui.answering_control = true;
    assert!(app.run("links.editOriginal", json!({"id": linked})).unwrap_err().contains("only the person"));
    app.ui.answering_control = false;
    // A pass that carries injected input acts for automation too.
    let ctx = crate::testing::ui_context();
    app.adopt_context(&ctx);
    craft::ui::runtime::windows::WindowHost::of(&ctx).inject_key(egui::ViewportId::ROOT, craft::keymap::Key::A, Default::default(), false);
    ctx.run_ui(egui::RawInput::default(), |_| {
        assert!(app.run("links.editOriginal", json!({"id": linked})).unwrap_err().contains("only the person"));
    })
    .textures_delta
    .clear();
}

/// Placement Options without `ids` opens for an image in a symbol picked in the Links panel, which the canvas can't
/// select, and OK sets that image's options.
#[test]
fn placement_options_dialog_opens_for_a_symbol_image_picked_in_links() {
    use crate::tests::picks::{answer_dialog, open_dialogs};
    let dir = Folder::new("dialog-symbol-image");
    let (mut app, linked, _) = app(&dir);
    app.run("symbol.new", json!({"name": "Mark", "ids": [linked]})).unwrap();
    app.run("edit.clear", json!({"ids": selected(&app)})).unwrap();
    let list = app.run("links.list", json!({})).unwrap();
    let row = list["links"].as_array().unwrap().iter().find(|row| row["owner"]["kind"] == "symbol").unwrap();
    let id = row["id"].as_u64().unwrap();
    let mut panel = Panel::new(app, super::links::show);
    panel.click_with("linked.png", egui::Modifiers::NONE);

    let mut app = panel.app();
    assert!(selected(&app).is_empty());
    assert!(crate::menus::enabled(&app, "ui.placementOptionsDialog"));
    app.run("ui.placementOptionsDialog", json!({})).unwrap();
    let open = open_dialogs(&app);
    assert_eq!(open.len(), 1, "the dialog is open");
    answer_dialog(&mut app, open[0].id, &[("preserve", json!("fit"))], true);
    assert_eq!(preserve_of(&mut app, id), json!("fit"));
}

#[test]
fn placement_options_dialog_keeps_the_links_it_opened_on_when_the_selection_changes() {
    use crate::tests::picks::{answer_dialog, open_dialogs};
    let dir = Folder::new("dialog-selection");
    let (app, first, _) = app(&dir);
    let mut app = crate::testing::windowed(app);
    let c = dir.file("second.png", &png(60, 40));
    let second = app.run("file.place", json!({"path": c, "at": [200, 150]})).unwrap()["ids"][0].as_u64().unwrap();
    app.run("links.placementOptions", json!({"ids": [first], "preserve": "fill"})).unwrap();
    app.run("links.placementOptions", json!({"ids": [second], "preserve": "bounds"})).unwrap();
    let placement = |app: &mut VectorcraftApp, id: u64| app.run("links.placementOptions", json!({"ids": [id]})).unwrap()["placement"].clone();
    let second_before = placement(&mut app, second);

    app.run("select.set", json!({"ids": [first]})).unwrap();
    app.run("ui.placementOptionsDialog", json!({})).unwrap();
    let open = open_dialogs(&app);
    assert_eq!(open.len(), 1, "the dialog is open");
    app.run("select.set", json!({"ids": [second]})).unwrap();
    answer_dialog(&mut app, open[0].id, &[("preserve", json!("fit"))], true);

    assert_eq!(placement(&mut app, second), second_before, "the image selected after the dialog opened keeps its options");
    assert_eq!(placement(&mut app, first)["preserve"], json!("fit"), "OK applies to the image the dialog opened on");
}

/// Two linked images, the first with preserve `fill` and the second with `bounds`, in a window.
fn two_links(dir: &Folder) -> (VectorcraftApp, u64, u64) {
    let (app, first, _) = app(dir);
    let mut app = crate::testing::windowed(app);
    let c = dir.file("second.png", &png(60, 40));
    let second = app.run("file.place", json!({"path": c, "at": [200, 150]})).unwrap()["ids"][0].as_u64().unwrap();
    app.run("links.placementOptions", json!({"ids": [first], "preserve": "fill"})).unwrap();
    app.run("links.placementOptions", json!({"ids": [second], "preserve": "bounds"})).unwrap();
    (app, first, second)
}

#[test]
fn placement_options_dialog_keeps_the_links_it_opened_on_when_the_selection_is_emptied() {
    use crate::tests::picks::{answer_dialog, open_dialogs};
    let dir = Folder::new("dialog-deselect");
    let (mut app, first, second) = two_links(&dir);
    app.run("select.set", json!({"ids": [first]})).unwrap();
    app.run("ui.placementOptionsDialog", json!({})).unwrap();
    let open = open_dialogs(&app);
    app.run("select.set", json!({"ids": []})).unwrap();
    answer_dialog(&mut app, open[0].id, &[("preserve", json!("fit"))], true);
    assert!(open_dialogs(&app).is_empty(), "OK closes the dialog");
    assert_eq!(preserve_of(&mut app, first), json!("fit"));
    assert_eq!(preserve_of(&mut app, second), json!("bounds"));
}

#[test]
fn placement_options_dialog_changes_nothing_when_a_link_it_opened_on_is_deleted() {
    use craft::ui::dialog::HeldOk;

    use crate::tests::picks::{answer_dialog, open_dialogs};
    let dir = Folder::new("dialog-deleted");
    let (mut app, first, second) = two_links(&dir);
    app.run("select.set", json!({"ids": [first]})).unwrap();
    app.run("ui.placementOptionsDialog", json!({})).unwrap();
    let open = open_dialogs(&app);
    app.run("edit.clear", json!({})).unwrap();
    app.run("select.set", json!({"ids": [second]})).unwrap();
    let undo = app.session.active().unwrap().history.undo.len();
    answer_dialog(&mut app, open[0].id, &[("preserve", json!("fit"))], true);
    let refused = app.dialogs().unwrap().with(|h| matches!(h.held_state(open[0].id), Some(HeldOk::Refused(_))));
    assert!(refused, "OK is refused and the dialog stays open");
    assert_eq!(preserve_of(&mut app, second), json!("bounds"), "the selected image keeps its options");
    assert_eq!(app.session.active().unwrap().history.undo.len(), undo, "no undo step");
}

#[test]
fn placement_options_dialog_applies_to_the_ids_it_was_given() {
    use crate::tests::picks::{answer_dialog, open_dialogs};
    let dir = Folder::new("dialog-ids");
    let (mut app, first, second) = two_links(&dir);
    app.run("select.set", json!({"ids": [first]})).unwrap();
    app.run("ui.placementOptionsDialog", json!({"ids": [second]})).unwrap();
    let open = open_dialogs(&app);
    assert_eq!(open.len(), 1, "the dialog is open");
    answer_dialog(&mut app, open[0].id, &[("preserve", json!("fit"))], true);
    assert_eq!(preserve_of(&mut app, second), json!("fit"));
    assert_eq!(preserve_of(&mut app, first), json!("fill"), "the selected image keeps its options");
}

/// Placement Options opened on images whose options differ: OK sets only the fields picked in the dialog, and each
/// image keeps its own values for the others. Bounds, which has nothing to align or clip, keeps each image's alignment
/// and clip, and OK with nothing picked changes nothing.
#[test]
fn placement_options_dialog_keeps_the_options_that_differ() {
    use crate::tests::picks::{answer_dialog, open_dialogs};
    let dir = Folder::new("dialog-mixed");
    let (mut app, first, second) = two_links(&dir);
    app.run("links.placementOptions", json!({"ids": [first], "align": "topLeft"})).unwrap();
    app.run("links.placementOptions", json!({"ids": [second], "align": "bottomRight", "clip": true})).unwrap();
    let steps = |app: &VectorcraftApp| app.session.active().unwrap().history.undo.len();
    let undo = steps(&app);
    let answer = |app: &mut VectorcraftApp, fields: &[(&str, serde_json::Value)]| {
        app.run("ui.placementOptionsDialog", json!({"ids": [first, second]})).unwrap();
        let open = open_dialogs(app);
        assert_eq!(open.len(), 1, "the dialog is open");
        let journal = app.session.journal.len();
        answer_dialog(app, open[0].id, fields, true);
        assert!(open_dialogs(app).is_empty(), "OK closes the dialog");
        if fields.is_empty() {
            assert_eq!(app.session.journal.len(), journal, "no command runs, so none is recorded");
        }
        [first, second].map(|id| app.run("links.placementOptions", json!({"ids": [id]})).unwrap()["placement"].clone())
    };

    let own = [json!({"preserve": "fill", "align": "topLeft", "clip": false}), json!({"preserve": "bounds", "align": "bottomRight", "clip": true})];
    assert_eq!(answer(&mut app, &[]), own, "nothing was picked");
    assert_eq!(steps(&app), undo, "nothing to undo");

    let bounds = [json!({"preserve": "bounds", "align": "topLeft", "clip": false}), own[1].clone()];
    assert_eq!(answer(&mut app, &[("preserve", json!("bounds"))]), bounds, "Bounds keeps each alignment and clip");
    assert_eq!(steps(&app), undo + 1, "one undo step");

    app.run("edit.undo", json!({})).unwrap();
    let top = [json!({"preserve": "fill", "align": "top", "clip": false}), json!({"preserve": "bounds", "align": "top", "clip": true})];
    assert_eq!(answer(&mut app, &[("align", json!(1))]), top, "only the alignment was picked");

    app.run("ui.placementOptionsDialog", json!({"ids": [first, second]})).unwrap();
    let fields = json!([{"field": "preserve", "value": "bounds"}, {"field": "align", "value": 0}]);
    let r = crate::testing::control_reply(&mut app, "ui.dialog.set", json!({"fields": fields}));
    assert_eq!(r["ok"], false, "`align` takes no input with Bounds set in the same request: {r}");
}

/// An alignment and a clip picked before Bounds are not saved: the two fields take no input with it.
#[test]
fn placement_options_dialog_with_bounds_keeps_the_alignment_and_the_clip() {
    use crate::tests::picks::{answer_dialog, open_dialogs};
    let dir = Folder::new("dialog-bounds");
    let (mut app, first, _) = two_links(&dir);
    app.run("ui.placementOptionsDialog", json!({"ids": [first]})).unwrap();
    let open = open_dialogs(&app);
    answer_dialog(&mut app, open[0].id, &[("align", json!(0)), ("clip", json!(true)), ("preserve", json!("bounds"))], true);
    let placement = app.run("links.placementOptions", json!({"ids": [first]})).unwrap()["placement"].clone();
    assert_eq!(placement, json!({"preserve": "bounds", "align": "center", "clip": false}));
}

#[test]
fn properties_shows_the_selected_image_and_its_link_actions() {
    let dir = Folder::new("props");
    let (mut app, linked, _) = app(&dir);
    let text = painted_text(&mut app, super::properties::show);
    assert!(text.contains("Embedded Image") && text.contains("embedded.png") && text.contains("Unembed…"), "{text}");
    app.run("select.set", json!({"ids": [linked]})).unwrap();
    let text = painted_text(&mut app, super::properties::show);
    assert!(text.contains("Linked File") && text.contains("Edit Original") && text.contains("Embed"), "{text}");
}

/// The Properties panel and the Control bar, each drawn over `app` in a room wide enough for its
/// image controls (a narrow Control bar drops its lower ranks).
fn image_surfaces(app: impl Fn() -> VectorcraftApp) -> [(&'static str, Panel); 2] {
    let mut bar = Panel::new(app(), crate::chrome::control_bar);
    bar.room(vec2(2200.0, 200.0)).frame();
    [("Properties", Panel::new(app(), super::properties::show)), ("Control bar", bar)]
}

/// With several linked images selected, the Properties panel's Quick Actions and the Control bar
/// offer Embed, which embeds every one of them in one undo step.
#[test]
fn embed_takes_several_selected_linked_images() {
    let dir = Folder::new("embed-several");
    let placed = Cell::new(0);
    let app = || {
        let mut app = VectorcraftApp::new(Session::new(), Default::default());
        app.run("file.new", json!({"width": 400, "height": 300})).unwrap();
        for i in 0..2 {
            placed.set(placed.get() + 1);
            let path = dir.file(&format!("linked-{}.png", placed.get()), &png(30, 20));
            app.run("file.place", json!({"path": path, "at": [50 + 100 * i, 50]})).unwrap();
        }
        app.run("select.all", json!({})).unwrap();
        app
    };
    for (surface, mut h) in image_surfaces(app) {
        let ids = selected(&h.app());
        assert_eq!(ids.len(), 2, "{surface}");
        assert!(!h.shows("Unembed…"), "{surface}: no image is embedded");
        let undo = h.app().session.doc().unwrap().history.undo.len();
        h.click("Embed");
        let mut app = h.app();
        assert!(ids.iter().all(|id| is_embedded(&mut app, *id)), "{surface}: every selected image is embedded");
        assert_eq!(app.session.doc().unwrap().history.undo.len(), undo + 1, "{surface}: in one undo step");
        app.run("edit.undo", json!({})).unwrap();
        assert!(ids.iter().all(|id| !is_embedded(&mut app, *id)), "{surface}: one undo links them again");
    }
}

/// With a linked and an embedded image selected, both surfaces offer Embed for the linked one and
/// Unembed… for the embedded one.
#[test]
fn several_mixed_images_offer_embed_and_unembed() {
    let dir = Folder::new("mixed-several");
    let app = || {
        let (mut app, linked, embedded) = app(&dir);
        app.run("select.set", json!({"ids": [linked, embedded]})).unwrap();
        app
    };
    for (surface, h) in image_surfaces(app) {
        assert!(h.shows("Embed") && h.shows("Unembed…"), "{surface}");
    }
}

/// A new document with a one-page PDF file `flyer.pdf` (in `dir`) placed linked, and the placed
/// document's id.
fn placed_pdf(dir: &Folder) -> (VectorcraftApp, u64) {
    use vectorcraft_testkit::pdf::{PdfPage, pdf};
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.run("file.new", json!({"width": 400, "height": 300})).unwrap();
    let path = dir.file("flyer.pdf", &pdf(&[PdfPage::new(100.0, 50.0, "0 g 0 0 100 50 re f")], None));
    let id = app.run("file.place", json!({"path": path, "at": [50, 50], "link": true})).unwrap()["ids"][0].as_u64().unwrap();
    (app, id)
}

/// Whether object `id` is a placed document.
fn is_placed_document(app: &VectorcraftApp, id: u64) -> bool {
    let st = app.session.active().unwrap();
    matches!(st.doc.node(vectorcraft_doc::NodeId(id)).map(|n| &n.kind), Some(vectorcraft_doc::NodeKind::PlacedDocument(_)))
}

/// With one placed PDF page selected, both surfaces show its file name with Embed and Edit
/// Original; Embed turns it into editable art in one undo step, and the status names a linked
/// file and says how to edit the clip group it is in.
#[test]
fn a_placed_document_offers_embed_and_edit_original() {
    let dir = Folder::new("placed-document");
    let app = || {
        let (mut app, id) = placed_pdf(&dir);
        app.run("select.set", json!({"ids": [id]})).unwrap();
        app
    };
    for (surface, mut h) in image_surfaces(app) {
        let id = selected(&h.app())[0];
        assert!(is_placed_document(&h.app(), id), "{surface}: placed as a linked document");
        assert!(h.shows("flyer.pdf") && h.shows("Embed") && h.shows("Edit Original"), "{surface}");
        let undo = h.app().session.doc().unwrap().history.undo.len();
        h.click("Embed");
        let mut app = h.app();
        assert!(!is_placed_document(&app, id), "{surface}: the page is editable art");
        assert!(app.ui.status.starts_with("Embedded 1 linked file; placed art is in a clip group"), "{surface}: {}", app.ui.status);
        assert_eq!(app.session.doc().unwrap().history.undo.len(), undo + 1, "{surface}: in one undo step");
        app.run("edit.undo", json!({})).unwrap();
        assert!(is_placed_document(&app, id), "{surface}: one undo places it linked again");
    }
}

#[test]
fn placed_document_replace_is_available_only_with_desktop_paths() {
    let dir = Folder::new("placed-document-replace-capability");
    for browser in [false, true] {
        for (surface, mut h) in image_surfaces(|| {
            let (mut app, _) = placed_pdf(&dir);
            if browser {
                app.services.download = Some(Box::new(|_, _| Ok(())));
                crate::tests::picks::scripted_browser(&mut app);
            } else {
                crate::tests::picks::scripted(&mut app);
            }
            app
        }) {
            assert!(h.shows("Embed"), "{surface}: embedding remains available");
            if surface == "Control bar" {
                h.click("flyer.pdf");
            }
            assert_eq!(h.shows("Replace…"), !browser, "{surface}: browser={browser}");
        }
    }
}

#[test]
fn placed_document_page_details_use_the_current_language() {
    let german = crate::i18n::Lang::from_code("de").unwrap();
    let original = crate::i18n::current();
    crate::i18n::set_current(german);
    let (_, details) = crate::place::placed_summary(&json!({"fileName": "flyer.pdf", "format": "PDF", "page": 2}));
    crate::i18n::set_current(original);
    let page = crate::i18n::tr(german, "Page");
    assert_ne!(page, "Page");
    assert!(details.contains(page), "{details}");
}

/// With a placed document and a linked image selected, both surfaces offer Embed, which embeds
/// both.
#[test]
fn embed_takes_a_placed_document_with_a_linked_image() {
    let dir = Folder::new("placed-document-and-image");
    let ids = RefCell::new(vec![]);
    let app = || {
        let (mut app, document) = placed_pdf(&dir);
        let png = dir.file("linked.png", &png(30, 20));
        let image = app.run("file.place", json!({"path": png, "at": [250, 50]})).unwrap()["ids"][0].as_u64().unwrap();
        app.run("select.set", json!({"ids": [document, image]})).unwrap();
        ids.borrow_mut().push((document, image));
        app
    };
    for (n, (surface, mut h)) in image_surfaces(app).into_iter().enumerate() {
        let (document, image) = ids.borrow()[n];
        h.click("Embed");
        let mut app = h.app();
        assert!(!is_placed_document(&app, document), "{surface}: the placed document is embedded");
        assert!(is_embedded(&mut app, image), "{surface}: the linked image is embedded");
    }
}

/// Images placed from DCS files stay linked (`links.embed` refuses them): with one selected,
/// neither surface offers Embed; with a DCS image and a linked image selected, Embed embeds the
/// linked one and leaves the DCS image linked; with a DCS image and an embedded one, only
/// Unembed… is offered.
#[test]
fn several_images_leave_dcs_images_out_of_embed() {
    let dir = Folder::new("dcs-several");
    let placed = Cell::new(0);
    let setup = |with: &'static str| {
        let mut app = VectorcraftApp::new(Session::new(), Default::default());
        app.run("file.new", json!({"width": 400, "height": 300})).unwrap();
        placed.set(placed.get() + 1);
        let dcs = dir.file(&format!("plates-{}.eps", placed.get()), &dcs_file());
        let r = app.run("file.place", json!({"path": dcs, "at": [50, 50]})).unwrap();
        let dcs = r["ids"][0].as_u64().unwrap();
        let png = dir.file(&format!("other-{}.png", placed.get()), &png(30, 20));
        let other = match with {
            "linked" => Some(app.run("file.place", json!({"path": png, "at": [200, 50]})).unwrap()["ids"][0].as_u64().unwrap()),
            "embedded" => Some(app.run("file.place", json!({"path": png, "at": [200, 50], "link": false})).unwrap()["ids"][0].as_u64().unwrap()),
            _ => None,
        };
        let ids: Vec<u64> = [Some(dcs), other].into_iter().flatten().collect();
        app.run("select.set", json!({"ids": ids})).unwrap();
        (app, dcs, other)
    };
    let alone = || setup("alone").0;
    {
        let app = alone();
        let st = app.session.active().unwrap();
        let id = st.selection.objects[0];
        assert!(matches!(st.doc.node(id).unwrap().kind, vectorcraft_doc::NodeKind::Image(_)), "placed as one image");
    }
    for (surface, h) in image_surfaces(alone) {
        assert!(h.shows("Edit Original") && !h.shows("Embed"), "{surface}: one DCS image");
    }
    let ids = RefCell::new(vec![]);
    let with_linked = || {
        let (app, dcs, other) = setup("linked");
        ids.borrow_mut().push((dcs, other.unwrap()));
        app
    };
    // Each surface draws its own app, made in this order.
    for (n, (surface, mut h)) in image_surfaces(with_linked).into_iter().enumerate() {
        let (dcs, linked) = ids.borrow()[n];
        assert_eq!(selected(&h.app()).len(), 2, "{surface}");
        h.click("Embed");
        let mut app = h.app();
        assert!(is_embedded(&mut app, linked), "{surface}: the linked image is embedded");
        assert!(!is_embedded(&mut app, dcs), "{surface}: the DCS image stays linked");
    }
    for (surface, h) in image_surfaces(|| setup("embedded").0) {
        assert!(h.shows("Unembed…") && !h.shows("Embed"), "{surface}: a DCS image and an embedded one");
    }
}

/// An Unembed shortcut asks for a file or folder with the Links panel closed.
#[test]
fn a_key_on_unembed_asks_for_the_file_with_the_panel_closed() {
    use crate::tests::picks::{poll, scripted};
    use craft::host::PickKind;
    use craft::ui::runtime::commands::{FirePhase, FireSource, Fired};
    let dir = Folder::new("unembed-key");
    let (mut app, linked, embedded) = app(&dir);
    let picker = scripted(&mut app);
    let ctx = crate::testing::ui_context();
    let fired = Fired::new(craft::keymap::CommandRef::new("links.unembed"), FireSource::Key, FirePhase::Press, 0.0);
    app.run("select.set", json!({"ids": [linked]})).unwrap();
    crate::shortcuts::run_fired(&mut app, &ctx, &fired);
    assert_eq!((picker.requests().len(), app.ui.status.as_str()), (0, "select an embedded image to unembed"));
    app.run("select.set", json!({"ids": [embedded]})).unwrap();
    crate::shortcuts::run_fired(&mut app, &ctx, &fired);
    assert_eq!(picker.requests().len(), 1, "{}", app.ui.status);
    assert_eq!(picker.requests()[0].file_name.as_deref(), Some("embedded.png"));
    picker.cancel();
    poll(&mut app, &ctx);

    let path = dir.file("other.png", &png(30, 10));
    let other = app.run("file.place", json!({"path": path, "at": [50, 50], "link": false})).unwrap()["ids"][0].as_u64().unwrap();
    app.run("select.set", json!({"ids": [embedded, other]})).unwrap();
    crate::shortcuts::run_fired(&mut app, &ctx, &fired);
    assert_eq!(picker.requests().iter().map(|r| r.kind).collect::<Vec<_>>(), [PickKind::Save, PickKind::Folder]);
}

#[test]
fn unembed_rejects_a_path_after_undo() {
    use crate::tests::picks::{poll, scripted};
    let dir = Folder::new("unembed-after-undo");
    let (mut app, _, embedded) = app(&dir);
    let picker = scripted(&mut app);
    app.run("ui.links.unembed", json!({"ids": [embedded]})).unwrap();
    app.run("edit.undo", json!({})).unwrap();
    let path = dir.file("replacement.png", &png(30, 10));
    let replacement = app.run("file.place", json!({"path": path, "at": [300, 200], "link": false})).unwrap();
    assert_eq!(replacement["ids"][0], embedded);

    let output = dir.0.join("unembedded.png");
    picker.answer_saved(output.to_str().unwrap(), None);
    poll(&mut app, &crate::testing::ui_context());

    assert!(!output.exists());
    assert!(is_embedded(&mut app, embedded));
    assert_eq!(app.ui.status, "Choose the command again after Undo, Redo or a canceled edit.");
}

/// With nothing selected, Relink to Folder… finds every missing file in the picked folder.
#[test]
fn relink_to_folder_without_a_selection_finds_the_missing_files() {
    use crate::tests::picks::{poll, scripted};
    let dir = Folder::new("relink-folder-unselected");
    let (mut app, linked, _) = app(&dir);
    let other = app.run("file.place", json!({"path": dir.file("other.png", &png(30, 20)), "at": [50, 50]})).unwrap()["ids"][0].as_u64().unwrap();
    let picker = scripted(&mut app);
    let moved = dir.0.join("moved");
    std::fs::create_dir(&moved).unwrap();
    let files = [(linked, "linked.png"), (other, "other.png")];
    for (id, name) in files {
        std::fs::rename(dir.0.join(name), moved.join(name)).unwrap();
        assert_eq!(app.run("links.info", json!({"id": id})).unwrap()["status"], "missing");
    }
    app.run("select.none", json!({})).unwrap();
    app.run("ui.links.relinkToFolder", json!({})).unwrap();

    picker.answer(&[&moved.to_string_lossy()]);
    poll(&mut app, &crate::testing::ui_context());

    for (id, name) in files {
        let info = app.run("links.info", json!({"id": id})).unwrap();
        assert_ne!(info["status"], "missing", "{}: {info}", app.ui.status);
        let path = std::path::Path::new(info["path"].as_str().unwrap());
        assert!(path.ends_with(std::path::Path::new("moved").join(name)), "{info}");
    }
}

/// With Show Missing on, a selected image whose file is there has no row: Relink to Folder… looks for the
/// missing file, and the selected image keeps its own though the folder has a file of that name.
#[test]
fn relink_to_folder_leaves_a_selected_image_that_the_panel_hides() {
    use crate::tests::picks::{poll, scripted};
    let dir = Folder::new("relink-folder-hidden");
    let (mut app, linked, _) = app(&dir);
    let other = app.run("file.place", json!({"path": dir.file("other.png", &png(30, 20)), "at": [50, 50]})).unwrap()["ids"][0].as_u64().unwrap();
    let picker = scripted(&mut app);
    let moved = dir.0.join("moved");
    std::fs::create_dir(&moved).unwrap();
    std::fs::rename(dir.0.join("other.png"), moved.join("other.png")).unwrap();
    std::fs::copy(dir.0.join("linked.png"), moved.join("linked.png")).unwrap();
    app.run("ui.links.show", json!({"show": "missing"})).unwrap();
    // Link Info names the selected image, whether or not it has a row.
    app.run("ui.links.linkInfo", json!({})).unwrap();
    app.run("select.set", json!({"ids": [linked]})).unwrap();
    let kept = app.run("links.info", json!({"id": linked})).unwrap()["path"].clone();
    let mut h = rig(app);
    assert!(shown(&h, "other.png") && !shown(&h, "linked.png"));
    let app = h.state_mut();
    app.run("ui.links.relinkToFolder", json!({})).unwrap();

    picker.answer(&[&moved.to_string_lossy()]);
    poll(app, &crate::testing::ui_context());

    let found = app.run("links.info", json!({"id": other})).unwrap();
    assert!(std::path::Path::new(found["path"].as_str().unwrap()).ends_with("moved/other.png"), "{}: {found}", app.ui.status);
    assert_eq!(app.run("links.info", json!({"id": linked})).unwrap()["path"], kept);

    // Nothing is missing now, so no folder is asked for, with that image still selected.
    assert_eq!(app.run("ui.links.relinkToFolder", json!({})).unwrap_err(), "No linked file is missing");
    assert_eq!(picker.requests().len(), 1);
}

/// Relink to Folder… takes the selected one of two missing links, also before the panel has drawn.
#[test]
fn relink_to_folder_takes_the_selected_link_before_the_panel_draws() {
    use crate::tests::picks::{poll, scripted};
    let dir = Folder::new("relink-folder-undrawn");
    let (mut app, linked, _) = app(&dir);
    let other = app.run("file.place", json!({"path": dir.file("other.png", &png(30, 20)), "at": [50, 50]})).unwrap()["ids"][0].as_u64().unwrap();
    let picker = scripted(&mut app);
    let moved = dir.0.join("moved");
    std::fs::create_dir(&moved).unwrap();
    for name in ["linked.png", "other.png"] {
        std::fs::rename(dir.0.join(name), moved.join(name)).unwrap();
    }
    app.run("select.set", json!({"ids": [other]})).unwrap();
    assert_eq!(app.run("ui.links.relinkToFolder", json!({})), Ok(json!({"pending": "fileDialog"})));

    picker.answer(&[&moved.to_string_lossy()]);
    poll(&mut app, &crate::testing::ui_context());

    assert_ne!(app.run("links.info", json!({"id": other})).unwrap()["status"], "missing", "{}", app.ui.status);
    assert_eq!(app.run("links.info", json!({"id": linked})).unwrap()["status"], "missing", "{}", app.ui.status);
}

/// A missing file that comes back while the folder is picked keeps its link.
#[test]
fn relink_to_folder_leaves_a_file_that_comes_back_during_the_pick() {
    use crate::tests::picks::{poll, scripted};
    let dir = Folder::new("relink-folder-back");
    let (mut app, linked, _) = app(&dir);
    let picker = scripted(&mut app);
    let moved = dir.0.join("moved");
    std::fs::create_dir(&moved).unwrap();
    std::fs::rename(dir.0.join("linked.png"), moved.join("linked.png")).unwrap();
    let path = app.run("links.info", json!({"id": linked})).unwrap()["path"].clone();
    app.run("select.none", json!({})).unwrap();
    app.run("ui.links.relinkToFolder", json!({})).unwrap();

    std::fs::copy(moved.join("linked.png"), dir.0.join("linked.png")).unwrap();
    picker.answer(&[&moved.to_string_lossy()]);
    poll(&mut app, &crate::testing::ui_context());

    assert_eq!(app.ui.status, "No linked file is missing");
    assert_eq!(app.run("links.info", json!({"id": linked})).unwrap()["path"], path);
}

/// The picked folder can contain both files, but only the one still missing is relinked.
#[test]
fn relink_to_folder_relinks_only_the_file_still_missing_after_the_pick() {
    use crate::tests::picks::{poll, scripted};
    let dir = Folder::new("relink-folder-one-back");
    let (mut app, linked, _) = app(&dir);
    let other = app.run("file.place", json!({"path": dir.file("other.png", &png(30, 20)), "at": [50, 50]})).unwrap()["ids"][0].as_u64().unwrap();
    let picker = scripted(&mut app);
    let moved = dir.0.join("moved");
    std::fs::create_dir(&moved).unwrap();
    for (id, name) in [(linked, "linked.png"), (other, "other.png")] {
        std::fs::rename(dir.0.join(name), moved.join(name)).unwrap();
        assert_eq!(app.run("links.info", json!({"id": id})).unwrap()["status"], "missing");
    }
    let original = app.run("links.info", json!({"id": linked})).unwrap()["path"].clone();
    app.run("select.none", json!({})).unwrap();
    app.run("ui.links.relinkToFolder", json!({})).unwrap();
    assert_eq!(picker.requests().len(), 1);

    std::fs::copy(moved.join("linked.png"), dir.0.join("linked.png")).unwrap();
    picker.answer(&[&moved.to_string_lossy()]);
    poll(&mut app, &crate::testing::ui_context());

    assert_eq!(app.run("links.info", json!({"id": linked})).unwrap()["path"], original);
    let info = app.run("links.info", json!({"id": other})).unwrap();
    assert!(std::path::Path::new(info["path"].as_str().unwrap()).ends_with("moved/other.png"), "{}: {info}", app.ui.status);
}

/// With nothing selected and no file missing, Relink to Folder… is refused and asks for no folder. Chosen in the panel's
/// menu, it says so in the status bar.
#[test]
fn relink_to_folder_asks_for_no_folder_when_nothing_is_missing() {
    let dir = Folder::new("relink-folder-none-missing");
    let (mut app, linked, _) = app(&dir);
    let picker = crate::tests::picks::scripted(&mut app);
    let original = app.run("links.info", json!({"id": linked})).unwrap();
    assert_eq!(original["status"], "ok");
    app.run("select.none", json!({})).unwrap();

    assert_eq!(app.run("ui.links.relinkToFolder", json!({})).unwrap_err(), "No linked file is missing");
    crate::menus::invoke(&mut app, "ui.links.relinkToFolder", json!({}));

    assert_eq!((picker.requests().len(), app.ui.status.as_str()), (0, "No linked file is missing"));
    assert_eq!(app.run("links.info", json!({"id": linked})).unwrap(), original);
}

/// The selected row that Show Missing still draws stays the one to relink when its file comes back.
#[test]
fn relink_to_folder_keeps_to_the_selected_row_that_the_panel_shows() {
    use crate::tests::picks::{poll, scripted};
    let dir = Folder::new("relink-folder-drawn");
    let (mut app, linked, _) = app(&dir);
    let other = app.run("file.place", json!({"path": dir.file("other.png", &png(30, 20)), "at": [50, 50]})).unwrap()["ids"][0].as_u64().unwrap();
    let picker = scripted(&mut app);
    let moved = dir.0.join("moved");
    std::fs::create_dir(&moved).unwrap();
    for name in ["linked.png", "other.png"] {
        std::fs::rename(dir.0.join(name), moved.join(name)).unwrap();
    }
    app.run("ui.links.show", json!({"show": "missing"})).unwrap();
    app.run("select.set", json!({"ids": [linked]})).unwrap();
    let mut h = rig(app);
    assert!(shown(&h, "linked.png") && shown(&h, "other.png"));
    std::fs::copy(moved.join("linked.png"), dir.0.join("linked.png")).unwrap();
    let app = h.state_mut();
    app.run("ui.links.relinkToFolder", json!({})).unwrap();

    picker.answer(&[&moved.to_string_lossy()]);
    poll(app, &crate::testing::ui_context());

    assert_eq!(app.run("links.info", json!({"id": other})).unwrap()["status"], "missing", "{}", app.ui.status);
    let info = app.run("links.info", json!({"id": linked})).unwrap();
    assert!(std::path::Path::new(info["path"].as_str().unwrap()).ends_with("moved/linked.png"), "{}: {info}", app.ui.status);
}

#[test]
fn commands_for_links_need_a_document() {
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    let expected = vectorcraft_engine::EngineError::NoDocument.to_string();
    for command in ["ui.links.goTo", "ui.links.update", "ui.links.embed", "ui.links.relinkToFolder", "links.editOriginal", "links.reveal"] {
        assert_eq!(app.run(command, json!({})).unwrap_err(), expected, "{command}");
    }
}

#[test]
fn relink_to_folder_reports_a_picker_failure() {
    use crate::tests::picks::{poll, scripted};
    let dir = Folder::new("relink-folder-picker-failure");
    let (mut app, linked, _) = app(&dir);
    let picker = scripted(&mut app);
    app.run("select.set", json!({"ids": [linked]})).unwrap();
    let original = app.run("links.info", json!({"id": linked})).unwrap();
    app.run("ui.links.relinkToFolder", json!({})).unwrap();

    picker.fail("The folder dialog could not open.");
    poll(&mut app, &crate::testing::ui_context());

    assert_eq!(app.ui.status, "The folder dialog could not open.");
    assert_eq!(app.run("links.info", json!({"id": linked})).unwrap(), original);
}

/// Unembed reports a failed save picker and leaves the image embedded.
#[test]
fn unembed_reports_a_picker_failure() {
    use crate::tests::picks::{poll, scripted};
    let dir = Folder::new("unembed-picker-failure");
    let (mut app, _, embedded) = app(&dir);
    let picker = scripted(&mut app);
    app.run("select.set", json!({"ids": [embedded]})).unwrap();
    app.run("ui.links.unembed", json!({})).unwrap();

    picker.fail("The save dialog could not open.");
    poll(&mut app, &crate::testing::ui_context());

    assert_eq!(app.ui.status, "The save dialog could not open.");
    assert!(is_embedded(&mut app, embedded));
}

#[test]
fn switching_documents_dismisses_a_links_row_menu() {
    let dir = Folder::new("context-switched-document");
    let (mut app, first, _) = app(&dir);
    let source = app.session.active().unwrap().uid;
    app.run("file.new", json!({"width": 400, "height": 300})).unwrap();
    let path = dir.file("other.png", &png(40, 20));
    let second = app.run("file.place", json!({"path": path, "at": [100, 100]})).unwrap()["ids"][0].as_u64().unwrap();
    let destination = app.session.active().unwrap().uid;
    assert_eq!(first, second, "the two documents have different images at the same local ID");
    app.run("window.previousDocument", json!({})).unwrap();

    let mut panel = Panel::new(app, super::links::show);
    let activate = |panel: &mut Panel, index, document| {
        panel.app().session.execute("document.activate", &json!({"index": index})).unwrap();
        panel.frame();
        panel.frame();
        assert_eq!(panel.app().session.active().unwrap().uid, document);
    };
    panel.secondary_click("linked.png");
    assert!(panel.menu_item_enabled("Embed Image"));
    activate(&mut panel, 1, destination);
    assert!(!panel.shows("Embed Image"), "the other document must not inherit the row menu");
    assert_eq!(panel.app().run("links.info", json!({"id": second})).unwrap()["linked"], true);

    activate(&mut panel, 0, source);
    assert!(!panel.shows("Embed Image"), "switching back must not revive the menu");
    assert_eq!(panel.app().run("links.info", json!({"id": first})).unwrap()["linked"], true);

    activate(&mut panel, 1, destination);
    panel.secondary_click("other.png");
    panel.click_menu_item("Embed Image");
    assert_eq!(panel.app().run("links.info", json!({"id": second})).unwrap()["status"], "embedded");
}

#[test]
fn right_click_context_menu_in_links_panel() {
    let dir = Folder::new("context-menu");
    let (mut app, linked, embedded) = app(&dir);
    crate::tests::picks::install_files(&mut app, std::sync::Arc::new(craft::host::ScriptedFiles::held()));

    let revealed: Rc<RefCell<Vec<String>>> = Rc::default();
    let rev = revealed.clone();
    app.services.reveal = Some(Box::new(move |p: &str| {
        rev.borrow_mut().push(p.to_string());
        Ok(())
    }));

    // Initially embedded is selected, linked is unselected
    assert_eq!(selected(&app), vec![embedded]);

    let mut h = Panel::new(app, super::links::show);

    // 1. Right-click unselected "linked.png": selects it and opens context menu
    h.secondary_click("linked.png");
    assert_eq!(selected(&h.app()), vec![linked], "right-clicking unselected row selects that row first");

    // "Relink…" is enabled because the desktop can ask for a file
    assert!(h.menu_item_enabled("Relink…"));
    // "Go To Link" is enabled because linked node is in canvas document
    assert!(h.menu_item_enabled("Go To Link"));
    // "Update Link" is disabled because linked file is not modified
    assert!(!h.menu_item_enabled("Update Link"));
    // "Edit Original" and "Show in Folder" are enabled because linked file exists
    assert!(h.menu_item_enabled("Edit Original"));
    assert!(h.menu_item_enabled("Show in Folder"));
    // "Embed Image" is enabled because it is a linked image
    assert!(h.menu_item_enabled("Embed Image"));

    // 2. Click "Show in Folder" dispatches links.reveal
    h.click_menu_item("Show in Folder");
    assert_eq!(revealed.borrow().len(), 1);
    assert!(revealed.borrow()[0].ends_with("linked.png"));

    // 3. Multi-selection: select both linked and embedded
    h.app().run("select.set", json!({"ids": [linked, embedded]})).unwrap();
    assert_eq!(selected(&h.app()), vec![linked, embedded]);

    // Right-click "linked.png" while already selected in multi-selection: preserves selection
    h.secondary_click("linked.png");
    assert_eq!(selected(&h.app()), vec![linked, embedded], "right-clicking selected row preserves multi-selection");

    // 4. Click "Go To Link" focuses the art on canvas via go_to
    assert!(h.menu_item_enabled("Go To Link"));
    h.click_menu_item("Go To Link");
    assert_eq!(selected(&h.app()), vec![linked]);
    assert!(h.app().view().unwrap().fitted);

    // 5. Right-click embedded image: displays "Unembed…" while "Edit Original" and "Show in Folder" are disabled
    h.secondary_click("embedded.png");
    assert_eq!(selected(&h.app()), vec![embedded]);
    assert!(h.menu_item_enabled("Unembed…"));
    assert!(!h.menu_item_enabled("Edit Original"));
    assert!(!h.menu_item_enabled("Show in Folder"));
}

/// In the web build a pick gives no path to relink to, so the row menu's Relink… is dimmed for a linked or an embedded
/// image, while the desktop with the same file service enables it.
#[test]
fn relink_is_dimmed_in_the_web_build() {
    let dir = Folder::new("web-relink");
    let (mut app, _, _) = app(&dir);
    crate::tests::picks::install_files(&mut app, std::sync::Arc::new(craft::host::ScriptedFiles::held()));
    let mut h = Panel::new(app, super::links::show);
    let rows = [("linked.png", "Embed Image"), ("embedded.png", "Unembed…")];
    for (row, own) in rows {
        h.secondary_click(row);
        assert!(h.menu_item_enabled(own), "{row}: its own menu is open");
        assert!(h.menu_item_enabled("Relink…"), "{row}: the desktop offers Relink…");
        h.key(egui::Key::Escape, egui::Modifiers::NONE);
        assert!(!h.shows(own), "{row}: Escape closes its menu");
    }
    h.app().services.download = Some(Box::new(|_, _| Ok(())));
    for (row, own) in rows {
        h.secondary_click(row);
        assert!(h.menu_item_enabled(own), "{row}: its own menu is open");
        assert!(!h.menu_item_enabled("Relink…"), "{row}: Relink… is dimmed in the web build");
        h.key(egui::Key::Escape, egui::Modifiers::NONE);
        assert!(!h.shows(own), "{row}: Escape closes its menu");
    }
}
