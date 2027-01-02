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

const LIMITS: &str = "test.ui.content_limits";

fn draw_limits(app: &mut VectorcraftApp, ui: &mut egui::Ui) {
    plugin_panel::tidy(app);
    plugin_panel::show(app, ui, &plugin_panel::panel_id(LIMITS));
}

/// A number past the `min` or `max` of a plug-in's field becomes the limit, and the status bar names the range. When
/// the plug-in answers with another value, the status bar does not say that the limit was inserted.
#[test]
fn a_number_past_the_limits_of_a_plugin_field_names_the_range_while_the_field_keeps_the_limit() {
    use craft::ui::runtime::env::Env;
    use craft::ui::text::TextWords;

    let opened = r#"{"panel":{"items":[{"type":"int","id":"count","label":"Count","min":1,"max":9,"value":3}]}}"#;
    let keeps_what_is_typed = r#"{"panel":{"items":[{"type":"int","id":"count","label":"Count","min":1,"max":9}]}}"#;
    for (changed, kept) in [(keeps_what_is_typed, 9), (opened, 3)] {
        let mut app = app_with_rect();
        let manifest = tpl::panel(LIMITS, ALLOWLIST, "[]");
        put(&mut app, tpl::when_given_else(&manifest, tpl::Given::Input, r#""type":"change""#, changed, opened));
        app.run("window.pluginPanel", json!({"id": LIMITS})).unwrap();
        let mut panel = Panel::new(app, draw_limits);
        panel.frame();
        panel.app().status("unchanged");
        panel.type_into("Count", "50");
        let env = Env::of_root(panel.ctx());
        let end = |n| env.units().number(n, 0..=0);
        let message = env.words::<TextWords>().range_integer.fill(&[("low", &end(1.0)), ("high", &end(9.0))]);
        assert_eq!(panel.app().ui.plugin_panels[LIMITS].values["count"], json!(kept));
        let status = panel.app().ui.status.clone();
        assert_eq!(status, if kept == 9 { message } else { "unchanged".to_owned() });
    }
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
