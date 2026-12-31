/// What the mock service was sent: (printer, title, PDF).
type Jobs = Rc<RefCell<Vec<(Option<String>, String, Vec<u8>)>>>;

/// What the app wrote: (path, bytes).
type Written = Rc<RefCell<Vec<(String, Vec<u8>)>>>;

struct MockPrint(Jobs);

impl PrintService for MockPrint {
    fn printers(&mut self) -> Vec<Printer> {
        vec![Printer::new("Office"), Printer::new("Proofer").is_default(true)]
    }

    fn print(&mut self, job: &PrintJob) -> Result<String, String> {
        self.0.borrow_mut().push((job.printer.map(str::to_string), job.title.to_string(), job.pdf.to_vec()));
        Ok(format!("Sent to {}", job.printer.unwrap_or("the default printer")))
    }
}

/// An app with three 120 × 90 artboards and a rectangle, printing through the mock.
fn app() -> (VectorcraftApp, Jobs) {
    let jobs = Jobs::default();
    let services = Services { print: Some(Box::new(MockPrint(jobs.clone()))), ..Default::default() };
    let mut app = crate::testing::windowed(VectorcraftApp::new(Session::new(), services));
    app.run("file.new", json!({"width": 120, "height": 90, "artboards": 3})).unwrap();
    app.run("shape.rectangle", json!({"x": 10, "y": 10, "width": 50, "height": 40})).unwrap();
    (app, jobs)
}

/// The app's egui context, over which its window's dialogs run.
fn ctx(app: &VectorcraftApp) -> egui::Context {
    app.ui_ctx().clone().expect("the test app has a context")
}

/// The topmost open dialog: its id and its json fields.
fn top(app: &VectorcraftApp) -> Option<(egui::Id, Value)> {
    app.dialogs()?.with(|host| host.open_dialogs().pop()).map(|d| (d.id, d.fields.unwrap_or_default()))
}

/// Whether a dialog is open.
pub(super) fn is_open(app: &VectorcraftApp) -> bool {
    top(app).is_some()
}

/// The json fields of the topmost open dialog.
pub(super) fn fields(app: &VectorcraftApp) -> Value {
    top(app).expect("a dialog is open").1
}

/// Sets a field of the topmost open dialog as the user editing it would; the dialog's refusal is the error.
pub(super) fn try_set(app: &mut VectorcraftApp, name: &str, value: Value) -> Result<(), String> {
    let ctx = ctx(app);
    let (id, _) = top(app).expect("a dialog is open");
    app.dialogs().expect("a window host").with(|host| host.set_json_field(&ctx, id, name, value))
}

/// Sets a field that the dialog accepts.
pub(super) fn set(app: &mut VectorcraftApp, name: &str, value: Value) {
    try_set(app, name, value).unwrap();
}

/// One frame of the window: the host shows the dialogs, and the frame's dialog work brings their answers to the app.
pub(super) fn pump(app: &mut VectorcraftApp) {
    let ctx = ctx(app);
    crate::testing::app_frame(app, &ctx, Default::default());
}

/// Presses the topmost dialog's default button (Print, or Done when `choice` says so), then runs its answer.
pub(super) fn confirm(app: &mut VectorcraftApp) {
    hold_confirmation(app);
    // The held OK is answered in the first frame and the dialog closes in the second.
    pump(app);
    pump(app);
}

pub(super) fn hold_confirmation(app: &mut VectorcraftApp) {
    let ctx = ctx(app);
    let (id, _) = top(app).expect("a dialog is open");
    // A refused answer is read from the dialog staying open.
    let _ = app.dialogs().expect("a window host").with(|host| host.confirm_by_id(&ctx, id));
}

/// One control request, answered as the control channel answers it: at once, or, for synthetic input (`ui.text`,
/// `ui.key`), once the frames after it have processed the input, or, for a confirm of Print's held OK, once the app
/// answered it.
pub(super) fn call_raw(app: &mut VectorcraftApp, method: &str, params: Value) -> Value {
    let ctx = ctx(app);
    let (req, answer) = craft::automation::ControlRequest::new(method, params);
    let reply = match crate::control::handle(app, &ctx, &req) {
        craft::automation::Reply::Done(reply) => reply,
        craft::automation::Reply::AfterInput => {
            for _ in 0..2 {
                crate::testing::app_frame(app, &ctx, Default::default());
            }
            json!({"ok": true, "result": null})
        }
        held @ craft::automation::Reply::AfterHeldOk { .. } => crate::testing::settled_reply(app, &ctx, req, &answer, held),
        _ => panic!("{method} is answered at once, after its input or after the app's answer"),
    };
    pump(app);
    reply
}

/// A control request that must succeed; its result.
pub(super) fn call(app: &mut VectorcraftApp, method: &str, params: Value) -> Value {
    let r = call_raw(app, method, params);
    assert_eq!(r["ok"], true, "{method}: {r}");
    r["result"].clone()
}

/// Presses the control named `name` in a frame drawn first, as a user presses what the window shows, then runs the
/// frame's dialog work.
pub(super) fn press(app: &mut VectorcraftApp, name: &str) {
    press_control(app, json!({ "name": name }));
}

/// [`press`] of the control `control` names (`{name, role?, within?, index?}`, as `ui.click` takes it).
pub(super) fn press_control(app: &mut VectorcraftApp, control: Value) {
    let ctx = ctx(app);
    crate::testing::app_frame(app, &ctx, Default::default());
    let name = control["name"].clone();
    let (click, _reply) = craft::automation::ControlRequest::new("ui.click", json!({ "control": control }));
    match crate::control::handle(app, &ctx, &click) {
        craft::automation::Reply::Done(r) => assert_eq!(r["ok"], true, "ui.click {name}: {r}"),
        // The click is queued as input: the frames after it press the control.
        _ => {
            for _ in 0..2 {
                crate::testing::app_frame(app, &ctx, Default::default());
            }
        }
    }
    pump(app);
}

fn pages(pdf: &[u8]) -> usize {
    vectorcraft_pdf::info(pdf, None).unwrap().pages.len()
}

/// The texts the whole window paints, with where each is drawn, once the open dialog has faded in (each frame is a
/// quarter second on).
fn window_texts(app: &mut VectorcraftApp) -> Vec<(String, egui::Rect)> {
    window_texts_in(app, egui::vec2(1400.0, 1000.0))
}

/// [`window_texts`] in a window of `size`.
fn window_texts_in(app: &mut VectorcraftApp, size: egui::Vec2) -> Vec<(String, egui::Rect)> {
    let ctx = ctx(app);
    let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, size);
    let start = ctx.input(|input| input.time);
    let mut texts = vec![];
    for k in 1..=4 {
        let raw = egui::RawInput { screen_rect: Some(screen), time: Some(start + f64::from(k) * 0.25), ..Default::default() };
        let out = crate::testing::app_frame(app, &ctx, raw);
        texts = crate::tests_labels::text_shapes(&out)
            .into_iter()
            .map(|(t, transform)| (t.galley.text().to_string(), transform * t.galley.rect.translate(t.pos.to_vec2())))
            .collect();
    }
    texts
}

/// The Options text of the Summary section, which is showing.
fn options_summary(app: &mut VectorcraftApp) -> String {
    let nodes = summary_tree(app).nodes;
    let options = nodes.iter().filter(|(_, n)| n.role() == Role::Label && n.label() == Some("Options")).find_map(|(_, n)| n.value());
    options.expect("the Options summary").to_string()
}

/// What a queue that makes the copies was sent: each job's (copies, collate, pages in its PDF).
type Copies = std::sync::Arc<std::sync::Mutex<Vec<(u32, bool, usize)>>>;

/// A print queue that makes the copies; `shared` submits on the desktop's worker.
struct CopyQueue {
    sent: Copies,
    shared: bool,
}

impl PrintService for CopyQueue {
    fn printers(&mut self) -> Vec<Printer> {
        vec![Printer::new("Office").is_default(true)]
    }

    fn print(&mut self, job: &PrintJob) -> Result<String, String> {
        submit_copy_job(&self.sent, job)
    }

    fn shared_print(&self) -> Option<crate::print::SharedPrintFn> {
        let sent = self.sent.clone();
        self.shared.then(|| {
            let submit: crate::print::SharedPrintFn = std::sync::Arc::new(move |job| submit_copy_job(&sent, job));
            submit
        })
    }

    fn makes_copies(&self) -> bool {
        true
    }

    fn scripts_may_print(&self) -> bool {
        true
    }
}

fn submit_copy_job(sent: &Copies, job: &PrintJob) -> Result<String, String> {
    if job.printer == Some("Offline") {
        return Err("Printer offline".into());
    }
    sent.lock().unwrap().push((job.copies, job.collate, pages(job.pdf)));
    Ok("Sent".into())
}

pub(super) fn linked_print_document(app: &mut VectorcraftApp, dir: &vectorcraft_testkit::TempDir) -> (std::path::PathBuf, std::path::PathBuf) {
    let source = dir.join("photo.png");
    let saved = dir.join("print.vectorcraft");
    image::RgbaImage::from_pixel(600, 300, image::Rgba([180, 20, 40, 255])).save(&source).unwrap();
    app.session.execute("file.new", &json!({"width": 120, "height": 90})).unwrap();
    let placed = app.session.execute("file.place", &json!({"path": source, "at": [60, 45]})).unwrap();
    assert_eq!(placed["linked"], true);
    app.session.execute("document.save", &json!({"path": saved})).unwrap();
    (source, saved)
}

pub(super) fn reopen_linked_print_preview(app: &mut VectorcraftApp, dir: &vectorcraft_testkit::TempDir) -> std::path::PathBuf {
    let (source, saved) = linked_print_document(app, dir);
    let bytes = std::fs::read(&source).unwrap();
    std::fs::remove_file(&source).unwrap();
    app.session.execute("document.open", &json!({"path": saved})).unwrap();
    std::fs::write(&source, bytes).unwrap();
    source
}

pub(super) fn print_with_manual_jobs(services: Services) -> (VectorcraftApp, std::sync::Arc<craft::host::ManualJobs>) {
    let mut app = crate::testing::windowed(VectorcraftApp::new(Session::new(), services));
    let jobs = std::sync::Arc::new(craft::host::ManualJobs::new());
    app.host = std::sync::Arc::new(craft::host::Host::builder(app.host.app().clone()).i18n(crate::i18n::shared()).jobs(jobs.clone()).build());
    (app, jobs)
}

/// Lay out all the Summary rows before reading the accessibility tree.
fn summary_tree(app: &mut VectorcraftApp) -> egui::accesskit::TreeUpdate {
    let ctx = ctx(app);
    let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1400.0, 1000.0));
    let input = egui::RawInput { screen_rect: Some(screen), ..Default::default() };
    crate::testing::app_frame(app, &ctx, input.clone());
    crate::testing::app_frame(app, &ctx, input).platform_output.accesskit_update.expect("the Summary accessibility tree")
}

/// Scale W and H of the open dialog, and its link.
fn scale(app: &VectorcraftApp) -> (f64, f64, bool) {
    let f = fields(app);
    let s = &f["scale"];
    (s["width"].as_f64().unwrap_or(f64::NAN), s["height"].as_f64().unwrap_or(f64::NAN), s["linked"] == true)
}

/// What the Advanced section shows, read from the window's access tree after the pump has run: whether
/// the Resolution field takes input (`None` without the field), and whether the note on the raster
/// effects resolution shows.
fn bitmap_rows(app: &mut VectorcraftApp) -> (Option<bool>, bool) {
    let ctx = ctx(app);
    ctx.enable_accesskit();
    pump(app);
    let out = crate::testing::app_frame(app, &ctx, Default::default());
    let nodes = out.platform_output.accesskit_update.map(|u| u.nodes).unwrap_or_default();
    let field = nodes
        .iter()
        .find(|(_, n)| n.label().is_some_and(|l| l.starts_with("Resolution")) && matches!(n.role(), Role::TextInput | Role::SpinButton))
        .map(|(_, n)| !n.is_disabled());
    // A label's text is its node's value.
    let note = nodes.iter().any(|(_, n)| n.label().or(n.value()).is_some_and(|t| t.starts_with("Each page prints as one image")));
    (field, note)
}

/// A print service with a background printer discovery, which counts the lists made on the UI thread.
struct SlowDiscovery {
    /// How many times the dialog listed the printers on the UI thread.
    listed_here: Rc<Cell<usize>>,
    jobs: Jobs,
    printers: Vec<Printer>,
}

impl PrintService for SlowDiscovery {
    fn printers(&mut self) -> Vec<Printer> {
        self.listed_here.set(self.listed_here.get() + 1);
        MockPrint(Jobs::default()).printers()
    }

    fn print(&mut self, job: &PrintJob) -> Result<String, String> {
        MockPrint(self.jobs.clone()).print(job)
    }

    fn shared_printers(&self) -> Option<crate::print::SharedPrintersFn> {
        let printers = self.printers.clone();
        Some(std::sync::Arc::new(move || printers.clone()))
    }
}

/// The message the Print dialog shows while the printer discovery runs.
const PENDING_MESSAGE: &str = "Finding printers. PDF File and Done are available.";

/// Checks the dialog's next frame: whether it shows the discovery message, and whether Print is enabled. Done always
/// is.
fn discovery_controls(app: &mut VectorcraftApp, pending: bool, enabled: bool) {
    use egui::accesskit::Role;
    let ctx = ctx(app);
    let out = crate::testing::app_frame(app, &ctx, Default::default());
    let nodes = out.platform_output.accesskit_update.expect("an accessibility tree").nodes;
    let button = |name| nodes.iter().map(|(_, node)| node).find(|node| node.role() == Role::Button && node.label() == Some(name)).unwrap();
    assert_eq!(!button("Print").is_disabled(), enabled, "Print availability follows discovery and destination");
    assert!(!button("Done").is_disabled(), "Done stays available");
    assert_eq!(nodes.iter().any(|(_, node)| node.label() == Some(PENDING_MESSAGE) || node.value() == Some(PENDING_MESSAGE)), pending);
}

/// An app with a drawing whose print service finds `printers` on a background job that waits until the test runs it,
/// as a slow print server would; with the count of lists made on the UI thread, the jobs printed, and the jobs.
fn discovery_app(printers: Vec<Printer>) -> (VectorcraftApp, Rc<Cell<usize>>, Jobs, std::sync::Arc<craft::host::ManualJobs>) {
    let listed_here = Rc::new(Cell::new(0));
    let printed = Jobs::default();
    let service = SlowDiscovery { listed_here: listed_here.clone(), jobs: printed.clone(), printers };
    let services = Services { print: Some(Box::new(service)), ..Default::default() };
    let mut app = crate::testing::windowed(VectorcraftApp::new(Session::new(), services));
    let jobs = std::sync::Arc::new(craft::host::ManualJobs::new());
    app.host = std::sync::Arc::new(craft::host::Host::builder(app.host.app().clone()).i18n(crate::i18n::shared()).jobs(jobs.clone()).build());
    app.run("file.new", json!({"width": 120, "height": 90})).unwrap();
    (app, listed_here, printed, jobs)
}
