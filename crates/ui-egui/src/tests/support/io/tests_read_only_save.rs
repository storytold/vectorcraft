#[derive(Default)]
struct Files {
    original: String,
    attempts: Vec<String>,
    kind: Option<ErrorKind>,
    fail_second: bool,
}

fn write(files: &Mutex<Files>, path: &str) -> vectorcraft_engine::Result<()> {
    let mut files = files.lock().unwrap();
    files.attempts.push(path.into());
    if path == files.original || files.fail_second {
        let reason = format!("{path}: injected refusal");
        return Err(match files.kind {
            Some(ErrorKind::PermissionDenied | ErrorKind::ReadOnlyFilesystem) => EngineError::ReadOnlyLocation(reason),
            _ => EngineError::Other(reason),
        });
    }
    Ok(())
}

fn app(format: &str, kind: ErrorKind) -> (VectorcraftApp, Arc<Mutex<Files>>) {
    let files = Arc::new(Mutex::new(Files { original: format!("/locked/Poster.{format}"), kind: Some(kind), ..Default::default() }));
    let typed = files.clone();
    let ordinary = files.clone();
    let services = Services {
        save_write: Some(Arc::new(move |path, _| write(&typed, path))),
        write: Some(Box::new(move |path, _| {
            write(&ordinary, path).map_err(|e| match e {
                EngineError::ReadOnlyLocation(reason) => reason,
                e => e.to_string(),
            })
        })),
        ..Default::default()
    };
    let mut app = crate::testing::windowed(VectorcraftApp::new(Session::new(), services));
    app.run("file.new", json!({"width": 40, "height": 40})).unwrap();
    app.run("shape.rectangle", json!({"x": 1, "y": 1, "width": 10, "height": 10})).unwrap();
    let st = app.session.doc_mut().unwrap();
    st.path = Some(files.lock().unwrap().original.clone());
    st.format = fileio::format(format).unwrap().id;
    st.save_options = if format == "svg" {
        json!({"decimals": 2, "preserveEditing": false})
    } else {
        json!({"pdfCompatible": false, "compress": true, "preview": false})
    }
    .as_object()
    .unwrap()
    .clone();
    (app, files)
}

fn state(app: &VectorcraftApp) -> (Option<String>, bool, &'static str, Value) {
    let st = app.session.doc().unwrap();
    (st.path.clone(), st.is_dirty(), st.format, json!(st.save_options))
}

fn poll(app: &mut VectorcraftApp) {
    let ctx = app.ui_ctx().clone().expect("a window context");
    picks::poll(app, &ctx);
}
