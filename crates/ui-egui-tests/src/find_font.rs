use serde_json::json;
use vectorcraft_ui_egui::VectorcraftApp;

mod tests {
    use super::*;

    #[test]
    fn replacement_keeps_only_font_warnings_that_still_apply() {
        let mut app = VectorcraftApp::new(vectorcraft_engine::Session::new(), Default::default());
        app.session.execute("file.new", &json!({"width": 100, "height": 100})).unwrap();
        app.session.execute("text.create", &json!({"x": 10, "y": 40, "text": "Hi", "font": "Missing Family"})).unwrap();
        app.session.execute("text.create", &json!({"x": 10, "y": 70, "text": "Bye", "font": "Missing Family"})).unwrap();
        app.session.execute("object.lock", &json!({})).unwrap();
        app.session.execute("text.create", &json!({"x": 10, "y": 90, "text": "Other", "font": "Inter"})).unwrap();

        let replace = |app: &mut VectorcraftApp, from: &str, from_style: Option<&str>, style: &str| {
            app.run("text.replaceFont", json!({"from": {"family": from, "style": from_style}, "to": {"family": "Source Sans 3", "style": style}}))
                .unwrap()
        };
        let first = replace(&mut app, "Missing Family", Some("Regular"), "Black Wide");
        assert_eq!(first["runs"], 1, "{first}");
        assert_eq!(first["skipped"], 1, "{first}");
        let style_warning = first["warning"].as_str().unwrap().split_once("; ").unwrap().1.to_string();
        assert!(style_warning.contains("Source Sans 3 Black Wide is drawn in Source Sans 3"), "{style_warning}");

        let unrelated = replace(&mut app, "Inter", None, "Regular");
        assert_eq!(unrelated["runs"], 1, "{unrelated}");
        assert!(unrelated.get("warning").is_none(), "{unrelated}");
        assert_eq!(app.ui.status, first["warning"].as_str().unwrap());

        app.run("object.unlockAll", json!({})).unwrap();
        let second = replace(&mut app, "Missing Family", None, "Regular");
        assert_eq!(second["runs"], 1, "{second}");
        assert!(second.get("warning").is_none(), "{second}");
        assert_eq!(app.ui.status, style_warning);

        let third = replace(&mut app, "Source Sans 3", Some("Black Wide"), "Regular");
        assert_eq!(third["runs"], 1, "{third}");
        assert!(third.get("warning").is_none(), "{third}");
        assert_eq!(app.ui.status, "");
    }

    #[test]
    fn a_style_specific_retry_clears_a_family_wide_skipped_warning() {
        let mut app = VectorcraftApp::new(vectorcraft_engine::Session::new(), Default::default());
        app.session.execute("file.new", &json!({"width": 100, "height": 100})).unwrap();
        app.session.execute("text.create", &json!({"x": 10, "y": 40, "text": "Hi", "font": "Missing Family"})).unwrap();
        app.session.execute("text.create", &json!({"x": 10, "y": 70, "text": "Bye", "font": "Missing Family"})).unwrap();
        app.session.execute("object.lock", &json!({})).unwrap();
        let first = app
            .run("text.replaceFont", json!({"from": {"family": "Missing Family"}, "to": {"family": "Source Sans 3", "style": "Regular"}}))
            .unwrap();
        assert_eq!((first["runs"].as_u64(), first["skipped"].as_u64()), (Some(1), Some(1)));
        app.run("object.unlockAll", json!({})).unwrap();
        let second = app
            .run(
                "text.replaceFont",
                json!({"from": {"family": "Missing Family", "style": "Regular"}, "to": {"family": "Source Sans 3", "style": "Regular"}}),
            )
            .unwrap();
        assert_eq!(second["runs"], 1, "{second}");
        assert!(second.get("warning").is_none(), "{second}");
        assert_eq!(app.ui.status, "");
    }

    #[test]
    fn unlocking_skipped_text_clears_its_warning() {
        let mut app = VectorcraftApp::new(vectorcraft_engine::Session::new(), Default::default());
        app.session.execute("file.new", &json!({"width": 100, "height": 100})).unwrap();
        app.session.execute("text.create", &json!({"x": 10, "y": 30, "text": "Other", "font": "Inter"})).unwrap();
        app.session.execute("text.create", &json!({"x": 10, "y": 60, "text": "Locked", "font": "Missing Family"})).unwrap();
        app.session.execute("object.lock", &json!({})).unwrap();
        let first = app.run("text.replaceFont", json!({"from": {"family": "Missing Family"}, "to": {"family": "Source Sans 3"}})).unwrap();
        assert_eq!(first["skipped"], 1);
        app.run("object.unlockAll", json!({})).unwrap();
        assert_eq!(app.ui.status, "");
        let unrelated = app.run("text.replaceFont", json!({"from": {"family": "Inter"}, "to": {"family": "Source Sans 3"}})).unwrap();
        assert_eq!(unrelated["runs"], 1);
        assert_eq!(app.ui.status, "");
    }

    #[test]
    fn a_document_revision_refreshes_the_skip_warning_on_tick() {
        let mut app = VectorcraftApp::new(vectorcraft_engine::Session::new(), Default::default());
        app.session.execute("file.new", &json!({"width": 100, "height": 100})).unwrap();
        app.session.execute("text.create", &json!({"x": 10, "y": 60, "text": "Locked", "font": "Missing Family"})).unwrap();
        app.session.execute("object.lock", &json!({})).unwrap();
        let first = app.run("text.replaceFont", json!({"from": {"family": "Missing Family"}, "to": {"family": "Source Sans 3"}})).unwrap();
        assert_eq!(first["skipped"], 1);
        assert!(!app.ui.status.is_empty());

        app.session.execute("object.unlockAll", &json!({})).unwrap();
        let ctx = crate::testing::ui_context();
        let mut out = ctx.run_ui(egui::RawInput::default(), |ui| app.tick(ui.ctx()));
        out.textures_delta.clear();
        assert_eq!(app.ui.status, "");
    }

    #[test]
    fn a_selection_only_retry_ignores_unselected_text_in_the_same_font() {
        let mut app = VectorcraftApp::new(vectorcraft_engine::Session::new(), Default::default());
        app.session.execute("file.new", &json!({"width": 100, "height": 100})).unwrap();
        app.session.execute("text.create", &json!({"x": 10, "y": 40, "text": "Outside", "font": "Missing Family"})).unwrap();
        let selected = app.session.execute("text.create", &json!({"x": 10, "y": 70, "text": "Selected", "font": "Missing Family"})).unwrap()["id"]
            .as_u64()
            .unwrap();
        app.session.execute("object.lock", &json!({})).unwrap();
        app.session.active_mut().unwrap().selection.objects = vec![vectorcraft_doc::NodeId(selected)];
        let params = json!({"from": {"family": "Missing Family"}, "to": {"family": "Source Sans 3"}, "selectionOnly": true});
        let first = app.run("text.replaceFont", params.clone()).unwrap();
        assert_eq!((first["runs"].as_u64(), first["skipped"].as_u64()), (Some(0), Some(1)));
        app.run("object.unlockAll", json!({})).unwrap();
        app.session.active_mut().unwrap().selection.objects = vec![vectorcraft_doc::NodeId(selected)];
        let second = app.run("text.replaceFont", params).unwrap();
        assert_eq!(second["runs"], 1, "{second}");
        assert!(second.get("warning").is_none(), "{second}");
        assert_eq!(app.ui.status, "");
        assert!(app.session.execute("text.fonts", &json!({})).unwrap().as_array().unwrap().iter().any(|font| font["family"] == "Missing Family"));
    }

    #[test]
    fn a_changed_selection_keeps_the_original_warning_scope() {
        let mut app = VectorcraftApp::new(vectorcraft_engine::Session::new(), Default::default());
        app.session.execute("file.new", &json!({"width": 100, "height": 100})).unwrap();
        app.session.execute("text.create", &json!({"x": 10, "y": 30, "text": "Outside", "font": "Missing Family"})).unwrap();
        let added = app.session.execute("text.create", &json!({"x": 10, "y": 60, "text": "Added", "font": "Missing Family"})).unwrap()["id"]
            .as_u64()
            .unwrap();
        let skipped = app.session.execute("text.create", &json!({"x": 10, "y": 90, "text": "Locked", "font": "Missing Family"})).unwrap()["id"]
            .as_u64()
            .unwrap();
        app.session.execute("object.lock", &json!({})).unwrap();
        app.session.active_mut().unwrap().selection.objects = vec![vectorcraft_doc::NodeId(skipped)];
        let params = json!({"from": {"family": "Missing Family"}, "to": {"family": "Source Sans 3"}, "selectionOnly": true});
        let first = app.run("text.replaceFont", params.clone()).unwrap();
        assert_eq!(first["skipped"], 1, "{first}");
        app.run("object.unlockAll", json!({})).unwrap();
        app.session.active_mut().unwrap().selection.objects = vec![vectorcraft_doc::NodeId(skipped), vectorcraft_doc::NodeId(added)];
        let second = app.run("text.replaceFont", params).unwrap();
        assert_eq!(second["runs"], 2, "{second}");
        assert!(second.get("warning").is_none(), "{second}");
        assert_eq!(app.ui.status, "");
        assert!(app.session.execute("text.fonts", &json!({})).unwrap().as_array().unwrap().iter().any(|font| font["family"] == "Missing Family"));
    }

    #[test]
    fn changing_selection_does_not_clear_a_skipped_font_warning() {
        let mut app = VectorcraftApp::new(vectorcraft_engine::Session::new(), Default::default());
        app.session.execute("file.new", &json!({"width": 100, "height": 100})).unwrap();
        let selected = app.session.execute("text.create", &json!({"x": 10, "y": 40, "text": "Locked", "font": "Missing Family"})).unwrap()["id"]
            .as_u64()
            .unwrap();
        app.session.execute("object.lock", &json!({})).unwrap();
        app.session.active_mut().unwrap().selection.objects = vec![vectorcraft_doc::NodeId(selected)];
        let first = app
            .run("text.replaceFont", json!({"from": {"family": "Missing Family"}, "to": {"family": "Source Sans 3"}, "selectionOnly": true}))
            .unwrap();
        assert_eq!(first["skipped"], 1, "{first}");
        let warning = app.ui.status.clone();
        app.session.execute("text.create", &json!({"x": 10, "y": 70, "text": "Other", "font": "Inter"})).unwrap();
        let unrelated =
            app.run("text.replaceFont", json!({"from": {"family": "Inter"}, "to": {"family": "Source Sans 3"}, "selectionOnly": true})).unwrap();
        assert_eq!(unrelated["runs"], 1, "{unrelated}");
        assert!(unrelated.get("warning").is_none(), "{unrelated}");
        assert_eq!(app.ui.status, warning);
        app.run("object.unlockAll", json!({})).unwrap();
        let retry = app.run("text.replaceFont", json!({"from": {"family": "Missing Family"}, "to": {"family": "Source Sans 3"}})).unwrap();
        assert_eq!(retry["runs"], 1, "{retry}");
        assert!(retry.get("warning").is_none(), "{retry}");
        assert_eq!(app.ui.status, "");
    }

    #[test]
    fn replacing_a_font_in_another_document_keeps_the_original_warning() {
        let mut app = VectorcraftApp::new(vectorcraft_engine::Session::new(), Default::default());
        app.session.execute("file.new", &json!({"width": 100, "height": 100})).unwrap();
        app.session.execute("text.create", &json!({"x": 10, "y": 40, "text": "Locked", "font": "Missing Family"})).unwrap();
        app.session.execute("object.lock", &json!({})).unwrap();
        let first = app.run("text.replaceFont", json!({"from": {"family": "Missing Family"}, "to": {"family": "Source Sans 3"}})).unwrap();
        assert_eq!(first["skipped"], 1, "{first}");
        let warning = app.ui.status.clone();
        let original_uid = app.session.active().unwrap().uid;

        app.session.execute("file.new", &json!({"width": 100, "height": 100})).unwrap();
        app.session.execute("text.create", &json!({"x": 10, "y": 40, "text": "Other", "font": "Inter"})).unwrap();
        let second = app.run("text.replaceFont", json!({"from": {"family": "Inter"}, "to": {"family": "Source Sans 3"}})).unwrap();
        assert_eq!(second["runs"], 1, "{second}");
        assert_eq!(app.ui.status, warning);
        app.session.set_active(0);
        assert_eq!(app.session.active().unwrap().uid, original_uid);
        assert_eq!(app.ui.status, warning);
    }

    #[test]
    fn a_comma_in_a_substituted_style_keeps_its_warning() {
        let mut app = VectorcraftApp::new(vectorcraft_engine::Session::new(), Default::default());
        app.session.execute("file.new", &json!({"width": 100, "height": 100})).unwrap();
        app.session.execute("text.create", &json!({"x": 10, "y": 40, "text": "Hi", "font": "Missing Family"})).unwrap();
        app.session.execute("text.create", &json!({"x": 10, "y": 70, "text": "Other", "font": "Inter"})).unwrap();
        let first = app
            .run("text.replaceFont", json!({"from": {"family": "Missing Family"}, "to": {"family": "Source Sans 3", "style": "Black, Wide"}}))
            .unwrap();
        let warning = first["warning"].as_str().unwrap().to_string();
        assert!(warning.contains("Black, Wide"), "{warning}");
        let unrelated = app.run("text.replaceFont", json!({"from": {"family": "Inter"}, "to": {"family": "Source Serif 4"}})).unwrap();
        assert_eq!(unrelated["runs"], 1, "{unrelated}");
        assert!(unrelated.get("warning").is_none(), "{unrelated}");
        assert_eq!(app.ui.status, warning);
    }

    #[test]
    fn an_unrelated_substituted_style_does_not_keep_a_resolved_warning() {
        let mut app = VectorcraftApp::new(vectorcraft_engine::Session::new(), Default::default());
        app.session.execute("file.new", &json!({"width": 100, "height": 100})).unwrap();
        app.session.execute("text.create", &json!({"x": 10, "y": 40, "text": "Hi", "font": "Missing Family"})).unwrap();
        app.session.execute("text.create", &json!({"x": 10, "y": 70, "text": "Other", "font": "Inter"})).unwrap();
        app.run("text.replaceFont", json!({"from": {"family": "Inter"}, "to": {"family": "Source Sans 3", "style": "Narrow"}})).unwrap();
        let first = app
            .run("text.replaceFont", json!({"from": {"family": "Missing Family"}, "to": {"family": "Source Sans 3", "style": "Black, Wide"}}))
            .unwrap();
        assert!(first["warning"].as_str().is_some_and(|warning| warning.contains("Black, Wide")), "{first}");
        let resolved = app
            .run(
                "text.replaceFont",
                json!({"from": {"family": "Source Sans 3", "style": "Black, Wide"}, "to": {"family": "Inter", "style": "Regular"}}),
            )
            .unwrap();
        assert!(resolved.get("warning").is_none(), "{resolved}");
        assert_eq!(app.ui.status, "");
    }

    /// The catalog's closest style is the face a style-less request resolves to, and finding it reads
    /// no font file.
    #[test]
    fn the_closest_style_is_the_face_a_style_less_request_gets() {
        let db = vectorcraft_text::FontDb::global();
        for family in ["Source Sans 3", "Inter"] {
            let closest = db.closest_style(family).unwrap_or_else(|| panic!("{family} is installed"));
            let face = db.face(family, "").unwrap_or_else(|| panic!("{family} resolves"));
            assert_eq!(closest, face.style, "{family}");
        }
    }
}
