use craft::behavior::Mixed;
use craft::ui::contract::Role;
use craft::ui::patterns::form_dialogs::{DialogFields, FieldValue};
use serde_json::json;
use vectorcraft_doc::{Node, NodeKind};

use crate::VectorcraftApp;
use crate::addons::dialogs::tests as host;
use crate::tests::panel_harness::Panel;

/// The marks group of the active document's marks layer: its targets' rings' widths and its type lines.
fn marks(app: &VectorcraftApp) -> Option<(Vec<f64>, Vec<String>)> {
    let doc = &app.session.active()?.doc;
    let layer = doc.layers.iter().find(|l| l.name.as_deref() == Some("Screen Print Marks"))?;
    let group: &Node = layer.children()?.first()?;
    let kids = group.children()?;
    let rings = kids
        .iter()
        .filter(|n| n.name.as_deref() == Some("Registration Target"))
        .map(|t| t.children().unwrap()[0].geometric_bounds().unwrap().width())
        .collect();
    let lines = kids
        .iter()
        .filter_map(|n| match &n.kind {
            NodeKind::Text(t) => Some(t.plain_text()),
            _ => None,
        })
        .collect();
    Some((rings, lines))
}

fn app() -> VectorcraftApp {
    let mut app = VectorcraftApp::new(vectorcraft_engine::Session::new(), Default::default());
    app.run("file.new", json!({"width": 600, "height": 400})).unwrap();
    app.run("swatch.new", json!({"name": "Plate Red", "color": "#cc1122", "spot": true})).unwrap();
    app
}

/// Keyboard and checkbox edits reach the preview; Cancel restores the drawing, while OK with Preview off applies the
/// same values in one undo step.
#[test]
fn keyboard_and_checkbox_edits_reach_the_preview_ok_and_cancel() {
    for commit in [false, true] {
        let app = app();
        let before = app.session.active().unwrap().doc.clone();
        let undo = app.session.active().unwrap().history.undo.len();
        let mut panel = Panel::new(app, crate::tests::picks::dialogs);
        panel.room(egui::vec2(800.0, 1000.0));
        crate::menus::invoke(&mut panel.app(), super::COMMAND, json!({}));
        panel.frame();
        assert_eq!(panel.toggled("Preview"), Some(Mixed::Same(true)), "Preview starts on");
        assert!(panel.app().session.in_interaction(), "the opening marks are previewed");
        assert_eq!(marks(&panel.app()).map(|(rings, _)| rings.len()), Some(4), "four targets on opening");
        if commit {
            panel.click_role("Preview", Role::CHECK_BOX);
            assert!(!panel.app().session.in_interaction());
        }
        panel.click_role("Left Center", Role::CHECK_BOX);
        panel.click_role("Right Center", Role::CHECK_BOX);
        panel.click_role("Spot Ink Names", Role::CHECK_BOX);
        panel.click_role("Size", Role::SPIN_BUTTON);
        panel.key(egui::Key::A, egui::Modifiers::COMMAND);
        panel.type_text("40 pt");
        panel.key(egui::Key::Tab, egui::Modifiers::NONE);
        panel.frame();
        let edited = |app: &VectorcraftApp| {
            let (rings, lines) = marks(app).expect("the marks layer");
            assert_eq!(rings.len(), 2, "the unticked sides draw no target");
            assert!(rings.iter().all(|w| (w - 20.0).abs() < 1e-6), "the typed size reaches the targets: {rings:?}");
            assert_eq!(lines, ["Plate Red"], "the spot ink line");
        };
        if commit {
            assert!(panel.app().session.active().unwrap().doc == before, "Preview off leaves the drawing alone");
            panel.click("OK");
            panel.frame();
            edited(&panel.app());
            assert_eq!(panel.app().session.active().unwrap().history.undo.len(), undo + 1, "one undo step");
            panel.app().run("edit.undo", json!({})).unwrap();
        } else {
            edited(&panel.app());
            assert_eq!(panel.app().session.active().unwrap().history.undo.len(), undo, "Preview adds no undo step");
            panel.click("Cancel");
            panel.frame();
            assert_eq!(panel.app().session.active().unwrap().history.undo.len(), undo);
        }
        assert!(!panel.app().session.in_interaction());
        assert!(panel.app().session.active().unwrap().doc == before, "Cancel or Undo restores the original drawing");
        assert!(crate::tests::picks::open_dialogs(&panel.app()).is_empty());
    }
}

/// With no target ticked and no line, OK is off; a spot ink picked in the dialog strokes the targets.
#[test]
fn ok_needs_something_to_draw_and_the_ink_list_offers_the_spot_swatches() {
    let mut app = crate::testing::windowed(app());
    host::open_item(&mut app, "Color Effects", "Create Screen Print Marks…");
    let id = host::dialog_id(&app);
    for key in ["top", "bottom", "left", "right"] {
        host::set(&app, id, key, json!(false));
    }
    host::frame(&mut app);
    assert!(!host::confirm(&app, id), "nothing to draw: OK is off");
    host::set(&app, id, "topLeft", json!(true));
    host::set(&app, id, "ink", json!("Plate Red"));
    host::frame(&mut app);
    assert!(host::confirm(&app, id));
    host::frame(&mut app);
    assert!(!app.any_dialog_open());
    let doc = &app.session.active().unwrap().doc;
    let layer = &doc.layers[0];
    assert!(layer.locked, "the marks layer is locked at the bottom");
    let target = &layer.children().unwrap()[0].children().unwrap()[0];
    let ring = &target.children().unwrap()[0];
    let linked = match ring.appearance.stroke_paint() {
        vectorcraft_color::Paint::Solid { swatch, .. } => swatch,
        _ => None,
    };
    assert_eq!(linked.as_deref(), Some("Plate Red"));
}

/// The ticked positions go in the command's order; every other value goes as the dialog holds it.
#[test]
fn params_lists_the_ticked_positions_in_order() {
    let fields = DialogFields::from_pairs([
        ("bottomRight", FieldValue::Bool(true)),
        ("topLeft", FieldValue::Bool(true)),
        ("top", FieldValue::Bool(false)),
        ("textPlace", FieldValue::Text("top".into())),
        ("info", FieldValue::Bool(true)),
    ]);
    let p = super::params(&fields);
    assert_eq!(p["positions"], json!(["topLeft", "bottomRight"]));
    assert_eq!(p["textPlace"], json!("top"));
    assert_eq!(p["info"], json!(true));
    assert_eq!(p["ink"], json!("[Registration]"));
    assert!(p.get("time").is_none(), "the date is the time of the run");
}

/// Spot Ink Names alone draws something only in a document with spot inks.
#[test]
fn the_spot_ink_line_alone_needs_spot_inks() {
    let fields = DialogFields::from_pairs([("inks", FieldValue::Bool(true))]);
    assert!(!super::draws(&fields, false));
    assert!(super::draws(&fields, true));
}
