use super::*;
use craft_geom::Point;
use egui::{Modifiers, PointerButton, pos2, vec2};
use serde_json::json;
use vectorcraft_doc::Unit;
use vectorcraft_engine::Session;

const SIZE: Vec2 = Vec2::new(90.0, 22.0);
const GAP: f32 = 6.0;

fn canvas() -> Rect {
    Rect::from_min_size(Pos2::ZERO, vec2(800.0, 600.0))
}

/// Inside a circle with room the box is on the upper side of the line, whichever way the line runs, and within the
/// circle; in a circle too small for it, it is beside the second point. It covers neither point.
#[test]
fn the_box_sits_in_the_circle_by_the_line_when_there_is_room() {
    let c = pos2(400.0, 300.0);
    for degrees in [0.0f32, 60.0, 90.0, 150.0, 240.0] {
        let v = Vec2::angled(degrees.to_radians());
        for (radius, fits) in [(150.0, true), (20.0, false)] {
            let (from, to) = (c - v * radius, c + v * radius);
            let r = place(SIZE, from, to, Some((c, radius)), canvas(), GAP);
            let corners = [r.left_top(), r.right_top(), r.left_bottom(), r.right_bottom()];
            assert_eq!(corners.iter().all(|p| p.distance(c) <= radius), fits, "{degrees} {radius}: {r:?}");
            assert!(!r.contains(from) && !r.contains(to) && canvas().contains_rect(r), "{degrees} {radius}: {r:?}");
            if fits {
                // The corners' signed distances from the line: all on one side when the least and the greatest are.
                let line = corners.map(|p| v.x * (p.y - c.y) - v.y * (p.x - c.x));
                let (least, greatest) = line.iter().fold((f32::INFINITY, f32::NEG_INFINITY), |(lo, hi), d| (lo.min(*d), hi.max(*d)));
                assert!(least > 0.0 || greatest < 0.0, "{degrees}: off the line {line:?}");
                assert!(r.center().y <= c.y + 0.01, "{degrees}: above the line");
            }
        }
    }
}

/// Near a corner of the canvas, and between two points close together, the box stays on the canvas and off both points.
#[test]
fn the_box_stays_on_the_canvas_and_off_the_points() {
    let all = canvas();
    for to in [all.left_top(), all.right_top(), all.left_bottom(), all.right_bottom(), all.center()] {
        let to = all.shrink(3.0).clamp(to);
        for from in [to + vec2(20.0, 20.0), to - vec2(20.0, 20.0), to + vec2(20.0, -20.0)] {
            let r = place(SIZE, from, to, None, all, GAP);
            assert!(all.contains_rect(r) && !r.contains(from) && !r.contains(to), "{from:?} {to:?}: {r:?}");
        }
    }
}

/// With a decimal comma the comma is the box's decimal point and the point its grouping mark, both ways.
#[test]
fn a_decimal_comma_changes_places_with_the_point() {
    assert_eq!(swap_marks("12,5 mm", ','), "12.5 mm");
    assert_eq!(swap_marks("1.000", ','), "1,000");
    assert_eq!(swap_marks("12.5", '.'), "12.5");
}

/// One frame of the whole app with `events`.
fn step(app: &mut VectorcraftApp, ctx: &egui::Context, events: Vec<Event>) -> egui::FullOutput {
    crate::testing::app_frame(
        app,
        ctx,
        egui::RawInput { screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(1600.0, 850.0))), events, ..Default::default() },
    )
}

fn key(key: Key, text: &str) -> Vec<Event> {
    let press = |pressed| Event::Key { key, physical_key: None, pressed, repeat: false, modifiers: Modifiers::NONE };
    let mut events = vec![press(true)];
    if !text.is_empty() {
        events.push(Event::Text(text.into()));
    }
    events.push(press(false));
    events
}

/// The Circle tool in the whole app before the first point.
fn circle_tool() -> (VectorcraftApp, egui::Context) {
    crate::i18n::set_current(crate::i18n::Lang::EN);
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.session.execute("file.new", &json!({"width": 400, "height": 300})).unwrap();
    app.ui.view.smart_guides = false;
    app.ui.view.snap_to_point = false;
    app.select_tool("circle");
    let ctx = crate::testing::window_context();
    for _ in 0..3 {
        step(&mut app, &ctx, vec![]);
    }
    (app, ctx)
}

/// The Circle tool in the whole app with its first point at (100, 100) and the pointer 40 pt to its right.
fn first_point() -> (VectorcraftApp, egui::Context) {
    let (mut app, ctx) = circle_tool();
    let view = app.canvas_view().unwrap();
    let at = view.to_screen(Point::new(100.0, 100.0));
    let button = |pressed| Event::PointerButton { pos: at, button: PointerButton::Primary, pressed, modifiers: Modifiers::NONE };
    step(&mut app, &ctx, vec![Event::PointerMoved(at)]);
    step(&mut app, &ctx, vec![button(true)]);
    step(&mut app, &ctx, vec![button(false)]);
    step(&mut app, &ctx, vec![Event::PointerMoved(view.to_screen(Point::new(140.0, 100.0)))]);
    (app, ctx)
}

fn shown(app: &mut VectorcraftApp) -> Option<Vec<ValueCell>> {
    let view = app.view_info();
    cells(&app.session.overlays(view)).map(<[ValueCell]>::to_vec)
}

fn circle(app: &VectorcraftApp) -> Option<craft_geom::Rect> {
    let st = app.session.active().unwrap();
    let id = st.selection.objects.first()?;
    st.doc.node(*id)?.geometric_bounds()
}

/// After the first click, digits and a unit typed with no other click size the circle toward the pointer, and Enter
/// draws it. The letters of the unit choose no tool.
#[test]
fn a_size_typed_after_the_first_point_draws_that_circle() {
    let (mut app, ctx) = first_point();
    for (k, text) in [(Key::Num3, "3"), (Key::Num0, "0"), (Key::M, "m"), (Key::M, "m")] {
        step(&mut app, &ctx, key(k, text));
    }
    assert_eq!(app.session.tool_id(), "circle");
    assert_eq!(shown(&mut app).unwrap()[0].text, "30mm");
    step(&mut app, &ctx, key(Key::Enter, ""));
    let d = Unit::Millimeters.to_pt(30.0);
    let r = circle(&app).expect("a circle is drawn");
    assert!((r.width() - d).abs() < 1e-6 && (r.x0 - 100.0).abs() < 1e-6 && (r.center().y - 100.0).abs() < 1e-6, "{r:?}");
    assert!(shown(&mut app).is_none());
}

/// Keys of one frame keep their order: Backspace takes off the character before it, Tab goes to the angle after the
/// size, and what follows types the angle. The box still shows after Escape empties it, until the next one.
#[test]
fn the_keys_of_one_frame_reach_the_box_in_order() {
    let (mut app, ctx) = first_point();
    let events = [key(Key::Num5, "5"), key(Key::Backspace, ""), key(Key::Num7, "7"), key(Key::Tab, ""), key(Key::Num9, "9"), key(Key::Num0, "0")];
    step(&mut app, &ctx, events.concat());
    step(&mut app, &ctx, vec![]);
    let cells = shown(&mut app).unwrap();
    assert_eq!(cells.iter().map(|c| (c.text.as_str(), c.typed, c.active)).collect::<Vec<_>>(), [("7", true, false), ("90", true, true)]);
    step(&mut app, &ctx, key(Key::Escape, ""));
    assert!(shown(&mut app).unwrap().iter().all(|c| !c.typed), "the first Escape empties the box");
    step(&mut app, &ctx, key(Key::Escape, ""));
    assert!(shown(&mut app).is_none() && circle(&app).is_none(), "the second drops the first point");
    // What follows an Escape or an Enter that leaves the box open is typed in it.
    for stays in [Key::Escape, Key::Enter] {
        let (mut app, ctx) = first_point();
        step(&mut app, &ctx, [key(Key::Num5, "5"), key(Key::Plus, "+"), key(stays, ""), key(Key::Num8, "8")].concat());
        let text = if stays == Key::Escape { "8" } else { "5+8" };
        assert_eq!(shown(&mut app).unwrap()[0].text, text, "{stays:?}");
    }
}

/// A press and release delivered before the frame's Enter leave no barriers blocking the text after them.
#[test]
fn text_after_enter_and_a_click_in_one_frame_reaches_the_box() {
    let (mut app, ctx) = first_point();
    step(&mut app, &ctx, vec![Event::Text("5+".into())]);
    assert_eq!(shown(&mut app).unwrap()[0].text, "5+");
    let at = app.canvas_view().unwrap().to_screen(Point::new(140.0, 100.0));
    let button = |pressed| Event::PointerButton { pos: at, button: PointerButton::Primary, pressed, modifiers: Modifiers::NONE };
    step(
        &mut app,
        &ctx,
        vec![
            Event::Key { key: Key::Enter, physical_key: None, pressed: true, repeat: false, modifiers: Modifiers::NONE },
            button(true),
            button(false),
            Event::Text("8".into()),
        ],
    );
    for _ in 0..3 {
        step(&mut app, &ctx, vec![]);
    }
    assert_eq!(shown(&mut app).unwrap()[0].text, "5+8");
    assert!(circle(&app).is_none());
}

/// Text after the first press in the same frame reaches the new box once; text before the press stays out.
#[test]
fn text_in_the_frame_of_the_first_point_reaches_the_box() {
    let (mut app, ctx) = circle_tool();
    let view = app.canvas_view().unwrap();
    let at = view.to_screen(Point::new(100.0, 100.0));
    let button = |pressed| Event::PointerButton { pos: at, button: PointerButton::Primary, pressed, modifiers: Modifiers::NONE };
    step(&mut app, &ctx, vec![Event::PointerMoved(at)]);
    step(&mut app, &ctx, vec![Event::Text("8".into())]);
    assert!(shown(&mut app).is_none());
    step(&mut app, &ctx, vec![Event::Text("9".into()), button(true), button(false), Event::Text("30".into())]);
    step(&mut app, &ctx, vec![]);
    assert_eq!(shown(&mut app).unwrap()[0].text, "30");
    step(&mut app, &ctx, key(Key::Enter, ""));
    let r = circle(&app).expect("a circle is drawn");
    assert!((r.width() - 30.0).abs() < 1e-6, "{r:?}");
    assert!(shown(&mut app).is_none());
}

/// Text after the first click reaches the new box before Enter from the same frame draws the circle.
#[test]
fn enter_in_the_frame_of_the_first_point_follows_its_text() {
    let (mut app, ctx) = circle_tool();
    let at = app.canvas_view().unwrap().to_screen(Point::new(100.0, 100.0));
    let button = |pressed| Event::PointerButton { pos: at, button: PointerButton::Primary, pressed, modifiers: Modifiers::NONE };
    step(&mut app, &ctx, vec![Event::PointerMoved(at)]);
    step(
        &mut app,
        &ctx,
        vec![
            button(true),
            button(false),
            Event::Text("30".into()),
            Event::Key { key: Key::Enter, physical_key: None, pressed: true, repeat: false, modifiers: Modifiers::NONE },
        ],
    );
    for _ in 0..3 {
        step(&mut app, &ctx, vec![]);
    }
    let r = circle(&app).expect("a circle is drawn");
    assert!((r.width() - 30.0).abs() < 1e-6, "{r:?}");
    assert!(shown(&mut app).is_none());
}

/// Text after the second click in the same frame does not change the circle the click draws from the typed size.
#[test]
fn text_after_the_second_click_does_not_change_the_circle() {
    let (mut app, ctx) = first_point();
    step(&mut app, &ctx, vec![Event::Text("30".into())]);
    assert_eq!(shown(&mut app).unwrap()[0].text, "30");
    let at = app.canvas_view().unwrap().to_screen(Point::new(140.0, 100.0));
    let button = |pressed| Event::PointerButton { pos: at, button: PointerButton::Primary, pressed, modifiers: Modifiers::NONE };
    step(&mut app, &ctx, vec![button(true), button(false), Event::Text("5".into())]);
    step(&mut app, &ctx, vec![]);
    let r = circle(&app).expect("a circle is drawn");
    assert!((r.width() - 30.0).abs() < 1e-6, "{r:?}");
    assert!(shown(&mut app).is_none());
}

/// A key the box does not take keeps its meaning: Space types nothing in it, and a shifted digit's symbol types no
/// digit.
#[test]
fn other_keys_stay_out_of_the_box() {
    let (mut app, ctx) = first_point();
    step(&mut app, &ctx, key(Key::Space, " "));
    let hash = |pressed| Event::Key { key: Key::Num3, physical_key: None, pressed, repeat: false, modifiers: Modifiers::SHIFT };
    step(&mut app, &ctx, vec![hash(true), Event::Text("#".into()), hash(false)]);
    step(&mut app, &ctx, key(Key::V, "v"));
    assert!(shown(&mut app).unwrap().iter().all(|c| !c.typed));
    assert_eq!(app.session.tool_id(), "circle");
}

/// The access tree has the box as a group named with its values, and a typed change is announced; a move of the
/// pointer is not.
#[test]
fn a_screen_reader_hears_typed_values_and_not_the_pointer() {
    let (mut app, ctx) = first_point();
    let said = |out: &egui::FullOutput, text: &str| {
        let nodes = out.platform_output.accesskit_update.as_ref().map_or(&[][..], |u| &u.nodes[..]);
        nodes.iter().any(|(_, n)| [n.label(), n.value()].into_iter().flatten().any(|s| s.contains(text)))
    };
    let out = step(&mut app, &ctx, key(Key::Num8, "8"));
    assert!(said(&out, "Diameter 8"), "the group names the value");
    let inputs: Vec<_> = out.platform_output.accesskit_update.as_ref().unwrap().nodes.iter().filter(|(_, n)| n.label() == Some("Diameter")).collect();
    let [(_, size)] = inputs[..] else { panic!("one node for the size: {inputs:?}") };
    assert_eq!((size.role(), size.value()), (egui::accesskit::Role::TextInput, Some("8")));
    assert!(size.description().is_some(), "the value typing goes to says so");
    let before = app.canvas.value_said.clone();
    assert_eq!(before, Some(("Diameter", Some("8".into()), false)));
    let view = app.canvas_view().unwrap();
    step(&mut app, &ctx, vec![Event::PointerMoved(view.to_screen(Point::new(150.0, 120.0)))]);
    assert_eq!(app.canvas.value_said, before);
}
