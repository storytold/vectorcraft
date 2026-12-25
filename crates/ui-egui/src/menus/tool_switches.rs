//! The preferences of the Pen, Curvature and Scissors tools that the Control bar shows as switches while their tool is
//! active. Each switch is a command that writes the preference itself, so the bar, the Preferences window, `prefs.get`
//! and `prefs.set` share one value.

use vectorcraft_engine::Prefs;

use super::{Value, VectorcraftApp, json};

/// A preference of one tool, on or off.
#[derive(Clone, Copy, Debug)]
pub(crate) struct ToolSwitch {
    /// The command that turns it the other way.
    pub id: &'static str,
    /// The tool whose Control bar shows it.
    pub tool: &'static str,
    /// Its name in the bar, in English.
    pub label: &'static str,
    /// What it does, in English.
    pub tip: &'static str,
    /// The preference it writes.
    key: &'static str,
    /// Whether the switch is on in these preferences.
    on: fn(&Prefs) -> bool,
    /// The preference turns the feature off, so it holds the opposite of the switch.
    inverted: bool,
}

impl ToolSwitch {
    /// Whether the switch is on.
    pub(crate) fn is_on(&self, prefs: &Prefs) -> bool {
        (self.on)(prefs)
    }
}

/// The switches, in the order each tool's bar shows them.
pub(crate) static SWITCHES: [ToolSwitch; 4] = [
    ToolSwitch {
        id: "penOptions.rubberBand",
        tool: "pen",
        label: tl_later!("Rubber Band"),
        tip: tl_later!(
            "Previews the next segment from the last anchor to the pointer before you click. The Quick Pen and Smart Pen tools use this setting too."
        ),
        key: "penRubberBand",
        on: |p| p.pen_rubber_band,
        inverted: false,
    },
    ToolSwitch {
        id: "penOptions.autoAddDelete",
        tool: "pen",
        label: tl_later!("Auto Add/Delete"),
        tip: tl_later!("On a selected path, a click on a segment adds an anchor point, and a click on an anchor point deletes it."),
        key: "disableAutoAddDelete",
        on: |p| !p.disable_auto_add_delete,
        inverted: true,
    },
    ToolSwitch {
        id: "curvatureOptions.rubberBand",
        tool: "curvature",
        label: tl_later!("Rubber Band"),
        tip: tl_later!("Previews the curve to the pointer before you place the next point."),
        key: "curvatureRubberBand",
        on: |p| p.curvature_rubber_band,
        inverted: false,
    },
    ToolSwitch {
        id: "scissorsOptions.nearestCutPoint",
        tool: "scissors",
        label: tl_later!("Show Nearest Cut Point"),
        tip: tl_later!("Marks the nearest point that a click could cut, even while the pointer is not on it."),
        key: "highlightNearestScissorsCut",
        on: |p| p.highlight_nearest_scissors_cut,
        inverted: false,
    },
];

/// The switch that command `id` turns the other way.
pub(crate) fn switch(id: &str) -> Option<&'static ToolSwitch> {
    SWITCHES.iter().find(|switch| switch.id == id)
}

/// The switches the Control bar shows for `tool`.
pub(crate) fn of_tool(tool: &str) -> impl Iterator<Item = &'static ToolSwitch> {
    SWITCHES.iter().filter(move |switch| switch.tool == tool)
}

/// Runs the command of `switch`: turns it the other way and returns whether it is on.
pub(super) fn run(app: &mut VectorcraftApp, switch: &ToolSwitch, params: &Value) -> Result<Value, String> {
    if !params.is_null() && params.as_object().is_none_or(|p| !p.is_empty()) {
        return Err(format!("{} takes no parameters", switch.id));
    }
    let on = !switch.is_on(&app.session.prefs);
    app.run("prefs.set", json!({ "key": switch.key, "value": on != switch.inverted }))?;
    crate::prefs_dialog::snapshot(app);
    Ok(json!(on))
}
