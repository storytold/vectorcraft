/// The pen table a dialog holds: null for One Pen per Color.
fn pens(d: &DialogFields) -> serde_json::Value {
    d.get("pens").and_then(|v| serde_json::to_value(v).ok()).unwrap_or_default()
}

fn text(d: &DialogFields, key: &str) -> String {
    d.text(key).unwrap_or_default().to_string()
}
