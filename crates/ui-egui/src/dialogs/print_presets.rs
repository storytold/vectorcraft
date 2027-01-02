//! Edit → Print Presets: every preset in a list ([Default], protected, then the saved ones) with
//! how the selected one differs from [Default] beside it, or under it where the window is too narrow; New… (a preset starting from the
//! selected one), Edit… (saved presets), Delete, Import… and Export… (the selected preset) under
//! the list. New… and Edit… open the preset editor (the Print dialog in its editor mode), whose OK
//! comes back here. The manager is the shared presets manager (`preset_manager`); this module is
//! what is particular to print presets.

use serde_json::json;
use vectorcraft_engine::cmd::printpresets::{DEFAULT_PRESET, PRESET_EXTS, PRESET_FORMAT, changes, is_default};

use vectorcraft_ui_dialogs::print_presets::{KEY, SOURCE, rows};

use super::preset_manager::{self, Detail, ManagerAction, ManagerEvent};
use super::print::{changed_lines, labelled, open_preset, paper_unit, section_of};
use crate::VectorcraftApp;

/// Open the presets manager on `selected`. Omission or `default` opens [Default].
pub fn open(app: &mut VectorcraftApp, selected: Option<&str>) -> Result<(), String> {
    let selected = selected.unwrap_or(DEFAULT_PRESET);
    preset_manager::open(app, &SOURCE, if is_default(selected) { DEFAULT_PRESET } else { selected })
}

/// What the manager shows beside the list for the preset `name`: how it differs from [Default].
pub(super) fn detail(app: &VectorcraftApp, name: &str) -> Vec<Detail> {
    let builtin = name == DEFAULT_PRESET;
    let title = if builtin { tl!(DEFAULT_PRESET).to_string() } else { name.to_string() };
    let mut out = vec![Detail::Title(title), Detail::Note(crate::i18n::fmt(tl!("Differences from {preset}:"), &[("preset", tl!(DEFAULT_PRESET))]))];
    let settings = app.session.prefs.print_presets.iter().find(|p| p.name == name).map(|p| &p.settings);
    let mut changed = settings.map(|s| changes(s, &app.session.default_print_settings())).unwrap_or_default();
    // Width and Height print only with custom paper: another paper has its own size.
    if settings.is_some_and(|s| s.media.size().is_some()) {
        changed.retain(|c| c["option"] != "width" && c["option"] != "height");
    }
    changed.sort_by_key(|c| section_of(c["option"].as_str().unwrap_or_default()).0);
    labelled(&mut changed);
    // Lengths in the unit the Print dialog opens with.
    let lines = changed_lines(&changed, paper_unit(app));
    if lines.is_empty() {
        out.push(Detail::Note(tl!("None.").to_string()));
    }
    out.extend(lines.into_iter().map(Detail::Text));
    if builtin {
        out.push(Detail::Note(tl!("[Default] is protected: New… starts an editable copy.").to_string()));
    }
    out
}

/// Carries out `event` on the preset `current`; the preset to select afterwards, when it changes.
pub(super) fn run(app: &mut VectorcraftApp, event: &ManagerEvent, current: &str) -> Result<Option<String>, String> {
    let ManagerEvent::Action(action) = event else { return Ok(None) };
    match action {
        // The editor replaces the manager (the pump closes it); the editor's OK comes back here.
        ManagerAction::New => open_preset(app, &json!({ "preset": current })).map(|_| None),
        ManagerAction::Edit => open_preset(app, &json!({ "name": current })).map(|_| None),
        ManagerAction::Delete => {
            let i = app.session.prefs.print_presets.iter().position(|p| p.name == current);
            app.run("print.presets.delete", json!({ "name": current }))?;
            // The one above it takes its place ([Default] above the first saved one).
            Ok(rows(app).get(preset_manager::above(i, 1)).map(|row| row.name.clone()))
        }
        ManagerAction::Import => preset_manager::import(app, KEY, "print.presets.import", "print presets", "Print presets", PRESET_EXTS),
        ManagerAction::Export => preset_manager::export(app, "print.presets.export", PRESET_FORMAT, current),
    }
}
