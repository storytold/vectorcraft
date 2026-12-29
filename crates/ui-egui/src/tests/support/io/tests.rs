type Written = Rc<RefCell<Vec<(String, Vec<u8>)>>>;

/// An app whose writer records what it is given.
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
    (windowed(services), written)
}

/// An app with `services` and a window context, where its dialogs open.
fn windowed(services: Services) -> VectorcraftApp {
    crate::testing::windowed(VectorcraftApp::new(Session::new(), services))
}
