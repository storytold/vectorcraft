//! The on and off choices of the grid that Preferences keeps and the Grid Options popover of the Properties panel also
//! offers. Each one is a command that flips the preference itself, so the popover, the Preferences window, `prefs.get`
//! and `prefs.set` share one value.

use serde_json::{Value, json};
use vectorcraft_engine::Prefs;

use crate::VectorcraftApp;

/// What a choice needs to have an effect.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Needs {
    /// It works whenever the grid does.
    Nothing,
    /// View › Pixel Preview.
    PixelPreview,
    /// View › Snap to Grid, and Allow Snapping in Preferences.
    SnapToGrid,
    /// What [`Self::SnapToGrid`] needs, and a Constrain Angle of 0 in Preferences: arrow keys follow the angle otherwise.
    SnappedNudges,
}

/// A choice of the grid that a command turns on and off.
#[derive(Debug)]
pub(crate) struct GridOption {
    /// The command.
    pub(crate) id: &'static str,
    /// The preference the command changes.
    key: &'static str,
    /// The label of its row, in English.
    pub(crate) label: &'static str,
    needs: Needs,
    on: fn(&Prefs) -> bool,
    /// The preference's value for on and for off.
    value: fn(bool) -> Value,
}

/// Draws the grid as dots instead of lines.
pub(crate) const DOTS: GridOption = GridOption {
    id: "view.grid.dots",
    key: "gridStyle",
    label: "Show Grid as Dots",
    needs: Needs::Nothing,
    on: |p| p.grid_style == "dots",
    value: |on| json!(if on { "dots" } else { "lines" }),
};

/// Draws the grid behind the artwork.
pub(crate) const IN_BACK: GridOption = toggle("view.grid.inBack", "gridsInBack", "Grids in Back", Needs::Nothing, |p| p.grids_in_back);

/// Shows the pixel grid in Pixel Preview.
pub(crate) const PIXEL_GRID: GridOption =
    toggle("view.grid.pixelGrid", "showPixelGrid", "Show Pixel Grid Above 600% Zoom", Needs::PixelPreview, |p| p.show_pixel_grid);

/// The choices of how Snap to Grid snaps, in the order the popover shows them.
pub(crate) const SNAPPING: [GridOption; 3] = [
    toggle("view.grid.forceSnap", "forceSnapToGrid", "Force Snap to Grid", Needs::SnapToGrid, |p| p.force_snap_to_grid),
    toggle("view.grid.preferSnapTargets", "preferSnapTargetsOverGrid", "Prioritize Snap Targets Over Grid", Needs::SnapToGrid, |p| {
        p.prefer_snap_targets_over_grid
    }),
    toggle("view.grid.snapNudges", "snapKeyboardNudgesToGrid", "Snap Keyboard Nudges to Grid", Needs::SnappedNudges, |p| {
        p.snap_keyboard_nudges_to_grid
    }),
];

/// Every choice.
static OPTIONS: [&GridOption; 6] = [&DOTS, &IN_BACK, &PIXEL_GRID, &SNAPPING[0], &SNAPPING[1], &SNAPPING[2]];

/// A choice whose preference `key` is true or false.
const fn toggle(id: &'static str, key: &'static str, label: &'static str, needs: Needs, on: fn(&Prefs) -> bool) -> GridOption {
    GridOption { id, key, label, needs, on, value: |on| json!(on) }
}

impl GridOption {
    /// Whether the choice is on.
    pub(crate) fn is_on(&self, prefs: &Prefs) -> bool {
        (self.on)(prefs)
    }

    /// Why the choice has no effect now, in English, or `None` when it has one.
    pub(crate) fn idle_reason(&self, app: &VectorcraftApp) -> Option<&'static str> {
        let (view, prefs) = (&app.ui.view, &app.session.prefs);
        let snaps = matches!(self.needs, Needs::SnapToGrid | Needs::SnappedNudges);
        if self.needs == Needs::PixelPreview && !view.pixel_preview {
            Some(tl_later!("Has no effect while Pixel Preview is off."))
        } else if snaps && !view.snap_to_grid {
            Some(tl_later!("Has no effect while Snap to Grid is off."))
        } else if snaps && !prefs.allow_snapping {
            Some(tl_later!("Has no effect while Allow Snapping is off."))
        } else if self.needs == Needs::SnappedNudges && prefs.constrain_angle != 0.0 {
            Some(tl_later!("Has no effect while Constrain Angle is not 0."))
        } else {
            None
        }
    }

    /// The tooltip of its row: what the preference does, as the Preferences window says it.
    pub(crate) fn tip(&self) -> &'static str {
        crate::prefs_dialog::description(self.key).map_or("", |text| tl!(text))
    }
}

/// The choice that command `id` turns on and off.
pub(super) fn option(id: &str) -> Option<&'static GridOption> {
    OPTIONS.into_iter().find(|option| option.id == id)
}

/// Flips the preference of `option` and returns whether the choice is on now. The command takes no parameters.
pub(super) fn run(app: &mut VectorcraftApp, option: &GridOption, params: &Value) -> Result<Value, String> {
    if !params.is_null() && params.as_object().is_none_or(|p| !p.is_empty()) {
        return Err(format!("{} takes no parameters", option.id));
    }
    let on = !option.is_on(&app.session.prefs);
    app.run("prefs.set", json!({"key": option.key, "value": (option.value)(on)}))?;
    crate::prefs_dialog::snapshot(app);
    Ok(json!(on))
}
