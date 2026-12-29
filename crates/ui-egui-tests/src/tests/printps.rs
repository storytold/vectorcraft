//! Print to a PostScript file through the app: the job is saved, never sent to the printer.

use std::cell::RefCell;
use std::rc::Rc;
use std::sync::{Arc, Mutex, mpsc};

use serde_json::{Value, json};
use vectorcraft_engine::Session;

use crate::print::{PrintJob, PrintService, Printer};
use crate::{Services, VectorcraftApp};

include!("../../../ui-egui/src/tests/support/tests/printps.rs");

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
