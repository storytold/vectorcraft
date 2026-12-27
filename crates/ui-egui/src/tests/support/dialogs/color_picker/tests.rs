fn app() -> (VectorcraftApp, egui::Context) {
    let ctx = crate::testing::ui_context();
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    *app.ui_ctx_mut() = Some(ctx.clone());
    app.run("file.new", json!({"width": 200, "height": 200})).unwrap();
    app.run("shape.rectangle", json!({"x": 10, "y": 10, "width": 50, "height": 50})).unwrap();
    (app, ctx)
}

fn frame(app: &mut VectorcraftApp, ctx: &egui::Context) {
    let mut out = ctx.run_ui(Default::default(), |ui| super::pump(app, ui.ctx()));
    out.textures_delta.clear();
}

fn fill_hex(app: &VectorcraftApp) -> String {
    crate::panels::current_paints(app).0.color().unwrap().to_hex()
}

fn id(app: &VectorcraftApp) -> DialogId {
    app.picker_ids().last().copied().unwrap()
}

/// `ui.dialog.set {field: "color"}` on the newest picker, then a pass.
fn set_hex(app: &mut VectorcraftApp, ctx: &egui::Context, hex: &str) {
    let id = id(app);
    app.dialogs().unwrap().with(|h| h.set_json_field(ctx, id, "color", json!(hex)).unwrap());
    frame(app, ctx);
}

fn ok(app: &mut VectorcraftApp, ctx: &egui::Context) {
    let id = id(app);
    assert!(app.dialogs().unwrap().with(|h| h.confirm_by_id(ctx, id)));
    frame(app, ctx);
}

fn cancel(app: &mut VectorcraftApp, ctx: &egui::Context) {
    let id = id(app);
    assert!(app.dialogs().unwrap().with(|h| h.cancel_by_id(ctx, id)));
    frame(app, ctx);
}

fn undo_len(app: &VectorcraftApp) -> usize {
    app.session.doc().unwrap().history.undo.len()
}

fn gradient_stop_hexes(app: &VectorcraftApp, stroke: bool) -> Vec<String> {
    let (fill, line) = crate::panels::current_paints(app);
    let paint = if stroke { line } else { fill };
    match paint {
        Paint::Gradient(g) => g.gradient.stops.iter().map(|s| s.color.to_hex()).collect(),
        other => panic!("expected gradient, got {other:?}"),
    }
}

#[test]
fn a_gradient_picker_recolors_one_stop_of_characters_with_different_gradients() {
    let (mut app, ctx) = app();
    let id = app.run("text.create", json!({"x": 20, "y": 100, "text": "AABBCC"})).unwrap()["id"].as_u64().unwrap();
    app.run("paint.setFill", json!({"ids": [id], "gradient": {"kind": "linear"}})).unwrap();
    app.run("text.setRangeStyle", json!({"id": id, "start": 4, "end": 6, "fill": "#8030c0"})).unwrap();
    app.select_tool("type");
    app.session.set_tool_option("textSelection", &json!({"editing": id, "anchor": 2, "caret": 4}));
    let stops = json!([{"offset": 0, "color": "#ff0000"}, {"offset": 0.25, "color": "#0000ff"}, {"offset": 1, "color": "#ffff00"}]);
    app.run("paint.editGradient", json!({"stroke": false, "stops": stops})).unwrap();
    let fills = |app: &VectorcraftApp| {
        let vectorcraft_doc::NodeKind::Text(text) = &app.session.doc().unwrap().doc.node(NodeId(id)).unwrap().kind else { panic!("text fixture") };
        text.runs.iter().map(|run| run.style.fill.clone()).collect::<Vec<_>>()
    };
    let before = fills(&app);
    assert_eq!(before.len(), 3, "two gradients and a solid color");
    app.session.set_tool_option("textSelection", &json!({"editing": id, "anchor": 0, "caret": 6}));
    app.run("ui.colorPicker", json!({"stroke": false})).unwrap();
    frame(&mut app, &ctx);
    set_hex(&mut app, &ctx, "#008000");
    ok(&mut app, &ctx);
    let after = fills(&app);
    assert_eq!(after.len(), 3);
    for (was, now) in before.iter().zip(&after).take(2) {
        let (Paint::Gradient(was), Paint::Gradient(now)) = (was, now) else { panic!("the gradients stay") };
        assert_eq!(now.gradient.stops[0].color.to_hex(), "#008000");
        assert_eq!(now.gradient.stops[1..], was.gradient.stops[1..], "the other stops");
    }
    assert_eq!(after[2], before[2], "the solid color");
}

fn area_type(app: &mut VectorcraftApp) -> Value {
    let text = json!({"x": 20, "y": 100, "area": {"width": 80, "height": 60}, "text": "Hi"});
    json!({"ids": [app.run("text.create", text).unwrap()["id"]]})
}

#[test]
fn a_picker_recolors_one_stop_on_each_selected_frame() {
    for item in [None, Some(0)] {
        let (mut app, ctx) = app();
        let frames = [area_type(&mut app), area_type(&mut app)];
        let other_colors = ["#ff0000", "#0000ff"];
        for (frame, color) in frames.iter().zip(other_colors) {
            app.run("select.typePath", frame.clone()).unwrap();
            let stops = json!([{"offset": 0, "color": color}, {"offset": 1, "color": "#ffffff"}]);
            app.run("paint.editGradient", json!({"kind": "linear", "stops": stops, "stroke": false})).unwrap();
        }

        app.run("select.typePath", json!({"ids": [frames[0]["ids"][0], frames[1]["ids"][0]]})).unwrap();
        app.run("appearance.setActiveItem", json!({"index": item})).unwrap();
        assert_eq!(app.session.proxy_source_id(false).unwrap().1, item);
        app.run("gradient.selectStop", json!({"index": 1})).unwrap();
        app.run("ui.colorPicker", json!({"stroke": false})).unwrap();
        frame(&mut app, &ctx);
        set_hex(&mut app, &ctx, "#008000");
        ok(&mut app, &ctx);

        for (frame, color) in frames.into_iter().zip(other_colors) {
            app.run("select.typePath", frame).unwrap();
            let Paint::Gradient(gradient) = paint_of(&app, false) else { panic!("expected a frame gradient") };
            assert_eq!(gradient.gradient.stops[0].color.to_hex(), color);
            assert_eq!(gradient.gradient.stops[1].color.to_hex(), "#008000");
        }
    }
}

/// The paint shown by the fill (or stroke) proxy.
fn paint_of(app: &VectorcraftApp, stroke: bool) -> Paint {
    let (fill, line) = crate::panels::current_paints(app);
    if stroke { line } else { fill }
}

fn set_cmd(stroke: bool) -> &'static str {
    if stroke { "paint.setStroke" } else { "paint.setFill" }
}

/// [`app`] with global swatch "Ink" (a spot color with `spot`).
fn app_with_ink(spot: bool) -> (VectorcraftApp, egui::Context) {
    let (mut app, ctx) = app();
    app.run("swatch.new", json!({"name": "Ink", "color": "#0066cc", "global": true, "spot": spot})).unwrap();
    (app, ctx)
}

/// A blue outside the CMYK gamut that no library has.
const VIVID: Color = Color::Rgb { r: 3.0 / 255.0, g: 7.0 / 255.0, b: 250.0 / 255.0 };
