//! File → Print: the Print dialog hosted on the window (Print and Done, the preview's drag), the
//! print service it prints through (a mock here) and the PDF it saves without one.

use std::cell::{Cell, RefCell};
use std::collections::BTreeSet;
use std::rc::Rc;
use vectorcraft_ui_egui::testing::steps::AppSteps;

use craft::print::ui::Printer;
use egui::accesskit::Role;
use serde_json::{Value, json};
use vectorcraft_color::{Color, Paint};
use vectorcraft_engine::Session;

use crate::print::{DriverSheet, Papers, PrintFailure, PrintJob, PrintService};
use crate::{Services, VectorcraftApp};

include!("../../../ui-egui/src/tests/support/dialogs/tests_print.rs");

#[test]
fn the_print_dialog_is_titled_print_and_the_preset_editor_keeps_its_title() {
    let (mut printing, _) = app();
    printing.run("file.print", json!({})).unwrap();
    let texts = window_texts(&mut printing);
    let painted = |texts: &[(String, egui::Rect)], text: &str| texts.iter().filter(|(t, _)| t == text).map(|(_, r)| *r).collect::<Vec<_>>();
    assert!(painted(&texts, "Print Settings").is_empty(), "the Print dialog is not titled Print Settings: {texts:?}");
    let preset_row = painted(&texts, "Print Preset");
    let preset_row = preset_row.first().expect("the Print Preset row is shown");
    // The title sits above the dialog's first row; the Print button sits below it.
    assert!(painted(&texts, "Print").iter().any(|title| title.bottom() <= preset_row.top()), "the dialog is titled Print: {texts:?}");

    // The preset editor keeps the framework's title.
    let (mut editing, _) = app();
    editing.run("ui.printPresetDialog", json!({"preset": vectorcraft_engine::cmd::printpresets::DEFAULT_PRESET})).unwrap();
    let texts = window_texts(&mut editing);
    assert!(!painted(&texts, "Print Settings").is_empty(), "the preset editor is titled Print Settings: {texts:?}");
}

#[test]
fn print_lengths_show_and_take_the_documents_general_unit() {
    let (mut app, _) = app();
    app.run("document.setUnits", json!({"units": "mm"})).unwrap();
    app.run("file.print", json!({})).unwrap();
    pump(&mut app);
    set(&mut app, "media", json!("custom"));
    // A4's width, and 10 mm, both stored in points.
    set(&mut app, "width", json!(595.2756));
    set(&mut app, "placement.x", json!(28.346457));
    // The window is tall enough to show the Placement rows without scrolling.
    let texts = window_texts_in(&mut app, egui::vec2(1400.0, 1300.0));
    let shows = |text: &str| texts.iter().any(|(t, _)| t == text);
    assert!(shows("210 mm"), "Width shows in millimeters: {texts:?}");
    assert!(shows("10 mm"), "the placement X shows in millimeters: {texts:?}");
    assert!(!shows("595.28 pt"), "Width is not shown in points: {texts:?}");
    // A number typed into Width is read in millimeters and stored in points.
    press_control(&mut app, json!({"name": "Width", "index": 0}));
    call(&mut app, "ui.text", json!({"text": "100"}));
    call(&mut app, "ui.key", json!({"key": "Tab"}));
    let width = fields(&app)["width"].as_f64().unwrap();
    assert!((width - 100.0 * 72.0 / 25.4).abs() < 1e-6, "100 mm is stored as {width} pt");
}

/// Width and Height show the size of the paper chosen in Size, also when the dialog opens again, and Custom starts from
/// that size. The settings keep no size beside one of the dialog's own papers, so the preset stays named and Done on
/// the same paper changes nothing.
#[test]
fn width_and_height_follow_the_paper_chosen_in_size() {
    use vectorcraft_pdf::Media;

    let shows = |app: &VectorcraftApp, media: Media| {
        let f = fields(app);
        let (width, height) = media.size().unwrap();
        assert_eq!((f["media"].as_str(), f["width"].as_f64(), f["height"].as_f64()), (Some(media.id()), Some(width), Some(height)), "{f}");
    };
    let (mut app, _) = app();
    app.run("print.presets.save", json!({"name": "Sheets", "settings": {"media": "a4", "width": 300, "height": 400}})).unwrap();
    app.run("file.print", json!({})).unwrap();
    pump(&mut app);
    shows(&app, Media::Letter);
    set(&mut app, "__units", json!("Millimeters"));
    set(&mut app, "media", json!("a4"));
    pump(&mut app);
    shows(&app, Media::A4);
    let texts = window_texts(&mut app);
    for side in ["210 mm", "297 mm"] {
        assert!(texts.iter().any(|(t, _)| t == side), "A4 shows {side}: {texts:?}");
    }
    set(&mut app, "preset", json!("Sheets"));
    pump(&mut app);
    shows(&app, Media::A4);
    assert_eq!(fields(&app)["preset"], "Sheets", "the size saved beside A4 is not a change");
    set(&mut app, "choice", json!("done"));
    confirm(&mut app);
    assert!(!is_open(&app));

    let kept = |app: &VectorcraftApp| {
        let state = app.session.active().unwrap();
        (state.revision, state.doc.print_setup.clone().unwrap())
    };
    let before = kept(&app);
    app.run("file.print", json!({})).unwrap();
    shows(&app, Media::A4);
    pump(&mut app);
    assert_eq!(fields(&app)["preset"], "Sheets");
    set(&mut app, "choice", json!("done"));
    confirm(&mut app);
    assert_eq!(kept(&app), before, "Done on the same paper changes nothing");

    app.run("file.print", json!({})).unwrap();
    pump(&mut app);
    set(&mut app, "media", json!("custom"));
    set(&mut app, "choice", json!("done"));
    confirm(&mut app);
    let (_, setup) = kept(&app);
    let (width, height) = Media::A4.size().unwrap();
    assert_eq!((setup["media"].as_str(), setup["width"].as_f64(), setup["height"].as_f64()), (Some("custom"), Some(width), Some(height)));
}

/// A document whose saved Width is not a number still prints on one of the dialog's own papers.
#[test]
fn done_replaces_a_saved_width_that_is_not_a_number() {
    let (mut app, _) = app();
    app.run("print.setup", json!({"settings": {"media": "a4"}})).unwrap();
    let doc = std::sync::Arc::make_mut(&mut app.session.doc_mut().unwrap().doc);
    doc.print_setup.as_mut().unwrap()["width"] = json!("wide");
    app.run("file.print", json!({})).unwrap();
    pump(&mut app);
    set(&mut app, "media", json!("a3"));
    set(&mut app, "choice", json!("done"));
    confirm(&mut app);
    assert!(!is_open(&app), "Done is accepted");
    let setup = app.session.active().unwrap().doc.print_setup.clone().unwrap();
    assert_eq!((setup["media"].as_str(), setup["width"].as_f64()), (Some("a3"), Some(612.0)));
}

/// Where A4 is in use, saved settings that can't be read open on A4, and a saved Width that is not a number becomes
/// A4's.
#[test]
fn saved_settings_that_cannot_be_read_take_the_paper_of_the_region() {
    let (mut app, _) = app();
    app.session.use_print_region(&vectorcraft_engine::cmd::print::Region::from_tag("de-DE"));
    app.run("print.setup", json!({"settings": {"media": "legal"}})).unwrap();
    let doc = std::sync::Arc::make_mut(&mut app.session.doc_mut().unwrap().doc);
    doc.print_setup.as_mut().unwrap()["width"] = json!("wide");
    app.run("file.print", json!({})).unwrap();
    pump(&mut app);
    assert_eq!(fields(&app)["media"], "a4");
    set(&mut app, "media", json!("a3"));
    set(&mut app, "choice", json!("done"));
    confirm(&mut app);
    assert!(!is_open(&app), "Done is accepted");
    let setup = app.session.active().unwrap().doc.print_setup.clone().unwrap();
    let (width, _) = vectorcraft_pdf::Media::A4.size().unwrap();
    assert_eq!((setup["media"].as_str(), setup["width"].as_f64()), (Some("a3"), Some(width)));
}

/// Under Custom, another Width is another setting: the preset is no longer named.
#[test]
fn another_custom_width_leaves_the_preset() {
    let (mut app, _) = app();
    app.run("print.presets.save", json!({"name": "Card", "settings": {"media": "custom", "width": 300, "height": 400}})).unwrap();
    app.run("file.print", json!({})).unwrap();
    pump(&mut app);
    set(&mut app, "preset", json!("Card"));
    pump(&mut app);
    assert_eq!(fields(&app)["preset"], "Card");
    set(&mut app, "width", json!(310.0));
    pump(&mut app);
    assert_eq!(fields(&app)["preset"], Value::Null);
}

/// Two presets on one of the dialog's own papers that differ only in the size saved beside it: Print opens on the one
/// with the document's exact settings.
#[test]
fn print_opens_on_the_preset_with_the_exact_settings_first() {
    let (mut app, _) = app();
    for (name, width) in [("First", 300), ("Second", 400)] {
        app.run("print.presets.save", json!({"name": name, "settings": {"media": "a4", "width": width}})).unwrap();
    }
    app.run("print.setup", json!({"preset": "Second"})).unwrap();
    app.run("file.print", json!({})).unwrap();
    pump(&mut app);
    assert_eq!(fields(&app)["preset"], "Second");
}

/// The Units row beside Size shows every length in the unit chosen there, points included, and a bare number typed
/// into a length is read in it.
#[test]
fn the_units_beside_size_show_and_take_lengths_in_points_again() {
    let (mut app, _) = app();
    app.run("file.print", json!({})).unwrap();
    pump(&mut app);
    set(&mut app, "media", json!("custom"));
    set(&mut app, "width", json!(612.0));
    for (unit, shown) in [("Points", "612 pt"), ("Inches", "8.5 in"), ("Millimeters", "215.9 mm")] {
        set(&mut app, "__units", json!(unit));
        pump(&mut app);
        let texts = window_texts(&mut app);
        assert!(texts.iter().any(|(t, _)| t == shown), "Width shows {shown} in {unit}: {texts:?}");
    }
    set(&mut app, "__units", json!("Points"));
    pump(&mut app);
    press_control(&mut app, json!({"name": "Width", "index": 0}));
    call(&mut app, "ui.text", json!({"text": "20"}));
    call(&mut app, "ui.key", json!({"key": "Tab"}));
    assert_eq!(fields(&app)["width"].as_f64(), Some(20.0), "20 is read in points");
}

/// A unit chosen while another drawing is active reaches the Summary once the dialog's own drawing is active again.
#[test]
fn the_summary_takes_a_unit_chosen_while_another_drawing_is_active() {
    let (mut app, _) = app();
    app.run("file.new", json!({"width": 180, "height": 100, "name": "Other drawing"})).unwrap();
    let activate = |app: &mut VectorcraftApp, index| app.run("document.activate", json!({"index": index})).unwrap();
    activate(&mut app, 0);
    app.run("file.print", json!({})).unwrap();
    pump(&mut app);
    set(&mut app, "margin", json!(9.0));
    set(&mut app, "section", json!("Summary"));
    set(&mut app, "__units", json!("Points"));
    pump(&mut app);
    let before = options_summary(&mut app);
    assert!(before.lines().any(|l| l.ends_with(" 9 pt")), "the margin shows in points first: {before}");

    activate(&mut app, 1);
    set(&mut app, "__units", json!("Inches"));
    pump(&mut app);
    activate(&mut app, 0);
    pump(&mut app);
    let after = options_summary(&mut app);
    assert!(after.lines().any(|l| l.ends_with(" 0.125 in")), "the margin shows in the unit chosen meanwhile: {after}");
}

#[test]
fn print_sends_every_page_to_the_chosen_printer_and_keeps_the_settings() {
    let (mut app, jobs) = app();
    app.run("file.print", json!({})).unwrap();
    pump(&mut app);
    assert_eq!(fields(&app)["printer"], "Proofer", "the system's default printer");
    set(&mut app, "printer", json!("Office"));
    set(&mut app, "copies", json!(2));
    set(&mut app, "marks.trim", json!(true));
    let undo = app.session.active().unwrap().history.undo.len();
    confirm(&mut app);
    assert!(!is_open(&app), "Print closes the dialog");
    let jobs = jobs.borrow();
    assert_eq!(jobs.len(), 1);
    assert_eq!(jobs[0].0.as_deref(), Some("Office"));
    assert_eq!(pages(&jobs[0].2), 6, "3 artboards × 2 copies");
    assert_eq!(app.ui.status, "Sent to Office");
    // The settings are kept with the document as one undo step.
    let st = app.session.active().unwrap();
    assert_eq!(st.history.undo.len(), undo + 1);
    let saved = st.doc.print_setup.as_ref().unwrap();
    assert_eq!((saved["copies"].clone(), saved["marks"]["trim"].clone(), saved["marks"]["weight"].clone()), (json!(2), json!(true), json!(0.25)));
    // The next Print starts from them.
    app.run("file.print", json!({})).unwrap();
    pump(&mut app);
    assert_eq!(fields(&app)["copies"], 2);
}

#[test]
fn done_keeps_the_settings_without_printing_and_bad_settings_keep_the_dialog() {
    let (mut app, jobs) = app();
    app.run("file.print", json!({})).unwrap();
    pump(&mut app);
    set(&mut app, "artboards", json!("range"));
    set(&mut app, "range", json!("7"));
    // Artboard 7 doesn't exist: Print and Done are both refused.
    confirm(&mut app);
    assert!(is_open(&app), "Print refused");
    set(&mut app, "choice", json!("done"));
    confirm(&mut app);
    assert!(is_open(&app), "Done refused");
    assert!(app.session.active().unwrap().doc.print_setup.is_none(), "nothing kept");
    assert_ne!(fields(&app)["choice"], "done", "Done's press doesn't stick to the dialog");
    set(&mut app, "range", json!("2-3"));
    set(&mut app, "choice", json!("done"));
    confirm(&mut app);
    assert!(!is_open(&app));
    assert!(jobs.borrow().is_empty(), "Done doesn't print");
    let saved = app.session.active().unwrap().doc.print_setup.clone().unwrap();
    assert_eq!((saved["artboards"].clone(), saved["range"].clone()), (json!("range"), json!("2-3")));
    // Agents print without the dialog; the default printer when none is named.
    let r = app.run("file.print", json!({"settings": {"copies": 3}})).unwrap();
    assert_eq!(r["pages"], 6);
    assert_eq!(jobs.borrow()[0].0, None);
    assert_eq!(pages(&jobs.borrow()[0].2), 6, "artboards 2-3 × 3 copies");
    let p = app.run("print.printers", json!({})).unwrap();
    assert_eq!(
        (p["printers"][1]["name"].clone(), p["printers"][1]["default"].clone(), p["service"].clone()),
        (json!("Proofer"), json!(true), json!(true))
    );
    assert!(!crate::menus::enabled(&app, "print.printerSetup"), "the mock has no settings to open");
}

#[test]
fn a_document_never_set_up_opens_print_on_the_paper_kept_last() {
    let (mut app, _) = app();
    app.run("file.print", json!({})).unwrap();
    pump(&mut app);
    // 100 × 150 mm, and a copy count, which stays with the document.
    set(&mut app, "media", json!("custom"));
    set(&mut app, "width", json!(283.4646));
    set(&mut app, "height", json!(425.1969));
    set(&mut app, "copies", json!(3));
    set(&mut app, "choice", json!("done"));
    confirm(&mut app);
    assert!(!is_open(&app));
    let kept = app.session.prefs.last_print_paper.clone();
    // Asking for the settings keeps nothing.
    app.session.prefs.last_print_paper.clear();
    app.run("print.setup", json!({})).unwrap();
    assert!(app.session.prefs.last_print_paper.is_empty());
    app.session.prefs.last_print_paper = kept.clone();

    app.run("file.new", json!({"width": 120, "height": 90})).unwrap();
    assert!(app.session.active().unwrap().doc.print_setup.is_none());
    app.run("file.print", json!({})).unwrap();
    pump(&mut app);
    let f = fields(&app);
    assert_eq!(f["media"], "custom", "the custom paper comes back: {f}");
    let near = |k: &str, pt: f64| f[k].as_f64().is_some_and(|v| (v - pt).abs() < 1e-3);
    assert!(near("width", 283.4646) && near("height", 425.1969), "{f}");
    assert_eq!(f["copies"], 1, "only the paper is carried to another document");
    set(&mut app, "choice", json!("done"));
    confirm(&mut app);
    assert_eq!(app.session.prefs.last_print_paper, kept, "the same paper is kept");

    // A kept paper that no longer reads (narrower than 3 pt) leaves the defaults.
    app.session.prefs.last_print_paper.insert("width".into(), json!(2.0));
    app.run("file.new", json!({"width": 120, "height": 90})).unwrap();
    app.run("file.print", json!({})).unwrap();
    pump(&mut app);
    let default = serde_json::to_value(vectorcraft_pdf::PrintSettings::default()).unwrap();
    assert_eq!(fields(&app)["media"], default["media"]);
}

/// The first Print of a document opens on the paper of the region, A4 or Letter, as the [Default] preset. The
/// Summary lists neither paper as a changed option.
#[test]
fn a_first_print_opens_on_the_paper_of_the_region() {
    use vectorcraft_engine::cmd::printpresets::DEFAULT_PRESET;

    let summaries = [("de-DE", "a4", 595.28), ("en-US", "letter", 612.0)].map(|(tag, media, width)| {
        let (mut app, _) = app();
        app.session.use_print_region(&craft::i18n::Region::from_tag(tag));
        app.run("file.print", json!({})).unwrap();
        pump(&mut app);
        let f = fields(&app);
        assert_eq!((&f["media"], &f["preset"]), (&json!(media), &json!(DEFAULT_PRESET)), "{tag}");
        assert!(f["width"].as_f64().is_some_and(|w| (w - width).abs() < 0.01), "{tag}: {f}");
        set(&mut app, "section", json!("Summary"));
        pump(&mut app);
        options_summary(&mut app)
    });
    assert_eq!(summaries[0], summaries[1]);
}

#[test]
fn the_done_button_keeps_the_settings_as_done_through_automation_does() {
    let (mut app, jobs) = app();
    app.run("file.print", json!({})).unwrap();
    pump(&mut app);
    // 100 × 150 mm, and a copy count, which stays with the document.
    set(&mut app, "media", json!("custom"));
    set(&mut app, "width", json!(283.4646));
    set(&mut app, "height", json!(425.1969));
    set(&mut app, "copies", json!(3));
    press_control(&mut app, json!({"name": "Done", "role": "Button"}));
    pump(&mut app);
    assert!(!is_open(&app), "Done closes the dialog");
    assert!(jobs.borrow().is_empty(), "Done doesn't print");
    let saved = app.session.active().unwrap().doc.print_setup.clone().expect("Done keeps the settings with the document");
    assert_eq!(saved["copies"], 3);

    // The paper is kept for a document never set up, as after Done through automation.
    app.run("file.new", json!({"width": 120, "height": 90})).unwrap();
    app.run("file.print", json!({})).unwrap();
    pump(&mut app);
    let f = fields(&app);
    assert_eq!(f["media"], "custom", "the custom paper comes back: {f}");
    let near = |k: &str, pt: f64| f[k].as_f64().is_some_and(|v| (v - pt).abs() < 1e-3);
    assert!(near("width", 283.4646) && near("height", 425.1969), "{f}");
}

#[test]
fn print_does_not_send_or_update_the_other_drawing() {
    let (mut app, jobs) = app();
    app.run("file.new", json!({"width": 180, "height": 100, "name": "Other drawing"})).unwrap();
    app.run("shape.rectangle", json!({"x": 20, "y": 20, "width": 50, "height": 30})).unwrap();
    let activate = |app: &mut VectorcraftApp, index| app.run("document.activate", json!({"index": index})).unwrap();
    let undo = app.session.active().unwrap().history.undo.len();

    activate(&mut app, 0);
    app.run("file.print", json!({})).unwrap();
    pump(&mut app);
    set(&mut app, "copies", json!(2));
    activate(&mut app, 1);
    confirm(&mut app);

    assert!(jobs.borrow().is_empty());
    let other = app.session.active().unwrap();
    assert!(other.doc.print_setup.is_none());
    assert_eq!(other.history.undo.len(), undo);
    assert!(is_open(&app));
    assert_eq!(fields(&app)["copies"], 2);
    activate(&mut app, 0);
    confirm(&mut app);
    assert_eq!(jobs.borrow().len(), 1);
    assert_eq!(pages(&jobs.borrow()[0].2), 6);
    assert!(!is_open(&app));
}

/// The printers the paper service was asked for, in order.
type Asked = Rc<RefCell<Vec<String>>>;

/// Two printers: Office's driver lists no papers, and Card's lists US Letter and a CR80 card.
struct PaperPrint(Jobs, Asked);

impl PrintService for PaperPrint {
    fn printers(&mut self) -> Vec<Printer> {
        vec![Printer::new("Office").is_default(true), Printer::new("Card")]
    }

    fn print(&mut self, job: &PrintJob) -> Result<String, String> {
        MockPrint(self.0.clone()).print(job)
    }

    fn papers(&mut self, printer: &str, _fresh: bool) -> Papers {
        self.1.borrow_mut().push(printer.to_string());
        let paper = |key: &str, label: &str, width, height| crate::print::Paper {
            key: key.into(),
            label: label.into(),
            width,
            height,
            hundredths: None,
            saved: false,
        };
        Papers::Ready(match printer {
            "Card" => vec![paper("Letter", "US Letter", 612.0, 792.0), paper("CR80", "CR80 Card", 153.0, 243.0)],
            _ => vec![],
        })
    }
}

/// The driver returns its papers on the second test frame.
struct PendingPaperPrint(PaperPrint, Rc<Cell<usize>>);

impl PrintService for PendingPaperPrint {
    fn printers(&mut self) -> Vec<Printer> {
        vec![Printer::new("Card").is_default(true)]
    }

    fn print(&mut self, job: &PrintJob) -> Result<String, String> {
        self.0.print(job)
    }

    fn papers(&mut self, printer: &str, fresh: bool) -> Papers {
        if self.1.get() < 2 { Papers::Pending } else { self.0.papers(printer, fresh) }
    }
}

/// The lookups the dialog asked for, as (printer, fresh).
type Lookups = Rc<RefCell<Vec<(String, bool)>>>;

/// Two printers whose drivers never answer.
struct SlowPaperPrint(Jobs, Lookups);

impl PrintService for SlowPaperPrint {
    fn printers(&mut self) -> Vec<Printer> {
        vec![Printer::new("Office").is_default(true), Printer::new("Card")]
    }

    fn print(&mut self, job: &PrintJob) -> Result<String, String> {
        MockPrint(self.0.clone()).print(job)
    }

    fn papers(&mut self, printer: &str, fresh: bool) -> Papers {
        self.1.borrow_mut().push((printer.to_string(), fresh));
        Papers::Pending
    }
}

#[test]
fn choosing_a_printer_again_starts_a_new_paper_lookup() {
    let lookups = Lookups::default();
    let services = Services { print: Some(Box::new(SlowPaperPrint(Jobs::default(), lookups.clone()))), ..Default::default() };
    let mut app = crate::testing::windowed(VectorcraftApp::new(Session::new(), services));
    app.run("file.new", json!({"width": 120, "height": 90})).unwrap();
    app.run("file.print", json!({})).unwrap();
    pump(&mut app);
    set(&mut app, "printer", json!("Card"));
    pump(&mut app);
    set(&mut app, "printer", json!("Office"));
    pump(&mut app);
    pump(&mut app);
    let log = lookups.borrow();
    let fresh: Vec<&str> = log.iter().filter(|(_, f)| *f).map(|(p, _)| p.as_str()).collect();
    assert_eq!(fresh, ["Office", "Card", "Office"], "the opening and each printer change start a lookup: {log:?}");
    assert_eq!(log.last(), Some(&("Office".to_string(), false)), "later frames poll the lookup in flight: {log:?}");
}

#[test]
fn preset_editor_keeps_its_own_sizes_without_asking_the_default_printer() {
    let asked = Asked::default();
    let service = PendingPaperPrint(PaperPrint(Jobs::default(), asked.clone()), Rc::new(Cell::new(2)));
    let services = Services { print: Some(Box::new(service)), ..Default::default() };
    let mut app = crate::testing::windowed(VectorcraftApp::new(Session::new(), services));
    app.run("ui.printPresetDialog", json!({})).unwrap();
    assert!(asked.borrow().is_empty());
    set(&mut app, "media", json!("a3"));
    for _ in 0..2 {
        pump(&mut app);
    }
    assert_eq!(fields(&app)["media"], "a3");
    assert!(asked.borrow().is_empty(), "preset editing never asks for printer paper sizes");
}

#[test]
fn pending_paper_sizes_arrive_on_a_later_frame() {
    let asked = Asked::default();
    let frame = Rc::new(Cell::new(0));
    let service = PendingPaperPrint(PaperPrint(Jobs::default(), asked.clone()), frame.clone());
    let services = Services { print: Some(Box::new(service)), ..Default::default() };
    let mut app = crate::testing::windowed(VectorcraftApp::new(Session::new(), services));
    app.run("file.new", json!({"width": 120, "height": 90})).unwrap();
    app.run("file.print", json!({})).unwrap();
    assert!(try_set(&mut app, "media", json!("printer:CR80")).is_err());
    frame.set(1);
    pump(&mut app);
    assert!(try_set(&mut app, "media", json!("printer:CR80")).is_err());
    set(&mut app, "media", json!("a3"));
    frame.set(2);
    pump(&mut app);
    assert_eq!(fields(&app)["media"], "a3", "the chosen size survives discovery");
    assert!(try_set(&mut app, "media", json!("printer:CR80")).is_ok());
    pump(&mut app);
    pump(&mut app);
    assert_eq!(*asked.borrow(), ["Card"], "ready results are not polled again");
}

#[test]
fn the_media_sizes_follow_the_printer_chosen() {
    let (jobs, asked) = (Jobs::default(), Asked::default());
    let services = Services { print: Some(Box::new(PaperPrint(jobs.clone(), asked.clone()))), ..Default::default() };
    let mut app = crate::testing::windowed(VectorcraftApp::new(Session::new(), services));
    app.run("file.new", json!({"width": 120, "height": 90})).unwrap();
    app.run("file.print", json!({})).unwrap();
    pump(&mut app);
    assert!(try_set(&mut app, "media", json!("printer:CR80")).is_err(), "Office's driver has no CR80 card");
    set(&mut app, "printer", json!("Card"));
    pump(&mut app);
    // The card printer's Letter is the dialog's own Letter.
    set(&mut app, "media", json!("letter"));
    set(&mut app, "media", json!("printer:CR80"));
    pump(&mut app);
    let f = fields(&app);
    assert_eq!((f["width"].as_f64(), f["height"].as_f64()), (Some(153.0), Some(243.0)), "{f}");
    confirm(&mut app);
    assert!(!is_open(&app));
    let job = jobs.borrow();
    let page = &vectorcraft_pdf::info(&job[0].2, None).unwrap().pages[0];
    let (short, long) = (page.width.min(page.height), page.width.max(page.height));
    assert!((short - 153.0).abs() < 0.5 && (long - 243.0).abs() < 0.5, "printed on the card: {} × {}", page.width, page.height);
    let saved = app.session.active().unwrap().doc.print_setup.clone().unwrap();
    assert_eq!(saved["media"], "custom", "the document keeps the card as its size");
    // Each printer's driver is asked once, when it is chosen.
    assert_eq!(*asked.borrow(), ["Office", "Card"]);
}

#[test]
fn switching_printers_keeps_an_unlisted_paper_as_a_custom_size() {
    let services = Services { print: Some(Box::new(PaperPrint(Jobs::default(), Asked::default()))), ..Default::default() };
    let mut app = crate::testing::windowed(VectorcraftApp::new(Session::new(), services));
    app.run("file.new", json!({"width": 120, "height": 90})).unwrap();
    app.run("file.print", json!({})).unwrap();
    pump(&mut app);
    set(&mut app, "printer", json!("Card"));
    pump(&mut app);
    // The printer changes in the same frame as the card is chosen, before Width and Height take its size.
    set(&mut app, "media", json!("printer:CR80"));
    set(&mut app, "printer", json!("Office"));
    pump(&mut app);
    let f = fields(&app);
    assert_eq!(f["media"], "custom");
    assert_eq!((f["width"].as_f64(), f["height"].as_f64()), (Some(153.0), Some(243.0)), "{f}");
    assert!(try_set(&mut app, "media", json!("printer:CR80")).is_err());
}

/// Three card printers: Card and Twin list a CR80 card at 153 × 243 points, and Badge lists a CR80 at 200 × 300.
struct CardPrinters;

impl PrintService for CardPrinters {
    fn printers(&mut self) -> Vec<Printer> {
        vec![Printer::new("Card").is_default(true), Printer::new("Twin"), Printer::new("Badge")]
    }

    fn print(&mut self, job: &PrintJob) -> Result<String, String> {
        MockPrint(Jobs::default()).print(job)
    }

    fn papers(&mut self, printer: &str, _fresh: bool) -> Papers {
        let (width, height) = if printer == "Badge" { (200.0, 300.0) } else { (153.0, 243.0) };
        Papers::Ready(vec![crate::print::Paper { key: "CR80".into(), label: "CR80 Card".into(), width, height, hundredths: None, saved: false }])
    }
}

#[test]
fn a_paper_keyword_another_printer_lists_at_another_size_becomes_a_custom_size() {
    let services = Services { print: Some(Box::new(CardPrinters)), ..Default::default() };
    let mut app = crate::testing::windowed(VectorcraftApp::new(Session::new(), services));
    app.run("file.new", json!({"width": 120, "height": 90})).unwrap();
    app.run("file.print", json!({})).unwrap();
    pump(&mut app);
    set(&mut app, "media", json!("printer:CR80"));
    pump(&mut app);
    // Twin's CR80 is the same size, so it stays chosen.
    set(&mut app, "printer", json!("Twin"));
    pump(&mut app);
    let f = fields(&app);
    assert_eq!(f["media"], "printer:CR80", "{f}");
    assert_eq!((f["width"].as_f64(), f["height"].as_f64()), (Some(153.0), Some(243.0)), "{f}");
    // Badge's CR80 is another size: the card keeps its size as a custom size.
    set(&mut app, "printer", json!("Badge"));
    pump(&mut app);
    let f = fields(&app);
    assert_eq!(f["media"], "custom", "{f}");
    assert_eq!((f["width"].as_f64(), f["height"].as_f64()), (Some(153.0), Some(243.0)), "{f}");
}

/// Two printers list a paper named Wide: Near at 611.2 × 792 points, Far at 611.6 × 792, within half a point of Letter.
struct NearLetter;

impl PrintService for NearLetter {
    fn printers(&mut self) -> Vec<Printer> {
        vec![Printer::new("Near").is_default(true), Printer::new("Far")]
    }

    fn print(&mut self, job: &PrintJob) -> Result<String, String> {
        MockPrint(Jobs::default()).print(job)
    }

    fn papers(&mut self, printer: &str, _fresh: bool) -> Papers {
        let width = if printer == "Far" { 611.6 } else { 611.2 };
        Papers::Ready(vec![crate::print::Paper { key: "Wide".into(), label: "Wide".into(), width, height: 792.0, hundredths: None, saved: false }])
    }
}

#[test]
fn a_kept_paper_the_new_printer_lists_at_a_built_in_size_becomes_that_size() {
    let services = Services { print: Some(Box::new(NearLetter)), ..Default::default() };
    let mut app = crate::testing::windowed(VectorcraftApp::new(Session::new(), services));
    app.run("file.new", json!({"width": 120, "height": 90})).unwrap();
    app.run("file.print", json!({})).unwrap();
    pump(&mut app);
    set(&mut app, "media", json!("printer:Wide"));
    pump(&mut app);
    // Far's Wide is within half a point of Near's and of Letter, and its Size list offers it as Letter.
    set(&mut app, "printer", json!("Far"));
    pump(&mut app);
    pump(&mut app);
    let f = fields(&app);
    assert_eq!(f["media"], "letter", "{f}");
    assert!(try_set(&mut app, "media", json!("printer:Wide")).is_err(), "the Size list offers Letter in its place");
}

/// Card lists a CR80 card; Twin's driver answers with the same CR80 once `ready` is set.
struct PendingTwin(Rc<Cell<bool>>);

impl PrintService for PendingTwin {
    fn printers(&mut self) -> Vec<Printer> {
        vec![Printer::new("Card").is_default(true), Printer::new("Twin")]
    }

    fn print(&mut self, job: &PrintJob) -> Result<String, String> {
        MockPrint(Jobs::default()).print(job)
    }

    fn papers(&mut self, printer: &str, fresh: bool) -> Papers {
        if printer == "Twin" && !self.0.get() { Papers::Pending } else { CardPrinters.papers(printer, fresh) }
    }
}

#[test]
fn a_paper_stays_chosen_while_the_new_printer_looks_up_its_sizes() {
    let ready = Rc::new(Cell::new(false));
    let services = Services { print: Some(Box::new(PendingTwin(ready.clone()))), ..Default::default() };
    let mut app = crate::testing::windowed(VectorcraftApp::new(Session::new(), services));
    app.run("file.new", json!({"width": 120, "height": 90})).unwrap();
    app.run("file.print", json!({})).unwrap();
    pump(&mut app);
    set(&mut app, "media", json!("printer:CR80"));
    pump(&mut app);
    set(&mut app, "printer", json!("Twin"));
    pump(&mut app);
    pump(&mut app);
    let f = fields(&app);
    assert_eq!(f["media"], "printer:CR80", "Twin's driver has not answered yet: {f}");
    assert_eq!((f["width"].as_f64(), f["height"].as_f64()), (Some(153.0), Some(243.0)), "{f}");
    // Twin lists the same CR80, so it stays chosen.
    ready.set(true);
    pump(&mut app);
    pump(&mut app);
    let f = fields(&app);
    assert_eq!(f["media"], "printer:CR80", "{f}");
    assert_eq!((f["width"].as_f64(), f["height"].as_f64()), (Some(153.0), Some(243.0)), "{f}");
}

#[test]
fn a_preset_saved_as_a_printer_paper_is_chosen_keeps_its_size() {
    let services = Services { print: Some(Box::new(PaperPrint(Jobs::default(), Asked::default()))), ..Default::default() };
    let mut app = crate::testing::windowed(VectorcraftApp::new(Session::new(), services));
    app.run("file.new", json!({"width": 120, "height": 90})).unwrap();
    app.run("file.print", json!({})).unwrap();
    pump(&mut app);
    set(&mut app, "printer", json!("Card"));
    pump(&mut app);
    press(&mut app, "New…");
    pump(&mut app);
    call(&mut app, "ui.text", json!({"text": "Cards"}));
    // The card is chosen in the frame the name is confirmed, before Width and Height take its size.
    let ctx = ctx(&app);
    let (enter, _reply) = craft::automation::ControlRequest::new("ui.key", json!({"key": "Enter"}));
    let _ = crate::control::handle(&mut app, &ctx, &enter);
    set(&mut app, "media", json!("printer:CR80"));
    pump(&mut app);
    pump(&mut app);
    let saved = app.session.prefs.print_presets.iter().find(|p| p.name == "Cards").expect("the preset was saved").settings.clone();
    assert_eq!((saved.media, saved.width, saved.height), (vectorcraft_pdf::Media::Custom, 153.0, 243.0));
}

#[test]
fn confirming_after_switching_printers_keeps_the_selected_paper_size() {
    let jobs = Jobs::default();
    let services = Services { print: Some(Box::new(PaperPrint(jobs.clone(), Asked::default()))), ..Default::default() };
    let mut app = crate::testing::windowed(VectorcraftApp::new(Session::new(), services));
    app.run("file.new", json!({"width": 120, "height": 90})).unwrap();
    app.run("file.print", json!({})).unwrap();
    pump(&mut app);
    set(&mut app, "printer", json!("Card"));
    pump(&mut app);
    set(&mut app, "media", json!("printer:CR80"));
    set(&mut app, "printer", json!("Office"));
    confirm(&mut app);
    assert!(!is_open(&app));
    let job = jobs.borrow();
    assert_eq!(job.len(), 1);
    assert_eq!(job[0].0.as_deref(), Some("Office"));
    let page = &vectorcraft_pdf::info(&job[0].2, None).unwrap().pages[0];
    let (short, long) = (page.width.min(page.height), page.width.max(page.height));
    assert!((short - 153.0).abs() < 0.5 && (long - 243.0).abs() < 0.5, "printed on the card: {} × {}", page.width, page.height);
}

#[test]
fn a_printer_paper_prints_at_its_size_and_a_preset_replaces_it() {
    let jobs = Jobs::default();
    let services = Services { print: Some(Box::new(PaperPrint(jobs.clone(), Asked::default()))), ..Default::default() };
    let mut app = crate::testing::windowed(VectorcraftApp::new(Session::new(), services));
    app.run("file.new", json!({"width": 120, "height": 90})).unwrap();
    app.run("print.presets.save", json!({"name": "Big", "settings": {"media": "custom", "width": 400, "height": 500}})).unwrap();
    app.run("file.print", json!({})).unwrap();
    pump(&mut app);
    set(&mut app, "printer", json!("Card"));
    pump(&mut app);
    set(&mut app, "media", json!("printer:CR80"));
    pump(&mut app);
    // A preset's own size replaces the card's.
    set(&mut app, "preset", json!("Big"));
    pump(&mut app);
    pump(&mut app);
    let f = fields(&app);
    assert_eq!((f["media"].as_str(), f["width"].as_f64(), f["height"].as_f64()), (Some("custom"), Some(400.0), Some(500.0)), "{f}");
    // The card chosen and OK pressed before the dialog is served again still prints on the card.
    set(&mut app, "media", json!("printer:CR80"));
    confirm(&mut app);
    assert!(!is_open(&app));
    let job = jobs.borrow();
    let page = &vectorcraft_pdf::info(&job[0].2, None).unwrap().pages[0];
    let (short, long) = (page.width.min(page.height), page.width.max(page.height));
    assert!((short - 153.0).abs() < 0.5 && (long - 243.0).abs() < 0.5, "printed on the card: {} × {}", page.width, page.height);
}

#[test]
fn a_preset_size_the_printer_does_not_list_stays_a_choice() {
    let services = Services { print: Some(Box::new(PaperPrint(Jobs::default(), Asked::default()))), ..Default::default() };
    let mut app = crate::testing::windowed(VectorcraftApp::new(Session::new(), services));
    app.run("file.new", json!({"width": 120, "height": 90})).unwrap();
    app.run("print.presets.save", json!({"name": "Tall", "settings": {"media": "a3"}})).unwrap();
    app.run("file.print", json!({})).unwrap();
    pump(&mut app);
    set(&mut app, "printer", json!("Card"));
    pump(&mut app);
    assert!(try_set(&mut app, "media", json!("a3")).is_err(), "the card printer lists no A3");
    set(&mut app, "preset", json!("Tall"));
    pump(&mut app);
    pump(&mut app);
    assert_eq!(fields(&app)["media"], "a3");
    // A3 is offered while it is chosen, so choosing another size and going back works.
    set(&mut app, "media", json!("letter"));
    set(&mut app, "media", json!("a3"));
}

#[test]
fn a_ppd_lists_its_paper_dimensions_by_name() {
    let ppd = "*OpenUI *PageSize/Media Size: PickOne\r\n\
        *PageSize Letter/US Letter: \"<</PageSize[612 792]>>setpagedevice\"\r\n\
        *PageSize CR80/CR80 Card: \"<</PageSize[153 243]>>setpagedevice\"\r\n\
        *CloseUI: *PageSize\r\n\
        *PaperDimension Letter: \"612 792\"\r\n\
        *PaperDimension CR80: \"153 243\"\r\n\
        *PaperDimension CR80: \"100 100\"\r\n\
        *PaperDimension Label/25 mm Label: \"70 70\"\r\n\
        *PaperDimension Speck/Speck: \"2 2\"\r\n\
        *PaperDimension Bad: \"612\"\r\n\
        *PaperDimension Roll/Banner Roll: \"612 14400\"\r\n";
    let papers = crate::print::ppd_papers(ppd);
    let got: Vec<(&str, &str, f64, f64)> = papers.iter().map(|p| (p.key.as_str(), p.label.as_str(), p.width, p.height)).collect();
    // Label stock under an inch is listed. The repeated CR80, a size below 3 pt and a line without a height are
    // left out.
    assert_eq!(
        got,
        [
            ("Letter", "US Letter", 612.0, 792.0),
            ("CR80", "CR80 Card", 153.0, 243.0),
            ("Label", "25 mm Label", 70.0, 70.0),
            ("Roll", "Banner Roll", 612.0, 14400.0)
        ]
    );
}

/// The open Size list shows the whole keyword of each PPD size with a shared name in a window of 800 points, the smallest
/// main window, also when the dialog opens at 1400 points and the window then narrows. One of the names has only wide
/// letters.
#[test]
fn the_size_list_shows_each_full_ppd_keyword_at_the_minimum_window_width() {
    let dir = vectorcraft_testkit::TempDir::new("vc-print-ppd-long-keywords");
    let path = dir.join("card.ppd");
    let keywords = ["HeavyCardFullBleedPrintA", "HeavyCardFullBleedPrintB", "WideA", "WideB"];
    let [first, second, third, fourth] = keywords;
    let (name, wide_name) = ("Heavy card stock for full bleed printing", "M".repeat(60));
    let ppd = format!(
        "*PPD-Adobe: \"4.3\"\n*DefaultPageSize: {first}\n\
         *PageSize {first}/{name}: \"/PageSize[153 243]\"\n\
         *PageSize {second}/{name}: \"/PageSize[243 153]\"\n\
         *PageSize {third}/{wide_name}: \"/PageSize[200 300]\"\n\
         *PageSize {fourth}/{wide_name}: \"/PageSize[300 200]\"\n"
    );
    std::fs::write(&path, ppd).unwrap();

    // The window is tall enough to show the Size row without scrolling.
    let size = egui::vec2(800.0, 1300.0);
    for width in [800.0, 1400.0] {
        let (mut app, _) = app();
        let initial_size = egui::vec2(width, size.y);
        window_texts_in(&mut app, initial_size);
        app.run("file.print", json!({})).unwrap();
        set(&mut app, "ppd.path", json!(path.to_string_lossy()));
        window_texts_in(&mut app, initial_size);
        window_texts_in(&mut app, size);
        press_control(&mut app, json!({"name": "Size", "role": "ComboBox"}));
        // These frames let the open list fade in.
        window_texts_in(&mut app, size);
        let ctx = ctx(&app);
        let out = crate::testing::app_frame(&mut app, &ctx, Default::default());
        let shapes = crate::tests_labels::painted_shapes(&out.shapes);
        for keyword in keywords {
            let suffix = format!(" ({keyword})");
            let runs: Vec<_> = shapes
                .iter()
                .filter_map(|(shape, transform, clip)| match shape {
                    egui::Shape::Text(text) if text.galley.text().ends_with(&suffix) => {
                        Some((text.galley.elided, *transform * text.visual_bounding_rect(), *clip))
                    }
                    _ => None,
                })
                .collect();
            assert!(!runs.is_empty(), "Size paints a row for {keyword} after opening at {width} points");
            assert!(
                runs.iter().any(|(elided, bounds, clip)| !elided && clip.expand(1.0).contains_rect(*bounds)),
                "Size paints the full row for {keyword} after opening at {width} points: {runs:?}"
            );
        }
    }
}

/// A paper size as craft-print lists it for a Windows driver, in micrometers.
fn driver_size(name: &str, width: u32, height: u32) -> craft::print::WindowsPaperSize {
    let mut size = craft::print::WindowsPaperSize::default();
    size.name = name.into();
    size.width = width;
    size.height = height;
    size
}

/// The driver sizes in `out`: a name, a width and a height in hundredths of an inch on each line, between tabs.
fn driver_sizes(out: &str) -> Vec<craft::print::WindowsPaperSize> {
    out.lines()
        .map(|line| {
            let [name, width, height] = line.split('\t').collect::<Vec<_>>()[..] else { panic!("not a name and two sides: {line:?}") };
            let um = |side: &str| side.parse::<u32>().unwrap() * 254;
            driver_size(name, um(width), um(height))
        })
        .collect()
}

#[test]
fn windows_papers_have_the_size_the_driver_gives() {
    let sizes = [
        driver_size("Letter", 215_900, 279_400),
        driver_size("Card", 54_000, 85_600),
        driver_size("Banner", 215_900, 508_000),
        driver_size(" ", 54_000, 85_600),
        driver_size("Tiny", 2_540, 2_540),
        driver_size("Speck", 1_016, 1_016),
    ];
    let papers = crate::print::windows_papers(&sizes);
    let got: Vec<(&str, &str, f64, f64)> = papers.iter().map(|p| (p.key.as_str(), p.label.as_str(), p.width, p.height)).collect();
    // The size with a blank name and Speck, under 3 pt, are left out.
    assert_eq!(got.len(), 4, "{got:?}");
    assert_eq!((got[0].0, got[0].1), ("Letter", "Letter"));
    assert!((got[0].2 - 612.0).abs() < 1e-9 && (got[0].3 - 792.0).abs() < 1e-9);
    assert_eq!((got[1].0, got[1].1), ("Card", "Card"));
    // 54 x 85.6 mm, not the 54.1 x 85.6 mm of 213 x 337 hundredths of an inch.
    assert!((got[1].2 - 153.07).abs() < 1e-9 && (got[1].3 - 242.65).abs() < 1e-9, "{:?}", got[1]);
    assert_eq!((got[2].0, got[2].1), ("Banner", "Banner"));
    // A tenth of an inch (7.2 pt) is listed.
    assert_eq!((got[3].0, got[3].1), ("Tiny", "Tiny"));
    assert!((got[3].2 - 7.2).abs() < 1e-9 && (got[3].3 - 7.2).abs() < 1e-9, "{:?}", got[3]);
}

#[test]
fn a_windows_paper_side_is_cut_to_tenths_of_a_millimeter_before_it_is_rounded() {
    // The key of a size whose name another size shares holds the size in hundredths of an inch.
    // Rounding 104775 µm and 98425 µm without the cut gives 413 and 388.
    let sizes = [
        driver_size("Envelope", 104_775, 241_300),
        driver_size("Envelope", 98_425, 190_500),
        driver_size("Envelope", 210_000, 297_000),
        driver_size("Envelope", 215_900, 279_400),
    ];
    let papers = crate::print::windows_papers(&sizes);
    let keys: Vec<&str> = papers.iter().map(|p| p.key.as_str()).collect();
    assert_eq!(keys, ["Envelope\t412x950", "Envelope\t387x750", "Envelope\t827x1169", "Envelope\t850x1100"]);
    // The name stays the driver's: the dialog writes the sides after it, in the language of the interface.
    let names: Vec<&str> = papers.iter().map(|p| p.label.as_str()).collect();
    assert_eq!(names, ["Envelope"; 4]);
}

#[test]
fn a_job_on_a_windows_paper_asks_for_the_size_the_driver_lists() {
    // 420 mm is 1654 hundredths of an inch, which are 420.116 mm.
    let sizes = vec![driver_size("Poster", 300_000, 420_000), driver_size("Envelope", 104_775, 241_300)];
    let mut app = driver_papers_app(&sizes);
    for size in &sizes {
        let jobs = PaperSizes::default();
        app.services.print = Some(Box::new(DriverPapers(sizes.clone(), jobs.clone())));
        app.run("file.print", json!({})).unwrap();
        pump(&mut app);
        set(&mut app, "autoRotate", json!(false));
        set(&mut app, "media", json!(format!("printer:{}", size.name)));
        pump(&mut app);
        confirm(&mut app);
        let sent = jobs.borrow().clone();
        assert_eq!(sent.len(), 1, "{}: {sent:?}", size.name);
        // The size in points is kept to a hundredth, which is 3.5 µm.
        let off = |pt: f64, listed: u32| (pt * 25_400.0 / 72.0 - f64::from(listed)).abs();
        assert!(off(sent[0].0, size.width) < 4.0 && off(sent[0].1, size.height) < 4.0, "{}: {sent:?}", size.name);
    }
}

#[test]
fn windows_sizes_that_are_the_same_in_hundredths_of_an_inch_are_one_built_in_size() {
    // Both have 827 x 1169 hundredths of an inch, and each paper keeps the size its driver gives.
    let sizes = [driver_size("A4", 210_000, 297_000), driver_size("A4 Borderless", 210_000, 297_040)];
    let papers = crate::print::windows_papers(&sizes);
    let got: Vec<(f64, f64)> = papers.iter().map(|p| (p.width, p.height)).collect();
    assert_eq!(got, [(595.28, 841.89), (595.28, 842.0)]);
    let mut app = driver_papers_app(&sizes);
    app.run("file.print", json!({})).unwrap();
    pump(&mut app);
    set(&mut app, "media", json!("a4"));
    assert!(try_set(&mut app, "media", json!("printer:A4 Borderless")).is_err(), "the list has A4 once");
    // A size that differs in hundredths of an inch keeps both under their names.
    let mut app = driver_papers_app(&[sizes[0].clone(), driver_size("A4 Long", 210_000, 297_150)]);
    app.run("file.print", json!({})).unwrap();
    pump(&mut app);
    set(&mut app, "media", json!("printer:A4"));
    set(&mut app, "media", json!("printer:A4 Long"));
}

/// The page size of each job sent, in points.
type PaperSizes = Rc<RefCell<Vec<(f64, f64)>>>;

/// One printer, Office, whose Windows driver lists these sizes, and the page size of each job sent to it.
struct DriverPapers(Vec<craft::print::WindowsPaperSize>, PaperSizes);

/// A document open in an app that prints to [`DriverPapers`] of these sizes.
fn driver_papers_app(sizes: &[craft::print::WindowsPaperSize]) -> VectorcraftApp {
    let services = Services { print: Some(Box::new(DriverPapers(sizes.to_vec(), PaperSizes::default()))), ..Default::default() };
    let mut app = crate::testing::windowed(VectorcraftApp::new(Session::new(), services));
    app.run("file.new", json!({"width": 120, "height": 90})).unwrap();
    app
}

impl PrintService for DriverPapers {
    fn printers(&mut self) -> Vec<Printer> {
        vec![Printer::new("Office").is_default(true)]
    }

    fn print(&mut self, job: &PrintJob) -> Result<String, String> {
        let pages = vectorcraft_pdf::info(job.pdf, None).unwrap().pages;
        self.1.borrow_mut().extend(pages.iter().map(|p| (p.width, p.height)));
        Ok("Sent".into())
    }

    fn papers(&mut self, _printer: &str, _fresh: bool) -> Papers {
        Papers::Ready(crate::print::windows_papers(&self.0))
    }
}

#[test]
fn a_queue_without_a_ppd_lists_the_paper_sizes_lpoptions_reports() {
    let out = "ColorModel/Color Mode: Gray *RGB\n\
        PageSize/Media Size: *Letter A4 Legal na_index-4x6_4x6in iso_a5_148x210mm B5 ISOB4 Custom.WIDTHxHEIGHT Unknown Letter\r\n\
        media/Media: om_cr80_54x85.6mm om_label_25x25mm tiny_1x1mm\n\
        InputSlot/Source: *Auto Tray1\n";
    let papers = crate::print::lpoptions_papers(out);
    let got: Vec<(&str, i64, i64)> = papers.iter().map(|p| (p.key.as_str(), p.width.round() as i64, p.height.round() as i64)).collect();
    // The custom size, the keyword of unknown size, the repeated Letter and a size below 3 pt are left out; 25 mm
    // label stock is listed.
    assert_eq!(
        got,
        [
            ("Letter", 612, 792),
            ("A4", 595, 842),
            ("Legal", 612, 1008),
            ("na_index-4x6_4x6in", 288, 432),
            ("iso_a5_148x210mm", 420, 595),
            // CUPS names the JIS B sizes B4 and B5, and the ISO ones ISOB4 and ISOB5.
            ("B5", 516, 729),
            ("ISOB4", 709, 1001),
            ("om_cr80_54x85.6mm", 153, 243),
            ("om_label_25x25mm", 71, 71)
        ]
    );
    assert!(crate::print::lpoptions_papers("PageSize: \nbroken\nInputSlot: *A4\n").is_empty());
}

#[test]
fn a_queue_without_any_ppd_lists_the_media_its_ipp_attributes_report() {
    let out = "\"get-printer-attributes.test\":\n\
        \x20       media-default (keyword) = na_letter_8.5x11in\n\
        \x20       media-supported (1setOf keyword) = na_letter_8.5x11in,iso_a4_210x297mm,custom_min_1x1in,oe_photo-l_3.5x5in,na_letter_8.5x11in\r\n\
        \x20       media-ready (1setOf keyword) = iso_a5_148x210mm\n";
    let papers = crate::print::ipp_papers(out);
    let got: Vec<(&str, i64, i64)> = papers.iter().map(|p| (p.key.as_str(), p.width.round() as i64, p.height.round() as i64)).collect();
    // Only media-supported counts; the custom range and the repeated Letter are left out.
    assert_eq!(got, [("na_letter_8.5x11in", 612, 792), ("iso_a4_210x297mm", 595, 842), ("oe_photo-l_3.5x5in", 252, 360)]);
    assert!(crate::print::ipp_papers("media-supported (1setOf keyword) = \n").is_empty());
}

#[test]
fn the_ipp_lookup_asks_the_scheduler_cups_uses_for_the_queue() {
    use crate::print::ipp_queue_uri;
    assert_eq!(ipp_queue_uri(None, None, "Office+Color").as_deref(), Some("ipp://localhost/printers/Office%2BColor"));
    assert_eq!(ipp_queue_uri(Some(" "), None, "Lab").as_deref(), Some("ipp://localhost/printers/Lab"));
    assert_eq!(ipp_queue_uri(Some("print.example.com:631/version=1.1"), None, "Lab").as_deref(), Some("ipp://print.example.com:631/printers/Lab"));
    assert_eq!(ipp_queue_uri(Some("/run/cups/cups.sock"), None, "Lab"), None, "a domain socket has no URI");
    assert_eq!(ipp_queue_uri(None, None, ""), None);
}

#[test]
fn the_ipp_lookup_uses_ipp_port_for_a_server_without_a_port() {
    use crate::print::{ipp_port, ipp_queue_uri};
    assert_eq!(ipp_queue_uri(Some("print.example.com"), Some(8631), "Lab").as_deref(), Some("ipp://print.example.com:8631/printers/Lab"));
    assert_eq!(
        ipp_queue_uri(None, Some(8631), "Lab").as_deref(),
        Some("ipp://localhost/printers/Lab"),
        "with no server named, CUPS uses its domain socket, not IPP_PORT"
    );
    assert_eq!(
        ipp_queue_uri(Some("print.example.com:631"), Some(8631), "Lab").as_deref(),
        Some("ipp://print.example.com:631/printers/Lab"),
        "a port in the server name wins"
    );
    assert_eq!(ipp_queue_uri(Some("[::1]"), Some(8631), "Lab").as_deref(), Some("ipp://[::1]:8631/printers/Lab"));
    assert_eq!(ipp_queue_uri(Some("[::1]:632"), Some(8631), "Lab").as_deref(), Some("ipp://[::1]:632/printers/Lab"));
    assert_eq!(ipp_port(Some("8631")), Some(8631));
    for invalid in [None, Some(""), Some("0"), Some("70000"), Some("ipp")] {
        assert_eq!(ipp_port(invalid), None, "{invalid:?}");
    }
    assert_eq!(ipp_queue_uri(Some("print.example.com"), ipp_port(Some("x")), "Lab").as_deref(), Some("ipp://print.example.com/printers/Lab"));
}

#[test]
fn a_bare_ipv6_server_gets_brackets_in_the_queue_uri() {
    use crate::print::ipp_queue_uri;
    assert_eq!(ipp_queue_uri(Some("2001:db8::beef"), None, "Lab").as_deref(), Some("ipp://[2001:db8::beef]/printers/Lab"));
    assert_eq!(ipp_queue_uri(Some("2001:db8::beef"), Some(8631), "Lab").as_deref(), Some("ipp://[2001:db8::beef]:8631/printers/Lab"));
    assert_eq!(ipp_queue_uri(Some("fd00::cafe/version=1.1"), None, "Lab").as_deref(), Some("ipp://[fd00::cafe]/printers/Lab"));
    assert_eq!(ipp_queue_uri(Some("fd00::cafe:8631"), None, "Lab").as_deref(), Some("ipp://[fd00::cafe]:8631/printers/Lab"));
    assert_eq!(ipp_queue_uri(Some("fd00::cafe:8631"), Some(631), "Lab").as_deref(), Some("ipp://[fd00::cafe]:8631/printers/Lab"));
    assert_eq!(ipp_queue_uri(Some("fe80::abcd%eth0"), None, "Lab").as_deref(), Some("ipp://[fe80::abcd%25eth0]/printers/Lab"));
    assert_eq!(ipp_queue_uri(Some("print.example.com:8631"), Some(631), "Lab").as_deref(), Some("ipp://print.example.com:8631/printers/Lab"));
}

#[test]
fn ipp_port_completes_a_server_named_without_a_port() {
    use crate::print::server_with_ipp_port;
    assert_eq!(server_with_ipp_port("localhost", Some(8631)), "localhost:8631");
    assert_eq!(server_with_ipp_port("localhost/version=1.1", Some(8631)), "localhost:8631/version=1.1");
    assert_eq!(server_with_ipp_port("fd00::cafe", Some(8631)), "[fd00::cafe]:8631");
    assert_eq!(server_with_ipp_port("2001:db8::1", Some(8631)), "2001:db8::1", "CUPS reads a last group of digits as the port");
    assert_eq!(server_with_ipp_port("[::1]", Some(8631)), "[::1]:8631");
    assert_eq!(server_with_ipp_port("localhost:631", Some(8631)), "localhost:631", "a port in the server name wins");
    assert_eq!(server_with_ipp_port("[::1]:631", Some(8631)), "[::1]:631");
    assert_eq!(server_with_ipp_port("/run/cups/cups.sock", Some(8631)), "/run/cups/cups.sock", "a domain socket has no port");
    assert_eq!(server_with_ipp_port("localhost", None), "localhost");
}

/// What the paper-keyword service was asked to print on: each job's paper.
type SentPapers = Rc<RefCell<Vec<Option<String>>>>;

/// One printer, Card, whose driver lists US Letter and a CR80 card, and which keeps each job's paper keyword.
struct KeywordPrint(SentPapers, bool);

impl PrintService for KeywordPrint {
    fn applies_paper(&self) -> bool {
        self.1
    }

    fn printers(&mut self) -> Vec<Printer> {
        vec![Printer::new("Card").is_default(true), Printer::new("Slow")]
    }

    fn print(&mut self, job: &PrintJob) -> Result<String, String> {
        self.0.borrow_mut().push(job.paper.map(str::to_string));
        Ok("Sent".into())
    }

    fn papers(&mut self, printer: &str, _fresh: bool) -> Papers {
        if printer == "Slow" {
            return Papers::Pending;
        }
        let paper = |key: &str, label: &str, width, height| crate::print::Paper {
            key: key.into(),
            label: label.into(),
            width,
            height,
            hundredths: None,
            saved: false,
        };
        Papers::Ready(vec![paper("Letter", "US Letter", 612.0, 792.0), paper("CR80", "CR80 Card", 153.0, 243.0)])
    }
}

#[test]
fn windows_paper_sizes_that_share_a_name_are_all_listed() {
    // A driver form whose name looks like a size suffix is a size of its own.
    let out = "Custom\t400\t600\nCustom\t500\t1181\nCustom\t400\t600\nCustom 500x1181\t520\t720\nCustom (4 x 6 in)\t300\t300\n";
    let papers = crate::print::windows_papers(&driver_sizes(out));
    let labels: Vec<&str> = papers.iter().map(|p| p.label.as_str()).collect();
    // Both sizes named Custom are listed under the driver's name for them, and the repeat of the first size is left out.
    assert_eq!(labels, ["Custom", "Custom", "Custom 500x1181", "Custom (4 x 6 in)"]);
    let mut keys: Vec<&str> = papers.iter().map(|p| p.key.as_str()).collect();
    keys.sort_unstable();
    keys.dedup();
    assert_eq!(keys.len(), 4, "{keys:?}");
    assert!((papers[1].width - 360.0).abs() < 1e-9 && (papers[1].height - 850.32).abs() < 1e-9);
}

/// Printers on a Mac with paper sizes saved under Manage Custom Sizes: Office's driver lists no papers, and Card's lists
/// US Letter. Lid was removed in macOS by the time Late is looked up. Each job's paper is recorded.
struct SavedPaperPrint(Rc<RefCell<Vec<Option<String>>>>);

impl PrintService for SavedPaperPrint {
    fn printers(&mut self) -> Vec<Printer> {
        vec![Printer::new("Office").is_default(true), Printer::new("Card"), Printer::new("Late")]
    }

    fn applies_paper(&self) -> bool {
        true
    }

    fn print(&mut self, job: &PrintJob) -> Result<String, String> {
        self.0.borrow_mut().push(job.paper.map(str::to_owned));
        Ok("Sent".into())
    }

    fn papers(&mut self, printer: &str, _fresh: bool) -> Papers {
        let mut papers = match printer {
            "Card" => crate::print::ppd_papers("*PaperDimension Letter/US Letter: \"612 792\"\n"),
            _ => vec![],
        };
        let saved = [("Jar", 144.5, 72.0), ("Lid", 144.5, 72.0), ("My Letter", 612.0, 792.0), ("Flyer", 792.0, 612.0), ("Dot", 2.0, 2.0)];
        let saved = saved.into_iter().filter(|(name, ..)| printer != "Late" || *name != "Lid");
        crate::print::add_saved_papers(&mut papers, saved.map(|(name, w, h)| (name.to_string(), w, h)));
        Papers::Ready(papers)
    }
}

#[test]
fn sizes_saved_in_macos_are_listed_by_name_and_print_at_their_size() {
    let sent = Rc::new(RefCell::new(Vec::new()));
    let services = Services { print: Some(Box::new(SavedPaperPrint(sent.clone()))), ..Default::default() };
    let mut app = crate::testing::windowed(VectorcraftApp::new(Session::new(), services));
    app.run("file.new", json!({"width": 120, "height": 60})).unwrap();
    // The saved size, the printer and the paper its job asks for.
    let cases = [
        // On a driver without papers of its own, the dialog's own papers stay too.
        ("Office", "printer:Custom.144.5x72\tJar", (144.5, 72.0), Some("Custom.144.5x72")),
        ("Card", "printer:Custom.144.5x72\tLid", (144.5, 72.0), Some("Custom.144.5x72")),
        // Sizes of a paper the dialog or the driver has keep their names, and that paper stays `letter`.
        ("Card", "printer:Custom.612x792\tMy Letter", (612.0, 792.0), Some("Custom.612x792")),
        ("Card", "printer:Custom.792x612\tFlyer", (792.0, 612.0), Some("Custom.792x612")),
        ("Card", "letter", (612.0, 792.0), Some("Letter")),
        ("Office", "a4", (595.28, 841.89), None),
    ];
    for (printer, media, (width, height), paper) in cases {
        app.run("file.print", json!({})).unwrap();
        pump(&mut app);
        set(&mut app, "printer", json!(printer));
        pump(&mut app);
        assert!(try_set(&mut app, "media", json!("printer:Custom.2x2\tDot")).is_err(), "2 pt is under the smallest paper");
        set(&mut app, "media", json!(media));
        pump(&mut app);
        if media.starts_with("printer:") {
            let f = fields(&app);
            assert_eq!((f["width"].as_f64(), f["height"].as_f64()), (Some(width), Some(height)), "{media}: {f}");
        }
        confirm(&mut app);
        assert!(!is_open(&app), "{media}");
        assert_eq!(sent.borrow_mut().pop(), Some(paper.map(str::to_owned)), "{printer}, {media}");
    }
}

#[test]
fn a_size_saved_in_macos_stays_chosen_on_another_printer() {
    let sent = Rc::new(RefCell::new(Vec::new()));
    let services = Services { print: Some(Box::new(SavedPaperPrint(sent.clone()))), ..Default::default() };
    let mut app = crate::testing::windowed(VectorcraftApp::new(Session::new(), services));
    app.run("file.new", json!({"width": 120, "height": 60})).unwrap();
    app.run("file.print", json!({})).unwrap();
    pump(&mut app);
    set(&mut app, "media", json!("printer:Custom.144.5x72\tLid"));
    pump(&mut app);
    set(&mut app, "printer", json!("Card"));
    pump(&mut app);
    assert_eq!(fields(&app)["media"], "printer:Custom.144.5x72\tLid");
    confirm(&mut app);
    assert_eq!(*sent.borrow(), [Some("Custom.144.5x72".to_string())]);
}

#[test]
fn a_saved_size_removed_in_macos_becomes_custom_not_another_of_its_size() {
    let sent = Rc::new(RefCell::new(Vec::new()));
    let services = Services { print: Some(Box::new(SavedPaperPrint(sent.clone()))), ..Default::default() };
    let mut app = crate::testing::windowed(VectorcraftApp::new(Session::new(), services));
    app.run("file.new", json!({"width": 120, "height": 60})).unwrap();
    app.run("file.print", json!({})).unwrap();
    pump(&mut app);
    set(&mut app, "media", json!("printer:Custom.144.5x72\tLid"));
    pump(&mut app);
    set(&mut app, "printer", json!("Late"));
    pump(&mut app);
    let f = fields(&app);
    assert_eq!((f["media"].as_str(), f["width"].as_f64(), f["height"].as_f64()), (Some("custom"), Some(144.5), Some(72.0)), "{f}");
}

#[test]
fn a_driver_with_a_full_list_leaves_saved_sizes_their_room() {
    let ppd: String = (0..450).map(|i| format!("*PaperDimension P{i}: \"{} 243\"\n", 100 + i)).collect();
    let mut papers = crate::print::ppd_papers(&ppd);
    assert_eq!(papers.len(), 400);
    crate::print::add_saved_papers(&mut papers, (0..450).map(|i| (format!("Jar {i}"), 144.5, 72.0)));
    assert_eq!(papers.iter().filter(|p| p.saved).count(), 400);
    assert_eq!(papers[400].label, "Jar 0");
}

#[test]
fn a_windows_form_named_like_a_custom_size_is_no_saved_size() {
    let papers = crate::print::windows_papers(&driver_sizes("Custom.8\t850\t1100\nCustom.8\t827\t1169"));
    assert_eq!(papers.iter().map(|p| p.key.as_str()).collect::<Vec<_>>(), ["Custom.8\t850x1100", "Custom.8\t827x1169"]);
    assert!(papers.iter().all(|p| p.saved_keyword().is_none()), "{papers:?}");
}

struct WindowsForms(&'static str);

impl PrintService for WindowsForms {
    fn printers(&mut self) -> Vec<Printer> {
        vec![Printer::new("Forward").is_default(true), Printer::new("Reverse")]
    }

    fn print(&mut self, job: &PrintJob) -> Result<String, String> {
        MockPrint(Jobs::default()).print(job)
    }

    fn papers(&mut self, printer: &str, _fresh: bool) -> Papers {
        let out = if printer == "Reverse" { self.0.lines().rev().collect::<Vec<_>>().join("\n") } else { self.0.to_string() };
        Papers::Ready(crate::print::windows_papers(&driver_sizes(&out)))
    }
}

#[test]
fn the_job_asks_the_queue_for_the_driver_paper_chosen() {
    let sent = SentPapers::default();
    let services = Services { print: Some(Box::new(KeywordPrint(sent.clone(), true))), ..Default::default() };
    let mut app = crate::testing::windowed(VectorcraftApp::new(Session::new(), services));
    app.run("file.new", json!({"width": 120, "height": 90})).unwrap();
    for (media, keyword) in [("printer:CR80", Some("CR80")), ("letter", Some("Letter")), ("custom", None)] {
        app.run("file.print", json!({})).unwrap();
        pump(&mut app);
        set(&mut app, "media", json!(media));
        pump(&mut app);
        confirm(&mut app);
        assert!(!is_open(&app));
        assert_eq!(sent.borrow().last().cloned().flatten().as_deref(), keyword, "{media}");
    }
    assert_eq!(sent.borrow().len(), 3);
    // Printing to Slow is refused while its paper sizes are still loading.
    app.run("file.print", json!({})).unwrap();
    pump(&mut app);
    set(&mut app, "media", json!("letter"));
    set(&mut app, "printer", json!("Slow"));
    pump(&mut app);
    confirm(&mut app);
    assert!(is_open(&app));
    assert_eq!(sent.borrow().len(), 3);
    call(&mut app, "ui.dialog.cancel", json!({}));
    // Without the dialog, the keyword is given as `paper`, and anything else is refused before printing.
    app.run("file.print", json!({"printer": "Card", "paper": "iso_a4_210x297mm"})).unwrap();
    assert_eq!(sent.borrow().last().cloned().flatten().as_deref(), Some("iso_a4_210x297mm"));
    for bad in [json!("US Letter"), json!(""), json!("a=b"), json!("Letter,Tray1"), json!("Let'ter"), json!("Let\\ter"), json!(4), json!(null)] {
        assert!(app.run("file.print", json!({"printer": "Card", "paper": bad})).is_err(), "{bad}");
    }
    assert!(app.run("file.print", json!({"toFile": true, "paper": "Letter"})).is_err());
    assert_eq!(sent.borrow().len(), 4, "no refused job was sent");
}

#[test]
fn a_job_without_a_paper_keyword_prints_while_the_paper_lookup_is_pending() {
    let sent = SentPapers::default();
    let services = Services { print: Some(Box::new(KeywordPrint(sent.clone(), false))), ..Default::default() };
    let mut app = crate::testing::windowed(VectorcraftApp::new(Session::new(), services));
    app.run("file.new", json!({"width": 120, "height": 90})).unwrap();
    app.run("file.print", json!({})).unwrap();
    pump(&mut app);
    set(&mut app, "printer", json!("Slow"));
    pump(&mut app);
    confirm(&mut app);
    assert!(!is_open(&app));
    assert_eq!(*sent.borrow(), [None]);
}

struct PendingKeywordPrint(Rc<Cell<bool>>, SentPapers);

impl PrintService for PendingKeywordPrint {
    fn printers(&mut self) -> Vec<Printer> {
        PendingTwin(self.0.clone()).printers()
    }

    fn print(&mut self, job: &PrintJob) -> Result<String, String> {
        KeywordPrint(self.1.clone(), true).print(job)
    }

    fn applies_paper(&self) -> bool {
        true
    }

    fn papers(&mut self, printer: &str, fresh: bool) -> Papers {
        PendingTwin(self.0.clone()).papers(printer, fresh)
    }
}

#[test]
fn distinct_windows_sizes_matching_one_built_in_size_are_selectable() {
    let out = "A5\t582\t827\nA5\t583\t827\n";
    let papers = crate::print::windows_papers(&driver_sizes(out));
    assert_eq!(papers.len(), 2);
    assert!(papers[0].width < papers[1].width);
    assert_eq!(papers[0].height, papers[1].height);
    let services = Services { print: Some(Box::new(WindowsForms(out))), ..Default::default() };
    let mut app = crate::testing::windowed(VectorcraftApp::new(Session::new(), services));
    app.run("file.new", json!({"width": 120, "height": 90})).unwrap();
    app.run("file.print", json!({})).unwrap();
    pump(&mut app);
    for paper in &papers {
        let media = format!("printer:{}", paper.key);
        set(&mut app, "media", json!(media));
        pump(&mut app);
        let f = fields(&app);
        assert_eq!(f["media"], media);
        assert_eq!((f["width"].as_f64(), f["height"].as_f64()), (Some(paper.width), Some(paper.height)), "{f}");
    }
}

#[test]
fn a_held_print_keeps_the_paper_keyword_when_the_lookup_finishes() {
    let ready = Rc::new(Cell::new(false));
    let sent = SentPapers::default();
    let services = Services { print: Some(Box::new(PendingKeywordPrint(ready.clone(), sent.clone()))), ..Default::default() };
    let mut app = crate::testing::windowed(VectorcraftApp::new(Session::new(), services));
    app.run("file.new", json!({"width": 120, "height": 90})).unwrap();
    app.run("file.print", json!({})).unwrap();
    pump(&mut app);
    set(&mut app, "media", json!("printer:CR80"));
    pump(&mut app);
    set(&mut app, "printer", json!("Twin"));
    pump(&mut app);
    let ctx = ctx(&app);
    let (id, _) = top(&app).expect("the print dialog is open");
    let _ = app.dialogs().expect("a window host").with(|host| host.confirm_by_id(&ctx, id));
    ready.set(true);
    pump(&mut app);
    pump(&mut app);
    assert!(!is_open(&app));
    assert_eq!(*sent.borrow(), [Some("CR80".to_string())]);
}

#[test]
fn an_explicit_paper_is_refused_when_the_print_path_cannot_apply_it() {
    let (mut app, jobs) = app();
    assert!(app.run("file.print", json!({"paper": "Letter"})).is_err());
    assert!(jobs.borrow().is_empty());

    let sent = SentPapers::default();
    app.services.print = Some(Box::new(KeywordPrint(sent.clone(), true)));
    assert!(app.run("file.print", json!({"paper": "Letter", "directPdf": true})).is_err());
    assert!(sent.borrow().is_empty());
}

#[test]
fn windows_forms_stay_selected_when_queue_enumeration_order_changes() {
    for out in ["Custom\t400\t600\nCustom\t500\t700\n", "A5\t582\t827\nA5\t583\t827\n"] {
        let papers = crate::print::windows_papers(&driver_sizes(out));
        let reverse = crate::print::windows_papers(&driver_sizes(&out.lines().rev().collect::<Vec<_>>().join("\n")));
        for paper in &papers {
            let other = reverse.iter().find(|p| (p.width, p.height) == (paper.width, paper.height)).unwrap();
            assert_eq!(paper.key, other.key);
        }
        let services = Services { print: Some(Box::new(WindowsForms(out))), ..Default::default() };
        let mut app = crate::testing::windowed(VectorcraftApp::new(Session::new(), services));
        app.run("file.new", json!({"width": 120, "height": 90})).unwrap();
        app.run("file.print", json!({})).unwrap();
        pump(&mut app);
        for paper in &papers {
            set(&mut app, "printer", json!("Forward"));
            pump(&mut app);
            let media = format!("printer:{}", paper.key);
            set(&mut app, "media", json!(media));
            pump(&mut app);
            set(&mut app, "printer", json!("Reverse"));
            pump(&mut app);
            pump(&mut app);
            let f = fields(&app);
            assert_eq!(f["media"], media);
            assert_eq!((f["width"].as_f64(), f["height"].as_f64()), (Some(paper.width), Some(paper.height)), "{f}");
        }
    }
}

/// Single lists one paper named Custom; Double lists Custom at that size and at another.
struct SharedNameForms;

impl PrintService for SharedNameForms {
    fn printers(&mut self) -> Vec<Printer> {
        vec![Printer::new("Single").is_default(true), Printer::new("Double"), Printer::new("Sideways")]
    }

    fn print(&mut self, job: &PrintJob) -> Result<String, String> {
        MockPrint(Jobs::default()).print(job)
    }

    fn papers(&mut self, printer: &str, _fresh: bool) -> Papers {
        let out = if printer == "Double" {
            "Custom\t400\t600\nCustom\t500\t700\nLetter\t850\t1100\nLetter\t1100\t850\n"
        } else if printer == "Sideways" {
            "Letter\t1100\t850\n"
        } else {
            "Custom\t400\t600\nLetter\t850\t1100\n"
        };
        Papers::Ready(crate::print::windows_papers(&driver_sizes(out)))
    }
}

#[test]
fn a_windows_paper_stays_chosen_when_another_printer_lists_its_name_at_more_sizes() {
    let services = Services { print: Some(Box::new(SharedNameForms)), ..Default::default() };
    let mut app = crate::testing::windowed(VectorcraftApp::new(Session::new(), services));
    app.run("file.new", json!({"width": 120, "height": 90})).unwrap();
    app.run("file.print", json!({})).unwrap();
    pump(&mut app);
    set(&mut app, "media", json!("printer:Custom"));
    pump(&mut app);
    set(&mut app, "printer", json!("Double"));
    pump(&mut app);
    let f = fields(&app);
    assert_eq!(f["media"], "printer:Custom\t400x600", "{f}");
    assert_eq!((f["width"].as_f64(), f["height"].as_f64()), (Some(288.0), Some(432.0)), "{f}");
    set(&mut app, "printer", json!("Single"));
    pump(&mut app);
    let f = fields(&app);
    assert_eq!(f["media"], "printer:Custom", "{f}");
    assert_eq!((f["width"].as_f64(), f["height"].as_f64()), (Some(288.0), Some(432.0)), "{f}");
    // Double's upright Letter is Single's only Letter, which the Size list offers as the built-in Letter.
    set(&mut app, "printer", json!("Double"));
    pump(&mut app);
    set(&mut app, "media", json!("printer:Letter\t850x1100"));
    pump(&mut app);
    set(&mut app, "printer", json!("Single"));
    pump(&mut app);
    let f = fields(&app);
    assert_eq!(f["media"], "letter", "{f}");
    // Sideways lists the same sideways Letter under a different key. It becomes custom at 792 x 612 points.
    set(&mut app, "printer", json!("Double"));
    pump(&mut app);
    set(&mut app, "media", json!("printer:Letter\t1100x850"));
    pump(&mut app);
    set(&mut app, "printer", json!("Sideways"));
    pump(&mut app);
    let f = fields(&app);
    assert_eq!(f["media"], "custom", "{f}");
    assert_eq!((f["width"].as_f64(), f["height"].as_f64()), (Some(792.0), Some(612.0)), "{f}");
}

/// Two printers, First and Second, that list these papers.
struct FirstAndSecond([Vec<crate::print::Paper>; 2]);

impl PrintService for FirstAndSecond {
    fn printers(&mut self) -> Vec<Printer> {
        vec![Printer::new("First").is_default(true), Printer::new("Second")]
    }

    fn print(&mut self, job: &PrintJob) -> Result<String, String> {
        MockPrint(Jobs::default()).print(job)
    }

    fn papers(&mut self, printer: &str, _fresh: bool) -> Papers {
        Papers::Ready(self.0[usize::from(printer == "Second")].clone())
    }
}

/// The Print dialog of [`FirstAndSecond`] with `media` chosen on First.
fn first_and_second_app(papers: [Vec<crate::print::Paper>; 2], media: &str) -> VectorcraftApp {
    let services = Services { print: Some(Box::new(FirstAndSecond(papers))), ..Default::default() };
    let mut app = crate::testing::windowed(VectorcraftApp::new(Session::new(), services));
    app.run("file.new", json!({"width": 120, "height": 90})).unwrap();
    app.run("file.print", json!({})).unwrap();
    pump(&mut app);
    set(&mut app, "media", json!(media));
    app
}

/// [`first_and_second_app`] on First's 104.775 mm envelope. Its key is that of Second's 104.6 mm envelope, and Second's
/// 104.8 mm one is nearer to its size.
fn near_envelopes_app() -> VectorcraftApp {
    let envelopes = |widths: [u32; 2]| crate::print::windows_papers(&widths.map(|width| driver_size("Envelope", width, 241_300)));
    first_and_second_app([envelopes([104_775, 200_000]), envelopes([104_600, 104_800])], "printer:Envelope\t412x950")
}

#[test]
fn a_nearer_paper_of_another_printer_is_chosen_over_one_with_the_same_key() {
    let mut app = near_envelopes_app();
    pump(&mut app);
    set(&mut app, "printer", json!("Second"));
    pump(&mut app);
    let f = fields(&app);
    assert_eq!(f["media"], "printer:Envelope\t413x950", "{f}");
    assert!((f["width"].as_f64().unwrap() - 297.07).abs() < 0.001, "{f}");
}

#[test]
fn done_right_after_a_printer_change_keeps_the_size_over_a_farther_paper_with_the_same_key() {
    let mut app = near_envelopes_app();
    set(&mut app, "printer", json!("Second"));
    set(&mut app, "choice", json!("done"));
    confirm(&mut app);
    assert!(!is_open(&app));
    let setup = app.session.active().unwrap().doc.print_setup.clone().unwrap();
    assert_eq!(setup["media"], "custom", "{setup}");
    assert!((setup["width"].as_f64().unwrap() - 297.0).abs() < 0.001, "{setup}");
}

#[test]
fn done_right_after_a_printer_change_keeps_the_size_of_a_paper_the_new_list_offers_only_turned() {
    // Second's Flat is within half a point of First's and of Letter turned, which its Size list offers as Letter.
    let flat =
        |width: f64| vec![crate::print::Paper { key: "Flat".into(), label: "Flat".into(), width, height: 612.0, hundredths: None, saved: false }];
    let mut app = first_and_second_app([flat(791.4), flat(791.8)], "printer:Flat");
    set(&mut app, "printer", json!("Second"));
    set(&mut app, "choice", json!("done"));
    confirm(&mut app);
    assert!(!is_open(&app));
    let setup = app.session.active().unwrap().doc.print_setup.clone().unwrap();
    assert_eq!(setup["media"], "custom", "{setup}");
    assert!((setup["width"].as_f64().unwrap() - 791.4).abs() < 0.001, "{setup}");
}

/// The name of a driver's size is cut to 128 characters. Sizes whose names are the same up to there keep keys of their own.
#[test]
fn long_windows_paper_names_are_cut_and_their_sizes_are_all_listed() {
    let name = "é".repeat(130);
    let other = format!("{}x", "é".repeat(129));
    let papers = crate::print::windows_papers(&driver_sizes(&format!("{name}\t400\t600\n{name}\t500\t700\n{other}\t300\t300\n")));
    let labels: Vec<&str> = papers.iter().map(|p| p.label.as_str()).collect();
    assert_eq!(labels, ["é".repeat(128).as_str(); 3]);
    let keys: Vec<&str> = papers.iter().map(|p| p.key.as_str()).collect();
    assert_eq!(keys, [format!("{name}\t400x600"), format!("{name}\t500x700"), other]);
}

/// The Russian text of the interface for `text`.
fn in_russian(text: &str) -> &str {
    use crate::i18n::LangExt as _;
    let language = crate::i18n::Lang::from_code("ru").expect("ru registered");
    let translated = crate::i18n::tr(language, text);
    assert_ne!(translated, text, "ru translates {text}");
    translated
}

/// Changes the language of the interface to Russian and draws the two frames in which an open dialog takes it over.
fn show_in_russian(app: &mut VectorcraftApp) {
    app.run("prefs.set", json!({"key": "interfaceLanguage", "value": "ru"})).unwrap();
    pump(app);
    pump(app);
}

/// Sizes of one name show their width and height in inches in the Size list, and the row that is pressed chooses the size
/// of its sides. The sides follow the language of the interface while the dialog is open.
#[test]
fn windows_sizes_of_one_name_are_picked_by_their_sides_in_the_interface_language() {
    let mut app = driver_papers_app(&[driver_size("Card", 101_600, 152_400), driver_size("Card", 127_000, 177_800)]);
    app.run("file.print", json!({})).unwrap();
    window_texts_in(&mut app, egui::vec2(800.0, 1300.0));
    press_control(&mut app, json!({"name": "Size", "role": "ComboBox"}));
    press(&mut app, "Card (4 x 6 in)");
    assert_eq!(fields(&app)["media"], "printer:Card\t400x600", "{}", fields(&app));
    show_in_russian(&mut app);
    press_control(&mut app, json!({"name": in_russian("Size"), "role": "ComboBox"}));
    press(&mut app, &format!("Card (5 x 7 {})", in_russian("in")));
    assert_eq!(fields(&app)["media"], "printer:Card\t500x700", "{}", fields(&app));
}

/// A print queue that puts each page on the paper as it is, as `lp` does.
struct UprightQueue(Jobs);

impl PrintService for UprightQueue {
    fn printers(&mut self) -> Vec<Printer> {
        vec![]
    }

    fn print(&mut self, job: &PrintJob) -> Result<String, String> {
        MockPrint(self.0.clone()).print(job)
    }

    fn turns_landscape(&self) -> bool {
        false
    }
}

#[test]
fn dialog_submits_only_after_checking_the_current_linked_preview() {
    let written = Written::default();
    let captured = written.clone();
    let services = Services {
        download: Some(Box::new(move |name, bytes| {
            captured.borrow_mut().push((name.into(), bytes.to_vec()));
            Ok(())
        })),
        ..Default::default()
    };
    let (mut app, jobs) = print_with_manual_jobs(services);
    let dir = vectorcraft_testkit::TempDir::new("print-link-verification");
    let source = reopen_linked_print_preview(&mut app, &dir);

    app.run("file.print", json!({})).unwrap();
    pump(&mut app);
    confirm(&mut app);
    assert!(written.borrow().is_empty(), "Print waits for the background check");
    assert_eq!(jobs.waiting(), 1);
    set(&mut app, "copies", json!(2));
    pump(&mut app);
    assert!(jobs.run_next());
    pump(&mut app);
    assert!(written.borrow().is_empty(), "a result for older settings cannot print");

    confirm(&mut app);
    assert_eq!(jobs.waiting(), 1);
    call(&mut app, "ui.dialog.cancel", json!({}));
    assert!(jobs.run_next());
    pump(&mut app);
    assert!(written.borrow().is_empty(), "closing the dialog discards the pending print");

    app.run("file.print", json!({})).unwrap();
    pump(&mut app);
    confirm(&mut app);
    std::fs::remove_file(&source).unwrap();
    assert!(jobs.run_next());
    pump(&mut app);
    assert!(written.borrow().is_empty(), "changed links require a new review");
    pump(&mut app);
    confirm(&mut app);
    assert!(jobs.run_next());
    pump(&mut app);
    assert_eq!(written.borrow().len(), 1, "the refreshed preview can be accepted");
}

#[test]
fn dialog_discards_pending_print_when_driver_bypass_changes() {
    struct RouteQueue(Rc<RefCell<Vec<bool>>>);

    impl PrintService for RouteQueue {
        fn printers(&mut self) -> Vec<Printer> {
            vec![Printer::new("Office").is_default(true)]
        }

        fn print(&mut self, job: &PrintJob) -> Result<String, String> {
            self.0.borrow_mut().push(job.direct_pdf);
            Ok("Sent".into())
        }
    }

    let routes = Rc::new(RefCell::new(Vec::new()));
    let services = Services { print: Some(Box::new(RouteQueue(routes.clone()))), ..Default::default() };
    let (mut app, jobs) = print_with_manual_jobs(services);
    let dir = vectorcraft_testkit::TempDir::new("print-dialog-driver-bypass");
    reopen_linked_print_preview(&mut app, &dir);
    app.run("file.print", json!({})).unwrap();
    pump(&mut app);
    confirm(&mut app);
    assert!(jobs.run_next());
    // Inject the Windows header field so the held-answer behavior can also run on the build host.
    app.dialogs().unwrap().with(|host| {
        host.get_mut::<craft::print::ui::HostedPrint>().unwrap().fields_mut().set("directPdf", true);
    });
    pump(&mut app);
    assert!(routes.borrow().is_empty(), "the held answer used the driver before the checkbox changed");
    assert!(is_open(&app));
    confirm(&mut app);
    assert!(jobs.run_next());
    pump(&mut app);
    assert_eq!(*routes.borrow(), [true]);
}

#[test]
fn dialog_discards_pending_print_when_equal_size_driver_paper_changes() {
    struct SameSizeQueue(SentPapers);

    impl PrintService for SameSizeQueue {
        fn applies_paper(&self) -> bool {
            true
        }

        fn printers(&mut self) -> Vec<Printer> {
            vec![Printer::new("Same Size").is_default(true)]
        }

        fn print(&mut self, job: &PrintJob) -> Result<String, String> {
            self.0.borrow_mut().push(job.paper.map(str::to_owned));
            Ok("Sent".into())
        }

        fn papers(&mut self, _: &str, _: bool) -> Papers {
            Papers::Ready(
                ["CR80", "CR80Alt"]
                    .map(|key| crate::print::Paper {
                        key: key.into(),
                        label: key.into(),
                        width: 153.0,
                        height: 243.0,
                        hundredths: None,
                        saved: false,
                    })
                    .to_vec(),
            )
        }
    }

    let sent = SentPapers::default();
    let services = Services { print: Some(Box::new(SameSizeQueue(sent.clone()))), ..Default::default() };
    let (mut app, jobs) = print_with_manual_jobs(services);
    let dir = vectorcraft_testkit::TempDir::new("print-dialog-equal-paper");
    reopen_linked_print_preview(&mut app, &dir);
    app.run("file.print", json!({})).unwrap();
    pump(&mut app);
    set(&mut app, "media", json!("printer:CR80"));
    pump(&mut app);
    confirm(&mut app);
    assert!(jobs.run_next());
    set(&mut app, "media", json!("printer:CR80Alt"));
    pump(&mut app);
    assert!(sent.borrow().is_empty(), "the old driver keyword cannot print on the new selection");
    assert!(is_open(&app));
    confirm(&mut app);
    assert!(jobs.run_next());
    pump(&mut app);
    assert_eq!(*sent.borrow(), [Some("CR80Alt".into())]);
}

#[test]
fn print_saved_without_a_service_keeps_its_link_warning_notes() {
    let written = Written::default();
    let captured = written.clone();
    let services = Services {
        download: Some(Box::new(move |name, bytes| {
            captured.borrow_mut().push((name.into(), bytes.to_vec()));
            Ok(())
        })),
        ..Default::default()
    };
    let mut app = VectorcraftApp::new(Session::new(), services);
    let dir = vectorcraft_testkit::TempDir::new("print-saved-missing-link");
    let (source, saved) = linked_print_document(&mut app, &dir);
    std::fs::remove_file(source).unwrap();
    app.session.execute("document.open", &json!({"path": saved})).unwrap();
    let reply = app.run("file.print", json!({"settings": {"graphics": {"fonts": "none"}}})).unwrap();
    assert_eq!(reply["printed"], false);
    assert_eq!(pages(&written.borrow()[0].1), 1);
    assert!(app.ui.status.contains("linked image output as its preview"), "{}", app.ui.status);
    assert!(app.ui.status.contains("saved as a PDF"), "{}", app.ui.status);
    let (status, notes) = app.ui.status_notes.as_ref().unwrap();
    assert_eq!(&app.ui.status, status);
    assert!(notes.iter().any(|note| note.contains("linked image output as its preview")), "{notes:?}");
    assert!(notes.len() > 1, "{notes:?}");
}

#[test]
fn a_queue_that_makes_the_copies_gets_one_with_their_number() {
    for shared in [false, true] {
        let sent = Copies::default();
        let services = Services { print: Some(Box::new(CopyQueue { sent: sent.clone(), shared })), ..Default::default() };
        let mut app = VectorcraftApp::new(Session::new(), services);
        app.run("file.new", json!({"width": 120, "height": 90, "artboards": 3})).unwrap();
        for collate in [true, false] {
            let r = app.run("file.print", json!({"settings": {"copies": 148, "collate": collate}})).unwrap();
            assert_eq!((r["pages"].clone(), r["copies"].clone(), r["collate"].clone()), (json!(444), json!(148), json!(collate)));
            crate::background::wait_all(&mut app);
        }
        // The printer's own PDF interpreter gets every copy in the PDF.
        app.run("file.print", json!({"settings": {"copies": 2, "collate": false}, "directPdf": true})).unwrap();
        crate::background::wait_all(&mut app);
        assert_eq!(*sent.lock().unwrap(), [(148, true, 3), (148, false, 3), (1, true, 6)], "shared: {shared}");
        // A saved file holds every copy.
        let written: Written = Rc::default();
        let w = written.clone();
        app.services.write = Some(Box::new(move |p: &str, b: &[u8]| {
            w.borrow_mut().push((p.to_string(), b.to_vec()));
            Ok(())
        }));
        app.run("file.print", json!({"path": "/tmp/job.pdf", "settings": {"copies": 2}})).unwrap();
        assert_eq!(pages(&written.borrow()[0].1), 6);
    }
}

/// How each job sent to [`ColorQueue`] writes its CMYK colors: "tagged", "device" or "srgb".
type JobColors = Rc<RefCell<Vec<&'static str>>>;

/// A print queue that draws the pages in RGB when `rgb` is set.
struct ColorQueue {
    sent: JobColors,
    rgb: bool,
}

impl PrintService for ColorQueue {
    fn printers(&mut self) -> Vec<Printer> {
        vec![Printer::new("Office").is_default(true)]
    }

    fn print(&mut self, job: &PrintJob) -> Result<String, String> {
        let mut fills = vec![];
        vectorcraft_pdf::import(job.pdf).unwrap().walk(|n| {
            if let Some(Paint::Solid { color, .. }) = n.appearance.fill().map(|f| &f.paint) {
                fills.push(*color);
            }
        });
        assert!(!fills.is_empty(), "the job prints the art");
        let tagged = String::from_utf8_lossy(job.pdf).contains("/ICCBased");
        self.sent.borrow_mut().push(if fills.iter().all(|c| matches!(c, Color::Cmyk { .. })) {
            if tagged { "tagged" } else { "device" }
        } else {
            assert!(fills.iter().all(|c| matches!(c, Color::Rgb { .. })), "{fills:?}");
            "srgb"
        });
        Ok("Sent".into())
    }

    fn draws_in_srgb(&self) -> bool {
        self.rgb
    }

    fn scripts_may_print(&self) -> bool {
        true
    }
}

#[test]
fn each_print_route_gets_a_cmyk_documents_colors_in_the_form_it_draws() {
    for (rgb, drawn) in [(false, "tagged"), (true, "srgb")] {
        let sent = JobColors::default();
        let services = Services { print: Some(Box::new(ColorQueue { sent: sent.clone(), rgb })), ..Default::default() };
        let mut app = VectorcraftApp::new(Session::new(), services);
        app.run("file.new", json!({"width": 120, "height": 90, "colorMode": "cmyk"})).unwrap();
        let id = app.run("shape.rectangle", json!({"x": 10, "y": 10, "width": 50, "height": 40})).unwrap()["id"].clone();
        app.run("paint.setFill", json!({"ids": [id], "color": {"c": 29, "m": 100, "y": 98, "k": 40}})).unwrap();
        assert_eq!(crate::print::script_printers(&mut app).unwrap().draws_in_srgb, rgb);
        // The printer's own PDF interpreter gets the ink numbers, and colors that are asked for win.
        // A request without params opens the dialog, so the first job names the printer.
        for p in [json!({"printer": "Office"}), json!({"directPdf": true}), json!({"documentColors": "device"})] {
            app.run("file.print", p).unwrap();
            crate::background::wait_all(&mut app);
        }
        assert_eq!(*sent.borrow(), [drawn, "device", "device"], "draws in RGB: {rgb}");
    }
}

/// The printers whose settings the setup service was asked to open.
type Setups = Rc<RefCell<Vec<Option<String>>>>;

/// A print service that opens printer settings, recording each printer it was asked for.
struct SetupPrint(Jobs, Setups);

impl PrintService for SetupPrint {
    fn printers(&mut self) -> Vec<Printer> {
        MockPrint(self.0.clone()).printers()
    }

    fn print(&mut self, job: &PrintJob) -> Result<String, String> {
        MockPrint(self.0.clone()).print(job)
    }

    fn has_setup(&self) -> bool {
        true
    }

    fn setup(&mut self, printer: Option<&str>) -> Result<DriverSheet, String> {
        self.1.borrow_mut().push(printer.map(str::to_string));
        Ok(DriverSheet::default())
    }
}

/// What the drivers of [`SheetPrint`] answer.
struct SheetDriver {
    /// The paper and orientation changed in Setup…; `None`: the driver refuses to open it.
    sheet: Cell<Option<DriverSheet>>,
    /// Whether Card's driver has listed its papers.
    listed: Cell<bool>,
}

/// One printer, Card, whose driver lists US Letter, A4 and a CR80 card.
struct SheetPrint(Rc<SheetDriver>);

impl PrintService for SheetPrint {
    fn printers(&mut self) -> Vec<Printer> {
        vec![Printer::new("Card").is_default(true)]
    }

    fn print(&mut self, _job: &PrintJob) -> Result<String, String> {
        Ok("Sent".into())
    }

    fn papers(&mut self, _printer: &str, _fresh: bool) -> Papers {
        if !self.0.listed.get() {
            return Papers::Pending;
        }
        let paper =
            |key: &str, width, height| crate::print::Paper { key: key.into(), label: key.into(), width, height, hundredths: None, saved: false };
        // A driver that rounds to hundredths of an inch: A4 is 827 x 1169, and a 54 x 86 mm card 213 x 339.
        Papers::Ready(vec![paper("Letter", 612.0, 792.0), paper("A4", 595.44, 841.68), paper("CR80", 153.36, 244.08)])
    }

    fn has_setup(&self) -> bool {
        true
    }

    fn setup(&mut self, _printer: Option<&str>) -> Result<DriverSheet, String> {
        self.0.sheet.get().ok_or_else(|| "the driver did not answer".to_string())
    }
}

/// What a driver's dialog answers with: the paper changed, in micrometers, and the orientation changed.
fn driver_sheet(size: Option<(u32, u32)>, landscape: Option<bool>) -> DriverSheet {
    let mut sheet = DriverSheet::default();
    sheet.size = size;
    sheet.landscape = landscape;
    sheet
}

/// The Print dialog of [`SheetPrint`] on Letter, with its drivers; `listed` as [`SheetDriver::listed`].
fn sheet_app(listed: bool) -> (VectorcraftApp, Rc<SheetDriver>) {
    let driver = Rc::new(SheetDriver { sheet: Cell::new(Some(DriverSheet::default())), listed: Cell::new(listed) });
    let services = Services { print: Some(Box::new(SheetPrint(driver.clone()))), ..Default::default() };
    let mut app = crate::testing::windowed(VectorcraftApp::new(Session::new(), services));
    app.run("file.new", json!({"width": 120, "height": 90})).unwrap();
    app.run("file.print", json!({})).unwrap();
    pump(&mut app);
    set(&mut app, "media", json!("letter"));
    (app, driver)
}

#[test]
fn a_paper_chosen_in_setup_while_the_sizes_are_looked_up_is_kept() {
    const A4: Option<(u32, u32)> = Some((210_000, 297_000));
    // Done before the driver lists its papers: the document keeps the paper chosen in Setup….
    let (mut app, driver) = sheet_app(false);
    driver.sheet.set(Some(driver_sheet(A4, None)));
    press(&mut app, "Setup…");
    set(&mut app, "choice", json!("done"));
    confirm(&mut app);
    assert!(!is_open(&app));
    assert_eq!(app.session.active().unwrap().doc.print_setup.as_ref().unwrap()["media"], "a4");
    // A Size chosen after Setup… stays when the driver lists its papers.
    let (mut app, driver) = sheet_app(false);
    driver.sheet.set(Some(driver_sheet(A4, None)));
    press(&mut app, "Setup…");
    pump(&mut app);
    assert_eq!(fields(&app)["media"], "a4");
    set(&mut app, "media", json!("letter"));
    driver.listed.set(true);
    pump(&mut app);
    pump(&mut app);
    assert_eq!(fields(&app)["media"], "letter");
}

#[test]
fn a_setup_the_driver_refuses_changes_no_paper() {
    let (mut app, driver) = sheet_app(true);
    driver.sheet.set(None);
    let before = fields(&app);
    press(&mut app, "Setup…");
    assert!(app.ui.status.contains("the driver did not answer"), "{}", app.ui.status);
    pump(&mut app);
    assert_eq!(fields(&app), before);
}

#[test]
fn the_paper_chosen_in_setup_becomes_the_dialogs_size() {
    let (mut app, driver) = sheet_app(true);
    let setup = |app: &mut VectorcraftApp, size: Option<(u32, u32)>| {
        driver.sheet.set(Some(driver_sheet(size, None)));
        press(app, "Setup…");
        pump(app);
        pump(app);
        fields(app)
    };
    assert_eq!(setup(&mut app, None)["media"], "letter", "Cancel, or another option changed");
    let shown = setup(&mut app, Some((210_000, 297_000)));
    assert_eq!(shown["media"], "a4");
    // The driver's own paper, listed a fraction of a point off.
    assert_eq!(setup(&mut app, Some((54_000, 86_000)))["media"], "printer:CR80");
    assert_eq!(setup(&mut app, None)["media"], "printer:CR80", "a later Setup… that changes no paper keeps it");
    // A size the driver doesn't list.
    let shown = setup(&mut app, Some((100_000, 150_000)));
    assert_eq!(shown["media"], "custom");
    assert!((shown["width"].as_f64().unwrap() - 283.46).abs() < 0.01 && (shown["height"].as_f64().unwrap() - 425.2).abs() < 0.01, "{shown}");
}

#[test]
fn a_custom_size_from_setup_near_a4_stays_custom() {
    let (mut app, driver) = sheet_app(true);
    let mut sheet = driver_sheet(Some((210_100, 297_000)), None);
    // The driver rounded the width of the A4 it lists.
    driver.sheet.set(Some(sheet));
    press(&mut app, "Setup…");
    pump(&mut app);
    pump(&mut app);
    assert_eq!(fields(&app)["media"], "a4");
    assert_eq!(app.run("print.printerSetup", json!({})).unwrap().get("custom"), None);
    // The same size entered as a custom one.
    sheet.custom = true;
    driver.sheet.set(Some(sheet));
    press(&mut app, "Setup…");
    pump(&mut app);
    pump(&mut app);
    let shown = fields(&app);
    assert_eq!(shown["media"], "custom");
    assert!((shown["width"].as_f64().unwrap() - 595.56).abs() < 0.01 && (shown["height"].as_f64().unwrap() - 841.89).abs() < 0.01, "{shown}");
    let answer = app.run("print.printerSetup", json!({})).unwrap();
    assert_eq!(answer["custom"], true, "{answer}");
    // An orientation changed alone names no paper, custom or not.
    let mut turned = driver_sheet(None, Some(true));
    turned.custom = true;
    driver.sheet.set(Some(turned));
    assert_eq!(app.run("print.printerSetup", json!({})).unwrap(), json!({"landscape": true}));
}

#[test]
fn the_orientation_chosen_in_setup_becomes_the_dialogs_orientation() {
    let (mut app, driver) = sheet_app(true);
    set(&mut app, "autoRotate", json!(true));
    let before = fields(&app);
    press(&mut app, "Setup…");
    pump(&mut app);
    assert_eq!(fields(&app)["autoRotate"], true, "nothing changed in Setup…");
    driver.sheet.set(Some(driver_sheet(None, Some(true))));
    press(&mut app, "Setup…");
    pump(&mut app);
    pump(&mut app);
    let shown = fields(&app);
    assert_eq!((&shown["orientation"], &shown["autoRotate"]), (&json!("landscape"), &json!(false)));
    assert_eq!(shown["media"], before["media"], "the paper stays");
    // The command answers with the change, in points.
    driver.sheet.set(Some(driver_sheet(Some((254_000, 127_000)), Some(false))));
    assert_eq!(app.run("print.printerSetup", json!({})).unwrap(), json!({"width": 720.0, "height": 360.0, "landscape": false}));
}

#[test]
fn setup_opens_the_settings_of_the_printer_chosen() {
    let setups = Setups::default();
    let services = Services { print: Some(Box::new(SetupPrint(Jobs::default(), setups.clone()))), ..Default::default() };
    let mut app = crate::testing::windowed(VectorcraftApp::new(Session::new(), services));
    app.run("file.new", json!({"width": 120, "height": 90})).unwrap();
    app.run("file.print", json!({})).unwrap();
    pump(&mut app);
    press(&mut app, "Setup…");
    set(&mut app, "printer", json!("Office"));
    press(&mut app, "Setup…");
    assert_eq!(*setups.borrow(), [Some("Proofer".to_string()), Some("Office".to_string())], "the default printer, then the one chosen");
    // PDF File has no printer settings.
    set(&mut app, "printer", json!("PDF File"));
    // The frame after the change draws the row with PDF File's controls.
    pump(&mut app);
    pump(&mut app);
    let r = call_raw(&mut app, "ui.click", json!({"control": {"name": "Setup…"}}));
    assert_eq!(r["ok"], false, "{r}");
    assert_eq!(setups.borrow().len(), 2);
    // A service without printer settings shows no Setup….
    let (mut app, _) = self::app();
    app.run("file.print", json!({})).unwrap();
    pump(&mut app);
    let r = call_raw(&mut app, "ui.click", json!({"control": {"name": "Setup…"}}));
    assert_eq!(r["ok"], false, "{r}");
}

#[test]
fn a_landscape_job_goes_upright_to_a_queue_that_does_not_turn_it() {
    let sizes = |pdf: &[u8]| vectorcraft_pdf::info(pdf, None).unwrap().pages.iter().map(|p| (p.width, p.height)).collect::<Vec<_>>();
    let landscape = json!({"settings": {"autoRotate": false, "orientation": "landscape", "artboards": "range", "range": "1"}});
    // The desktop's queue: Letter upright, the art turned on it.
    let jobs = Jobs::default();
    let services = Services { print: Some(Box::new(UprightQueue(jobs.clone()))), ..Default::default() };
    let mut desktop = VectorcraftApp::new(Session::new(), services);
    desktop.run("file.new", json!({"width": 120, "height": 90})).unwrap();
    desktop.run("file.print", landscape.clone()).unwrap();
    assert_eq!(sizes(&jobs.borrow()[0].2), [(612.0, 792.0)]);
    // A service that turns pages itself (the browser's dialog) gets the landscape page.
    let (mut app, jobs) = app();
    app.run("file.print", landscape).unwrap();
    assert_eq!(sizes(&jobs.borrow()[0].2), [(792.0, 612.0)]);
}

#[test]
fn without_a_print_service_print_saves_a_pdf() {
    let mut app = crate::testing::windowed(VectorcraftApp::new(Session::new(), Services::default()));
    let picker = crate::tests_picks::scripted(&mut app);
    let written: Written = Rc::default();
    let w = written.clone();
    app.services.write = Some(Box::new(move |p: &str, b: &[u8]| {
        w.borrow_mut().push((p.to_string(), b.to_vec()));
        Ok(())
    }));
    app.run("file.new", json!({"width": 100, "height": 80})).unwrap();
    app.run("file.print", json!({})).unwrap();
    pump(&mut app);
    confirm(&mut app);
    picker.answer_saved("/tmp/Untitled-1.pdf", None);
    let ctx = ctx(&app);
    crate::tests_picks::poll(&mut app, &ctx);
    let w = written.borrow();
    assert_eq!(w.len(), 1);
    assert!(w[0].0.ends_with(".pdf"), "{}", w[0].0);
    assert_eq!(pages(&w[0].1), 1);
    assert!(app.ui.status.starts_with("Saved /tmp/"), "{}", app.ui.status);
    // Printing straight to a path writes it through the app too.
    drop(w);
    let r = app.run("file.print", json!({"path": "/tmp/job.pdf", "settings": {"copies": 2}})).unwrap();
    assert_eq!((r["path"].clone(), r["pages"].clone()), (json!("/tmp/job.pdf"), json!(2)));
    assert_eq!(written.borrow()[1].0, "/tmp/job.pdf");
    assert!(app.run("print.printerSetup", json!({})).is_err());
    assert_eq!(app.run("print.printers", json!({})).unwrap(), json!({"printers": [], "service": false, "setup": false}));
}

#[test]
fn copies_per_sheet_prints_a_grid_of_each_artboard() {
    let (mut app, jobs) = app();
    app.run("file.print", json!({})).unwrap();
    pump(&mut app);
    set(&mut app, "copiesPerSheet", json!(true));
    set(&mut app, "gutter", json!(9));
    confirm(&mut app);
    assert_eq!(pages(&jobs.borrow()[0].2), 3, "a sheet per artboard");
    let saved = app.session.active().unwrap().doc.print_setup.clone().unwrap();
    assert_eq!((saved["copiesPerSheet"].clone(), saved["gutter"].clone()), (json!(true), json!(9.0)));
    // Each 120 × 90 artboard fills landscape Letter 6 across and 6 down, a gutter apart.
    let pv = app.session.execute("print.preview", &json!({})).unwrap();
    let copies = &pv["sheets"][0]["copies"];
    assert_eq!(copies.as_array().map(Vec::len), Some(36));
    let (first, second) = (copies[0][2].as_f64().unwrap(), copies[1][0].as_f64().unwrap());
    assert!((second - first - 9.0).abs() < 0.02, "{first} then {second}");
}

#[test]
fn the_control_channel_fills_and_confirms_the_dialog() {
    let (mut app, jobs) = app();
    call(&mut app, "engine.execute", json!({"command": "file.print"}));
    call(&mut app, "ui.dialog.set", json!({"field": "copies", "value": 3}));
    call(&mut app, "ui.dialog.set", json!({"field": "artboards", "value": "ignore"}));
    call(&mut app, "ui.dialog.confirm", json!({}));
    assert_eq!(pages(&jobs.borrow()[0].2), 3);
    // Cancel keeps nothing.
    call(&mut app, "engine.execute", json!({"command": "file.print"}));
    call(&mut app, "ui.dialog.set", json!({"field": "copies", "value": 4}));
    call(&mut app, "ui.dialog.cancel", json!({}));
    assert_eq!(app.session.active().unwrap().doc.print_setup.as_ref().unwrap()["copies"], 3, "Cancel keeps nothing");
    // Done through the channel.
    call(&mut app, "engine.execute", json!({"command": "file.print"}));
    call(&mut app, "ui.dialog.set", json!({"field": "choice", "value": "done"}));
    call(&mut app, "ui.dialog.set", json!({"field": "copies", "value": 5}));
    call(&mut app, "ui.dialog.confirm", json!({}));
    assert_eq!(app.session.active().unwrap().doc.print_setup.as_ref().unwrap()["copies"], 5);
    assert_eq!(jobs.borrow().len(), 1);
}

/// The Summary section's Pages, Options and Warnings are each named in the window's accessibility tree, with their
/// summary text as the value.
#[test]
fn the_summary_names_its_pages_options_and_warnings() {
    let (mut app, _) = app();
    app.run("file.print", json!({})).unwrap();
    pump(&mut app);
    set(&mut app, "section", json!("Summary"));
    let nodes = summary_tree(&mut app).nodes;
    for name in ["Pages", "Options", "Warnings"] {
        assert!(
            nodes.iter().any(|(_, n)| n.role() == Role::Label && n.label() == Some(name) && n.value().is_some_and(|v| !v.is_empty())),
            "{name} has no summary"
        );
    }
}

#[test]
fn print_summary_warnings_follow_the_output_format() {
    let (mut app, _) = app();
    app.run("print.setup", json!({"settings": {"graphics": {"fonts": "complete", "autoFlatness": false}}})).unwrap();
    app.run("file.print", json!({})).unwrap();
    pump(&mut app);
    set(&mut app, "section", json!("Summary"));

    for (destination, warn_about_pdf) in [("PDF File", true), ("PostScript File", false), ("PDF File", true)] {
        set(&mut app, "printer", json!(destination));
        let nodes = summary_tree(&mut app).nodes;
        // A section heading shares the label with the selectable summary value.
        let warnings = nodes
            .iter()
            .filter(|(_, n)| n.role() == Role::Label && n.label() == Some("Warnings"))
            .find_map(|(_, n)| n.value())
            .unwrap_or_else(|| panic!("the Warnings value for {destination} is missing"));
        assert_eq!(warnings.contains("PDF print embeds subsets"), warn_about_pdf, "{destination}: {warnings}");
        assert_eq!(warnings.contains("a fixed flatness is not written"), warn_about_pdf, "{destination}: {warnings}");
        assert!(!warnings.is_empty(), "{destination}: a successful preview has a warnings summary");
    }
}

#[test]
fn the_scale_link_keeps_scale_width_and_height_equal() {
    let (mut app, _) = app();
    app.run("file.print", json!({})).unwrap();
    pump(&mut app);
    assert_eq!(scale(&app), (100.0, 100.0, true), "on for a new job");
    set(&mut app, "scaling", json!("custom"));
    // Linked, a new W sets H, and a new H sets W.
    set(&mut app, "scale", json!({"width": 40}));
    pump(&mut app);
    assert_eq!(scale(&app), (40.0, 40.0, true));
    set(&mut app, "scale", json!({"height": 250}));
    pump(&mut app);
    assert_eq!(scale(&app), (250.0, 250.0, true));
    // Unlinked, each field changes alone.
    set(&mut app, "scale", json!({"width": 50, "height": 250, "linked": false}));
    pump(&mut app);
    set(&mut app, "scale", json!({"width": 60}));
    pump(&mut app);
    assert_eq!(scale(&app), (60.0, 250.0, false));
    set(&mut app, "scale", json!({"height": 75}));
    pump(&mut app);
    assert_eq!(scale(&app), (60.0, 75.0, false));
    // Done keeps the link with the document's settings, and the next Print opens with it.
    set(&mut app, "choice", json!("done"));
    confirm(&mut app);
    let saved = app.session.active().unwrap().doc.print_setup.clone().unwrap();
    assert_eq!(saved["scale"], json!({"width": 60.0, "height": 75.0, "linked": false}));
    app.run("file.print", json!({})).unwrap();
    pump(&mut app);
    assert_eq!(scale(&app), (60.0, 75.0, false));
}

#[test]
fn a_print_preset_keeps_the_scale_link() {
    let (mut app, _) = app();
    app.run("print.presets.save", json!({"name": "Apart", "settings": {"scaling": "custom", "scale": {"width": 30, "height": 90}}})).unwrap();
    app.run("file.print", json!({})).unwrap();
    pump(&mut app);
    assert_eq!(scale(&app), (100.0, 100.0, true));
    // Choosing the preset loads its unlinked W and H as they are.
    set(&mut app, "preset", json!("Apart"));
    pump(&mut app);
    assert_eq!(scale(&app), (30.0, 90.0, false));
    // A scale set without the link and with W and H apart turns it off, as print.setup reads it.
    set(&mut app, "preset", json!("[Default]"));
    pump(&mut app);
    assert_eq!(scale(&app), (100.0, 100.0, true));
    // Scale takes input only while Scaling is Custom or tiles.
    set(&mut app, "scaling", json!("custom"));
    set(&mut app, "scale", json!({"width": 20, "height": 60}));
    pump(&mut app);
    assert_eq!(scale(&app), (20.0, 60.0, false));
    // `linked: null` keeps the link as it was, off here.
    set(&mut app, "scale", json!({"width": 30, "height": 70, "linked": null}));
    pump(&mut app);
    assert_eq!(fields(&app)["scale"], json!({"width": 30, "height": 70, "linked": false}));
}

#[test]
fn a_scale_set_through_the_dialog_keeps_the_percentage_it_changes() {
    let (mut app, _) = app();
    app.run("file.print", json!({})).unwrap();
    pump(&mut app);
    // A new H with the link on: W follows it, and Done saves both. Scale takes input only while Scaling is Custom.
    set(&mut app, "scaling", json!("custom"));
    set(&mut app, "scale", json!({"width": 100, "height": 250, "linked": true}));
    pump(&mut app);
    set(&mut app, "choice", json!("done"));
    confirm(&mut app);
    let saved = app.session.active().unwrap().doc.print_setup.clone().unwrap();
    assert_eq!(saved["scale"], json!({"width": 250.0, "height": 250.0, "linked": true}));
    // A scale that gives only W keeps the link and H as they were, so H follows W.
    app.run("file.print", json!({})).unwrap();
    pump(&mut app);
    set(&mut app, "scale", json!({"width": 40}));
    pump(&mut app);
    assert_eq!(scale(&app), (40.0, 40.0, true));
    // A new W and H apart with `linked: null` keep the link on: they stay as set, and confirming
    // refuses them, as print.setup does, and saves nothing.
    set(&mut app, "scale", json!({"width": 50, "height": 200, "linked": null}));
    pump(&mut app);
    pump(&mut app);
    assert_eq!(scale(&app), (50.0, 200.0, true));
    set(&mut app, "choice", json!("done"));
    confirm(&mut app);
    assert!(is_open(&app), "refused");
    let saved = app.session.active().unwrap().doc.print_setup.clone().unwrap();
    assert_eq!(saved["scale"], json!({"width": 250.0, "height": 250.0, "linked": true}));
}

#[test]
fn a_spot_inks_icon_converts_it_to_process_and_back() {
    let (mut app, _) = app();
    app.run("swatch.new", json!({"name": "Gold", "color": {"model": "cmyk", "c": 0, "m": 0.2, "y": 0.8, "k": 0.1}, "spot": true})).unwrap();
    app.run("file.print", json!({})).unwrap();
    pump(&mut app);
    set(&mut app, "section", json!("Output"));
    set(&mut app, "output.mode", json!("separations"));
    pump(&mut app);
    let inks = |app: &VectorcraftApp| fields(app)["output"]["inks"].clone();
    // Only the spot ink has the icon.
    let r = call_raw(&mut app, "ui.click", json!({"control": {"name": "Convert Cyan to process"}}));
    assert_eq!(r["ok"], false, "{r}");
    press(&mut app, "Convert Gold to process");
    assert_eq!(inks(&app), json!([{"name": "Gold", "print": true, "convertToProcess": true}]));
    press(&mut app, "Keep Gold as spot");
    assert_eq!(inks(&app), json!([{"name": "Gold", "print": true, "convertToProcess": false}]));
    // Convert All Spot Colors to Process dims the icon, which keeps its own choice.
    set(&mut app, "output.spotsToProcess", json!(true));
    pump(&mut app);
    call_raw(&mut app, "ui.click", json!({"control": {"name": "Keep Gold as spot"}}));
    pump(&mut app);
    assert_eq!(inks(&app), json!([{"name": "Gold", "print": true, "convertToProcess": false}]));
}

/// With every ink off the preview is refused, and the inks are still listed: one of them can be turned on again.
#[test]
fn the_inks_stay_listed_when_none_is_set_to_print() {
    for mode in ["separations", "inRipSeparations"] {
        let (mut app, _) = app();
        app.run("file.print", json!({})).unwrap();
        pump(&mut app);
        set(&mut app, "section", json!("Output"));
        set(&mut app, "output.mode", json!(mode));
        pump(&mut app);
        for ink in ["Cyan", "Magenta", "Yellow", "Black"] {
            press_control(&mut app, json!({"name": ink, "role": "CheckBox"}));
        }
        let printed = |app: &VectorcraftApp| {
            let inks = fields(app)["output"]["inks"].as_array().cloned().unwrap_or_default();
            inks.iter().map(|ink| (ink["name"].as_str().unwrap().to_string(), ink["print"] == true)).collect::<Vec<_>>()
        };
        let off = ["Cyan", "Magenta", "Yellow", "Black"].map(|ink| (ink.to_string(), false));
        assert_eq!(printed(&app), off, "{mode}");
        press_control(&mut app, json!({"name": "Black", "role": "CheckBox"}));
        assert_eq!(printed(&app)[3], ("Black".to_string(), true), "{mode}");
    }
}

#[test]
fn the_print_preview_steps_through_sheets_and_not_copies_on_one_sheet() {
    let (mut app, _) = app();
    app.run("file.print", json!({})).unwrap();
    let texts = window_texts(&mut app);
    assert!(texts.iter().any(|(text, _)| text == "1 of 3"), "the first artboard has a page counter");

    press(&mut app, "Next");
    assert_eq!(fields(&app)["sheet"], 1);
    let texts = window_texts(&mut app);
    assert!(texts.iter().any(|(text, _)| text.starts_with("Artboard 2\n")), "the second artboard is previewed");
    press(&mut app, "Next");
    assert_eq!(fields(&app)["sheet"], 2);
    press(&mut app, "Previous");
    assert_eq!(fields(&app)["sheet"], 1);

    set(&mut app, "artboards", json!("ignore"));
    set(&mut app, "copiesPerSheet", json!(true));
    let texts = window_texts(&mut app);
    assert!(texts.iter().any(|(text, _)| text.starts_with("All the art\n")), "the single sheet is previewed after shrinking the job");
    let page_counter =
        |text: &str| text.split_once(" of ").is_some_and(|(page, count)| page.parse::<usize>().is_ok() && count.parse::<usize>().is_ok());
    assert!(!texts.iter().any(|(text, _)| page_counter(text)), "copies on one sheet do not get a pager");
}

/// Advanced › Resolution sets the resolution Print as Bitmap prints at: a field dimmed until Print as
/// Bitmap is on for composite output, with the note on the raster effects resolution only while it is
/// 0, printed and kept with the document by Print.
#[test]
fn the_advanced_section_sets_the_print_as_bitmap_resolution() {
    let (mut app, jobs) = app();
    app.run("file.print", json!({})).unwrap();
    pump(&mut app);
    press(&mut app, "Advanced");
    assert_eq!(bitmap_rows(&mut app), (Some(false), true), "dimmed with Print as Bitmap off");
    set(&mut app, "advanced.printAsBitmap", json!(true));
    assert_eq!(bitmap_rows(&mut app), (Some(true), true));
    set(&mut app, "output.mode", json!("separations"));
    assert_eq!(bitmap_rows(&mut app).0, Some(false), "dimmed for separations");
    set(&mut app, "output.mode", json!("composite"));
    pump(&mut app);
    set(&mut app, "advanced.bitmapResolution", json!(144));
    assert_eq!(bitmap_rows(&mut app), (Some(true), false), "the note shows only at 0");
    confirm(&mut app);
    assert!(!is_open(&app), "Print closes the dialog");
    let back = vectorcraft_pdf::import(&jobs.borrow()[0].2).unwrap();
    let mut sizes = vec![];
    back.walk(|n| {
        if let vectorcraft_doc::NodeKind::Image(im) = &n.kind {
            sizes.push((im.width, im.height));
        }
    });
    assert_eq!(sizes, [(240, 180)], "the artboard with art, 120 × 90 pt at 144 ppi");
    let saved = app.session.active().unwrap().doc.print_setup.as_ref().unwrap();
    assert_eq!(saved["advanced"]["bitmapResolution"], json!(144.0));
}

/// The names screen readers give the number and text fields in `out`'s accessibility tree: a field's own
/// name, else the text of a label it is labeled by, else "".
pub(super) fn field_names(out: &egui::FullOutput) -> Vec<String> {
    use egui::accesskit::Role;
    let nodes = &out.platform_output.accesskit_update.as_ref().expect("an accessibility tree").nodes;
    let text_of = |id| nodes.iter().find(|(n, _)| *n == id).and_then(|(_, n)| n.label().or(n.value())).map(str::to_string);
    nodes
        .iter()
        .filter(|(_, n)| matches!(n.role(), Role::TextInput | Role::SpinButton))
        .map(|(_, n)| n.label().map(str::to_string).or_else(|| n.labelled_by().iter().find_map(|l| text_of(*l))).unwrap_or_default())
        .collect()
}

/// The dialog opens and works while the printer discovery waits on a background job, and shows the system's printers
/// once the job has run.
#[test]
fn printer_discovery_runs_off_the_ui_thread() {
    use egui::accesskit::Role;
    let (mut app, listed_here, printed, jobs) = discovery_app(MockPrint(Jobs::default()).printers());
    let pending_message = PENDING_MESSAGE;
    let controls = discovery_controls;
    app.run("file.print", json!({})).unwrap();
    app.run("file.new", json!({"width": 180, "height": 100})).unwrap();
    let ctx = ctx(&app);
    let out = crate::testing::app_frame(&mut app, &ctx, Default::default());
    let nodes = out.platform_output.accesskit_update.unwrap().nodes;
    assert!(
        nodes.iter().any(|(_, node)| node.role() == Role::Button && node.label() == Some("Print") && node.is_disabled()),
        "physical Print is disabled in the first frame"
    );
    assert!(
        nodes.iter().any(|(_, node)| {
            node.role() == Role::Status
                && node.live() == Some(egui::accesskit::Live::Polite)
                && node.label().is_some_and(|text| text.contains(pending_message))
        }),
        "printer discovery is announced before Print is pressed"
    );
    assert_eq!(listed_here.get(), 0, "the printers are not listed on the UI thread");
    assert_eq!(jobs.waiting(), 1, "discovery starts even after switching drawings before the first pump");
    app.run("document.activate", json!({"index": 0})).unwrap();
    pump(&mut app);
    controls(&mut app, true, false);
    assert_eq!(jobs.waiting(), 1, "the discovery waits on a background job");
    assert_ne!(fields(&app)["printer"], "Proofer", "the list has not arrived");
    set(&mut app, "printer", json!("PDF File"));
    pump(&mut app);
    controls(&mut app, true, true);
    let out = crate::testing::app_frame(&mut app, &ctx, Default::default());
    let nodes = out.platform_output.accesskit_update.unwrap().nodes;
    assert!(nodes.iter().any(|(_, node)| node.label() == Some("Print preview image")), "PDF preview stays available during discovery");
    set(&mut app, "sheet", json!(0));
    pump(&mut app);
    assert_eq!(fields(&app)["sheet"], 0, "PDF preview accepts page selection during discovery");
    set(&mut app, "printer", json!(""));
    pump(&mut app);
    set(&mut app, "section", json!("Graphics"));
    pump(&mut app);
    assert_eq!(jobs.waiting(), 1, "one discovery at a time");
    confirm(&mut app);
    assert!(is_open(&app), "physical printing waits for discovery");
    assert!(printed.borrow().is_empty());
    let (id, _) = top(&app).unwrap();
    app.dialogs().unwrap().with(|host| {
        host.get_mut::<craft::print::ui::HostedPrint>().unwrap().set_settings_valid(true);
        let _ = host.confirm_by_id(&ctx, id);
        assert_eq!(host.held_state(id), Some(craft::ui::dialog::HeldOk::Waiting));
    });
    assert_eq!(jobs.run_all(), 1);
    // The frame's pump takes the list and announces it.
    let out = crate::testing::app_frame(&mut app, &ctx, Default::default());
    assert_eq!(app.dialogs().unwrap().with(|host| host.held_state(id)), None, "the pump discards the held physical answer");
    assert!(printed.borrow().is_empty(), "the captured placeholder must not submit to the default printer");
    let nodes = out.platform_output.accesskit_update.unwrap().nodes;
    assert!(
        nodes.iter().any(|(_, node)| {
            node.role() == Role::Status
                && node.live() == Some(egui::accesskit::Live::Polite)
                && node.label().is_some_and(|text| text.contains("Printers are ready. Selected printer: Proofer."))
        }),
        "the applied printer list and selected queue are announced"
    );
    pump(&mut app);
    assert!(is_open(&app), "the held Print answer waits for the dialog to apply the list");
    assert!(printed.borrow().is_empty(), "the captured placeholder must not submit to the default printer");
    assert_eq!(fields(&app)["printer"], "Proofer", "the system's default printer, once the list arrives");
    assert_eq!(listed_here.get(), 0);
    controls(&mut app, false, true);
    confirm(&mut app);
    assert!(!is_open(&app));
    assert_eq!(printed.borrow().len(), 1);
    assert_eq!(printed.borrow()[0].0.as_deref(), Some("Proofer"));

    let picker = crate::tests_picks::scripted(&mut app);
    let written: Written = Rc::default();
    let w = written.clone();
    app.services.write = Some(Box::new(move |path: &str, bytes: &[u8]| {
        w.borrow_mut().push((path.to_string(), bytes.to_vec()));
        Ok(())
    }));
    app.run("file.print", json!({})).unwrap();
    call(&mut app, "ui.dialog.set", json!({"dialog": "top", "field": "printer", "value": "PDF File", "action": "confirm"}));
    picker.answer_saved("/tmp/discovery-combined.pdf", None);
    crate::tests_picks::poll(&mut app, &ctx);
    assert_eq!(written.borrow().len(), 1, "PDF selection and confirmation work in one call before a frame");
    assert_eq!(printed.borrow().len(), 1, "PDF confirmation does not submit a physical job");
    assert_eq!(jobs.waiting(), 1, "PDF confirmation does not wait for discovery");
    assert_eq!(jobs.run_all(), 1);
    assert_eq!(listed_here.get(), 0);
}

/// A discovery that finds no printers leaves Default Printer chosen, and Print goes to it once the list is applied.
#[test]
fn an_empty_discovery_keeps_the_default_printer() {
    let (mut app, listed_here, printed, jobs) = discovery_app(vec![]);
    let controls = discovery_controls;
    app.run("file.print", json!({})).unwrap();
    pump(&mut app);
    controls(&mut app, true, false);
    confirm(&mut app);
    assert!(is_open(&app));
    assert_eq!(fields(&app)["printer"], "");
    assert_eq!(jobs.run_all(), 1);
    pump(&mut app);
    pump(&mut app);
    controls(&mut app, false, true);
    assert_eq!(fields(&app)["printer"], "", "an empty result keeps Default Printer selected");
    let (id, _) = top(&app).unwrap();
    assert_eq!(app.dialogs().unwrap().with(|host| host.held_state(id)), None, "a blocked Print leaves no stale refusal");
    confirm(&mut app);
    assert!(!is_open(&app));
    assert_eq!(printed.borrow().len(), 1);
    assert_eq!(printed.borrow()[0].0, None);
    assert_eq!(listed_here.get(), 0);
}

/// Every number and length field of the dialog's sections has a name that tells it from the others in its row.
#[test]
fn every_number_and_length_field_is_named() {
    let (mut app, _) = app();
    app.run("file.print", json!({})).unwrap();
    pump(&mut app);
    let sections: [(&str, &[&str]); 4] = [
        ("General", &["Copies", "Range", "Width", "Height", "Overlap", "Tile Range", "Gutter", "Scale 1", "Scale 2"]),
        ("Marks and Bleed", &["Offset", "Top", "Bottom", "Left", "Right"]),
        ("Graphics", &["Flatness"]),
        ("Advanced", &["Unprintable margin"]),
    ];
    for (section, expected) in sections {
        set(&mut app, "section", json!(section));
        pump(&mut app);
        let ctx = ctx(&app);
        let out = crate::testing::app_frame(&mut app, &ctx, Default::default());
        let names = field_names(&out);
        for name in expected {
            assert!(names.iter().any(|n| n == name), "{section}: {name} in {names:?}");
        }
    }
}

/// What the driver-options service was sent: (printer, driver options).
type OptionJobs = Rc<RefCell<Vec<(Option<String>, Vec<(String, String)>)>>>;

/// A print service whose printers have driver options, as a CUPS printer's PPD gives them: Office has a paper
/// tray and a media type, Proofer (the default) only a media type with other choices.
struct DriverOptions {
    jobs: OptionJobs,
    default_proofer: bool,
    pending: Rc<Cell<bool>>,
}

impl PrintService for DriverOptions {
    fn printers(&mut self) -> Vec<Printer> {
        vec![Printer::new("Office"), Printer::new("Proofer").is_default(self.default_proofer)]
    }

    fn print(&mut self, job: &PrintJob) -> Result<String, String> {
        self.jobs.borrow_mut().push((job.printer.map(str::to_string), job.options.to_vec()));
        Ok(format!("Sent to {}", job.printer.unwrap_or("the default printer")))
    }

    fn printer_options(&mut self, printer: &str) -> Vec<crate::print::PrinterOption> {
        let option = |key: &str, label: &str, choices: &[(&str, &str)]| crate::print::PrinterOption {
            key: key.into(),
            label: label.into(),
            group: "General".into(),
            choices: choices.iter().map(|(c, l)| (c.to_string(), l.to_string())).collect(),
            default: choices[0].0.into(),
        };
        match printer {
            "Office" => vec![
                option("InputSlot", "Paper Source", &[("Tray1", "Tray 1"), ("Tray2", "Tray 2")]),
                option("MediaType", "Media Type", &[("Plain", "Plain Paper"), ("Glossy", "Glossy Paper")]),
            ],
            "Proofer" => vec![option("MediaType", "Media Type", &[("Plain", "Plain Paper"), ("Matte", "Matte Paper")])],
            _ => vec![],
        }
    }

    fn poll_printer_options(&mut self, printer: &str, _fresh: bool) -> crate::print::PrinterLookup<Vec<crate::print::PrinterOption>> {
        if self.pending.get() { crate::print::PrinterLookup::Pending } else { crate::print::PrinterLookup::Ready(self.printer_options(printer)) }
    }
}

/// An app with one artboard and a rectangle, printing through [`DriverOptions`].
fn driver_app() -> (VectorcraftApp, OptionJobs) {
    let jobs = OptionJobs::default();
    let service = DriverOptions { jobs: jobs.clone(), default_proofer: true, pending: Rc::default() };
    let services = Services { print: Some(Box::new(service)), ..Default::default() };
    let mut app = crate::testing::windowed(VectorcraftApp::new(Session::new(), services));
    app.run("file.new", json!({"width": 120, "height": 90})).unwrap();
    app.run("shape.rectangle", json!({"x": 10, "y": 10, "width": 50, "height": 40})).unwrap();
    (app, jobs)
}

#[test]
fn driver_options_do_not_select_an_arbitrary_printer_if_the_default_is_missing() {
    let (mut app, jobs) = driver_app();
    app.services.print = Some(Box::new(DriverOptions { jobs: jobs.clone(), default_proofer: false, pending: Rc::default() }));
    let listed = app.run("print.printerOptions", json!({})).unwrap();
    assert_eq!(listed["printer"], Value::Null);
    let err = app.run("file.print", json!({"printerOptions": {"MediaType": "Glossy"}})).unwrap_err();
    assert!(err.contains("Choose a printer"), "{err}");
    assert!(jobs.borrow().is_empty(), "no job goes to the first listed queue");
    let receipt = app.run("file.print", json!({"printerOptions": {"MediaType": ""}})).unwrap();
    assert_eq!(receipt["printer"], Value::Null);
    assert_eq!(&*jobs.borrow(), &[(None, vec![])]);
}

/// A print service that names no printers and opens a print dialog, as the browser's.
struct UnnamedPrinters(OptionJobs);

impl PrintService for UnnamedPrinters {
    fn printers(&mut self) -> Vec<Printer> {
        vec![]
    }

    fn print(&mut self, job: &PrintJob) -> Result<String, String> {
        self.0.borrow_mut().push((job.printer.map(str::to_string), job.options.to_vec()));
        Ok("Printing".into())
    }

    fn opens_dialog(&self) -> bool {
        true
    }
}

/// A print service whose dialog does not open: each job fails after `print` has returned.
#[derive(Default)]
struct BlockedDialog(Vec<PrintFailure>);

impl PrintService for BlockedDialog {
    fn printers(&mut self) -> Vec<Printer> {
        vec![]
    }

    fn print(&mut self, job: &PrintJob) -> Result<String, String> {
        self.0.push(PrintFailure { title: job.title.into(), error: "blocked".into() });
        Ok("Opening the dialog".into())
    }

    fn opens_dialog(&self) -> bool {
        true
    }

    fn take_failures(&mut self) -> Vec<PrintFailure> {
        std::mem::take(&mut self.0)
    }
}

/// A job handed to a print dialog is not reported as printed, and one whose dialog did not open is shown as failed.
#[test]
fn a_job_for_a_print_dialog_is_not_reported_as_printed() {
    let (mut app, _jobs) = driver_app();
    app.services.print = Some(Box::new(BlockedDialog::default()));
    std::sync::Arc::make_mut(&mut app.session.active_mut().unwrap().doc).title = "Label".into();
    let receipt = app.run("file.print", json!({"settings": {"copies": 1}})).unwrap();
    assert_eq!((&receipt["printed"], &receipt["dialogPending"]), (&json!(false), &json!(true)), "{receipt}");
    assert!(app.ui.status.starts_with("Opening the dialog"), "{}", app.ui.status);
    std::sync::Arc::make_mut(&mut app.session.active_mut().unwrap().doc).title = "Poster".into();
    app.run("file.print", json!({"settings": {"copies": 1}})).unwrap();
    pump(&mut app);
    assert!(app.ui.status.contains("Printing Label failed: blocked"), "{}", app.ui.status);
    assert!(app.ui.status.contains("Printing Poster failed: blocked"), "{}", app.ui.status);

    // The dialog picks the printer, so a name is refused and no job reaches the service.
    let err = app.run("file.print", json!({"printer": "Office"})).unwrap_err();
    assert!(err.contains("`printer`"), "{err}");
    assert!(app.services.print.as_mut().unwrap().take_failures().is_empty());

    // A service that sends the job itself has printed it.
    let (mut app, _jobs) = driver_app();
    let receipt = app.run("file.print", json!({"settings": {"copies": 1}})).unwrap();
    assert_eq!((&receipt["printed"], receipt.get("dialogPending")), (&json!(true), None), "{receipt}");
}

#[test]
fn a_service_that_names_no_printers_prints_without_the_saved_driver_options() {
    let (mut app, jobs) = driver_app();
    app.services.print = Some(Box::new(UnnamedPrinters(jobs.clone())));
    app.run("print.setup", json!({"settings": {"printerOptions": {"InputSlot": "Tray2"}}})).unwrap();
    // From the Print dialog, then without it.
    app.run("file.print", json!({})).unwrap();
    pump(&mut app);
    confirm(&mut app);
    assert!(!is_open(&app), "Print closes the dialog: {}", app.ui.status);
    assert!(app.ui.status.starts_with("Printing") && app.ui.status.contains("InputSlot"), "{}", app.ui.status);
    let receipt = app.run("file.print", json!({"printerOptions": {"MediaType": "Glossy"}})).unwrap();
    assert_eq!(receipt["ignoredPrinterOptions"], json!(["InputSlot", "MediaType"]));
    assert_eq!(receipt["printer"], Value::Null);
    assert_eq!(&*jobs.borrow(), &[(None, vec![]), (None, vec![])]);
}

#[test]
fn a_pending_options_lookup_never_displays_another_printers_choices() {
    let (mut app, jobs) = driver_app();
    let pending = Rc::new(Cell::new(false));
    app.services.print = Some(Box::new(DriverOptions { jobs, default_proofer: true, pending: pending.clone() }));
    app.run("file.print", json!({})).unwrap();
    pump(&mut app);
    set(&mut app, "printer", json!("Proofer"));
    assert!(printer_option_names(&mut app).iter().any(|name| name == "Media Type"));
    pending.set(true);
    set(&mut app, "printer", json!("Office"));
    let names = printer_option_names(&mut app);
    assert!(names.iter().any(|name| name == "Reading printer options…"), "{names:?}");
    assert!(!names.iter().any(|name| name == "Media Type"), "{names:?}");
    pending.set(false);
    let names = printer_option_names(&mut app);
    assert!(names.iter().any(|name| name == "Paper Source"), "{names:?}");
}

/// The names in the accessibility tree of a frame of the Printer Options section.
fn printer_option_names(app: &mut VectorcraftApp) -> Vec<String> {
    set(app, "section", json!("Printer Options"));
    pump(app);
    pump(app);
    let ctx = ctx(app);
    let out = crate::testing::app_frame(app, &ctx, Default::default());
    let nodes = out.platform_output.accesskit_update.map(|u| u.nodes).unwrap_or_default();
    nodes.iter().filter_map(|(_, n)| n.label().map(str::to_string)).collect()
}

/// Two driver options of one name show their keys after the whole name at each width of the window. Two choices of each
/// option have that long name too. The open list shows it whole before the keyword in a window of 1400 points, and it
/// shows a shortened name when the window narrows to 800 points while the dialog is open.
#[test]
fn the_printer_options_follow_the_window_width() {
    const NAME: &str = "Heavy card stock for full bleed printing on coated paper";
    const KEYS: [&str; 2] = ["StockA", "StockB"];

    /// A print service with one printer, whose driver offers the two options.
    struct SharedNames;

    impl PrintService for SharedNames {
        fn printers(&mut self) -> Vec<Printer> {
            vec![Printer::new("Office")]
        }

        fn print(&mut self, _job: &PrintJob) -> Result<String, String> {
            Err("This printer supplies driver options only.".into())
        }

        fn printer_options(&mut self, printer: &str) -> Vec<crate::print::PrinterOption> {
            if printer != "Office" {
                return Vec::new();
            }
            KEYS.into_iter()
                .map(|key| crate::print::PrinterOption {
                    key: key.into(),
                    label: NAME.into(),
                    group: "General".into(),
                    choices: [("Plain", "Plain Paper"), ("GlossA", NAME), ("GlossB", NAME)].map(|(c, l)| (c.to_string(), l.to_string())).to_vec(),
                    default: "Plain".into(),
                })
                .collect()
        }
    }

    let (mut app, _) = driver_app();
    app.services.print = Some(Box::new(SharedNames));
    window_texts_in(&mut app, egui::vec2(1400.0, 1300.0));
    app.run("file.print", json!({})).unwrap();
    set(&mut app, "printer", json!("Office"));
    for (width, choice, row) in [(1400.0, "GlossA", format!("{NAME} (GlossA)")), (800.0, "GlossB", "Heavy card stock for full… (GlossB)".to_string())]
    {
        window_texts_in(&mut app, egui::vec2(width, 1300.0));
        let mut names = printer_option_names(&mut app);
        names.retain(|name| KEYS.iter().any(|key| name.ends_with(&format!("({key})"))));
        let names: BTreeSet<String> = names.into_iter().collect();
        assert_eq!(names, KEYS.map(|key| format!("{NAME} ({key})")).into(), "the names of the options at {width} points");
        press_control(&mut app, json!({"name": format!("{NAME} (StockA)"), "role": "ComboBox"}));
        press(&mut app, &row);
        assert_eq!(fields(&app)["printerOptions"], json!({"StockA": choice}), "the choice pressed at {width} points");
    }
}

#[test]
fn the_printer_options_section_lists_the_chosen_printers_options_and_prints_with_the_choice() {
    let (mut app, jobs) = driver_app();
    app.run("file.print", json!({})).unwrap();
    pump(&mut app);
    let names = printer_option_names(&mut app);
    assert!(names.iter().any(|n| n == "Media Type"), "Proofer's media type in {names:?}");
    assert!(!names.iter().any(|n| n == "Paper Source"), "Proofer has no tray: {names:?}");
    // Another printer lists its own options.
    set(&mut app, "printer", json!("Office"));
    let names = printer_option_names(&mut app);
    assert!(names.iter().any(|n| n == "Paper Source"), "Office's tray in {names:?}");
    // The user picks Tray 2 in the list, as a click on the select and then on the choice does.
    press_control(&mut app, json!({"name": "Paper Source", "role": "ComboBox"}));
    press(&mut app, "Tray 2");
    assert_eq!(fields(&app)["printerOptions"]["InputSlot"], "Tray2", "{}", fields(&app));
    // The other option stays on the printer's own choice.
    assert!(fields(&app)["printerOptions"].get("MediaType").is_none(), "{}", fields(&app)["printerOptions"]);
    // Printer Default leaves the tray to the printer again, and Tray 2 is picked back.
    press_control(&mut app, json!({"name": "Paper Source", "role": "ComboBox"}));
    press(&mut app, "Printer Default");
    assert_eq!(fields(&app)["printerOptions"]["InputSlot"], "", "{}", fields(&app));
    press_control(&mut app, json!({"name": "Paper Source", "role": "ComboBox"}));
    press(&mut app, "Tray 2");
    confirm(&mut app);
    assert!(!is_open(&app), "Print closes the dialog: {}", app.ui.status);
    let sent = jobs.borrow()[0].clone();
    assert_eq!(sent.0.as_deref(), Some("Office"));
    assert!(sent.1.contains(&("InputSlot".to_string(), "Tray2".to_string())), "{:?}", sent.1);
    // The choice is kept with the document's print settings, and the next Print starts from it.
    let saved = app.session.active().unwrap().doc.print_setup.clone().unwrap();
    assert_eq!(saved["printerOptions"]["InputSlot"], "Tray2");
    app.run("file.print", json!({})).unwrap();
    pump(&mut app);
    assert_eq!(fields(&app)["printerOptions"]["InputSlot"], "Tray2");
}

/// The title of the Printer Options section and the choice that leaves an option to the printer follow the interface
/// language while the dialog is open. The section stays shown when the language and then the width of the window change.
#[test]
fn the_printer_options_follow_the_interface_language() {
    let (mut app, _jobs) = driver_app();
    app.run("file.print", json!({})).unwrap();
    pump(&mut app);
    set(&mut app, "printer", json!("Office"));
    let names = printer_option_names(&mut app);
    assert!(names.iter().any(|n| n == "Paper Source"), "Office's tray in {names:?}");
    show_in_russian(&mut app);
    window_texts_in(&mut app, egui::vec2(900.0, 1300.0));
    assert_eq!(fields(&app)["section"], in_russian("Printer Options"), "the shown section");
    press_control(&mut app, json!({"name": "Paper Source", "role": "ComboBox"}));
    press(&mut app, in_russian("Printer Default"));
    assert_eq!(fields(&app)["printerOptions"]["InputSlot"], "", "{}", fields(&app));
}

/// The Summary of the open dialog is written again when the language of the interface changes: the count of the pages, and
/// the options that are set.
#[test]
fn the_summary_follows_the_interface_language() {
    let (mut app, _jobs) = driver_app();
    app.run("file.print", json!({})).unwrap();
    pump(&mut app);
    set(&mut app, "marks.trim", json!(true));
    pump(&mut app);
    // `on` is the word after an option that is switched on.
    let check = |app: &VectorcraftApp, pages: &str, on: &str| {
        let fields = fields(app);
        assert_eq!(fields["__summary.pages"], crate::i18n::fmt(pages, &[("pages", "1"), ("count", "1")]));
        let options = fields["__summary.options"].as_str().unwrap();
        assert!(options.lines().any(|line| line.ends_with(&format!(" {on}"))), "the trim marks are {on} in {options}");
    };
    let (pages, on) = ("{pages} in all, {count} per copy", "On");
    check(&app, pages, on);
    show_in_russian(&mut app);
    check(&app, in_russian(pages), in_russian(on));
}

/// The name of PDF File in the Printer row follows the language of the interface while the dialog is open. So does Send PDF
/// directly, which Windows shows above the sections.
#[test]
fn the_rows_above_the_sections_follow_the_interface_language() {
    let (mut app, _jobs) = driver_app();
    app.run("file.print", json!({})).unwrap();
    pump(&mut app);
    set(&mut app, "printer", json!("PDF File"));
    show_in_russian(&mut app);
    let texts = window_texts_in(&mut app, egui::vec2(900.0, 1300.0));
    let direct = cfg!(windows).then_some("Send PDF directly (bypass driver)");
    for text in std::iter::once("PDF File").chain(direct) {
        let russian = in_russian(text);
        assert!(texts.iter().any(|(shown, _)| shown == russian), "{russian} in {texts:?}");
    }
}

/// A choice that is set from outside and that the printer does not have stays when the width of the window or the language
/// of the interface changes, so Print still refuses it. The reason stands under the section that has the choice.
#[test]
fn a_choice_the_printer_lacks_stays_until_print_refuses_it() {
    let (mut app, jobs) = driver_app();
    window_texts_in(&mut app, egui::vec2(1400.0, 1300.0));
    app.run("file.print", json!({})).unwrap();
    pump(&mut app);
    set(&mut app, "printer", json!("Office"));
    set(&mut app, "section", json!("Printer Options"));
    pump(&mut app);
    let choice = json!({"InputSlot": "Tray9"});
    set(&mut app, "printerOptions", choice.clone());
    window_texts_in(&mut app, egui::vec2(900.0, 1300.0));
    assert_eq!(fields(&app)["printerOptions"], choice, "after the window narrows");
    show_in_russian(&mut app);
    assert_eq!(fields(&app)["printerOptions"], choice, "after the language changes");
    confirm(&mut app);
    assert!(is_open(&app), "a refused Print leaves the dialog open: {}", app.ui.status);
    assert!(jobs.borrow().is_empty(), "no job is sent: {:?}", jobs.borrow());
    let texts = window_texts_in(&mut app, egui::vec2(900.0, 1300.0));
    let names_both = |text: &str| text.contains("InputSlot") && text.contains("Tray9");
    assert!(texts.iter().any(|(text, _)| names_both(text)), "the reason names the option and the choice: {texts:?}");
}

#[test]
fn a_choice_the_new_printer_lacks_is_taken_back_and_one_it_does_not_offer_is_kept() {
    let (mut app, jobs) = driver_app();
    app.run("file.print", json!({})).unwrap();
    pump(&mut app);
    set(&mut app, "printer", json!("Office"));
    pump(&mut app);
    set(&mut app, "printerOptions", json!({"InputSlot": "Tray2", "MediaType": "Glossy"}));
    // Proofer has no Glossy paper and no tray.
    set(&mut app, "printer", json!("Proofer"));
    pump(&mut app);
    pump(&mut app);
    assert_eq!(fields(&app)["printerOptions"], json!({"InputSlot": "Tray2"}));
    // A preset chosen for the same printer is checked the same way: Proofer has no Glossy paper.
    app.run("print.presets.save", json!({"name": "Shiny", "settings": {"printerOptions": {"MediaType": "Glossy"}}})).unwrap();
    pump(&mut app);
    set(&mut app, "preset", json!("Shiny"));
    pump(&mut app);
    pump(&mut app);
    assert!(fields(&app)["printerOptions"].get("MediaType").is_none(), "{}", fields(&app)["printerOptions"]);
    confirm(&mut app);
    assert_eq!(jobs.borrow()[0].1, [], "Proofer gets no paper it doesn't have");
}

#[test]
fn a_saved_choice_the_printer_lacks_does_not_come_back_with_the_saved_settings() {
    let (mut app, jobs) = driver_app();
    app.run("print.setup", json!({"settings": {"printerOptions": {"MediaType": "Glossy"}}})).unwrap();
    app.run("file.print", json!({})).unwrap();
    pump(&mut app);
    // Proofer has no Glossy paper: the dialog takes it back, and Print sends no media type.
    set(&mut app, "printer", json!("Proofer"));
    pump(&mut app);
    pump(&mut app);
    confirm(&mut app);
    assert!(!is_open(&app), "Print closes the dialog: {}", app.ui.status);
    assert_eq!(jobs.borrow()[0].1, [], "Proofer gets no paper it doesn't have");
    let saved = app.session.active().unwrap().doc.print_setup.clone().unwrap();
    assert_ne!(saved["printerOptions"]["MediaType"], "Glossy", "{saved}");
    // Options set from outside are keyword → choice.
    app.run("file.print", json!({})).unwrap();
    pump(&mut app);
    for value in [json!("invalid"), json!({"MediaType": 2})] {
        assert!(try_set(&mut app, "printerOptions", value.clone()).is_err(), "{value}");
    }
    set(&mut app, "printerOptions", json!({"MediaType": "Matte"}));
    assert_eq!(fields(&app)["printerOptions"], json!({"MediaType": "Matte"}));
}

#[test]
fn automation_lists_sends_checks_and_keeps_printer_options() {
    let (mut app, jobs) = driver_app();
    let listed = app.run("print.printerOptions", json!({"printer": "Office"})).unwrap();
    let keys: Vec<&str> = listed["options"].as_array().unwrap().iter().filter_map(|o| o["key"].as_str()).collect();
    assert_eq!(keys, ["InputSlot", "MediaType"]);
    assert_eq!(app.run("print.printerOptions", json!({})).unwrap()["printer"], "Proofer", "the default printer");
    // Sent with the job, from the parameter or the settings.
    let r = app
        .run(
            "file.print",
            json!({"printer": "Office", "printerOptions": {"InputSlot": "Tray2"}, "settings": {"printerOptions": {"MediaType": "Glossy"}}}),
        )
        .unwrap();
    assert_eq!(r["printerOptions"], json!({"InputSlot": "Tray2", "MediaType": "Glossy"}));
    let sent = jobs.borrow()[0].1.clone();
    assert_eq!(sent.len(), 2, "{sent:?}");
    // A choice the printer doesn't have is refused, naming the ones it has; nothing is sent.
    let e = app.run("file.print", json!({"printer": "Office", "printerOptions": {"InputSlot": "Tray9"}})).unwrap_err();
    assert!(e.contains("Tray9") && e.contains("Tray2"), "{e}");
    assert_eq!(jobs.borrow().len(), 1);
    // An option the printer doesn't offer is left out and named.
    let r = app.run("file.print", json!({"printer": "Proofer", "printerOptions": {"InputSlot": "Tray2", "MediaType": "Matte"}})).unwrap();
    assert_eq!(r["ignoredPrinterOptions"], json!(["InputSlot"]));
    assert_eq!(jobs.borrow()[1].1, [("MediaType".to_string(), "Matte".to_string())]);
    assert!(app.ui.status.contains("InputSlot"), "{}", app.ui.status);
    // An empty choice leaves the option to the printer: one it doesn't offer isn't named as left out.
    let r = app.run("file.print", json!({"printer": "Proofer", "printerOptions": {"InputSlot": "", "MediaType": "Matte"}})).unwrap();
    assert!(r.get("ignoredPrinterOptions").is_none(), "{r}");
    assert_eq!(jobs.borrow()[2].1, [("MediaType".to_string(), "Matte".to_string())]);
    // Settings given as null are absent, as a missing settings object is.
    app.run("file.print", json!({"printer": "Office", "settings": null, "printerOptions": {"InputSlot": "Tray2"}})).unwrap();
    assert_eq!(jobs.borrow()[3].1, [("InputSlot".to_string(), "Tray2".to_string())]);
    // A preset keeps them.
    app.run("print.presets.save", json!({"name": "Labels", "settings": {"printerOptions": {"InputSlot": "Tray2"}}})).unwrap();
    app.run("file.print", json!({"printer": "Office", "preset": "Labels"})).unwrap();
    assert_eq!(jobs.borrow()[4].1, [("InputSlot".to_string(), "Tray2".to_string())]);
    // Settings whose printerOptions isn't an object are refused, not replaced or crashed on.
    for settings in [json!({"printerOptions": "invalid"}), json!("invalid")] {
        let e = app.run("file.print", json!({"printer": "Office", "settings": settings, "printerOptions": {"InputSlot": "Tray2"}})).unwrap_err();
        assert!(e.contains("must be an object"), "{e}");
    }
    assert_eq!(jobs.borrow().len(), 5, "nothing more was sent");
    // Without a printer, the job goes to the default printer the options were checked for.
    let r = app.run("file.print", json!({"printerOptions": {"MediaType": "Matte"}})).unwrap();
    assert_eq!(r["printer"], "Proofer");
    assert_eq!(jobs.borrow()[5].0.as_deref(), Some("Proofer"));
    // A keyword the spooler would read as more than one option is refused.
    assert!(app.run("print.setup", json!({"settings": {"printerOptions": {"InputSlot=Tray2 -o x": "y"}}})).is_err());
}

/// Opens the dialog of `command` and checks its params text against the last dialog `ui.inspect` lists: the text says
/// the dialog's key is null, and names `fields`, each of which the dialog lists.
fn assert_params_text_matches_ui_inspect(command: &str, fields: &[&str]) {
    let doc = crate::menus::UI_COMMANDS.iter().find(|c| c.0 == command).expect("registered").3;
    let (mut app, _) = app();
    app.run(command, json!({})).unwrap();
    pump(&mut app);
    let ui = crate::control::inspect(&app, &ctx(&app));
    let entry = ui["dialogs"].as_array().and_then(|d| d.last()).cloned().expect("a dialog");
    assert_eq!(entry.get("key"), Some(&Value::Null), "{command}: {entry}");
    assert!(doc.contains("with key null"), "{command} opens a dialog with key null, which its params text does not say");
    for field in fields {
        assert!(entry["fields"].get(field).is_some(), "{command}: ui.inspect does not list `{field}`");
        assert!(doc.contains(&format!("`{field}`")), "{command}: its params text does not name `{field}`");
    }
}

/// `file.print` opens the Print dialog, which `ui.inspect` lists with key null and the fields its params text names.
#[test]
fn print_params_text_matches_what_ui_inspect_lists() {
    assert_params_text_matches_ui_inspect("file.print", &["preset", "printer", "section", "sheet"]);
}

/// `ui.printPresetDialog` opens the preset editor, which `ui.inspect` lists with key null and the fields its params
/// text names.
#[test]
fn preset_editor_params_text_matches_what_ui_inspect_lists() {
    assert_params_text_matches_ui_inspect("ui.printPresetDialog", &["name"]);
}

/// Leaving an ink's Frequency or Angle on text that is not a number cancels the typing, and the ink goes back to the
/// value it had before it.
#[test]
fn a_canceled_ink_frequency_or_angle_restores_the_ink() {
    use craft::ui::contract::Role;
    use egui::{Key, Modifiers};

    use crate::tests::panel_harness::Panel;

    let (app, _) = app();
    let mut panel = Panel::new(app, crate::tests::picks::dialogs);
    panel.room(egui::vec2(1600.0, 1200.0));
    panel.app().run("swatch.new", json!({"name": "Gold", "color": {"model": "cmyk", "c": 0, "m": 0.2, "y": 0.8, "k": 0.1}, "spot": true})).unwrap();
    panel.app().run("file.print", json!({})).unwrap();
    panel.frame();
    set(&mut panel.app(), "section", json!("Output"));
    set(&mut panel.app(), "output.mode", json!("separations"));
    panel.frame();
    let inks = |panel: &Panel| fields(&panel.app())["output"]["inks"].clone();
    for (name, typed) in [("Frequency Gold", "60"), ("Angle Gold", "45")] {
        panel.click_role(name, Role::SPIN_BUTTON);
        panel.key(Key::A, Modifiers::COMMAND);
        panel.type_text(typed);
        panel.key(Key::Tab, Modifiers::NONE);
        panel.frame();
    }
    let before = inks(&panel);
    assert_eq!((before[0]["frequency"].as_f64(), before[0]["angle"].as_f64()), (Some(60.0), Some(45.0)));
    for name in ["Frequency Gold", "Angle Gold"] {
        panel.click_role(name, Role::SPIN_BUTTON);
        panel.key(Key::A, Modifiers::COMMAND);
        panel.type_text("30");
        assert_ne!(inks(&panel), before, "typing into {name} proposes a value");
        panel.type_text("x");
        panel.key(Key::Tab, Modifiers::NONE);
        panel.frame();
        assert!(is_open(&panel.app()), "leaving {name} keeps the dialog open");
        assert_eq!(inks(&panel), before, "leaving {name} on text that is not a number restores the ink");
    }
}

/// A section's notes start where its controls start: under Rendering intent, the note's text starts where the menu's
/// text does.
#[test]
fn a_note_starts_at_the_controls_of_its_section() {
    use craft::ui::contract::Role;

    use crate::tests::panel_harness::Panel;

    let (app, _) = app();
    let mut panel = Panel::new(app, crate::tests::picks::dialogs);
    panel.room(egui::vec2(1600.0, 1200.0));
    panel.app().run("file.print", json!({})).unwrap();
    panel.frame();
    set(&mut panel.app(), "section", json!("Color Management"));
    panel.frame();
    panel.frame();
    let intent = panel.value_role("Rendering intent", Role::COMBO_BOX).expect("the menu's value");
    let menu = panel.painted(&intent);
    let menu = menu.first().unwrap_or_else(|| panic!("the menu's {intent:?} is painted: {:?}", panel.texts()));
    let note = panel.painted("How colors outside the press's gamut are separated.");
    let note = note.first().unwrap_or_else(|| panic!("the note is painted: {:?}", panel.texts()));
    assert!((note.left() - menu.left()).abs() <= 1.0, "the note {note:?} starts at the menu's text {menu:?}");
}

#[test]
fn print_past_max_pages_neither_prints_nor_saves() {
    // Three artboards × 2 copies is 6 pages: a limit of 5 sends no job.
    let (mut app, jobs) = app();
    let r = app.run("file.print", json!({"settings": {"copies": 2}, "maxPages": 5})).unwrap();
    assert_eq!(r, json!({"pages": 6, "format": "pdf"}));
    assert!(jobs.borrow().is_empty(), "nothing is sent");
    // Within the limit the job prints as before.
    let r = app.run("file.print", json!({"settings": {"copies": 2}, "maxPages": 6})).unwrap();
    assert_eq!((r["pages"].clone(), r["printed"].clone()), (json!(6), json!(true)));
    assert_eq!(jobs.borrow().len(), 1);
    // Saved to a path, a job past the limit writes nothing.
    let written: Written = Rc::default();
    let w = written.clone();
    app.services.write = Some(Box::new(move |p: &str, b: &[u8]| {
        w.borrow_mut().push((p.to_string(), b.to_vec()));
        Ok(())
    }));
    let r = app.run("file.print", json!({"path": "/tmp/job.pdf", "settings": {"copies": 2}, "maxPages": 5})).unwrap();
    assert_eq!(r, json!({"pages": 6, "format": "pdf"}));
    assert!(written.borrow().is_empty(), "nothing is written");
    // A null limit is an error, not "no limit".
    assert!(app.run("file.print", json!({"maxPages": null})).is_err());
    assert_eq!(jobs.borrow().len(), 1, "nothing more is sent");
}

/// Every driver option shows, one under another, and the section is no wider than the others.
#[test]
fn every_printer_option_shows_one_under_another() {
    let (mut app, _jobs) = driver_app();
    app.run("file.print", json!({})).unwrap();
    pump(&mut app);
    set(&mut app, "printer", json!("Office"));
    let mut frame = |section: &str| {
        set(&mut app, "section", json!(section));
        pump(&mut app);
        pump(&mut app);
        let ctx = ctx(&app);
        let mut nodes = Vec::new();
        for _ in 0..3 {
            let out = crate::testing::app_frame(&mut app, &ctx, Default::default());
            nodes = out.platform_output.accesskit_update.map(|u| u.nodes).unwrap_or_default();
        }
        let rect = |role: Role, name: &str| {
            nodes.iter().find(|(_, n)| n.role() == role && n.label() == Some(name)).and_then(|(_, n)| n.bounds()).expect(name)
        };
        (
            rect(Role::Dialog, "Print"),
            (section == "Printer Options").then(|| (rect(Role::ComboBox, "Paper Source"), rect(Role::ComboBox, "Media Type"))),
        )
    };
    let (advanced, _) = frame("Advanced");
    let (dialog, rows) = frame("Printer Options");
    let (tray, media) = rows.unwrap();
    assert!(media.width() > 0.0 && media.y0 >= tray.y1 && media.x0 == tray.x0, "stacked: {tray:?} {media:?}");
    assert!(media.x1 <= dialog.x1, "inside the dialog: {media:?} {dialog:?}");
    assert!(dialog.width() <= advanced.width() + 1.0, "no wider than Advanced: {} > {}", dialog.width(), advanced.width());
}

/// A service whose printer reports `verdict`, for the Send as PostScript row.
struct Verdict(Rc<Cell<Option<Option<bool>>>>);

impl PrintService for Verdict {
    fn printers(&mut self) -> Vec<Printer> {
        vec![Printer::new("Cutter").is_default(true), Printer::new("Office")]
    }
    fn print(&mut self, _: &PrintJob) -> Result<String, String> {
        Ok("Sent".into())
    }
    fn cached_postscript(&mut self, _: Option<&str>) -> Option<Option<bool>> {
        self.0.get()
    }
}

fn verdict_app(verdict: Rc<Cell<Option<Option<bool>>>>) -> VectorcraftApp {
    let services = Services { print: Some(Box::new(Verdict(verdict))), ..Default::default() };
    let mut app = crate::testing::windowed(VectorcraftApp::new(Session::new(), services));
    app.run("file.new", json!({ "width": 120, "height": 90 })).unwrap();
    app
}

/// Send as PostScript is offered for a printer whose driver reads PostScript, hidden for another
/// while it is off, and stays visible while it is on so an unreadable driver can be turned off.
#[test]
fn send_as_postscript_is_offered_for_a_postscript_driver_and_stays_visible_while_on() {
    let verdict = Rc::new(Cell::new(Some(Some(true))));
    let mut app = verdict_app(verdict.clone());
    app.run("file.print", json!({})).unwrap();
    pump(&mut app);
    assert_eq!(fields(&app)["__driver.postscript"], json!(true), "a PostScript driver offers the row");
    set(&mut app, "sendAsPostscript", json!(true));
    pump(&mut app);
    verdict.set(None);
    pump(&mut app);
    assert_eq!(fields(&app)["__driver.postscript"], json!(true), "a kept setting keeps the row while the driver is unreadable");

    let mut app = verdict_app(Rc::new(Cell::new(Some(Some(false)))));
    app.run("file.print", json!({})).unwrap();
    pump(&mut app);
    assert_eq!(fields(&app)["__driver.postscript"], json!(false), "another driver, with the setting off, hides the row");
}
