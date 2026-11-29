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
