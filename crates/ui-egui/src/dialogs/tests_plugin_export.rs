//! Exporter plug-ins in File › Export › Export As: listed by name among the built-in formats, written
//! whole (Use Artboards is not theirs to apply), and their parameters asked for once the file is
//! picked. Each test installs exporters of its own and removes them: plug-ins are process-wide, and
//! a format left installed would show in other tests' Export As.

use serde_json::json;
use vectorcraft_plugins::wat as tpl;

use super::tests_export::{app, fields, frame, kind, names, try_confirm, try_set};
use super::*;
use crate::VectorcraftApp;

include!("../tests/support/dialogs/tests_plugin_export.rs");

/// Export As lists an exporter by name among the built-in formats and writes its file of the whole
/// document (Use Artboards greyed out), with the exporter's warnings in the status bar.
#[test]
fn export_as_lists_exporters_and_writes_their_file_whole() {
    let (mut app, written) = app(2);
    install(&mut app, &tpl::returning(&tpl::exporter("test.ui.whole", r#"["tuw"]"#, "{}"), r#"{"dataBase64":"SGk=","warnings":["a note"]}"#));
    // By name, ignoring letter case: "Test test.ui.whole" comes between Targa and TIFF.
    let formats = export_as::formats();
    let listed: Vec<&str> = formats.iter().map(|f| f.id).collect();
    let at = |id: &str| listed.iter().position(|l| *l == id).unwrap_or_else(|| panic!("{id} is not listed: {listed:?}"));
    assert!(at("tga") < at("plugin.test.ui.whole") && at("plugin.test.ui.whole") < at("tiff"), "{listed:?}");
    assert!(formats.iter().map(|f| f.label.to_lowercase()).is_sorted(), "{listed:?}");
    // It isn't a filter: Object › Plug-ins' command says where it is.
    let e = app.run("plugin.dialog", json!({"id": "test.ui.whole"})).unwrap_err();
    assert!(e.contains("is an exporter (File › Export › Export As…)"), "{e}");

    app.run("file.exportAs", json!({"format": "plugin.test.ui.whole"})).unwrap();
    assert_eq!(kind(&app).as_deref(), Some("exportAs"));
    assert_eq!(fields(&app)["format"], "plugin.test.ui.whole");
    // Use Artboards is greyed out and doesn't apply: one file of the whole document.
    assert!(try_set(&mut app, "useArtboards", json!(true)).is_err(), "Use Artboards is greyed out");
    frame(&mut app);
    try_confirm(&mut app).unwrap();
    assert!(kind(&app).is_none(), "an exporter without parameters writes at once");
    assert_eq!(names(&written), ["/out/Untitled-1.tuw"]);
    assert_eq!(written.borrow()[0].1, b"Hi");
    assert!(app.ui.status.contains("a note"), "{}", app.ui.status);
    app.run("plugin.remove", json!({"id": "test.ui.whole"})).unwrap();
}

/// Export As with an explicit path checks the exporter's parameter names before writing the file.
#[test]
fn export_as_with_path_checks_exporter_parameter_names() {
    let (mut app, written) = app(1);
    let params = r#"{"density":{"type":"number","min":0,"max":10,"default":4}}"#;
    let manifest = tpl::exporter("test.ui.exportparam", r#"["tuep"]"#, params);
    install(&mut app, &tpl::returning(&manifest, r#"{"dataBase64":"SGk="}"#));

    let path = "/out/Art.tuep";
    let result = app.run("file.exportAs", json!({"path": path, "params": {"densty": 2}}));
    assert!(written.borrow().is_empty());
    assert!(kind(&app).is_none());
    let error = result.unwrap_err();
    assert!(error.contains("unknown parameter `params.densty`; did you mean `params.density`?"), "{error}");

    app.run("file.exportAs", json!({"path": path, "params": {"density": 2}})).unwrap();
    assert_eq!(names(&written), [path]);
    assert_eq!(written.borrow()[0].1, b"Hi");
    app.run("plugin.remove", json!({"id": "test.ui.exportparam"})).unwrap();
}

/// An exporter replaced while its parameters are asked for, by a version without one of them, writes the file with the
/// parameters it still takes.
#[test]
fn export_as_gives_a_replaced_exporter_the_parameters_it_takes() {
    let (mut app, written) = app(1);
    let density = r#""density":{"type":"number","min":0,"max":10,"default":4}"#;
    let exporter = |params: &str| tpl::returning(&tpl::exporter("test.ui.exportreplaced", r#"["tuy"]"#, params), r#"{"dataBase64":"SGk="}"#);
    install(&mut app, &exporter(&format!(r#"{{{density},"old":{{"type":"bool"}}}}"#)));
    app.run("file.exportAs", json!({"format": "plugin.test.ui.exportreplaced"})).unwrap();
    frame(&mut app);
    try_confirm(&mut app).unwrap();
    assert_eq!(kind(&app).as_deref(), Some(plugin::EXPORT_KIND));
    frame(&mut app);
    let wasm = wat::parse_str(exporter(&format!("{{{density}}}"))).unwrap();
    app.run("plugin.install", json!({"dataBase64": vectorcraft_format::base64_encode(&wasm), "replace": true})).unwrap();
    try_confirm(&mut app).unwrap();
    assert_eq!(names(&written), ["/out/Untitled-1.tuy"], "{}", app.ui.status);
    app.run("plugin.remove", json!({"id": "test.ui.exportreplaced"})).unwrap();
}
