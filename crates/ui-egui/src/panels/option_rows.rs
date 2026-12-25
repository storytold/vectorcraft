//! Panel menu rows that show and hide controls which a preference keeps out of a panel.
//!
//! Each row is a command of [`crate::menus::UI_COMMANDS`], so a shortcut, the Command Palette and a script reach it.
//! Its label follows the preference as the View menu's Show and Hide items do.

use craft::keymap::CommandRef;
use craft::ui::menu::PanelRow;
use serde_json::{Value, json};
use vectorcraft_engine::Prefs;

use crate::VectorcraftApp;

/// Gradient › Show Contour Gradient Type.
pub(crate) const CONTOUR_GRADIENT: &str = "ui.gradient.contourType";
/// Align › Show Outside Edge Align Buttons.
pub(crate) const OUTSIDE_EDGES: &str = "ui.align.outsideEdgeButtons";
/// Align › Show Push Together Buttons.
pub(crate) const PUSH_TOGETHER: &str = "ui.align.pushTogetherButtons";
/// Character and Paragraph › Show East Asian Options.
pub(crate) const EAST_ASIAN: &str = "type.eastAsianOptions";
/// Character and Paragraph › Show Indic Options.
pub(crate) const INDIC: &str = "type.indicOptions";

/// One row's command.
struct OptionRow {
    id: &'static str,
    /// The preference the command writes.
    key: &'static str,
    shown: fn(&Prefs) -> bool,
    /// Ends Hide Options in the panels where it keeps the controls out of sight.
    reveal: fn(&mut VectorcraftApp),
}

const ROWS: [OptionRow; 5] = [
    OptionRow { id: CONTOUR_GRADIENT, key: "showContourGradient", shown: |p| p.show_contour_gradient, reveal: super::gradient::show_options },
    OptionRow { id: OUTSIDE_EDGES, key: "alignOutsideEdges", shown: |p| p.align_outside_edges, reveal: |_| {} },
    OptionRow { id: PUSH_TOGETHER, key: "alignPushTogether", shown: |p| p.align_push_together, reveal: super::align::show_options },
    OptionRow { id: EAST_ASIAN, key: "showEastAsianOptions", shown: |p| p.show_east_asian_options, reveal: show_type_options },
    OptionRow { id: INDIC, key: "showIndicOptions", shown: |p| p.show_indic_options, reveal: show_type_options },
];

fn show_type_options(app: &mut VectorcraftApp) {
    app.ui.character_hide_options = false;
    app.ui.paragraph_hide_options = false;
}

/// Is `id` the command of one of the rows?
pub(crate) fn has(id: &str) -> bool {
    ROWS.iter().any(|row| row.id == id)
}

/// The panel menu row of command `id`.
pub(crate) fn row(id: &str) -> PanelRow {
    PanelRow::Command(CommandRef::new(id))
}

/// Runs command `id` with `{on?: bool}` and returns the new state; `None` for an id that is not one of the rows'.
pub(crate) fn run(app: &mut VectorcraftApp, id: &str, params: &Value) -> Option<Result<Value, String>> {
    let row = ROWS.iter().find(|row| row.id == id)?;
    Some(set(app, row, params))
}

fn set(app: &mut VectorcraftApp, row: &OptionRow, params: &Value) -> Result<Value, String> {
    let shown = (row.shown)(&app.session.prefs);
    let on = crate::menus::opt_bool(params, "on")?.unwrap_or(!shown);
    if on != shown {
        app.run("prefs.set", json!({ "key": row.key, "value": on }))?;
        crate::prefs_dialog::snapshot(app);
    }
    if on {
        (row.reveal)(app);
    }
    Ok(json!(on))
}

#[cfg(test)]
mod tests;
