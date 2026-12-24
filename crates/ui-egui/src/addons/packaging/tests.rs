use std::sync::Arc;

use egui::{Key, Modifiers};
use serde_json::json;
use vectorcraft_color::{Color, Paint, Swatch};
use vectorcraft_doc::ColorMode;
use vectorcraft_engine::Session;

use super::{CHECK, ID, SET_FOLD_ANGLE, SET_ROLE, follow_role, last_check, read_rows, rows, run_check, select_issue, show};
use crate::i18n::LangExt as _;
use crate::tests::panel_harness::{Panel, assert_shown_printable, duotone, duotones_overprint};
use crate::{VectorcraftApp, menus};

/// An app with two rectangles, nothing selected → (app, their ids).
fn app() -> (VectorcraftApp, u64, u64) {
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.run("file.new", json!({"width": 300, "height": 200})).unwrap();
    let rect = |app: &mut VectorcraftApp, x: f64| {
        app.run("shape.rectangle", json!({"x": x, "y": 20, "width": 40, "height": 40})).unwrap()["id"].as_u64().unwrap()
    };
    let (a, b) = (rect(&mut app, 20.0), rect(&mut app, 100.0));
    app.run("select.none", json!({})).unwrap();
    (app, a, b)
}

/// The count of each role the panel's rows show.
fn counts(app: &mut VectorcraftApp) -> Vec<(String, u64)> {
    rows(app).into_iter().map(|row| (row.0, row.3)).collect()
}

#[test]
fn the_rows_count_the_roles_for_the_document_then_for_the_selection() {
    let (mut app, a, b) = app();
    app.run(SET_ROLE, json!({"role": "cut", "ids": [a, b]})).unwrap();
    app.run("select.none", json!({})).unwrap();
    let roles = ["cut", "crease", "partialCut", "perforation"];
    let expect = |cut: u64| roles.iter().map(|role| (role.to_string(), if *role == "cut" { cut } else { 0 })).collect::<Vec<_>>();
    assert_eq!(counts(&mut app), expect(2), "the document's two cut lines");
    app.run("select.set", json!({"ids": [a]})).unwrap();
    assert_eq!(counts(&mut app), expect(1), "the selection's one cut line");
}

/// A role's thumbnail shows the document's swatch of the role's name as the other paint previews do: two spot inks of a
/// gradient printed over each other, and an out-of-gamut color of a CMYK document as its nearest CMYK reproduction.
#[test]
fn a_role_thumbnail_shows_its_swatch_as_the_document_does() {
    let with_swatches = |swatches: Vec<Swatch>, mode: ColorMode| {
        let (mut app, a, _) = app();
        app.run("select.set", json!({"ids": [a]})).unwrap();
        let doc = Arc::make_mut(&mut app.session.active_mut().unwrap().doc);
        doc.color_mode = mode;
        doc.swatches.extend(swatches);
        Panel::new(app, show)
    };
    let mut panel = with_swatches(duotone("Cut").to_vec(), ColorMode::Rgb);
    assert_eq!(duotones_overprint(&mut panel), [true]);

    let blue = Color::rgb8(0, 0, 255);
    let cut = Swatch { name: "Cut".into(), paint: Paint::solid(blue), global: true, spot: true };
    assert_shown_printable(&mut with_swatches(vec![cut], ColorMode::Cmyk), blue, 1);
}

#[test]
fn role_swatches_shows_the_swatch_of_the_role_picked() {
    let (mut app, a, _) = app();
    app.run(SET_ROLE, json!({"role": "crease", "ids": [a]})).unwrap();
    app.run("swatch.edit", json!({"name": "Crease", "newName": "Score"})).unwrap();
    let mut filled_for = None;
    assert_eq!(follow_role(&mut app, "cut", &mut filled_for).as_deref(), Some("Cut"));
    assert_eq!(follow_role(&mut app, "crease", &mut filled_for).as_deref(), Some("Score"), "the Crease role's swatch");
    // The same role again: a swatch typed for it stays.
    assert_eq!(follow_role(&mut app, "crease", &mut filled_for), None);
    assert_eq!(filled_for.as_deref(), Some("crease"));
}

/// An app with a square blank cut on its outline, a crease across it and a cut line that stops
/// inside it, nothing selected → (app, the cut line that stops).
fn blank() -> (VectorcraftApp, u64) {
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.run("file.new", json!({"width": 300, "height": 300})).unwrap();
    let path = |app: &mut VectorcraftApp, d: &str| app.run("path.create", json!({ "d": d })).unwrap()["id"].as_u64().unwrap();
    let outline = path(&mut app, "M50 50 L250 50 L250 250 L50 250 Z");
    let crease = path(&mut app, "M50 150 L250 150");
    let slit = path(&mut app, "M100 50 L100 100");
    app.run(SET_ROLE, json!({"role": "cut", "ids": [outline, slit]})).unwrap();
    app.run(SET_ROLE, json!({"role": "crease", "ids": [crease]})).unwrap();
    app.run("select.none", json!({})).unwrap();
    (app, slit)
}

#[test]
fn check_fold_lines_keeps_its_issues_for_the_panel_until_the_document_changes() {
    let (mut app, _) = blank();
    assert!(!crate::panel_docking::showing(&app.ui, ID));
    assert!(last_check(&app).is_none(), "nothing is listed before a check");
    menus::invoke(&mut app, CHECK, json!(null));
    assert!(crate::panel_docking::showing(&app.ui, ID), "the panel opens");
    let checked = last_check(&app).expect("the check's issues");
    assert_eq!((checked.issues.len(), checked.issues[0].error), (1, true), "one stopped cut line");
    assert_eq!((checked.panels, checked.hinges), (2, 1));
    assert_eq!(app.ui.status, checked.summary());
    // Any change to the document takes the list away.
    app.run("shape.rectangle", json!({"x": 0, "y": 0, "width": 5, "height": 5})).unwrap();
    assert!(last_check(&app).is_none());
}

#[test]
fn an_issue_selects_its_lines_and_the_check_stays() {
    let (mut app, slit) = blank();
    let checked = run_check(&mut app, json!({})).expect("a check");
    assert!(app.session.active().unwrap().selection.is_empty());
    // An issue that does not exist names no lines.
    select_issue(&mut app, &checked, checked.issues.len());
    assert!(app.session.active().unwrap().selection.is_empty());
    select_issue(&mut app, &checked, 0);
    let selected: Vec<u64> = app.session.active().unwrap().selection.objects.iter().map(|id| id.0).collect();
    assert_eq!(selected, [slit]);
    assert!(last_check(&app).is_some_and(|kept| Arc::ptr_eq(&kept, &checked)), "selecting keeps the list");
    // A clean blank: no issues.
    app.run("edit.clear", json!({})).unwrap();
    let clean = run_check(&mut app, json!({})).expect("a check");
    assert_eq!((clean.issues.len(), clean.panels, clean.hinges), (0, 2, 1));
}

#[test]
fn each_document_keeps_its_own_check() {
    let (mut app, _) = blank();
    let first = run_check(&mut app, json!({})).expect("a check");
    // A second document, checked too: it has no cut lines.
    app.run("file.new", json!({"width": 100, "height": 100})).unwrap();
    let second = run_check(&mut app, json!({})).expect("a check");
    assert!(!Arc::ptr_eq(&first, &second));
    // Back on the first document, unchanged since its check: its issues are still listed.
    assert!(app.session.set_active(0));
    assert!(last_check(&app).is_some_and(|kept| Arc::ptr_eq(&kept, &first)));
    // And the second document's check stays its own.
    assert!(app.session.set_active(1));
    assert!(last_check(&app).is_some_and(|kept| Arc::ptr_eq(&kept, &second)));
}

#[test]
fn a_finding_menu_selects_its_objects_and_restores_keyboard_focus_on_escape() {
    let (mut app, slit) = blank();
    let checked = run_check(&mut app, json!({})).unwrap();
    let row = format!("{}, Error", checked.issues[0].message);
    let mut panel = Panel::new(app, super::show_check);
    panel.focus(&row);
    panel.key(Key::F10, Modifiers::SHIFT);
    panel.frame();
    panel.frame();
    assert!(panel.focused("Select Affected Objects"));
    panel.key(Key::Escape, Modifiers::NONE);
    panel.frame();
    panel.frame();
    assert!(panel.focused(&row));
    panel.secondary_click(&row);
    panel.frame();
    panel.click_menu_item("Select Affected Objects");
    assert_eq!(panel.app().session.active().unwrap().selection.objects, [vectorcraft_doc::NodeId(slit)]);
}

#[test]
fn a_recheck_and_a_document_switch_dismiss_the_menu_and_an_objectless_finding_can_be_copied() {
    let (mut app, a, _) = app();
    app.run("select.set", json!({"ids": [a]})).unwrap();
    let checked = run_check(&mut app, json!({})).unwrap();
    let row = format!("{}, Error", checked.issues[0].message);
    let mut panel = Panel::new(app, super::show_check);
    panel.secondary_click(&row);
    panel.frame();
    assert!(!panel.menu_item_enabled("Select Affected Objects"));
    panel.click_menu_item("Copy Finding");
    assert_eq!(panel.app().clipboard_out.as_deref(), Some(checked.issues[0].message.as_str()));
    assert_eq!(panel.app().session.active().unwrap().selection.objects, [vectorcraft_doc::NodeId(a)]);

    panel.secondary_click(&row);
    panel.frame();
    assert!(panel.shows("Copy Finding"));
    let replacement = run_check(&mut panel.app(), json!({"ids": [a]})).unwrap();
    panel.frame();
    assert!(!panel.shows("Copy Finding"));
    assert!(!panel.shows("Select Affected Objects"));
    panel.secondary_click(&format!("{}, Error", replacement.issues[0].message));
    panel.frame();
    assert!(panel.shows("Copy Finding"));
    panel.app().run("file.new", json!({"width": 100, "height": 100})).unwrap();
    run_check(&mut panel.app(), json!({})).unwrap();
    panel.frame();
    assert!(!panel.shows("Copy Finding"));
    assert!(!panel.shows("Select Affected Objects"));
}

/// The messages `addon.packaging.check` gives its issues, one for each code (three for `noCut`).
const ISSUE_MESSAGES: [&str; 17] = [
    "No cut lines are in the selection.",
    "No cut lines are in the document.",
    "No cut lines are among the given objects.",
    "The cut lines do not enclose an area.",
    "A cut line ends without meeting another cut line.",
    "A gap between cut lines was closed.",
    "The fold lines are too complex to check.",
    "A cut line and a crease lie on top of each other.",
    "Two fold lines lie on top of each other.",
    "A crease ends inside a panel.",
    "A crease does not divide two panels.",
    "A crease lies outside the cut outline, wholly or in part.",
    "The pieces of a hinge are not on one straight line.",
    "A gap between cut lines is too narrow to tell apart.",
    "A cut-out area holds other fold lines or another blank.",
    "A panel is not joined to the rest by a crease.",
    "A fold line is on a non-printing layer.",
];

#[test]
fn every_issue_message_translates_in_every_complete_message_catalog() {
    for code in [
        "cs", "de", "el", "es", "fr", "hi", "hu", "it", "ja", "ka", "ko", "pl", "pt-br", "ru", "sv", "uk", "vi", "zh-hans", "zh-hant", "fi", "tr",
        "ca", "nl", "da",
    ] {
        let lang = crate::i18n::Lang::from_code(code).unwrap();
        let no_fold_line = "select a crease, partial cut or perforation line that is neither locked nor hidden";
        for m in ISSUE_MESSAGES.into_iter().chain(["Panels: 3, hinges: 2, errors: 1, warnings: 0", no_fold_line]) {
            assert_ne!(crate::i18n::message(lang, m), m, "{code}: {m}");
        }
    }
}

#[test]
fn set_fold_angle_is_listed_after_check_fold_lines() {
    let (app, _, _) = app();
    let entries = menus::menu_entries(&app);
    let items: Vec<&str> = entries.iter().filter(|e| e.path == ["Object", "Plug-ins", "Packaging Tools"]).map(|e| e.label.as_str()).collect();
    let at = |label: &str| items.iter().position(|l| *l == label).unwrap_or_else(|| panic!("{label}: {items:?}"));
    assert_eq!(at("Set Fold Angle…"), at("Check Fold Lines") + 1);
    let item = entries.iter().find(|e| e.label == "Set Fold Angle…").expect("listed");
    assert_eq!(item.command.as_deref(), Some(SET_FOLD_ANGLE));
}

#[test]
fn a_fold_angle_field_shows_every_place_the_angle_has() {
    use super::angle_places;
    assert_eq!([None, Some(90.0), Some(-135.5), Some(179.9999999), Some(1e-12)].map(angle_places), [1, 1, 1, 7, 12]);
}

#[test]
fn the_panel_shows_the_selected_lines_fold_angle_and_what_reset_takes_away() {
    let (mut app, a, b) = app();
    app.run(SET_ROLE, json!({"role": "crease", "ids": [a]})).unwrap();
    app.run(SET_ROLE, json!({"role": "cut", "ids": [b]})).unwrap();
    app.run("select.set", json!({"ids": [b]})).unwrap();
    let text = crate::tests_labels::painted_text(&mut app, show);
    assert!(!text.contains("Fold Angle"), "a cut line has no fold angle: {text}");
    app.run("select.set", json!({"ids": [a]})).unwrap();
    let kept = read_rows(&mut app);
    assert_eq!((kept.selection, kept.fold_lines, kept.angle, kept.stored_angles), (true, 1, Some(90.0), 0), "Reset is dimmed");
    app.run(SET_FOLD_ANGLE, json!({"angle": 135})).unwrap();
    let text = crate::tests_labels::painted_text(&mut app, show);
    assert!(text.contains("Fold Angle") && text.contains("Reset"), "{text}");
    let panel = Panel::new(app, show);
    let values = panel.values();
    let mut app = panel.app();
    assert!(values.iter().any(|v| v.strip_prefix("135").is_some_and(|unit| unit.is_empty() || unit.starts_with([' ', '°']))), "{values:?}");
    let kept = read_rows(&mut app);
    assert_eq!((kept.angle, kept.stored_angles), (Some(135.0), 1));
    // Stored text that is not an angle: the field shows the role's angle, and Reset can still remove the text.
    app.session
        .edit("Test", |d, _| {
            if let Some(n) = d.node_mut(vectorcraft_doc::NodeId(a)) {
                n.edit_attrs(|at| {
                    at.data.retain(|(k, _)| k != "vc-fold-angle");
                    at.data.push(("vc-fold-angle".into(), "wide".into()));
                });
            }
            Ok(())
        })
        .unwrap();
    let kept = read_rows(&mut app);
    assert_eq!((kept.angle, kept.stored_angles), (Some(90.0), 1));
    // Nothing selected: the rows count the document and no Fold Angle row shows.
    app.run("select.none", json!({})).unwrap();
    assert!(!read_rows(&mut app).selection);
    let text = crate::tests_labels::painted_text(&mut app, show);
    assert!(!text.contains("Fold Angle"), "{text}");
}

fn undo_len(app: &VectorcraftApp) -> usize {
    app.session.active().unwrap().history.undo.len()
}

#[test]
fn canceling_a_fold_angle_edit_restores_the_angle_and_enter_is_one_undo_step() {
    // (the angle the second line folds at first, the text typed, the angle the lines then fold at): one angle, angles
    // that differ, and a typed angle the field holds to its range.
    for (second, text, typed) in [(None, "135", 135.0), (Some(-45.0), "135", 135.0), (None, "200", 180.0)] {
        for cancel in [false, true] {
            let (mut app, a, b) = app();
            app.run(SET_ROLE, json!({"role": "crease", "ids": [a, b]})).unwrap();
            if let Some(angle) = second {
                app.run(SET_FOLD_ANGLE, json!({"angle": angle, "ids": [b]})).unwrap();
            }
            app.run("select.set", json!({"ids": [a, b]})).unwrap();
            let mut panel = Panel::new(app, show);
            let doc = panel.app().session.active().unwrap().doc.clone();
            let angle = read_rows(&mut panel.app()).angle;
            let undo = undo_len(&panel.app());
            panel.focus("Fold Angle");
            panel.key(Key::A, Modifiers::COMMAND);
            panel.type_text(text);
            panel.frame();
            assert_eq!(read_rows(&mut panel.app()).angle, Some(typed), "{second:?} {text}: the lines fold at the angle while it is typed");
            panel.key(if cancel { Key::Escape } else { Key::Enter }, Modifiers::NONE);
            panel.frame();
            assert!(panel.shows("Fold Angle"), "{text}: the field stays");
            let mut app = panel.app();
            if cancel {
                assert_eq!(app.session.active().unwrap().doc, doc, "{second:?} {text}: Escape restores the lines");
                assert_eq!(read_rows(&mut app).angle, angle, "{second:?} {text}: Escape restores the angle");
                assert_eq!(undo_len(&app), undo, "{second:?} {text}: Escape leaves no undo step");
            } else {
                assert_eq!(read_rows(&mut app).angle, Some(typed), "{second:?} {text}: Enter keeps the angle");
                assert_eq!(undo_len(&app), undo + 1, "{second:?} {text}: the edit is one undo step");
            }
        }
    }
}

/// At the size the panel floats at, the role list is as tall as its rows, and the Fold Angle row,
/// Check and Fold Preview under it lie inside the panel.
#[test]
fn the_fold_angle_row_check_and_fold_preview_show_under_the_roles() {
    let (mut app, a, _) = app();
    app.run(SET_ROLE, json!({"role": "crease", "ids": [a]})).unwrap();
    app.run("select.set", json!({"ids": [a]})).unwrap();
    let mut panel = Panel::new(app, show);
    let room = crate::panel_docking::floating_size(ID);
    panel.room(room).frame();
    panel.frame();
    let (list, last) = (panel.rect("Fold line roles"), panel.rect("Perforation Line"));
    assert!(list.bottom() <= last.bottom() + 8.0, "the list ends at its last role: {list:?} {last:?}");
    for name in ["Fold Angle", "Check", "Fold Preview"] {
        let rect = panel.rect(name);
        assert!(rect.top() >= list.bottom() && rect.bottom() <= room.y, "{name} at {rect:?} lies under the list {list:?}, inside {room:?}");
    }
}
