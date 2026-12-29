//! The extended options of Export for Screens, shown while the dialog's More Options (the preference
//! `exportForScreensExtended`) is on: Export Preset (a list of the format presets with Save and Delete
//! buttons), Folders (all five folder modes of `document.exportForScreens`), Insert (the filename
//! pattern's tokens), Start at (the counter's first value), an example of the first file's name, and
//! the Preset list of the format rows (Custom, or the mobile or density rows). They read and write the
//! dialog's fields as the standard controls do.

use craft::behavior::IconId;
use craft::egui::Ui;
use craft::ui::buttons::{Button, IconButton};
use craft::ui::contract::overlay::Trigger;
use craft::ui::contract::{Bind, Entry, Politeness, Props as _, Show as _, ShowContainer as _, Sizing, announce};
use craft::ui::display::{Shade, Text};
use craft::ui::form::Field;
use craft::ui::layout_components::Row;
use craft::ui::menu::Menu;
use craft::ui::pickers::Select;
use craft::ui::runtime::env::Label;
use craft::ui::text::NumberField;
use serde_json::{Map, Value, json};
use vectorcraft_engine::cmd::fileio::SCREEN_PRESETS;

use super::export_for_screens::folders;
use super::screen_formats::{PresetPick, apply_platform, off_for};

/// The folder modes Folders offers: (`folders` value, label).
pub(crate) const FOLDERS: [(&str, &str); 5] = [
    ("none", "All in One Folder"),
    ("rows", "By Size or Row"),
    ("format", "By Format"),
    ("item", "By Artboard or Item"),
    ("itemFormat", "By Item, Then Format"),
];

/// The tokens Insert adds to the end of the filename pattern: (label, token).
pub(crate) const TOKENS: [(&str, &str); 8] = [
    ("Document Name", "<filename>"),
    ("Artboard or Item Name", "<name>"),
    ("Number (####)", "####"),
    ("Date (YYYYMMDD)", "YYYYMMDD"),
    ("Date (YYYY-MM-DD)", "YYYY-MM-DD"),
    ("Time (hhmmss)", "<time>"),
    ("Format", "<format>"),
    ("Scale", "<scale>"),
];

/// The largest counter start Start at takes.
pub(crate) const MAX_COUNTER_START: u64 = 999_999;

/// The text of `key` in `fields`, "" when it has none.
fn text<'a>(fields: &'a Map<String, Value>, key: &str) -> &'a str {
    fields.get(key).and_then(Value::as_str).unwrap_or_default()
}

/// Export Preset: the built-in and saved format presets of `presets` (the rows of
/// `document.exportPresets.list`) after Custom, a Save button (which opens the name row and sets
/// `focus_name` to focus the Name field) and a Delete button (enabled while the preset applied last is a
/// saved one) → the pick to act on with `screen_formats::preset_pick`. Custom clears `exportPreset`
/// and leaves the settings as they are.
pub(crate) fn export_preset_row(ui: &mut Ui, fields: &mut Map<String, Value>, presets: &[Value], focus_name: &mut bool) -> Option<PresetPick> {
    let current = text(fields, "exportPreset").to_string();
    let at = presets.iter().position(|p| p["name"] == current.as_str()).map_or(0, |i| i + 1);
    let saved = at > 0 && presets.get(at - 1).is_some_and(|p| p["builtIn"] == false);
    let mut entries = vec![Entry::new(0, tl!("Custom"))];
    entries.extend(presets.iter().enumerate().map(|(i, p)| Entry::new(i + 1, p["name"].as_str().unwrap_or_default().to_string())));
    let label = tl!("Export Preset:");
    let mut pick = None;
    Field::new(label).show(ui, |ui, _| {
        Row::new().show(ui, |ui, _| {
            if let Some(&chosen) = Select::new(label, Bind::given(at), &entries).id_salt("efs-export-preset").show(ui).events.committed() {
                match chosen.checked_sub(1).and_then(|i| presets.get(i)) {
                    Some(preset) => pick = Some(PresetPick::Apply(preset.clone())),
                    None => _ = fields.insert("exportPreset".into(), json!("")),
                }
            }
            let save = Label::from(tl!("Save Preset…"));
            if IconButton::new(IconId::new("save")).label(save.clone()).tooltip(save).id_salt("efs-export-preset-save").show(ui).clicked() {
                fields.insert("__savePreset".into(), json!(if saved { current.clone() } else { String::new() }));
                *focus_name = true;
            }
            let delete = Label::from(tl!("Delete Preset"));
            let trash = IconButton::new(IconId::new("trash-2")).label(delete.clone()).tooltip(delete);
            let deleted = trash.enabled(saved).id_salt("efs-export-preset-delete").show(ui);
            if saved && deleted.clicked() {
                pick = Some(PresetPick::Delete(current.clone()));
            }
        });
    });
    pick
}

/// Sets the dialog's sub-folder fields to folder mode `mode` (a `folders` value of [`FOLDERS`]), so
/// that `folders` gives it back: Create Sub-folders and its Scale or Format choice for the modes it
/// has, and the item folders otherwise → whether `mode` is one of [`FOLDERS`] (nothing changes when
/// it is not).
pub(crate) fn set_folders(fields: &mut Map<String, Value>, mode: &str) -> bool {
    let (on, by, items) = match mode {
        "none" => (false, "scale", ""),
        "rows" => (true, "scale", ""),
        "format" => (true, "format", ""),
        "item" => (true, "scale", "item"),
        "itemFormat" => (true, "scale", "itemFormat"),
        _ => return false,
    };
    fields.insert("subfolders".into(), json!(on));
    fields.insert("subfolderBy".into(), json!(by));
    if items.is_empty() {
        fields.remove("__itemFolders");
    } else {
        fields.insert("__itemFolders".into(), json!(items));
    }
    true
}

/// Folders: where the files go below the export folder, one of [`FOLDERS`]. It shows the mode the
/// sub-folder fields give, and a pick sets those fields. With `off` it is disabled for that reason.
pub(crate) fn folders_row(ui: &mut Ui, fields: &mut Map<String, Value>, off: Option<&'static str>) {
    let current = folders(fields);
    let entries: Vec<Entry<&'static str>> = FOLDERS.iter().map(|(id, label)| Entry::new(*id, tl!(label))).collect();
    let label = tl!("Folders:");
    let mut picked = None;
    Field::new(label).enabled(off.is_none()).show(ui, |ui, _| {
        picked = off_for(Select::new(label, Bind::given(current), &entries).id_salt("efs-folders"), off).show(ui).events.committed().copied();
    });
    if let Some(mode) = picked.filter(|m| *m != current) {
        set_folders(fields, mode);
    }
}

/// `pattern` with `token` added at its end.
pub(crate) fn with_token(pattern: &str, token: &str) -> String {
    format!("{pattern}{token}")
}

/// The counter's first value in `fields`: `counterStart`, 1 when it has none.
pub(crate) fn counter_start(fields: &Map<String, Value>) -> u64 {
    fields.get("counterStart").and_then(Value::as_u64).unwrap_or(1)
}

/// The choices of `fields` that the export uses and that only the extended options show, as a line for the dialog
/// without them: item folders, and a counter in the filename pattern that does not start at 1. `None` when there are
/// none.
pub(crate) fn choices_in_use(fields: &Map<String, Value>) -> Option<String> {
    let mode = folders(fields);
    let folder = FOLDERS.iter().find(|(id, _)| *id == mode && matches!(mode, "item" | "itemFormat"));
    let start = Some(counter_start(fields)).filter(|start| *start != 1 && text(fields, "name").contains('#'));
    let folder = folder.map(|(_, label)| format!("{} {}", tl!("Folders:"), tl!(label)));
    let choices: Vec<String> = folder.into_iter().chain(start.map(|start| format!("{} {start}", tl!("Start at:")))).collect();
    (!choices.is_empty()).then(|| crate::i18n::fmt(tl!("In use from More Options: {choices}"), &[("choices", &choices.join("; "))]))
}

/// Insert (a menu of [`TOKENS`] that adds the token picked to the end of the filename pattern), Start
/// at (the counter's first value, a whole number from 0 to [`MAX_COUNTER_START`]) and, when `example`
/// is not empty, the example of the first file's name, announced to screen readers when `changed`. With
/// `off`, Insert and Start at are disabled for that reason.
pub(crate) fn naming_row(ui: &mut Ui, fields: &mut Map<String, Value>, example: &str, changed: bool, off: Option<&'static str>) {
    Row::new().show(ui, |ui, _| {
        let name = Label::from(tl!("Insert"));
        let opener = off_for(Button::new(tl!("Insert")).id_salt("efs-name-token"), off).show(ui);
        let entries: Vec<Entry<usize>> = TOKENS.iter().enumerate().map(|(i, (label, _))| Entry::new(i, tl!(label))).collect();
        if let Some((_, token)) = Menu::new(name).opened_by(&opener.response, Trigger::Click).pick(ui, &entries).picked.and_then(|i| TOKENS.get(i)) {
            let pattern = with_token(text(fields, "name"), token);
            fields.insert("name".into(), json!(pattern));
        }
        let label = tl!("Start at:");
        let start = counter_start(fields);
        Field::new(label).sizing(Sizing::Content).enabled(off.is_none()).show(ui, |ui, _| {
            let field = NumberField::new(label, Bind::given(Some(start as f64)))
                .range(0.0..=MAX_COUNTER_START as f64)
                .step(1.0)
                .fixed_decimals(0)
                .commit_decimals(0)
                .id_salt("efs-counter-start");
            let typed = off_for(field, off).show(ui).edit.events.landed().copied().flatten();
            if let Some(v) = typed.filter(|v| v.is_finite()) {
                let v = v.round().clamp(0.0, MAX_COUNTER_START as f64) as u64;
                if v != start {
                    fields.insert("counterStart".into(), json!(v));
                }
            }
        });
    });
    if !example.is_empty() {
        let line = crate::i18n::fmt(tl!("Example: {name}"), &[("name", example)]);
        if changed {
            announce(ui.ctx(), line.clone(), Politeness::Polite);
        }
        Text::new(line).shade(Shade::Muted).show(ui);
    }
}

/// Preset: where the format rows come from, Custom or a platform preset of [`SCREEN_PRESETS`] (the
/// rows the iOS and Android buttons set). A platform pick sets its rows as those buttons do; Custom
/// keeps the rows and clears `preset`. With `off` it is disabled, as the format rows are.
pub(crate) fn platform_row(ui: &mut Ui, fields: &mut Map<String, Value>, off: Option<&'static str>) {
    let current = text(fields, "preset").to_string();
    let at = SCREEN_PRESETS.iter().position(|(id, _)| *id == current).map_or(0, |i| i + 1);
    let mut entries = vec![Entry::new(0, tl!("Custom"))];
    entries.extend(SCREEN_PRESETS.iter().enumerate().map(|(i, (_, label))| Entry::new(i + 1, tl!(label))));
    let label = tl!("Preset:");
    let mut picked = None;
    Field::new(label).enabled(off.is_none()).show(ui, |ui, _| {
        picked = off_for(Select::new(label, Bind::given(at), &entries).id_salt("efs-preset"), off).show(ui).events.committed().copied();
    });
    match picked.filter(|i| *i != at).map(|i| i.checked_sub(1).and_then(|i| SCREEN_PRESETS.get(i))) {
        Some(Some((id, _))) => _ = apply_platform(fields, id),
        Some(None) => _ = fields.insert("preset".into(), json!("")),
        None => {}
    }
}
