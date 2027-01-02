//! The preferences file: `config.toml` in the settings folder, held by craft-settings' store.
//! The UI state is the one saved section; the engine preferences ride in `UiState::engine_prefs`.

use std::collections::HashSet;

use craft::settings::{MergeRule, SectionError, Settings};
use serde::de::value::MapAccessDeserializer;
use serde::de::{DeserializeOwned, DeserializeSeed, IntoDeserializer, MapAccess, Visitor};
use serde::{Deserialize, Deserializer, Serialize};
use serde_json::{Map, Value, json};
use vectorcraft_engine::cmd::newdoc::RECENT as RECENT_DOCUMENTS;
use vectorcraft_engine::cmd::prefscmds::CONFINED_FOLDERS;
use vectorcraft_tools::distort::perspective::define::folded_name;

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
    /// So are the last Export for Screens, the paper of the last print and the record of who chose a folder ([`CONFINED_FOLDERS`]):
    /// it always names the folder it is about.
    /// What is kept for one workspace (its layout, its bars) is one choice as well, and so are a Repeater geometry preset,
    /// a value that a script stored, a preset of a plug-in and the place where a panel last floated.
    ///
    /// A list of things the user saved merges entry by entry and a list of recent things keeps what both windows used.
    /// A list that is one arrangement (the order of the width profiles, the groups of a toolbar) is replaced whole. So
    /// are the toolbars made with New Toolbar: they belong to the current workspace, and its layout names them by number.
    fn merge_rule(path: &[&str]) -> MergeRule {
        match path {
            ["ui", "export_as_last"] | ["ui", "engine_prefs", "lastScreenExport" | "lastPrintPaper"] => MergeRule::Whole,
            ["ui", "workspaces", "records" | "edited", _] | ["ui", "workspaces", "set", "edited" | "overrides", _] => MergeRule::Whole,
            [key] if CONFINED_FOLDERS.contains(key) => MergeRule::Whole,
            ["ui", "engine_prefs", key, _] if PREFERENCE_MAPS.contains(key) => MergeRule::Whole,
            ["ui", "plugin_presets", _, _] | ["ui", "float_rects", _] => MergeRule::Whole,
            ["ui", "engine_prefs", key] => PREFERENCE_LISTS.iter().find(|(list, _)| list == key).map_or(MergeRule::ByKey, |(_, rule)| *rule),
            ["ui", ACTION_SETS] | ["ui", "shortcut_sets", "sets"] => BY_NAME,
            ["ui", "workspaces", "set", "saved"] => MergeRule::Entries {
                key: |v| {
                    let workspace = v.as_inline_table()?;
                    Some(format!("{}\n{}", workspace.get("id")?.as_str()?, workspace.get("name")?.as_str()?.to_lowercase()))
                },
            },
            ["ui", "workspaces", "edit_order"] | ["ui", "favorite_fonts"] => MergeRule::Entries { key: |v| v.as_str().map(str::to_owned) },
            ["ui", "library_panels"] => MergeRule::Entries { key: |v| Some(values_of(&json_of(v), &["kind", "id"])) },
            ["ui", "recent_files"] => MergeRule::Recent { cap: crate::io::MAX_RECENT_FILES, key: |v| v.as_str().map(str::to_owned) },
            ["ui", "recent_fonts"] => MergeRule::Recent { cap: crate::MAX_RECENT_FONTS, key: |v| v.as_str().map(str::to_ascii_lowercase) },
            ["ui", "recent_commands"] => MergeRule::Recent { cap: RECENT_COMMANDS, key: |v| Some(recent_key(&json_of(v), "id", "params")) },
            ["ui", "glyphs_panel", "recent"] => MergeRule::Recent { cap: RECENT_GLYPHS, key: |v| Some(recent_key(&json_of(v), "glyph", "font")) },
            _ => MergeRule::ByKey,
        }
    }
}

/// How many commands [`UiState::recent_commands`] keeps (`CommandPalette::remember`).
const RECENT_COMMANDS: usize = 20;

/// How many glyphs the Glyphs panel's Recently Used keeps.
const RECENT_GLYPHS: usize = 25;

/// Entries told apart by their names as they are typed.
const BY_NAME: MergeRule =
    MergeRule::Entries { key: |v| Some(v.as_inline_table().and_then(|entry| entry.get("name")?.as_str()).unwrap_or_default().trim().to_owned()) };

/// Entries whose names are the same when they differ only in the case of the letters A to Z.
const BY_NAME_ASCII_CASE: MergeRule = MergeRule::Entries {
    key: |v| Some(v.as_inline_table().and_then(|entry| entry.get("name")?.as_str()).unwrap_or_default().trim().to_ascii_lowercase()),
};

/// Entries whose names are the same when they differ only in the case of any letter, or in the two small sigmas.
const BY_NAME_ANY_CASE: MergeRule =
    MergeRule::Entries { key: |v| Some(folded_name(v.as_inline_table().and_then(|entry| entry.get("name")?.as_str()).unwrap_or_default().trim())) };

/// The lists of the engine preferences that merge entry by entry, by their saved keys. Each compares names as the
/// commands that look its entries up do. The preferences omit such a list while it is empty and the file has it
/// empty, so that a window that removed the last entry is seen to have removed that entry alone.
const PREFERENCE_LISTS: &[(&str, MergeRule)] = &[
    ("flattenerPresets", BY_NAME_ASCII_CASE),
    ("tracePresets", BY_NAME_ASCII_CASE),
    ("gradientPresets", BY_NAME_ASCII_CASE),
    ("colorThemes", BY_NAME_ASCII_CASE),
    ("newDocPresets", BY_NAME_ASCII_CASE),
    ("pdfPresets", BY_NAME_ASCII_CASE),
    ("webExportPresets", BY_NAME_ASCII_CASE),
    ("printPresets", BY_NAME_ASCII_CASE),
    (
        "widthProfiles",
        MergeRule::Entries {
            key: |v| {
                let name = v.as_inline_table().and_then(|entry| entry.get("name")?.as_str()).unwrap_or_default().trim();
                Some(name.chars().flat_map(char::to_lowercase).collect())
            },
        },
    ),
    ("perspectivePresets", BY_NAME_ANY_CASE),
    ("guideGridPresets", BY_NAME_ANY_CASE),
    ("screenExportPresets", BY_NAME),
    ("importMatches", MergeRule::Entries { key: |v| Some(values_of(&json_of(v), &["kind", "name"])) }),
    // A size used again with another bleed is another entry here, so that the newer one is saved. Each of two windows can
    // have used every size with settings of its own, so the file keeps twice as many entries as New Document lists.
    (RECENT_SIZES, MergeRule::Recent { cap: 2 * RECENT_DOCUMENTS, key: |v| Some(json_of(v).to_string()) }),
];

/// The maps of the engine preferences whose entries are saved whole, by their saved keys: the Repeater geometry presets
/// and the values that scripts stored. Like the lists in [`PREFERENCE_LISTS`], the file has them also when they are empty.
const PREFERENCE_MAPS: [&str; 2] = ["repeaterPresets", "scriptPreferences"];

/// The maps of the UI state that it omits while they are empty and that can become empty again. The file has them also
/// then, so that a window that removed the last entry is seen to have removed that entry alone.
const INTERFACE_MAPS: [&str; 2] = ["quick_actions", "float_rects"];

/// The saved key of the document sizes that New Document lists as Recent, in the engine preferences.
const RECENT_SIZES: &str = "recentNewDocs";

/// Keeps the first entry of each size in the saved `recent` documents, as New Document keeps one, and as many of them as
/// it lists: two windows can have used a size with different settings.
fn keep_one_of_each_size(recent: &mut Vec<Value>) {
    let mut seen = HashSet::new();
    recent.retain(|entry| seen.insert(values_of(entry, &["width", "height", "units", "canvas"])));
    recent.truncate(RECENT_DOCUMENTS);
}

/// A saved value as JSON.
fn json_of<V, E>(value: &V) -> Value
where
    V: Clone + IntoDeserializer<'static, E>,
    E: serde::de::Error,
{
    Value::deserialize(value.clone().into_deserializer()).unwrap_or_default()
}

/// The values `entry` has under `keys`, as one text. A missing one counts as null.
fn values_of(entry: &Value, keys: &[&str]) -> String {
    Value::from_iter(keys.iter().map(|key| entry.get(key).cloned().unwrap_or_default())).to_string()
}

/// What a recent command or glyph is told apart by: its `name` and its `detail`. Older files hold the name alone as text.
fn recent_key(entry: &Value, name: &str, detail: &str) -> String {
    match entry {
        Value::String(text) => values_of(&json!({ name: text }), &[name, detail]),
        _ => values_of(entry, &[name, detail]),
    }
}

/// The saved key of [`vectorcraft_engine::Prefs::defaults_version`], in the engine preferences and beside the UI state.
const DEFAULTS_VERSION: &str = "defaultsVersion";

/// The version that `saved` holds, if it is one.
fn version_of(saved: &Value) -> Option<u32> {
    saved.as_u64().and_then(|version| u32::try_from(version).ok())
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
/// remove them from the engine preferences. For the same reason the version of the defaults ([`DEFAULTS_VERSION`]) is
/// there too, and also stays in the engine preferences, where other versions read it. Every list in
/// [`PREFERENCE_LISTS`] and every map in [`PREFERENCE_MAPS`] and [`INTERFACE_MAPS`] is written, also an empty one.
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
            records.extend(prefs.get(DEFAULTS_VERSION).and_then(version_of).map(|version| (DEFAULTS_VERSION.to_string(), json!(version))));
            for (list, _) in PREFERENCE_LISTS {
                prefs.entry(*list).or_insert_with(|| json!([]));
            }
            for map in PREFERENCE_MAPS {
                prefs.entry(map).or_insert_with(|| json!({}));
            }
        }
        if let Some(ui) = ui.as_object_mut() {
            for map in INTERFACE_MAPS {
                ui.entry(map).or_insert_with(|| json!({}));
            }
        }
        Saved { ui, records }.serialize(s)
    }
}

/// Reads what [`AppSettings`] saves: the records of who chose a folder ([`CONFINED_FOLDERS`]) go back
/// into the engine preferences, and so does the version of the defaults when theirs is missing or lower. The empty
/// lists of [`PREFERENCE_LISTS`] and maps of [`PREFERENCE_MAPS`] are left out, as the engine preferences leave them out,
/// and each recent document size is there once. The action sets are read apart from the UI state, for [`AppSettings::unread_actions`].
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
            #[serde(rename = "defaultsVersion")]
            defaults_version: Option<Value>,
        }
        let Saved { ui: SavedUi { mut ui, sets }, fonts, plugins, defaults_version } = Saved::deserialize(d)?;
        let mut unread_actions = false;
        if let Some(sets) = sets {
            (ui.actions, unread_actions) = prefs::read(&sets);
        }
        effect_values::convert_read_list(&mut ui.actions);
        if let Some(prefs) = ui.engine_prefs.as_object_mut() {
            for (key, record) in CONFINED_FOLDERS.into_iter().zip([fonts, plugins]) {
                prefs.extend(record.map(|record| (key.to_string(), record)));
            }
            // A version in the preferences that cannot be read stays, as the engine reads it as the current one.
            let recorded = defaults_version.as_ref().and_then(version_of);
            let older = |recorded: &u32| prefs.get(DEFAULTS_VERSION).is_none_or(|saved| version_of(saved).is_some_and(|saved| saved < *recorded));
            if let Some(recorded) = recorded.filter(older) {
                prefs.insert(DEFAULTS_VERSION.to_string(), json!(recorded));
            }
            if let Some(recent) = prefs.get_mut(RECENT_SIZES).and_then(Value::as_array_mut) {
                keep_one_of_each_size(recent);
            }
            for (list, _) in PREFERENCE_LISTS {
                if prefs.get(*list).and_then(Value::as_array).is_some_and(Vec::is_empty) {
                    prefs.remove(*list);
                }
            }
            for map in PREFERENCE_MAPS {
                if prefs.get(map).and_then(Value::as_object).is_some_and(Map::is_empty) {
                    prefs.remove(map);
                }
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
    use std::collections::{BTreeMap, BTreeSet};

    use craft::settings::SettingsStore;
    use vectorcraft_engine::Prefs;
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

    /// The settings saved in `dir`.
    fn saved(dir: &std::path::Path) -> AppSettings {
        SettingsStore::<AppSettings>::open_at(dir).0.get().clone()
    }

    /// What a window does to its UI state before it saves.
    type Change<'a> = &'a dyn Fn(&mut UiState);

    /// `names` in order, for a list whose order the two windows decide.
    fn sorted<'a>(names: impl Iterator<Item = &'a str>) -> Vec<&'a str> {
        let mut names: Vec<&str> = names.collect();
        names.sort_unstable();
        names
    }

    /// Settings with the UI state `ui`.
    fn settings_of(ui: UiState) -> AppSettings {
        AppSettings { ui: Box::new(ui), unread_actions: false }
    }

    /// The settings that `dir` has after two windows opened it with the settings `start`, and `first` and then
    /// `second` changed and saved theirs.
    fn saved_by_two(dir: &std::path::Path, start: &AppSettings, first: Change<'_>, second: Change<'_>) -> AppSettings {
        let open = || SettingsStore::<AppSettings>::open_at(dir).0;
        let mut store = open();
        store.update(|s| *s = start.clone());
        store.flush().unwrap();
        let (mut one, mut two) = (open(), open());
        one.update(|s| first(&mut s.ui));
        one.flush().unwrap();
        two.update(|s| second(&mut s.ui));
        two.flush().unwrap();
        saved(dir)
    }

    /// Two windows that each print leave the paper of one of them, not the width of one with the height of the other.
    #[test]
    fn the_paper_of_the_last_print_is_saved_whole() {
        let paper = |width: u32, height: u32| json!({"lastPrintPaper": {"width": width, "height": height}});
        let dir = TempDir::new("settings-last-paper");
        let start = settings_of(UiState { engine_prefs: paper(612, 792), ..UiState::default() });
        let first = |ui: &mut UiState| ui.engine_prefs = paper(595, 842);
        let second = |ui: &mut UiState| ui.engine_prefs = paper(612, 1008);
        let saved = saved_by_two(&dir, &start, &first, &second);
        assert_eq!(saved.ui.engine_prefs["lastPrintPaper"], json!({"width": 612, "height": 1008}));
    }

    /// An entry called `name` of the preference list `key`.
    fn entry(key: &str, name: &str) -> Value {
        match key {
            "importMatches" => json!({"kind": "swatches", "name": name}),
            "recentNewDocs" => json!({"name": name, "width": name.len(), "height": 10.0, "units": "Points"}),
            _ => json!({ "name": name }),
        }
    }

    /// The names of the entries of the preference list `key`, sorted. A name that two entries have is there twice.
    fn names(settings: &AppSettings, key: &str) -> Vec<String> {
        let list = settings.ui.engine_prefs[key].as_array();
        let mut names: Vec<String> = list.into_iter().flatten().map(|entry| entry["name"].as_str().unwrap().to_owned()).collect();
        names.sort();
        names
    }

    /// Each list of the preferences keeps what both windows added, and an entry that one of them removed stays removed,
    /// also when the list of that window is then empty. The order of the two saves does not matter.
    #[test]
    fn two_windows_keep_each_others_presets() {
        for (key, _) in PREFERENCE_LISTS {
            let with = |names: &[&str]| json!({ *key: names.iter().map(|name| entry(key, name)).collect::<Vec<_>>() });
            let start = settings_of(UiState { engine_prefs: with(&["Old"]), ..UiState::default() });
            let adds = |ui: &mut UiState| ui.engine_prefs = with(&["Window A", "Old"]);
            let replaces = |ui: &mut UiState| ui.engine_prefs = with(&["Other window"]);
            // The preferences leave an empty list out.
            let empties = |ui: &mut UiState| ui.engine_prefs = json!({});
            let orders: [(Change<'_>, Change<'_>, &[&str]); 4] = [
                (&adds, &replaces, &["Other window", "Window A"]),
                (&replaces, &adds, &["Other window", "Window A"]),
                (&adds, &empties, &["Window A"]),
                (&empties, &adds, &["Window A"]),
            ];
            for (n, (first, second, expected)) in orders.into_iter().enumerate() {
                let dir = TempDir::new("settings-two-windows-presets");
                let kept = names(&saved_by_two(&dir, &start, first, second), key);
                assert_eq!(kept, expected, "{key}, order {n}");
            }
        }
    }

    /// A preset that two windows save under names that are the same to its commands is there once, as saved last, beside
    /// another preset of the window that saved first.
    #[test]
    fn a_preset_two_windows_save_under_one_name_is_there_once() {
        let rows: [(&str, &str, &str, &[&str]); _] = [
            ("tracePresets", "Sketch", "SKETCH", &["Other", "SKETCH"]),
            ("widthProfiles", "Élan", "élan", &["Other", "élan"]),
            ("widthProfiles", "σ", "ς", &["Other", "ς", "σ"]),
            ("perspectivePresets", "σ", "ς", &["Other", "ς"]),
            ("screenExportPresets", "Web", "web", &["Other", "Web", "web"]),
            ("importMatches", "Red", "Red", &["Other", "Red"]),
        ];
        for (key, first, second, kept) in rows {
            let dir = TempDir::new("settings-two-windows-one-name");
            let start = settings_of(UiState { engine_prefs: json!({}), ..UiState::default() });
            let saves_first = |ui: &mut UiState| ui.engine_prefs = json!({ key: [entry(key, first), entry(key, "Other")] });
            let saves_last = |ui: &mut UiState| ui.engine_prefs = json!({ key: [entry(key, second)] });
            assert_eq!(names(&saved_by_two(&dir, &start, &saves_first, &saves_last), key), kept, "{key}");
        }
    }

    /// Sets the one entry of the map `key`: a map of the preferences, the presets of a plug-in, or the places where
    /// panels floated.
    fn set_entry(ui: &mut UiState, key: &str, value: &Value) {
        match key {
            "plugin_presets" => ui.plugin_presets = serde_json::from_value(json!({"plugin/glow": {"Entry": value}})).unwrap(),
            "float_rects" => ui.float_rects = serde_json::from_value(json!({ "layers": value })).unwrap(),
            _ => ui.engine_prefs = json!({ key: {"Entry": value} }),
        }
    }

    /// The entry of the map `key` that [`set_entry`] set.
    fn entry_in(ui: &UiState, key: &str) -> Value {
        match key {
            "plugin_presets" => json!(ui.plugin_presets["plugin/glow"]["Entry"]),
            "float_rects" => json!(ui.float_rects["layers"]),
            _ => ui.engine_prefs[key]["Entry"].clone(),
        }
    }

    /// An entry of a map that both windows changed, or that both added, is the one saved last and never has a part of
    /// the other one.
    #[test]
    fn an_entry_of_a_map_that_two_windows_changed_is_the_one_saved_last() {
        let native = json!(craft::behavior::placement::Placement::new([640.0, 480.0], 1.0));
        for (key, old, a, b) in [
            (
                "repeaterPresets",
                json!({"extentW": 10.0, "spaceX": 1.0}),
                json!({"extentW": 20.0, "spaceX": 1.0, "guideArtAngle": 5.0}),
                json!({"extentW": 10.0, "spaceX": 2.0}),
            ),
            ("scriptPreferences", json!({"boolean": true}), json!({"integer": 4}), json!({"string": "four"})),
            ("plugin_presets", json!({"amount": 1.0, "size": 1.0}), json!({"amount": 2.0, "size": 1.0}), json!({"amount": 1.0, "size": 2.0})),
            (
                "float_rects",
                json!({"rect": [10.0, 20.0, 300.0, 400.0]}),
                json!({"rect": [10.0, 20.0, 300.0, 400.0], "native": native}),
                json!({"rect": [50.0, 20.0, 300.0, 400.0]}),
            ),
        ] {
            let mut changed = UiState::default();
            set_entry(&mut changed, key, &old);
            let added = UiState { engine_prefs: json!({}), ..UiState::default() };
            for start in [settings_of(changed), settings_of(added)] {
                for (first, second) in [(&a, &b), (&b, &a)] {
                    let dir = TempDir::new("settings-two-windows-entry");
                    let saved = saved_by_two(&dir, &start, &|ui| set_entry(ui, key, first), &|ui| set_entry(ui, key, second));
                    assert_eq!(entry_in(&saved.ui, key), *second, "{key}");
                }
            }
        }
    }

    /// A window that removes the last entry it has of a map removes that entry alone.
    #[test]
    fn a_map_that_one_window_emptied_keeps_the_entry_of_the_other() {
        let values = |names: &[&str]| json!({"scriptPreferences": names.iter().map(|name| ((*name).to_owned(), json!({"integer": 1}))).collect::<Map<_, _>>()});
        let actions = |kinds: &[&str]| kinds.iter().map(|kind| ((*kind).to_owned(), vec!["object.group".to_owned()])).collect::<BTreeMap<_, _>>();
        let has = |names: &[&str], kinds: &[&str]| UiState { engine_prefs: values(names), quick_actions: actions(kinds), ..UiState::default() };
        let start = settings_of(has(&["old"], &["path"]));
        let adds = |ui: &mut UiState| *ui = has(&["old", "new"], &["path", "type"]);
        // The preferences leave an empty map out.
        let empties = |ui: &mut UiState| {
            ui.engine_prefs = json!({});
            ui.quick_actions = BTreeMap::new();
        };
        let orders: [(Change<'_>, Change<'_>); 2] = [(&adds, &empties), (&empties, &adds)];
        for (first, second) in orders {
            let dir = TempDir::new("settings-two-windows-maps");
            let ui = saved_by_two(&dir, &start, first, second).ui;
            assert_eq!(ui.engine_prefs, values(&["new"]));
            assert_eq!(ui.quick_actions, actions(&["type"]));
        }
        let dir = TempDir::new("settings-two-windows-no-maps");
        let ui = saved_by_two(&dir, &start, &empties, &|_| {}).ui;
        assert_eq!(ui.engine_prefs, json!({}));
        assert!(ui.quick_actions.is_empty());
    }

    /// The names of the fields a type is read by.
    struct FieldNames<'a>(&'a mut &'static [&'static str]);

    impl<'de> Deserializer<'de> for FieldNames<'_> {
        type Error = serde::de::value::Error;

        fn deserialize_any<V: Visitor<'de>>(self, _: V) -> Result<V::Value, Self::Error> {
            Err(serde::de::Error::custom("no value"))
        }

        fn deserialize_struct<V: Visitor<'de>>(self, _: &'static str, fields: &'static [&'static str], visitor: V) -> Result<V::Value, Self::Error> {
            *self.0 = fields;
            self.deserialize_any(visitor)
        }

        serde::forward_to_deserialize_any! {
            bool i8 i16 i32 i64 i128 u8 u16 u32 u64 u128 f32 f64 char str string bytes byte_buf option unit unit_struct
            newtype_struct seq tuple tuple_struct map enum identifier ignored_any
        }
    }

    /// Every list of the preferences has its rule, except the order of the width profiles, which is one arrangement.
    #[test]
    fn every_list_of_the_preferences_has_a_rule() {
        let mut fields: &[&str] = &[];
        assert!(Prefs::deserialize(FieldNames(&mut fields)).is_err());
        let reads = |key: &str, value: Value| serde_json::from_value::<Prefs>(json!({ key: value })).is_ok();
        let lists: BTreeSet<&str> = fields.iter().copied().filter(|key| reads(key, json!([])) && !reads(key, json!({}))).collect();
        let ruled: BTreeSet<&str> = PREFERENCE_LISTS.iter().map(|(key, _)| *key).chain(["widthProfileOrder"]).collect();
        assert_eq!(lists, ruled);
    }

    /// The lists of the UI state keep what both windows did, whichever saves first.
    #[test]
    fn two_windows_keep_each_others_lists_of_the_interface() {
        let texts = |list: &[&str]| list.iter().map(|text| (*text).to_owned()).collect::<Vec<_>>();
        let moved = |dx: i32| serde_json::from_value::<craft::keymap::CommandRef>(json!({"id": "object.move", "params": {"dx": dx}})).unwrap();
        let library = |id: &str| serde_json::from_value::<crate::panels::library_panel::LibraryPanel>(json!({"kind": "swatches", "id": id})).unwrap();
        let start = settings_of(UiState {
            recent_files: texts(&["/old.vc"]),
            recent_fonts: texts(&["Old"]),
            favorite_fonts: texts(&["Old"]),
            recent_commands: vec![moved(1)],
            library_panels: vec![library("old")],
            ..UiState::default()
        });
        let window_a = |ui: &mut UiState| {
            ui.recent_files = texts(&["/a.vc", "/old.vc"]);
            ui.recent_fonts = texts(&["Font A", "Old"]);
            ui.favorite_fonts = texts(&["Old", "Font A"]);
            ui.recent_commands = vec![moved(2), moved(1)];
            ui.library_panels = vec![library("old"), library("a")];
        };
        // This window removes the old font and library.
        let window_b = |ui: &mut UiState| {
            ui.recent_files = texts(&["/b.vc", "/old.vc"]);
            ui.recent_fonts = texts(&["Font B", "Old"]);
            ui.favorite_fonts = texts(&["Font B"]);
            ui.recent_commands = vec![moved(3), moved(1)];
            ui.library_panels = vec![library("b")];
        };
        let orders: [(Change<'_>, Change<'_>, _, _, _); 2] = [
            (&window_a, &window_b, ["/b.vc", "/a.vc", "/old.vc"], ["Font B", "Font A", "Old"], [3, 2, 1]),
            (&window_b, &window_a, ["/a.vc", "/b.vc", "/old.vc"], ["Font A", "Font B", "Old"], [2, 3, 1]),
        ];
        for (first, second, files, fonts, moves) in orders {
            let dir = TempDir::new("settings-two-windows-lists");
            let ui = saved_by_two(&dir, &start, first, second).ui;
            assert_eq!(ui.recent_files, files);
            assert_eq!(ui.recent_fonts, fonts);
            assert_eq!(ui.recent_commands, moves.map(moved));
            assert_eq!(sorted(ui.favorite_fonts.iter().map(String::as_str)), ["Font A", "Font B"]);
            assert_eq!(sorted(ui.library_panels.iter().map(|panel| panel.id.as_str())), ["a", "b"]);
        }
    }

    /// Shortcut sets, recent glyphs and the workspaces with remembered changes of both windows are kept, and an entry
    /// that one window removed stays removed.
    #[test]
    fn two_windows_keep_each_others_shortcut_sets_glyphs_and_workspace_changes() {
        let change = |names: &'static [&'static str]| {
            move |ui: &mut UiState| {
                let sets: Vec<Value> = names.iter().map(|name| json!({"name": name, "overrides": []})).collect();
                ui.shortcut_sets = serde_json::from_value(json!({ "sets": sets })).unwrap();
                ui.glyphs_panel.recent = names.iter().map(|name| (*name).into()).collect();
                ui.workspaces.edit_order = names.iter().map(|name| (*name).to_owned()).collect();
            }
        };
        let mut old = UiState::default();
        change(&["old"])(&mut old);
        let start = settings_of(old);
        let (keeps, replaces) = (change(&["a", "old"]), change(&["b"]));
        let orders: [(Change<'_>, Change<'_>); 2] = [(&keeps, &replaces), (&replaces, &keeps)];
        for (first, second) in orders {
            let dir = TempDir::new("settings-two-windows-sets");
            let ui = saved_by_two(&dir, &start, first, second).ui;
            assert_eq!(sorted(ui.shortcut_sets.sets().keys().map(String::as_str)), ["a", "b"]);
            assert_eq!(sorted(ui.glyphs_panel.recent.iter().map(|recent| recent.glyph.as_str())), ["a", "b"]);
            assert_eq!(sorted(ui.workspaces.edit_order.iter().map(String::as_str)), ["a", "b"]);
        }
    }

    /// Recent files of two windows stop at the limit, with the newest of the window that saved last first.
    #[test]
    fn recent_files_of_two_windows_stop_at_the_limit() {
        let limit = crate::io::MAX_RECENT_FILES;
        let dir = TempDir::new("settings-two-windows-recent");
        let old: Vec<String> = (0..limit).map(|n| format!("/old {n}.vc")).collect();
        let start = settings_of(UiState { recent_files: old.clone(), ..UiState::default() });
        let opens = |path: &'static str| {
            move |ui: &mut UiState| {
                ui.recent_files.insert(0, path.to_owned());
                ui.recent_files.truncate(crate::io::MAX_RECENT_FILES);
            }
        };
        let ui = saved_by_two(&dir, &start, &opens("/a.vc"), &opens("/b.vc")).ui;
        let expected: Vec<String> = ["/b.vc".to_owned(), "/a.vc".to_owned()].into_iter().chain(old.into_iter().take(limit - 2)).collect();
        assert_eq!(ui.recent_files, expected);
    }

    /// The newest document size used again with another bleed is saved with that bleed, by one window and by two. The size
    /// is listed once, and the other sizes of the full list stay.
    #[test]
    fn a_recent_document_size_is_saved_with_its_last_settings() {
        let used = |bleed: f64| {
            move |ui: &mut UiState| {
                let bleeds = std::iter::once(bleed).chain(std::iter::repeat(0.5)).take(RECENT_DOCUMENTS);
                let size = |(at, bleed): (usize, f64)| json!({"name": "Size", "width": 10 + at, "height": 20.0, "units": "Points", "bleed": bleed});
                ui.engine_prefs = json!({"recentNewDocs": bleeds.enumerate().map(size).collect::<Vec<_>>()});
            }
        };
        let mut old = UiState::default();
        used(1.0)(&mut old);
        let start = settings_of(old);
        for (first, second, expected) in [(1.0, 2.0, 2.0), (2.0, 1.0, 2.0), (2.0, 3.0, 3.0)] {
            let dir = TempDir::new("settings-two-windows-size");
            let settings = saved_by_two(&dir, &start, &used(first), &used(second));
            let mut listed = UiState::default();
            used(expected)(&mut listed);
            assert_eq!(settings.ui.engine_prefs["recentNewDocs"], listed.engine_prefs["recentNewDocs"], "{first} then {second}");
        }
    }

    /// Recent commands and glyphs saved as a name alone are the same entries as those saved with no detail.
    #[test]
    fn a_recent_entry_saved_as_its_name_alone_is_the_same_entry() {
        assert_eq!(recent_key(&json!("edit.undo"), "id", "params"), recent_key(&json!({"id": "edit.undo"}), "id", "params"));
        assert_ne!(
            recent_key(&json!({"id": "object.move", "params": {"dx": 1}}), "id", "params"),
            recent_key(&json!({"id": "object.move", "params": {"dx": 2}}), "id", "params")
        );
        assert_ne!(recent_key(&json!({"glyph": "a", "font": "One"}), "glyph", "font"), recent_key(&json!("a"), "glyph", "font"));
    }

    /// The preferences in `settings` after the start of the app brought their defaults up to date.
    fn started(settings: &AppSettings) -> Prefs {
        let mut prefs = Prefs::from_saved(settings.ui.engine_prefs.as_object().unwrap()).0;
        prefs.migrate_defaults();
        prefs
    }

    /// An earlier version that saves the preferences without the version of their defaults leaves that version in the
    /// file, so the choices the user made since then are kept. A file that never had one is still brought up to date.
    #[test]
    fn a_start_of_an_earlier_version_resets_no_setting() {
        let chosen = json!({"smoothBitmaps": true, "blackOnScreen": "accurate", "addToolSubmenus": false});
        let dir = TempDir::new("settings-earlier-defaults");
        let (mut store, _) = SettingsStore::<AppSettings>::open_at(&*dir);
        let current = Prefs::default().defaults_version;
        store.update(|s| {
            s.ui.engine_prefs = chosen.clone();
            s.ui.engine_prefs[DEFAULTS_VERSION] = json!(current);
        });
        store.flush().unwrap();

        let (mut earlier, _) = SettingsStore::<EarlierSettings>::open_at(&*dir);
        earlier.update(|s| {
            let prefs = s.ui["engine_prefs"].as_object_mut().unwrap();
            prefs.remove(DEFAULTS_VERSION);
            prefs.insert("showToolTips".into(), json!(false));
        });
        earlier.flush().unwrap();

        let prefs = started(&saved(&dir));
        assert!(prefs.smooth_bitmaps);
        assert_eq!(prefs.black_on_screen, "accurate");
        assert!(!prefs.add_tool_submenus);
        assert_eq!(prefs.defaults_version, current);

        let old: AppSettings = serde_json::from_value(json!({"ui": {"engine_prefs": chosen}})).unwrap();
        let prefs = started(&old);
        assert!(!prefs.smooth_bitmaps);
        assert_eq!(prefs.black_on_screen, "rich");
        assert!(prefs.add_tool_submenus);
    }

    /// The version of the defaults is the higher of the two saved ones, and one that is not a version is not used.
    #[test]
    fn the_higher_version_of_the_defaults_counts() {
        for (beside, inside, expected) in [
            (json!(3), json!({}), json!(3)),
            (json!(3), json!({"defaultsVersion": 1}), json!(3)),
            (json!(1), json!({"defaultsVersion": 2}), json!(2)),
            (json!("3"), json!({"defaultsVersion": 2}), json!(2)),
            (json!(-1), json!({}), Value::Null),
            (json!(5_000_000_000_u64), json!({}), Value::Null),
            (json!(3), json!({"defaultsVersion": "x"}), json!("x")),
            (Value::Null, json!({}), Value::Null),
        ] {
            let case = format!("{beside} beside {inside}");
            let read: AppSettings = serde_json::from_value(json!({"defaultsVersion": beside, "ui": {"engine_prefs": inside}})).unwrap();
            assert_eq!(read.ui.engine_prefs.get(DEFAULTS_VERSION).cloned().unwrap_or_default(), expected, "{case}");
        }
        let none: AppSettings = serde_json::from_value(json!({"defaultsVersion": 3})).unwrap();
        assert!(none.ui.engine_prefs.is_null());
    }
}
