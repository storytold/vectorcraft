use craft::behavior::Mixed;
use craft::ui::contract::Role;
use serde_json::json;
use vectorcraft_doc::{NodeKind, TextObject};

use crate::VectorcraftApp;
use crate::tests::panel_harness::Panel;

include!("../../../../../ui-egui/src/tests/support/addons/typetools/font_sheet/tests.rs");

fn assert_typed_sheet(app: &VectorcraftApp) {
    let entries = sheet(app);
    assert_eq!(entries.len(), 1, "the typed filter picks one family");
    let entry = &entries[0];
    assert_eq!(entry.plain_text(), "Hamburg", "the typed text, with the label switched off");
    assert_eq!(entry.runs[0].style.font_family, "Source Serif 4");
    assert!((entry.runs[0].style.size - 20.0).abs() < 1e-9, "the typed size reaches the sample");
}

/// The dialog opens with Preview off. The keyboard and checkbox edits reach the preview once it is
/// switched on, and OK; Cancel restores the drawing, while OK with Preview left off applies the
/// same fields in one undo step.
#[test]
fn keyboard_and_checkbox_edits_reach_font_sheet_preview_ok_and_cancel() {
    for commit in [false, true] {
        let mut app = VectorcraftApp::new(vectorcraft_engine::Session::new(), Default::default());
        app.run("file.new", json!({"width": 600, "height": 400})).unwrap();
        let before = app.session.active().unwrap().doc.clone();
        let undo = app.session.active().unwrap().history.undo.len();
        let mut panel = Panel::new(app, crate::tests::picks::dialogs);
        panel.room(egui::vec2(800.0, 700.0));
        crate::menus::invoke(&mut panel.app(), super::COMMAND, json!({}));
        panel.frame();
        assert_eq!(panel.toggled("Preview"), Some(Mixed::Same(false)), "Preview starts off");
        assert!(!panel.app().session.in_interaction(), "the opening sheet is not previewed");
        assert!(panel.app().session.active().unwrap().doc == before);
        if !commit {
            panel.click_role("Preview", Role::CHECK_BOX);
            panel.frame();
            assert!(panel.app().session.in_interaction(), "switched on, Preview shows the sheet");
        }
        for (label, input) in [("Sample Text", "Hamburg"), ("Font Names Containing", "Source Serif 4")] {
            panel.click_role(label, Role::TEXT_INPUT);
            panel.key(egui::Key::A, egui::Modifiers::COMMAND);
            panel.type_text(input);
            panel.key(egui::Key::Tab, egui::Modifiers::NONE);
        }
        for (label, input) in [("Size", "20"), ("Columns", "1")] {
            panel.click_role(label, Role::SPIN_BUTTON);
            panel.key(egui::Key::A, egui::Modifiers::COMMAND);
            panel.type_text(input);
            panel.key(egui::Key::Tab, egui::Modifiers::NONE);
        }
        panel.click_role("Label Each Font", Role::CHECK_BOX);
        if commit {
            assert!(panel.app().session.active().unwrap().doc == before, "Preview off leaves the drawing alone");
            panel.click("OK");
            assert_typed_sheet(&panel.app());
            assert_eq!(panel.app().session.active().unwrap().history.undo.len(), undo + 1, "one undo step");
            panel.app().run("edit.undo", json!({})).unwrap();
        } else {
            assert_typed_sheet(&panel.app());
            assert_eq!(panel.app().session.active().unwrap().history.undo.len(), undo, "Preview adds no undo step");
            panel.click("Cancel");
            assert_eq!(panel.app().session.active().unwrap().history.undo.len(), undo);
        }
        assert!(!panel.app().session.in_interaction());
        assert!(panel.app().session.active().unwrap().doc == before, "Cancel or Undo restores the original drawing");
        assert!(crate::tests::picks::open_dialogs(&panel.app()).is_empty());
    }
}

fn type_font_sheet_text(panel: &mut Panel, label: &str, value: &str) {
    panel.click_role(label, Role::TEXT_INPUT);
    panel.key(egui::Key::A, egui::Modifiers::COMMAND);
    panel.type_text(value);
    panel.key(egui::Key::Tab, egui::Modifiers::NONE);
}

#[test]
fn typing_several_sizes_previews_the_ladder_and_refuses_duplicates() {
    let mut app = VectorcraftApp::new(vectorcraft_engine::Session::new(), Default::default());
    app.run("file.new", json!({"width": 600, "height": 400})).unwrap();
    let before = app.session.active().unwrap().doc.clone();
    let undo = app.session.active().unwrap().history.undo.len();
    let mut panel = Panel::new(app, crate::tests::picks::dialogs);
    panel.room(egui::vec2(820.0, 720.0));
    crate::menus::invoke(&mut panel.app(), super::COMMAND, json!({}));
    panel.frame();
    type_font_sheet_text(&mut panel, "Font Names Containing", "Source Serif 4");
    type_font_sheet_text(&mut panel, "Sizes (pt, comma-separated)", "12, 12");
    assert!(!panel.enabled("OK"));
    assert!(panel.app().session.active().unwrap().doc == before);

    type_font_sheet_text(&mut panel, "Sizes (pt, comma-separated)", "12, 24, 36");
    assert!(panel.enabled("OK"));
    panel.click_role("Preview", Role::CHECK_BOX);
    panel.frame();
    let samples = sheet(&panel.app());
    let actual = samples.iter().map(|entry| entry.runs.last().unwrap().style.size).collect::<Vec<_>>();
    assert_eq!(actual, [12.0, 24.0, 36.0]);
    assert_eq!(panel.app().session.active().unwrap().history.undo.len(), undo);
    panel.click("Cancel");
    assert!(panel.app().session.active().unwrap().doc == before);
}

#[test]
fn correcting_font_sheet_sizes_clears_only_the_owned_preview_error() {
    let sizes = "Sizes (pt, comma-separated)";
    for previewing in [true, false] {
        for later_message in [false, true] {
            let mut app = VectorcraftApp::new(vectorcraft_engine::Session::new(), Default::default());
            app.run("file.new", json!({"width": 600, "height": 400})).unwrap();
            let before = app.session.active().unwrap().history.undo.len();
            let mut panel = Panel::new(app, crate::tests::picks::dialogs);
            panel.room(egui::vec2(820.0, 720.0));
            crate::menus::invoke(&mut panel.app(), super::COMMAND, json!({}));
            panel.frame();
            type_font_sheet_text(&mut panel, "Font Names Containing", "Source Serif 4");
            type_font_sheet_text(&mut panel, sizes, "12, 24");
            panel.click_role("Preview", Role::CHECK_BOX);
            type_font_sheet_text(&mut panel, sizes, "12, 12");
            assert!(panel.app().ui.status.contains("sizes"), "{}", panel.app().ui.status);

            let expected = if later_message { "A later command reported a warning." } else { "" };
            if later_message {
                panel.app().status(expected);
            }
            if !previewing {
                panel.click_role("Preview", Role::CHECK_BOX);
            }
            type_font_sheet_text(&mut panel, sizes, "12, 36");
            if previewing {
                assert_eq!(panel.app().ui.status, expected, "after corrected Preview");
            }
            panel.click("OK");
            assert_eq!(panel.app().ui.status, expected, "after OK");
            assert_eq!(panel.app().session.active().unwrap().history.undo.len(), before + 1);
        }
    }
}

/// Preview and OK with Preview off use the artboard picked in the view before the dialog opens.
#[test]
fn font_sheet_preview_and_ok_use_the_views_current_artboard() {
    for preview in [false, true] {
        let mut app = VectorcraftApp::new(vectorcraft_engine::Session::new(), Default::default());
        app.run("file.new", json!({"width": 600, "height": 400, "artboards": 2})).unwrap();
        app.sync_views();
        let mut panel = Panel::new(app, crate::tests::picks::dialogs);
        panel.room(egui::vec2(800.0, 700.0));
        panel.app().view_mut().unwrap().artboard = 1;
        crate::menus::invoke(&mut panel.app(), super::COMMAND, json!({}));
        panel.frame();
        panel.click_role("Font Names Containing", Role::TEXT_INPUT);
        panel.type_text("Source Serif 4");
        panel.key(egui::Key::Tab, egui::Modifiers::NONE);
        panel.app().view_mut().unwrap().artboard = 0;
        if preview {
            panel.click_role("Preview", Role::CHECK_BOX);
            panel.frame();
            assert!(panel.app().session.in_interaction());
            assert_on_artboard(&panel.app(), 1, "the preview on the opening artboard");
        }
        panel.click("OK");
        assert_on_artboard(&panel.app(), 1, if preview { "OK after Preview" } else { "OK with Preview off" });
    }
}

#[test]
fn font_sheet_allows_deleting_another_artboard() {
    let mut app = VectorcraftApp::new(vectorcraft_engine::Session::new(), Default::default());
    app.run("file.new", json!({"width": 600, "height": 400, "artboards": 3})).unwrap();
    app.sync_views();
    let opening = app.session.active().unwrap().doc.artboards[1].id;
    let mut panel = Panel::new(app, crate::tests::picks::dialogs);
    panel.room(egui::vec2(800.0, 700.0));
    panel.app().view_mut().unwrap().artboard = 1;
    crate::menus::invoke(&mut panel.app(), super::COMMAND, json!({}));
    panel.frame();
    panel.app().run("artboard.delete", json!({"index": 0})).unwrap();
    assert_eq!(panel.app().session.active().unwrap().doc.artboards[0].id, opening);
    assert!(panel.app().run("artboard.delete", json!({"index": 0})).is_err(), "the protection follows the artboard ID");
    let before = panel.app().session.active().unwrap().doc.clone();
    panel.click("Cancel");
    assert_eq!(panel.app().session.active().unwrap().doc, before);
}

#[test]
fn font_sheet_frames_restore_the_active_artboard_after_preview_and_commit() {
    for commit in [false, true] {
        for preview_at_close in [false, true] {
            let mut app = VectorcraftApp::new(vectorcraft_engine::Session::new(), Default::default());
            app.run("file.new", json!({"width": 600, "height": 400, "artboards": 2})).unwrap();
            app.sync_views();
            let current = app.session.active().unwrap().doc.artboards[0].id;
            let mut panel = Panel::new(app, crate::tests::picks::dialogs);
            panel.room(egui::vec2(800.0, 700.0));
            panel.app().view_mut().unwrap().artboard = 1;
            crate::menus::invoke(&mut panel.app(), super::COMMAND, json!({}));
            panel.frame();
            panel.click_role("Font Names Containing", Role::TEXT_INPUT);
            panel.type_text("Source Serif 4");
            panel.key(egui::Key::Tab, egui::Modifiers::NONE);
            panel.app().view_mut().unwrap().artboard = 0;
            crate::io::remember_active_artboard(&mut panel.app());
            for _ in 0..2 {
                panel.frame();
                assert_eq!(panel.app().session.active().unwrap().active_artboard, Some(current), "Preview off preserves the active artboard");
            }
            for preview in [true, false, true, false] {
                panel.click_role("Preview", Role::CHECK_BOX);
                assert_eq!(panel.app().session.active().unwrap().active_artboard, Some(current), "toggling Preview preserves the active artboard");
                for _ in 0..2 {
                    panel.frame();
                    assert_eq!(panel.app().session.active().unwrap().active_artboard, Some(current), "idle frames preserve the active artboard");
                }
                assert_eq!(panel.app().session.in_interaction(), preview);
                if preview {
                    assert_on_artboard(&panel.app(), 1, "Preview uses the opening artboard");
                }
            }
            if preview_at_close {
                panel.click_role("Preview", Role::CHECK_BOX);
                assert_eq!(panel.app().session.active().unwrap().active_artboard, Some(current));
            }
            panel.click(if commit { "OK" } else { "Cancel" });
            assert_eq!(panel.app().session.active().unwrap().active_artboard, Some(current), "closing the dialog preserves the active artboard");
            assert!(!panel.app().session.in_interaction());
            if commit {
                assert_on_artboard(&panel.app(), 1, "OK uses the opening artboard");
            }
        }
    }
}

#[test]
fn a_standalone_font_sheet_uses_the_current_artboard_with_its_dialog_open() {
    let mut app = VectorcraftApp::new(vectorcraft_engine::Session::new(), Default::default());
    app.run("file.new", json!({"width": 600, "height": 400, "artboards": 2})).unwrap();
    app.sync_views();
    let mut panel = Panel::new(app, crate::tests::picks::dialogs);
    panel.room(egui::vec2(800.0, 700.0));
    crate::menus::invoke(&mut panel.app(), super::COMMAND, json!({}));
    panel.frame();
    panel.app().view_mut().unwrap().artboard = 1;
    let (request, _) = craft::automation::ControlRequest::new(
        "engine.execute",
        json!({"command": super::COMMAND, "params": {"families": ["Inter"], "labels": false}}),
    );
    let craft::automation::Reply::Done(answer) = crate::control::handle(&mut panel.app(), &egui::Context::default(), &request) else {
        panic!("the font sheet command did not finish");
    };
    assert_eq!(answer["ok"], true, "{answer}");
    assert_on_artboard(&panel.app(), 1, "a standalone command while Preview is off");
    panel.click("Cancel");
    assert_on_artboard(&panel.app(), 1, "Cancel keeps the standalone sheet");
}

/// The sheet stays on its opening artboard when a preview removes the page shown in the view.
#[test]
fn going_to_a_page_the_font_sheet_preview_added_keeps_its_start() {
    let mut app = VectorcraftApp::new(vectorcraft_engine::Session::new(), Default::default());
    app.run("file.new", json!({"width": 600, "height": 400, "artboards": 2})).unwrap();
    app.sync_views();
    let mut panel = Panel::new(app, crate::tests::picks::dialogs);
    panel.room(egui::vec2(800.0, 700.0));
    crate::menus::invoke(&mut panel.app(), super::COMMAND, json!({}));
    panel.frame();
    let original_artboards = panel.app().session.active().unwrap().doc.artboards.len();
    // Each page holds one 100 pt entry.
    let edits = [("Font Names Containing", Role::TEXT_INPUT, "Source S"), ("Size", Role::SPIN_BUTTON, "100"), ("Columns", Role::SPIN_BUTTON, "1")];
    for (label, role, input) in edits {
        panel.click_role(label, role);
        panel.key(egui::Key::A, egui::Modifiers::COMMAND);
        panel.type_text(input);
        panel.key(egui::Key::Tab, egui::Modifiers::NONE);
    }
    panel.click_role("Preview", Role::CHECK_BOX);
    panel.frame();
    assert!(panel.app().session.active().unwrap().doc.artboards.len() > original_artboards, "the preview adds a page");
    panel.app().view_mut().unwrap().artboard = original_artboards;
    panel.frame();
    let first_on_opening_artboard = |panel: &Panel| {
        let app = panel.app();
        let [.., x, _] = sheet(&app)[0].xf.as_coeffs();
        let board = app.session.active().unwrap().doc.artboards[0].rect;
        assert!(x >= board.x0 && x <= board.x1, "the first entry stays on the opening artboard: {x}, {board:?}");
    };
    first_on_opening_artboard(&panel);
    panel.click_role("Add Artboards When Full", Role::CHECK_BOX);
    panel.frame();
    assert_eq!(panel.app().session.active().unwrap().doc.artboards.len(), original_artboards);
    panel.app().sync_views();
    assert_eq!(panel.app().view().unwrap().artboard, original_artboards - 1, "the view clamps to the last original artboard");
    panel.frame();
    first_on_opening_artboard(&panel);
    panel.click_role("Preview", Role::CHECK_BOX);
    panel.frame();
    assert!(!panel.app().session.in_interaction());
    panel.click("OK");
    first_on_opening_artboard(&panel);
}
