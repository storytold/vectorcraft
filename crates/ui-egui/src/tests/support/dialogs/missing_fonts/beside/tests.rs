fn host<R>(app: &VectorcraftApp, f: impl FnOnce(&mut DialogHost) -> R) -> R {
    app.dialogs().expect("a window host").with(f)
}

/// One frame's pump of the dialogs.
fn pump(app: &mut VectorcraftApp) {
    let ctx = app.ui_ctx().clone().expect("a window context");
    crate::dialogs::host::pump(app, &ctx);
}

/// The Missing Fonts dialog's fields, while it is open.
fn fields(app: &VectorcraftApp) -> Option<Value> {
    host(app, |h| h.open_dialogs().into_iter().find(|d| d.id == dialog_id(KIND)).and_then(|d| d.fields))
}

/// Set `useForDocument` to `value`.
fn ask(app: &VectorcraftApp, value: Value) -> Result<(), String> {
    let ctx = app.ui_ctx().clone().expect("a window context");
    host(app, |h| h.set_json_field(&ctx, dialog_id(KIND), "useForDocument", value))
}

/// OK on the dialog, then the frame's pump.
fn confirm(app: &mut VectorcraftApp) {
    let ctx = app.ui_ctx().clone().expect("a window context");
    assert!(host(app, |h| h.confirm_by_id(&ctx, dialog_id(KIND))));
    pump(app);
}

fn with_jobs(app: &mut VectorcraftApp, jobs: Arc<dyn Jobs>) {
    app.host = Arc::new(craft::host::Host::builder(app.host.app().clone()).i18n(crate::i18n::shared()).jobs(jobs).build());
}

/// An app with a document open whose type is set in `families` (13-byte names), and a Fonts folder
/// next to it with the fonts of `there`. With `on`, the preference is on. The clock of the thread's
/// font searches stands still, so a busy machine doesn't cut them short.
fn opened(tag: &str, families: &[&str], there: &[&str], on: bool) -> (Folder, VectorcraftApp, PathBuf) {
    use vectorcraft_engine::cmd::documentfonts::{SearchClock, set_search_clock};

    set_search_clock(SearchClock::Fixed(std::time::Duration::ZERO));
    let root = Folder::adopt(real_path(vectorcraft_testkit::temp_dir(&format!("beside-{tag}"))).unwrap());
    std::fs::create_dir_all(root.join("Fonts")).unwrap();
    for family in there {
        std::fs::write(root.join("Fonts").join(format!("{family}.ttf")), vectorcraft_testkit::fonts::renamed(family)).unwrap();
    }
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.adopt_context(&crate::testing::ui_context());
    with_jobs(&mut app, Arc::new(craft::host::InlineJobs));
    app.services.read = Some(Box::new(|p: &str| std::fs::read(p).map_err(|e| e.to_string())));
    app.session.search_rules = Some(Rules { user_content: vec![root.to_path_buf()], ..Rules::default() });
    app.session.prefs.load_document_fonts = on;
    app.run("file.new", json!({"width": 400, "height": 300})).unwrap();
    for (i, family) in families.iter().enumerate() {
        app.run("text.create", json!({"x": 10, "y": 40 + 40 * i, "text": "Type", "font": family})).unwrap();
    }
    let doc = root.join("doc.vectorcraft");
    app.run("document.save", json!({"path": doc})).unwrap();
    app.run("file.close", json!({})).unwrap();
    open(&mut app, &doc);
    (root, app, doc)
}

fn open(app: &mut VectorcraftApp, doc: &Path) {
    crate::io::open_path(app, &doc.to_string_lossy()).unwrap();
    pump(app);
}

fn missing(app: &mut VectorcraftApp) -> Value {
    app.session.execute("text.missingFonts", &json!({})).unwrap()["count"].clone()
}

/// A host that keeps each job for the test to run.
#[derive(Default)]
struct Held(Mutex<Vec<Box<dyn FnOnce() + Send>>>);

impl Jobs for Held {
    fn spawn(&self, _name: &str, job: Box<dyn FnOnce() + Send>) {
        self.0.lock().unwrap().push(job);
    }
}

impl Held {
    fn run_one(&self) {
        let jobs = std::mem::take(&mut *self.0.lock().unwrap());
        assert_eq!(jobs.len(), 1);
        jobs.into_iter().for_each(|job| job());
    }
}
