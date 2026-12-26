use craft::ui::contract::Role;
use craft::ui::patterns::form_dialogs::{DialogFields, FieldValue};
use serde_json::json;
use vectorcraft_doc::{NodeKind, TextObject};

use crate::VectorcraftApp;
use crate::tests::panel_harness::Panel;

include!("../../../tests/support/addons/typetools/font_sheet/tests.rs");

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
