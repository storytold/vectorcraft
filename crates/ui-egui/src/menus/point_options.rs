//! The switches of the Control bar's Point Options menu, which shows with the Direct Selection tool. Each one is a command
//! that turns its preference the other way, so the menu, the Preferences window, `prefs.get` and `prefs.set` share one
//! value.

use vectorcraft_engine::Prefs;

use super::{Value, VectorcraftApp, json};

/// A switch of the menu.
#[derive(Clone, Copy, Debug)]
pub(crate) struct PointOption {
    /// The command.
    pub id: &'static str,
    /// The label of its row, in English: the preference's own.
    pub label: &'static str,
    /// The tooltip of its row, in English: what the switch does, and which other tools it changes.
    pub tip: &'static str,
    /// The preference it turns on and off.
    key: &'static str,
    /// Reads the preference.
    on: fn(&Prefs) -> bool,
}

/// The switches, in the order the menu shows them.
pub(crate) static OPTIONS: [PointOption; 4] = [
    PointOption {
        id: "pointOptions.showHandles",
        label: "Show Handles When Multiple Anchors Are Selected",
        tip: tl_later!(
            "Shows direction handles when more than one anchor is selected; off, only the handles of selected segments show, and those of an anchor selected on its own with the ones that face it. The Anchor Point tool and the Pen tool with Alt/Option follow this setting too."
        ),
        key: "showHandlesMultipleAnchors",
        on: |prefs| prefs.show_handles_multiple_anchors,
    },
    PointOption {
        id: "pointOptions.deleteKeepsPathsJoined",
        label: "Delete Removes Anchor Points and Keeps Paths Joined",
        tip: tl_later!(
            "Delete removes the selected anchor points and refits the curve around each one, instead of opening the path there. Edit › Clear and other tools follow this setting too."
        ),
        key: "deleteKeepsPathsJoined",
        on: |prefs| prefs.delete_keeps_paths_joined,
    },
    PointOption {
        id: "pointOptions.doubleClickAddsAnchors",
        label: "Double-Click Adds Anchor Points",
        tip: tl_later!("Double-clicking a path segment with the Direct Selection tool adds an anchor point there."),
        key: "doubleClickAddsAnchorPoints",
        on: |prefs| prefs.double_click_adds_anchor_points,
    },
    PointOption {
        id: "pointOptions.keepHandleAngles",
        label: "Keep Handle Angles When Reshaping Segments",
        tip: tl_later!(
            "When you drag a curved segment, both of its handles keep their directions and only change length; Shift-drag overrides this. The Anchor Point tool and the Pen tool with Alt/Option follow this setting too."
        ),
        key: "reshapeKeepsHandleAngles",
        on: |prefs| prefs.reshape_keeps_handle_angles,
    },
];

impl PointOption {
    /// Whether the switch is on.
    pub(crate) fn is_on(&self, prefs: &Prefs) -> bool {
        (self.on)(prefs)
    }
}

/// Whether each of [`OPTIONS`] is on in `prefs`, in their order.
pub(crate) fn states(prefs: &Prefs) -> [bool; 4] {
    std::array::from_fn(|i| OPTIONS[i].is_on(prefs))
}

/// The switch that command `id` turns.
pub(crate) fn option(id: &str) -> Option<&'static PointOption> {
    OPTIONS.iter().find(|option| option.id == id)
}

/// Runs the command of `option`: turns its preference the other way, which is saved and shown in an open Preferences
/// window ([`crate::prefs_dialog::save_switch`]), and returns whether it is on now. It takes no parameters.
pub(super) fn run(app: &mut VectorcraftApp, option: &PointOption, params: &Value) -> Result<Value, String> {
    if !params.is_null() && params.as_object().is_none_or(|params| !params.is_empty()) {
        return Err(format!("{} takes no parameters", option.id));
    }
    let on = !option.is_on(&app.session.prefs);
    crate::prefs_dialog::save_switch(app, option.key, on)?;
    Ok(json!(on))
}
