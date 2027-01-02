//! Edit → PDF Presets: every preset in a list (built-in ones in brackets, read only) with the
//! selected one's description and how its settings differ from the app default beside it, or under
//! it where the window is too narrow; New… (a preset starting from the selected one), Edit… (saved presets), Delete, Import… and Export…
//! (the selected preset) under the list. New… and Edit… open the preset editor (the Save PDF
//! dialog in its preset mode), whose OK comes back here.
//!
//! Fields: `selected` (a preset's name), then its `name`.

use std::sync::Arc;

use craft::ui::patterns::form_dialogs::{PdfExportWords, differences};
use craft::ui::runtime::env::Env;
use serde_json::{Value, json};
use vectorcraft_engine::cmd::pdfcmds::{PRESET_EXTS, PRESET_FORMAT};
use vectorcraft_pdf::{APP, builtin_preset, builtin_presets, default_preset_name};

use super::preset_manager::{self, Detail, ManagerAction, ManagerEvent, ManagerRow, Source};
use super::save_pdf::open_preset;
use crate::VectorcraftApp;

/// The dialog key of PDF Presets.
const KEY: &str = "pdfPresets";

/// How the preset manager reads and changes PDF presets.
pub(crate) static SOURCE: Source = Source {
    key: KEY,
    title: || tl!("PDF Presets").to_string(),
    actions: &[ManagerAction::New, ManagerAction::Edit, ManagerAction::Delete, ManagerAction::Import, ManagerAction::Export],
    editor: true,
    renames: false,
    rows,
    stored,
    detail,
    run,
};

/// Open the presets manager on `selected`. Omission or `default` opens the app default.
pub fn open(app: &mut VectorcraftApp, selected: Option<&str>) -> Result<(), String> {
    let selected = selected.unwrap_or("default");
    let builtin = builtin_preset(selected, APP);
    preset_manager::open(app, &SOURCE, builtin.as_ref().map_or(selected, |preset| preset.name.as_str()))
}

/// The presets, the built-in ones first.
fn rows(app: &VectorcraftApp) -> Vec<ManagerRow> {
    builtin_presets(APP)
        .into_iter()
        .map(|preset| ManagerRow::new(preset.name, true))
        .chain(app.session().prefs.pdf_presets.iter().map(|preset| ManagerRow::new(preset.name.as_str(), false)))
        .collect()
}

/// The stored preset `name`.
fn stored(app: &VectorcraftApp, name: &str) -> Value {
    let built_ins = builtin_presets(APP);
    let found = built_ins.iter().chain(&app.session().prefs.pdf_presets).find(|preset| preset.name == name);
    found.and_then(|preset| serde_json::to_value(preset).ok()).unwrap_or_default()
}

/// The details of the preset `name`: its description, how its settings differ from the app default, and the
/// notes on what Save PDF can't honour or apply yet.
fn detail(app: &VectorcraftApp, name: &str) -> Vec<Detail> {
    let presets = app.session().pdf_presets();
    let built_ins = presets.len().saturating_sub(app.session().prefs.pdf_presets.len());
    let Some((at, preset)) = presets.iter().enumerate().find(|(_, preset)| preset.name == name) else { return Vec::new() };
    let mut out = vec![Detail::Title(preset.name.clone())];
    if !preset.description.is_empty() {
        out.push(Detail::Text(preset.description.clone()));
    }
    let settings = preset.settings.clone();
    out.push(Detail::Lazy(Arc::new(move |env: &Env| differences_of(env, &settings))));
    if at < built_ins {
        out.push(Detail::Note(tl!("Built-in presets are read-only: New… starts an editable copy.").to_string()));
    }
    out
}

/// What sets the preset apart: its settings that differ from the app default, worded with the framework's
/// words, then what is wrong with them.
fn differences_of(env: &Env, settings: &vectorcraft_pdf::PdfSettings) -> Vec<Detail> {
    let words = env.words::<PdfExportWords>();
    let default = default_preset_name(APP);
    let base = builtin_preset(&default, APP).map(|p| p.settings).unwrap_or_default();
    let mut out = vec![Detail::Note(crate::i18n::fmt(tl!("Differences from {preset}:"), &[("preset", default.as_str())]).to_string())];
    let lines = differences(&words, settings, &base);
    if lines.is_empty() {
        out.push(Detail::Note(tl!("None.").to_string()));
    }
    out.extend(lines.into_iter().map(Detail::Text));
    // PLAN: assumed `vectorcraft_pdf::ActiveProfiles` (ex.P4), the catalog `check` and `warnings` take.
    let catalog = vectorcraft_pdf::ActiveProfiles::default();
    if let Err(e) = settings.check(&catalog) {
        out.push(Detail::Warning(words.error_text(&e)));
    }
    out.extend(settings.warnings(&catalog).iter().map(|w| Detail::Warning(words.warning_text(w))));
    out
}

/// Carries out `event` on the preset `current`.
fn run(app: &mut VectorcraftApp, event: &ManagerEvent, current: &str) -> Result<Option<String>, String> {
    let ManagerEvent::Action(action) = event else { return Ok(None) };
    match action {
        // The editor replaces the manager (the pump closes it); the editor's OK comes back here.
        ManagerAction::New => open_preset(app, &json!({ "preset": current })).map(|_| None),
        ManagerAction::Edit => open_preset(app, &json!({ "name": current })).map(|_| None),
        ManagerAction::Delete => {
            let i = app.session().prefs.pdf_presets.iter().position(|p| p.name == current);
            app.run("pdf.preset.delete", json!({ "name": current }))?;
            let above = preset_manager::above(i, builtin_presets(APP).len());
            Ok(app.session().pdf_presets().get(above).map(|p| p.name.clone()))
        }
        ManagerAction::Import => preset_manager::import(app, KEY, "pdf.preset.import", "PDF presets", "PDF presets", PRESET_EXTS),
        ManagerAction::Export => preset_manager::export(app, "pdf.preset.export", PRESET_FORMAT, current),
    }
}

/// What the interface's tests read of this module.
#[cfg(any(test, feature = "testing"))]
pub mod testing {

    /// `KEY` of this module.
    pub const KEY: &str = super::KEY;
}
