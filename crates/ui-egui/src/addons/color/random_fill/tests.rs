use serde_json::json;
use vectorcraft_color::{Color, Paint};
use vectorcraft_doc::NodeId;
use vectorcraft_engine::Session;

use crate::addons::dialogs::tests::{self as host, open_item};
use crate::tests::panel_harness::Panel as Harness;
use crate::{VectorcraftApp, menus};

/// An app with a window, where its dialogs open, and two filled rectangles, both selected.
fn app() -> (VectorcraftApp, NodeId, NodeId) {
    let mut app = crate::testing::windowed(VectorcraftApp::new(Session::new(), Default::default()));
    app.run("file.new", json!({"width": 400, "height": 300})).unwrap();
    let mut rect = |x| NodeId(app.run("shape.rectangle", json!({"x": x, "y": 0, "width": 20, "height": 10})).unwrap()["id"].as_u64().unwrap());
    let (a, b) = (rect(0), rect(100));
    app.run("select.all", json!({})).unwrap();
    (app, a, b)
}

fn fill(app: &VectorcraftApp, id: NodeId) -> Paint {
    app.session.doc().unwrap().doc.node(id).unwrap().appearance.fill_paint()
}

fn open(app: &mut VectorcraftApp) {
    open_item(app, "Color Effects", "Randomize Fill Colors…");
}

/// Replace a numeric field's text and commit by moving focus, without confirming the dialog.
fn type_number(panel: &mut Harness, label: &str, text: &str) {
    panel.click(label);
    panel.key(egui::Key::A, egui::Modifiers::COMMAND);
    panel.type_text(text);
    panel.key(egui::Key::Tab, egui::Modifiers::NONE);
    panel.frame();
}

#[test]
fn the_menu_item_opens_the_dialog_on_its_command() {
    let (mut app, a, b) = app();
    let entries = menus::menu_entries(&app);
    let item = entries.iter().find(|e| e.path == ["Object", "Plug-ins", "Color Effects"] && e.label == "Randomize Fill Colors…").unwrap();
    assert_eq!(item.command.as_deref(), Some(super::COMMAND));
    open(&mut app);
    let id = host::dialog_id(&app);
    let opened = host::read(&app, id, |f| (f.text("scheme").map(str::to_owned), f.number("min"), f.number("max")));
    assert_eq!(opened, (Some("color".into()), Some(0.0), Some(100.0)));
    // OK on the opening values: any color, each object its own.
    assert!(host::confirm(&app, id));
    host::frame(&mut app);
    assert!(matches!(fill(&app, a), Paint::Solid { color: Color::Rgb { .. }, swatch: None, .. }), "{:?}", fill(&app, a));
    assert_ne!(fill(&app, a), fill(&app, b));
}

#[test]
fn typed_grays_preview_run_on_ok_and_roll_back_on_cancel() {
    let (app, a, b) = app();
    let original = fill(&app, a);
    let mut panel = Harness::new(app, crate::tests::picks::dialogs);
    open(&mut panel.app());
    let id = host::dialog_id(&panel.app());
    host::set(&panel.app(), id, "scheme", json!("gray"));
    panel.frame();
    type_number(&mut panel, "Minimum", "80");
    type_number(&mut panel, "Maximum", "20");
    assert!(!panel.enabled("OK"), "a minimum above the maximum disables confirmation");
    type_number(&mut panel, "Maximum", "80");
    assert!(panel.enabled("OK"));
    let undo = panel.app().session.doc().unwrap().history.undo.len();
    panel.click("OK");
    panel.frame();
    let gray = Paint::solid(Color::gray(0.8));
    {
        let app = panel.app();
        assert_eq!((fill(&app, a), fill(&app, b)), (gray.clone(), gray.clone()));
        let history = &app.session.doc().unwrap().history;
        assert_eq!(history.undo.len(), undo + 1, "one undo step");
        assert_eq!(history.undo.last().unwrap().label, "Randomize Fill Colors");
    }
    // Typed values preview at once; Cancel puts the fills back.
    open(&mut panel.app());
    let id = host::dialog_id(&panel.app());
    host::set(&panel.app(), id, "scheme", json!("gray"));
    host::set(&panel.app(), id, "preview", json!(true));
    panel.frame();
    type_number(&mut panel, "Minimum", "25");
    type_number(&mut panel, "Maximum", "25");
    assert_eq!(fill(&panel.app(), a), Paint::solid(Color::gray(0.25)), "previewed");
    panel.click("Cancel");
    panel.frame();
    let app = panel.app();
    assert_eq!((fill(&app, a), fill(&app, b)), (gray.clone(), gray));
    assert_ne!(fill(&app, a), original);
}

#[test]
fn tints_need_a_swatch_and_take_the_first_one() {
    let (mut app, a, _) = app();
    open(&mut app);
    let id = host::dialog_id(&app);
    host::set(&app, id, "scheme", json!("tint"));
    assert!(!host::confirm(&app, id), "no global or spot swatch to tint");
    host::cancel(&app, id);
    host::frame(&mut app);
    app.run("swatch.new", json!({"name": "Process", "color": "#336699"})).unwrap();
    app.run("swatch.new", json!({"name": "Ink", "color": "#e01020", "spot": true})).unwrap();
    open(&mut app);
    let id = host::dialog_id(&app);
    assert_eq!(host::read(&app, id, |f| f.text("swatch").map(str::to_owned)), Some("Ink".into()), "process swatches are not offered");
    host::set(&app, id, "scheme", json!("tint"));
    host::set(&app, id, "min", json!(30));
    host::set(&app, id, "max", json!(30));
    assert!(host::confirm(&app, id));
    host::frame(&mut app);
    let Paint::Solid { swatch, tint, .. } = fill(&app, a) else { panic!("not a solid fill") };
    assert_eq!((swatch.as_deref(), tint), (Some("Ink"), 0.3));
}
