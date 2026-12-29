use serde_json::json;
use vectorcraft_engine::Session;
use vectorcraft_render::effects::stroke::with_trim_inner_lobes;

use super::{check, current, fix};
use crate::VectorcraftApp;
use crate::i18n::LangExt;
use crate::tests::panel_harness::Panel;

/// An app with a rectangle and a stray point (a path of one anchor), nothing selected.
fn app() -> VectorcraftApp {
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.run("file.new", json!({"width": 200, "height": 200})).unwrap();
    app.run("shape.rectangle", json!({"x": 10, "y": 10, "width": 40, "height": 40})).unwrap();
    app.run("path.create", json!({"anchors": [{"x": 80, "y": 80}]})).unwrap();
    app.run("select.none", json!({})).unwrap();
    app
}

#[test]
fn check_lists_what_it_found_and_fix_clears_it() {
    let mut app = app();
    assert!(app.addon_panels.cleanup.is_none(), "nothing is listed before a check");
    check(&mut app, None);
    let uid = app.session.active().unwrap().uid;
    let r = app.addon_panels.cleanup.clone().expect("the check's results");
    assert_eq!(r.scope, "document");
    assert_eq!((r.doc, r.rows.as_slice()), (uid, &[("strayPoints".to_string(), "Stray Points".to_string(), 1)][..]));

    // Another document is active: the results are not its own, and come back with the first.
    app.run("file.new", json!({"width": 100, "height": 100})).unwrap();
    assert!(current(&app).is_none(), "another document's results are not shown");
    assert!(app.session.set_active(0));
    assert_eq!(current(&app).map(|r| r.doc), Some(uid), "the results stay with their document");

    let steps = app.session.doc().unwrap().history.undo.len();
    fix(&mut app, vec!["strayPoints".into()]);
    let after = app.addon_panels.cleanup.clone().expect("the check after the fix");
    assert!(after.rows.is_empty() && after.status.contains('1'), "{}", after.status);
    assert_eq!(after.doc, uid);
    assert_eq!(app.session.doc().unwrap().history.undo.len(), steps + 1, "one undo step");
}

#[test]
fn results_are_stale_while_stroke_trimming_differs() {
    with_trim_inner_lobes(false, || {
        let mut app = app();
        check(&mut app, None);
        let revision = app.session.active().unwrap().revision;
        let results = current(&app).expect("the check's results");

        assert!(!results.is_stale(revision));
        with_trim_inner_lobes(true, || assert!(results.is_stale(revision)));
        assert!(!results.is_stale(revision));
    });
}

#[test]
fn a_fix_with_no_results_does_nothing() {
    let mut app = app();
    let steps = app.session.doc().unwrap().history.undo.len();
    fix(&mut app, vec!["strayPoints".into()]);
    assert!(app.addon_panels.cleanup.is_none());
    assert_eq!(app.session.doc().unwrap().history.undo.len(), steps, "nothing was fixed without a check");
}

#[test]
fn a_selected_rows_menu_shows_its_own_artwork_and_fixes_the_whole_selection() {
    let mut app = app();
    let outside = app.run("shape.rectangle", json!({"x": 500, "y": 500, "width": 20, "height": 20})).unwrap()["id"].as_u64().unwrap();
    app.run("select.none", json!({})).unwrap();
    check(&mut app, None);
    let mut panel = Panel::new(app, super::show);
    panel.click("Off-Artboard Art");
    panel.click_with("Stray Points", egui::Modifiers::SHIFT);
    panel.secondary_click("Off-Artboard Art");
    panel.click_menu_item("Show Affected Artwork");
    assert_eq!(panel.app().session.active().unwrap().selection.objects, vec![vectorcraft_doc::NodeId(outside)]);
    panel.secondary_click("Off-Artboard Art");
    panel.click_menu_item("Fix Selected");
    assert!(current(&panel.app()).unwrap().rows.is_empty(), "both findings were fixed");
}

#[test]
fn opening_the_menu_on_an_unselected_row_fixes_only_that_finding() {
    let mut app = app();
    app.run("shape.rectangle", json!({"x": 500, "y": 500, "width": 20, "height": 20})).unwrap();
    check(&mut app, Some("document"));
    let mut panel = Panel::new(app, super::show);
    panel.click("Stray Points");
    panel.secondary_click("Off-Artboard Art");
    panel.click_menu_item("Fix Selected");
    let app = panel.app();
    let remaining = &current(&app).unwrap().rows;
    assert_eq!(remaining.len(), 1);
    assert_eq!(remaining[0].0, "strayPoints");
}

#[test]
fn dismissing_the_keyboard_menu_returns_focus_to_the_finding() {
    let mut app = app();
    check(&mut app, None);
    let mut panel = Panel::new(app, super::show);
    panel.focus("Stray Points");
    panel.key(egui::Key::F10, egui::Modifiers::SHIFT);
    panel.frame();
    panel.frame();
    assert!(panel.focused("Show Affected Artwork"));
    panel.key(egui::Key::Escape, egui::Modifiers::NONE);
    panel.frame();
    panel.frame();
    assert!(panel.focused("Stray Points"));
    assert!(!panel.shows("Show Affected Artwork"));
}

/// In German at a docked panel's width, the buttons of the Text section's rows and Show, Fix Selected and Fix All show
/// their whole labels: each row continues on a new line instead of cutting them. It runs in a process of its own
/// ([`crate::testing::in_own_process`]): the interface language is the whole process's.
#[test]
fn the_button_rows_show_their_whole_german_labels() {
    if !crate::testing::in_own_process("addons::cleanup::tests::the_button_rows_show_their_whole_german_labels") {
        return;
    }
    let de = crate::i18n::Lang::from_code("de").expect("de registered");
    crate::i18n::set_current(de);
    let mut app = app();
    check(&mut app, None);
    let panel = Panel::new(app, super::show);
    let mut labels: Vec<&str> = ["Left", "Center", "Right", "Split at Cursor", "Reset Transform", "Show", "Fix Selected", "Fix All"]
        .into_iter()
        .map(|s| crate::i18n::tr(de, s))
        .collect();
    labels.extend(["Lines", "Words", "Glyphs"].into_iter().map(|s| crate::i18n::tr_ctx(de, "breakText", s)));
    panel.assert_whole(&labels, crate::tests::panel_harness::ROOM.x);
}
