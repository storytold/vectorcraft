//! DXF Options (Export As → DXF): a preset (Custom, or CNC / CAM, which sets the options below for
//! cutting software and shows Custom again once one is changed), version, scale (1 unit of the
//! art = N drawing units) and lineweights, number of colours, the format of placed images and
//! Include Placed Images, Preserve Appearance or Maximize Editability, and Export Selected Art
//! Only, Alter Paths for Appearance, Outline Text, Include Fill Hatches, and Always Export Group as
//! Block Reference and Binary DXF (neither set by a preset). DWG Options (Export As → DWG) is the same
//! dialog for a DWG file of the same drawing, offering the versions from 2000 and without Binary DXF.
//!
//! Fields: `document.export` params (`format: dxf|dwg`, `path?`, the artboard choice) and the DXF
//! options of `document.exportDxf`. OK remembers the options for next time (DXF and DWG share them)
//! and writes the file (asking where when there is no path); bad options keep the dialog open.

use craft::ui::contract::{Bind, Entry, Show as _, ShowContainer as _};
use craft::ui::dialog::FieldRefusal;
use craft::ui::display::{Shade, Text};
use craft::ui::layout_components::Row;
use craft::ui::patterns::form_dialogs::{DialogFields, FieldValue, HostedParamDialog, Param, ParamDialog, ParamKind};
use craft::ui::pickers::Select;
use craft::ui::style::TypeRole;
use craft::ui::text::NumberField;
use serde_json::{Map, Value, json};
use vectorcraft_cad::{ColorDepth, DxfPreset, DxfVersion, Preserve, RasterFormat};
use vectorcraft_doc::Unit;
use vectorcraft_engine::cmd::fileio;

use super::export_host::{self, After, Export, Open};
use super::form;
use super::set_rules::set_number_in;
use crate::{VectorcraftApp, io};

pub(super) const KIND: &str = "dxfOptions";

/// Fields that are not remembered between exports (they belong to one export).
const PER_EXPORT: [&str; 8] = ["format", "path", "useArtboards", "range", "artboard", "artboards", "selectedOnly", io::EXPORT_SELECTION];

/// The preset field (the `dxfPreset` param).
const PRESET: &str = "dxfPreset";

/// The Binary DXF field (the `binary` param), which DWG Options leave out.
const BINARY: &str = "binary";

/// The options a first DXF Options dialog starts from (the export's defaults).
fn defaults() -> Map<String, Value> {
    let mut m = preset_fields(DxfPreset::Custom);
    m.insert(PRESET.into(), json!(DxfPreset::Custom.id()));
    m.insert("selectedOnly".into(), json!(false));
    m.insert("groupBlocks".into(), json!(DxfPreset::Custom.options().group_blocks));
    m.insert(BINARY.into(), json!(DxfPreset::Custom.options().binary));
    m
}

/// The fields `preset` sets (Custom: the export's defaults).
fn preset_fields(preset: DxfPreset) -> Map<String, Value> {
    let o = preset.options();
    let mut m = Map::new();
    for (k, v) in [
        ("version", json!(o.version.id())),
        ("unit", json!(o.unit.label())),
        ("scale", json!(o.scale)),
        ("scaleLineweights", json!(o.scale_lineweights)),
        ("colors", json!(o.colors.id())),
        ("rasterFormat", json!(o.raster.id())),
        ("includeImages", json!(o.include_images)),
        ("includeHatches", json!(o.include_hatches)),
        ("preserve", json!(o.preserve.id())),
        ("alterPaths", json!(o.alter_paths)),
        ("outlineText", json!(o.outline_text)),
    ] {
        m.insert(k.into(), v);
    }
    m
}

/// `map` as the dialog's values.
fn dialog_fields(map: &Map<String, Value>) -> DialogFields {
    form::fields_of(&kinds(), map)
}

/// The rows as far as their kinds go, for reading values to and from JSON.
fn kinds() -> Vec<Param> {
    rows(false, false, false, false)
}

/// Is `format` (an id or extension) DWG?
fn is_dwg(format: Option<&str>) -> bool {
    format.and_then(fileio::format).is_some_and(|f| f.id == "dwg")
}

/// Gives the dialog the fields the current preset sets and the others have lost (a change of the preset row removes
/// them), then shows the preset the fields match: CNC / CAM while every field it sets is as it sets it, else Custom.
/// An unknown preset stays as it is, for OK to refuse.
fn settle(fields: &mut DialogFields) {
    let Some(preset) = fields.text(PRESET).and_then(DxfPreset::from_id) else { return };
    for (key, value) in dialog_fields(&preset_fields(preset)).iter() {
        if !fields.contains(key) {
            fields.set(key, value.clone());
        }
    }
    let shown = fileio::dxf::options(&Value::Object(form::json_of(&kinds(), fields))).map_or(DxfPreset::Custom, |o| DxfPreset::of(&o));
    fields.set(PRESET, shown.id());
}

/// A choice row over `rows` (id, label).
pub(super) fn choice_param(key: &str, label: &'static str, rows: impl IntoIterator<Item = (&'static str, &'static str)>) -> Param {
    let options = rows.into_iter().map(|(id, name)| (id.to_string(), tl!(name).into())).collect();
    Param::new(key, label, ParamKind::choice(options, None))
}

/// A radio row over `rows` (id, label).
pub(super) fn radio_param(key: &str, label: &'static str, rows: impl IntoIterator<Item = (&'static str, &'static str)>) -> Param {
    let options = rows.into_iter().map(|(id, name)| (id.to_string(), tl!(name).into())).collect();
    Param::new(key, label, ParamKind::radio(options, None))
}

/// A check box row.
pub(super) fn check_param(key: &str, label: &'static str) -> Param {
    Param::new(key, label, ParamKind::bool(false))
}

/// The rows. Export Selection leaves Export Selected Art Only out, as it writes the selected art alone;
/// without a selection that row is off. `note` shows the true-colour note; `dwg` offers the versions a
/// DWG file is written as and leaves Binary DXF out.
fn rows(selection: bool, has_selection: bool, note: bool, dwg: bool) -> Vec<Param> {
    let keys: Vec<String> = preset_fields(DxfPreset::Custom).keys().cloned().collect();
    let versions = DxfVersion::ALL.iter().filter(|v| !dwg || vectorcraft_cad::dwg::writes(**v));
    let mut rows = vec![
        choice_param(PRESET, tl!("Preset:"), DxfPreset::ALL.iter().map(|p| (p.id(), p.label()))).resets(keys),
        choice_param("version", tl!("Version:"), versions.map(|v| (v.id(), v.label()))),
        scale_param(None),
        check_param("scaleLineweights", tl!("Scale Lineweights")),
        choice_param("colors", tl!("Number of Colors:"), ColorDepth::ALL.iter().map(|c| (c.id(), c.label()))),
    ];
    if !dwg {
        // Under Version.
        rows.insert(2, check_param(BINARY, tl!("Binary DXF")));
    }
    if note {
        rows.push(Param::read_only_text("__colorNote", "", tl!("True colour needs version 2004 or later: the nearest of 256 colours is written.")));
    }
    rows.extend([
        choice_param("rasterFormat", tl!("Raster File Format:"), RasterFormat::ALL.iter().map(|r| (r.id(), r.label()))),
        check_param("includeImages", tl!("Include Placed Images")),
        Param::section(tl!("Export Option")),
        radio_param("preserve", "", Preserve::ALL.iter().map(|p| (p.id(), p.label()))),
    ]);
    if !selection {
        let row = check_param("selectedOnly", tl!("Export Selected Art Only"));
        rows.push(if has_selection { row } else { row.enabled_when_in("selectedOnly", std::iter::empty::<FieldValue>()) });
    }
    rows.extend([
        check_param("alterPaths", tl!("Alter Paths for Appearance")),
        // Preserve Appearance always outlines type.
        check_param("outlineText", tl!("Outline Text")).enabled_when("preserve", FieldValue::Text(Preserve::Editability.id().into())),
        check_param("includeHatches", tl!("Include Fill Hatches")),
        check_param("groupBlocks", tl!("Always Export Group as Block Reference")),
    ]);
    rows
}

/// The units the Scale row's menu lists.
pub(super) fn scale_units() -> impl Iterator<Item = Unit> {
    Unit::ALL.into_iter().filter(|unit| *unit != Unit::FeetInches)
}

/// Reads a unit by any spelling of a unit in the Scale menu.
pub(super) fn read_scale_unit(value: &Value) -> Option<Unit> {
    value.as_str().and_then(Unit::named).filter(|unit| scale_units().any(|listed| listed == *unit))
}

/// The scales the Scale row takes, as (smallest, largest).
pub(crate) fn scale_range() -> (f64, f64) {
    (*vectorcraft_cad::SCALE_RANGE.start(), *vectorcraft_cad::SCALE_RANGE.end())
}

/// Scale: 1 [unit] = [scale] Units (the `unit` and `scale` fields; DXF import reads them too). The row is disabled
/// while the check box `disabled_when` names holds the value it gives.
pub(crate) fn scale_param(disabled_when: Option<(&str, FieldValue)>) -> Param {
    let row = Param::custom("scale", tl!("Scale:"), |ui, fields, _| {
        let units: Vec<Entry<String>> = scale_units().map(|u| Entry::new(u.label().to_string(), tl!(u.label()))).collect();
        let mut unit = fields.text("unit").map_or_else(|| Unit::Millimeters.label().to_string(), str::to_string);
        let mut scale = Some(fields.number("scale").unwrap_or(1.0));
        let (lo, hi) = scale_range();
        let shown = Row::new()
            .show(ui, |ui, _| {
                Text::new("1").show(ui);
                Select::new(tl!("Unit"), Bind::bound(&mut unit), &units).show(ui);
                Text::new("=").show(ui);
                NumberField::new(tl!("Scale"), Bind::bound(&mut scale)).range(lo..=hi).show(ui);
                Text::new(tl!("Units")).show(ui);
            })
            .output;
        let scale = scale.unwrap_or(1.0);
        if fields.text("unit") != Some(unit.as_str()) {
            fields.set("unit", unit);
        }
        if fields.number("scale") != Some(scale) {
            fields.set("scale", scale);
        }
        shown
    })
    .companions(["unit"])
    .on_set(|fields, key, value| match key {
        "scale" => set_number_in(fields, key, &value, scale_range()),
        // The menu holds a unit by its name, which `Unit::named` reads from its other spellings too.
        _ => {
            let unit = read_scale_unit(&value);
            fields.set(key, unit.ok_or_else(|| FieldRefusal::Rejects(&value).message(key))?.label());
            Ok(())
        }
    });
    match disabled_when {
        Some((key, FieldValue::Bool(v))) => row.enabled_when(key, FieldValue::Bool(!v)),
        _ => row,
    }
}

/// Open DXF Options for an export whose params (path, artboard choice, any DXF option) are
/// `params`, over the options used last. A `dxfPreset` in `params` sets its fields under the
/// options `params` gives.
pub fn open(app: &mut VectorcraftApp, params: &Value) {
    open_with(app, params, false);
}

/// [`open`] for Export Selection when `selection` is set: the options then write the selected art alone.
pub fn open_with(app: &mut VectorcraftApp, params: &Value, selection: bool) {
    // Export Selection's flag in `params` says what the options write: it is no option. A flag
    // that is not true or false stays, for the export to refuse.
    let mut params = params.clone();
    let asked = params.get(io::EXPORT_SELECTION).and_then(Value::as_bool);
    if asked.is_some()
        && let Some(o) = params.as_object_mut()
    {
        o.remove(io::EXPORT_SELECTION);
    }
    let selection = selection || asked == Some(true);
    let params = &params;
    let dwg = is_dwg(params.get("format").and_then(Value::as_str));
    let mut fields = defaults();
    if let Some(o) = app.ui.dxf_options.as_object() {
        fields.extend(o.iter().map(|(k, v)| (k.clone(), v.clone())));
    }
    // DWG Options start on the default version when the version used last is one a DWG isn't
    // written as; a version `params` gives is kept, for OK to refuse.
    // `version` may be a number: 2018 and "2018" alike.
    let version = fields.get("version").and_then(|v| DxfVersion::from_id(&v.as_str().map_or_else(|| v.to_string(), str::to_string)));
    if dwg && !version.is_some_and(vectorcraft_cad::dwg::writes) {
        fields.insert("version".into(), json!(DxfVersion::default().id()));
    }
    if dwg {
        // A DWG file has no ASCII or binary form to choose; `params` asking for one is noted by the export.
        fields.remove(BINARY);
    }
    if let Some(o) = params.as_object() {
        if let Some(p) = o.get(PRESET).and_then(Value::as_str).and_then(DxfPreset::from_id) {
            fields.extend(preset_fields(p));
        }
        fields.extend(o.iter().map(|(k, v)| (k.clone(), v.clone())));
    }
    fields.insert("format".into(), json!(if dwg { "dwg" } else { "dxf" }));
    let mut values = dialog_fields(&fields);
    settle(&mut values);
    let has_selection = app.session.active().is_some_and(|st| !st.selection.is_empty());
    let ctx = app.ui_ctx.clone().unwrap_or_default();
    let dialog = HostedParamDialog::new(&ctx, KIND, values, move |fields| {
        settle(fields);
        let note = fields.text("colors").and_then(ColorDepth::from_id) == Some(ColorDepth::True)
            && fields.text("version").and_then(DxfVersion::from_id).unwrap_or_default() < DxfVersion::R2004;
        let heading = if dwg { tl!("DWG Options") } else { tl!("DXF Options") };
        ParamDialog::new(KIND, heading, rows(selection, has_selection, note, dwg)).values(Bind::bound(fields)).ok_label(tl!("Export").into()).below(
            |ui, fields| {
                Text::new(match fields.text("preserve").and_then(Preserve::from_id).unwrap_or_default() {
                    Preserve::Appearance => tl!("Type becomes outlines, and strokes a CAD line can't draw become filled shapes."),
                    Preserve::Editability => tl!("Type stays text, and every stroke is a line with its lineweight and dashes."),
                })
                .role(TypeRole::Caption)
                .shade(Shade::Muted)
                .show(ui);
            },
        )
    });
    export_host::open(app, Export::Dxf, selection, dialog);
}

/// Check the options, remember them, and write the file(s).
pub(super) fn confirm(app: &mut VectorcraftApp, open: &Open, fields: &DialogFields) -> Result<After, String> {
    // A preset or field set since the dialog last drew (the control channel sets fields without
    // drawing) counts as drawn.
    let mut fields = fields.clone();
    settle(&mut fields);
    let format = if is_dwg(fields.text("format")) { "dwg" } else { "dxf" };
    let map = form::json_of(&rows(open.selection, true, false, false), &fields);
    let params = Value::Object(map.clone());
    fileio::dxf::check(&params)?;
    // Nothing selected keeps the dialog open too.
    if let Some(st) = app.session.active() {
        fileio::export_source(st, &params).map_err(|e| e.to_string())?;
    }
    let mut remembered: Map<String, Value> = map.into_iter().filter(|(k, _)| !PER_EXPORT.contains(&k.as_str())).collect();
    if format == "dwg" {
        // DWG Options have no Binary DXF row: the choice made for DXF stays as it was.
        remembered.remove(BINARY);
        remembered.extend(app.ui.dxf_options.get(BINARY).map(|v| (BINARY.to_string(), v.clone())));
    }
    app.ui.dxf_options = Value::Object(remembered);
    let path = fields.text("path").map(str::to_string);
    io::export(app, Some(format), path, &super::export_as::exported(open.selection, params)).map(|_| None)
}
