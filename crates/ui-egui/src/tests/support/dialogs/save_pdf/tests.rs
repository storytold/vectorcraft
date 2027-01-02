type Log = Rc<RefCell<Vec<(String, Vec<u8>)>>>;

/// The key the host registers Save PDF (and the preset editor) under.
const PDF_KEY: &str = "pdf-export";

/// An app with three artboards whose writer records what it gets.
fn app() -> (VectorcraftApp, Log) {
    let written = Log::default();
    let w = written.clone();
    let services = Services {
        write: Some(Box::new(move |p: &str, b: &[u8]| {
            w.borrow_mut().push((p.to_string(), b.to_vec()));
            Ok(())
        })),
        ..Default::default()
    };
    let mut app = crate::testing::windowed(VectorcraftApp::new(Session::new(), services));
    app.run("file.new", json!({"width": 120, "height": 90, "artboards": 3})).unwrap();
    app.run("shape.rectangle", json!({"x": 10, "y": 10, "width": 50, "height": 40})).unwrap();
    (app, written)
}

/// Run `f` on the window's dialog host and the UI context.
fn host<R>(app: &VectorcraftApp, f: impl FnOnce(&mut DialogHost, &egui::Context) -> R) -> R {
    let ctx = app.ui_ctx().clone().expect("a UI context");
    app.dialogs().expect("the dialog host").with(|h| f(h, &ctx))
}

/// The open dialogs, bottom to top, as (id, key).
fn open_dialogs(app: &VectorcraftApp) -> Vec<(DialogId, String)> {
    host(app, |h, _| h.open_dialogs().into_iter().map(|d| (d.id, d.key.unwrap_or_default())).collect())
}

/// The open Save PDF dialog (`pdf`) or the topmost other one, such as Custom….
fn dialog_id(app: &VectorcraftApp, pdf: bool) -> Option<DialogId> {
    open_dialogs(app).into_iter().rev().find(|(_, k)| (k == PDF_KEY) == pdf).map(|(id, _)| id)
}

fn pdf_id(app: &VectorcraftApp) -> DialogId {
    dialog_id(app, true).expect("Save PDF is open")
}

fn is_open(app: &VectorcraftApp) -> bool {
    dialog_id(app, true).is_some()
}

fn fields_of(app: &VectorcraftApp, id: DialogId) -> Value {
    host(app, |h, _| h.open_dialogs().into_iter().find(|d| d.id == id).and_then(|d| d.fields)).unwrap_or(Value::Null)
}

fn fields(app: &VectorcraftApp) -> Value {
    fields_of(app, pdf_id(app))
}

/// A field of Save PDF by its dotted name.
fn fget(app: &VectorcraftApp, name: &str) -> Value {
    name.split('.').try_fold(fields(app), |v, k| v.get(k).cloned()).unwrap_or(Value::Null)
}

/// Write a field as automation does; a refusal is the `Err`.
fn set_at(app: &VectorcraftApp, id: DialogId, name: &str, v: Value) -> Result<(), String> {
    host(app, |h, c| h.set_json_field(c, id, name, v)).map_err(|e| format!("{e:?}"))
}

fn set_field(app: &VectorcraftApp, name: &str, v: Value) {
    set_at(app, pdf_id(app), name, v).unwrap();
}

/// Write a field through automation's `ui.dialog.set`, which also takes the Custom… flattener options the app keeps.
fn dialog_set(app: &mut VectorcraftApp, name: &str, v: Value) {
    let ctx = app.ui_ctx().clone().expect("a UI context");
    let (req, _) = craft::automation::ControlRequest::new("ui.dialog.set", json!({"field": name, "value": v}));
    let craft::automation::Reply::Done(r) = crate::control::handle(app, &ctx, &req) else { panic!("ui.dialog.set {name} answered later") };
    assert_eq!(r["ok"], true, "ui.dialog.set {name}: {r}");
}

fn with_pdf<R>(app: &VectorcraftApp, f: impl FnOnce(&mut HostedPdfExport) -> R) -> R {
    let id = pdf_id(app);
    host(app, |h, _| h.get_mut_by_id::<HostedPdfExport>(id).map(f)).expect("a Save PDF dialog")
}

/// The Summary as the open dialog writes it.
fn summary(app: &VectorcraftApp) -> String {
    let words = app.host.words().set::<PdfExportWords>();
    with_pdf(app, |d| d.summary_text(&words))
}

/// One frame: the app's pass, the dialog layer's pump, then the save panels answer.
fn pump(app: &mut VectorcraftApp) {
    super::super::tests_export::frame(app);
}

/// Count starts at the encoder boundary on this thread, independent of the job's progress scope.
fn pages_on_this_thread(app: &mut VectorcraftApp, f: impl FnOnce(&mut VectorcraftApp)) -> u32 {
    use std::cell::Cell;
    use std::sync::Once;

    thread_local! {
        static PAGES: Cell<u32> = const { Cell::new(0) };
    }
    struct Pages;
    impl log::Log for Pages {
        fn enabled(&self, metadata: &log::Metadata<'_>) -> bool {
            metadata.target() == "vectorcraft_pdf::page"
        }

        fn log(&self, record: &log::Record<'_>) {
            if self.enabled(record.metadata()) {
                PAGES.with(|pages| pages.set(pages.get() + 1));
            }
        }

        fn flush(&self) {}
    }
    static LOGGER: Once = Once::new();
    LOGGER.call_once(|| {
        log::set_logger(&Pages).expect("isolated test installs its page observer");
        log::set_max_level(log::LevelFilter::Trace);
    });
    PAGES.with(|pages| pages.set(0));
    f(app);
    PAGES.with(Cell::get)
}

/// OK of the dialog `id`: a held OK is answered in the first frame and the dialog closes in the second.
fn confirm_id(app: &mut VectorcraftApp, id: DialogId) {
    host(app, |h, c| h.confirm_by_id(c, id));
    pump(app);
    pump(app);
}

fn cancel_id(app: &mut VectorcraftApp, id: DialogId) {
    host(app, |h, c| h.cancel_by_id(c, id));
    pump(app);
}

/// OK of Save PDF; the write runs in the pump.
fn confirm(app: &mut VectorcraftApp) {
    let id = pdf_id(app);
    confirm_id(app, id);
}

fn cancel(app: &mut VectorcraftApp) {
    let id = pdf_id(app);
    cancel_id(app, id);
}

/// Press a control that has no automation field, by its name.
fn press(app: &mut VectorcraftApp, name: &str) {
    let ctx = app.ui_ctx().clone().expect("a UI context");
    // The click finds the control in the accessibility tree of a frame drawn first, as a user presses what the window shows.
    crate::testing::app_frame(app, &ctx, Default::default());
    let (click, _reply) = craft::automation::ControlRequest::new("ui.click", json!({"control": {"name": name}}));
    match crate::control::handle(app, &ctx, &click) {
        craft::automation::Reply::Done(r) => assert_eq!(r["ok"], true, "ui.click {name}: {r}"),
        // The click is queued as input: the window's frames after it take it and press the control.
        _ => {
            for _ in 0..2 {
                crate::testing::app_frame(app, &ctx, Default::default());
            }
        }
    }
    pump(app);
}

/// Save the Summary to `path` and return the text written.
fn save_summary_to(app: &mut VectorcraftApp, written: &Log, path: &str) -> String {
    app.run(SAVE_SUMMARY, json!({"path": path})).unwrap();
    String::from_utf8(written.borrow().last().unwrap().1.clone()).unwrap()
}

/// The lines of the Summary `text` that the Summary `other` does not have.
fn lines_not_in<'t>(text: &'t str, other: &str) -> Vec<&'t str> {
    text.lines().filter(|line| !other.lines().any(|held| held == *line)).collect()
}

/// A host that keeps each job until the test runs it.
#[derive(Default)]
struct HeldJobs(std::sync::Mutex<Vec<Box<dyn FnOnce() + Send>>>);

impl craft::host::Jobs for HeldJobs {
    fn spawn(&self, _name: &str, job: Box<dyn FnOnce() + Send>) {
        self.0.lock().unwrap().push(job);
    }
}

impl HeldJobs {
    fn count(&self) -> usize {
        self.0.lock().unwrap().len()
    }

    /// Run the jobs held so far, oldest first.
    fn run_all(&self) {
        let jobs = std::mem::take(&mut *self.0.lock().unwrap());
        for job in jobs {
            job();
        }
    }
}

/// Gives `app` a host whose jobs wait until the test runs them. Each frame installs the app's own host in the
/// window, so the held jobs go on that host.
fn holding_jobs(app: &mut VectorcraftApp) -> std::sync::Arc<HeldJobs> {
    // Wait for the installed fonts scan so its generation change cannot discard a held check between pumps.
    let _ = vectorcraft_text::FontDb::global().catalog().families();
    let jobs = std::sync::Arc::new(HeldJobs::default());
    app.host = std::sync::Arc::new(craft::host::Host::builder(app.host.app().clone()).i18n(crate::i18n::shared()).jobs(jobs.clone()).build());
    jobs
}

/// Place a linked image with a preview to use if the link cannot be read.
fn place_summary_link(app: &mut VectorcraftApp, path: &std::path::Path) {
    use vectorcraft_doc::{ImageBlob, ImageObject, LinkInfo, Node, NodeKind};

    image::RgbImage::new(2, 2).save(path).unwrap();
    let mut preview = ImageBlob::png(std::fs::read(path).unwrap());
    preview.proxy = Some(preview.bytes.clone());
    app.session
        .edit("Place", |doc, _| {
            let key = "summary-link".to_string();
            doc.images.insert(key.clone(), preview);
            let image = ImageObject {
                key,
                width: 2,
                height: 2,
                xf: craft_geom::Affine::scale(8.0),
                link: Some(LinkInfo::new(path.to_string_lossy().into_owned())),
                placement: Default::default(),
                pixels: None,
            };
            let id = doc.alloc_id();
            doc.insert(doc.default_layer(), 0, Node::new(id, NodeKind::Image(Box::new(image))))?;
            Ok(())
        })
        .unwrap();
}

/// `ui.dialog.set` with `params` as a control request, and its reply.
fn dialog_request(app: &mut VectorcraftApp, params: Value) -> Value {
    let ctx = app.ui_ctx().clone().expect("a UI context");
    let (req, _) = craft::automation::ControlRequest::new("ui.dialog.set", params);
    let craft::automation::Reply::Done(r) = crate::control::handle(app, &ctx, &req) else { panic!("ui.dialog.set answered later") };
    r
}

/// Save PDF on `params` (and `path`), showing Advanced.
fn open_advanced(app: &mut VectorcraftApp, params: Value) {
    let mut p = params;
    p["path"] = json!("/tmp/out.pdf");
    app.run("ui.savePdfDialog", p).unwrap();
    set_field(app, "section", json!("advanced"));
}

/// Press Custom… and return the dialog it opens over Save PDF.
fn open_custom(app: &mut VectorcraftApp) -> DialogId {
    press(app, "Custom…");
    dialog_id(app, false).expect("the Custom… dialog opens")
}

/// A number a dialog shows, whichever width it is stored in.
fn number(v: &Value) -> Option<f64> {
    v.as_f64()
}
