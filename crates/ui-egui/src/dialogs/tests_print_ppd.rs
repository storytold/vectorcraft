//! File → Print to a PostScript file with a PPD: PostScript File in the Printer list saves the job
//! as PostScript, the PPD's page sizes are the Media list, and Graphics sets the language level and
//! data format (held at Level 2 for a PPD below level 3).

use std::cell::RefCell;
use std::rc::Rc;

use craft::print::ui::{HostedPrint, Printer};
use craft::ui::runtime::requests::{PathKind, PathRequest};
use serde_json::json;
use vectorcraft_engine::Session;

use super::tests_print::{confirm, fields, is_open, pump, set};
use crate::print::{Paper, Papers, PrintJob, PrintService};
use crate::{Services, VectorcraftApp};

/// What the app wrote: (path, bytes).
type Written = Rc<RefCell<Vec<(String, Vec<u8>)>>>;

/// A PPD at `level` with Letter and A4, written as `name` inside the test's fixture directory.
fn ppd_file(dir: &vectorcraft_testkit::TempDir, name: &str, level: u32) -> String {
    let text = format!(
        "*PPD-Adobe: \"4.3\"\n*NickName: \"Proof Setter\"\n*LanguageLevel: \"{level}\"\n*DefaultResolution: 1200dpi\n*DefaultPageSize: Letter\n\
         *PageSize Letter/US Letter: \"<</PageSize[612 792]>>setpagedevice\"\n*PageSize A4/A4: \"<</PageSize[595 842]>>setpagedevice\"\n\
         *ImageableArea Letter/US Letter: \"18 36 570 720\"\n*PaperDimension Letter/US Letter: \"612 792\"\n*PaperDimension A4/A4: \"595 842\"\n"
    );
    let path = dir.join(name);
    std::fs::write(&path, text).unwrap();
    path.to_string_lossy().into_owned()
}

/// A windowed app without a print service that saves what it prints into `written`, with a 100 × 80 document and
/// the Print dialog open; its scripted file picker.
fn app() -> (VectorcraftApp, Written, crate::tests_picks::Picker) {
    let mut app = crate::testing::windowed(VectorcraftApp::new(Session::new(), Services::default()));
    let picker = crate::tests_picks::scripted(&mut app);
    let written: Written = Rc::default();
    let w = written.clone();
    app.services.write = Some(Box::new(move |p: &str, b: &[u8]| {
        w.borrow_mut().push((p.to_string(), b.to_vec()));
        Ok(())
    }));
    app.run("file.new", json!({"width": 100, "height": 80})).unwrap();
    app.run("shape.rectangle", json!({"x": 10, "y": 10, "width": 50, "height": 40})).unwrap();
    app.run("file.print", json!({})).unwrap();
    pump(&mut app);
    (app, written, picker)
}

/// Print, then the save dialog's answer `path`.
fn print_to(app: &mut VectorcraftApp, picker: &crate::tests_picks::Picker, path: &str) {
    confirm(app);
    picker.answer_saved(path, None);
    let ctx = app.ui_ctx.clone().expect("the test app has a context");
    crate::tests_picks::poll(app, &ctx);
}

fn text(bytes: &[u8]) -> String {
    String::from_utf8_lossy(bytes).into_owned()
}

#[test]
fn postscript_file_saves_the_job_as_postscript() {
    let (mut app, written, picker) = app();
    assert_eq!(fields(&app)["printer"], "PDF File", "PDF File, not PostScript File, without a print service");
    set(&mut app, "printer", json!("PostScript File"));
    // The pump turns the language level on for PostScript File.
    pump(&mut app);
    set(&mut app, "graphics.postscript", json!("2"));
    pump(&mut app);
    // The destination is no print setting.
    assert!(fields(&app).get("toFile").is_none());
    print_to(&mut app, &picker, "/tmp/job.ps");
    assert!(!is_open(&app));
    let w = written.borrow();
    assert_eq!(w.len(), 1);
    assert!(w[0].0.ends_with(".ps"), "{}", w[0].0);
    let ps = text(&w[0].1);
    assert!(ps.starts_with("%!PS-Adobe-3.0\n") && ps.contains("%%LanguageLevel: 2"), "{}", &ps[..ps.len().min(400)]);
    drop(w);
    // PDF File saves a PDF again.
    app.run("file.print", json!({})).unwrap();
    pump(&mut app);
    set(&mut app, "printer", json!("PDF File"));
    print_to(&mut app, &picker, "/tmp/job.pdf");
    assert!(written.borrow()[1].1.starts_with(b"%PDF"), "a PDF is saved");
}

#[test]
fn the_postscript_rows_take_input_only_for_postscript_file() {
    let (mut app, _, _) = app();
    let on = |app: &VectorcraftApp| fields(app)["__postscript.on"].clone();
    assert_eq!(on(&app), false, "PDF File leaves the language level and data format alone");
    set(&mut app, "printer", json!("PostScript File"));
    pump(&mut app);
    assert_eq!((on(&app), fields(&app)["__postscript.level"].clone()), (json!(true), json!(true)));
}

#[test]
fn a_ppd_gives_the_paper_and_holds_a_level_2_printer_at_level_2() {
    let dir = vectorcraft_testkit::TempDir::new("dialog-printppd");
    let (mut app, written, picker) = app();
    let path = ppd_file(&dir, "level2.ppd", 2);
    set(&mut app, "printer", json!("PostScript File"));
    set(&mut app, "ppd.path", json!(path));
    pump(&mut app);
    // The PPD starts on its default page size, and its level 2 printer holds the level at 2.
    let f = fields(&app);
    assert_eq!((f["ppd.pageSize"].clone(), f["graphics.postscript"].clone()), (json!("Letter"), json!("2")), "{f}");
    assert_eq!(f["__postscript.level"], false, "the language level is held");
    set(&mut app, "ppd.pageSize", json!("A4"));
    set(&mut app, "graphics.dataFormat", json!("binary"));
    set(&mut app, "margin", json!(9));
    // Every section draws with the PPD.
    for s in super::print::SECTIONS {
        set(&mut app, "section", json!(s));
        pump(&mut app);
        assert!(is_open(&app), "{s} closed the dialog");
    }
    print_to(&mut app, &picker, "/tmp/ppd.ps");
    let ps = text(&written.borrow()[0].1);
    // A4 from the PPD, turned to the wide artboard.
    assert!(ps.contains("%%PageBoundingBox: 0 0 842 595") && ps.contains("%%LanguageLevel: 2"), "{}", &ps[..ps.len().min(600)]);
    // The document keeps the PPD with its print settings.
    let kept = app.session.active().unwrap().doc.print_setup.clone().unwrap();
    assert_eq!((kept["ppd"]["path"].clone(), kept["graphics"]["dataFormat"].clone()), (json!(path), json!("binary")));
}

/// Records the paper keywords sent to queues with different paper lists.
#[derive(Clone, Default)]
struct PpdPaperQueues(Rc<RefCell<Vec<Option<String>>>>);

impl PrintService for PpdPaperQueues {
    fn applies_paper(&self) -> bool {
        true
    }

    fn printers(&mut self) -> Vec<Printer> {
        vec![Printer::new("A4 Queue").is_default(true), Printer::new("Letter Queue")]
    }

    fn papers(&mut self, printer: &str, _fresh: bool) -> Papers {
        let paper = |key: &str, label: &str, width, height| Paper { key: key.into(), label: label.into(), width, height, saved: false };
        let mut papers = vec![paper("Letter", "US Letter", 612.0, 792.0)];
        if printer == "A4 Queue" {
            papers.push(paper("A4 Wide", "A4 Wide", 842.0, 595.0));
            papers.push(paper("A4.Driver", "A4", 841.9, 595.3));
        }
        Papers::Ready(papers)
    }

    fn print(&mut self, job: &PrintJob) -> Result<String, String> {
        self.0.borrow_mut().push(job.paper.map(str::to_string));
        Ok("Sent".into())
    }
}

#[test]
fn a_ppd_page_size_selects_the_matching_queue_paper() {
    let dir = vectorcraft_testkit::TempDir::new("dialog-printppd");
    let queues = PpdPaperQueues::default();
    let path = ppd_file(&dir, "queue-paper.ppd", 3);

    for printer in ["A4 Queue", "Letter Queue"] {
        let services = Services { print: Some(Box::new(queues.clone())), ..Default::default() };
        let mut app = crate::testing::windowed(VectorcraftApp::new(Session::new(), services));
        app.run("file.new", json!({"width": 100, "height": 80})).unwrap();
        app.run("file.print", json!({})).unwrap();
        pump(&mut app);
        set(&mut app, "printer", json!(printer));
        set(&mut app, "media", json!("letter"));
        set(&mut app, "ppd.path", json!(path));
        pump(&mut app);
        set(&mut app, "ppd.pageSize", json!("A4"));
        pump(&mut app);
        assert_eq!(fields(&app)["media"], "letter");
        confirm(&mut app);
        assert!(!is_open(&app));
    }

    assert_eq!(*queues.0.borrow(), [Some("A4.Driver".to_string()), None]);
}

#[test]
fn a_level_3_ppd_leaves_the_level_to_choose_and_an_unreadable_one_is_refused() {
    let dir = vectorcraft_testkit::TempDir::new("dialog-printppd");
    let (mut app, written, _) = app();
    let path = ppd_file(&dir, "level3.ppd", 3);
    set(&mut app, "printer", json!("PostScript File"));
    set(&mut app, "ppd.path", json!(path));
    pump(&mut app);
    set(&mut app, "graphics.postscript", json!("3"));
    pump(&mut app);
    assert_eq!((fields(&app)["graphics.postscript"].clone(), fields(&app)["__postscript.level"].clone()), (json!("3"), json!(true)));
    // An unreadable PPD draws, and printing says why it can't.
    set(&mut app, "ppd.path", json!(dir.join("missing.ppd").to_string_lossy()));
    for s in ["General", "Graphics", "Summary"] {
        set(&mut app, "section", json!(s));
        pump(&mut app);
    }
    confirm(&mut app);
    assert!(is_open(&app), "settings that can't print keep the dialog open");
    assert!(written.borrow().is_empty());
}

#[test]
fn browse_puts_the_picked_ppd_in_the_row() {
    let dir = vectorcraft_testkit::TempDir::new("dialog-printppd");
    let (mut app, _, picker) = app();
    let path = ppd_file(&dir, "browsed.ppd", 3);
    app.dialogs().unwrap().with(|host| {
        let p = host.get_mut::<HostedPrint>().expect("the Print dialog is open");
        p.requests_mut().request_path(PathRequest::new("ppd.path", PathKind::open_file(&["ppd"])));
    });
    pump(&mut app);
    let asked = picker.requests();
    assert_eq!(asked.len(), 1, "Browse asks for one file");
    picker.answer(&[path.as_str()]);
    let ctx = app.ui_ctx.clone().unwrap();
    crate::tests_picks::poll(&mut app, &ctx);
    pump(&mut app);
    pump(&mut app);
    assert_eq!(fields(&app)["ppd.path"], path.as_str());
    assert_eq!(fields(&app)["ppd.pageSize"], "Letter");
}

#[test]
fn the_summary_names_the_level_and_data_format() {
    let mut changed = vec![json!({"option": "graphics.postscript", "value": "2"}), json!({"option": "graphics.dataFormat", "value": "binary"})];
    super::print::labelled(&mut changed);
    assert_eq!(changed[0]["value"], "Language Level 2");
    assert_eq!(changed[1]["value"], "Binary");
    assert_eq!(super::print::option_label("graphics.dataFormat"), "Graphics › Data Format");
    assert_eq!(super::print::option_label("ppd.path"), "General › PPD › Path");
}

#[test]
fn ppd_first_confirmation_normalizes_the_held_size_and_level() {
    let dir = vectorcraft_testkit::TempDir::new("dialog-printppd");
    let (mut app, written, picker) = app();
    let path = ppd_file(&dir, "held.ppd", 2);
    set(&mut app, "printer", json!("PostScript File"));
    let old = ppd_file(&dir, "held-old.ppd", 3);
    let previous = std::fs::read_to_string(&old).unwrap().replace("A4", "Legal");
    std::fs::write(&old, previous).unwrap();
    set(&mut app, "ppd.path", json!(old));
    pump(&mut app);
    set(&mut app, "ppd.pageSize", json!("Legal"));
    set(&mut app, "ppd.path", json!(path));

    confirm(&mut app);
    assert!(is_open(&app), "changing the PPD while confirming requires review of the new preview");
    assert!(picker.requests().is_empty(), "the save picker waits for confirmation of the updated preview");
    assert!(written.borrow().is_empty());
    let normalized = fields(&app);
    assert_eq!(normalized["ppd.pageSize"], "Letter");
    assert_eq!(normalized["graphics.postscript"], "2");

    print_to(&mut app, &picker, "/tmp/held.ps");
    assert!(!is_open(&app));
    assert_eq!(written.borrow().len(), 1);
    let ps = text(&written.borrow()[0].1);
    assert!(ps.contains("%%LanguageLevel: 2"));
    assert_eq!(app.session.active().unwrap().doc.print_setup.as_ref().unwrap()["ppd"]["pageSize"], "Letter");
    assert_eq!(app.session.active().unwrap().doc.print_setup.as_ref().unwrap()["graphics"]["postscript"], "2");
}

#[test]
fn ppd_cached_metadata_resolves_empty_sizes_and_preserves_valid_choices() {
    let dir = vectorcraft_testkit::TempDir::new("dialog-printppd");
    let (mut app, _, _) = app();
    let path = ppd_file(&dir, "cached.ppd", 3);
    set(&mut app, "ppd.path", json!(path));
    pump(&mut app);
    set(&mut app, "ppd.pageSize", json!("A4"));
    pump(&mut app);
    assert_eq!(fields(&app)["ppd.pageSize"], "A4");
    app.run("print.presets.save", json!({"name": "Empty PPD", "settings": {"ppd": {"path": path, "pageSize": ""}}})).unwrap();
    pump(&mut app);
    set(&mut app, "preset", json!("Empty PPD"));
    pump(&mut app);
    assert_eq!(fields(&app)["ppd.pageSize"], "Letter");
    set(&mut app, "choice", json!("done"));
    confirm(&mut app);
    for (wanted, expected) in [("", "Letter"), ("a4", "A4")] {
        app.run("print.setup", json!({"settings": {"ppd": {"path": path, "pageSize": wanted}}})).unwrap();
        app.run("file.print", json!({})).unwrap();
        assert_eq!(fields(&app)["ppd.pageSize"], expected);
        set(&mut app, "choice", json!("done"));
        confirm(&mut app);
    }
    let mut contents = std::fs::read_to_string(&path).unwrap();
    contents.push_str("*PageSize a4/Case alternate: \"/PageSize[400 500]\"\n");
    std::fs::write(&path, contents).unwrap();
    app.run("print.setup", json!({"settings": {"ppd": {"path": path, "pageSize": "a4"}}})).unwrap();
    app.run("file.print", json!({})).unwrap();
    assert_eq!(fields(&app)["ppd.pageSize"], "a4", "an exact keyword takes precedence over a case-insensitive match");
    set(&mut app, "choice", json!("done"));
    confirm(&mut app);
}
