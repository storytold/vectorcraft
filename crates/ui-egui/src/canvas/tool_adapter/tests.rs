use craft::behavior::{CanvasView, PointerSample};
use craft::ui::canvas::{CanvasSpace, ToolContext, ToolPointer};
use vectorcraft_engine::Session;
use vectorcraft_tools::PointerKind;

use super::*;
use crate::VectorcraftApp;

include!("../../tests/support/canvas/tool_adapter/tests.rs");

fn context(view: CanvasView) -> ToolContext<'static> {
    ToolContext::new(view.rect, Some(CanvasSpace::new(view, 1.0)))
}

fn view() -> CanvasView {
    CanvasView::new(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(400.0, 300.0)), Point::new(100.0, 100.0), 2.0)
}

/// The event carries the document point under the pointer and its pressure, whatever its kind.
#[test]
fn a_pointer_event_carries_the_document_point_and_pressure() {
    let view = view();
    let cx = context(view);
    let at = egui::pos2(250.0, 175.0);
    let pointer = ToolPointer::new(at, craft::behavior::PointerButton::Primary, 0.0).sample(PointerSample::new(0.5));
    for kind in [PointerKind::Down, PointerKind::Drag, PointerKind::Up, PointerKind::Move, PointerKind::DoubleClick, PointerKind::TripleClick] {
        let ev = pointer_event(kind, &pointer, &cx);
        assert_eq!(ev.kind, kind);
        assert_eq!(ev.pos, view.to_doc(at));
        assert_eq!(ev.pressure, 0.5);
        assert_eq!(ev.pen, None, "a mouse has no pose");
    }
}

/// A pick that consumed a press is not a click of the run: pick, then a single, then a double.
#[test]
fn a_consumed_pick_does_not_count_toward_the_click_run() {
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.ui.trace_pick_clicks = 1;
    assert_eq!(run_clicks(&mut app, 2), 1);
    assert_eq!(run_clicks(&mut app, 3), 2);
    assert_eq!(run_clicks(&mut app, 1), 1, "a lone press starts a new run");
    assert_eq!(app.ui.trace_pick_clicks, 0);
}

/// A frame where the canvas does not run, as with a dialog or another tab in front.
fn frame_without_canvas(ctx: &egui::Context, events: Vec<egui::Event>) {
    let raw =
        egui::RawInput { screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(800.0, 600.0))), events, ..Default::default() };
    let mut out = ctx.run_ui(raw, |_| {});
    out.textures_delta.clear();
}

fn space_key(pressed: bool) -> egui::Event {
    egui::Event::Key { key: egui::Key::Space, physical_key: None, pressed, repeat: false, modifiers: egui::Modifiers::NONE }
}

/// Space let go while the canvas is away for long enough that the shortcut board drops its queued release (two
/// frames) ends the momentary Hand at the canvas's next pass, and Space still held across such frames keeps it. The
/// Rectangle tool runs through the session's tool, and the Zoom tool through the framework's.
#[test]
fn space_let_go_while_the_canvas_is_away_ends_the_momentary_hand() {
    for tool in ["rectangle", "zoom"] {
        let mut app = VectorcraftApp::new(Session::new(), Default::default());
        app.run("file.new", serde_json::json!({"width": 400, "height": 300})).unwrap();
        app.select_tool(tool);
        let ctx = crate::testing::ui_context();
        frame(&mut app, &ctx, vec![]);
        frame(&mut app, &ctx, vec![space_key(true)]);
        frame(&mut app, &ctx, vec![]);
        assert!(view_tool_held(&app), "{tool}: Space down holds the Hand");
        frame_without_canvas(&ctx, vec![]);
        frame_without_canvas(&ctx, vec![]);
        frame(&mut app, &ctx, vec![]);
        assert!(view_tool_held(&app), "{tool}: Space still down keeps the Hand across frames without the canvas");
        frame_without_canvas(&ctx, vec![space_key(false)]);
        frame_without_canvas(&ctx, vec![]);
        frame(&mut app, &ctx, vec![]);
        assert!(!view_tool_held(&app), "{tool}: Space let go while the canvas was away ends the Hand");
    }
}

/// When Space auto-repeats while the momentary Hand's press is down.
#[derive(Clone, Copy, Debug)]
enum SpaceRepeat {
    /// After the pointer has moved part of the way.
    MidDrag,
    /// Right after the press, before the pointer moves.
    AfterPress,
    /// During a click: the pointer goes up where it went down.
    DuringClick,
}

/// Holds Space over the canvas with the Rectangle tool, presses, lets Space auto-repeat at `repeat`, and lets Space go
/// before the release (`space_up_first`) or after it. Once both Space and the button are up, the Hand is no longer
/// held: a drag after that draws a rectangle and leaves the view where it was.
fn space_repeat_then_release(repeat: SpaceRepeat, space_up_first: bool) {
    let case = format!("{repeat:?}, Space up before the release {space_up_first}");
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.run("file.new", serde_json::json!({"width": 400, "height": 300})).unwrap();
    app.select_tool("rectangle");
    let ctx = crate::testing::ui_context();
    frame(&mut app, &ctx, vec![]);
    let view = app.canvas_view().unwrap();
    let start = view.to_screen(Point::new(150.0, 100.0));
    let end = view.to_screen(Point::new(250.0, 200.0));
    let button = |pos, pressed| egui::Event::PointerButton { pos, button: egui::PointerButton::Primary, pressed, modifiers: Default::default() };
    let space_repeat = || {
        vec![
            egui::Event::Key { key: egui::Key::Space, physical_key: None, pressed: true, repeat: true, modifiers: egui::Modifiers::NONE },
            egui::Event::Text(" ".into()),
        ]
    };
    frame(&mut app, &ctx, vec![egui::Event::PointerMoved(start)]);
    frame(&mut app, &ctx, vec![space_key(true)]);
    frame(&mut app, &ctx, vec![]);
    assert!(view_tool_held(&app), "{case}: Space down holds the Hand");
    frame(&mut app, &ctx, vec![button(start, true)]);
    let up_at = match repeat {
        SpaceRepeat::MidDrag => {
            frame(&mut app, &ctx, vec![egui::Event::PointerMoved(start.lerp(end, 0.5))]);
            frame(&mut app, &ctx, space_repeat());
            frame(&mut app, &ctx, vec![egui::Event::PointerMoved(end)]);
            end
        }
        SpaceRepeat::AfterPress => {
            frame(&mut app, &ctx, space_repeat());
            frame(&mut app, &ctx, vec![egui::Event::PointerMoved(end)]);
            end
        }
        SpaceRepeat::DuringClick => {
            frame(&mut app, &ctx, space_repeat());
            start
        }
    };
    if space_up_first {
        frame(&mut app, &ctx, vec![space_key(false)]);
        frame(&mut app, &ctx, vec![button(up_at, false)]);
    } else {
        frame(&mut app, &ctx, vec![button(up_at, false)]);
        frame(&mut app, &ctx, vec![space_key(false)]);
    }
    frame(&mut app, &ctx, vec![egui::Event::PointerMoved(start)]);
    frame(&mut app, &ctx, vec![]);
    assert!(!view_tool_held(&app), "{case}: the Hand ends once Space and the button are up");
    let paths = |app: &VectorcraftApp| {
        let mut n = 0;
        app.session.active().unwrap().doc.walk(|node| n += usize::from(node.path_data().is_some()));
        n
    };
    let before = (app.canvas_view().unwrap().center, paths(&app));
    assert_eq!(before.1, 0, "{case}: the Hand's drag drew nothing");
    frame(&mut app, &ctx, vec![button(start, true)]);
    frame(&mut app, &ctx, vec![egui::Event::PointerMoved(start.lerp(end, 0.5))]);
    frame(&mut app, &ctx, vec![egui::Event::PointerMoved(end)]);
    frame(&mut app, &ctx, vec![button(end, false)]);
    frame(&mut app, &ctx, vec![]);
    assert_eq!(app.canvas_view().unwrap().center, before.0, "{case}: the drag after the key is up pans nothing");
    assert_eq!(paths(&app), 1, "{case}: the drag after the key is up draws a rectangle");
}

/// A Space auto-repeat while the Hand's drag is under way, with Space let go before or after the release, does not keep
/// the momentary Hand once both are up (#10346).
#[test]
fn a_space_repeat_mid_drag_does_not_keep_the_momentary_hand() {
    for space_up_first in [false, true] {
        space_repeat_then_release(SpaceRepeat::MidDrag, space_up_first);
    }
}

/// A Space auto-repeat right after the Hand's press, before the pointer moves, does not keep the momentary Hand once
/// Space and the button are up.
#[test]
fn a_space_repeat_after_the_press_does_not_keep_the_momentary_hand() {
    for space_up_first in [false, true] {
        space_repeat_then_release(SpaceRepeat::AfterPress, space_up_first);
    }
}

/// A Space auto-repeat during a click that does not move does not keep the momentary Hand once Space and the button
/// are up.
#[test]
fn a_space_repeat_during_a_click_does_not_keep_the_momentary_hand() {
    for space_up_first in [false, true] {
        space_repeat_then_release(SpaceRepeat::DuringClick, space_up_first);
    }
}

/// A momentary Hand whose key is down at another physical position than the one its shortcut names (another keyboard
/// layout) stays held across passes while that key is down, and ends once it goes up while the canvas is away.
#[test]
fn a_momentary_hand_from_another_layout_position_lasts_while_its_key_is_down() {
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.run("file.new", serde_json::json!({"width": 400, "height": 300})).unwrap();
    app.select_tool("rectangle");
    let ctx = crate::testing::ui_context();
    let key = |pressed| egui::Event::Key {
        key: egui::Key::Space,
        physical_key: Some(egui::Key::Backtick),
        pressed,
        repeat: false,
        modifiers: egui::Modifiers::NONE,
    };
    frame(&mut app, &ctx, vec![]);
    frame(&mut app, &ctx, vec![key(true)]);
    frame(&mut app, &ctx, vec![]);
    frame(&mut app, &ctx, vec![]);
    assert!(view_tool_held(&app), "the key still down keeps the Hand");
    frame_without_canvas(&ctx, vec![key(false)]);
    frame_without_canvas(&ctx, vec![]);
    frame(&mut app, &ctx, vec![]);
    assert!(!view_tool_held(&app), "the key let go while the canvas was away ends the Hand");
}

/// The Blob Brush, the Eraser and a liquify tool give the cursor service their tip and its center mark as one cursor, as
/// wide as the tip is at the zoom, and the canvas draws no ring of its own that could trail the pointer.
#[test]
fn a_brush_tip_and_its_center_are_one_cursor() {
    use craft::behavior::{Cursor, PaintedCursor};
    for (tool, option) in [("blobBrush", "size"), ("eraser", "size"), ("warp", "diameter")] {
        let mut app = VectorcraftApp::new(Session::new(), Default::default());
        app.run("file.new", serde_json::json!({"width": 400, "height": 300})).unwrap();
        app.select_tool(tool);
        app.session.set_tool_option(option, &serde_json::json!(40));
        let ctx = crate::testing::ui_context();
        frame(&mut app, &ctx, vec![]);
        let view = app.canvas_view().unwrap();
        let at = view.to_screen(Point::new(200.0, 150.0));
        for step in [0.0, 1.0] {
            frame(&mut app, &ctx, vec![egui::Event::PointerMoved(at + egui::vec2(step, 0.0))]);
        }
        assert!(shows_tip(&ctx), "{tool}: {:?}", craft::ui::runtime::cursor::current(&ctx));
        let Some(Cursor::Painted(PaintedCursor::Circle { radius, .. })) = craft::ui::runtime::cursor::current(&ctx) else {
            panic!("{tool}: a round tip is a circle")
        };
        let want = view.to_screen(Point::new(20.0, 0.0)).x - view.to_screen(Point::ZERO).x;
        assert!((radius - want).abs() < 0.01, "{tool}: {radius} points, not {want}");
        let info = app.view_info();
        assert_eq!(app.session.overlays(info), vec![], "{tool}: the canvas draws no ring");
        // For a pointer that cannot show it, the canvas draws the ring.
        let ring = tip_on_canvas(&mut app, info, Point::new(200.0, 150.0));
        assert!(matches!(&ring[..], [vectorcraft_tools::Overlay::Path { .. }, ..]), "{tool}: {ring:?}");
    }
}

/// The system shows no cursor for a finger, so the canvas draws the brush tip under it; a desktop pen moves the cursor.
#[test]
fn a_finger_has_no_cursor_to_show_the_brush_tip() {
    use crate::touch::{Source, set_pen_seen, set_source, without_cursor};
    assert!(without_cursor(true, false), "a finger");
    assert!(!without_cursor(false, false), "a mouse");
    assert!(!without_cursor(true, true), "a desktop pen");
    set_source(Source::Pen);
    assert!(without_cursor(true, true), "a pen on a touch screen");
    set_source(Source::Mouse);
    set_pen_seen(false);
}

/// Under a finger the brush tip is the canvas's alone: the pointer does not ask for it too, since the framework would
/// paint a second ring there wherever the window takes no cursor image. A mouse after the finger has it again.
#[test]
fn a_finger_has_one_brush_tip() {
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.run("file.new", serde_json::json!({"width": 400, "height": 300})).unwrap();
    app.select_tool("eraser");
    app.session.set_tool_option("size", &serde_json::json!(40));
    let ctx = crate::testing::ui_context();
    frame(&mut app, &ctx, vec![]);
    let at = app.canvas_view().unwrap().to_screen(Point::new(200.0, 150.0));
    frame(&mut app, &ctx, vec![egui::Event::PointerMoved(at)]);
    assert!(shows_tip(&ctx) && pointer_shows_tip(&app, &ctx), "a mouse");
    let touch = |phase| egui::Event::Touch { device_id: egui::TouchDeviceId(1), id: egui::TouchId(1), phase, pos: at, force: None };
    frame(&mut app, &ctx, vec![touch(egui::TouchPhase::Start), egui::Event::PointerMoved(at)]);
    assert!(!shows_tip(&ctx) && !pointer_shows_tip(&app, &ctx), "a finger: {:?}", craft::ui::runtime::cursor::current(&ctx));
    let info = app.view_info();
    assert!(!tip_on_canvas(&mut app, info, Point::new(200.0, 150.0)).is_empty(), "the canvas has it");
    frame(&mut app, &ctx, vec![touch(egui::TouchPhase::End), egui::Event::PointerMoved(at)]);
    frame(&mut app, &ctx, vec![egui::Event::PointerMoved(at + egui::vec2(1.0, 0.0))]);
    assert!(shows_tip(&ctx), "the mouse again");
}

/// A plug-in's hover guides follow the pointer over the canvas except during Presentation Mode, a held button or a popup.
#[test]
fn a_plugin_tool_hovers_until_the_pointer_leaves_or_a_popup_opens() {
    use craft::ui::contract::{Bind, Show as _, ShowContainer as _};
    use craft::ui::display::Text;
    use craft::ui::popover::Popover;

    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.run("file.new", serde_json::json!({"width": 400, "height": 300})).unwrap();
    let (id, permissions) = ("test.ui.tool.hovers", serde_json::json!(["ui.tool", "ui.hover"]));
    let manifest = serde_json::json!({
        "id": id, "name": "Ray", "version": "1.0.0", "abi": 1, "api": 10, "kind": "tool", "toolGroup": "rectangle", "permissions": permissions,
    });
    let answers = [("hover", r#"{"guides":[{"points":[[0,0],[50,50]],"dashed":true}]}"#), ("hoverEnd", ""), ("down", "")];
    let module = wat::parse_str(vectorcraft_plugins::wat::tool(&manifest.to_string(), &answers)).unwrap();
    app.session.allow_plugin_grants_from_requests();
    let data = vectorcraft_format::base64_encode(&module);
    app.run("plugin.install", serde_json::json!({"dataBase64": data, "grant": permissions, "replace": true})).unwrap();
    app.run("tool.select", serde_json::json!({"tool": format!("plugin.{id}")})).unwrap();

    let ctx = crate::testing::ui_context();
    let step = |app: &mut VectorcraftApp, popup: bool, events: Vec<egui::Event>| {
        let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(800.0, 600.0));
        let mut control = None;
        crate::testing::part_frame(app, &ctx, egui::RawInput { screen_rect: Some(screen), events, ..Default::default() }, |app, ui| {
            if popup {
                Popover::new("Options", Bind::given(true)).at_point(egui::pos2(600.0, 450.0)).show(ui, |ui, _| {
                    Text::new("Elsewhere").show(ui);
                });
            }
            control = Some(ui.button("Other control"));
            crate::canvas::show(app, ui);
        });
        control.unwrap()
    };
    let guides = |app: &mut VectorcraftApp| {
        let view = app.view_info();
        app.session.overlays(view).iter().filter(|o| matches!(o, vectorcraft_tools::Overlay::Path { dashed: true, .. })).count()
    };
    for _ in 0..3 {
        step(&mut app, false, vec![]);
    }
    let at = app.canvas_view().unwrap().to_screen(Point::new(100.0, 100.0));
    let moved = |by: f32| vec![egui::Event::PointerMoved(at + egui::vec2(by, 0.0))];
    let elsewhere = step(&mut app, false, moved(0.0)).rect.center();
    assert_eq!(guides(&mut app), 1, "over the canvas");
    let button = |pos, pressed| egui::Event::PointerButton { pos, button: egui::PointerButton::Primary, pressed, modifiers: Default::default() };
    step(&mut app, false, vec![egui::Event::PointerMoved(elsewhere)]);
    assert!(step(&mut app, false, vec![button(elsewhere, true)]).is_pointer_button_down_on());
    step(&mut app, false, moved(1.0));
    assert_eq!(guides(&mut app), 0, "the button is held after a press on another control");
    step(&mut app, false, vec![button(at + egui::vec2(1.0, 0.0), false)]);
    step(&mut app, false, moved(2.0));
    assert_eq!(guides(&mut app), 1, "hover resumes after release");
    for _ in 0..2 {
        step(&mut app, true, vec![]);
    }
    step(&mut app, true, moved(3.0));
    assert_eq!(guides(&mut app), 0, "a popup is open");
    for _ in 0..3 {
        step(&mut app, false, vec![]);
    }
    step(&mut app, false, moved(6.0));
    assert_eq!(guides(&mut app), 1, "the popup closed");
    app.ui.screen_mode = 3;
    step(&mut app, false, moved(9.0));
    assert_eq!(guides(&mut app), 0, "Presentation Mode");
    app.ui.screen_mode = 0;
    step(&mut app, false, vec![]);
    step(&mut app, false, moved(12.0));
    assert_eq!(guides(&mut app), 1, "back from it");
    step(&mut app, false, vec![egui::Event::PointerGone]);
    assert_eq!(guides(&mut app), 0, "the pointer left");
    step(&mut app, false, moved(15.0));
    // Two failed gestures leave the next failed hoverEnd able to stop the tool.
    let view = app.view_info();
    for _ in 0..2 {
        for kind in [PointerKind::Down, PointerKind::Up] {
            app.session.pointer(&PointerEvent::new(kind, 100.0, 100.0), view).unwrap();
        }
    }
    step(&mut app, false, moved(18.0));
    assert_eq!(guides(&mut app), 1);
    app.ui.screen_mode = 3;
    step(&mut app, false, vec![egui::Event::PointerGone]);
    assert_eq!(guides(&mut app), 0, "Presentation Mode with the pointer gone");
    app.ui.screen_mode = 0;
    step(&mut app, false, vec![]);
    step(&mut app, false, moved(21.0));
    assert_eq!(guides(&mut app), 1, "Presentation Mode skipped hoverEnd");
    step(&mut app, false, vec![egui::Event::PointerMoved(elsewhere), button(elsewhere, true)]);
    assert_eq!(guides(&mut app), 0, "the pointer left with a button held");
    step(&mut app, false, vec![button(elsewhere, false)]);
    step(&mut app, false, moved(24.0));
    assert_eq!(guides(&mut app), 1, "the held button skipped hoverEnd");
    app.run("plugin.remove", serde_json::json!({"id": id})).unwrap();
}

/// The moves of one frame are one hover, at the last of them, and Shift pressed under a still pointer is another.
#[test]
fn a_plugin_tool_hovers_at_the_last_move_and_again_when_shift_changes() {
    use serde_json::{Value, json};
    use vectorcraft_plugins::tool::{EventKind, Gesture};
    use vectorcraft_plugins::wat as module;

    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.run("file.new", json!({"width": 400, "height": 300})).unwrap();
    let ctx = crate::testing::ui_context();
    let step = |app: &mut VectorcraftApp, events| {
        let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(800.0, 600.0));
        let raw = egui::RawInput { screen_rect: Some(screen), events, ..Default::default() };
        crate::testing::part_frame(app, &ctx, raw, crate::canvas::show);
    };
    for _ in 0..3 {
        step(&mut app, vec![]);
    }
    let canvas = app.canvas_view().unwrap();
    let at = canvas.to_screen(Point::new(100.0, 100.0));
    let pos = canvas.to_doc(at);
    let view = app.view_info();
    let tolerance = app.session.with_tool_context(view, |cx| cx.pick_tol());
    let expected = |shift, state: Value| {
        let event =
            Gesture { kind: EventKind::Hover, press: pos, pos, shift, alt: false, cmd: false, pressure: 0.0, steps: [0, 0], tolerance, moved: false };
        json!({"event": event.to_json(), "state": state}).to_string()
    };
    let (id, permissions) = ("test.ui.tool.hover.frame", json!(["ui.tool", "ui.hover"]));
    let manifest = json!({
        "id": id, "name": "Ray", "version": "1.0.0", "abi": 1, "api": 10, "kind": "tool", "toolGroup": "rectangle", "permissions": permissions,
    });
    let mut data = String::new();
    let mut run = String::new();
    for (i, input, output) in [
        (0, expected(false, Value::Null), r#"{"state":1,"guides":[{"points":[[0,0],[5,5]],"dashed":true}]}"#),
        (1, expected(true, json!(1)), r#"{"state":2,"guides":[{"points":[[0,0],[5,5]],"dashed":true},{"points":[[0,0],[9,9]],"dashed":true}]}"#),
    ] {
        let (input_at, output_at) = (4096 + i * 1024, 4608 + i * 1024);
        data.push_str(&format!(
            r#"(data (i32.const {input_at}) "{}") (data (i32.const {output_at}) "{}")"#,
            module::string(&input),
            module::string(output),
        ));
        run.push_str(&format!(
            "(if (call $matches (local.get $in) (local.get $il) (i32.const {input_at}) (i32.const {})) (then (return (i64.const {}))))",
            input.len(),
            ((output.len() as u64) << 32) | output_at as u64,
        ));
    }
    let compare = r#"
  (func $matches (param $in i32) (param $len i32) (param $want i32) (param $n i32) (result i32) (local $i i32)
    (if (i32.ne (local.get $len) (local.get $n)) (then (return (i32.const 0))))
    (loop $next
      (if (i32.ne (i32.load8_u (i32.add (local.get $in) (local.get $i)))
                  (i32.load8_u (i32.add (local.get $want) (local.get $i)))) (then (return (i32.const 0))))
      (local.set $i (i32.add (local.get $i) (i32.const 1)))
      (br_if $next (i32.lt_u (local.get $i) (local.get $n))))
    (i32.const 1))"#;
    // An unexpected event clears the guides and leaves a state that matches neither answer.
    let fixture = module::with_imports(&manifest.to_string(), &format!("{data}{compare}"), &run, r#"{"state":-1}"#);
    let bytes = wat::parse_str(fixture).unwrap();
    app.session.allow_plugin_grants_from_requests();
    app.run("plugin.install", json!({"dataBase64": vectorcraft_format::base64_encode(&bytes), "grant": permissions, "replace": true})).unwrap();
    app.run("tool.select", json!({"tool": format!("plugin.{id}")})).unwrap();
    let guides = |app: &mut VectorcraftApp| {
        let view = app.view_info();
        app.session.overlays(view).iter().filter(|o| matches!(o, vectorcraft_tools::Overlay::Path { dashed: true, .. })).count()
    };
    let moves = [20.0, 10.0, 0.0].map(|dx| egui::Event::PointerMoved(at - egui::vec2(dx, 0.0))).to_vec();
    step(&mut app, moves);
    assert_eq!(guides(&mut app), 1, "only the last position was sent");
    step(&mut app, vec![egui::Event::ModifiersChanged(egui::Modifiers::SHIFT)]);
    assert_eq!(guides(&mut app), 2, "the same position was sent once with Shift");
    app.run("plugin.remove", json!({"id": id})).unwrap();
}

/// The moves of a Pencil stroke that leaves the canvas still reach it together: no art is carried, so a pass of 4 moves
/// off the canvas previews the stroke once, as a pass of one move does.
#[test]
fn a_pencil_pass_of_four_moves_off_the_canvas_previews_once() {
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.run("file.new", serde_json::json!({"width": 400, "height": 300})).unwrap();
    app.select_tool("pencil");
    let ctx = crate::testing::ui_context();
    frame(&mut app, &ctx, vec![]);
    let view = app.canvas_view().unwrap();
    let right = view.rect.max.x;
    let y = view.rect.center().y;
    let off = |i: u32| egui::Event::PointerMoved(egui::pos2(right + 8.0 + 6.0 * i as f32, y + 4.0 * (i % 3) as f32));
    let start = egui::pos2(right - 60.0, y);
    let button = |pos, pressed| egui::Event::PointerButton { pos, button: egui::PointerButton::Primary, pressed, modifiers: Default::default() };
    frame(&mut app, &ctx, vec![egui::Event::PointerMoved(start), button(start, true)]);
    frame(&mut app, &ctx, vec![egui::Event::PointerMoved(start + egui::vec2(30.0, 0.0))]);
    let revision = |app: &VectorcraftApp| app.session.active().unwrap().revision;
    let before = revision(&app);
    frame(&mut app, &ctx, vec![off(0)]);
    let one = revision(&app) - before;
    assert!(one > 0, "a pass of one move off the canvas previews the stroke");
    let before = revision(&app);
    frame(&mut app, &ctx, (1..=4).map(off).collect());
    assert_eq!(revision(&app) - before, one, "a pass of 4 moves off the canvas previews the stroke once");
    assert!(craft::ui::runtime::drag::active::<crate::canvas::drops::CarriedArt>(&ctx).is_none(), "a stroke carries no art");
}

fn run_canvas(app: &mut VectorcraftApp, ctx: &egui::Context, events: Vec<egui::Event>) -> Vec<egui::Shape> {
    let raw =
        egui::RawInput { screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(800.0, 600.0))), events, ..Default::default() };
    let mut out = ctx.run_ui(raw, |ui| crate::canvas::show(app, ui));
    out.textures_delta.clear();
    out.shapes.into_iter().map(|c| c.shape).collect()
}

fn collect_texts(shapes: &[egui::Shape], out: &mut Vec<String>) {
    for s in shapes {
        match s {
            egui::Shape::Text(t) => out.push(t.galley.text().to_owned()),
            egui::Shape::Vec(v) => collect_texts(v, out),
            _ => {}
        }
    }
}

fn has_compass_rose(shapes: &[egui::Shape]) -> bool {
    shapes.iter().any(|s| match s {
        egui::Shape::Path(p) => p.closed && p.points.len() == 16,
        egui::Shape::Vec(v) => has_compass_rose(v),
        _ => false,
    })
}

fn degree_readouts(shapes: &[egui::Shape]) -> Vec<String> {
    let mut texts = Vec::new();
    collect_texts(shapes, &mut texts);
    texts.into_iter().filter(|t| t.contains('°')).collect()
}

#[test]
fn rotate_view_drag_shows_angle_guide_without_compass_or_cursor_readout() {
    let units_for = |tag: &str| {
        let words = std::sync::Arc::new(craft::ui::runtime::env::Words::english());
        craft::ui::runtime::env::Units::new(
            std::sync::Arc::new(craft::i18n::Format::from_tag(tag)),
            words.set::<craft::ui::runtime::env::UnitWords>(),
            words,
            craft::ui::runtime::env::PointSize::default(),
        )
    };
    let en = units_for("en-US");
    let de = units_for("de-DE");
    assert_eq!(format_rotate_degrees(&en, 0.0), "0°");
    assert_eq!(format_rotate_degrees(&en, -0.02), "0°");
    assert_eq!(format_rotate_degrees(&en, 45.0), "45°");
    assert_eq!(format_rotate_degrees(&en, -12.5), "-12.5°");
    assert_eq!(format_rotate_degrees(&de, -12.5), "-12,5°");

    // Signed sweep stays on the drag side at 165° and 180° in both directions, with and without flip_x.
    assert!((rotate_guide_sweep(165.0, 1.0, false).to_degrees() - 165.0).abs() < 1e-6);
    assert!((rotate_guide_sweep(180.0, 1.0, false).to_degrees() - 180.0).abs() < 1e-6);
    assert!((rotate_guide_sweep(-165.0, -1.0, false).to_degrees() + 165.0).abs() < 1e-6);
    assert!((rotate_guide_sweep(-180.0, -1.0, false).to_degrees() + 180.0).abs() < 1e-6);
    assert!((rotate_guide_sweep(165.0, 1.0, true).to_degrees() + 165.0).abs() < 1e-6);
    assert!((rotate_guide_sweep(180.0, 1.0, true).to_degrees() + 180.0).abs() < 1e-6);
    assert!((rotate_guide_sweep(-165.0, -1.0, true).to_degrees() - 165.0).abs() < 1e-6);
    assert!((rotate_guide_sweep(-180.0, -1.0, true).to_degrees() - 180.0).abs() < 1e-6);

    // Plain Rotate View drag queues arrow keys; momentary Space+Shift refuses them.
    let mut plain = RotateViewCanvasTool::default();
    let mut cx = context(view());
    let nudge = ToolKey::nudge(egui::vec2(1.0, 0.0), craft::keymap::Mods::NONE);
    assert!(plain.key(&nudge, &mut cx), "plain Rotate View drag queues arrow keys");
    assert_eq!(plain.1.len(), 1);

    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.run("file.new", serde_json::json!({"width": 400, "height": 300})).unwrap();
    app.select_tool("rotateView");
    let ctx = crate::testing::ui_context();
    run_canvas(&mut app, &ctx, vec![]);

    let center = app.canvas_view().unwrap().rect.center();
    let start = center + egui::vec2(0.0, -80.0);
    let end = center + egui::vec2(80.0, 0.0);
    let button = |pos, pressed| egui::Event::PointerButton { pos, button: egui::PointerButton::Primary, pressed, modifiers: Default::default() };

    run_canvas(&mut app, &ctx, vec![egui::Event::PointerMoved(start), button(start, true)]);
    let during = run_canvas(&mut app, &ctx, vec![egui::Event::PointerMoved(end)]);
    let rot = app.canvas_view().unwrap().rotation;
    assert!((rot - 90.0).abs() < 1.0, "expected ~90° rotation, got {rot}");
    assert!(!has_compass_rose(&during), "compass rose must not be drawn while dragging");
    let readouts = degree_readouts(&during);
    assert_eq!(readouts.len(), 1, "exactly one degree readout (no cursor-tracking duplicate): {readouts:?}");

    let after = run_canvas(&mut app, &ctx, vec![button(end, false)]);
    let after_readouts = degree_readouts(&after);
    assert!(after_readouts.is_empty(), "angle guide hides on release: {after_readouts:?}");
}

#[test]
fn shift_space_momentary_rotate_view_uses_angle_guide() {
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.run("file.new", serde_json::json!({"width": 400, "height": 300})).unwrap();
    app.select_tool("selection");
    let ctx = crate::testing::ui_context();
    run_canvas(&mut app, &ctx, vec![]);

    let shift = egui::Modifiers::SHIFT;
    let key = |k, pressed, modifiers| egui::Event::Key { key: k, physical_key: Some(k), pressed, repeat: false, modifiers };
    let center = app.canvas_view().unwrap().rect.center();
    let start = center + egui::vec2(0.0, -80.0);
    let end = center + egui::vec2(80.0, 0.0);
    let button = |pos, pressed| egui::Event::PointerButton { pos, button: egui::PointerButton::Primary, pressed, modifiers: shift };

    run_canvas(&mut app, &ctx, vec![key(egui::Key::Space, true, egui::Modifiers::NONE)]);
    assert!(view_tool_held(&app), "Space starts momentary hold");
    run_canvas(&mut app, &ctx, vec![egui::Event::PointerMoved(start), button(start, true)]);
    let during = run_canvas(&mut app, &ctx, vec![egui::Event::PointerMoved(end)]);
    let rot = app.canvas_view().unwrap().rotation;
    assert!((rot - 90.0).abs() < 1.0, "expected ~90° rotation from Shift+Space drag, got {rot}");
    assert!(!has_compass_rose(&during), "Shift+Space must not draw compass rose");
    let readouts = degree_readouts(&during);
    assert_eq!(readouts.len(), 1, "exactly one degree readout: {readouts:?}");

    let after = run_canvas(&mut app, &ctx, vec![button(end, false)]);
    let after_readouts = degree_readouts(&after);
    assert!(after_readouts.is_empty(), "angle guide hides on release: {after_readouts:?}");
    run_canvas(&mut app, &ctx, vec![key(egui::Key::Space, false, egui::Modifiers::NONE)]);
    assert!(!view_tool_held(&app), "releasing Space ends momentary hold");
}

#[test]
fn momentary_rotate_view_command_uses_angle_guide() {
    use craft::ui::contract::CommandSet as _;
    fn app_run(app: &mut VectorcraftApp, ctx: &egui::Context, events: Vec<egui::Event>) -> Vec<egui::Shape> {
        let raw = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1600.0, 850.0))),
            events,
            ..Default::default()
        };
        let mut out = crate::testing::app_frame(app, ctx, raw);
        out.textures_delta.clear();
        out.shapes.into_iter().map(|c| c.shape).collect()
    }

    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.run("file.new", serde_json::json!({"width": 400, "height": 300})).unwrap();
    let overrides: craft::keymap::Overrides = serde_json::from_value(serde_json::json!({
        MomentaryCommands::RotateView.id(): "F8"
    }))
    .unwrap();
    app.shortcut_overrides = std::sync::Arc::new(overrides);
    app.select_tool("selection");
    let ctx = crate::testing::ui_context();
    app_run(&mut app, &ctx, vec![]);
    app_run(&mut app, &ctx, vec![]);

    let key = |pressed| egui::Event::Key {
        key: egui::Key::F8,
        physical_key: Some(egui::Key::F8),
        pressed,
        repeat: false,
        modifiers: egui::Modifiers::NONE,
    };
    let center = app.canvas_view().unwrap().rect.center();
    let start = center + egui::vec2(0.0, -80.0);
    let end = center + egui::vec2(80.0, 0.0);
    let button = |pos, pressed| egui::Event::PointerButton { pos, button: egui::PointerButton::Primary, pressed, modifiers: Default::default() };

    fn collect_pivot_readouts(shapes: &[egui::Shape], center: egui::Pos2, out: &mut Vec<String>) {
        for s in shapes {
            match s {
                egui::Shape::Text(t) if t.galley.text().contains('°') && t.pos.distance(center) < 120.0 => out.push(t.galley.text().to_owned()),
                egui::Shape::Vec(v) => collect_pivot_readouts(v, center, out),
                _ => {}
            }
        }
    }

    let pivot_readouts = |shapes: &[egui::Shape]| {
        let mut out = Vec::new();
        collect_pivot_readouts(shapes, center, &mut out);
        out
    };

    app_run(&mut app, &ctx, vec![key(true)]);
    app_run(&mut app, &ctx, vec![]);
    app_run(&mut app, &ctx, vec![egui::Event::PointerMoved(start), button(start, true)]);
    let during = app_run(&mut app, &ctx, vec![egui::Event::PointerMoved(end)]);
    let rot = app.canvas_view().unwrap().rotation;
    assert!((rot - 90.0).abs() < 1.0, "expected ~90° rotation from MomentaryCommands::RotateView, got {rot}");
    assert!(!has_compass_rose(&during), "MomentaryCommands::RotateView must not draw compass rose");
    let during_readouts = pivot_readouts(&during);
    assert_eq!(during_readouts.len(), 1, "exactly one angle-guide readout: {during_readouts:?}");

    let after = app_run(&mut app, &ctx, vec![button(end, false)]);
    let after_readouts = pivot_readouts(&after);
    assert!(after_readouts.is_empty(), "angle guide hides on release: {after_readouts:?}");

    // Releasing the bound key must clear the hold so the next drag belongs to Selection.
    app_run(&mut app, &ctx, vec![key(false)]);
    app_run(&mut app, &ctx, vec![]);
    assert!(!view_tool_held(&app), "releasing bound Rotate View (Hold) key ends the hold");
    let after_release_rot = app.canvas_view().unwrap().rotation;
    let next_drag = app_run(&mut app, &ctx, vec![egui::Event::PointerMoved(start), button(start, true), egui::Event::PointerMoved(end)]);
    assert_eq!(app.canvas_view().unwrap().rotation, after_release_rot, "Selection drag after release must not rotate view");
    let next_readouts = pivot_readouts(&next_drag);
    assert!(next_readouts.is_empty(), "Selection drag after release must not show angle guide: {next_readouts:?}");
    app_run(&mut app, &ctx, vec![button(end, false)]);
}

#[test]
fn shift_before_space_latches_across_frames_and_two_drags() {
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.run("file.new", serde_json::json!({"width": 400, "height": 300})).unwrap();
    app.select_tool("selection");
    let ctx = crate::testing::ui_context();
    run_canvas(&mut app, &ctx, vec![]);

    let shift = egui::Modifiers::SHIFT;
    let key = |k, pressed, modifiers| egui::Event::Key { key: k, physical_key: Some(k), pressed, repeat: false, modifiers };
    let button = |pos, pressed| egui::Event::PointerButton { pos, button: egui::PointerButton::Primary, pressed, modifiers: shift };
    let before = app.canvas_view().unwrap();
    let start = before.rect.center() + egui::vec2(0.0, -80.0);
    let mid = before.rect.center() + egui::vec2(80.0, 0.0);
    let end = before.rect.center() + egui::vec2(0.0, 80.0);

    // Frame 1: Shift alone; Frame 2: Space while Shift held; Frame 3: press and drag.
    run_canvas(&mut app, &ctx, vec![egui::Event::ModifiersChanged(shift)]);
    run_canvas(&mut app, &ctx, vec![key(egui::Key::Space, true, shift)]);
    run_canvas(&mut app, &ctx, vec![egui::Event::PointerMoved(start), button(start, true)]);
    let during1 = run_canvas(&mut app, &ctx, vec![egui::Event::PointerMoved(mid)]);
    assert!((app.canvas_view().unwrap().rotation - 90.0).abs() < 1.0, "first drag rotates ~90°");
    assert!(!has_compass_rose(&during1));
    assert_eq!(degree_readouts(&during1).len(), 1);
    run_canvas(&mut app, &ctx, vec![button(mid, false)]);

    // Second drag within the same Shift+Space hold still rotates.
    run_canvas(&mut app, &ctx, vec![egui::Event::PointerMoved(mid), button(mid, true)]);
    let during2 = run_canvas(&mut app, &ctx, vec![egui::Event::PointerMoved(end)]);
    assert!((app.canvas_view().unwrap().rotation - 180.0).abs() < 1.0, "second drag rotates to ~180°");
    assert_eq!(degree_readouts(&during2).len(), 1);
    run_canvas(&mut app, &ctx, vec![button(end, false), key(egui::Key::Space, false, shift)]);
    run_canvas(&mut app, &ctx, vec![egui::Event::ModifiersChanged(egui::Modifiers::NONE)]);
    assert_eq!(app.canvas_view().unwrap().center, before.center, "must not pan");
}

#[test]
fn finger_after_pen_with_shift_space_pans_instead_of_rotating() {
    struct TouchReset;
    impl Drop for TouchReset {
        fn drop(&mut self) {
            crate::touch::set_source(crate::touch::Source::Mouse);
            crate::touch::set_pen_seen(false);
        }
    }

    let _guard = TouchReset;
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.run("file.new", serde_json::json!({"width": 400, "height": 300})).unwrap();
    app.select_tool("selection");
    let ctx = crate::testing::ui_context();
    run_canvas(&mut app, &ctx, vec![]);

    crate::touch::set_pen_seen(true);
    crate::touch::set_source(crate::touch::Source::Finger);
    let shift = egui::Modifiers::SHIFT;
    let key = |k, pressed, modifiers| egui::Event::Key { key: k, physical_key: Some(k), pressed, repeat: false, modifiers };
    let button = |pos, pressed| egui::Event::PointerButton { pos, button: egui::PointerButton::Primary, pressed, modifiers: shift };
    let before = app.canvas_view().unwrap();
    let start = before.rect.center() + egui::vec2(0.0, -80.0);
    let end = before.rect.center() + egui::vec2(80.0, 0.0);

    run_canvas(&mut app, &ctx, vec![key(egui::Key::Space, true, shift), egui::Event::PointerMoved(start), button(start, true)]);
    let during = run_canvas(&mut app, &ctx, vec![egui::Event::PointerMoved(end)]);
    assert_eq!(app.canvas_view().unwrap().rotation, before.rotation, "finger after pen must not rotate");
    assert!(degree_readouts(&during).is_empty(), "finger after pen must not show angle guide");
    run_canvas(&mut app, &ctx, vec![button(end, false), key(egui::Key::Space, false, egui::Modifiers::NONE)]);
}

#[test]
fn shift_space_same_pass_press_rotates_and_refuses_arrows() {
    let mut rotate = RotateViewCanvasTool { 5: true, ..Default::default() };
    let mut cx = context(view());
    let nudge = ToolKey::nudge(egui::vec2(1.0, 0.0), craft::keymap::Mods::NONE);
    assert!(!rotate.key(&nudge, &mut cx), "momentary Rotate View refuses arrow keys");
    assert!(rotate.1.is_empty());

    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.run("file.new", serde_json::json!({"width": 400, "height": 300})).unwrap();
    app.select_tool("selection");
    let ctx = crate::testing::ui_context();
    run_canvas(&mut app, &ctx, vec![]);

    let shift = egui::Modifiers::SHIFT;
    let key = |k, pressed, modifiers| egui::Event::Key { key: k, physical_key: Some(k), pressed, repeat: false, modifiers };
    let before = app.canvas_view().unwrap();
    let start = before.rect.center() + egui::vec2(0.0, -80.0);
    let end = before.rect.center() + egui::vec2(80.0, 0.0);
    let button = |pos, pressed| egui::Event::PointerButton { pos, button: egui::PointerButton::Primary, pressed, modifiers: shift };

    // Space + Shift + primary press all arriving in one pass must rotate, not pan.
    run_canvas(&mut app, &ctx, vec![key(egui::Key::Space, true, shift), egui::Event::PointerMoved(start), button(start, true)]);
    run_canvas(&mut app, &ctx, vec![egui::Event::PointerMoved(end)]);
    let after = app.canvas_view().unwrap();
    assert!((after.rotation - 90.0).abs() < 1.0, "expected ~90° rotation on same-pass press, got {}", after.rotation);
    assert_eq!(after.center, before.center, "same-pass Shift+Space press must not pan");
    run_canvas(&mut app, &ctx, vec![button(end, false), key(egui::Key::Space, false, egui::Modifiers::NONE)]);
}

#[test]
fn shift_space_rotates_when_rotate_view_tool_is_selected() {
    let shift = egui::Modifiers::SHIFT;
    let key = |k, pressed, modifiers| egui::Event::Key { key: k, physical_key: Some(k), pressed, repeat: false, modifiers };
    let button = |pos, pressed| egui::Event::PointerButton { pos, button: egui::PointerButton::Primary, pressed, modifiers: shift };

    for same_pass in [false, true] {
        let mut app = VectorcraftApp::new(Session::new(), Default::default());
        app.run("file.new", serde_json::json!({"width": 400, "height": 300})).unwrap();
        app.select_tool("rotateView");
        let ctx = crate::testing::ui_context();
        run_canvas(&mut app, &ctx, vec![]);

        let before = app.canvas_view().unwrap();
        let start = before.rect.center() + egui::vec2(0.0, -80.0);
        let end = before.rect.center() + egui::vec2(80.0, 0.0);

        if same_pass {
            run_canvas(&mut app, &ctx, vec![key(egui::Key::Space, true, shift), egui::Event::PointerMoved(start), button(start, true)]);
        } else {
            run_canvas(&mut app, &ctx, vec![key(egui::Key::Space, true, egui::Modifiers::NONE)]);
            run_canvas(&mut app, &ctx, vec![egui::Event::PointerMoved(start), button(start, true)]);
        }
        run_canvas(&mut app, &ctx, vec![egui::Event::PointerMoved(end)]);
        let after = app.canvas_view().unwrap();
        assert!((after.rotation - 90.0).abs() < 1.0, "same_pass={same_pass}: expected ~90° rotation, got {}", after.rotation);
        assert_eq!(after.center, before.center, "same_pass={same_pass}: Space+Shift with Rotate View selected must not pan");
        run_canvas(&mut app, &ctx, vec![button(end, false), key(egui::Key::Space, false, egui::Modifiers::NONE)]);
        let committed = app.canvas_view().unwrap();
        assert!((committed.rotation - 90.0).abs() < 1.0, "same_pass={same_pass}: committed rotation after release, got {}", committed.rotation);
        assert_eq!(committed.center, before.center, "same_pass={same_pass}: committed center after release must not pan");
    }
}
