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

use craft::ui::contract::{Bind, Show as _};
use craft::ui::display::{Shade, Text};
use craft::ui::patterns::form_dialogs::{DialogFields, HostedParamDialog, ParamDialog};
use craft::ui::style::TypeRole;
use serde_json::{Map, Value, json};
use vectorcraft_cad::{DxfVersion, Preserve};
use vectorcraft_engine::cmd::fileio;
use vectorcraft_ui_dialogs::drawing_options::{
    DXF_BINARY as BINARY, dxf_defaults, dxf_kinds, dxf_rows as rows, needs_color_note, settle_dxf as settle,
};

use super::export_host::{self, After, Export, Open};
use super::form;
use crate::{VectorcraftApp, io};

pub(super) const KIND: &str = "dxfOptions";

/// Fields that are not remembered between exports (they belong to one export).
const PER_EXPORT: [&str; 9] =
    ["format", "path", "useArtboards", "range", "artboard", "artboards", "selectedOnly", "acknowledgeLoss", io::EXPORT_SELECTION];

/// The options a first DXF Options dialog starts from (the export's defaults).
fn defaults() -> Map<String, Value> {
    let mut m = dxf_defaults(false);
    m.insert("selectedOnly".into(), json!(false));
    m
}

/// Is `format` (an id or extension) DWG?
fn is_dwg(format: Option<&str>) -> bool {
    format.and_then(fileio::format).is_some_and(|f| f.id == "dwg")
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
        fileio::dxf::merge_format_settings(if dwg { "dwg" } else { "dxf" }, &mut fields, o);
    }
    fields.insert("format".into(), json!(if dwg { "dwg" } else { "dxf" }));
    let mut values = form::fields_of(&dxf_kinds(), &fields);
    settle(&mut values);
    let has_selection = app.session.active().is_some_and(|st| !st.selection.is_empty());
    let ctx = app.ui_ctx.clone().unwrap_or_default();
    let dialog = HostedParamDialog::new(&ctx, KIND, values, move |fields| {
        settle(fields);
        let note = needs_color_note(fields);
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
