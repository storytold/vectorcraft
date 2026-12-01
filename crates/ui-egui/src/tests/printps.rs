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
    let r = app.run("file.print", json!({"printer": "Cutter"})).unwrap();
    assert_eq!((r["format"].clone(), r["printed"].clone()), (json!("postscript"), json!(true)), "{r}");
    let ps = got.lock().unwrap().clone().expect("the PostScript job reached the printer");
    let text = String::from_utf8_lossy(&ps);
    assert!(text.starts_with("%!PS-Adobe-3.0\n"), "{text}");
    assert!(text.contains("CutContour"), "{text}");
    assert!(text.contains("/Separation"), "{text}");
    // An explicit format keeps its meaning: a bad one still reaches the engine's error path.
    assert!(app.run("file.print", json!({"printer": "Cutter", "format": "ps2"})).is_err());
}

/// A driver the spooler could not be asked about is not guessed at: the job stays unsent rather
/// than going out as a PDF that prints a `CutContour` line instead of cutting it.
#[test]
fn an_unreadable_driver_stops_the_job_instead_of_printing_a_pdf() {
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
    let err = app.run("file.print", json!({"printer": "Cutter"})).unwrap_err();
    assert!(err.contains("Cutter"), "the error names the printer: {err}");
    assert_eq!(*sent.borrow(), 0, "the job did not go out as a PDF");
    // An explicit format is the caller's own answer, so it still prints that way.
    app.run("file.print", json!({"printer": "Cutter", "format": "pdf"})).unwrap();
    assert_eq!(*sent.borrow(), 1);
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
    let r = app.run("file.print", json!({"settings": {"copies": 1}})).unwrap();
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
        assert_eq!(pending["pages"], 1);
        assert!(pending["bytes"].as_u64().is_some_and(|bytes| bytes > 0));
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

/// What the desktop sent: the printer, the PDF's byte count, and the PostScript's (0 without).
type Sends = Arc<Mutex<Vec<(Option<String>, usize, usize)>>>;

/// A desktop service with a given verdict, so `file.print` takes the cached or the worker path
/// without a real spooler, and records what it was asked to send.
struct VerdictPrinter {
    cached: Option<Option<bool>>,
    verdict: Option<bool>,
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
    fn shared_print(&self) -> Option<crate::print::SharedPrintFn> {
        let sends = self.sends.clone();
        Some(Arc::new(move |job| {
            sends.lock().unwrap().push((job.printer.map(str::to_string), job.pdf.len(), job.postscript.map_or(0, <[u8]>::len)));
            Ok("Sent".into())
        }))
    }
}

/// A document with transparency, so a PostScript composition has a note to keep.
fn transparency_app(cached: Option<Option<bool>>, verdict: Option<bool>) -> (VectorcraftApp, Sends) {
    let sends: Sends = Arc::default();
    let services = Services {
        print: Some(Box::new(VerdictPrinter { cached, verdict, sends: sends.clone() })),
        write_shared: Some(Arc::new(|_, _| Err("printing must not write a document".into()))),
        ..Default::default()
    };
    let mut app = VectorcraftApp::new(Session::new(), services);
    app.run("file.new", json!({ "width": 100, "height": 80 })).unwrap();
    app.run("shape.rectangle", json!({ "x": 10, "y": 10, "width": 50, "height": 30 })).unwrap();
    app.run("object.setProps", json!({ "opacity": 50 })).unwrap();
    (app, sends)
}

fn print_and_wait(app: &mut VectorcraftApp) {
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
    assert!(sends[0].2 > 0, "the PostScript is the job");
    assert!(app.ui.status.contains("transparency is flattened"), "the note reaches the status: {}", app.ui.status);
}

/// A cached PDF verdict sends the PDF and no PostScript.
#[test]
fn a_cached_pdf_verdict_sends_the_pdf() {
    let (mut app, sends) = transparency_app(Some(Some(false)), Some(false));
    print_and_wait(&mut app);
    let sends = sends.lock().unwrap();
    assert_eq!(sends.len(), 1);
    assert!(sends[0].1 > 0 && sends[0].2 == 0, "the PDF is the job: {sends:?}");
    assert_eq!(app.ui.status, "Sent");
}

/// An unreadable cached verdict stops the job instead of printing a PDF that would cut nothing.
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
    assert!(sends[0].1 == 0 && sends[0].2 > 0, "the worker chose the PostScript copy: {sends:?}");
    assert!(app.ui.status.contains("transparency is flattened"), "{}", app.ui.status);
}

/// A queue with no verdict that reads PDFs sends the PDF copy the worker chose.
#[test]
fn a_cold_queue_that_reads_pdfs_sends_the_pdf_copy() {
    let (mut app, sends) = transparency_app(None, Some(false));
    print_and_wait(&mut app);
    let sends = sends.lock().unwrap();
    assert_eq!(sends.len(), 1);
    assert!(sends[0].1 > 0 && sends[0].2 == 0, "the worker chose the PDF copy: {sends:?}");
    assert_eq!(app.ui.status, "Sent");
}

const DESKTOP_REFUSAL: &str = "Printing Untitled-1 failed: the driver ended the job without spooling it";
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
