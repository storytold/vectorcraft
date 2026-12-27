/// An app with a new 200 × 200 pt document.
fn app() -> VectorcraftApp {
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.session.allow_plugin_grants_from_requests();
    app.run("file.new", json!({"width": 200, "height": 200})).unwrap();
    app
}

/// Makes the background work of `app` wait until the test runs it.
fn hold_jobs(app: &mut VectorcraftApp) -> Arc<ManualJobs> {
    let jobs = Arc::new(ManualJobs::new());
    app.host = Arc::new(Host::builder(app.host.app().clone()).i18n(crate::i18n::shared()).jobs(jobs.clone()).build());
    jobs
}

/// Sends the active tool a pointer event at (`x`, 20), as the canvas does.
fn point(app: &mut VectorcraftApp, kind: vectorcraft_tools::PointerKind, x: f64) {
    crate::canvas::dispatch(app, &vectorcraft_tools::PointerEvent::new(kind, x, 20.0), vectorcraft_engine::ViewInfo::default());
}

/// Presses the Dimension tool at its second point and holds the button: an edit under way with no
/// interaction open, which has changed nothing. [`release`] picks the point, and the tool then waits
/// for its next click.
fn press(app: &mut VectorcraftApp) {
    use vectorcraft_tools::PointerKind::{Down, Up};
    app.select_tool("dimension");
    point(app, Down, 20.0);
    point(app, Up, 20.0);
    point(app, Down, 80.0);
    assert!(app.session.tool_busy() && app.session.pointer_held() && !app.session.in_interaction(), "the press opens no interaction");
}

/// A heavy test filter `id` (named "Test `id`") with `params` that counts `steps` down, then adds
/// a triangle.
fn heavy(id: &str, steps: u64, params: &str) -> Vec<u8> {
    let manifest = format!(r#"{{"id":"{id}","name":"Test {id}","version":"1","kind":"filter","budget":"heavy","params":{params}}}"#);
    let output = r#"{"objects":[{"path":{"subpaths":[{"anchors":[{"p":[0,0]},{"p":[30,0]},{"p":[15,20]}]}]}}]}"#;
    wat::parse_str(tpl::spinning(&manifest, steps, output)).unwrap()
}

/// Installs [`heavy`] filter `id` as the user would once they agreed.
fn install(app: &mut VectorcraftApp, id: &str, steps: u64, params: &str) {
    let data = vectorcraft_format::base64_encode(&heavy(id, steps, params));
    app.run("plugin.install", json!({"dataBase64": data, "allowHeavy": true})).unwrap();
}

/// Applies the runs' results as the frames would, until none is left (at most 30 s).
fn wait(app: &mut VectorcraftApp) {
    let t0 = Instant::now();
    while !app.plugin_runs.running.is_empty() && t0.elapsed() < Duration::from_secs(30) {
        plugin_runs::poll(app);
        std::thread::sleep(Duration::from_millis(5));
    }
    assert!(app.plugin_runs.running.is_empty(), "still running");
}

/// The id of the dialog the host shows, if one is open.
fn open_id(app: &VectorcraftApp) -> Option<DialogId> {
    // PLAN: assumed `OpenDialog::id: DialogId`
    app.dialogs().and_then(|d| d.with(|host| host.open_dialogs().first().map(|o| o.id)))
}

/// Whether the host shows no dialog.
fn none_open(app: &VectorcraftApp) -> bool {
    open_id(app).is_none()
}

/// One whole app frame of the window, and the pump of the dialogs' answers.
fn frame(h: &mut Harness<'static, VectorcraftApp>) {
    super::plugins::app_step(h);
    let ctx = h.state().ui_ctx().clone().unwrap();
    dialogs::host::pump(h.state_mut(), &ctx);
}

/// Answers the open dialog: OK when `ok`, else Cancel; then a frame, so the pump acts on it.
fn answer(h: &mut Harness<'static, VectorcraftApp>, ok: bool) {
    let ctx = h.state().ui_ctx().clone().unwrap();
    let id = open_id(h.state()).unwrap();
    h.state().dialogs().unwrap().with(|host| if ok { host.confirm_by_id(&ctx, id) } else { host.cancel_by_id(&ctx, id) });
    frame(h);
}

/// The triangle the light test filters return.
const TRIANGLE: &str = r#"{"objects":[{"path":{"subpaths":[{"anchors":[{"p":[0,0]},{"p":[30,0]},{"p":[15,20]}]}]}}]}"#;

/// Installs a light filter `id` of plug-in API level 2 with `params` that returns [`TRIANGLE`],
/// granted as the user would grant it. With `progress` it lists the `progress` permission, and its
/// `vc_run` first runs `first`, which may report its progress.
fn install_light(app: &mut VectorcraftApp, id: &str, progress: bool, params: &str, first: &str) {
    let may: &[&str] = if progress { &["doc.read", "doc.write", "progress"] } else { &["doc.read", "doc.write"] };
    let manifest = format!(r#"{{"id":"{id}","name":"Test {id}","kind":"filter","api":2,"permissions":{},"params":{params}}}"#, json!(may));
    // Without `progress` the module may not import the host functions.
    let src = if progress { tpl::reporting(&manifest, first, TRIANGLE) } else { tpl::returning(&manifest, TRIANGLE) };
    let data = vectorcraft_format::base64_encode(&wat::parse_str(src).unwrap());
    app.run("plugin.install", json!({"dataBase64": data, "grant": may})).unwrap();
}

/// Applies the runs' results as the frames would, until none is left (each run ends: it returns,
/// or its budget stops it).
fn finish_runs(app: &mut VectorcraftApp) {
    vectorcraft_testkit::wait_until("the runs to end", || {
        plugin_runs::poll(app);
        app.plugin_runs.running.is_empty()
    });
}

/// The workers a test drives by hand, as the web build's would run: each one a
/// [`vectorcraft_plugins::worker::Worker`] that handles what the page posted only when the test
/// says ([`Fake::serve`]), on a clock the test sets.
#[derive(Clone, Default)]
struct Fake {
    clock: std::rc::Rc<std::cell::Cell<f64>>,
    started: std::rc::Rc<std::cell::RefCell<Vec<FakeWorker>>>,
}

#[derive(Clone)]
struct FakeWorker {
    inbox: plugin_runs::SharedInbox,
    sent: std::rc::Rc<std::cell::RefCell<Vec<Vec<u8>>>>,
    terminated: std::rc::Rc<std::cell::Cell<bool>>,
    worker: std::rc::Rc<std::cell::RefCell<vectorcraft_plugins::worker::Worker>>,
}

struct FakeLink(FakeWorker);

impl plugin_runs::WorkerLink for FakeLink {
    fn post(&mut self, msg: Vec<u8>) -> Result<(), String> {
        self.0.sent.borrow_mut().push(msg);
        Ok(())
    }
    fn terminate(&mut self) {
        self.0.terminated.set(true);
    }
}

impl plugin_runs::Workers for Fake {
    fn start(&self, inbox: plugin_runs::SharedInbox) -> Result<Box<dyn plugin_runs::WorkerLink>, String> {
        let to_page = std::rc::Rc::clone(&inbox);
        let worker = vectorcraft_plugins::worker::Worker::new(std::rc::Rc::new(move |m: Vec<u8>| to_page.borrow_mut().push(&m)));
        let w = FakeWorker { inbox, sent: Default::default(), terminated: Default::default(), worker: std::rc::Rc::new(worker.into()) };
        self.started.borrow_mut().push(w.clone());
        Ok(Box::new(FakeLink(w)))
    }
    fn now_ms(&self) -> f64 {
        self.clock.get()
    }
}

impl Fake {
    fn worker(&self, k: usize) -> FakeWorker {
        self.started.borrow()[k].clone()
    }
    /// Worker `k` says it is ready.
    fn ready(&self, k: usize) {
        self.worker(k).worker.borrow().ready();
    }
    /// Worker `k` handles everything the page posted to it so far.
    fn serve(&self, k: usize) {
        let w = self.worker(k);
        let sent: Vec<_> = std::mem::take(&mut *w.sent.borrow_mut());
        for m in sent {
            w.worker.borrow_mut().handle(&m);
        }
    }
}

/// An app whose filters run in [`Fake`] workers, which keeps the modules it loads. Its dialogs open
/// on a window's dialog host.
fn web_app() -> (VectorcraftApp, Fake) {
    vectorcraft_plugins::keep_modules(true);
    let mut app = crate::testing::windowed(app());
    let fake = Fake::default();
    app.services.plugin_workers = Some(Box::new(fake.clone()));
    (app, fake)
}

/// A [`web_app`], set up by `prepare`, whose filter run, which calls commands, then holds the documents while it waits
/// for its worker: every command except its Cancel is refused with `PluginBusy`, and no interaction can begin.
pub(crate) fn held_by_a_run(prepare: impl FnOnce(&mut VectorcraftApp)) -> VectorcraftApp {
    let (mut app, _) = web_app();
    prepare(&mut app);
    hold(&mut app);
    app
}

/// Starts a filter run in `app`, a [`web_app`], that calls commands, so it holds the documents while it waits for its
/// worker, the first the app starts.
fn hold(app: &mut VectorcraftApp) {
    // Its own id: the plug-in registry is shared by the tests of a process, and another test installs a different
    // module as `test.ui.web.holds`.
    let id = "test.ui.web.holds.documents";
    let grant = json!(["doc.read", "doc.write", "commands"]);
    let manifest = format!(r#"{{"id":"{id}","name":"Test {id}","kind":"filter","api":2,"permissions":{grant},"commandAllowlist":["select.all"]}}"#);
    let imports = r#"(import "env" "vc_call" (func $vc_call (param i32 i32 i32 i32) (result i32)))
  (data (i32.const 0x2000) "select.all")
  (data (i32.const 0x2100) "{}")"#;
    let first = "(drop (call $vc_call (i32.const 0x2000) (i32.const 10) (i32.const 0x2100) (i32.const 2)))";
    let wasm = wat::parse_str(tpl::with_imports(&manifest, imports, first, r#"{"objects":[]}"#)).unwrap();
    app.run("plugin.install", json!({"dataBase64": vectorcraft_format::base64_encode(&wasm), "grant": grant})).unwrap();
    app.run("plugin.dialog", json!({"id": id})).unwrap();
    assert!(plugin_runs::holds_documents(app), "the run holds the documents");
}

/// The frame's pump of the dialogs' answers, for a [`web_app`].
fn pump(app: &mut VectorcraftApp) {
    let ctx = app.ui_ctx().clone().unwrap();
    dialogs::host::pump(app, &ctx);
}

/// Answers the open dialog of a [`web_app`]: OK when `ok`, else Cancel; then the pump acts on it.
fn answer_open(app: &mut VectorcraftApp, ok: bool) {
    let ctx = app.ui_ctx().clone().unwrap();
    let id = open_id(app).unwrap();
    app.dialogs().unwrap().with(|host| if ok { host.confirm_by_id(&ctx, id) } else { host.cancel_by_id(&ctx, id) });
    pump(app);
    if ok && app.dialogs().unwrap().with(|host| host.held_state(id)) == Some(craft::ui::dialog::HeldOk::Accepted) {
        assert!(app.dialogs().unwrap().with(|host| host.confirm_by_id(&ctx, id)));
        pump(app);
    }
}

/// Installs filter `id`, which calls `select.all` and then returns `output`, granted as the user
/// would grant it.
fn install_caller(app: &mut VectorcraftApp, id: &str, output: &str) {
    let grant = json!(["doc.read", "doc.write", "commands"]);
    let manifest = format!(r#"{{"id":"{id}","name":"Test {id}","kind":"filter","api":2,"permissions":{grant},"commandAllowlist":["select.all"]}}"#);
    let imports = r#"(import "env" "vc_call" (func $vc_call (param i32 i32 i32 i32) (result i32)))
  (data (i32.const 0x2000) "select.all")
  (data (i32.const 0x2100) "{}")"#;
    let first = "(drop (call $vc_call (i32.const 0x2000) (i32.const 10) (i32.const 0x2100) (i32.const 2)))";
    let wasm = wat::parse_str(tpl::with_imports(&manifest, imports, first, output)).unwrap();
    app.run("plugin.install", json!({"dataBase64": vectorcraft_format::base64_encode(&wasm), "grant": grant})).unwrap();
}

/// A dialog that some other part of the app opened, on a [`web_app`]'s dialog host.
fn open_dialog(app: &VectorcraftApp) {
    let other = craft::ui::dialog::StandardPrompt::custom("Other").button(craft::ui::dialog::PromptChoice::Proceed, "OK");
    app.dialogs().unwrap().with(|host| host.open(other));
}
