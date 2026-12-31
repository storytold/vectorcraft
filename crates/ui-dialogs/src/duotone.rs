//! Duotone's dialog (Effect › Color Effects › Duotone…): a row per tone (on or off, its swatch or
//! process colour), the curve of the tone picked under Curve (the graph, its points as text and
//! the Reset buttons) and Skip Objects with Spot Colors.
//!
//! Fields: `tones` (the effect's, always [`MAX_TONES`] while the dialog is open, the ones after
//! the first off), `skipSpot`, and `__tone`, the tone whose curve shows.

use craft::behavior::ColumnWidth;
use craft::theme::Rgba;
use craft::ui::buttons::Button;
use craft::ui::choice::Checkbox;
use craft::ui::contract::{Bind, Entry, Props as _, Show as _, ShowContainer as _};
use craft::ui::dialog::FieldRefusal;
use craft::ui::display::Picture;
use craft::ui::form::Field;
use craft::ui::layout::empty_cell;
use craft::ui::layout_components::{Grid, Row, Stack};
use craft::ui::list::ThumbAspect;
use craft::ui::patterns::form_dialogs::{CustomContext, DialogFields, FieldValue, Param, ParamKind};
use craft::ui::pickers::Select;
use craft::ui::text::HexField;
use egui::{Response, Ui};
use serde_json::{Map, Value, json};
use vectorcraft_color::Color;
use vectorcraft_color::value::{color_is_finite, hex_with_alpha};
use vectorcraft_effects::addons::duotone::{MAX_CURVE_POINTS, MAX_TONES, tone_curve_points};

use super::effect_adjust::{curve_body, json_value, readable_curve};
// PLAN: assumed `EffectCx` is declared in `effect_params.rs` (ef.C3, effects-w4).
use super::effect_params::EffectCx;
use super::set_rules::set_count_in;
use crate::panels::srgba;

/// A curve's text: linear, inverse.
const LINEAR: &str = "0,0 100,100";
const INVERSE: &str = "0,100 100,0";

/// The dialog-only field that holds the tone whose curve shows.
pub(crate) const TONE: &str = "__tone";

/// A tone row's columns: its switch, color chip, swatch and hex value, each as wide as its widest cell.
const TONE_COLUMNS: [ColumnWidth; 4] = [ColumnWidth::Content; 4];

/// A tone's color, a hex code or a color object; `None` when it has none that reads.
fn read_color(tone: &Value) -> Option<Color> {
    match tone.get("color") {
        Some(Value::String(s)) => Color::from_hex(s),
        Some(v @ Value::Object(_)) => serde_json::from_value(v.clone()).ok(),
        _ => None,
    }
}

/// A tone's colour (black when it has none that reads).
fn tone_color(tone: &Value) -> Color {
    read_color(tone).unwrap_or(Color::BLACK)
}

/// Fills `params["tones"]` up to [`MAX_TONES`] with tones that are off, once, as the dialog opens:
/// the rows write only what the user edits.
pub fn pad_tones(params: &mut Map<String, Value>) {
    let mut tones: Vec<Value> = params.get("tones").and_then(Value::as_array).cloned().unwrap_or_default();
    tones.truncate(MAX_TONES);
    while tones.len() < MAX_TONES {
        tones.push(json!({"color": "#000000", "curve": LINEAR, "active": false}));
    }
    params.insert("tones".into(), Value::Array(tones));
}

/// The key of the row that holds the tones.
pub(crate) const TONES_ROW: &str = "tones";

/// The names of the tones, in order.
pub(crate) fn tone_labels() -> [&'static str; MAX_TONES] {
    [tl!("Tone 1"), tl!("Tone 2"), tl!("Tone 3"), tl!("Tone 4")]
}

/// The tones in `fields`.
fn tones(fields: &DialogFields) -> Vec<Value> {
    match json_value(fields, "tones") {
        Some(Value::Array(tones)) => tones,
        _ => Vec::new(),
    }
}

/// Whether `tone` is a tone the rows can show: a color that reads and has no alpha part, and a curve, swatch and switch
/// of their own kinds where it has them.
fn readable_tone(tone: &Value) -> bool {
    let given = |key: &str, reads: fn(&Value) -> bool| tone.get(key).is_none_or(|v| v.is_null() || reads(v));
    read_color(tone).is_some_and(|color| color_is_finite(&color))
        && !tone["color"].as_str().is_some_and(hex_with_alpha)
        && given("curve", |curve| readable_curve(curve, 100.0, MAX_CURVE_POINTS))
        && given("swatch", Value::is_string)
        && tone.get("active").is_none_or(Value::is_boolean)
}

/// Sets the tones, or the tone whose curve shows, from outside the rows. The tones are a list of at most
/// [`MAX_TONES`] that [`readable_tone`] accepts; those missing are added switched off, as [`pad_tones`] does.
fn set_tones(fields: &mut DialogFields, key: &str, value: Value) -> Result<(), String> {
    if key == TONE {
        return set_count_in(fields, key, &value, (0, MAX_TONES as i64 - 1));
    }
    if !value.as_array().is_some_and(|tones| (1..=MAX_TONES).contains(&tones.len()) && tones.iter().all(readable_tone)) {
        return Err(format!(
            "{}: it takes a list of 1 to {MAX_TONES} tones, each {{color, curve?, swatch?, active?}}",
            FieldRefusal::Rejects(&value).message(key)
        ));
    }
    let mut padded = Map::from_iter([("tones".to_owned(), value)]);
    pad_tones(&mut padded);
    if let Some(tones) = padded.remove("tones") {
        fields.set("tones", FieldValue::Json(tones));
    }
    Ok(())
}

/// The rows of the Duotone dialog: the tones, the curve of one of them and the option.
pub(crate) fn params(cx: &EffectCx, _fields: &DialogFields) -> Vec<Param> {
    let swatches = cx.swatches.clone();
    let profiles = cx.profiles.clone();
    vec![
        Param::custom(TONES_ROW, tl!("Tones"), move |ui, fields, cx| profiles.scoped(|| tones_row(ui, fields, &swatches, cx)))
            .on_set(set_tones)
            .full_width(),
        Param::section(tl!("Curve")),
        Param::custom(TONE, tl!("Curve"), |ui, fields, _| curve_rows(ui, fields)).companions(["tones"]).on_set(set_tones).full_width(),
        Param::new("skipSpot", tl!("Skip Objects with Spot Colors"), ParamKind::bool(false)),
    ]
}

/// A row of cells per tone, so each control stands under the one above it; an edit writes the tones back.
fn tones_row(ui: &mut Ui, fields: &mut DialogFields, swatches: &[(String, Color, bool)], cx: &CustomContext) -> Response {
    let mut tones = tones(fields);
    let labels = tone_labels();
    // The first entry is a process colour, the rest are the document's swatches.
    let mut entries = vec![Entry::new(0usize, tl!("Process Color"))];
    entries.extend(swatches.iter().enumerate().map(|(k, (name, _, _))| Entry::new(k + 1, name.clone())));
    let mut changed = false;
    let shown = Grid::new(&TONE_COLUMNS).show(ui, |ui, _| {
        for (i, tone) in tones.iter_mut().enumerate().take(MAX_TONES) {
            changed |= tone_row(ui, (i, labels.get(i).copied().unwrap_or_default()), tone, swatches, &entries, cx);
        }
    });
    if changed {
        fields.set("tones", FieldValue::Json(Value::Array(tones)));
    }
    shown.output
}

/// Tone `i`'s (named `name`) cells of [`TONE_COLUMNS`]: its switch, color chip, swatch (or Process Color) and, as a
/// process color, its hex value. Returns whether it edited `tone`.
fn tone_row(
    ui: &mut Ui,
    (i, name): (usize, &'static str),
    tone: &mut Value,
    swatches: &[(String, Color, bool)],
    entries: &[Entry<usize>],
    cx: &CustomContext,
) -> bool {
    let color = tone_color(tone);
    let active = tone.get("active").and_then(Value::as_bool).unwrap_or(true);
    let swatch = tone.get("swatch").and_then(Value::as_str).filter(|s| !s.is_empty());
    let selected = swatch.and_then(|s| swatches.iter().enumerate().find(|(_, (name, _, _))| name == s));
    let picked = selected.map_or(0, |(k, _)| k + 1);
    let spot = selected.is_some_and(|(_, (_, _, spot))| *spot);
    let shown = srgba(&color);
    let chip = if !spot && matches!(color, Color::Rgb { .. } | Color::Lab { .. }) {
        egui::Color32::from(cx.drawn_color(shown))
    } else {
        egui::Color32::from(shown)
    };
    let hex = Rgba::from_hex(&format!("#{}", color.to_hex().trim_start_matches('#'))).unwrap_or(Rgba::BLACK);
    let (mut set_active, mut set_pick, mut set_hex) = (None, None, None);
    if let Some(on) = Checkbox::new(Bind::given(active)).label(name).id_salt(("tone-on", i)).show(ui).value() {
        set_active = Some(*on);
    }
    Picture::painter("", ThumbAspect::SQUARE, move |cx, rect| cx.data_shapes([egui::Shape::rect_filled(rect, 0.0, chip)])).show(ui);
    if let Some(k) = Select::new(name, Bind::given(picked), entries).id_salt(("tone-swatch", i)).show(ui).events.committed() {
        set_pick = Some(*k);
    }
    if picked == 0 {
        Field::new(name).side(HexField::hash_label()).id_salt(("tone-hex", i)).show(ui, |ui, _| {
            if let Some(c) = HexField::hex(name, Bind::given(hex)).id_salt(("tone-hex-digits", i)).show(ui).value() {
                set_hex = Some(*c);
            }
        });
    } else {
        empty_cell(ui);
    }
    let changed = set_active.is_some() || set_pick.is_some() || set_hex.is_some();
    let Some(t) = tone.as_object_mut() else { return false };
    if let Some(on) = set_active {
        t.insert("active".into(), json!(on));
    }
    if let Some(k) = set_pick {
        match k.checked_sub(1).and_then(|k| swatches.get(k)) {
            Some((name, c, _)) => {
                t.insert("swatch".into(), json!(name));
                t.insert("color".into(), serde_json::to_value(c).unwrap_or(Value::Null));
            }
            None => {
                t.remove("swatch");
            }
        }
    }
    if let Some(Rgba([r, g, b, _])) = set_hex {
        t.insert("color".into(), typed_color([r, g, b]));
        t.remove("swatch");
    }
    changed
}

/// The `color` of a tone whose hex field holds `rgb`, a display color as the field shows it: its hex code when the
/// document's RGB space gives those numbers that color, else the color in that space.
fn typed_color(rgb: [u8; 3]) -> Value {
    let color = Color::from_display_rgb(rgb.map(|v| f32::from(v) / 255.0));
    let [r, g, b] = rgb;
    if color == Color::rgb8(r, g, b) { json!(format!("#{r:02x}{g:02x}{b:02x}")) } else { json!(color) }
}

/// The picked tone's curve: which tone, the graph with its points as text, and Reset to Linear or to
/// Inverse.
fn curve_rows(ui: &mut Ui, fields: &mut DialogFields) -> Response {
    let picked = (fields.int(TONE).unwrap_or(0).max(0) as usize).min(MAX_TONES - 1);
    let mut tones = tones(fields);
    let pts = tone_curve_points(tones.get(picked).and_then(|t| t.get("curve")));
    let entries: Vec<Entry<usize>> = tone_labels().into_iter().enumerate().map(|(i, label)| Entry::new(i, label)).collect();
    let (mut set_tone, mut set_curve) = (None, None);
    let shown = Stack::new().fill_width().show(ui, |ui, _| {
        Field::new(tl!("Curve")).show(ui, |ui, _| {
            if let Some(i) = Select::new(tl!("Curve"), Bind::given(picked), &entries).id_salt("curve-tone").show(ui).events.committed() {
                set_tone = Some(*i);
            }
        });
        // Duotone uses the shared graph and text controls for a curve stored inside a tone.
        set_curve = curve_body(ui, 100, MAX_CURVE_POINTS, &pts).1;
        Row::new().show(ui, |ui, _| {
            for (label, curve) in [(tl!("Reset to Linear"), LINEAR), (tl!("Reset to Inverse"), INVERSE)] {
                if Button::new(label).id_salt(curve).show(ui).clicked() {
                    set_curve = Some(curve.to_owned());
                }
            }
        });
    });
    if let Some(i) = set_tone {
        fields.set(TONE, i as i64);
    }
    if let Some(curve) = set_curve
        && let Some(t) = tones.get_mut(picked).and_then(Value::as_object_mut)
    {
        t.insert("curve".into(), json!(curve));
        fields.set("tones", FieldValue::Json(Value::Array(tones)));
    }
    shown.output
}

/// What the interface's tests read of this module.
#[cfg(any(test, feature = "testing"))]
pub mod testing {
    use super::{Color, MAX_TONES, Value};

    /// `INVERSE` of this module.
    pub const INVERSE: &str = super::INVERSE;

    /// `LINEAR` of this module.
    pub const LINEAR: &str = super::LINEAR;

    /// `TONE` of this module.
    pub const TONE: &str = super::TONE;

    /// `tone_color` of this module.
    pub fn tone_color(tone: &Value) -> Color {
        super::tone_color(tone)
    }

    /// `tone_labels` of this module.
    pub fn tone_labels() -> [&'static str; MAX_TONES] {
        super::tone_labels()
    }
}
