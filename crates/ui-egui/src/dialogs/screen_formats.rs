//! The format rows of Export for Screens and the Asset Export panel: the iOS and Android buttons,
//! the format presets (the ☰ menu), the Format Settings (the gear) and the rows (scale, suffix,
//! format) with Add Scale. They read and write the dialog's or the panel's fields as a JSON map.
//!
//! Keys: `formats` (rows `{format, scale, suffix, quality?, marks?}`), `preset` (""|mobile|density),
//! `subfolders`, `subfolderBy` (scale|format), `__itemFolders` (removed by an iOS or Android press,
//! set by a preset), `__settings` (the format whose Format Settings show, "" when closed),
//! `__savePreset` (the name typed; absent when not saving), `exportPreset` (the preset applied
//! last), `settings` (`{format id: {..}}`), `prefix`, `includeBleed`, `includeArtboardFill`.

use std::cell::Cell;
use std::rc::Rc;
use std::sync::LazyLock;

use craft::behavior::{ColumnWidth, IconId};
use craft::egui::{Response, Ui};
use craft::host::PickRequest;
use craft::theme::Srgba;
use craft::ui::buttons::{Button, IconButton};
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

use super::export_for_screens::{NAMING_KEYS, drop_unread_screen_settings, editable_row, folders};
use super::{form, png_options, svg_options};
use crate::file_asks::{self, Owner};
use crate::{VectorcraftApp, io};

/// The format choices of a row: (label, format, JPEG quality, with printer's marks).
pub(crate) const FORMATS: [(&str, &str, Option<u8>, bool); 14] = [
    ("PNG", "png", None, false),
    ("PNG 8", "png8", None, false),
    ("JPG 100", "jpg", Some(100), false),
    ("JPG 80", "jpg", Some(80), false),
    ("JPG 50", "jpg", Some(50), false),
    ("WebP", "webp", None, false),
    ("GIF", "gif", None, false),
    ("TIFF", "tiff", None, false),
    ("SVG", "svg", None, false),
    ("PDF", "pdf", None, false),
    ("PDF Print", "pdf", None, true),
    ("EPS", "eps", None, false),
    ("AI", "ai", None, false),
    ("VectorCraft", "vectorcraft", None, false),
];
/// The printer's marks a PDF Print row writes: trim marks, registration targets, colour bars and
/// page information.
pub(crate) fn print_marks() -> Value {
    json!({"trim": true, "registration": true, "colorBars": true, "pageInfo": true})
}

/// The formats Format Settings has options for: (format, label).
pub(crate) const SETTINGS: [(&str, &str); 8] =
    [("png", "PNG"), ("png8", "PNG 8"), ("jpg", "JPG"), ("webp", "WebP"), ("gif", "GIF"), ("tiff", "TIFF"), ("svg", "SVG"), ("pdf", "PDF")];
/// The labels of [`SETTINGS`], in order.
pub(crate) const SETTINGS_LABELS: [&str; 8] = ["PNG", "PNG 8", "JPG", "WebP", "GIF", "TIFF", "SVG", "PDF"];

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
pub(crate) enum PresetPick {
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

/// The row that names a format preset being saved (Save Preset… in the ☰ menu) → Save, once a name
/// is typed and Save is pressed. Cancel drops `__savePreset`. While `focus` holds, the name field asks for the
/// keyboard focus; `focus` clears once the field has it.
pub(crate) fn save_preset_row(ui: &mut Ui, fields: &mut Map<String, Value>, focus: &mut bool) -> Option<PresetPick> {
    if !fields.contains_key("__savePreset") {
        return None;
    }
    let mut typed = text(fields, "__savePreset").to_string();
    let (mut pick, mut cancel) = (None, false);
    Row::new().show(ui, |ui, _| {
        Text::new(tl!("Name:")).shade(Shade::Muted).show(ui);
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
    fields.insert("__savePreset".into(), json!(typed));
    if cancel {
        fields.remove("__savePreset");
    }
    pick
}

/// Import Preset…: the presets of a picked file are added to the saved ones; `then` gets the names
/// added, or the error (`cancelled` when no file was picked). Browser picks use the file's contents.
pub(crate) fn import_presets(app: &mut VectorcraftApp, then: impl FnOnce(&mut VectorcraftApp, Result<Vec<String>, String>) + 'static) {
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
pub(crate) fn export_preset(app: &mut VectorcraftApp, name: &str, then: impl FnOnce(&mut VectorcraftApp, Result<String, String>) + 'static) {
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
            let mut settings = fileio::screen_export_preset_list(&app.session.prefs.screen_export_presets)
                .as_array()
                .and_then(|rows| rows.iter().find(|p| p["name"] == applied))
                .and_then(|p| p["settings"].as_object())
                .cloned()
                .unwrap_or_default();
            for key in ["formats", "preset", "settings", "prefix", "folders", "subfolders", "includeBleed", "includeArtboardFill"] {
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
            for key in ["includeBleed", "includeArtboardFill"] {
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
        app.ui.status = e;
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
                (Some(mine), Some(o)) => mine.extend(o.iter().map(|(k, v)| (k.clone(), v.clone()))),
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
    for key in ["includeBleed", "includeArtboardFill"] {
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

/// Formats: the iOS and Android buttons (each sets the rows that platform uses), `menu` (the
/// dialog's format presets), the Format Settings gear (which sets `__settings`), the format rows
/// (scale, suffix, format) and Add Scale, as wide as `ui` allows: the dialog's and the Asset Export
/// panel's rows. A row edit makes `preset` "". With `off`, everything but `menu` is disabled and its
/// tooltip gives that reason. Nothing is kept between passes: the rows are built over `fields` each
/// pass.
pub(crate) fn rows(ui: &mut Ui, fields: &mut Map<String, Value>, mut menu: Option<FormatMenu<'_>>, off: Option<&'static str>) -> Response {
    let mut rows: Vec<Value> = fields.get("formats").and_then(Value::as_array).cloned().unwrap_or_default();
    let preset = text(fields, "preset").to_string();
    let sizes: Vec<Entry<String>> = SIZES.iter().map(|s| Entry::new((*s).to_string(), *s)).collect();
    let formats: Vec<Entry<usize>> = FORMATS
        .iter()
        .enumerate()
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
        add |= off_for(Button::new(tl!("+ Add Scale")), off).show(ui).clicked();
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
pub(crate) fn settings_format(rows: &[Value]) -> &'static str {
    rows.first()
        .and_then(|r| r["format"].as_str())
        .and_then(fileio::format)
        .map(|f| f.id)
        .filter(|f| SETTINGS.iter().any(|(id, _)| id == f))
        .unwrap_or("png")
}

/// The format Format Settings shows: the one `__settings` names, else PNG.
fn shown_format(fields: &Map<String, Value>) -> &'static str {
    let wanted = text(fields, "__settings");
    SETTINGS.iter().map(|(id, _)| *id).find(|id| *id == wanted).unwrap_or("png")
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
    let params = match id {
        "svg" => svg_options::svg_params(svg_options::Mode::Export, true, tiny),
        "pdf" => Vec::new(),
        _ => png_options::raster_params(id, true, None),
    };
    let formats: Vec<Entry<&'static str>> = SETTINGS.iter().zip(SETTINGS_LABELS).map(|((f, _), label)| Entry::new(*f, label)).collect();
    let pdf_presets: Vec<Entry<String>> =
        presets.iter().map(|n| Entry::new(n.clone(), (if is_builtin_preset(n) { tl!(n) } else { n.as_str() }).to_string())).collect();
    let mut switch = None;
    let mut changed: Option<Map<String, Value>> = None;
    let mut done = false;
    let mut picking = None;
    Stack::new().show(ui, |ui, _| {
        Text::new(tl!("Format Settings")).show(ui);
        Row::new().show(ui, |ui, _| {
            Text::new(tl!("Format:")).shade(Shade::Muted).show(ui);
            if let Some(f) = Select::new(tl!("Format:"), Bind::given(id), &formats).id_salt("efs-settings-format").show(ui).events.committed() {
                switch = Some(*f);
            }
        });
        if id == "pdf" {
            Row::new().show(ui, |ui, _| {
                Text::new(tl!("PDF Preset:")).shade(Shade::Muted).show(ui);
                let current = mine.get("preset").and_then(Value::as_str).unwrap_or_default().to_string();
                if let Some(p) =
                    Select::new(tl!("PDF Preset:"), Bind::given(current), &pdf_presets).id_salt("efs-pdf-preset").show(ui).events.committed()
                {
                    let mut next = mine.clone();
                    next.insert("preset".into(), json!(p));
                    changed = Some(next);
                }
            });
        } else {
            let rows = ParamRows::new(tl!("Format Settings"), &params, Bind::given(form::fields_of(&params, &mine)));
            let shown = match drawn {
                Some(drawn) => rows.drawn_colors(drawn),
                None => rows,
            }
            .show(ui);
            if shown.changed
                && let Some(values) = shown.values
            {
                let mut next = form::json_of(&params, &values);
                for (key, color) in &stored {
                    if let (Some(color), Some(value)) = (color, next.get_mut(*key))
                        && mine.get(*key) == Some(value)
                    {
                        *value = color.clone();
                    }
                }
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tests::panel_harness::Panel;
    use craft::ui::contract::Role;
    use craft::ui::dialog::{DialogId, OpenDialog, dialog_id};
    use egui::{Key, Modifiers};

    fn export_panel() -> Panel {
        let mut app = crate::testing::windowed(VectorcraftApp::new(vectorcraft_engine::Session::new(), Default::default()));
        app.services.download = Some(Box::new(|_, _| Ok(())));
        app.run("file.new", json!({"width": 200, "height": 200})).unwrap();
        let mut panel = Panel::new(app, crate::tests::picks::dialogs);
        panel.room(egui::vec2(1100.0, 1000.0));
        panel.app().run("file.exportForScreens", json!({})).unwrap();
        panel.frame();
        panel
    }

    fn fields(panel: &Panel) -> Value {
        super::super::tests_export::fields(&panel.app())
    }

    fn set(panel: &Panel, key: &str, value: Value) {
        super::super::tests_export::set(&mut panel.app(), key, value);
    }

    /// Shows the Format Settings of `format` with `options` set in them.
    fn show_settings(panel: &mut Panel, format: &str, options: &[(&str, &str)]) {
        let mut all = fields(panel)["settings"].clone();
        for (key, value) in options {
            all[format][*key] = json!(value);
        }
        set(panel, "settings", all);
        set(panel, "__settings", json!(format));
        // The pump hands the dialog its drawn colors after the pass that shows the format.
        panel.frame();
        panel.frame();
    }

    fn press_swatch(panel: &mut Panel, label: &str) -> OpenDialog {
        let screens = dialog_id(super::super::export_for_screens::KIND);
        panel.click_role(label, Role::COLOR_WELL);
        panel.frame();
        crate::tests::picks::open_dialogs(&panel.app())
            .into_iter()
            .find(|dialog| dialog.parent == Some(screens))
            .expect("the swatch opens a color picker over the dialog")
    }

    fn answer_picker(panel: &mut Panel, picker: DialogId, color: Option<&str>, confirm: bool) {
        let ctx = panel.ctx().clone();
        let dialogs = panel.app().dialogs().unwrap();
        dialogs.with(|host| {
            if let Some(color) = color {
                host.set_json_field(&ctx, picker, "color", json!(color)).unwrap();
            }
            if confirm {
                assert!(host.confirm_by_id(&ctx, picker), "the picker takes OK");
            } else {
                assert!(host.cancel_by_id(&ctx, picker), "the picker takes Cancel");
            }
        });
        panel.frame();
    }

    /// The background picker writes to the format that asked, even if another format shows by then.
    /// The matte picker changes only the matte on OK and keeps both colors on Cancel.
    #[test]
    fn format_settings_color_swatch_opens_the_color_picker_and_takes_its_color() {
        let mut panel = export_panel();
        let ctx = panel.ctx().clone();
        show_settings(&mut panel, "png", &[("background", "#804020")]);
        let picker = press_swatch(&mut panel, "Background Color:").id;

        let screens = dialog_id(super::super::export_for_screens::KIND);
        let dialogs = panel.app().dialogs().unwrap();
        let jpg = fields_of_screens(&panel)["settings"]["jpg"].clone();
        dialogs.with(|host| host.set_json_field(&ctx, screens, "__settings", json!("jpg"))).unwrap();
        answer_picker(&mut panel, picker, Some("#204060"), true);
        let settings = fields_of_screens(&panel)["settings"].clone();
        assert_eq!(settings["png"]["background"], "#204060");
        assert_eq!(settings["jpg"], jpg, "the format that shows now keeps its settings");

        show_settings(&mut panel, "gif", &[("background", "#804020"), ("matte", "#406080")]);
        let mut expected = fields_of_screens(&panel)["settings"].clone();
        let picker = press_swatch(&mut panel, "Matte:").id;
        answer_picker(&mut panel, picker, Some("#204060"), false);
        assert_eq!(fields_of_screens(&panel)["settings"], expected);

        let picker = press_swatch(&mut panel, "Matte:").id;
        answer_picker(&mut panel, picker, Some("#204060"), true);
        expected["gif"]["matte"] = json!("#204060");
        assert_eq!(fields_of_screens(&panel)["settings"], expected);
    }

    /// The Scale of a format row sets the resolution, so Format Settings has no Resolution row beside it.
    #[test]
    fn format_settings_have_no_resolution_row() {
        let mut panel = export_panel();
        for format in ["png", "jpg", "tiff"] {
            show_settings(&mut panel, format, &[]);
            // The form names a choice row without its label's colon. A custom row's control keeps the colon.
            assert!(panel.shows_role("Anti-aliasing", Role::COMBO_BOX), "{format}: its raster options show");
            for name in ["Resolution:", "Resolution"] {
                assert!(!panel.shows_role(name, Role::COMBO_BOX), "{format}: {name}");
            }
        }
    }

    /// Either word for no color shows as the row's own word for it, without a swatch.
    #[test]
    fn transparent_format_settings_have_no_color_swatches() {
        let mut panel = export_panel();
        for value in ["NoNe", "TrAnSpArEnT"] {
            set(&panel, "settings", json!({"gif": {"background": value, "matte": value}}));
            show_settings(&mut panel, "gif", &[]);
            assert_eq!(panel.value_role("Background Color:", Role::COMBO_BOX).as_deref(), Some("Transparent"), "{value}");
            assert_eq!(panel.value_role("Matte:", Role::COMBO_BOX).as_deref(), Some("None"), "{value}");
            assert!(!panel.shows_role("Background Color:", Role::COLOR_WELL));
            assert!(!panel.shows_role("Matte:", Role::COLOR_WELL));
        }
    }

    #[test]
    fn png_background_in_other_color_forms_opens_the_picker_at_that_color() {
        for background in [json!([1, 0, 0]), json!("#f00")] {
            let mut panel = export_panel();
            set(&panel, "settings", json!({"png": {"background": background}}));
            show_settings(&mut panel, "png", &[]);

            panel.click_role("Interlaced", Role::CHECK_BOX);
            panel.frame();
            let png = fields(&panel)["settings"]["png"].clone();
            assert_eq!((&png["interlaced"], &png["background"]), (&json!(true), &background), "another option's edit keeps the color's form");

            let picker = press_swatch(&mut panel, "Background Color:");
            assert_eq!(picker.fields.unwrap()["color"], "#ff0000");
            assert_eq!(fields_of_screens(&panel)["settings"]["png"]["background"], background);
            answer_picker(&mut panel, picker.id, None, true);
            assert_eq!(fields_of_screens(&panel)["settings"]["png"]["background"], "#ff0000");
        }
    }

    /// The fields of Export for Screens, under a color picker too.
    fn fields_of_screens(panel: &Panel) -> Value {
        let open = crate::tests::picks::open_dialogs(&panel.app());
        let screens = open.into_iter().find(|dialog| dialog.key.as_deref() == Some(super::super::export_for_screens::KIND));
        screens.and_then(|dialog| dialog.fields).expect("Export for Screens is open")
    }

    /// Over a CMYK document, Format Settings draws a background outside the CMYK gamut as picked for a format that
    /// writes RGB, and as it prints for one that writes CMYK. The stored background stays as picked.
    #[test]
    fn format_settings_draw_the_printed_background_of_a_cmyk_format_only() {
        use crate::tests::panel_harness::previews_of;
        use vectorcraft_color::{Color, cms};

        const VIVID: &str = "#0307fa";
        let vivid = Color::from_hex(VIVID).unwrap();
        let assert_printed = |panel: &mut Panel| {
            let profiles = vectorcraft_engine::cmd::colormgmt::doc_cms(&panel.app().session.active().unwrap().doc);
            let picked = [3.0 / 255.0, 7.0 / 255.0, 250.0 / 255.0];
            let ink = profiles.lab_to_cmyk(cms::lab::srgb_to_lab(picked), profiles.settings().intent);
            let bytes = ink.map(|channel| (channel.clamp(0.0, 1.0) * 255.0).round() as u8);
            let [c, m, y, k] = bytes.map(|byte| f32::from(byte) / 255.0);
            let [r, g, b] = profiles.display_rgb(&Color::cmyk(c, m, y, k));
            assert!(panel.shows_role("Background Color:", Role::COLOR_WELL));
            assert_eq!(previews_of(panel, vivid), 0, "CMYK cannot hold the picked color");
            assert_eq!(previews_of(panel, Color::rgb(r, g, b)), 1, "the swatch shows the printed color");
        };
        let mut panel = export_panel();
        show_settings(&mut panel, "tiff", &[("background", VIVID), ("colorModel", "cmyk")]);
        assert_printed(&mut panel);
        assert_eq!(fields(&panel)["settings"]["tiff"]["background"], VIVID);

        panel.app().run("file.documentColorMode", json!({"mode": "cmyk"})).unwrap();
        show_settings(&mut panel, "png", &[("background", VIVID)]);
        assert_eq!(previews_of(&mut panel, vivid), 1, "PNG writes the picked color");
        show_settings(&mut panel, "jpg", &[("background", VIVID), ("colorModel", "cmyk")]);
        assert_printed(&mut panel);
        let picker = press_swatch(&mut panel, "Background Color:");
        assert_eq!(picker.fields.unwrap()["color"], VIVID);
        answer_picker(&mut panel, picker.id, None, false);
        show_settings(&mut panel, "jpg", &[("colorModel", "rgb")]);
        assert_eq!(previews_of(&mut panel, vivid), 1, "an RGB JPEG writes the picked color");
        assert_eq!(fields(&panel)["settings"]["jpg"]["background"], VIVID);
    }

    /// A format row's own color model wins over the shared one, and a format some rows write in RGB is not CMYK.
    #[test]
    fn settings_write_cmyk_when_every_row_of_the_format_does() {
        let check = |shared: Value, rows: Value| {
            let fields = json!({"__settings": "jpg", "settings": {"jpg": shared}, "formats": rows});
            settings_write_cmyk(fields.as_object().unwrap())
        };
        let (cmyk, rgb) = (json!({"colorModel": "CMYK"}), json!({"colorModel": "rgb"}));
        let row = |model: &str| json!({"format": "jpeg", "colorModel": model});
        assert!(check(cmyk.clone(), json!([{"format": "png", "colorModel": "rgb"}])), "no row of the format: the shared model");
        assert!(check(cmyk.clone(), json!([{"format": "jpeg"}])));
        assert!(check(rgb.clone(), json!([row("cmyk")])));
        assert!(!check(cmyk.clone(), json!([row("rgb")])));
        assert!(!check(cmyk.clone(), json!([{"format": "jpeg", "colorModel": null}])), "a null model exports as RGB");
        assert!(!check(cmyk.clone(), json!([row("unknown")])), "an unknown model shows the picked color");
        assert!(!check(cmyk, json!([{"format": "jpeg", "colorModel": 1}])), "a numeric model shows the picked color");
        let png = json!({"__settings": "png", "formats": [{"format": "png", "colorModel": "cmyk"}]});
        assert!(!settings_write_cmyk(png.as_object().unwrap()), "PNG writes RGB");
        assert!(!check(rgb, json!([row("cmyk"), {"format": "jpg"}])), "the rows differ");
        assert!(!check(json!({}), json!([])), "RGB without a color model");
    }

    /// A color picked for a format that has no settings yet starts them.
    #[test]
    fn a_picked_color_starts_the_settings_of_a_format_without_any() {
        let color = Srgba::rgb(1.0, 0.0, 0.0);
        for before in [json!({}), json!({"settings": {"png": null}}), json!({"settings": {"jpg": {"quality": 50}}})] {
            let mut fields = before.as_object().unwrap().clone();
            answer_color(&mut fields, "png", "background", color);
            assert_eq!(fields["settings"]["png"], json!({"background": "#ff0000"}));
            assert_eq!(fields["settings"].get("jpg"), before["settings"].get("jpg"), "another format keeps its settings");
        }
    }

    /// "Formats:" stands on the line of the platform buttons after it.
    #[test]
    fn the_formats_label_is_centered_on_its_buttons() {
        let panel = export_panel();
        let (label, button) = (panel.painted("Formats:")[0], panel.rect_role("iOS", Role::BUTTON));
        assert!((label.center().y - button.center().y).abs() <= 1.5, "the label {label:?}, the button {button:?}");
    }

    #[test]
    fn print_pdf_choice_explains_its_defaults_and_does_not_describe_custom_marks_as_enabled() {
        let mut panel = export_panel();
        let label = "PDF Print (adds printer's marks when chosen)";
        let row = json!({"format": "pdf", "scale": "1x", "suffix": ""});
        set(&panel, "formats", json!([row]));

        panel.click_role("Format", Role::COMBO_BOX);
        assert!(panel.shows_role("PDF", Role::LIST_BOX_OPTION));
        panel.click_role(label, Role::LIST_BOX_OPTION);
        assert_eq!(fields(&panel)["formats"][0]["marks"], print_marks());
        assert_eq!(fields(&panel)["formats"][0]["suffix"], "-print");

        let custom = json!({
            "format": "pdf", "scale": "1x", "suffix": "-custom",
            "marks": {"trim": false, "registration": false, "colorBars": false, "pageInfo": false},
        });
        set(&panel, "formats", json!([custom.clone()]));
        panel.frame();
        assert_eq!(panel.value_role("Format", Role::COMBO_BOX).as_deref(), Some(label));
        assert_eq!(fields(&panel)["formats"][0], custom, "reading the choice leaves all four marks off");
        panel.click_role("Format", Role::COMBO_BOX);
        panel.click_role("PDF", Role::LIST_BOX_OPTION);
        assert_eq!(fields(&panel)["formats"][0], json!({"format": "pdf", "scale": "1x", "suffix": "-custom"}));
    }

    #[test]
    fn asset_export_offers_the_same_explanation_in_its_format_picker() {
        let mut app = crate::testing::windowed(VectorcraftApp::new(vectorcraft_engine::Session::new(), Default::default()));
        app.run("file.new", json!({"width": 200, "height": 200})).unwrap();
        let rect = app.run("shape.rectangle", json!({"x": 10, "y": 10, "width": 30, "height": 20})).unwrap();
        app.run("assets.add", json!({"ids": [rect["id"]]})).unwrap();
        // A populated panel places settings above the footer. The picker reveals the current PDF
        // row on open, where plain PDF and PDF Print are next to each other.
        app.run("assets.settings.set", json!({"formats": [{"format": "pdf", "scale": "1x", "suffix": ""}]})).unwrap();
        let mut panel = Panel::new(app, crate::panels::asset_export::show);
        panel.room(egui::vec2(420.0, 1000.0));
        panel.frame();
        assert_eq!(panel.value_role("Format", Role::COMBO_BOX).as_deref(), Some("PDF"));

        let print = "PDF Print (adds printer's marks when chosen)";
        panel.click_role("Format", Role::COMBO_BOX);
        assert!(panel.shows_role("PDF", Role::LIST_BOX_OPTION), "the format picker opens on the plain PDF row");
        panel.click_role(print, Role::LIST_BOX_OPTION);
        let settings = panel.app().run("document.exportSettings", json!({})).unwrap();
        assert_eq!(settings["settings"]["formats"][0]["marks"], print_marks());
    }

    #[test]
    fn cancelled_format_choices_preserve_the_complete_row_and_preset() {
        for row in [
            json!({"format": "pdf", "marks": print_marks(), "scale": "1x", "suffix": "-print"}),
            json!({"format": "jpg", "quality": 100, "scale": "1x", "suffix": ""}),
        ] {
            let mut panel = export_panel();
            set(&panel, "formats", json!([row]));
            set(&panel, "preset", json!("mobile"));
            let before = fields(&panel);
            let document = panel.app().session.active().unwrap().doc.clone();
            let undo = panel.app().session.active().unwrap().history.undo.len();
            panel.click_role("Format", Role::COMBO_BOX);
            panel.key(Key::ArrowDown, Modifiers::NONE);
            panel.key(Key::Escape, Modifiers::NONE);
            assert_eq!(fields(&panel), before, "Escape retains quality, marks, suffix and the applied platform preset");
            panel.click_role("Format", Role::COMBO_BOX);
            panel.key(Key::ArrowDown, Modifiers::NONE);
            panel.key(Key::Enter, Modifiers::NONE);
            let after = fields(&panel);
            assert_eq!(after["preset"], "");
            assert_eq!(after["formats"][0]["suffix"], before["formats"][0]["suffix"]);
            if before["formats"][0]["format"] == "pdf" {
                assert_eq!(after["formats"][0]["format"], "eps");
                assert!(after["formats"][0].get("marks").is_none());
            } else {
                assert_eq!(after["formats"][0]["format"], "jpg");
                assert_eq!(after["formats"][0]["quality"], 80);
            }
            assert_eq!(panel.app().session.active().unwrap().doc, document);
            assert_eq!(panel.app().session.active().unwrap().history.undo.len(), undo);
        }
    }

    #[test]
    fn cancelled_scale_suffix_and_preset_name_typing_keep_the_opening_values() {
        for (label, role, key, typed) in [
            ("Scale", Role::COMBO_BOX, "scale", "2x"),
            ("Suffix", Role::TEXT_INPUT, "suffix", "-new"),
            ("Name:", Role::TEXT_INPUT, "__savePreset", "Changed"),
        ] {
            let mut panel = export_panel();
            set(&panel, "formats", json!([{"format": "png", "scale": "1x", "suffix": ""}]));
            set(&panel, "preset", json!("mobile"));
            if key == "__savePreset" {
                set(&panel, key, json!("Original"));
            }
            let before = fields(&panel);
            panel.click_role(label, role);
            panel.key(Key::A, Modifiers::COMMAND);
            panel.type_text(typed);
            panel.key(Key::Escape, Modifiers::NONE);
            if key == "scale" {
                assert_eq!(fields(&panel), before, "Escape discards the Scale choice and its side effects");
            } else {
                assert!(fields(&panel).is_null(), "Escape from {label} cancels the current export dialog");
                panel.app().run("file.exportForScreens", json!({})).unwrap();
                panel.frame();
                set(&panel, "formats", before["formats"].clone());
                set(&panel, "preset", before["preset"].clone());
                if key == "__savePreset" {
                    set(&panel, key, before[key].clone());
                }
            }
            assert!(panel.app().session.prefs.screen_export_presets.is_empty(), "Escape never saves a preset");
            panel.click_role(label, role);
            panel.key(Key::A, Modifiers::COMMAND);
            panel.type_text(typed);
            panel.key(Key::Tab, Modifiers::NONE);
            let after = fields(&panel);
            if key == "__savePreset" {
                assert_eq!(after[key], typed);
            } else {
                assert_eq!(after["formats"][0][key], typed);
                assert_eq!(after["preset"], "");
                if key == "scale" {
                    assert_eq!(after["formats"][0]["suffix"], "@2x");
                }
            }
        }
    }

    #[test]
    fn cancelled_settings_format_and_pdf_preset_choices_keep_all_options() {
        for pdf in [false, true] {
            let mut panel = export_panel();
            let presets = fileio::pdf::presets(&panel.app().session);
            assert!(presets.len() > 1);
            set(&panel, "settings", json!({"png": {"dpi": 144}, "pdf": {"preset": presets[0]}}));
            set(&panel, "__settings", json!(if pdf { "pdf" } else { "png" }));
            let before = fields(&panel);
            let label = if pdf { "PDF Preset:" } else { "Format:" };
            panel.click_role(label, Role::COMBO_BOX);
            panel.key(Key::ArrowDown, Modifiers::NONE);
            panel.key(Key::Escape, Modifiers::NONE);
            assert_eq!(fields(&panel), before);
            panel.click_role(label, Role::COMBO_BOX);
            panel.key(Key::ArrowDown, Modifiers::NONE);
            panel.key(Key::Enter, Modifiers::NONE);
            let after = fields(&panel);
            if pdf {
                assert_eq!(after["settings"]["pdf"]["preset"], presets[1]);
                assert_eq!(after["__settings"], "pdf");
            } else {
                assert_eq!(after["__settings"], "png8");
                assert_eq!(after["settings"], before["settings"]);
            }
        }
    }

    #[test]
    fn a_new_preset_name_can_be_saved_by_a_direct_click_without_tab() {
        let mut panel = export_panel();
        set(&panel, "__savePreset", json!(""));
        panel.click_role("Name:", Role::TEXT_INPUT);
        panel.type_text("Fleet");
        assert!(panel.enabled("Save"), "typing a name enables Save before the field loses focus");
        panel.click("Save");
        panel.frame();
        assert!(fields(&panel).get("__savePreset").is_none());
        assert_eq!(fields(&panel)["exportPreset"], "Fleet");
        let formats = fields(&panel)["formats"].clone();
        let app = panel.app();
        let saved = app.session.prefs.screen_export_presets.iter().find(|p| p.name == "Fleet").expect("Save uses the name just typed");
        assert_eq!(saved.settings["formats"], formats);
    }

    #[test]
    fn the_browser_preset_picker_routes_by_content_without_opening_drawings() {
        let mut app = VectorcraftApp::new(vectorcraft_engine::Session::new(), Default::default());
        app.services.download = Some(Box::new(|_, _| Ok(())));
        app.run("file.new", json!({"width": 200, "height": 200})).unwrap();
        app.run("document.exportPresets.save", json!({"name": "Fleet", "settings": {"formats": [{"format": "png"}]}})).unwrap();
        let export = app.run("document.exportPresets.export", json!({"names": ["Fleet"]})).unwrap();
        let bytes = export["data"].as_str().unwrap().as_bytes();
        app.run("document.exportPresets.delete", json!({"name": "Fleet"})).unwrap();
        let document = app.session.active().unwrap().uid;
        let picker = crate::tests::picks::scripted(&mut app);
        let ctx = app.ui_ctx.clone().unwrap();
        let picked = |app: &mut VectorcraftApp, name: &str, bytes: &[u8]| {
            let answer = Rc::new(Cell::new(None));
            let report = Rc::clone(&answer);
            import_presets(app, move |_, result| report.set(Some(result)));
            picker.answer_contents(&[(name, bytes)]);
            crate::tests::picks::poll(app, &ctx);
            answer.take().unwrap()
        };

        let svg = br#"<svg xmlns="http://www.w3.org/2000/svg" width="30" height="20"><rect width="10" height="10"/></svg>"#;
        let error = picked(&mut app, "drawing.svg", svg);
        assert_eq!(app.session.documents().len(), 1, "Import Preset must not open a drawing");
        assert!(error.unwrap_err().contains("not an export presets file"));

        assert_eq!(picked(&mut app, "different-extension.svg", bytes), Ok(vec!["Fleet".to_string()]));
        assert_eq!(app.ui.status, "Imported export presets: Fleet");
        assert_eq!(app.session.active().unwrap().uid, document);
    }

    /// With the framework's comfortable gaps between items on a line and between stacked rows, the options column keeps
    /// the room its rows need: the Save Preset name field stands above the dialog's file count, and a click in it
    /// takes the typed name.
    #[test]
    fn the_preset_name_field_stays_reachable_with_the_comfortable_gaps() {
        crate::theme::with_comfortable_gaps(|| {
            let mut panel = export_panel();
            set(&panel, "__savePreset", json!(""));
            panel.frame();
            let name = panel.rect_role("Name:", Role::TEXT_INPUT);
            let count = panel.rect("Selected: 1, Total number of files to export: 1");
            assert!(name.bottom() <= count.top(), "the name field {name:?} stands above the file count {count:?}");
            panel.click_role("Name:", Role::TEXT_INPUT);
            panel.type_text("Fleet");
            assert!(panel.enabled("Save"), "a click in the name field takes the typed name");
            panel.click("Save");
            panel.frame();
            assert_eq!(fields(&panel)["exportPreset"], "Fleet");
        });
    }
}
