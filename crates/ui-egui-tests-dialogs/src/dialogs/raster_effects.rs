mod tests {
    use craft::ui::dialog::{DialogId, StackDialog};
    use craft::ui::patterns::form_dialogs::HostedParamDialog;
    use serde_json::json;
    use vectorcraft_engine::Session;
    use vectorcraft_ui_egui::testing::steps::AppSteps;

    use crate::VectorcraftApp;

    include!("../../../ui-egui/src/tests/support/dialogs/raster_effects/tests.rs");

    fn pump(app: &mut VectorcraftApp) {
        let ctx = app.ui_ctx().clone().unwrap();
        crate::dialogs::host::pump(app, &ctx);
    }

    /// The text of field `key` of the open dialog `id`.
    fn text(app: &VectorcraftApp, id: DialogId, key: &str) -> Option<String> {
        app.dialogs().unwrap().with(|h| h.get_by_id::<HostedParamDialog>(id).and_then(|d| d.fields().text(key).map(str::to_string)))
    }

    fn set(app: &mut VectorcraftApp, dialog: Option<&str>, field: &str, value: serde_json::Value) {
        let mut params = json!({"field": field, "value": value});
        if let Some(dialog) = dialog {
            params["dialog"] = json!(dialog);
        }
        // A control channel method, not an engine command.
        let ctx = app.ui_ctx().clone().unwrap();
        let (req, _) = craft::automation::ControlRequest::new("ui.dialog.set", params);
        let craft::automation::Reply::Done(r) = crate::control::handle(app, &ctx, &req) else { panic!("ui.dialog.set answers at once") };
        assert_eq!(r["ok"], true, "{field}: {r}");
    }

    /// OK as the button does it, the pump that answers the held OK, and the close the accepted answer waits for.
    fn ok(app: &mut VectorcraftApp, id: DialogId) {
        let ctx = app.ui_ctx().clone().unwrap();
        app.dialogs().unwrap().with(|h| h.confirm_by_id(&ctx, id));
        pump(app);
        app.dialogs().unwrap().with(|h| h.confirm_by_id(&ctx, id));
        pump(app);
    }

    #[test]
    fn raster_effects_settings_draw_and_ok_is_one_undo_step() {
        let mut app = app();
        crate::menus::invoke(&mut app, "document.rasterEffectsSettings", json!({}));
        let id = app.dialogs().unwrap().with(|h| h.get::<HostedParamDialog>().map(StackDialog::id)).unwrap();
        assert_eq!(text(&app, id, "colorModel").as_deref(), Some("rgb"));
        // `ui.dialog.set` names the dialog by the id `ui.inspect` lists.
        let listed = id.value().to_string();
        for (k, v) in
            [("resolutionPreset", json!("300")), ("background", json!("white")), ("addAround", json!(36)), ("colorModel", json!("grayscale"))]
        {
            set(&mut app, Some(&listed), k, v);
        }
        // Other resolutions show their own field.
        set(&mut app, Some(&listed), "resolutionPreset", json!("other"));
        set(&mut app, Some(&listed), "resolution", json!(200));
        ok(&mut app, id);
        assert!(app.dialogs().unwrap().with(|h| h.get_by_id::<HostedParamDialog>(id).is_none()), "OK closes the dialog");
        let st = app.session.active().unwrap();
        let r = &st.doc.raster_effects;
        assert_eq!((st.doc.raster_effects_ppi, r.add_around, r.background), (200.0, 36.0, vectorcraft_doc::Background::White));
        assert_eq!(r.color_model, vectorcraft_doc::RasterColorModel::Grayscale);
        assert_eq!(st.history.undo.len(), 1);
        // Rasterize… starts from these settings.
        app.run("shape.rectangle", json!({"x": 10, "y": 10, "width": 20, "height": 20})).unwrap();
        crate::menus::invoke(&mut app, "object.rasterize", json!({}));
        let rasterize = crate::tests::picks::open_dialogs(&app).pop().expect("Rasterize… is open");
        let fields = rasterize.fields.unwrap_or_default();
        assert_eq!((fields["ppi"].as_f64(), fields["background"].as_str(), fields["addAround"].as_f64()), (Some(200.0), Some("white"), Some(36.0)));
        ok(&mut app, rasterize.id);
        let st = app.session.active().unwrap();
        assert!(st.selection.objects.iter().any(|id| matches!(st.doc.node(*id).map(|n| &n.kind), Some(vectorcraft_doc::NodeKind::Image(_)))));
    }

    #[test]
    fn rasterize_effect_dialog_previews_and_ok_applies_its_options_as_one_undo_step() {
        let mut app = app();
        let id = app.run("shape.rectangle", json!({"x": 10, "y": 10, "width": 20, "height": 20})).unwrap()["id"].as_u64().unwrap();
        let steps = app.session.active().unwrap().history.undo.len();
        crate::menus::invoke(&mut app, "effect.dialog", json!({"effect": "rasterize"}));
        let dialog = app.effect_dialog_id().unwrap();
        assert_eq!(text(&app, dialog, "resolutionPreset").as_deref(), Some("document"));
        pump(&mut app);
        assert!(app.session.in_interaction(), "previews");
        set(&mut app, None, "resolutionPreset", json!("other"));
        for (k, v) in [("resolution", json!(200)), ("background", json!("white")), ("antiAlias", json!("none"))] {
            set(&mut app, None, k, v);
        }
        pump(&mut app);
        ok(&mut app, dialog);
        let st = app.session.active().unwrap();
        let n = st.doc.node(vectorcraft_doc::NodeId(id)).unwrap();
        let (e, p) = (&n.appearance.effects[0], &n.appearance.effects[0].params);
        assert_eq!((e.id.as_str(), &p["resolution"], &p["background"], &p["antiAlias"]), ("rasterize", &json!(200), &json!("white"), &json!("none")));
        assert_eq!(p["useDocumentResolution"], json!(false));
        assert!(p.get("resolutionPreset").is_none());
        assert!(matches!(n.kind, vectorcraft_doc::NodeKind::Path { .. }), "the rectangle stays a path");
        assert_eq!(st.history.undo.len(), steps + 1);
    }
}
