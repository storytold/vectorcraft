//! The preferences file: `config.toml` in the settings folder, held by craft-settings' store.
//! The UI state is the one saved section; the engine preferences ride in `UiState::engine_prefs`.

use craft::settings::{MergeRule, SectionError, Settings};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use vectorcraft_engine::cmd::prefscmds::CONFINED_FOLDERS;

use crate::{UiState, VectorcraftApp};

/// What VectorCraft saves between runs.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct AppSettings {
    /// The UI state with the engine preferences (`engine_prefs`).
    pub ui: UiState,
}

impl Settings for AppSettings {
    const APP_ID: &'static str = "vectorcraft";
    const FOLDER_NAME: &'static str = "VectorCraft";
    const SCHEMA_VERSION: u32 = 1;

    /// The last Export As is one choice: two windows' exports never save the format of one with the artboards of the other.
    /// So are the last Export for Screens and the record of who chose a folder ([`CONFINED_FOLDERS`]): it always names the folder it is about.
    fn merge_rule(path: &[&str]) -> MergeRule {
        match path {
            ["ui", "export_as_last"] | ["ui", "engine_prefs", "lastScreenExport"] => MergeRule::Whole,
            [key] if CONFINED_FOLDERS.contains(key) => MergeRule::Whole,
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
    // A setting that a held key inverts is saved with its own value.
    crate::shortcuts::switches::own_values(app, &mut ui);
    AppSettings { ui }
}

/// The UI state as the preferences file holds it. TOML has no null, so the action steps are
/// rewritten without one ([`crate::panels::actions::prefs::without_nulls`]) and every other null is
/// removed ([`keeps`]). The records of who chose a folder ([`CONFINED_FOLDERS`]) are kept beside the
/// UI state: a version that doesn't know them leaves them in the file when it saves, and would
/// remove them from the engine preferences.
impl Serialize for AppSettings {
    fn serialize<S: serde::Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        #[derive(Serialize)]
        struct Saved {
            ui: Value,
            #[serde(flatten)]
            records: serde_json::Map<String, Value>,
        }
        let mut ui = serde_json::to_value(&self.ui).map_err(serde::ser::Error::custom)?;
        if let Some(sets) = ui.get_mut("action_sets") {
            crate::panels::actions::prefs::without_nulls(sets);
        }
        keeps(&mut ui);
        let mut records = serde_json::Map::new();
        if let Some(prefs) = ui.get_mut("engine_prefs").and_then(Value::as_object_mut) {
            for key in CONFINED_FOLDERS {
                records.extend(prefs.remove(key).map(|record| (key.to_string(), record)));
            }
        }
        Saved { ui, records }.serialize(s)
    }
}

/// Reads what [`AppSettings`] saves: the records of who chose a folder ([`CONFINED_FOLDERS`]) go back
/// into the engine preferences.
impl<'de> Deserialize<'de> for AppSettings {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        #[derive(Default, Deserialize)]
        #[serde(default)]
        struct Saved {
            ui: UiState,
            #[serde(rename = "fontsFolderConfined")]
            fonts: Option<Value>,
            #[serde(rename = "pluginsFolderConfined")]
            plugins: Option<Value>,
        }
        let Saved { mut ui, fonts, plugins } = Saved::deserialize(d)?;
        if let Some(prefs) = ui.engine_prefs.as_object_mut() {
            for (key, record) in CONFINED_FOLDERS.into_iter().zip([fonts, plugins]) {
                prefs.extend(record.map(|record| (key.to_string(), record)));
            }
        }
        Ok(Self { ui })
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

#[cfg(test)]
mod tests {
    use craft::settings::SettingsStore;
    use serde_json::json;
    use vectorcraft_testkit::TempDir;

    use super::*;

    /// The settings as a version without the records of who chose a folder reads and saves them.
    #[derive(Clone, Default, PartialEq, Serialize, Deserialize)]
    #[serde(default)]
    struct EarlierSettings {
        ui: serde_json::Map<String, Value>,
    }

    impl Settings for EarlierSettings {
        const APP_ID: &'static str = AppSettings::APP_ID;
        const FOLDER_NAME: &'static str = AppSettings::FOLDER_NAME;
        const SCHEMA_VERSION: u32 = AppSettings::SCHEMA_VERSION;
    }

    /// An earlier version that saves the preferences leaves the records of the folders a confined
    /// client set in the file, though its own preferences have none.
    #[test]
    fn an_earlier_version_keeps_the_records_of_confined_folders() {
        let dir = TempDir::new("settings-earlier-version");
        let (mut store, _) = SettingsStore::<AppSettings>::open_at(&*dir);
        let folders = json!({
            "fontsFolder": "/work/fonts",
            "fontsFolderConfined": {"folder": "/work/fonts", "real": "/disk/fonts"},
            "pluginsFolder": "/work/plugins",
            "pluginsFolderConfined": {"folder": "/work/plugins", "real": "", "lifted": true},
        });
        store.update(|s| s.ui.engine_prefs = folders.clone());
        store.flush().unwrap();

        let (mut earlier, _) = SettingsStore::<EarlierSettings>::open_at(&*dir);
        earlier.update(|s| {
            // It writes only the preferences it has.
            let prefs = s.ui["engine_prefs"].as_object_mut().unwrap();
            prefs.retain(|key, _| !CONFINED_FOLDERS.contains(&key.as_str()));
            prefs.insert("showToolTips".into(), json!(false));
        });
        earlier.flush().unwrap();

        let mut expected = folders;
        expected["showToolTips"] = json!(false);
        assert_eq!(SettingsStore::<AppSettings>::open_at(&*dir).0.get().ui.engine_prefs, expected);
    }

    /// Two windows that each export for screens leave the choices of one of the exports, not the folder of one with the
    /// prefix of the other.
    #[test]
    fn the_last_export_for_screens_is_saved_whole() {
        let dir = TempDir::new("settings-last-screens");
        let last = |folder: &str, prefix: &str| json!({"lastScreenExport": {"folder": folder, "prefix": prefix}});
        let (mut first, _) = SettingsStore::<AppSettings>::open_at(&*dir);
        first.update(|s| s.ui.engine_prefs = last("/work/a", "a-"));
        first.flush().unwrap();
        let (mut second, _) = SettingsStore::<AppSettings>::open_at(&*dir);
        first.update(|s| s.ui.engine_prefs = last("/work/b", "a-"));
        first.flush().unwrap();
        second.update(|s| s.ui.engine_prefs = last("/work/a", "c-"));
        second.flush().unwrap();
        assert_eq!(SettingsStore::<AppSettings>::open_at(&*dir).0.get().ui.engine_prefs, last("/work/a", "c-"));
    }
}
