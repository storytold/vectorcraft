//! Importer plug-ins in File › Open With and File › Open: listed by name under Open With, which
//! opens a file with the importer also when a built-in format reads its extension, and a file only
//! an importer reads is not read past the importer's input limit. Each test installs importers of
//! its own and removes them: plug-ins are process-wide, and an importer left installed would show
//! in other tests' Open dialog.

use serde_json::json;
use vectorcraft_engine::Session;
use vectorcraft_plugins::wat::{self as tpl, Given};

use super::tests_export::{cancel, fields, frame, kind, set, try_confirm};
use super::*;
use crate::Services;
use crate::VectorcraftApp;
use crate::tests::picks::{poll, scripted, scripted_browser};

include!("../tests/support/dialogs/tests_plugin_import.rs");

/// Open With asks for an importer's parameters, at their defaults, once the file is picked, and
/// opens the file with the values set; given `params`, it asks nothing, and `app.open` without
/// them runs the importer on their defaults.
#[test]
fn open_with_asks_for_an_importer_s_parameters_and_passes_them_on() {
    let dir = tmp_dir("params");
    let mut app = app();
    let params = r#"{"density":{"type":"number","min":0,"max":10,"default":4}}"#;
    // RECT when the parameters hold density 7; the file, which isn't JSON, otherwise.
    install(&mut app, &tpl::when_given(&tpl::importer("test.ui.importparams", r#"["tup"]"#, params), Given::Params, r#""density":7.0"#, RECT));
    let file = dir.join("a.tup");
    std::fs::write(&file, "not json").unwrap();
    let file = file.to_string_lossy().into_owned();

    app.run("file.openWith", json!({"importer": "plugin.test.ui.importparams", "path": file})).unwrap();
    assert_eq!(kind(&app).as_deref(), Some(plugin::IMPORT_KIND));
    assert!(!app.plugin_dialog.as_ref().is_some_and(plugin::PluginDialog::opens_picked), "a named file opens in the pump");
    assert_eq!(fields(&app)["density"], json!(4.0));
    assert!(app.session.documents().is_empty(), "nothing opened before Open");
    frame(&mut app);
    set(&mut app, "density", json!(7));
    try_confirm(&mut app).unwrap();
    assert!(kind(&app).is_none());
    assert_eq!(app.session.documents().len(), 1);
    assert_eq!(artboard(&app), (10.0, 20.0, 110.0, 70.0));
    assert_eq!(app.ui.recent_files, std::slice::from_ref(&file));

    // A caller naming `path` gets the document in the pump; a file from the picker is marked to go through
    // `opening`, off the UI thread where the app can. Tests open at once (`opening::available` is off).
    let picker = scripted(&mut app);
    app.run("file.openWith", json!({"importer": "plugin.test.ui.importparams"})).unwrap();
    picker.answer(&[&file]);
    poll(&mut app, &crate::testing::ui_context());
    assert_eq!(kind(&app).as_deref(), Some(plugin::IMPORT_KIND));
    assert!(app.plugin_dialog.as_ref().is_some_and(plugin::PluginDialog::opens_picked), "a picked file goes through `opening`");
    frame(&mut app);
    set(&mut app, "density", json!(7));
    try_confirm(&mut app).unwrap();
    assert_eq!(app.session.documents().len(), 2);

    let r = app.run("file.openWith", json!({"importer": "plugin.test.ui.importparams", "path": file, "params": {"density": 7}})).unwrap();
    assert_eq!(r["format"], "plugin.test.ui.importparams");
    assert!(kind(&app).is_none());
    assert_eq!(app.session.documents().len(), 3);

    // `app.open` (MCP's open_file) passes `params` on, and asks nothing without them.
    let r = control(&mut app, json!({"path": file, "importer": "plugin.test.ui.importparams", "params": {"density": 7}}));
    assert_eq!(r["result"]["format"], "plugin.test.ui.importparams", "{r}");
    assert_eq!(app.session.documents().len(), 4);
    let r = control(&mut app, json!({"path": file, "importer": "plugin.test.ui.importparams"}));
    assert!(r.get("error").is_some(), "the defaults (density 4) don't open the file: {r}");
    assert_ne!(kind(&app).as_deref(), Some(plugin::IMPORT_KIND));
    assert_eq!(app.session.documents().len(), 4);

    // Without `importer`, `params` go to the importer File › Open picks for the file.
    let other = dir.join("b.tup");
    std::fs::write(&other, "not json").unwrap();
    let other = other.to_string_lossy().into_owned();
    let r = control(&mut app, json!({"path": other, "params": {"density": 7}}));
    assert_eq!(r["result"]["format"], "plugin.test.ui.importparams", "{r}");
    assert_eq!(app.session.documents().len(), 5);
    app.run("plugin.remove", json!({"id": "test.ui.importparams"})).unwrap();
    let _ = std::fs::remove_dir_all(&dir);
}

/// On the web, whose picker answers a file's name and bytes, Open With opens the picked file with
/// the importer chosen, also an `.svg` the built-in reader reads; an importer with parameters asks
/// for them first and opens the bytes with the values set, and a file past the importer's input
/// limit is refused before the importer runs.
#[test]
fn open_with_in_the_browser_opens_the_picked_bytes_with_the_importer() {
    let mut app = app();
    install(&mut app, &tpl::returning(&tpl::importer("test.ui.websvg", r#"["svg"]"#, "{}"), RECT));
    let params = r#"{"density":{"type":"number","min":0,"max":10,"default":4}}"#;
    install(&mut app, &tpl::when_given(&tpl::importer("test.ui.webparams", r#"["twp"]"#, params), Given::Params, r#""density":7.0"#, RECT));
    let picker = scripted_browser(&mut app);
    let svg = br#"<svg xmlns="http://www.w3.org/2000/svg" width="50" height="40"><rect width="10" height="10"/></svg>"#;

    app.run("file.openWith", json!({"importer": "plugin.test.ui.websvg"})).unwrap();
    picker.answer_contents(&[("a.svg", svg)]);
    poll(&mut app, &crate::testing::ui_context());
    assert_eq!(app.session.documents().len(), 1, "{}", app.ui.status);
    assert_eq!(artboard(&app), (10.0, 20.0, 110.0, 70.0), "the importer, not the built-in SVG reader");

    app.run("file.openWith", json!({"importer": "plugin.test.ui.webparams"})).unwrap();
    picker.answer_contents(&[("a.twp", b"not json")]);
    poll(&mut app, &crate::testing::ui_context());
    assert_eq!(kind(&app).as_deref(), Some(plugin::IMPORT_KIND));
    assert_eq!(app.session.documents().len(), 1, "nothing opened before Open");
    frame(&mut app);
    set(&mut app, "density", json!(7));
    try_confirm(&mut app).unwrap();
    assert!(kind(&app).is_none());
    assert_eq!(app.session.documents().len(), 2, "{}", app.ui.status);
    assert_eq!(artboard(&app), (10.0, 20.0, 110.0, 70.0), "the importer, given density 7");

    let big = vec![b' '; vectorcraft_plugins::import::MAX_INPUT_BYTES + 1];
    app.run("file.openWith", json!({"importer": "plugin.test.ui.websvg"})).unwrap();
    picker.answer_contents(&[("big.svg", &big)]);
    poll(&mut app, &crate::testing::ui_context());
    assert_eq!(app.session.documents().len(), 2);
    assert!(app.ui.status.contains("big.svg"), "{}", app.ui.status);

    app.run("plugin.remove", json!({"id": "test.ui.websvg"})).unwrap();
    app.run("plugin.remove", json!({"id": "test.ui.webparams"})).unwrap();
}

/// File › Open's dialog lists an importer's files; the open dialogs whose files only the built-in
/// readers read (New from Template, Load Styles, the library panels' Other Library…) don't.
#[test]
fn only_file_open_s_dialog_lists_an_importer_s_files() {
    let mut app = app();
    install(&mut app, &tpl::module(&tpl::importer("test.ui.filters", r#"["tuf"]"#, "{}"), tpl::ECHO, "", 1));
    let picker = scripted(&mut app);
    let lists = |filters: &[(String, Vec<String>)]| filters.iter().any(|(_, exts)| exts.iter().any(|e| e == "tuf"));
    let shown = |app: &mut VectorcraftApp, cmd: &str| {
        let before = picker.requests().len();
        let _ = app.run(cmd, json!({}));
        let requests = picker.requests();
        assert!(requests.len() > before, "{cmd} showed no open dialog");
        let filters: Vec<(String, Vec<String>)> =
            requests.last().map(|r| r.filters.iter().map(|f| (f.name.clone(), f.extensions.clone())).collect()).unwrap_or_default();
        lists(&filters)
    };
    assert!(shown(&mut app, "file.open"), "File › Open");
    let names: Vec<String> = picker.requests().last().map(|r| r.filters.iter().map(|f| f.name.clone()).collect()).unwrap_or_default();
    assert_eq!(names[..2], ["All readable files", "VectorCraft"]);
    let at = |name: &str| names.iter().position(|n| n == name).unwrap_or_else(|| panic!("no {name} filter: {names:?}"));
    assert!(at("WMF") < at("3D materials") && at("3D materials") < at("Composite fonts"), "the other files follow by name: {names:?}");
    for cmd in ["file.newFromTemplate", "ui.loadCharStyles", "ui.loadParaStyles", "ui.loadAllStyles"] {
        assert!(!shown(&mut app, cmd), "{cmd}");
    }
    for kind in ["swatches", "graphicStyles", "symbols"] {
        let filters: Vec<(String, Vec<String>)> = crate::panels::library_panel::library_pick_filters(kind)
            .into_iter()
            .map(|(name, exts)| (name.to_owned(), exts.iter().map(|e| (*e).to_owned()).collect()))
            .collect();
        assert!(!lists(&filters), "{kind}");
    }
    app.run("plugin.remove", json!({"id": "test.ui.filters"})).unwrap();
}

/// Export As lists an installed exporter and not an installed importer, whose format can only be
/// read, and it does not preset the importer's format.
#[test]
fn export_as_lists_exporters_and_not_importers() {
    let mut app = app();
    install(&mut app, &tpl::module(&tpl::importer("test.ui.readonly", r#"["tur"]"#, "{}"), tpl::ECHO, "", 1));
    install(&mut app, &tpl::module(&tpl::exporter("test.ui.writes", r#"["tuw"]"#, "{}"), tpl::ECHO, "", 1));
    let listed: Vec<&str> = export_as::formats().iter().map(|f| f.id).collect();
    assert!(listed.contains(&"plugin.test.ui.writes"), "{listed:?}");
    assert!(!listed.contains(&"plugin.test.ui.readonly"), "{listed:?}");
    app.run("file.exportAs", json!({"format": "plugin.test.ui.readonly"})).unwrap();
    assert_eq!(fields(&app)["format"], "png");
    app.run("plugin.remove", json!({"id": "test.ui.readonly"})).unwrap();
    app.run("plugin.remove", json!({"id": "test.ui.writes"})).unwrap();
}

/// A text file or DXF drawing placed with the importer `importer` names goes to that importer,
/// without the text or DXF import options File › Place asks for those formats.
#[test]
fn a_named_placing_importer_skips_built_in_import_options() {
    let mut app = app();
    app.run("file.new", json!({"width": 400, "height": 300})).unwrap();
    let manifest = tpl::importer("test.ui.namedplace", r#"["txt","dxf"]"#, "{}").replace(r#""kind":"importer""#, r#""kind":"importer","place":true"#);
    install(&mut app, &tpl::returning(&manifest, RECT));
    for name in ["Notes.txt", "Plan.dxf"] {
        let steps = app.session.active().unwrap().history.undo.len();
        let p = json!({"name": name, "dataBase64": vectorcraft_format::base64_encode(b"0\nSECTION\n"), "importer": "plugin.test.ui.namedplace"});
        let r = app.run("file.place", p).unwrap();
        assert!(kind(&app).is_none(), "{name}: no import options dialog");
        assert_eq!(r["format"], "plugin.test.ui.namedplace", "{name}: {r}");
        assert_eq!(app.session.active().unwrap().history.undo.len(), steps + 1, "{name}");
    }
    app.run("plugin.remove", json!({"id": "test.ui.namedplace"})).unwrap();
}

/// `file.place` with `paths`, `importer` and `params` opens the Place dialog, and its OK places the
/// files with that importer and those parameters: one file at once, several through the place
/// cursor. The files are SVG files by their extension, which the built-in reader can't read.
#[test]
fn the_place_dialog_places_paths_with_the_importer_and_params_given() {
    let dir = tmp_dir("placepaths");
    let mut app = app();
    app.run("file.new", json!({"width": 400, "height": 300})).unwrap();
    let params = r#"{"density":{"type":"number","min":0,"max":10,"default":4}}"#;
    let manifest = tpl::importer("test.ui.placepaths", r#"["svg"]"#, params).replace(r#""kind":"importer""#, r#""kind":"importer","place":true"#);
    install(&mut app, &tpl::when_given(&manifest, Given::Params, r#""density":7.0"#, RECT));
    let paths: Vec<String> = ["a.svg", "b.svg"]
        .iter()
        .map(|n| {
            let p = dir.join(n);
            std::fs::write(&p, b"?").unwrap();
            p.to_string_lossy().into_owned()
        })
        .collect();
    let given =
        |paths: &[String]| json!({"paths": paths, "importer": "plugin.test.ui.placepaths", "params": {"density": 7}, "showImportOptions": false});

    app.run("file.place", given(&paths[..1])).unwrap();
    assert_eq!(kind(&app).as_deref(), Some(crate::dialogs::place::KIND));
    let steps = app.session.active().unwrap().history.undo.len();
    try_confirm(&mut app).unwrap();
    assert_eq!(placed_group(&app).as_deref(), Some("a.svg"), "{}", app.ui.status);
    assert_eq!(app.session.active().unwrap().history.undo.len(), steps + 1);

    app.run("file.place", given(&paths)).unwrap();
    try_confirm(&mut app).unwrap();
    assert_eq!(app.session.tool_options()["count"], 2, "{}", app.ui.status);

    app.run("plugin.remove", json!({"id": "test.ui.placepaths"})).unwrap();
}

/// A PDF file placed with an importer plug-in named is not read to tell whether Link would place it
/// as a document: the Place dialog counts it as a file the importer embeds. The file here doesn't
/// exist, which counts as a document when its start is read.
#[test]
fn the_place_dialog_does_not_read_a_file_a_named_importer_places() {
    let dir = tmp_dir("placenamedpdf");
    let mut app = app();
    app.run("file.new", json!({"width": 400, "height": 300})).unwrap();
    let manifest = tpl::importer("test.ui.placepdf", r#"["pdf"]"#, "{}").replace(r#""kind":"importer""#, r#""kind":"importer","place":true"#);
    install(&mut app, &tpl::returning(&manifest, RECT));
    let path = dir.join("missing.pdf").to_string_lossy().into_owned();
    let counted = |app: &mut VectorcraftApp, p: serde_json::Value| {
        app.run("file.place", p).unwrap();
        assert_eq!(kind(app).as_deref(), Some(crate::dialogs::place::KIND));
        let f = fields(app);
        cancel(app);
        (f["__documents"].clone(), f["__others"].clone())
    };
    assert_eq!(counted(&mut app, json!({"paths": [path]})), (json!(true), json!(false)));
    assert_eq!(counted(&mut app, json!({"paths": [path], "importer": "plugin.test.ui.placepdf"})), (json!(false), json!(true)));
    app.run("plugin.remove", json!({"id": "test.ui.placepdf"})).unwrap();
}

/// `file.place` with `importer` and `params` and no file asks for the files, and the Place dialog's
/// OK places the picked files with that importer and those parameters: files the picker gives by
/// their contents (the web) and by their paths. A pick without them places with neither, also while
/// a pick with them is open.
#[test]
fn a_pick_places_with_the_importer_and_params_given() {
    let dir = tmp_dir("placepick");
    let mut app = app();
    app.run("file.new", json!({"width": 400, "height": 300})).unwrap();
    let params = r#"{"density":{"type":"number","min":0,"max":10,"default":4}}"#;
    let manifest = tpl::importer("test.ui.placepick", r#"["svg"]"#, params).replace(r#""kind":"importer""#, r#""kind":"importer","place":true"#);
    install(&mut app, &tpl::when_given(&manifest, Given::Params, r#""density":7.0"#, RECT));
    let picker = scripted(&mut app);
    let ctx = crate::testing::ui_context();
    let with = json!({"importer": "plugin.test.ui.placepick", "params": {"density": 7}, "showImportOptions": false});
    let picked_files = |app: &VectorcraftApp| {
        let mut files = fields(app)["files"].clone();
        for file in files.as_array_mut().unwrap() {
            let source = file.as_object_mut().unwrap().remove("__pickedSource").expect("browser files keep their source identity");
            let token = source.as_str().unwrap();
            assert!(app.place.picked.iter().any(|(key, bytes)| key == token && bytes == b"?"));
        }
        files
    };

    // The web: the picker answers with the files' contents.
    app.run("file.place", with.clone()).unwrap();
    picker.answer_contents(&[("a.svg", b"?")]);
    poll(&mut app, &ctx);
    assert_eq!(picked_files(&app), json!([{"name": "a.svg", "importer": "plugin.test.ui.placepick", "params": {"density": 7}}]));
    let steps = app.session.active().unwrap().history.undo.len();
    try_confirm(&mut app).unwrap();
    assert_eq!(placed_group(&app).as_deref(), Some("a.svg"), "{}", app.ui.status);
    assert_eq!(app.session.active().unwrap().history.undo.len(), steps + 1);

    // The desktop: the picker answers with paths.
    let path = dir.join("b.svg");
    std::fs::write(&path, b"?").unwrap();
    let path = path.to_string_lossy().into_owned();
    app.run("file.place", with.clone()).unwrap();
    picker.answer(&[&path]);
    poll(&mut app, &ctx);
    assert_eq!(fields(&app)["files"], json!([{"path": path, "importer": "plugin.test.ui.placepick", "params": {"density": 7}}]));
    try_confirm(&mut app).unwrap();
    assert_eq!(placed_group(&app).as_deref(), Some("b.svg"), "{}", app.ui.status);

    app.run("file.place", json!({})).unwrap();
    picker.answer_contents(&[("c.svg", b"?")]);
    poll(&mut app, &ctx);
    assert_eq!(picked_files(&app), json!([{"name": "c.svg"}]));
    cancel(&mut app);

    // Two picks open at once: each one's files keep that pick's importer and parameters, also when
    // the later pick is answered first.
    app.run("file.place", with).unwrap();
    app.run("file.place", json!({})).unwrap();
    picker.answer_contents(&[("e.svg", b"?")]);
    poll(&mut app, &ctx);
    assert_eq!(picked_files(&app), json!([{"name": "e.svg"}]));
    cancel(&mut app);
    picker.answer_contents(&[("d.svg", b"?")]);
    poll(&mut app, &ctx);
    assert_eq!(picked_files(&app), json!([{"name": "d.svg", "importer": "plugin.test.ui.placepick", "params": {"density": 7}}]));
    try_confirm(&mut app).unwrap();
    assert_eq!(placed_group(&app).as_deref(), Some("d.svg"), "{}", app.ui.status);

    app.run("plugin.remove", json!({"id": "test.ui.placepick"})).unwrap();
}

/// The name of the one selected object when it is a group: what an importer places.
fn placed_group(app: &VectorcraftApp) -> Option<String> {
    let st = app.session.active()?;
    let [id] = st.selection.objects[..] else { return None };
    let n = st.doc.node(id)?;
    matches!(n.kind, vectorcraft_doc::NodeKind::Group { .. }).then(|| n.name.clone()).flatten()
}

/// Where only the start of a file can be read and the FreeHand limit is below the importers' (32-bit
/// builds), here 8 bytes, a longer file of an importer's extension is read up to the importer's
/// limit and refused past it, a FreeHand drawing is refused after the first read, and other files are read whole.
#[test]
fn an_importer_s_file_past_the_freehand_limit_needs_no_whole_file_reader() {
    let mut app = app();
    install(&mut app, &tpl::module(&tpl::importer("test.ui.reach", r#"["tur"]"#, "{}"), tpl::ECHO, "", 1));
    let reads = std::rc::Rc::new(std::cell::RefCell::new(Vec::new()));
    let log = reads.clone();
    app.services.read = Some(Box::new(|_| Err("the whole file was read".into())));
    app.services.read_head = Some(Box::new(move |path, max| {
        log.borrow_mut().push(max);
        let text = if path == "drawing.tur" { "AGD6 and more" } else { RECT };
        // A file that goes on in spaces past every limit.
        let more = if path == "huge.tur" { max } else { 0 };
        Ok(text.bytes().chain(std::iter::repeat_n(b' ', more)).take(max).collect())
    }));
    let reach = vectorcraft_plugins::import::MAX_INPUT_BYTES;
    for (name, read, maxes) in [
        ("large.tur", Ok(RECT.as_bytes().to_vec()), vec![9, reach + 1]),
        ("huge.tur", Err(vectorcraft_plugins::import::too_large().to_string()), vec![9, reach + 1]),
        ("drawing.tur", Err("the FreeHand file is larger than can be read".to_string()), vec![9]),
        ("other.unlisted", Err("the whole file was read".to_string()), vec![9]),
    ] {
        assert_eq!(crate::io::read_for_open(&app, name, 8), read, "{name}");
        assert_eq!(reads.take(), maxes, "{name}");
    }
    app.run("plugin.remove", json!({"id": "test.ui.reach"})).unwrap();
}
