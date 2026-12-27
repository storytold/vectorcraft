//! Generator plug-ins in Object › Plug-ins: listed with the filters, a generator with parameters
//! opens dialog `pluginGenerate`, whose OK draws new generated art, and Edit Generated Art… opens
//! it with a selected object's parameters and draws the object again. Each test installs a
//! generator of its own and removes it: plug-ins are process-wide.

use craft::menu::Node;
use serde_json::json;
use vectorcraft_engine::Session;
use vectorcraft_plugins::wat::{self as tpl, Given};

use super::tests_export::{cancel, fields, frame, kind, set, try_confirm, try_set};
use super::*;
use crate::Services;
use crate::VectorcraftApp;

/// The generator's art: a 10 pt square, and a 20 pt one when its `size` is 20.
const SMALL: &str = r#"{"objects":[{"type":"path","name":"Small","path":{"subpaths":[{"closed":true,"anchors":[{"p":[0,0]},{"p":[10,0]},{"p":[10,10]},{"p":[0,10]}]}]}}]}"#;
const BIG: &str = r#"{"objects":[{"type":"path","name":"Big","path":{"subpaths":[{"closed":true,"anchors":[{"p":[0,0]},{"p":[20,0]},{"p":[20,20]},{"p":[0,20]}]}]}}]}"#;

/// An app with a window, where the dialogs open, and generator `id` installed.
fn app(id: &str) -> VectorcraftApp {
    let mut app = crate::testing::windowed(VectorcraftApp::new(Session::new(), Services::default()));
    let manifest = tpl::generator(id, r#"{"size":{"type":"int","min":1,"max":100,"default":10}}"#);
    let wasm = wat::parse_str(tpl::when_given_else(&manifest, Given::Params, r#""size":20"#, BIG, SMALL)).unwrap();
    app.run("plugin.install", json!({"dataBase64": vectorcraft_format::base64_encode(&wasm)})).unwrap();
    app
}

/// The names of the art of generated art object `id`.
fn art(app: &VectorcraftApp, id: u64) -> Vec<String> {
    let st = app.session.doc().unwrap();
    let n = st.doc.node(vectorcraft_doc::NodeId(id)).unwrap();
    n.children().unwrap().iter().map(|c| c.name.clone().unwrap_or_default()).collect()
}

/// The undo steps of the active document.
fn steps(app: &VectorcraftApp) -> usize {
    app.session.doc().unwrap().history.undo.len()
}

#[test]
fn object_plug_ins_draws_and_edits_generated_art() {
    let mut app = app("test.ui.generator");
    let menu = plugin::object_menu();
    let listed = menu.iter().any(|n| {
        matches!(n, Node::Item(item) if item.command.id == "plugin.dialog"
            && item.label == "Test test.ui.generator…"
            && item.command.params["id"] == "test.ui.generator")
    });
    assert!(listed, "{menu:?}");
    let edit_listed =
        menu.iter().any(|n| matches!(n, Node::Item(item) if item.command.id == plugin::EDIT_COMMAND && item.label == plugin::EDIT_GENERATED));
    assert!(edit_listed, "{menu:?}");

    app.run("file.new", json!({"width": 300, "height": 300})).unwrap();
    assert!(!plugin::one_generated_selected(&app));
    app.run("plugin.dialog", json!({"id": "test.ui.generator"})).unwrap();
    assert_eq!(kind(&app).as_deref(), Some(plugin::GENERATE_KIND));
    assert_eq!(fields(&app)["size"].as_f64(), Some(10.0));
    frame(&mut app);
    try_confirm(&mut app).unwrap();
    assert!(kind(&app).is_none());
    assert!(plugin::one_generated_selected(&app));
    let id = app.session.doc().unwrap().selection.objects[0].0;
    let before = steps(&app);
    assert_eq!(art(&app, id), ["Small"]);

    // Edit Generated Art… shows the saved parameters; OK draws the art again as one undo step.
    app.run(plugin::EDIT_COMMAND, json!({})).unwrap();
    assert_eq!(kind(&app).as_deref(), Some(plugin::GENERATE_KIND));
    assert_eq!(fields(&app)["size"].as_f64(), Some(10.0));
    frame(&mut app);
    set(&mut app, "size", json!(20));
    try_confirm(&mut app).unwrap();
    assert!(kind(&app).is_none());
    assert_eq!(art(&app, id), ["Big"]);
    assert_eq!(steps(&app), before + 1);
    assert_eq!(app.session.doc().unwrap().history.undo.last().map(|s| s.label.as_str()), Some("Edit Generated Art"));

    // A value out of the parameter's range is refused, and Cancel leaves the art as it is.
    app.run(plugin::EDIT_COMMAND, json!({})).unwrap();
    frame(&mut app);
    assert_eq!(fields(&app)["size"].as_f64(), Some(20.0));
    assert!(try_set(&mut app, "size", json!(500)).is_err());
    cancel(&mut app);
    assert!(kind(&app).is_none());
    assert_eq!(art(&app, id), ["Big"]);
    assert_eq!(steps(&app), before + 1);

    // Without its plug-in, the object can't be drawn again: the error names it.
    app.run("plugin.remove", json!({"id": "test.ui.generator"})).unwrap();
    let e = app.run(plugin::EDIT_COMMAND, json!({})).unwrap_err();
    assert!(e.contains("“Test test.ui.generator” (test.ui.generator) isn't installed"), "{e}");
    assert!(kind(&app).is_none());
    assert_eq!(art(&app, id), ["Big"]);
}

#[test]
fn generator_dialog_validates_supplied_parameters_and_runs_an_empty_object() {
    for (id, with_parameters) in [("test.ui.generator.params", true), ("test.ui.generator.no_params", false)] {
        let mut app = app(id);
        if !with_parameters {
            let wasm = wat::parse_str(tpl::returning(&tpl::generator(id, "{}"), SMALL)).unwrap();
            app.run("plugin.install", json!({"dataBase64": vectorcraft_format::base64_encode(&wasm), "replace": true})).unwrap();
        }
        app.run("file.new", json!({"width": 300, "height": 300})).unwrap();
        let before = app.session.doc().unwrap().doc.clone();
        let undo = steps(&app);
        for params in [json!([]), json!("bad"), json!(false), json!(7), serde_json::Value::Null] {
            assert!(app.run("plugin.dialog", json!({"id": id, "params": params})).is_err(), "{params}");
            assert_eq!(app.session.doc().unwrap().doc, before);
            assert_eq!(steps(&app), undo);
            assert!(kind(&app).is_none());
        }
        app.run("plugin.dialog", json!({"id": id, "params": {}})).unwrap();
        assert!(kind(&app).is_none());
        assert_eq!(steps(&app), undo + 1);
        let selected = app.session.doc().unwrap().selection.objects[0].0;
        assert_eq!(art(&app, selected), ["Small"]);
        app.run("plugin.remove", json!({"id": id})).unwrap();
    }
}

#[test]
fn editing_generated_art_resolves_saved_parameters_after_an_update() {
    let id = "test.ui.generator.narrower";
    let mut app = app(id);
    app.run("file.new", json!({"width": 300, "height": 300})).unwrap();
    let generated = app.run("plugin.generate", json!({"id": id, "params": {"size": 80}})).unwrap()["id"].clone();
    let manifest = tpl::generator(
        id,
        r#"{"show":{"type":"bool","default":false},"size":{"type":"int","min":1,"max":20,"default":10,"visibleWhen":{"show":[true]}}}"#,
    );
    let module = wat::parse_str(tpl::returning(&manifest, BIG)).unwrap();
    app.run("plugin.install", json!({"dataBase64": vectorcraft_format::base64_encode(&module), "replace": true})).unwrap();
    app.run(plugin::EDIT_COMMAND, json!({"id": generated})).unwrap();
    assert_eq!(fields(&app)["size"].as_f64(), Some(20.0));
    frame(&mut app);
    let before = steps(&app);
    try_confirm(&mut app).unwrap();
    assert_eq!(steps(&app), before + 1);
    assert_eq!(art(&app, generated.as_u64().unwrap()), ["Big"]);
}

/// OK in a generator's dialog draws with the answers another version of it, installed meanwhile,
/// still takes, without the one of a parameter it lost. The dialog of Edit Generated Art… does the
/// same, and a parameter whose type changed takes its default rather than the object's saved value.
#[test]
fn a_generator_replaced_while_its_dialog_is_open_draws_with_what_it_still_takes() {
    let id = "test.ui.generator.replaced";
    let mut app = app(id);
    let install = |app: &mut VectorcraftApp, params: &str| {
        let module = wat::parse_str(tpl::when_given_else(&tpl::generator(id, params), Given::Params, r#""size":20"#, BIG, SMALL)).unwrap();
        app.run("plugin.install", json!({"dataBase64": vectorcraft_format::base64_encode(&module), "replace": true})).unwrap();
    };
    let wide = r#"{"size":{"type":"int","min":1,"max":100,"default":10},"turns":{"type":"int","min":1,"max":9,"default":3},"gone":{"type":"int","min":1,"max":100,"default":5}}"#;
    let narrow = r#"{"size":{"type":"int","min":1,"max":20,"default":10},"turns":{"type":"bool","default":true}}"#;
    install(&mut app, wide);
    app.run("file.new", json!({"width": 300, "height": 300})).unwrap();
    let saved = app.run("plugin.generate", json!({"id": id, "params": {"size": 10}})).unwrap()["id"].clone();
    assert_eq!(art(&app, saved.as_u64().unwrap()), ["Small"]);
    for edit in [false, true] {
        install(&mut app, wide);
        match edit {
            false => app.run("plugin.dialog", json!({"id": id})).unwrap(),
            true => app.run(plugin::EDIT_COMMAND, json!({"id": saved})).unwrap(),
        };
        frame(&mut app);
        set(&mut app, "size", json!(80));
        install(&mut app, narrow);
        let before = steps(&app);
        try_confirm(&mut app).unwrap();
        assert!(kind(&app).is_none());
        assert_eq!(steps(&app), before + 1, "edit: {edit}");
        let drawn = if edit { saved.as_u64().unwrap() } else { app.session.doc().unwrap().selection.objects[0].0 };
        assert_eq!(art(&app, drawn), ["Big"], "edit: {edit}");
        let info = app.run("plugin.generatedInfo", json!({"id": drawn})).unwrap();
        assert_eq!(info["params"], json!({"size": 20, "turns": true}), "edit: {edit}");
    }
    app.run("plugin.remove", json!({"id": id})).unwrap();
}

/// OK in the dialog of Edit Generated Art… after another version of the generator brought back
/// parameters the dialog has no row for: one the object's saved value no longer fits takes its
/// default, and one it fits keeps the saved value, brought into range.
#[test]
fn edited_art_whose_generator_brings_a_parameter_back_keeps_or_replaces_the_saved_value() {
    let id = "test.ui.generator.brought_back";
    let mut app = app(id);
    let install = |app: &mut VectorcraftApp, params: &str| {
        let module = wat::parse_str(tpl::when_given_else(&tpl::generator(id, params), Given::Params, r#""size":20"#, BIG, SMALL)).unwrap();
        app.run("plugin.install", json!({"dataBase64": vectorcraft_format::base64_encode(&module), "replace": true})).unwrap();
    };
    let size = r#""size":{"type":"int","min":1,"max":100,"default":10}"#;
    let int = |max: i32| format!(r#"{{"type":"int","min":1,"max":{max},"default":3}}"#);
    install(&mut app, &format!(r#"{{{size},"turns":{0},"rays":{0},"gone":{0}}}"#, int(9)));
    app.run("file.new", json!({"width": 300, "height": 300})).unwrap();
    let params = json!({"size": 10, "turns": 7, "rays": 8, "gone": 9});
    let saved = app.run("plugin.generate", json!({"id": id, "params": params})).unwrap()["id"].clone();

    install(&mut app, &format!("{{{size}}}"));
    app.run(plugin::EDIT_COMMAND, json!({"id": saved})).unwrap();
    assert!(fields(&app).get("turns").is_none(), "the dialog has no row for it");
    frame(&mut app);
    set(&mut app, "size", json!(20));
    install(&mut app, &format!(r#"{{{size},"turns":{{"type":"bool","default":true}},"rays":{}}}"#, int(5)));
    let before = steps(&app);
    try_confirm(&mut app).unwrap();
    assert!(kind(&app).is_none());
    assert_eq!(steps(&app), before + 1);
    assert_eq!(art(&app, saved.as_u64().unwrap()), ["Big"]);
    let info = app.run("plugin.generatedInfo", json!({"id": saved})).unwrap();
    assert_eq!(info["params"], json!({"size": 20, "turns": true, "rays": 5}));
    app.run("plugin.remove", json!({"id": id})).unwrap();
}

/// Edit Generated Art… is for one selected object: a generated art object selected with another
/// object is not. OK in its dialog draws the object of the document it was opened in: after another
/// document comes to the front, OK draws nothing there, closes the dialog and says why.
#[test]
fn edit_generated_art_is_for_one_object_of_the_document_it_opened_in() {
    let mut app = app("test.ui.generator2");
    let generate = |app: &mut VectorcraftApp| {
        app.run("plugin.generate", json!({"id": "test.ui.generator2", "params": {}})).unwrap();
        app.session.doc().unwrap().selection.objects[0].0
    };

    app.run("file.new", json!({"width": 300, "height": 300})).unwrap();
    let first = generate(&mut app);
    let square = app.run("shape.rectangle", json!({"x": 100, "y": 100, "width": 20, "height": 20})).unwrap();
    app.run("select.set", json!({"ids": [first, square["id"]]})).unwrap();
    assert!(!plugin::one_generated_selected(&app), "a generated art object and a rectangle");
    app.run("select.set", json!({"ids": [first]})).unwrap();
    assert!(plugin::one_generated_selected(&app));

    app.run(plugin::EDIT_COMMAND, json!({})).unwrap();
    frame(&mut app);
    set(&mut app, "size", json!(20));
    app.run("file.new", json!({"width": 300, "height": 300})).unwrap();
    let second = generate(&mut app);
    let before = steps(&app);
    app.ui.status.clear();
    try_confirm(&mut app).unwrap();
    assert!(kind(&app).is_none());
    assert!(app.ui.status.contains("the document it was prepared for is no longer active"), "{}", app.ui.status);
    assert_eq!(art(&app, second), ["Small"]);
    assert_eq!(steps(&app), before);
    app.run("document.activate", json!({"index": 0})).unwrap();
    assert_eq!(art(&app, first), ["Small"]);
    app.run("plugin.remove", json!({"id": "test.ui.generator2"})).unwrap();
}
