use craft::ui::dialog::{DialogId, HeldOk};
use serde_json::{Value, json};
use vectorcraft_doc::{LayerColor, NodeId, NodeKind};
use vectorcraft_ui_egui::VectorcraftApp;

mod tests {
    use super::*;
    use vectorcraft_engine::Session;
    use vectorcraft_ui_egui::testing::steps::AppSteps;

    include!("../../../ui-egui/src/tests/support/dialogs/layer_options/tests.rs");

    /// Accepting displayed labels must not turn generated object names into stored names, or
    /// add an edit when the user accepts an existing layer's unchanged options.
    #[test]
    fn normal_unchanged_ok_preserves_names_document_and_history() {
        use crate::tests::panel_harness::Panel;
        use craft::ui::contract::Role;
        for xml_id in [false, true] {
            for kind in ["text", "path", "layer"] {
                let mut app = app();
                if xml_id {
                    app.session.prefs.identify_objects_by = "xmlId".into();
                }
                let id = match kind {
                    "text" => app.run("text.create", json!({"x": 10, "y": 30, "text": "Opening words"})).unwrap()["id"].as_u64().unwrap(),
                    "path" => app.run("shape.rectangle", json!({"x": 10, "y": 10, "width": 20, "height": 20})).unwrap()["id"].as_u64().unwrap(),
                    _ => app.session.active().unwrap().doc.layers[0].id.0,
                };
                let before = app.session.active().unwrap().doc.clone();
                let revision = app.session.active().unwrap().revision;
                let undo = app.session.active().unwrap().history.undo.len();
                if kind != "layer" {
                    assert_eq!(before.node(NodeId(id)).unwrap().name, None);
                }
                let mut panel = Panel::new(app, crate::tests::picks::dialogs);
                panel.room(egui::vec2(800.0, 900.0));
                panel.app().run("ui.layerOptions", json!({"id": id})).unwrap();
                panel.frame();
                panel.click_role("Name:", Role::TEXT_INPUT);
                panel.click("OK");
                panel.frame();
                panel.frame();
                {
                    let app = panel.app();
                    assert!(!app.any_dialog_open());
                    let st = app.session.active().unwrap();
                    assert_eq!(st.doc, before, "{kind}, XML ID: {xml_id}");
                    assert_eq!(st.revision, revision);
                    assert_eq!(st.history.undo.len(), undo);
                }
                if kind == "text" {
                    panel.app().run("text.setText", json!({"id": id, "text": "Later words"})).unwrap();
                    let app = panel.app();
                    let node = app.session.active().unwrap().doc.node(NodeId(id)).unwrap();
                    assert_eq!(node.name, None);
                    assert_eq!(node.display_name(), "Later words", "the Layers label still follows the text");
                }
            }
        }
    }

    /// A deliberate Name edit may assign even the generated caption; clearing it still means
    /// removing the explicit name. Cancel and changes to other options preserve the name.
    #[test]
    fn normal_name_edits_other_options_and_cancel_keep_their_intended_effects() {
        use crate::tests::panel_harness::Panel;
        use craft::ui::contract::Role;
        use egui::{Key, Modifiers};
        for cancel in [false, true] {
            let mut app = app();
            let id = app.run("text.create", json!({"x": 10, "y": 30, "text": "Opening words"})).unwrap()["id"].as_u64().unwrap();
            let original = app.session.active().unwrap().doc.clone();
            let undo = app.session.active().unwrap().history.undo.len();
            let mut panel = Panel::new(app, crate::tests::picks::dialogs);
            panel.room(egui::vec2(800.0, 900.0));
            panel.app().run("ui.layerOptions", json!({"id": id})).unwrap();
            panel.frame();
            panel.click_role("Name:", Role::TEXT_INPUT);
            panel.key(Key::A, Modifiers::COMMAND);
            panel.key(Key::Backspace, Modifiers::NONE);
            panel.type_text("Opening words");
            panel.click(if cancel { "Cancel" } else { "OK" });
            panel.frame();
            panel.frame();
            {
                let app = panel.app();
                let st = app.session.active().unwrap();
                assert!(!app.any_dialog_open());
                assert_eq!(st.history.undo.len(), undo + usize::from(!cancel));
                if cancel {
                    assert_eq!(st.doc, original);
                } else {
                    assert_eq!(st.doc.node(NodeId(id)).unwrap().name.as_deref(), Some("Opening words"));
                }
            }
            if !cancel {
                panel.app().run("edit.undo", json!({})).unwrap();
                assert_eq!(panel.app().session.active().unwrap().doc, original);
            }
            panel.app().run("ui.layerOptions", json!({"id": id})).unwrap();
            panel.frame();
            panel.click("Lock");
            panel.click("OK");
            panel.frame();
            panel.frame();
            let app = panel.app();
            let st = app.session.active().unwrap();
            let node = st.doc.node(NodeId(id)).unwrap();
            assert!(node.locked);
            assert_eq!(node.name, None, "a different option does not store the generated caption");
            assert_eq!(st.history.undo.len(), undo + 1);
        }
    }

    #[test]
    fn explicit_automation_can_name_the_generated_caption_or_clear_a_name() {
        let mut app = app();
        let id = app.run("text.create", json!({"x": 10, "y": 30, "text": "Opening words"})).unwrap()["id"].as_u64().unwrap();
        app.run("ui.layerOptions", json!({"id": id})).unwrap();
        set(&mut app, "name", json!("Opening words"));
        ok(&mut app);
        assert_eq!(app.session.active().unwrap().doc.node(NodeId(id)).unwrap().name.as_deref(), Some("Opening words"));
        app.run("ui.layerOptions", json!({"id": id})).unwrap();
        set(&mut app, "name", json!(""));
        ok(&mut app);
        assert_eq!(app.session.active().unwrap().doc.node(NodeId(id)).unwrap().name, None);
        app.run("ui.layerOptions", json!({"id": id})).unwrap();
        app.run("layer.setProps", json!({"ids": [id], "name": "Newer name"})).unwrap();
        let undo = app.session.active().unwrap().history.undo.len();
        ok(&mut app);
        assert_eq!(app.session.active().unwrap().doc.node(NodeId(id)).unwrap().name.as_deref(), Some("Newer name"));
        assert_eq!(app.session.active().unwrap().history.undo.len(), undo, "unchanged approval keeps an external rename");
    }

    #[test]
    fn normal_multi_row_approval_preserves_mixed_names_and_options() {
        use crate::tests::panel_harness::Panel;
        let mut app = app();
        let a = app.run("text.create", json!({"x": 10, "y": 30, "text": "Opening words"})).unwrap()["id"].as_u64().unwrap();
        let b = app.run("shape.rectangle", json!({"x": 10, "y": 10, "width": 20, "height": 20})).unwrap()["id"].as_u64().unwrap();
        app.run("layer.setProps", json!({"ids": [b], "name": "Named path", "locked": true})).unwrap();
        let before = app.session.active().unwrap().doc.clone();
        let revision = app.session.active().unwrap().revision;
        let undo = app.session.active().unwrap().history.undo.len();
        let mut panel = Panel::new(app, crate::tests::picks::dialogs);
        panel.room(egui::vec2(800.0, 900.0));
        panel.app().run("ui.layerOptions", json!({"ids": [a, b]})).unwrap();
        panel.frame();
        panel.click("OK");
        panel.frame();
        panel.frame();
        let app = panel.app();
        assert!(!app.any_dialog_open());
        let st = app.session.active().unwrap();
        assert_eq!(st.doc, before);
        assert_eq!(st.revision, revision);
        assert_eq!(st.history.undo.len(), undo);
    }

    #[test]
    fn explicit_settings_still_override_changes_made_while_options_are_open() {
        let mut app = app();
        let id = app.run("shape.rectangle", json!({"x": 10, "y": 10, "width": 20, "height": 20})).unwrap()["id"].as_u64().unwrap();
        app.run("ui.layerOptions", json!({"id": id})).unwrap();
        app.run("layer.setProps", json!({"ids": [id], "locked": true})).unwrap();
        let undo = app.session.active().unwrap().history.undo.len();
        set(&mut app, "locked", json!(false));
        ok(&mut app);
        let st = app.session.active().unwrap();
        assert!(!st.doc.node(NodeId(id)).unwrap().locked);
        assert_eq!(st.history.undo.len(), undo + 1);
        app.run("edit.undo", json!({})).unwrap();
        assert!(app.session.active().unwrap().doc.node(NodeId(id)).unwrap().locked);
    }

    #[test]
    fn unchanged_approval_of_a_deleted_row_still_reports_the_command_error() {
        let mut app = app();
        let id = app.run("shape.rectangle", json!({"x": 10, "y": 10, "width": 20, "height": 20})).unwrap()["id"].as_u64().unwrap();
        app.run("ui.layerOptions", json!({"id": id})).unwrap();
        app.run("edit.clear", json!({"ids": [id]})).unwrap();
        assert!(app.session.active().unwrap().doc.node(NodeId(id)).is_none());
        let before = app.session.active().unwrap().doc.clone();
        let revision = app.session.active().unwrap().revision;
        let undo = app.session.active().unwrap().history.undo.len();
        let expected = app.session.execute("layer.setProps", &json!({"ids": [id]})).unwrap_err().to_string();
        app.ui.status.clear();
        ok(&mut app);
        assert!(!app.any_dialog_open());
        assert_eq!(app.ui.status, expected);
        let st = app.session.active().unwrap();
        assert_eq!(st.doc, before);
        assert_eq!(st.revision, revision);
        assert_eq!(st.history.undo.len(), undo);
    }

    #[test]
    fn invalid_xml_id_is_refused_then_corrected_in_the_held_dialog() {
        let mut app = app();
        app.session.prefs.identify_objects_by = "xmlId".into();
        let id = app.run("shape.rectangle", json!({"x": 10, "y": 10, "width": 20, "height": 20})).unwrap()["id"].as_u64().unwrap();
        app.run("ui.layerOptions", json!({"id": id})).unwrap();
        set(&mut app, "name", json!(" My_Rect"));
        set(&mut app, "locked", json!(true));
        let before = app.session.active().unwrap().doc.clone();
        let revision = app.session.active().unwrap().revision;
        let undo = app.session.active().unwrap().history.undo.len();
        let ctx = app.ui_ctx().clone().unwrap();
        let dialog = open_id(&app);
        app.dialogs().unwrap().with(|host| host.confirm_by_id(&ctx, dialog));
        crate::dialogs::host::pump(&mut app, &ctx);
        let state = app.dialogs().unwrap().with(|host| host.held_state(dialog));
        assert!(matches!(state, Some(HeldOk::Refused(_))), "{state:?}");
        assert!(app.any_dialog_open());
        assert_eq!(fields(&app)["name"], " My_Rect");
        assert_eq!(fields(&app)["locked"], true);
        let st = app.session.active().unwrap();
        assert_eq!(st.doc, before);
        assert_eq!(st.revision, revision);
        assert_eq!(st.history.undo.len(), undo);

        set(&mut app, "name", json!("My_Rect"));
        ok(&mut app);
        assert!(!app.any_dialog_open());
        let st = app.session.active().unwrap();
        let node = st.doc.node(NodeId(id)).unwrap();
        assert_eq!(node.display_name(), "My Rect");
        assert!(node.locked);
        assert_eq!(st.history.undo.len(), undo + 1);
    }

    /// Explicit object ids must not silently disappear or fall back to the highlighted row.
    #[test]
    fn invalid_layer_options_targets_do_not_open_a_partial_dialog() {
        let mut app = app();
        let id = app.run("shape.rectangle", json!({"x": 0, "y": 0, "width": 20, "height": 20})).unwrap()["id"].as_u64().unwrap();
        for params in
            [json!({"ids": [id, "invalid"]}), json!({"ids": [id, 999999]}), json!({"ids": "invalid"}), json!({"id": "invalid"}), json!({"id": null})]
        {
            assert!(app.run("ui.layerOptions", params.clone()).is_err(), "accepted {params}");
            assert!(!app.any_dialog_open(), "opened partial options for {params}");
        }
        app.run("ui.layerOptions", json!({"ids": [id]})).unwrap();
        assert_eq!(fields(&app)["ids"], json!([id]));
    }

    #[test]
    fn layer_options_edit_the_layer_and_ok_is_one_undo_step() {
        let mut app = app();
        let layer = app.session.doc().unwrap().doc.layers[0].id;
        app.run("ui.layerOptions", json!({})).unwrap();
        let f = fields(&app);
        assert_eq!((f["name"].as_str(), f["color"].as_str()), (Some("Layer 1"), Some("Light Blue")));
        set(&mut app, "name", json!("Sky"));
        assert!(try_set(&mut app, "color", json!("#00ff0080")).is_err());
        set(&mut app, "color", json!("#00ff00"));
        set(&mut app, "dimImages", json!(true));
        set(&mut app, "dimPercent", json!(30));
        set(&mut app, "preview", json!(false));
        let undo = app.session.doc().unwrap().history.undo.len();
        ok(&mut app);
        assert!(!app.any_dialog_open());
        let n = app.session.doc().unwrap().doc.node(layer).unwrap().clone();
        assert_eq!(n.display_name(), "Sky");
        assert!(matches!(n.kind, NodeKind::Layer { color: LayerColor::Custom([0, 255, 0]), dim_images: Some(30), preview: false, .. }));
        assert_eq!(app.session.doc().unwrap().history.undo.len(), undo + 1);
    }

    /// OK in New Layer Options makes no layer outside the isolated art when isolation mode started
    /// while the dialog was open; the dialog stays open with the reason.
    #[test]
    fn new_layer_options_ok_checks_isolation_again() {
        let mut app = app();
        let id = |v: Value| v["id"].as_u64().unwrap();
        let rect = id(app.session.execute("shape.rectangle", &json!({"x": 0, "y": 0, "width": 10, "height": 10})).unwrap());
        app.session.execute("select.set", &json!({"ids": [rect]})).unwrap();
        let group = id(app.session.execute("object.group", &json!({})).unwrap());
        app.run("ui.newLayer", json!({})).unwrap();
        app.session.execute("object.isolate", &json!({"id": group})).unwrap();
        // OK once and the pump's answer; a second OK would file the refused value again.
        let (ctx, dialog) = (app.ui_ctx().clone().unwrap(), open_id(&app));
        app.dialogs().unwrap().with(|host| host.confirm_by_id(&ctx, dialog));
        crate::dialogs::host::pump(&mut app, &ctx);
        let state = app.dialogs().unwrap().with(|host| host.held_state(dialog));
        assert!(matches!(state, Some(HeldOk::Refused(_))), "{state:?}");
        assert_eq!(app.session.doc().unwrap().doc.layers.len(), 1);
    }

    #[test]
    fn layer_options_refuses_a_stale_draft_after_confirmed_revert() {
        let file = std::env::temp_dir().join(format!("vectorcraft-layer-options-revert-{}.vectorcraft", std::process::id()));
        let path = file.to_string_lossy();
        let mut app = app();
        app.services.read = Some(Box::new(|path| std::fs::read(path).map_err(|err| err.to_string())));
        app.services.write = Some(Box::new(|path, bytes| std::fs::write(path, bytes).map_err(|err| err.to_string())));
        app.run("file.saveAs", json!({"path": path})).unwrap();
        let original = app.session.active().unwrap();
        let (uid, reverts, layer) = (original.uid, original.reverts, original.doc.layers[0].id);
        app.run("shape.rectangle", json!({"x": 10, "y": 10, "width": 20, "height": 20})).unwrap();

        app.run("ui.layerOptions", json!({"id": layer.0})).unwrap();
        set(&mut app, "name", json!("Stale Draft"));
        app.run("file.revert", json!({"confirmed": true})).unwrap();
        let _ = std::fs::remove_file(&file);
        let reverted = app.session.active().unwrap();
        assert_eq!((reverted.uid, reverted.reverts, reverted.doc.layers[0].id), (uid, reverts + 1, layer));
        let undo = reverted.history.undo.len();

        let ctx = app.ui_ctx().clone().unwrap();
        let id = open_id(&app);
        let dialogs = app.dialogs().unwrap();
        dialogs.with(|host| host.confirm_by_id(&ctx, id));
        crate::dialogs::host::pump(&mut app, &ctx);
        let reverted = app.session.active().unwrap();
        assert_eq!(reverted.doc.node(layer).unwrap().display_name(), "Layer 1");
        assert_eq!(reverted.history.undo.len(), undo);
        assert!(app.any_dialog_open(), "the refused draft stays available to inspect or cancel");
        assert_eq!(fields(&app)["name"], "Stale Draft");
        assert_eq!(
            dialogs.with(|host| host.held_state(id)),
            Some(HeldOk::Refused("The document was reverted. Reopen this dialog to continue.".into()))
        );
        dialogs.with(|host| host.cancel_by_id(&ctx, id));
        app.run("ui.layerOptions", json!({"id": layer.0})).unwrap();
        set(&mut app, "name", json!("Fresh Draft"));
        ok(&mut app);
        assert_eq!(app.session.active().unwrap().doc.node(layer).unwrap().display_name(), "Fresh Draft");
    }
}
