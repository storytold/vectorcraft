//! Print to a PostScript file through the app: the job is saved, never sent to the printer.

use std::cell::RefCell;
use std::rc::Rc;

use serde_json::json;
use vectorcraft_engine::Session;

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

/// A PostScript printer gets the engine's PostScript, named inks and all, not a rendered PDF.
#[test]
fn a_postscript_printer_gets_postscript_with_its_named_inks() {
    use std::sync::{Arc, Mutex};

    struct PsPrinter(Arc<Mutex<Option<Vec<u8>>>>);
    impl PrintService for PsPrinter {
        fn printers(&mut self) -> Vec<Printer> {
            vec![Printer::new("VersaWorks").is_default(true)]
        }
        fn print(&mut self, job: &PrintJob) -> Result<String, String> {
            assert!(job.pdf.is_empty(), "a PostScript job carries no PDF");
            *self.0.lock().unwrap() = Some(job.postscript.unwrap_or_default().to_vec());
            Ok("Sent".into())
        }
        fn uses_postscript(&mut self, printer: Option<&str>) -> Option<bool> {
            assert_eq!(printer, Some("VersaWorks"));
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
    let r = app.run("file.print", json!({"printer": "VersaWorks"})).unwrap();
    assert_eq!((r["format"].clone(), r["printed"].clone()), (json!("postscript"), json!(true)), "{r}");
    let ps = got.lock().unwrap().clone().expect("the PostScript job reached the printer");
    let text = String::from_utf8_lossy(&ps);
    assert!(text.starts_with("%!PS-Adobe-3.0\n"), "{text}");
    assert!(text.contains("CutContour"), "{text}");
    assert!(text.contains("/Separation"), "{text}");
    // An explicit format keeps its meaning: a bad one still reaches the engine's error path.
    assert!(app.run("file.print", json!({"printer": "VersaWorks", "format": "ps2"})).is_err());
}

/// A driver the spooler could not be asked about is not guessed at: the job stays unsent rather
/// than going out as a PDF that prints a `CutContour` line instead of cutting it.
#[test]
fn an_unreadable_driver_stops_the_job_instead_of_printing_a_pdf() {
    struct Unreadable(Rc<RefCell<usize>>);
    impl PrintService for Unreadable {
        fn printers(&mut self) -> Vec<Printer> {
            vec![Printer::new("VersaWorks").is_default(true)]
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
    let err = app.run("file.print", json!({"printer": "VersaWorks"})).unwrap_err();
    assert!(err.contains("VersaWorks"), "the error names the printer: {err}");
    assert_eq!(*sent.borrow(), 0, "the job did not go out as a PDF");
    // An explicit format is the caller's own answer, so it still prints that way.
    app.run("file.print", json!({"printer": "VersaWorks", "format": "pdf"})).unwrap();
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
    use std::sync::{Arc, Mutex, mpsc};
    struct AsyncPrinter {
        release: Arc<Mutex<mpsc::Receiver<()>>>,
        refused: bool,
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
            Some(Arc::new(move |job| {
                release.lock().unwrap().recv_timeout(std::time::Duration::from_secs(10)).unwrap();
                assert_eq!(job.printer, Some("Office Laser"));
                assert!(job.pdf.starts_with(b"%PDF-"));
                if refused { Err("queue refused this job".into()) } else { Ok("Sent to Office Laser".into()) }
            }))
        }
    }
    for refused in [false, true] {
        let (release, wait) = mpsc::channel();
        let services = Services {
            print: Some(Box::new(AsyncPrinter { release: Arc::new(Mutex::new(wait)), refused })),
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
