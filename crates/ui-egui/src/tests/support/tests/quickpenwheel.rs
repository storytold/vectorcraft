fn app() -> VectorcraftApp {
    let mut app = VectorcraftApp::new(vectorcraft_engine::Session::new(), Default::default());
    app.run("file.new", json!({"width": 400, "height": 300})).unwrap();
    app.select_tool("quickPen");
    app.run("tool.setOption", json!({"key": "action", "value": "sharpArc"})).unwrap();
    app
}

/// The Control key as egui reports it: with Command on Windows and Linux, alone on macOS.
fn ctrl() -> Modifiers {
    if crate::keymap::platform().is_mac() { Modifiers::CTRL } else { Modifiers { ctrl: true, command: true, ..Modifiers::NONE } }
}

fn wheel(unit: MouseWheelUnit, dy: f32, phase: TouchPhase, modifiers: Modifiers, source: MouseWheelSource) -> Event {
    Event::MouseWheel { unit, delta: vec2(0.0, dy), phase, modifiers, source }
}

/// A mouse wheel's notches of `dy` lines in one event.
fn notch(dy: f32, modifiers: Modifiers) -> Event {
    wheel(MouseWheelUnit::Line, dy, TouchPhase::Move, modifiers, MouseWheelSource::Wheel)
}

fn center(rig: &Rig) -> Pos2 {
    rig.app().canvas_view().unwrap().rect.center()
}

/// One frame with the pointer over `at` and `events`, then a pause past the end of a wheel turn.
fn turn_at(rig: &mut Rig, at: Pos2, events: Vec<Event>) {
    rig.fx.frame(vec![Event::PointerMoved(at)]);
    rig.fx.frame(events);
    rig.fx.advance(1.5);
    rig.fx.frame(vec![]);
}

fn turn(rig: &mut Rig, events: Vec<Event>) {
    let at = center(rig);
    turn_at(rig, at, events);
}

fn arc_size(rig: &Rig) -> f64 {
    rig.app().session.tool_options()["turn"].as_f64().unwrap()
}

fn view(rig: &Rig) -> CanvasView {
    rig.app().canvas_view().unwrap()
}
