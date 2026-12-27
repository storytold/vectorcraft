/// An app with a selected rectangle filled with #336699 at `opacity` %.
fn app(opacity: f64) -> VectorcraftApp {
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.run("file.new", json!({"width": 200, "height": 200})).unwrap();
    app.run("shape.rectangle", json!({"x": 10, "y": 10, "width": 50, "height": 50})).unwrap();
    app.run("paint.setFill", json!({"color": "#336699", "opacity": opacity})).unwrap();
    app
}

/// Run Copy Color As › `notation` in one frame: its answer and the texts it put on the clipboard.
fn copy(app: &mut VectorcraftApp, notation: &str) -> (Result<Value, String>, Vec<String>) {
    let ctx = crate::testing::ui_context();
    let mut answer = None;
    let out =
        crate::testing::part_frame(app, &ctx, Default::default(), |app, _| answer = run(app, &format!("ui.colorWheel.copy.{notation}"), &json!({})));
    let copied =
        out.platform_output.commands.iter().filter_map(|c| if let egui::OutputCommand::CopyText(t) = c { Some(t.clone()) } else { None }).collect();
    (answer.expect("a Copy Color As item"), copied)
}
