use std::collections::{BTreeMap, HashMap};

use serde::Deserializer;
use serde::de::{IgnoredAny, MapAccess, SeqAccess, Visitor};

use super::{
    Deserialize, FlattenOptions, FlattenerPreset, PRESET_FORMAT, Result, Serialize, Session, Value, bad, json, str_param, switch_or, unique_name_from,
};

/// The file shared by `flattener.presets.export` and `flattener.presets.import`.
#[derive(Serialize, Deserialize)]
struct PresetFile {
    format: String,
    #[serde(default)]
    presets: Vec<FlattenerPreset>,
}

/// A second read of the file collects option names and skips their values.
#[derive(Deserialize)]
struct PresetOptionNamesFile {
    #[serde(rename = "format")]
    _format: IgnoredAny,
    #[serde(default)]
    presets: Vec<PresetOptionNames>,
}

#[derive(Deserialize)]
struct PresetOptionNames {
    #[serde(rename = "name")]
    _name: IgnoredAny,
    #[serde(default, deserialize_with = "option_names")]
    options: BTreeMap<String, IgnoredAny>,
}

/// The names of a preset's options. Options written as a list of values have no names, and
/// [`FlattenOptions`] reads them by their places.
fn option_names<'de, D: Deserializer<'de>>(options: D) -> std::result::Result<BTreeMap<String, IgnoredAny>, D::Error> {
    struct Names;
    impl<'de> Visitor<'de> for Names {
        type Value = BTreeMap<String, IgnoredAny>;

        fn expecting(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
            f.write_str("the options of a flattener preset")
        }

        fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> std::result::Result<Self::Value, A::Error> {
            let mut names = BTreeMap::new();
            while let Some((name, skipped)) = map.next_entry()? {
                names.insert(name, skipped);
            }
            Ok(names)
        }

        fn visit_seq<A: SeqAccess<'de>>(self, mut values: A) -> std::result::Result<Self::Value, A::Error> {
            while values.next_element::<IgnoredAny>()?.is_some() {}
            Ok(BTreeMap::new())
        }
    }
    options.deserialize_any(Names)
}

/// The most presets whose unknown options an import names, and the most options that it names of one.
const MAX_NAMED_UNKNOWN: usize = 20;

/// The most characters of a preset's or an option's name from a file that a warning shows.
const MAX_SHOWN_NAME: usize = 60;

/// `name` in backquotes, cut after [`MAX_SHOWN_NAME`] characters.
fn shown_name(name: &str) -> String {
    match name.char_indices().nth(MAX_SHOWN_NAME) {
        Some((end, _)) => format!("`{}…`", &name[..end]),
        None => format!("`{name}`"),
    }
}

/// The warnings about the options in a presets file that no preset has, for the imported presets with
/// some, each with the name it is saved under: one for each of the first ones, in the file's order, and
/// one for the number of the others.
fn unknown_option_warnings(presets: &[(String, BTreeMap<String, IgnoredAny>)]) -> Vec<String> {
    let mut warnings = vec![];
    let mut others = 0;
    for (preset, unknown) in presets {
        if warnings.len() == MAX_NAMED_UNKNOWN {
            others += 1;
            continue;
        }
        let names = unknown.keys().take(MAX_NAMED_UNKNOWN).map(|k| shown_name(k)).collect::<Vec<_>>().join(", ");
        let preset = shown_name(preset);
        warnings.push(match unknown.len().saturating_sub(MAX_NAMED_UNKNOWN) {
            0 => format!("Flattener preset {preset} was imported without its unknown options: {names}"),
            more => format!("Flattener preset {preset} was imported without its unknown options: {names} and {more} more"),
        });
    }
    if others > 0 {
        warnings.push(format!("More flattener presets with unknown options: {others}"));
    }
    warnings
}

impl Session {
    /// Every flattener preset: the built-in ones, then the saved ones.
    pub fn flattener_presets(&self) -> Vec<FlattenerPreset> {
        let mut v = FlattenOptions::builtin_presets();
        v.extend(self.prefs.flattener_presets.iter().cloned());
        v
    }

    /// The preset `name` names: a built-in one (by id or display name) or a saved one, any case.
    pub fn flattener_preset(&self, name: &str) -> Option<FlattenerPreset> {
        let key = name.trim();
        let key = FlattenOptions::preset_label(&key.to_ascii_lowercase()).unwrap_or(key);
        self.flattener_presets().into_iter().find(|p| p.name.eq_ignore_ascii_case(key))
    }

    /// The flattener options `p` asks for: a `preset` by name, built-in or saved, adjusted by the
    /// option keys ([`FlattenOptions::from_params_with`]).
    pub fn flatten_options(&self, p: &Value) -> std::result::Result<FlattenOptions, String> {
        FlattenOptions::from_params_with(p, &self.prefs.flattener_presets)
    }

    /// The first free "Flattener Preset N": the name a new preset gets.
    pub fn new_preset_name(&self) -> String {
        (1..).map(|i| format!("Flattener Preset {i}")).find(|n| !self.preset_taken(n, None)).unwrap_or_default()
    }

    /// The index of the saved preset `name`.
    fn saved_index(&self, name: &str) -> Option<usize> {
        self.prefs.flattener_presets.iter().position(|q| q.name.eq_ignore_ascii_case(name.trim()))
    }

    /// Whether `name` is taken by a built-in preset or a saved one other than the one at `except`.
    fn preset_taken(&self, name: &str, except: Option<usize>) -> bool {
        FlattenOptions::preset(name).is_some() || self.saved_index(name).is_some_and(|i| Some(i) != except)
    }
}

pub(super) fn presets_list(s: &mut Session, _: &Value) -> Result<Value> {
    let rows = FlattenOptions::builtin_presets()
        .into_iter()
        .map(|p| (p, true))
        .chain(s.prefs.flattener_presets.iter().cloned().map(|p| (p, false)))
        .map(|(p, builtin)| json!({"name": p.name, "builtIn": builtin, "options": p.options}));
    Ok(json!({ "presets": rows.collect::<Vec<_>>() }))
}

pub(super) fn presets_save(s: &mut Session, p: &Value) -> Result<Value> {
    const C: &str = "flattener.presets.save";
    let name = match crate::cmd::recorded_text(p, "name", C)?.map(str::trim) {
        Some("") => return Err(bad(C, "`name` is empty")),
        Some(n) => n.to_string(),
        None => s.new_preset_name(),
    };
    if FlattenOptions::preset(&name).is_some() {
        return Err(bad(C, format!("`{name}` is a built-in preset and can't change: save it under another name")));
    }
    let at = s.saved_index(&name);
    // A saved preset changes from its own options unless `preset` says where to start.
    let mut q = p.clone();
    if let (Some(i), Some(o), None) = (at, q.as_object_mut(), crate::cmd::recorded_text(p, "preset", C)?) {
        o.insert("preset".into(), json!(s.prefs.flattener_presets[i].name));
    }
    let options = s.flatten_options(&q).map_err(|m| bad(C, m))?;
    let name = match crate::cmd::recorded_text(p, "newName", C)?.map(str::trim) {
        Some("") => return Err(bad(C, "`newName` is empty")),
        Some(n) if s.preset_taken(n, at) => return Err(bad(C, format!("a preset named `{n}` exists"))),
        Some(n) => n.to_string(),
        None => at.map_or(name, |i| s.prefs.flattener_presets[i].name.clone()),
    };
    let preset = FlattenerPreset { name: name.clone(), options: options.clone() };
    let changed = match at {
        Some(i) if s.prefs.flattener_presets[i] == preset => false,
        Some(i) => {
            s.prefs.flattener_presets[i] = preset;
            true
        }
        None => {
            s.prefs.flattener_presets.push(preset);
            true
        }
    };
    if changed {
        s.export_presets_changed();
    }
    Ok(json!({"name": name, "options": options, "created": at.is_none()}))
}

pub(super) fn presets_delete(s: &mut Session, p: &Value) -> Result<Value> {
    const C: &str = "flattener.presets.delete";
    let name = str_param(p, "name").ok_or_else(|| bad(C, "missing `name`"))?;
    if FlattenOptions::preset(name).is_some() {
        return Err(bad(C, format!("`{name}` is a built-in preset and stays")));
    }
    let i = s.saved_index(name).ok_or_else(|| bad(C, format!("no saved preset named `{name}`")))?;
    let deleted = s.prefs.flattener_presets.remove(i).name;
    s.export_presets_changed();
    Ok(json!({ "deleted": deleted }))
}

pub(super) fn presets_export(s: &mut Session, p: &Value) -> Result<Value> {
    const C: &str = "flattener.presets.export";
    let presets = match crate::cmd::texts_param(p, "names", C)? {
        Some(names) => {
            let find = |n: &str| s.flattener_preset(n).ok_or_else(|| bad(C, format!("no preset named `{n}`")));
            names.into_iter().map(find).collect::<Result<Vec<_>>>()?
        }
        None => s.prefs.flattener_presets.clone(),
    };
    if presets.is_empty() {
        return Err(bad(C, "no saved presets to export (name built-in ones in `names`)"));
    }
    let count = presets.len();
    let text = serde_json::to_string_pretty(&PresetFile { format: PRESET_FORMAT.into(), presets }).map_err(|e| bad(C, e.to_string()))?;
    match crate::cmd::text_or_null(p, "path", C)? {
        Some(path) => {
            crate::cmd::fileio::write_data_file(s, path, text.as_bytes(), C)?;
            Ok(json!({"path": path, "count": count}))
        }
        None => Ok(json!({"data": text, "count": count})),
    }
}

pub(super) fn presets_import(s: &mut Session, p: &Value) -> Result<Value> {
    const C: &str = "flattener.presets.import";
    let bytes = match (str_param(p, "path"), str_param(p, "data"), str_param(p, "dataBase64")) {
        (Some(path), ..) => crate::cmd::fileio::read_file(path)?,
        (None, Some(text), _) => text.as_bytes().to_vec(),
        (None, None, Some(b64)) => vectorcraft_format::base64_decode(b64).ok_or_else(|| bad(C, "bad dataBase64"))?,
        _ => return Err(bad(C, "give `path`, `data` or `dataBase64`")),
    };
    let bad_file = |e: serde_json::Error| bad(C, format!("not a flattener presets file: {e}"));
    let file: PresetFile = serde_json::from_slice(&bytes).map_err(bad_file)?;
    let option_names: PresetOptionNamesFile = serde_json::from_slice(&bytes).map_err(bad_file)?;
    if file.format != PRESET_FORMAT {
        return Err(bad(C, format!("not a flattener presets file (format `{}`)", file.format)));
    }
    // Values a hand-edited file may carry are rejected as the commands reject them.
    for q in &file.presets {
        FlattenOptions::from_params(&json!({ "options": q.options })).map_err(|m| bad(C, format!("`{}`: {m}", q.name)))?;
    }
    let replace = switch_or(p, "replace", false, C)?;
    let known_options = serde_json::to_value(FlattenOptions::default()).map_err(|e| bad(C, e.to_string()))?;
    // Where each saved preset is, by its name, and the number that the next of a repeated name gets.
    let mut places: HashMap<String, usize> = HashMap::new();
    for (i, q) in s.prefs.flattener_presets.iter().enumerate() {
        places.entry(q.name.to_ascii_lowercase()).or_insert(i);
    }
    let mut next = HashMap::new();
    let mut imported = vec![];
    let mut with_unknown = vec![];
    // Compared one preset at a time: a file can name a preset twice and leave it as it was.
    let mut changed = false;
    for (mut preset, names) in file.presets.into_iter().zip(option_names.presets) {
        let base = Some(preset.name.trim()).filter(|n| !n.is_empty()).unwrap_or("Flattener Preset").to_string();
        let saved_as = match places.get(&base.to_ascii_lowercase()).copied() {
            Some(i) if replace => {
                let name = s.prefs.flattener_presets[i].name.clone();
                preset.name.clone_from(&name);
                changed |= s.prefs.flattener_presets[i] != preset;
                s.prefs.flattener_presets[i] = preset;
                name
            }
            _ => {
                let taken = |n: &str| FlattenOptions::preset(n).is_some() || places.contains_key(&n.to_ascii_lowercase());
                let name = unique_name_from(&base, &mut next, str::to_ascii_lowercase, taken);
                preset.name.clone_from(&name);
                places.insert(name.to_ascii_lowercase(), s.prefs.flattener_presets.len());
                s.prefs.flattener_presets.push(preset);
                changed = true;
                name
            }
        };
        let mut unknown = names.options;
        unknown.retain(|name, _| known_options.get(name.as_str()).is_none());
        if !unknown.is_empty() {
            with_unknown.push((saved_as.clone(), unknown));
        }
        imported.push(saved_as);
    }
    if changed {
        s.export_presets_changed();
    }
    let mut answer = json!({ "imported": imported });
    let warnings = unknown_option_warnings(&with_unknown);
    if !warnings.is_empty() {
        answer["warnings"] = json!(warnings);
    }
    Ok(answer)
}
