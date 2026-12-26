/// An app with a window context, so New Document has a host to open on.
fn app() -> VectorcraftApp {
    crate::testing::windowed(VectorcraftApp::new(Session::new(), Default::default()))
}

/// An app in a window with a `width` × `height` pt rectangle copied onto the internal clipboard, and Offer a
/// Clipboard Preset Sized to Copied Art set to `offer`.
fn copied_rectangle(width: f64, height: f64, offer: bool) -> VectorcraftApp {
    let mut app = app();
    app.run("file.new", json!({"preset": "Letter"})).unwrap();
    app.run("shape.rectangle", json!({"x": 10, "y": 10, "width": width, "height": height})).unwrap();
    app.run("edit.copy", json!({})).unwrap();
    app.session.execute("prefs.set", &json!({"key": "newDocumentClipboardPreset", "value": offer})).unwrap();
    app
}
