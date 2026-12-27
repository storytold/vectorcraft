//! Print to a PostScript file through the app: the job is saved, never sent to the printer.

use std::sync::{Arc, Mutex, mpsc};

use serde_json::json;
use vectorcraft_engine::Session;
use vectorcraft_engine::script::printing::PreparedPrint;

use crate::print::{PrintJob, PrintService, Printer};
use crate::{Services, VectorcraftApp};

include!("../tests/support/tests/printps.rs");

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
