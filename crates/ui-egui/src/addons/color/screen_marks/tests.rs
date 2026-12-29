use craft::ui::patterns::form_dialogs::{DialogFields, FieldValue};
use serde_json::json;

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
