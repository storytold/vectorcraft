//! Paste in the app: the Swatch Conflict dialog, pasting at the view centre, the Paste menu items
//! enabled by SVG on the system clipboard, and the Layers panel's Paste Remembers Layers.

use craft::platform::clipboard::ClipboardBackend;
use serde_json::{Value, json};
use vectorcraft_color::{Color, Paint};
use vectorcraft_doc::NodeId;
use vectorcraft_engine::Session;

use crate::{Services, VectorcraftApp, menus};

include!("../tests/support/tests/clipboard.rs");

/// While the probe thread runs, no frame asks the app's own clipboard handle whether Paste has
/// something to take: that check can block for seconds on a slow clipboard owner.
#[test]
fn frames_leave_the_paste_check_to_a_running_probe() {
    let (fake, board) = super::sysclip::fake();
    let (probe_fake, probe_board) = super::sysclip::fake();
    super::sysclip::copy_elsewhere(&probe_board, vec![(vectorcraft_engine::cmd::clipboard::PNG, super::sysclip::blue_png())]);
    let services = Services {
        clipboard: Some(Box::new(fake)),
        clipboard_probe: Some(Box::new(move || -> Box<dyn ClipboardBackend> { Box::new(probe_fake) })),
        ..Default::default()
    };
    let mut app = VectorcraftApp::new(Session::new(), services);
    run(&mut app, "file.new", json!({"width": 100, "height": 100}));
    for _ in 0..20 {
        super::sysclip::frame(&mut app, vec![]);
    }
    assert!(app.clipboard_probe.is_some(), "the probe is running");
    assert_eq!(super::sysclip::has_calls(&board), 0, "no frame checked the clipboard in line");
}

#[test]
fn the_layers_panel_menu_toggles_paste_remembers_layers() {
    use craft::ui::menu::PanelRow;
    use craft::ui::runtime::commands::{CommandRef, CommandStates};

    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    run(&mut app, "file.new", json!({"width": 200, "height": 200}));
    let item = |app: &VectorcraftApp| {
        let rows = crate::panels::layers::menu_rows(app);
        let found = rows.into_iter().find_map(|row| match row {
            PanelRow::Command(command) if command.id == "layer.pasteRemembersLayers" => Some(command),
            _ => None,
        });
        found.expect("Paste Remembers Layers is in the menu")
    };
    let checked = |app: &VectorcraftApp, command: &CommandRef| {
        let mut states = CommandStates::new();
        crate::panels::layers::menu_states(app, &mut states);
        let state = states.get(command).expect("the row has a state");
        // Checking a state that is already checked leaves it as it is.
        state.clone().checked(true) == *state
    };
    let command = item(&app);
    assert!(!checked(&app, &command));
    menus::invoke(&mut app, &command.id, command.params.clone());
    assert!(app.session.active().unwrap().doc.paste_remembers_layers);
    assert!(checked(&app, &item(&app)), "checked");
}

#[test]
fn external_plain_text_matching_an_old_copy_uses_destination_style() {
    let _guard = TEST_CLIP_LOCK.lock().unwrap();
    let (mut app, board) = super::sysclip::app();
    let source = run(&mut app, "text.create", json!({"x": 20, "y": 40, "text": "Hello", "size": 36, "color": "#ff0000"}))["id"].as_u64().unwrap();
    let v = app.view_info();
    app.session.select_tool("type", v).unwrap();
    app.session.set_tool_option("textSelection", &json!({"id": source, "start": 0, "end": 5}));
    crate::panels::character::intercept_text_command(&mut app, "edit.copy");
    crate::background::wait_all(&mut app);

    let own_destination =
        run(&mut app, "text.create", json!({"x": 20, "y": 60, "text": "Own: ", "size": 12, "color": "#000000"}))["id"].as_u64().unwrap();
    app.session.select_tool("type", v).unwrap();
    app.session.set_tool_option("textSelection", &json!({"id": own_destination, "start": 5, "end": 5}));
    crate::panels::character::intercept_text_command(&mut app, "edit.paste");
    let node = app.session.doc().unwrap().doc.node(NodeId(own_destination)).unwrap();
    let vectorcraft_doc::NodeKind::Text(t) = &node.kind else { panic!() };
    assert_eq!(t.plain_text(), "Own: Hello");
    assert_eq!(t.runs.last().unwrap().style.size, 36.0, "our copy keeps its style");

    // Another app later copies plain text. Its style is unrelated (text equal to our copy would
    // be taken for the copy itself).
    super::sysclip::copy_elsewhere(&board, vec![(vectorcraft_engine::cmd::clipboard::TEXT, b"Howdy".to_vec())]);
    let destination =
        run(&mut app, "text.create", json!({"x": 20, "y": 80, "text": "Before ", "size": 12, "color": "#000000"}))["id"].as_u64().unwrap();
    app.session.select_tool("type", v).unwrap();
    app.session.set_tool_option("textSelection", &json!({"id": destination, "start": 7, "end": 7}));
    super::sysclip::frame(&mut app, vec![egui::Event::Paste("Howdy".into())]);
    assert_eq!(app.system_clipboard_text().as_deref(), Some("Howdy"));
    app.session.select_tool("selection", v).unwrap();
    app.session.select_tool("type", v).unwrap();
    app.session.set_tool_option("textSelection", &json!({"id": destination, "start": 12, "end": 12}));
    assert!(app.session.tool_wants_text());
    assert!(crate::panels::character::intercept_text_command(&mut app, "edit.paste").is_some());

    let node = app.session.doc().unwrap().doc.node(NodeId(destination)).unwrap();
    let vectorcraft_doc::NodeKind::Text(t) = &node.kind else { panic!() };
    assert_eq!(t.plain_text(), "Before HowdyHowdy");
    assert!(t.runs.iter().all(|run| run.style.size == 12.0 && run.style.fill == Paint::solid(Color::rgb8(0, 0, 0))));
}

#[test]
fn type_paste_keeps_a_copy_the_system_clipboard_refused_until_another_app_copies() {
    let _guard = TEST_CLIP_LOCK.lock().unwrap();
    let (mut app, board) = super::sysclip::app();
    super::sysclip::copy_elsewhere(&board, vec![(vectorcraft_engine::cmd::clipboard::TEXT, b"Old".to_vec())]);
    super::sysclip::refuse_writes(&board, true);
    let source = run(&mut app, "text.create", json!({"x": 20, "y": 40, "text": "Hello", "size": 36, "color": "#ff0000"}))["id"].as_u64().unwrap();
    let v = app.view_info();
    app.session.select_tool("type", v).unwrap();
    app.session.set_tool_option("textSelection", &json!({"id": source, "start": 0, "end": 5}));
    crate::panels::character::intercept_text_command(&mut app, "edit.copy");
    crate::background::wait_all(&mut app);
    assert_eq!(app.system_clipboard_text().as_deref(), Some("Old"), "the write was refused");

    let destination =
        run(&mut app, "text.create", json!({"x": 20, "y": 60, "text": "Own: ", "size": 12, "color": "#000000"}))["id"].as_u64().unwrap();
    app.session.select_tool("type", v).unwrap();
    app.session.set_tool_option("textSelection", &json!({"id": destination, "start": 5, "end": 5}));
    crate::panels::character::intercept_text_command(&mut app, "edit.paste");
    let node = app.session.doc().unwrap().doc.node(NodeId(destination)).unwrap();
    let vectorcraft_doc::NodeKind::Text(t) = &node.kind else { panic!() };
    assert_eq!(t.plain_text(), "Own: Hello");
    assert_eq!(t.runs.last().unwrap().style.size, 36.0, "our copy keeps its style");

    // A paste event carries the text the clipboard kept.
    app.session.select_tool("selection", v).unwrap();
    app.session.select_tool("type", v).unwrap();
    app.session.set_tool_option("textSelection", &json!({"id": destination, "start": 10, "end": 10}));
    super::sysclip::frame(&mut app, vec![egui::Event::Paste("Old".into())]);
    let node = app.session.doc().unwrap().doc.node(NodeId(destination)).unwrap();
    let vectorcraft_doc::NodeKind::Text(t) = &node.kind else { panic!() };
    assert_eq!(t.plain_text(), "Own: HelloHello");

    // Another app copies: Paste takes it, in the destination's style.
    super::sysclip::copy_elsewhere(&board, vec![(vectorcraft_engine::cmd::clipboard::TEXT, b"New".to_vec())]);
    app.session.select_tool("selection", v).unwrap();
    app.session.select_tool("type", v).unwrap();
    app.session.set_tool_option("textSelection", &json!({"id": destination, "start": 5, "end": 5}));
    crate::panels::character::intercept_text_command(&mut app, "edit.paste");
    let node = app.session.doc().unwrap().doc.node(NodeId(destination)).unwrap();
    let vectorcraft_doc::NodeKind::Text(t) = &node.kind else { panic!() };
    assert_eq!(t.plain_text(), "Own: NewHelloHello");
    let new = t.runs.iter().find(|run| run.text.contains("New")).unwrap();
    assert_eq!(new.style.size, 12.0, "another app's text takes the destination's style");
}

#[test]
fn a_paste_event_waiting_on_a_refused_copy_pastes_that_copy() {
    let _guard = TEST_CLIP_LOCK.lock().unwrap();
    // Another copy's formats hold the worker, so this Copy's formats wait.
    let (mut app, board, hold) = super::sysclip::app_with_busy_worker("");
    super::sysclip::copy_elsewhere(&board, vec![(vectorcraft_engine::cmd::clipboard::TEXT, b"Old".to_vec())]);
    let source = run(&mut app, "text.create", json!({"x": 20, "y": 40, "text": "Hello", "size": 36, "color": "#ff0000"}))["id"].as_u64().unwrap();
    let destination =
        run(&mut app, "text.create", json!({"x": 20, "y": 60, "text": "Own: ", "size": 12, "color": "#000000"}))["id"].as_u64().unwrap();
    let v = app.view_info();
    app.session.select_tool("type", v).unwrap();
    app.session.set_tool_option("textSelection", &json!({"id": source, "start": 0, "end": 5}));
    crate::panels::character::intercept_text_command(&mut app, "edit.copy");
    assert!(app.clipboard_publishing.is_pending());

    // The paste comes while the formats wait, and the write is then refused. The clipboard stays readable: with no
    // change count, a refused copy is tracked by the clipboard's text (shell-w14), and one locked clipboard drops it.
    super::sysclip::refuse_writes(&board, true);
    drop(hold);
    app.session.select_tool("selection", v).unwrap();
    app.session.select_tool("type", v).unwrap();
    app.session.set_tool_option("textSelection", &json!({"id": destination, "start": 5, "end": 5}));
    super::sysclip::frame(&mut app, vec![egui::Event::Paste("Old".into())]);
    let node = app.session.doc().unwrap().doc.node(NodeId(destination)).unwrap();
    let vectorcraft_doc::NodeKind::Text(t) = &node.kind else { panic!() };
    assert_eq!(t.plain_text(), "Own: Hello");
}

#[test]
fn a_copy_elsewhere_before_a_refused_write_wins_the_type_paste() {
    let _guard = TEST_CLIP_LOCK.lock().unwrap();
    let (mut app, board, hold) = super::sysclip::app_with_busy_worker("");
    let source = run(&mut app, "text.create", json!({"x": 20, "y": 40, "text": "Hello", "size": 36, "color": "#ff0000"}))["id"].as_u64().unwrap();
    let destination =
        run(&mut app, "text.create", json!({"x": 20, "y": 60, "text": "Own: ", "size": 12, "color": "#000000"}))["id"].as_u64().unwrap();
    let v = app.view_info();
    app.session.select_tool("type", v).unwrap();
    app.session.set_tool_option("textSelection", &json!({"id": source, "start": 0, "end": 5}));
    crate::panels::character::intercept_text_command(&mut app, "edit.copy");
    assert!(app.clipboard_publishing.is_pending());

    // Another app copies while the formats wait, and keeps the clipboard open for the write.
    super::sysclip::copy_elsewhere(&board, vec![(vectorcraft_engine::cmd::clipboard::TEXT, b"New".to_vec())]);
    super::sysclip::lock(&board, true);
    drop(hold);
    crate::background::wait_all(&mut app);
    super::sysclip::lock(&board, false);

    app.session.select_tool("selection", v).unwrap();
    app.session.select_tool("type", v).unwrap();
    app.session.set_tool_option("textSelection", &json!({"id": destination, "start": 5, "end": 5}));
    crate::panels::character::intercept_text_command(&mut app, "edit.paste");
    let node = app.session.doc().unwrap().doc.node(NodeId(destination)).unwrap();
    let vectorcraft_doc::NodeKind::Text(t) = &node.kind else { panic!() };
    assert_eq!(t.plain_text(), "Own: New");
}

#[test]
fn refused_typing_commit_does_not_copy_or_cut_stale_text() {
    let (mut app, _board) = super::sysclip::app();
    let source = new_type(&mut app, "Original");
    edit_type(&mut app, source, 0, 8);
    type_command(&mut app, "edit.copy");
    let clipboard = app.session.clipboard.type_range.clone();
    let view = app.view_info();
    app.session.tool_text("Pending", view).unwrap();
    app.session.set_tool_option("selectAll", &json!(true));
    let pending = app.session.active().unwrap().interaction.as_ref().unwrap().preview.clone();
    // Typing that isn't in the document and cannot be applied must leave both text and clipboard intact.
    super::synthetic::unapply_typing(&mut app);
    app.session.active_mut().unwrap().interaction.as_mut().unwrap().preview.as_mut().unwrap().1["ruby"] = json!("invalid");
    let failed_preview = app.session.active().unwrap().interaction.as_ref().unwrap().preview.clone();
    for cut in [false, true] {
        assert!(!crate::panels::character::text_copy(&mut app, cut));
        assert_eq!(app.session.clipboard.type_range, clipboard);
        assert_eq!(type_at(&app, source).plain_text(), "Original");
        assert!(app.session.in_interaction());
        assert_eq!(app.session.active().unwrap().interaction.as_ref().unwrap().preview, failed_preview);
        assert_eq!(app.session.tool_options().get("typing").and_then(Value::as_bool), Some(true));
    }
    app.session.active_mut().unwrap().interaction.as_mut().unwrap().preview = pending;
    assert!(crate::panels::character::text_copy(&mut app, false));
    assert_eq!(app.session.clipboard.text().as_deref(), Some("Pending"));
    assert_eq!(type_at(&app, source).plain_text(), "Pending");
}

/// A plain paste and an unrelated clipboard paste cannot reuse an injected tool fragment.
#[test]
fn type_paste_clears_unselected_tool_fragments() {
    let _guard = TEST_CLIP_LOCK.lock().unwrap();
    for plain in [false, true] {
        let (mut app, _) = super::sysclip::app();
        let into = new_type(&mut app, "x");
        edit_type(&mut app, into, 1, 1);
        let fragment = vectorcraft_doc::TypeFragment {
            runs: vec![vectorcraft_doc::TextRun::new("A", vectorcraft_doc::CharStyle { size: 36.0, ..Default::default() })],
            ..Default::default()
        };
        app.session.set_tool_option("copy", &json!(fragment));
        crate::panels::character::text_paste(&mut app, Some("A".into()), plain).unwrap();
        let pasted = type_at(&app, into);
        assert_eq!(pasted.plain_text(), "xA");
        assert!(!pasted.runs.is_empty());
        assert!(pasted.runs.iter().all(|r| r.style.size == 12.0));
        // A later input with the same text also keeps the insertion style.
        let view = app.view_info();
        app.session.tool_text("A", view).unwrap();
        let typed = type_at(&app, into);
        assert!(!typed.runs.is_empty());
        assert!(typed.runs.iter().all(|r| r.style.size == 12.0));
        app.session.set_tool_option("copy", &json!(fragment));
        crate::panels::character::text_paste(&mut app, Some(String::new()), plain).unwrap();
        app.session.tool_text("A", view).unwrap();
        let typed = type_at(&app, into);
        assert!(!typed.runs.is_empty());
        assert!(typed.runs.iter().all(|r| r.style.size == 12.0));
        // A rejected control character cannot leave a stale fragment for later input.
        app.session.set_tool_option("copy", &json!(fragment));
        let before = type_at(&app, into);
        crate::panels::character::text_paste(&mut app, Some("\0".into()), plain).unwrap();
        assert_eq!(type_at(&app, into), before);
        app.session.tool_text("A", view).unwrap();
        let typed = type_at(&app, into);
        assert!(!typed.runs.is_empty());
        assert!(typed.runs.iter().all(|r| r.style.size == 12.0));
    }
}
