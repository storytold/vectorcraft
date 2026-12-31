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

#[test]
fn rotate_tool_mid_drag_b_toggles_box_only_handles_repeat_and_alt_and_resets() {
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.run("file.new", json!({"width": 400, "height": 300})).unwrap();
    let id = app.run("shape.rectangle", json!({"x": 140, "y": 110, "width": 80, "height": 40})).unwrap()["id"].as_u64().unwrap();
    let node_id = vectorcraft_doc::NodeId(id);
    app.select_tool("rotate");
    let ctx = crate::testing::ui_context();
    ctx.enable_accesskit();
    let time = std::cell::Cell::new(0.0);
    let app_step = |app: &mut VectorcraftApp, events: Vec<egui::Event>| -> egui::FullOutput {
        time.set(time.get() + 0.05);
        let raw = egui::RawInput {
            events,
            focused: true,
            time: Some(time.get()),
            screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1000.0, 700.0))),
            ..Default::default()
        };
        crate::testing::app_frame(app, &ctx, raw)
    };
    let hint_text = |app: &VectorcraftApp| crate::chrome::bar_segments(app, &ctx).into_iter().map(|(s, _)| s).collect::<String>();
    let announced = |full: &egui::FullOutput, text: &str| {
        full.platform_output.accesskit_update.as_ref().is_some_and(|update| {
            update.nodes.iter().any(|(_, node)| {
                node.role() == egui::accesskit::Role::Status
                    && node.live() == Some(egui::accesskit::Live::Polite)
                    && node.label().is_some_and(|label| label.contains(text))
            })
        })
    };
    app_step(&mut app, vec![]);

    let view = app.canvas_view().unwrap();
    let start = view.to_screen(Point::new(220.0, 130.0));
    let moved = view.to_screen(Point::new(190.0, 200.0));
    let btn = |pos, pressed, modifiers| egui::Event::PointerButton { pos, button: egui::PointerButton::Primary, pressed, modifiers };
    let key_b = |pressed, repeat, key, modifiers| egui::Event::Key { key, physical_key: Some(egui::Key::B), pressed, repeat, modifiers };
    let tap_b = |key, modifiers| vec![key_b(true, false, key, modifiers), key_b(false, false, key, modifiers)];
    let esc = egui::Event::Key {
        key: egui::Key::Escape,
        physical_key: Some(egui::Key::Escape),
        pressed: true,
        repeat: false,
        modifiers: egui::Modifiers::NONE,
    };
    let esc_up = egui::Event::Key {
        key: egui::Key::Escape,
        physical_key: Some(egui::Key::Escape),
        pressed: false,
        repeat: false,
        modifiers: egui::Modifiers::NONE,
    };
    let obj_count = |app: &VectorcraftApp| app.session.doc().unwrap().doc.layers[0].children().unwrap().len();
    let node_geom = |app: &VectorcraftApp| app.session.doc().unwrap().doc.node(node_id).unwrap().geometric_bounds().unwrap();
    let box_angle = |app: &VectorcraftApp| app.session.doc().unwrap().doc.node(node_id).unwrap().bbox_angle;
    let undo_len = |app: &VectorcraftApp| app.session.doc().unwrap().history.undo.len();
    let undo_label = |app: &VectorcraftApp| app.session.doc().unwrap().history.undo.last().map(|h| h.label.clone());

    let orig_bounds = node_geom(&app);
    let orig_angle = box_angle(&app);
    let base_undo = undo_len(&app);

    // 7a. Pre-threshold B is consumed without switching to Paintbrush.
    app_step(&mut app, vec![egui::Event::PointerMoved(start), btn(start, true, egui::Modifiers::NONE)]);
    app_step(&mut app, tap_b(egui::Key::B, egui::Modifiers::NONE));
    assert_eq!(app.session.tool_id(), "rotate", "pre-threshold B must not switch to Paintbrush");
    app_step(&mut app, tap_b(egui::Key::B, egui::Modifiers::NONE));
    app_step(&mut app, vec![btn(start, false, egui::Modifiers::NONE)]);
    // Releasing the pre-threshold click placed the custom pivot at `start`; reset it to center for the drag tests.
    app.run("tool.setOption", json!({"tool": "rotate", "values": {"origin": null}})).unwrap();
    assert!(crate::chrome::hint_strings().contains(&": Toggle bounding box only  |  "));

    // 1. Default Rotate drag rotates the object.
    app_step(&mut app, vec![egui::Event::PointerMoved(start), btn(start, true, egui::Modifiers::NONE)]);
    app_step(&mut app, vec![egui::Event::PointerMoved(moved)]);
    let rotated_bounds = node_geom(&app);
    assert_ne!(rotated_bounds, orig_bounds, "default drag rotates the object");
    assert!(hint_text(&app).contains(" to rotate a copy"), "normal Rotate drag hint offers Alt copy");

    // 2. Dvorak layout pair: physical KeyB typing logical X does NOT toggle, while logical KeyB
    // (even on a different physical key like N + Shift) resets object and rotates only the bounding box.
    app_step(&mut app, tap_b(egui::Key::X, egui::Modifiers::NONE));
    assert_eq!(node_geom(&app), rotated_bounds, "physical KeyB typing X must not toggle on Dvorak");
    let on_out = app_step(
        &mut app,
        vec![egui::Event::Key {
            key: egui::Key::B,
            physical_key: Some(egui::Key::N),
            pressed: true,
            repeat: false,
            modifiers: egui::Modifiers::SHIFT,
        }],
    );
    assert_eq!(app.session.tool_id(), "rotate");
    assert_eq!(node_geom(&app), orig_bounds, "artwork resets to pre-drag orientation in box-only mode");
    assert!((box_angle(&app) - orig_angle).abs() > 1.0, "bounding box rotates in box-only mode");
    assert!(!hint_text(&app).contains(" to rotate a copy"), "box-only Rotate drag hint omits Alt copy");
    assert!(hint_text(&app).contains(": Toggle bounding box only"), "box-only Rotate drag hint keeps B toggle");
    assert!(announced(&on_out, "Rotating bounding box only"), "entering box-only mode is announced");
    let box_angle_after_on = box_angle(&app);

    // 3. Key-repeat KeyB events while held (both explicit `repeat: true` and native egui-winit `repeat: false`)
    // do not flip-flop mode; a second non-repeat B after release toggles back cleanly with zero drift.
    app_step(&mut app, vec![key_b(true, true, egui::Key::B, egui::Modifiers::NONE)]);
    app_step(&mut app, vec![key_b(true, false, egui::Key::B, egui::Modifiers::NONE)]);
    app_step(&mut app, vec![key_b(false, false, egui::Key::B, egui::Modifiers::NONE)]);
    assert_eq!(node_geom(&app), orig_bounds, "key repeat must not toggle out of box-only mode");
    assert!((box_angle(&app) - box_angle_after_on).abs() < 1e-6);

    let off_out = app_step(&mut app, tap_b(egui::Key::B, egui::Modifiers::NONE));
    assert_eq!(node_geom(&app), rotated_bounds, "toggling back restores exact object rotation with zero drift");
    assert!(hint_text(&app).contains(" to rotate a copy"), "toggling back restores Alt copy in drag hint");
    assert!(announced(&off_out, "Rotating object"), "returning to object rotation is announced");

    // 3b. Pointer-up followed by B in the same frame commits normal rotation and replays B through normal key routing.
    app_step(
        &mut app,
        vec![
            btn(moved, false, egui::Modifiers::NONE),
            key_b(true, false, egui::Key::B, egui::Modifiers::NONE),
            key_b(false, false, egui::Key::B, egui::Modifiers::NONE),
        ],
    );
    app_step(&mut app, vec![]);
    app_step(&mut app, vec![]);
    assert_eq!(app.session.tool_id(), "paintbrush", "pointer-up then B in one frame switches to Paintbrush");
    assert_eq!(node_geom(&app), rotated_bounds, "release committed normal rotation before B ran");
    app.run("edit.undo", json!({})).unwrap();
    app.select_tool("rotate");
    assert_eq!(node_geom(&app), orig_bounds);

    // 3c. Pointer-down followed by B in the same frame applies box-only mode to the new drag without switching to Paintbrush.
    app_step(
        &mut app,
        vec![
            egui::Event::PointerMoved(start),
            btn(start, true, egui::Modifiers::NONE),
            key_b(true, false, egui::Key::B, egui::Modifiers::NONE),
            egui::Event::Text("b".into()),
            key_b(false, false, egui::Key::B, egui::Modifiers::NONE),
        ],
    );
    assert_eq!(app.session.tool_id(), "rotate", "pointer-down then B in one frame must stay on Rotate");
    app_step(&mut app, vec![egui::Event::PointerMoved(moved)]);
    assert_eq!(node_geom(&app), orig_bounds, "deferred B turned the new drag into box-only mode");
    assert!((box_angle(&app) - orig_angle).abs() > 1.0);
    app_step(&mut app, vec![esc.clone(), esc_up.clone()]);
    app_step(&mut app, vec![btn(moved, false, egui::Modifiers::NONE)]);

    // 3d. Modified B release (Ctrl+B up) and focus loss without B release both clear the held latch.
    app_step(&mut app, vec![egui::Event::PointerMoved(start), btn(start, true, egui::Modifiers::NONE)]);
    app_step(&mut app, vec![egui::Event::PointerMoved(moved)]);
    app_step(&mut app, vec![key_b(true, false, egui::Key::B, egui::Modifiers::NONE)]);
    assert_eq!(node_geom(&app), orig_bounds);
    app_step(&mut app, vec![key_b(false, false, egui::Key::B, egui::Modifiers::CTRL)]);
    app_step(&mut app, vec![key_b(true, false, egui::Key::B, egui::Modifiers::NONE)]);
    assert_eq!(node_geom(&app), rotated_bounds, "releasing B with Ctrl still clears the held latch");
    app_step(&mut app, vec![egui::Event::WindowFocused(false), egui::Event::WindowFocused(true)]);
    if !app.session.pointer_held() {
        app_step(&mut app, vec![egui::Event::PointerMoved(start), btn(start, true, egui::Modifiers::NONE)]);
        app_step(&mut app, vec![egui::Event::PointerMoved(moved)]);
    }
    app_step(&mut app, vec![key_b(true, false, egui::Key::B, egui::Modifiers::NONE)]);
    assert_eq!(app.session.tool_id(), "rotate", "B after focus loss toggles Rotate drag");
    assert_eq!(node_geom(&app), orig_bounds, "focus loss clears the held latch without an intervening B release");
    assert!((box_angle(&app) - orig_angle).abs() > 1.0, "box actually rotated after focus loss");
    app_step(&mut app, vec![key_b(false, false, egui::Key::B, egui::Modifiers::NONE)]);
    app_step(&mut app, vec![esc.clone(), esc_up.clone()]);
    app_step(&mut app, vec![btn(moved, false, egui::Modifiers::NONE)]);
    assert_eq!(app.session.tool_id(), "rotate", "still rotate before 3e");

    // 3e. Down -> B -> Up in a single batch delivers the toggle cleanly without leaking to a later drag.
    app_step(
        &mut app,
        vec![
            egui::Event::PointerMoved(start),
            btn(start, true, egui::Modifiers::NONE),
            key_b(true, false, egui::Key::B, egui::Modifiers::NONE),
            key_b(false, false, egui::Key::B, egui::Modifiers::NONE),
            btn(start, false, egui::Modifiers::NONE),
        ],
    );
    assert_eq!(app.session.tool_id(), "rotate", "Down -> B -> Up in one frame must stay on Rotate");
    // PressMachine holds a same-pass release until the next frame; flush it before resetting pivot and starting the next drag.
    app_step(&mut app, vec![]);
    assert!(!app.session.pointer_held(), "3e release must finish on the following frame");
    app.run("tool.setOption", json!({"tool": "rotate", "values": {"origin": null}})).unwrap();

    // 3f. Holding B past the mouse release must not switch to Paintbrush on repeated press events (even `repeat: false`).
    app_step(&mut app, vec![egui::Event::PointerMoved(start), btn(start, true, egui::Modifiers::NONE)]);
    app_step(&mut app, vec![egui::Event::PointerMoved(moved)]);
    app_step(&mut app, vec![key_b(true, false, egui::Key::B, egui::Modifiers::NONE), egui::Event::Text("b".into())]);
    app_step(&mut app, vec![btn(moved, false, egui::Modifiers::NONE)]);
    app_step(&mut app, vec![key_b(true, false, egui::Key::B, egui::Modifiers::NONE), egui::Event::Text("b".into())]);
    assert_eq!(app.session.tool_id(), "rotate", "holding B past mouse release must stay on Rotate");
    app_step(&mut app, vec![key_b(false, false, egui::Key::B, egui::Modifiers::NONE)]);
    app.run("edit.undo", json!({})).unwrap();

    // 3g. A click outside the canvas followed by B in the same frame must not lose B to after_release.
    let outside = egui::pos2(-10.0, -10.0);
    assert!(!view.rect.contains(outside));
    assert!(!app.session.pointer_held(), "not held before 3g");
    let mut probe = egui::RawInput {
        events: vec![
            egui::Event::PointerMoved(outside),
            btn(outside, true, egui::Modifiers::NONE),
            btn(outside, false, egui::Modifiers::NONE),
            key_b(true, false, egui::Key::B, egui::Modifiers::NONE),
            key_b(false, false, egui::Key::B, egui::Modifiers::NONE),
        ],
        ..Default::default()
    };
    app.raw_input(&ctx, &mut probe);
    assert_eq!(
        probe.events.iter().filter(|e| matches!(e, egui::Event::Key { key: egui::Key::B, .. })).count(),
        2,
        "click outside canvas must leave B in raw events instead of swallowing it"
    );
    assert!(
        ctx.data(|d| d.get_temp::<Option<super::ReplayRotateB>>(egui::Id::unique("vectorcraft.rotate.box_toggle_after_release"))).flatten().is_none(),
        "click outside canvas must not arm after_release"
    );
    assert!(
        ctx.data(|d| d.get_temp::<Option<super::PendingRotateB>>(egui::Id::unique("vectorcraft.rotate.box_toggle_pending"))).flatten().is_none(),
        "click outside canvas must not arm pending"
    );
    // Feed the same batch through a full frame and flush the next frame so the key stage dispatches Paintbrush.
    app_step(&mut app, probe.events);
    app_step(&mut app, vec![]);
    assert_eq!(app.session.tool_id(), "paintbrush", "click outside canvas then B must run Paintbrush");
    app.select_tool("rotate");

    // 3h. Down -> Up -> B in one frame keeps B across the deferred release and replays it to Paintbrush.
    app_step(
        &mut app,
        vec![
            egui::Event::PointerMoved(start),
            btn(start, true, egui::Modifiers::NONE),
            btn(start, false, egui::Modifiers::NONE),
            key_b(true, false, egui::Key::B, egui::Modifiers::NONE),
            key_b(false, false, egui::Key::B, egui::Modifiers::NONE),
        ],
    );
    app_step(&mut app, vec![]);
    app_step(&mut app, vec![]);
    app_step(&mut app, vec![]);
    assert_eq!(app.session.tool_id(), "paintbrush", "Down -> Up -> B in one frame must run Paintbrush");
    app.select_tool("rotate");
    app.run("tool.setOption", json!({"tool": "rotate", "values": {"origin": null}})).unwrap();

    // 3i. Ctrl+B down followed by a plain B press (repeat: false) must not toggle mode when Ctrl is released.
    app_step(&mut app, vec![egui::Event::PointerMoved(start), btn(start, true, egui::Modifiers::NONE)]);
    app_step(&mut app, vec![egui::Event::PointerMoved(moved)]);
    assert_eq!(node_geom(&app), rotated_bounds);
    app_step(&mut app, vec![key_b(true, false, egui::Key::B, egui::Modifiers::CTRL)]);
    app_step(&mut app, vec![key_b(true, false, egui::Key::B, egui::Modifiers::NONE)]);
    assert_eq!(node_geom(&app), rotated_bounds, "releasing Ctrl after Ctrl+B must not toggle box-only mode");
    app_step(&mut app, vec![key_b(false, false, egui::Key::B, egui::Modifiers::NONE)]);
    app_step(&mut app, vec![esc.clone(), esc_up.clone()]);
    app_step(&mut app, vec![btn(moved, false, egui::Modifiers::NONE)]);

    // 3j. Down -> Up -> B in one frame over a floating panel covering the canvas must replay B to Paintbrush.
    let panel_step = |app: &mut VectorcraftApp, events: Vec<egui::Event>| {
        time.set(time.get() + 0.05);
        let raw = egui::RawInput {
            events,
            focused: true,
            time: Some(time.get()),
            screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1000.0, 700.0))),
            ..Default::default()
        };
        crate::testing::part_frame(app, &ctx, raw, |app, ui| {
            app.tick(ui.ctx());
            app.ui(ui);
            egui::Area::new(egui::Id::unique("rotate_b_cover_panel"))
                .order(egui::Order::Foreground)
                .fixed_pos(start - egui::vec2(24.0, 24.0))
                .interactable(true)
                .show(ui.ctx(), |ui| {
                    ui.allocate_exact_size(egui::vec2(48.0, 48.0), egui::Sense::click());
                });
        });
    };
    panel_step(&mut app, vec![]);
    panel_step(
        &mut app,
        vec![
            egui::Event::PointerMoved(start),
            btn(start, true, egui::Modifiers::NONE),
            btn(start, false, egui::Modifiers::NONE),
            key_b(true, false, egui::Key::B, egui::Modifiers::NONE),
            key_b(false, false, egui::Key::B, egui::Modifiers::NONE),
        ],
    );
    panel_step(&mut app, vec![]);
    panel_step(&mut app, vec![]);
    assert_eq!(app.session.tool_id(), "paintbrush", "click over floating panel covering canvas then B must run Paintbrush");
    app.select_tool("rotate");
    // Flush one normal frame without the temporary foreground panel so egui drops it before 3k clicks `start`.
    app_step(&mut app, vec![]);

    // 3j-text. Clicking a text field on a floating panel covering the canvas and typing `b`
    // (`[down, up, B down, Text("b")]`) in one frame must replay `Text("b")` into the field.
    let mut field_text = String::new();
    let edit_id = egui::Id::unique("rotate_b_cover_text_edit");
    let text_panel_step = |app: &mut VectorcraftApp, text: &mut String, events: Vec<egui::Event>| {
        time.set(time.get() + 0.05);
        let raw = egui::RawInput {
            events,
            focused: true,
            time: Some(time.get()),
            screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1000.0, 700.0))),
            ..Default::default()
        };
        crate::testing::part_frame(app, &ctx, raw, |app, ui| {
            app.tick(ui.ctx());
            app.ui(ui);
            egui::Area::new(egui::Id::unique("rotate_b_cover_text_panel"))
                .order(egui::Order::Foreground)
                .fixed_pos(start - egui::vec2(40.0, 14.0))
                .interactable(true)
                .show(ui.ctx(), |ui| {
                    ui.add_sized([120.0, 28.0], egui::TextEdit::singleline(text).id(edit_id));
                });
        });
    };
    // Two warm-up frames move the egui::Area past its initial sizing pass so it is interactable.
    text_panel_step(&mut app, &mut field_text, vec![]);
    text_panel_step(&mut app, &mut field_text, vec![]);
    text_panel_step(
        &mut app,
        &mut field_text,
        vec![
            egui::Event::PointerMoved(start),
            btn(start, true, egui::Modifiers::NONE),
            btn(start, false, egui::Modifiers::NONE),
            key_b(true, false, egui::Key::B, egui::Modifiers::NONE),
            egui::Event::Text("b".into()),
        ],
    );
    text_panel_step(&mut app, &mut field_text, vec![]);
    text_panel_step(&mut app, &mut field_text, vec![]);
    assert_eq!(field_text, "b", "replayed B and Text(\"b\") must type into the text field");
    // Restore Rotate because raw egui::TextEdit in this harness does not register OwnerClass::Text with craft focus.
    app.select_tool("rotate");
    app_step(&mut app, vec![key_b(false, false, egui::Key::B, egui::Modifiers::NONE)]);

    // 3k. PointerUp + B down in frame N, then B up in frame N+1 (replay frame): must leave b_held false
    // so the very first B press in a subsequent Rotate drag toggles box-only mode.
    app_step(&mut app, vec![egui::Event::PointerMoved(start), btn(start, true, egui::Modifiers::NONE)]);
    app_step(&mut app, vec![egui::Event::PointerMoved(moved)]);
    app_step(&mut app, vec![btn(moved, false, egui::Modifiers::NONE), key_b(true, false, egui::Key::B, egui::Modifiers::NONE)]);
    app_step(&mut app, vec![key_b(false, false, egui::Key::B, egui::Modifiers::NONE)]);
    app_step(&mut app, vec![]);
    assert_eq!(app.session.tool_id(), "paintbrush", "Up + B down then next-frame B up must run Paintbrush");
    app.run("edit.undo", json!({})).unwrap();
    app.select_tool("rotate");
    app_step(&mut app, vec![egui::Event::PointerMoved(start), btn(start, true, egui::Modifiers::NONE)]);
    app_step(&mut app, vec![egui::Event::PointerMoved(moved)]);
    assert_eq!(node_geom(&app), rotated_bounds);
    app_step(&mut app, tap_b(egui::Key::B, egui::Modifiers::NONE));
    assert_eq!(node_geom(&app), orig_bounds, "first B in next Rotate drag must toggle box-only mode");
    assert!((box_angle(&app) - orig_angle).abs() > 1.0);
    app_step(&mut app, vec![esc.clone(), esc_up.clone()]);
    app_step(&mut app, vec![btn(moved, false, egui::Modifiers::NONE)]);

    // 3l. Quick click ([Down, Up]) in one frame followed by [B down, B up] in the next frame
    // while PressMachine is still holding the deferred release must replay B to Paintbrush.
    app_step(&mut app, vec![egui::Event::PointerMoved(start), btn(start, true, egui::Modifiers::NONE), btn(start, false, egui::Modifiers::NONE)]);
    app_step(&mut app, tap_b(egui::Key::B, egui::Modifiers::NONE));
    app_step(&mut app, vec![]);
    app_step(&mut app, vec![]);
    assert_eq!(app.session.tool_id(), "paintbrush", "quick click followed by next-frame B must run Paintbrush");
    app.select_tool("rotate");
    app.run("tool.setOption", json!({"tool": "rotate", "values": {"origin": null}})).unwrap();

    // Restore a fresh active normal drag for the Esc and Alt+B checks below.
    app_step(&mut app, vec![egui::Event::PointerMoved(start), btn(start, true, egui::Modifiers::NONE)]);
    app_step(&mut app, vec![egui::Event::PointerMoved(moved)]);
    assert_eq!(node_geom(&app), rotated_bounds);

    // 5. Canceling (Esc) restores both artwork and bounding-box snapshots with zero undo entry,
    // and must not announce "Rotating object".
    app_step(&mut app, tap_b(egui::Key::B, egui::Modifiers::NONE));
    assert!((box_angle(&app) - orig_angle).abs() > 1.0);
    let esc_out = app_step(&mut app, vec![esc.clone(), esc_up.clone()]);
    assert!(!announced(&esc_out, "Rotating object"), "Esc canceling a box-only drag must not announce Rotating object");
    assert_eq!(node_geom(&app), orig_bounds);
    assert!((box_angle(&app) - orig_angle).abs() < 1e-6);
    assert_eq!(undo_len(&app), base_undo, "Esc adds no undo step");

    // 4 & 6. Alt + B during drag does not duplicate on release; commits one "Rotate Bounding Box" undo step;
    // next drag rotates the object by default.
    app_step(&mut app, vec![egui::Event::PointerMoved(start), btn(start, true, egui::Modifiers::ALT)]);
    app_step(&mut app, vec![egui::Event::ModifiersChanged(egui::Modifiers::ALT), egui::Event::PointerMoved(moved)]);
    assert_eq!(obj_count(&app), 2, "Alt-drag previews a copy in normal mode");
    app_step(&mut app, tap_b(egui::Key::B, egui::Modifiers::ALT));
    assert_eq!(obj_count(&app), 1, "box-only mode suppresses active Alt copy preview");
    assert_eq!(node_geom(&app), orig_bounds);
    let committed_box_angle = box_angle(&app);
    assert!((committed_box_angle - orig_angle).abs() > 1.0);
    app_step(&mut app, vec![btn(moved, false, egui::Modifiers::ALT)]);
    assert_eq!(obj_count(&app), 1, "releasing in box-only mode with Alt held must never duplicate");
    assert_eq!(undo_len(&app), base_undo + 1);
    assert_eq!(undo_label(&app).as_deref(), Some("Rotate Bounding Box"));
    assert!((box_angle(&app) - committed_box_angle).abs() < 1e-6);

    // Next drag rotates the object by default (box_only auto-reset).
    app_step(
        &mut app,
        vec![egui::Event::ModifiersChanged(egui::Modifiers::NONE), egui::Event::PointerMoved(start), btn(start, true, egui::Modifiers::NONE)],
    );
    app_step(&mut app, vec![egui::Event::PointerMoved(moved)]);
    assert_ne!(node_geom(&app), orig_bounds, "next drag rotates the object by default");
    app_step(&mut app, vec![esc, esc_up]);
    app_step(&mut app, vec![btn(moved, false, egui::Modifiers::NONE)]);

    // 7b. Idle B still switches to the Paintbrush tool.
    app_step(&mut app, tap_b(egui::Key::B, egui::Modifiers::NONE));
    assert_eq!(app.session.tool_id(), "paintbrush", "idle B must switch to Paintbrush");
}

#[test]
fn rotate_tool_mid_drag_b_works_in_floating_document_window() {
    let mut h = crate::panel_docking::native_tests::Harness::new();
    let ctx = h.ctx();
    if !craft::ui::runtime::windows::WindowHost::of(&ctx).viewports_available() {
        // test-lint: allow early-return Wayland lacks separate OS viewports
        return;
    }
    h.app.run("file.new", json!({"width": 400, "height": 300})).unwrap();
    let id = h.app.run("shape.rectangle", json!({"x": 140, "y": 110, "width": 80, "height": 40})).unwrap()["id"].as_u64().unwrap();
    let node_id = vectorcraft_doc::NodeId(id);
    let window = h.float_document();
    h.app.select_tool("rotate");
    h.events_in(window, vec![]);

    let view = h.app.canvas_view().unwrap();
    let start = view.to_screen(Point::new(220.0, 130.0));
    let moved = view.to_screen(Point::new(190.0, 200.0));
    let btn = |pos, pressed| egui::Event::PointerButton { pos, button: egui::PointerButton::Primary, pressed, modifiers: egui::Modifiers::NONE };
    let key_b =
        |pressed, repeat| egui::Event::Key { key: egui::Key::B, physical_key: Some(egui::Key::B), pressed, repeat, modifiers: egui::Modifiers::NONE };
    let node_geom = |app: &VectorcraftApp| app.session.doc().unwrap().doc.node(node_id).unwrap().geometric_bounds().unwrap();
    let box_angle = |app: &VectorcraftApp| app.session.doc().unwrap().doc.node(node_id).unwrap().bbox_angle;

    let orig_bounds = node_geom(&h.app);
    let orig_angle = box_angle(&h.app);

    h.events_in(window, vec![egui::Event::PointerMoved(start), btn(start, true)]);
    h.events_in(window, vec![egui::Event::PointerMoved(moved)]);
    let rotated_bounds = node_geom(&h.app);
    assert_ne!(rotated_bounds, orig_bounds, "default Rotate drag rotates art in a floating document window");

    // Pressing B in the floating document (which skips raw_input_hook) toggles box-only mode.
    h.events_in(window, vec![key_b(true, false)]);
    assert_eq!(h.app.session.tool_id(), "rotate", "mid-drag B in floating window must stay on Rotate");
    assert_eq!(node_geom(&h.app), orig_bounds, "art stays at pre-drag orientation in floating window box-only mode");
    assert!((box_angle(&h.app) - orig_angle).abs() > 1.0, "bounding box turns in floating window box-only mode");
    let box_angle_after_on = box_angle(&h.app);

    // Held repeats (explicit repeat: true and native repeat: false) must not flip-flop mode.
    h.events_in(window, vec![key_b(true, true)]);
    h.events_in(window, vec![key_b(true, false)]);
    assert_eq!(node_geom(&h.app), orig_bounds, "key repeat must not flip-flop floating window box-only mode");
    assert!((box_angle(&h.app) - box_angle_after_on).abs() < 1e-6);

    // Releasing and pressing B again toggles back to object rotation cleanly.
    h.events_in(window, vec![key_b(false, false)]);
    h.events_in(window, vec![key_b(true, false), key_b(false, false)]);
    assert_eq!(node_geom(&h.app), rotated_bounds, "second B press restores exact object rotation in floating window");
    h.events_in(window, vec![btn(moved, false)]);

    // With hold_tool_keys off, holding B past mouse release in a floating window must keep Rotate
    // active on repeated B presses, then allow idle B to choose Paintbrush once B is released.
    h.app.run("edit.undo", json!({})).unwrap();
    h.app.session.prefs.hold_tool_keys = false;
    h.events_in(window, vec![egui::Event::PointerMoved(start), btn(start, true)]);
    h.events_in(window, vec![egui::Event::PointerMoved(moved)]);
    h.events_in(window, vec![key_b(true, false)]);
    assert_eq!(node_geom(&h.app), orig_bounds, "box-only active before release");
    h.events_in(window, vec![btn(moved, false)]);
    h.events_in(window, vec![key_b(true, false)]);
    h.events_in(window, vec![]);
    assert_eq!(h.app.session.tool_id(), "rotate", "holding B past mouse release in floating window must stay on Rotate");
    h.events_in(window, vec![key_b(false, false)]);
    h.events_in(window, vec![key_b(true, false), key_b(false, false)]);
    h.events_in(window, vec![]);
    assert_eq!(h.app.session.tool_id(), "paintbrush", "idle B after releasing held B in floating window switches to Paintbrush");

    // In a floating window, [B down, B up, pointer up] in one frame during a drag must toggle
    // box-only before the release commits (art stays at orig_bounds, bounding box turns).
    h.app.run("edit.undo", json!({})).unwrap();
    h.app.select_tool("rotate");
    assert_eq!(node_geom(&h.app), orig_bounds);
    assert!((box_angle(&h.app) - orig_angle).abs() < 1e-6);
    h.events_in(window, vec![egui::Event::PointerMoved(start), btn(start, true)]);
    h.events_in(window, vec![egui::Event::PointerMoved(moved)]);
    assert_ne!(node_geom(&h.app), orig_bounds);
    h.events_in(window, vec![key_b(true, false), key_b(false, false), btn(moved, false)]);
    assert_eq!(h.app.session.tool_id(), "rotate", "B before pointer up in one frame keeps Rotate");
    assert_eq!(node_geom(&h.app), orig_bounds, "B before pointer up in floating window keeps art at pre-drag orientation");
    assert!((box_angle(&h.app) - orig_angle).abs() > 1.0, "B before pointer up in floating window turns the bounding box");
}
