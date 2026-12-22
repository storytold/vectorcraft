//! Control-channel input (`ui.key`, `ui.pointer`) and the whole-frame helper the key tests drive.

use craft::automation::control::{ControlRequest, Reply};
use egui::Modifiers;
use serde_json::{Value, json};
use vectorcraft_doc::NodeId;
use vectorcraft_engine::Session;

use crate::VectorcraftApp;

/// Send one control request (it must succeed). A confirm that files a dialog's held OK is answered in the frames the
/// test runs after it, which check what the OK did.
pub(crate) fn control(app: &mut VectorcraftApp, ctx: &egui::Context, method: &str, params: Value) {
    let (req, _rx) = ControlRequest::new(method, params);
    match crate::control::handle(app, ctx, &req) {
        Reply::Done(r) => assert_eq!(r["ok"], true, "{r}"),
        Reply::AfterHeldOk { .. } => {}
        _ => panic!("not done"),
    }
}

/// One whole app frame (`tick` and `ui`, as production runs them) in an 800 × 600 window with
/// `events`, so test keys go through the key stage, the board and `run_fired`. The first pass of a
/// context builds the keymap: a test that presses a key at once runs one empty frame first.
pub(crate) fn key_frame(app: &mut VectorcraftApp, ctx: &egui::Context, events: Vec<egui::Event>) {
    key_frame_output(app, ctx, events);
}

/// [`key_frame`] → the frame's output.
pub(crate) fn key_frame_output(app: &mut VectorcraftApp, ctx: &egui::Context, events: Vec<egui::Event>) -> egui::FullOutput {
    let time = ctx.input(|i| i.time) + 0.05;
    let raw = egui::RawInput {
        screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(800.0, 600.0))),
        focused: true,
        time: Some(time),
        events,
        ..Default::default()
    };
    crate::testing::app_frame(app, ctx, raw)
}

/// Takes the typing in progress back out of the document, leaving its edit to be applied when it is kept.
pub(crate) fn unapply_typing(app: &mut VectorcraftApp) {
    let st = app.session.active_mut().unwrap();
    let it = st.interaction.as_ref().unwrap();
    st.doc = it.doc.clone();
    st.revision = it.revision;
}

/// A document with one selected 10 × 10 square at (10, 10) → (app, its id).
fn one_square() -> (VectorcraftApp, NodeId) {
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.run("file.new", json!({"width": 200, "height": 200})).unwrap();
    let id = app.run("shape.rectangle", json!({"x": 10, "y": 10, "width": 10, "height": 10})).unwrap()["id"].as_u64().unwrap();
    app.run("select.set", json!({"ids": [id]})).unwrap();
    (app, NodeId(id))
}

fn top_left(app: &VectorcraftApp, id: NodeId) -> (f64, f64) {
    let b = app.session.active().unwrap().doc.node(id).unwrap().geometric_bounds().unwrap();
    (b.x0, b.y0)
}

fn object_count(app: &VectorcraftApp) -> usize {
    app.session.active().unwrap().doc.layers[0].children().unwrap().len()
}

/// A press and release of `key` with `modifiers` held.
fn chord(key: egui::Key, modifiers: Modifiers) -> Vec<egui::Event> {
    let k = |pressed| egui::Event::Key { key, physical_key: Some(key), pressed, repeat: false, modifiers };
    vec![egui::Event::ModifiersChanged(modifiers), k(true), k(false), egui::Event::ModifiersChanged(Modifiers::NONE)]
}

fn selected_count(app: &VectorcraftApp) -> usize {
    app.session.active().map_or(0, |st| st.selection.objects.len())
}

/// The input of one 800 × 600 frame with `events`, 50 ms after the last one.
fn frame_raw(ctx: &egui::Context, events: Vec<egui::Event>) -> egui::RawInput {
    egui::RawInput {
        screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(800.0, 600.0))),
        focused: true,
        time: Some(ctx.input(|i| i.time) + 0.05),
        events,
        ..Default::default()
    }
}

/// One frame as the hosts run it, without the next frame's `frame_input`: `before` runs at the start of each pass,
/// before the app's UI.
fn frame_passes(app: &mut VectorcraftApp, ctx: &egui::Context, events: Vec<egui::Event>, mut before: impl FnMut(&mut VectorcraftApp, &mut egui::Ui)) {
    let mut raw = frame_raw(ctx, events);
    app.adopt_context(ctx);
    app.raw_input(ctx, &mut raw);
    craft::ui::shell::embed::before_input(ctx, |out| app.frame_input(out));
    let mut out = ctx.run_ui(raw, |ui| {
        before(app, ui);
        app.tick(ui.ctx());
        app.ui(ui);
    });
    out.textures_delta.clear();
}

/// A command the board fires at the app runs in the frame of its key, so the frame's last pass shows it: Select All's
/// keys select both squares before that pass draws, with no later frame.
#[test]
fn a_board_command_shows_in_the_frame_of_its_key() {
    let (mut app, _) = one_square();
    app.run("shape.rectangle", json!({"x": 40, "y": 40, "width": 10, "height": 10})).unwrap();
    app.run("select.none", json!({})).unwrap();
    let ctx = crate::testing::ui_context();
    key_frame(&mut app, &ctx, vec![]);
    let mut at_pass_start = Vec::new();
    frame_passes(&mut app, &ctx, chord(egui::Key::A, Modifiers::COMMAND), |app, _| at_pass_start.push(selected_count(app)));
    assert_eq!(at_pass_start.first(), Some(&0), "the key's pass starts with nothing selected");
    assert_eq!(at_pass_start.last(), Some(&2), "the frame's last pass draws both squares selected: {at_pass_start:?}");
}

/// A key's command runs after the window's Escape of the same frame, as it did in the next frame: with Escape Deselects
/// on, Escape and then Select All's keys leave both squares selected.
#[test]
fn a_key_command_runs_after_the_escape_of_its_frame() {
    let (mut app, _) = one_square();
    app.run("shape.rectangle", json!({"x": 40, "y": 40, "width": 10, "height": 10})).unwrap();
    app.session.prefs.escape_deselects = true;
    let ctx = crate::testing::ui_context();
    key_frame(&mut app, &ctx, vec![]);
    let mut events = chord(egui::Key::Escape, Modifiers::NONE);
    events.extend(chord(egui::Key::A, Modifiers::COMMAND));
    frame_passes(&mut app, &ctx, events, |_, _| {});
    assert_eq!(selected_count(&app), 2, "Select All ran after Escape deselected");
}

/// A command a menu row fires still runs before the next frame: the runtime acts on some of them between frames
/// (Show or Hide Panels, the window commands).
#[test]
fn a_menu_command_runs_before_the_next_frame() {
    use craft::keymap::CommandRef;
    use craft::ui::runtime::commands::{FireSource, fire};
    let (mut app, _) = one_square();
    let ctx = crate::testing::ui_context();
    key_frame(&mut app, &ctx, vec![]);
    let mut fired = false;
    frame_passes(&mut app, &ctx, vec![], |_, ui| {
        if !fired {
            fired = true;
            assert!(fire(ui.ctx(), CommandRef::new("select.none"), FireSource::Menu), "Deselect is enabled");
        }
    });
    assert_eq!(selected_count(&app), 1, "Deselect waits for the next frame");
    crate::testing::run_fired(&mut app, &ctx);
    assert_eq!(selected_count(&app), 0, "the next frame runs Deselect");
}

/// A tool key's press runs the frame's pass again to show the tool, and its repeats, which choose nothing while the
/// tool is held, run no second pass.
#[test]
fn a_held_tool_keys_repeats_run_no_second_pass() {
    let (mut app, _) = one_square();
    let ctx = crate::testing::ui_context();
    key_frame(&mut app, &ctx, vec![]);
    let key = |repeat| egui::Event::Key { key: egui::Key::P, physical_key: Some(egui::Key::P), pressed: true, repeat, modifiers: Modifiers::NONE };
    let mut passes = 0;
    frame_passes(&mut app, &ctx, vec![key(false)], |_, _| passes += 1);
    assert_eq!(app.session.tool_id(), "pen", "P chooses the Pen tool");
    assert_eq!(passes, 2, "the press's pass runs again");
    // The window lays the Pen tool's options out.
    key_frame(&mut app, &ctx, vec![]);
    passes = 0;
    frame_passes(&mut app, &ctx, vec![key(true)], |_, _| passes += 1);
    assert_eq!(app.session.tool_id(), "pen");
    assert_eq!(passes, 1, "a repeat runs one pass");
}

/// The release of a tool key pressed a moment before keeps the tool it chose, so the release's frame runs one pass.
#[test]
fn a_tool_keys_release_that_keeps_the_tool_runs_no_second_pass() {
    let (mut app, _) = one_square();
    let ctx = crate::testing::ui_context();
    key_frame(&mut app, &ctx, vec![]);
    let key = |pressed| egui::Event::Key { key: egui::Key::P, physical_key: Some(egui::Key::P), pressed, repeat: false, modifiers: Modifiers::NONE };
    key_frame(&mut app, &ctx, vec![key(true)]);
    assert_eq!(app.session.tool_id(), "pen", "P chooses the Pen tool");
    let mut passes = 0;
    frame_passes(&mut app, &ctx, vec![key(false)], |_, _| passes += 1);
    assert_eq!(app.session.tool_id(), "pen", "a quick release keeps the Pen tool");
    assert_eq!(passes, 1, "the release runs one pass");
}

#[test]
fn shift_arrow_nudges_ten_points_and_alt_arrow_copies() {
    let (mut app, id) = one_square();
    let ctx = crate::testing::ui_context();
    key_frame(&mut app, &ctx, vec![]);
    key_frame(&mut app, &ctx, chord(egui::Key::ArrowDown, Modifiers::SHIFT));
    assert_eq!(top_left(&app, id), (10.0, 20.0), "Shift+↓ nudges by 10 pt");
    key_frame(&mut app, &ctx, chord(egui::Key::ArrowRight, Modifiers::ALT));
    assert_eq!(object_count(&app), 2, "Alt+→ nudges a copy");
}

/// A `ui.pointer` release sent right after a `ui.key` waits until the key reached the busy tool:
/// C pressed while an arc is dragged out closes the arc drawn on release.
#[test]
fn a_pointer_release_after_a_key_waits_for_the_key() {
    let (tx, rx) = std::sync::mpsc::channel();
    let mut app = VectorcraftApp::new(Session::new(), Default::default()).with_control(rx);
    app.run("file.new", json!({"width": 300, "height": 300})).unwrap();
    app.run("tool.select", json!({"tool": "arc"})).unwrap();
    let ctx = crate::testing::ui_context();
    key_frame(&mut app, &ctx, vec![]);
    control(&mut app, &ctx, "ui.pointer", json!({"events": [{"kind": "down", "x": 100, "y": 100}, {"kind": "drag", "x": 200, "y": 180}]}));
    let (key, _key_reply) = ControlRequest::new("ui.key", json!({"key": "c"}));
    let (up, up_reply) = ControlRequest::new("ui.pointer", json!({"events": [{"kind": "up", "x": 200, "y": 180}]}));
    tx.send(key).unwrap();
    tx.send(up).unwrap();
    let mut released = None;
    for _ in 0..8 {
        key_frame(&mut app, &ctx, vec![]);
        if let Ok(r) = up_reply.try_recv() {
            released = Some(r);
            break;
        }
    }
    let r = released.expect("the release ran");
    assert_eq!(r["ok"], true, "{r}");
    let document = app.session.active().unwrap();
    let arc = *document.selection.objects.last().expect("the arc drawn on release");
    let closed = document.doc.node(arc).unwrap().path_data().unwrap().subpaths[0].closed;
    assert!(closed, "C reached the Arc tool before the release");
}
