//! The app lifecycle through the framework's frame entry: input is taken once per frame, a discarded rerun draws again
//! without replaying it, and the Type tool's text part feeds the engine tool from the framework's IME engine.

use egui::Event;
use serde_json::json;
use vectorcraft_engine::Session;

use crate::VectorcraftApp;

include!("../../../ui-egui/src/tests/support/tests/lifecycle.rs");

/// Build a new 400 by 300 document with one selected rectangle for lifecycle fixtures.
fn app() -> VectorcraftApp {
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.session.execute("file.new", &json!({"width": 400, "height": 300})).unwrap();
    app.session.execute("shape.rectangle", &json!({"x": 20, "y": 20, "width": 40, "height": 30})).unwrap();
    app.session.execute("select.all", &json!({})).unwrap();
    app
}

/// Count child objects across every layer of the active document.
fn objects(app: &VectorcraftApp) -> usize {
    app.session.active().map_or(0, |st| st.doc.layers.iter().map(|l| l.children().map_or(0, |c| c.len())).sum())
}

/// Return the number of undo entries in the active document's history.
fn undo(app: &VectorcraftApp) -> usize {
    app.session.active().map_or(0, |st| st.history.undo.len())
}

/// Foreign SVG: a paste of it adds one object through the internal clipboard, unlike plain text
/// (which only pastes when the app copied text itself).
const PASTE_SVG: &str = r#"<svg xmlns="http://www.w3.org/2000/svg" width="10" height="10"><rect width="10" height="10"/></svg>"#;

/// A test fails when the app catches a panic in its background work, so it does not pass over it.
#[test]
#[should_panic(expected = "the app caught a panic: the pen use service failed")]
fn a_test_frame_fails_on_a_panic_the_app_caught() {
    let mut app = app();
    app.services.pen_use = Some(Box::new(|_| panic!("the pen use service failed")));
    crate::testing::app_frame(&mut app, &crate::testing::ui_context(), egui::RawInput { screen_rect: Some(screen()), ..Default::default() });
}

/// A paste in a frame whose pass reruns runs once: one object and one undo step.
#[test]
fn a_discarded_rerun_runs_a_duplicate_once() {
    let mut app = app();
    let ctx = crate::testing::ui_context();
    // A paste event is the paste chord; its text is on the clipboard service, as the web shell offers it there.
    app.clipboard.offer_paste(vec![craft::platform::clipboard::Flavor::text(PASTE_SVG)]);
    // Fonts install on the first pass and are ready on the second.
    run_frame(&mut app, &ctx, vec![], |_| {}, false);
    run_frame(&mut app, &ctx, vec![], |_| {}, false);
    let (before_objects, before_undo) = (objects(&app), undo(&app));
    let (passes, _) = run_frame(&mut app, &ctx, vec![Event::Paste(PASTE_SVG.into())], |_| {}, true);
    assert!(passes >= 2, "the frame reran after the discard, got {passes} passes");
    assert_eq!(objects(&app), before_objects + 1, "the duplicate ran exactly once");
    assert_eq!(undo(&app), before_undo + 1, "one undo step");
}

/// While the selection moves every frame, as in a drag, each frame runs its UI once: the canvas's overlays are placed
/// over the canvas and keep the layout its measuring run recorded, so no frame is discarded and run again.
#[test]
fn a_moving_selection_runs_each_frame_once() {
    let mut app = app();
    let ctx = crate::testing::ui_context();
    for _ in 0..3 {
        run_frame(&mut app, &ctx, vec![], |_| {}, false);
    }
    let frames = 8;
    let passes: usize = (0..frames)
        .map(|_| {
            let step = |app: &mut VectorcraftApp| {
                app.session.execute("object.move", &json!({"dx": 2, "dy": 1})).unwrap();
            };
            run_frame(&mut app, &ctx, vec![], step, false).0
        })
        .sum();
    assert_eq!(passes, frames, "{passes} passes for {frames} frames");
}

/// Smart-quote replacement examines the character before the pre-edit: after `a` the committed quote is the closing one.
#[test]
fn an_ime_quote_commit_uses_the_character_before_its_pre_edit() {
    let (mut app, id) = app_with_text("a");
    // The pre-edit ends in an opening quote, but replacement starts after the letter `a`.
    app.run("document.setup", json!({"quotes": {"double": ["\"", "”"]}})).unwrap();
    let ctx = crate::testing::ui_context();
    ime_frame(&mut app, &ctx, vec![], |_| {});
    ime_frame(&mut app, &ctx, vec![], |_| {});
    begin_typing(&mut app, &ctx, id);
    app.session.set_tool_option("select", &json!({"start": 1, "end": 1}));
    ime_frame(&mut app, &ctx, vec![], |_| {});
    ime_frame(&mut app, &ctx, vec![preedit("\"", 1)], |_| {});
    ime_frame(&mut app, &ctx, vec![Event::Ime(egui::ImeEvent::Commit("\"".into()))], |_| {});
    assert_eq!(plain(&app, id), "a”", "the document inserts its closing quote");
}

/// An outside command can end the typing session (`endTyping`) while the Type tool still edits. The IME's following
/// `DeleteSurrounding` and `Commit` edit the text once, in order, and a later commit after a caret move edits again.
#[test]
fn ime_delete_surrounding_then_commit_edit_the_type_tool_once_in_order() {
    let (mut app, id) = app_with_text("abc");
    let ctx = crate::testing::ui_context();
    ime_frame(&mut app, &ctx, vec![], |_| {});
    ime_frame(&mut app, &ctx, vec![], |_| {});
    begin_typing(&mut app, &ctx, id);
    app.session.set_tool_option("select", &json!({"start": 3, "end": 3}));
    ime_frame(&mut app, &ctx, vec![], |_| {});
    ime_frame(&mut app, &ctx, vec![Event::Text("x".into())], |_| {});
    assert_eq!(plain(&app, id), "abcx");
    ime_frame(&mut app, &ctx, vec![], |app| {
        app.session.commit_interaction().expect("the typing preview is committed");
        app.session.set_tool_option("endTyping", &json!(true));
    });
    // The IME deletes the typed character and commits its replacement in the new session.
    ime_frame(
        &mut app,
        &ctx,
        vec![Event::Ime(egui::ImeEvent::DeleteSurroundingBytes { before_bytes: 1, after_bytes: 0 }), Event::Ime(egui::ImeEvent::Commit("Z".into()))],
        |_| {},
    );
    assert_eq!(plain(&app, id), "abcZ");
    let left = egui::Event::Key { key: egui::Key::ArrowLeft, physical_key: None, pressed: true, repeat: false, modifiers: Default::default() };
    ime_frame(&mut app, &ctx, vec![left], |_| {});
    ime_frame(&mut app, &ctx, vec![Event::Ime(egui::ImeEvent::Commit("Q".into()))], |_| {});
    assert_eq!(plain(&app, id), "abcQZ");
}

/// While the Type tool edits text, each idle frame and each typing frame runs its UI once: the text part measures the
/// same in the measuring run and the real run, so no frame is discarded and run again.
#[test]
fn an_edit_runs_each_idle_and_typing_frame_once() {
    let (mut app, id) = app_with_text("abc");
    let ctx = crate::testing::ui_context();
    ime_frame(&mut app, &ctx, vec![], |_| {});
    ime_frame(&mut app, &ctx, vec![], |_| {});
    begin_typing(&mut app, &ctx, id);
    for _ in 0..3 {
        ime_frame(&mut app, &ctx, vec![], |_| {});
    }
    let idle: Vec<usize> = (0..6).map(|_| run_frame(&mut app, &ctx, vec![], |_| {}, false).0).collect();
    assert_eq!(idle, [1; 6], "each idle frame of the edit runs one pass");
    let typing: Vec<usize> = (0..6).map(|_| run_frame(&mut app, &ctx, vec![Event::Text("x".into())], |_| {}, false).0).collect();
    assert_eq!(typing, [1; 6], "each typing frame runs one pass");
    assert!(plain(&app, id).contains("xxxxxx"), "every frame's typing reached the text");
}
