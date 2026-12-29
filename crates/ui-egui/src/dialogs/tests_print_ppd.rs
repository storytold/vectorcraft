//! File → Print to a PostScript file with a PPD: PostScript File in the Printer list saves the job
//! as PostScript, the PPD's page sizes are the Media list, and Graphics sets the language level and
//! data format (held at Level 2 for a PPD below level 3).

use std::cell::RefCell;
use std::rc::Rc;

use serde_json::json;
use vectorcraft_engine::Session;

use super::tests_print::{confirm, fields, is_open, pump, set};
use crate::{Services, VectorcraftApp};

include!("../tests/support/dialogs/tests_print_ppd.rs");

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

#[test]
fn the_summary_names_the_level_and_data_format() {
    let mut changed = vec![json!({"option": "graphics.postscript", "value": "2"}), json!({"option": "graphics.dataFormat", "value": "binary"})];
    super::print::labelled(&mut changed);
    assert_eq!(changed[0]["value"], "Language Level 2");
    assert_eq!(changed[1]["value"], "Binary");
    assert_eq!(super::print::option_label("graphics.dataFormat"), "Graphics › Data Format");
    assert_eq!(super::print::option_label("ppd.path"), "General › PPD › Path");
}
