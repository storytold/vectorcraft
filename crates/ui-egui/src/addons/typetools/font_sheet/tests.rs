use craft::ui::contract::Role;
use craft::ui::patterns::form_dialogs::{DialogFields, FieldValue};
use serde_json::json;

use crate::VectorcraftApp;
use crate::tests::panel_harness::Panel;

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
