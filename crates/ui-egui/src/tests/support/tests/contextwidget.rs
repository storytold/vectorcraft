/// The widget's access name.
const WIDGET: &str = "Context Widget";

/// A point of the rectangle [`app`] draws, and one off every object, in the document.
const ON: Point = Point::new(150.0, 150.0);

/// Longer than any click, in seconds.
const LONG: f64 = 2.0;

/// An app in `workspace` with one rectangle, not selected.
fn app(workspace: &str) -> (VectorcraftApp, NodeId) {
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.run("file.new", json!({"width": 400, "height": 300})).unwrap();
    workspaces::switch(&mut app, workspace).unwrap();
    let id = app.run("shape.rectangle", json!({"x": 100, "y": 100, "width": 100, "height": 100})).unwrap()["id"].as_u64().unwrap();
    app.run("select.none", json!({})).unwrap();
    (app, NodeId(id))
}

fn screen(rig: &mut Rig, p: Point) -> Pos2 {
    rig.fx.settle();
    rig.app().canvas_view().unwrap().to_screen(p)
}

fn touch(finger: u64, phase: TouchPhase, pos: Pos2) -> Event {
    Event::Touch { device_id: TouchDeviceId(1), id: TouchId(finger), phase, pos, force: None }
}

fn button(pos: Pos2, pressed: bool) -> Event {
    Event::PointerButton { pos, button: PointerButton::Primary, pressed, modifiers: Modifiers::NONE }
}

fn land(rig: &mut Rig, at: Pos2) {
    rig.fx.frame(vec![touch(0, TouchPhase::Start, at), Event::PointerMoved(at), button(at, true)]);
}

fn lift(rig: &mut Rig, at: Pos2) {
    rig.fx.frame(vec![touch(0, TouchPhase::End, at), button(at, false), Event::PointerGone]);
}

/// What a hold opened: whether the widget shows, and whether the context menu is open.
fn opened(rig: &mut Rig) -> (bool, bool) {
    let widget = rig.target(WIDGET).is_some();
    (widget, rig.app().ui.context_menu_at.is_some())
}

fn selected(rig: &Rig) -> Vec<NodeId> {
    rig.app().session.active().unwrap().selection.objects.clone()
}
