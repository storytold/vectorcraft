use std::path::Path;
use vectorcraft_ui_egui::testing::steps::AppSteps;

use craft::ui::dialog::DialogHost;
use vectorcraft_engine::Session;
use vectorcraft_engine::cmd::findfiles::Rules;

use super::*;
use crate::tests_folder::Folder;

include!("../../../../ui-egui/src/tests/support/dialogs/missing_fonts/tests.rs");

/// A PDF whose text opened as type says that it can open with its text as outlines, and where the
/// Import PDF Text As preference is (`pdfOutlines`); a VectorCraft document does not.
#[test]
fn a_pdf_with_editable_text_points_to_the_pdf_text_preference() {
    use vectorcraft_testkit::pdf::{PdfPage, first_extra, pdf_with};
    let root = folder("pdf-outlines");
    let mut app = app_for(&root);
    let font = format!("/Font << /F1 {} 0 R >>", first_extra(1));
    let page = PdfPage { resources: font, ..PdfPage::new(100.0, 100.0, "BT /F1 20 Tf 1 0 0 1 10 40 Tm (AB) Tj ET") };
    let pdf = root.join("text.pdf");
    std::fs::write(&pdf, pdf_with(&[page], &["<< /Type /Font /Subtype /Type1 /BaseFont /NoSuchFontFamily >>"], None)).unwrap();
    open(&mut app, &pdf);
    pump(&mut app);
    assert_eq!(family(&app).as_deref(), Some("No Such Font Family"));
    assert_eq!(fields(&app).unwrap()["pdfOutlines"], true, "a PDF read with its text as type");
    assert!(set_field(&app, "pdfOutlines", json!(false)).is_err(), "read only");
    answer_cancel(&mut app);
    let doc = root.join("doc.vectorcraft");
    save_doc(&mut app, &doc, "No Such Font Family", false);
    open(&mut app, &doc);
    pump(&mut app);
    assert_eq!(family(&app).as_deref(), Some("No Such Font Family"));
    assert_eq!(fields(&app).unwrap()["pdfOutlines"], false, "a VectorCraft document");
}

#[test]
fn a_search_folder_keeps_the_setters_read_roots_through_confirmation() {
    use vectorcraft_engine::file_access::{AutomationRoots, confine};

    let root = folder("denied-search");
    let allowed = root.join("allowed");
    std::fs::create_dir(&allowed).unwrap();
    let roots = AutomationRoots::new(&[&allowed], &[]).unwrap().unwrap();
    let mut app = app_for(&root);
    app.run("file.new", json!({"width": 400, "height": 300})).unwrap();
    app.run("text.create", json!({"x": 10, "y": 40, "text": "Gone", "font": "Denied Search Fixture"})).unwrap();
    app.run("ui.missingFontsDialog", json!({})).unwrap();
    confine(Some(&roots), || set_field(&app, "searchFolder", json!(root.to_string_lossy()))).unwrap();

    let ctx = app.ui_ctx().clone().unwrap();
    let (request, _reply) = craft::automation::ControlRequest::new("ui.dialog.confirm", json!({}));
    let craft::automation::Reply::Done(reply) = crate::control::handle(&mut app, &ctx, &request) else { panic!("confirm answered later") };
    assert_eq!(reply["ok"], false, "{reply}");
    assert!(reply["error"].as_str().unwrap().contains("outside the read root"), "{reply}");
    pump(&mut app);
    assert!(app.ui.dialog_search.is_none());

    assert!(answer_ok(&mut app));
    assert!(app.ui.status.contains("outside the read root"), "{}", app.ui.status);
    assert!(app.ui.dialog_search.is_none());
}

/// A `searchFolder` whose search doesn't start is dropped from the dialog: OK doesn't try it
/// again.
#[test]
fn a_search_folder_that_fails_is_not_tried_again() {
    let root = folder("retry");
    let mut app = app_for(&root);
    app.run("file.new", json!({"width": 400, "height": 300})).unwrap();
    app.run("text.create", json!({"x": 10, "y": 40, "text": "Gone", "font": "No Such Font Family"})).unwrap();
    app.run("ui.missingFontsDialog", json!({})).unwrap();
    set_field(&app, "searchFolder", json!("relative/folder")).unwrap();
    assert!(answer_ok(&mut app));
    assert!(app.ui.status.contains("absolute"), "{}", app.ui.status);
    assert!(fields(&app).expect("the dialog is open again").get("searchFolder").is_none());
    assert!(!answer_ok(&mut app), "nothing chosen: OK refuses");
}

/// A placed document that Links › Edit Original opens asks about its fonts, as File › Open does.
#[test]
fn edit_original_asks_about_the_placed_documents_fonts() {
    let root = folder("edit-original");
    let mut app = app_for(&root);
    let badge = root.join("badge.vectorcraft");
    save_doc(&mut app, &badge, "Badge Missing Family", false);
    app.run("file.new", json!({"width": 400, "height": 300})).unwrap();
    app.run("file.place", json!({"path": badge.to_string_lossy(), "link": true})).unwrap();
    let tabs = app.session.documents().len();
    app.run("links.editOriginal", json!({})).unwrap();
    assert_eq!(app.session.documents().len(), tabs + 1);
    pump(&mut app);
    assert_eq!(family(&app).as_deref(), Some("Badge Missing Family"), "Missing Fonts for the document opened");
}
