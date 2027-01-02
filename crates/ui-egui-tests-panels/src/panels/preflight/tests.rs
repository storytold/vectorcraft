use super::*;
// PLAN: assumed `crate::tests::panel_harness::Panel` (object-panels-w8, op.A15)
use crate::tests::panel_harness::Panel;
use vectorcraft_engine::Session;

include!("../../../../ui-egui/src/tests/support/panels/preflight/tests.rs");

#[test]
fn preflight_panel_rechecks_edits_undo_and_document_switches() {
    let (mut app, id) = app();
    let (font, overflow) = (row(&mut app, "missingFont"), row(&mut app, "overflow"));
    let mut panel = Panel::new(app, show);
    panel.frame();
    assert!(panel.shows(&font) && panel.shows(&overflow));
    panel.app().run("text.areaOptions", json!({ "ids": [id], "height": 150 })).unwrap();
    panel.frame();
    assert!(!panel.shows(&overflow), "revision rechecks before the timer");
    panel.app().run("edit.undo", json!({})).unwrap();
    panel.frame();
    assert!(panel.shows(&overflow));
    panel.app().run("file.new", json!({ "width": 500, "height": 400 })).unwrap();
    panel.frame();
    assert!(!panel.shows(&font));
}

#[test]
fn clicking_a_preflight_finding_selects_and_zooms_to_its_artwork() {
    let (mut app, id) = app();
    app.run("select.set", json!({ "ids": [] })).unwrap();
    big_canvas(&mut app);
    let overflow = row(&mut app, "overflow");
    let mut panel = Panel::new(app, show);
    panel.frame();
    panel.click(&overflow);
    app_frame(&mut panel.app());
    let app = panel.app();
    assert_eq!(app.session.active().unwrap().selection.objects, vec![vectorcraft_doc::NodeId(id.as_u64().unwrap())]);
    assert!(app.view().unwrap().fitted);
    assert!(app.view().unwrap().zoom > 1.0);
}

#[test]
fn a_finding_menu_can_be_opened_dismissed_and_run_from_the_keyboard() {
    use egui::{Key, Modifiers};

    let (mut app, id) = app();
    app.run("select.set", json!({ "ids": [] })).unwrap();
    big_canvas(&mut app);
    let overflow = row(&mut app, "overflow");
    let mut panel = Panel::new(app, show);
    panel.focus(&overflow);
    assert!(panel.focused(&overflow));

    panel.key(Key::F10, Modifiers::SHIFT);
    panel.frame();
    panel.frame();
    assert!(panel.focused("Select and Zoom"));
    assert!(panel.app().session.active().unwrap().selection.objects.is_empty());

    panel.key(Key::Escape, Modifiers::NONE);
    panel.frame();
    panel.frame();
    assert!(!panel.shows("Select and Zoom"));
    assert!(panel.focused(&overflow));

    panel.key(Key::F10, Modifiers::SHIFT);
    panel.frame();
    panel.frame();
    panel.key(Key::Enter, Modifiers::NONE);
    app_frame(&mut panel.app());
    let app = panel.app();
    assert_eq!(app.session.active().unwrap().selection.objects, vec![vectorcraft_doc::NodeId(id.as_u64().unwrap())]);
    assert!(app.view().unwrap().fitted);
}

#[test]
fn a_finding_menu_stays_on_its_original_finding_after_recheck() {
    let (mut app, first) = app();
    let second = app.run("text.create", json!({ "x": 120, "y": 10, "text": "Ab\nCd\nEf\nGh", "font": "Preflight UI Missing 917", "size": 12, "area": { "width": 100, "height": 20 } })).unwrap()["id"].clone();
    app.run("object.setProps", json!({ "ids": [second], "name": "Back page" })).unwrap();
    app.run("select.set", json!({ "ids": [] })).unwrap();
    let overflow = |name: &str| format!("{name}, {}, Warning", reason("overflow"));
    let mut panel = Panel::new(app, show);
    panel.secondary_click(&overflow("Back page"));
    panel.frame();
    assert!(panel.shows("Select and Zoom"));

    panel.app().run("text.areaOptions", json!({ "ids": [first], "height": 150 })).unwrap();
    panel.frame();
    assert!(!panel.shows(&overflow("Delivery headline")));
    panel.click_menu_item("Select and Zoom");
    assert_eq!(panel.app().session.active().unwrap().selection.objects, vec![vectorcraft_doc::NodeId(second.as_u64().unwrap())]);
}

#[test]
fn switching_documents_dismisses_the_finding_menu() {
    let (mut app, _) = app();
    let font = row(&mut app, "missingFont");
    let mut panel = Panel::new(app, show);
    panel.secondary_click(&font);
    panel.frame();
    assert!(panel.shows_role("Find Font…", craft::ui::contract::Role::MENU_ITEM));

    panel.app().run("file.new", json!({ "width": 500, "height": 400 })).unwrap();
    panel.frame();
    assert!(!panel.shows("Select and Zoom"));
    panel.app().run("document.activate", json!({ "index": 0 })).unwrap();
    panel.frame();
    assert!(panel.shows(&font));
    assert!(!panel.shows("Select and Zoom"));
}

#[test]
fn preflight_panel_does_not_present_stale_results_during_a_drag() {
    let (mut app, _) = app();
    let overflow = row(&mut app, "overflow");
    let mut panel = Panel::new(app, show);
    panel.frame();
    assert!(panel.shows(&overflow));
    panel.app().session.begin_interaction("Preflight test").unwrap();
    panel.frame();
    assert!(panel.shows("Preflight updates when the edit finishes."));
    assert!(!panel.shows(&overflow));
    panel.app().session.cancel_interaction().unwrap();
    panel.frame();
    assert!(panel.shows(&overflow));
}

/// A linked file whose content the background look has not read yet is named as such, not as artwork whose
/// resolution is not checked.
#[test]
fn preflight_panel_notes_linked_files_that_are_not_compared_yet() {
    let dir = vectorcraft_testkit::TempDir::new("ui-preflight-not-compared");
    let path = dir.join("picture.png");
    let image = craft_image_codecs::Image::from_raw(2, 2, craft_image_codecs::ChannelLayout::Rgba, craft_image_codecs::SampleType::U8, vec![255; 16])
        .unwrap();
    let mut bytes = craft_image_codecs::encode(&image, craft_image_codecs::Format::Png, &Default::default()).unwrap();
    std::fs::write(&path, &bytes).unwrap();
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.run("file.new", json!({ "width": 500, "height": 400 })).unwrap();
    app.run("file.place", json!({ "path": path.to_string_lossy(), "at": [100, 100] })).unwrap();
    // Another content of the same size, dated later.
    let time = std::fs::metadata(&path).unwrap().modified().unwrap() + std::time::Duration::from_secs(2);
    *bytes.last_mut().unwrap() ^= 1;
    std::fs::write(&path, &bytes).unwrap();
    std::fs::File::options().write(true).open(&path).unwrap().set_modified(time).unwrap();

    let mut panel = Panel::new(app, show);
    panel.frame();
    let note = "Some linked files have not been compared with the document yet.";
    assert!(panel.shows(note));
    assert!(!panel.shows("Resolution inside resource art or placed documents is not checked."));
    {
        let session = &mut panel.app().session;
        session.start_link_scan();
        session.wait_link_scan();
        session.poll_link_scan().unwrap().unwrap();
    }
    panel.advance(2.0);
    panel.frame();
    assert!(!panel.shows(note));
}

#[test]
fn preflight_panel_rechecks_missing_files_on_its_timer_and_on_request() {
    let dir = vectorcraft_testkit::temp_dir("ui-preflight-timer");
    let path = dir.join("picture.png");
    let image = craft_image_codecs::Image::from_raw(2, 2, craft_image_codecs::ChannelLayout::Rgba, craft_image_codecs::SampleType::U8, vec![255; 16])
        .unwrap();
    let bytes = craft_image_codecs::encode(&image, craft_image_codecs::Format::Png, &Default::default()).unwrap();
    std::fs::write(&path, &bytes).unwrap();
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.run("file.new", json!({ "width": 500, "height": 400 })).unwrap();
    app.run("file.place", json!({ "path": path.to_string_lossy(), "at": [100, 100] })).unwrap();
    crate::tests::picks::install_files(&mut app, std::sync::Arc::new(craft::host::ScriptedFiles::held()));
    let mut panel = Panel::new(app, show);
    panel.frame();
    let rev = panel.app().session.active().unwrap().revision;
    std::fs::remove_file(&path).unwrap();
    let missing = row(&mut panel.app(), "missingLink");
    panel.advance(0.1);
    panel.frame();
    assert!(!panel.shows(&missing));
    // PLAN: assumed Panel::advance(&mut self, seconds: f64)
    panel.advance(2.0);
    panel.frame();
    assert!(panel.shows(&missing));
    assert_eq!(rev, panel.app().session.active().unwrap().revision);
    panel.secondary_click(&missing);
    panel.frame();
    assert!(panel.shows_role("Relink…", craft::ui::contract::Role::MENU_ITEM));
    std::fs::write(&path, &bytes).unwrap();
    panel.advance(2.0);
    panel.frame();
    assert!(!panel.shows("Select and Zoom"), "the timer dismissed the menu for a resolved finding");
    assert!(!panel.shows(&missing));
    std::fs::remove_file(&path).unwrap();
    panel.click("Recheck");
    assert!(panel.shows(&missing), "Recheck notices a newly missing file before the timer");
}

/// A missing file's finding offers Relink… under its row and in its menu where a file can be picked, and neither in
/// the web build, whose picks give no path to relink to.
#[test]
fn missing_link_offers_relink_only_outside_the_web_build() {
    let dir = vectorcraft_testkit::temp_dir("ui-preflight-web-relink");
    let path = dir.join("picture.png");
    let image = craft_image_codecs::Image::from_raw(2, 2, craft_image_codecs::ChannelLayout::Rgba, craft_image_codecs::SampleType::U8, vec![255; 16])
        .unwrap();
    std::fs::write(&path, craft_image_codecs::encode(&image, craft_image_codecs::Format::Png, &Default::default()).unwrap()).unwrap();
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.run("file.new", json!({ "width": 500, "height": 400 })).unwrap();
    app.run("file.place", json!({ "path": path.to_string_lossy(), "at": [100, 100] })).unwrap();
    std::fs::remove_file(&path).unwrap();
    crate::tests::picks::install_files(&mut app, std::sync::Arc::new(craft::host::ScriptedFiles::held()));
    let mut panel = Panel::new(app, show);
    panel.frame();
    let missing = row(&mut panel.app(), "missingLink");
    assert!(panel.shows(&missing));
    assert!(panel.shows_role("Relink…", craft::ui::contract::Role::BUTTON), "the desktop offers Relink…");
    panel.app().services.download = Some(Box::new(|_, _| Ok(())));
    panel.frame();
    assert!(panel.shows(&missing));
    assert!(!panel.shows("Relink…"), "no Relink… button in the web build");
    panel.secondary_click(&missing);
    panel.frame();
    assert!(panel.shows("Select and Zoom"));
    assert!(!panel.shows("Relink…"), "no Relink… menu item in the web build");
}
