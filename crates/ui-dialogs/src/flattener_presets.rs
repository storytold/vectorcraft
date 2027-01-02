//! Edit → Transparency Flattener Presets: every preset in a list (built-in ones in brackets, read
//! only) with the selected one's name and options beside it, or under it where the window is too
//! narrow, edited in place on saved presets (`flattener.presets.save`); New (a copy of the selected preset), Delete, Import… and Export…
//! (the selected preset) under the list. Close keeps everything: each change is saved at once.
//!
//! Fields: `selected` (a preset's name), then the selected preset's `name` and option keys
//! (setting them on a saved preset saves it; a new `name` renames it; a built-in preset refuses
//! them).

use serde_json::{Map, Value, json};
use vectorcraft_engine::cmd::flatten::{PRESET_EXTS, PRESET_FORMAT};
use vectorcraft_engine::cmd::{FlattenOptions, FlattenerPreset};

use super::preset_manager::{self, Detail, ManagerAction, ManagerEvent, ManagerRow, Source};
use super::{flatten, form};
use crate::VectorcraftApp;

/// The dialog key of Transparency Flattener Presets.
const KEY: &str = "flattenerPresets";

/// How the preset manager reads and changes flattener presets.
pub(crate) static SOURCE: Source = Source {
    key: KEY,
    title: || tl!("Transparency Flattener Presets").to_string(),
    actions: &[ManagerAction::New, ManagerAction::Delete, ManagerAction::Import, ManagerAction::Export],
    editor: false,
    renames: true,
    rows,
    stored,
    detail,
    run,
};

/// Open on a preset name or built-in ID in `selected`. An omitted selection opens the first preset.
pub fn open(app: &mut VectorcraftApp, selected: Option<&str>) -> Result<(), String> {
    let selected = selected.unwrap_or(FlattenOptions::PRESETS[0]);
    let preset = app.session().flattener_preset(selected).ok_or_else(|| preset_manager::no_preset(selected))?;
    preset_manager::open(app, &SOURCE, &preset.name)
}

/// The presets, the built-in ones first.
fn rows(app: &VectorcraftApp) -> Vec<ManagerRow> {
    FlattenOptions::builtin_presets()
        .into_iter()
        .map(|preset| ManagerRow::new(preset.name, true))
        .chain(app.session().prefs.flattener_presets.iter().map(|preset| ManagerRow::new(preset.name.as_str(), false)))
        .collect()
}

/// The stored preset `name`.
fn stored(app: &VectorcraftApp, name: &str) -> Value {
    let built_ins = FlattenOptions::builtin_presets();
    let found = built_ins.iter().chain(&app.session().prefs.flattener_presets).find(|preset| preset.name == name);
    found.and_then(|preset| serde_json::to_value(preset).ok()).unwrap_or_default()
}

/// The details of the preset `name`: its options, read only on a built-in preset.
fn detail(app: &VectorcraftApp, name: &str) -> Vec<Detail> {
    let presets = app.session().flattener_presets();
    let Some((at, preset)) = presets.iter().enumerate().find(|(_, preset)| preset.name == name) else { return Vec::new() };
    let built_in = at < FlattenOptions::PRESETS.len();
    let params = flatten::option_params(&[], "");
    let mut map = Map::new();
    flatten::put_options(&mut map, &preset.options);
    let mut out = Vec::new();
    // A saved preset's name is the manager's Name field.
    if built_in {
        out.push(Detail::Line(tl!("Name").to_string(), preset.name.clone()));
    }
    let fields = form::fields_of(&params, &map);
    out.push(Detail::Rows(params, fields, built_in));
    if built_in {
        out.push(Detail::Note(tl!("Built-in presets don't change: New makes a copy you can edit.").to_string()));
    }
    out
}

/// The saved or built-in preset `name`, with whether it is a built-in one.
fn find(app: &VectorcraftApp, name: &str) -> Option<(FlattenerPreset, bool)> {
    let presets = app.session().flattener_presets();
    let (at, preset) = presets.into_iter().enumerate().find(|(_, preset)| preset.name == name)?;
    Some((preset, at < FlattenOptions::PRESETS.len()))
}

/// Carries out `event` on the preset `current`.
fn run(app: &mut VectorcraftApp, event: &ManagerEvent, current: &str) -> Result<Option<String>, String> {
    let select = |saved: Value| saved["name"].as_str().map(str::to_owned);
    match event {
        ManagerEvent::Select(_) | ManagerEvent::Action(ManagerAction::Edit) => Ok(None),
        ManagerEvent::Action(ManagerAction::New) => Ok(select(app.run("flattener.presets.save", json!({ "preset": current }))?)),
        ManagerEvent::Action(ManagerAction::Delete) => {
            let i = app.session().prefs.flattener_presets.iter().position(|p| p.name == current);
            app.run("flattener.presets.delete", json!({ "name": current }))?;
            let above = preset_manager::above(i, FlattenOptions::PRESETS.len());
            Ok(app.session().flattener_presets().get(above).map(|p| p.name.clone()))
        }
        ManagerEvent::Action(ManagerAction::Import) => {
            preset_manager::import(app, KEY, "flattener.presets.import", "flattener presets", "Flattener presets", PRESET_EXTS)
        }
        ManagerEvent::Action(ManagerAction::Export) => preset_manager::export(app, "flattener.presets.export", PRESET_FORMAT, current),
        // A new name that is taken or a built-in one is refused by the command.
        ManagerEvent::Rename(name) if name.trim() == current => Ok(None),
        ManagerEvent::Rename(name) => Ok(select(app.run("flattener.presets.save", json!({ "name": current, "newName": name }))?)),
        ManagerEvent::SetOption(key, value) => {
            if !app.session().prefs.flattener_presets.iter().any(|preset| preset.name == current) {
                return Err(preset_manager::no_preset(current));
            }
            app.run("flattener.presets.save", json!({ "name": current, "options": { (key): value } }))?;
            Ok(None)
        }
        ManagerEvent::Edited(fields) => {
            let Some((preset, false)) = find(app, current) else { return Ok(None) };
            let params = flatten::option_params(&[], "");
            let options = FlattenOptions::from_params(&Value::Object(form::json_of(&params, fields))).map_err(|e| e.to_string())?;
            if options != preset.options {
                app.run("flattener.presets.save", json!({ "name": current, "options": options }))?;
            }
            Ok(None)
        }
    }
}

/// What the interface's tests read of this module.
#[cfg(any(test, feature = "testing"))]
pub mod testing {

    /// `KEY` of this module.
    pub const KEY: &str = super::KEY;
}
