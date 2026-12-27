type Written = Rc<RefCell<Vec<(String, Vec<u8>)>>>;

/// An app with two artboards and a rectangle whose writer records what it is given.
fn app() -> (VectorcraftApp, Written) {
    let written = Written::default();
    let w = written.clone();
    let services = Services {
        write: Some(Box::new(move |p: &str, b: &[u8]| {
            w.borrow_mut().push((p.to_string(), b.to_vec()));
            Ok(())
        })),
        ..Default::default()
    };
    let mut app = crate::testing::windowed(VectorcraftApp::new(Session::new(), services));
    app.run("file.new", json!({"width": 120, "height": 80, "artboards": 2})).unwrap();
    app.run("shape.rectangle", json!({"x": 10, "y": 10, "width": 40, "height": 30})).unwrap();
    (app, written)
}

/// SVG Options open for `mode` and `path`, drawn once.
fn start(app: &mut VectorcraftApp, mode: Mode, path: &str, selection: bool) {
    open_with(app, mode, Some(path), selection);
    frame(app);
}

fn text(w: &Written, i: usize) -> String {
    String::from_utf8(w.borrow()[i].1.clone()).unwrap()
}

/// The text the code view shows after two frames, with `roots` in force.
fn code(app: &mut VectorcraftApp, roots: Option<&Arc<vectorcraft_engine::file_access::AutomationRoots>>) -> String {
    for _ in 0..2 {
        vectorcraft_engine::file_access::confine(roots, || frame(app));
    }
    fields(app).text("__code").unwrap_or_default().to_string()
}
