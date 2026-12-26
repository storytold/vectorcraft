//! The app lifecycle through the framework's frame entry: input is taken once per frame, a discarded rerun draws again
//! without replaying it, and the Type tool's text part feeds the engine tool from the framework's IME engine.

use egui::Event;
use serde_json::json;
use vectorcraft_engine::Session;

use crate::VectorcraftApp;

include!("../tests/support/tests/lifecycle.rs");

/// Home takes the marked text down: the tool composes no more, the text stays as typed and no editor remains.
#[test]
fn home_takes_down_a_live_composition() {
    let (mut app, id) = app_with_text("Same");
    let ctx = crate::testing::ui_context();
    ime_frame(&mut app, &ctx, vec![], |_| {});
    ime_frame(&mut app, &ctx, vec![], |_| {});
    begin_typing(&mut app, &ctx, id);
    ime_frame(&mut app, &ctx, vec![preedit("が", 1)], |_| {});
    assert!(app.ime_marked.is_some());
    app.run("app.home", json!({})).unwrap();
    // The framework interrupts the old owner's composition in the pass it loses focus; no pass after names an owner.
    let home = ime_frame(&mut app, &ctx, vec![], |_| {});
    assert!(home.is_none_or(|ime| ime.should_interrupt_composition), "Home only interrupts the composition");
    assert!(ime_frame(&mut app, &ctx, vec![], |_| {}).is_none(), "Home has no IME owner");
    assert!(app.ime_marked.is_none(), "Home takes the marked text down");
    assert!(!app.session.tool_composing(), "no stale composition survives Home");
    assert!(plain(&app, id).contains('が'), "the marked text stays as typed");
}

/// The window losing the focus ends a composition: the marked text stays as typed, and text typed later follows it.
#[test]
fn leaving_the_window_keeps_the_composed_text() {
    let (mut app, id) = app_with_text("Same");
    let ctx = crate::testing::ui_context();
    ime_frame(&mut app, &ctx, vec![], |_| {});
    ime_frame(&mut app, &ctx, vec![], |_| {});
    begin_typing(&mut app, &ctx, id);
    app.session.set_tool_option("select", &json!({"start": 4, "end": 4}));
    ime_frame(&mut app, &ctx, vec![], |_| {});
    ime_frame(&mut app, &ctx, vec![preedit("が", 1)], |_| {});
    assert!(app.session.tool_composing());
    ime_frame(&mut app, &ctx, vec![Event::WindowFocused(false)], |_| {});
    assert!(!app.session.tool_composing(), "the composition ended with the focus");
    assert!(app.ime_marked.is_none(), "nothing is marked");
    assert_eq!(plain(&app, id), "Sameが");
    ime_frame(&mut app, &ctx, vec![Event::WindowFocused(true)], |_| {});
    ime_frame(&mut app, &ctx, vec![Event::Text("x".into())], |_| {});
    assert_eq!(plain(&app, id), "Sameがx", "the next text does not replace it");
}

/// Closing the active document leaves no marked text for the next document and no composition.
#[test]
fn closing_the_document_takes_down_a_live_composition() {
    let (mut app, id) = app_with_text("Same");
    let ctx = crate::testing::ui_context();
    ime_frame(&mut app, &ctx, vec![], |_| {});
    ime_frame(&mut app, &ctx, vec![], |_| {});
    begin_typing(&mut app, &ctx, id);
    ime_frame(&mut app, &ctx, vec![preedit("が", 1)], |_| {});
    assert!(app.ime_marked.is_some());
    assert!(app.session.close_document(0), "the document closes");
    let closed = ime_frame(&mut app, &ctx, vec![], |_| {});
    assert!(closed.is_none_or(|ime| ime.should_interrupt_composition), "closing only interrupts the composition");
    assert!(ime_frame(&mut app, &ctx, vec![], |_| {}).is_none(), "no document, no IME owner");
    assert!(app.ime_marked.is_none(), "closing takes the marked text down");
    assert!(!app.session.tool_composing());
}
