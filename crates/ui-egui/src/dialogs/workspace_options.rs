//! Window › Workspace › Workspace Options…: the units, the Keyboard Increment, the keyboard shortcut set, the snapping
//! switches and Show Grid the current workspace uses in place of the shared settings. OK runs
//! `window.workspace.setOptions` only for rows that changed.
//!
//! Fields, each `preferences` to follow the shared setting: `general`, `stroke` and `type`, a unit key (`millimeters`);
//! `increment`, `custom` with the length in `distance` (points); `shortcutSet`, `set:` and the set's name; and each View
//! switch by its param ([`VIEW_OPTIONS`]), `on` or `off`.

use craft::ui::contract::Bind;
use craft::ui::patterns::form_dialogs::{HostedParamDialog, Param, ParamDialog, ParamKind, ParamResult};
use craft::ui::runtime::env::{Label, LengthUnits};
use serde_json::{Map, Value, json};
use vectorcraft_engine::cmd::prefscmds::{self, PrefKind, TYPE_UNITS, UNITS};

use super::form;
use super::host::open_held;
use crate::VectorcraftApp;
use crate::canvas::rulers::general_lengths;
use crate::shortcut_editor::{BUILTINS, PRESETS};
use crate::workspaces::options::{self, KEYBOARD_INCREMENT, SHORTCUT_SET, UNIT_KEYS, VIEW_OPTIONS};

/// The dialog kind of Workspace Options.
pub const KIND: &str = "workspaceOptions";

/// The command OK runs.
const CMD: &str = "window.workspace.setOptions";

/// The choice that follows the shared setting.
const FOLLOW: &str = "preferences";

/// The Keyboard Increment's choice and the field of its length.
const INCREMENT: &str = "increment";
const CUSTOM: &str = "custom";
const DISTANCE: &str = "distance";

/// What stands before a shortcut set's name in its choice, so that no name is [`FOLLOW`].
const SET: &str = "set:";

/// A choice row: Follow Preferences, then `choices`.
fn row(key: &'static str, label: &'static str, choices: impl IntoIterator<Item = (String, Label)>) -> Param {
    let options = std::iter::once((FOLLOW.to_string(), tl!("Follow Preferences").into())).chain(choices).collect();
    Param::new(key, label, ParamKind::choice(options, Some(FOLLOW.into())))
}

fn unit_row(key: &'static str, label: &'static str, units: &[(&'static str, &'static str)]) -> Param {
    row(key, label, units.iter().map(|&(id, label)| (id.to_string(), tl!(label).into())))
}

fn switch_row(key: &'static str, label: &'static str) -> Param {
    row(key, label, [("on".to_string(), tl!("On").into()), ("off".to_string(), tl!("Off").into())])
}

/// The length of a custom Keyboard Increment, in the bounds of the preference.
fn distance_row(lengths: LengthUnits) -> Param {
    let distance = Param::number(DISTANCE, tl!("Distance:"), 1.0, 1.0, 4).length(lengths).enabled_when(INCREMENT, CUSTOM);
    match prefscmds::spec(KEYBOARD_INCREMENT).map(|spec| spec.kind) {
        Some(PrefKind::Length { min, max, .. }) => distance.bounds(Some(min), Some(max)),
        _ => distance,
    }
}

/// A shortcut set's name as Keyboard Shortcuts shows it: a built-in one in the interface language.
fn set_label(name: &str) -> Label {
    PRESETS.iter().find(|preset| **preset == name).map_or_else(|| name.to_owned().into(), |preset| tl!(preset).into())
}

/// The dialog's rows, with the shortcut sets `sets` to choose from.
fn params(lengths: LengthUnits, sets: &[String]) -> Vec<Param> {
    vec![
        Param::section(tl!("Units")),
        unit_row("general", tl!("General:"), UNITS),
        unit_row("stroke", tl!("Stroke:"), UNITS),
        unit_row("type", tl!("Type:"), TYPE_UNITS),
        Param::section(tl!("Keyboard")),
        row(INCREMENT, tl!("Keyboard Increment:"), [(CUSTOM.to_string(), tl!("Custom").into())]),
        distance_row(lengths),
        row(SHORTCUT_SET, tl!("Shortcut Set:"), sets.iter().map(|name| (format!("{SET}{name}"), set_label(name)))),
        Param::section(tl!("Snapping")),
        switch_row("smartGuides", tl!("Smart Guides:")),
        switch_row("snapToGrid", tl!("Snap to Grid:")),
        switch_row("snapToPoint", tl!("Snap to Point:")),
        switch_row("snapToPixel", tl!("Snap to Pixel:")),
        switch_row("snapToGlyph", tl!("Snap to Glyph:")),
        Param::section(tl!("View")),
        switch_row("grid", tl!("Show Grid:")),
    ]
}

/// The dialog's fields for the workspace's options `set` (keys and values as the command takes them); `increment` is the
/// shared Keyboard Increment, which the Distance field shows until the workspace has its own.
fn opening(set: &Value, increment: f64) -> Map<String, Value> {
    let mut fields = Map::new();
    for (key, _) in UNIT_KEYS {
        fields.insert(key.into(), set.get(key).cloned().unwrap_or_else(|| FOLLOW.into()));
    }
    for option in &VIEW_OPTIONS {
        let choice = set.get(option.key).and_then(Value::as_bool).map_or(FOLLOW, |on| if on { "on" } else { "off" });
        fields.insert(option.key.into(), choice.into());
    }
    let own = set.get(KEYBOARD_INCREMENT);
    fields.insert(INCREMENT.into(), own.map_or(FOLLOW, |_| CUSTOM).into());
    fields.insert(DISTANCE.into(), own.cloned().unwrap_or_else(|| json!(increment)));
    let name = set.get(SHORTCUT_SET).and_then(Value::as_str);
    fields.insert(SHORTCUT_SET.into(), name.map_or_else(|| FOLLOW.into(), |name| format!("{SET}{name}").into()));
    fields
}

/// The command params of the dialog's fields: Follow Preferences is null.
fn command_params(mut fields: Map<String, Value>) -> Map<String, Value> {
    let distance = fields.remove(DISTANCE).unwrap_or(Value::Null);
    let custom = fields.remove(INCREMENT).is_some_and(|choice| choice == CUSTOM);
    fields.insert(KEYBOARD_INCREMENT.into(), if custom { distance } else { Value::Null });
    for (key, value) in &mut fields {
        let Some(choice) = value.as_str() else { continue };
        if choice == FOLLOW {
            *value = Value::Null;
        } else if key == SHORTCUT_SET {
            *value = choice.strip_prefix(SET).into();
        } else if VIEW_OPTIONS.iter().any(|option| option.key == key) {
            *value = json!(choice == "on");
        }
    }
    fields
}

/// Open the dialog with the current workspace's options. OK sets only the rows that changed on that
/// workspace, and is refused, with the dialog left open, once another workspace has become current.
/// An error when there is no window to open it in.
pub fn open(app: &mut VectorcraftApp) -> Result<(), String> {
    let Some(ctx) = app.ui_ctx.clone() else { return Err("no window".into()) };
    let lengths = general_lengths(app);
    let set = options::listed(&app.ui);
    let mut sets = app.ui.shortcut_sets.names(&BUILTINS);
    // A set the workspace names and that no longer exists stays its choice until another is picked.
    if let Some(name) = set.get(SHORTCUT_SET).and_then(Value::as_str)
        && !sets.iter().any(|set| set == name)
    {
        sets.push(name.to_owned());
    }
    let rows = params(lengths, &sets);
    let fields = form::fields_of(&rows, &opening(&set, app.session.prefs.keyboard_increment));
    let before = command_params(form::json_of(&rows, &fields));
    let dialog = HostedParamDialog::new(&ctx, KIND, fields, move |fields| {
        ParamDialog::new(KIND, tl!("Workspace Options"), params(lengths, &sets)).values(Bind::bound(fields))
    });
    let opened_in = app.ui.workspaces.set.current.clone();
    let transition = std::sync::Arc::clone(&app.ui.workspace_transition);
    // A refusal keeps the dialog open with the reason under its rows.
    let ok = move |app: &mut VectorcraftApp, r: &ParamResult| {
        if app.ui.workspaces.set.current != opened_in || !std::sync::Arc::ptr_eq(&app.ui.workspace_transition, &transition) {
            return Err("another workspace became current after Workspace Options opened; cancel and open it again".to_string());
        }
        let mut changed = command_params(form::json_of(&rows, &r.fields));
        changed.retain(|key, value| before.get(key) != Some(value));
        if changed.is_empty() {
            return Ok(());
        }
        app.run(CMD, Value::Object(changed)).map(|_| ())
    };
    open_held(app, dialog, ok).map(|_| ()).ok_or_else(|| "no window".to_string())
}
