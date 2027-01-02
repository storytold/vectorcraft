//! The preferences file: `config.toml` in the settings folder, held by craft-settings' store.
//! The UI state is the one saved section; the engine preferences ride in `UiState::engine_prefs`.

use craft::settings::{MergeRule, SectionError, Settings};
use serde::de::value::MapAccessDeserializer;
use serde::de::{DeserializeOwned, DeserializeSeed, IntoDeserializer, MapAccess, Visitor};
use serde::{Deserialize, Deserializer, Serialize};
use serde_json::{Map, Value};
use vectorcraft_engine::cmd::prefscmds::CONFINED_FOLDERS;

use crate::panels::actions::{effect_values, prefs};
use crate::{UiState, VectorcraftApp};

/// What VectorCraft saves between runs.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct AppSettings {
    /// The UI state with the engine preferences (`engine_prefs`). Boxed: it takes tens of kilobytes, and the settings
    /// store passes the settings by value through many calls.
    pub ui: Box<UiState>,
    /// Whether the file these were read from has a part of an action or of an action set that could not be read, so
    /// that `ui.actions` lacks it. It is not saved. [`from_app`] never sets it, so settings read with it differ from
    /// those of the app and the next sample saves the file.
    pub unread_actions: bool,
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
/// cannot read of the docking data dropped and reported as a reset `docking` value, and any other value
/// it cannot read reset and reported by its key. Actions it cannot read are left out ([`AppSettings::unread_actions`]).
pub fn parse_legacy(bytes: &[u8]) -> Result<(AppSettings, Vec<SectionError>), String> {
    let mut raw: Value = serde_json::from_slice(bytes).map_err(|e| e.to_string())?;
    name_current_action_set(&mut raw);
    let unread_actions = raw.get(ACTION_SETS).is_some_and(|saved| prefs::read(saved).1);
    let bytes = serde_json::to_vec(&raw).map_err(|e| e.to_string())?;
    let mut read = UiState::read_preferences(&bytes).ok_or_else(|| "the preferences are not readable".to_string())?;
    effect_values::convert_read_list(&mut read.ui.actions);
    // The report is logged, so it has the names of the settings and none of the saved values.
    let reset = |section| SectionError { section, message: "a saved value could not be read and was reset".into() };
    let mut errors: Vec<SectionError> = read.unread.into_iter().map(reset).collect();
    if !read.intact {
        errors.push(SectionError { section: "docking".into(), message: "part of the saved layout could not be read and was reset".into() });
    }
    Ok((AppSettings { ui: Box::new(read.ui), unread_actions }, errors))
}

/// The saved key of [`UiState::actions`].
const ACTION_SETS: &str = "action_sets";

/// Reads `saved` as `T`, one value at a time when it does not fit whole. A value that does not fit is
/// read as its default and returned by its dotted key path, and every other value is kept: what the
/// settings store does for `config.toml`, here for JSON. A path ends before a key the user chose, such
/// as a file's path. Every field of `T` needs a default. None when the values that fit one by one do not
/// fit together (a field saved under two of its names).
pub(crate) fn read_values<T: Default + Serialize + DeserializeOwned>(saved: &Map<String, Value>) -> Option<(T, Vec<String>)> {
    if let Ok(whole) = serde_json::from_value(Value::Object(saved.clone())) {
        return Some((whole, Vec::new()));
    }
    let defaults = serde_json::to_value(T::default()).ok()?;
    let mut unread = Vec::new();
    let mut read = Map::new();
    for (key, value) in saved {
        let fits = |value| serde_json::from_value::<T>(object_with(&Map::new(), key, value)).is_ok();
        if let Some(value) = readable_part(value, defaults.get(key), key, &fits, &mut unread) {
            read.insert(key.clone(), value);
        }
    }
    Some((serde_json::from_value(Value::Object(read)).ok()?, unread))
}

/// `base` with `value` under `key`.
fn object_with(base: &Map<String, Value>, key: &str, value: Value) -> Value {
    let mut object = base.clone();
    object.insert(key.to_owned(), value);
    Value::Object(object)
}

/// What of `value` can be read, as `fits` says of a value in its place: all of it, or for an object its
/// readable entries, with those of `default` when it needs them. None when nothing of it can be used.
/// The `path` of what is left out is added to `unread`.
fn readable_part(value: &Value, default: Option<&Value>, path: &str, fits: &dyn Fn(Value) -> bool, unread: &mut Vec<String>) -> Option<Value> {
    fn report(unread: &mut Vec<String>, path: &str) {
        if unread.last().is_none_or(|last| last != path) {
            unread.push(path.to_owned());
        }
    }
    if fits(value.clone()) {
        return Some(value.clone());
    }
    let reported = unread.len();
    let default = default.filter(|default| !default.is_null());
    if let Some(entries) = value.as_object().filter(|_| default.is_none_or(Value::is_object)) {
        let defaults = default.and_then(Value::as_object).cloned().unwrap_or_default();
        let (mut kept, mut waiting) = (Map::new(), Vec::new());
        for (key, entry) in entries {
            if fits(object_with(&defaults, key, entry.clone())) {
                kept.insert(key.clone(), entry.clone());
            } else {
                waiting.push((key, entry));
            }
        }
        let mut filled = defaults.clone();
        filled.extend(kept.clone());
        // An entry may fit only beside another one that the object needs and that has no default.
        loop {
            let before = waiting.len();
            waiting.retain(|(key, entry)| {
                let fit = fits(object_with(&filled, key, (*entry).clone()));
                if fit {
                    kept.insert((*key).clone(), (*entry).clone());
                    filled.insert((*key).clone(), (*entry).clone());
                }
                !fit
            });
            if waiting.len() == before {
                break;
            }
        }
        for (key, entry) in waiting {
            // A key the defaults lack may be one the user chose, so the report ends at the object.
            let default = defaults.get(key);
            let path = if default.is_some() { format!("{path}.{key}") } else { path.to_owned() };
            let part = readable_part(entry, default, &path, &|part| fits(object_with(&filled, key, part)), unread);
            if let Some(part) = part {
                kept.insert(key.clone(), part.clone());
                filled.insert(key.clone(), part);
            }
        }
        // An entry left out reads as one the file does not have, or gets its default when the object needs
        // it. Entries that fit one by one must still fit together, or the object is reset whole.
        if let Some(part) = [kept, filled].into_iter().map(Value::Object).find(|part| fits(part.clone())) {
            if unread.len() == reported {
                report(unread, path);
            }
            return Some(part);
        }
    }
    unread.truncate(reported);
    report(unread, path);
    None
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
    let mut ui = Box::new(app.ui.clone());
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
    // Hidden guides that show only while the Guide Grid dialog is open are saved as hidden.
    if app.object_dialogs.guide_grid.as_ref().is_some_and(|open| open.shows_hidden_guides()) {
        ui.view.guides = false;
    }
    crate::workspaces::options::prepare_save(&mut ui);
    AppSettings { ui, unread_actions: false }
}

/// The UI state as the preferences file holds it. TOML has no null, so the action steps are
/// rewritten without one ([`crate::panels::actions::prefs::without_nulls`]) and every other null is
/// removed ([`keeps`]). The Scribble angles and Pucker & Bloat amounts in the steps are
/// converted as in an action set file ([`effect_values`]). The records of who chose a folder ([`CONFINED_FOLDERS`])
/// are kept beside the UI state: a version that doesn't know them leaves them in the file when it saves, and would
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
        if let Some(sets) = ui.get_mut(ACTION_SETS) {
            effect_values::convert_saved_sets(sets);
            prefs::without_nulls(sets);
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
/// into the engine preferences. The action sets are read apart from the UI state, for [`AppSettings::unread_actions`].
impl<'de> Deserialize<'de> for AppSettings {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        #[derive(Default, Deserialize)]
        #[serde(default)]
        struct Saved {
            ui: SavedUi,
            #[serde(rename = "fontsFolderConfined")]
            fonts: Option<Value>,
            #[serde(rename = "pluginsFolderConfined")]
            plugins: Option<Value>,
        }
        let Saved { ui: SavedUi { mut ui, sets }, fonts, plugins } = Saved::deserialize(d)?;
        let mut unread_actions = false;
        if let Some(sets) = sets {
            (ui.actions, unread_actions) = prefs::read(&sets);
        }
        effect_values::convert_read_list(&mut ui.actions);
        if let Some(prefs) = ui.engine_prefs.as_object_mut() {
            for (key, record) in CONFINED_FOLDERS.into_iter().zip([fonts, plugins]) {
                prefs.extend(record.map(|record| (key.to_string(), record)));
            }
        }
        Ok(Self { ui, unread_actions })
    }
}

/// The saved UI state without its [`ACTION_SETS`], and the value saved under that key.
#[derive(Default)]
struct SavedUi {
    ui: Box<UiState>,
    sets: Option<Value>,
}

impl<'de> Deserialize<'de> for SavedUi {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        d.deserialize_map(SavedUiVisitor)
    }
}

/// Reads a [`SavedUi`] from the map of the UI state.
struct SavedUiVisitor;

impl<'de> Visitor<'de> for SavedUiVisitor {
    type Value = SavedUi;

    fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("the UI state")
    }

    fn visit_map<A: MapAccess<'de>>(self, map: A) -> Result<SavedUi, A::Error> {
        let mut sets = None;
        let ui = Box::<UiState>::deserialize(MapAccessDeserializer::new(WithoutSets { map, sets: &mut sets }))?;
        Ok(SavedUi { ui, sets })
    }
}

/// The entries of `map` without [`ACTION_SETS`], whose value goes into `sets`.
struct WithoutSets<'a, A> {
    map: A,
    sets: &'a mut Option<Value>,
}

impl<'de, A: MapAccess<'de>> MapAccess<'de> for WithoutSets<'_, A> {
    type Error = A::Error;

    fn next_key_seed<K: DeserializeSeed<'de>>(&mut self, seed: K) -> Result<Option<K::Value>, A::Error> {
        while let Some(key) = self.map.next_key::<String>()? {
            if key != ACTION_SETS {
                return seed.deserialize(key.into_deserializer()).map(Some);
            }
            *self.sets = Some(self.map.next_value()?);
        }
        Ok(None)
    }

    fn next_value_seed<V: DeserializeSeed<'de>>(&mut self, seed: V) -> Result<V::Value, A::Error> {
        self.map.next_value_seed(seed)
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

    /// Each value of an old file that cannot be read is reported by its setting, the layout as
    /// `docking`, and no saved value is in the report.
    #[test]
    fn an_old_file_reports_the_settings_that_were_reset() {
        let old = json!({"toolbar_compact": "secret", "docking": 7, "toolbar_advanced": true});
        let (settings, errors) = parse_legacy(&serde_json::to_vec(&old).unwrap()).unwrap();
        assert!(settings.ui.toolbar_advanced);
        assert_eq!(errors.iter().map(|e| e.section.as_str()).collect::<Vec<_>>(), ["toolbar_compact", "docking"]);
        assert!(!format!("{errors:?}").contains("secret"));
    }

    /// Saved action sets with every kind of value read back whole, from the current file and from an old one. A part
    /// that cannot be read is noted, wherever it is, and the readable actions around it are kept.
    #[test]
    fn a_part_of_an_action_that_cannot_be_read_is_noted() {
        let read = |sets: &Value| {
            let ui = json!({ "action_sets": sets });
            let (old, _) = parse_legacy(ui.to_string().as_bytes()).unwrap();
            let new: AppSettings = serde_json::from_value(json!({ "ui": ui })).unwrap();
            assert_eq!(old.ui.actions, new.ui.actions, "{sets}");
            assert_eq!(old.unread_actions, new.unread_actions, "{sets}");
            new
        };
        let with = |key: &str, value: Value| {
            let mut action = json!({
                "name": "Whole", "automaticAlignTo": true, "excluded_steps": [0], "dialog_steps": [1], "color": "red",
                "key": {"key": 2, "shift": true},
                "steps": [["edit.undo"], ["object.move", {"dx": 1}], ["edit.redo", {}, "{\"a\":null}"]],
            });
            action[key] = value;
            json!([{ "name": "Mine", "actions": [action, { "name": "Last", "steps": [] }] }, { "name": "Empty" }])
        };
        let whole = read(&with("name", json!("Whole")));
        assert!(!whole.unread_actions);
        assert_eq!(whole.ui.actions.sets(), ["Mine", "Empty"]);
        let action = whole.ui.actions.action(0).unwrap();
        assert_eq!(action.steps[2].params, json!({"a": null}));
        let key = crate::panels::actions::model::function_key(action).unwrap();
        assert_eq!((key.key, key.shift, key.cmd), (2, true, false));

        let all_steps: &[&str] = &["edit.undo", "object.move", "edit.redo"];
        let damaged: &[(Value, Option<&[&str]>)] = &[
            (with("name", json!(7)), None),
            (with("name", json!(" ")), None),
            (with("automaticAlignTo", json!("yes")), Some(all_steps)),
            (with("excluded_steps", json!([0, -1])), Some(all_steps)),
            (with("excluded_steps", json!([3])), Some(all_steps)),
            (with("dialog_steps", json!("all")), Some(all_steps)),
            (with("dialog_steps", json!([3])), Some(all_steps)),
            (with("color", json!("infrared")), Some(all_steps)),
            (with("key", json!({"key": 99})), Some(all_steps)),
            (with("steps", json!("edit.undo")), Some(&[])),
            (with("steps", json!([["edit.undo"], [7]])), Some(&["edit.undo"])),
            (with("steps", json!([["edit.redo", {}, "{"]])), Some(&[])),
            (with("steps", json!([["edit.undo"], ["edit.redo", {}, 7]])), Some(&["edit.undo"])),
        ];
        for (sets, expected) in damaged {
            let settings = read(sets);
            assert!(settings.unread_actions, "{sets}");
            assert!(settings.ui.actions.actions().iter().any(|action| action.name == "Last"), "{sets}");
            let actions = settings.ui.actions.actions();
            assert_eq!(actions.len(), 1 + usize::from(expected.is_some()), "{sets}");
            let commands = actions
                .iter()
                .find(|action| action.name == "Whole")
                .map(|action| action.steps.iter().map(|step| step.command.as_str()).collect::<Vec<_>>());
            assert_eq!(commands.as_deref(), *expected, "{sets}");
        }
        let last = json!({"name": "Mine", "actions": [{"name": "Last"}]});
        for sets in [json!([{"actions": []}, last]), json!([{"name": " "}, last]), json!([{"name": "Other", "actions": 7}, last])] {
            let settings = read(&sets);
            assert!(settings.unread_actions, "{sets}");
            assert_eq!(settings.ui.actions.actions().len(), 1, "{sets}");
        }
        assert!(read(&json!(7)).unread_actions);
        assert!(!read(&Value::Null).unread_actions);
        // A set stays when none of its actions can be read.
        assert_eq!(read(&json!([{"name": "Mine", "actions": [7]}])).ui.actions.sets(), ["Mine"]);
        // An excluded step and one with its dialog are still those steps when one before them is left out.
        let mut sets = with("steps", json!([[7], ["edit.undo"], ["edit.redo"]]));
        sets[0]["actions"][0]["excluded_steps"] = json!([0, 2]);
        let settings = read(&sets);
        let action = settings.ui.actions.action(0).unwrap();
        assert_eq!(action.steps.iter().map(|step| step.command.as_str()).collect::<Vec<_>>(), ["edit.undo", "edit.redo"]);
        assert_eq!((&action.disabled, &action.dialogs), (&[1].into(), &[0].into()));
    }

    /// The settings beside the action sets are read as their own types: a number that JSON cannot hold is not taken for
    /// a value the file does not have.
    #[test]
    fn a_setting_of_another_type_is_reported_beside_the_action_sets() {
        let dir = TempDir::new("settings-not-a-number");
        std::fs::write(dir.join("config.toml"), "schema_version = 1\n[ui]\ndocument_bar = nan\naction_sets = []\n").unwrap();
        let (store, report) = SettingsStore::<AppSettings>::open_at(&*dir);
        assert_eq!(report.section_errors.iter().map(|e| e.section.as_str()).collect::<Vec<_>>(), ["ui.document_bar"]);
        assert!(!store.get().unread_actions);
        assert!(store.get().ui.actions.sets().is_empty());
    }

    /// An object that lacks a value it needs keeps the others and gets that default. A map loses its
    /// unreadable entries only and is reported once, without their names.
    #[test]
    fn an_object_is_completed_from_its_defaults_and_a_map_is_reported_once() {
        #[derive(Debug, PartialEq, Serialize, Deserialize)]
        struct Pair {
            a: u8,
            b: u8,
        }
        #[derive(Serialize, Deserialize)]
        #[serde(default)]
        struct Saved {
            pair: Pair,
            marks: std::collections::BTreeMap<String, u8>,
        }
        impl Default for Saved {
            fn default() -> Self {
                Self { pair: Pair { a: 1, b: 2 }, marks: Default::default() }
            }
        }
        let old = json!({"pair": {"a": 5}, "marks": {"x": 1, "y": "no", "z": "no"}});
        let (saved, unread) = read_values::<Saved>(old.as_object().unwrap()).unwrap();
        assert_eq!(saved.pair, Pair { a: 5, b: 2 });
        assert_eq!(saved.marks, [("x".to_string(), 1)].into());
        assert_eq!(unread.iter().filter(|key| *key == "marks").count(), 1);
        assert_eq!(unread.iter().filter(|key| *key == "pair").count(), 1);
        assert_eq!(unread.len(), 2, "{unread:?}");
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
