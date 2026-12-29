fn run_cmd(app: &mut VectorcraftApp, id: &str, p: serde_json::Value) -> serde_json::Value {
    app.session.execute(id, &p).unwrap()
}

fn new_app() -> VectorcraftApp {
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    run_cmd(&mut app, "file.new", json!({"width": 100, "height": 100}));
    app
}

// Frame transparency regression fixtures.
fn frame_selection_app() -> (VectorcraftApp, Value) {
    let mut app = new_app();
    let id = run_cmd(&mut app, "text.create", json!({"x": 0, "y": 0, "text": "Hi", "area": {"width": 80, "height": 60}}))["id"].clone();
    run_cmd(&mut app, "appearance.addFill", json!({"ids": [id]}));
    run_cmd(&mut app, "select.typePath", json!({"ids": [id]}));
    run_cmd(&mut app, "paint.setFill", json!({"color": "#ff0000"}));
    (app, id)
}

fn test_png() -> Vec<u8> {
    let image = image::DynamicImage::ImageRgba8(image::RgbaImage::from_pixel(2, 2, image::Rgba([220, 30, 10, 255])));
    let mut bytes = Vec::new();
    image.write_to(&mut std::io::Cursor::new(&mut bytes), image::ImageFormat::Png).unwrap();
    bytes
}

#[test]
fn gradient_mask_requires_one_unmasked_bitmap_target() {
    let mut app = new_app();
    let placed = run_cmd(
        &mut app,
        "file.place",
        json!({"name": "test.png", "dataBase64": vectorcraft_format::base64_encode(&test_png()), "link": false, "rect": [10, 10, 60, 60]}),
    );
    let image = placed["ids"][0].as_u64().unwrap();
    let other = run_cmd(&mut app, "shape.rectangle", json!({"x": 70, "y": 10, "width": 20, "height": 20}))["id"].as_u64().unwrap();
    run_cmd(&mut app, "select.set", json!({"ids": [image, other]}));
    let group = run_cmd(&mut app, "object.group", json!({}))["id"].as_u64().unwrap();
    let layer = app.session.active().unwrap().doc.default_layer().unwrap();
    run_cmd(&mut app, "layer.target", json!({"id": layer.0}));

    let mut panel = Panel::new(app, show);
    assert!(!panel.shows("Gradient Mask"), "a targeted layer is not an image target");
    panel.app().run("select.set", json!({"ids": [image, other]})).unwrap();
    panel.frame();
    assert!(!panel.shows("Gradient Mask"), "a multi-object selection does not offer the image-only action");
    panel.app().run("select.set", json!({"ids": [group]})).unwrap();
    panel.app().run("object.isolate", json!({"id": group})).unwrap();
    panel.app().run("select.set", json!({"ids": [image]})).unwrap();
    panel.frame();
    assert!(panel.shows("Gradient Mask"), "the image target remains visible in isolation");
    assert!(!panel.enabled("Gradient Mask"), "isolation keeps the one-image action disabled like Make Mask");
    panel.app().run("object.exitIsolation", json!({})).unwrap();
    panel.app().run("select.set", json!({"ids": [image]})).unwrap();
    panel.frame();
    assert!(panel.shows("Gradient Mask"), "one unmasked image offers the action");
    assert!(panel.enabled("Gradient Mask"), "leaving isolation restores the eligible action");
    panel.click("Gradient Mask");
    assert!(panel.app().session.active().unwrap().doc.mask_edit.is_some(), "the action enters mask editing");
    panel.app().run("transparency.stopEditingOpacityMask", json!({})).unwrap();
    panel.app().run("select.set", json!({"ids": [image]})).unwrap();
    panel.frame();
    assert!(!panel.shows("Gradient Mask"), "an existing mask suppresses the action");
}
