use craft::behavior::{CanvasView, PointerSample};
use craft::ui::canvas::{CanvasSpace, ToolContext, ToolPointer};
use vectorcraft_engine::Session;
use vectorcraft_tools::PointerKind;

use super::*;
use crate::VectorcraftApp;

include!("../../tests/support/canvas/tool_adapter/tests.rs");

#[cfg(not(target_arch = "wasm32"))]
mod rotate_box;
mod rotate_ctrl;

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
    let ctx = crate::testing::ui_context();
    let at = egui::pos2(250.0, 175.0);
    let pointer = ToolPointer::new(at, craft::behavior::PointerButton::Primary, 0.0).sample(PointerSample::new(0.5));
    for kind in [PointerKind::Down, PointerKind::Drag, PointerKind::Up, PointerKind::Move, PointerKind::DoubleClick, PointerKind::TripleClick] {
        let ev = pointer_event(&ctx, kind, &pointer, &cx, false);
        assert_eq!(ev.kind, kind);
        assert_eq!(ev.pos, view.to_doc(at));
        assert_eq!(ev.pressure, 0.5);
        assert_eq!(ev.pen, None, "a mouse has no pose");
    }
}

/// The status bar keeps a tool edit's warnings apart, so it can translate each one by itself.
#[test]
fn a_tool_edits_warnings_stay_apart_in_the_status_bar() {
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    let warnings = ["First warning", "Second warning"].map(String::from);
    apply_requests(&mut app, Ok(vec![vectorcraft_engine::UiRequest::Warnings(warnings.to_vec())]));
    assert_eq!(app.ui.status, "First warning; Second warning");
    assert_eq!(app.status_parts(), warnings);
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

/// The pointer is a closed hand from the press of a drag that pans to its release, with the Hand tool, with Space held
/// and with the middle button. Before and after, the Hand is open and another tool has its own cursor.
#[test]
fn the_hand_is_closed_while_a_drag_pans() {
    use craft::behavior::{Cursor, PaintedCursor};
    use egui::PointerButton::{Middle, Primary};
    let (open, closed) = (Some(Cursor::Painted(PaintedCursor::Hand)), Some(Cursor::Painted(PaintedCursor::Grabbing)));
    for (tool, space, button) in [("hand", false, Primary), ("rectangle", true, Primary), ("rectangle", false, Middle)] {
        let case = format!("{tool}, Space {space}, {button:?}");
        let mut app = VectorcraftApp::new(Session::new(), Default::default());
        app.run("file.new", serde_json::json!({"width": 400, "height": 300})).unwrap();
        app.select_tool(tool);
        let ctx = crate::testing::ui_context();
        frame(&mut app, &ctx, vec![]);
        let view = app.canvas_view().unwrap();
        let (start, end) = (view.to_screen(Point::new(150.0, 100.0)), view.to_screen(Point::new(250.0, 200.0)));
        let press = |pos, pressed| egui::Event::PointerButton { pos, button, pressed, modifiers: Default::default() };
        let mut shown = |events: Vec<egui::Event>| {
            frame(&mut app, &ctx, events);
            frame(&mut app, &ctx, vec![]);
            craft::ui::runtime::cursor::current(&ctx)
        };
        shown(vec![egui::Event::PointerMoved(start)]);
        let before = shown(if space { vec![space_key(true)] } else { vec![] });
        assert_eq!(before == open, button == Primary, "{case}: {before:?} before the press");
        assert_eq!(shown(vec![press(start, true)]), closed, "{case}: pressed");
        assert_eq!(shown(vec![egui::Event::PointerMoved(end)]), closed, "{case}: dragged");
        assert_eq!(shown(vec![press(end, false)]), before, "{case}: released");
        assert_ne!(app.canvas_view().unwrap().center, view.center, "{case}: the drag pans");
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
        app.run("prefs.set", serde_json::json!({"key": "usePreciseCursors", "value": true})).unwrap();
        let info = app.view_info();
        assert_eq!(tip_on_canvas(&mut app, info, Point::new(200.0, 150.0)), ring, "{tool}: precise cursors keep it");
        // A glyph with no room for the tip becomes the crosshair, which has it.
        app.canvas.hover_cursor.as_mut().expect("the pointer is over the canvas").2 = vectorcraft_tools::Cursor::PenContinue;
        assert_eq!(tip_on_canvas(&mut app, info, Point::new(200.0, 150.0)), ring, "{tool}: over a path end, precise");
        app.run("prefs.set", serde_json::json!({"key": "usePreciseCursors", "value": false})).unwrap();
        assert_eq!(tip_on_canvas(&mut app, info, Point::new(200.0, 150.0)), vec![], "{tool}: over a path end");
    }
}

/// The symbolism tools, the Anchor Eraser Brush and the Shared Edge Merge Tool keep their own pointer inside the circle of
/// their brush, one cursor as wide as the brush is at the zoom, with Precise Cursors too, and the canvas draws no circle
/// that could trail the pointer.
#[test]
fn a_brush_circle_and_the_tools_pointer_are_one_cursor() {
    use craft::behavior::{Cursor, PaintedCursor};
    use vectorcraft_tools::Overlay;
    let widest = |points: &[egui::Pos2]| points.iter().map(|p| p.to_vec2().length()).fold(0.0, f32::max);
    // The option of the brush's size, 40 across, and the dashed circles: intensity 5 of 10 for a symbolism tool that uses it.
    for (tool, option, dashed) in
        [("symbolSprayer", "diameter", 0), ("symbolSizer", "diameter", 1), ("anchorEraserBrush", "size", 0), ("sharedEdge", "diameter", 0)]
    {
        let mut app = VectorcraftApp::new(Session::new(), Default::default());
        app.run("file.new", serde_json::json!({"width": 400, "height": 300})).unwrap();
        app.select_tool(tool);
        app.session.set_tool_option(option, &serde_json::json!(40));
        let ctx = crate::testing::ui_context();
        frame(&mut app, &ctx, vec![]);
        let view = app.canvas_view().unwrap();
        let at = view.to_screen(Point::new(200.0, 150.0));
        let across = view.to_screen(Point::new(40.0, 0.0)).x - view.to_screen(Point::ZERO).x;
        // The Anchor Eraser Brush has its size on screen.
        let radius = if tool == "anchorEraserBrush" { 20.0 } else { across / 2.0 };
        for step in [0.0, 1.0] {
            frame(&mut app, &ctx, vec![egui::Event::PointerMoved(at + egui::vec2(step, 0.0))]);
        }
        let Some(Cursor::Painted(PaintedCursor::Ringed { pointer, rings, .. })) = craft::ui::runtime::cursor::current(&ctx) else {
            panic!("{tool}: {:?}", craft::ui::runtime::cursor::current(&ctx))
        };
        assert!(matches!(*pointer, PaintedCursor::Drawn { .. }), "{tool}: its own pointer, not {pointer:?}");
        assert_eq!(rings.iter().map(|ring| ring.dashed).collect::<Vec<_>>(), [vec![false], vec![true; dashed]].concat(), "{tool}");
        for (ring, want) in rings.iter().zip([radius, radius / 2.0]) {
            assert!((widest(&ring.points) - want).abs() < 0.01, "{tool}: {} points, not {want}", widest(&ring.points));
        }
        let info = app.view_info();
        assert_eq!(app.session.overlays(info), vec![], "{tool}: the canvas draws no circle");
        // For a pointer that cannot show them, the canvas draws the circles: each a line on its halo, the halos first.
        let on_canvas = tip_on_canvas(&mut app, info, Point::new(200.0, 150.0));
        let strokes: Vec<_> =
            on_canvas.iter().filter_map(|o| if let Overlay::Path { dashed, width, .. } = o { Some((*dashed, *width)) } else { None }).collect();
        let each = |width| [vec![(false, width)], vec![(true, width); dashed]].concat();
        assert_eq!(strokes, [each(3.0), each(1.0)].concat(), "{tool}: {on_canvas:?}");
        // With Use Precise Cursors the circles stay round the crosshair.
        app.run("prefs.set", serde_json::json!({"key": "usePreciseCursors", "value": true})).unwrap();
        for step in [0.0, 1.0] {
            frame(&mut app, &ctx, vec![egui::Event::PointerMoved(at + egui::vec2(step, 0.0))]);
        }
        let now = craft::ui::runtime::cursor::current(&ctx);
        let Some(Cursor::Painted(PaintedCursor::Ringed { pointer, rings, .. })) = now else { panic!("{tool}, precise: {now:?}") };
        assert_eq!((*pointer, rings.len()), (PaintedCursor::Crosshair, 1 + dashed), "{tool}, precise");
        assert_eq!(tip_on_canvas(&mut app, info, Point::new(200.0, 150.0)), on_canvas, "{tool}, precise: the canvas's circles");
    }
}

/// A cursor the tool shows for something else has no circle.
#[test]
fn a_brush_circle_goes_round_the_tools_own_cursor_only() {
    use crate::cursors::takes_circle;
    use vectorcraft_tools::Cursor as Look;
    assert!(takes_circle(Look::SymbolSprayer) && takes_circle(Look::AnchorEraser) && takes_circle(Look::SharedEdge));
    assert!(!takes_circle(Look::Arrow) && !takes_circle(Look::NotAllowed), "a lent tool's arrow has no circle");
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

/// Under a finger the circle of a brush is the canvas's alone too, and the tool's own pointer has none round it.
#[test]
fn a_finger_has_one_brush_circle() {
    use craft::behavior::{Cursor, PaintedCursor};
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.run("file.new", serde_json::json!({"width": 400, "height": 300})).unwrap();
    app.select_tool("symbolSizer");
    let ctx = crate::testing::ui_context();
    frame(&mut app, &ctx, vec![]);
    let at = app.canvas_view().unwrap().to_screen(Point::new(200.0, 150.0));
    let circled = || matches!(craft::ui::runtime::cursor::current(&ctx), Some(Cursor::Painted(PaintedCursor::Ringed { .. })));
    frame(&mut app, &ctx, vec![egui::Event::PointerMoved(at)]);
    frame(&mut app, &ctx, vec![egui::Event::PointerMoved(at + egui::vec2(1.0, 0.0))]);
    assert!(circled(), "a mouse");
    let touch = egui::Event::Touch { device_id: egui::TouchDeviceId(1), id: egui::TouchId(1), phase: egui::TouchPhase::Start, pos: at, force: None };
    frame(&mut app, &ctx, vec![touch, egui::Event::PointerMoved(at)]);
    assert!(!circled(), "a finger: {:?}", craft::ui::runtime::cursor::current(&ctx));
    let info = app.view_info();
    assert!(!tip_on_canvas(&mut app, info, Point::new(200.0, 150.0)).is_empty(), "the canvas has it");
}

/// An app with a document and the tool of the plug-in `id` in use, which answers each hover with one dashed guide.
fn app_with_a_hovering_tool(id: &str) -> VectorcraftApp {
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.run("file.new", serde_json::json!({"width": 400, "height": 300})).unwrap();
    let permissions = serde_json::json!(["ui.tool", "ui.hover"]);
    let manifest = serde_json::json!({
        "id": id, "name": "Ray", "version": "1.0.0", "abi": 1, "api": 10, "kind": "tool", "toolGroup": "rectangle", "permissions": permissions,
    });
    let answers = [("hover", r#"{"guides":[{"points":[[0,0],[50,50]],"dashed":true}]}"#), ("hoverEnd", ""), ("down", "")];
    let module = wat::parse_str(vectorcraft_plugins::wat::tool(&manifest.to_string(), &answers)).unwrap();
    app.session.allow_plugin_grants_from_requests();
    let data = vectorcraft_format::base64_encode(&module);
    app.run("plugin.install", serde_json::json!({"dataBase64": data, "grant": permissions, "replace": true})).unwrap();
    app.run("tool.select", serde_json::json!({"tool": format!("plugin.{id}")})).unwrap();
    app
}

/// How many dashed guides the tool in use shows.
fn dashed_guides(app: &mut VectorcraftApp) -> usize {
    let view = app.view_info();
    app.session.overlays(view).iter().filter(|o| matches!(o, vectorcraft_tools::Overlay::Path { dashed: true, .. })).count()
}

/// A plug-in's hover guides follow the pointer while a panel shows in its icon column's flyout, as beside a docked
/// panel, but not while a popup is open too. The popup has the keys above the flyout and under it.
#[test]
fn a_plugin_tool_hovers_while_a_panel_shows_in_its_flyout() {
    use craft::ui::contract::{Bind, Show as _, ShowContainer as _};
    use craft::ui::display::Text;
    use craft::ui::popover::Popover;
    use craft::ui::runtime::overlay;

    let id = "test.ui.tool.hovers.flyout";
    let (mut app, _frame) = crate::opening::tests::panel_in_flyout(app_with_a_hovering_tool(id));
    let ctx = app.ui_ctx().clone().expect("the app has a window");
    let at = app.canvas_view().expect("the canvas is laid out").to_screen(Point::new(100.0, 100.0));
    let flyout = *crate::panel_docking::panel_layers(&app).first().expect("the flyout is open");
    let mut time = 1.0;
    // With `raised` the flyout goes above the popup, as it does when it is pressed.
    for (popup, raised) in [(false, false), (true, false), (true, true), (false, false)] {
        for by in [0.0, 1.0, 2.0] {
            time += 0.05;
            let events = vec![egui::Event::PointerMoved(at + egui::vec2(by, 0.0))];
            crate::testing::part_frame(&mut app, &ctx, egui::RawInput { time: Some(time), events, ..Default::default() }, |app, ui| {
                if popup {
                    Popover::new("Options", Bind::given(true)).at_point(at + egui::vec2(0.0, 300.0)).show(ui, |ui, _| {
                        Text::new("Elsewhere").show(ui);
                    });
                }
                if raised {
                    overlay::raise(ui.ctx(), flyout);
                }
                app.tick(ui.ctx());
                app.ui(ui);
            });
        }
        let case = format!("a popup is open: {popup}, the flyout is above it: {raised}");
        assert!(app.any_dialog_open(), "the flyout is open, {case}");
        assert_eq!(overlay::top(&ctx) == Some(flyout), !popup || raised, "the top layer, {case}");
        assert_eq!(app.dialog_has_keys(), popup, "the popup has the keys, {case}");
        assert_eq!(dashed_guides(&mut app), usize::from(!popup), "the guides, {case}");
    }
    app.run("plugin.remove", serde_json::json!({"id": id})).unwrap();
}

/// A plug-in's hover guides follow the pointer over the canvas except during Presentation Mode, a held button or a popup.
#[test]
fn a_plugin_tool_hovers_until_the_pointer_leaves_or_a_popup_opens() {
    use craft::ui::buttons::Button;
    use craft::ui::contract::{Bind, Show as _, ShowContainer as _};
    use craft::ui::display::Text;
    use craft::ui::popover::Popover;

    let id = "test.ui.tool.hovers";
    let mut app = app_with_a_hovering_tool(id);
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
            control = Some(Button::new("Other control").show(ui).response);
            crate::canvas::show(app, ui);
        });
        control.unwrap()
    };
    let guides = dashed_guides;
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
    let guides = dashed_guides;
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

fn run_app(app: &mut VectorcraftApp, ctx: &egui::Context, events: Vec<egui::Event>) -> Vec<egui::Shape> {
    let raw =
        egui::RawInput { screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1600.0, 850.0))), events, ..Default::default() };
    let mut out = crate::testing::app_frame(app, ctx, raw);
    out.textures_delta.clear();
    out.shapes.into_iter().map(|c| c.shape).collect()
}

fn has_compass_rose(shapes: &[egui::Shape]) -> bool {
    shapes.iter().any(|s| match s {
        egui::Shape::Path(p) => p.closed && p.points.len() == 16,
        egui::Shape::Mesh(m) => m.vertices.len() >= 16 && m.vertices.iter().any(|v| v.color == egui::Color32::WHITE),
        egui::Shape::Vec(v) => has_compass_rose(v),
        _ => false,
    })
}

fn collect_pivot_readouts(shapes: &[egui::Shape], center: egui::Pos2, out: &mut Vec<String>) {
    for s in shapes {
        match s {
            egui::Shape::Text(t) if t.galley.text().contains('°') && t.pos.distance(center) < 120.0 => out.push(t.galley.text().to_owned()),
            egui::Shape::Vec(v) => collect_pivot_readouts(v, center, out),
            _ => {}
        }
    }
}

fn pivot_readouts(shapes: &[egui::Shape], center: egui::Pos2) -> Vec<String> {
    let mut out = Vec::new();
    collect_pivot_readouts(shapes, center, &mut out);
    out
}

fn collect_all_degree_texts(shapes: &[egui::Shape], out: &mut Vec<String>) {
    for s in shapes {
        match s {
            egui::Shape::Text(t) if t.galley.text().contains('°') => out.push(t.galley.text().to_owned()),
            egui::Shape::Vec(v) => collect_all_degree_texts(v, out),
            _ => {}
        }
    }
}

#[test]
fn rotate_view_drag_shows_angle_guide_without_compass_or_cursor_readout() {
    // Plain Rotate View drag queues arrow keys for the app.
    let mut plain = RotateViewCanvasTool::default();
    let mut cx = context(view());
    let nudge = ToolKey::nudge(egui::vec2(1.0, 0.0), craft::keymap::Mods::NONE);
    assert!(plain.key(&nudge, &mut cx), "plain Rotate View drag queues arrow keys");
    assert_eq!(plain.1.len(), 1);

    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.run("file.new", serde_json::json!({"width": 400, "height": 300})).unwrap();
    app.select_tool("rotateView");
    let ctx = crate::testing::ui_context();
    run_app(&mut app, &ctx, vec![]);
    run_app(&mut app, &ctx, vec![]);

    let center = app.canvas_view().unwrap().rect.center();
    let start = center + egui::vec2(0.0, -80.0);
    let end = center + egui::vec2(80.0, 0.0);
    let button = |pos, pressed| egui::Event::PointerButton { pos, button: egui::PointerButton::Primary, pressed, modifiers: Default::default() };

    let baseline_degrees = {
        let idle = run_app(&mut app, &ctx, vec![]);
        let mut all = Vec::new();
        collect_all_degree_texts(&idle, &mut all);
        all.len()
    };

    run_app(&mut app, &ctx, vec![egui::Event::PointerMoved(start), button(start, true)]);
    let during = run_app(&mut app, &ctx, vec![egui::Event::PointerMoved(end)]);
    let rot = app.canvas_view().unwrap().rotation;
    assert!((rot - 90.0).abs() < 1.0, "expected ~90° rotation, got {rot}");
    assert!(!has_compass_rose(&during), "compass rose must not be drawn while dragging");
    let readouts = pivot_readouts(&during, center);
    assert_eq!(readouts.len(), 1, "exactly one angle-guide readout beside pivot: {readouts:?}");
    let mut all_during = Vec::new();
    collect_all_degree_texts(&during, &mut all_during);
    assert_eq!(all_during.len(), baseline_degrees + 1, "only the pivot angle-guide readout is added (no cursor-tracking duplicate): {all_during:?}");

    let after = run_app(&mut app, &ctx, vec![button(end, false)]);
    assert!(pivot_readouts(&after, center).is_empty(), "angle guide hides on release");
}

#[test]
fn shift_space_momentary_rotate_view_uses_angle_guide() {
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.run("file.new", serde_json::json!({"width": 400, "height": 300})).unwrap();
    app.select_tool("selection");
    let ctx = crate::testing::ui_context();
    run_app(&mut app, &ctx, vec![]);
    run_app(&mut app, &ctx, vec![]);

    let none = egui::Modifiers::NONE;
    let shift = egui::Modifiers::SHIFT;
    let key = |k, pressed, modifiers| egui::Event::Key { key: k, physical_key: Some(k), pressed, repeat: false, modifiers };
    let center = app.canvas_view().unwrap().rect.center();
    let start = center + egui::vec2(0.0, -80.0);
    let end = center + egui::vec2(80.0, 0.0);
    let button = |pos, pressed| egui::Event::PointerButton { pos, button: egui::PointerButton::Primary, pressed, modifiers: shift };

    run_app(&mut app, &ctx, vec![key(egui::Key::Space, true, none)]);
    run_app(&mut app, &ctx, vec![egui::Event::ModifiersChanged(shift)]);
    assert!(view_tool_held(&app), "Space starts momentary hold");
    run_app(&mut app, &ctx, vec![egui::Event::PointerMoved(start), button(start, true)]);
    let during = run_app(&mut app, &ctx, vec![egui::Event::PointerMoved(end)]);
    let rot = app.canvas_view().unwrap().rotation;
    assert!((rot - 90.0).abs() < 1.0, "expected ~90° rotation from Space+Shift drag, got {rot}");
    assert!(!has_compass_rose(&during), "Space+Shift must not draw compass rose");
    assert_eq!(pivot_readouts(&during, center).len(), 1, "Space+Shift draws angle guide readout");

    let after = run_app(&mut app, &ctx, vec![button(end, false)]);
    assert!(pivot_readouts(&after, center).is_empty(), "angle guide hides on release");
    run_app(&mut app, &ctx, vec![egui::Event::ModifiersChanged(none), key(egui::Key::Space, false, none)]);
    assert!(!view_tool_held(&app), "releasing Space ends momentary hold");
}

#[test]
fn momentary_rotate_view_bound_key_chords_escape_and_controls() {
    use craft::ui::contract::CommandSet as _;

    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.run("file.new", serde_json::json!({"width": 400, "height": 300})).unwrap();
    app.session.execute("prefs.set", &serde_json::json!({"key": "escapeDeselects", "value": true})).unwrap();
    let overrides: craft::keymap::Overrides = serde_json::from_value(serde_json::json!({
        MomentaryCommands::RotateView.id(): "F13",
        MomentaryCommands::Hand.id(): "F14"
    }))
    .unwrap();
    app.shortcut_overrides = std::sync::Arc::new(overrides);
    app.select_tool("selection");
    let ctx = crate::testing::ui_context();
    run_app(&mut app, &ctx, vec![]);
    run_app(&mut app, &ctx, vec![]);

    let none = egui::Modifiers::NONE;
    let shift = egui::Modifiers::SHIFT;
    let key = |k, pressed, modifiers| egui::Event::Key { key: k, physical_key: Some(k), pressed, repeat: false, modifiers };
    let button = |pos, pressed, modifiers| egui::Event::PointerButton { pos, button: egui::PointerButton::Primary, pressed, modifiers };
    let center = app.canvas_view().unwrap().rect.center();
    let start = center + egui::vec2(0.0, -80.0);
    let end = center + egui::vec2(80.0, 0.0);

    // 1. Bound Rotate View (Hold) on F13: releasing F13 mid-drag (before mouse release) clears the hold so the next
    // drag belongs to Selection.
    run_app(&mut app, &ctx, vec![key(egui::Key::F13, true, none)]);
    run_app(&mut app, &ctx, vec![]);
    run_app(&mut app, &ctx, vec![egui::Event::PointerMoved(start), button(start, true, none)]);
    let during = run_app(&mut app, &ctx, vec![egui::Event::PointerMoved(end)]);
    let rot = app.canvas_view().unwrap().rotation;
    assert!((rot - 90.0).abs() < 1.0, "F13 drag rotates ~90°, got {rot}");
    assert!(!has_compass_rose(&during), "F13 drag must not draw compass rose");
    assert_eq!(pivot_readouts(&during, center).len(), 1, "F13 drag draws angle guide");
    // Release the key BEFORE releasing the mouse button.
    run_app(&mut app, &ctx, vec![key(egui::Key::F13, false, none)]);
    let after = run_app(&mut app, &ctx, vec![button(end, false, none)]);
    assert!(pivot_readouts(&after, center).is_empty(), "angle guide hides on release");
    run_app(&mut app, &ctx, vec![]);
    assert!(!view_tool_held(&app), "releasing F13 mid-drag clears the hold after release");
    let rot_after_f13 = app.canvas_view().unwrap().rotation;
    run_app(&mut app, &ctx, vec![egui::Event::PointerMoved(start), button(start, true, none)]);
    let sel_drag = run_app(&mut app, &ctx, vec![egui::Event::PointerMoved(end)]);
    assert_eq!(app.canvas_view().unwrap().rotation, rot_after_f13, "next drag belongs to Selection, not Rotate View");
    assert!(pivot_readouts(&sel_drag, center).is_empty(), "Selection drag shows no angle guide");
    run_app(&mut app, &ctx, vec![button(end, false, none)]);
    run_app(&mut app, &ctx, vec![]);

    // 2. Escape during a bound-key hold between drags resets view rotation to 0° without deselecting art.
    let rect_id = app.run("shape.rectangle", serde_json::json!({"x": 40, "y": 40, "width": 80, "height": 60})).unwrap()["id"].clone();
    app.run("select.set", serde_json::json!({"ids": [rect_id]})).unwrap();
    let sel_before_frame = app.session.active().unwrap().selection.objects.len();
    run_app(&mut app, &ctx, vec![]);
    let sel_after_frame = app.session.active().unwrap().selection.objects.len();
    assert!(
        sel_after_frame > 0,
        "art is selected before Escape (rect_id={rect_id:?}, before_frame={sel_before_frame}, after_frame={sel_after_frame})"
    );
    assert!((app.canvas_view().unwrap().rotation - 90.0).abs() < 1.0, "view is rotated before Escape");
    run_app(&mut app, &ctx, vec![key(egui::Key::F13, true, none)]);
    run_app(&mut app, &ctx, vec![]);
    run_app(&mut app, &ctx, vec![key(egui::Key::Escape, true, none), key(egui::Key::Escape, false, none)]);
    assert_eq!(app.canvas_view().unwrap().rotation, 0.0, "Escape during Rotate View hold resets view angle");
    assert!(!app.session.active().unwrap().selection.objects.is_empty(), "Escape during hold must not deselect art");
    run_app(&mut app, &ctx, vec![key(egui::Key::F13, false, none)]);
    app.run("select.none", serde_json::json!({})).unwrap();
    run_app(&mut app, &ctx, vec![]);

    // 3a. Hand (Hold) bound to another key (F14) + Shift uses the angle guide, not the compass.
    run_app(&mut app, &ctx, vec![key(egui::Key::F14, true, none)]);
    run_app(&mut app, &ctx, vec![egui::Event::ModifiersChanged(shift)]);
    run_app(&mut app, &ctx, vec![egui::Event::PointerMoved(start), button(start, true, shift)]);
    let during_f14 = run_app(&mut app, &ctx, vec![egui::Event::PointerMoved(end)]);
    let rot_f14 = app.canvas_view().unwrap().rotation;
    assert!((rot_f14 - 90.0).abs() < 1.0, "F14+Shift rotates ~90°, got {rot_f14}");
    assert!(!has_compass_rose(&during_f14), "F14+Shift must not draw compass rose");
    assert_eq!(pivot_readouts(&during_f14, center).len(), 1, "F14+Shift draws angle guide");
    run_app(&mut app, &ctx, vec![button(end, false, shift)]);
    run_app(&mut app, &ctx, vec![egui::Event::ModifiersChanged(none), key(egui::Key::F14, false, none)]);
    run_app(&mut app, &ctx, vec![]);

    // 3b. Bound Rotate View (Hold) key pressed in the same pass as the primary button uses the angle guide, not the compass.
    app.run("view.rotateReset", serde_json::json!({})).unwrap();
    run_app(&mut app, &ctx, vec![]);
    run_app(&mut app, &ctx, vec![key(egui::Key::F13, true, none), egui::Event::PointerMoved(start), button(start, true, none)]);
    let same_pass = run_app(&mut app, &ctx, vec![egui::Event::PointerMoved(end)]);
    let rot_same = app.canvas_view().unwrap().rotation;
    assert!((rot_same - 90.0).abs() < 1.0, "same-pass F13+press rotates ~90°, got {rot_same}");
    assert!(!has_compass_rose(&same_pass), "same-pass F13+press must not draw compass rose");
    assert_eq!(pivot_readouts(&same_pass, center).len(), 1, "same-pass F13+press draws angle guide");
    run_app(&mut app, &ctx, vec![button(end, false, none), key(egui::Key::F13, false, none)]);
    run_app(&mut app, &ctx, vec![]);

    // 4. Press on an on-canvas control (the Rotate View corner compass) during a bound-key hold rotates via the momentary
    // tool instead of letting the control take the press.
    app.run("view.rotate", serde_json::json!({"angle": 45})).unwrap();
    run_app(&mut app, &ctx, vec![]);
    let compass_at = {
        let mut rect = egui::Rect::NOTHING;
        let view_rect = app.canvas_view().unwrap().rect;
        let raw = egui::RawInput { screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1600.0, 850.0))), ..Default::default() };
        let _ = crate::testing::part_frame(&mut app, &ctx, raw, |app, ui| {
            let clear = crate::canvas::clear_of_scroll_bars(app, ui, view_rect);
            rect = craft::ui::canvas::RotateView::compass_rect(ui, clear);
        });
        rect.center()
    };
    run_app(&mut app, &ctx, vec![]);
    run_app(&mut app, &ctx, vec![key(egui::Key::F13, true, none)]);
    run_app(&mut app, &ctx, vec![]);
    let rot_before_control = app.canvas_view().unwrap().rotation;
    run_app(&mut app, &ctx, vec![egui::Event::PointerMoved(compass_at), button(compass_at, true, none)]);
    let over_control = run_app(&mut app, &ctx, vec![egui::Event::PointerMoved(compass_at + egui::vec2(0.0, 80.0))]);
    assert_ne!(app.canvas_view().unwrap().rotation, rot_before_control, "bound-key hold drag starting on corner compass rotates view");
    assert!(!has_compass_rose(&over_control), "bound-key hold over control must not draw compass rose");
    assert_eq!(pivot_readouts(&over_control, center).len(), 1, "bound-key hold over control draws angle guide");
    run_app(&mut app, &ctx, vec![button(compass_at + egui::vec2(0.0, 80.0), false, none), key(egui::Key::F13, false, none)]);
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
    run_app(&mut app, &ctx, vec![]);
    run_app(&mut app, &ctx, vec![]);

    crate::touch::set_pen_seen(true);
    crate::touch::set_source(crate::touch::Source::Finger);
    let none = egui::Modifiers::NONE;
    let shift = egui::Modifiers::SHIFT;
    let key = |k, pressed, modifiers| egui::Event::Key { key: k, physical_key: Some(k), pressed, repeat: false, modifiers };
    let button = |pos, pressed| egui::Event::PointerButton { pos, button: egui::PointerButton::Primary, pressed, modifiers: shift };
    let before = app.canvas_view().unwrap();
    let center = before.rect.center();
    let start = center + egui::vec2(0.0, -80.0);
    let end = center + egui::vec2(80.0, 0.0);

    run_app(&mut app, &ctx, vec![key(egui::Key::Space, true, none)]);
    run_app(&mut app, &ctx, vec![egui::Event::ModifiersChanged(shift)]);
    run_app(&mut app, &ctx, vec![egui::Event::PointerMoved(start), button(start, true)]);
    let during = run_app(&mut app, &ctx, vec![egui::Event::PointerMoved(end)]);
    let after = app.canvas_view().unwrap();
    assert_eq!(after.rotation, before.rotation, "finger after pen must not rotate");
    assert_ne!(after.center, before.center, "finger after pen must pan the view");
    assert!(pivot_readouts(&during, center).is_empty(), "finger after pen must not show angle guide");
    run_app(&mut app, &ctx, vec![button(end, false), egui::Event::ModifiersChanged(none), key(egui::Key::Space, false, none)]);
}
