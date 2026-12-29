use craft::ui::patterns::form_dialogs::{DialogFields, FieldValue};
use serde_json::json;

use crate::VectorcraftApp;
use crate::addons::dialogs::tests as host;

include!("../../../tests/support/addons/color/screen_marks/tests.rs");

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
