//! The format rows of Export for Screens and the Asset Export panel: the iOS and Android buttons,
//! the format presets (the ☰ menu), the Format Settings (the gear) and the rows (scale, suffix,
//! format) with Add Scale. They read and write the dialog's or the panel's fields as a JSON map.
//!
//! Keys: `formats` (rows `{format, scale, suffix, quality?, marks?}`), `preset` (""|mobile|density),
//! `subfolders`, `subfolderBy` (scale|format), `__itemFolders` (removed by an iOS or Android press,
//! set by a preset), `__settings` (the format whose Format Settings show, "" when closed),
//! `__savePreset` (the name typed; absent when not saving), `exportPreset` (the preset applied
//! last), `settings` (`{format id: {..}}`), `prefix`, `includeBleed`, `includeArtboardFill`,
//! `artboardSize` ([`artboard_size_check`]).

use std::cell::Cell;
use std::rc::Rc;
use std::sync::LazyLock;

use craft::behavior::{ColumnWidth, IconId};
use craft::egui::{Response, Ui};
use craft::host::PickRequest;
use craft::theme::Srgba;
use craft::ui::buttons::{Button, IconButton};
use craft::ui::choice::Checkbox;
use craft::ui::contract::overlay::Trigger;
use craft::ui::contract::{Bind, Entry, Props, Show as _, ShowContainer as _, TooltipSpec};
use craft::ui::dialog::DrawnColors;
use craft::ui::display::{Shade, Text};
use craft::ui::form::Field;
use craft::ui::layout::{RowAlign, empty_cell};
use craft::ui::layout_components::{Grid, Row, Stack};
use craft::ui::menu::Menu;
use craft::ui::patterns::form_dialogs::ParamRows;
use craft::ui::pickers::{ComboBox, Select};
use craft::ui::runtime::env::Label;
use craft::ui::runtime::focus::FocusRequest;
use craft::ui::runtime::requests::ColorRequest;
use craft::ui::text::TextField;
use serde_json::{Map, Value, json};
use vectorcraft_color::Color;
use vectorcraft_engine::cmd::color_value;
use vectorcraft_engine::cmd::fileio::{self, ScreenSize};
use vectorcraft_engine::cmd::params::screen_formats;

use super::export_for_screens::{NAMING_KEYS, drop_unread_screen_settings, editable_row, folders};
use super::{drawing_options, form, png_options, svg_options};
use crate::file_asks::{self, Owner};
use crate::{VectorcraftApp, io};

/// The format choices of a row: (label, format, JPEG quality, with printer's marks).
pub(crate) const FORMATS: [(&str, &str, Option<u8>, bool); 22] = [
    ("PNG", "png", None, false),
    ("PNG 8", "png8", None, false),
    ("JPG 100", "jpg", Some(100), false),
    ("JPG 80", "jpg", Some(80), false),
    ("JPG 50", "jpg", Some(50), false),
    ("WebP", "webp", None, false),
    ("JPEG XL", "jxl", None, false),
    ("GIF", "gif", None, false),
    ("TIFF", "tiff", None, false),
    ("SVG", "svg", None, false),
    ("PDF", "pdf", None, false),
    ("PDF Print", "pdf", None, true),
    ("EPS", "eps", None, false),
    ("AI", "ai", None, false),
    ("VectorCraft", "vectorcraft", None, false),
    ("DXF", "dxf", None, false),
    ("DWG", "dwg", None, false),
    ("PLT", "hpgl", None, false),
    ("EMF", "emf", None, false),
    ("WMF", "wmf", None, false),
    ("PICT", "pict", None, false),
    ("CMX", "cmx", None, false),
];
/// The printer's marks a PDF Print row writes: trim marks, registration targets, colour bars and
/// page information.
pub(crate) fn print_marks() -> Value {
    json!({"trim": true, "registration": true, "colorBars": true, "pageInfo": true})
}

/// The formats with options that Format Settings shows: (format, label). [`settings_formats`] gives those
/// this build writes.
const SETTINGS: [(&str, &str); 12] = [
    ("png", "PNG"),
    ("png8", "PNG 8"),
    ("jpg", "JPG"),
    ("webp", "WebP"),
    ("jxl", "JPEG XL"),
    ("gif", "GIF"),
    ("tiff", "TIFF"),
    ("svg", "SVG"),
    ("pdf", "PDF"),
    ("dxf", "DXF"),
    ("dwg", "DWG"),
    ("hpgl", "PLT"),
];

/// The formats Format Settings has options for in this build, which may not write DWG: (format, label).
pub(crate) fn settings_formats() -> impl Iterator<Item = (&'static str, &'static str)> {
    let written = screen_formats();
    SETTINGS.into_iter().filter(move |(id, _)| written.contains(id))
}

/// The sizes a row's scale list offers (any can be typed).
pub(crate) const SIZES: [&str; 12] = ["0.5x", "0.75x", "1x", "1.5x", "2x", "3x", "4x", "512w", "512h", "72ppi", "150ppi", "300ppi"];

/// The iOS and Android rows (the engine's `mobile` and `density` presets) and their labels.
pub(crate) const PLATFORMS: [(&str, &str); 2] = [("mobile", "iOS"), ("density", "Android")];

/// The columns of the format rows: scale, suffix and format share the room the remove button leaves. When the
/// fields cannot narrow that far, the grid stacks the cells.
const COLUMNS: &[ColumnWidth] = &[ColumnWidth::fill(1.0), ColumnWidth::fill(1.0), ColumnWidth::fill(1.0), ColumnWidth::Content];

/// The text of `key` in `fields`, "" when it has none.
fn text<'a>(fields: &'a Map<String, Value>, key: &str) -> &'a str {
    fields.get(key).and_then(Value::as_str).unwrap_or_default()
}

/// The flag `key` in `fields`, false when it has none.
fn flag(fields: &Map<String, Value>, key: &str) -> bool {
    fields.get(key).and_then(Value::as_bool).unwrap_or_default()
}

/// Sets `key` of `row` when the row is an object; a row the dialog was given as anything else is
/// left as it is.
fn put(row: &mut Value, key: &str, value: Value) {
    if let Some(o) = row.as_object_mut() {
        o.insert(key.into(), value);
    }
}

/// Is `name` a built-in PDF preset's? Those are ours (translated where listed); the saved ones are
/// names. The name is matched exactly, so `default` and `Default` are not the built-in.
fn is_builtin_preset(name: &str) -> bool {
    static NAMES: LazyLock<Vec<String>> =
        LazyLock::new(|| vectorcraft_pdf::builtin_presets(vectorcraft_pdf::APP).into_iter().map(|p| p.name).collect());
    NAMES.iter().any(|n| n == name)
}

/// What the format presets menu (or the Asset Export panel's menu) asked for.
#[derive(Debug, PartialEq)]
pub enum PresetPick {
    /// Use this preset (`{name, builtIn, settings}`).
    Apply(Value),
    /// Save the settings as the preset of this name (Save, after a name was typed).
    Save(String),
    /// Delete this saved preset.
    Delete(String),
    /// Import Preset…: add the presets of a file.
    Import,
    /// Export Preset…: write this preset to a file.
    Export(String),
}

/// The format presets (the ☰ by iOS and Android) over `presets` (the rows of
/// `document.exportPresets.list`): Custom (checked while no preset is applied), the built-in and saved
/// ones to apply, Save Preset… (which sets `__savePreset`, shown by [`save_preset_row`]) and Delete
/// Preset (the saved one applied last) → the pick to act on with [`preset_pick`]. Custom, and the
/// checked preset picked again, clear `exportPreset` and leave the settings as they are.
pub(crate) fn preset_menu_of(presets: &[Value], ui: &mut Ui, fields: &mut Map<String, Value>) -> Option<PresetPick> {
    let current = text(fields, "exportPreset").to_string();
    let saved = presets.iter().any(|p| p["name"] == current.as_str() && p["builtIn"] == false);
    let name = Label::from(tl!("Format Presets"));
    let opener = IconButton::new(IconId::new("menu")).label(name.clone()).tooltip(name.clone()).id_salt("efs-presets").show(ui);
    let applied = presets.iter().position(|p| p["name"] == current.as_str());
    // The rows that are no preset's, numbered past the presets.
    let (save_at, delete_at, custom_at) = (presets.len(), presets.len() + 1, presets.len() + 2);
    let mut entries = vec![Entry::new(custom_at, tl!("Custom")).checked(applied.is_none())];
    entries.extend(
        presets.iter().enumerate().map(|(i, p)| Entry::new(i, p["name"].as_str().unwrap_or_default().to_string()).checked(applied == Some(i))),
    );
    entries.push(Entry::separator());
    entries.push(Entry::new(save_at, tl!("Save Preset…")));
    entries.push(Entry::new(delete_at, tl!("Delete Preset")).enabled(saved));
    let picked = Menu::new(name).opened_by(&opener.response, Trigger::Click).pick(ui, &entries).picked?;
    if picked == save_at {
        fields.insert("__savePreset".into(), json!(if saved { current } else { String::new() }));
        None
    } else if picked == delete_at {
        Some(PresetPick::Delete(current))
    } else if picked == custom_at || applied == Some(picked) {
        fields.insert("exportPreset".into(), json!(""));
        None
    } else {
        presets.get(picked).cloned().map(PresetPick::Apply)
    }
}

/// The row that names a format preset being saved, shown while `fields` has `__savePreset` (Save Preset… in the ☰
/// menu or beside Export Preset) → Save with the name typed, without the spaces around it, once Save is pressed. Cancel drops `__savePreset`. While `focus` holds, the name field asks for the
/// keyboard focus; `focus` clears once the field has it.
pub fn save_preset_row(ui: &mut Ui, fields: &mut Map<String, Value>, focus: &mut bool) -> Option<PresetPick> {
    if !fields.contains_key("__savePreset") {
        return None;
    }
    let mut typed = text(fields, "__savePreset").to_string();
    let (mut pick, mut cancel) = (None, false);
    Field::new(tl!("Name:")).show(ui, |ui, _| {
        Row::new().show(ui, |ui, _| {
            let mut field = TextField::new(tl!("Name:"), Bind::bound(&mut typed)).id_salt("efs-save-preset");
            if *focus {
                field = field.request_focus(FocusRequest::Take);
            }
            let shown = field.show(ui);
            if craft::ui::runtime::focus::has(ui.ctx(), shown.response.id) {
                *focus = false;
            }
            let name = typed.trim();
            if Button::new(tl!("Save")).enabled(!name.is_empty()).show(ui).clicked() {
                pick = Some(PresetPick::Save(name.to_string()));
            }
            cancel |= Button::new(tl!("Cancel")).show(ui).clicked();
        });
    });
    fields.insert("__savePreset".into(), json!(typed));
    if cancel {
        fields.remove("__savePreset");
    }
    pick
}

/// Import Preset…: the presets of a picked file are added to the saved ones; `then` gets the names
/// added, or the error (`cancelled` when no file was picked). Browser picks use the file's contents.
pub fn import_presets(app: &mut VectorcraftApp, then: impl FnOnce(&mut VectorcraftApp, Result<Vec<String>, String>) + 'static) {
    let request = PickRequest::open("export-presets").filter("Export presets", fileio::SCREEN_EXPORT_PRESET_EXTS);
    // `then` reports its own result, so the continuation never fails (a failure would reach the status line twice).
    let _ = file_asks::ask(app, request, Owner::Free, move |app, picked| {
        let result = file_asks::open_params(&picked).ok_or_else(|| "cancelled".to_owned()).and_then(|mut params| {
            params.remove("name");
            io::import_presets(app, "document.exportPresets.import", io::EXPORT_PRESETS, Value::Object(params))
                .map(|r| r["imported"].as_array().into_iter().flatten().filter_map(Value::as_str).map(str::to_string).collect())
        });
        then(app, result);
        Ok(Value::Null)
    });
}

/// Export Preset…: preset `name` written to a file named after it (the web downloads it); `then`
/// gets where it went. The file question is asked by `io::save_command_output_named` through the
/// files service, since it takes no path.
pub fn export_preset(app: &mut VectorcraftApp, name: &str, then: impl FnOnce(&mut VectorcraftApp, Result<String, String>) + 'static) {
    // `then` runs once: with the path once the file is written, or with the error that stopped it first.
    let then = Rc::new(Cell::new(Some(then)));
    let written = Rc::clone(&then);
    let result =
        io::save_command_output_named(app, "document.exportPresets.export", &preset_file_name(name), json!({ "names": [name] }), move |app, path| {
            if let Some(then) = written.take() {
                then(app, Ok(path.clone()));
            }
            Ok(json!({ "path": path }))
        });
    if let Err(e) = result
        && let Some(then) = then.take()
    {
        then(app, Err(e));
    }
}

/// The file name Export Preset… suggests for preset `name`: the name made safe as a file name, as
/// Export Library… makes a library's (`library::file_stem_for`), followed by today's date and
/// the `.vcexportpresets` extension.
pub(crate) fn preset_file_name(name: &str) -> String {
    crate::io::dated_settings_filename(&vectorcraft_engine::cmd::library::file_stem_for(name), fileio::SCREEN_EXPORT_PRESET_FORMAT)
}

/// `list` (the rows of `document.exportPresets.list`) made the rows for the saved presets `saved`:
/// built again only when it does not list them as they are, so that a frame that changes nothing
/// builds nothing → whether it was built again.
pub(crate) fn preset_list(list: &mut Value, saved: &[fileio::ScreenExportPreset]) -> bool {
    // The built-in rows never change; the saved ones are compared in place.
    let current = list.as_array().is_some_and(|rows| {
        let mut mine = rows.iter().filter(|p| p["builtIn"] == false);
        rows.iter().any(|p| p["builtIn"] == true)
            && saved.iter().all(|q| mine.next().is_some_and(|row| row["name"] == q.name.as_str() && row["settings"].as_object() == Some(&q.settings)))
            && mine.next().is_none()
    });
    if !current {
        *list = fileio::screen_export_preset_list(saved);
    }
    !current
}

/// `ui.dialog.set` of `exportPreset` in the dialog's `fields`: the preset of `presets` (the rows of
/// `document.exportPresets.list`) it names is applied as a pick in the ☰ menu applies it, and `""` is
/// none. A name that is not a preset's is an error, and `exportPreset` is then cleared.
pub(crate) fn preset_set(presets: &[Value], fields: &mut Map<String, Value>) -> Result<(), String> {
    let name = text(fields, "exportPreset").to_string();
    let preset = presets.iter().find(|p| p["name"] == name.as_str()).cloned();
    match preset {
        Some(preset) => apply_preset(fields, &preset).inspect_err(|_| {
            fields.insert("exportPreset".into(), json!(""));
        }),
        None => {
            fields.insert("exportPreset".into(), json!(""));
            if name.is_empty() { Ok(()) } else { Err(format!("no export preset `{name}` (see document.exportPresets.list)")) }
        }
    }
}

/// Act on what the format presets menu of the dialog with `fields` asked for. Save keeps the applied
/// preset's keys that the dialog does not show (a file name pattern, Full Document, a folder).
pub(crate) fn preset_pick(app: &mut VectorcraftApp, fields: &mut Map<String, Value>, pick: PresetPick) {
    let done = match pick {
        PresetPick::Apply(preset) => apply_preset(fields, &preset),
        // The name as saved (trimmed and capped).
        PresetPick::Save(name) => {
            let applied = text(fields, "exportPreset");
            let mut settings = fileio::screen_export_preset_list(&app.session().prefs.screen_export_presets)
                .as_array()
                .and_then(|rows| rows.iter().find(|p| p["name"] == applied))
                .and_then(|p| p["settings"].as_object())
                .cloned()
                .unwrap_or_default();
            for key in ["formats", "preset", "settings", "prefix", "folders", "subfolders", "includeBleed", "includeArtboardFill", "artboardSize"] {
                settings.remove(key);
            }
            settings.insert("formats".into(), fields.get("formats").cloned().unwrap_or(json!([])));
            settings.insert("settings".into(), fields.get("settings").cloned().unwrap_or(json!({})));
            settings.insert("prefix".into(), json!(text(fields, "prefix")));
            if fields.contains_key("name") {
                for key in NAMING_KEYS {
                    if let Some(value) = fields.get(key) {
                        settings.insert(key.into(), value.clone());
                    }
                }
            }
            settings.insert("folders".into(), json!(folders(fields)));
            for key in ["includeBleed", "includeArtboardFill", "artboardSize"] {
                settings.insert(key.into(), json!(flag(fields, key)));
            }
            app.run("document.exportPresets.save", json!({"name": name, "settings": settings})).map(|r| {
                fields.remove("__savePreset");
                fields.insert("exportPreset".into(), r["name"].clone());
            })
        }
        PresetPick::Delete(name) => app.run("document.exportPresets.delete", json!({ "name": name })).map(|_| {
            fields.insert("exportPreset".into(), json!(""));
        }),
        // The dialog's menu has no Import Preset… or Export Preset….
        PresetPick::Import | PresetPick::Export(_) => Ok(()),
    };
    if let Err(e) = done
        && e != "cancelled"
    {
        *app.status_text_mut() = e;
    }
}

/// Set the dialog's `fields` to format preset `preset` (`{name, settings}`): its rows (or the mobile
/// or density rows it names), their settings, the prefix and the sub-folders. A preset that
/// replaces the filename pattern also supplies its naming defaults.
pub(crate) fn apply_preset(fields: &mut Map<String, Value>, preset: &Value) -> Result<(), String> {
    let st = &preset["settings"];
    let mut naming = Map::from_iter(NAMING_KEYS.into_iter().filter_map(|key| st.get(key).map(|value| (key.into(), value.clone()))));
    if naming.get("name").is_some_and(Value::is_null) {
        naming.insert("name".into(), json!(""));
    }
    if fields.contains_key("name") {
        fileio::validate_screen_naming(&Value::Object(naming.clone())).map_err(|error| error.to_string())?;
    }
    if let Some(rows) = st["formats"].as_array() {
        fields.insert("formats".into(), json!(rows.iter().filter(|r| r.is_object()).map(editable_row).collect::<Vec<_>>()));
        fields.insert("preset".into(), json!(""));
    } else if let Some((p, rows)) = st["preset"].as_str().and_then(|p| Some((p, fileio::screen_preset_rows(p)?))) {
        // A preset saved with the mobile or density rows (the Asset Export panel's).
        fields.insert("formats".into(), json!(rows));
        fields.insert("preset".into(), json!(p));
    }
    // Settings for a format the export doesn't write, and keys it no longer reads, are left out.
    let mut given = Map::from_iter([("settings".to_string(), st["settings"].clone())]);
    drop_unread_screen_settings(&mut given);
    if let (Some(all), Some(given)) = (fields.get_mut("settings").and_then(Value::as_object_mut), given.get("settings").and_then(Value::as_object)) {
        for (id, o) in given {
            match (all.get_mut(id).and_then(Value::as_object_mut), o.as_object()) {
                (Some(mine), Some(o)) => fileio::dxf::merge_format_settings(id, mine, o),
                // Null leaves the format's settings as they are.
                _ if o.is_null() => {}
                _ => _ = all.insert(id.clone(), o.clone()),
            }
        }
    }
    // An empty `folders` is none, as an export reads it.
    let folders = st["folders"]
        .as_str()
        .map(|f| if f.is_empty() { "none" } else { f })
        .or_else(|| st["subfolders"].as_bool().map(|b| if b { "rows" } else { "none" }));
    if let Some(f) = folders {
        fields.insert("subfolders".into(), json!(f != "none"));
        fields.insert("subfolderBy".into(), json!(if f == "format" { "format" } else { "scale" }));
        fields.insert("__itemFolders".into(), json!(if matches!(f, "item" | "itemFormat") { f } else { "" }));
    }
    if let Some(prefix) = st["prefix"].as_str() {
        fields.insert("prefix".into(), json!(prefix));
    }
    if fields.contains_key("name") {
        if naming.contains_key("name") {
            for key in NAMING_KEYS {
                fields.remove(key);
            }
        }
        fields.extend(naming);
    }
    for key in ["includeBleed", "includeArtboardFill", "artboardSize"] {
        if let Some(b) = st[key].as_bool() {
            fields.insert(key.into(), json!(b));
        }
    }
    fields.insert("exportPreset".into(), json!(preset["name"]));
    Ok(())
}

/// The dialog's format presets menu, drawn in the Formats row over the dialog's fields.
pub(crate) type FormatMenu<'a> = &'a mut dyn FnMut(&mut Ui, &mut Map<String, Value>);

/// `widget`, disabled with a tooltip that says why when there is a reason in `off`.
pub(crate) fn off_for<W: Props>(widget: W, off: Option<&'static str>) -> W {
    match off {
        Some(why) => widget.enabled(false).tooltip(TooltipSpec::new(why).disabled_text(why)),
        None => widget,
    }
}

/// Use Artboard Size, the checkbox of the Asset Export panel and of Export for Screens' Assets and Layers tabs, `on`
/// as the settings have it. Returns the new value when it is changed. With `off`, it is disabled and its tooltip gives
/// that reason.
pub fn artboard_size_check(ui: &mut Ui, on: bool, off: Option<&'static str>) -> Option<bool> {
    let mut now = on;
    let about = tl!("Each file has the size of the artboard the art is on, with the art in its place.");
    let check = Checkbox::new(Bind::bound(&mut now)).label(tl!("Use Artboard Size")).tooltip(TooltipSpec::new(about));
    off_for(check, off).show(ui);
    (now != on).then_some(now)
}

/// Formats: the iOS and Android buttons (each sets the rows that platform uses), `menu` (the
/// dialog's format presets), the Format Settings gear (which sets `__settings`), the format rows
/// (scale, suffix, format) and Add Scale, as wide as `ui` allows: the dialog's and the Asset Export
/// panel's rows. A row edit makes `preset` "". With `off`, everything but `menu` is disabled and its
/// tooltip gives that reason. The rows are built over `fields` each pass. Only a click on Add Scale is
/// kept for the next one, which scrolls the new row into view; rows a preset or a platform sets leave
/// the view where it is.
pub fn rows(ui: &mut Ui, fields: &mut Map<String, Value>, mut menu: Option<FormatMenu<'_>>, off: Option<&'static str>) -> Response {
    let mut rows: Vec<Value> = fields.get("formats").and_then(Value::as_array).cloned().unwrap_or_default();
    let preset = text(fields, "preset").to_string();
    let sizes: Vec<Entry<String>> = SIZES.iter().map(|s| Entry::new((*s).to_string(), *s)).collect();
    let written = screen_formats();
    let formats: Vec<Entry<usize>> = FORMATS
        .iter()
        .enumerate()
        .filter(|(_, (_, id, ..))| written.contains(id))
        .map(|(i, (label, _, _, print))| {
            if *print {
                // This describes the choice. A saved PDF row can have its own marks.
                Entry::new(i, tl!("PDF Print (adds printer's marks when chosen)")).closed_label(*label)
            } else {
                Entry::new(i, *label)
            }
        })
        .collect();
    let (mut edited, mut add, mut open_settings) = (false, false, false);
    let (mut platform, mut remove) = (None, None);
    let one = rows.len() == 1;
    let first = settings_format(&rows);
    let added = ui.scope_id().with("efs-added");
    let shown = Stack::new().show(ui, |ui, _| {
        // The label stands on the buttons' line; the buttons end at the right edge, and a column too narrow for them puts
        // them on more lines.
        Field::new(tl!("Formats:")).id_salt("efs-formats").show(ui, |ui, _| {
            Row::new().fill_width().wrap(true).align(RowAlign::End).show(ui, |ui, _| {
                for (id, label) in PLATFORMS {
                    if off_for(Button::new(tl!(label)).selected(preset == id).id_salt(id), off).show(ui).clicked() {
                        platform = Some(id);
                    }
                }
                if let Some(menu) = menu.as_mut() {
                    menu(ui, fields);
                }
                let name = Label::from(tl!("Format Settings"));
                let gear = IconButton::new(IconId::new("settings")).label(name.clone()).tooltip(name).id_salt("efs-gear");
                open_settings |= off_for(gear, off).show(ui).clicked();
            });
        });
        Grid::new(COLUMNS).show(ui, |ui, _| {
            for head in [tl!("Scale"), tl!("Suffix"), tl!("Format")] {
                Text::new(head).shade(Shade::Muted).show(ui);
            }
            empty_cell(ui);
            for (i, row) in rows.iter_mut().enumerate() {
                let raster = row["format"].as_str().and_then(fileio::format).is_none_or(|f| f.raster);
                let scale = row["scale"].as_str().unwrap_or("1x").to_string();
                let field = ComboBox::new(tl!("Scale"), Bind::given(scale.clone()), &sizes)
                    .tooltip(tl!("A factor (2x), a width (512w), a height (512h) or a resolution (300ppi)"))
                    .id_salt(("efs-scale", i))
                    .enabled(raster);
                let typed = off_for(field, off).show(ui);
                if let Some(s) = typed.edit.events.committed().filter(|s| **s != scale) {
                    // The suffix follows the size while it is the automatic one.
                    let auto = |text: &str| ScreenSize::parse(text).map(ScreenSize::suffix);
                    if row["suffix"].as_str().is_none_or(|x| Some(x.to_string()) == auto(&scale))
                        && let Some(suffix) = auto(s)
                    {
                        put(row, "suffix", json!(suffix));
                    }
                    put(row, "scale", json!(s));
                    edited = true;
                }
                let suffix = row["suffix"].as_str().unwrap_or_default().to_string();
                let typed = off_for(TextField::new(tl!("Suffix"), Bind::given(suffix.clone())).id_salt(("efs-suffix", i)), off).show(ui);
                if let Some(s) = typed.events.committed().filter(|s| **s != suffix) {
                    put(row, "suffix", json!(s));
                    edited = true;
                }
                let (format, quality) = (row["format"].as_str().unwrap_or("png"), row["quality"].as_u64());
                let marked = row.get("marks").is_some_and(|m| !m.is_null());
                let current =
                    FORMATS.iter().position(|(_, f, q, print)| *f == format && *print == marked && q.is_none_or(|q| Some(u64::from(q)) == quality));
                let choice = Select::new(tl!("Format"), Bind::given(current.unwrap_or(usize::MAX)), &formats)
                    .placeholder(format.to_uppercase())
                    .id_salt(("efs-fmt", i));
                let picked = off_for(choice, off).show(ui);
                if let Some((_, f, q, print)) = picked.events.committed().and_then(|at| FORMATS.get(*at)) {
                    put(row, "format", json!(f));
                    if let Some(o) = row.as_object_mut() {
                        match q {
                            Some(q) => _ = o.insert("quality".into(), json!(q)),
                            None => _ = o.remove("quality"),
                        }
                        if *print {
                            o.insert("marks".into(), print_marks());
                            // A file of its own next to the plain PDF's.
                            if o.get("suffix").and_then(Value::as_str).is_none_or(str::is_empty) {
                                o.insert("suffix".into(), json!("-print"));
                            }
                        } else {
                            o.remove("marks");
                        }
                    }
                    edited = true;
                }
                let name = Label::from(tl!("Remove"));
                let button = IconButton::new(IconId::new("x")).label(name.clone()).tooltip(name).enabled(!one).id_salt(("efs-remove", i));
                if off_for(button, off).show(ui).clicked() {
                    remove = Some(i);
                }
            }
        });
        let button = off_for(Button::new(tl!("+ Add Scale")), off).show(ui);
        add |= button.clicked();
        // The row Add Scale added in the last pass is above the button now: both are scrolled into view.
        if ui.data_mut(|d| d.remove_temp::<bool>(added)) == Some(true) {
            let row = button.rect.height() + ui.spacing().item_spacing.y;
            ui.scroll_to_rect(button.rect.with_min_y(button.rect.min.y - row), None);
        }
    });
    if open_settings {
        fields.insert("__settings".into(), json!(first));
    }
    if let Some(rows_of) = platform.and_then(|id| apply_platform(fields, id)) {
        rows = rows_of;
    }
    if let Some(i) = remove.filter(|i| *i < rows.len()) {
        rows.remove(i);
        edited = true;
    }
    if add {
        // One more than the largest factor so far.
        let largest = rows
            .iter()
            .filter_map(|r| match r["scale"].as_str().and_then(ScreenSize::parse) {
                Some(ScreenSize::Scale(f)) => Some(f),
                _ => None,
            })
            .fold(0.0, f64::max);
        let size = ScreenSize::Scale(largest.floor() + 1.0);
        rows.push(json!({"format": "png", "scale": size.label(), "suffix": size.suffix()}));
        edited = true;
        ui.data_mut(|d| d.insert_temp(added, true));
        ui.ctx().request_repaint();
    }
    // Rows changed by hand are no longer a preset's.
    if edited {
        fields.insert("formats".into(), json!(rows));
        fields.insert("preset".into(), json!(""));
    }
    shown.output
}

/// Sets `fields` to the rows of platform preset `id` (`mobile` or `density`), as the iOS and Android buttons do:
/// those rows, sub-folders by scale, and `preset` set to `id` → the rows, or `None` (nothing changed) when `id` is not
/// a platform preset.
pub(crate) fn apply_platform(fields: &mut Map<String, Value>, id: &str) -> Option<Vec<Value>> {
    let rows = fileio::screen_preset_rows(id)?;
    fields.insert("subfolders".into(), json!(true));
    fields.insert("subfolderBy".into(), json!("scale"));
    fields.remove("__itemFolders");
    fields.insert("formats".into(), json!(rows));
    fields.insert("preset".into(), json!(id));
    Some(rows)
}

/// The format Format Settings opens on for format rows `rows`: the first row's format when it has
/// settings of its own, else PNG. Row spellings (`jpeg`, `tif`) give the canonical id.
pub fn settings_format(rows: &[Value]) -> &'static str {
    rows.first()
        .and_then(|r| r["format"].as_str())
        .and_then(fileio::format)
        .map(|f| f.id)
        .filter(|f| settings_formats().any(|(id, _)| id == *f))
        .unwrap_or("png")
}

/// The format Format Settings shows: the one `__settings` names, else PNG.
fn shown_format(fields: &Map<String, Value>) -> &'static str {
    let wanted = text(fields, "__settings");
    settings_formats().map(|(id, _)| id).find(|id| *id == wanted).unwrap_or("png")
}

/// Format Settings shows the format `__settings` names (a format list switches it), its shared options,
/// and Done (which sets `__settings` to ""). A row's own option takes precedence over the shared option. `presets` are
/// the PDF preset names the PDF Preset list offers. Only an edit writes `settings`, so an untouched
/// format keeps no keys. `drawn` gives the color a color row's swatch draws in place of its own. Returns the color
/// picker a swatch press asks for with the format it is for; [`answer_color`] takes the picked color.
pub(crate) fn settings(
    ui: &mut Ui,
    fields: &mut Map<String, Value>,
    presets: &[String],
    drawn: Option<&DrawnColors>,
) -> Option<(&'static str, ColorRequest)> {
    let id = shown_format(fields);
    let mut mine = fields.get("settings").and_then(|all| all.get(id)).and_then(Value::as_object).cloned().unwrap_or_default();
    // The color rows read their named choices and `"#rrggbb"` text. The export takes a color in other forms too,
    // and `none` and `transparent` alike for no color. An edit of another row keeps the color in the form it has.
    let stored = ["background", "matte"].map(|key| (key, mine.get(key).cloned()));
    for (key, choices) in [("background", png_options::BACKGROUNDS), ("matte", png_options::MATTES)] {
        let Some(value) = mine.get_mut(key) else { continue };
        if value.as_str().is_some_and(|text| ["none", "transparent"].iter().any(|word| text.eq_ignore_ascii_case(word))) {
            *value = json!(choices[0]);
        } else if !value.as_str().is_some_and(|text| choices.iter().any(|choice| text.eq_ignore_ascii_case(choice)))
            && let Some(color) = color_value(value)
        {
            *value = json!(match color {
                Color::Rgb { r, g, b } => Srgba::rgb(r, g, b).to_hex(),
                _ => color.to_hex(),
            });
        }
    }
    let tiny = mine.get("profile").and_then(Value::as_str) == Some("tiny12");
    let dwg = id == "dwg";
    let drawing = dwg || id == "dxf";
    let mut params = match id {
        "svg" => svg_options::svg_params(svg_options::Mode::Export, true, tiny),
        "pdf" => Vec::new(),
        "dxf" | "dwg" => drawing_options::dxf_rows(true, true, false, dwg),
        "hpgl" => drawing_options::hpgl_rows(),
        _ => png_options::raster_params(id, true, None),
    };
    let mut given = form::fields_of(&params, &mine);
    let unread = form::unread_of(&params, &mine);
    if drawing {
        drawing_options::settle_dxf(&mut given);
        if drawing_options::needs_color_note(&given) {
            params = drawing_options::dxf_rows(true, true, true, dwg);
        }
    }
    // A value its row can't read shows blank and stays until the row or a drawing's preset is edited, for the export
    // to refuse.
    for key in unread.keys() {
        given.set_mixed(key.as_str());
    }
    let formats: Vec<Entry<&'static str>> = settings_formats().map(|(f, label)| Entry::new(f, label)).collect();
    let pdf_presets: Vec<Entry<String>> =
        presets.iter().map(|n| Entry::new(n.clone(), (if is_builtin_preset(n) { tl!(n) } else { n.as_str() }).to_string())).collect();
    let mut switch = None;
    let mut changed: Option<Map<String, Value>> = None;
    let mut done = false;
    let mut picking = None;
    Stack::new().show(ui, |ui, _| {
        Text::new(tl!("Format Settings")).show(ui);
        Field::new(tl!("Format:")).show(ui, |ui, _| {
            if let Some(f) = Select::new(tl!("Format:"), Bind::given(id), &formats).id_salt("efs-settings-format").show(ui).events.committed() {
                switch = Some(*f);
            }
        });
        if id == "pdf" {
            Field::new(tl!("PDF Preset:")).show(ui, |ui, _| {
                // The export finds a preset in any case, and the settings keep the name they were given.
                let named = mine.get("preset").and_then(Value::as_str).unwrap_or_default();
                let current = fileio::pdf::listed_name(named, presets).unwrap_or(named).to_string();
                if let Some(p) =
                    Select::new(tl!("PDF Preset:"), Bind::given(current), &pdf_presets).id_salt("efs-pdf-preset").show(ui).events.committed()
                {
                    let mut next = mine.clone();
                    next.insert("preset".into(), json!(p));
                    changed = Some(next);
                }
            });
        } else {
            let rows = ParamRows::new(tl!("Format Settings"), &params, Bind::given(given.clone())).joined(true);
            let shown = match drawn {
                Some(drawn) => rows.drawn_colors(drawn),
                None => rows,
            }
            .show(ui);
            if shown.changed
                && let Some(mut values) = shown.values
            {
                if drawing {
                    // A preset picked sets its options; an option changed shows Custom.
                    drawing_options::settle_dxf(&mut values);
                }
                let mut next = form::json_of(&params, &values);
                if drawing || id == "hpgl" {
                    // Keep settings without a row. The drawing's Scale row also owns `unit`.
                    next.extend(
                        mine.iter()
                            .filter(|(key, _)| {
                                let key = key.as_str();
                                !(drawing && key == "unit") && !params.iter().any(|row| row.key == key)
                            })
                            .map(|(key, value)| (key.clone(), value.clone())),
                    );
                }
                for (key, color) in &stored {
                    if let (Some(color), Some(value)) = (color, next.get_mut(*key))
                        && mine.get(*key) == Some(value)
                    {
                        *value = color.clone();
                    }
                }
                let is_edited = |key: &str| shown.edited.iter().any(|row| row == key);
                let preset_picked = drawing && is_edited(drawing_options::DXF_PRESET);
                next.extend(unread.iter().filter(|(key, _)| !preset_picked && !is_edited(key)).map(|(key, value)| (key.clone(), value.clone())));
                changed = Some(next);
            }
            picking = shown.pick_color.map(|request| (id, request));
        }
        done |= Button::new(tl!("Done")).show(ui).clicked();
    });
    if let Some(f) = switch.filter(|f| *f != id) {
        fields.insert("__settings".into(), json!(f));
    }
    if let Some(next) = changed
        && let Some(all) = fields.entry("settings").or_insert_with(|| json!({})).as_object_mut()
    {
        all.insert(id.into(), Value::Object(next));
    }
    if done {
        fields.insert("__settings".into(), json!(""));
    }
    picking
}

/// Writes the color picked for option `key` of `format` ([`settings`]) as the `"#rrggbb"` text the export reads. A
/// format without settings gets them, as an edit of its rows gives it.
pub(crate) fn answer_color(fields: &mut Map<String, Value>, format: &str, key: &str, color: Srgba) {
    /// The map in `value`, an empty one in place of anything else (a preset can hold `null`).
    fn map_in(value: &mut Value) -> Option<&mut Map<String, Value>> {
        if !value.is_object() {
            *value = json!({});
        }
        value.as_object_mut()
    }
    let options = map_in(fields.entry("settings").or_insert(Value::Null)).and_then(|all| map_in(all.entry(format).or_insert(Value::Null)));
    if let Some(options) = options {
        options.insert(key.into(), json!(Srgba { a: 1.0, ..color }.to_hex()));
    }
}

/// Whether the format whose Format Settings show writes CMYK colors, which JPEG and TIFF can: every format row of it
/// does, with the row's own color model over the shared one, or the shared one is CMYK when no row has the format.
pub(crate) fn settings_write_cmyk(fields: &Map<String, Value>) -> bool {
    let id = shown_format(fields);
    if !matches!(id, "jpg" | "tiff") {
        return false;
    }
    // A row's null model overrides the shared model and exports as RGB. The preview shows the picked color for
    // both null and models the export refuses.
    let is_cmyk = |options: &Value| {
        let model = options.get("colorModel")?;
        Some(model.as_str().is_some_and(|model| model.eq_ignore_ascii_case("cmyk")))
    };
    let shared = fields.get("settings").and_then(|all| all.get(id)).and_then(is_cmyk).unwrap_or(false);
    let rows = fields.get("formats").and_then(Value::as_array).map(Vec::as_slice).unwrap_or_default();
    let mut models = rows
        .iter()
        .filter(|row| row["format"].as_str().and_then(fileio::format).is_some_and(|format| format.id == id))
        .map(|row| is_cmyk(row).unwrap_or(shared))
        .peekable();
    if models.peek().is_some() { models.all(|cmyk| cmyk) } else { shared }
}

/// What the interface's tests read of this module.
#[cfg(any(test, feature = "testing"))]
pub mod testing {
    use super::{Map, PresetPick, Srgba, Value, VectorcraftApp};

    /// `answer_color` of this module.
    pub fn answer_color(fields: &mut Map<String, Value>, format: &str, key: &str, color: Srgba) {
        super::answer_color(fields, format, key, color)
    }

    /// `apply_preset` of this module.
    pub fn apply_preset(fields: &mut Map<String, Value>, preset: &Value) -> Result<(), String> {
        super::apply_preset(fields, preset)
    }

    /// `preset_file_name` of this module.
    pub fn preset_file_name(name: &str) -> String {
        super::preset_file_name(name)
    }

    /// `preset_pick` of this module.
    pub fn preset_pick(app: &mut VectorcraftApp, fields: &mut Map<String, Value>, pick: PresetPick) {
        super::preset_pick(app, fields, pick)
    }

    /// `print_marks` of this module.
    pub fn print_marks() -> Value {
        super::print_marks()
    }

    /// `settings_write_cmyk` of this module.
    pub fn settings_write_cmyk(fields: &Map<String, Value>) -> bool {
        super::settings_write_cmyk(fields)
    }
}
