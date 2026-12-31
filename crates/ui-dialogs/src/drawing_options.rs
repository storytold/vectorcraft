//! The option rows of CAD drawings (DXF and DWG) and of HP-GL plots, with the options they start
//! from: DXF Options, DWG Options and HP-GL Options draw them, and so do the Format Settings of
//! Export for Screens. The fields are the options of `document.exportDxf` and `document.export
//! {format: hpgl}`.

use craft::ui::contract::{Bind, Entry, Show as _, ShowContainer as _};
use craft::ui::dialog::FieldRefusal;
use craft::ui::display::Text;
use craft::ui::layout_components::Row;
use craft::ui::patterns::form_dialogs::{DialogFields, FieldValue, Param, ParamKind};
use craft::ui::pickers::Select;
use craft::ui::text::NumberField;
use serde_json::{Map, Value, json};
use vectorcraft_cad::hpgl::write::{DEFAULT_TOLERANCE, TOLERANCE_RANGE};
use vectorcraft_cad::hpgl::{Origin, Version};
use vectorcraft_cad::{ColorDepth, DxfPreset, DxfVersion, Preserve, RasterFormat};
use vectorcraft_doc::Unit;
use vectorcraft_engine::cmd::fileio;
use vectorcraft_engine::cmd::fileio::dxf::preset_options;

use super::form;
use super::set_rules::set_number_in;

/// The preset field of a drawing (the `dxfPreset` param).
pub(crate) const DXF_PRESET: &str = "dxfPreset";

/// The Binary DXF field (the `binary` param), which DWG Options leave out.
pub const DXF_BINARY: &str = "binary";

/// The Origin menu's names of a plot, in [`Origin::ALL`] order.
const ORIGIN_NAMES: [&str; 2] = ["Bottom Left", "Center"];

/// A choice row over `rows` (id, label).
pub fn choice_param(key: &str, label: &'static str, rows: impl IntoIterator<Item = (&'static str, &'static str)>) -> Param {
    let options = rows.into_iter().map(|(id, name)| (id.to_string(), tl!(name).into())).collect();
    Param::new(key, label, ParamKind::choice(options, None))
}

/// A radio row over `rows` (id, label).
fn radio_param(key: &str, label: &'static str, rows: impl IntoIterator<Item = (&'static str, &'static str)>) -> Param {
    let options = rows.into_iter().map(|(id, name)| (id.to_string(), tl!(name).into())).collect();
    Param::new(key, label, ParamKind::radio(options, None))
}

/// A check box row.
pub fn check_param(key: &str, label: &'static str) -> Param {
    Param::new(key, label, ParamKind::bool(false))
}

/// The options a drawing starts from (the export's defaults), without Binary DXF for a DWG file
/// (`dwg`), which has no ASCII form to choose.
pub fn dxf_defaults(dwg: bool) -> Map<String, Value> {
    let mut m = preset_options(DxfPreset::Custom);
    m.insert(DXF_PRESET.into(), json!(DxfPreset::Custom.id()));
    m.insert("groupBlocks".into(), json!(DxfPreset::Custom.options().group_blocks));
    if !dwg {
        m.insert(DXF_BINARY.into(), json!(DxfPreset::Custom.options().binary));
    }
    m
}

/// The rows of a drawing as far as their kinds go, for reading values to and from JSON.
pub fn dxf_kinds() -> Vec<Param> {
    dxf_rows(false, false, false, false)
}

/// Gives `fields` the fields the current preset sets and the others have lost (a change of the preset row removes
/// them), then shows the preset the fields match: CNC / CAM while every field it sets is as it sets it, else Custom.
/// An unknown preset stays as it is, for the export to refuse.
pub fn settle_dxf(fields: &mut DialogFields) {
    let Some(preset) = fields.text(DXF_PRESET).and_then(DxfPreset::from_id) else { return };
    for (key, value) in form::fields_of(&dxf_kinds(), &preset_options(preset)).iter() {
        if !fields.contains(key) {
            fields.set(key, value.clone());
        }
    }
    let shown = fileio::dxf::options(&Value::Object(form::json_of(&dxf_kinds(), fields))).map_or(DxfPreset::Custom, |o| DxfPreset::of(&o));
    fields.set(DXF_PRESET, shown.id());
}

/// Do `fields` ask for true colors in a drawing version that has none?
pub fn needs_color_note(fields: &DialogFields) -> bool {
    fields.text("colors").and_then(ColorDepth::from_id) == Some(ColorDepth::True)
        && fields.text("version").and_then(DxfVersion::from_id).unwrap_or_default() < DxfVersion::R2004
}

/// The rows of a drawing. An export of chosen objects (`selection`) leaves Export Selected Art Only out, as it writes
/// those objects alone; without a selection that row is off. `note` shows the true-color note; `dwg` offers the
/// versions a DWG file is written as and leaves Binary DXF out.
pub fn dxf_rows(selection: bool, has_selection: bool, note: bool, dwg: bool) -> Vec<Param> {
    let keys: Vec<String> = preset_options(DxfPreset::Custom).keys().cloned().collect();
    let versions = DxfVersion::ALL.iter().filter(|v| !dwg || vectorcraft_cad::dwg::writes(**v));
    let mut rows = vec![
        choice_param(DXF_PRESET, tl!("Preset:"), DxfPreset::ALL.iter().map(|p| (p.id(), p.label()))).resets(keys),
        choice_param("version", tl!("Version:"), versions.map(|v| (v.id(), v.label()))),
        scale_param(),
        check_param("scaleLineweights", tl!("Scale Lineweights")),
        choice_param("colors", tl!("Number of Colors:"), ColorDepth::ALL.iter().map(|c| (c.id(), c.label()))),
    ];
    if !dwg {
        // Under Version.
        rows.insert(2, check_param(DXF_BINARY, tl!("Binary DXF")));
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
pub fn scale_units() -> impl Iterator<Item = Unit> {
    Unit::ALL.into_iter().filter(|unit| *unit != Unit::FeetInches)
}

/// Reads a unit by any spelling of a unit in the Scale menu.
pub fn read_scale_unit(value: &Value) -> Option<Unit> {
    value.as_str().and_then(Unit::named).filter(|unit| scale_units().any(|listed| listed == *unit))
}

/// The scales the Scale row takes, as (smallest, largest).
pub fn scale_range() -> (f64, f64) {
    (*vectorcraft_cad::SCALE_RANGE.start(), *vectorcraft_cad::SCALE_RANGE.end())
}

/// Scale: 1 [unit] = [scale] Units (the `unit` and `scale` fields). A field that is absent or `null` shows its
/// default. One of another type shows blank and keeps its value until its own control or the
/// preset is changed, for the export to refuse.
fn scale_param() -> Param {
    Param::custom("scale", tl!("Scale:"), |ui, fields, _| {
        let units: Vec<Entry<String>> = scale_units().map(|u| Entry::new(u.label().to_string(), tl!(u.label()))).collect();
        let is_unset = |key: &str| fields.get(key).is_none_or(|value| *value == FieldValue::Json(Value::Null));
        let default_unit = if is_unset("unit") { Unit::Millimeters.label() } else { "" };
        let shown_unit = fields.text("unit").unwrap_or(default_unit).to_string();
        let shown_scale = if is_unset("scale") { Some(1.0) } else { fields.number("scale") };
        let (mut unit, mut scale) = (shown_unit.clone(), shown_scale);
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
        if unit != shown_unit || !fields.contains("unit") {
            fields.set("unit", unit);
        }
        if scale != shown_scale || !fields.contains("scale") {
            fields.set("scale", scale.unwrap_or(1.0));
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
    })
}

/// The options a plot starts from (the export's defaults), without the pens: one pen per color.
pub fn hpgl_defaults() -> Map<String, Value> {
    let mut m = Map::new();
    for (k, v) in [
        ("hpglVersion", json!(Version::default().id())),
        ("curveTolerance", json!(DEFAULT_TOLERANCE)),
        ("origin", json!(Origin::default().id())),
        ("sortPaths", json!(false)),
        ("insideFirst", json!(false)),
    ] {
        m.insert(k.into(), v);
    }
    m
}

/// The rows of a plot, without the pens: HP-GL Options adds them, as their table starts from the document's colors.
pub fn hpgl_rows() -> Vec<Param> {
    vec![
        choice_param("hpglVersion", tl!("Version:"), Version::ALL.iter().map(|v| (v.id(), v.label()))),
        Param::number("curveTolerance", tl!("Curve Tolerance:"), DEFAULT_TOLERANCE, 0.1, 2)
            .bounds(Some(*TOLERANCE_RANGE.start()), Some(*TOLERANCE_RANGE.end())),
        choice_param("origin", tl!("Origin:"), Origin::ALL.iter().map(|o| o.id()).zip(ORIGIN_NAMES)),
        check_param("sortPaths", tl!("Draw the Nearest Path Next")),
        check_param("insideFirst", tl!("Draw Inner Paths First")),
    ]
}
