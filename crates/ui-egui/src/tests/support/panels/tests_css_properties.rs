/// The accessible name of the code view.
const CODE: &str = "CSS code";

type Log = Arc<Mutex<Vec<(String, Vec<u8>)>>>;

/// An app with a selected red 30 × 20 rectangle; files written go to the log.
fn app() -> (VectorcraftApp, Log) {
    let log = Log::default();
    let l = log.clone();
    let created = log.clone();
    let services = Services {
        write: Some(Box::new(move |path: &str, bytes: &[u8]| {
            l.lock().unwrap().push((path.to_string(), bytes.to_vec()));
            Ok(())
        })),
        write_new: Some(Arc::new(move |path, bytes| {
            created.lock().unwrap().push((path.to_string(), bytes.to_vec()));
            Ok(true)
        })),
        ..Services::default()
    };
    let mut app = VectorcraftApp::new(Session::new(), services);
    app.run("file.new", json!({"width": 200, "height": 100})).unwrap();
    app.run("shape.rectangle", json!({"x": 10, "y": 10, "width": 30, "height": 20})).unwrap();
    app.run("paint.setFill", json!({"color": "#ff0000"})).unwrap();
    (app, log)
}
