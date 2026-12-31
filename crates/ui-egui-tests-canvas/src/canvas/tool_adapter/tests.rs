use vectorcraft_engine::Session;
use vectorcraft_tools::PointerKind;

use super::*;
use crate::VectorcraftApp;

include!("../../../../ui-egui/src/tests/support/canvas/tool_adapter/tests.rs");

/// With the Live Paint Bucket and the pointer still, an Alt-only pass changes the cursor and back.
#[test]
fn bucket_modifier_only_hover_updates_the_visible_cursor() {
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.run("file.new", serde_json::json!({"width": 400, "height": 300})).unwrap();
    app.select_tool("livePaintBucket");
    let ctx = crate::testing::ui_context();
    frame(&mut app, &ctx, vec![]);
    let at = app.canvas_view().unwrap().to_screen(Point::new(200.0, 150.0));
    let shown = |app: &mut VectorcraftApp, mods: egui::Modifiers| {
        frame(app, &ctx, vec![egui::Event::ModifiersChanged(mods)]);
        craft::ui::runtime::cursor::current(&ctx)
    };
    frame(&mut app, &ctx, vec![egui::Event::PointerMoved(at)]);
    let plain = craft::ui::runtime::cursor::current(&ctx);
    let alt = shown(&mut app, egui::Modifiers::ALT);
    assert_ne!(alt, plain, "Alt shows the Eyedropper's cursor");
    assert_eq!(shown(&mut app, egui::Modifiers::NONE), plain, "and letting go brings the bucket back");
}

#[test]
fn puppet_turn_rehovers_only_after_a_canvas_release() {
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.run("file.new", json!({"width": 400, "height": 300})).unwrap();
    app.run("shape.rectangle", json!({"x": 100.0, "y": 100.0, "width": 100.0, "height": 100.0})).unwrap();
    app.select_tool("puppetWarp");
    let ctx = crate::testing::ui_context();
    frame(&mut app, &ctx, vec![]);
    let view_info = app.view_info();
    for kind in [PointerKind::Down, PointerKind::Up] {
        app.session.pointer(&PointerEvent::new(kind, 110.0, 150.0), view_info).unwrap();
    }
    let view = app.canvas_view().unwrap();
    let pin = view.to_screen(Point::new(110.0, 150.0));
    let start = pin + egui::vec2(15.0, 0.0);
    let end = pin + egui::vec2(0.0, 15.0);
    let alt = egui::Modifiers::ALT;
    let button = |pos, pressed| egui::Event::PointerButton { pos, button: egui::PointerButton::Primary, pressed, modifiers: alt };
    let mut time = 1.0;
    let mut pass = |app: &mut VectorcraftApp, events| {
        time += 0.2;
        let raw = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(800.0, 600.0))),
            events,
            time: Some(time),
            ..Default::default()
        };
        let mut out = ctx.run_ui(raw, |ui| crate::canvas::show(app, ui));
        out.textures_delta.clear();
    };
    let ring = |app: &mut VectorcraftApp| {
        let view = app.view_info();
        app.session.overlays(view).iter().any(|o| matches!(o, vectorcraft_tools::Overlay::Path { dashed: true, .. }))
    };
    pass(&mut app, vec![egui::Event::ModifiersChanged(alt), egui::Event::PointerMoved(start)]);
    assert!(ring(&mut app), "the idle turn ring shows");
    pass(&mut app, vec![button(start, true)]);
    pass(&mut app, vec![egui::Event::PointerMoved(end)]);
    pass(&mut app, vec![button(end, false)]);
    pass(&mut app, vec![]);
    assert!(ring(&mut app), "release at a new valid point restores the idle ring without a pointer move");
    pass(&mut app, vec![button(end, true)]);
    pass(&mut app, vec![egui::Event::PointerMoved(start)]);
    pass(
        &mut app,
        vec![
            egui::Event::ModifiersChanged(egui::Modifiers::NONE),
            egui::Event::PointerButton { pos: start, button: egui::PointerButton::Primary, pressed: false, modifiers: egui::Modifiers::NONE },
            egui::Event::ModifiersChanged(alt),
        ],
    );
    pass(&mut app, vec![]);
    assert!(ring(&mut app), "Alt pressed again after release restores the idle ring in the same frame");
    pass(&mut app, vec![button(start, true)]);
    let outside = view.rect.max + egui::vec2(20.0, 20.0);
    pass(&mut app, vec![egui::Event::PointerMoved(outside), button(outside, false)]);
    pass(&mut app, vec![]);
    assert!(!ring(&mut app), "release outside the canvas restores no hover");
}

/// The number keys reach the Paintbrush on the canvas with a Bristle brush, 0 and those past the perspective planes'
/// included, and set the brush's paint opacity. In Presentation Mode they leave it.
#[test]
fn the_canvas_gives_the_paintbrush_the_number_keys_with_a_bristle_brush() {
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.run("file.new", serde_json::json!({"width": 400, "height": 300})).unwrap();
    app.run("brush.setCurrent", serde_json::json!({"name": "Bristle Round"})).unwrap();
    app.select_tool("paintbrush");
    let ctx = crate::testing::ui_context();
    frame(&mut app, &ctx, vec![]);
    for (screen_mode, key, opacity) in
        [(0, egui::Key::Num2, 20.0), (0, egui::Key::Num8, 80.0), (0, egui::Key::Num0, 100.0), (3, egui::Key::Num3, 100.0)]
    {
        app.ui.screen_mode = screen_mode;
        frame(&mut app, &ctx, vec![]);
        let press = |pressed| egui::Event::Key { key, physical_key: None, pressed, repeat: false, modifiers: egui::Modifiers::NONE };
        frame(&mut app, &ctx, vec![press(true), press(false)]);
        frame(&mut app, &ctx, vec![]);
        let brush = app.run("brush.get", serde_json::json!({"name": "Bristle Round"})).unwrap();
        assert_eq!(brush["opacity"].as_f64(), Some(opacity), "{key:?}");
    }
}

/// With the perspective grid shown, the number keys choose its planes also with the tools that take `[` and `]`. The
/// Paintbrush's `]` steps the stroke weight beside them, and in Presentation Mode it leaves the weight alone.
#[test]
fn the_canvas_gives_the_bracket_tools_the_plane_keys_too() {
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.run("file.new", serde_json::json!({"width": 400, "height": 300})).unwrap();
    app.run("perspective.grid.preset", serde_json::json!({"kind": 2})).unwrap();
    app.run("stroke.set", serde_json::json!({"weight": 3})).unwrap();
    let ctx = crate::testing::ui_context();
    let tap = |app: &mut VectorcraftApp, key| {
        let press = |pressed| egui::Event::Key { key, physical_key: None, pressed, repeat: false, modifiers: egui::Modifiers::NONE };
        frame(app, &ctx, vec![press(true), press(false)]);
        frame(app, &ctx, vec![]);
    };
    for tool in ["paintbrush", "blobBrush", "eraser"] {
        app.select_tool(tool);
        frame(&mut app, &ctx, vec![]);
        for (key, plane) in [(egui::Key::Num3, "right"), (egui::Key::Num2, "ground")] {
            tap(&mut app, key);
            let grid = app.run("perspective.grid.get", serde_json::json!({})).unwrap();
            assert_eq!(grid["grid"]["plane"], plane, "{tool} {key:?}");
        }
    }
    app.select_tool("paintbrush");
    for (screen_mode, weight) in [(0, 4.0), (3, 4.0), (0, 5.0)] {
        app.ui.screen_mode = screen_mode;
        frame(&mut app, &ctx, vec![]);
        frame(&mut app, &ctx, vec![egui::Event::Text("]".into())]);
        frame(&mut app, &ctx, vec![]);
        assert_eq!(app.session.paint.stroke_width, weight, "screen mode {screen_mode}");
    }
}

/// A plain number key pressed before Cmd in the same frame still sets the opacity.
#[test]
fn a_number_key_pressed_just_before_cmd_is_not_lost() {
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.run("file.new", serde_json::json!({"width": 400, "height": 300})).unwrap();
    app.run("brush.setCurrent", serde_json::json!({"name": "Bristle Round"})).unwrap();
    app.select_tool("paintbrush");
    let ctx = crate::testing::ui_context();
    frame(&mut app, &ctx, vec![]);
    frame(&mut app, &ctx, vec![]);
    let key = egui::Event::Key { key: egui::Key::Num3, physical_key: None, pressed: true, repeat: false, modifiers: egui::Modifiers::NONE };
    frame(&mut app, &ctx, vec![key, egui::Event::ModifiersChanged(egui::Modifiers::COMMAND)]);
    frame(&mut app, &ctx, vec![egui::Event::ModifiersChanged(egui::Modifiers::NONE)]);
    let brush = app.run("brush.get", serde_json::json!({"name": "Bristle Round"})).unwrap();
    assert_eq!(brush["opacity"].as_f64(), Some(30.0));
}

/// What a press of a Liquify tool on a rectangle's edge did.
struct HeldPress {
    /// The points of the stroke the release committed.
    points: Vec<serde_json::Value>,
    undo_steps: usize,
    /// Whether the canvas asked for another pass while the button was down, and after the release.
    asks_held: bool,
    asks_released: bool,
}

/// What happens in a pass of a held press.
#[derive(Clone, Copy)]
enum During {
    Still,
    /// The pointer moves down by this many screen points.
    Down(f32),
    /// The pointer moves away from where it rests and back to it.
    AwayAndBack,
    /// The view moved by this many screen points since the pass before, under a pointer that rests.
    Scrolled(f64),
    /// A control request ends the stroke and starts one of its own on the rectangle's left edge, as `ui.pointer` sends
    /// them. The button stays down on the canvas.
    ControlStroke,
    /// A control request presses with Alt, which sizes the brush, and releases. The button stays down on the canvas.
    ControlSizing,
}

/// [`press_through`] with the pointer still for a pass after each of the `waits` (seconds on the pass clock).
fn hold_still(tool: &str, waits: &[f64]) -> HeldPress {
    press_through(tool, &waits.iter().map(|&wait| (wait, During::Still)).collect::<Vec<_>>(), 0.0)
}

/// [`press_through`] with how far down the pointer moves in each of the `steps`.
fn press_brush(tool: &str, steps: &[(f64, f32)], release_after: f64) -> HeldPress {
    let steps: Vec<_> = steps.iter().map(|&(wait, down)| (wait, if down == 0.0 { During::Still } else { During::Down(down) })).collect();
    press_through(tool, &steps, release_after)
}

/// Presses `tool` on a rectangle's edge, runs a pass for each of the `steps` (the seconds since the pass before it on
/// the pass clock, and what happens in it), and releases in a pass `release_after` seconds later.
fn press_through(tool: &str, steps: &[(f64, During)], release_after: f64) -> HeldPress {
    press_with(egui::Modifiers::NONE, tool, steps, release_after)
}

/// [`press_through`] with `modifiers` held for the press and the release.
fn press_with(modifiers: egui::Modifiers, tool: &str, steps: &[(f64, During)], release_after: f64) -> HeldPress {
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.run("file.new", json!({"width": 400, "height": 300})).unwrap();
    app.run("shape.rectangle", json!({"x": 100.0, "y": 100.0, "width": 100.0, "height": 100.0})).unwrap();
    app.select_tool(tool);
    let ctx = crate::testing::ui_context();
    let mut time = 1.0;
    let mut pass = |app: &mut VectorcraftApp, wait: f64, events| {
        time += wait;
        let raw = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(800.0, 600.0))),
            events,
            time: Some(time),
            ..Default::default()
        };
        let mut asked = false;
        let mut out = ctx.run_ui(raw, |ui| {
            // The repaints the pass before this one asked for.
            asked |= ui.ctx().repaint_causes().iter().any(|cause| std::path::Path::new(cause.file).ends_with("tool_adapter.rs"));
            crate::canvas::show(app, ui);
        });
        out.textures_delta.clear();
        asked
    };
    for _ in 0..3 {
        pass(&mut app, 1.0, vec![]);
    }
    let mut at = app.canvas_view().unwrap().to_screen(Point::new(200.0, 150.0));
    let button = |pos, pressed| egui::Event::PointerButton { pos, button: egui::PointerButton::Primary, pressed, modifiers };
    let undo = |app: &VectorcraftApp| app.session.active().unwrap().history.undo.len();
    let before = undo(&app);
    pass(&mut app, 1.0, vec![egui::Event::ModifiersChanged(modifiers), egui::Event::PointerMoved(at)]);
    pass(&mut app, 1.0, vec![button(at, true)]);
    for &(wait, during) in steps {
        let events = match during {
            During::Still => vec![],
            During::Down(by) => {
                at.y += by;
                vec![egui::Event::PointerMoved(at)]
            }
            During::AwayAndBack => vec![egui::Event::PointerMoved(at + egui::vec2(0.0, 12.0)), egui::Event::PointerMoved(at)],
            During::Scrolled(by) => {
                let view = app.view_mut().unwrap();
                view.center.y += by / view.zoom;
                vec![]
            }
            During::ControlStroke => {
                let view = app.view_info();
                dispatch(&mut app, &PointerEvent::new(PointerKind::Up, 200.0, 150.0), view);
                dispatch(&mut app, &PointerEvent::new(PointerKind::Down, 100.0, 150.0), view);
                vec![]
            }
            During::ControlSizing => {
                let view = app.view_info();
                for kind in [PointerKind::Down, PointerKind::Up] {
                    dispatch(&mut app, &PointerEvent::new(kind, 100.0, 150.0).with_mods(Mods { alt: true, ..Default::default() }), view);
                }
                vec![]
            }
        };
        pass(&mut app, wait, events);
    }
    let asks_held = pass(&mut app, release_after, vec![button(at, false)]);
    let (command, params) = app.session.journal.last().unwrap().clone();
    assert_eq!(command, "object.liquify", "{tool}: the release commits the stroke");
    let points = params["points"].as_array().unwrap().clone();
    let revision = app.session.active().unwrap().revision;
    pass(&mut app, 1.0, vec![]);
    let asks_released = pass(&mut app, 1.0, vec![]);
    assert_eq!(app.session.active().unwrap().revision, revision, "{tool}: time after the release changes nothing");
    HeldPress { points, undo_steps: undo(&app) - before, asks_held, asks_released }
}

/// Twirl, Pucker and Bloat keep working on the canvas while the button is held and the pointer rests, for as long as it
/// is held and in one undo step. The canvas asks for the passes that takes only while the button is down. The other
/// Liquify tools do nothing more until the pointer moves.
#[test]
fn a_held_press_keeps_twirl_pucker_and_bloat_working() {
    for tool in ["twirl", "pucker", "bloat"] {
        let click = hold_still(tool, &[]);
        let held = hold_still(tool, &[0.2, 0.2]);
        assert!(held.points.len() > click.points.len(), "{tool}: the time held adds to the stroke: {:?}", held.points);
        assert!(held.points.iter().all(|p| *p == held.points[0]), "{tool}: where the pointer rests: {:?}", held.points);
        assert_eq!(hold_still(tool, &[0.1; 4]).points, held.points, "{tool}: the same time in more passes gives the same stroke");
        assert!(hold_still(tool, &[0.2; 4]).points.len() > held.points.len(), "{tool}: a longer hold adds more");
        assert_eq!(hold_still(tool, &[60.0]).points, hold_still(tool, &[MAX_HELD_SECS]).points, "{tool}: a stalled frame counts for little");
        assert_eq!(held.undo_steps, 1, "{tool}: one undo step");
        assert!(held.asks_held && !held.asks_released, "{tool}: passes are asked for only while the button is down");
    }
    for tool in ["warp", "scallop", "crystallize", "wrinkle"] {
        let held = hold_still(tool, &[0.2, 0.2]);
        assert_eq!(held.points.len(), 1, "{tool} waits for the pointer to move");
        assert!(!held.asks_held, "{tool} asks for no passes");
    }
}

/// The time of a slow frame does not count as held when the pointer moved or let go in it: a click is one application
/// of the brush, and a drag makes the same stroke as in fast frames.
#[test]
fn slow_frames_add_nothing_to_a_click_or_a_drag() {
    for tool in ["twirl", "pucker", "bloat"] {
        assert_eq!(press_brush(tool, &[], 0.2).points.len(), 1, "{tool}: a click whose release comes in a slow frame");
        let drag = |frame: f64| press_brush(tool, &[(frame, 12.0), (frame, 12.0), (frame, 12.0)], frame).points;
        let fast = drag(0.01);
        assert_eq!(drag(0.2), fast, "{tool}: a drag in slow frames");
        let rested = press_brush(tool, &[(0.01, 12.0), (0.01, 12.0), (0.2, 0.0), (0.01, 12.0)], 0.01).points;
        assert!(rested.len() > fast.len(), "{tool}: a rest during the drag counts: {rested:?}");
        // Farther than the pointer moves at rest ([`REST_SLOP`]), and within the click distance (`size.hit.slop`, 3).
        const SLIP: f32 = 2.5;
        let click = press_brush(tool, &[(0.01, SLIP), (0.02, 0.0), (0.02, 0.0)], 0.01).points;
        assert_eq!(click.len(), 1, "{tool}: a click whose pointer slips: {click:?}");
        // A slip after the press too short for a drag: the brush works where the pointer came to rest.
        let slipped = press_brush(tool, &[(0.01, SLIP), (0.2, 0.0), (0.2, 0.0)], 0.01).points;
        assert!(slipped.len() > 2 && slipped.last() != slipped.first(), "{tool}: a rest after a slip counts: {slipped:?}");
        // Past the click distance the press is a drag, and the point it moved to joins the stroke.
        let dragged = press_brush(tool, &[(0.01, 4.0), (0.02, 0.0), (0.02, 0.0)], 0.01).points;
        assert_eq!(dragged.len(), 2, "{tool}: a short drag: {dragged:?}");
        assert_ne!(dragged[0], dragged[1], "{tool}: a short drag ends where the pointer went");
    }
}

/// A pass in which the pointer left the point where it rests and came back, or the view moved by less than the pointer
/// may slip, gives no time. The hold starts over after it, without the part of a period held before.
#[test]
fn a_hold_starts_over_when_the_pointer_or_the_view_moved() {
    for tool in ["twirl", "pucker", "bloat"] {
        let count = |steps: &[(f64, During)]| press_through(tool, steps, 0.01).points.len();
        assert_eq!(count(&[(0.2, During::AwayAndBack), (0.2, During::AwayAndBack)]), 1, "{tool}: the pointer left and came back");
        assert_eq!(count(&[(0.2, During::Scrolled(0.5)), (0.2, During::Scrolled(0.5))]), 1, "{tool}: the view moved");
        assert_eq!(count(&[(0.15, During::Still), (0.15, During::Still)]), 4, "{tool}: the press and three periods");
        for moved in [During::AwayAndBack, During::Scrolled(0.5)] {
            let restarted = count(&[(0.15, During::Still), (0.01, moved), (0.15, During::Still)]);
            assert_eq!(restarted, 3, "{tool}: the press and one period on each side of the move");
        }
    }
}

/// The time the button is held on the canvas goes only to the stroke the canvas's own press began, not to one a control
/// request started since. The canvas asks for no passes for that one.
#[test]
fn a_hold_on_the_canvas_adds_nothing_to_a_control_requests_stroke() {
    for tool in ["twirl", "pucker", "bloat"] {
        let held = press_through(tool, &[(0.2, During::Still), (0.01, During::ControlStroke), (0.2, During::Still), (0.2, During::Still)], 0.01);
        assert_eq!(held.points, [json!([100.0, 150.0])], "{tool}: the control request's press alone");
        assert_eq!(held.undo_steps, 2, "{tool}: one undo step for each stroke");
        assert!(!held.asks_held, "{tool}: no passes are asked for");
        let hold = |between| press_through(tool, &[(0.2, During::Still), (0.01, between), (0.2, During::Still)], 0.01);
        assert_eq!(hold(During::ControlSizing).points, hold(During::Still).points, "{tool}: the hold goes on after Alt sizes the brush");
        // The canvas press sizes the brush with Alt, so the control request's stroke is the first one.
        let steps = [(0.01, During::ControlStroke), (0.2, During::Still), (0.2, During::Still)];
        let sized = press_with(egui::Modifiers::ALT, tool, &steps, 0.01);
        assert_eq!(sized.points, [json!([100.0, 150.0])], "{tool}: a canvas press that sizes the brush holds no stroke");
        assert!(!sized.asks_held, "{tool}: no passes are asked for while Alt sizes the brush");
    }
}

/// How far the brush tip round the plain crosshair reaches to the side and up from the pointer, in screen points, where the
/// pointer the canvas last asked for is that.
fn precise_tip(ctx: &egui::Context) -> Option<egui::Vec2> {
    use craft::behavior::{Cursor, PaintedCursor, RingTone};
    let Some(Cursor::Painted(PaintedCursor::Ringed { pointer, rings, tone: RingTone::BlackOnWhite, .. })) = craft::ui::runtime::cursor::current(ctx)
    else {
        return None;
    };
    let [ring] = &rings[..] else { return None };
    (*pointer == PaintedCursor::Crosshair).then(|| ring.points.iter().fold(egui::Vec2::ZERO, |far, p| far.max(p.to_vec2().abs())))
}

/// Use Precise Cursors or Caps Lock, or both, gives the Blob Brush, the Eraser and a liquify tool the crosshair with the
/// outline of the tip round it, at the tip's size, angle and roundness and at the zoom. With both off, each shows its tip.
#[test]
fn precise_cursors_keep_the_brush_tip_round_the_crosshair() {
    use craft::ui::runtime::windows::WindowHost;
    use serde_json::json;
    // Each tip is 20 pt wide and 40 pt tall.
    let upright = [("size", 40), ("angle", 90), ("roundness", 50)];
    for (tool, options) in [("blobBrush", &upright[..]), ("eraser", &upright[..]), ("warp", &[("width", 20), ("height", 40)][..])] {
        let mut app = VectorcraftApp::new(Session::new(), Default::default());
        app.run("file.new", json!({"width": 400, "height": 300})).unwrap();
        app.select_tool(tool);
        for (option, value) in options {
            app.session.set_tool_option(option, &json!(value));
        }
        let ctx = crate::testing::ui_context();
        frame(&mut app, &ctx, vec![]);
        for zoom in [100, 250] {
            app.run("view.setZoom", json!({"zoom": zoom, "center": [200, 150]})).unwrap();
            frame(&mut app, &ctx, vec![]);
            let view = app.canvas_view().unwrap();
            let at = view.to_screen(Point::new(200.0, 150.0));
            let want = view.to_screen(Point::new(210.0, 170.0)) - at;
            for (preference, caps_lock) in [(false, false), (true, false), (false, true), (true, true), (false, false)] {
                app.run("prefs.set", json!({"key": "usePreciseCursors", "value": preference})).unwrap();
                WindowHost::of(&ctx).set_caps_lock(Some(caps_lock));
                frame(&mut app, &ctx, vec![egui::Event::PointerMoved(at)]);
                frame(&mut app, &ctx, vec![egui::Event::PointerMoved(at + egui::vec2(1.0, 0.0))]);
                let case = format!("{tool} at {zoom}%, Use Precise Cursors {preference}, Caps Lock {caps_lock}");
                assert_eq!(app.session.caps_lock, caps_lock, "{case}: the session takes the host's Caps Lock state");
                if preference || caps_lock {
                    let far = precise_tip(&ctx).unwrap_or_else(|| panic!("{case}: {:?}", craft::ui::runtime::cursor::current(&ctx)));
                    // The ring is a polygon, whose sides are up to a tenth of a point inside the ellipse.
                    assert!((far - want).abs().max_elem() < 0.15, "{case}: {far:?}, not {want:?}");
                } else {
                    assert!(shows_tip(&ctx), "{case}: {:?}", craft::ui::runtime::cursor::current(&ctx));
                }
            }
        }
    }
}

/// Over the canvas the Pen, the Paintbrush, the Pencil and the Magic Wand show their own glyphs (#1998), and Caps Lock
/// swaps each for the crosshair.
#[test]
fn drawing_tools_show_their_own_glyph_over_the_canvas() {
    use craft::behavior::{Cursor, PaintedCursor};
    use craft::ui::runtime::windows::WindowHost;
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.run("file.new", serde_json::json!({"width": 400, "height": 300})).unwrap();
    let ctx = crate::testing::ui_context();
    frame(&mut app, &ctx, vec![]);
    let at = app.canvas_view().unwrap().to_screen(Point::new(200.0, 150.0));
    let mut step = 0.0;
    for (tool, glyph) in
        [("pen", "cursor-pen-new"), ("paintbrush", "cursor-paintbrush"), ("pencil", "cursor-pencil-new"), ("magicWand", "cursor-magic-wand")]
    {
        app.select_tool(tool);
        for caps_lock in [false, true] {
            WindowHost::of(&ctx).set_caps_lock(Some(caps_lock));
            for _ in 0..2 {
                step += 1.0;
                frame(&mut app, &ctx, vec![egui::Event::PointerMoved(at + egui::vec2(step, 0.0))]);
            }
            let shown = craft::ui::runtime::cursor::current(&ctx);
            if caps_lock {
                assert_eq!(shown, Some(PaintedCursor::Crosshair.into()), "{tool} with Caps Lock");
            } else {
                let Some(Cursor::Painted(PaintedCursor::Tool { icon, .. } | PaintedCursor::Drawn { icon, .. })) = &shown else {
                    panic!("{tool} shows {shown:?}")
                };
                assert_eq!(icon.name(), glyph, "{tool}");
            }
        }
    }
}

/// `view.capsLock` sets the Caps Lock state the tools and the canvas's pointer follow until the host's state changes.
#[test]
fn the_caps_lock_command_gives_the_brushes_the_crosshair() {
    use craft::ui::runtime::windows::WindowHost;
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.run("file.new", serde_json::json!({"width": 400, "height": 300})).unwrap();
    app.select_tool("blobBrush");
    let ctx = crate::testing::ui_context();
    WindowHost::of(&ctx).set_caps_lock(Some(false));
    frame(&mut app, &ctx, vec![]);
    let at = app.canvas_view().unwrap().to_screen(Point::new(200.0, 150.0));
    frame(&mut app, &ctx, vec![egui::Event::PointerMoved(at)]);
    assert!(shows_tip(&ctx));
    app.run("view.capsLock", serde_json::json!({"on": true})).unwrap();
    frame(&mut app, &ctx, vec![egui::Event::PointerMoved(at + egui::vec2(1.0, 0.0))]);
    assert!(app.session.caps_lock, "the host's unchanged state leaves the command's in place");
    assert!(precise_tip(&ctx).is_some(), "{:?}", craft::ui::runtime::cursor::current(&ctx));
    app.run("view.capsLock", serde_json::json!({"on": false})).unwrap();
    frame(&mut app, &ctx, vec![egui::Event::PointerMoved(at)]);
    assert!(shows_tip(&ctx));
    // With the host's Caps Lock on, the command turns it off for the tools and the canvas's pointer alike.
    WindowHost::of(&ctx).set_caps_lock(Some(true));
    frame(&mut app, &ctx, vec![egui::Event::PointerMoved(at + egui::vec2(1.0, 0.0))]);
    assert!(precise_tip(&ctx).is_some(), "{:?}", craft::ui::runtime::cursor::current(&ctx));
    app.run("view.capsLock", serde_json::json!({"on": false})).unwrap();
    frame(&mut app, &ctx, vec![egui::Event::PointerMoved(at)]);
    assert!(!app.session.caps_lock);
    assert!(shows_tip(&ctx));
}

/// A `view.capsLock` call that runs before the first canvas pass stays in place, whichever value it sets, until the
/// host's Caps Lock changes.
#[test]
fn the_caps_lock_command_before_the_first_frame_stays_in_place() {
    use craft::ui::runtime::windows::WindowHost;
    for on in [true, false] {
        let mut app = VectorcraftApp::new(Session::new(), Default::default());
        app.run("file.new", serde_json::json!({"width": 400, "height": 300})).unwrap();
        app.select_tool("blobBrush");
        app.run("view.capsLock", serde_json::json!({ "on": on })).unwrap();
        let ctx = crate::testing::ui_context();
        WindowHost::of(&ctx).set_caps_lock(Some(!on));
        frame(&mut app, &ctx, vec![]);
        assert_eq!(app.session.caps_lock, on, "command {on}: the first host reading is only the baseline");
        frame(&mut app, &ctx, vec![]);
        assert_eq!(app.session.caps_lock, on, "command {on}: the host's unchanged state leaves the command's in place");
        WindowHost::of(&ctx).set_caps_lock(Some(on));
        frame(&mut app, &ctx, vec![]);
        WindowHost::of(&ctx).set_caps_lock(Some(!on));
        frame(&mut app, &ctx, vec![]);
        assert_eq!(app.session.caps_lock, !on, "command {on}: a change of the host's state replaces the command's");
    }
}

/// Without a `view.capsLock` call, the first canvas pass takes the host's Caps Lock state.
#[test]
fn the_first_frame_takes_the_hosts_caps_lock_state() {
    use craft::ui::runtime::windows::WindowHost;
    for on in [true, false] {
        let mut app = VectorcraftApp::new(Session::new(), Default::default());
        app.run("file.new", serde_json::json!({"width": 400, "height": 300})).unwrap();
        app.select_tool("blobBrush");
        let ctx = crate::testing::ui_context();
        WindowHost::of(&ctx).set_caps_lock(Some(on));
        frame(&mut app, &ctx, vec![]);
        assert_eq!(app.session.caps_lock, on, "host {on}");
    }
}

/// A `view.capsLock` call that only reads the state does not stop the first canvas pass from taking the host's.
#[test]
fn a_caps_lock_read_before_the_first_frame_leaves_the_host_state_to_follow() {
    use craft::ui::runtime::windows::WindowHost;
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.run("file.new", serde_json::json!({"width": 400, "height": 300})).unwrap();
    assert_eq!(app.run("view.capsLock", serde_json::json!({})).unwrap(), serde_json::json!({"on": false}));
    let ctx = crate::testing::ui_context();
    WindowHost::of(&ctx).set_caps_lock(Some(true));
    frame(&mut app, &ctx, vec![]);
    assert!(app.session.caps_lock);
}

/// The host's Caps Lock changes to the state a preview shows already. Cancel keeps it, also when that was the
/// first reading of the host's state.
#[test]
fn canceling_a_preview_keeps_the_hosts_caps_lock_change() {
    use craft::ui::runtime::windows::WindowHost;
    for (on, read_before) in [(true, true), (false, true), (true, false)] {
        let mut app = VectorcraftApp::new(Session::new(), Default::default());
        app.run("file.new", serde_json::json!({"width": 400, "height": 300})).unwrap();
        let ctx = crate::testing::ui_context();
        WindowHost::of(&ctx).set_caps_lock(Some(!on));
        if read_before {
            frame(&mut app, &ctx, vec![]);
            assert_eq!(app.session.caps_lock, !on, "to {on}");
        }
        app.session.begin_interaction("Caps Lock").unwrap();
        let caps = serde_json::json!({"commands": [{"command": "view.capsLock", "params": {"on": on}}]});
        app.session.preview("command.batch", &caps).unwrap();
        assert_eq!(app.session.caps_lock, on, "to {on}, read before {read_before}: the preview shows its state");
        WindowHost::of(&ctx).set_caps_lock(Some(on));
        frame(&mut app, &ctx, vec![]);
        assert!(app.session.in_interaction(), "to {on}, read before {read_before}: the preview is still open");
        app.session.cancel_interaction().unwrap();
        frame(&mut app, &ctx, vec![]);
        assert_eq!(app.session.caps_lock, on, "to {on}, read before {read_before}");
    }
}

/// The moves of one pass reach the Pencil together: the pass previews the stroke once, and the path the release draws
/// runs from the press to the last move.
#[test]
fn a_pencil_pass_of_four_moves_previews_once() {
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.run("file.new", serde_json::json!({"width": 400, "height": 300})).unwrap();
    app.select_tool("pencil");
    let ctx = crate::testing::ui_context();
    frame(&mut app, &ctx, vec![]);
    let view = app.canvas_view().unwrap();
    let on_wave = |x: f64| Point::new(x, 150.0 + 20.0 * (x / 15.0).sin());
    let at = |x: f64| view.to_screen(on_wave(x));
    let button =
        |x: f64, pressed| egui::Event::PointerButton { pos: at(x), button: egui::PointerButton::Primary, pressed, modifiers: Default::default() };
    let moves = |from: f64, n: u32| (1..=n).map(|i| egui::Event::PointerMoved(at(from + 6.0 * f64::from(i)))).collect::<Vec<_>>();
    frame(&mut app, &ctx, vec![egui::Event::PointerMoved(at(100.0)), button(100.0, true)]);
    frame(&mut app, &ctx, moves(100.0, 4));
    // Each preview the pass runs moves the revision by the same amount.
    let revision = |app: &VectorcraftApp| app.session.active().unwrap().revision;
    let before = revision(&app);
    frame(&mut app, &ctx, moves(124.0, 1));
    let one = revision(&app) - before;
    assert!(one > 0, "a pass of one move previews the stroke");
    let before = revision(&app);
    frame(&mut app, &ctx, moves(130.0, 4));
    assert_eq!(revision(&app) - before, one, "a pass of 4 moves previews the stroke once, as a pass of one move does");
    frame(&mut app, &ctx, vec![button(154.0, false)]);
    let mut ends = vec![];
    app.session.active().unwrap().doc.walk(|n| {
        if let Some(pd) = n.path_data() {
            ends.extend(pd.subpaths.iter().filter_map(|sp| Some((sp.anchors.first()?.p, sp.anchors.last()?.p))));
        }
    });
    let near = |a: Point, x: f64| a.distance(on_wave(x)) < 0.5;
    assert!(matches!(ends.as_slice(), [(first, last)] if near(*first, 100.0) && near(*last, 154.0)), "{ends:?}");
}

/// The paths and undo steps after a selection tool drag of two selected rectangles. When the release has its own
/// pass, also records the revision change in the last move pass and the overlays before the release.
#[derive(Debug, PartialEq)]
struct MoveDrag {
    last_pass: Option<u64>,
    overlays: Vec<vectorcraft_tools::Overlay>,
    paths: Vec<craft_geom::PathData>,
    undo: Vec<String>,
}

/// Drags two selected rectangles with the selection tool (with Alt held, `copy`, so the drag copies them) along a
/// zigzag of 16 moves after the move begins, `per_pass` moves to a pass. The release follows the last move in the
/// same pass if `release_with_moves` is true, or in its own pass otherwise. The last move lines the grabbed rectangle
/// up with a third, unselected one, which shows Smart Guides.
fn move_drag(copy: bool, per_pass: usize, release_with_moves: bool) -> MoveDrag {
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.run("file.new", serde_json::json!({"width": 400, "height": 300})).unwrap();
    let a = app.run("shape.rectangle", serde_json::json!({"x": 50, "y": 50, "width": 40, "height": 40})).unwrap()["id"].clone();
    let b = app.run("shape.rectangle", serde_json::json!({"x": 110, "y": 50, "width": 40, "height": 40})).unwrap()["id"].clone();
    app.run("shape.rectangle", serde_json::json!({"x": 250, "y": 150, "width": 40, "height": 40})).unwrap();
    app.run("select.set", serde_json::json!({"ids": [a, b]})).unwrap();
    app.select_tool("selection");
    let ctx = crate::testing::ui_context();
    let modifiers = if copy { egui::Modifiers::ALT } else { egui::Modifiers::NONE };
    let pass = |app: &mut VectorcraftApp, events: Vec<egui::Event>| frame(app, &ctx, events);
    pass(&mut app, vec![]);
    let view = app.canvas_view().unwrap();
    let at = |x: f64, y: f64| view.to_screen(Point::new(x, y));
    let button = |pos, pressed| egui::Event::PointerButton { pos, button: egui::PointerButton::Primary, pressed, modifiers };
    pass(&mut app, vec![egui::Event::ModifiersChanged(modifiers), egui::Event::PointerMoved(at(70.0, 70.0)), button(at(70.0, 70.0), true)]);
    // Past the drag threshold: the move begins.
    pass(&mut app, vec![egui::Event::PointerMoved(at(80.0, 75.0))]);
    pass(&mut app, vec![egui::Event::PointerMoved(at(90.0, 80.0))]);
    assert!(app.session.tool_moves_selection(), "the drag moves the selection");
    // The last move puts the grabbed rectangle's top-left on the third rectangle's.
    let moves: Vec<_> = (1..=16)
        .map(|i| {
            let t = f64::from(i) / 16.0;
            let wobble = if i % 2 == 0 { 12.0 } else { -12.0 };
            let y = if i == 16 { 170.0 } else { 80.0 + 90.0 * t + wobble };
            egui::Event::PointerMoved(at(90.0 + 180.0 * t, y))
        })
        .collect();
    let release = button(at(270.0, 170.0), false);
    let chunks = moves.chunks(per_pass);
    let last_chunk = chunks.len() - 1;
    let mut last_pass = None;
    for (i, chunk) in chunks.enumerate() {
        let mut events = chunk.to_vec();
        if release_with_moves && i == last_chunk {
            events.push(release.clone());
        }
        let before = app.session.active().unwrap().revision;
        pass(&mut app, events);
        if !release_with_moves && i == last_chunk {
            last_pass = Some(app.session.active().unwrap().revision - before);
        }
    }
    let overlays = if release_with_moves {
        vec![]
    } else {
        let view_info = app.view_info();
        let overlays = app.session.overlays(view_info);
        pass(&mut app, vec![release]);
        overlays
    };
    let mut paths = vec![];
    app.session.active().unwrap().doc.walk(|n| {
        if let Some(pd) = n.path_data() {
            paths.push(pd.clone());
        }
    });
    let undo = app.session.active().unwrap().history.undo.iter().map(|e| e.label.clone()).collect();
    MoveDrag { last_pass, overlays, paths, undo }
}

/// A pass of 8 moves of a Move or Copy drag of several selected objects applies the preview once, as a pass of one
/// move does, and the drag ends as it does when each move comes in a pass of its own: the same paths, the same guides
/// and measurement label before the release, and the same undo step. Releasing in the last move pass preserves
/// the paths and undo steps.
#[test]
fn a_move_pass_of_eight_moves_previews_once() {
    for copy in [false, true] {
        let separate = move_drag(copy, 1, false);
        let grouped = move_drag(copy, 8, false);
        assert!(separate.last_pass.unwrap() > 0, "copy {copy}: a pass of one move previews the move");
        assert_eq!(grouped.last_pass, separate.last_pass, "copy {copy}: a pass of 8 moves previews once, as a pass of one move does");
        let label = |o: &vectorcraft_tools::Overlay| matches!(o, vectorcraft_tools::Overlay::Measure { .. });
        assert!(separate.overlays.iter().any(label), "copy {copy}: the last move shows its measurement label: {:?}", separate.overlays);
        assert!(separate.overlays.iter().any(|o| !label(o)), "copy {copy}: the last move shows Smart Guides: {:?}", separate.overlays);
        assert_eq!(grouped.overlays, separate.overlays, "copy {copy}: the same guides and label before the release");
        assert_eq!(grouped.paths, separate.paths, "copy {copy}: the release leaves the same paths");
        assert_eq!(grouped.paths.len(), if copy { 5 } else { 3 }, "copy {copy}: the copy adds two rectangles");
        assert_eq!(grouped.undo, separate.undo, "copy {copy}: the same undo steps");
        assert_eq!(grouped.undo.last().map(String::as_str), Some(if copy { "Copy" } else { "Move" }));
        let released_with_moves = move_drag(copy, 8, true);
        assert_eq!(released_with_moves.paths, grouped.paths, "copy {copy}: releasing with the last moves leaves the same paths");
        assert_eq!(released_with_moves.undo, grouped.undo, "copy {copy}: releasing with the last moves leaves the same undo steps");
    }
}

/// The release reaches the Pencil after the moves of its pass: a pass of 4 moves and the release previews the moves
/// once, as a pass of one move and the release does, and the path runs from the press to the release.
#[test]
fn a_pencil_release_with_moves_previews_once() {
    // The revision's change in the pass that releases after `last` moves, and the ends of the paths drawn.
    let stroke = |last: u32| {
        let mut app = VectorcraftApp::new(Session::new(), Default::default());
        app.run("file.new", serde_json::json!({"width": 400, "height": 300})).unwrap();
        app.select_tool("pencil");
        let ctx = crate::testing::ui_context();
        frame(&mut app, &ctx, vec![]);
        let view = app.canvas_view().unwrap();
        let on_wave = |x: f64| Point::new(x, 150.0 + 20.0 * (x / 15.0).sin());
        let at = |x: f64| view.to_screen(on_wave(x));
        let button =
            |x: f64, pressed| egui::Event::PointerButton { pos: at(x), button: egui::PointerButton::Primary, pressed, modifiers: Default::default() };
        let moves = |from: f64, n: u32| (1..=n).map(|i| egui::Event::PointerMoved(at(from + 6.0 * f64::from(i)))).collect::<Vec<_>>();
        frame(&mut app, &ctx, vec![egui::Event::PointerMoved(at(100.0)), button(100.0, true)]);
        frame(&mut app, &ctx, moves(100.0, 4));
        let before = app.session.active().unwrap().revision;
        let end = 124.0 + 6.0 * f64::from(last);
        let mut pass = moves(124.0, last);
        pass.push(button(end, false));
        frame(&mut app, &ctx, pass);
        let changed = app.session.active().unwrap().revision - before;
        let mut ends = vec![];
        app.session.active().unwrap().doc.walk(|n| {
            if let Some(pd) = n.path_data() {
                ends.extend(pd.subpaths.iter().filter_map(|sp| Some((sp.anchors.first()?.p, sp.anchors.last()?.p))));
            }
        });
        let near = |a: Point, x: f64| a.distance(on_wave(x)) < 0.5;
        assert!(matches!(ends.as_slice(), [(first, last)] if near(*first, 100.0) && near(*last, end)), "{ends:?}");
        changed
    };
    let one = stroke(1);
    assert!(one > stroke(0), "a move in the release's pass previews the stroke");
    assert_eq!(stroke(4), one, "a pass of 4 moves and the release previews the moves once, as a pass of one move does");
}

/// The Pencil draws the same path when the moves come in passes of 4, the last one with the release, as when each move
/// comes in a pass of its own: the moves inside a pass bend the path.
#[test]
fn a_pencil_stroke_in_passes_of_four_keeps_every_bend() {
    let stroke = |grouped: bool| {
        let mut app = VectorcraftApp::new(Session::new(), Default::default());
        app.run("file.new", serde_json::json!({"width": 400, "height": 300})).unwrap();
        app.select_tool("pencil");
        let ctx = crate::testing::ui_context();
        frame(&mut app, &ctx, vec![]);
        let view = app.canvas_view().unwrap();
        let start = view.to_screen(Point::new(80.0, 150.0));
        let end = view.to_screen(Point::new(320.0, 150.0));
        let button = |pos, pressed| egui::Event::PointerButton { pos, button: egui::PointerButton::Primary, pressed, modifiers: Default::default() };
        // Every fourth move lies on the chord: a path made from the last move of each pass alone has no bend.
        let moves: Vec<_> = (1..=12)
            .zip([90.0, 210.0, 90.0, 150.0, 90.0, 210.0, 90.0, 150.0, 90.0, 210.0, 90.0, 150.0])
            .map(|(i, y)| egui::Event::PointerMoved(view.to_screen(Point::new(80.0 + 20.0 * f64::from(i), y))))
            .collect();
        frame(&mut app, &ctx, vec![egui::Event::PointerMoved(start), button(start, true)]);
        let pass_size = if grouped { 4 } else { 1 };
        for (i, chunk) in moves.chunks(pass_size).enumerate() {
            let mut events = chunk.to_vec();
            if grouped && (i + 1) * pass_size == moves.len() {
                events.push(button(end, false));
            }
            frame(&mut app, &ctx, events);
        }
        if !grouped {
            frame(&mut app, &ctx, vec![button(end, false)]);
        }
        let mut paths = vec![];
        app.session.active().unwrap().doc.walk(|n| {
            if let Some(pd) = n.path_data() {
                paths.push(pd.clone());
            }
        });
        paths
    };
    let separate = stroke(false);
    let grouped = stroke(true);
    assert_eq!(grouped, separate, "grouping moves with the release preserves every path's data");
    assert_eq!(separate.len(), 1, "the stroke creates one path");
    assert_eq!(separate[0].subpaths.len(), 1, "the stroke creates one subpath");
    let anchors = &separate[0].subpaths[0].anchors;
    let first = anchors.first().unwrap().p;
    let last = anchors.last().unwrap().p;
    let chord = first.distance(last);
    assert!(chord > 1.0, "the stroke has distinct endpoints");
    assert!(
        anchors.iter().any(|a| {
            let cross = (last.x - first.x) * (a.p.y - first.y) - (last.y - first.y) * (a.p.x - first.x);
            cross.abs() / chord > 1.0
        }),
        "the finished path has a bend more than 1 pt from its chord"
    );
}
