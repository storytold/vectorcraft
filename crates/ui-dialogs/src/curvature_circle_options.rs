//! Curvature Circle Tool Options (double-click the Curvature Circle tool, or `tool.options`): Snap
//! Tolerance is how near, in screen points, a path pulls the pointer (Smart Guides' Snapping
//! Tolerance applies when it is larger); with Snap with Smart Guides Off unchecked, the pointer
//! reaches no further than the selection tolerance while Smart Guides are off; Annotate Radius
//! off hides the radius label; Anchors at Standard Positions off gives the circle an anchor where
//! it touches the path and one every 90° from there; Use the Radius of Circular Arcs off gives the
//! curve's own curvature on the curve of a circular arc too. OK sets them with
//! `tool.setOption {tool: "curvatureCircle", values}`; they last across tool switches and are saved
//! with the preferences. Reset puts the defaults back in the fields.

use craft::ui::contract::Bind;
use craft::ui::patterns::form_dialogs::{HostedParamDialog, Param, ParamDialog, ParamKind, ParamResult};
use craft::ui::runtime::env::UnitKind;
use serde_json::{Value, json};
use vectorcraft_tools::curvature_circle::{DEFAULT_SNAP, ID as TOOL, SNAP_RANGE};

use super::tool_options::{self, ToolRows};
use super::{form, host};
use crate::VectorcraftApp;

/// The dialog kind of Curvature Circle Tool Options.
pub const KIND: &str = "curvatureCircleOptions";

/// The switches the dialog edits, in the order it shows them, with their labels.
const SWITCHES: [(&str, &str); 4] = [
    ("snapWithoutGuides", "Snap with Smart Guides Off"),
    ("annotateRadius", "Annotate Radius"),
    ("standardAnchors", "Anchors at Standard Positions"),
    ("constantRadius", "Use the Radius of Circular Arcs"),
];

/// The rows: Snap Tolerance, then the switches.
fn params() -> Vec<Param> {
    let (min, max) = SNAP_RANGE;
    let snap = Param::number("snapTolerance", tl!("Snap Tolerance:"), DEFAULT_SNAP, 1.0, 1).unit(UnitKind::Pixels).bounds(Some(min), Some(max));
    std::iter::once(snap).chain(SWITCHES.iter().map(|(key, label)| Param::new(*key, tl!(*label), ParamKind::bool(true)))).collect()
}

/// The tool's option rows with their current values.
pub fn rows(app: &VectorcraftApp) -> ToolRows {
    ToolRows::of(app, TOOL, params())
}

/// Open the tool's options with their current values; an error when there is no window to show them in.
pub fn open(app: &mut VectorcraftApp) -> Result<Value, String> {
    let ToolRows { params, fields, .. } = rows(app);
    let (title, shown, defaults) = (tool_options::title(TOOL), params.clone(), tool_options::default_fields(TOOL, &params));
    let ok = move |app: &mut VectorcraftApp, result: &ParamResult| tool_options::set_options(app, TOOL, form::json_of(&params, &result.fields));
    let opened = app.ui_ctx().and_then(|ctx| {
        let dialog = HostedParamDialog::new(&ctx, KIND, fields, move |f| {
            ParamDialog::new(KIND, title.clone(), shown.clone()).values(Bind::bound(f)).reset_to(defaults.clone()).reset_button(true)
        });
        host::open_held(app, dialog, ok)
    });
    if opened.is_none() {
        let message = tl!("No window to show the dialog in.").to_string();
        app.status(message.clone());
        return Err(message);
    }
    Ok(json!({ "dialog": KIND }))
}
