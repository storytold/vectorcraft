/// The name of the eye button next to View.
const EYE: &str = "Press and hold to view the source image";

/// The Image Trace panel over `app`.
fn panel_over(app: VectorcraftApp) -> Panel {
    Panel::new(app, show)
}

/// The undo steps of the active document.
fn undo(app: &VectorcraftApp) -> usize {
    app.session.active().unwrap().history.undo.len()
}

/// The number a field's value text shows, its unit left out.
fn number(text: &str) -> Option<f64> {
    text.trim_end_matches('%').trim_end_matches("px").trim().parse().ok()
}

fn traced_app() -> VectorcraftApp {
    traced_app_with_ink(0)
}

/// Places `img` as an unlinked PNG named `name` in the active document.
fn place_png(app: &mut VectorcraftApp, name: &str, img: image::RgbaImage) {
    let (w, h) = img.dimensions();
    let raw = craft_image_codecs::Image::from_raw(w, h, craft_image_codecs::ChannelLayout::Rgba, craft_image_codecs::SampleType::U8, img.into_raw())
        .unwrap();
    let png = craft_image_codecs::encode(&raw, craft_image_codecs::Format::Png, &craft_image_codecs::EncodeOptions::default()).unwrap();
    app.run("file.place", json!({"name": name, "dataBase64": vectorcraft_format::base64_encode(&png), "link": false})).unwrap();
}

/// An image whose left half has the luminance `ink`, traced with Default.
fn traced_app_with_ink(ink: u8) -> VectorcraftApp {
    let mut app = VectorcraftApp::new(vectorcraft_engine::Session::new(), Default::default());
    trace_half(&mut app, ink);
    app
}

fn trace_half(app: &mut VectorcraftApp, ink: u8) {
    app.session.execute("file.new", &json!({"width": 100, "height": 100})).unwrap();
    let img = image::RgbaImage::from_fn(20, 20, |x, _| image::Rgba(if x < 10 { [ink, ink, ink, 255] } else { [255, 255, 255, 255] }));
    place_png(app, "half.png", img);
    app.run("imageTrace.make", json!({"preset": "Default"})).unwrap();
}

/// Types `text` into the number box of the slider row `name` without finishing the edit.
fn type_unfinished(panel: &mut Panel, name: &str, text: &str) {
    panel.click_role(name, craft::ui::contract::Role::SPIN_BUTTON);
    panel.key(egui::Key::A, egui::Modifiers::COMMAND);
    panel.type_text(text);
}

/// Saves the traced object of `app` to a file in `dir`, makes an unsaved change for File › Revert to undo, and selects
/// the traced object again.
fn saved_trace(app: &mut VectorcraftApp, dir: &vectorcraft_testkit::TempDir) -> NodeId {
    let id = first_selected(app).unwrap().id;
    app.services.read = Some(Box::new(|path| std::fs::read(path).map_err(|e| e.to_string())));
    app.services.write = Some(Box::new(|path, bytes| std::fs::write(path, bytes).map_err(|e| e.to_string())));
    app.run("file.saveAs", json!({"path": dir.join("Trace.vectorcraft")})).unwrap();
    app.run("shape.rectangle", json!({"x": 60, "y": 60, "width": 10, "height": 10})).unwrap();
    app.run("select.set", json!({"ids": [id.0]})).unwrap();
    id
}
