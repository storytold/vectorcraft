use super::*;

const CONTENT: &str = "test.ui.content_events";

fn draw(app: &mut VectorcraftApp, ui: &mut egui::Ui) {
    plugin_panel::tidy(app);
    plugin_panel::show(app, ui, &plugin_panel::panel_id(CONTENT));
}

#[test]
fn document_panel_refreshes_edits_and_preserves_pending_selection() {
    let mut app = app_with_rect();
    let manifest = tpl::panel(CONTENT, ALLOWLIST, r#"["selection","document"]"#);
    // Different visible answers prove which event reached the installed Wasm module.
    put(
        &mut app,
        tpl::when_given_else(
            &manifest,
            tpl::Given::Input,
            r#""type":"document""#,
            r#"{"panel":{"items":[{"type":"text","text":"Content"}]}}"#,
            r#"{"panel":{"items":[{"type":"text","text":"Other event"}]}}"#,
        ),
    );
    app.run("window.pluginPanel", json!({"id": CONTENT})).unwrap();
    let mut panel = Panel::new(app, draw);
    assert_eq!(events(&mut panel), 0);
    panel.app().run("object.move", json!({"dx": 5, "dy": 0})).unwrap();
    assert_eq!(events(&mut panel), 1);
    panel.frame();
    assert!(panel.shows("Content"));

    panel.app().run("object.move", json!({"dx": 5, "dy": 0})).unwrap();
    panel.app().run("select.none", json!({})).unwrap();
    assert_eq!(events(&mut panel), 0, "shared budget");
    panel.advance(0.3);
    assert_eq!(events(&mut panel), 1);
    panel.frame();
    assert!(panel.shows("Other event"));
    panel.advance(0.3);
    assert_eq!(events(&mut panel), 1, "content event still pending");
    panel.frame();
    assert!(panel.shows("Content"));
    panel.advance(1.0);
    assert_eq!(events(&mut panel), 0);
}

const SWITCH: &str = "test.ui.content_switch";

fn draw_switch(app: &mut VectorcraftApp, ui: &mut egui::Ui) {
    plugin_panel::tidy(app);
    plugin_panel::show(app, ui, &plugin_panel::panel_id(SWITCH));
}

#[test]
fn document_panel_defers_preview_and_refreshes_document_switches() {
    let mut app = app_with_rect();
    put(&mut app, tpl::returning(&tpl::panel(SWITCH, ALLOWLIST, r#"["document"]"#), r#"{"panel":{}}"#));
    app.run("window.pluginPanel", json!({"id": SWITCH})).unwrap();
    let mut panel = Panel::new(app, draw_switch);
    for commit in [false, true] {
        panel.app().session.begin_interaction("Move").unwrap();
        panel.app().session.preview("object.move", &json!({"dx": 5, "dy": 0})).unwrap();
        panel.advance(1.0);
        assert_eq!(events(&mut panel), 0);
        if commit {
            panel.app().session.commit_interaction().unwrap();
        } else {
            panel.app().session.cancel_interaction().unwrap();
        }
        assert_eq!(events(&mut panel), u64::from(commit));
    }
    panel.app().run("select.none", json!({})).unwrap();
    panel.advance(1.0);
    assert_eq!(events(&mut panel), 0, "selection alone");
    assert!(panel.app().session.close_document(0));
    assert_eq!(events(&mut panel), 1, "no document");
    panel.advance(1.0);
    assert_eq!(events(&mut panel), 0);
    panel.app().run("file.new", json!({"width": 200, "height": 200})).unwrap();
    assert_eq!(events(&mut panel), 1, "new active document");
    panel.advance(1.0);
    panel.app().run("file.new", json!({"width": 200, "height": 200})).unwrap();
    assert_eq!(events(&mut panel), 1, "switch to a different open document");
    panel.advance(1.0);
    assert!(panel.app().session.set_active(0));
    assert_eq!(events(&mut panel), 1, "switch back");
}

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

const REFUSAL: &str = "test.ui.content_refusal";

fn draw_refusal(app: &mut VectorcraftApp, ui: &mut egui::Ui) {
    plugin_panel::tidy(app);
    plugin_panel::show(app, ui, &plugin_panel::panel_id(REFUSAL));
}

#[test]
fn document_panel_keeps_last_answer_on_refusal_without_retrying() {
    let mut app = app_with_rect();
    let manifest = tpl::panel(REFUSAL, ALLOWLIST, r#"["document"]"#);
    put(
        &mut app,
        tpl::when_given_else(
            &manifest,
            tpl::Given::Input,
            r#""type":"document""#,
            r#"{"panel":{"items":[{"type":"text","text":"Rejected"}]},"state":"rejected","commands":[{"command":"select.all"}]}"#,
            r#"{"panel":{"items":[{"type":"text","text":"Ready"}]},"state":"ready"}"#,
        ),
    );
    app.run("window.pluginPanel", json!({"id": REFUSAL})).unwrap();
    let mut panel = Panel::new(app, draw_refusal);
    panel.app().run("object.move", json!({"dx": 5, "dy": 0})).unwrap();
    assert_eq!(events(&mut panel), 1);
    panel.frame();
    assert!(panel.shows("Ready"));
    assert!(!panel.shows("Rejected"));
    assert!(panel.app().ui.plugin_panels[REFUSAL].error.as_ref().unwrap().contains("in answer to a document event"));
    panel.advance(1.0);
    assert_eq!(events(&mut panel), 0);
}
