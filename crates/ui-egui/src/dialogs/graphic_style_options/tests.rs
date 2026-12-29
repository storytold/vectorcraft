use serde_json::json;

use super::super::tests_warp::{accept, set, windowed};
use super::*;
use crate::VectorcraftApp;
use craft::ui::dialog::DialogId;
use vectorcraft_engine::Session;

fn app() -> VectorcraftApp {
    let mut app = windowed(VectorcraftApp::new(Session::new(), Default::default()));
    app.run("file.new", json!({"width": 200, "height": 200})).unwrap();
    app.run("shape.rectangle", json!({"x": 0, "y": 0, "width": 50, "height": 50})).unwrap();
    app
}

fn names(app: &VectorcraftApp) -> Vec<String> {
    app.session.active().unwrap().doc.graphic_styles.iter().map(|g| g.name.clone()).collect()
}

/// The keys of the open dialogs, the top one last.
fn open_keys(app: &VectorcraftApp) -> Vec<Option<String>> {
    crate::tests::picks::open_dialogs(app).into_iter().map(|d| d.key).collect()
}

/// The open Graphic Style Options.
fn options(app: &VectorcraftApp) -> DialogId {
    crate::tests::picks::open_dialogs(app).into_iter().find(|d| d.key.as_deref() == Some(KIND)).map(|d| d.id).expect("Graphic Style Options is open")
}

#[test]
fn names_a_new_style_then_renames_it() {
    let mut app = app();
    app.run("ui.graphicStyleOptions", json!({})).unwrap();
    assert_eq!(open_keys(&app), [Some(KIND.to_string())]);
    let id = options(&app);
    set(&app, id, "name", json!("Glow"));
    accept(&mut app, id);
    assert!(open_keys(&app).is_empty() && names(&app).last().unwrap() == "Glow");

    app.run("ui.graphicStyleOptions", json!({"name": "Glow"})).unwrap();
    let id = options(&app);
    set(&app, id, "name", json!("Sunshine"));
    accept(&mut app, id);
    assert_eq!(open_keys(&app), [Some(KIND.to_string())], "a taken name keeps the dialog open");
    assert!(!names(&app).iter().any(|n| n == "Glow copy"));
    set(&app, id, "name", json!("Halo"));
    accept(&mut app, id);
    assert_eq!(names(&app).last().unwrap(), "Halo");
    assert!(app.run("ui.graphicStyleOptions", json!({"name": "nope"})).is_err());
}

#[test]
fn renaming_a_style_does_not_change_a_matching_name_in_another_drawing() {
    let mut app = app();
    app.run("graphicStyle.new", json!({"name": "Twin"})).unwrap();
    app.run("file.new", json!({"width": 200, "height": 200})).unwrap();
    app.run("shape.rectangle", json!({"x": 10, "y": 10, "width": 30, "height": 30})).unwrap();
    app.run("graphicStyle.new", json!({"name": "Twin"})).unwrap();
    let activate = |app: &mut VectorcraftApp, index| app.run("document.activate", json!({"index": index})).unwrap();
    let other = names(&app);
    let undo = app.session.active().unwrap().history.undo.len();

    activate(&mut app, 0);
    open(&mut app, Some("Twin")).unwrap();
    let id = options(&app);
    set(&app, id, "name", json!("Source style"));
    activate(&mut app, 1);
    accept(&mut app, id);
    assert_eq!(names(&app), other);
    assert_eq!(app.session.active().unwrap().history.undo.len(), undo);
    assert_eq!(options(&app), id);

    activate(&mut app, 0);
    accept(&mut app, id);
    assert!(names(&app).iter().any(|name| name == "Source style"));
}

#[test]
fn graphic_style_options_leave_restored_definitions_alone() {
    for action in ["rename", "merge", "new"] {
        let mut app = app();
        let art = app.session.active().unwrap().selection.objects[0];
        app.run("graphicStyle.new", json!({"name": "First"})).unwrap();
        app.run("paint.setFill", json!({"ids": [art.0], "color": "#abcdef"})).unwrap();
        app.run("graphicStyle.new", json!({"name": "Second"})).unwrap();
        let saved = names(&app);
        let dir = vectorcraft_testkit::TempDir::new("graphic-style-revert");
        app.services.read = Some(Box::new(|path| std::fs::read(path).map_err(|e| e.to_string())));
        app.services.write = Some(Box::new(|path, bytes| std::fs::write(path, bytes).map_err(|e| e.to_string())));
        app.run("file.saveAs", json!({"path": dir.join("Art.vectorcraft")})).unwrap();
        app.run("object.move", json!({"ids": [art.0], "dx": 10, "dy": 0})).unwrap();
        let open_action = |app: &mut VectorcraftApp| match action {
            "rename" => open(app, Some("First")),
            "merge" => open_merge(app, vec!["First".into(), "Second".into()]),
            _ => open(app, None),
        };
        open_action(&mut app).unwrap();
        let id = options(&app);
        set(&app, id, "name", json!("Draft Style"));

        app.run("file.revert", json!({"confirmed": true})).unwrap();
        app.run("select.set", json!({"ids": [art.0]})).unwrap();
        let steps = app.session.active().unwrap().history.undo.len();
        accept(&mut app, id);
        assert_eq!(names(&app), saved, "{action}");
        assert_eq!(app.session.active().unwrap().history.undo.len(), steps);
        assert_eq!(options(&app), id);

        let ctx = app.ui_ctx.clone().unwrap();
        app.dialogs().unwrap().with(|h| h.cancel_by_id(&ctx, id));
        open_action(&mut app).unwrap();
        let id = options(&app);
        set(&app, id, "name", json!("Current Style"));
        accept(&mut app, id);
        assert!(names(&app).iter().any(|name| name == "Current Style"), "{action}");
    }
}
