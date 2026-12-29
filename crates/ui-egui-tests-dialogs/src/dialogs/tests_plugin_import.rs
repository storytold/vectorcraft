//! Importer plug-ins in File › Open With and File › Open: listed by name under Open With, which
//! opens a file with the importer also when a built-in format reads its extension, and a file only
//! an importer reads is not read past the importer's input limit. Each test installs importers of
//! its own and removes them: plug-ins are process-wide, and an importer left installed would show
//! in other tests' Open dialog.

use std::sync::mpsc::Sender;

use craft::automation::ControlRequest;
use serde_json::json;
use vectorcraft_engine::Session;
use vectorcraft_engine::file_access::AutomationRoots;
use vectorcraft_plugins::wat::{self as tpl, Given};
use vectorcraft_ui_egui::testing::steps::AppSteps;

use super::tests_export::{cancel, fields, frame, kind, set, try_confirm};
use super::*;
use crate::Services;
use crate::VectorcraftApp;
use crate::tests::picks::{poll, scripted, scripted_browser};

include!("../../../ui-egui/src/tests/support/dialogs/tests_plugin_import.rs");

/// The extensions of the filter named `name` in the last request `requests` holds.
fn filter_exts(requests: &[craft::host::PickRequest], name: &str) -> Option<Vec<String>> {
    requests.last()?.filters.iter().find(|f| f.name == name).map(|f| f.extensions.clone())
}

/// Sends a request through the control channel and returns its reply.
fn request(app: &mut VectorcraftApp, tx: &Sender<ControlRequest>, method: &str, params: serde_json::Value) -> serde_json::Value {
    let ctx = app.ui_ctx().clone().unwrap();
    let (req, reply) = ControlRequest::new(method, params);
    tx.send(req).unwrap();
    app.run_control(&ctx);
    reply.try_recv().unwrap()
}

/// Open With lists an importer by name; it opens an `.svg` with the importer, where File › Open
/// keeps the built-in SVG reader.
#[test]
fn open_with_lists_importers_and_opens_a_file_with_one() {
    let dir = tmp_dir("with");
    let mut app = app();
    install(&mut app, &tpl::returning(&tpl::importer("test.ui.svgreader", r#"["svg","tui"]"#, "{}"), RECT));
    let menu = plugin::open_with_menu();
    let listed = menu.iter().any(|n| {
        matches!(n, craft::menu::Node::Item(item) if item.command.id == "file.openWith"
            && item.label == "Test test.ui.svgreader…"
            && item.command.params["importer"] == "plugin.test.ui.svgreader")
    });
    assert!(listed, "{menu:?}");

    let svg = dir.join("a.svg");
    std::fs::write(&svg, r#"<svg xmlns="http://www.w3.org/2000/svg" width="50" height="40"><rect width="10" height="10"/></svg>"#).unwrap();
    let svg = svg.to_string_lossy().into_owned();
    crate::io::open_path(&mut app, &svg).unwrap();
    assert_eq!(artboard(&app), (0.0, 0.0, 50.0, 40.0), "File › Open: the built-in SVG reader");
    app.ui.recent_files.clear();
    let r = app.run("file.openWith", json!({"importer": "plugin.test.ui.svgreader", "path": svg})).unwrap();
    assert_eq!(r["format"], "plugin.test.ui.svgreader");
    assert_eq!(artboard(&app), (10.0, 20.0, 110.0, 70.0), "Open With: the importer");
    assert_eq!(app.session.documents().len(), 2);
    assert_eq!(app.ui.recent_files, std::slice::from_ref(&svg), "Open With adds the file to Open Recent");
    // `app.open {importer}` (MCP's open_file) opens as Open With does.
    let r = control(&mut app, json!({"path": svg, "importer": "plugin.test.ui.svgreader"}));
    assert_eq!(r["result"]["format"], "plugin.test.ui.svgreader", "{r}");
    assert_eq!(app.session.documents().len(), 3);

    // With a read root, the importer opens a file in it and none beside it.
    let root = dir.join("root");
    std::fs::create_dir(&root).unwrap();
    std::fs::copy(&svg, root.join("a.svg")).unwrap();
    let (tx, rx) = std::sync::mpsc::channel();
    let mut confined = self::app().with_control(rx).with_automation_roots(AutomationRoots::new(&[&root], &[]).unwrap());
    let inside = root.join("a.svg");
    for (path, allowed) in [(svg.as_str(), false), (inside.to_str().unwrap(), true)] {
        let params = json!({"importer": "plugin.test.ui.svgreader", "path": path});
        for (method, params) in [("engine.execute", json!({"command": "file.openWith", "params": params})), ("app.open", params)] {
            let r = request(&mut confined, &tx, method, params);
            if allowed {
                assert_eq!(r["result"]["format"], "plugin.test.ui.svgreader", "{method}: {r}");
            } else {
                assert!(r["error"].as_str().is_some_and(|e| e.contains("outside the read root")), "{method}: {r}");
            }
        }
    }

    // An importer is not a filter: Object › Plug-ins' command says where it is.
    let e = app.run("plugin.dialog", json!({"id": "test.ui.svgreader"})).unwrap_err();
    assert!(e.contains("is an importer (File › Open With)"), "{e}");
    let e = app.run("file.openWith", json!({"path": svg})).unwrap_err();
    assert!(e.contains("missing `importer`"), "{e}");
    app.run("plugin.remove", json!({"id": "test.ui.svgreader"})).unwrap();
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

/// A file only an importer reads opens wherever it is dropped, also when an exporter lists its
/// extension; a file File › Place reads is still placed on the canvas.
#[test]
fn a_dropped_file_only_an_importer_reads_opens() {
    use crate::place::{DropSpot, DropTarget};
    let mut app = app();
    app.run("file.new", json!({"width": 400, "height": 300})).unwrap();
    app.view_mut().unwrap().rect = egui::Rect::from_min_size(egui::pos2(0.0, 0.0), egui::vec2(800.0, 600.0));
    let on_canvas = DropSpot::Canvas(craft_geom::Point::new(400.0, 300.0));
    let placed = |app: &VectorcraftApp, name, spot| matches!(app.drop_target(name, spot, false), DropTarget::Place(_));
    assert!(placed(&app, "a.tud", on_canvas), "no importer lists the extension yet");

    install(&mut app, &tpl::module(&tpl::importer("test.ui.dropped", r#"["tud","tus","png"]"#, "{}"), tpl::ECHO, "", 1));
    install(&mut app, &tpl::module(&tpl::exporter("test.ui.dropshare", r#"["tus"]"#, "{}"), tpl::ECHO, "", 1));
    for name in ["a.tud", "A.TUD", "a.tus"] {
        assert_eq!(app.drop_target(name, on_canvas, false), DropTarget::Open, "{name} on the canvas");
        assert_eq!(app.drop_target(name, DropSpot::Unknown, false), DropTarget::Open, "{name} without a position");
    }
    assert!(placed(&app, "a.png", on_canvas), "File › Place reads the extension");
    assert!(placed(&app, "a.png", DropSpot::Unknown));

    app.run("plugin.remove", json!({"id": "test.ui.dropped"})).unwrap();
    app.run("plugin.remove", json!({"id": "test.ui.dropshare"})).unwrap();
}

/// A file only an importer that places its files reads, dropped on the canvas, is placed there as
/// one group by that importer, as one undo step; dropped where the platform gives no position, it
/// opens as its own document, as a vector file does.
#[test]
fn a_dropped_file_a_placing_importer_reads_is_placed_on_the_canvas() {
    use crate::place::{DropSpot, DropTarget, drop_files};
    let mut app = app();
    app.run("file.new", json!({"width": 400, "height": 300})).unwrap();
    app.view_mut().unwrap().rect = egui::Rect::from_min_size(egui::pos2(0.0, 0.0), egui::vec2(800.0, 600.0));
    let on_canvas = DropSpot::Canvas(craft_geom::Point::new(400.0, 300.0));
    let manifest = tpl::importer("test.ui.dropplace", r#"["tdp"]"#, "{}").replace(r#""kind":"importer""#, r#""kind":"importer","place":true"#);
    assert!(manifest.contains(r#""place":true"#), "{manifest}");
    install(&mut app, &tpl::returning(&manifest, RECT));

    let target = app.drop_target("Drawing.tdp", on_canvas, false);
    assert!(matches!(target, DropTarget::Place(_)), "{target:?}");
    assert_eq!(app.drop_target("Drawing.tdp", DropSpot::Unknown, false), DropTarget::Open);
    let steps = app.session.active().unwrap().history.undo.len();
    drop_files(&mut app, vec![(target, ("Drawing.tdp".into(), None, b"?".to_vec()))]);
    let st = app.session.active().unwrap();
    assert_eq!(st.history.undo.len(), steps + 1, "one undo step");
    let [id] = st.selection.objects[..] else { panic!("one placed object: {:?}", st.selection.objects) };
    let n = st.doc.node(id).unwrap();
    assert!(matches!(n.kind, vectorcraft_doc::NodeKind::Group { .. }) && n.name.as_deref() == Some("Drawing.tdp"), "{n:?}");

    app.run("plugin.remove", json!({"id": "test.ui.dropplace"})).unwrap();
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

/// The extensions File › Open's filters leave out of importers' (`fileio::opens_as_other`) are the
/// ones File › Open installs, imports, checks or loads as something other than a document.
#[test]
fn importer_filters_leave_out_what_file_open_opens_as_something_else() {
    use vectorcraft_engine::cmd::{self, fileio};
    let lists: [&[&str]; _] = [
        cmd::plugin::EXTS,
        cmd::shortcutset::EXTS,
        cmd::scripts::EXTS,
        cmd::flatten::PRESET_EXTS,
        cmd::pdfcmds::PRESET_EXTS,
        cmd::printpresets::PRESET_EXTS,
        cmd::perspgrid::PRESET_EXTS,
        fileio::SCREEN_EXPORT_PRESET_EXTS,
        cmd::compositefonts::EXTS,
        cmd::mojikumi_sets::EXTS,
        cmd::library::LIBRARY_EXTS,
        cmd::swatchlib::LIBRARY_EXTS,
    ];
    for ext in lists.iter().flat_map(|l| l.iter().copied()).chain([vectorcraft_doc::style_libs::STYLES_EXT]) {
        assert!(crate::io::opens_as(&format!("a.{ext}")).is_some(), "{ext}");
        assert!(fileio::opens_as_other(ext), "{ext}");
    }
    for ext in ["svg", "tcl", "pdf"] {
        assert!(crate::io::opens_as(&format!("a.{ext}")).is_none() && !fileio::opens_as_other(ext), "{ext}");
    }
    // File › Open's dialog lists an importer's `.tuo` but not its `.ase` (a swatch library there).
    let mut app = app();
    install(&mut app, &tpl::module(&tpl::importer("test.ui.claimed", r#"["tuo","ase"]"#, "{}"), tpl::ECHO, "", 1));
    let picker = scripted(&mut app);
    let _ = app.run("file.open", json!({}));
    let requests = picker.requests();
    let own = filter_exts(&requests, "Test test.ui.claimed");
    assert_eq!(own, Some(vec!["tuo".to_string()]), "{:?}", requests.last().map(|r| &r.filters));
    let all = requests.last().and_then(|r| r.filters.first()).expect("File › Open lists file types");
    assert!(!all.extensions.iter().any(|e| e == "ase"), "All readable files: {all:?}");
    app.run("plugin.remove", json!({"id": "test.ui.claimed"})).unwrap();
}

/// File › Open reads a file of an extension only an importer lists, and refuses one past the
/// importer's input limit before reading it, as Open With does.
#[test]
fn file_open_refuses_an_importer_s_file_past_the_limit_before_reading_it() {
    let dir = tmp_dir("limit");
    let mut app = app();
    install(&mut app, &tpl::module(&tpl::importer("test.ui.big", r#"["tub"]"#, "{}"), tpl::ECHO, "", 1));
    let small = dir.join("small.tub");
    std::fs::write(&small, RECT).unwrap();
    crate::io::open_path(&mut app, &small.to_string_lossy()).unwrap();
    assert_eq!(artboard(&app), (10.0, 20.0, 110.0, 70.0));

    let big = dir.join("big.tub");
    std::fs::File::create(&big).unwrap().set_len(vectorcraft_plugins::import::MAX_INPUT_BYTES as u64 + 1).unwrap();
    let big = big.to_string_lossy().into_owned();
    let e = crate::io::open_path(&mut app, &big).unwrap_err();
    assert!(e.contains("larger than"), "{e}");
    let e = app.run("file.openWith", json!({"importer": "plugin.test.ui.big", "path": big})).unwrap_err();
    assert!(e.contains("larger than"), "{e}");
    assert_eq!(app.session.documents().len(), 1);
    app.run("plugin.remove", json!({"id": "test.ui.big"})).unwrap();
    let _ = std::fs::remove_dir_all(&dir);
}

/// Where only the start of a file can be read, File › Open looks at an importer's file up to the
/// importer's input limit first, or up to the FreeHand limit where that is smaller (32-bit builds).
/// A file that ends within it is not read a second time.
#[test]
fn file_open_reads_an_importer_s_file_within_the_limit_once() {
    let mut app = app();
    install(&mut app, &tpl::module(&tpl::importer("test.ui.once", r#"["tuo"]"#, "{}"), tpl::ECHO, "", 1));
    let reads = std::rc::Rc::new(std::cell::RefCell::new(Vec::new()));
    let log = reads.clone();
    app.services.read = Some(Box::new(|_| Err("the whole file was read again".into())));
    app.services.read_head = Some(Box::new(move |_, max| {
        log.borrow_mut().push(max);
        Ok(RECT.bytes().take(max).collect())
    }));
    crate::io::open_path(&mut app, "small.tuo").unwrap();
    assert_eq!(artboard(&app), (10.0, 20.0, 110.0, 70.0));
    let first = vectorcraft_plugins::import::MAX_INPUT_BYTES.min(vectorcraft_engine::cmd::fileio::freehand_input_limit());
    assert_eq!(*reads.borrow(), [first + 1]);
    app.run("plugin.remove", json!({"id": "test.ui.once"})).unwrap();
}
