//! Window › Workspace › Workspace Options…: the Stroke and Type units the current workspace uses
//! in place of Preferences › Units. OK runs `window.workspace.setUnits` only for rows that changed.
//!
//! Fields: `stroke` and `type`, each a unit key (`millimeters`) or `preferences` to follow
//! Preferences › Units.

use craft::ui::contract::Bind;
use craft::ui::patterns::form_dialogs::{DialogFields, HostedParamDialog, Param, ParamDialog, ParamKind, ParamResult};
use serde_json::{Map, Value, json};
use vectorcraft_engine::cmd::prefscmds::{TYPE_UNITS, UNITS};
use vectorcraft_engine::units::Measure;

use super::form;
use super::host::open_held;
use crate::VectorcraftApp;

/// The dialog kind of Workspace Options.
pub const KIND: &str = "workspaceOptions";

/// The command OK runs.
const CMD: &str = "window.workspace.setUnits";

/// The choice that follows Preferences › Units.
const FOLLOW: &str = "preferences";

/// Each row's field and the unit it sets.
const ROWS: [(&str, Measure); 2] = [("stroke", Measure::Stroke), ("type", Measure::Type)];

/// A unit row: Follow Preferences, then the units of Preferences › Units.
fn unit_row(key: &'static str, label: &'static str, choices: &[(&'static str, &'static str)]) -> Param {
    let options = std::iter::once((FOLLOW.to_string(), tl!("Follow Preferences").into()))
        .chain(choices.iter().map(|&(id, label)| (id.to_string(), tl!(label).into())))
        .collect();
    Param::new(key, label, ParamKind::choice(options, Some(FOLLOW.into())))
}

/// The dialog's rows.
fn params() -> Vec<Param> {
    vec![Param::section(tl!("Units")), unit_row("stroke", tl!("Stroke:"), UNITS), unit_row("type", tl!("Type:"), TYPE_UNITS)]
}

fn build(fields: &mut DialogFields) -> ParamDialog<'_> {
    ParamDialog::new(KIND, tl!("Workspace Options"), params()).values(Bind::bound(fields))
}

/// The command params of the dialog's answer: Follow Preferences is null.
fn command_params(fields: Map<String, Value>) -> Value {
    Value::Object(fields.into_iter().map(|(k, v)| if v == FOLLOW { (k, Value::Null) } else { (k, v) }).collect())
}

/// Open the dialog with the current workspace's units. OK sets only the rows that changed on that
/// workspace, and is refused, with the dialog left open, once another workspace has become current.
/// An error when there is no window to open it in.
pub fn open(app: &mut VectorcraftApp) -> Result<(), String> {
    let Some(ctx) = app.ui_ctx.clone() else { return Err("no window".into()) };
    let units = app.ui.workspace_units;
    let map: Map<String, Value> = ROWS.iter().map(|&(key, m)| (key.to_string(), json!(units.get(m).map_or(FOLLOW, |u| u.key())))).collect();
    let dialog = HostedParamDialog::new(&ctx, KIND, form::fields_of(&params(), &map), build);
    let opened_in = app.ui.workspaces.set.current.clone();
    let transition = std::sync::Arc::clone(&app.ui.workspace_transition);
    // A refusal keeps the dialog open with the reason under its rows.
    let ok = move |app: &mut VectorcraftApp, r: &ParamResult| {
        if app.ui.workspaces.set.current != opened_in || !std::sync::Arc::ptr_eq(&app.ui.workspace_transition, &transition) {
            return Err("another workspace became current after Workspace Options opened; cancel and open it again".to_string());
        }
        let mut changed = form::json_of(&params(), &r.fields);
        changed.retain(|key, value| map.get(key) != Some(value));
        if changed.is_empty() {
            return Ok(());
        }
        app.run(CMD, command_params(changed)).map(|_| ())
    };
    open_held(app, dialog, ok).map(|_| ()).ok_or_else(|| "no window".to_string())
}
