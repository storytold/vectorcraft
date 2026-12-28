// PLAN: assumed control names: the wheel's accessible name is "Color wheel" / "Segmented color wheel", its markers are
// named by their `#rrggbb` hex, menu items carry no leading padding, and the Assign row's hex field is "Color N".

fn app() -> VectorcraftApp {
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.run("file.new", json!({"width": 400, "height": 200})).unwrap();
    app
}

/// Recolor Artwork opened on `app` by `ui.recolorDialog` with `params`; no frame has run.
fn open(app: VectorcraftApp, params: Value) -> Recolor {
    let r = Recolor::new(app);
    r.app().run("ui.recolorDialog", params).unwrap();
    r
}

/// The Color Picker open over Recolor Artwork: its id, the key it was asked for with and its fields.
fn picker(r: &Recolor) -> Option<(DialogId, String, Value)> {
    r.host(|host, _| host.get::<ColorPickerDialog>().map(|p| (p.id(), p.key().to_owned(), p.json_fields().unwrap_or_default()))).flatten()
}

fn pointer(at: Pos2, button: PointerButton, pressed: bool) -> Event {
    Event::PointerButton { pos: at, button, pressed, modifiers: Modifiers::NONE }
}

/// A secondary click at `at`, then the dialog settles with its menu open.
fn right_click(r: &mut Recolor, at: Pos2) {
    r.frame_with(
        vec![Event::PointerMoved(at), pointer(at, PointerButton::Secondary, true), pointer(at, PointerButton::Secondary, false)],
        Modifiers::NONE,
    );
    r.settled();
}

/// Clicks the control named `label`, then the dialog settles.
fn tap(r: &mut Recolor, label: &str) {
    r.click_label(label);
    r.settled();
}

/// Sets field `k` and lets the dialog draw it.
fn put(r: &mut Recolor, k: &str, v: Value) {
    r.set(k, v).unwrap();
    r.settled();
}

fn rect(r: &Recolor, label: &str) -> Rect {
    r.by_label(label).unwrap_or_else(|| panic!("no control named {label}")).rect
}

fn has(r: &Recolor, label: &str) -> bool {
    r.by_label(label).is_some()
}

/// Rectangles filled with `colors`, all selected.
fn art(app: &mut VectorcraftApp, colors: &[&str]) {
    for (i, c) in colors.iter().enumerate() {
        let id = app.run("shape.rectangle", json!({"x": 10 + 30 * i, "y": 10, "width": 20, "height": 20})).unwrap()["id"].clone();
        app.run("paint.setFill", json!({"ids": [id], "color": c})).unwrap();
        app.run("paint.setStroke", json!({"ids": [id], "none": true})).unwrap();
    }
    app.run("select.all", json!({})).unwrap();
}

/// Recolor Artwork open on the Assign tab of `app` (its art selected).
fn assign(app: VectorcraftApp, params: Value) -> Recolor {
    let mut r = open(app, params);
    r.set("method", json!("exact")).unwrap();
    r.settled();
    r
}

/// Makes the swatches of the `swatch.new` params `swatches`, saves them as a library and loads it,
/// removes them from the document again, and returns the library's id.
fn library_of(app: &mut VectorcraftApp, swatches: &[Value]) -> String {
    let names: Vec<Value> = swatches.iter().map(|s| s["name"].clone()).collect();
    for s in swatches {
        app.run("swatch.new", s.clone()).unwrap();
    }
    let data = app.run("swatch.library.save", json!({"names": names, "name": "Lib"})).unwrap()["data"].as_str().unwrap().to_string();
    let lib = app.run("swatch.library.load", json!({"data": data, "name": "lib.vcswatches"})).unwrap()["library"].as_str().unwrap().to_string();
    app.run("swatch.delete", json!({"names": names})).unwrap();
    lib
}

/// The fills of the document's objects, in order.
fn fills(app: &VectorcraftApp) -> Vec<Option<Color>> {
    let d = &app.session.doc().unwrap().doc;
    d.layers[0].children().unwrap().iter().map(|n| d.node(n.id).unwrap().appearance.fill_paint().color()).collect()
}
