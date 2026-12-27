fn app() -> (VectorcraftApp, Value) {
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.run("file.new", json!({ "width": 500, "height": 400 })).unwrap();
    let id = app.run("text.create", json!({ "x": 10, "y": 10, "text": "Ab\nCd\nEf\nGh", "font": "Preflight UI Missing 917", "size": 12, "area": { "width": 100, "height": 20 } })).unwrap()["id"].clone();
    app.run("object.setProps", json!({ "ids": [id], "name": "Delivery headline" })).unwrap();
    (app, id)
}

/// The accessible name of the row of the first finding with `code`, as the list words it.
fn row(app: &mut VectorcraftApp, code: &str) -> String {
    let report = app.session.execute("document.preflight", &json!({})).unwrap();
    let finding = report["findings"].as_array().unwrap().iter().find(|f| f["code"] == code).unwrap();
    format!("{}, {}, Warning", finding["name"].as_str().unwrap(), reason(code))
}

/// Whole-app frames in a window wide enough for a canvas that zooms in on the art, where the canvas, once laid out,
/// takes the view request a zoom to the selection made.
fn app_frame(app: &mut VectorcraftApp) {
    let ctx = app.ui_ctx_mut().get_or_insert_with(crate::testing::ui_context).clone();
    for _ in 0..2 {
        let time = ctx.input(|i| i.time) + 0.05;
        let screen_rect = Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(2400.0, 1600.0)));
        crate::testing::app_frame(app, &ctx, egui::RawInput { screen_rect, time: Some(time), focused: true, ..Default::default() });
    }
}

fn big_canvas(app: &mut VectorcraftApp) {
    app.view_mut().unwrap().rect = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(800.0, 600.0));
}
