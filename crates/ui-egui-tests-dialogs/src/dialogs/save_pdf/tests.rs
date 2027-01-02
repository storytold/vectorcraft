use std::cell::RefCell;
use std::rc::Rc;
use vectorcraft_ui_egui::testing::steps::AppSteps;

use serde_json::{Value, json};
use vectorcraft_engine::Session;

use super::super::tests_export::save_panel;
use super::*;
use crate::Services;
use crate::tests::panel_harness::Panel;
use craft::ui::dialog::{DialogHost, DialogId};
use craft::ui::patterns::form_dialogs::{HostedPdfExport, PdfExportWords};

include!("../../../../ui-egui/src/tests/support/dialogs/save_pdf/tests.rs");

/// Asserts that `lines` is the Summary's line for the page thumbnails, with the value `on`, and no other line.
#[track_caller]
fn assert_thumbnails_line(app: &VectorcraftApp, lines: &[&str], on: bool) {
    let words = app.host.words().set::<PdfExportWords>();
    let value = if on { &words.on } else { &words.off };
    let [line] = lines else { panic!("one line, for the thumbnails: {lines:?}") };
    assert!(line.contains(words.thumbnails.as_str()) && line.ends_with(value.as_str()), "{line:?}");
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
    let words = app.host.words().set::<PdfExportWords>();
    let added = lines_not_in(&text, &before);
    for part in [&words.thumbnails, &words.printing_allowed, &words.warn_permissions_password] {
        let lines = added.iter().filter(|line| line.contains(part.as_str())).count();
        assert_eq!(lines, 1, "each changed option and its warning has a line, {:?}: {text}", part.as_str());
    }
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
    assert_thumbnails_line(&app, &lines_not_in(&changed, &untouched), true);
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
    assert_thumbnails_line(&app, &lines_not_in(&differs, &matches), false);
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
    assert_thumbnails_line(&app, &lines_not_in(&differs, &matches), false);
    cancel(&mut app);
    app.run("ui.savePdfDialog", json!({"preset": "Mine"})).unwrap();
    assert_eq!(matches, save_summary_to(&mut app, &written, "/tmp/c.txt"), "compared against the replaced preset");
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

/// A new preset that is refused keeps a pending press: the dialog has the preset and the options from before. The press
/// then ends with the error of its own check.
#[test]
fn a_pending_save_summary_survives_a_refused_preset() {
    if !crate::testing::in_own_process("dialogs::save_pdf::tests::a_pending_save_summary_survives_a_refused_preset") {
        return;
    }
    let (mut app, written) = app();
    let jobs = holding_jobs(&mut app);
    save_panel(&mut app, |_| Some("/tmp/refused-preset-summary.txt".into()));
    let mut panel = Panel::new(app, crate::tests::picks::dialogs);
    panel.room(egui::vec2(1100.0, 1000.0));
    panel.app().run("ui.savePdfDialog", json!({"path": "/tmp/out.pdf"})).unwrap();
    set_field(&panel.app(), "section", json!("summary"));
    panel.frame();
    assert_eq!(jobs.count(), 1);

    // The press waits until the check of the earlier options has ended. The offset is out of range: the check of the press
    // fails, and `pdf.preset.save` refuses the new preset.
    set_field(&panel.app(), "marks.offset", json!(100));
    panel.click("Save Summary…");
    let before = fields(&panel.app());
    type_preset_name(&mut panel, false, "Proofs");
    panel.key(egui::Key::Enter, egui::Modifiers::NONE);
    panel.frame();
    let refusal = panel.app().ui.status.clone();
    assert!(refusal.contains("marks.offset"), "{refusal}");
    assert!(panel.app().session.prefs.pdf_presets.is_empty());
    assert_eq!(fields(&panel.app()), before);

    panel.app().ui.status.clear();
    jobs.run_all();
    panel.frame();
    let outcome = panel.app().ui.status.clone();
    assert!(outcome.contains("marks.offset"), "the press ends after the refusal: {outcome}");
    assert!(written.borrow().is_empty());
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

/// The Summary checks the document again when a plug-in is installed or removed, and keeps its result otherwise.
#[test]
fn the_summary_checks_the_document_again_when_the_plugins_change() {
    if !crate::testing::in_own_process("dialogs::save_pdf::tests::the_summary_checks_the_document_again_when_the_plugins_change") {
        return;
    }
    use vectorcraft_plugins::{registry, wat as tpl};

    let (mut app, _) = app();
    let jobs = holding_jobs(&mut app);
    app.run("ui.savePdfDialog", json!({"path": "/tmp/out.pdf"})).unwrap();
    set_field(&app, "section", json!("summary"));
    // How many checks the next frame starts. The frame after they end takes their result.
    let mut started = || {
        pump(&mut app);
        let count = jobs.count();
        jobs.run_all();
        pump(&mut app);
        count
    };
    assert_eq!([started(), started()], [1, 0], "the result is kept");

    let id = "test.ui.summary.plugins";
    let effect = tpl::module(&tpl::manifest(id, "effect", "{}"), tpl::ECHO, "", 1);
    registry::install_bytes(&wat::parse_str(effect).unwrap()).unwrap();
    assert_eq!([started(), started()], [1, 0], "a plug-in was installed");
    assert!(registry::remove(id));
    assert_eq!([started(), started()], [1, 0], "the plug-in was removed");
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

/// The fields and the Summary of the dialog that `command` opens with `params`. The dialog is closed again.
fn opened_with(app: &mut VectorcraftApp, command: &str, params: Value) -> (Value, String) {
    app.run(command, params).unwrap();
    let shown = (fields(app), summary(app));
    cancel(app);
    assert!(!is_open(app), "{command} closes");
    shown
}

/// A preset named in another case, with spaces around it, or as `default` opens Save PDF and the preset editor as its
/// listed name does: it is the chosen preset, and the Summary compares with it. A name that no preset has opens no dialog.
#[test]
fn a_preset_named_in_another_case_is_the_chosen_one() {
    let (mut app, _) = app();
    app.run("pdf.preset.save", json!({"name": "Mine", "thumbnails": true})).unwrap();
    let default = vectorcraft_pdf::default_preset_name(APP);
    let cases = [("Mine", ["mine", "  MINE "]), ("Press Quality", ["press quality", "Press QUALITY "]), (default.as_str(), ["default", " Default"])];
    for command in ["ui.savePdfDialog", "ui.pdfPresetDialog"] {
        for (listed, others) in cases {
            let expected = opened_with(&mut app, command, json!({"preset": listed}));
            assert_eq!(expected.0["preset"], listed, "{command}");
            for other in others {
                assert_eq!(opened_with(&mut app, command, json!({"preset": other})), expected, "{command} {other:?}");
            }
        }
        assert_eq!(opened_with(&mut app, command, json!({})).0["preset"], default, "{command} without a preset");
        for unknown in ["Mine 2", "mi ne", ""] {
            let e = app.run(command, json!({"preset": unknown})).unwrap_err();
            assert!(e.contains(&format!("unknown PDF preset `{unknown}`")), "{command} {unknown:?}: {e}");
            assert!(!is_open(&app), "{command} {unknown:?} opens no dialog");
        }
    }
}

/// `ui.dialogReset` names the chosen preset when it was deleted or renamed while the dialog is open, before the dialog's
/// next frame and after it. Every field and the password stay as they are.
#[test]
fn reset_names_a_chosen_preset_that_is_gone() {
    let gone = [("pdf.preset.delete", json!({"name": "Mine"})), ("pdf.preset.save", json!({"name": "Mine", "newName": "Yours"}))];
    for open in ["ui.savePdfDialog", "ui.pdfPresetDialog"] {
        for (command, params) in &gone {
            for frame in [false, true] {
                let case = format!("{open}, {command}, a frame between: {frame}");
                let (mut app, _) = app();
                app.run("pdf.preset.save", json!({"name": "Mine", "thumbnails": true})).unwrap();
                app.run(open, json!({"preset": "mine"})).unwrap();
                set_field(&app, "thumbnails", json!(false));
                set_field(&app, "security.openPassword", json!("open"));
                app.run(command, params.clone()).unwrap();
                if frame {
                    pump(&mut app);
                }
                let before = fields(&app);
                let error = app.run("ui.dialogReset", json!({})).unwrap_err();
                assert_eq!(error, "no saved PDF preset named `Mine`", "{case}");
                assert_eq!(fields(&app), before, "{case}");
                assert_eq!(with_pdf(&app, |d| d.settings().security.open_password.clone()), "open", "{case}");
            }
        }
    }
}

/// `ui.dialogReset` resets the Custom… dialog over Save PDF, also after the preset that Save PDF has chosen was deleted.
#[test]
fn reset_over_save_pdf_works_without_its_preset() {
    let (mut app, _) = app();
    app.run("pdf.preset.save", json!({"name": "Mine", "compatibility": "1.3"})).unwrap();
    open_advanced(&mut app, json!({"preset": "Mine"}));
    let custom = open_custom(&mut app);
    let opened = fields_of(&app, custom);
    app.run("pdf.preset.delete", json!({"name": "Mine"})).unwrap();
    set_at(&app, custom, "balance", json!(10)).unwrap();
    assert_ne!(fields_of(&app, custom), opened, "the option changes");
    let shown = app.run("ui.dialogReset", json!({})).unwrap();
    assert_eq!(shown["id"], custom.value().to_string());
    assert_eq!(fields_of(&app, custom), opened, "Reset puts the option back");
}

/// Save PDF on the saved preset `Mine`, which `pdf.preset.save` makes with the params `mine`.
fn panel_on_mine(mine: Value) -> Panel {
    let (app, _) = app();
    let mut panel = Panel::new(app, crate::tests::picks::dialogs);
    panel.room(egui::vec2(1100.0, 1000.0));
    panel.app().run("pdf.preset.save", mine).unwrap();
    panel.app().run("ui.savePdfDialog", json!({"preset": "Mine"})).unwrap();
    panel.frame();
    panel
}

/// Opens the name prompt of New…, or of Rename… in the menu of the Preset field, and types `name` in it.
fn type_preset_name(panel: &mut Panel, rename: bool, name: &str) {
    if rename {
        panel.prompt_preset_name("Preset");
    } else {
        panel.click("New…");
    }
    panel.key(egui::Key::A, egui::Modifiers::COMMAND);
    panel.type_text(name);
}

/// The menu of the Preset field renames and deletes the chosen saved preset. A renamed preset keeps its description and
/// options and stays the chosen one. After the preset is deleted, `ui.dialogReset` has no preset to go back to.
#[test]
fn the_preset_field_renames_and_deletes_a_saved_preset() {
    for rename in [true, false] {
        let mut panel = panel_on_mine(json!({"name": "Mine", "description": "For the site", "thumbnails": true}));
        if rename {
            type_preset_name(&mut panel, true, "Proofs");
            panel.key(egui::Key::Enter, egui::Modifiers::NONE);
        } else {
            panel.secondary_click_role("Preset", craft::ui::contract::Role::COMBO_BOX);
            panel.click_menu_item("Delete");
        }
        panel.frame();
        let mut app = panel.app();
        let saved = app.session.prefs.pdf_presets.iter();
        let saved: Vec<_> = saved.map(|p| (p.name.clone(), p.description.clone(), p.settings.thumbnails)).collect();
        if rename {
            assert_eq!(saved, [("Proofs".to_owned(), "For the site".to_owned(), true)]);
            assert_eq!(fget(&app, "preset"), "Proofs", "the renamed preset stays the chosen one");
            continue;
        }
        assert!(saved.is_empty(), "{saved:?}");
        assert_eq!(fget(&app, "preset"), Value::Null, "no preset is chosen");
        let before = fields(&app);
        assert_eq!(app.run("ui.dialogReset", json!({})).unwrap_err(), "no PDF preset is chosen");
        assert_eq!(fields(&app), before);
    }
}

/// `pdf.preset.save` refuses to rename a preset when another one got the new name after the prompt opened, and to save a
/// new preset with an option out of range. The dialog then has the preset, the changed options and the password from
/// before, also an option that is off.
#[test]
fn a_refused_preset_name_keeps_the_chosen_preset() {
    for rename in [true, false] {
        let mut panel = panel_on_mine(json!({"name": "Mine", "marks": {"trim": true}}));
        type_preset_name(&mut panel, rename, "Proofs");
        set_field(&panel.app(), "thumbnails", json!(true));
        set_field(&panel.app(), "compatibility", json!("1.3"));
        set_field(&panel.app(), "flattenerPreset", json!("Low Resolution"));
        set_field(&panel.app(), "compatibility", json!("1.4"));
        set_field(&panel.app(), "security.openPassword", json!("open"));
        if !rename {
            set_field(&panel.app(), "marks.offset", json!(100));
        }
        panel.frame();
        let before = fields(&panel.app());
        assert_eq!(before["flattenerPreset"], "Low Resolution", "off from PDF 1.4 on");
        if rename {
            // The dialog gets the new list of presets with the next frame, after the prompt took the name.
            panel.app().run("pdf.preset.save", json!({"name": "Proofs"})).unwrap();
        }
        panel.key(egui::Key::Enter, egui::Modifiers::NONE);
        panel.frame();
        let app = panel.app();
        let (refusal, kept) = if rename { ("a preset named `Proofs` exists", "Mine, Proofs") } else { ("marks.offset", "Mine") };
        assert!(app.ui.status.contains(refusal), "rename: {rename}: {}", app.ui.status);
        let saved: Vec<_> = app.session.prefs.pdf_presets.iter().map(|preset| preset.name.as_str()).collect();
        assert_eq!(saved.join(", "), kept, "rename: {rename}");
        assert_eq!(fields(&app), before, "rename: {rename}");
        assert_eq!(with_pdf(&app, |d| d.settings().security.open_password.clone()), "open", "rename: {rename}");
    }
}

/// A preset that was deleted after its name prompt opened gets no new name, before the dialog has the list without it and
/// after that. Enter in the open prompt is refused. The dialog then has the deleted preset as its chosen one, and
/// `ui.dialogReset` names it.
#[test]
fn a_refused_rename_of_a_deleted_preset_keeps_its_name() {
    const GONE: &str = "no saved PDF preset named `Mine`";
    for listed in [true, false] {
        let mut panel = panel_on_mine(json!({"name": "Mine", "thumbnails": true}));
        let before = fields(&panel.app());
        type_preset_name(&mut panel, true, "Proofs");
        panel.app().run("pdf.preset.delete", json!({"name": "Mine"})).unwrap();
        if !listed {
            // The dialog gets the new list at the end of the first frame and draws it in the second one.
            panel.frame();
            panel.frame();
        }
        // The prompt may close by itself once the list has no such preset.
        let prompted = panel.shows("Name");
        assert!(prompted || !listed, "the prompt is open while the dialog lists the preset");
        if prompted {
            panel.key(egui::Key::Enter, egui::Modifiers::NONE);
            panel.frame();
        }
        let mut app = panel.app();
        assert_eq!(app.ui.status.contains(GONE), prompted, "listed: {listed}: {}", app.ui.status);
        assert!(app.session.prefs.pdf_presets.is_empty(), "listed: {listed}");
        assert_eq!(app.run("ui.dialogReset", json!({})).unwrap_err(), GONE, "listed: {listed}");
        assert_eq!(fields(&app), before, "listed: {listed}");
    }
}

/// Delete in the menu of the Preset field is refused for a preset that was deleted after the menu opened. No preset is
/// chosen then, and the options stay.
#[test]
fn a_refused_delete_of_a_deleted_preset_chooses_none() {
    let mut panel = panel_on_mine(json!({"name": "Mine", "thumbnails": true}));
    let mut expected = fields(&panel.app());
    expected["preset"] = Value::Null;
    panel.secondary_click_role("Preset", craft::ui::contract::Role::COMBO_BOX);
    let item = craft::ui::contract::Role::MENU_ITEM;
    for _ in ["Rename…", "Delete"] {
        if !panel.focused_role("Delete", item) {
            panel.key(egui::Key::ArrowDown, egui::Modifiers::NONE);
        }
    }
    assert!(panel.focused_role("Delete", item), "the arrow keys reach Delete");
    panel.app().run("pdf.preset.delete", json!({"name": "Mine"})).unwrap();
    // The dialog gets the list without the preset at the end of the frame with the key, so the menu still has it. A
    // click takes two frames, and the menu has no such preset in the second one.
    panel.key(egui::Key::Enter, egui::Modifiers::NONE);
    panel.frame();
    let mut app = panel.app();
    assert!(app.ui.status.contains("no saved PDF preset named `Mine`"), "{}", app.ui.status);
    assert_eq!(fields(&app), expected);
    assert_eq!(app.run("ui.dialogReset", json!({})).unwrap_err(), "no PDF preset is chosen");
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
    let ctx = app.ui_ctx().clone().unwrap();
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
        let ctx = app.ui_ctx().clone().expect("a UI context");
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
    let ctx = app.ui_ctx().clone().unwrap();
    let ui = crate::control::inspect(&app, &ctx);
    let key = ui["dialogs"].as_array().and_then(|d| d.last()).and_then(|d| d["key"].as_str()).expect("a dialog with a key");
    assert_eq!(key, PDF_KEY);
    assert!(doc.contains(&format!("dialog `{key}`")), "{COMMAND} opens `{key}`, which its params text does not name");
}
