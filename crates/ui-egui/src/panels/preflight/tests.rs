use super::*;
// PLAN: assumed `crate::tests::panel_harness::Panel` (object-panels-w8, op.A15)
use crate::tests::panel_harness::Panel;
use vectorcraft_engine::Session;

include!("../../tests/support/panels/preflight/tests.rs");

/// Cancelling a highlighted output must keep the custom threshold and the report made for it.
/// A deliberate choice still takes that output's default threshold.
#[test]
fn cancelling_output_choices_preserves_custom_ppi_and_the_diagnostic_report() {
    use craft::ui::contract::Role;
    use egui::{Key, Modifiers};

    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.run("file.new", json!({"width": 200, "height": 200})).unwrap();
    app.run("shape.rectangle", json!({"x": 10, "y": 10, "width": 40, "height": 40})).unwrap();
    let mut panel = Panel::new(app, show);
    panel.type_into("Minimum PPI:", "240");
    let (doc, undo, key, report) = {
        let app = panel.app();
        let st = app.session.active().unwrap();
        assert_eq!((app.ui.preflight_panel.options.output, app.ui.preflight_panel.options.min_ppi), (0, 240.0));
        assert_eq!(app.ui.preflight_panel.cache.report["minPpi"], 240.0);
        (st.doc.clone(), st.history.undo.len(), app.ui.preflight_panel.cache.key, app.ui.preflight_panel.cache.report.clone())
    };
    let output_name = if panel.shows("Output") { "Output" } else { "Output:" };
    panel.click_role(output_name, Role::COMBO_BOX);
    panel.key(Key::ArrowDown, Modifiers::NONE);
    panel.key(Key::ArrowDown, Modifiers::NONE);
    panel.key(Key::Escape, Modifiers::NONE);
    panel.frame();
    {
        let app = panel.app();
        assert_eq!((app.ui.preflight_panel.options.output, app.ui.preflight_panel.options.min_ppi), (0, 240.0));
        assert_eq!(app.ui.preflight_panel.cache.key, key);
        assert_eq!(app.ui.preflight_panel.cache.report, report);
        assert_eq!(*app.session.active().unwrap().doc, *doc);
        assert_eq!(app.session.active().unwrap().history.undo.len(), undo);
    }
    panel.click_role(output_name, Role::COMBO_BOX);
    panel.key(Key::ArrowDown, Modifiers::NONE);
    panel.key(Key::ArrowDown, Modifiers::NONE);
    panel.key(Key::Enter, Modifiers::NONE);
    panel.frame();
    {
        let app = panel.app();
        assert_eq!((app.ui.preflight_panel.options.output, app.ui.preflight_panel.options.min_ppi), (2, 96.0));
        assert_eq!(app.ui.preflight_panel.cache.report["output"], "screen");
        assert_eq!(app.ui.preflight_panel.cache.report["minPpi"], 96.0);
    }
    panel.type_into("Minimum PPI:", "120");
    panel.click_role(output_name, Role::COMBO_BOX);
    panel.key(Key::ArrowUp, Modifiers::NONE);
    panel.key(Key::Escape, Modifiers::NONE);
    panel.frame();
    {
        let app = panel.app();
        assert_eq!((app.ui.preflight_panel.options.output, app.ui.preflight_panel.options.min_ppi), (2, 120.0));
    }
    panel.click_role(output_name, Role::COMBO_BOX);
    panel.key(Key::ArrowUp, Modifiers::NONE);
    panel.key(Key::Enter, Modifiers::NONE);
    panel.frame();
    {
        let app = panel.app();
        assert_eq!((app.ui.preflight_panel.options.output, app.ui.preflight_panel.options.min_ppi), (1, 300.0));
    }
    assert_eq!(panel.app().session.active().unwrap().history.undo.len(), undo);
}

/// The print report of a document never set up is made again when the paper it takes from the session changes, which
/// leaves the document's revision as it is.
#[test]
fn the_print_report_follows_the_paper_of_a_first_print() {
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.run("file.new", json!({"width": 200, "height": 200})).unwrap();
    app.ui.preflight_panel.options.output = 1;
    let mut panel = Panel::new(app, show);
    let paper = |panel: &mut Panel| {
        panel.frame();
        let app = panel.app();
        app.ui.preflight_panel.cache.key.unwrap().7.map(|(media, ..)| media)
    };
    assert_eq!(paper(&mut panel), Some(vectorcraft_pdf::Media::Letter));
    panel.app().session.use_print_region(&craft::i18n::Region::from_tag("de-DE"));
    assert_eq!(paper(&mut panel), Some(vectorcraft_pdf::Media::A4));
    panel.app().run("print.setup", json!({"settings": {"media": "legal"}})).unwrap();
    assert_eq!(paper(&mut panel), None, "the document's own setup, which its revision covers");
}

#[test]
fn print_scope_toggle_rechecks_the_saved_ignore_artboards_mode() {
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.run("file.new", json!({ "width": 500, "height": 400 })).unwrap();
    app.run("shape.rectangle", json!({ "x": 10, "y": 10, "width": 40, "height": 40 })).unwrap();
    let outside = app.run("text.create", json!({ "x": 510, "y": 30, "text": "Label", "font": "Preflight UI Outside 918" })).unwrap()["id"].clone();
    app.run("print.setup", json!({ "settings": { "artboards": "ignore" } })).unwrap();
    app.ui.preflight_panel.options.output = 1;
    app.ui.preflight_panel.options.active_only = true;
    let undo = app.session.active().unwrap().history.undo.len();
    let mut panel = Panel::new(app, show);
    let outside_found = |app: &VectorcraftApp| {
        app.ui.preflight_panel.cache.report["findings"].as_array().unwrap().iter().any(|f| f["code"] == "missingFont" && f["ids"] == json!([outside]))
    };
    panel.frame();
    assert!(!outside_found(&panel.app()));
    panel.click("Use Print Artboard Settings");
    panel.frame();
    assert!(panel.app().ui.preflight_panel.options.saved_print_scope);
    assert!(panel.app().ui.preflight_panel.cache.report["artboards"].is_null());
    assert!(outside_found(&panel.app()));
    panel.click("Use Print Artboard Settings");
    panel.frame();
    assert!(!panel.app().ui.preflight_panel.options.saved_print_scope);
    assert!(panel.app().ui.preflight_panel.options.active_only, "the previously selected scope is retained");
    assert_eq!(panel.app().ui.preflight_panel.cache.report["artboards"], json!([0]));
    assert!(!outside_found(&panel.app()));
    assert_eq!(panel.app().session.active().unwrap().history.undo.len(), undo);
}

#[test]
fn clicking_a_preflight_finding_on_a_locked_artboard_reports_the_problem() {
    let (mut app, id) = app();
    app.run("select.set", json!({ "ids": [] })).unwrap();
    app.run("artboard.setProps", json!({ "index": 0, "locked": true })).unwrap();
    big_canvas(&mut app);
    let before_view = *app.view().unwrap();
    let before_doc = app.session.active().unwrap().doc.clone();
    app.ui.status.clear();
    let overflow = row(&mut app, "overflow");
    let mut panel = Panel::new(app, show);
    panel.frame();
    panel.click(&overflow);
    {
        let app = panel.app();
        assert!(app.ui.status.contains("could not be selected"), "{}", app.ui.status);
        assert!(app.session.active().unwrap().selection.objects.is_empty());
        assert_eq!(app.view().unwrap().zoom, before_view.zoom);
        assert_eq!(*app.session.active().unwrap().doc, *before_doc);
    }
    panel.app().run("artboard.setProps", json!({ "index": 0, "locked": false })).unwrap();
    locate(&mut panel.app(), &json!({ "ids": [id] }));
    app_frame(&mut panel.app());
    let app = panel.app();
    assert!(app.ui.status.is_empty(), "successful navigation clears its previous warning: {}", app.ui.status);
    assert!(app.view().unwrap().fitted);
}

#[test]
fn preflight_navigation_reports_partial_selection_and_zooms_to_selectable_artwork() {
    let (mut app, locked) = app();
    app.run("artboard.new", json!({ "x": 600, "y": 0, "width": 500, "height": 400 })).unwrap();
    let free = app.run("text.create", json!({ "x": 610, "y": 30, "text": "Free", "font": "Preflight UI Missing 917" })).unwrap()["id"].clone();
    app.run("select.set", json!({ "ids": [] })).unwrap();
    app.run("artboard.setProps", json!({ "index": 0, "locked": true })).unwrap();
    app.view_mut().unwrap().rect = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(800.0, 600.0));
    let report = app.session.execute("document.preflight", &json!({})).unwrap();
    let finding = report["findings"].as_array().unwrap().iter().find(|f| f["code"] == "missingFont").unwrap();
    assert!(finding["ids"].as_array().unwrap().contains(&locked));
    locate(&mut app, finding);
    app_frame(&mut app);
    assert_eq!(app.session.active().unwrap().selection.objects, vec![vectorcraft_doc::NodeId(free.as_u64().unwrap())]);
    assert!(app.view().unwrap().fitted);
    assert!(app.view().unwrap().zoom > 1.0);
    assert!(app.ui.status.contains("could not be selected"), "{}", app.ui.status);
}

#[test]
fn preflight_panel_refreshes_print_art_after_the_background_check() {
    let dir = vectorcraft_testkit::TempDir::new("ui-preflight-print-link-worker");
    let image = dir.join("photo.png");
    let saved = dir.join("print.vectorcraft");
    image::RgbaImage::from_pixel(600, 300, image::Rgba([180, 20, 40, 255])).save(&image).unwrap();
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.session.execute("file.new", &json!({"width": 500, "height": 400})).unwrap();
    app.session.execute("file.place", &json!({"path": image, "at": [200, 150]})).unwrap();
    app.session.execute("document.save", &json!({"path": saved})).unwrap();
    let bytes = std::fs::read(&image).unwrap();
    std::fs::remove_file(&image).unwrap();
    app.session.execute("document.open", &json!({"path": saved})).unwrap();
    std::fs::write(&image, bytes).unwrap();
    app.ui.preflight_panel.options.output = 1;

    let jobs = Arc::new(craft::host::ManualJobs::new());
    app.host = Arc::new(craft::host::Host::builder(app.host.app().clone()).i18n(crate::i18n::shared()).jobs(jobs.clone()).build());
    let mut panel = Panel::new(app, show);
    let warning = "linked image output as its preview";
    let warns = |panel: &Panel| panel.app().ui.preflight_panel.cache.report["outputWarnings"].to_string().contains(warning);
    assert!(!warns(&panel));
    assert_eq!(jobs.waiting(), 1, "the panel queues a source check");
    panel.advance(RECHECK);
    panel.frame();
    assert_eq!(jobs.waiting(), 1, "the timer leaves the running check in place");
    std::fs::remove_file(&image).unwrap();
    panel.frame();
    assert!(!warns(&panel), "the cached report is still displayed until the worker answers");
    assert!(jobs.run_next());
    panel.frame();
    assert!(warns(&panel), "the result refreshes the report before the next timer tick");
}

/// The Screen output never shows the blend mode's translation of the plain "Screen" row: it shows
/// its own `preflight-output` row, or English without one.
#[test]
fn screen_output_does_not_borrow_the_blend_mode_translation() {
    use crate::i18n::{Lang, LangExt as _, tr, tr_ctx_row};
    let de = Lang::from_code("de").unwrap();
    assert_ne!(tr(de, "Screen"), "Screen", "the test language translates the plain row");
    for lang in Lang::all() {
        let shown = output_names(lang)[2];
        assert_eq!(shown, tr_ctx_row(lang, "preflight-output", "Screen").unwrap_or("Screen"), "{lang:?}");
    }
    assert_ne!(output_names(de)[2], tr(de, "Screen"));
}
