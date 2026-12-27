pub(super) fn run(app: &mut VectorcraftApp, id: &str, p: Value) -> Value {
    app.run(id, p).unwrap_or_else(|e| panic!("{id}: {e}"))
}

/// The objects on the first layer (its ruler guides left out).
pub(super) fn count(app: &VectorcraftApp) -> usize {
    app.session.active().unwrap().doc.layers[0].children().unwrap().iter().filter(|c| !c.is_ruler_guide()).count()
}

/// The SVG's warning about the art [`conic_rect`] makes.
const WEDGES: &str = "conic gradients are written as solid wedges clipped to their shapes";

/// Makes a rectangle with a conic gradient, which SVG doesn't have, and selects it.
fn conic_rect(app: &mut VectorcraftApp) {
    let id = run(app, "shape.rectangle", json!({"x": 100, "y": 10, "width": 40, "height": 20}))["id"].clone();
    run(app, "select.set", json!({"ids": [id]}));
    let stops = json!([{"offset": 0, "color": "#ff0000"}, {"offset": 1, "color": "#0000ff"}]);
    run(app, "paint.setFill", json!({"gradient": {"kind": "conic", "stops": stops}}));
}

/// One headless frame of the app delivering `events` (its tick, then its pass: shortcuts too, from
/// the second frame on), then the commands the frame fired, which the window runs before its next
/// frame; in the test's one context (in a new one the app starts its fonts over).
pub(super) fn frame(app: &mut VectorcraftApp, events: Vec<egui::Event>) -> egui::FullOutput {
    thread_local! {
        static CTX: egui::Context = crate::testing::ui_context();
    }
    let ctx = CTX.with(Clone::clone);
    crate::testing::app_frame(app, &ctx, egui::RawInput { events, ..Default::default() })
}

fn key(key: egui::Key, pressed: bool, modifiers: egui::Modifiers) -> egui::Event {
    egui::Event::Key { key, physical_key: None, pressed, repeat: false, modifiers }
}

/// An app on a host that reads its clipboard only inside a paste event (the web).
fn web_app() -> VectorcraftApp {
    let clipboard = EventClipboard::new(|| 0, |_| Ok(0));
    VectorcraftApp::new(Session::new(), Services { clipboard: Some(Box::new(clipboard)), ..Default::default() })
}
