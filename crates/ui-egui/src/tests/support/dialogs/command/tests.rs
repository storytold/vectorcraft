/// An app with a window context, so a dialog can open.
fn windowed() -> VectorcraftApp {
    crate::testing::windowed(VectorcraftApp::new(Session::new(), Default::default()))
}

fn id_of(app: &VectorcraftApp) -> DialogId {
    app.command_dialog_id().expect("a command dialog is open")
}

/// One frame's pump, twice: the pump of this dialog and then the host's drain of its answers.
fn pump(app: &mut VectorcraftApp) {
    let ctx = app.ui_ctx().clone().unwrap();
    for _ in 0..2 {
        crate::dialogs::host::pump(app, &ctx);
    }
}

/// Sets `field` as automation does and runs a frame.
fn set(app: &mut VectorcraftApp, field: &str, value: Value) {
    let (ctx, id) = (app.ui_ctx().clone().unwrap(), id_of(app));
    app.dialogs().unwrap().with(|h| h.set_json_field(&ctx, id, field, value)).unwrap();
    pump(app);
}

fn answer_ok(app: &mut VectorcraftApp) {
    let (ctx, id) = (app.ui_ctx().clone().unwrap(), id_of(app));
    app.dialogs().unwrap().with(|h| h.confirm_by_id(&ctx, id));
    pump(app);
}

fn answer_cancel(app: &mut VectorcraftApp) {
    let (ctx, id) = (app.ui_ctx().clone().unwrap(), id_of(app));
    app.dialogs().unwrap().with(|h| h.cancel_by_id(&ctx, id));
    pump(app);
}

/// A window app with the object `command` edits selected → the object's id.
fn prepared(command: &str) -> (VectorcraftApp, u64) {
    let mut app = windowed();
    app.run("file.new", json!({"width": 400, "height": 400})).unwrap();
    let rect = json!({"x": 10, "y": 10, "width": 20, "height": 20});
    let id = match command {
        "text.areaOptions" => app.run("text.create", json!({"x": 20, "y": 20, "text": "Hello", "area": {"width": 200, "height": 200}})),
        "object.rasterize" => {
            let id = app.run("shape.ellipse", json!({"x": 10, "y": 10, "width": 40, "height": 40})).unwrap()["id"].as_u64().unwrap();
            app.run("paint.setFill", json!({"color": "#ff0000", "ids": [id]})).unwrap();
            Ok(json!({ "id": id }))
        }
        "object.repeat.options" => {
            let id = app.run("shape.rectangle", rect).unwrap()["id"].as_u64().unwrap();
            app.run("object.repeat.grid", json!({"ids": [id], "rows": 2, "cols": 2})).unwrap();
            Ok(json!({ "id": id }))
        }
        _ => app.run("shape.rectangle", rect),
    }
    .unwrap()["id"]
        .as_u64()
        .unwrap();
    app.run("select.set", json!({"ids": [id]})).unwrap();
    (app, id)
}

/// The top-left or the middle pixel of the selected raster.
fn pixel(app: &VectorcraftApp, middle: bool) -> [u8; 4] {
    let st = app.session.active().unwrap();
    let key = st.selection.objects.iter().find_map(|id| match st.doc.node(*id).map(|n| &n.kind) {
        Some(NodeKind::Image(i)) => Some(i.key.clone()),
        _ => None,
    });
    let decoded = craft_image_codecs::decode(&st.doc.images[&key.expect("the object became an image")].bytes).unwrap();
    let img = image::RgbaImage::from_raw(decoded.width(), decoded.height(), decoded.to_rgba8()).unwrap();
    let (x, y) = if middle { (img.width() / 2, img.height() / 2) } else { (0, 0) };
    img.get_pixel(x, y).0
}

fn cols(app: &VectorcraftApp) -> u64 {
    crate::panels::pattern_options::repeat_fields(app).unwrap().1["cols"].as_u64().unwrap()
}

/// The selected repeat's option `key`, or `None` with no repeat selected.
fn repeat_value(app: &VectorcraftApp, key: &str) -> Option<Value> {
    crate::panels::pattern_options::repeat_fields(app).and_then(|(_, fields)| fields.get(key).cloned())
}

/// A window app with two rectangles, `a` a crease and `b` a cut line, nothing selected → (app, a, b).
fn fold_lines() -> (VectorcraftApp, u64, u64) {
    let mut app = windowed();
    app.run("file.new", json!({"width": 300, "height": 200})).unwrap();
    let rect = |app: &mut VectorcraftApp, x: f64| {
        app.run("shape.rectangle", json!({"x": x, "y": 20, "width": 40, "height": 40})).unwrap()["id"].as_u64().unwrap()
    };
    let (a, b) = (rect(&mut app, 20.0), rect(&mut app, 100.0));
    app.run(SET_ROLE, json!({"role": "crease", "ids": [a]})).unwrap();
    app.run(SET_ROLE, json!({"role": "cut", "ids": [b]})).unwrap();
    app.run("select.none", json!({})).unwrap();
    (app, a, b)
}

/// The angle the selection's fold lines fold at, after selecting `id`.
fn fold_angle(app: &mut VectorcraftApp, id: u64) -> Option<f64> {
    app.run("select.set", json!({"ids": [id]})).unwrap();
    vectorcraft_engine::cmd::selection_fold_angles(&app.session).angle
}
