//! Edit → PDF Presets: `pdf.preset.list`, `save`, `delete`, `export` and `import`. The built-in
//! presets are generated in code ([`vectorcraft_pdf::builtin_presets`]) and read-only; the user's
//! live in [`crate::Prefs::pdf_presets`]. Any of their names works as `preset` wherever PDF
//! options are taken (`document.exportPdf`, `document.export`, a `.ai` save…).

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use vectorcraft_pdf::{APP, ActiveProfiles, PdfPreset, builtin_preset, builtin_presets};

use super::fileio::pdf::{find_preset, resolve, settings_value};
use super::{CommandSpec, Result, Session, always, bad, cmd, str_param, switch_or};
use crate::store::preset_file;

/// The `format` of a PDF presets file, also its extension.
pub const PRESET_FORMAT: &str = "vcpdfpresets";

/// The extensions of PDF presets files (opening one imports it).
pub const PRESET_EXTS: &[&str] = &[PRESET_FORMAT];

/// What `pdf.preset.export` writes and `pdf.preset.import` reads.
#[derive(Serialize, Deserialize)]
pub(crate) struct PresetFile {
    pub(crate) format: String,
    #[serde(default, with = "untagged_presets")]
    pub(crate) presets: Vec<PdfPreset>,
}

/// The presets of saved preferences, without `tagged` ([`untagged_presets`]) and with their names trimmed
/// ([`crate::prefs::trim_preset_names`]).
pub(crate) fn saved_presets<'de, D: serde::Deserializer<'de>>(saved: D) -> std::result::Result<Vec<PdfPreset>, D::Error> {
    let mut presets = untagged_presets::deserialize(saved)?;
    crate::prefs::trim_preset_names(presets.iter_mut().map(|preset| &mut preset.name));
    Ok(presets)
}

/// The presets of a presets file or of saved preferences without `tagged`, which no preset keeps: it is
/// not written, and is ignored whatever its value when read.
pub(crate) mod untagged_presets {
    use serde::de::IgnoredAny;
    use serde::{Deserialize, Deserializer, Serialize, Serializer};
    use serde_json::Value;
    use vectorcraft_pdf::{PdfPreset, PdfSettings};

    use crate::cmd::fileio::pdf::settings_value;

    /// A [`PdfPreset`] as it is written.
    #[derive(Serialize)]
    struct Written<'a> {
        name: &'a str,
        #[serde(skip_serializing_if = "str::is_empty")]
        description: &'a str,
        settings: Value,
    }

    /// A [`PdfPreset`] as it is read.
    #[derive(Deserialize)]
    struct Read {
        name: String,
        #[serde(default)]
        description: String,
        #[serde(default)]
        settings: ReadSettings,
    }

    /// The settings of a preset as they are read, with `tagged` apart. An option given twice is refused.
    #[derive(Default, Deserialize)]
    struct ReadSettings {
        #[serde(default, rename = "tagged")]
        _tagged: IgnoredAny,
        #[serde(flatten)]
        kept: PdfSettings,
    }

    /// Writes `presets` without `tagged`.
    pub(crate) fn serialize<S: Serializer>(presets: &[PdfPreset], out: S) -> Result<S::Ok, S::Error> {
        let written = presets.iter().map(|PdfPreset { name, description, settings }| {
            let settings = settings_value(settings).map_err(serde::ser::Error::custom)?;
            Ok(Written { name, description, settings })
        });
        written.collect::<Result<Vec<_>, S::Error>>()?.serialize(out)
    }

    /// Reads presets, ignoring a `tagged` among their settings.
    pub(crate) fn deserialize<'de, D: Deserializer<'de>>(file: D) -> Result<Vec<PdfPreset>, D::Error> {
        let read = Vec::<Read>::deserialize(file)?;
        Ok(read.into_iter().map(|Read { name, description, settings }| PdfPreset { name, description, settings: settings.kept }).collect())
    }
}

impl PresetFile {
    pub(crate) fn new(presets: Vec<PdfPreset>) -> Self {
        Self { format: PRESET_FORMAT.into(), presets }
    }
}

pub fn specs() -> Vec<CommandSpec> {
    vec![
        cmd!(
            query "pdf.preset.list",
            "PDF Presets",
            [],
            None,
            "{} → {presets: [{name, builtIn, supported (the writer produces its standard), description, settings (as document.pdfSettings)}]} the built-in presets (VectorCraft Default first), then the saved ones; any of these names works as `preset` wherever PDF options are taken",
            always,
            list
        ),
        cmd!(
            query "pdf.preset.save",
            "Save PDF Preset",
            [],
            None,
            "{name?: (default: a new \"PDF Preset N\"), newName?: rename it, description?, preset?: the preset to start from (default: the saved preset `name`, else VectorCraft Default), …options of document.exportPdf without path and format and acknowledgeLoss and tagged (which no preset keeps)} create or change a saved preset (built-in presets are read-only; passwords are never stored) → {name, created, settings}. A key PDF doesn't take, and an unknown key inside one of the option objects, are refused, and so is a preset that takes over 1 MB as a file",
            always,
            save
        ),
        cmd!(query "pdf.preset.delete", "Delete PDF Preset", [], None, "{name} delete a saved preset (built-in ones stay) → {deleted: name}", always, delete),
        cmd!(
            query "pdf.preset.export",
            "Export PDF Presets",
            [],
            None,
            "{names?: [preset names, built-in ones too] (default: every saved preset), path?} write the presets as a .vcpdfpresets file (JSON) → {path, count}; without path → {data: the file's text, count}",
            always,
            export
        ),
        cmd!(
            query "pdf.preset.import",
            "Import PDF Presets",
            [],
            None,
            "{path? | data?: file text | dataBase64?, replace?: false (replace saved presets of the same names; else imported ones whose name is taken get a number)} add the presets of a .vcpdfpresets file (as pdf.preset.export writes) to the saved ones → {imported: [names]}. A file with a preset that takes over 1 MB on its own is refused",
            always,
            import
        ),
    ]
}

impl Session {
    /// Every PDF preset: the built-in ones, then the saved ones.
    pub fn pdf_presets(&self) -> Vec<PdfPreset> {
        let mut v = builtin_presets(APP);
        v.extend(self.prefs.pdf_presets.iter().cloned());
        v
    }

    /// The first free "PDF Preset N": the name a new preset gets.
    pub fn new_pdf_preset_name(&self) -> String {
        (1..).map(|i| format!("PDF Preset {i}")).find(|n| !self.pdf_preset_taken(n, None)).unwrap_or_default()
    }

    /// The index of the saved PDF preset `name` (any case).
    fn pdf_saved_index(&self, name: &str) -> Option<usize> {
        self.prefs.pdf_presets.iter().position(|q| q.name.eq_ignore_ascii_case(name.trim()))
    }

    /// Whether `name` is taken by a built-in PDF preset or a saved one other than the one at
    /// `except`.
    fn pdf_preset_taken(&self, name: &str, except: Option<usize>) -> bool {
        builtin_preset(name, APP).is_some() || self.pdf_saved_index(name).is_some_and(|i| Some(i) != except)
    }

    /// A number that grows by one with each command that changes the saved PDF or flattener presets
    /// (`pdf.preset.*` and `flattener.presets.*` saves, deletes and imports), and when replacing the
    /// preferences or reading the preset store changes them. A save that leaves the presets as they
    /// were keeps the number, and a change that is later undone by another one still counts.
    pub fn export_presets_revision(&self) -> u64 {
        self.export_presets_revision
    }

    /// Count a change of the saved PDF or flattener presets.
    pub(crate) fn export_presets_changed(&mut self) {
        self.export_presets_revision = self.export_presets_revision.wrapping_add(1);
    }

    /// Count a change of the saved PDF or flattener presets that replacing the preferences with `next` makes.
    pub(crate) fn note_export_presets(&mut self, next: &crate::Prefs) {
        if next.pdf_presets != self.prefs.pdf_presets || next.flattener_presets != self.prefs.flattener_presets {
            self.export_presets_changed();
        }
    }
}

fn row(p: PdfPreset, built_in: bool) -> Result<Value> {
    let supported = p.settings.check(&ActiveProfiles::default()).is_ok();
    Ok(json!({ "name": p.name, "builtIn": built_in, "supported": supported, "description": p.description, "settings": settings_value(&p.settings)? }))
}

fn list(s: &mut Session, _: &Value) -> Result<Value> {
    let rows = builtin_presets(APP).into_iter().map(|p| row(p, true)).chain(s.prefs.pdf_presets.iter().cloned().map(|p| row(p, false)));
    Ok(json!({ "presets": rows.collect::<Result<Vec<_>>>()? }))
}

fn save(s: &mut Session, p: &Value) -> Result<Value> {
    const C: &str = "pdf.preset.save";
    let name = match super::recorded_text(p, "name", C)?.map(str::trim) {
        Some("") => return Err(bad(C, "`name` is empty")),
        Some(n) => n.to_string(),
        None => s.new_pdf_preset_name(),
    };
    if builtin_preset(&name, APP).is_some() {
        return Err(bad(C, format!("`{name}` is a built-in preset and is read-only: save it under another name")));
    }
    let at = s.pdf_saved_index(&name);
    let saved = at.and_then(|i| s.prefs.pdf_presets.get(i)).cloned();
    let old_name = saved.as_ref().map(|old| old.name.clone());
    // A saved preset changes from its own settings unless `preset` says where to start.
    let mut q = if p.is_object() { p.clone() } else { json!({}) };
    if let (Some(old), None) = (&saved, super::recorded_text(p, "preset", C)?) {
        q["preset"] = json!(old.name);
    }
    let mut settings = resolve(C, &q, &s.prefs.pdf_presets)?;
    settings.clear_passwords();
    let name = match super::recorded_text(p, "newName", C)?.map(str::trim) {
        Some("") => return Err(bad(C, "`newName` is empty")),
        Some(n) if s.pdf_preset_taken(n, at) => return Err(bad(C, format!("a preset named `{n}` exists"))),
        Some(n) => n.to_string(),
        None => saved.as_ref().map_or(name, |old| old.name.clone()),
    };
    let description = super::recorded_text(p, "description", C)?.map(str::to_string).or_else(|| saved.map(|old| old.description)).unwrap_or_default();
    let preset = PdfPreset { name: name.clone(), description, settings: settings.clone() };
    preset_file(&preset).map_err(|e| bad(C, format!("`{name}` can't be kept: {e}")))?;
    s.store_pdf_preset(old_name.as_deref(), &preset);
    let changed = match at.and_then(|i| s.prefs.pdf_presets.get_mut(i)) {
        Some(slot) if *slot == preset => false,
        Some(slot) => {
            *slot = preset;
            true
        }
        None => {
            s.prefs.pdf_presets.push(preset);
            true
        }
    };
    if changed {
        s.export_presets_changed();
    }
    Ok(json!({ "name": name, "created": at.is_none(), "settings": settings_value(&settings)? }))
}

fn delete(s: &mut Session, p: &Value) -> Result<Value> {
    const C: &str = "pdf.preset.delete";
    let name = str_param(p, "name").ok_or_else(|| bad(C, "missing `name`"))?;
    if builtin_preset(name, APP).is_some() {
        return Err(bad(C, format!("`{name}` is a built-in preset and stays")));
    }
    let i = s.pdf_saved_index(name).ok_or_else(|| bad(C, format!("no saved PDF preset named `{name}`")))?;
    let deleted = s.prefs.pdf_presets.remove(i).name;
    s.export_presets_changed();
    s.unstore_pdf_preset(&deleted);
    Ok(json!({ "deleted": deleted }))
}

fn export(s: &mut Session, p: &Value) -> Result<Value> {
    const C: &str = "pdf.preset.export";
    let presets = match super::texts_param(p, "names", C)? {
        Some(names) => {
            let find = |n: &str| find_preset(n, &s.prefs.pdf_presets).ok_or_else(|| bad(C, format!("no PDF preset named `{n}`")));
            names.into_iter().map(find).collect::<Result<Vec<_>>>()?
        }
        None => s.prefs.pdf_presets.clone(),
    };
    if presets.is_empty() {
        return Err(bad(C, "no saved presets to export (name built-in ones in `names`)"));
    }
    let count = presets.len();
    let text = serde_json::to_string_pretty(&PresetFile { format: PRESET_FORMAT.into(), presets }).map_err(|e| bad(C, e.to_string()))?;
    match super::text_or_null(p, "path", C)? {
        Some(path) => {
            super::fileio::write_data_file(s, path, text.as_bytes(), C)?;
            Ok(json!({"path": path, "count": count}))
        }
        None => Ok(json!({"data": text, "count": count})),
    }
}

fn import(s: &mut Session, p: &Value) -> Result<Value> {
    const C: &str = "pdf.preset.import";
    let bytes = match (str_param(p, "path"), str_param(p, "data"), str_param(p, "dataBase64")) {
        (Some(path), ..) => super::fileio::read_file(path)?,
        (None, Some(text), _) => text.as_bytes().to_vec(),
        (None, None, Some(b64)) => vectorcraft_format::base64_decode(b64).ok_or_else(|| bad(C, "bad dataBase64"))?,
        _ => return Err(bad(C, "give `path`, `data` or `dataBase64`")),
    };
    let file: PresetFile = serde_json::from_slice(&bytes).map_err(|e| bad(C, format!("not a PDF presets file: {e}")))?;
    if file.format != PRESET_FORMAT {
        return Err(bad(C, format!("not a PDF presets file (format `{}`)", file.format)));
    }
    // Values a hand-edited file may carry are refused as the export options refuse them.
    for q in &file.presets {
        q.settings.check_values().map_err(|e| bad(C, format!("`{}`: {e}", q.name)))?;
    }
    if file.presets.len() > super::MAX_IMPORTED_PRESETS {
        return Err(bad(C, format!("a PDF presets file with over {} presets", super::MAX_IMPORTED_PRESETS)));
    }
    let replace = switch_or(p, "replace", false, C)?;
    let mut imported = vec![];
    let mut next = std::collections::HashMap::new();
    // Compared one preset at a time: a file can name a preset twice and leave it as it was.
    let mut changed = false;
    let before = s.prefs.pdf_presets.clone();
    let mut stored = vec![];
    for mut preset in file.presets {
        preset.settings.clear_passwords();
        let base = Some(preset.name.trim()).filter(|n| !n.is_empty()).unwrap_or("PDF Preset").to_string();
        let at = s.pdf_saved_index(&base).filter(|_| replace);
        preset.name = match at.and_then(|i| s.prefs.pdf_presets.get(i)) {
            Some(slot) => slot.name.clone(),
            None => super::unique_name_from(&base, &mut next, str::to_ascii_lowercase, |n| s.pdf_preset_taken(n, None)),
        };
        // The name it gets counts too, so the size is checked here, before any file is written.
        if let Err(e) = preset_file(&preset) {
            s.prefs.pdf_presets = before;
            return Err(bad(C, format!("`{}` can't be kept: {e}", preset.name)));
        }
        imported.push(preset.name.clone());
        stored.push(at.unwrap_or(s.prefs.pdf_presets.len()));
        match at.and_then(|i| s.prefs.pdf_presets.get_mut(i)) {
            Some(slot) => {
                changed |= *slot != preset;
                *slot = preset;
            }
            None => {
                s.prefs.pdf_presets.push(preset);
                changed = true;
            }
        }
    }
    for preset in stored.iter().filter_map(|i| s.prefs.pdf_presets.get(*i)) {
        s.store_pdf_preset(None, preset);
    }
    if changed {
        s.export_presets_changed();
    }
    Ok(json!({ "imported": imported }))
}
