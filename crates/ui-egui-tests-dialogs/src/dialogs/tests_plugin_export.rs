//! Exporter plug-ins in File › Export › Export As: listed by name among the built-in formats, written
//! whole (Use Artboards is not theirs to apply), and their parameters asked for once the file is
//! picked. Each test installs exporters of its own and removes them: plug-ins are process-wide, and
//! a format left installed would show in other tests' Export As.

use serde_json::{Value, json};
use vectorcraft_plugins::wat::{self as tpl, Echo};
use vectorcraft_ui_egui::testing::steps::AppSteps;

use super::tests_export::{Written, answer_saves, app, app_saving, fields, frame, kind, names, set, try_confirm};
use super::*;
use crate::VectorcraftApp;

include!("../../../ui-egui/src/tests/support/dialogs/tests_plugin_export.rs");

/// Export As waits for a loading exporter when its format is requested or remembered.
/// A built-in format opens while the exporter loads.
#[test]
fn export_as_waits_for_a_loading_exporter_when_its_format_is_requested_or_remembered() {
    let id = "test.ui.exportloading";
    let dir = vectorcraft_testkit::TempDir::new("export-as-loading");
    let module = tpl::echo_exporter(&tpl::exporter(id, r#"["tul"]"#, "{}"), Echo::Params);
    std::fs::write(dir.join(format!("{id}.wasm")), wat::parse_str(&module).unwrap()).unwrap();
    let plugin_format = format!("plugin.{id}");
    // Record whether the exporter is loading before and after opening, and which format opens.
    let open = |params: Value, remember_exporter: bool| {
        let (mut app, written) = app(1);
        if remember_exporter {
            app.session.prefs.background_export = false;
            install(&mut app, &module);
            app.run("file.exportAs", json!({"format": plugin_format})).unwrap();
            try_confirm(&mut app).unwrap();
            assert_eq!(names(&written), ["/out/Untitled-1.tul"]);
            app.run("plugin.remove", json!({"id": id})).unwrap();
            app.run("file.exportAs", json!({})).unwrap();
            assert_eq!(fields(&app)["format"], "png");
            super::tests_export::cancel(&mut app);
        }
        app.session.load_plugins_in_background(true);
        app.session.attach_plugin_store(dir.to_path_buf());
        let before = app.session.plugins_loading();
        let opened = app.run("file.exportAs", params);
        let after = app.session.plugins_loading();
        app.session.finish_plugin_loads();
        vectorcraft_plugins::registry::remove(id);
        opened.map(|_| (before, after, fields(&app)["format"].clone()))
    };
    assert_eq!(open(json!({"format": "tul"}), false).unwrap(), (true, false, json!(plugin_format)));
    assert_eq!(open(json!({"format": "svg"}), false).unwrap(), (true, true, json!("svg")));
    assert_eq!(open(json!({}), true).unwrap(), (true, false, json!(plugin_format)));
}

/// If the chosen exporter is removed, confirming keeps Export As open so another format can be chosen.
#[test]
fn export_as_refuses_to_confirm_after_the_chosen_exporter_is_removed() {
    let (mut app, written) = app_saving(1, |_| panic!("a removed format must not open the save dialog"));
    let id = "test.ui.exportremoved";
    let format = format!("plugin.{id}");
    install(&mut app, &tpl::echo_exporter(&tpl::exporter(id, r#"["tur"]"#, "{}"), Echo::Params));
    app.run("file.exportAs", json!({"format": format})).unwrap();
    assert_eq!(fields(&app)["format"], format);
    app.run("plugin.remove", json!({"id": id})).unwrap();

    assert_eq!(try_confirm(&mut app).unwrap_err(), "This plug-in is no longer installed.");
    assert_eq!(kind(&app).as_deref(), Some("exportAs"));
    assert!(names(&written).is_empty());
}

/// An exporter with parameters asks for them once the file is picked, and writes with them.
#[test]
fn an_exporter_with_parameters_asks_for_them_once_the_file_is_picked() {
    let (mut app, written) = app(1);
    let params = r#"{"density":{"type":"number","min":0,"max":10,"default":4}}"#;
    install(&mut app, &tpl::echo_exporter(&tpl::exporter("test.ui.params", r#"["tup"]"#, params), Echo::Params));
    // Asked for by its extension, as agents may.
    app.run("file.exportAs", json!({"format": "tup"})).unwrap();
    assert_eq!(fields(&app)["format"], "plugin.test.ui.params");
    try_confirm(&mut app).unwrap();
    assert_eq!(kind(&app).as_deref(), Some(plugin::EXPORT_KIND));
    assert_eq!(fields(&app)["density"], json!(4.0));
    assert!(written.borrow().is_empty(), "nothing written before Export");
    frame(&mut app);
    set(&mut app, "density", json!(7));
    try_confirm(&mut app).unwrap();
    assert!(kind(&app).is_none());
    assert_eq!(names(&written), ["/out/Untitled-1.tup"]);
    let mut sent: Value = serde_json::from_slice(&written.borrow()[0].1).unwrap();
    for key in ["fuel", "timeMs"] {
        assert!(sent["_context"].as_object_mut().unwrap().remove(key).is_some_and(|f| f.as_u64().is_some()), "{key}: {sent}");
    }
    assert_eq!(sent, json!({"density": 7.0, "_context": {"mode": "export", "extension": "tup", "name": "Untitled-1"}}));
    app.run("plugin.remove", json!({"id": "test.ui.params"})).unwrap();
}

/// Export As run at once, with Background Export off, gives a heavy exporter its heavy budget: it
/// writes its file where a plain exporter of the same work is stopped and writes nothing.
#[test]
fn a_heavy_exporter_run_at_once_gets_its_heavy_budget() {
    let (mut app, written) = app(1);
    app.session.prefs.background_export = false;
    let limits = vectorcraft_plugins::Limits { fuel_per_byte: 0, export_fuel: 500_000, heavy_export_fuel: 100_000_000, ..Default::default() };
    let plain = tpl::exporter("test.ui.plain", r#"["tup"]"#, "{}");
    let heavy = tpl::exporter("test.ui.heavy", r#"["tuh"]"#, "{}").replace(r#""kind":"exporter""#, r#""kind":"exporter","budget":"heavy""#);
    for manifest in [&plain, &heavy] {
        let wasm = wat::parse_str(tpl::spinning(manifest, 1_000_000, r#"{"dataBase64":"SGk="}"#)).unwrap();
        vectorcraft_plugins::registry::install(vectorcraft_plugins::Plugin::load(&wasm, limits.clone()).unwrap()).unwrap();
    }
    let e = crate::io::export(&mut app, Some("plugin.test.ui.plain"), Some("/out/plain.tup".into()), &Value::Null).unwrap_err();
    assert!(e.contains("instruction budget"), "{e}");
    assert!(written.borrow().is_empty(), "nothing written");
    crate::io::export(&mut app, Some("plugin.test.ui.heavy"), Some("/out/heavy.tuh".into()), &Value::Null).unwrap();
    assert_eq!(names(&written), ["/out/heavy.tuh"]);
    for id in ["test.ui.plain", "test.ui.heavy"] {
        app.run("plugin.remove", json!({"id": id})).unwrap();
    }
}

/// [`app`] with a second drawing that has no ellipse, the first active and saved in `dir`, so it
/// closes without asking and can be reverted.
fn two_drawings(dir: &vectorcraft_testkit::TempDir) -> (VectorcraftApp, Written) {
    let (mut app, written) = app(1);
    app.services.read = Some(Box::new(|path| std::fs::read(path).map_err(|e| e.to_string())));
    app.services.write = Some(Box::new(|path, bytes| std::fs::write(path, bytes).map_err(|e| e.to_string())));
    app.run("file.saveAs", json!({"path": dir.join("first.vectorcraft")})).unwrap();
    let w = written.clone();
    app.services.write = Some(Box::new(move |p: &str, b: &[u8]| {
        w.borrow_mut().push((p.to_string(), b.to_vec()));
        Ok(())
    }));
    app.run("file.new", json!({"width": 60, "height": 40})).unwrap();
    app.run("document.activate", json!({"index": 0})).unwrap();
    (app, written)
}

/// Installs exporter `id` (extension `tus`), which has parameters and writes the document it is
/// handed.
fn install_source_exporter(app: &mut VectorcraftApp, id: &str) {
    let params = r#"{"density":{"type":"number","min":0,"max":10,"default":4}}"#;
    install(app, &tpl::echo_exporter(&tpl::exporter(id, r#"["tus"]"#, params), Echo::Input));
}

/// Export As with exporter `id`, up to its parameters dialog, opened on the active drawing.
fn open_source_exporter(app: &mut VectorcraftApp, id: &str) {
    app.run("file.exportAs", json!({"format": format!("plugin.{id}")})).unwrap();
    try_confirm(app).unwrap();
    assert_eq!(kind(app).as_deref(), Some(plugin::EXPORT_KIND));
    frame(app);
}

/// The exporter's files.
fn exported(written: &Written) -> Vec<(String, Vec<u8>)> {
    written.borrow().iter().filter(|(p, _)| p.ends_with(".tus")).cloned().collect()
}

/// Export writes the drawing the dialog opened on, made active again, not the one active when
/// Export is pressed.
#[test]
fn an_exporter_writes_the_drawing_its_dialog_opened_on() {
    let dir = vectorcraft_testkit::TempDir::new("plugin-export-opening-drawing");
    let (mut app, written) = two_drawings(&dir);
    let id = "test.ui.opening";
    install_source_exporter(&mut app, id);
    open_source_exporter(&mut app, id);
    app.run("document.activate", json!({"index": 1})).unwrap();
    frame(&mut app);
    try_confirm(&mut app).unwrap();
    assert!(kind(&app).is_none());
    assert_eq!(app.session.active_index(), Some(0), "the opening drawing is active again");
    // The second drawing, exported from its own dialog, is another file.
    app.run("document.activate", json!({"index": 1})).unwrap();
    open_source_exporter(&mut app, id);
    try_confirm(&mut app).unwrap();
    let files = exported(&written);
    assert_eq!(files.len(), 2, "{:?}", files.iter().map(|(p, _)| p).collect::<Vec<_>>());
    assert_ne!(files[0].1, files[1].1, "the first export wrote the first drawing, not the second");
    app.run("plugin.remove", json!({"id": id})).unwrap();
}

/// A drawing reverted or closed while its exporter's dialog was open is not exported, and the
/// status bar says why, in English whatever language the interface has; the drawing active then is not
/// exported either.
#[test]
fn an_exporter_writes_nothing_once_its_drawing_is_reverted_or_closed() {
    for close in [false, true] {
        let dir = vectorcraft_testkit::TempDir::new("plugin-export-reverted-drawing");
        let (mut app, written) = two_drawings(&dir);
        let id = if close { "test.ui.closed" } else { "test.ui.reverted" };
        install_source_exporter(&mut app, id);
        open_source_exporter(&mut app, id);
        if close {
            app.run("document.activate", json!({"index": 1})).unwrap();
            app.run("file.close", json!({"index": 0})).unwrap();
            assert_eq!(app.session.documents().len(), 1, "the saved drawing closes without asking");
        } else {
            app.run("shape.rectangle", json!({"x": 2, "y": 2, "width": 10, "height": 10})).unwrap();
            app.run("file.revert", json!({"confirmed": true})).unwrap();
        }
        frame(&mut app);
        app.session.prefs.interface_language = "sv".into();
        let confirmed = try_confirm(&mut app);
        crate::i18n::set_current(crate::i18n::Lang::EN);
        confirmed.unwrap();
        assert!(kind(&app).is_none());
        assert!(exported(&written).is_empty(), "nothing exported");
        let said = if close { "closed" } else { "reverted" };
        assert_eq!(app.ui.status, format!("The drawing was {said} while its export options were open"));
        app.run("plugin.remove", json!({"id": id})).unwrap();
    }
}

/// A plug-in that declines keeps nothing written and says why.
#[test]
fn a_declining_exporter_writes_nothing() {
    let (mut app, written) = app(1);
    install(&mut app, &tpl::returning(&tpl::exporter("test.ui.declines", r#"["tud"]"#, "{}"), r#"{"error":"Nothing to plot."}"#));
    app.run("file.exportAs", json!({"format": "plugin.test.ui.declines"})).unwrap();
    let r = try_confirm(&mut app);
    assert!(written.borrow().is_empty());
    let said = r.err().unwrap_or_default() + &app.ui.status;
    assert!(said.contains("Nothing to plot."), "{said}");
    app.run("plugin.remove", json!({"id": "test.ui.declines"})).unwrap();
}

/// Export options that aren't an object are none: the exporter is still told the file it writes,
/// by its name and extension (here the second it lists), not the document's name and its first.
#[test]
fn an_exporter_is_told_its_file_whatever_the_options_are() {
    let (mut app, written) = app_saving(1, |_| "/out/plotter-job.tnb".into());
    install(&mut app, &tpl::echo_exporter(&tpl::exporter("test.ui.nulloptions", r#"["tna","tnb"]"#, "{}"), Echo::Params));
    crate::io::export(&mut app, Some("plugin.test.ui.nulloptions"), None, &Value::Null).unwrap();
    answer_saves(&mut app);
    assert_eq!(names(&written), ["/out/plotter-job.tnb"]);
    let mut sent: Value = serde_json::from_slice(&written.borrow()[0].1).unwrap();
    for key in ["fuel", "timeMs"] {
        assert!(sent["_context"].as_object_mut().unwrap().remove(key).is_some_and(|f| f.as_u64().is_some()), "{key}: {sent}");
    }
    assert_eq!(sent, json!({"_context": {"mode": "export", "extension": "tnb", "name": "plotter-job"}}));
    app.run("plugin.remove", json!({"id": "test.ui.nulloptions"})).unwrap();
}
