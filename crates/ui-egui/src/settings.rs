//! The preferences file: `config.toml` in the settings folder, held by craft-settings' store.
//! The UI state is the one saved section; the engine preferences ride in `UiState::engine_prefs`.

use craft::settings::{MergeRule, SectionError, Settings};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::{UiState, VectorcraftApp};

/// What VectorCraft saves between runs.
#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct AppSettings {
    /// The UI state with the engine preferences (`engine_prefs`).
    pub ui: UiState,
}

impl Settings for AppSettings {
    const APP_ID: &'static str = "vectorcraft";
    const FOLDER_NAME: &'static str = "VectorCraft";
    const SCHEMA_VERSION: u32 = 1;

    /// The last Export As is one choice: two windows' exports never save the format of one with the artboards of the other.
    fn merge_rule(path: &[&str]) -> MergeRule {
        match path {
            ["ui", "export_as_last"] => MergeRule::Whole,
            _ => MergeRule::ByKey,
        }
    }
}

/// Reads an old `ui.json` (VectorCraft's or DrawCraft's): older layouts converted, what this version
/// cannot read of the docking data dropped and reported as a reset `docking` value.
pub fn parse_legacy(bytes: &[u8]) -> Result<(AppSettings, Vec<SectionError>), String> {
    let mut raw: Value = serde_json::from_slice(bytes).map_err(|e| e.to_string())?;
    name_current_action_set(&mut raw);
    let bytes = serde_json::to_vec(&raw).map_err(|e| e.to_string())?;
    let read = UiState::read_preferences(&bytes).ok_or_else(|| "the preferences are not readable".to_string())?;
    let errors = if read.intact {
        Vec::new()
    } else {
        vec![SectionError { section: "docking".into(), message: "part of the saved layout could not be read and was reset".into() }]
    };
    Ok((AppSettings { ui: read.ui }, errors))
}

/// Old files saved the current Actions set as an index; sets are identified by name now, so another
/// window's added or removed sets do not move the choice.
fn name_current_action_set(raw: &mut Value) {
    let Some(map) = raw.as_object_mut() else { return };
    let Some(index) = map.get("action_set").and_then(Value::as_u64) else { return };
    let name = usize::try_from(index).ok().and_then(|i| map.get("action_sets")?.get(i)?.get("name")).cloned();
    match name {
        Some(name) => map.insert("action_set".into(), name),
        None => map.remove("action_set"),
    };
}

/// The settings `app` would save now. What a start resets (the status line, the popped-out panel,
/// the palette) is left at its default, so it never makes a change to save.
pub fn from_app(app: &VectorcraftApp) -> AppSettings {
    let mut ui = app.ui.clone();
    ui.palette_open = false;
    ui.palette_query.clear();
    ui.status.clear();
    ui.open_panel = None;
    // Open Recent keeps entries past its limit only while a lookup that may remove an entry runs
    // (`io::note_recent`); the saved list keeps the newest.
    ui.recent_files.truncate(crate::io::MAX_RECENT_FILES);
    let files = &ui.recent_files;
    ui.recent_keys.retain(|p, _| files.contains(p));
    // TOML has no null: the engine preferences are always a table.
    let prefs = app.session.prefs.to_json();
    ui.engine_prefs = if prefs.is_null() { Value::Object(Default::default()) } else { prefs };
    AppSettings { ui }
}

/// The UI state as the preferences file holds it. TOML has no null, so the action steps are
/// rewritten without one ([`crate::panels::actions::prefs::without_nulls`]) and every other null is
/// removed ([`keeps`]).
impl Serialize for AppSettings {
    fn serialize<S: serde::Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        #[derive(Serialize)]
        struct Saved {
            ui: Value,
        }
        let mut ui = serde_json::to_value(&self.ui).map_err(serde::ser::Error::custom)?;
        if let Some(sets) = ui.get_mut("action_sets") {
            crate::panels::actions::prefs::without_nulls(sets);
        }
        keeps(&mut ui);
        Saved { ui }.serialize(s)
    }
}

/// Whether `value` is null or holds a null at any depth.
pub(crate) fn holds_null(value: &Value) -> bool {
    match value {
        Value::Null => true,
        Value::Object(map) => map.values().any(holds_null),
        Value::Array(items) => items.iter().any(holds_null),
        _ => false,
    }
}

/// Removes every null inside `value`, at every depth, and says whether what is left can be saved:
/// false for a null and for an array with an element that cannot. An object entry that cannot be
/// saved is removed whole, so it reads as its default, as a null did: removing only an array's null
/// element would shift the elements after it. A non-finite number is a null in JSON, so it goes too.
fn keeps(value: &mut Value) -> bool {
    match value {
        Value::Null => false,
        Value::Object(map) => {
            map.retain(|_, v| keeps(v));
            true
        }
        Value::Array(items) => items.iter_mut().all(keeps),
        _ => true,
    }
}
