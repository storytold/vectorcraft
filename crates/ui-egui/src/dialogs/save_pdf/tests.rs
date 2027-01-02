use std::cell::RefCell;
use std::rc::Rc;

use serde_json::{Value, json};
use vectorcraft_engine::Session;

use super::super::tests_export::save_panel;
use super::*;
use crate::Services;
use craft::ui::dialog::{DialogHost, DialogId, HeldOk};
use craft::ui::patterns::form_dialogs::{DialogFields, HostedParamDialog, HostedPdfExport, ParamDialog, PdfExportWords};

include!("../../tests/support/dialogs/save_pdf/tests.rs");

/// Pump frames until the Summary's check ends, waiting for a replacement if a check was canceled. When fonts or a color
/// profile change before a check ends, its result is dropped and no check runs: the next frame starts another for a
/// pending Save Summary… or a shown Summary, as the repaint that the drop requests does in the app.
fn settle(app: &mut VectorcraftApp) {
    pump(app);
    for _ in 0..SETTLE_FRAMES {
        let showing = dialog_id(app, true).is_some() && fget(app, "section") == json!("summary");
        let Some(open) = app.save_pdf.as_mut() else { return };
        if let Some(checking) = open.checking.take() {
            let result = checking.result.recv().expect("the worker returns a result");
            if !checking.cancel.is_cancelled() {
                open.checked = Some((checking.key, checking.scope.clone(), result));
            }
        } else if open.save_summary_for.is_some() || (showing && open.checked.is_none() && open.stopped.is_none()) {
            // A check dropped while it encoded ends before the next one starts.
            app.pdf_checks_settling.settled(true);
        } else {
            return;
        }
        pump(app);
    }
    panic!("the Summary's check did not end within {SETTLE_FRAMES} frames");
}

/// How many frames [`settle`] pumps before it gives up on the check ending.
const SETTLE_FRAMES: usize = 100;

/// Press Save Summary… once the shown Summary's check has ended, and let the press write. The scan of the installed fonts
/// starts another check when it ends, so it ends first.
fn press_save_summary(app: &mut VectorcraftApp) {
    let _ = vectorcraft_text::FontDb::global().catalog().families();
    settle(app);
    press(app, "Save Summary…");
    settle(app);
}

/// Where the last frame drew the control named `name`.
fn control_rect(app: &mut VectorcraftApp, name: &str) -> egui::Rect {
    let ctx = app.ui_ctx.clone().expect("a UI context");
    let (find, _) = craft::automation::ControlRequest::new("ui.find", json!({"name": name}));
    let craft::automation::Reply::Done(r) = crate::control::handle(app, &ctx, &find) else { panic!("ui.find {name} answered later") };
    assert_eq!(r["ok"], true, "ui.find {name}: {r}");
    let [x, y, width, height]: [f32; 4] = serde_json::from_value(r["result"]["rect"].clone()).expect("a rect");
    egui::Rect::from_min_size(egui::pos2(x, y), egui::vec2(width, height))
}

/// The flattener options the pending save carries, as JSON.
fn job_flattener(app: &VectorcraftApp) -> Option<Value> {
    let job = app.save_pdf.as_ref().and_then(|o| o.job.as_ref()).expect("a pending save");
    job.flattener.as_ref().map(|o| serde_json::to_value(o).unwrap())
}

/// `ui.pdfSummary.save` right after another flattener preset is chosen, with no frame between, drops the Custom…
/// options as the dialog's own frame does, and writes what it writes after a frame.
#[test]
fn save_summary_drops_custom_options_when_another_preset_is_chosen() {
    let summary_after = |frame: bool| {
        let (mut app, written) = app();
        transparent_overlap(&mut app);
        open_advanced(&mut app, json!({"compatibility": "1.3"}));
        let child = open_custom(&mut app);
        set_at(&app, child, "balance", json!(0)).unwrap();
        confirm_id(&mut app, child);
        assert!(job_flattener(&app).is_some(), "Custom… options are set");
        set_field(&app, "flattenerPreset", json!("Low Resolution"));
        if frame {
            pump(&mut app);
        }
        let text = save_summary_to(&mut app, &written, "/tmp/preset.txt");
        assert_eq!(job_flattener(&app), None, "choosing a preset drops the Custom… options (frame: {frame})");
        text
    };
    assert_eq!(summary_after(false), summary_after(true), "the same Summary with or without a frame between");
}

/// A Custom… option set through `ui.dialog.set` right after another flattener preset is chosen, with no frame
/// between, goes over the newly chosen preset and stays after the next frame.
#[test]
fn a_custom_option_set_after_another_preset_goes_over_that_preset() {
    let (mut app, _) = app();
    transparent_overlap(&mut app);
    open_advanced(&mut app, json!({"compatibility": "1.3"}));
    dialog_set(&mut app, "flattener.lineArtPpi", json!(600));
    pump(&mut app);
    set_field(&app, "flattenerPreset", json!("Low Resolution"));
    dialog_set(&mut app, "flattener.gradientPpi", json!(200));
    pump(&mut app);
    let options = job_flattener(&app).expect("the option set after the preset change stays");
    let mut expected = FlattenOptions::preset("Low Resolution").unwrap();
    assert_ne!(expected.line_art_ppi, 600.0, "Low Resolution's line art resolution differs from the dropped option");
    expected.gradient_ppi = 200.0;
    assert_eq!(options, serde_json::to_value(expected).unwrap(), "the custom option goes over Low Resolution's options");
}

/// Save PDF opened with Custom… options drops them when another flattener preset is chosen before its first frame.
#[test]
fn a_preset_chosen_before_the_first_frame_drops_the_options_given() {
    let (mut app, written) = app();
    app.run("ui.savePdfDialog", json!({"compatibility": "1.3", "flattener": {"lineArtPpi": 600}})).unwrap();
    assert!(job_flattener(&app).is_some(), "opened with Custom… options");
    set_field(&app, "flattenerPreset", json!("Low Resolution"));
    save_summary_to(&mut app, &written, "/tmp/first.txt");
    assert_eq!(job_flattener(&app), None, "choosing a preset drops the Custom… options");
}

/// The first frame drops the opening Custom… options when another flattener preset was chosen before it.
#[test]
fn the_first_frame_drops_the_options_given_when_another_preset_is_chosen() {
    let (mut app, _) = app();
    app.run("ui.savePdfDialog", json!({"compatibility": "1.3", "flattener": {"lineArtPpi": 600}})).unwrap();
    assert!(job_flattener(&app).is_some(), "opened with Custom… options");
    set_field(&app, "flattenerPreset", json!("Low Resolution"));
    pump(&mut app);
    assert_eq!(job_flattener(&app), None, "choosing a preset drops the Custom… options on the first frame");
}

/// The Summary section's Save Summary… button: the save panel suggests `<document> PDF
/// Summary.txt`, the file holds the text the dialog shows, and the dialog stays open. A canceled
/// panel writes nothing; a failed write is told over the dialog, which shows again when the
/// message closes. The web downloads the file under the suggested name.
#[test]
fn the_save_summary_button_writes_the_summary() {
    if !crate::testing::in_own_process("dialogs::save_pdf::tests::the_save_summary_button_writes_the_summary") {
        return;
    }
    let (mut app, written) = app();
    let suggested: Rc<RefCell<Vec<String>>> = Rc::default();
    let s = suggested.clone();
    save_panel(&mut app, move |pick| {
        let name = pick.file_name.clone().unwrap_or_default();
        s.borrow_mut().push(name.clone());
        Some(format!("/tmp/{name}"))
    });
    std::sync::Arc::make_mut(&mut app.session.doc_mut().unwrap().doc).title = "project.v2".into();
    app.run("file.export.pdf", json!({})).unwrap();
    let untouched = line_count(&summary(&app));
    set_field(&app, "thumbnails", json!(true));
    // The button is in the Summary section, which the user opens first.
    set_field(&app, "section", json!("summary"));
    press_save_summary(&mut app);
    let name = "project.v2 PDF Summary.txt".to_string();
    assert_eq!(suggested.borrow()[..], *std::slice::from_ref(&name));
    {
        let w = written.borrow();
        assert_eq!(w.len(), 1, "written once");
        assert_eq!(w[0].0, format!("/tmp/{name}"));
        assert!(line_count(&String::from_utf8(w[0].1.clone()).unwrap()) > untouched);
    }
    assert!(is_open(&app), "the dialog stays open");
    // Canceled: nothing written, no status, the dialog stays.
    save_panel(&mut app, |_| None);
    app.ui.status.clear();
    press_save_summary(&mut app);
    assert_eq!(written.borrow().len(), 1, "a canceled panel writes nothing");
    assert!(app.ui.status.is_empty(), "{}", app.ui.status);
    assert!(is_open(&app));
    // A failed write: a message over the dialog.
    save_panel(&mut app, |pick| Some(format!("/tmp/{}", pick.file_name.as_deref().unwrap_or_default())));
    app.services.write = Some(Box::new(|_: &str, _: &[u8]| Err("disk full".into())));
    press_save_summary(&mut app);
    let open = open_dialogs(&app);
    assert_eq!(open.len(), 2, "{open:?}");
    assert!(open[0].1 == PDF_KEY && open[1].1 != PDF_KEY, "the message is above Save PDF: {open:?}");
    cancel_id(&mut app, open[1].0);
    assert_eq!(open_dialogs(&app).len(), 1, "Save PDF shows again");
    // The web downloads it under the suggested name.
    let downloads: Log = Log::default();
    let dl = downloads.clone();
    app.services.download = Some(Box::new(move |n: &str, b: &[u8]| {
        dl.borrow_mut().push((n.to_string(), b.to_vec()));
        Ok(())
    }));
    press_save_summary(&mut app);
    let d = downloads.borrow();
    assert_eq!(d.len(), 1);
    assert_eq!(d[0].0, name);
    assert!(line_count(&String::from_utf8(d[0].1.clone()).unwrap()) > untouched);
}

/// Record the files handed to the system's viewer, without opening another app.
fn record_pdf_viewer(app: &mut VectorcraftApp) -> Rc<RefCell<Vec<String>>> {
    let opened = Rc::new(RefCell::new(Vec::new()));
    let seen = opened.clone();
    app.services.open_file = Some(Box::new(move |path| {
        seen.borrow_mut().push(path.to_owned());
        Ok(())
    }));
    opened
}

#[test]
fn confirm_runs_export_pdf_with_the_dialog_options() {
    let (mut app, written) = app();
    let opened = record_pdf_viewer(&mut app);
    app.run("ui.savePdfDialog", json!({"path": "/tmp/out.pdf", "compatibility": "1.5"})).unwrap();
    set_field(&app, "artboards", json!("range"));
    set_field(&app, "range", json!("1,3"));
    set_field(&app, "compression.compressText", json!(false));
    set_field(&app, "viewAfterSaving", json!(true));
    confirm(&mut app);
    assert!(!is_open(&app), "closes after saving");
    let w = written.borrow();
    assert_eq!(w.len(), 1);
    assert_eq!(w[0].0, "/tmp/out.pdf");
    assert!(w[0].1.starts_with(b"%PDF-1.5"), "compatibility reaches the writer");
    assert_eq!(vectorcraft_pdf::import(&w[0].1).unwrap().artboards.len(), 2, "range 1,3");
    assert!(!String::from_utf8_lossy(&w[0].1).contains("/FlateDecode"), "uncompressed content");
    assert_eq!(*opened.borrow(), [std::path::absolute(&w[0].0).unwrap().to_string_lossy().into_owned()]);
    assert!(app.pending_url.is_none(), "the written PDF does not go to the browser");
    assert!(app.ui.status.starts_with("Saved /tmp/out.pdf"), "{}", app.ui.status);
}

/// If opening a saved PDF with its system viewer fails, try the browser instead.
#[test]
fn a_failed_system_pdf_viewer_falls_back_to_the_file_url() {
    let (mut app, written) = app();
    let opened = Rc::new(RefCell::new(Vec::new()));
    let seen = opened.clone();
    app.services.open_file = Some(Box::new(move |path| {
        seen.borrow_mut().push(path.to_owned());
        Err("no system viewer available".into())
    }));
    let path = "/tmp/a proof (100%).pdf";
    app.run("ui.savePdfDialog", json!({"path": path})).unwrap();
    set_field(&app, "viewAfterSaving", json!(true));
    confirm(&mut app);
    assert!(!is_open(&app), "the PDF was saved");
    let w = written.borrow();
    assert_eq!(w.len(), 1);
    assert_eq!(w[0].0, path);
    assert!(w[0].1.starts_with(b"%PDF"));
    assert_eq!(*opened.borrow(), [std::path::absolute(path).unwrap().to_string_lossy().into_owned()]);
    let url = app.pending_url.as_deref().expect("the browser is the fallback viewer");
    assert!(url.starts_with("file:///") && url.ends_with("/tmp/a%20proof%20%28100%25%29.pdf"), "{url}");
}

/// The browser opens a PDF that no viewer takes. The status bar keeps the warnings of the save, and shows the URL when there
/// are none.
#[test]
fn a_pdf_that_opens_in_the_browser_keeps_the_warnings_of_its_save() {
    let warning = "Some artwork was rasterized".to_owned();
    for warnings in [vec![warning], vec![]] {
        let (mut app, _) = app();
        app.services.open_file = Some(Box::new(|_| Err("no system viewer available".into())));
        let saved = json!({"path": "/tmp/proof.pdf", "format": "pdf", "warnings": warnings});
        crate::io::save::report_saved(&mut app, "/tmp/proof.pdf", &saved);
        let message = app.ui.status.clone();
        crate::io::save::view_written(&mut app, &saved);
        let url = app.pending_url.clone().expect("the browser opens the PDF");
        assert!(url.ends_with("/tmp/proof.pdf"), "{url}");
        if warnings.is_empty() {
            assert_eq!(app.ui.status, format!("Opened {url}"));
        } else {
            assert_eq!(app.ui.status, message);
            assert_eq!(app.ui.status_notes, Some((message, warnings)));
        }
    }
}

/// A system viewer that takes every file. Returns the files it got, which are numbered from 1, and the sender of what
/// becomes of them.
fn viewer_that_reports(app: &mut VectorcraftApp) -> (Rc<RefCell<Vec<String>>>, std::sync::mpsc::Sender<crate::LaunchEnd>) {
    let (end, ended) = std::sync::mpsc::channel();
    let count = std::sync::Arc::new(std::sync::atomic::AtomicU64::new(0));
    app.services.launches = Some(crate::Launches { count: count.clone(), ended });
    let opened = Rc::new(RefCell::new(Vec::new()));
    let seen = opened.clone();
    app.services.open_file = Some(Box::new(move |path| {
        count.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        seen.borrow_mut().push(path.to_owned());
        Ok(())
    }));
    (opened, end)
}

/// Saves the PDF `/tmp/<name>.pdf` with View PDF after Saving.
fn save_to_view(app: &mut VectorcraftApp, name: &str) {
    app.run("ui.savePdfDialog", json!({"path": format!("/tmp/{name}.pdf")})).unwrap();
    set_field(app, "viewAfterSaving", json!(true));
    confirm(app);
}

/// A PDF that the system's viewer took and then could not open goes to the browser. An error belongs to the file it is
/// reported for, also when the same file was handed to the system again since.
#[test]
fn a_pdf_whose_viewer_fails_later_goes_to_the_browser() {
    let (mut app, _) = app();
    let (opened, end) = viewer_that_reports(&mut app);
    let browsed = Rc::new(RefCell::new(Vec::new()));
    let seen = browsed.clone();
    app.services.open_file_url = Some(Box::new(move |url| {
        seen.borrow_mut().push(url.to_owned());
        Ok(())
    }));
    for name in ["one", "two", "one"] {
        save_to_view(&mut app, name);
    }
    let one = opened.borrow()[0].clone();
    crate::io::open_original(&mut app, "links.editOriginal", &one).unwrap();
    assert_eq!(opened.borrow().len(), 4, "three PDFs to view, and Edit Original for the first of them");
    let error = |name: &str| format!("can't open {name}.pdf: the system could not open it");
    let report = |app: &mut VectorcraftApp, ends: [(u64, Option<String>); 2]| {
        for (launch, error) in ends {
            end.send(crate::LaunchEnd { launch, error }).unwrap();
        }
        app.report_launches();
        browsed.take()
    };
    assert!(report(&mut app, [(4, Some(error("one"))), (3, None)]).is_empty());
    assert_eq!(app.ui.status, error("one"));

    let path = "/tmp/one.pdf";
    let warnings = ["Some artwork was rasterized", "Some fonts were left out"];
    crate::io::save::report_saved(&mut app, path, &json!({"warnings": warnings}));
    let status = app.ui.status.clone();
    let urls = report(&mut app, [(2, Some(error("two"))), (1, Some(error("one")))]);
    assert_eq!(urls.len(), 2, "{urls:?}");
    for (url, name) in urls.iter().zip(["two", "one"]) {
        assert!(url.starts_with("file:///") && url.ends_with(&format!("/tmp/{name}.pdf")), "{url}");
    }
    assert_eq!(app.ui.status, status);
    assert_eq!(app.ui.status_notes, Some((status, warnings.map(str::to_owned).to_vec())));
    assert_eq!(app.launch_failed.len(), 0, "nothing waits for a file that the system is done with");
}

/// The status bar shows all errors that come before the same frame. For a PDF whose viewer failed it shows the error of the
/// browser that failed too, and the error of the viewer when the host has no browser.
#[test]
fn a_browser_that_fails_after_the_viewer_is_shown_with_the_other_errors() {
    for browser in [true, false] {
        let (mut app, _) = app();
        let (_, end) = viewer_that_reports(&mut app);
        if browser {
            app.services.open_file_url = Some(Box::new(|url| Err(format!("can't open {url}: no browser"))));
        }
        save_to_view(&mut app, "late");
        app.status("Ready");
        let viewer = "can't open late.pdf: the system could not open it";
        let other = "can't show /tmp/Poster.psd: it was not found";
        for (launch, error) in [(1, viewer), (2, other)] {
            end.send(crate::LaunchEnd { launch, error: Some(error.to_owned()) }).unwrap();
        }
        app.report_launches();
        assert!(app.pending_url.is_none());
        let (status, errors) = app.ui.status_notes.as_ref().expect("the status bar lists the errors");
        assert_eq!(errors.len(), 2, "{errors:?}");
        if browser {
            assert!(errors[0].starts_with("can't open file:///") && errors[0].ends_with("/tmp/late.pdf: no browser"), "{errors:?}");
        } else {
            assert_eq!(errors[0], viewer);
        }
        assert_eq!(errors[1], other);
        assert_eq!(*status, format!("{} (+1)", errors[0]));
        assert_eq!(app.ui.status, *status);
    }
}

/// A save that goes on after a question opens its file when that is a PDF. The option means nothing for another format.
#[test]
fn a_confirmed_save_opens_only_a_pdf() {
    for (path, viewed) in [("/tmp/proof.pdf", 1), ("/tmp/proof.svg", 0)] {
        let (mut app, written) = app();
        let opened = record_pdf_viewer(&mut app);
        let then = crate::dialogs::confirm::run_again("file.saveCopy", json!({"path": path, "options": {"viewAfterSaving": true}}));
        then(&mut app).unwrap();
        crate::background::wait_all(&mut app);
        assert_eq!(written.borrow().first().map(|(path, _)| path.as_str()), Some(path));
        assert_eq!(opened.borrow().len(), viewed, "{path}");
        assert_eq!(app.pending_url, None, "{path}");
    }
}

/// Opened for a page of the art's bounds (Export As with Use Artboards off), the dialog has no
/// artboard choice, and OK writes one page of the art's bounds with its options, a saved preset
/// and View PDF after Saving included.
#[test]
fn a_page_of_the_arts_bounds_has_no_artboards_section_and_takes_the_options() {
    let (mut app, written) = app();
    let opened = record_pdf_viewer(&mut app);
    app.run("pdf.preset.save", json!({"name": "Mine", "compatibility": "1.5"})).unwrap();
    app.run("ui.savePdfDialog", json!({"path": "/tmp/artboards.pdf"})).unwrap();
    assert_eq!(fget(&app, "artboards"), "all");
    cancel(&mut app);
    app.run("ui.savePdfDialog", json!({"path": "/tmp/art.pdf", "preset": "Mine", "useArtboards": false})).unwrap();
    assert_eq!(fget(&app, "artboards"), "artBounds");
    set_field(&app, "viewAfterSaving", json!(true));
    confirm(&mut app);
    assert!(!is_open(&app), "closes after saving");
    let w = written.borrow();
    assert_eq!(w.len(), 1);
    assert_eq!(w[0].0, "/tmp/art.pdf");
    assert!(w[0].1.starts_with(b"%PDF-1.5"), "the saved preset reaches the writer");
    let pdf = vectorcraft_pdf::import(&w[0].1).unwrap();
    assert_eq!(pdf.artboards.len(), 1);
    let size = pdf.artboards[0].rect.size();
    assert!((50.0..52.0).contains(&size.width) && (40.0..42.0).contains(&size.height), "the rectangle's bounds with its stroke: {size:?}");
    assert_eq!(*opened.borrow(), [std::path::absolute(&w[0].0).unwrap().to_string_lossy().into_owned()]);
    assert!(app.pending_url.is_none(), "the written PDF does not go to the browser");
}

impl HeldJobs {
    /// Drop the jobs held so far without running them, as a worker that dies before it answers.
    fn drop_all(&self) {
        self.0.lock().unwrap().clear();
    }
}

/// Opening Summary checks the document on a worker: the frame that opens it writes no PDF page on the UI
/// thread and lists the check as running. A check started for fields changed since is canceled, the check of
/// the fields now set starts only once it has ended, and the Summary shows that check. Save Summary… pressed
/// while a check runs writes the file when it ends, with its warnings; it writes nothing when the fields
/// change first or when the check gives no result.
#[test]
fn opening_summary_does_not_encode_pdf_pages_on_the_ui_thread() {
    if !crate::testing::in_own_process("dialogs::save_pdf::tests::opening_summary_does_not_encode_pdf_pages_on_the_ui_thread") {
        return;
    }
    let (mut app, written) = app();
    app.run("transparency.set", json!({"opacity": 50})).unwrap();
    let jobs = holding_jobs(&mut app);
    save_panel(&mut app, |pick| Some(format!("/tmp/{}", pick.file_name.as_deref().unwrap_or_default())));
    app.run("ui.savePdfDialog", json!({"path": "/tmp/out.pdf", "compatibility": "1.3"})).unwrap();

    set_field(&app, "section", json!("summary"));
    assert_eq!(pages_on_this_thread(&mut app, pump), 0, "opening Summary writes no page on the UI thread");
    let text = summary(&app);
    assert!(text.contains(CHECKING) && !text.contains("1200"), "the check runs: {text}");
    assert_eq!(jobs.count(), 1, "one check started");

    // Fields changed while the check runs: that check is canceled, and the one of the new fields waits for it to end.
    set_field(&app, "section", json!("advanced"));
    dialog_set(&mut app, "flattener.lineArtPpi", json!(600));
    set_field(&app, "section", json!("summary"));
    assert_eq!(pages_on_this_thread(&mut app, pump), 0);
    assert_eq!(jobs.count(), 1, "no second check starts while the first runs");
    assert!(summary(&app).contains(CHECKING));
    jobs.run_all();
    pump(&mut app);
    assert_eq!(jobs.count(), 1, "the check of the new fields starts once the first has ended");
    assert!(pages_on_this_thread(&mut app, |_| jobs.run_all()) > 0, "the observer sees an inline check with its own cancellation scope");
    pump(&mut app);
    let text = summary(&app);
    assert!(text.contains("600") && !text.contains("1200") && !text.contains(CHECKING), "the check of the fields now set: {text}");

    // Save Summary… while a check runs, then a field changes: the request is dropped with that check.
    set_field(&app, "thumbnails", json!(true));
    press(&mut app, "Save Summary…");
    assert_eq!(jobs.count(), 1);
    set_field(&app, "thumbnails", json!(false));
    for _ in 0..2 {
        pump(&mut app);
        jobs.run_all();
    }
    pump(&mut app);
    assert!(!summary(&app).contains(CHECKING));
    assert!(written.borrow().is_empty(), "a Summary pressed for other fields is not written");

    // A check that gives no result refuses the write and says why.
    set_field(&app, "thumbnails", json!(true));
    app.ui.status.clear();
    press(&mut app, "Save Summary…");
    assert_eq!(jobs.count(), 1);
    jobs.drop_all();
    pump(&mut app);
    assert!(written.borrow().is_empty(), "nothing is written without a check");
    assert!(app.ui.status.contains(CHECK_STOPPED), "{}", app.ui.status);

    // Save Summary… while a check runs: nothing is written until it ends.
    dialog_set(&mut app, "flattener.lineArtPpi", json!(500));
    assert_eq!(pages_on_this_thread(&mut app, |app| press(app, "Save Summary…")), 0, "Save Summary… writes no page on the UI thread");
    assert!(written.borrow().is_empty(), "the Summary waits for the check");
    assert_eq!(jobs.count(), 1);
    jobs.run_all();
    pump(&mut app);
    let w = written.borrow();
    assert_eq!(w.len(), 1, "written once the check ends");
    let saved = String::from_utf8(w[0].1.clone()).unwrap();
    assert!(saved.contains("500") && !saved.contains(CHECKING), "{saved}");
}

#[test]
fn a_summary_check_is_canceled_when_the_source_drawing_is_left() {
    if !crate::testing::in_own_process("dialogs::save_pdf::tests::a_summary_check_is_canceled_when_the_source_drawing_is_left") {
        return;
    }
    let (mut app, written) = app();
    let jobs = holding_jobs(&mut app);
    save_panel(&mut app, |_| Some("/tmp/returned-summary.txt".into()));
    app.run("ui.savePdfDialog", json!({})).unwrap();
    set_field(&app, "section", json!("summary"));
    press(&mut app, "Save Summary…");
    app.run("document.activate", json!({"index": 0})).unwrap();
    let token = app.save_pdf.as_ref().unwrap().checking.as_ref().unwrap().cancel.clone();
    assert!(!token.is_cancelled(), "reactivating the same drawing keeps the check");

    app.run("file.new", json!({})).unwrap();
    pump(&mut app);
    assert!(token.is_cancelled(), "leaving the source cancels its check");
    assert!(summary(&app).contains("original drawing"));
    assert_eq!(jobs.count(), 1);
    assert!(app.save_pdf.as_ref().unwrap().checking.is_some(), "retain the canceled worker");
    confirm(&mut app);
    assert!(is_open(&app), "OK is refused while the source drawing is unavailable");
    assert!(app.save_pdf.as_ref().unwrap().checking.is_some(), "retain the canceled worker after the refused OK");
    app.run("document.activate", json!({"index": 0})).unwrap();
    pump(&mut app);
    assert_eq!(jobs.count(), 1, "wait for the canceled worker to end");
    jobs.run_all();
    pump(&mut app);
    assert_eq!(jobs.count(), 1, "returning starts a fresh check");
    jobs.run_all();
    pump(&mut app);
    assert!(written.borrow().is_empty());
    press_save_summary(&mut app);
    assert_eq!(written.borrow().len(), 1);
}

/// Automation that activates another drawing and returns before the next frame, in two requests, in one batch or through
/// a batch that fails, cancels the check and a pending press, as a frame drawn in between does, in Save PDF and in the
/// preset editor. Requests that stay on the drawing keep the press.
#[test]
fn a_round_trip_to_another_drawing_between_frames_drops_the_check_and_the_press() {
    if !crate::testing::in_own_process("dialogs::save_pdf::tests::a_round_trip_to_another_drawing_between_frames_drops_the_check_and_the_press") {
        return;
    }
    let cases = [("ui.savePdfDialog", 1, false), ("ui.savePdfDialog", 0, true), ("ui.pdfPresetDialog", 1, false), ("ui.pdfPresetDialog", 0, true)];
    for ((dialog, other, writes), by) in cases.into_iter().flat_map(|case| ["requests", "batch", "failed batch"].map(|by| (case, by))) {
        let case = format!("{dialog}, drawing {other}, by {by}");
        let (mut app, written) = app();
        app.run("file.new", json!({})).unwrap();
        app.run("document.activate", json!({"index": 0})).unwrap();
        let jobs = holding_jobs(&mut app);
        save_panel(&mut app, |_| Some("/tmp/round-trip-summary.txt".into()));
        app.run(dialog, json!({})).unwrap();
        set_field(&app, "section", json!("summary"));
        press(&mut app, "Save Summary…");
        assert_eq!(jobs.count(), 1);
        let token = app.save_pdf.as_ref().unwrap().checking.as_ref().unwrap().cancel.clone();

        let ctx = app.ui_ctx.clone().expect("a UI context");
        // No document has index 9: the failed batch puts drawing 0 back.
        let failed = by == "failed batch";
        let switches = [other, if failed { 9 } else { 0 }].map(|index| json!({"command": "document.activate", "params": {"index": index}}));
        let requests = if by == "requests" { switches.to_vec() } else { vec![json!({"command": "command.batch", "params": {"commands": switches}})] };
        for request in requests {
            let (req, _) = craft::automation::ControlRequest::new("engine.execute", request);
            let craft::automation::Reply::Done(r) = crate::control::handle(&mut app, &ctx, &req) else { panic!("answered later") };
            assert_eq!(r["ok"], !failed, "{case}: {r}");
        }
        assert_eq!(app.session.active_index(), Some(0), "{case}");
        observe(&mut app);
        let retired = app.save_pdf.as_ref().unwrap().checking.as_ref().unwrap().retired;
        assert_eq!(retired, !writes, "{case}: ui.pdfSummary.save waits for the canceled check to end");
        assert_eq!(token.is_cancelled(), !writes, "{case}");
        pump(&mut app);
        assert_eq!(token.is_cancelled(), !writes || failed, "{case}: a failed batch puts the document back under a new revision");
        jobs.run_all();
        pump(&mut app);
        jobs.run_all();
        pump(&mut app);
        assert_eq!(written.borrow().len() == 1, writes, "{case}: {}", app.ui.status);
        assert!(app.save_pdf.as_ref().unwrap().save_summary_for.is_none(), "{case}");
        assert!(!summary(&app).contains(CHECKING), "{case}: the Summary shows a finished check");
    }
}

/// A dropped check refuses the pending save. Another press with the same fields checks again.
#[test]
fn save_summary_retries_a_dropped_check() {
    if !crate::testing::in_own_process("dialogs::save_pdf::tests::save_summary_retries_a_dropped_check") {
        return;
    }
    let (mut app, written) = app();
    let jobs = holding_jobs(&mut app);
    let path = "/tmp/retried-summary.txt";
    save_panel(&mut app, move |_| Some(path.into()));
    app.run("ui.savePdfDialog", json!({"path": "/tmp/out.pdf"})).unwrap();
    set_field(&app, "section", json!("summary"));
    press(&mut app, "Save Summary…");
    assert_eq!(jobs.count(), 1);
    let ctx = app.ui_ctx.clone().unwrap();
    // Drain the repaints already requested while the Summary was showing the check.
    for _ in 0..3 {
        ctx.run_ui(Default::default(), |_| {}).textures_delta.clear();
    }
    assert!(!ctx.has_requested_repaint());
    jobs.drop_all();
    assert!(ctx.has_requested_repaint(), "a discarded job wakes the idle dialog");
    pump(&mut app);
    assert!(app.ui.status.contains(CHECK_STOPPED), "{}", app.ui.status);
    pump(&mut app);
    assert_eq!(jobs.count(), 0, "showing the error does not start another check");
    assert!(summary(&app).contains(CHECK_STOPPED));
    assert!(written.borrow().is_empty());

    press(&mut app, "Save Summary…");
    assert_eq!(jobs.count(), 1, "pressing again retries the same fields");
    assert!(written.borrow().is_empty());
    jobs.run_all();
    pump(&mut app);
    assert_eq!(*written.borrow(), [(path.to_string(), summary(&app).into_bytes())]);
}

/// OK cancels the held Summary check before the PDF is written.
#[test]
fn confirming_save_pdf_cancels_the_summary_check_before_writing() {
    if !crate::testing::in_own_process("dialogs::save_pdf::tests::confirming_save_pdf_cancels_the_summary_check_before_writing") {
        return;
    }
    let (mut app, _) = app();
    let jobs = holding_jobs(&mut app);
    app.run("ui.savePdfDialog", json!({"path": "/tmp/out.pdf"})).unwrap();
    set_field(&app, "section", json!("summary"));
    pump(&mut app);
    assert_eq!(jobs.count(), 1);
    let token = app.save_pdf.as_ref().unwrap().checking.as_ref().unwrap().cancel.clone();
    let canceled_at_write = Rc::new(std::cell::Cell::new(None));
    let observed = canceled_at_write.clone();
    app.services.write = Some(Box::new(move |_: &str, _: &[u8]| {
        observed.set(Some(token.is_cancelled()));
        Ok(())
    }));

    confirm(&mut app);

    assert_eq!(canceled_at_write.get(), Some(true));
}

/// A save that fails leaves the dialog open with its check canceled: the next check starts only once that one ends.
#[test]
fn a_failed_save_pdf_waits_for_the_check_it_canceled() {
    if !crate::testing::in_own_process("dialogs::save_pdf::tests::a_failed_save_pdf_waits_for_the_check_it_canceled") {
        return;
    }
    let (mut app, _) = app();
    let jobs = holding_jobs(&mut app);
    app.services.write = Some(Box::new(|_: &str, _: &[u8]| Err("disk full".into())));
    app.run("ui.savePdfDialog", json!({"path": "/tmp/out.pdf"})).unwrap();
    set_field(&app, "section", json!("summary"));
    pump(&mut app);
    assert_eq!(jobs.count(), 1);
    let token = app.save_pdf.as_ref().unwrap().checking.as_ref().unwrap().cancel.clone();

    confirm(&mut app);
    assert!(is_open(&app), "the dialog stays open after the failed write");
    assert!(token.is_cancelled());
    for _ in 0..2 {
        pump(&mut app);
        assert_eq!(jobs.count(), 1, "no check starts while the canceled one is held");
    }
    jobs.run_all();
    pump(&mut app);
    assert_eq!(jobs.count(), 1, "the new check starts once the canceled one ends");
    jobs.run_all();
    pump(&mut app);
    assert!(!summary(&app).contains(CHECKING), "{}", summary(&app));
}

/// The command replaces a stale check even when its job is still held: it does not wait for that job, which
/// never runs until the test runs it, and the stale result that comes later leaves the replacement in place.
#[test]
fn save_summary_replaces_a_held_stale_check() {
    if !crate::testing::in_own_process("dialogs::save_pdf::tests::save_summary_replaces_a_held_stale_check") {
        return;
    }
    let (mut app, written) = app();
    app.run("transparency.set", json!({"opacity": 50})).unwrap();
    let host = app.host.as_ref().clone();
    let jobs = holding_jobs(&mut app);
    app.run("ui.savePdfDialog", json!({"path": "/tmp/out.pdf", "compatibility": "1.3"})).unwrap();
    set_field(&app, "section", json!("summary"));
    pump(&mut app);
    assert_eq!(jobs.count(), 1);
    let stale = app.save_pdf.as_ref().unwrap().checking.as_ref().unwrap().cancel.clone();
    dialog_set(&mut app, "flattener.lineArtPpi", json!(600));

    let ctx = app.ui_ctx.clone().unwrap();
    let host = host.install_scoped(&ctx);
    let text = save_summary_to(&mut app, &written, "/tmp/replacement-summary.txt");
    assert_eq!(jobs.count(), 1, "the command finished while the stale job was still held");
    drop(host);
    assert!(stale.is_cancelled());
    assert!(text.contains("600") && !text.contains("1200"), "{text}");
    jobs.run_all();
    pump(&mut app);
    assert_eq!(summary(&app), text, "the stale result leaves the replacement in place");
}

/// A check whose worker is in the encoder: it ends when the test drops the sender, with a result or without one.
fn encoding_check(app: &VectorcraftApp) -> (Checking, mpsc::Sender<Result<Vec<String>, String>>) {
    let (worker, result) = mpsc::channel();
    let checking = Checking {
        key: egui::Id::unique("a check of other fields"),
        scope: ScopeHandle::capture(),
        result,
        cancel: CancelToken::new(),
        retired: false,
        claimed: Arc::new(AtomicBool::new(true)),
        settling: app.pdf_checks_settling.clone(),
    };
    (checking, worker)
}

/// A check that Cancel drops while its worker is in the encoder holds the next dialog's check until it ends, with a
/// result or without one. The new dialog opens at once.
#[test]
fn a_reopened_summary_waits_for_a_check_the_closed_dialog_left_encoding() {
    if !crate::testing::in_own_process("dialogs::save_pdf::tests::a_reopened_summary_waits_for_a_check_the_closed_dialog_left_encoding") {
        return;
    }
    for sends in [true, false] {
        let (mut app, _) = app();
        let jobs = holding_jobs(&mut app);
        app.run("ui.savePdfDialog", json!({"path": "/tmp/out.pdf"})).unwrap();
        let (encoding, worker) = encoding_check(&app);
        app.save_pdf.as_mut().unwrap().checking = Some(encoding);
        cancel(&mut app);
        assert!(app.save_pdf.is_none(), "Cancel closed the dialog");

        app.run("ui.savePdfDialog", json!({"path": "/tmp/out.pdf"})).unwrap();
        assert!(is_open(&app), "the new dialog opens at once");
        set_field(&app, "section", json!("summary"));
        for _ in 0..2 {
            pump(&mut app);
            assert_eq!(jobs.count(), 0, "no check starts while the dropped one encodes (sends: {sends})");
        }
        if sends {
            worker.send(Ok(vec![])).unwrap();
        }
        drop(worker);
        pump(&mut app);
        assert_eq!(jobs.count(), 1, "the check starts once the dropped one ends (sends: {sends})");
    }
}

/// Runs each job at once and records whether the check in the encoder had ended when the job was spawned.
struct AfterEncoding {
    ended: Arc<AtomicBool>,
    spawned: std::sync::Mutex<Vec<bool>>,
}

impl craft::host::Jobs for AfterEncoding {
    fn spawn(&self, _: &str, job: Box<dyn FnOnce() + Send>) {
        self.spawned.lock().unwrap().push(self.ended.load(Ordering::Acquire));
        job();
    }
}

/// `ui.pdfSummary.save` replaces a stale check that is already in the encoder only once that check has ended.
#[test]
fn save_summary_waits_for_a_stale_check_already_encoding() {
    if !crate::testing::in_own_process("dialogs::save_pdf::tests::save_summary_waits_for_a_stale_check_already_encoding") {
        return;
    }
    let (mut app, written) = app();
    // Wait for the installed fonts scan, so it cannot make the command check twice.
    let _ = vectorcraft_text::FontDb::global().catalog().families();
    app.run("ui.savePdfDialog", json!({"path": "/tmp/out.pdf"})).unwrap();
    let jobs = Arc::new(AfterEncoding { ended: Arc::default(), spawned: Default::default() });
    app.host = Arc::new(craft::host::Host::builder(app.host.app().clone()).i18n(crate::i18n::shared()).jobs(jobs.clone()).build());
    let ctx = app.ui_ctx.clone().unwrap();
    let _host = app.host.as_ref().clone().install_scoped(&ctx);
    let (encoding, worker) = encoding_check(&app);
    let canceled = encoding.cancel.clone();
    app.save_pdf.as_mut().unwrap().checking = Some(encoding);
    let ended = jobs.ended.clone();
    // The worker leaves the encoder only after the command has canceled it.
    let encoder = std::thread::spawn(move || {
        while !canceled.is_cancelled() {
            std::thread::yield_now();
        }
        ended.store(true, Ordering::Release);
        drop(worker);
    });

    app.run(SAVE_SUMMARY, json!({"path": "/tmp/after-encoding-summary.txt"})).unwrap();

    encoder.join().unwrap();
    assert_eq!(app.pdf_checks_settling.0.lock().unwrap().len(), 0, "the command waited for the stale check's end");
    let spawned = jobs.spawned.lock().unwrap().clone();
    assert!(!spawned.is_empty() && spawned.iter().all(|&ended| ended), "the command's checks started after the stale one ended: {spawned:?}");
    assert_eq!(written.borrow().len(), 1);
}

/// A different comparison preset drops a pending press even when the export settings stay the same.
#[test]
fn a_pending_save_summary_is_dropped_when_the_comparison_preset_changes() {
    if !crate::testing::in_own_process("dialogs::save_pdf::tests::a_pending_save_summary_is_dropped_when_the_comparison_preset_changes") {
        return;
    }
    let (mut app, written) = app();
    app.run("pdf.preset.save", json!({"name": "Plain", "thumbnails": false})).unwrap();
    app.run("pdf.preset.save", json!({"name": "With Thumbnails", "thumbnails": true})).unwrap();
    let jobs = holding_jobs(&mut app);
    save_panel(&mut app, |_| Some("/tmp/changed-comparison-summary.txt".into()));
    app.run("ui.savePdfDialog", json!({"path": "/tmp/out.pdf", "preset": "Plain"})).unwrap();
    set_field(&app, "section", json!("summary"));
    let settings = with_pdf(&app, |d| d.settings().clone());
    press(&mut app, "Save Summary…");
    assert_eq!(jobs.count(), 1);
    assert!(app.save_pdf.as_ref().unwrap().save_summary_for.is_some());

    set_field(&app, "preset", json!("With Thumbnails"));
    set_field(&app, "thumbnails", json!(false));
    assert_eq!(fget(&app, "preset"), "With Thumbnails");
    assert_eq!(with_pdf(&app, |d| d.settings().clone()), settings);
    jobs.run_all();
    pump(&mut app);
    assert!(app.save_pdf.as_ref().unwrap().save_summary_for.is_none());
    assert_eq!(jobs.count(), 1, "the previous check is replaced for the changed fields");
    jobs.run_all();
    pump(&mut app);

    assert!(!summary(&app).contains(CHECKING));
    assert!(written.borrow().is_empty(), "a Summary pressed for another comparison preset is not written");
    assert_eq!(app.ui.status, "Save Summary was canceled because the document or an option changed. Press Save Summary… again to save it.");
}

/// A different artboard range drops a pending press even when the PDF settings stay the same.
#[test]
fn a_pending_save_summary_is_dropped_when_the_artboard_range_changes() {
    if !crate::testing::in_own_process("dialogs::save_pdf::tests::a_pending_save_summary_is_dropped_when_the_artboard_range_changes") {
        return;
    }
    let (mut app, written) = app();
    let jobs = holding_jobs(&mut app);
    save_panel(&mut app, |_| Some("/tmp/changed-range-summary.txt".into()));
    app.run("ui.savePdfDialog", json!({"path": "/tmp/out.pdf"})).unwrap();
    pump(&mut app);
    set_field(&app, "artboards", json!("range"));
    set_field(&app, "range", json!("1"));
    set_field(&app, "section", json!("summary"));
    // Lay out the section before the click looks for its button.
    pump(&mut app);
    let settings = with_pdf(&app, |d| d.settings().clone());
    assert_eq!((fget(&app, "artboards"), fget(&app, "range")), (json!("range"), json!("1")));
    press(&mut app, "Save Summary…");
    assert_eq!(jobs.count(), 1);
    assert!(app.save_pdf.as_ref().unwrap().save_summary_for.is_some());

    set_field(&app, "range", json!("2"));
    assert_eq!(with_pdf(&app, |d| d.settings().clone()), settings);
    jobs.run_all();
    pump(&mut app);
    assert!(app.save_pdf.as_ref().unwrap().save_summary_for.is_none());
    assert_eq!(jobs.count(), 1, "the previous check is replaced for the changed fields");
    jobs.run_all();
    pump(&mut app);

    assert!(!summary(&app).contains(CHECKING));
    assert!(written.borrow().is_empty(), "a Summary pressed for another artboard range is not written");
}

/// Editing a saved preset in place drops a pending press even when the dialog fields stay the same.
#[test]
fn a_pending_save_summary_is_dropped_when_a_saved_preset_changes() {
    if !crate::testing::in_own_process("dialogs::save_pdf::tests::a_pending_save_summary_is_dropped_when_a_saved_preset_changes") {
        return;
    }
    for (command, edit) in
        [("pdf.preset.save", json!({"name": "Mine", "thumbnails": true})), ("flattener.presets.save", json!({"name": "Mine", "lineArtPpi": 600}))]
    {
        let (mut app, written) = app();
        app.run("pdf.preset.save", json!({"name": "Mine", "thumbnails": false})).unwrap();
        app.run("flattener.presets.save", json!({"name": "Mine", "lineArtPpi": 1200})).unwrap();
        let jobs = holding_jobs(&mut app);
        save_panel(&mut app, |_| Some("/tmp/changed-preset-summary.txt".into()));
        app.run("ui.savePdfDialog", json!({"path": "/tmp/out.pdf", "preset": "Mine", "compatibility": "1.3", "flattenerPreset": "Mine"})).unwrap();
        set_field(&app, "section", json!("summary"));
        press(&mut app, "Save Summary…");
        assert_eq!(jobs.count(), 1);
        assert!(app.save_pdf.as_ref().unwrap().save_summary_for.is_some());

        app.run(command, edit).unwrap();
        jobs.run_all();
        pump(&mut app);
        assert_eq!(jobs.count(), 1, "the edited preset starts another check");
        jobs.run_all();
        pump(&mut app);

        assert!(!summary(&app).contains(CHECKING));
        assert!(written.borrow().is_empty(), "editing a saved preset with {command} drops the press");
    }
}

/// A saved preset changed and changed back before the next frame drops a pending press, as a changed one does.
#[test]
fn a_pending_save_summary_is_dropped_when_a_saved_preset_changes_and_changes_back() {
    if !crate::testing::in_own_process("dialogs::save_pdf::tests::a_pending_save_summary_is_dropped_when_a_saved_preset_changes_and_changes_back") {
        return;
    }
    for (command, edit, restore) in [
        ("pdf.preset.save", json!({"name": "Mine", "thumbnails": true}), json!({"name": "Mine", "thumbnails": false})),
        ("flattener.presets.save", json!({"name": "Mine", "lineArtPpi": 600}), json!({"name": "Mine", "lineArtPpi": 1200})),
    ] {
        let (mut app, written) = app();
        app.run("pdf.preset.save", json!({"name": "Mine", "thumbnails": false})).unwrap();
        app.run("flattener.presets.save", json!({"name": "Mine", "lineArtPpi": 1200})).unwrap();
        let jobs = holding_jobs(&mut app);
        save_panel(&mut app, |_| Some("/tmp/restored-preset-summary.txt".into()));
        app.run("ui.savePdfDialog", json!({"path": "/tmp/out.pdf", "preset": "Mine", "compatibility": "1.3", "flattenerPreset": "Mine"})).unwrap();
        set_field(&app, "section", json!("summary"));
        press(&mut app, "Save Summary…");
        assert_eq!(jobs.count(), 1);
        let saved = (app.session.prefs.pdf_presets.clone(), app.session.prefs.flattener_presets.clone());

        app.run(command, edit).unwrap();
        app.run(command, restore).unwrap();
        assert_eq!((app.session.prefs.pdf_presets.clone(), app.session.prefs.flattener_presets.clone()), saved, "{command} restored the presets");
        jobs.run_all();
        pump(&mut app);
        assert!(app.ui.status.contains("Save Summary was canceled"), "{command}: {}", app.ui.status);
        assert!(app.save_pdf.as_ref().unwrap().save_summary_for.is_none());
        assert_eq!(jobs.count(), 1, "{command}: the check of the presets before the change is replaced");
        jobs.run_all();
        pump(&mut app);
        assert!(written.borrow().is_empty(), "a preset changed and restored with {command} drops the press");
    }
}

/// Runs each job at once. While `stale` is above 0, each run then loads another color profile, which makes the result
/// of the check it ran stale.
#[derive(Default)]
struct StaleChecks {
    stale: std::sync::atomic::AtomicUsize,
    loaded: std::sync::atomic::AtomicUsize,
}

impl craft::host::Jobs for StaleChecks {
    fn spawn(&self, _: &str, job: Box<dyn FnOnce() + Send>) {
        use std::sync::atomic::Ordering;
        use vectorcraft_color::cms;

        job();
        if self.stale.try_update(Ordering::SeqCst, Ordering::SeqCst, |n| n.checked_sub(1)).is_ok() {
            let n = self.loaded.fetch_add(1, Ordering::SeqCst);
            cms::register_icc(&cms::icc_bytes(cms::DISPLAY_P3).unwrap(), Some(format!("Stale Check RGB {n}"))).unwrap();
        }
    }
}

/// When a color profile arrives before each of several checks ends, the shown Summary and a pending Save Summary… wait
/// for the check that ends with no change: the Summary shows its warnings and the press writes the file.
#[test]
fn settling_checks_again_after_a_stale_result() {
    if !crate::testing::in_own_process("dialogs::save_pdf::tests::settling_checks_again_after_a_stale_result") {
        return;
    }
    const STALE: usize = 5;
    let (mut app, written) = app();
    let _ = vectorcraft_text::FontDb::global().catalog().families();
    let jobs = std::sync::Arc::new(StaleChecks::default());
    app.host = std::sync::Arc::new(craft::host::Host::builder(app.host.app().clone()).i18n(crate::i18n::shared()).jobs(jobs.clone()).build());
    save_panel(&mut app, |_| Some("/tmp/stale-summary.txt".into()));
    app.run("ui.savePdfDialog", json!({"path": "/tmp/out.pdf"})).unwrap();

    jobs.stale.store(STALE, std::sync::atomic::Ordering::SeqCst);
    set_field(&app, "section", json!("summary"));
    settle(&mut app);
    assert!(!summary(&app).contains(CHECKING), "{}", summary(&app));
    assert_eq!(jobs.loaded.load(std::sync::atomic::Ordering::SeqCst), STALE, "every stale check ran");

    jobs.stale.store(STALE, std::sync::atomic::Ordering::SeqCst);
    set_field(&app, "thumbnails", json!(true));
    // The press comes while checks go stale, so it waits for the last one.
    press(&mut app, "Save Summary…");
    settle(&mut app);
    let written = written.borrow();
    assert_eq!(written.len(), 1, "{}", app.ui.status);
    assert_eq!(jobs.loaded.load(std::sync::atomic::Ordering::SeqCst), 2 * STALE, "every stale check ran");
    assert_eq!(written[0].0, "/tmp/stale-summary.txt");
}

/// Save Summary… keeps its place when the warnings of a check that ends replace the line that shows it running. A pointer
/// that went down on the button before the check ended comes up on it and writes the file.
#[test]
fn save_summary_keeps_its_place_when_the_check_ends_under_a_click() {
    if !crate::testing::in_own_process("dialogs::save_pdf::tests::save_summary_keeps_its_place_when_the_check_ends_under_a_click") {
        return;
    }
    let (mut app, written) = app();
    let _ = vectorcraft_text::FontDb::global().catalog().families();
    app.run("transparency.set", json!({"opacity": 50})).unwrap();
    let jobs = holding_jobs(&mut app);
    save_panel(&mut app, |_| Some("/tmp/steady-summary.txt".into()));
    app.run("ui.savePdfDialog", json!({"path": "/tmp/out.pdf", "compatibility": "1.3"})).unwrap();
    set_field(&app, "section", json!("summary"));
    // The first frame starts the check; the second shows it running.
    pump(&mut app);
    pump(&mut app);
    assert!(summary(&app).contains(CHECKING), "{}", summary(&app));
    let while_checking = control_rect(&mut app, "Save Summary…");

    // The pointer goes down on the button, the check ends and its warnings show, then the pointer comes up.
    let ctx = app.ui_ctx.clone().unwrap();
    let at = while_checking.center();
    let button = |pressed| egui::Event::PointerButton { pos: at, button: egui::PointerButton::Primary, pressed, modifiers: Default::default() };
    for event in [egui::Event::PointerMoved(at), button(true)] {
        crate::testing::app_frame(&mut app, &ctx, egui::RawInput { events: vec![event], ..Default::default() });
    }
    jobs.run_all();
    pump(&mut app);
    pump(&mut app);
    assert!(!summary(&app).contains(CHECKING), "{}", summary(&app));
    assert_eq!(control_rect(&mut app, "Save Summary…"), while_checking, "the warnings do not move the button");
    assert!(written.borrow().is_empty(), "the pointer is still down");
    crate::testing::app_frame(&mut app, &ctx, egui::RawInput { events: vec![button(false)], ..Default::default() });
    settle(&mut app);
    assert_eq!(written.borrow().len(), 1, "{}", app.ui.status);
}

/// The Summary checks the artboards in the range, not the others: a page outside it that the file can't hold does not
/// keep Save Summary… from writing, and a range that names it does.
#[test]
fn the_summary_checks_the_artboards_in_the_range() {
    if !crate::testing::in_own_process("dialogs::save_pdf::tests::the_summary_checks_the_artboards_in_the_range") {
        return;
    }
    for (range, writes) in [("1", true), ("4", false)] {
        let (mut app, written) = app();
        app.run("artboard.new", json!({"x": 500, "y": 0, "width": 40_000.5, "height": 50})).unwrap();
        save_panel(&mut app, |_| Some("/tmp/range-summary.txt".into()));
        app.run("ui.savePdfDialog", json!({"path": "/tmp/out.pdf", "compatibility": "1.3"})).unwrap();
        // The dialog takes the artboard choice it opened with in its first frame.
        pump(&mut app);
        set_field(&app, "artboards", json!("range"));
        set_field(&app, "range", json!(range));
        set_field(&app, "section", json!("summary"));
        // Lay out the section before the click looks for its button.
        pump(&mut app);
        press_save_summary(&mut app);
        assert_eq!((fget(&app, "artboards"), fget(&app, "range")), (json!("range"), json!(range)));
        assert_eq!(written.borrow().len() == 1, writes, "range {range}: {}", app.ui.status);
        if !writes {
            assert!(app.ui.status.contains("artboard 4"), "range {range}: {}", app.ui.status);
        }
    }
}

/// The artboards the Summary's check takes from the dialog's fields are the ones OK names.
#[test]
fn the_summary_check_takes_the_artboards_ok_writes() {
    let cases = [
        (json!({"artboards": "all", "range": "2"}), PdfArtboards::All, json!({"thumbnails": true})),
        (json!({"artboards": "range", "range": " 2-3 "}), PdfArtboards::Range("2-3".into()), json!({"thumbnails": true, "range": "2-3"})),
        (json!({"artboards": "range", "range": "  "}), PdfArtboards::All, json!({"thumbnails": true})),
        (json!({"artboards": "artBounds", "range": "2"}), PdfArtboards::ArtBounds, json!({"thumbnails": true, "useArtboards": false})),
        (json!({}), PdfArtboards::All, json!({"thumbnails": true})),
    ];
    for (fields, artboards, checked) in cases {
        assert_eq!(fields_artboards(&fields), artboards, "{fields}");
        assert_eq!(with_pages(json!({"thumbnails": true}), &fields), checked, "{fields}");
    }
}

/// Runs each job at once. After the first one, the watch of the installed fonts says that it found some.
struct WatchedFonts {
    found: std::sync::Arc<std::sync::atomic::AtomicBool>,
    runs: std::sync::atomic::AtomicUsize,
}

impl craft::host::Jobs for WatchedFonts {
    fn spawn(&self, _: &str, job: Box<dyn FnOnce() + Send>) {
        job();
        if self.runs.fetch_add(1, std::sync::atomic::Ordering::SeqCst) == 0 {
            self.found.store(true, std::sync::atomic::Ordering::Release);
        }
    }
}

/// Saving by command lays out text before checking the document, in fonts another session refreshed and in fonts the watch
/// of the installed ones found since the last frame. It checks again when the watch says so only during the check.
#[test]
fn save_summary_polls_fonts_without_a_frame() {
    if !crate::testing::in_own_process("dialogs::save_pdf::tests::save_summary_polls_fonts_without_a_frame") {
        return;
    }
    use vectorcraft_doc::{NodeId, NodeKind};
    use vectorcraft_text::{FontDb, test_fonts::named_copy};

    for (found, family, postscript) in [
        ("refreshed", "Summary Relayout Sans", "SummaryRelayoutSans-Regular"),
        ("watched", "Summary Watched Sans", "SummaryWatchedSans-Regular"),
        ("during the check", "Summary Late Sans", "SummaryLateSans-Regular"),
    ] {
        let (mut app, written) = app();
        let made = app.run("text.create", json!({"x": 10, "y": 40, "text": "Wide words", "font": family})).unwrap();
        let id = NodeId(made["id"].as_u64().unwrap());
        let width = |app: &VectorcraftApp| {
            let NodeKind::Text(text) = &app.session.active().unwrap().doc.node(id).unwrap().kind else { panic!("expected text") };
            text.cached_bounds.unwrap().width()
        };
        app.run("ui.savePdfDialog", json!({"path": "/tmp/out.pdf"})).unwrap();
        let before = width(&app);
        let font = named_copy(true, (family, "Regular", "Version 1.000", postscript)).unwrap();
        assert!(FontDb::global().add_font(font) > 0);
        let jobs = std::sync::Arc::new(WatchedFonts { found: app.fonts_changed.clone(), runs: Default::default() });
        match found {
            "refreshed" => drop(Session::new().execute("text.rescanFonts", &json!({})).unwrap()),
            "watched" => app.fonts_changed.store(true, std::sync::atomic::Ordering::Release),
            _ => {
                app.host =
                    std::sync::Arc::new(craft::host::Host::builder(app.host.app().clone()).i18n(crate::i18n::shared()).jobs(jobs.clone()).build());
            }
        }

        app.run(SAVE_SUMMARY, json!({"path": "/tmp/relayout-summary.txt"})).unwrap();

        assert!(width(&app) > before, "the new face is wider than the fallback ({found})");
        assert_eq!(written.borrow().len(), 1);
        if found == "during the check" {
            assert_eq!(jobs.runs.load(std::sync::atomic::Ordering::SeqCst), 2, "the document is checked again in the new layout");
        }
    }
}

/// Runs each job at once and registers a color profile after each of the first `stale` ones, so a profile arrives between
/// the start of a check and its result. With `drops`, those jobs are discarded, so their checks end without a result.
/// The [`ARRIVING_FAMILY`] face arrives with the profile of the last check a command runs. While `holding`, keeps the
/// jobs in `held` instead.
struct ArrivingProfiles {
    stale: usize,
    drops: bool,
    runs: std::sync::atomic::AtomicUsize,
    holding: std::sync::atomic::AtomicBool,
    held: HeldJobs,
}

const ARRIVING_FAMILY: &str = "Summary Arriving Sans";

impl craft::host::Jobs for ArrivingProfiles {
    fn spawn(&self, name: &str, job: Box<dyn FnOnce() + Send>) {
        use vectorcraft_color::cms;

        if self.holding.load(std::sync::atomic::Ordering::SeqCst) {
            return self.held.spawn(name, job);
        }
        let run = self.runs.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        let stale = run < self.stale;
        if stale && self.drops {
            drop(job)
        } else {
            job()
        }
        if stale {
            let name = format!("Arriving RGB {}-{}-{run}", self.stale, self.drops);
            cms::register_icc(&cms::icc_bytes(cms::DISPLAY_P3).unwrap(), Some(name)).unwrap();
        }
        if stale && run + 1 == MAX_CHECKS {
            let names = (ARRIVING_FAMILY, "Regular", "Version 1.000", "SummaryArrivingSans-Regular");
            let font = vectorcraft_text::test_fonts::named_copy(true, names).unwrap();
            assert!(vectorcraft_text::FontDb::global().add_font(font) > 0);
        }
    }
}

impl ArrivingProfiles {
    fn install(app: &mut VectorcraftApp, (stale, drops): (usize, bool), holding: bool) -> std::sync::Arc<Self> {
        // As in `holding_jobs`: the installed fonts scan must not make a check stale here.
        let _ = vectorcraft_text::FontDb::global().catalog().families();
        let jobs = std::sync::Arc::new(Self { stale, drops, runs: Default::default(), holding: holding.into(), held: HeldJobs::default() });
        app.host = std::sync::Arc::new(craft::host::Host::builder(app.host.app().clone()).i18n(crate::i18n::shared()).jobs(jobs.clone()).build());
        jobs
    }

    fn runs(&self) -> usize {
        self.runs.load(std::sync::atomic::Ordering::SeqCst)
    }
}

/// A color profile that arrives while a frame takes the check's result, or finds that it has none, makes the check stale:
/// the Save Summary… press waits for a check with the profile, and the file holds that one's result.
#[test]
fn the_save_summary_button_checks_again_when_a_profile_arrives_with_the_result() {
    if !crate::testing::in_own_process("dialogs::save_pdf::tests::the_save_summary_button_checks_again_when_a_profile_arrives_with_the_result") {
        return;
    }
    use vectorcraft_color::cms;

    for (stale, drops) in [(0, false), (1, false), (1, true)] {
        let (mut app, written) = app();
        let jobs = ArrivingProfiles::install(&mut app, (stale, drops), true);
        save_panel(&mut app, |_| Some("/tmp/arriving-summary.txt".into()));
        app.run("ui.savePdfDialog", json!({"path": "/tmp/out.pdf"})).unwrap();
        set_field(&app, "section", json!("summary"));
        press(&mut app, "Save Summary…");
        assert_eq!(jobs.held.count(), 1);
        // With the Summary hidden, only the press asks for checks.
        set_field(&app, "section", json!("general"));
        // The pressed check goes stale, and the frame that replaces it runs the new one at once.
        cms::register_icc(&cms::icc_bytes(cms::DISPLAY_P3).unwrap(), Some(format!("Before {stale} {drops} RGB"))).unwrap();
        jobs.holding.store(false, std::sync::atomic::Ordering::SeqCst);
        jobs.held.run_all();
        pump(&mut app);
        pump(&mut app);
        assert_eq!((jobs.runs(), written.borrow().len()), (1 + stale, 1), "{stale} stale checks (dropped: {drops})");
    }
}

/// A color profile that arrives while `ui.pdfSummary.save` waits makes the check stale: the command checks again and
/// writes the second result, also when the first check ended without one. It gives up with an error when every check
/// goes stale, and the Summary keeps that error until the command or a changed field checks again.
#[test]
fn save_summary_checks_again_when_a_profile_arrives_during_the_wait() {
    if !crate::testing::in_own_process("dialogs::save_pdf::tests::save_summary_checks_again_when_a_profile_arrives_during_the_wait") {
        return;
    }
    for (stale, drops, runs) in [(0, false, 1), (1, false, 2), (1, true, 2), (usize::MAX, false, MAX_CHECKS)] {
        let (mut app, written) = app();
        app.run("text.create", json!({"x": 10, "y": 40, "text": "Wide words", "font": ARRIVING_FAMILY})).unwrap();
        app.run("ui.savePdfDialog", json!({"path": "/tmp/out.pdf"})).unwrap();
        set_field(&app, "section", json!("summary"));
        let jobs = ArrivingProfiles::install(&mut app, (stale, drops), false);
        let saved = app.run(SAVE_SUMMARY, json!({"path": "/tmp/arriving-summary.txt"}));
        assert_eq!(jobs.runs(), runs, "{stale} stale checks (dropped: {drops})");
        if stale == usize::MAX {
            assert!(saved.unwrap_err().contains(CHECK_STOPPED));
            assert!(written.borrow().is_empty(), "nothing stale is written");
            for _ in 0..3 {
                assert!(summary(&app).contains(&worded(Err(CHECK_STOPPED))[0]), "the Summary says why: {}", summary(&app));
                // As each frame of the window does.
                app.session.poll_fonts();
                pump(&mut app);
                assert_eq!(jobs.runs(), runs, "showing the error does not start another check");
            }
            assert!(app.run(SAVE_SUMMARY, json!({"path": "/tmp/arriving-summary.txt"})).is_err());
            assert_eq!(jobs.runs(), 2 * runs, "the command checks again");
            set_field(&app, "compatibility", json!("1.3"));
            pump(&mut app);
            assert!(jobs.runs() > 2 * runs, "a changed field checks again");
        } else {
            saved.unwrap();
            assert_eq!(written.borrow().len(), 1);
        }
    }
}

/// A check canceled because a field changed, when the field is set back before the check ends: its result is
/// dropped and the fields are checked again, so the Summary shows warnings, not the cancellation.
#[test]
fn a_check_canceled_then_current_again_is_run_again() {
    if !crate::testing::in_own_process("dialogs::save_pdf::tests::a_check_canceled_then_current_again_is_run_again") {
        return;
    }
    let (mut app, written) = app();
    app.run("transparency.set", json!({"opacity": 50})).unwrap();
    let jobs = holding_jobs(&mut app);
    save_panel(&mut app, |pick| Some(format!("/tmp/{}", pick.file_name.as_deref().unwrap_or_default())));
    app.run("ui.savePdfDialog", json!({"path": "/tmp/out.pdf", "compatibility": "1.3"})).unwrap();
    set_field(&app, "section", json!("summary"));
    pump(&mut app);
    assert_eq!(jobs.count(), 1);
    // Another section with another value cancels the check; the value set back makes its fields current again.
    set_field(&app, "section", json!("advanced"));
    set_field(&app, "thumbnails", json!(true));
    pump(&mut app);
    set_field(&app, "thumbnails", json!(false));
    set_field(&app, "section", json!("summary"));
    pump(&mut app);
    jobs.run_all();
    pump(&mut app);
    assert_eq!(jobs.count(), 1, "the fields are checked again");
    jobs.run_all();
    pump(&mut app);
    let text = summary(&app);
    assert!(text.contains("1200") && !text.contains(CHECKING), "{text}");
    press_save_summary(&mut app);
    assert_eq!(written.borrow().len(), 1, "the Summary of the check run again is written");
}

/// A confined command checks links again even when the dialog has checked the same settings without roots.
#[test]
fn save_summary_checks_links_under_the_commands_read_roots() {
    if !crate::testing::in_own_process("dialogs::save_pdf::tests::save_summary_checks_links_under_the_commands_read_roots") {
        return;
    }
    use vectorcraft_engine::file_access::{AutomationRoots, confine, unconfined};

    let dir = vectorcraft_testkit::TempDir::new("pdf-summary-command-link");
    let roots = AutomationRoots::new(&[], &[dir.as_ref()]).unwrap();
    let path = dir.join("summary.txt");
    let path = path.to_str().unwrap();
    let warning = "linked image output as its preview";
    for cached in [false, true] {
        let (mut app, written) = app();
        place_summary_link(&mut app, &dir.join("linked.png"));
        let host = app.host.as_ref().clone();
        let jobs = holding_jobs(&mut app);
        app.run("ui.savePdfDialog", json!({"path": "/tmp/out.pdf"})).unwrap();
        set_field(&app, "section", json!("summary"));
        unconfined(|| pump(&mut app));
        assert_eq!(jobs.count(), 1);
        jobs.run_all();
        if cached {
            unconfined(|| pump(&mut app));
            let text = summary(&app);
            assert!(!text.contains(warning) && !text.contains(CHECKING), "{text}");
        }

        // The check started by the command must run while the command waits for it.
        let ctx = app.ui_ctx.clone().unwrap();
        let _host = host.install_scoped(&ctx);
        let text = confine(roots.as_ref(), || save_summary_to(&mut app, &written, path));
        assert!(text.contains(warning), "cached: {cached}, {text}");
    }
}

/// Color settings that change without the document changing, here from another session in the process, make the
/// warnings stale. The shown Summary and `ui.pdfSummary.save` then name the working space in use now, and a check still
/// running for the settings before is dropped.
#[test]
fn the_summary_follows_the_color_settings_in_use() {
    if !crate::testing::in_own_process("dialogs::save_pdf::tests::the_summary_follows_the_color_settings_in_use") {
        return;
    }
    use vectorcraft_color::cms::{DISPLAY_P3, SRGB};

    let (mut app, written) = app();
    let missing = "Unavailable PDF Summary Test Profile";
    app.session
        .edit("Assign profile", |doc, _| {
            doc.color_profiles.rgb = Some(missing.into());
            Ok(())
        })
        .unwrap();
    let use_rgb = |name: &str| drop(Session::new().execute("edit.colorSettings", &json!({ "rgb": name })).unwrap());
    // The end of the installed fonts scan also makes a check stale, so it ends first.
    let _ = vectorcraft_text::FontDb::global().catalog().families();
    let names = |text: &str, space: &str| text.lines().any(|line| line.contains(missing) && line.contains(space));
    app.run("ui.savePdfDialog", json!({"path": "/tmp/out.pdf"})).unwrap();
    set_field(&app, "section", json!("summary"));
    settle(&mut app);
    let text = summary(&app);
    assert!(names(&text, SRGB) && !names(&text, DISPLAY_P3), "{text}");

    use_rgb(DISPLAY_P3);
    settle(&mut app);
    let text = summary(&app);
    assert!(names(&text, DISPLAY_P3) && !names(&text, SRGB), "the shown Summary: {text}");

    use_rgb(SRGB);
    let text = save_summary_to(&mut app, &written, "/tmp/color-settings-summary.txt");
    assert!(names(&text, SRGB) && !names(&text, DISPLAY_P3), "the saved Summary: {text}");

    // The settings change while a check runs.
    let jobs = holding_jobs(&mut app);
    set_field(&app, "thumbnails", json!(true));
    pump(&mut app);
    assert_eq!(jobs.count(), 1);
    use_rgb(DISPLAY_P3);
    jobs.run_all();
    pump(&mut app);
    assert!(!names(&summary(&app), SRGB), "the result for the settings before is dropped");
    jobs.run_all();
    pump(&mut app);
    let text = summary(&app);
    assert!(names(&text, DISPLAY_P3) && !names(&text, SRGB), "the Summary after the change: {text}");
}

/// A worker canceled before it starts reports cancellation before the encoder checks the artboard range.
#[test]
fn a_check_canceled_before_start_reports_cancellation() {
    let (mut app, _) = app();
    let jobs = holding_jobs(&mut app);
    pump(&mut app);
    let check = start_check(&app, egui::Id::unique("canceled-check"), &json!({"range": "7"})).unwrap();
    assert_eq!(jobs.count(), 1);
    check.cancel.cancel();
    jobs.run_all();
    assert_eq!(check.result.try_recv().unwrap().unwrap_err(), cancel::Cancelled.to_string());
}

/// The check's error when the flattener preset `Mine Flat` is gone.
const MISSING_PRESET: &str = "unknown preset `Mine Flat`";

/// Which messages the window's live region announces in the next frame: the start of the check, its successful end, or the
/// reason it gave no warnings.
fn status(app: &mut VectorcraftApp) -> (bool, bool, bool) {
    let ctx = app.ui_ctx.clone().expect("a test app has a window");
    let out = crate::testing::part_frame(app, &ctx, Default::default(), |app, ui| app.ui(ui));
    let nodes = out.platform_output.accesskit_update.map(|u| u.nodes).unwrap_or_default();
    // The status node keeps an announcement for a fraction of a second: a frame later than that drops this one.
    let later = egui::RawInput { time: Some(ctx.input(|i| i.time) + 1.0), ..Default::default() };
    crate::testing::part_frame(app, &ctx, later, |app, ui| app.ui(ui));
    let announced =
        |message: &str| nodes.iter().any(|(_, n)| n.role() == egui::accesskit::Role::Status && n.label().is_some_and(|l| l.contains(message)));
    (
        announced(tl!("Checking the document for the Summary.")),
        announced(tl!("The document check finished. The Summary lists its warnings.")),
        [WRONG_DOCUMENT, CHECK_STOPPED, MISSING_PRESET].into_iter().any(announced),
    )
}

/// An error found before a check starts is announced once, with no start before it, when the Summary shows it. The
/// command that finds it while another section shows leaves the announcement to the Summary.
#[test]
fn an_error_before_the_check_starts_is_announced() {
    if !crate::testing::in_own_process("dialogs::save_pdf::tests::an_error_before_the_check_starts_is_announced") {
        return;
    }
    for command in [false, true] {
        let (mut app, _) = app();
        let jobs = holding_jobs(&mut app);
        app.run("flattener.presets.save", json!({"name": "Mine Flat", "preset": "Low Resolution"})).unwrap();
        app.run("ui.savePdfDialog", json!({"compatibility": "1.3", "flattenerPreset": "Mine Flat"})).unwrap();
        app.run("flattener.presets.delete", json!({"name": "Mine Flat"})).unwrap();
        if command {
            let error = app.run(SAVE_SUMMARY, json!({"path": "/tmp/summary.txt"})).unwrap_err();
            assert!(error.contains(MISSING_PRESET), "{error}");
            assert_eq!(status(&mut app), (false, false, false), "nothing is announced while the Summary is hidden");
        }
        for announced in [true, false] {
            set_field(&app, "section", json!("summary"));
            pump(&mut app);
            assert_eq!(status(&mut app), (false, false, announced), "the error is announced once (command: {command})");
            set_field(&app, "section", json!("general"));
            pump(&mut app);
        }
        // Save Summary… refused by the error already shown says why again.
        set_field(&app, "section", json!("summary"));
        pump(&mut app);
        press(&mut app, "Save Summary…");
        assert_eq!(status(&mut app), (false, false, true), "the refused press is announced (command: {command})");
        assert_eq!(jobs.count(), 0, "no check started");
    }
}

/// A check that ends in the frame that starts it, as on the web, shows no checking line: only its end is announced, once.
#[test]
fn the_end_of_a_check_that_ends_at_once_is_announced() {
    if !crate::testing::in_own_process("dialogs::save_pdf::tests::the_end_of_a_check_that_ends_at_once_is_announced") {
        return;
    }
    let (mut app, _) = app();
    let jobs = ArrivingProfiles::install(&mut app, (0, false), false);
    app.run("ui.savePdfDialog", json!({"path": "/tmp/out.pdf"})).unwrap();
    for finished in [true, false] {
        set_field(&app, "section", json!("summary"));
        pump(&mut app);
        assert_eq!(status(&mut app), (false, finished, false), "the end is announced once");
        set_field(&app, "section", json!("general"));
        pump(&mut app);
    }
    assert_eq!(jobs.runs(), 1);
}

/// The outcome of a check that ends while another section shows is announced once, on the return to Summary, also when a
/// Save Summary… press waits for it. A press that writes nothing because its check failed is announced at once.
#[test]
fn the_outcome_of_a_hidden_check_is_announced_on_the_return() {
    if !crate::testing::in_own_process("dialogs::save_pdf::tests::the_outcome_of_a_hidden_check_is_announced_on_the_return") {
        return;
    }
    for (dropped, pressed) in [(false, false), (true, false), (false, true), (true, true)] {
        let (mut app, written) = app();
        let jobs = holding_jobs(&mut app);
        save_panel(&mut app, |_| Some("/tmp/hidden-summary.txt".into()));
        app.run("ui.savePdfDialog", json!({"path": "/tmp/out.pdf"})).unwrap();
        set_field(&app, "section", json!("summary"));
        pump(&mut app);
        assert!(status(&mut app).0);
        for section in ["general", "summary"] {
            set_field(&app, "section", json!(section));
            pump(&mut app);
        }
        assert_eq!(status(&mut app), (false, false, false), "the start of a running check is announced once");
        if pressed {
            press(&mut app, "Save Summary…");
        }
        set_field(&app, "section", json!("general"));
        pump(&mut app);
        if dropped {
            jobs.drop_all();
        } else {
            jobs.run_all();
        }
        pump(&mut app);
        let case = format!("dropped: {dropped}, pressed: {pressed}");
        assert_eq!(written.borrow().len(), usize::from(pressed && !dropped), "the press writes without the Summary showing ({case})");
        assert_eq!(status(&mut app), (false, false, dropped && pressed), "only a failed press is announced while the Summary is hidden ({case})");
        set_field(&app, "section", json!("summary"));
        pump(&mut app);
        assert_eq!(status(&mut app), (false, !dropped, dropped), "the outcome is announced on the return ({case})");
        for section in ["general", "summary"] {
            set_field(&app, "section", json!(section));
            pump(&mut app);
        }
        assert_eq!(status(&mut app), (false, false, false), "the outcome is announced once ({case})");
    }
}

/// The checking line and the warnings that replace it are announced through the window's live region.
#[test]
fn the_end_of_the_check_is_announced() {
    if !crate::testing::in_own_process("dialogs::save_pdf::tests::the_end_of_the_check_is_announced") {
        return;
    }
    for save in [false, true] {
        let (mut app, _) = app();
        let host = app.host.as_ref().clone();
        let jobs = holding_jobs(&mut app);
        app.run("ui.savePdfDialog", json!({"path": "/tmp/out.pdf"})).unwrap();
        set_field(&app, "section", json!("summary"));
        pump(&mut app);
        let (started, finished, _) = status(&mut app);
        assert!(started, "the start of the check is announced while it runs");
        assert!(!finished, "the end of the check is announced only once it ends");
        jobs.run_all();
        if save {
            let ctx = app.ui_ctx.clone().expect("a test app has a window");
            // A font or profile refresh can start another check while the command is waiting.
            let _host = host.install_scoped(&ctx);
            app.run(SAVE_SUMMARY, json!({"path": "/tmp/summary.txt"})).unwrap();
        } else {
            pump(&mut app);
        }
        assert!(status(&mut app).1, "the end of the check is announced (save: {save})");
    }

    // A check that another drawing cancels, or whose job is discarded, did not finish: the reason is announced instead.
    for (dropped, save) in [(false, false), (true, false), (true, true)] {
        let (mut app, _) = app();
        let host = app.host.as_ref().clone();
        let jobs = holding_jobs(&mut app);
        app.run("ui.savePdfDialog", json!({"path": "/tmp/out.pdf"})).unwrap();
        set_field(&app, "section", json!("summary"));
        pump(&mut app);
        assert!(status(&mut app).0);
        if dropped {
            jobs.drop_all();
        } else {
            app.run("file.new", json!({})).unwrap();
        }
        if save {
            let ctx = app.ui_ctx.clone().expect("a test app has a window");
            let _host = host.install_scoped(&ctx);
            assert!(app.run(SAVE_SUMMARY, json!({"path": "/tmp/summary.txt"})).is_err());
        } else {
            pump(&mut app);
        }
        let (_, finished, reason) = status(&mut app);
        assert!(reason && !finished, "the reason the check did not finish is announced (dropped: {dropped}, save: {save})");
    }

    for save in [false, true] {
        let (mut app, _) = app();
        let jobs = holding_jobs(&mut app);
        app.run("flattener.presets.save", json!({"name": "Mine Flat", "preset": "Low Resolution"})).unwrap();
        app.run("ui.savePdfDialog", json!({"compatibility": "1.3", "flattenerPreset": "Mine Flat"})).unwrap();
        set_field(&app, "section", json!("summary"));
        pump(&mut app);
        assert!(status(&mut app).0);
        app.run("flattener.presets.delete", json!({"name": "Mine Flat"})).unwrap();
        jobs.run_all();
        if save {
            let error = app.run(SAVE_SUMMARY, json!({"path": "/tmp/summary.txt"})).unwrap_err();
            assert!(error.contains(MISSING_PRESET), "{error}");
        } else {
            pump(&mut app);
        }
        assert!(summary(&app).contains(MISSING_PRESET));
        let (_, finished, reason) = status(&mut app);
        assert!(reason && !finished, "the missing preset error is announced (save: {save})");
    }
}

#[test]
fn warnings_reach_the_status_and_errors_keep_the_dialog_open() {
    let (mut app, written) = app();
    let opened = record_pdf_viewer(&mut app);
    app.run("ui.savePdfDialog", json!({"path": "/tmp/w.pdf"})).unwrap();
    set_field(&app, "security.printing", json!("low"));
    confirm(&mut app);
    assert!(app.ui.status.contains("1 note:") && app.ui.status.contains("permissions"), "{}", app.ui.status);
    assert!(opened.borrow().is_empty() && app.pending_url.is_none(), "not opened unless asked");
    app.run("ui.savePdfDialog", json!({"path": "/tmp/bad.pdf"})).unwrap();
    set_field(&app, "artboards", json!("range"));
    set_field(&app, "range", json!("7"));
    confirm(&mut app);
    assert!(is_open(&app), "a bad range keeps the dialog open");
    assert_eq!(written.borrow().len(), 1);
    cancel(&mut app);
    // Without a path, bad options are refused before a save dialog asks for one.
    let asked = Rc::new(RefCell::new(0));
    let a = asked.clone();
    save_panel(&mut app, move |pick| {
        *a.borrow_mut() += 1;
        Some(format!("/tmp/picked-{}", pick.file_name.as_deref().unwrap_or_default()))
    });
    app.run("ui.savePdfDialog", json!({"range": "7"})).unwrap();
    set_field(&app, "artboards", json!("range"));
    confirm(&mut app);
    assert_eq!(*asked.borrow(), 0, "no save dialog for a bad range");
    assert!(is_open(&app));
    set_field(&app, "range", json!("2"));
    confirm(&mut app);
    assert_eq!(*asked.borrow(), 1);
    let path = written.borrow().last().unwrap().0.clone();
    assert!(path.starts_with("/tmp/picked-") && path.ends_with(".pdf"), "{path}");
    // Agents can export without the dialog.
    let r = app.run("file.export.pdf", json!({"path": "/tmp/direct.pdf", "range": "2"})).unwrap();
    assert_eq!(r["path"], "/tmp/direct.pdf");
    assert!(r["warnings"].is_array());
}

/// A dialog over Save PDF whose held OK the app accepted closes at the next pass. Until then `"top"` names Save PDF,
/// so a Custom… flattener option and a settings object set on `"top"` reach it, but Save PDF is not confirmed or
/// canceled.
#[test]
fn top_names_save_pdf_while_an_accepted_dialog_over_it_closes() {
    let (mut app, _) = app();
    app.run("pdf.preset.save", json!({"name": "Marked", "marks": {"trim": true, "offset": 9}})).unwrap();
    app.run("ui.savePdfDialog", json!({"path": "/tmp/out.pdf", "preset": "Marked"})).unwrap();
    pump(&mut app);
    let pdf = pdf_id(&app);
    let ctx = app.ui_ctx.clone().expect("a UI context");
    let over = HostedParamDialog::new(&ctx, "over", DialogFields::new(), |_| ParamDialog::new("over", "Over", vec![]));
    let options = crate::dialogs::host::HeldOptions { parent: Some(pdf), cancel: None };
    let over = crate::dialogs::host::open_held_with(&mut app, over, |_, _| Ok(()), options).unwrap();
    assert!(!host(&app, |h, c| h.confirm_by_id(c, over)), "OK waits for the app's answer");
    for _ in 0..2 {
        crate::dialogs::host::pump(&mut app, &ctx);
    }
    assert_eq!(host(&app, |h, _| h.held_state(over)), Some(HeldOk::Accepted), "the app accepted the OK");

    dialog_set(&mut app, "flattener.lineArtPpi", json!(600));
    assert_eq!(job_flattener(&app).and_then(|f| f["lineArtPpi"].as_f64()), Some(600.0), "the Custom… option went to Save PDF");
    // The id `ui.inspect` lists, a decimal string, names Save PDF too.
    let r = dialog_request(&mut app, json!({"dialog": pdf.value().to_string(), "field": "flattener.gradientPpi", "value": 200}));
    assert_eq!(r["result"]["id"], json!(pdf.value().to_string()), "the reply is the dialog set: {r}");
    assert_eq!(job_flattener(&app).and_then(|f| f["gradientPpi"].as_f64()), Some(200.0), "the listed id names Save PDF");
    // `field` beside `fields` is refused before any option changes.
    let mixed = json!({"dialog": pdf.value().to_string(), "field": "flattener.gradientPpi", "value": 300, "fields": []});
    assert_eq!(dialog_request(&mut app, mixed)["ok"], false);
    assert_eq!(job_flattener(&app).and_then(|f| f["gradientPpi"].as_f64()), Some(200.0), "a refused request changes nothing");
    // An unknown key is refused before any option changes.
    let extra = json!({"dialog": pdf.value().to_string(), "field": "flattener.gradientPpi", "value": 300, "choice": "x"});
    assert_eq!(dialog_request(&mut app, extra)["ok"], false);
    assert_eq!(job_flattener(&app).and_then(|f| f["gradientPpi"].as_f64()), Some(200.0), "an unknown key changes nothing");
    // A `null` `fields` is omitted.
    let omitted = json!({"dialog": "top", "field": "flattener.gradientPpi", "value": 250, "fields": null});
    assert_eq!(dialog_request(&mut app, omitted)["ok"], true);
    assert_eq!(job_flattener(&app).and_then(|f| f["gradientPpi"].as_f64()), Some(250.0), "a null `fields` is omitted");
    dialog_set(&mut app, "marks", json!({"weight": 0.5}));
    assert_eq!((fget(&app, "marks.trim"), fget(&app, "marks.offset"), fget(&app, "marks.weight")), (json!(true), json!(9.0), json!(0.5)));
    // Save PDF cannot be answered while the dialog over it closes: a set that would confirm it changes nothing, and a
    // cancel leaves the accepted answer in place.
    let confirm = json!({"dialog": "top", "field": "marks", "value": {"weight": 2.0}, "action": "confirm"});
    assert_eq!(dialog_request(&mut app, confirm)["ok"], false);
    assert_eq!(fget(&app, "marks.weight"), json!(0.5), "a refused answer sets no field");
    let (req, _) = craft::automation::ControlRequest::new("ui.dialog.cancel", json!({"dialog": pdf.value()}));
    let craft::automation::Reply::Done(r) = crate::control::handle(&mut app, &ctx, &req) else { panic!("ui.dialog.cancel answered later") };
    assert_eq!(r["ok"], false, "{r}");
    assert_eq!(host(&app, |h, _| h.held_state(over)), Some(HeldOk::Accepted), "the dialog over it keeps the accepted answer");
    assert!(is_open(&app), "Save PDF stays open");
}

/// The bytes and status a save writes after `setup` and the given field writes.
fn written_with(setup: impl FnOnce(&mut VectorcraftApp), options: &[(&str, Value)]) -> (Vec<u8>, String) {
    let (mut app, written) = app();
    setup(&mut app);
    app.run("ui.savePdfDialog", json!({"path": "/tmp/option.pdf"})).unwrap();
    for (name, v) in options {
        set_field(&app, name, v.clone());
    }
    confirm(&mut app);
    let bytes = written.borrow().first().expect("a file was written").1.clone();
    (bytes, app.ui.status.clone())
}

/// One option of each group that changes the file reaches it: marks and bleed with the
/// non-printing layer, and the PDF layers.
#[test]
fn a_sections_option_reaches_the_pdf() {
    let (bytes, status) = written_with(
        |app| {
            app.run("document.setup", json!({"bleed": 9})).unwrap();
            let notes = app.run("layer.new", json!({})).unwrap()["id"].clone();
            app.run("layer.setProps", json!({"id": notes, "printable": false})).unwrap();
            app.run("shape.ellipse", json!({"x": 60, "y": 40, "width": 20, "height": 20})).unwrap();
        },
        &[("bleed.useDocument", json!(true)), ("marks.trim", json!(true)), ("includeNonPrinting", json!(true))],
    );
    assert!(!status.contains("note"), "marks and bleed are applied: {status}");
    let page = &vectorcraft_pdf::info(&bytes, None).unwrap().pages[0];
    let trim = page.boxes.iter().find(|(b, _)| *b == vectorcraft_pdf::CropTo::Trim).unwrap().1;
    assert_eq!((trim.width(), trim.x0), (120.0, 9.0 + 18.0 + 0.25), "the trim box is the artboard, inside the bleed and marks");
    let mut ellipse = false;
    vectorcraft_pdf::import(&bytes).unwrap().walk(|n| {
        let b = n.path_data().and_then(|p| p.bounds()).unwrap_or_default();
        ellipse |= (b.width() - 20.0).abs() < 0.1 && (b.height() - 20.0).abs() < 0.1;
    });
    assert!(ellipse, "the non-printing layer is included");

    let (bytes, status) = written_with(
        |app| {
            app.run("layer.new", json!({"name": "Notes"})).unwrap();
            app.run("shape.ellipse", json!({"x": 60, "y": 40, "width": 20, "height": 20})).unwrap();
        },
        &[("createLayers", json!(true))],
    );
    assert!(!status.contains("note"), "{status}");
    let names: Vec<_> = vectorcraft_pdf::import(&bytes).unwrap().layers.iter().filter_map(|l| l.name.clone()).collect();
    // The empty pages of the other artboards come in as page layers.
    assert_eq!(names[..2], ["Layer 1", "Notes"]);
}

#[test]
fn summary_warnings_include_flattener_resolutions_when_flattening_transparency() {
    if !crate::testing::in_own_process("dialogs::save_pdf::tests::summary_warnings_include_flattener_resolutions_when_flattening_transparency") {
        return;
    }
    let (mut app, written) = app();
    app.run("transparency.set", json!({"opacity": 50})).unwrap();

    app.run("ui.savePdfDialog", json!({"path": "/tmp/out.pdf", "compatibility": "1.3"})).unwrap();
    set_field(&app, "section", json!("summary"));
    settle(&mut app);
    let text = summary(&app);
    assert!(text.contains("1200") && text.contains("300"), "{text}");

    // With a custom flattener override, the resolution in the warning reflects the options
    set_field(&app, "section", json!("advanced"));
    dialog_set(&mut app, "flattener.lineArtPpi", json!(600));
    dialog_set(&mut app, "flattener.gradientPpi", json!(200));
    pump(&mut app);
    assert!(!summary(&app).contains("1200"), "the hidden Summary must drop its old document report");

    let saved = save_summary_to(&mut app, &written, "/tmp/flattener-summary.txt");
    assert!(saved.contains("600") && saved.contains("200") && !saved.contains("1200"), "{saved}");
    pump(&mut app);
    set_field(&app, "section", json!("summary"));
    settle(&mut app);
    assert_eq!(summary(&app), saved);

    // An opaque document is not flattened, so there is nothing to warn about.
    let (mut plain, _) = app_without_transparency();
    plain.run("ui.savePdfDialog", json!({"path": "/tmp/out.pdf", "compatibility": "1.3"})).unwrap();
    set_field(&plain, "section", json!("summary"));
    settle(&mut plain);
    let text = summary(&plain);
    assert!(!text.contains("1200") && !text.contains(CHECKING), "{text}");
}

/// The default app: nothing in it is transparent.
fn app_without_transparency() -> (VectorcraftApp, Log) {
    app()
}

/// A second rectangle, half transparent, over the first one.
fn transparent_overlap(app: &mut VectorcraftApp) {
    app.run("select.none", json!({})).unwrap();
    app.run("shape.rectangle", json!({"x": 30, "y": 20, "width": 50, "height": 40})).unwrap();
    app.run("transparency.set", json!({"opacity": 50})).unwrap();
}

/// The images a written PDF reopens with.
fn images(pdf: &[u8]) -> usize {
    let doc = vectorcraft_pdf::import(pdf).unwrap();
    let mut n = 0;
    for l in &doc.layers {
        l.walk(&mut |x| n += matches!(x.kind, vectorcraft_doc::NodeKind::Image(_)) as usize);
    }
    n
}

#[test]
fn custom_options_are_written_until_a_preset_is_chosen() {
    let (mut app, written) = app();
    transparent_overlap(&mut app);
    // Choosing a preset drops the custom options.
    open_advanced(&mut app, json!({"compatibility": "1.3"}));
    let child = open_custom(&mut app);
    set_at(&app, child, "balance", json!(0)).unwrap();
    confirm_id(&mut app, child);
    assert!(is_open(&app) && dialog_id(&app, false).is_none(), "OK goes back to Save PDF");
    assert_eq!(job_flattener(&app).map(|o| number(&o["balance"])), Some(Some(0.0)));
    set_field(&app, "flattenerPreset", json!("Low Resolution"));
    pump(&mut app);
    assert_eq!(job_flattener(&app), None);
    cancel(&mut app);
    // Until then they are written.
    open_advanced(&mut app, json!({"compatibility": "1.3"}));
    let child = open_custom(&mut app);
    set_at(&app, child, "balance", json!(0)).unwrap();
    confirm_id(&mut app, child);
    confirm(&mut app);
    assert!(images(&written.borrow()[0].1) > 0, "balance 0 rasterizes the flattened art");
    open_advanced(&mut app, json!({"compatibility": "1.3"}));
    confirm(&mut app);
    assert_eq!(images(&written.borrow()[1].1), 0, "High Resolution keeps it vector");
}

/// What OK of Custom… leaves on Save PDF: options equal to the preset's leave its name, options
/// that drop overprints stay dropped, and alpha shows as the PDF 1.3 writer drops it.
#[test]
fn custom_confirm_rules() {
    let (mut app, _) = app();
    for overprint in ["preserve", "discard"] {
        open_advanced(&mut app, json!({"compatibility": "1.3", "flattenerPreset": "medium", "advanced": {"overprint": overprint}}));
        let child = open_custom(&mut app);
        assert_eq!(fields_of(&app, child)["preserveOverprints"], json!(overprint == "preserve"), "{overprint}");
        confirm_id(&mut app, child);
        assert!(is_open(&app), "{overprint}");
        assert_eq!(job_flattener(&app), None, "{overprint}");
        assert_eq!(fget(&app, "flattenerPreset"), "Medium Resolution", "{overprint}");
        cancel(&mut app);
    }

    let params = json!({"compatibility": "1.3", "advanced": {"overprint": "preserve"}, "flattener": {"preserveOverprints": false}});
    open_advanced(&mut app, params);
    let child = open_custom(&mut app);
    assert_eq!(fields_of(&app, child)["preserveOverprints"], json!(false), "shown as written");
    confirm_id(&mut app, child);
    assert_eq!(job_flattener(&app).unwrap()["preserveOverprints"], json!(false));
    cancel(&mut app);

    let (mut app, written) = app_with_overlap();
    open_advanced(&mut app, json!({"compatibility": "1.3", "flattener": {"balance": 0, "preserveAlpha": true}}));
    let child = open_custom(&mut app);
    assert_eq!(fields_of(&app, child)["preserveAlpha"], json!(false), "shown as written");
    confirm_id(&mut app, child);
    assert_eq!(job_flattener(&app).unwrap()["preserveAlpha"], json!(false));
    confirm(&mut app);
    assert!(written.borrow()[0].1.starts_with(b"%PDF-1.3") && images(&written.borrow()[0].1) > 0);
}

fn app_with_overlap() -> (VectorcraftApp, Log) {
    let mut t = app();
    transparent_overlap(&mut t.0);
    t
}

/// Custom… keeps what it opened with when its saved preset is deleted (or made again) while it is
/// open.
#[test]
fn a_deleted_saved_preset_keeps_what_custom_opened_with() {
    let (mut app, written) = app();
    app.run("flattener.presets.save", json!({"name": "Mine", "balance": 20})).unwrap();
    open_advanced(&mut app, json!({"compatibility": "1.3", "flattenerPreset": "Mine"}));
    let child = open_custom(&mut app);
    assert_eq!(number(&fields_of(&app, child)["balance"]), Some(20.0), "the saved preset's");
    app.run("flattener.presets.delete", json!({"name": "Mine"})).unwrap();
    pump(&mut app);
    set_at(&app, child, "balance", json!(30)).unwrap();
    confirm_id(&mut app, child);
    assert_eq!((fget(&app, "flattenerPreset"), number(&job_flattener(&app).unwrap()["balance"])), (json!(""), Some(30.0)));
    confirm(&mut app);
    assert!(written.borrow()[0].1.starts_with(b"%PDF-1.3"));

    // Whichever value Overprint shows it with, although the default preset keeps overprints.
    for (kept, overprint) in [(false, "preserve"), (true, "discard")] {
        app.run("flattener.presets.save", json!({"name": "Mine", "balance": 20, "preserveOverprints": kept})).unwrap();
        open_advanced(&mut app, json!({"compatibility": "1.3", "flattenerPreset": "Mine", "advanced": {"overprint": overprint}}));
        let child = open_custom(&mut app);
        assert_eq!(fields_of(&app, child)["preserveOverprints"], json!(false), "shown as written ({overprint})");
        app.run("flattener.presets.delete", json!({"name": "Mine"})).unwrap();
        pump(&mut app);
        confirm_id(&mut app, child);
        assert_eq!(job_flattener(&app).unwrap()["preserveOverprints"], json!(kept), "{overprint}");
        cancel(&mut app);
    }

    // Deleted and made again under the same name with the other overprint value.
    app.run("flattener.presets.save", json!({"name": "Mine", "balance": 20, "preserveOverprints": false})).unwrap();
    open_advanced(&mut app, json!({"compatibility": "1.3", "flattenerPreset": "Mine", "advanced": {"overprint": "preserve"}}));
    let child = open_custom(&mut app);
    app.run("flattener.presets.delete", json!({"name": "Mine"})).unwrap();
    app.run("flattener.presets.save", json!({"name": "Mine", "balance": 20, "preserveOverprints": true})).unwrap();
    pump(&mut app);
    confirm_id(&mut app, child);
    assert_eq!(job_flattener(&app).unwrap()["preserveOverprints"], json!(false), "the option it opened with wins");
}

/// A flattener preset named in another case opens as the listed name, not as [Custom].
#[test]
fn flattener_preset_shows_a_name_given_in_any_case() {
    let (mut app, _) = app();
    app.run("flattener.presets.save", json!({"name": "Mine", "balance": 20})).unwrap();
    for (given, shown) in [("MINE", "Mine"), ("HIGH RESOLUTION", "High Resolution")] {
        open_advanced(&mut app, json!({"compatibility": "1.3", "flattenerPreset": given}));
        assert_eq!(fget(&app, "flattenerPreset"), shown, "{given}");
        assert_eq!(job_flattener(&app), None, "{given}: not custom");
        cancel(&mut app);
    }
}

#[test]
fn save_pdf_opens_with_the_flattener_options_given_and_refuses_bad_ones() {
    let (mut app, _) = app();
    app.run("ui.savePdfDialog", json!({"compatibility": "1.3", "flattener": {"lineArtPpi": 600}})).unwrap();
    assert_eq!(job_flattener(&app).map(|o| number(&o["lineArtPpi"])), Some(Some(600.0)));
    cancel(&mut app);
    for bad in [json!({"bogus": 1}), json!(5), json!({"gradientPpi": 9000})] {
        assert!(app.run("ui.savePdfDialog", json!({"flattener": bad})).is_err(), "{bad}");
        assert!(!is_open(&app), "{bad}");
    }
}
