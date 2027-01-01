//! The rows of the colour adjustment dialogs (Effect › Color Adjustments) and the curve row Curves
//! and Duotone share: a slider table with colour rails, the channel, Curves' graph with its points
//! as text, the target colour, Levels' gamma and the options.

use craft::imaging::ui::adjust::{AdjustField, AdjustSliders, AdjustTrack};
use craft::imaging::ui::{Curve, CurveEditor};
use craft::theme::Srgba;
use craft::ui::contract::{Bind, Props as _, Show as _, ShowContainer as _};
use craft::ui::dialog::FieldRefusal;
use craft::ui::form::Field;
use craft::ui::layout_components::Stack;
use craft::ui::patterns::form_dialogs::{DialogFields, FieldValue, Param, ParamKind};
use craft::ui::runtime::env::Label;
use craft::ui::style::DataColor;
use craft::ui::text::TextField;
use egui::{Color32, Response, Ui};
use serde_json::Value;
use vectorcraft_color::hsb_to_rgb;
use vectorcraft_effects::{CURVE_POINT_LIMIT, curve_at, curve_points, default_params, normalized_curve_points};

// PLAN: assumed `EffectCx` is declared in `effect_params.rs` (ef.C3, effects-w4).
use super::effect_params::{EffectCx, own_choices};
use super::set_rules::set_number_in;

/// A slider of a colour adjustment dialog: (effect, field, label, range, rail colour at 0..1).
type Slider = (&'static str, &'static str, &'static str, (f64, f64), fn(f32) -> Color32);

/// How many colours sample a rail: enough that the track reads as the rail's gradient.
const RAIL_STOPS: usize = 13;

fn rgb(r: f32, g: f32, b: f32) -> Color32 {
    // Adjustment rails describe display RGB, independent of the document's working profile.
    Color32::from(Srgba::rgb(r, g, b))
}

fn grey_rail(x: f32) -> Color32 {
    rgb(x, x, x)
}

fn hue_rail(x: f32) -> Color32 {
    let [r, g, b] = hsb_to_rgb([((x - 0.5) * 360.0).rem_euclid(360.0), 0.8, 0.9]);
    rgb(r, g, b)
}

fn saturation_rail(x: f32) -> Color32 {
    let [r, g, b] = hsb_to_rgb([0.0, x, 0.9]);
    rgb(r, g, b)
}

fn temperature_rail(x: f32) -> Color32 {
    rgb(0.35 + 0.65 * x, 0.55 + 0.05 * x, 1.0 - 0.8 * x)
}

fn tint_rail(x: f32) -> Color32 {
    rgb(0.3 + 0.6 * x, 0.85 - 0.55 * x, 0.3 + 0.6 * x)
}

const SLIDERS: [Slider; 12] = [
    ("adjust.brightnessContrast", "brightness", "Brightness", (-100.0, 100.0), grey_rail),
    ("adjust.brightnessContrast", "contrast", "Contrast", (-100.0, 100.0), grey_rail),
    ("adjust.hueSaturation", "hue", "Hue", (-180.0, 180.0), hue_rail),
    ("adjust.hueSaturation", "saturation", "Saturation", (-100.0, 100.0), saturation_rail),
    ("adjust.hueSaturation", "lightness", "Lightness", (-100.0, 100.0), grey_rail),
    ("adjust.levels", "inputBlack", "Input Black", (0.0, 255.0), grey_rail),
    ("adjust.levels", "inputWhite", "Input White", (0.0, 255.0), grey_rail),
    ("adjust.levels", "outputBlack", "Output Black", (0.0, 255.0), grey_rail),
    ("adjust.levels", "outputWhite", "Output White", (0.0, 255.0), grey_rail),
    ("adjust.shiftToColor", "amount", "Amount", (0.0, 100.0), grey_rail),
    ("adjust.temperatureTint", "temperature", "Temperature", (-100.0, 100.0), temperature_rail),
    ("adjust.temperatureTint", "tint", "Tint", (-100.0, 100.0), tint_rail),
];

/// The parameter key of the custom row that draws the adjustment slider table.
pub const SLIDERS_ROW: &str = "sliders";

/// The parameter key of the curve row of Curves.
pub(crate) const CURVE_ROW: &str = "points";

/// The labels of the settings [`curve_body`] draws, in the current language.
pub(crate) fn curve_labels() -> [&'static str; 2] {
    [tl!("Curve"), tl!("Points")]
}

/// The slider definitions drawn for `effect`.
fn sliders(effect: &str) -> impl Iterator<Item = &'static Slider> {
    SLIDERS.iter().filter(move |s| s.0 == effect)
}

/// The labels drawn inside the adjustment slider row, in the current language.
pub(crate) fn slider_labels(effect: &str) -> impl Iterator<Item = &'static str> {
    sliders(effect).map(|&(_, _, label, _, _)| tl!(label))
}

/// The value under `key` as JSON, in whatever form the dialog stored it: the one reader of the rows
/// that keep structured values (tones, corners, curve points).
pub(crate) fn json_value(fields: &DialogFields, key: &str) -> Option<Value> {
    serde_json::to_value(fields.get(key)?).ok()
}

/// The rows of adjustment `cx.id`: its slider table, then the channel, the curve, the target colour,
/// the gamma and the options. The colour shows when the effect has one, and each of the others when `fields` has its key.
pub(crate) fn params(cx: &EffectCx, fields: &DialogFields) -> Vec<Param> {
    let effect = cx.id.as_str();
    let defaults = default_params(effect).unwrap_or_default();
    let table: Vec<AdjustField> = sliders(effect)
        .map(|&(_, key, label, (min, max), rail)| {
            let stops = (0..RAIL_STOPS).map(|k| DataColor::new(rail(k as f32 / (RAIL_STOPS - 1) as f32))).collect();
            AdjustField::new(key, tl!(label), min..=max, defaults.get(key).and_then(Value::as_f64).unwrap_or(min)).track(AdjustTrack::Colors(stops))
        })
        .collect();
    let mut rows = Vec::new();
    if !table.is_empty() {
        let keys: Vec<&'static str> = table.iter().map(|f| f.key).collect();
        rows.push(sliders_row(table).companions(keys));
    }
    if fields.contains("channel") {
        let options = own_choices(effect, "channel", false)
            .unwrap_or_default()
            .into_iter()
            .map(|(label, value)| (value.to_owned(), Label::from(label)))
            .collect();
        rows.push(Param::new("channel", tl!("Channel"), ParamKind::choice(options, None)));
    }
    if fields.contains(CURVE_ROW) {
        rows.push(curve_row());
    }
    // A dialog reads its values with the rows that it has before it has any values.
    if defaults.get("color").is_some() {
        rows.push(Param::new("color", tl!("Color"), ParamKind::color(None)));
    }
    if fields.contains("gamma") {
        rows.push(Param::new("gamma", tl!("Gamma"), ParamKind::number(Some(0.1), Some(10.0), 1.0, 0.01, 2)));
    }
    for (key, label) in [("colorize", tl!("Colorize")), ("preserveLightness", tl!("Preserve Lightness"))] {
        if fields.contains(key) {
            rows.push(Param::new(key, label, ParamKind::bool(false)));
        }
    }
    rows
}

/// Sets a slider from outside the table: a number in the slider's range. A field name is in [`SLIDERS`] once.
fn set_slider(fields: &mut DialogFields, key: &str, value: Value) -> Result<(), String> {
    let slider = SLIDERS.iter().find(|(_, field, ..)| *field == key);
    let &(_, _, _, range, _) = slider.ok_or_else(|| FieldRefusal::Unknown.message(key))?;
    set_number_in(fields, key, &value, range)
}

/// The slider table as one row over the `table`'s keys, which it reads and writes as numbers.
fn sliders_row(table: Vec<AdjustField>) -> Param {
    Param::custom(SLIDERS_ROW, tl!("Adjustments"), move |ui, fields, _| {
        let values: Vec<f64> = table.iter().map(|f| fields.number(f.key).unwrap_or(f.default)).collect();
        let edit = AdjustSliders::new(tl!("Adjustments"), &table, Bind::given(values)).show(ui);
        if let Some(now) = edit.events.landed() {
            for (field, value) in table.iter().zip(now) {
                fields.set(field.key, *value);
            }
        }
        edit.response.clone()
    })
    .on_set(set_slider)
    .full_width()
}

/// Whether the curve fits the point limit and scale and has at least two distinct inputs after normalization.
pub(crate) fn readable_curve(value: &Value, scale: f64, limit: usize) -> bool {
    let in_scale = |n| (0.0..=scale).contains(&n);
    let number = |text: &str| text.trim().parse::<f64>().is_ok_and(in_scale);
    let readable = match value {
        Value::String(text) => text
            .split(|c: char| c.is_whitespace() || c == ';')
            .filter(|pair| !pair.is_empty())
            .enumerate()
            .all(|(i, pair)| i < limit && pair.split_once(',').is_some_and(|(x, y)| number(x) && number(y))),
        Value::Array(points) => {
            let point = |xy: &Value| xy.as_array().is_some_and(|xy| xy.len() == 2 && xy.iter().all(|n| n.as_f64().is_some_and(in_scale)));
            points.len() <= limit && points.iter().all(point)
        }
        _ => false,
    };
    readable && normalized_curve_points(Some(value), scale, limit).len() >= 2
}

/// Sets the Curves points from outside the row. A null value gives the identity line.
fn set_curve(fields: &mut DialogFields, key: &str, value: Value) -> Result<(), String> {
    if !value.is_null() && !readable_curve(&value, 255.0, CURVE_POINT_LIMIT) {
        return Err(format!(
            "{}: it takes two or more points as \"x,y x,y\" or [x, y] pairs, with distinct inputs on the 0 to 255 scale and at most {CURVE_POINT_LIMIT} points",
            FieldRefusal::Rejects(&value).message(key)
        ));
    }
    fields.set(key, FieldValue::Json(value));
    Ok(())
}

/// Curve points in level units as the `"x,y x,y …"` text of the effect's `points` and `curve` parameters.
fn points_text(pts: impl IntoIterator<Item = [f32; 2]>) -> String {
    pts.into_iter().map(|[x, y]| format!("{},{}", x.round(), y.round())).collect::<Vec<_>>().join(" ")
}

/// The Curves graph and its points as text, on a scale of 0 to 255.
fn curve_row() -> Param {
    Param::custom(CURVE_ROW, tl!("Curve"), |ui, fields, _| {
        let pts = curve_points(json_value(fields, CURVE_ROW).as_ref());
        let (response, text) = curve_body(ui, 255, CURVE_POINT_LIMIT, &pts);
        if let Some(text) = text {
            fields.set(CURVE_ROW, FieldValue::Text(text));
        }
        response
    })
    .on_set(set_curve)
    .full_width()
}

/// The graph of the curve through `pts` (0..1 each; input across, output up) on a scale of 0..`levels`
/// and its points as text. Returns the body's response and the new points text after a graph edit or a text
/// edit that fits the scale and point limit. The graph draws the curve the effect applies.
pub(crate) fn curve_body(ui: &mut Ui, levels: u32, limit: usize, pts: &[(f32, f32)]) -> (Response, Option<String>) {
    let scale = levels.max(1) as f32;
    let curve = Curve::smooth(pts.iter().map(|&(x, y)| [(x * scale).round(), (y * scale).round()]).collect());
    let text = points_text(pts.iter().map(|&(x, y)| [x * scale, y * scale]));
    let mut edited = None;
    let shown = Stack::new().fill_width().show(ui, |ui, _| {
        // PLAN: the sheet names `CurveSampler::new`; the editor's `sampler` prop takes the closure itself.
        let graph = CurveEditor::new(tl!("Curve"), Bind::given(curve.clone()))
            .levels(levels)
            .bars(false)
            .fields(false)
            .sampler(move |points: &[[f32; 2]]| {
                let unit: Vec<(f32, f32)> = points.iter().map(|&[x, y]| (x / scale, y / scale)).collect();
                (0..=levels).map(|k| curve_at(&unit, k as f32 / scale) * scale).collect()
            })
            .show(ui);
        if let Some(points) = graph.events.landed().and_then(Curve::points) {
            edited = Some(points_text(points.iter().copied()));
        }
        Field::new(tl!("Points")).show(ui, |ui, _| {
            let shown = TextField::new(tl!("Points"), Bind::given(text.clone())).id_salt("points").show(ui);
            if let Some(typed) = shown.events.landed()
                && readable_curve(&Value::String(typed.clone()), f64::from(levels.max(1)), limit)
            {
                edited = Some(typed.clone());
            }
        });
    });
    (shown.output, edited)
}

/// What the interface's tests read of this module.
#[cfg(any(test, feature = "testing"))]
pub mod testing {
    use super::{Response, Slider, Ui, Value};

    /// `RAIL_STOPS` of this module.
    pub const RAIL_STOPS: usize = super::RAIL_STOPS;

    /// `SLIDERS` of this module.
    pub const SLIDERS: [Slider; 12] = super::SLIDERS;

    /// `curve_body` of this module.
    pub fn curve_body(ui: &mut Ui, levels: u32, limit: usize, pts: &[(f32, f32)]) -> (Response, Option<String>) {
        super::curve_body(ui, levels, limit, pts)
    }

    /// The points of a curve of `levels` levels (0..1 each): the effect's own reader of that scale.
    pub fn curve_points_of(levels: u32, value: Option<&Value>) -> Vec<(f32, f32)> {
        if levels == 100 { vectorcraft_effects::addons::duotone::tone_curve_points(value) } else { super::curve_points(value) }
    }
}
