//! Named combinations of the five View snapping switches. The individual switches remain
//! the stored settings, so a manual change is reflected immediately as a matching preset or Custom.

use crate::state::ViewFlags;
use serde_json::{Value, json};
pub(crate) use vectorcraft_ui_dialogs::menus::snapping_presets::COMMAND;

use super::{Node, cp};

/// The order of the switches is Smart Guides, Snap to Point, Grid, Pixel, and Glyph.
const PRESETS: [(&str, &str, [bool; 5]); 4] = [
    ("default", "Default", [true, true, false, false, false]),
    ("grid", "Grid", [false, false, true, false, false]),
    ("pixel", "Pixel", [false, false, false, true, false]),
    ("glyph", "Glyph", [true, false, false, false, true]),
];

/// The value and label that stand for an edited combination, which no preset sets.
pub(crate) const CUSTOM: (&str, &str) = ("custom", "Custom");

/// The (label, value) choices of the dialog the command opens when it is picked with no preset named: the presets, and
/// [`CUSTOM`], which the dialog dims.
pub(crate) const CHOICES: &[(&str, &str)] = &{
    let [default, grid, pixel, glyph] = PRESETS;
    [(default.1, default.0), (grid.1, grid.0), (pixel.1, pixel.0), (glyph.1, glyph.0), (CUSTOM.1, CUSTOM.0)]
};

fn switches(view: &ViewFlags) -> [bool; 5] {
    [view.smart_guides, view.snap_to_point, view.snap_to_grid, view.snap_to_pixel, view.snap_to_glyph]
}

/// The preset corresponding to the current switches, or Custom for an edited combination.
pub(crate) fn current(view: &ViewFlags) -> &'static str {
    PRESETS.iter().find(|(_, _, flags)| *flags == switches(view)).map_or(CUSTOM.0, |(id, _, _)| id)
}

/// The names and command parameters in the Presets submenu. Custom is a read-only status row.
pub(crate) fn menu_items() -> Vec<Node> {
    PRESETS
        .iter()
        .map(|(id, label, _)| cp(label, COMMAND, json!({"preset": id})))
        .chain([cp("Custom", COMMAND, json!({"preset": "custom"}))])
        .collect()
}

/// Whether the menu item that runs `id` with `params` is the read-only Custom row.
pub(crate) fn is_status(id: &str, params: &Value) -> bool {
    id == COMMAND && params.get("preset").and_then(Value::as_str) == Some("custom")
}

/// Apply a preset to the existing settings, or query the current combination with no parameters.
/// Validate the name before changing any switch; the document and all other preferences stay as they are.
pub(super) fn run(view: &mut ViewFlags, params: &Value) -> Result<Value, String> {
    if params.is_null() || params.as_object().is_some_and(|p| p.is_empty()) {
        return Ok(json!({"preset": current(view)}));
    }
    let wanted = params
        .as_object()
        .filter(|p| p.len() == 1)
        .and_then(|p| p.get("preset"))
        .and_then(Value::as_str)
        .ok_or_else(|| "view.snappingPreset takes a preset name".to_owned())?;
    let (_, _, flags) = PRESETS
        .iter()
        .find(|(id, _, _)| *id == wanted)
        .ok_or_else(|| "preset must be default, grid, pixel or glyph; custom describes the current combination".to_owned())?;
    [view.smart_guides, view.snap_to_point, view.snap_to_grid, view.snap_to_pixel, view.snap_to_glyph] = *flags;
    Ok(json!({"preset": current(view)}))
}
