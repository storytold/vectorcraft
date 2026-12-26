use std::cell::RefCell;
use std::rc::Rc;

use serde_json::{Value, json};
use vectorcraft_engine::Session;

use super::super::tests_export::save_panel;
use super::*;
use crate::Services;
use craft::ui::dialog::{DialogHost, DialogId, HeldOk};
use craft::ui::patterns::form_dialogs::{DialogFields, HostedParamDialog, HostedPdfExport, ParamDialog, PdfExportWords};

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
    let ctx = app.ui_ctx.clone().expect("a UI context");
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
    let ctx = app.ui_ctx.clone().expect("a UI context");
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
    let ctx = app.ui_ctx.clone().expect("a UI context");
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

fn line_count(text: &str) -> usize {
    text.lines().count()
}

/// The flattener options the pending save carries, as JSON.
fn job_flattener(app: &VectorcraftApp) -> Option<Value> {
    let job = app.save_pdf.as_ref().and_then(|o| o.job.as_ref()).expect("a pending save");
    job.flattener.as_ref().map(|o| serde_json::to_value(o).unwrap())
}

/// `ui.pdfSummary.save` writes the Summary as the dialog shows it, as UTF-8 text with LF line
/// endings. The dialog stays open and the document does not change.
#[test]
fn save_summary_writes_the_summary_as_text() {
    let (mut app, written) = app();
    app.run("file.export.pdf", json!({})).unwrap();
    let before = summary(&app);
    set_field(&app, "thumbnails", json!(true));
    set_field(&app, "security.printing", json!("low"));
    let revision = app.session.active().unwrap().revision;
    let path = "/tmp/Ünïcode (1) summary.txt";
    let r = app.run(SAVE_SUMMARY, json!({"path": path})).unwrap();
    assert_eq!(r["path"], path, "the path is used as given");
    let w = written.borrow();
    assert_eq!(w.len(), 1);
    assert_eq!(w[0].0, path);
    assert_eq!(r["bytes"], w[0].1.len());
    let text = String::from_utf8(w[0].1.clone()).expect("UTF-8");
    assert!(!text.contains('\r') && text.ends_with('\n'), "LF line endings: {text:?}");
    assert!(line_count(&text) > line_count(&before), "changed options and a warning add lines: {text}");
    assert!(is_open(&app), "the dialog stays open");
    assert_eq!(app.session.active().unwrap().revision, revision, "the document does not change");
    assert!(app.ui.status.contains(path), "{}", app.ui.status);
}

/// A text option whose value holds CRLF or CR line breaks is written with LF line breaks, so the
/// file has one kind of line ending.
#[test]
fn save_summary_writes_line_breaks_in_values_as_lf() {
    let (mut app, written) = app();
    app.run("file.export.pdf", json!({})).unwrap();
    set_field(&app, "output.outputCondition", json!("first\r\nsecond\rthird"));
    app.run(SAVE_SUMMARY, json!({"path": "/tmp/summary.txt"})).unwrap();
    let text = String::from_utf8(written.borrow()[0].1.clone()).unwrap();
    assert!(!text.contains('\r'), "LF line endings: {text:?}");
    assert!(text.contains("first\nsecond\nthird\n"), "{text:?}");
}

/// The preset editor's Summary is saved too, measured against the app's default preset, and the
/// editor stays open.
#[test]
fn save_summary_writes_the_preset_editors_summary() {
    let (mut app, written) = app();
    open_preset(&mut app, &json!({})).unwrap();
    let untouched = save_summary_to(&mut app, &written, "/tmp/preset summary.txt");
    set_field(&app, "thumbnails", json!(true));
    let changed = save_summary_to(&mut app, &written, "/tmp/preset summary.txt");
    assert!(line_count(&changed) > line_count(&untouched), "{changed}");
    set_field(&app, "thumbnails", json!(false));
    assert_eq!(save_summary_to(&mut app, &written, "/tmp/preset summary.txt"), untouched);
    assert!(is_open(&app) && fields(&app).get("name").is_some(), "the editor stays open");
}

/// A path that is empty or not a string, and no Save PDF dialog open, are errors that write
/// nothing.
#[test]
fn save_summary_refuses_a_bad_path_and_a_closed_dialog() {
    let (mut app, written) = app();
    assert_eq!(app.run(SAVE_SUMMARY, json!({"path": "/tmp/s.txt"})).unwrap_err(), "the Save PDF dialog is not open");
    app.run("file.export.pdf", json!({})).unwrap();
    assert_eq!(app.run(SAVE_SUMMARY, json!({"path": ""})).unwrap_err(), "path is empty");
    assert_eq!(app.run(SAVE_SUMMARY, json!({"path": "  "})).unwrap_err(), "path is empty");
    assert_eq!(app.run(SAVE_SUMMARY, json!({"path": 5})).unwrap_err(), "`path` must be a string");
    assert!(written.borrow().is_empty());
    assert!(is_open(&app));
}

/// The command needs a path: omitted or null, it is an error that shows no save panel and writes
/// nothing.
#[test]
fn save_summary_requires_a_path() {
    let (mut app, written) = app();
    let asked: Rc<RefCell<usize>> = Rc::default();
    let a = asked.clone();
    save_panel(&mut app, move |pick| {
        *a.borrow_mut() += 1;
        Some(format!("/tmp/{}", pick.file_name.as_deref().unwrap_or_default()))
    });
    app.run("file.export.pdf", json!({})).unwrap();
    assert_eq!(app.run(SAVE_SUMMARY, json!({})).unwrap_err(), "missing `path`");
    assert_eq!(app.run(SAVE_SUMMARY, json!({"path": null})).unwrap_err(), "missing `path`");
    assert_eq!(*asked.borrow(), 0, "no save panel");
    assert!(written.borrow().is_empty());
    assert!(is_open(&app));
}

/// The pump hands the replaced saved preset to the dialog, so the Summary compares with the new
/// values.
#[test]
fn save_summary_compares_against_a_replaced_preset() {
    let (mut app, written) = app();
    app.run("pdf.preset.save", json!({"name": "Mine", "thumbnails": true})).unwrap();
    app.run("ui.savePdfDialog", json!({"preset": "Mine"})).unwrap();
    set_field(&app, "thumbnails", json!(false));
    pump(&mut app);
    let differs = save_summary_to(&mut app, &written, "/tmp/a.txt");
    app.run("pdf.preset.save", json!({"name": "Mine", "thumbnails": false})).unwrap();
    pump(&mut app);
    let matches = save_summary_to(&mut app, &written, "/tmp/b.txt");
    assert!(line_count(&differs) > line_count(&matches), "{differs}\n{matches}");
    cancel(&mut app);
    app.run("ui.savePdfDialog", json!({"preset": "Mine"})).unwrap();
    assert_eq!(matches, save_summary_to(&mut app, &written, "/tmp/c.txt"), "compared against the replaced preset");
}

/// A preset replaced with no frame before `ui.pdfSummary.save` is still the one the Summary compares with.
#[test]
fn save_summary_compares_against_a_preset_replaced_since_the_last_frame() {
    let (mut app, written) = app();
    app.run("pdf.preset.save", json!({"name": "Mine", "thumbnails": true})).unwrap();
    app.run("ui.savePdfDialog", json!({"preset": "Mine"})).unwrap();
    set_field(&app, "thumbnails", json!(false));
    pump(&mut app);
    let differs = save_summary_to(&mut app, &written, "/tmp/a.txt");
    app.run("pdf.preset.save", json!({"name": "Mine", "thumbnails": false})).unwrap();
    let matches = save_summary_to(&mut app, &written, "/tmp/b.txt");
    assert!(line_count(&differs) > line_count(&matches), "{differs}\n{matches}");
    cancel(&mut app);
    app.run("ui.savePdfDialog", json!({"preset": "Mine"})).unwrap();
    assert_eq!(matches, save_summary_to(&mut app, &written, "/tmp/c.txt"), "compared against the replaced preset");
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

/// The settings are checked again when the saved flattener preset the dialog names is deleted while
/// the dialog stays open: they are then refused, and nothing is written.
#[test]
fn save_summary_sees_a_deleted_flattener_preset() {
    let (mut app, written) = app();
    app.run("flattener.presets.save", json!({"name": "Mine Flat", "preset": "Low Resolution"})).unwrap();
    // The flattener preset is only editable where the save flattens: PDF 1.3.
    app.run("ui.savePdfDialog", json!({"compatibility": "1.3"})).unwrap();
    set_field(&app, "flattenerPreset", json!("Mine Flat"));
    app.run(SAVE_SUMMARY, json!({"path": "/tmp/a.txt"})).unwrap();
    app.run("flattener.presets.delete", json!({"name": "Mine Flat"})).unwrap();
    pump(&mut app);
    let e = app.run(SAVE_SUMMARY, json!({"path": "/tmp/b.txt"})).unwrap_err();
    assert!(e.contains("Mine Flat"), "the deleted preset is refused: {e}");
    assert_eq!(written.borrow().len(), 1, "nothing written for the deleted preset");
}

/// The settings are checked again when a loaded profile the dialog converts to is removed while the
/// dialog stays open: they are then refused, and nothing is written.
#[test]
fn save_summary_sees_a_removed_profile() {
    if !crate::testing::in_own_process("dialogs::save_pdf::tests::save_summary_sees_a_removed_profile") {
        return;
    }
    let name = "Summary Stamp CMYK";
    let path = vectorcraft_testkit::temp_dir("save-summary-profile").join("stamp.icc");
    std::fs::write(&path, crate::testing::named_cmyk_profile(name)).unwrap();
    let (mut app, written) = app();
    assert_eq!(app.run("color.loadProfile", json!({"path": path.to_str().unwrap()})).unwrap()["name"], name);
    app.run("file.export.pdf", json!({})).unwrap();
    set_field(&app, "output.conversion", json!("destination"));
    set_field(&app, "output.destination", json!(name));
    app.run(SAVE_SUMMARY, json!({"path": "/tmp/a.txt"})).unwrap();
    app.run("color.removeProfile", json!({"name": name})).unwrap();
    pump(&mut app);
    let e = app.run(SAVE_SUMMARY, json!({"path": "/tmp/b.txt"})).unwrap_err();
    assert!(e.contains(name), "the removed profile is refused: {e}");
    assert_eq!(written.borrow().len(), 1, "nothing written for the removed profile");
}

/// With the desktop's file writer: a file already at the path is replaced whole, a folder's path
/// is an error that leaves the folder as it was, and under automation write roots a path outside
/// them is refused without writing.
#[test]
fn save_summary_writes_files_on_disk_within_the_automation_roots() {
    let base = std::env::temp_dir().join(format!("vc-pdf-summary-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&base);
    for d in ["out", "outside"] {
        std::fs::create_dir_all(base.join(d)).unwrap();
    }
    let roots = vectorcraft_engine::file_access::AutomationRoots::new(&[], &[&base.join("out")]).unwrap();
    let services = Services {
        write: Some(Box::new(|p: &str, b: &[u8]| vectorcraft_format::write_atomic(std::path::Path::new(p), b).map_err(|e| e.to_string()))),
        ..Default::default()
    };
    let mut app = crate::testing::windowed(VectorcraftApp::new(Session::new(), services).with_automation_roots(roots.clone()));
    app.run("file.new", json!({"width": 120, "height": 90})).unwrap();
    app.run("file.export.pdf", json!({})).unwrap();
    // The Summary lists the changed options: one gives it a line.
    set_field(&app, "thumbnails", json!(true));
    let mut save = |path: &std::path::Path| {
        let p = json!({"path": path.to_string_lossy()});
        vectorcraft_engine::file_access::confine(roots.as_ref(), || app.run(SAVE_SUMMARY, p))
    };
    let file = base.join("out").join("Ünïcode (1), summary.txt");
    std::fs::write(&file, "an older file, longer than the summary\n".repeat(40)).unwrap();
    save(&file).unwrap();
    let text = std::fs::read_to_string(&file).unwrap();
    assert!(!text.contains("an older file") && text.ends_with('\n'), "replaced whole: {text:?}");
    assert!(save(&base.join("out")).is_err(), "a folder is not a file");
    assert!(base.join("out").is_dir() && file.is_file());
    let outside = base.join("outside").join("summary.txt");
    assert!(save(&outside).is_err(), "outside the write roots");
    assert!(!outside.exists());
    let _ = std::fs::remove_dir_all(&base);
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
    app.run("file.export.pdf", json!({})).unwrap();
    let untouched = line_count(&summary(&app));
    set_field(&app, "thumbnails", json!(true));
    // The button is in the Summary section, which the user opens first.
    set_field(&app, "section", json!("summary"));
    press_save_summary(&mut app);
    let title = app.session.active().unwrap().title();
    let stem = std::path::Path::new(&title).file_stem().unwrap().to_string_lossy().into_owned();
    let name = format!("{stem} PDF Summary.txt");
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

#[test]
fn confirm_runs_export_pdf_with_the_dialog_options() {
    let (mut app, written) = app();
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
    let url = app.pending_url.take().expect("View PDF after Saving opens the file");
    assert!(url.starts_with("file:///") && url.ends_with("/tmp/out.pdf"), "the written file as a URL: {url}");
    assert!(app.ui.status.starts_with("Saved /tmp/out.pdf"), "{}", app.ui.status);
}

#[test]
fn save_pdf_and_summary_wait_for_the_drawing_that_opened_them() {
    let (mut app, written) = app();
    app.run("ui.savePdfDialog", json!({"path": "/tmp/out.pdf", "compatibility": "1.5"})).unwrap();
    app.run("file.new", json!({"width": 200, "height": 100})).unwrap();
    app.run("shape.rectangle", json!({"x": 10, "y": 10, "width": 50, "height": 40})).unwrap();
    set_field(&app, "section", json!("summary"));
    pump(&mut app);
    assert!(summary(&app).contains("original drawing"));
    let error = app.run(SAVE_SUMMARY, json!({"path": "/tmp/summary.txt"})).unwrap_err();
    assert!(error.contains("original drawing"), "{error}");
    confirm(&mut app);
    assert!(is_open(&app));
    assert!(written.borrow().is_empty());
    assert_eq!(fget(&app, "compatibility"), "1.5");

    app.run("document.activate", json!({"index": 0})).unwrap();
    pump(&mut app);
    assert!(!summary(&app).contains("original drawing"));
    confirm(&mut app);
    assert!(!is_open(&app));
    let w = written.borrow();
    assert_eq!(w.len(), 1);
    assert_eq!(w[0].0, "/tmp/out.pdf");
    assert_eq!(vectorcraft_pdf::import(&w[0].1).unwrap().artboards.len(), 3);
}

/// A Save PDF that fails keeps the dialog open (#6861); saving again, once it works, closes it.
#[test]
fn a_failed_save_says_why_in_the_dialog() {
    let (mut app, written) = app();
    app.run("ui.savePdfDialog", json!({"path": "/tmp/out.pdf"})).unwrap();
    set_field(&app, "artboards", json!("range"));
    set_field(&app, "range", json!("9"));
    confirm(&mut app);
    assert!(written.borrow().is_empty(), "nothing was written");
    assert!(is_open(&app), "the dialog stays open");
    set_field(&app, "range", json!("1"));
    confirm(&mut app);
    assert!(!is_open(&app));
    assert_eq!(written.borrow().len(), 1);
}

/// Opened for a page of the art's bounds (Export As with Use Artboards off), the dialog has no
/// artboard choice, and OK writes one page of the art's bounds with its options, a saved preset
/// and View PDF after Saving included.
#[test]
fn a_page_of_the_arts_bounds_has_no_artboards_section_and_takes_the_options() {
    let (mut app, written) = app();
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
    let url = app.pending_url.take().expect("View PDF after Saving opens the file");
    assert!(url.ends_with("/tmp/art.pdf"), "{url}");
}

/// Whether the last file written is a tagged PDF.
fn last_has_tags(written: &Log) -> bool {
    String::from_utf8_lossy(&written.borrow().last().expect("a written file").1).contains("/StructTreeRoot")
}

/// The dialog, which has no control for `tagged`, writes the tags it is opened with, a page of the art's bounds
/// included. Once a version without tags is chosen, the Summary and OK are refused and the dialog stays open.
#[test]
fn a_dialog_opened_with_tagged_writes_a_tagged_pdf() {
    let (mut app, written) = app();
    for (given, tags) in [
        (json!({"path": "/tmp/t.pdf", "tagged": true}), true),
        (json!({"path": "/tmp/t.pdf", "tagged": true, "useArtboards": false}), true),
        (json!({"path": "/tmp/t.pdf", "tagged": false}), false),
        (json!({"path": "/tmp/t.pdf"}), false),
    ] {
        let files = written.borrow().len();
        app.run("ui.savePdfDialog", given.clone()).unwrap();
        confirm(&mut app);
        assert!(!is_open(&app), "{given}: closes after saving");
        assert_eq!(written.borrow().len(), files + 1, "{given}: writes one file");
        assert_eq!(last_has_tags(&written), tags, "{given}");
    }
    app.run("ui.savePdfDialog", json!({"path": "/tmp/t.pdf", "tagged": true})).unwrap();
    let files = written.borrow().len();
    set_field(&app, "compatibility", json!("1.3"));
    let e = app.run(SAVE_SUMMARY, json!({"path": "/tmp/t.txt"})).unwrap_err();
    assert!(e.contains("PDF 1.4 or later"), "{e}");
    confirm(&mut app);
    assert!(is_open(&app), "OK is refused");
    assert_eq!(written.borrow().len(), files, "nothing is written without the tags asked for");
    set_field(&app, "compatibility", json!("1.4"));
    confirm(&mut app);
    assert_eq!(written.borrow().len(), files + 1);
    assert!(last_has_tags(&written), "PDF 1.4 has them");
}

/// Save As of a document last saved as a tagged PDF writes the tags again.
#[test]
fn save_as_keeps_the_tags_of_the_last_save() {
    let (mut app, written) = app();
    app.run("file.saveAs", json!({"path": "/tmp/a.pdf", "options": {"tagged": true}})).unwrap();
    assert!(last_has_tags(&written), "the first save");
    io::ask_pdf_options(&mut app, SaveMode::SaveAs, "/tmp/b.pdf").unwrap();
    confirm(&mut app);
    assert_eq!(written.borrow().last().unwrap().0, "/tmp/b.pdf");
    assert!(last_has_tags(&written), "Save As through the dialog");
}

/// `tagged` that is not true or false, or that the file's version can't have, is refused, as
/// `document.exportPdf` refuses it, and no dialog opens.
#[test]
fn a_dialog_refuses_a_tagged_the_export_refuses() {
    let (mut app, _) = app();
    for (given, message) in [
        (json!({"tagged": null}), "tagged must be true or false"),
        (json!({"tagged": "true"}), "tagged must be true or false"),
        (json!({"tagged": true, "compatibility": "1.3"}), "PDF 1.4 or later"),
    ] {
        let e = app.run("ui.savePdfDialog", given.clone()).unwrap_err();
        assert!(e.contains(message), "{given}: {e}");
        assert!(!is_open(&app), "{given}: no dialog opens");
    }
}

/// `useArtboards` other than true, false or null is refused, as `document.exportPdf` refuses it,
/// and no dialog opens.
#[test]
fn a_use_artboards_that_is_not_true_or_false_is_refused() {
    let (mut app, _) = app();
    for bad in [json!("false"), json!(0), json!({})] {
        let e = app.run("ui.savePdfDialog", json!({"path": "/tmp/x.pdf", "useArtboards": bad})).unwrap_err();
        assert!(e.contains("useArtboards must be true or false"), "{bad}: {e}");
        assert!(!is_open(&app), "{bad}: no dialog opens");
    }
    for ok in [json!(true), json!(null)] {
        app.run("ui.savePdfDialog", json!({"path": "/tmp/x.pdf", "useArtboards": ok})).unwrap();
        assert_ne!(fget(&app, "artboards"), "artBounds", "{ok}: the artboards' dialog");
        cancel(&mut app);
    }
}

/// With Background Export on, a page of the art's bounds is written in the background, as Export
/// As writes its other formats.
#[test]
fn a_page_of_the_arts_bounds_is_written_in_the_background() {
    let written = std::sync::Arc::new(std::sync::Mutex::new(Vec::<(String, Vec<u8>)>::new()));
    let w = written.clone();
    let services = Services {
        write_shared: Some(std::sync::Arc::new(move |p: &str, b: &[u8]| {
            w.lock().unwrap().push((p.to_string(), b.to_vec()));
            Ok(())
        })),
        ..Default::default()
    };
    let mut app = crate::testing::windowed(VectorcraftApp::new(Session::new(), services));
    app.session.prefs.background_export = true;
    app.run("file.new", json!({"width": 120, "height": 90})).unwrap();
    app.run("shape.rectangle", json!({"x": 10, "y": 10, "width": 50, "height": 40})).unwrap();
    app.run("ui.savePdfDialog", json!({"path": "/tmp/bg.pdf", "useArtboards": false})).unwrap();
    confirm(&mut app);
    assert!(!is_open(&app));
    crate::background::wait_all(&mut app);
    let w = written.lock().unwrap();
    assert_eq!(w.len(), 1);
    assert_eq!(w[0].0, "/tmp/bg.pdf");
    assert_eq!(vectorcraft_pdf::import(&w[0].1).unwrap().artboards.len(), 1);
}

/// A document without a title of its own, saved to a file, is titled after that file in the PDF,
/// and viewers show the file name, with or without Use Artboards; one with its own title shows
/// that title.
#[test]
fn a_page_of_the_arts_bounds_shows_the_title_only_when_it_is_the_documents_own() {
    let (mut app, written) = app();
    app.session.doc_mut().unwrap().path = Some("/docs/Poster.vectorcraft".into());
    for artboards in [true, false] {
        app.run("ui.savePdfDialog", json!({"path": "/tmp/t.pdf", "useArtboards": artboards, "compression": {"compressText": false}})).unwrap();
        confirm(&mut app);
    }
    std::sync::Arc::make_mut(&mut app.session.doc_mut().unwrap().doc).title = "Spring Sale".into();
    app.run("ui.savePdfDialog", json!({"path": "/tmp/t.pdf", "useArtboards": false, "compression": {"compressText": false}})).unwrap();
    confirm(&mut app);
    let w = written.borrow();
    assert_eq!(w.len(), 3);
    let texts: Vec<String> = w.iter().map(|(_, b)| String::from_utf8_lossy(b).into_owned()).collect();
    for (pdf, artboards) in texts[..2].iter().zip([true, false]) {
        assert!(pdf.contains("/Title(Poster)"), "useArtboards {artboards}");
        assert!(!pdf.contains("/DisplayDocTitle true"), "useArtboards {artboards}");
    }
    assert!(texts[2].contains("/Title(Spring Sale)") && texts[2].contains("/DisplayDocTitle true"));
}

#[test]
fn changing_compression_dpi_does_not_encode_pdf_pages_on_the_ui_thread() {
    use std::io::Cursor;
    use std::sync::Arc;

    use craft::pdf::syntax::object::{Name, Object};
    use craft_geom::Affine;
    use image::{DynamicImage, ImageFormat, Rgb, RgbImage};
    use vectorcraft_doc::{ImageBlob, ImageObject, Node, NodeKind};

    if !crate::testing::in_own_process("dialogs::save_pdf::tests::changing_compression_dpi_does_not_encode_pdf_pages_on_the_ui_thread") {
        return;
    }
    let mut edit_page_counts = Vec::new();
    for with_image in [true, false] {
        let (mut app, written) = app();
        if with_image {
            const PIXELS: u32 = 2048;
            let rgb = RgbImage::from_fn(PIXELS, PIXELS, |x, y| Rgb([(x % 256) as u8, (y % 256) as u8, ((x * y) % 251) as u8]));
            let mut png = Cursor::new(Vec::new());
            DynamicImage::ImageRgb8(rgb).write_to(&mut png, ImageFormat::Png).unwrap();
            app.session
                .edit("Place", |doc, _| {
                    let key = "dpi-witness";
                    doc.images.insert(key.into(), ImageBlob::png(png.into_inner()));
                    let image = ImageObject {
                        key: key.into(),
                        width: PIXELS,
                        height: PIXELS,
                        xf: Affine::scale(72.0 / f64::from(PIXELS)),
                        link: None,
                        placement: Default::default(),
                        pixels: None,
                    };
                    let id = doc.alloc_id();
                    doc.insert(doc.default_layer(), 0, Node::new(id, NodeKind::Image(Box::new(image))))?;
                    Ok(())
                })
                .unwrap();
        }

        app.run(
            "ui.savePdfDialog",
            json!({
                "path": "/tmp/dpi-witness.pdf",
                "range": "1",
                "compression": {"color": {"downsample": "bicubic", "ppi": 300, "abovePpi": 450, "compression": "zip"}}
            }),
        )
        .unwrap();
        set_field(&app, "section", json!("compression"));
        pump(&mut app);

        let counts = [300, 150, 150].map(|ppi| {
            set_field(&app, "compression.color.ppi", json!(ppi));
            assert_eq!(fget(&app, "compression.color.ppi").as_f64(), Some(f64::from(ppi)));
            pages_on_this_thread(&mut app, pump)
        });
        assert!(written.borrow().is_empty(), "DPI edits never write the final file");
        edit_page_counts.push(counts);

        confirm(&mut app);
        let files = written.borrow();
        assert_eq!(files.len(), 1, "Export writes exactly one file");
        assert_eq!(files[0].0, "/tmp/dpi-witness.pdf");
        let pdf = craft::pdf::syntax::Pdf::new(Arc::new(files[0].1.clone())).unwrap();
        let sizes: Vec<_> = pdf
            .objects()
            .into_iter()
            .filter_map(|object| match object {
                Object::Stream(stream) if stream.dict().get::<Name<'_>>(b"Subtype").is_some_and(|name| name.as_ref() == b"Image") => {
                    Some((stream.dict().get::<u32>(b"Width").unwrap(), stream.dict().get::<u32>(b"Height").unwrap()))
                }
                _ => None,
            })
            .collect();
        assert_eq!(sizes, if with_image { vec![(150, 150)] } else { vec![] }, "Export uses the final DPI");
    }

    assert_eq!(edit_page_counts, [[0; 3]; 2], "same, changed, and repeated DPI should not encode on the UI thread, with or without an image");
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

/// Gives `app` a host whose jobs wait until the test runs them. Each frame installs the app's own host in the
/// window, so the held jobs go on that host.
fn holding_jobs(app: &mut VectorcraftApp) -> std::sync::Arc<HeldJobs> {
    // Wait for the installed fonts scan so its generation change cannot discard a held check between pumps.
    let _ = vectorcraft_text::FontDb::global().catalog().families();
    let jobs = std::sync::Arc::new(HeldJobs::default());
    app.host = std::sync::Arc::new(craft::host::Host::builder(app.host.app().clone()).i18n(crate::i18n::shared()).jobs(jobs.clone()).build());
    jobs
}

#[test]
fn a_summary_save_stops_when_automation_restores_an_option_between_frames() {
    if !crate::testing::in_own_process("dialogs::save_pdf::tests::a_summary_save_stops_when_automation_restores_an_option_between_frames") {
        return;
    }
    let (mut app, written) = app();
    let jobs = holding_jobs(&mut app);
    save_panel(&mut app, |_| Some("/tmp/restored-summary.txt".into()));
    app.run("ui.savePdfDialog", json!({"thumbnails": false})).unwrap();
    set_field(&app, "section", json!("summary"));
    press(&mut app, "Save Summary…");
    assert_eq!(jobs.count(), 1);

    dialog_set(&mut app, "thumbnails", json!(true));
    dialog_set(&mut app, "thumbnails", json!(false));
    jobs.run_all();
    pump(&mut app);
    assert!(app.ui.status.contains("Save Summary was canceled"), "{}", app.ui.status);
    assert!(written.borrow().is_empty());
    assert_eq!(jobs.count(), 1, "the restored options need a fresh check");

    // An option that a request changes and the window puts back before the next frame counts as changed too.
    press(&mut app, "Save Summary…");
    app.ui.status.clear();
    dialog_set(&mut app, "thumbnails", json!(true));
    set_field(&app, "thumbnails", json!(false));
    jobs.run_all();
    pump(&mut app);
    assert!(app.ui.status.contains("Save Summary was canceled"), "{}", app.ui.status);
    assert!(written.borrow().is_empty());

    press(&mut app, "Save Summary…");
    dialog_set(&mut app, "section", json!("general"));
    dialog_set(&mut app, "thumbnails", json!(false));
    let refused = dialog_request(
        &mut app,
        json!({
            "fields": [{"field": "thumbnails", "value": true}, {"field": "compression", "value": false}]
        }),
    );
    assert_eq!(refused["ok"], false);
    assert_eq!(fget(&app, "thumbnails"), false);
    dialog_set(&mut app, "section", json!("summary"));
    jobs.run_all();
    pump(&mut app);
    assert_eq!(jobs.count(), 0, "navigation, an unchanged value and rollback keep the check");
    assert_eq!(written.borrow().len(), 1);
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

/// With no drawing open, opening a drawing and closing it again cancels the preset editor's check and press.
#[test]
fn a_drawing_opened_and_closed_between_frames_drops_the_preset_editors_press() {
    if !crate::testing::in_own_process("dialogs::save_pdf::tests::a_drawing_opened_and_closed_between_frames_drops_the_preset_editors_press") {
        return;
    }
    for opens in [false, true] {
        let (mut app, written) = app();
        assert!(app.session.close_document(0));
        let jobs = holding_jobs(&mut app);
        save_panel(&mut app, |_| Some("/tmp/no-drawing-summary.txt".into()));
        app.run("ui.pdfPresetDialog", json!({})).unwrap();
        set_field(&app, "section", json!("summary"));
        press(&mut app, "Save Summary…");
        assert_eq!(jobs.count(), 1);

        if opens {
            app.run("file.new", json!({})).unwrap();
            app.run("file.close", json!({})).unwrap();
        }
        assert!(app.session.active().is_none());
        for _ in 0..2 {
            pump(&mut app);
            jobs.run_all();
        }
        pump(&mut app);
        assert_eq!(written.borrow().len() == 1, !opens, "opens a drawing: {opens}: {}", app.ui.status);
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

/// A check dropped before its worker starts holds up no later check, and its worker, when the host runs it, encodes no
/// page.
#[test]
fn a_check_dropped_before_its_worker_starts_encodes_nothing() {
    if !crate::testing::in_own_process("dialogs::save_pdf::tests::a_check_dropped_before_its_worker_starts_encodes_nothing") {
        return;
    }
    let (mut app, _) = app();
    let jobs = holding_jobs(&mut app);
    let open_summary = |app: &mut VectorcraftApp| {
        app.run("ui.savePdfDialog", json!({"path": "/tmp/out.pdf"})).unwrap();
        set_field(app, "section", json!("summary"));
        pump(app);
    };
    open_summary(&mut app);
    assert_eq!(jobs.count(), 1);
    cancel(&mut app);
    assert_eq!(pages_on_this_thread(&mut app, |_| jobs.run_all()), 0, "the dropped check's worker encodes no page");

    open_summary(&mut app);
    cancel(&mut app);
    open_summary(&mut app);
    assert_eq!(jobs.count(), 2, "the next check starts while the dropped one's worker has not started");
    assert!(pages_on_this_thread(&mut app, |_| jobs.run_all()) > 0, "a check that runs encodes its pages");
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

/// Saving a preset with the settings it already has keeps a pending press, which writes once its check ends.
#[test]
fn a_pending_save_summary_survives_a_preset_saved_unchanged() {
    if !crate::testing::in_own_process("dialogs::save_pdf::tests::a_pending_save_summary_survives_a_preset_saved_unchanged") {
        return;
    }
    for (command, same) in
        [("pdf.preset.save", json!({"name": "Mine", "thumbnails": false})), ("flattener.presets.save", json!({"name": "Mine", "lineArtPpi": 1200}))]
    {
        let (mut app, written) = app();
        app.run("pdf.preset.save", json!({"name": "Mine", "thumbnails": false})).unwrap();
        app.run("flattener.presets.save", json!({"name": "Mine", "lineArtPpi": 1200})).unwrap();
        let jobs = holding_jobs(&mut app);
        save_panel(&mut app, |_| Some("/tmp/unchanged-preset-summary.txt".into()));
        app.run("ui.savePdfDialog", json!({"path": "/tmp/out.pdf", "preset": "Mine", "compatibility": "1.3", "flattenerPreset": "Mine"})).unwrap();
        set_field(&app, "section", json!("summary"));
        press(&mut app, "Save Summary…");
        assert_eq!(jobs.count(), 1);

        let revision = app.session.export_presets_revision();
        app.run(command, same).unwrap();
        assert_eq!(app.session.export_presets_revision(), revision, "{command} with the same settings is no change");
        jobs.run_all();
        pump(&mut app);
        assert_eq!(written.borrow().len(), 1, "{command} with the same settings keeps the press: {}", app.ui.status);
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

/// A profile refresh keeps a pending Save Summary… press waiting for the current check.
#[test]
fn a_pending_save_summary_survives_a_profile_refresh() {
    if !crate::testing::in_own_process("dialogs::save_pdf::tests::a_pending_save_summary_survives_a_profile_refresh") {
        return;
    }
    use vectorcraft_color::cms;

    let (mut app, written) = app();
    let jobs = holding_jobs(&mut app);
    save_panel(&mut app, |_| Some("/tmp/refreshed-summary.txt".into()));
    app.run("ui.savePdfDialog", json!({"path": "/tmp/out.pdf"})).unwrap();
    set_field(&app, "section", json!("summary"));
    press(&mut app, "Save Summary…");
    assert_eq!(jobs.count(), 1);

    cms::register_icc(&cms::icc_bytes(cms::DISPLAY_P3).unwrap(), Some("Summary Refresh RGB".into())).unwrap();
    jobs.run_all();
    pump(&mut app);
    assert!(written.borrow().is_empty(), "the press still waits for the current check");
    assert_eq!(jobs.count(), 1);
    jobs.run_all();
    pump(&mut app);

    let written = written.borrow();
    assert_eq!(written.len(), 1);
    assert_eq!(written[0].0, "/tmp/refreshed-summary.txt");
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

/// Save Summary… pressed under automation write roots, with the check still running: the write that follows
/// the check, on a later frame, stays inside the roots of the press.
#[test]
fn a_deferred_save_summary_stays_within_the_automation_roots_of_its_press() {
    if !crate::testing::in_own_process("dialogs::save_pdf::tests::a_deferred_save_summary_stays_within_the_automation_roots_of_its_press") {
        return;
    }
    let base = std::env::temp_dir().join(format!("vc-pdf-deferred-summary-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&base);
    for d in ["out", "outside"] {
        std::fs::create_dir_all(base.join(d)).unwrap();
    }
    let roots = vectorcraft_engine::file_access::AutomationRoots::new(&[], &[&base.join("out")]).unwrap();
    let (mut app, _) = app();
    // The desktop's file writer, which refuses a path outside the roots in force.
    app.services.write = Some(Box::new(|p: &str, b: &[u8]| {
        vectorcraft_engine::file_access::check_write(p)
            .and_then(|()| vectorcraft_format::write_atomic(std::path::Path::new(p), b).map_err(|e| e.to_string()))
    }));
    let jobs = holding_jobs(&mut app);
    app.run("ui.savePdfDialog", json!({"path": "/tmp/out.pdf"})).unwrap();
    set_field(&app, "section", json!("summary"));
    // A refused write opens a message over the dialog, so the path inside the roots goes first.
    for (thumbnails, folder, writes) in [(true, "out", true), (false, "outside", false)] {
        // A field changed with the press: the press starts the check of the new fields.
        set_field(&app, "thumbnails", json!(thumbnails));
        let file = base.join(folder).join("summary.txt");
        let answer = file.to_string_lossy().into_owned();
        save_panel(&mut app, move |_| Some(answer.clone()));
        vectorcraft_engine::file_access::confine(roots.as_ref(), || press(&mut app, "Save Summary…"));
        assert_eq!(jobs.count(), 1, "the check runs");
        assert!(!file.exists(), "nothing is written before the check ends");
        jobs.run_all();
        pump(&mut app);
        assert_eq!(file.exists(), writes, "a path in {folder}: {}", app.ui.status);
    }
    let _ = std::fs::remove_dir_all(&base);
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

/// A stale worker delays the pressed Summary's check, which reads links under the press's roots.
#[test]
fn a_deferred_summary_check_reads_under_the_roots_of_its_press() {
    if !crate::testing::in_own_process("dialogs::save_pdf::tests::a_deferred_summary_check_reads_under_the_roots_of_its_press") {
        return;
    }
    use vectorcraft_engine::file_access::{AutomationRoots, confine, unconfined};

    let dir = vectorcraft_testkit::TempDir::new("pdf-summary-link");
    let (mut app, written) = app();
    place_summary_link(&mut app, &dir.join("linked.png"));
    let roots = AutomationRoots::new(&[], &[dir.as_ref()]).unwrap();
    let answer = dir.join("summary.txt").to_string_lossy().into_owned();
    let jobs = holding_jobs(&mut app);
    save_panel(&mut app, move |_| Some(answer.clone()));
    app.run("ui.savePdfDialog", json!({"path": "/tmp/out.pdf"})).unwrap();
    set_field(&app, "section", json!("summary"));
    unconfined(|| pump(&mut app));
    assert_eq!(jobs.count(), 1, "{}", summary(&app));

    set_field(&app, "thumbnails", json!(true));
    confine(roots.as_ref(), || press(&mut app, "Save Summary…"));
    assert_eq!(jobs.count(), 1, "the replacement waits for the stale check");
    assert!(written.borrow().is_empty());
    jobs.run_all();
    unconfined(|| pump(&mut app));
    assert_eq!(jobs.count(), 1, "the deferred check has started");
    jobs.run_all();
    unconfined(|| pump(&mut app));

    let written = written.borrow();
    assert_eq!(written.len(), 1);
    let text = String::from_utf8_lossy(&written[0].1);
    assert!(text.contains("linked image output as its preview"), "{text}");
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

/// The worker reports the fallback color space in effect when the check starts.
#[test]
fn the_document_check_keeps_its_color_context() {
    if !crate::testing::in_own_process("dialogs::save_pdf::tests::the_document_check_keeps_its_color_context") {
        return;
    }
    use vectorcraft_color::cms::{self, ColorSettings, DISPLAY_P3, SRGB};

    let (mut app, _) = app();
    let missing = "Unavailable PDF Summary Test Profile";
    app.session
        .edit("Assign profile", |doc, _| {
            doc.color_profiles.rgb = Some(missing.into());
            Ok(())
        })
        .unwrap();
    let context = |rgb: &str| Arc::new(cms::Cms::new(&ColorSettings { rgb: rgb.into(), ..Default::default() }).unwrap());
    let jobs = holding_jobs(&mut app);
    app.run("ui.savePdfDialog", json!({"path": "/tmp/out.pdf"})).unwrap();
    set_field(&app, "section", json!("summary"));
    cms::with_active(context(DISPLAY_P3), || pump(&mut app));
    assert_eq!(jobs.count(), 1);
    cms::with_active(context(SRGB), || jobs.run_all());
    // The settings the check started with are in use again, in a context of their own: its result still counts.
    cms::with_active(context(DISPLAY_P3), || pump(&mut app));

    let text = summary(&app);
    assert!(text.lines().any(|line| line.contains(missing) && line.contains(DISPLAY_P3)), "{text}");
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
    app.run("ui.savePdfDialog", json!({"path": "/tmp/w.pdf"})).unwrap();
    set_field(&app, "security.printing", json!("low"));
    confirm(&mut app);
    assert!(app.ui.status.contains("1 note:") && app.ui.status.contains("permissions"), "{}", app.ui.status);
    assert!(app.pending_url.is_none(), "not opened unless asked");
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

/// A placed image whose pixel data can't be decoded is left out of the PDF, and the status bar
/// shows the note raster exports give.
#[test]
fn an_image_that_couldnt_be_decoded_is_named_in_the_status() {
    let (mut app, written) = app();
    // A PNG whose header reads but whose pixel data is cut short.
    let mut png = vec![];
    {
        let __dyn: image::DynamicImage = (image::RgbaImage::from_pixel(64, 32, image::Rgba([200, 30, 30, 255]))).into();
        let (__w, __h) = (__dyn.width(), __dyn.height());
        let (__layout, __sample, __raw) = match __dyn {
            image::DynamicImage::ImageLuma8(b) => (craft_image_codecs::ChannelLayout::Gray, craft_image_codecs::SampleType::U8, b.into_raw()),
            image::DynamicImage::ImageLumaA8(b) => (craft_image_codecs::ChannelLayout::GrayA, craft_image_codecs::SampleType::U8, b.into_raw()),
            image::DynamicImage::ImageRgb8(b) => (craft_image_codecs::ChannelLayout::Rgb, craft_image_codecs::SampleType::U8, b.into_raw()),
            image::DynamicImage::ImageRgba8(b) => (craft_image_codecs::ChannelLayout::Rgba, craft_image_codecs::SampleType::U8, b.into_raw()),
            image::DynamicImage::ImageLuma16(b) => (
                craft_image_codecs::ChannelLayout::Gray,
                craft_image_codecs::SampleType::U16,
                b.into_raw().into_iter().flat_map(|s| s.to_ne_bytes()).collect(),
            ),
            image::DynamicImage::ImageLumaA16(b) => (
                craft_image_codecs::ChannelLayout::GrayA,
                craft_image_codecs::SampleType::U16,
                b.into_raw().into_iter().flat_map(|s| s.to_ne_bytes()).collect(),
            ),
            image::DynamicImage::ImageRgb16(b) => (
                craft_image_codecs::ChannelLayout::Rgb,
                craft_image_codecs::SampleType::U16,
                b.into_raw().into_iter().flat_map(|s| s.to_ne_bytes()).collect(),
            ),
            image::DynamicImage::ImageRgba16(b) => (
                craft_image_codecs::ChannelLayout::Rgba,
                craft_image_codecs::SampleType::U16,
                b.into_raw().into_iter().flat_map(|s| s.to_ne_bytes()).collect(),
            ),
            other => (craft_image_codecs::ChannelLayout::Rgba, craft_image_codecs::SampleType::U8, other.into_rgba8().into_raw()),
        };
        let __cimg = craft_image_codecs::Image::from_raw(__w, __h, __layout, __sample, __raw).unwrap();
        craft_image_codecs::encode(&__cimg, craft_image_codecs::Format::Png, &craft_image_codecs::EncodeOptions::default())
            .map(|__b| png.extend_from_slice(&__b))
    }
    .unwrap();
    // The image is placed on the first artboard.
    vectorcraft_testkit::fixtures::place_cut_png(&mut app.session, &png, json!({"at": [60, 50]}));
    app.run("ui.savePdfDialog", json!({"path": "/tmp/cut.pdf"})).unwrap();
    confirm(&mut app);
    assert_eq!(app.ui.status, "Saved /tmp/cut.pdf with 1 note: an image couldn't be decoded and is missing from the picture");
    assert_eq!(written.borrow().len(), 1);
}

#[test]
fn presets_reset_the_settings_and_fields_fall_back_to_defaults() {
    let (mut app, _) = app();
    app.run("ui.savePdfDialog", json!({"compatibility": "1.4", "marks": {"trim": true}})).unwrap();
    assert_eq!(fget(&app, "compatibility"), "1.4");
    assert_eq!(fget(&app, "marks.weight"), 0.25, "the rest of a section keeps its defaults");
    set_field(&app, "preset", json!(vectorcraft_pdf::default_preset_name(APP)));
    assert_eq!(fget(&app, "compatibility"), "1.7");
    assert_eq!(fget(&app, "marks.trim"), false);
    cancel(&mut app);
    assert!(app.run("ui.savePdfDialog", json!({"compatibility": "1.0"})).is_err(), "bad options are refused");
    assert!(!is_open(&app));
}

/// `ui.dialog.set` with `params` as a control request, and its reply.
fn dialog_request(app: &mut VectorcraftApp, params: Value) -> Value {
    let ctx = app.ui_ctx.clone().expect("a UI context");
    let (req, _) = craft::automation::ControlRequest::new("ui.dialog.set", params);
    let craft::automation::Reply::Done(r) = crate::control::handle(app, &ctx, &req) else { panic!("ui.dialog.set answered later") };
    r
}

/// The four bleed sides the dialog shows: top, bottom, left, right.
fn bleed_sides(app: &VectorcraftApp) -> [Value; 4] {
    ["top", "bottom", "left", "right"].map(|side| fget(app, &format!("bleed.{side}")))
}

/// A settings object `ui.dialog.set` sets changes only the options it holds: the others keep the dialog's values,
/// so linking the bleed gives every side the top value the dialog shows.
#[test]
fn a_settings_object_keeps_the_options_it_leaves_out() {
    let (mut app, _) = app();
    app.run("pdf.preset.save", json!({"name": "Uneven", "bleed": {"top": 3, "bottom": 5, "left": 3, "right": 3}})).unwrap();
    app.run("pdf.preset.save", json!({"name": "Marked", "marks": {"trim": true, "offset": 9}})).unwrap();
    app.run("pdf.preset.save", json!({"name": "Low", "compression": {"color": {"ppi": 123}}})).unwrap();
    app.run("ui.savePdfDialog", json!({"preset": "Uneven"})).unwrap();

    dialog_set(&mut app, "bleed", json!({"useDocument": false}));
    assert_eq!(bleed_sides(&app), [3.0, 5.0, 3.0, 3.0].map(Value::from), "the sides left out keep their values");
    dialog_set(&mut app, "bleedLinked", json!(true));
    assert_eq!(bleed_sides(&app), [3.0; 4].map(Value::from), "linking gives every side the top value");
    dialog_set(&mut app, "bleed", json!({"bottom": 5}));
    assert_eq!(bleed_sides(&app), [3.0, 5.0, 3.0, 3.0].map(Value::from), "only the side set changes");
    let r = dialog_request(&mut app, json!({"fields": [{"field": "bleed", "value": {"top": 4}}, {"field": "bleed", "value": {"left": 6}}]}));
    assert_eq!(r["ok"], true, "{r}");
    assert_eq!(bleed_sides(&app), [4.0, 5.0, 6.0, 3.0].map(Value::from), "each object of a list builds on the one before");

    // Every settings object, not only the bleed.
    set_field(&app, "preset", json!("Marked"));
    dialog_set(&mut app, "marks", json!({"weight": 0.5}));
    assert_eq!((fget(&app, "marks.trim"), fget(&app, "marks.offset"), fget(&app, "marks.weight")), (json!(true), json!(9.0), json!(0.5)));

    // An object inside a settings object, set whole or by its dotted name.
    set_field(&app, "preset", json!("Low"));
    dialog_set(&mut app, "compression", json!({"color": {}, "compressText": false}));
    assert_eq!((fget(&app, "compression.color.ppi"), fget(&app, "compression.compressText")), (json!(123.0), json!(false)));
    dialog_set(&mut app, "compression.color", json!({"abovePpi": 200}));
    assert_eq!((fget(&app, "compression.color.ppi"), fget(&app, "compression.color.abovePpi")), (json!(123.0), json!(200.0)));

    // A value that isn't an object is refused, and the dialog stays as it was.
    let before = fields(&app);
    for bad in [json!(5), json!("3 mm"), json!([false, 3, 3, 3, 3]), Value::Null] {
        let r = dialog_request(&mut app, json!({"field": "bleed", "value": bad}));
        assert_eq!(r["ok"], false, "{bad}: {r}");
        assert!(r["error"].as_str().is_some_and(|e| e.contains("`bleed` must be an object of options")), "{bad}: {r}");
        assert_eq!(fields(&app), before, "{bad}");
    }
}

/// The Save PDF key, fields and values in docs/control-protocol.md that the test's requests use.
const CONTROL_PDF: [&str; 4] =
    ["Save PDF dialog (`pdf-export`", "`artboards` (`all` or `range`) and `range`", "`section` (`general`, `compression`, `marks`", "`bleedLinked`"];

#[test]
fn the_documented_artboards_section_and_bleed_link_fields_set_save_pdf() {
    crate::testing::assert_documented("docs/control-protocol.md", include_str!("../../../../../docs/control-protocol.md"), &CONTROL_PDF);
    let (mut app, _) = app();
    app.run("pdf.preset.save", json!({"name": "Uneven", "bleed": {"useDocument": false, "top": 3, "bottom": 5, "left": 7, "right": 9}})).unwrap();
    app.run("ui.savePdfDialog", json!({"preset": "Uneven"})).unwrap();
    let before = bleed_sides(&app);
    assert_eq!(before, [3.0, 5.0, 7.0, 9.0].map(Value::from));
    assert_eq!(fget(&app, "bleed.useDocument"), false);
    assert_eq!(fget(&app, "bleedLinked"), false);
    for (field, value) in [("artboards", json!("range")), ("range", json!("1,3")), ("section", json!("marks")), ("bleedLinked", json!(true))] {
        let r = crate::testing::control_reply(&mut app, "ui.dialog.set", json!({"field": field, "value": value}));
        assert_eq!(r["ok"], true, "ui.dialog.set {field} {value} is refused: {r}");
    }
    assert_eq!(
        bleed_sides(&app),
        [before[0].clone(), before[0].clone(), before[0].clone(), before[0].clone()],
        "linking gives every side the top value"
    );
    let ctx = app.ui_ctx.clone().unwrap();
    let listed = crate::control::inspect(&app, &ctx)["dialogs"].as_array().and_then(|d| d.last().cloned()).expect("Save PDF is listed");
    assert_eq!(listed["key"], PDF_KEY, "{listed}");
    let f = &listed["fields"];
    assert_eq!(
        (f["artboards"].clone(), f["range"].clone(), f["section"].clone(), f["bleedLinked"].clone()),
        (json!("range"), json!("1,3"), json!("marks"), json!(true))
    );
}

/// Save PDF lists no `__` field for the artboards, the section, the bleed link, the art bounds or a preset name:
/// `ui.dialog.set` of each is refused and changes nothing, and the documented fields stand in for them.
#[test]
fn save_pdf_takes_none_of_the_undocumented_dialog_fields() {
    crate::testing::assert_documented("docs/control-protocol.md", include_str!("../../../../../docs/control-protocol.md"), &CONTROL_PDF);
    let (mut app, _) = app();
    app.run("ui.savePdfDialog", json!({})).unwrap();
    let before = fields(&app);
    for (field, value) in [
        ("__savePresetAs", json!("Proofs")),
        ("__allArtboards", json!(false)),
        ("__section", json!("Marks and Bleeds")),
        ("__bleedLinked", json!(true)),
        ("__artBounds", json!(true)),
    ] {
        assert!(before.get(field).is_none(), "Save PDF lists {field}: {before}");
        let r = crate::testing::control_reply(&mut app, "ui.dialog.set", json!({"field": field, "value": value}));
        assert_eq!(r["ok"], false, "Save PDF takes {field}: {r}");
        assert_eq!(r["error"], format!("unknown field `{field}`"), "{r}");
    }
    assert_eq!(fields(&app), before, "the refused fields change nothing");
    assert!(app.session.prefs.pdf_presets.is_empty(), "no preset was saved");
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

/// The preset editor's settings objects keep the options they leave out too.
#[test]
fn a_settings_object_in_the_preset_editor_keeps_the_options_it_leaves_out() {
    let (mut app, _) = app();
    app.run("pdf.preset.save", json!({"name": "Marked", "marks": {"trim": true, "offset": 9}})).unwrap();
    open_preset(&mut app, &json!({"name": "Marked"})).unwrap();
    dialog_set(&mut app, "marks", json!({"weight": 0.5}));
    assert_eq!((fget(&app, "marks.trim"), fget(&app, "marks.offset"), fget(&app, "marks.weight")), (json!(true), json!(9.0), json!(0.5)));
}

/// A `fields` list whose later field is refused leaves the whole dialog as it was before the request: the settings
/// objects an earlier field set, and a bleed that differs from the chosen preset's.
#[test]
fn a_refused_field_leaves_the_whole_request_unset() {
    let (mut app, _) = app();
    app.run("pdf.preset.save", json!({"name": "Uneven", "bleed": {"top": 3, "bottom": 5, "left": 3, "right": 3}})).unwrap();
    app.run("ui.savePdfDialog", json!({"preset": "Uneven"})).unwrap();
    dialog_set(&mut app, "bleed", json!({"top": 7}));
    let before = fields(&app);
    let r = dialog_request(
        &mut app,
        json!({"fields": [
            {"field": "bleed", "value": {"top": 1, "bottom": 2, "left": 3, "right": 4}},
            {"field": "marks", "value": {"trim": true}},
            {"field": "bleedLinked", "value": "yes"},
        ]}),
    );
    assert_eq!(r["ok"], false, "{r}");
    assert_eq!(fields(&app), before, "the dialog is unchanged");
    assert_eq!(fget(&app, "bleed.top"), 7.0);
}

/// A refused settings object keeps the passwords the dialog holds, whether it is refused at once, after an earlier
/// settings object was set, after a preset the request chose, after a password the request set, or after a standard
/// that disables other fields.
#[test]
fn a_refused_settings_object_keeps_the_passwords() {
    let (mut app, _) = app();
    app.run("pdf.preset.save", json!({"name": "Uneven", "bleed": {"top": 3, "bottom": 5, "left": 3, "right": 3}})).unwrap();
    app.run("ui.savePdfDialog", json!({})).unwrap();
    set_field(&app, "security.openPassword", json!("open"));
    set_field(&app, "security.permissionsPassword", json!("own"));
    let passwords =
        |app: &VectorcraftApp| with_pdf(app, |d| (d.settings().security.open_password.clone(), d.settings().security.permissions_password.clone()));
    let requests = [
        json!({"field": "bleed", "value": null}),
        json!({"fields": [{"field": "marks", "value": {"trim": true}}, {"field": "bleed", "value": 5}]}),
        json!({"fields": [{"field": "preset", "value": "Uneven"}, {"field": "marks", "value": {"trim": true}}, {"field": "bleed", "value": 5}]}),
        json!({"fields": [{"field": "security.openPassword", "value": "other"}, {"field": "marks", "value": {"trim": true}}, {"field": "bleed", "value": 5}]}),
        json!({"fields": [{"field": "standard", "value": "pdfX1a"}, {"field": "bleed", "value": 5}]}),
    ];
    for request in requests {
        let before = fields(&app);
        let r = dialog_request(&mut app, request.clone());
        assert_eq!(r["ok"], false, "{request}: {r}");
        assert_eq!(fields(&app), before, "{request}");
        assert_eq!(passwords(&app), ("open".to_string(), "own".to_string()), "{request}");
    }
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

/// Passwords given when opening reach the encrypted file and never a preset.
#[test]
fn confirming_preserves_passwords_supplied_when_opening_the_dialog() {
    for (open, owner) in [("open", ""), ("", "owner"), ("open", "owner")] {
        let (mut app, written) = app();
        app.run(
            "ui.savePdfDialog",
            json!({"path": "/tmp/locked.pdf", "security": {"openPassword": open, "permissionsPassword": owner, "printing": "none"}}),
        )
        .unwrap();
        assert!(!summary(&app).contains("Password"), "summaries omit passwords");
        // The preset row's New… opens its name field; OK saves the preset under the suggested name.
        press(&mut app, "New…");
        press(&mut app, "OK");
        let saved = &app.session.prefs.pdf_presets[0].settings.security;
        assert!(saved.open_password.is_empty() && saved.permissions_password.is_empty(), "presets forget passwords");

        confirm(&mut app);
        assert!(!is_open(&app));
        let written = written.borrow();
        let bytes = &written[0].1;
        assert!(String::from_utf8_lossy(bytes).contains("/Encrypt"));
        if open.is_empty() {
            assert_eq!(vectorcraft_pdf::info(bytes, None).unwrap().pages.len(), 3);
        } else {
            assert_eq!(vectorcraft_pdf::info(bytes, None).unwrap_err(), vectorcraft_pdf::PdfError::NeedsPassword);
        }
        assert_eq!(vectorcraft_pdf::info(bytes, Some("wrong")).unwrap_err(), vectorcraft_pdf::PdfError::WrongPassword);
        for password in [open, owner].into_iter().filter(|p| !p.is_empty()) {
            assert_eq!(vectorcraft_pdf::info(bytes, Some(password)).unwrap().pages.len(), 3);
        }
    }
}

#[test]
fn the_security_section_takes_passwords_that_presets_drop() {
    let (mut app, _) = app();
    app.run("ui.savePdfDialog", json!({})).unwrap();
    set_field(&app, "security.openPassword", json!("open"));
    set_field(&app, "security.permissionsPassword", json!("own"));
    set_field(&app, "security.copy", json!(false));
    let s = with_pdf(&app, |d| d.settings().clone());
    assert_eq!((s.security.open_password.as_str(), s.security.permissions_password.as_str()), ("open", "own"));
    assert_eq!(fget(&app, "security.copy"), false);
    set_field(&app, "standard", json!("pdfA2b"));
    set_field(&app, "preset", json!(vectorcraft_pdf::default_preset_name(APP)));
    let s = with_pdf(&app, |d| d.settings().clone());
    assert!(s.security.open_password.is_empty() && s.security.permissions_password.is_empty(), "presets carry no passwords");
    assert_eq!(fget(&app, "security.copy"), true);
}

#[test]
fn choosing_a_pdfx_standard_sets_its_version_and_writes_the_standard() {
    let (mut app, written) = app();
    app.run("ui.savePdfDialog", json!({"path": "/tmp/x.pdf", "createLayers": true})).unwrap();
    set_field(&app, "standard", json!("pdfX1a"));
    assert_eq!((fget(&app, "compatibility"), fget(&app, "createLayers"), fget(&app, "preserveEditing")), (json!("1.3"), json!(false), json!(false)));
    confirm(&mut app);
    let pdf = String::from_utf8_lossy(&written.borrow()[0].1).into_owned();
    assert!(pdf.starts_with("%PDF-1.3") && pdf.contains("/GTS_PDFXConformance(PDF/X-1a:2001)") && pdf.contains("/S/GTS_PDFX"));
    // PDF/X-4 keeps layers and is PDF 1.6.
    app.run("ui.savePdfDialog", json!({"compatibility": "2.0", "createLayers": true})).unwrap();
    set_field(&app, "standard", json!("pdfX4"));
    assert_eq!((fget(&app, "compatibility"), fget(&app, "createLayers")), (json!("1.6"), json!(true)));
}

#[test]
fn pdf_1_3_takes_a_flattener_preset_in_advanced() {
    let (mut app, written) = app();
    app.run("ui.savePdfDialog", json!({"path": "/tmp/old.pdf", "compatibility": "1.3"})).unwrap();
    set_field(&app, "flattenerPreset", json!("Low Resolution"));
    assert_eq!((fget(&app, "compatibility"), fget(&app, "flattenerPreset")), (json!("1.3"), json!("Low Resolution")));
    confirm(&mut app);
    assert!(written.borrow()[0].1.starts_with(b"%PDF-1.3"));
    // A preset keeps the flattener preset.
    app.run("pdf.preset.save", json!({"name": "Old", "compatibility": "1.3", "flattenerPreset": "Low Resolution"})).unwrap();
    let saved = app.session.prefs.pdf_presets.iter().find(|p| p.name == "Old").unwrap();
    assert_eq!((saved.settings.compatibility, saved.settings.flattener_preset.as_str()), (vectorcraft_pdf::Compatibility::Pdf13, "Low Resolution"));
}

#[test]
fn save_pdf_flattens_transparent_document_without_modal_prompt() {
    let (mut app, written) = app();
    // Add transparent artwork to the document
    app.run("transparency.set", json!({"opacity": 50})).unwrap();

    app.run("ui.savePdfDialog", json!({"path": "/tmp/transparent.pdf", "compatibility": "1.3"})).unwrap();
    assert!(is_open(&app));

    // Clicking Save PDF goes ahead without stopping at a confirmation prompt
    confirm(&mut app);
    assert!(!is_open(&app), "Save PDF closes without a modal prompt");
    assert_eq!(written.borrow().len(), 1);
    assert!(written.borrow()[0].1.starts_with(b"%PDF-1.3"));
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

#[test]
fn custom_starts_from_the_preset_and_cancel_goes_back_unchanged() {
    let (mut app, _) = app();
    open_advanced(&mut app, json!({"compatibility": "1.3", "flattenerPreset": "low"}));
    let before = fields(&app);
    let child = open_custom(&mut app);
    let low = serde_json::to_value(FlattenOptions::preset("Low Resolution").unwrap()).unwrap();
    let shown = fields_of(&app, child);
    assert_eq!(number(&shown["balance"]), number(&low["balance"]), "Low Resolution's");
    assert_eq!(number(&shown["gradientPpi"]), number(&low["gradientPpi"]));
    // Low Resolution doesn't clip, but the PDF 1.3 writer does.
    assert_eq!(shown["clipComplexRegions"], json!(true), "shown as written");
    set_at(&app, child, "balance", json!(10)).unwrap();
    cancel_id(&mut app, child);
    assert!(is_open(&app) && dialog_id(&app, false).is_none());
    assert_eq!(fields(&app), before, "Cancel leaves Save PDF as it was");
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

#[test]
fn bad_custom_options_keep_the_dialog_open() {
    let (mut app, _) = app();
    open_advanced(&mut app, json!({"compatibility": "1.3"}));
    let before = fields(&app);
    let child = open_custom(&mut app);
    // Refused on the write, or answered with an error on OK: either way the dialog stays.
    if set_at(&app, child, "gradientPpi", json!(9000)).is_ok() {
        confirm_id(&mut app, child);
    }
    assert_eq!(dialog_id(&app, false), Some(child), "Custom… stays open");
    assert_eq!(fields(&app), before, "Save PDF's options are unchanged");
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

/// The number and length fields of the sections that name them: the page range, the bleed sides and the font
/// subset threshold.
#[test]
fn the_range_bleed_and_subset_fields_are_named() {
    let (mut app, _) = app();
    app.run("file.export.pdf", json!({})).unwrap();
    let sections: [(&str, &[&str]); 3] =
        [("general", &["Range"]), ("marks", &["Offset", "Top", "Bottom", "Left", "Right"]), ("advanced", &["Subset fonts below"])];
    for (section, expected) in sections {
        set_field(&app, "section", json!(section));
        pump(&mut app);
        let ctx = app.ui_ctx.clone().expect("a UI context");
        let out = crate::testing::app_frame(&mut app, &ctx, Default::default());
        let names = super::super::tests_print::field_names(&out);
        for name in expected {
            assert!(names.iter().any(|n| n == name), "{section}: {name} in {names:?}");
        }
    }
}

/// `ui.pdfPresetDialog` opens the preset editor whose `key` its params text names, as `ui.inspect` lists it.
#[test]
fn preset_editor_params_text_names_the_dialog_key_ui_inspect_lists() {
    const COMMAND: &str = "ui.pdfPresetDialog";
    let doc = crate::menus::UI_COMMANDS.iter().find(|c| c.0 == COMMAND).expect("registered").3;
    let (mut app, _) = app();
    app.run(COMMAND, json!({})).unwrap();
    let ctx = app.ui_ctx.clone().unwrap();
    let ui = crate::control::inspect(&app, &ctx);
    let key = ui["dialogs"].as_array().and_then(|d| d.last()).and_then(|d| d["key"].as_str()).expect("a dialog with a key");
    assert_eq!(key, PDF_KEY);
    assert!(doc.contains(&format!("dialog `{key}`")), "{COMMAND} opens `{key}`, which its params text does not name");
}
