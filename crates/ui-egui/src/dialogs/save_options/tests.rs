use std::cell::RefCell;
use std::rc::Rc;

use vectorcraft_engine::Session;

use craft::host::PickRequest;
use craft::ui::dialog::DialogHost;

use super::super::tests_export::{answer_saves, save_panel};
use super::*;
use crate::Services;
use crate::tests_folder::Folder;

include!("../../tests/support/dialogs/save_options/tests.rs");

/// A browser app: saves are downloads.
fn web() -> (VectorcraftApp, Written) {
    let written = Written::default();
    let w = written.clone();
    let services = Services {
        download: Some(Box::new(move |name: &str, b: &[u8]| {
            w.borrow_mut().push((name.to_string(), b.to_vec()));
            Ok(())
        })),
        ..Default::default()
    };
    (with_art(services), written)
}

fn keys(f: &Format, legacy: bool) -> Vec<String> {
    let menus = Arc::new(Menus::default());
    params(f, &menus, legacy).iter().map(|p| p.key.clone()).collect()
}

/// Save As routes by format, and each format shows the rows its encoder reads.
#[test]
fn a_formats_rows_and_routing() {
    let (mut app, written, picks) = desktop("art.svg");
    assert_eq!((save_as(&mut app, "file.saveAs").as_deref(), dialog(&mut app).text("path")), (Some("svgOptions"), Some("art.svg")));
    // The save panel offers every save format, the document's own first.
    let labels: Vec<String> = picks.borrow()[0].filters.iter().map(|f| f.name.clone()).collect();
    assert_eq!(labels, ["VectorCraft", "VectorCraft Template", "PDF", "SVG", "SVG Compressed", "PDF-compatible .ai", "EPS"]);
    assert_eq!(picks.borrow()[0].file_name.as_deref(), Some("Untitled-1.vectorcraft"));
    assert!(written.borrow().is_empty(), "nothing is written before OK");
    // The Font menu holds its entries' ids.
    set(&mut app, "outlineText", json!("true"));
    assert!(ok(&mut app));
    assert_eq!(open_dialogs(&mut app), 0);
    let (path, bytes) = written.borrow()[0].clone();
    assert_eq!(path, "art.svg");
    assert!(bytes.starts_with(b"<?xml"));
    let st = app.session.active().unwrap();
    assert_eq!((st.path.as_deref(), st.format, st.is_dirty()), (Some("art.svg"), "svg", false));
    assert_eq!((&st.save_options["outlineText"], &st.save_options["styling"]), (&json!(true), &json!("css")), "the SVG Options are remembered");
    // Save writes it back as SVG, with the same options and no questions.
    app.run("shape.ellipse", json!({"x": 50, "y": 10, "width": 20, "height": 20})).unwrap();
    app.run("file.save", json!({})).unwrap();
    assert!(open_dialogs(&mut app) == 0 && picks.borrow().len() == 1);
    assert!(written.borrow()[1].1.starts_with(b"<?xml"));
    // The rows each format shows: what must be there, and what stays an agent's option.
    let rows: [(&str, bool, &[&str], &[&str]); 6] = [
        ("ai", false, &["aiVersion", "separateArtboards"], &["precision"]),
        ("ai", true, &["aiVersion", "transparentImages", "hiddenObjects", "outlineText"], &["editingData"]),
        ("ait", false, &["pdfCompatible"], &["aiVersion"]),
        ("vectorcraft", false, &["version", "compress"], &["precision"]),
        ("template", false, &["version", "compress"], &["precision"]),
        ("eps", false, &["useArtboards", "all", "range", "previewFormat", "level"], &["selectedOnly", "precision"]),
    ];
    for (id, legacy, wanted, absent) in rows {
        let names = keys(fileio::format(id).unwrap(), legacy);
        for key in wanted {
            assert!(names.iter().any(|n| n == key), "{id}: {key} in {names:?}");
        }
        for key in absent {
            assert!(!names.iter().any(|n| n == key), "{id}: no {key} in {names:?}");
        }
    }
    // EPS alone gains Use Artboards.
    for id in SAVE_FORMATS.iter().chain(TEMPLATE_FORMATS).filter(|id| **id != "eps") {
        let f = fileio::format(id).unwrap();
        assert!(!shown(f).any(|o| o.name == "useArtboards") && board_switch(f) != Some("useArtboards"), "{id}");
    }
}

#[test]
fn legacy_ai_saves_the_artboards_checked_in_its_picker() {
    let (mut app, written, _) = desktop("art.ai");
    for (i, name) in ["Back", "Side", "Top"].iter().enumerate() {
        let x = 200.0 * (i + 1) as f64;
        app.run("artboard.new", json!({"x": x, "y": 0, "width": 100, "height": 80 + 20 * i, "name": name})).unwrap();
        app.run("shape.ellipse", json!({"x": x + 10.0, "y": 10, "width": 40, "height": 40})).unwrap();
    }
    save_as(&mut app, "file.saveAs");
    set(&mut app, "aiVersion", json!("7"));
    frame(&mut app);
    assert_eq!(boards_in(&dialog(&mut app)), Some(vec![true; 4]), "every artboard to start with");
    // Clearing them all keeps the dialog open: OK is greyed out.
    set(&mut app, "boards", json!([false, false, false, false]));
    frame(&mut app);
    assert!(!ok(&mut app), "OK is greyed out");
    assert!(open_dialogs(&mut app) == 1 && written.borrow().is_empty());
    set(&mut app, "boards", json!([true, false, true, false]));
    frame(&mut app);
    assert!(ok(&mut app));
    assert_eq!(open_dialogs(&mut app), 0);
    let names: Vec<String> = written.borrow().iter().map(|(p, _)| p.clone()).collect();
    assert_eq!(names, ["art-Artboard-1.ai", "art-Side.ai"]);
    let doc = app.session.active().unwrap().doc.clone();
    assert_eq!(
        board_files(Some(&doc), "art.ai", &[true, false, true, false]),
        [Some("art-Artboard-1.ai".into()), None, Some("art-Side.ai".into()), None]
    );
    assert_eq!(board_files(Some(&doc), "art.ai", &[false, true, false, false]), [None, Some("art.ai".into()), None, None], "one: the file itself");
    // Save As again starts from the artboards saved.
    assert_eq!(app.session.active().unwrap().save_options["range"], json!("1, 3"));
    save_as(&mut app, "file.saveAs");
    frame(&mut app);
    assert_eq!(boards_in(&dialog(&mut app)), Some(vec![true, false, true, false]));
}

/// An artboard's picture in the picker that lacks a CMYK image, for want of memory for its inks, is made again while the
/// dialog shows it, and stays once it has the image.
#[test]
fn a_picture_in_the_legacy_ai_picker_without_an_image_is_made_again() {
    use vectorcraft_doc::cmyk::with_image_room;

    // A plug-in that another test installs or removes would make the picture again.
    let _steady = vectorcraft_plugins::steady::steady_plugins();
    let (mut app, _, _) = desktop("art.ai");
    // The canvas draws on this thread, whose memory the test holds.
    app.canvas.worker_started = true;
    app.run("artboard.new", json!({"x": 200, "y": 0, "width": 100, "height": 80, "name": "Side"})).unwrap();
    crate::testing::add_cmyk_photo(&mut app, [0, 167, 31, 71]);
    // The pictures of artboards that the frames of this hour upload. One that took long to make is made again after a
    // longer wait.
    let pictures = |app: &mut VectorcraftApp, hour: u32| {
        let thumbs = app.canvas.artboard_thumbs.as_ref().and_then(|(_, thumbs)| thumbs.first().cloned().flatten());
        let size = thumbs.expect("the picker has its pictures").1.size();
        let ctx = app.ui_ctx().clone().unwrap();
        let mut pictures = vec![];
        for _ in 0..4 {
            let raw = egui::RawInput { time: Some(f64::from(hour) * 3600.0), ..Default::default() };
            let mut out = crate::testing::part_frame_uploads(app, &ctx, raw, |app, ui| app.ui(ui));
            pictures.extend(out.textures_delta.set.values().flatten().map(|delta| {
                let egui::ImageData::Color(image) = &delta.image;
                image.clone()
            }));
            out.textures_delta.clear();
        }
        pictures.retain(|picture| picture.size == size);
        pictures
    };
    let without = with_image_room(1, || {
        save_as(&mut app, "file.saveAs");
        set(&mut app, "aiVersion", json!("7"));
        frame(&mut app);
        let again = pictures(&mut app, 1);
        assert_eq!(again.len(), 1, "the one that lacks the image is made again");
        assert_eq!(pictures(&mut app, 1).len(), 0, "and is kept");
        again
    });
    let with = pictures(&mut app, 2);
    assert_eq!(with.len(), 1, "it is made again");
    assert_ne!(with, without, "with the image");
    assert_eq!(pictures(&mut app, 3).len(), 0, "which stays");
}

#[test]
fn save_as_template_writes_ait_when_it_is_picked() {
    let (mut app, written, _) = desktop("flyer.ait");
    let folder = Folder::adopt(vectorcraft_testkit::temp_dir("save-template-ait"));
    app.session.prefs.templates_folder = folder.to_string_lossy().into_owned();
    save_as(&mut app, "file.saveAsTemplate");
    assert_eq!(open_dialogs(&mut app), 0, "a template asks no options");
    let (path, bytes) = written.borrow()[0].clone();
    assert_eq!(path, "flyer.ait", "the picked name is kept");
    assert!(bytes.starts_with(b"%PDF") && vectorcraft_pdf::editing(&bytes).is_some(), "a PDF carrying the document");
    assert!(app.session.active().unwrap().path.is_none() && app.session.active().unwrap().is_dirty());
    // The web's dialog picks the format: .vctemplate first, .ait beside it.
    let (mut app, written) = web();
    save_as(&mut app, "file.saveAsTemplate");
    let d = dialog(&mut app);
    assert_eq!(d.text("format"), Some("template"));
    assert_eq!(heading(true, "file.saveAsTemplate", false, "template"), "Save as Template");
    frame(&mut app);
    set(&mut app, "format", json!("ait"));
    frame(&mut app);
    let d = dialog(&mut app);
    assert_eq!((d.text("path"), flag(&d, "pdfCompatible")), (Some("Untitled-1 template.ait"), Some(true)));
    assert!(ok(&mut app));
    let (name, bytes) = written.borrow()[0].clone();
    assert_eq!(name, "Untitled-1 template.ait");
    assert!(bytes.starts_with(b"%PDF"));
}

/// The native Preview checkbox starts on and its choice reaches the file.
#[test]
fn the_native_preview_checkbox_decides_the_embedded_preview() {
    let (mut app, written) = web();
    for (i, on) in [false, true].into_iter().enumerate() {
        save_as(&mut app, "file.saveCopy");
        assert_eq!(flag(&dialog(&mut app), "preview"), Some(true), "a copy starts from the document's own choice");
        set(&mut app, "preview", json!(on));
        assert!(ok(&mut app), "saved: {}", app.ui.status);
        let bytes = written.borrow()[i].1.clone();
        assert_eq!(vectorcraft_format::preview(&bytes).is_some(), on, "preview {on}");
    }
}

/// Picking another format on the web removes the old format's options and brings the new one's.
#[test]
fn web_save_as_names_the_file_and_picks_the_format() {
    let (mut app, written) = web();
    save_as(&mut app, "file.saveAs");
    let d = dialog(&mut app);
    assert_eq!((d.text("path"), d.text("format")), (Some("Untitled-1.vectorcraft"), Some("vectorcraft")));
    assert_eq!(heading(true, "file.saveAs", false, "vectorcraft"), "Save As");
    assert!(d.contains("version"));
    frame(&mut app);
    set(&mut app, "format", json!("pdf"));
    frame(&mut app);
    let d = dialog(&mut app);
    assert_eq!((d.text("path"), d.text("format")), (Some("Untitled-1.pdf"), Some("pdf")));
    assert!(!d.contains("version"), "the old format's options are gone");
    assert_eq!(shown(fileio::format("pdf").unwrap()).count(), 0, "PDF options have their own dialog");
    // OK goes on to the Save PDF dialog, whose OK saves.
    assert!(ok(&mut app));
    assert!(written.borrow().is_empty());
    assert_eq!(host(&app, |h| h.open_dialogs().last().and_then(|d| d.key.clone())).as_deref(), Some("pdf-export"));
    let job = app.save_pdf.as_ref().and_then(|o| o.job.as_ref()).and_then(|j| j.path.clone());
    assert_eq!(job.as_deref(), Some("Untitled-1.pdf"), "Save PDF writes under the name Save As gave");
    assert!(ok(&mut app));
    let (name, bytes) = written.borrow()[0].clone();
    assert_eq!(name, "Untitled-1.pdf");
    assert!(bytes.starts_with(b"%PDF"));
    assert_eq!(app.session.active().unwrap().format, "pdf");
    // A blank name isn't saved.
    save_as(&mut app, "file.saveCopy");
    set(&mut app, "path", json!(" "));
    assert!(!ok(&mut app) || open_dialogs(&mut app) == 1);
}

#[test]
fn a_suggested_legacy_save_checks_the_artboard_filenames_before_writing() {
    for (taken, long, typed) in [(true, false, false), (false, true, false), (false, false, false), (true, false, true)] {
        let (mut app, written, page) = hosted(true);
        suggesting_figure_2(&mut app, &page);
        let board = if long { "é".repeat(245) } else { "Back".into() };
        app.run("artboard.new", json!({"x": 200, "y": 0, "width": 100, "height": 80, "name": board})).unwrap();
        if taken {
            let owner = app.session.documents()[0].uid;
            let name = if typed { "chosen-Back.ai" } else { "figure-2-Back.ai" };
            app.session.document_mut(owner).unwrap().path = Some(format!("drafts/{name}"));
        }
        set(&mut app, "format", json!("ai"));
        frame(&mut app);
        set(&mut app, "aiVersion", json!("7"));
        if typed {
            set(&mut app, "path", json!("chosen.ai"));
        }
        ok(&mut app);
        if (taken || long) && !typed {
            assert!(written.borrow().is_empty(), "the entire save must stop before writing its first file");
            assert!(app.session.active().unwrap().is_dirty());
            let reason = if long { "is too long" } else { "figure-2-Back.ai” is already in use" };
            assert!(app.ui.status.contains(reason), "{}", app.ui.status);
        } else {
            let names: Vec<_> = written.borrow().iter().map(|(name, _)| name.clone()).collect();
            let stem = if typed { "chosen" } else { "figure-2" };
            assert_eq!(names.len(), 2);
            assert!(names.contains(&format!("{stem}-Back.ai")), "{names:?}");
        }
    }
}

#[test]
fn a_browser_download_accepts_a_companion_name_longer_than_the_host_limit() {
    let (mut app, written) = web();
    // A standalone page can also open files through the scripting API.
    app.services.page_inbox = Some(crate::services::Inbox::default());
    let st = app.session.doc_mut().unwrap();
    st.path = Some("figure.vectorcraft".into());
    st.format = "vectorcraft";
    let board = "é".repeat(245);
    app.run("artboard.new", json!({"x": 200, "y": 0, "width": 100, "height": 80, "name": board})).unwrap();
    let params = json!({"options": {"separateArtboards": true}});
    let companion = format!("figure-{board}.vectorcraft");
    app.run("file.save", params).unwrap();
    assert!(written.borrow().iter().any(|(name, _)| name == &companion));
}

/// Every option the save options dialog shows, in every format it serves, has a written label, so
/// none is shown as its name split into words.
#[test]
// test-lint: allow census an option without a written label is the fault this looks for, in every format
// test-lint: allow only-weak a missing label is the fault this looks for
fn save_options_have_written_labels() {
    for id in SAVE_FORMATS.iter().chain(TEMPLATE_FORMATS) {
        let f = fileio::format(id).unwrap();
        for o in shown(f) {
            assert!(written_label(o).is_some(), "{id}: {} has no written label", o.name);
        }
    }
}

/// A pick from an EPS menu saves the option's value: the id, the level as a number, a saved
/// flattener preset by its name. The file is written with them.
#[test]
fn picking_eps_menu_items_saves_their_values() {
    let (mut app, written, _) = desktop("art.eps");
    app.session.prefs.flattener_presets.push(vectorcraft_engine::cmd::FlattenerPreset {
        name: "Mine".into(),
        options: vectorcraft_engine::cmd::FlattenOptions::preset("low").unwrap(),
    });
    save_as(&mut app, "file.saveAs");
    // The built-in presets come first, by id; a saved one follows by name.
    let f = fileio::format("eps").unwrap();
    let o = f.options.iter().find(|o| o.name == "flattenerPreset").unwrap();
    let c = choices(&app, f, o).unwrap();
    assert_eq!(c.values, [json!("high"), json!("medium"), json!("low"), json!("Mine")]);
    assert_eq!(c.builtins, 3);
    for (name, pick, value) in [
        ("previewFormat", "none", json!("none")),
        ("overprints", "discard", json!("discard")),
        ("flattenerPreset", "Mine", json!("Mine")),
        ("level", "2", json!(2)),
    ] {
        set(&mut app, name, json!(pick));
        assert_eq!(dialog(&mut app).text(name), Some(pick), "{name}");
        let _ = value;
    }
    assert!(ok(&mut app), "saved: {}", app.ui.status);
    assert_eq!(open_dialogs(&mut app), 0);
    let saved = &app.session.active().unwrap().save_options;
    for (name, value) in [("previewFormat", json!("none")), ("overprints", json!("discard")), ("flattenerPreset", json!("Mine")), ("level", json!(2))]
    {
        assert_eq!(saved[name], value, "{name}");
    }
    let bytes = written.borrow()[0].1.clone();
    let (ps, preview) = vectorcraft_eps::sections(&bytes).unwrap();
    assert!(preview.is_none(), "no preview");
    assert!(String::from_utf8_lossy(ps).contains("%%LanguageLevel: 2"));
}

/// Save As › EPS: Transparent and Opaque apply to the color TIFF preview only.
#[test]
fn eps_save_transparency_follows_the_color_preview() {
    let (mut app, _, _) = desktop("art.eps");
    save_as(&mut app, "file.saveAs");
    let menus = Arc::new(Menus::default());
    let f = fileio::format("eps").unwrap();
    let rows = params(f, &menus, false);
    let row = rows.iter().find(|p| p.key == "transparentPreview").expect("the Transparent row");
    for (preview, enabled) in [("tiffColor", true), ("none", false), ("tiffBw", false)] {
        set(&mut app, "previewFormat", json!(preview));
        assert_eq!(row.enabled(&dialog(&mut app)), enabled, "{preview}");
    }
    let fonts = rows.iter().find(|p| p.key == "embedFonts").expect("the Embed Fonts row");
    assert!(!fonts.enabled(&dialog(&mut app)), "Embed Fonts is fixed on");
    assert_eq!(dialog(&mut app).bool("embedFonts"), Some(true));
}

/// #4931: a native file's Version is a menu of the versions VectorCraft writes, newest first, each
/// named by the releases that read it; a standard canvas starts at version 5. An older version without
/// compression saves plain, whatever Use Compression held.
#[test]
fn native_version_is_a_menu_of_the_versions_vectorcraft_writes() {
    let listed: Vec<u32> = NATIVE_VERSIONS.iter().map(|(n, _)| *n).collect();
    let writable: Vec<u32> = (vectorcraft_format::MIN_VERSION..=vectorcraft_format::VERSION).rev().collect();
    assert_eq!(listed, writable, "every version VectorCraft writes, newest first");
    let (mut app, written, _) = desktop("art.vectorcraft");
    assert_eq!(save_as(&mut app, "file.saveAs").as_deref(), Some(KIND));
    assert_eq!(native_version_of(&dialog(&mut app)), vectorcraft_format::LIVE_STAR_SINCE);
    // Use Compression takes input only while the version can be compressed: set it first.
    set(&mut app, "compress", json!(true));
    set(&mut app, "version", json!("2"));
    assert!(uncompressed(&dialog(&mut app)));
    assert!(ok(&mut app), "saved: {}", app.ui.status);
    assert_eq!(open_dialogs(&mut app), 0);
    let (_, bytes) = written.borrow()[0].clone();
    let head = String::from_utf8_lossy(&bytes[..bytes.len().min(200)]).to_string();
    assert!(head.contains("\"version\": 2") || head.contains("\"version\":2"), "{head}");
}
