//! Perspective Grid Options (double-click the Perspective Grid tool): whether the Plane Switching
//! Widget shows and which corner of the window it sits in, and what Automatic Plane Positioning
//! takes a point from. OK runs `perspective.widget.options` (the options live in the preferences).
//!
//! Fields: `show` (bool), `position` (`topLeft`, `topRight`, `bottomLeft`, `bottomRight`),
//! `anchorPoint` (bool) and `gridlineIntersection` (bool).

use craft::ui::contract::Bind;
use craft::ui::patterns::form_dialogs::{DialogFields, HostedParamDialog, Param, ParamDialog, ParamKind, ParamResult};
use serde_json::{Value, json};
use vectorcraft_tools::distort::perspective::widget::WidgetCorner;

use super::form;
use super::host::{HeldOk, open_held};
use super::tool_options::ToolRows;
use crate::VectorcraftApp;

/// The dialog kind of Perspective Grid Options.
pub const KIND: &str = "perspectiveGridOptions";

/// The command OK runs.
const CMD: &str = "perspective.widget.options";

/// The dialog's rows; the position row is off while the widget is hidden.
fn params() -> Vec<Param> {
    let corners = WidgetCorner::ALL.iter().map(|c| (c.id().to_string(), tl!(c.label()).into())).collect();
    vec![
        Param::new("show", tl!("Show Active Plane Widget"), ParamKind::bool(true)),
        Param::new("position", tl!("Widget Position:"), ParamKind::choice(corners, None)).enabled_when("show", true),
        Param::section(tl!("Automatic Plane Positioning")),
        Param::new("anchorPoint", tl!("Anchor Point of Perspective Artwork"), ParamKind::bool(true)),
        Param::new("gridlineIntersection", tl!("Intersection of Gridlines"), ParamKind::bool(true)),
    ]
}

/// The option rows of the Perspective Grid tool with their current values. The headings stay in a panel section, because
/// the last two rows take their meaning from the one above them.
pub fn rows(app: &VectorcraftApp) -> ToolRows {
    let saved = json!(app.session().prefs.perspective_widget);
    let params = params();
    let fields = saved.as_object().map(|saved| form::fields_of(&params, saved)).unwrap_or_default();
    ToolRows::new(params, fields, |app, _, values| app.run(CMD, Value::Object(values)).map(|_| ())).with_headings()
}

fn build(fields: &mut DialogFields) -> ParamDialog<'_> {
    ParamDialog::new(KIND, tl!("Perspective Grid Options"), params()).values(Bind::bound(fields))
}

/// Open the dialog with the current options.
pub fn open(app: &mut VectorcraftApp) {
    let Some(ctx) = app.ui_ctx() else {
        app.status("no window".to_string());
        return;
    };
    let Some((dialog, ok)) = dialog(app, &ctx) else { return };
    if open_held(app, dialog, ok).is_none() {
        app.status("no window".to_string());
    }
}

/// The dialog with the current options, and what its OK runs.
pub fn dialog(app: &VectorcraftApp, ctx: &egui::Context) -> Option<(HostedParamDialog, HeldOk<ParamResult>)> {
    let Value::Object(map) = json!(app.session().prefs.perspective_widget) else { return None };
    let dialog = HostedParamDialog::new(ctx, KIND, form::fields_of(&params(), &map), build);
    // A refusal keeps the dialog open with the reason under its rows.
    let ok = |app: &mut VectorcraftApp, r: &ParamResult| app.run(CMD, Value::Object(form::json_of(&params(), &r.fields))).map(|_| ());
    Some((dialog, Box::new(ok)))
}
