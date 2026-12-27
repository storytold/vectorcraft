use craft::ui::patterns::form_dialogs::{DialogFields, HostedParamDialog};
use serde_json::{Value, json};
use vectorcraft_ui_egui::VectorcraftApp;

pub(crate) use vectorcraft_ui_egui::dialogs::expand::*;

mod tests {
    use super::*;
    use craft::ui::dialog::{DialogHost, DialogId, HeldOk, StackDialog as _, dialog_id};
    use vectorcraft_engine::Session;
    use vectorcraft_engine::doc::NodeKind;
    use vectorcraft_ui_egui::testing::steps::AppSteps;

    include!("../../../ui-egui/src/tests/support/dialogs/expand/tests.rs");

    #[test]
    fn actual_fill_and_stroke_choices_leave_those_paints_unexpanded() {
        use crate::tests::panel_harness::Panel;
        use craft::ui::contract::Role;

        let mut app = app();
        gradient_rectangle(&mut app);
        app.run("paint.setStroke", json!({"color": "#000000"})).unwrap();
        let undo = app.session.active().unwrap().history.undo.len();
        let mut panel = Panel::new(app, crate::tests::picks::dialogs);
        panel.room(egui::vec2(800.0, 600.0));
        panel.app().run("ui.expandDialog", json!({})).unwrap();
        panel.click_role("Fill", Role::CHECK_BOX);
        panel.click_role("Stroke", Role::CHECK_BOX);
        let edited = fields(&panel.app());
        assert_eq!((edited.bool("fill"), edited.bool("stroke")), (Some(false), Some(false)));
        assert_eq!(edited.bool("__canGradient"), Some(false));
        assert!(!panel.enabled("Gradient Mesh"));
        assert!(!panel.enabled("Objects"));
        panel.click("OK");
        assert!(!is_open(&panel.app()));
        let app = panel.app();
        let state = app.session.active().unwrap();
        let node = state.doc.node(state.selection.objects[0]).unwrap();
        assert!(matches!(node.kind, NodeKind::Path { .. }), "the object remains one path");
        assert!(matches!(node.appearance.fill_paint(), vectorcraft_color::Paint::Gradient(_)), "unticked Fill keeps its gradient");
        assert!(!node.appearance.stroke_paint().is_none(), "unticked Stroke keeps its stroke");
        assert_eq!(state.history.undo.len(), undo + 1);
    }

    #[test]
    fn actual_gradient_controls_apply_and_remember_the_typed_object_count() {
        use crate::tests::panel_harness::Panel;
        use craft::ui::contract::Role;

        let mut app = app();
        gradient_rectangle(&mut app);
        let original = app.session.active().unwrap().doc.clone();
        let undo = app.session.active().unwrap().history.undo.len();
        let mut panel = Panel::new(app, crate::tests::picks::dialogs);
        panel.room(egui::vec2(800.0, 600.0));
        panel.app().run("ui.expandDialog", json!({})).unwrap();
        panel.click_role("Gradient Mesh", Role::RADIO_BUTTON);
        assert_eq!(fields(&panel.app()).text("gradient"), Some("mesh"));
        assert!(!panel.enabled("Objects"));
        let specify = if panel.shows("Specify") { "Specify" } else { "Specify:" };
        panel.click_role(specify, Role::RADIO_BUTTON);
        assert!(panel.enabled("Objects"));
        panel.click_role("Objects", Role::SPIN_BUTTON);
        panel.key(egui::Key::A, egui::Modifiers::COMMAND);
        panel.type_text("4");
        panel.key(egui::Key::Tab, egui::Modifiers::NONE);
        assert_eq!(fields(&panel.app()).number("steps"), Some(4.0));
        panel.click("OK");
        assert!(!is_open(&panel.app()));
        {
            let app = panel.app();
            let state = app.session.active().unwrap();
            let node = state.doc.node(state.selection.objects[0]).unwrap();
            let NodeKind::Group { children, clip: true } = &node.kind else { panic!("a gradient clip group") };
            assert_eq!(children.iter().filter(|child| matches!(child.kind, NodeKind::Path { clipping: false, .. })).count(), 4);
            assert_eq!(state.history.undo.len(), undo + 1);
        }
        panel.app().run("edit.undo", json!({})).unwrap();
        panel.app().run("ui.expandDialog", json!({})).unwrap();
        panel.frame();
        assert_eq!(fields(&panel.app()).number("steps"), Some(4.0), "a successful real edit is remembered");
        panel.click("Cancel");
        assert_eq!(panel.app().session.active().unwrap().doc, original);
    }

    #[test]
    fn expand_keeps_its_draft_when_another_drawing_is_active() {
        let mut app = app();
        gradient_rectangle(&mut app);
        open(&mut app).unwrap();
        set(&app, "gradient", json!("mesh")).unwrap();
        gradient_rectangle(&mut app);
        let undo = app.session.active().unwrap().history.undo.len();
        let before = app.session.active().unwrap().doc.clone();
        assert!(matches!(press_ok(&mut app), Some(HeldOk::Refused(reason)) if reason.as_str().contains("original drawing")));
        assert_eq!(app.session.active().unwrap().history.undo.len(), undo);
        assert!(std::sync::Arc::ptr_eq(&app.session.active().unwrap().doc, &before));
        assert_eq!(fields(&app).text("gradient"), Some("mesh"));
        app.run("document.activate", json!({"index": 0})).unwrap();
        ok_and_close(&mut app);
        assert!(expanded_to_a_mesh(&app));
    }

    #[test]
    fn expand_is_dimmed_for_two_fills_but_not_for_a_plain_rectangle() {
        let mut app = app();
        app.run("file.new", json!({"width": 200, "height": 200})).unwrap();
        app.run("shape.rectangle", json!({"x": 20, "y": 20, "width": 100, "height": 60})).unwrap();
        assert!(crate::menus::enabled(&app, "ui.expandDialog"), "a basic appearance");
        app.run("appearance.addFill", json!({})).unwrap();
        assert!(!crate::menus::enabled(&app, "ui.expandDialog"), "two fills");
        // Nothing selected: dimmed as before.
        app.run("select.none", json!({})).unwrap();
        assert!(!crate::menus::enabled(&app, "ui.expandDialog"));
    }

    /// A closed path with a solid fill and no stroke is selected: none of Expand's options has anything to expand.
    fn plain_path(app: &mut VectorcraftApp) -> u64 {
        app.run("path.create", json!({"d": "M 20 20 L 120 20 L 120 80 Z"})).unwrap();
        app.run("paint.setFill", json!({"color": "#ff0000"})).unwrap();
        app.run("paint.setStroke", json!({"none": true})).unwrap();
        selected(app)
    }

    /// Expand… on the plain path that Expand made of a live rectangle is dimmed, and its shortcut, the palette and
    /// `ui.expandDialog` refuse with `object.expand`'s own reason instead of opening a dialog with every option
    /// disabled (#11253).
    #[test]
    fn expand_is_dimmed_when_the_selection_has_nothing_to_expand() {
        use vectorcraft_engine::cmd::expand::NOTHING_TO_EXPAND;
        let mut app = app();
        app.run("file.new", json!({"width": 200, "height": 200})).unwrap();
        app.run("shape.rectangle", json!({"x": 20, "y": 20, "width": 100, "height": 60})).unwrap();
        app.run("paint.setFill", json!({"color": "#ff0000"})).unwrap();
        app.run("paint.setStroke", json!({"none": true})).unwrap();
        assert!(crate::menus::enabled(&app, "ui.expandDialog"), "a live rectangle");
        app.run("object.expand", json!({})).unwrap();
        assert!(!crate::menus::enabled(&app, "ui.expandDialog"), "the plain path Expand made of it");
        let before = app.session.doc().unwrap().doc.clone();
        crate::menus::invoke(&mut app, "object.expand", json!({}));
        assert!(!app.any_dialog_open());
        assert_eq!(app.ui.status, NOTHING_TO_EXPAND);
        assert_eq!(app.run("ui.expandDialog", json!({})).unwrap_err(), NOTHING_TO_EXPAND);
        assert_eq!(app.run("ui.expandDialog", json!({"immediate": true})).unwrap_err(), NOTHING_TO_EXPAND);
        // The command run directly keeps its error.
        assert_eq!(app.run("object.expand", json!({})).unwrap_err(), NOTHING_TO_EXPAND);
        assert_eq!(app.session.doc().unwrap().doc, before, "the path is left as it was");
        // A stroke or a gradient fill gives Stroke or Fill something to expand.
        app.run("paint.setStroke", json!({"color": "#000000"})).unwrap();
        assert!(crate::menus::enabled(&app, "ui.expandDialog"), "a stroked path");
        app.run("paint.setStroke", json!({"none": true})).unwrap();
        app.run("paint.setFill", json!({"gradient": {"kind": "linear"}})).unwrap();
        assert!(crate::menus::enabled(&app, "ui.expandDialog"), "a gradient fill");
    }

    /// One selected object with something to expand keeps Expand… available beside a plain path; type and a symbol
    /// instance have something for Object.
    #[test]
    fn expand_is_available_when_one_selected_object_has_something_to_expand() {
        let mut app = app();
        app.run("file.new", json!({"width": 200, "height": 200})).unwrap();
        let path = plain_path(&mut app);
        assert!(!crate::menus::enabled(&app, "ui.expandDialog"), "the plain path alone");
        app.run("text.create", json!({"x": 20, "y": 150, "text": "Type"})).unwrap();
        let text = selected(&app);
        assert!(crate::menus::enabled(&app, "ui.expandDialog"), "type");
        app.run("select.set", json!({"ids": [path, text]})).unwrap();
        assert!(crate::menus::enabled(&app, "ui.expandDialog"), "the plain path and type");
        app.run("select.set", json!({"ids": [path]})).unwrap();
        app.run("symbol.new", json!({"name": "Plain"})).unwrap();
        assert!(crate::menus::enabled(&app, "ui.expandDialog"), "a symbol instance of the plain path");
    }

    /// A gradient mesh keeps Expand… available, its Object option is enabled, and OK turns the mesh into a group of
    /// filled pieces.
    #[test]
    fn expand_is_available_for_a_gradient_mesh_and_object_expands_it() {
        let mut app = app();
        app.run("file.new", json!({"width": 200, "height": 200})).unwrap();
        let mesh = plain_path(&mut app);
        app.run("object.mesh.create", json!({"rows": 2, "cols": 2})).unwrap();
        assert!(crate::menus::enabled(&app, "ui.expandDialog"), "a gradient mesh");
        crate::menus::invoke(&mut app, "object.expand", json!({}));
        assert_eq!(fields(&app).bool("__canObject"), Some(true), "Object has the mesh to expand");
        ok_and_close(&mut app);
        let n = app.session.doc().unwrap().doc.node(vectorcraft_engine::doc::NodeId(mesh)).cloned().expect("the mesh's id stays");
        let NodeKind::Group { children, .. } = &n.kind else { panic!("a group of pieces: {:?}", n.kind) };
        assert!(!children.is_empty() && children.iter().all(|c| matches!(c.kind, NodeKind::Path { .. })), "filled pieces");
    }

    /// The Expand dialog's enabled-state fields in docs/control-protocol.md.
    const CONTROL_EXPAND: [&str; 3] = [
        "`__canObject`, `__canFill` and `__canStroke` say which of them is enabled",
        "`__canGradient` says whether `gradient` is enabled",
        "`__canSteps` says whether `steps` is, which also needs `gradient: \"objects\"`",
    ];

    /// The fields that say which Expand options are enabled, as docs/control-protocol.md names them and `ui.inspect`
    /// lists them, follow the selection and the `gradient` set through the control channel.
    #[test]
    fn the_documented_can_fields_say_which_options_are_enabled() {
        crate::testing::assert_documented("docs/control-protocol.md", include_str!("../../../../docs/control-protocol.md"), &CONTROL_EXPAND);
        let mut app = app();
        gradient_rectangle(&mut app);
        app.run("ui.expandDialog", json!({})).unwrap();
        let listed = |app: &VectorcraftApp| {
            let top = crate::control::inspect(app, &ctx(app))["dialogs"].as_array().and_then(|d| d.last().cloned()).expect("Expand is listed");
            top["fields"].clone()
        };
        let f = listed(&app);
        let can = |f: &Value| {
            (f["__canObject"].clone(), f["__canFill"].clone(), f["__canStroke"].clone(), f["__canGradient"].clone(), f["__canSteps"].clone())
        };
        assert_eq!(can(&f), (json!(true), json!(true), json!(false), json!(true), json!(true)), "a gradient fill and no stroke: {f}");
        let r = crate::testing::control_reply(&mut app, "ui.dialog.set", json!({"field": "gradient", "value": "mesh"}));
        assert_eq!(r["ok"], true, "{r}");
        // The dialog works its enabled states out when it draws.
        let window = ctx(&app);
        crate::testing::app_frame(&mut app, &window, egui::RawInput::default());
        let f = listed(&app);
        assert_eq!(can(&f), (json!(true), json!(true), json!(false), json!(true), json!(false)), "a mesh takes no object count: {f}");
        let field = "__canSteps";
        let r = crate::testing::control_reply(&mut app, "ui.dialog.set", json!({"field": field, "value": true}));
        assert_eq!(r["ok"], false, "the enabled states are not set through `ui.dialog.set`: {r}");
        assert_eq!(r["error"], format!("unknown field `{field}`"), "{r}");
        let r = crate::testing::control_reply(&mut app, "ui.dialog.cancel", json!({}));
        assert_eq!(r["ok"], true, "{r}");
    }

    #[test]
    fn alt_expands_at_once_with_the_choices_ok_last_expanded_with() {
        let mut app = app();
        gradient_rectangle(&mut app);
        choose_expand(&mut app, false);
        set(&app, "gradient", json!("mesh")).unwrap();
        ok_and_close(&mut app);
        app.run("edit.undo", json!({})).unwrap();
        let undo = app.session.doc().unwrap().history.undo.len();
        choose_expand(&mut app, true);
        assert!(!is_open(&app), "no dialog");
        assert_eq!(app.session.doc().unwrap().history.undo.len(), undo + 1, "one undo step");
        assert!(expanded_to_a_mesh(&app), "the kept Gradient Mesh choice");
    }

    #[test]
    fn expand_approval_does_not_expand_artwork_restored_by_revert() {
        let mut app = app();
        gradient_rectangle(&mut app);
        let rectangle = app.session.active().unwrap().selection.objects[0];
        let dir = vectorcraft_testkit::TempDir::new("expand-revert");
        app.services.read = Some(Box::new(|path| std::fs::read(path).map_err(|e| e.to_string())));
        app.services.write = Some(Box::new(|path, bytes| std::fs::write(path, bytes).map_err(|e| e.to_string())));
        app.run("file.saveAs", json!({"path": dir.join("Art.vectorcraft")})).unwrap();
        app.run("object.move", json!({"dx": 10, "dy": 0})).unwrap();
        open(&mut app).unwrap();
        set(&app, "gradient", json!("mesh")).unwrap();

        app.run("file.revert", json!({"confirmed": true})).unwrap();
        app.run("select.set", json!({"ids": [rectangle.0]})).unwrap();
        let restored = app.session.active().unwrap().doc.clone();
        assert!(matches!(press_ok(&mut app), Some(HeldOk::Refused(_))));
        assert_eq!(app.session.active().unwrap().doc, restored);

        close(&app);
        open(&mut app).unwrap();
        set(&app, "gradient", json!("mesh")).unwrap();
        ok_and_close(&mut app);
        let st = app.session.active().unwrap();
        let art = st.doc.node(st.selection.objects[0]).unwrap();
        let NodeKind::Group { children, clip: true } = &art.kind else { panic!("expected a clip group") };
        assert!(matches!(children[1].kind, NodeKind::Mesh(_)));
    }
}
