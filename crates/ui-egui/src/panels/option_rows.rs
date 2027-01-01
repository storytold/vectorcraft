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
    /// Ends Hide Options in the panels where it keeps the controls out of sight; returns whether it was on in one.
    reveal: fn(&mut VectorcraftApp) -> bool,
    /// What the status bar says once the command has shown the controls, and once it has hidden them.
    said: [&'static str; 2],
}

const ROWS: [OptionRow; 5] = [
    OptionRow {
        id: CONTOUR_GRADIENT,
        key: "showContourGradient",
        shown: |p| p.show_contour_gradient,
        reveal: super::gradient::show_options,
        said: [
            tl_later!("The Type row of the Gradient panel shows the contour gradient type."),
            tl_later!("The Type row of the Gradient panel shows the contour gradient type only for art that has a contour gradient."),
        ],
    },
    OptionRow {
        id: OUTSIDE_EDGES,
        key: "alignOutsideEdges",
        shown: |p| p.align_outside_edges,
        reveal: |_| false,
        said: [tl_later!("The Align panel shows the outside edge buttons."), tl_later!("The Align panel hides the outside edge buttons.")],
    },
    OptionRow {
        id: PUSH_TOGETHER,
        key: "alignPushTogether",
        shown: |p| p.align_push_together,
        reveal: super::align::show_options,
        said: [tl_later!("The Align panel shows the Push Together buttons."), tl_later!("The Align panel hides the Push Together buttons.")],
    },
    OptionRow {
        id: EAST_ASIAN,
        key: "showEastAsianOptions",
        shown: |p| p.show_east_asian_options,
        reveal: show_type_options,
        said: [tl_later!("The East Asian type options are shown."), tl_later!("The East Asian type options are hidden.")],
    },
    OptionRow {
        id: INDIC,
        key: "showIndicOptions",
        shown: |p| p.show_indic_options,
        reveal: show_type_options,
        said: [tl_later!("The Indic type options are shown."), tl_later!("The Indic type options are hidden.")],
    },
];

fn show_type_options(app: &mut VectorcraftApp) -> bool {
    let hidden = app.ui.character_hide_options || app.ui.paragraph_hide_options;
    app.ui.character_hide_options = false;
    app.ui.paragraph_hide_options = false;
    hidden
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

/// Sets the on/off preference `key`. One that shows the controls of a row is set as the row's command sets it, which also
/// ends Hide Options where it keeps them out of sight.
pub(crate) fn set_setting(app: &mut VectorcraftApp, key: &str, on: bool) -> Result<(), String> {
    match ROWS.iter().find(|row| row.key == key) {
        Some(row) => set(app, row, &json!({ "on": on })).map(|_| ()),
        None => crate::prefs_dialog::set_by_command(app, key, on),
    }
}

/// Shows or hides the controls of `row`. A change is reported in the status bar, a live region, since the controls are
/// away from the menu, the key or the palette that ran the command. A call that changes nothing reports nothing, and any
/// parameter but `on` is an error that changes nothing.
fn set(app: &mut VectorcraftApp, row: &OptionRow, params: &Value) -> Result<Value, String> {
    crate::menus::only_params(params, &["on"])?;
    let shown = (row.shown)(&app.session.prefs);
    let on = crate::menus::opt_bool(params, "on")?.unwrap_or(!shown);
    if on != shown {
        crate::prefs_dialog::set_by_command(app, row.key, on)?;
    }
    let revealed = on && (row.reveal)(app);
    if on != shown || revealed {
        let [now_shown, now_hidden] = row.said;
        app.status(if on { now_shown } else { now_hidden });
    }
    Ok(json!(on))
}

#[cfg(test)]
mod tests;
