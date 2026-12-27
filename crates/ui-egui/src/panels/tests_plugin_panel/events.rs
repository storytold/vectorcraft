use super::*;

const EDITING: &str = "test.ui.content_editing";

fn draw_editing(app: &mut VectorcraftApp, ui: &mut egui::Ui) {
    plugin_panel::tidy(app);
    plugin_panel::show(app, ui, &plugin_panel::panel_id(EDITING));
}

#[test]
fn document_panel_waits_for_text_edit_and_refreshes_after_manual_commands() {
    let mut app = app_with_rect();
    let manifest = tpl::panel(EDITING, ALLOWLIST, r#"["document"]"#);
    put(
        &mut app,
        tpl::when_given_else(
            &manifest,
            tpl::Given::Input,
            r#""type":"click""#,
            r#"{"panel":{"items":[]},"commands":[{"command":"shape.rectangle","params":{"x":20,"y":20,"width":10,"height":10}}]}"#,
            r#"{"panel":{"items":[{"type":"string","id":"name","label":"Name"}]}}"#,
        ),
    );
    app.run("window.pluginPanel", json!({"id": EDITING})).unwrap();
    let mut panel = Panel::new(app, draw_editing);
    panel.click_role("Name", craft::ui::contract::Role::TEXT_INPUT);
    panel.type_text("Draft");
    panel.app().run("object.move", json!({"dx": 5, "dy": 0})).unwrap();
    panel.advance(1.0);
    assert_eq!(events(&mut panel), 0);
    let before = panel.app().run_count;
    panel.key(egui::Key::Enter, egui::Modifiers::NONE);
    panel.frame();
    assert_eq!(panel.app().run_count - before, 1, "manual change saw the new content");
    panel.ctx().memory_mut(egui::Memory::stop_text_input);
    panel.advance(1.0);
    assert_eq!(events(&mut panel), 0);

    plugin_panel::send_all(&mut panel.app(), EDITING, vec![json!({"type":"click","target":"add"})]);
    assert_eq!(events(&mut panel), 1, "manual command changed content after its input was captured");
    panel.frame();
    assert!(panel.shows("Name"));
    panel.advance(1.0);
    assert_eq!(events(&mut panel), 0);
}
