//! Object → Pattern → Tile Edge Color: the colour pattern editing mode draws the tile edge and the
//! swatch bounds in, a preset (the layer colours) or a custom colour. OK sets the preference
//! `patternTileEdgeColor` (`prefs.set`).
//!
//! Fields: `color` (`#rrggbb`, or a preset's name such as "Light Blue").

use serde_json::{Map, Value, json};
use vectorcraft_color::Color;
use vectorcraft_color::value::hex_with_alpha;
use vectorcraft_doc::LAYER_COLORS;

use super::option_form::{self, OptionSpec};
use crate::VectorcraftApp;

/// The dialog kind of Tile Edge Color.
pub const KIND: &str = "tileEdgeColor";

/// The dialog's description for the option form.
pub(crate) static SPEC: OptionSpec = OptionSpec {
    key: KIND,
    title: || tl!("Tile Edge Color").to_owned(),
    tool: None,
    keys: &["color"],
    colors: &["color"],
    preview: false,
    body: |ui, rows| rows.field(ui, tl!("Color"), true, |ui, rows, label| rows.color(ui, "color", label, true)),
    inactive: |_, _| false,
    run,
    cancelled: None,
};

/// Open Tile Edge Color on the current preference.
pub fn open(app: &mut VectorcraftApp) -> Result<Value, String> {
    let values = Map::from_iter([("color".to_owned(), json!(app.session().prefs.pattern_tile_edge_color))]);
    option_form::open(app, &SPEC, values, Value::Null).ok_or("no window")?;
    Ok(Value::Null)
}

/// OK: the colour as `#rrggbb` is the preference.
fn run(app: &mut VectorcraftApp, values: &Map<String, Value>, _: &Value) -> Result<Value, String> {
    let hex = checked(values.get("color").and_then(Value::as_str).unwrap_or_default())?.to_hex();
    app.run("prefs.set", json!({ "key": "patternTileEdgeColor", "value": hex }))
}

/// `color` (a preset's name or a hex colour) as a colour. `None` for a hex color with an alpha part
/// (`#rrggbbaa` or `#rgba`).
pub(crate) fn resolve(color: &str) -> Option<Color> {
    match LAYER_COLORS.iter().find(|(name, _)| name.eq_ignore_ascii_case(color.trim())) {
        Some((_, [r, g, b])) => Some(Color::rgb8(*r, *g, *b)),
        None if hex_with_alpha(color) => None,
        None => Color::from_hex(color),
    }
}

/// `color` as [`resolve`] reads it, or an error naming the forms it takes.
pub(crate) fn checked(color: &str) -> Result<Color, String> {
    resolve(color).ok_or_else(|| format!("`{color}` is not a colour (#rrggbb or a preset name)"))
}
