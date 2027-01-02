//! What the dialogs and panels of this crate use of the app's `dialogs::png_options`.

use super::effect_adjust::json_value;
use super::row_color::{ColorForm, ask_key, take_picked};
use super::set_rules::{SetRule, set_flag, set_number_in};
use super::{psd_options, tiff_bmp_tga};
use crate::VectorcraftApp;
use craft::theme::Srgba;
use craft::ui::choice::Swatch;
use craft::ui::contract::{Bind, Entry, Show as _, ShowContainer as _};
use craft::ui::dialog::FieldRefusal;
use craft::ui::display::Text;
use craft::ui::form::SliderField;
use craft::ui::layout_components::Row;
use craft::ui::patterns::form_dialogs::{DialogFields, FieldValue, Param, ParamKind};
use craft::ui::pickers::Select;
use craft::ui::runtime::env::UnitKind;
use craft::ui::text::NumberField;
use craft::ui::value_drag::SliderScale;
use serde_json::Value;
use vectorcraft_render::AntiAlias;
use vectorcraft_render::encode::jpeg;
use vectorcraft_render::encode::jpeg::{ColorModel, Method};
use vectorcraft_render::encode::quantize::{Dither, Reduction};

/// Resolution presets (pixels per inch).
pub const RESOLUTIONS: [f64; 3] = [72.0, 150.0, 300.0];

/// Their labels, then `Other` (any resolution).
pub const RESOLUTION_LABELS: [&str; 4] = ["Screen (72 ppi)", "Medium (150 ppi)", "High (300 ppi)", "Other"];

/// The resolutions Other takes.
const PPI_RANGE: (f64, f64) = (1.0, 4608.0);

/// Background param values.
pub(crate) const BACKGROUNDS: [&str; 3] = ["transparent", "white", "black"];

/// Their labels, then `Other` (a colour).
const BACKGROUND_LABELS: [&str; 4] = ["Transparent", "White", "Black", "Other"];

/// JPEG image map param values and their labels.
pub const IMAGE_MAPS: [&str; 3] = ["none", "client", "server"];

const IMAGE_MAP_LABELS: [&str; 3] = ["None", "Client-side (.html)", "Server-side (.map)"];

/// Matte param values and their labels (`Other`: a colour).
pub const MATTES: [&str; 3] = ["none", "white", "black"];

const MATTE_LABELS: [&str; 4] = ["None", "White", "Black", "Other"];

/// The Transparency Dither labels, in [`Dither::ALL`] order.
const TRANSPARENCY_DITHER_LABELS: [&str; 4] = ["No Transparency Dither", "Diffusion", "Pattern", "Noise"];

/// JPEG quality on the dialog's 0–10 scale: the band each step falls in.
const QUALITY_BANDS: [&str; 11] = ["Low", "Low", "Low", "Medium", "Medium", "Medium", "High", "High", "Maximum", "Maximum", "Maximum"];

/// WebP compression labels: `lossless` true, then false.
const WEBP_COMPRESSION_LABELS: [&str; 2] = ["Lossless", "Lossy"];

/// The lossy WebP quality a new export starts with (0–100).
pub const WEBP_QUALITY: u8 = 90;

/// The colour a colour choice's `Other` starts from.
const OTHER_COLOR: &str = "#808080";

/// The display colour that the swatch of `Other` shows for a value that names no colour.
const MID_GRAY: [f32; 3] = [128.0 / 255.0; 3];

/// The rows of raster format `id`'s options: resolution, the size it gives, background,
/// anti-aliasing and the format's own. `screens` (Export for Screens' Format Settings) leaves out
/// what its rows choose (the resolution with the size it gives, and JPEG quality) and what writes
/// other files (image maps). `size` is the region's size in points, when one region is exported.
pub fn raster_params(id: &str, screens: bool, size: Option<[f64; 2]>) -> Vec<Param> {
    raster_rows(id, screens, size, &DialogFields::new())
}

/// [`raster_params`] for a dialog whose rows depend on its values (BMP's palette rows).
pub fn raster_rows(id: &str, screens: bool, size: Option<[f64; 2]>, fields: &DialogFields) -> Vec<Param> {
    let mut rows = vec![];
    if !screens {
        rows.push(resolution_row());
        if let Some([w, h]) = size {
            rows.push(size_row(w, h));
        }
    }
    // JPEG has no transparency, nor have some TIFF, BMP and Targa options: their list starts at
    // White, which is what transparent becomes.
    let format = id.to_string();
    let first = move |f: &DialogFields| usize::from(!tiff_bmp_tga::keeps_alpha(&format, f));
    let colors = ColorForm::Command;
    rows.push(color_choice("background", tl!("Background Color:"), &BACKGROUNDS, &BACKGROUND_LABELS, first, colors, |f, key, value| {
        set_color_choice(f, key, &value, &BACKGROUNDS, ColorForm::Command)
    }));
    rows.push(choice("antiAlias", tl!("Anti-aliasing:"), &AntiAlias::ALL.map(AntiAlias::id), &AntiAlias::ALL.map(AntiAlias::label)));
    match id {
        "png" => rows.push(check("interlaced", tl!("Interlaced"), false)),
        "jpg" => rows.extend(jpeg_rows(screens)),
        "gif" | "png8" => rows.extend(palette_rows()),
        "webp" => rows.extend(webp_rows()),
        "psd" => rows.extend(psd_options::params()),
        id => rows.extend(tiff_bmp_tga::params(id, fields)),
    }
    rows
}

/// A dropdown row bound to `key`: one of `ids`, shown by its label.
pub fn choice(key: &str, label: &'static str, ids: &[impl AsRef<str>], labels: &[&'static str]) -> Param {
    let options = ids.iter().zip(labels).map(|(id, l)| (id.as_ref().to_string(), tl!(*l).into())).collect();
    Param::new(key, tl!(label), ParamKind::choice(options, ids.first().map(|id| id.as_ref().to_string())))
}

/// A check box row bound to `key`.
pub fn check(key: &str, label: &'static str, default: bool) -> Param {
    Param::new(key, tl!(label), ParamKind::bool(default))
}

/// Resolution: a preset, or Other with a field of its own (`__otherPpi` marks Other, so a typed
/// 72 stays Other).
fn resolution_row() -> Param {
    Param::custom("ppi", tl!("Resolution:"), |ui, fields, cx| {
        let ppi = fields.number("ppi").unwrap_or(72.0);
        let preset = RESOLUTIONS.iter().position(|p| *p == ppi).filter(|_| fields.bool("__otherPpi") != Some(true));
        let other = RESOLUTION_LABELS.len() - 1;
        let entries: Vec<Entry<usize>> = RESOLUTION_LABELS.iter().enumerate().map(|(i, label)| Entry::new(i, tl!(*label))).collect();
        let (mut picked, mut typed) = (None, None);
        let shown = Row::new().show(ui, |ui, _| {
            picked = Select::new(tl!("Resolution:"), Bind::given(preset.unwrap_or(other)), &entries).show(ui).events.committed().copied();
            if preset.is_none() {
                let field = NumberField::new(tl!("Resolution:"), Bind::given(Some(ppi)))
                    .range(PPI_RANGE.0..=PPI_RANGE.1)
                    .step(1.0)
                    .unit_kind(UnitKind::PixelsPerInch)
                    .show(ui);
                cx.unparsed(field.edit.unparsed);
                typed = field.edit.events.landed().copied().flatten();
            }
        });
        if let Some(i) = picked {
            if let Some(p) = RESOLUTIONS.get(i) {
                fields.set("ppi", *p);
            }
            fields.set("__otherPpi", i == other);
        }
        if let Some(v) = typed {
            fields.set("ppi", v);
        }
        shown.output
    })
    .companions(["__otherPpi"])
    .on_set(|fields, key, value| if key == "ppi" { set_number_in(fields, key, &value, PPI_RANGE) } else { set_flag(fields, key, &value) })
    .opens_with(72.0)
}

/// The pixel size that an export of the region of `w` × `h` points has at the current resolution
/// ([`vectorcraft_engine::cmd::fileio::clamped_ppi`]).
fn size_row(w: f64, h: f64) -> Param {
    Param::custom("__sizeText", tl!("Size:"), move |ui, fields, _| {
        let ppi = vectorcraft_engine::cmd::fileio::clamped_ppi(fields.number("ppi").unwrap_or(72.0));
        let (pw, ph) = vectorcraft_render::region_pixels(craft_geom::Rect::new(0.0, 0.0, w, h), ppi / 72.0);
        Text::new(format!("{pw} × {ph} px")).show(ui)
    })
}

/// A colour row: one of `ids` shown by its label, or Other (the last label) with a swatch that
/// asks the host's colour picker. The value is an id or a colour in the form `colors`, and the swatch
/// shows its display colour. `first` is where the list starts for the current values, and `rule` sets
/// the row from outside, with [`set_color_choice`] over `ids` and `colors`.
pub fn color_choice(
    key: &'static str,
    label: &'static str,
    ids: &'static [&'static str],
    labels: &'static [&'static str],
    first: impl Fn(&DialogFields) -> usize + Send + Sync + 'static,
    colors: ColorForm,
    rule: SetRule,
) -> Param {
    Param::custom(key, tl!(label), move |ui, fields, cx| {
        if let Some(picked) = take_picked(fields, key) {
            let held = json_value(fields, key).unwrap_or_default();
            set_json(fields, key, colors.picked(&held, picked));
        }
        let current = json_value(fields, key).unwrap_or_default();
        let at = ids.iter().position(|v| current.as_str().is_some_and(|text| text.eq_ignore_ascii_case(v))).unwrap_or(ids.len());
        let start = first(fields);
        let entries: Vec<Entry<usize>> = labels.iter().enumerate().skip(start).map(|(i, l)| Entry::new(i, tl!(*l))).collect();
        let held = colors.shown(&current);
        let color = (at == ids.len()).then(|| Srgba::from_rgb_array(held.unwrap_or(MID_GRAY)));
        let (mut picked, mut pick_color) = (None, false);
        let shown = Row::new().show(ui, |ui, _| {
            picked = Select::new(tl!(label), Bind::given(at.max(start)), &entries).show(ui).events.committed().copied();
            if let Some(color) = color {
                pick_color = Swatch::new(tl!(label), color).drawn(cx.drawn_color(color)).show(ui).clicked;
            }
        });
        if let Some(i) = picked {
            fields.set(key, ids.get(i).copied().unwrap_or(OTHER_COLOR));
        }
        if let Some(color) = color.filter(|_| pick_color) {
            cx.pick_color(&ask_key(key, held), color);
        }
        shown.output
    })
    .on_set(rule)
}

/// Puts the parameter `value` into the row `key`.
fn set_json(fields: &mut DialogFields, key: &str, value: Value) {
    match value {
        Value::String(text) => fields.set(key, text),
        other => fields.set(key, FieldValue::Json(other)),
    }
}

/// Sets the color row `key` of [`color_choice`] from outside it: one of `ids`, in any case, the other word for no color
/// (`none`, `transparent` or `null`) where `ids` has one, or a color as the export commands read it
/// ([`color_value`](vectorcraft_color::value::color_value)), which the row keeps in the form `colors`. An RGB color
/// keeps its numbers, and a color of another model becomes the RGB color that shows as it.
pub fn set_color_choice(fields: &mut DialogFields, key: &str, value: &Value, ids: &'static [&'static str], colors: ColorForm) -> Result<(), String> {
    const NO_COLOR: [&str; 2] = ["none", "transparent"];
    let text = if value.is_null() { "none" } else { value.as_str().unwrap_or_default() };
    let is_no_color = NO_COLOR.iter().any(|word| text.eq_ignore_ascii_case(word));
    if let Some(id) = ids.iter().find(|id| text.eq_ignore_ascii_case(id) || (is_no_color && NO_COLOR.contains(*id))) {
        fields.set(key, *id);
        return Ok(());
    }
    let Some(color) = vectorcraft_color::value::color_value(value) else {
        return Err(format!("{}: it takes {} or a color as #rrggbb", FieldRefusal::Rejects(value).message(key), ids.join(", ")));
    };
    set_json(fields, key, colors.of_color(&color));
    Ok(())
}

/// The JPEG Options rows: colour model, quality, method and scans, profile and image map (not
/// quality and image map for Export for Screens).
fn jpeg_rows(screens: bool) -> Vec<Param> {
    let mut rows = vec![choice("colorModel", tl!("Color Model:"), &ColorModel::ALL.map(ColorModel::id), &ColorModel::ALL.map(ColorModel::label))];
    if !screens {
        rows.push(quality_row());
    }
    rows.push(choice("method", tl!("Method:"), &Method::ALL.map(Method::id), &Method::ALL.map(Method::label)));
    let scans = ParamKind::int(Some(i64::from(*jpeg::SCANS.start())), Some(i64::from(*jpeg::SCANS.end())), 3);
    rows.push(Param::new("scans", tl!("Scans:"), scans).visible_when("method", Method::Progressive.id()));
    if !screens {
        rows.push(choice("imageMap", tl!("Image Map:"), &IMAGE_MAPS, &IMAGE_MAP_LABELS));
    }
    rows.push(check("embedIcc", tl!("Embed ICC Profile"), true));
    rows
}

/// JPEG quality on the dialog's 0–10 scale (stored ×10).
fn quality_row() -> Param {
    Param::custom("quality", tl!("Quality:"), |ui, fields, _| {
        let q = (fields.number("quality").unwrap_or(90.0) / 10.0).round().clamp(0.0, 10.0);
        let mut slid = None;
        let shown = Row::new().show(ui, |ui, _| {
            let out = SliderField::new(tl!("Quality:"), Bind::given(q), 0.0..=10.0).step(1.0).show(ui);
            slid = out.edit.value().map(|v| v.round());
            let q = slid.unwrap_or(q);
            Text::new(tl!(QUALITY_BANDS.get(q as usize).copied().unwrap_or_default())).show(ui);
        });
        if let Some(v) = slid {
            fields.set("quality", v * 10.0);
        }
        shown.output
    })
    .on_set(|fields, key, value| set_number_in(fields, key, &value, (0.0, 100.0)))
    .opens_with(90.0)
}

/// The WebP Options rows: Lossless or Lossy compression, and the quality 0–100 that Lossy uses
/// (disabled while Lossless is chosen, keeping its value), and Embed ICC Profile (sRGB).
fn webp_rows() -> Vec<Param> {
    let [lossless, lossy] = WEBP_COMPRESSION_LABELS;
    let compression = ParamKind::radio(vec![("true".into(), tl!(lossless).into()), ("false".into(), tl!(lossy).into())], Some("true".into()));
    vec![
        Param::new("lossless", tl!("Compression:"), compression),
        Param::new("quality", tl!("Quality:"), ParamKind::range(0.0, 100.0, f64::from(WEBP_QUALITY), SliderScale::Linear))
            .enabled_when("lossless", "false"),
        check("embedIcc", tl!("Embed ICC Profile"), true),
    ]
}

/// The PNG-8 and GIF Options rows: the palette (reduction, colours, dither and amount),
/// transparency and matte, interlacing, and Transparency Dither with the amount Diffusion uses
/// (both disabled while Transparency is off, keeping their values).
fn palette_rows() -> Vec<Param> {
    let dithering = Dither::ALL.iter().copied().filter(|d| *d != Dither::None).map(Dither::id);
    vec![
        choice("reduction", tl!("Color Reduction:"), &Reduction::ALL.map(Reduction::id), &Reduction::ALL.map(Reduction::label)),
        Param::new("colors", tl!("Colors:"), ParamKind::int(Some(2), Some(256), 256)),
        choice("dither", tl!("Dither:"), &Dither::ALL.map(Dither::id), &Dither::ALL.map(Dither::label)),
        Param::new("ditherAmount", tl!("Dither Amount:"), ParamKind::int(Some(0), Some(100), 100)).enabled_when_in("dither", dithering),
        color_choice(
            "matte",
            tl!("Matte:"),
            &MATTES,
            &MATTE_LABELS,
            |_| 0,
            ColorForm::Command,
            |f, key, value| set_color_choice(f, key, &value, &MATTES, ColorForm::Command),
        ),
        check("transparency", tl!("Transparency"), true),
        choice("transparencyDither", tl!("Transparency Dither:"), &Dither::ALL.map(Dither::id), &TRANSPARENCY_DITHER_LABELS)
            .enabled_when("transparency", true),
        Param::new("transparencyDitherAmount", tl!("Transparency Dither Amount:"), ParamKind::int(Some(0), Some(100), 100))
            .visible_when("transparencyDither", Dither::Diffusion.id())
            .enabled_when("transparency", true),
        check("interlaced", tl!("Interlaced"), false),
    ]
}

/// The options raster format `f` starts with (after the resolution): the document's background
/// (New Document → Background Contents; JPEG has no alpha), anti-aliasing and the format's own.
pub(crate) fn defaults(app: &VectorcraftApp, f: &vectorcraft_engine::cmd::fileio::Format) -> serde_json::Map<String, serde_json::Value> {
    app.png_options_defaults(f)
}
