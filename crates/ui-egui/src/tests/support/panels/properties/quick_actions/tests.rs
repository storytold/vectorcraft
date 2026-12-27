/// Send to Back in the Object menu.
const SEND_TO_BACK: &str = "object.arrange.sendToBack";

/// An app with a blank document.
fn new_app() -> VectorcraftApp {
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.run("file.new", json!({"width": 400, "height": 300})).unwrap();
    app
}

/// Adds a rectangle at `x` and returns its id.
fn rect(app: &mut VectorcraftApp, x: f64) -> Value {
    app.run("shape.rectangle", json!({"x": x, "y": 20, "width": 40, "height": 40})).unwrap()["id"].clone()
}

/// Two rectangles, the one in front selected → (back, front).
fn front_rect(app: &mut VectorcraftApp) -> (Value, Value) {
    let back = rect(app, 20.0);
    let front = rect(app, 40.0);
    app.run("select.set", json!({"ids": [front]})).unwrap();
    (back, front)
}

/// The commands of `ids` that More Quick Actions lists for the selection.
fn listed_of<'a, const N: usize>(app: &mut VectorcraftApp, ids: [&'a str; N]) -> Vec<&'a str> {
    let listed = app.run(LIST, json!({})).unwrap();
    let more = listed["more"].as_array().unwrap();
    ids.into_iter().filter(|id| more.iter().any(|m| m["command"] == *id)).collect()
}
