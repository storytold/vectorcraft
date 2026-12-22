use std::cell::RefCell;
use std::rc::Rc;

use vectorcraft_engine::Session;

use craft::host::PickRequest;
use craft::ui::dialog::DialogHost;

use super::super::tests_export::{answer_saves, save_panel};
use super::*;
use crate::Services;
use crate::tests_folder::Folder;

type Written = Rc<RefCell<Vec<(String, Vec<u8>)>>>;

/// A desktop app whose save panel answers `picked` and records what it was shown.
fn desktop(picked: &'static str) -> (VectorcraftApp, Written, Rc<RefCell<Vec<PickRequest>>>) {
    let (written, picks) = (Written::default(), Rc::new(RefCell::new(vec![])));
    let (w, p) = (written.clone(), picks.clone());
    let services = Services {
        write: Some(Box::new(move |path: &str, b: &[u8]| {
            w.borrow_mut().push((path.to_string(), b.to_vec()));
            Ok(())
        })),
        ..Default::default()
    };
    let mut app = with_art(services);
    save_panel(&mut app, move |request| {
        p.borrow_mut().push(request.clone());
        Some(picked.to_string())
    });
    (app, written, picks)
}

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

fn with_art(services: Services) -> VectorcraftApp {
    let mut app = crate::testing::windowed(VectorcraftApp::new(Session::new(), services));
    app.run("file.new", json!({"width": 100, "height": 80})).unwrap();
    app.run("shape.rectangle", json!({"x": 10, "y": 10, "width": 30, "height": 20})).unwrap();
    app
}

/// One headless frame: the app's pass, the dialog layer's pump, then the save panels answer.
fn frame(app: &mut VectorcraftApp) {
    let ctx = app.ui_ctx.clone().unwrap();
    let mut out = ctx.run_ui(egui::RawInput::default(), |ui| app.ui(ui));
    out.textures_delta.clear();
    super::super::host::pump(app, &ctx);
    answer_saves(app);
}

/// Runs `f` on the window's dialog host.
fn host<R>(app: &VectorcraftApp, f: impl FnOnce(&mut DialogHost) -> R) -> R {
    app.dialogs().expect("the test app has a window").with(f)
}

fn top(app: &mut VectorcraftApp) -> craft::ui::dialog::DialogId {
    host(app, |h| h.open_dialogs().last().map(|d| d.id)).expect("a dialog is open")
}

/// The open dialog's values.
fn dialog(app: &mut VectorcraftApp) -> DialogFields {
    let id = top(app);
    host(app, |h| h.get_by_id::<HostedParamDialog>(id).map(|d| d.fields().clone())).expect("a parameter dialog")
}

/// Sets a value as a person editing that row would.
fn set(app: &mut VectorcraftApp, key: &str, value: Value) {
    let (ctx, id) = (app.ui_ctx.clone().unwrap(), top(app));
    host(app, |h| h.set_json_field(&ctx, id, key, value)).unwrap_or_else(|e| panic!("{key}: {e}"));
}

/// Presses OK; whether the dialog took it.
fn ok(app: &mut VectorcraftApp) -> bool {
    let (ctx, id) = (app.ui_ctx.clone().unwrap(), top(app));
    let took = host(app, |h| h.confirm_by_id(&ctx, id));
    frame(app);
    frame(app);
    // A held OK reports `false` at the press; the app's answer then closes the dialog.
    took || host(app, |h| h.open_dialogs().iter().all(|d| d.id != id))
}

/// Runs the save command `cmd`: its save panel answers in the next frame, and the key of the dialog that follows.
fn save_as(app: &mut VectorcraftApp, cmd: &str) -> Option<String> {
    app.run(cmd, json!({})).unwrap();
    frame(app);
    host(app, |h| h.open_dialogs().last().and_then(|d| d.key.clone()))
}

fn open_dialogs(app: &mut VectorcraftApp) -> usize {
    host(app, |h| h.open_dialogs().len())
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
fn save_as_ai_version_7_writes_a_file_per_artboard() {
    let (mut app, written, _) = desktop("art.ai");
    app.run("artboard.new", json!({"x": 200, "y": 0, "width": 100, "height": 80, "name": "Back"})).unwrap();
    assert_eq!(save_as(&mut app, "file.saveAs").as_deref(), Some(KIND));
    let d = dialog(&mut app);
    assert_eq!((d.text("aiVersion"), d.text("transparentImages"), d.text("hiddenObjects")), (Some("pdf"), Some("flatten"), Some("layer")));
    assert_eq!(d.bool("outlineText"), Some(false));
    frame(&mut app);
    set(&mut app, "aiVersion", json!("7"));
    set(&mut app, "transparentImages", json!("omit"));
    set(&mut app, "hiddenObjects", json!("visible"));
    set(&mut app, "outlineText", json!("true"));
    frame(&mut app);
    assert!(ok(&mut app));
    assert_eq!(open_dialogs(&mut app), 0);
    let names: Vec<String> = written.borrow().iter().map(|(p, _)| p.clone()).collect();
    assert_eq!(names, ["art-Artboard-1.ai", "art-Back.ai"]);
    assert!(written.borrow().iter().all(|(_, b)| b.starts_with(b"%!PS")));
    let st = app.session.active().unwrap();
    assert_eq!((st.format, st.save_options["aiVersion"].clone()), ("ai", json!("7")), "Save remembers the version");
    assert_eq!(st.save_options["transparentImages"], json!("omit"));
    assert_eq!((st.save_options["hiddenObjects"].clone(), st.save_options["outlineText"].clone()), (json!("visible"), json!(true)));
}

/// Save Options sends a `.ai` save only the options its version reads, so a person's save gets no
/// note about an option the file doesn't read, and the other version's choices stay as the last
/// save left them.
#[test]
fn ai_save_options_send_only_the_options_the_version_reads() {
    let (mut app, _, _) = desktop("art.ai");
    for (round, legacy) in [true, false, true].into_iter().enumerate() {
        assert_eq!(save_as(&mut app, "file.saveAs").as_deref(), Some(KIND));
        frame(&mut app);
        match round {
            1 => assert_eq!(dialog(&mut app).text("aiVersion"), Some("7"), "the legacy choice is shown as last saved"),
            2 => assert_eq!(dialog(&mut app).bool("editingData"), Some(false), "the PDF-compatible choice is shown as last saved"),
            _ => {}
        }
        set(&mut app, "aiVersion", json!(if legacy { "7" } else { "pdf" }));
        if legacy {
            set(&mut app, "outlineText", json!("true"));
        } else {
            set(&mut app, "editingData", json!(false));
        }
        assert!(ok(&mut app), "round {round}");
        assert!(!app.ui.status.contains("was not used"), "round {round}: {}", app.ui.status);
    }
    let st = app.session.active().unwrap();
    assert_eq!((st.save_options["outlineText"].clone(), st.save_options["editingData"].clone()), (json!(true), json!(false)));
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

/// The legacy picker's note, grid name and count are announced. The count follows the checks and
/// the grid name follows the interface language.
#[test]
fn legacy_ai_announces_its_note_grid_name_and_artboard_count() {
    let (mut app, _, _) = desktop("art.ai");
    app.run("artboard.new", json!({"x": 200, "y": 0, "width": 100, "height": 80})).unwrap();
    save_as(&mut app, "file.saveAs");
    set(&mut app, "aiVersion", json!("7"));
    let labels = |app: &mut VectorcraftApp, role: Option<egui::accesskit::Role>| -> Vec<String> {
        frame(app);
        let ctx = app.ui_ctx.clone().unwrap();
        let out = crate::testing::app_frame(app, &ctx, egui::RawInput::default());
        let nodes = out.platform_output.accesskit_update.map(|u| u.nodes).unwrap_or_default();
        nodes.iter().filter(|(_, node)| role.is_none_or(|role| node.role() == role)).filter_map(|(_, node)| node.label()).map(str::to_owned).collect()
    };
    let shown = labels(&mut app, None);
    assert!(shown.iter().any(|l| l.starts_with("A legacy .ai file holds one artboard")), "{shown:?}");
    assert!(shown.iter().any(|l| l == "2 of 2 artboards"), "{shown:?}");
    set(&mut app, "boards", json!([true, false]));
    let shown = labels(&mut app, None);
    assert!(shown.iter().any(|l| l == "1 of 2 artboards") && !shown.iter().any(|l| l == "2 of 2 artboards"), "{shown:?}");

    app.session.prefs.interface_language = "fr".into();
    let shown = labels(&mut app, Some(egui::accesskit::Role::ListBox));
    assert!(shown.iter().any(|label| label == "Plans de travail"), "{shown:?}");
}

#[test]
fn save_a_copy_and_template_suggest_their_names() {
    let (mut app, written, picks) = desktop("copy.vectorcraft");
    let folder = Folder::adopt(vectorcraft_testkit::temp_dir("save-template-dialog"));
    app.session.prefs.templates_folder = folder.to_string_lossy().into_owned();
    save_as(&mut app, "file.saveCopy");
    assert_eq!(picks.borrow()[0].file_name.as_deref(), Some("Untitled-1 copy.vectorcraft"));
    assert_eq!(open_dialogs(&mut app), 0, "the native format has no options");
    assert!(vectorcraft_format::sniff(&written.borrow()[0].1));
    assert!(vectorcraft_format::pdf_content(&written.borrow()[0].1).is_some());
    assert!(app.session.active().unwrap().path.is_none() && app.session.active().unwrap().is_dirty());
    save_as(&mut app, "file.saveAsTemplate");
    let pick = &picks.borrow()[1];
    assert_eq!(pick.file_name.as_deref(), Some("Untitled-1 template.vctemplate"));
    assert_eq!(pick.directory.as_deref(), Some(folder.as_path()));
    let filters =
        PickRequest::save("template").filter("VectorCraft Template", &["vctemplate"]).filter("PDF-compatible .ait template", &["ait"]).filters;
    assert_eq!(pick.filters, filters);
    assert_eq!(written.borrow()[1].0, "copy.vctemplate", "the picked name, its extension replaced with the template's");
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

/// A name typed in the Save as Template panel with a Save As format's extension has it
/// replaced with the template's, as Save As replaces the extension of a format it doesn't write.
#[test]
fn save_as_template_replaces_a_save_formats_extension() {
    let folder = Folder::adopt(vectorcraft_testkit::temp_dir("save-template-ext"));
    for (picked, saved) in [("card.pdf", "card.vctemplate"), ("card.vectorcraft", "card.vctemplate"), ("card.svg", "card.vctemplate")] {
        let (mut app, written, _) = desktop(picked);
        app.session.prefs.templates_folder = folder.to_string_lossy().into_owned();
        save_as(&mut app, "file.saveAsTemplate");
        let (path, bytes) = written.borrow()[0].clone();
        assert_eq!(path, saved, "typed {picked}");
        assert!(vectorcraft_format::load(&bytes).is_ok_and(|d| d.template), "typed {picked}: a native template");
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

/// A browser app embedded in a page that hands it files, with File Handling ›
/// `hostSaveInPlace` set to `save_in_place`.
fn hosted(save_in_place: bool) -> (VectorcraftApp, Written, crate::services::Inbox) {
    let (written, page) = (Written::default(), crate::services::Inbox::default());
    let w = written.clone();
    let services = Services {
        download: Some(Box::new(move |name: &str, b: &[u8]| {
            w.borrow_mut().push((name.to_string(), b.to_vec()));
            Ok(())
        })),
        page_inbox: Some(page.clone()),
        host_bridge: true,
        ..Default::default()
    };
    let mut app = crate::testing::windowed(VectorcraftApp::new(Session::new(), services));
    app.run("prefs.set", json!({"key": "hostSaveInPlace", "value": save_in_place})).unwrap();
    (app, written, page)
}

/// The page hands over `name`, and the app opens it, then draws on it.
fn host_opens(app: &mut VectorcraftApp, page: &crate::services::Inbox, name: &str, bytes: &[u8]) {
    page.lock().unwrap().push((name.to_string(), bytes.to_vec()));
    app.drain_inbox();
    frame(app);
    app.run("shape.ellipse", json!({"x": 50, "y": 10, "width": 20, "height": 20})).unwrap();
}

const HOSTED_SVG: &[u8] = br#"<svg xmlns="http://www.w3.org/2000/svg" width="100" height="80"><rect x="10" y="10" width="30" height="20"/></svg>"#;

/// With `hostSaveInPlace` on, Save sends a file the page opened back under its name (without the
/// folders the page gave) in its own format, without asking; Save As and Save a Copy still ask.
#[test]
fn a_file_the_page_opened_saves_back_under_its_name_with_host_save_in_place_on() {
    let (mut app, written, page) = hosted(true);
    host_opens(&mut app, &page, "drafts/figure.svg", HOSTED_SVG);
    let st = app.session.active().unwrap();
    assert_eq!((st.path.as_deref(), st.format), (Some("figure.svg"), "svg"));
    app.run("file.save", json!({})).unwrap();
    frame(&mut app);
    assert_eq!(open_dialogs(&mut app), 0, "Save asks nothing");
    let (name, bytes) = written.borrow()[0].clone();
    assert_eq!(name, "figure.svg");
    assert!(String::from_utf8_lossy(&bytes).contains("<svg"), "written as SVG");
    assert!(!app.session.active().unwrap().is_dirty());
    for cmd in ["file.saveAs", "file.saveCopy"] {
        save_as(&mut app, cmd);
        assert_eq!(open_dialogs(&mut app), 1, "{cmd} asks");
        assert_eq!(written.borrow().len(), 1, "{cmd} writes nothing before OK");
        let (ctx, id) = (app.ui_ctx.clone().unwrap(), top(&mut app));
        host(&app, |h| h.cancel_by_id(&ctx, id));
        frame(&mut app);
        assert_eq!(open_dialogs(&mut app), 0, "{cmd}: canceled");
    }
    // A file that isn't a document still opens from its bytes (a swatch library, in its panel).
    let documents = app.session.documents().len();
    page.lock().unwrap().push(("Brand.ase".into(), vectorcraft_testkit::ase::sample()));
    app.drain_inbox();
    assert!(!app.ui.status.starts_with("Couldn't open"), "{}", app.ui.status);
    assert_eq!(app.session.documents().len(), documents, "not opened as a document");
}

/// Off (the default), a file the page opened has no file of its own: its first Save asks for a
/// name and a format. On, a file in a format Save does not write asks the same way.
#[test]
fn a_file_the_page_opened_asks_on_save_when_host_save_in_place_is_off_or_cannot_save_it() {
    let plt: &[u8] = b"IN;SP1;PA0,0;PD1016,0;PU;";
    for (on, name, bytes) in [(false, "figure.svg", HOSTED_SVG), (true, "line.plt", plt)] {
        let (mut app, written, page) = hosted(on);
        host_opens(&mut app, &page, name, bytes);
        assert_eq!(app.session.active().unwrap().path, None, "{name}, on {on}");
        app.run("file.save", json!({})).unwrap();
        frame(&mut app);
        assert_eq!(open_dialogs(&mut app), 1, "{name}, on {on}: Save asks");
        assert!(written.borrow().is_empty(), "{name}, on {on}");
    }
}

#[test]
fn hosted_save_messages_distinguish_adopted_files_from_copies_and_in_place_saves() {
    let (mut app, downloads, page) = hosted(false);
    let messages = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
    let sent = messages.clone();
    app.services.document_download = Some(std::sync::Arc::new(move |name, bytes, save_as| {
        sent.lock().unwrap().push((name.to_string(), save_as, bytes.len()));
        Ok(())
    }));
    host_opens(&mut app, &page, "original.svg", HOSTED_SVG);
    assert_eq!(app.session.active().unwrap().path, None);
    assert_eq!(save_as(&mut app, "file.save").as_deref(), Some(KIND));
    assert!(messages.lock().unwrap().is_empty(), "the dialog has not been accepted");
    set(&mut app, "format", json!("svg"));
    frame(&mut app);
    set(&mut app, "path", json!("first.svg"));
    assert!(ok(&mut app));
    assert_eq!(host(&app, |h| h.open_dialogs().last().and_then(|d| d.key.clone())).as_deref(), Some("svgOptions"));
    assert!(ok(&mut app));
    assert_eq!(open_dialogs(&mut app), 0);
    assert_eq!(app.session.active().unwrap().path.as_deref(), Some("first.svg"));
    app.run("file.save", json!({})).unwrap();
    assert_eq!(open_dialogs(&mut app), 0);
    app.run("file.saveAs", json!({"path": "second.svg"})).unwrap();
    frame(&mut app);
    assert_eq!(host(&app, |h| h.open_dialogs().last().and_then(|d| d.key.clone())).as_deref(), Some("svgOptions"));
    assert!(ok(&mut app));
    assert_eq!(open_dialogs(&mut app), 0);
    app.run("file.saveCopy", json!({"path": "copy.svg"})).unwrap();
    frame(&mut app);
    assert_eq!(host(&app, |h| h.open_dialogs().last().and_then(|d| d.key.clone())).as_deref(), Some("svgOptions"));
    assert!(ok(&mut app));
    assert_eq!(open_dialogs(&mut app), 0);
    let sent = messages.lock().unwrap();
    assert_eq!(
        sent.iter().map(|(name, flag, _)| (name.as_str(), *flag)).collect::<Vec<_>>(),
        [("first.svg", true), ("first.svg", false), ("second.svg", true)]
    );
    assert!(sent.iter().all(|(_, _, len)| *len > 0));
    assert!(downloads.borrow().iter().any(|(name, _)| name == "copy.svg"));
    assert_eq!(app.session.active().unwrap().path.as_deref(), Some("second.svg"));
}

/// With `hostSaveInPlace` on, a second copy of a file the page opened while the first is still
/// open opens untitled: its Save asks rather than writing over the first document's file. Names
/// compare as the page receives them, so a folder or surrounding space makes no other name.
#[test]
fn a_second_copy_of_a_file_the_page_opened_asks_on_save() {
    let (mut app, written, page) = hosted(true);
    host_opens(&mut app, &page, " figure.svg ", HOSTED_SVG);
    assert_eq!(app.session.active().unwrap().path.as_deref(), Some("figure.svg"), "kept as the page receives it");
    host_opens(&mut app, &page, "other/figure.svg", HOSTED_SVG);
    let named = app.session.documents().iter().filter(|st| st.path.as_deref() == Some("figure.svg")).count();
    assert_eq!(named, 1, "only the first copy has the file");
    assert_eq!(app.session.active().unwrap().path, None, "the second copy opens untitled");
    app.run("file.save", json!({})).unwrap();
    frame(&mut app);
    assert_eq!(open_dialogs(&mut app), 1, "the second copy's Save asks");
    assert!(written.borrow().is_empty());
}

/// On the web, Save with a null path suggests the first free numbered name when the document
/// shares a file name.
#[test]
fn a_web_save_to_a_name_another_document_saves_under_asks() {
    let (mut app, written, page) = hosted(true);
    host_opens(&mut app, &page, "figure.svg", HOSTED_SVG);
    host_opens(&mut app, &page, "figure-2.svg", HOSTED_SVG);
    host_opens(&mut app, &page, "copy.svg", HOSTED_SVG);
    app.session.doc_mut().unwrap().path = Some("drafts/figure.svg".into());
    assert_eq!(app.run("file.save", json!({"path": null})).unwrap()["pending"], KIND);
    frame(&mut app);
    assert_eq!(open_dialogs(&mut app), 1, "Save asks");
    assert!(written.borrow().is_empty());
    assert_eq!(dialog(&mut app).text("path"), Some("figure-3.svg"), "Save skips both names in use");
    ok(&mut app); // Save As opens SVG Options.
    ok(&mut app);
    let written = written.borrow();
    assert_eq!(written.first().map(|(name, _)| name.as_str()), Some("figure-3.svg"), "OK writes under the suggested name");
}

/// Opens `figure.svg` and a second document whose file name is also `figure.svg` from the page, and
/// starts Save of the second one, which suggests `figure-2.svg`; answers the second one's index.
fn suggesting_figure_2(app: &mut VectorcraftApp, page: &crate::services::Inbox) -> usize {
    host_opens(app, page, "figure.svg", HOSTED_SVG);
    host_opens(app, page, "copy.svg", HOSTED_SVG);
    app.session.doc_mut().unwrap().path = Some("drafts/figure.svg".into());
    let index = app.session.active_index().unwrap();
    assert_eq!(app.run("file.save", json!({})).unwrap()["pending"], KIND);
    frame(app);
    assert_eq!(dialog(app).text("path"), Some("figure-2.svg"));
    index
}

/// The page opens `name`, and the document at `index` becomes the active one again.
fn page_takes(app: &mut VectorcraftApp, page: &crate::services::Inbox, name: &str, index: usize) {
    let bytes = if name.ends_with(".pdf") {
        vectorcraft_testkit::pdf::pdf(&[vectorcraft_testkit::pdf::PdfPage::new(100.0, 80.0, "0 0 10 10 re f")], None)
    } else {
        HOSTED_SVG.to_vec()
    };
    page.lock().unwrap().push((name.into(), bytes));
    app.drain_inbox();
    frame(app);
    assert!(app.session.documents().iter().any(|st| st.path.as_deref() == Some(name)), "the page's file took {name}");
    assert!(app.session.set_active(index));
}

/// The page opens a file under the name Save suggested while the Save As dialog or the SVG Options
/// dialog after it waits: the OK writes nothing and asks again with the next unused name, which
/// the next OK writes.
#[test]
fn a_suggested_name_another_document_takes_before_ok_is_asked_again() {
    for before_svg_options in [true, false] {
        let (mut app, written, page) = hosted(true);
        let index = suggesting_figure_2(&mut app, &page);
        if before_svg_options {
            page_takes(&mut app, &page, "figure-2.svg", index);
        } else {
            ok(&mut app); // Save As opens SVG Options.
            page_takes(&mut app, &page, "figure-2.svg", index);
            assert_eq!(open_dialogs(&mut app), 1, "SVG Options still open");
        }
        ok(&mut app);
        assert!(written.borrow().is_empty(), "before SVG Options {before_svg_options}: nothing written under the taken name");
        assert_eq!(open_dialogs(&mut app), 1, "before SVG Options {before_svg_options}: asked again");
        assert_eq!(dialog(&mut app).text("path"), Some("figure-3.svg"), "before SVG Options {before_svg_options}: asks again");
        ok(&mut app);
        ok(&mut app);
        assert_eq!(written.borrow().first().map(|(name, _)| name.clone()).as_deref(), Some("figure-3.svg"));
    }
}

#[test]
fn a_suggested_name_with_the_same_host_filename_is_checked_again() {
    for path in ["drafts/figure-2.svg", "drafts\\figure-2.svg", "figu\u{7f}re-2.svg"] {
        let (mut app, written, page) = hosted(true);
        let index = suggesting_figure_2(&mut app, &page);
        page_takes(&mut app, &page, "figure-2.svg", index);
        set(&mut app, "path", json!(path));
        ok(&mut app);
        assert!(written.borrow().is_empty(), "{path:?}: nothing written under the taken name");
        assert_eq!(dialog(&mut app).text("path"), Some("figure-3.svg"), "{path:?}: asks for the next name");
    }
}

/// A suggested name whose extension followed a change of format is still the suggestion: it is
/// checked in the new format and the next name keeps that format.
#[test]
fn a_suggested_name_in_another_format_is_checked_again() {
    let (mut app, written, page) = hosted(true);
    let index = suggesting_figure_2(&mut app, &page);
    page_takes(&mut app, &page, "taken.svg", index);
    let taken = app.session.documents().iter().find(|st| st.path.as_deref() == Some("taken.svg")).unwrap().uid;
    app.session.document_mut(taken).unwrap().path = Some("figure-2.vectorcraft".into());
    set(&mut app, "format", json!("vectorcraft"));
    frame(&mut app);
    assert_eq!(dialog(&mut app).text("path"), Some("figure-2.vectorcraft"), "the name follows the format");
    ok(&mut app);
    assert!(written.borrow().is_empty(), "nothing written under the taken name");
    assert_eq!(dialog(&mut app).text("path"), Some("figure-3.vectorcraft"));
}

/// A suggested name at the hosting page's length limit that a longer extension pushes past it is
/// asked about again, with the stem shortened so the whole name fits.
#[test]
fn a_suggested_name_a_longer_extension_pushes_past_the_limit_is_refitted() {
    let (mut app, written, page) = hosted(true);
    let long = format!("{}.svg", "a".repeat(260));
    host_opens(&mut app, &page, "figure.svg", HOSTED_SVG);
    host_opens(&mut app, &page, "copy.svg", HOSTED_SVG);
    let first = app.session.documents()[0].uid;
    app.session.document_mut(first).unwrap().path = Some(long.clone());
    app.session.doc_mut().unwrap().path = Some(long);
    assert_eq!(app.run("file.save", json!({})).unwrap()["pending"], KIND);
    frame(&mut app);
    let suggested = dialog(&mut app).text("path").unwrap().to_string();
    assert_eq!(suggested.chars().count(), 255);
    set(&mut app, "format", json!("vectorcraft"));
    frame(&mut app);
    assert!(dialog(&mut app).text("path").unwrap().chars().count() > 255, "the extension made it longer");
    ok(&mut app);
    assert!(written.borrow().is_empty(), "nothing written under a name the page would cut");
    let refitted = dialog(&mut app).text("path").unwrap().to_string();
    assert_eq!(refitted.chars().count(), 255);
    assert!(refitted.ends_with("-2.vectorcraft"), "{refitted}");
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
fn an_in_place_web_save_checks_separate_native_artboard_filenames_before_writing() {
    let (mut app, written, page) = hosted(true);
    host_opens(&mut app, &page, "owner.svg", HOSTED_SVG);
    host_opens(&mut app, &page, "figure.svg", HOSTED_SVG);
    app.run("artboard.new", json!({"x": 200, "y": 0, "width": 100, "height": 80, "name": "Back"})).unwrap();
    let owner = app.session.documents()[0].uid;
    app.session.document_mut(owner).unwrap().path = Some("drafts/figure-Back.vectorcraft".into());
    let st = app.session.doc_mut().unwrap();
    st.path = Some("figure.vectorcraft".into());
    st.format = "vectorcraft";
    let params = json!({"options": {"separateArtboards": true}});
    let result = app.run("file.save", params.clone());
    assert!(written.borrow().is_empty(), "the master file must not be written before checking its siblings");
    assert!(result.unwrap_err().contains("figure-Back.vectorcraft"));
    assert!(app.session.active().unwrap().is_dirty());

    app.session.document_mut(owner).unwrap().path = None;
    app.run("file.save", params).unwrap();
    let names: Vec<_> = written.borrow().iter().map(|(name, _)| name.clone()).collect();
    assert!(names.iter().any(|name| name == "figure.vectorcraft"), "{names:?}");
    assert!(names.iter().any(|name| name == "figure-Back.vectorcraft"), "{names:?}");
}

#[test]
fn an_automatic_host_save_checks_companions_of_other_open_documents() {
    let (mut app, written, page) = hosted(true);
    let params = json!({"options": {"separateArtboards": true}});
    let shared = "figure-Back-Detail.vectorcraft";
    host_opens(&mut app, &page, "figure.svg", HOSTED_SVG);
    let owner = app.session.active_index().unwrap();
    let st = app.session.doc_mut().unwrap();
    st.path = Some("figure.vectorcraft".into());
    st.format = "vectorcraft";
    app.run("artboard.new", json!({"x": 200, "y": 0, "width": 100, "height": 80, "name": "Back-Detail"})).unwrap();
    for _ in 0..2 {
        written.borrow_mut().clear();
        app.run("file.save", params.clone()).unwrap();
        assert!(written.borrow().iter().any(|(name, _)| name == shared), "a document can write its own companion again");
    }

    host_opens(&mut app, &page, "other.svg", HOSTED_SVG);
    let st = app.session.doc_mut().unwrap();
    st.path = Some("figure-Back.vectorcraft".into());
    st.format = "vectorcraft";
    app.run("artboard.new", json!({"x": 200, "y": 0, "width": 100, "height": 80, "name": "Detail"})).unwrap();
    written.borrow_mut().clear();
    let result = app.run("file.save", params.clone());
    assert!(written.borrow().is_empty(), "the collision must stop the entire save");
    assert!(result.unwrap_err().contains(shared));
    assert!(app.session.active().unwrap().is_dirty());

    app.run("file.close", json!({"index": owner})).unwrap();
    app.run("file.save", params).unwrap();
    assert!(written.borrow().iter().any(|(name, _)| name == shared), "only open documents reserve names");
}

#[test]
fn automatic_host_saves_share_identical_linked_images() {
    let (mut app, written, page) = hosted(true);
    let messages = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
    let sent = messages.clone();
    app.services.document_download = Some(std::sync::Arc::new(move |name, _, save_as| {
        sent.lock().unwrap().push((name.to_string(), save_as));
        Ok(())
    }));
    // Reuse the one-pixel PNG from the SVG import tests.
    let svg = br#"<svg xmlns="http://www.w3.org/2000/svg" width="100" height="80">
        <image width="20" height="20" href="data:image/png;base64,iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR4nGNgYGD4DwABBAEAwS2OUAAAAABJRU5ErkJggg=="/>
    </svg>"#;
    let params = json!({"options": {"images": "link"}});
    host_opens(&mut app, &page, "first.svg", svg);
    host_opens(&mut app, &page, "second.svg", svg);
    app.run("document.activate", json!({"index": 0})).unwrap();
    let first = app.run("file.save", params.clone()).unwrap();
    app.run("document.activate", json!({"index": 1})).unwrap();
    let second = app.run("file.save", params).unwrap();
    assert_eq!(first["path"], "first.svg");
    assert_eq!(second["path"], "second.svg");
    assert_eq!(first["linked"], second["linked"]);
    let linked = first["linked"][0].as_str().unwrap();
    let adopted = app.run("file.saveAs", json!({"path": "third.svg", "options": {"images": "link"}})).unwrap();
    assert!(adopted["linked"].as_array().is_some_and(|files| !files.is_empty()));
    assert_eq!(
        *messages.lock().unwrap(),
        [(String::from("first.svg"), false), (String::from("second.svg"), false), (String::from("third.svg"), true)]
    );
    let third_link = adopted["linked"][0].as_str().unwrap();
    assert!(written.borrow().iter().any(|(name, _)| name == third_link), "the companion remains a regular download");
    let written = written.borrow();
    let mut images = written.iter().filter(|(name, _)| name == linked);
    assert_eq!(images.next().unwrap(), images.next().unwrap());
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

/// A file the page hands over with space around its name is read in the format of the name it
/// saves back under: a `.ai` file without VectorCraft's document still asks on Save instead of
/// sending a plain PDF back under that name.
#[test]
fn a_page_file_is_read_under_the_name_it_saves_back_under() {
    let (mut app, written, page) = hosted(true);
    let pdf = vectorcraft_testkit::pdf::pdf(&[vectorcraft_testkit::pdf::PdfPage::new(100.0, 80.0, "0 0 10 10 re f")], None);
    host_opens(&mut app, &page, "logo.ai ", &pdf);
    assert_eq!(app.session.active().unwrap().path, None, "{}", app.ui.status);
    app.run("file.save", json!({})).unwrap();
    frame(&mut app);
    assert_eq!(open_dialogs(&mut app), 1, "Save asks");
    assert!(written.borrow().is_empty());
}

/// Count characters after cleaning the direct page API's filename. At the limit Save writes
/// the whole name, and one character over the limit opens untitled and asks on Save.
#[test]
fn opening_a_page_file_uses_the_cleaned_names_character_limit() {
    for (stem_len, keeps_name) in [(251, true), (252, false)] {
        let (mut app, written, page) = hosted(true);
        let documents = app.session.documents().len();
        let name = format!("{}.svg", "é".repeat(stem_len));
        host_opens(&mut app, &page, &format!("drafts/ {name}"), HOSTED_SVG);
        assert_eq!(app.session.documents().len(), documents + 1, "opened as SVG");
        assert_eq!(app.session.active().unwrap().path.as_deref(), keeps_name.then_some(name.as_str()));
        app.run("file.save", json!({})).unwrap();
        frame(&mut app);
        if keeps_name {
            assert_eq!(open_dialogs(&mut app), 0);
            assert_eq!(written.borrow().first().map(|(path, _)| path.as_str()), Some(name.as_str()));
        } else {
            assert_eq!(open_dialogs(&mut app), 1);
            assert!(written.borrow().is_empty());
        }
    }
}

/// A name typed over the suggestion is written as typed. After a canceled dialog, the next Save
/// suggests again and writes the suggestion while no other document has it.
#[test]
fn a_typed_name_is_written_and_a_canceled_suggestion_is_offered_again() {
    let (mut app, written, page) = hosted(true);
    suggesting_figure_2(&mut app, &page);
    set(&mut app, "path", json!("mine.svg"));
    ok(&mut app);
    ok(&mut app);
    assert_eq!(written.borrow().first().map(|(name, _)| name.clone()).as_deref(), Some("mine.svg"), "typed name written");

    let (mut app, written, page) = hosted(true);
    suggesting_figure_2(&mut app, &page);
    let (ctx, id) = (app.ui_ctx.clone().unwrap(), top(&mut app));
    host(&app, |h| h.cancel_by_id(&ctx, id));
    frame(&mut app);
    assert_eq!(open_dialogs(&mut app), 0, "canceled");
    assert!(written.borrow().is_empty(), "a canceled dialog writes nothing");
    assert_eq!(app.run("file.save", json!({})).unwrap()["pending"], KIND);
    frame(&mut app);
    assert_eq!(dialog(&mut app).text("path"), Some("figure-2.svg"), "suggested again");
    ok(&mut app);
    ok(&mut app);
    assert_eq!(written.borrow().first().map(|(name, _)| name.clone()).as_deref(), Some("figure-2.svg"));
}

#[test]
fn a_typed_extension_with_different_case_is_an_explicit_name() {
    let (mut app, written, page) = hosted(true);
    let index = suggesting_figure_2(&mut app, &page);
    page_takes(&mut app, &page, "figure-2.SVG", index);
    set(&mut app, "path", json!("figure-2.SVG"));
    ok(&mut app);
    ok(&mut app);
    assert_eq!(written.borrow().first().map(|(name, _)| name.as_str()), Some("figure-2.SVG"));
}

#[test]
fn a_canceled_format_dialog_releases_its_suggestion_for_a_fresh_save_as() {
    for (format, name) in [("svg", "figure-2.svg"), ("pdf", "figure-2.pdf")] {
        let (mut app, written, page) = hosted(true);
        let index = suggesting_figure_2(&mut app, &page);
        set(&mut app, "format", json!(format));
        frame(&mut app);
        ok(&mut app);
        let (ctx, id) = (app.ui_ctx.clone().unwrap(), top(&mut app));
        host(&app, |h| h.cancel_by_id(&ctx, id));
        frame(&mut app);
        assert_eq!(open_dialogs(&mut app), 0, "{format}: format dialog canceled");
        page_takes(&mut app, &page, name, index);
        save_as(&mut app, "file.saveAs");
        set(&mut app, "format", json!(format));
        frame(&mut app);
        set(&mut app, "path", json!(name));
        ok(&mut app);
        ok(&mut app);
        assert_eq!(written.borrow().first().map(|(name, _)| name.as_str()), Some(name), "{format}: fresh Save As writes the typed name");
    }
}

#[test]
fn retrying_a_failed_suggested_save_checks_the_name_again() {
    for (format, name, next) in [("svg", "figure-2.svg", "figure-3.svg"), ("pdf", "figure-2.pdf", "figure-3.pdf")] {
        let (mut app, written, page) = hosted(true);
        let index = suggesting_figure_2(&mut app, &page);
        set(&mut app, "format", json!(format));
        frame(&mut app);
        ok(&mut app);
        let options = top(&mut app);
        let download = app.services.download.take();
        let attempted = Rc::new(RefCell::new(Vec::new()));
        let seen = attempted.clone();
        app.services.download = Some(Box::new(move |name: &str, _: &[u8]| {
            seen.borrow_mut().push(name.to_owned());
            Err("host refused the save".into())
        }));
        assert!(!ok(&mut app), "{format}: the format dialog rejects the failed write");
        assert_eq!(&*attempted.borrow(), &[name], "{format}: tried the suggested name");
        assert_eq!(top(&mut app), options, "{format}: options remain open for retry");

        app.services.download = download;
        page_takes(&mut app, &page, name, index);
        ok(&mut app);
        assert!(written.borrow().is_empty(), "{format}: retry cannot overwrite the other drawing");
        assert_eq!(dialog(&mut app).text("path"), Some(next), "{format}: retry asks for the next unused name");
        ok(&mut app);
        ok(&mut app);
        assert_eq!(written.borrow().first().map(|(name, _)| name.as_str()), Some(next));
        assert!(!app.session.active().unwrap().is_dirty(), "{format}: the successful retry saves the document");
    }
}

#[test]
fn an_accepted_loss_warning_checks_the_suggested_name_again() {
    for (format, name, next) in [("svg", "figure-2.svg", "figure-3.svg"), ("pdf", "figure-2.pdf", "figure-3.pdf")] {
        for taken in [false, true] {
            let (mut app, written, page) = hosted(true);
            let index = suggesting_figure_2(&mut app, &page);
            let st = app.session.doc_mut().unwrap();
            st.imported_from = Some(name.into());
            st.import_losses.push("an unsupported layer".into());
            set(&mut app, "format", json!(format));
            frame(&mut app);
            ok(&mut app);
            ok(&mut app);
            assert!(host(&app, |h| h.open_dialogs().iter().any(|d| d.key.as_deref() == Some(crate::dialogs::confirm::KIND))));
            assert!(written.borrow().is_empty(), "the loss warning asks before writing");
            if taken {
                page_takes(&mut app, &page, name, index);
            }
            ok(&mut app);
            if taken {
                assert!(written.borrow().is_empty(), "accepting the warning cannot overwrite the other drawing");
                assert_eq!(dialog(&mut app).text("path"), Some(next));
            } else {
                assert_eq!(written.borrow().first().map(|(name, _)| name.as_str()), Some(name), "{format}: the name is still available");
            }
        }
    }
}

/// Save As asks before replacing a hosted EPS that opened with losses, even with a folder prefix or
/// a trailing slash.
#[test]
fn web_save_as_asks_before_replacing_a_lossy_import_by_host_name() {
    let eps = b"%!PS-Adobe-3.0 EPSF-3.0\n%%BoundingBox: 0 0 100 100\n%%EndComments\n0 0 10 10 rectfill 1 0 div\nshowpage\n%%EOF\n";
    for path in ["drafts/poster.eps", "drafts/poster.eps/"] {
        let (mut app, written, page) = hosted(true);
        host_opens(&mut app, &page, "poster.eps", eps);

        let result = app.run("file.saveAs", json!({"path": path})).unwrap();
        frame(&mut app);
        assert_eq!(result["pending"], crate::dialogs::confirm::KIND);
        assert!(written.borrow().is_empty(), "Save As writes nothing before confirmation");
    }
}

/// Save in the Close dialog of a web document whose file name another open document shares opens
/// Save As instead of writing, and the document stays open until it is answered.
#[test]
fn a_web_save_during_close_asks_when_another_document_shares_the_name() {
    use craft::quit::CloseAnswer;
    use craft::ui::dialog::HostedUnsavedChangesDialog;

    let (mut app, written, page) = hosted(true);
    host_opens(&mut app, &page, "figure.svg", HOSTED_SVG);
    host_opens(&mut app, &page, "copy.svg", HOSTED_SVG);
    app.session.doc_mut().unwrap().path = Some("drafts/figure.svg".into());
    let documents = app.session.documents().len();
    let index = app.session.active_index().unwrap();
    assert_eq!(app.run("file.close", json!({"index": index})).unwrap()["pending"], crate::unsaved::KIND);
    let ctx = app.ui_ctx.clone().unwrap();
    host(&app, |h| {
        h.get_mut::<HostedUnsavedChangesDialog>().unwrap().set_answer(CloseAnswer::Save);
        assert!(h.confirm::<HostedUnsavedChangesDialog>(&ctx));
    });
    crate::unsaved::pump(&mut app, &ctx);
    assert!(written.borrow().is_empty(), "Save writes nothing before OK");
    assert_eq!(app.session.documents().len(), documents, "Close waits for Save As");
    assert_eq!(host(&app, |h| h.open_dialogs().last().and_then(|d| d.key.clone())).as_deref(), Some(KIND));
}

#[test]
fn save_as_pdf_asks_with_the_save_pdf_dialog_and_remembers_its_options() {
    let (mut app, written, _) = desktop("art.pdf");
    assert_eq!(save_as(&mut app, "file.saveAs").as_deref(), Some("pdf-export"));
    set(&mut app, "compatibility", json!("1.5"));
    set(&mut app, "createLayers", json!(true));
    assert!(ok(&mut app));
    assert_eq!(open_dialogs(&mut app), 0);
    assert_eq!(written.borrow()[0].0, "art.pdf");
    assert!(written.borrow()[0].1.starts_with(b"%PDF-1.5"));
    let st = app.session.active().unwrap();
    assert_eq!((st.path.as_deref(), st.format, st.is_dirty()), (Some("art.pdf"), "pdf", false));
    assert_eq!((st.save_options["compatibility"].clone(), st.save_options["createLayers"].clone()), (json!("1.5"), json!(true)));
    // Save writes the PDF again with those options, without asking.
    app.run("shape.ellipse", json!({"x": 50, "y": 10, "width": 20, "height": 20})).unwrap();
    app.run("file.save", json!({})).unwrap();
    assert!(open_dialogs(&mut app) == 0 && written.borrow()[1].1.starts_with(b"%PDF-1.5"));
    // Save a Copy as PDF starts from them.
    app.run("file.saveCopy", json!({"format": "pdf"})).unwrap();
    // The save panel answers after the command returns; the dialog opens in the frame after.
    frame(&mut app);
    let compatibility = host(&app, |h| h.open_dialogs().pop().and_then(|d| d.fields)).map(|f| f["compatibility"].clone());
    assert_eq!(compatibility, Some(json!("1.5")));
}

/// The `%%BoundingBox` line of an EPS file.
fn bounding_box(eps: &[u8]) -> String {
    let ps = std::str::from_utf8(vectorcraft_eps::sections(eps).unwrap().0).unwrap();
    ps.lines().find(|l| l.starts_with("%%BoundingBox:")).expect("a bounding box").to_string()
}

#[test]
fn eps_save_as_refuses_an_editing_copy_of_a_scoped_document() {
    for (several, use_artboards) in [(false, true), (true, false)] {
        let (mut app, written, _) = desktop("art.eps");
        if several {
            app.run("artboard.new", json!({"name": "Second"})).unwrap();
        }
        save_as(&mut app, "file.saveAs");
        set(&mut app, "useArtboards", json!(use_artboards));
        set(&mut app, "editableEps", json!(true));
        assert!(!ok(&mut app));
        assert_eq!(open_dialogs(&mut app), 1);
        assert!(written.borrow().is_empty());
    }
}

#[test]
fn eps_save_as_can_include_an_editing_copy_with_use_artboards_off() {
    let (mut app, written, _) = desktop("art.eps");
    save_as(&mut app, "file.saveAs");
    assert_eq!(dialog(&mut app).bool("useArtboards"), Some(false));
    set(&mut app, "editableEps", json!(true));
    assert!(ok(&mut app), "saved: {}", app.ui.status);
    assert_eq!(open_dialogs(&mut app), 0);
    let written = written.borrow();
    let [(_, bytes)] = written.as_slice() else { panic!("expected one saved EPS") };
    assert!(vectorcraft_eps::has_editable_eps_data(bytes));
}

#[test]
fn eps_save_as_shows_use_artboards_off_and_writes_the_art_or_the_artboard() {
    let (mut app, written, _) = desktop("art.eps");
    save_as(&mut app, "file.saveAs");
    assert_eq!(dialog(&mut app).bool("useArtboards"), Some(false), "Use Artboards starts off");
    assert!(ok(&mut app));
    assert_eq!(open_dialogs(&mut app), 0);
    {
        let saved = written.borrow();
        assert_eq!(saved[0].0, "art.eps");
        assert!(vectorcraft_eps::native(&saved[0].1).is_some());
        // The box Export writes of the visible art, not the artboard.
        let exported = app.session.execute("document.export", &json!({"format": "eps"})).unwrap();
        let exported = vectorcraft_format::base64_decode(exported["dataBase64"].as_str().unwrap()).unwrap();
        assert_eq!(bounding_box(&saved[0].1), bounding_box(&exported));
        assert_ne!(bounding_box(&saved[0].1), "%%BoundingBox: 0 0 100 80");
    }
    assert_eq!(app.session.active().unwrap().format, "eps");
    // Checked, the artboard is the page, and an artboard remembered from an earlier save doesn't
    // narrow All.
    save_as(&mut app, "file.saveAs");
    set(&mut app, "useArtboards", json!(true));
    assert!(ok(&mut app));
    {
        let saved = written.borrow();
        assert_eq!(saved.len(), 2, "one artboard: one file");
        assert_eq!(bounding_box(&saved[1].1), "%%BoundingBox: 0 0 100 80");
    }
    // A save that named an artboard without Use Artboards (as document.save {artboard} does) had
    // it on: the dialog shows it on, on that artboard, and OK writes the artboard again.
    let st = app.session.active_mut().unwrap();
    st.save_options.remove("useArtboards");
    st.save_options.insert("artboard".into(), json!(0));
    save_as(&mut app, "file.saveAs");
    let d = dialog(&mut app);
    assert!(d.bool("useArtboards") == Some(true) && d.text("range") == Some("1"));
    assert!(ok(&mut app));
    let saved = written.borrow();
    assert_eq!(saved.len(), 3);
    assert_eq!(bounding_box(&saved[2].1), "%%BoundingBox: 0 0 100 80");
}

/// Every option the save options dialog shows, in every format it serves, has a written label, so
/// none is shown as its name split into words.
#[test]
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

/// The open dialog's labelled controls with their bounds, as a screen reader is told them, after a few frames of a
/// 1440x900 window. Text fields are left out: the Range field carries the Range choice's name, and the nodes come in
/// no fixed order, so a lookup by name could return the field.
fn labelled_controls(app: &mut VectorcraftApp) -> Vec<(String, egui::Rect)> {
    accessible_nodes(app)
        .iter()
        .filter(|(_, node)| node.role() != egui::accesskit::Role::TextInput)
        .filter_map(|(_, node)| {
            let b = node.bounds()?;
            Some((node.label()?.to_string(), egui::Rect::from_min_max(egui::pos2(b.x0 as f32, b.y0 as f32), egui::pos2(b.x1 as f32, b.y1 as f32))))
        })
        .collect()
}

/// The nodes a screen reader is told of after a few frames of a 1440x900 window.
fn accessible_nodes(app: &mut VectorcraftApp) -> Vec<(egui::accesskit::NodeId, egui::accesskit::Node)> {
    last_frame(app).platform_output.accesskit_update.map_or_else(Vec::new, |u| u.nodes)
}

/// The output of the last of a few frames of a 1440x900 window.
fn last_frame(app: &mut VectorcraftApp) -> egui::FullOutput {
    let ctx = app.ui_ctx.clone().unwrap();
    let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1440.0, 900.0));
    let mut out = egui::FullOutput::default();
    for _ in 0..4 {
        let input = egui::RawInput { screen_rect: Some(screen), ..Default::default() };
        out = crate::testing::app_frame(app, &ctx, input);
    }
    out
}

/// The bounds of the control labelled `label` in `controls`, with or without a final colon. A check box and the text of
/// its label are two nodes with the same name side by side, so the bounds take in every node so named on the topmost
/// one's line. The Range choice and the Range field under it share a name, and the nodes come in no fixed order, so the
/// topmost is the choice.
fn control(controls: &[(String, egui::Rect)], label: &str) -> egui::Rect {
    let bare = |l: &str| l.trim_end_matches(':').to_string();
    let named: Vec<egui::Rect> = controls.iter().filter(|(l, _)| bare(l) == bare(label)).map(|(_, r)| *r).collect();
    let first = *named
        .iter()
        .min_by(|a, b| a.top().total_cmp(&b.top()).then(a.left().total_cmp(&b.left())))
        .unwrap_or_else(|| panic!("no control labelled {label:?} in {:?}", controls.iter().map(|(l, _)| l).collect::<Vec<_>>()));
    named.iter().filter(|r| r.top() < first.bottom() && first.top() < r.bottom()).fold(first, |all, r| all.union(*r))
}

/// The All and Range radios stand right under the artboard check box, and EPS's Transparent and Opaque radios right
/// under the Preview menu, with no empty caption over them: an empty caption leaves a band about a row tall.
#[test]
fn save_options_radios_have_no_empty_caption_over_them() {
    for (picked, check) in [("art.eps", "Use Artboards"), ("art.ai", "Save each artboard to a separate file")] {
        let (mut app, _, _) = desktop(picked);
        save_as(&mut app, "file.saveAs");
        let controls = labelled_controls(&mut app);
        let (check, all, range) = (control(&controls, check), control(&controls, "All"), control(&controls, "Range:"));
        assert!(all.top() - check.bottom() <= check.height() / 2.0, "{picked}: All at {all:?}, the check box at {check:?}");
        assert!(range.top() - all.bottom() <= all.height() / 2.0, "{picked}: Range at {range:?}, All at {all:?}");
        let reversed: Vec<(String, egui::Rect)> = controls.iter().rev().cloned().collect();
        assert_eq!(control(&reversed, "Range:"), range, "{picked}: the Range choice, whatever order the nodes come in");
        if picked == "art.eps" {
            let transparent = control(&controls, "Transparent");
            // The Preview menu: the nearest control so named above the radios (the window has other Preview controls).
            let preview = controls
                .iter()
                .filter(|(l, r)| l.trim_end_matches(':') == "Preview" && r.bottom() <= transparent.top())
                .map(|(_, r)| *r)
                .max_by(|a, b| a.bottom().total_cmp(&b.bottom()))
                .expect("the Preview menu above Transparent");
            assert!(transparent.top() - preview.bottom() <= check.height() / 2.0, "Transparent at {transparent:?}, Preview at {preview:?}");
        }
    }
}

/// The All and Range radios start where the artboard check box above them starts, in the control column past the
/// captions, and EPS's Transparent and Opaque radios start where the Preview menu starts.
#[test]
fn save_options_radios_start_in_the_control_column() {
    for (picked, check) in [("art.eps", "Use Artboards"), ("art.ai", "Save each artboard to a separate file")] {
        let (mut app, _, _) = desktop(picked);
        save_as(&mut app, "file.saveAs");
        let controls = labelled_controls(&mut app);
        let (check, all, range) = (control(&controls, check), control(&controls, "All"), control(&controls, "Range:"));
        assert!((all.left() - check.left()).abs() < 1.0, "{picked}: All at {all:?}, the check box at {check:?}");
        assert!((range.left() - check.left()).abs() < 1.0, "{picked}: Range at {range:?}, the check box at {check:?}");
        if picked == "art.eps" {
            let (transparent, opaque) = (control(&controls, "Transparent"), control(&controls, "Opaque"));
            let preview = controls
                .iter()
                .filter(|(l, r)| l.trim_end_matches(':') == "Preview" && r.bottom() <= transparent.top())
                .map(|(_, r)| *r)
                .max_by(|a, b| a.bottom().total_cmp(&b.bottom()))
                .expect("the Preview menu above Transparent");
            assert!((transparent.left() - preview.left()).abs() < 1.0, "Transparent at {transparent:?}, Preview at {preview:?}");
            assert!((opaque.left() - preview.left()).abs() < 1.0, "Opaque at {opaque:?}, Preview at {preview:?}");
        }
    }
}

/// The artboard range field under the Range choice is named Range for assistive technology, and the Range choice stays
/// the only Range drawn.
#[test]
fn save_options_name_the_range_field() {
    for picked in ["art.eps", "art.ai"] {
        let (mut app, _, _) = desktop(picked);
        save_as(&mut app, "file.saveAs");
        let out = last_frame(&mut app);
        let fields: Vec<String> = out
            .platform_output
            .accesskit_update
            .iter()
            .flat_map(|u| &u.nodes)
            .filter(|(_, n)| n.role() == egui::accesskit::Role::TextInput)
            .filter_map(|(_, n)| n.label().map(|l| l.trim_end_matches(':').to_owned()))
            .collect();
        assert!(fields.iter().any(|l| l == "Range"), "{picked}: no text field named Range in {fields:?}");
        let drawn = crate::tests_labels::text_shapes(&out).iter().filter(|(t, _)| t.galley.text().trim().trim_end_matches(':') == "Range").count();
        assert_eq!(drawn, 1, "{picked}: Range drawn once");
    }
}

#[test]
fn a_native_save_options_draft_cannot_redirect_its_path_to_another_drawing() {
    let (mut app, written, _) = desktop("original.vectorcraft");
    assert_eq!(save_as(&mut app, "file.saveAs").as_deref(), Some(KIND));
    let draft_path = dialog(&mut app).text("path").unwrap().to_owned();
    app.run("file.new", json!({"width": 200, "height": 120})).unwrap();
    app.run("shape.rectangle", json!({"x": 10, "y": 10, "width": 30, "height": 20})).unwrap();
    assert!(!ok(&mut app));
    assert_eq!(dialog(&mut app).text("path"), Some(draft_path.as_str()));
    assert!(written.borrow().is_empty());
    assert!(app.session.active().unwrap().path.is_none());

    app.run("document.activate", json!({"index": 0})).unwrap();
    assert!(ok(&mut app), "{}", app.ui.status);
    assert_eq!(written.borrow()[0].0, draft_path);
    assert!(app.session.documents()[1].path.is_none());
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

/// #4933: a save refused before anything is written (here a version agents can still set) says
/// so in the "Can't save" alert, in the reason's words without the command's, and writes nothing.
#[test]
fn a_refused_save_says_so_in_an_alert() {
    let (mut app, written, _) = desktop("art.vectorcraft");
    assert_eq!(save_as(&mut app, "file.saveAs").as_deref(), Some(KIND));
    // The Version row lists only the versions there are: automation's "55" is refused as it is set. The save's own
    // refusal is reached with the value put in the dialog directly, as a remembered version gone since would be.
    let (ctx, id) = (app.ui_ctx.clone().unwrap(), top(&mut app));
    assert!(host(&app, |h| h.set_json_field(&ctx, id, "version", json!("55"))).is_err());
    host(&app, |h| h.get_mut_by_id::<HostedParamDialog>(id).map(|d| d.set_field("version", FieldValue::from("55")))).expect("a parameter dialog");
    frame(&mut app);
    ok(&mut app);
    // The alert opens over the options and names the reason.
    let alert = host(&app, |h| h.open_dialogs().pop()).expect("the alert is on the host");
    assert_ne!(alert.key.as_deref(), Some(KIND));
    let shown = alert.fields.map(|f| f.to_string()).unwrap_or_default();
    assert!(shown.contains("can't save version 55"), "{shown}");
    assert!(written.borrow().is_empty());
    let st = app.session.active().unwrap();
    assert!(st.is_dirty() && st.path.is_none(), "not saved");
}

#[test]
fn native_save_options_do_not_write_a_copy_after_file_revert() {
    use craft::ui::dialog::HeldOk;

    for accepted_before_revert in [false, true] {
        let (mut app, written, _) = desktop("revision-copy.vectorcraft");
        let dir = vectorcraft_testkit::TempDir::new("save-options-revert");
        let source = dir.join("source.vectorcraft");
        let record_outcome = app.services.write.take();
        app.services.write = Some(Box::new(|path, bytes| std::fs::write(path, bytes).map_err(|e| e.to_string())));
        app.services.read = Some(Box::new(|path| std::fs::read(path).map_err(|e| e.to_string())));
        app.run("file.saveAs", json!({"path": source})).unwrap();
        app.services.write = record_outcome;
        app.run("shape.ellipse", json!({"x": 10, "y": 10, "width": 15, "height": 15})).unwrap();
        assert_eq!(save_as(&mut app, "file.saveAs").as_deref(), Some(KIND));
        let (ctx, id) = (app.ui_ctx.clone().unwrap(), top(&mut app));
        assert!(!host(&app, |h| h.confirm_by_id(&ctx, id)));
        assert_eq!(host(&app, |h| h.held_state(id)), Some(HeldOk::Waiting));
        if accepted_before_revert {
            super::super::host::pump(&mut app, &ctx);
            assert_eq!(host(&app, |h| h.held_state(id)), Some(HeldOk::Accepted));
            assert!(host(&app, |h| h.confirm_by_id(&ctx, id)));
        }
        assert!(written.borrow().is_empty());

        app.run("file.revert", json!({"confirmed": true})).unwrap();
        super::super::host::pump(&mut app, &ctx);
        assert!(written.borrow().is_empty(), "the old options must not write restored contents");
        if accepted_before_revert {
            assert!(app.ui.status.contains("document was reverted"));
        } else {
            assert!(matches!(host(&app, |h| h.held_state(id)), Some(HeldOk::Refused(_))));
            host(&app, |h| h.cancel_by_id(&ctx, id));
            super::super::host::pump(&mut app, &ctx);
        }
        assert_eq!(save_as(&mut app, "file.saveAs").as_deref(), Some(KIND));
        assert!(ok(&mut app));
        assert_eq!(written.borrow()[0].0, "revision-copy.vectorcraft");
    }
}
