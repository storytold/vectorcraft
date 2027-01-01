//! The raster export options: PNG Options (resolution, background, anti-aliasing, interlaced),
//! JPEG Options (no transparency; colour model, quality 0–10, method and scans, profile, image
//! map), WebP Options (lossless, or lossy at a quality 0–100, and the profile), JPEG XL Options (always lossless), and PNG-8 and GIF Options (the palette: colour reduction, colours, dither,
//! transparency and its dither, matte), TIFF, BMP and Targa Options ([`super::tiff_bmp_tga`]) and PSD Options
//! ([`super::psd_options`]). Fields
//! are `document.export` params (format, path, artboard choice…); `__`-prefixed ones are the
//! dialog's.

use craft::ui::contract::Bind;
use craft::ui::patterns::form_dialogs::{DialogFields, HostedParamDialog, ParamDialog};
use serde::Deserialize;
use serde_json::{Map, Value, json};
use vectorcraft_engine::DocState;
use vectorcraft_engine::cmd::fileio::{self, ArtboardPick, Format};
use vectorcraft_engine::cmd::links::LinkBase;
use vectorcraft_render::AntiAlias;
use vectorcraft_render::encode::jpeg;
use vectorcraft_render::encode::jpeg::ColorModel;
use vectorcraft_render::encode::quantize::PaletteOptions;
pub(crate) use vectorcraft_ui_dialogs::png_options::raster_params;
use vectorcraft_ui_dialogs::png_options::{IMAGE_MAPS, WEBP_QUALITY};
pub(super) use vectorcraft_ui_dialogs::png_options::{
    MATTES, RESOLUTION_LABELS, RESOLUTIONS, check, choice, color_choice, raster_rows, set_color_choice,
};

use super::export_host::{self, After, Export, Open};
use super::form::{fields_of, json_of};
use super::{psd_options, tiff_bmp_tga};
use crate::{VectorcraftApp, io};

/// Params the engine reads as whole numbers; a row may hold them as floats or as option ids.
const INTEGER_KEYS: [&str; 5] = ["quality", "scans", "colors", "ditherAmount", "depth"];

/// The dialog kind of a raster format (`pngOptions`, `jpgOptions`, `webpOptions`, `jxlOptions`, `gifOptions`,
/// `png8Options`).
fn kind(f: &Format) -> String {
    format!("{}Options", f.id)
}

/// Open the options of raster format `f` for an export whose params (format, path, artboard
/// choice) are `params`.
pub fn open(app: &mut VectorcraftApp, f: &Format, params: Value) {
    open_with(app, f, params, false);
}

/// The resolution that an export option `scale` sets, 72 ppi times it. `None` for a scale that is not above 0, and for one so
/// large that the resolution is not a finite number.
pub(crate) fn scale_ppi(scale: f64) -> Option<f64> {
    Some(72.0 * scale).filter(|ppi| *ppi > 0.0 && ppi.is_finite())
}

/// [`open`] for Export Selection when `selection`: the size shown is the selection's crop. The Resolution field holds `ppi`,
/// else the resolution that `scale` sets ([`scale_ppi`]), else 72. A `scale` that sets none counts as left out.
pub(crate) fn open_with(app: &mut VectorcraftApp, f: &Format, mut params: Value, selection: bool) {
    let size = app.session.active().and_then(|st| match selection {
        true => vectorcraft_engine::cmd::fileio::selection_doc(st, "document.exportSelection", f.id).ok().map(|(_, r)| (r.width(), r.height())),
        false => export_size(st, &params),
    });
    if let Some(o) = params.as_object_mut() {
        let mut initial = defaults(app, f);
        let ppi = o.remove("scale").as_ref().and_then(Value::as_f64).and_then(scale_ppi);
        initial.insert("ppi".into(), ppi.map_or_else(|| json!(72), |ppi| json!(ppi)));
        for (key, value) in initial {
            if o.get(&key).is_none_or(Value::is_null) {
                o.insert(key, value);
            }
        }
        if let Some((w, h)) = size {
            o.insert("__size".into(), json!([w, h]));
        }
    }
    let Some(ctx) = app.ui_ctx.clone() else { return };
    let size = size.map(|(w, h)| [w, h]);
    let (id, label, key) = (f.id, f.label, kind(f));
    let map = params.as_object().cloned().unwrap_or_default();
    let initial = fields_of(&raster_rows(id, false, size, &DialogFields::new()), &map);
    let dialog = HostedParamDialog::new(&ctx, key.clone(), initial, move |fields| {
        normalize(id, fields);
        ParamDialog::new(key.clone(), heading(label), raster_rows(id, false, size, fields)).values(Bind::bound(fields)).ok_label(tl!("Export").into())
    });
    export_host::open(app, Export::Raster { format: id }, selection, dialog);
}

/// The options raster format `f` starts with (after the resolution): the document's background
/// (New Document → Background Contents; JPEG has no alpha), anti-aliasing and the format's own.
pub(super) fn defaults(app: &VectorcraftApp, f: &Format) -> Map<String, Value> {
    let white = f.id == "jpg" || app.session.active().is_some_and(|st| st.doc.setup.background == vectorcraft_doc::Background::White);
    let mut o = Map::new();
    o.insert("background".into(), json!(if white { "white" } else { "transparent" }));
    o.insert("antiAlias".into(), json!(AntiAlias::default().id()));
    // A CMYK document exports CMYK JPEGs, TIFFs and PSDs by default.
    let cmyk = app.session.active().is_some_and(|st| st.doc.color_mode == vectorcraft_doc::ColorMode::Cmyk);
    match f.id {
        "png" => {
            o.insert("interlaced".into(), json!(false));
        }
        "webp" => {
            o.extend([("lossless".into(), json!(true)), ("quality".into(), json!(WEBP_QUALITY)), ("embedIcc".into(), json!(true))]);
        }
        "jpg" => {
            let model = if cmyk { ColorModel::Cmyk } else { ColorModel::Rgb };
            let defaults = jpeg::JpegOptions::default();
            o.extend([
                ("quality".into(), json!(90)),
                ("colorModel".into(), json!(model.id())),
                ("method".into(), json!(defaults.method.id())),
                ("scans".into(), json!(defaults.scans)),
                ("embedIcc".into(), json!(defaults.embed_icc)),
                ("imageMap".into(), json!(IMAGE_MAPS[0])),
            ]);
        }
        "gif" | "png8" => {
            let p = PaletteOptions::default();
            o.extend([
                ("reduction".into(), json!(p.reduction.id())),
                ("colors".into(), json!(p.colors)),
                ("dither".into(), json!(p.dither.id())),
                ("ditherAmount".into(), json!(p.dither_amount)),
                ("transparency".into(), json!(p.transparency)),
                ("transparencyDither".into(), json!(p.transparency_dither.id())),
                ("transparencyDitherAmount".into(), json!(p.transparency_dither_amount)),
                ("matte".into(), json!(MATTES[1])),
                ("interlaced".into(), json!(false)),
            ]);
        }
        "psd" => psd_options::defaults(cmyk, &mut o),
        id => tiff_bmp_tga::defaults(id, cmyk, &mut o),
    }
    o
}

/// The size in points of the one region an export of `st` covers (`None` when it writes several
/// artboards): the chosen artboard, or the bounds of the visible art.
fn export_size(st: &DocState, p: &Value) -> Option<(f64, f64)> {
    let doc = &st.doc;
    let pick = ArtboardPick::deserialize(p).ok()?;
    let n = doc.artboards.len();
    let r = match p["useArtboards"].as_bool() {
        Some(false) => fileio::output_art_bounds(doc, "png", LinkBase::of(st))?,
        Some(true) => match pick.resolve(n).ok()?.as_deref() {
            Some([i]) => doc.artboards.get(*i)?.rect,
            None if n == 1 => doc.artboards.first()?.rect,
            _ => return None,
        },
        None => doc.artboards.get(pick.one(n).ok()?)?.rect,
    };
    Some((r.width(), r.height()))
}

fn heading(label: &str) -> String {
    crate::i18n::fmt(tl!("{format} Options"), &[("format", label)])
}

pub(super) fn normalize(id: &str, fields: &mut DialogFields) {
    normalize_colors(fields);
    match id {
        "bmp" => tiff_bmp_tga::normalize_bmp(fields),
        "tga" => tiff_bmp_tga::normalize_tga(fields),
        _ => {}
    }
}

/// The picker answers a colour row with a colour value; the dialog keeps one representation, the
/// `"#rrggbb"` text the export reads.
pub(super) fn normalize_colors(fields: &mut DialogFields) {
    for key in ["background", "matte", "backgroundColor"] {
        if let Some([r, g, b]) = fields.color(key) {
            let to8 = |c: f32| (c.clamp(0.0, 1.0) * 255.0).round() as u8;
            fields.set(key, format!("#{:02x}{:02x}{:02x}", to8(r), to8(g), to8(b)));
        }
    }
}

/// Whole-number params the rows hold as floats or option ids are written as integers, as the
/// export reads them.
fn integers(params: &mut Value) {
    let Some(o) = params.as_object_mut() else { return };
    for key in INTEGER_KEYS {
        let number = match o.get(key) {
            Some(Value::String(text)) => text.parse::<f64>().ok(),
            Some(Value::Number(n)) => n.as_f64().filter(|_| !n.is_u64() && !n.is_i64()),
            _ => None,
        };
        if let Some(n) = number.filter(|n| n.is_finite() && n.fract() == 0.0 && *n >= 0.0) {
            o.insert(key.into(), json!(n as u64));
        }
    }
}

/// Write the file(s) with the chosen options.
pub(super) fn confirm(app: &mut VectorcraftApp, open: &Open, fields: &DialogFields) -> Result<After, String> {
    let format = fields.text("format").unwrap_or_default().to_string();
    let path = fields.text("path").unwrap_or_default().to_string();
    let id = fileio::format(&format).map_or("png", |f| f.id);
    let params = export_params(id, fields);
    io::export(app, Some(&format), Some(path), &super::export_as::exported(open.selection, params)).map(|_| None)
}

pub(super) fn export_params(id: &str, fields: &DialogFields) -> Value {
    let mut params = Value::Object(json_of(&raster_rows(id, false, None, fields), fields));
    integers(&mut params);
    if id == "psd" {
        psd_options::drop_unused(&mut params);
    }
    params
}
