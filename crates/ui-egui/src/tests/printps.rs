//! Print to a PostScript file through the app: the job is saved, never sent to the printer.

use std::cell::RefCell;
use std::rc::Rc;
use std::sync::{Arc, Mutex, mpsc};

use serde_json::{Value, json};
use vectorcraft_engine::Session;
use vectorcraft_engine::script::printing::PreparedPrint;

use crate::print::{PrintJob, PrintService, Printer};
use crate::{Services, VectorcraftApp};

/// What the app wrote: (path, bytes).
type Written = Rc<RefCell<Vec<(String, Vec<u8>)>>>;

/// A printer that counts the jobs it is sent.
struct Counting(Rc<RefCell<usize>>);

impl PrintService for Counting {
    fn printers(&mut self) -> Vec<Printer> {
        vec![Printer::new("Office").is_default(true)]
    }

    fn print(&mut self, _: &PrintJob) -> Result<String, String> {
        *self.0.borrow_mut() += 1;
        Ok("Sent".into())
    }
}

#[test]
fn postscript_is_saved_not_printed() {
    let sent = Rc::new(RefCell::new(0));
    let written: Written = Rc::default();
    let w = written.clone();
    let services = Services { print: Some(Box::new(Counting(sent.clone()))), ..Default::default() };
    let mut app = crate::testing::windowed(VectorcraftApp::new(Session::new(), services));
    let picker = crate::tests_picks::scripted(&mut app);
    app.services.write = Some(Box::new(move |p: &str, b: &[u8]| {
        w.borrow_mut().push((p.to_string(), b.to_vec()));
        Ok(())
    }));
    app.run("file.new", json!({"width": 100, "height": 80, "artboards": 2})).unwrap();
    // A .ps path: PostScript, at the level asked for.
    let r = app.run("file.print", json!({"path": "/tmp/job.ps", "level": 2})).unwrap();
    assert_eq!((r["format"].clone(), r["printed"].clone(), r["pages"].clone()), (json!("postscript"), json!(false), json!(2)), "{r}");
    // No path: a picked .ps file.
    app.run("file.print", json!({"format": "postscript", "settings": {"copies": 2}})).unwrap();
    picker.answer_saved("/tmp/Untitled-1.ps", None);
    let ctx = app.ui_ctx.clone().expect("the test app has a window");
    crate::tests_picks::poll(&mut app, &ctx);
    let w = written.borrow();
    assert_eq!(w.len(), 2);
    assert_eq!(w[0].0, "/tmp/job.ps");
    assert!(w[1].0.ends_with(".ps"), "{}", w[1].0);
    for (_, bytes) in w.iter() {
        assert!(bytes.starts_with(b"%!PS-Adobe-3.0\n"));
    }
    assert!(String::from_utf8_lossy(&w[0].1).contains("%%LanguageLevel: 2"));
    assert_eq!(*sent.borrow(), 0, "nothing went to the printer");
    drop(w);
    // A PDF still goes to the printer.
    app.run("file.print", json!({"settings": {"copies": 1}})).unwrap();
    assert_eq!(*sent.borrow(), 1);
    assert!(app.run("file.print", json!({"format": "ps2"})).is_err());
}

#[test]
fn desktop_print_checks_explicit_formats_before_using_the_path_suffix() {
    let written: Written = Rc::default();
    let capture = written.clone();
    let mut app = crate::testing::windowed(VectorcraftApp::new(Session::new(), Services::default()));
    app.services.write = Some(Box::new(move |path, bytes| {
        capture.borrow_mut().push((path.to_string(), bytes.to_vec()));
        Ok(())
    }));
    app.run("file.new", json!({"width": 100, "height": 80})).unwrap();
    let path = "/tmp/explicit-format.ps";

    for format in [json!("svg"), json!(42)] {
        let error = app.run("file.print", json!({"path": path, "format": format})).expect_err("an invalid format must be refused");
        assert!(error.contains("pdf or postscript"), "{error}");
        assert!(written.borrow().is_empty());
    }
    for (format, expected, header) in [(json!("pdf"), "pdf", &b"%PDF-"[..]), (Value::Null, "postscript", &b"%!PS-"[..])] {
        let reply = app.run("file.print", json!({"path": path, "format": format})).unwrap();
        assert_eq!(reply["format"], expected);
        assert!(written.borrow().last().unwrap().1.starts_with(header));
    }
}

/// A PostScript printer gets the engine's PostScript, named inks and all, not a rendered PDF.
#[test]
fn a_postscript_printer_gets_postscript_with_its_named_inks() {
    use std::sync::{Arc, Mutex};

    struct PsPrinter(Arc<Mutex<Option<Vec<u8>>>>);
    impl PrintService for PsPrinter {
        fn printers(&mut self) -> Vec<Printer> {
            vec![Printer::new("Cutter").is_default(true)]
        }
        fn print(&mut self, job: &PrintJob) -> Result<String, String> {
            assert!(job.pdf.is_empty(), "a PostScript job carries no PDF");
            *self.0.lock().unwrap() = Some(job.postscript.unwrap_or_default().to_vec());
            Ok("Sent".into())
        }
        fn uses_postscript(&mut self, printer: Option<&str>) -> Option<bool> {
            assert_eq!(printer, Some("Cutter"));
            Some(true)
        }
    }

    let got = Arc::new(Mutex::new(None));
    let services = Services { print: Some(Box::new(PsPrinter(got.clone()))), ..Default::default() };
    let mut app = crate::testing::windowed(VectorcraftApp::new(Session::new(), services));
    app.run("file.new", json!({"width": 100, "height": 80})).unwrap();
    app.run("shape.rectangle", json!({"x": 10, "y": 10, "width": 50, "height": 30})).unwrap();
    app.run("swatch.new", json!({"name": "CutContour", "color": {"c": 0, "m": 100, "y": 0, "k": 0}, "spot": true})).unwrap();
    app.run("paint.setStroke", json!({"swatch": "CutContour"})).unwrap();
    app.run("paint.setFill", json!({"none": true})).unwrap();
    let r = app.run("file.print", json!({"printer": "Cutter", "settings": {"sendAsPostscript": true}})).unwrap();
    assert_eq!((r["format"].clone(), r["printed"].clone()), (json!("postscript"), json!(true)), "{r}");
    let ps = got.lock().unwrap().clone().expect("the PostScript job reached the printer");
    let text = String::from_utf8_lossy(&ps);
    assert!(text.starts_with("%!PS-Adobe-3.0\n"), "{text}");
    assert!(text.contains("CutContour"), "{text}");
    assert!(text.contains("/Separation"), "{text}");
    // An explicit format keeps its meaning: a bad one still reaches the engine's error path.
    assert!(app.run("file.print", json!({"printer": "Cutter", "format": "ps2"})).is_err());
}

/// A PostScript job whose driver the spooler could not be asked about is not guessed at: the job
/// stays unsent rather than going out as a PDF that prints a `CutContour` line instead of cutting
/// it. With Send as PostScript off, the job is a PDF and an unreadable driver does not stop it.
#[test]
fn an_unreadable_driver_stops_a_postscript_job_but_not_a_pdf() {
    struct Unreadable(Rc<RefCell<usize>>);
    impl PrintService for Unreadable {
        fn printers(&mut self) -> Vec<Printer> {
            vec![Printer::new("Cutter").is_default(true)]
        }
        fn print(&mut self, _: &PrintJob) -> Result<String, String> {
            *self.0.borrow_mut() += 1;
            Ok("Sent".into())
        }
        fn uses_postscript(&mut self, _: Option<&str>) -> Option<bool> {
            None
        }
    }

    let sent = Rc::new(RefCell::new(0));
    let services = Services { print: Some(Box::new(Unreadable(sent.clone()))), ..Default::default() };
    let mut app = crate::testing::windowed(VectorcraftApp::new(Session::new(), services));
    app.run("file.new", json!({"width": 100, "height": 80})).unwrap();
    let err = app.run("file.print", json!({"printer": "Cutter", "settings": {"sendAsPostscript": true}})).unwrap_err();
    assert!(err.contains("Cutter"), "the error names the printer: {err}");
    assert_eq!(*sent.borrow(), 0, "the job did not go out as a PDF");
    // Send as PostScript off: the job goes through the driver, which is not read to choose its format.
    app.run("file.print", json!({"printer": "Cutter"})).unwrap();
    assert_eq!(*sent.borrow(), 1);
    // An explicit format is the caller's own answer, so it still prints that way.
    app.run("file.print", json!({"printer": "Cutter", "format": "pdf"})).unwrap();
    assert_eq!(*sent.borrow(), 2);
}

/// The queue whose driver was read is the queue the job goes to, even when the caller names none
/// and the system's default could change before the job is spooled.
#[test]
fn the_resolved_default_queue_is_the_one_probed_and_printed() {
    use std::sync::Arc;
    use std::sync::Mutex;

    struct DefaultQueue(Arc<Mutex<Option<String>>>);
    impl PrintService for DefaultQueue {
        fn printers(&mut self) -> Vec<Printer> {
            vec![Printer::new("Office Laser").is_default(true)]
        }
        fn print(&mut self, job: &PrintJob) -> Result<String, String> {
            *self.0.lock().unwrap() = job.printer.map(str::to_string);
            Ok("Sent".into())
        }
        fn uses_postscript(&mut self, printer: Option<&str>) -> Option<bool> {
            assert_eq!(printer, Some("Office Laser"), "the driver probed is the resolved default");
            Some(false)
        }
        fn resolve_printer(&mut self, printer: Option<&str>) -> Option<String> {
            printer.map(str::to_string).or_else(|| Some("Office Laser".into()))
        }
    }

    let sent_to = Arc::new(Mutex::new(None));
    let services = Services { print: Some(Box::new(DefaultQueue(sent_to.clone()))), ..Default::default() };
    let mut app = crate::testing::windowed(VectorcraftApp::new(Session::new(), services));
    app.run("file.new", json!({"width": 100, "height": 80})).unwrap();
    let r = app.run("file.print", json!({"settings": {"copies": 1, "sendAsPostscript": true}})).unwrap();
    assert_eq!(r["printer"].clone(), json!("Office Laser"), "{r}");
    assert_eq!(sent_to.lock().unwrap().clone(), Some("Office Laser".to_string()));
}

/// Submission stays off the frame and the eventual queue receipt/refusal reaches the status bar.
#[test]
fn desktop_print_pending_receipt_and_refusal_are_distinct() {
    struct AsyncPrinter {
        release: Arc<Mutex<mpsc::Receiver<()>>>,
        refused: bool,
        test_thread: std::thread::ThreadId,
    }
    impl PrintService for AsyncPrinter {
        fn printers(&mut self) -> Vec<Printer> {
            Vec::new()
        }
        fn print(&mut self, _: &PrintJob) -> Result<String, String> {
            Err("UI thread must not submit".into())
        }
        fn shared_print(&self) -> Option<crate::print::SharedPrintFn> {
            let release = self.release.clone();
            let refused = self.refused;
            let test_thread = self.test_thread;
            Some(Arc::new(move |job| {
                assert_ne!(std::thread::current().id(), test_thread, "print submission ran on the test thread");
                release.lock().unwrap().recv().unwrap();
                assert_eq!(job.printer, Some("Office Laser"));
                assert!(job.pdf.starts_with(b"%PDF-"));
                if refused { Err("queue refused this job".into()) } else { Ok("Sent to Office Laser".into()) }
            }))
        }
    }
    for refused in [false, true] {
        let (release, wait) = mpsc::channel();
        let services = Services {
            print: Some(Box::new(AsyncPrinter { release: Arc::new(Mutex::new(wait)), refused, test_thread: std::thread::current().id() })),
            write_shared: Some(Arc::new(|_, _| Err("printing must not write a document".into()))),
            ..Default::default()
        };
        let mut app = VectorcraftApp::new(Session::new(), services);
        app.run("file.new", json!({ "width": 100, "height": 80 })).unwrap();
        let pending = app.run("file.print", json!({ "printer": "Office Laser" })).unwrap();
        assert_eq!(pending["background"], true);
        assert_eq!(pending["printed"], false);
        // The worker composes the job: the reply has no pages or bytes yet.
        assert!(pending.get("pages").is_none() && pending.get("bytes").is_none(), "{pending}");
        assert!(!app.ui.status.starts_with("Sent"));
        release.send(()).unwrap();
        crate::background::wait_all(&mut app);
        assert!(app.background.jobs.is_empty());
        if refused {
            assert!(app.ui.status.contains("queue refused this job"));
        } else {
            assert_eq!(app.ui.status, "Sent to Office Laser");
        }
    }
}

/// A job as the print queue got it.
struct Queued {
    title: String,
    printer: Option<String>,
    copies: u32,
    collate: bool,
    pdf: Vec<u8>,
}

/// An app whose worker jobs run when the test says, with a print queue that makes the copies.
fn queue_app() -> (VectorcraftApp, Arc<craft::host::ManualJobs>, Arc<Mutex<Vec<Queued>>>) {
    struct Spooler(Arc<Mutex<Vec<Queued>>>);
    impl PrintService for Spooler {
        fn printers(&mut self) -> Vec<Printer> {
            Vec::new()
        }
        fn print(&mut self, _: &PrintJob) -> Result<String, String> {
            Err("the window must not send the job".into())
        }
        fn shared_print(&self) -> Option<crate::print::SharedPrintFn> {
            let queue = self.0.clone();
            Some(Arc::new(move |job| {
                let (title, printer) = (job.title.to_owned(), job.printer.map(str::to_owned));
                queue.lock().unwrap().push(Queued { title, printer, copies: job.copies, collate: job.collate, pdf: job.pdf.to_vec() });
                Ok("Sent".into())
            }))
        }
        fn makes_copies(&self) -> bool {
            true
        }
    }
    let queue = Arc::new(Mutex::new(Vec::new()));
    let services = Services {
        print: Some(Box::new(Spooler(queue.clone()))),
        write_shared: Some(Arc::new(|_, _| Err("printing must not write a file".into()))),
        ..Default::default()
    };
    let mut app = VectorcraftApp::new(Session::new(), services);
    let jobs = Arc::new(craft::host::ManualJobs::new());
    crate::tests::background::with_jobs(&mut app, jobs.clone());
    app.run("file.new", json!({ "width": 100, "height": 80 })).unwrap();
    (app, jobs, queue)
}

/// Runs the worker's jobs and applies their results.
fn work(app: &mut VectorcraftApp, jobs: &craft::host::ManualJobs) {
    while jobs.run_next() {}
    crate::background::poll(app);
}

fn page_count(pdf: &[u8]) -> usize {
    vectorcraft_pdf::info(pdf, None).unwrap().pages.len()
}

/// `file.print` checks a printer job and returns. The worker composes and sends it, from the
/// document as it was when the command ran, and a second job waits for the first.
#[test]
fn a_printer_job_is_composed_by_the_worker() {
    let (mut app, jobs, queue) = queue_app();
    let settings = json!({ "copies": 3, "collate": false, "graphics": { "autoFlatness": false } });
    let pending = app.run("file.print", json!({ "printer": "Office", "settings": settings })).unwrap();
    assert_eq!((&pending["background"], &pending["printed"], &pending["printer"]), (&json!(true), &json!(false), &json!("Office")), "{pending}");
    assert!(pending.get("pages").is_none() && pending.get("bytes").is_none(), "nothing is composed yet: {pending}");
    // Settings that can't print are the command's error, and start no job.
    for settings in [json!({ "copies": 0 }), json!({ "artboards": "range", "range": "9" }), json!({ "color": { "profile": "No such profile" } })] {
        assert!(app.run("file.print", json!({ "settings": settings })).is_err(), "{settings}");
    }
    assert_eq!(app.background.jobs.len(), 1);
    app.run("artboard.new", json!({ "x": 200, "y": 0, "width": 100, "height": 80 })).unwrap();
    app.run("file.print", json!({ "settings": { "copies": 1 } })).unwrap();
    assert_eq!(app.background.jobs.len(), 2);
    assert!(queue.lock().unwrap().is_empty());
    work(&mut app, &jobs);
    assert!(app.background.jobs.is_empty());
    let sent = std::mem::take(&mut *queue.lock().unwrap());
    assert_eq!(sent.len(), 2);
    assert_eq!((sent[0].printer.as_deref(), sent[0].copies, sent[0].collate), (Some("Office"), 3, false));
    assert_eq!(page_count(&sent[0].pdf), 1, "the artboard added later is not in the first job");
    assert_eq!((sent[1].printer.as_deref(), sent[1].copies), (None, 1));
    assert_eq!(page_count(&sent[1].pdf), 2);
}

/// What the worker finds while it composes a job reaches the status bar: the warnings of a job
/// that is sent, and the error of one that has nothing to print.
#[test]
fn the_status_line_shows_what_composing_a_printer_job_found() {
    let (mut app, jobs, queue) = queue_app();
    app.run("file.print", json!({ "settings": { "graphics": { "fonts": "none" } } })).unwrap();
    work(&mut app, &jobs);
    assert_eq!(queue.lock().unwrap().len(), 1);
    let (status, notes) = app.ui.status_notes.as_ref().expect("the job's warnings are kept for the hover");
    assert_eq!(status, &app.ui.status);
    assert!(notes.iter().any(|n| n.starts_with("PDF print embeds subsets")), "{notes:?}");

    app.run("file.print", json!({ "settings": { "artboards": "ignore" } })).unwrap();
    work(&mut app, &jobs);
    assert!(app.ui.status.contains("failed") && app.ui.status.contains("nothing to print"), "{}", app.ui.status);
    assert_eq!(queue.lock().unwrap().len(), 1, "the job is not sent");
}

/// With `maxPages`, and while an action records, the job is composed before the command answers.
#[test]
fn a_print_whose_reply_needs_the_job_is_composed_first() {
    let (mut app, jobs, queue) = queue_app();
    let long = app.run("file.print", json!({ "maxPages": 1, "settings": { "copies": 2 } })).unwrap();
    assert_eq!(long, json!({ "pages": 2, "format": "pdf" }));
    let fits = app.run("file.print", json!({ "maxPages": 2, "settings": { "copies": 2 } })).unwrap();
    assert_eq!((&fits["background"], &fits["pages"]), (&json!(true), &json!(2)), "{fits}");
    app.ui.recording = Some((0, "Print".into(), app.session.journal.len()));
    let e = app.run("file.print", json!({ "settings": { "artboards": "ignore" } })).unwrap_err();
    assert!(e.contains("nothing to print"), "{e}");
    work(&mut app, &jobs);
    assert_eq!(queue.lock().unwrap().len(), 1);
}

/// Closing the document while its job waits still prints it, and the document closes after that.
#[test]
fn closing_a_document_prints_the_job_that_waits() {
    let (mut app, jobs, queue) = queue_app();
    let (uid, title) = app.session.active().map(|d| (d.uid, d.title())).unwrap();
    let open = |app: &VectorcraftApp| app.session.documents().iter().any(|d| d.uid == uid);
    app.run("file.print", json!({ "printer": "Office" })).unwrap();
    app.run("file.close", json!({})).unwrap();
    assert!(open(&app), "the close waits for the job");
    work(&mut app, &jobs);
    let ctx = app.ui_ctx.clone().unwrap();
    for _ in 0..2 {
        crate::testing::app_frame(&mut app, &ctx, egui::RawInput::default());
    }
    assert!(!open(&app));
    let sent = queue.lock().unwrap();
    assert_eq!(sent.len(), 1);
    assert_eq!((sent[0].title.as_str(), page_count(&sent[0].pdf)), (title.as_str(), 1));
}

const DESKTOP_REFUSAL: &str = "Printing Untitled-1 failed: the driver ended the job without spooling it";

/// What the desktop sent: the printer, the PDF's byte count, and the PostScript bytes.
type Sends = Arc<Mutex<Vec<(Option<String>, usize, Vec<u8>)>>>;

/// A desktop service with a given verdict, so `file.print` takes the cached or the worker path
/// without a real spooler, and records what it was asked to send.
struct VerdictPrinter {
    cached: Option<Option<bool>>,
    verdict: Option<bool>,
    kept: bool,
    sends: Sends,
}

impl PrintService for VerdictPrinter {
    fn printers(&mut self) -> Vec<Printer> {
        vec![Printer::new("Cutter")]
    }
    fn print(&mut self, _: &PrintJob) -> Result<String, String> {
        Err("UI thread must not submit".into())
    }
    fn cached_postscript(&mut self, _: Option<&str>) -> Option<Option<bool>> {
        self.cached
    }
    fn shared_postscript(&self) -> Option<crate::print::SharedPostscriptFn> {
        let verdict = self.verdict;
        Some(Arc::new(move |printer| (printer.map(str::to_string), verdict)))
    }
    fn kept_settings(&self, _printer: Option<&str>) -> bool {
        self.kept
    }
    fn makes_copies(&self) -> bool {
        // As the desktop service: the queue can make copies, so a PDF job asks it to.
        true
    }
    fn draws_in_srgb(&self) -> bool {
        // As the desktop service on Windows: a PDF job asks for sRGB, a PostScript one must not.
        true
    }
    fn shared_print(&self) -> Option<crate::print::SharedPrintFn> {
        let sends = self.sends.clone();
        Some(Arc::new(move |job| {
            sends.lock().unwrap().push((job.printer.map(str::to_string), job.pdf.len(), job.postscript.unwrap_or_default().to_vec()));
            Ok("Sent".into())
        }))
    }
}

/// A document with transparency, so a PostScript composition has a note to keep.
fn transparency_app(cached: Option<Option<bool>>, verdict: Option<bool>) -> (VectorcraftApp, Sends) {
    transparency_app_kept(cached, verdict, false)
}

fn transparency_app_kept(cached: Option<Option<bool>>, verdict: Option<bool>, kept: bool) -> (VectorcraftApp, Sends) {
    let sends: Sends = Arc::default();
    let services = Services {
        print: Some(Box::new(VerdictPrinter { cached, verdict, kept, sends: sends.clone() })),
        write_shared: Some(Arc::new(|_, _| Err("printing must not write a document".into()))),
        ..Default::default()
    };
    let mut app = VectorcraftApp::new(Session::new(), services);
    app.run("file.new", json!({ "width": 100, "height": 80 })).unwrap();
    app.run("shape.rectangle", json!({ "x": 10, "y": 10, "width": 50, "height": 30 })).unwrap();
    app.run("object.setProps", json!({ "opacity": 50 })).unwrap();
    (app, sends)
}

fn print_and_wait_with(app: &mut VectorcraftApp, settings: Value) {
    let pending = app.run("file.print", json!({ "printer": "Cutter", "settings": settings })).unwrap();
    assert_eq!(pending["background"], true, "{pending}");
    crate::background::wait_all(app);
}

fn print_and_wait(app: &mut VectorcraftApp) {
    print_and_wait_with(app, json!({ "sendAsPostscript": true }));
}

fn print_and_wait_off(app: &mut VectorcraftApp) {
    let pending = app.run("file.print", json!({ "printer": "Cutter" })).unwrap();
    assert_eq!(pending["background"], true, "{pending}");
    crate::background::wait_all(app);
}

/// A cached PostScript verdict composes once and keeps the PostScript composition's notes.
#[test]
fn a_cached_postscript_verdict_sends_postscript_with_its_notes() {
    let (mut app, sends) = transparency_app(Some(Some(true)), Some(true));
    print_and_wait(&mut app);
    let sends = sends.lock().unwrap();
    assert_eq!(sends.len(), 1);
    assert_eq!((sends[0].0.as_deref(), sends[0].1), (Some("Cutter"), 0), "no PDF rides with the job");
    assert!(!sends[0].2.is_empty(), "the PostScript is the job");
    assert!(app.ui.status.contains("transparency is flattened"), "the note reaches the status: {}", app.ui.status);
}

/// A PostScript job holds every copy itself: the engine refuses a PostScript job that also asks
/// the queue to make copies, so no `spoolerCopies` may ride with it.
#[test]
fn a_postscript_job_holds_every_copy() {
    let (mut app, sends) = transparency_app(Some(Some(true)), Some(true));
    print_and_wait_with(&mut app, json!({ "sendAsPostscript": true, "copies": 3 }));
    let sends = sends.lock().unwrap();
    assert_eq!(sends.len(), 1);
    assert!(sends[0].1 == 0, "no PDF rides with the PostScript");
    let text = String::from_utf8_lossy(&sends[0].2);
    assert_eq!(text.matches("%%Page:").count(), 3, "the PostScript holds every copy");
}

/// A PostScript job skips the driver, so its Printer Options are neither checked nor recorded,
/// and the reply says they do not apply.
#[test]
fn a_postscript_job_drops_printer_options() {
    use std::cell::RefCell;
    use std::rc::Rc;

    /// A queue that reads PostScript and offers no driver options; the job is sent on this thread
    /// so the reply shows what was recorded.
    struct Optionless(Rc<RefCell<Vec<(usize, usize)>>>);
    impl PrintService for Optionless {
        fn printers(&mut self) -> Vec<Printer> {
            vec![Printer::new("Cutter")]
        }
        fn print(&mut self, job: &PrintJob) -> Result<String, String> {
            self.0.borrow_mut().push((job.options.len(), job.postscript.map_or(0, <[u8]>::len)));
            Ok("Sent".into())
        }
        fn cached_postscript(&mut self, _: Option<&str>) -> Option<Option<bool>> {
            Some(Some(true))
        }
        fn draws_in_srgb(&self) -> bool {
            true
        }
    }

    let sent = Rc::new(RefCell::new(Vec::new()));
    let services = Services { print: Some(Box::new(Optionless(sent.clone()))), ..Default::default() };
    let mut app = VectorcraftApp::new(Session::new(), services);
    app.run("file.new", json!({ "width": 100, "height": 80 })).unwrap();
    app.run("shape.rectangle", json!({ "x": 10, "y": 10, "width": 50, "height": 30 })).unwrap();
    let r = app
        .run("file.print", json!({ "printer": "Cutter", "settings": { "sendAsPostscript": true }, "printerOptions": { "InputSlot": "Tray2" } }))
        .unwrap();
    assert_eq!(r["printed"], json!(true), "{r}");
    assert!(r.get("printerOptions").is_none(), "the reply does not claim the options: {r}");
    assert!(app.ui.status.contains("do not apply"), "{}", app.ui.status);
    let sent = sent.borrow();
    assert_eq!(sent.len(), 1);
    assert_eq!(sent[0].0, 0, "the options do not ride with the job");
    assert!(sent[0].1 > 0, "the PostScript is the job");
}

/// A PostScript job says that the queue's driver settings were dropped, rather than dropping them
/// silently.
#[test]
fn a_postscript_job_notes_that_driver_settings_do_not_apply() {
    let (mut app, sends) = transparency_app_kept(Some(Some(true)), Some(true), true);
    print_and_wait(&mut app);
    assert_eq!(sends.lock().unwrap().len(), 1);
    assert!(app.ui.status.contains("do not apply"), "the note reaches the status: {}", app.ui.status);
}

/// With Send as PostScript off, a PostScript queue gets the PDF through its driver.
#[test]
fn a_postscript_queue_gets_the_pdf_when_the_setting_is_off() {
    let (mut app, sends) = transparency_app(Some(Some(true)), Some(true));
    print_and_wait_off(&mut app);
    let sends = sends.lock().unwrap();
    assert_eq!(sends.len(), 1);
    assert!(sends[0].1 > 0 && sends[0].2.is_empty(), "the PDF is the job");
    assert_eq!(app.ui.status, "Sent");
}

/// A cached PDF verdict sends the PDF and no PostScript.
#[test]
fn a_cached_pdf_verdict_sends_the_pdf() {
    let (mut app, sends) = transparency_app(Some(Some(false)), Some(false));
    print_and_wait(&mut app);
    let sends = sends.lock().unwrap();
    assert_eq!(sends.len(), 1);
    assert!(sends[0].1 > 0 && sends[0].2.is_empty(), "the PDF is the job");
    assert_eq!(app.ui.status, "Sent");
}

/// An unreadable cached verdict stops a PostScript job instead of printing a PDF that would cut
/// nothing.
#[test]
fn an_unreadable_cached_verdict_stops_the_job() {
    let (mut app, sends) = transparency_app(Some(None), None);
    print_and_wait(&mut app);
    assert!(sends.lock().unwrap().is_empty(), "nothing was sent");
    assert!(app.ui.status.contains("could not be read"), "{}", app.ui.status);
}

/// A queue with no verdict is decided on the worker: the PostScript copy it chooses is sent.
#[test]
fn a_cold_queue_that_takes_postscript_sends_the_postscript_copy() {
    let (mut app, sends) = transparency_app(None, Some(true));
    print_and_wait(&mut app);
    let sends = sends.lock().unwrap();
    assert_eq!(sends.len(), 1);
    assert!(sends[0].1 == 0 && !sends[0].2.is_empty(), "the worker chose the PostScript copy");
    assert!(app.ui.status.contains("transparency is flattened"), "{}", app.ui.status);
}

/// A queue with no verdict that reads PDFs sends the PDF copy the worker chose.
#[test]
fn a_cold_queue_that_reads_pdfs_sends_the_pdf_copy() {
    let (mut app, sends) = transparency_app(None, Some(false));
    print_and_wait(&mut app);
    let sends = sends.lock().unwrap();
    assert_eq!(sends.len(), 1);
    assert!(sends[0].1 > 0 && sends[0].2.is_empty(), "the worker chose the PDF copy");
    assert_eq!(app.ui.status, "Sent");
}

fn late_refusal_app() -> (VectorcraftApp, mpsc::Sender<()>) {
    struct LateRefusal {
        release: Arc<Mutex<mpsc::Receiver<()>>>,
        test_thread: std::thread::ThreadId,
    }
    impl PrintService for LateRefusal {
        fn printers(&mut self) -> Vec<Printer> {
            vec![Printer::new("Engraver")]
        }
        fn print(&mut self, _: &PrintJob) -> Result<String, String> {
            Err("UI thread must not submit".into())
        }
        fn scripts_may_print(&self) -> bool {
            true
        }
        fn shared_print(&self) -> Option<crate::print::SharedPrintFn> {
            let release = self.release.clone();
            let test_thread = self.test_thread;
            Some(Arc::new(move |job| {
                assert_ne!(std::thread::current().id(), test_thread, "print submission ran on the test thread");
                if job.title == "Script batch" {
                    return Err("the script printer is offline".into());
                }
                release.lock().unwrap().recv().unwrap();
                Err("the driver ended the job without spooling it".into())
            }))
        }
    }
    let (release, wait) = mpsc::channel();
    let services = Services {
        print: Some(Box::new(LateRefusal { release: Arc::new(Mutex::new(wait)), test_thread: std::thread::current().id() })),
        write_shared: Some(Arc::new(|_, _| Err("printing must not write a document".into()))),
        ..Default::default()
    };
    let mut app = VectorcraftApp::new(Session::new(), services);
    app.run("file.new", json!({ "width": 100, "height": 80 })).unwrap();
    (app, release)
}

/// A job the spooler refuses after another status line was shown still puts the refusal in the
/// status bar (#11326).
#[test]
fn desktop_print_refusal_after_another_status_line_still_reaches_the_status_bar() {
    let (mut app, release) = late_refusal_app();
    let pending = app.run("file.print", json!({ "printer": "Engraver" })).unwrap();
    assert_eq!(pending["background"], true);
    // A save shows its own line, with a warning, while the job waits on the driver.
    let saved = vec!["Saved Untitled-1".to_string(), "Gradient meshes were written as images".to_string()];
    crate::io::show_with_notes(&mut app, saved[0].clone(), saved.clone());
    release.send(()).unwrap();
    crate::background::wait_all(&mut app);
    assert!(app.background.jobs.is_empty());
    assert_eq!(app.ui.status, DESKTOP_REFUSAL);
    // The save's warning is still listed under the failure.
    let notes = app.ui.status_notes.as_ref().map(|(status, notes)| (status.as_str(), notes.clone()));
    assert_eq!(notes, Some((DESKTOP_REFUSAL, vec![DESKTOP_REFUSAL.to_string(), saved[0].clone(), saved[1].clone()])));
}

/// A refusal shown after a script's print failure keeps that failure in its hover notes, and a
/// later script batch that sends its jobs still takes it away.
#[test]
fn desktop_print_refusal_keeps_an_earlier_script_print_failure() {
    let (mut app, release) = late_refusal_app();
    let job = PreparedPrint { printer: "Engraver".into(), title: "Script batch".into(), pdf: Vec::new(), copies: 1, collate: true, sheets: 1 };
    crate::print::send_script_prints(&mut app, vec![job]).unwrap();
    crate::background::wait_all(&mut app);
    let script_failure = app.ui.status.clone();
    assert!(script_failure.contains("the script printer is offline"), "{script_failure}");

    let pending = app.run("file.print", json!({ "printer": "Engraver" })).unwrap();
    assert_eq!(pending["background"], true);
    app.status("The next command ran");
    release.send(()).unwrap();
    crate::background::wait_all(&mut app);
    assert_eq!(app.ui.status, DESKTOP_REFUSAL);
    assert_eq!(app.ui.status_notes, Some((DESKTOP_REFUSAL.to_string(), vec![DESKTOP_REFUSAL.to_string(), script_failure])));

    crate::print::send_script_prints(&mut app, Vec::new()).unwrap();
    crate::background::wait_all(&mut app);
    assert_eq!(app.ui.status, DESKTOP_REFUSAL);
    assert_eq!(app.ui.status_notes, Some((DESKTOP_REFUSAL.to_string(), vec![DESKTOP_REFUSAL.to_string()])));
}

/// An export queued behind a refused print fails while the refusal is shown: its error is listed
/// in the refusal's hover notes.
#[test]
fn desktop_print_refusal_keeps_the_failure_of_a_queued_export() {
    let (mut app, release) = late_refusal_app();
    app.services.write_shared = Some(Arc::new(|_, _| Err("the export disk is full".into())));
    let print = app.run("file.print", json!({ "printer": "Engraver" })).unwrap();
    assert_eq!(print["background"], true);
    let export = crate::io::export(&mut app, Some("svg"), Some("/out/job.svg".into()), &json!({})).unwrap();
    assert_eq!(export["background"], true);
    assert_eq!(app.ui.status, "Exporting job.svg…");
    let older_notes: Vec<_> = (1..=30).map(|i| format!("Earlier note {i}")).collect();
    app.ui.status_notes = Some((app.ui.status.clone(), older_notes.clone()));

    release.send(()).unwrap();
    crate::background::wait_all(&mut app);
    assert_eq!(app.ui.status, DESKTOP_REFUSAL);
    let (status, notes) = app.ui.status_notes.as_ref().expect("both failures are listed in the hover notes");
    assert_eq!(status, DESKTOP_REFUSAL);
    assert_eq!(notes.first().map(String::as_str), Some(DESKTOP_REFUSAL));
    assert!(notes.iter().any(|note| note.starts_with("Exporting job.svg failed: ") && note.contains("the export disk is full")), "{notes:?}");
    assert!(notes[1].starts_with("Exporting job.svg failed: ") && notes[1].contains("the export disk is full"), "{notes:?}");
    assert_eq!(notes[2..], older_notes);
}

#[test]
fn desktop_print_refusal_stays_in_successful_export_notes() {
    let (mut app, release) = late_refusal_app();
    app.services.write_shared = Some(Arc::new(|_, _| Ok(())));
    let print = app.run("file.print", json!({ "printer": "Engraver" })).unwrap();
    assert_eq!(print["background"], true);
    let export = crate::io::export(&mut app, Some("svg"), Some("/out/job.svg".into()), &json!({})).unwrap();
    assert_eq!(export["background"], true);
    assert_eq!(app.ui.status, "Exporting job.svg…");

    release.send(()).unwrap();
    crate::background::wait_until(&mut app, |app| app.ui.status == DESKTOP_REFUSAL);
    assert_eq!(app.ui.status, DESKTOP_REFUSAL);
    crate::background::wait_all(&mut app);

    assert_eq!(app.ui.status, "Exported /out/job.svg");
    assert_eq!(app.ui.status_notes, Some((app.ui.status.clone(), vec![app.ui.status.clone(), DESKTOP_REFUSAL.to_string()])));
}

#[test]
fn desktop_print_refusal_stays_with_successful_save_warnings() {
    let (mut app, release) = late_refusal_app();
    app.services.write_shared = Some(Arc::new(|_, _| Ok(())));
    let print = app.run("file.print", json!({ "printer": "Engraver" })).unwrap();
    assert_eq!(print["background"], true);
    let save = app.run("file.save", json!({ "path": "/out/job.svg", "compress": true })).unwrap();
    assert_eq!(save["background"], true);
    assert_eq!(app.ui.status, "Saving job.svg…");
    let warnings = crate::io::notes_of(&save);
    assert!(warnings.iter().any(|warning| warning.contains("`compress` was not used")), "{warnings:?}");

    release.send(()).unwrap();
    crate::background::wait_until(&mut app, |app| app.ui.status == DESKTOP_REFUSAL);
    assert_eq!(app.ui.status, DESKTOP_REFUSAL);
    crate::background::wait_all(&mut app);

    assert!(app.ui.status.starts_with("Saved /out/job.svg with "), "{}", app.ui.status);
    let (status, notes) = app.ui.status_notes.as_ref().expect("the refusal and save warnings are listed in the hover notes");
    assert_eq!(status, &app.ui.status);
    assert_eq!(notes.first(), Some(status));
    assert_eq!(notes.get(1).map(String::as_str), Some(DESKTOP_REFUSAL));
    assert_eq!(notes[2..], warnings);
}
