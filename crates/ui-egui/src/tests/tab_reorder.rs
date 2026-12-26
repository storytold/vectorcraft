//! Document tabs dragged along the tab strip move their documents (#5663); dragged off it, they
//! still float them.

use egui::{Event, PointerButton, Pos2};
use serde_json::json;
use vectorcraft_engine::Session;

use crate::{VectorcraftApp, chrome};

include!("../tests/support/tests/tab_reorder.rs");

/// A tab's × on a document whose file is being written leaves the tab until the file is written.
#[test]
fn a_tab_close_waits_for_its_save_while_frames_go_on() {
    use super::background::{Gate, threaded};
    let (mut app, _) = app();
    let gate = Gate::default();
    let writer = gate.clone();
    app.services.write_shared = Some(std::sync::Arc::new(move |_: &str, _: &[u8]| {
        writer.wait();
        Ok(())
    }));
    threaded(&mut app);
    let ctx = app.ui_ctx.clone().unwrap();
    ctx.enable_accesskit();
    assert_eq!(app.run("file.save", json!({"path": "/docs/delta.vectorcraft"})).unwrap()["background"], true);
    let waited = gate.open_on_wait();
    click_close(&mut app, &ctx, "Delta", egui::Modifiers::NONE);
    frame(&mut app, &ctx, 0.4, vec![]);
    crate::background::ON_WAIT.set(None);
    assert!(!waited.get(), "the interface waited for the file");
    assert_eq!(order(&app), NAMES, "the tab stays");
    gate.open();
    crate::background::wait_until(&mut app, |_| false);
    crate::unsaved::pump_waiting(&mut app, &ctx);
    assert_eq!(order(&app), ["Alpha", "Bravo", "Charlie"]);
}

#[test]
fn shift_tab_close_prompts_for_modified_documents_and_cancel_keeps_them_open() {
    let (mut app, _) = app();
    app.session.set_active(1);
    app.run("shape.rectangle", json!({"x": 0, "y": 0, "width": 10, "height": 10})).unwrap();
    app.session.set_active(3);
    let ctx = crate::unsaved::ready_for_test(&mut app);
    ctx.enable_accesskit();
    click_close(&mut app, &ctx, "Delta", egui::Modifiers::SHIFT);
    assert_eq!(order(&app), NAMES);
    assert!(app.closing.is_some());
    assert_eq!(current(&app), "Bravo");
    crate::tests_synthetic::control(&mut app, &ctx, "ui.dialog.cancel", json!({}));
    crate::unsaved::pump(&mut app, &ctx);
    assert!(app.closing.is_none());
    assert_eq!(order(&app), NAMES);
    assert!(app.session.documents()[1].is_dirty());
}

/// Shift-click on a tab's × and File › Close All answer alike with two modified documents: Don't Save closes the first at
/// once, and Cancel on the second stops there and keeps the rest.
#[test]
fn shift_tab_close_and_close_all_agree_when_the_second_question_is_canceled() {
    for by_tab in [true, false] {
        let (mut app, _) = app();
        for i in [1, 2] {
            app.session.set_active(i);
            app.run("shape.rectangle", json!({"x": 0, "y": 0, "width": 10, "height": 10})).unwrap();
        }
        app.session.set_active(3);
        let ctx = crate::unsaved::ready_for_test(&mut app);
        ctx.enable_accesskit();
        if by_tab {
            click_close(&mut app, &ctx, "Delta", egui::Modifiers::SHIFT);
        } else {
            app.run("file.closeAll", json!({})).unwrap();
        }
        assert_eq!(current(&app), "Bravo", "Shift-click: {by_tab}");
        crate::tests_synthetic::control(&mut app, &ctx, "ui.dialog.set", json!({"field": "choice", "value": "dontSave"}));
        crate::tests_synthetic::control(&mut app, &ctx, "ui.dialog.confirm", json!({}));
        crate::unsaved::pump(&mut app, &ctx);
        assert_eq!(current(&app), "Charlie", "Shift-click: {by_tab}");
        crate::tests_synthetic::control(&mut app, &ctx, "ui.dialog.cancel", json!({}));
        crate::unsaved::pump(&mut app, &ctx);
        assert!(app.closing.is_none());
        assert_eq!(order(&app), ["Alpha", "Charlie", "Delta"], "Shift-click: {by_tab}");
        assert!(app.session.documents()[1].is_dirty());
    }
}
