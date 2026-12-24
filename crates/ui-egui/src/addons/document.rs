//! Document Tools in the interface: its submenu (Object › Plug-ins › Document Tools), which runs
//! Save a Timestamped Copy, New Symbols from Layers and Convert Layers to Symbols (the same, with
//! each layer's art replaced by an instance). Save a Timestamped Copy of a document never saved
//! asks for the folder to put it in ([`save_copy`]). Export All Open Documents as PDF or SVG asks
//! for the folder the copies go in ([`export_all`], #4920). Batch Trace Folder asks for the folder of
//! images and then the folder the results go in ([`batch_trace`], #4921). Flood Fill Artboards…
//! opens a dialog ([`open_flood_fill`]) that previews on the canvas and runs
//! `addon.document.floodFillArtboards` on OK.

use craft::host::{PickRequest, Picked};
use craft::menu::Node;
use craft::ui::contract::Bind;
use craft::ui::patterns::form_dialogs::{DialogFields, FieldValue, Param, ParamDialog, ParamKind};
use serde_json::{Value, json};

use super::dialogs::Spec;
use crate::VectorcraftApp;
use crate::file_asks::{Owner, ask};
use crate::menus::{Sep, c, cp};

/// Save a Timestamped Copy.
pub const SAVE_COPY: &str = "addon.document.saveTimestampedCopy";
/// Export All Open Documents.
pub const EXPORT_ALL: &str = "addon.document.exportAllOpen";
/// Batch Trace Folder.
pub const BATCH_TRACE: &str = "addon.document.batchTraceFolder";
/// New Symbols from Layers (Convert Layers to Symbols: with their art replaced by instances).
const SYMBOLS: &str = "addon.document.symbolsFromLayers";
/// Flood Fill Artboards.
pub const FLOOD_FILL: &str = "addon.document.floodFillArtboards";
/// The layer Flood Fill Artboards puts its rectangles on unless another is named.
const FLOOD_LAYER: &str = "Flood Fill";
/// The color the Flood Fill Artboards dialog opens with when the current fill is not a solid color.
const GRAY: [f32; 3] = [0.5, 0.5, 0.5];

static FLOOD_SPEC: Spec = Spec { command: FLOOD_FILL, params: flood_params, found: None, pin_opening_artboard: false };

/// Object › Plug-ins › Document Tools.
pub fn menu() -> Vec<Node> {
    vec![
        cp("Save a Timestamped Copy", SAVE_COPY, json!({})),
        cp("Export All Open Documents as PDF", EXPORT_ALL, json!({ "format": "pdf" })),
        cp("Export All Open Documents as SVG", EXPORT_ALL, json!({ "format": "svg" })),
        cp("Batch Trace Folder", BATCH_TRACE, json!({})),
        Sep,
        cp("New Symbols from Layers", SYMBOLS, json!({})),
        cp("Convert Layers to Symbols", SYMBOLS, json!({ "replace": true })),
        Sep,
        c("Flood Fill Artboards…", FLOOD_FILL),
    ]
}

/// The rows of the Flood Fill Artboards dialog.
fn flood_rows() -> Vec<Param> {
    vec![
        Param::new(
            "artboards",
            tl!("Artboards:"),
            ParamKind::choice(
                vec![("active".into(), tl!("Active Artboard").into()), ("all".into(), tl!("All Artboards").into())],
                Some("active".into()),
            ),
        ),
        Param::new(
            "fill",
            tl!("Fill:"),
            ParamKind::choice(vec![("current".into(), tl!("Current Fill").into()), ("color".into(), tl!("Color").into())], Some("current".into())),
        ),
        Param::new("color", tl!("Color:"), ParamKind::color(Some(GRAY))).enabled_when("fill", "color"),
        Param::new("layer", tl!("Layer:"), ParamKind::text(FLOOD_LAYER)),
    ]
}

/// The working-RGB components `[r, g, b]` of the dialog's display sRGB color, as the engine reads a
/// color array.
fn working_rgb(srgb: [f32; 3]) -> Value {
    let [r, g, b] = vectorcraft_color::cms::active().srgb_to_rgb(srgb.map(|v| v.clamp(0.0, 1.0)));
    json!([r, g, b])
}

/// Flood Fill Artboards' params from the dialog: every artboard or the one the dialog opened on (`board`, kept
/// out of sight), the color only when Color is picked (in the document's working RGB), and the layer named.
fn flood_params(fields: &DialogFields) -> Value {
    let mut p = match fields.text("artboards") {
        Some("all") => json!({ "all": true }),
        _ => json!({ "activeArtboard": fields.int("board").unwrap_or(0) }),
    };
    if fields.text("fill") == Some("color") {
        let picked = fields.color("color").unwrap_or(GRAY);
        // The opening fill, while its shown color is unchanged, keeps its own working components, also
        // those outside the displayable sRGB range, and stays RGB in a CMYK document.
        let start = (fields.color("startShown") == Some(picked))
            .then(|| fields.text("startColor").and_then(|t| serde_json::from_str::<Value>(t).ok()))
            .flatten();
        match start {
            Some(start) => {
                p["color"] = start;
                p["keepModel"] = json!(true);
            }
            None => p["color"] = working_rgb(picked),
        }
    }
    p["layer"] = json!(fields.text("layer").unwrap_or(FLOOD_LAYER));
    p
}

/// Opens Flood Fill Artboards' dialog on the active artboard and the current fill, or, when there is no fill, on
/// Color with gray.
pub(crate) fn open_flood_fill(app: &mut VectorcraftApp) -> Result<Value, String> {
    let command = vectorcraft_engine::find_command(FLOOD_FILL).ok_or_else(|| format!("unknown command {FLOOD_FILL}"))?;
    (command.enabled)(&app.session)?;
    // A reopened dialog reads the fill after the open dialog's preview is rolled back, not the previewed fill.
    super::dialogs::close_open(app);
    let board = app.view().map_or(0, |v| v.artboard);
    let fill = &app.session.paint.fill;
    let no_current_fill = fill.is_none();
    let color = fill.color().map_or(GRAY, |c| c.to_rgb().map(|v| v.clamp(0.0, 1.0)));
    // An RGB opening fill's working components, unclamped, sent when Color keeps the shown color.
    let start_color = fill
        .color()
        .and_then(|c| match c {
            vectorcraft_color::Color::Rgb { r, g, b } => Some([r, g, b]),
            _ => None,
        })
        .filter(|rgb| rgb.iter().all(|v| v.is_finite()))
        .map_or_else(String::new, |rgb| json!(rgb).to_string());
    let fields = DialogFields::from_pairs([
        ("artboards", FieldValue::Text("active".into())),
        ("fill", FieldValue::Text(if fill.is_none() { "color" } else { "current" }.into())),
        ("color", FieldValue::Color(color)),
        ("layer", FieldValue::Text(FLOOD_LAYER.into())),
        ("board", FieldValue::Int(board as i64)),
        ("startShown", FieldValue::Color(color)),
        ("startColor", FieldValue::Text(start_color)),
    ]);
    let mut layer_clips = std::collections::HashMap::new();
    if let Ok(st) = app.session.doc() {
        for layer in st.doc.layers.iter().filter(|layer| layer.is_layer()) {
            if let Some(name) = &layer.name {
                layer_clips.entry(name.clone()).or_insert_with(|| layer.clips());
            }
        }
    }
    super::dialogs::open(app, &FLOOD_SPEC, fields, move |fields| {
        let name = fields.text("layer").unwrap_or_default().trim();
        let reason = if name.is_empty() {
            Some(tl!("Name the layer."))
        } else if name.chars().count() > 255 {
            Some(tl!("Use at most 255 characters for the layer name."))
        } else if layer_clips.get(name) == Some(&true) {
            Some(tl!("The layer holds a clipping mask."))
        } else if no_current_fill && fields.text("fill") == Some("current") {
            Some(tl!("There is no current fill."))
        } else {
            None
        };
        ParamDialog::new(FLOOD_FILL, tl!("Flood Fill Artboards"), flood_rows())
            .ok_enabled(reason.is_none())
            .ok_reason(reason.unwrap_or_default().into())
            .values(Bind::bound(fields))
            .previews(true)
    })
}

/// The params as an object, with the picked folder under `key`.
fn with_folder(p: &Value, key: &str, picked: &Picked) -> Result<Value, String> {
    let folder = picked.first_path().ok_or("no folder picked")?;
    let mut p = if p.is_object() { p.clone() } else { json!({}) };
    p[key] = json!(folder.to_string_lossy());
    Ok(p)
}

/// Save a Timestamped Copy with params `p`: a document never saved, given no `folder`, goes in the
/// folder picked; the command then returns `{"pending": "fileDialog"}` and a declined or unavailable
/// picker runs nothing. The status bar says where the copy went.
pub(crate) fn save_copy(app: &mut VectorcraftApp, p: &Value) -> Result<Value, String> {
    if p.get("folder").is_none() && app.session.active().is_some_and(|st| st.path.is_none()) {
        let p = p.clone();
        return Ok(ask(app, PickRequest::folder("document"), Owner::Document, move |app, picked| {
            finish_save_copy(app, &with_folder(&p, "folder", &picked)?)
        }));
    }
    finish_save_copy(app, p)
}

fn finish_save_copy(app: &mut VectorcraftApp, p: &Value) -> Result<Value, String> {
    let r = app.session.execute(SAVE_COPY, p).map_err(|e| e.to_string())?;
    crate::io::report_saved(app, r["path"].as_str().unwrap_or_default(), &r);
    Ok(r)
}

/// Export All Open Documents with params `p`: without a `folder`, the copies go in the folder
/// picked; the command then returns `{"pending": "fileDialog"}` and a declined or unavailable
/// picker runs nothing. The status bar says how many were written and names the first that failed.
pub(crate) fn export_all(app: &mut VectorcraftApp, p: &Value) -> Result<Value, String> {
    if p.get("folder").is_none() {
        let p = p.clone();
        return Ok(ask(app, PickRequest::folder("document"), Owner::Free, move |app, picked| {
            finish_export_all(app, &with_folder(&p, "folder", &picked)?)
        }));
    }
    finish_export_all(app, p)
}

fn finish_export_all(app: &mut VectorcraftApp, p: &Value) -> Result<Value, String> {
    let r = app.session.execute(EXPORT_ALL, p).map_err(|e| e.to_string())?;
    let written = r["files"].as_array().map_or(0, Vec::len);
    let failed = r["failed"].as_array().cloned().unwrap_or_default();
    let status = match failed.first() {
        Some(f) => {
            let args = [("title", f["title"].as_str().unwrap_or_default()), ("error", f["error"].as_str().unwrap_or_default())];
            let (one, other) = ("Exported {n} document; {title} wasn't written: {error}", "Exported {n} documents; {title} wasn't written: {error}");
            crate::i18n::msg_n(written as u64, one, other, &args)
        }
        None => crate::i18n::msg_n(written as u64, "Exported {n} document", "Exported {n} documents", &[]),
    };
    app.status(status);
    Ok(r)
}

/// Batch Trace Folder with params `p`: the folder of images and then the folder the results go in
/// are asked for, one after the other, when not given; the command returns
/// `{"pending": "fileDialog"}` meanwhile and a declined or unavailable picker runs nothing. The
/// status bar says how many images were traced and how many couldn't be.
pub(crate) fn batch_trace(app: &mut VectorcraftApp, p: &Value) -> Result<Value, String> {
    batch_trace_from(app, p, &["folder", "destinationFolder"])
}

/// Asks for the first of `missing` the params lack, then continues with the rest; runs the trace when
/// every folder is known.
fn batch_trace_from(app: &mut VectorcraftApp, p: &Value, keys: &'static [&'static str]) -> Result<Value, String> {
    let Some((&key, rest)) = keys.iter().position(|k| p.get(*k).is_none()).and_then(|i| keys.get(i..)).and_then(<[_]>::split_first) else {
        return finish_batch_trace(app, p);
    };
    let p = p.clone();
    Ok(ask(app, PickRequest::folder("document"), Owner::Free, move |app, picked| batch_trace_from(app, &with_folder(&p, key, &picked)?, rest)))
}

fn finish_batch_trace(app: &mut VectorcraftApp, p: &Value) -> Result<Value, String> {
    let r = app.session.execute(BATCH_TRACE, p).map_err(|e| e.to_string())?;
    let traced = r["traced"].as_array().map_or(0, Vec::len) as u64;
    let failed = r["failed"].as_array().map_or(0, Vec::len) as u64;
    // One count per message: a count inside another counted message would read as the wrong
    // template when the status is translated.
    let status = if failed == 0 {
        crate::i18n::msg_n(traced, "Traced {n} image", "Traced {n} images", &[])
    } else if traced == 0 {
        crate::i18n::msg_n(failed, "{n} image couldn't be traced", "{n} images couldn't be traced", &[])
    } else {
        let failed = failed.to_string();
        crate::i18n::msg_n(traced, "Traced {n} image; not traced: {failed}", "Traced {n} images; not traced: {failed}", &[("failed", &failed)])
    };
    app.status(status);
    Ok(r)
}

#[cfg(test)]
mod tests;
