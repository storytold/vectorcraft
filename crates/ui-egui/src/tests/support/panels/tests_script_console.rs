fn app() -> VectorcraftApp {
    let mut app = VectorcraftApp::new(Session::new(), Services::default());
    app.run("file.new", json!({})).unwrap();
    app
}

/// Runs `source` to its end, a frame at a time, as the app does.
fn run(app: &mut VectorcraftApp, source: &str) {
    app.session.script_frames = true;
    app.run("script.run", json!({"source": source, "name": "c.js"})).unwrap();
    for _ in 0..10_000 {
        if !app.session.script_running() {
            return;
        }
        script_runs::poll(app);
    }
    panic!("the script did not end");
}
