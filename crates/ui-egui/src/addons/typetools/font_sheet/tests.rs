use craft::behavior::Mixed;
use craft::ui::contract::Role;
use craft::ui::patterns::form_dialogs::{DialogFields, FieldValue};
use serde_json::json;
use vectorcraft_doc::{NodeKind, TextObject};

use crate::VectorcraftApp;
use crate::tests::panel_harness::Panel;

/// The entries of the selected font sheet.
fn sheet(app: &VectorcraftApp) -> Vec<TextObject> {
    let state = app.session.active().unwrap();
    let group = state.doc.node(state.selection.objects[0]).unwrap();
    assert_eq!(group.name.as_deref(), Some("Font Sheet"));
    group
        .children()
        .unwrap()
        .iter()
        .map(|node| match &node.kind {
            NodeKind::Text(text) => (**text).clone(),
            _ => panic!("a font sheet holds only type"),
        })
        .collect()
}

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

/// Asserts that every entry of the selected font sheet starts on artboard `index`.
fn assert_on_artboard(app: &VectorcraftApp, index: usize, case: &str) {
    let board = app.session.active().unwrap().doc.artboards[index].rect;
    let entries = sheet(app);
    assert!(!entries.is_empty(), "{case}");
    for entry in &entries {
        let [.., x, _] = entry.xf.as_coeffs();
        assert!(x >= board.x0 && x <= board.x1, "{case}: entry at {x} lies outside artboard {index} {board:?}");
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
fn deleting_the_opening_artboard_refuses_font_sheet_preview_and_ok() {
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
        panel.app().session.execute("artboard.delete", &json!({"index": 1})).unwrap();
        let before = panel.app().session.active().unwrap().doc.clone();
        let undo = panel.app().session.active().unwrap().history.undo.len();
        if preview {
            panel.click_role("Preview", Role::CHECK_BOX);
            panel.frame();
            assert!(!panel.app().session.in_interaction());
            assert_eq!(panel.app().session.active().unwrap().doc, before);
            assert_eq!(panel.app().ui.status, "The opening artboard was deleted. Reopen this dialog to continue.");
            assert_eq!(panel.app().ui.status, tl!("The opening artboard was deleted. Reopen this dialog to continue."));
        }
        panel.click("OK");
        assert_eq!(panel.app().session.active().unwrap().doc, before, "OK creates no sheet entries after the opening artboard is deleted");
        assert_eq!(panel.app().session.active().unwrap().history.undo.len(), undo);
        assert!(!panel.app().session.in_interaction());
        assert_eq!(panel.app().ui.status, "The opening artboard was deleted. Reopen this dialog to continue.");
        assert_eq!(panel.app().ui.status, tl!("The opening artboard was deleted. Reopen this dialog to continue."));
        assert!(crate::tests::picks::open_dialogs(&panel.app()).is_empty());
    }
}

#[test]
fn deleting_the_opening_artboard_is_refused_before_it_changes_a_font_sheet_preview() {
    for preview in [false, true] {
        for commit in [false, true] {
            let mut app = VectorcraftApp::new(vectorcraft_engine::Session::new(), Default::default());
            app.run("file.new", json!({"width": 600, "height": 400, "artboards": 3})).unwrap();
            app.sync_views();
            let original = app.session.active().unwrap().doc.clone();
            let undo = app.session.active().unwrap().history.undo.len();
            let mut panel = Panel::new(app, crate::tests::picks::dialogs);
            panel.room(egui::vec2(800.0, 700.0));
            panel.app().view_mut().unwrap().artboard = 1;
            crate::menus::invoke(&mut panel.app(), super::COMMAND, json!({}));
            panel.frame();
            panel.click_role("Font Names Containing", Role::TEXT_INPUT);
            panel.type_text("Source Serif 4");
            panel.key(egui::Key::Tab, egui::Modifiers::NONE);
            if preview {
                panel.click_role("Preview", Role::CHECK_BOX);
            }
            let before = panel.app().session.active().unwrap().doc.clone();
            let selection = panel.app().session.active().unwrap().selection.clone();
            for params in [json!({"index": 1}), json!({"indices": [2, 1, 1]})] {
                let (request, _) = craft::automation::ControlRequest::new("engine.execute", json!({"command": "artboard.delete", "params": params}));
                let craft::automation::Reply::Done(answer) = crate::control::handle(&mut panel.app(), &egui::Context::default(), &request) else {
                    panic!("the deletion did not finish");
                };
                assert_eq!(answer["ok"], false, "{answer}");
                assert!(answer.to_string().contains(tl!("Close Create Font Sheet before deleting its opening artboard.")), "{answer}");
                panel.frame();
                assert_eq!(panel.app().session.active().unwrap().doc, before);
                assert_eq!(panel.app().session.active().unwrap().selection, selection);
                assert_eq!(panel.app().session.active().unwrap().history.undo.len(), undo);
                assert_eq!(panel.app().session.in_interaction(), preview);
                assert!(panel.app().session.artboard_deletion_guard.is_none());
            }
            panel.click(if commit { "OK" } else { "Cancel" });
            assert!(!panel.app().session.in_interaction());
            if commit {
                assert_on_artboard(&panel.app(), 1, "OK after a refused deletion");
                assert_eq!(panel.app().session.active().unwrap().history.undo.len(), undo + 1);
                panel.app().run("edit.undo", json!({})).unwrap();
            }
            assert_eq!(panel.app().session.active().unwrap().doc, original);
            panel.app().run("artboard.delete", json!({"index": 1})).unwrap();
            assert_eq!(panel.app().session.active().unwrap().doc.artboards.len(), 2);
        }
    }
}

#[test]
fn a_batch_cannot_delete_the_font_sheet_dialogs_opening_artboard() {
    let mut app = VectorcraftApp::new(vectorcraft_engine::Session::new(), Default::default());
    app.run("file.new", json!({"width": 600, "height": 400, "artboards": 3})).unwrap();
    app.sync_views();
    let mut panel = Panel::new(app, crate::tests::picks::dialogs);
    panel.room(egui::vec2(800.0, 700.0));
    panel.app().view_mut().unwrap().artboard = 1;
    crate::menus::invoke(&mut panel.app(), super::COMMAND, json!({}));
    panel.frame();
    let before = panel.app().session.active().unwrap().doc.clone();
    let undo = panel.app().session.active().unwrap().history.undo.len();
    let error = panel
        .app()
        .run(
            "command.batch",
            json!({"commands": [
                {"command": "artboard.delete", "params": {"index": 0}},
                {"command": "artboard.delete", "params": {"index": 0}}
            ]}),
        )
        .unwrap_err();
    assert!(error.contains(tl!("Close Create Font Sheet before deleting its opening artboard.")), "{error}");
    assert_eq!(panel.app().session.active().unwrap().doc, before, "the earlier deletion is rolled back");
    assert_eq!(panel.app().session.active().unwrap().history.undo.len(), undo);
    assert!(panel.app().session.artboard_deletion_guard.is_none());
    panel.click("Cancel");
    assert_eq!(panel.app().session.active().unwrap().doc, before);
}

#[test]
fn a_script_slice_cannot_delete_the_font_sheet_dialogs_opening_artboard() {
    let mut app = VectorcraftApp::new(vectorcraft_engine::Session::new(), Default::default());
    app.run("file.new", json!({"width": 600, "height": 400, "artboards": 2})).unwrap();
    app.sync_views();
    let mut panel = Panel::new(app, crate::tests::picks::dialogs);
    panel.room(egui::vec2(800.0, 700.0));
    panel.app().view_mut().unwrap().artboard = 1;
    crate::menus::invoke(&mut panel.app(), super::COMMAND, json!({}));
    panel.frame();
    let before = panel.app().session.active().unwrap().doc.clone();
    panel.app().session.script_frames = true;
    let started = panel.app().run("script.run", json!({"source": "vc.run('artboard.delete', {index: 1});", "name": "t.js"}));
    assert_eq!(started.map(|v| v["running"].clone()), Ok(json!(true)), "the run goes on in the frames");
    for _ in 0..1_000 {
        if !panel.app().session.script_running() {
            break;
        }
        crate::script_runs::poll(&mut panel.app());
    }
    assert!(!panel.app().session.script_running());
    let status = panel.app().ui.status.clone();
    assert!(status.contains(tl!("Close Create Font Sheet before deleting its opening artboard.")), "{status}");
    assert_eq!(panel.app().session.active().unwrap().doc.artboards.len(), 2, "the opening artboard is kept");
    assert_eq!(panel.app().session.active().unwrap().doc, before);
    assert!(panel.app().session.artboard_deletion_guard.is_none());
    panel.click("Cancel");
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
fn another_addon_uses_the_current_artboard_and_survives_deleting_its_opening_artboard() {
    use crate::addons::dialogs::tests as host;

    for commit in [false, true] {
        let mut app = VectorcraftApp::new(vectorcraft_engine::Session::new(), Default::default());
        app.run("file.new", json!({"width": 600, "height": 400, "artboards": 2})).unwrap();
        let id = app.run("shape.rectangle", json!({"x": 10, "y": 10, "width": 20, "height": 20})).unwrap()["id"].as_u64().unwrap();
        app.sync_views();
        let current = app.session.active().unwrap().doc.artboards[0].id;
        let mut panel = Panel::new(app, crate::tests::picks::dialogs);
        panel.room(egui::vec2(800.0, 700.0));
        panel.app().view_mut().unwrap().artboard = 1;
        let command = "addon.arrange.randomizeOpacity";
        crate::menus::invoke(&mut panel.app(), command, json!({}));
        panel.frame();
        panel.click_role("Preview", Role::CHECK_BOX);
        panel.app().view_mut().unwrap().artboard = 0;
        crate::io::remember_active_artboard(&mut panel.app());
        let active = crate::addons::dialogs::with_opening_artboard(&mut panel.app(), command, |app| app.session.active().unwrap().active_artboard);
        assert_eq!(active, Some(current), "the other dialog does not pin the opening artboard");
        panel.app().run("artboard.delete", json!({"index": 1})).unwrap();
        let before = panel.app().session.active().unwrap().doc.clone();
        let undo = panel.app().session.active().unwrap().history.undo.len();
        let dialog = host::dialog_id(&panel.app());
        host::set(&panel.app(), dialog, "min", json!(37));
        host::set(&panel.app(), dialog, "max", json!(37));
        panel.click_role("Preview", Role::CHECK_BOX);
        panel.frame();
        assert!(panel.app().session.in_interaction());
        assert!((panel.app().session.active().unwrap().doc.node(vectorcraft_doc::NodeId(id)).unwrap().opacity - 0.37).abs() < 1e-6);
        panel.click(if commit { "OK" } else { "Cancel" });
        assert!(!panel.app().session.in_interaction());
        assert_eq!(panel.app().session.active().unwrap().doc.artboards.len(), 1);
        assert_eq!(panel.app().session.active().unwrap().history.undo.len(), undo + usize::from(commit));
        if commit {
            assert!((panel.app().session.active().unwrap().doc.node(vectorcraft_doc::NodeId(id)).unwrap().opacity - 0.37).abs() < 1e-6);
        } else {
            assert_eq!(panel.app().session.active().unwrap().doc, before);
        }
    }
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

/// An empty filter sends none, so the sheet sets every family; a filter is sent trimmed.
#[test]
fn params_sends_a_filter_only_when_one_is_typed() {
    let mut fields = DialogFields::from_pairs([("text", FieldValue::Text("Abc".into())), ("filter", FieldValue::Text("  ".into()))]);
    let p = super::params(&fields);
    assert!(p.get("filter").is_none(), "{p}");
    assert_eq!((&p["text"], &p["columns"], &p["labels"], &p["newArtboards"]), (&json!("Abc"), &json!(2), &json!(true), &json!(true)));
    fields.set("filter", FieldValue::Text(" Inter ".into()));
    assert_eq!(super::params(&fields)["filter"], json!("Inter"));
}
