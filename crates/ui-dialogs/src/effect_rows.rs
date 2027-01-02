//! The parameter rows of the effects whose dialogs are more than the generic list: Transform, Zig Zag, Roughen,
//! Tweak, Pucker & Bloat, Scribble, Drop Shadow, Film Grain, Glass, Texturizer, Rough Pastels, the Pathfinder
//! effects and Radial Blur. Each builder runs every pass; a row that depends on one other value says so with
//! `visible_when`/`enabled_when`, one that depends on several branches here.

use std::ops::RangeInclusive;

use craft::behavior::{EditEvent, Mixed};
use craft::ui::choice::{Radio, RadioGroup};
use craft::ui::contract::{Bind, Entry, Props as _, Show as _, ShowContainer as _, clicked};
use craft::ui::dialog::FieldRefusal;
use craft::ui::layout_components::{Row, Stack};
use craft::ui::patterns::form_dialogs::{DialogFields, FieldValue, Param, ParamKind};
use craft::ui::pickers::Select;
use craft::ui::primitives::ContentPainterCx;
use craft::ui::runtime::env::{Label, LengthUnits, UnitKind};
use craft::ui::runtime::requests::PathKind;
use craft::ui::text::{NumberField, StepArrows};
use craft::ui::value_drag::{PointPicker, SliderScale};
use egui::{Rect, Stroke, pos2};
use serde_json::{Map, Value};

use super::effect_params::{EffectCx, FILM_GRAIN_FIELDS, GLASS, SHADES, choices, generic, glass_textures, texturizer_textures};
use super::set_rules::SetRule;
use super::tool_options::set_reference;
use super::transform_each::{self, ScaleLink};
use super::{duotone, effect_adjust, form};

/// A translated label; the literal stays visible to the string catalog.
macro_rules! lbl {
    ($s:literal) => {
        Label::from(tl!($s).to_string())
    };
}

/// A label of a catalog entry whose text is data (a table of choices).
fn data_label(text: &str) -> Label {
    Label::from(tl!(text).to_string())
}

/// A whole-number slider row over `0..=100` percent.
fn percent_range(key: &str, label: Label, default: f64) -> Param {
    count_range(key, label, default).unit(UnitKind::Percent)
}

/// A whole-number slider row over `0..=100` with no unit after the number.
fn count_range(key: &str, label: Label, default: f64) -> Param {
    Param::new(key, label, ParamKind::range(0.0, 100.0, default, SliderScale::Linear)).decimals(0)
}

/// The row of `key` for either unit of a Relative/Absolute pair: a share of the object's size, or a distance in the
/// document unit.
fn sized_row(key: &str, label: Label, default: f64, relative: bool, lengths: LengthUnits) -> Param {
    if relative {
        percent_range(key, label, default)
    } else {
        Param::number(key, label, default, 1.0, 0).bounds(Some(0.0), Some(100.0)).length(lengths)
    }
}

/// The Relative/Absolute choice over the flag `relative` that decides the unit of the rows above it: its two ids are
/// the flag's JSON values, which `form::json_of` writes back as a bool.
pub(crate) fn relative_radio(label: impl Into<Label>, default: bool) -> Param {
    let options = vec![("true".to_owned(), lbl!("Relative")), ("false".to_owned(), lbl!("Absolute"))];
    Param::new("relative", label, ParamKind::radio(options, Some(default.to_string()))).options_in_row()
}

/// Whether the pair's rows are shares of the object's size.
pub(crate) fn is_relative(fields: &DialogFields) -> bool {
    fields.text("relative").is_none_or(|id| id == "true")
}

/// The key of the row that holds Transform's Scale, Move and Rotate groups.
const TRANSFORM_ROW: &str = "transform";

/// Companion field set to `true` when the user interacts with Transform's `Stacking Order:` row,
/// so choosing `Below` still sends `"stackOrder": "below"` even when the opening value is `"below"`.
pub const STACK_ORDER_CHOSEN: &str = "stackOrderChosen";

/// Transform's `Stacking Order:` radio row (`Below` / `Above`), recording [`STACK_ORDER_CHOSEN`]
/// whenever the user picks either option via pointer, keyboard, or `ui.dialog.set`.
fn stack_order_param(cx: &EffectCx) -> Param {
    let options: Vec<(String, Label)> = choices(&cx.id, "stackOrder")
        .unwrap_or_default()
        .iter()
        .map(|(label, value)| ((*value).to_owned(), Label::from(crate::i18n::tr_ctx(crate::i18n::current(), "effect", label).to_string())))
        .collect();
    Param::custom("stackOrder", lbl!("Stacking Order:"), move |ui, fields, _| {
        let held = fields.text("stackOrder").filter(|v| matches!(*v, "below" | "above")).unwrap_or("below").to_owned();
        let mut picked = None;
        let group = RadioGroup::new(lbl!("Stacking Order:"), Bind::given(held)).show(ui, |ui, _| {
            Row::new().show(ui, |ui, _| {
                for (value, label) in &options {
                    if clicked(&Radio::new(value.clone()).label(label.clone()).show(ui)) {
                        picked = Some(value.clone());
                    }
                }
            });
        });
        if let Some(value) = group.output.events.committed().cloned().or(picked) {
            fields.set("stackOrder", value);
            fields.set(STACK_ORDER_CHOSEN, true);
        }
        group.output.response
    })
    .companions([STACK_ORDER_CHOSEN])
    .opens_with("below")
    .on_set(|fields, key, value| match key {
        "stackOrder" => {
            let s = value.as_str().filter(|s| matches!(*s, "below" | "above")).ok_or_else(|| FieldRefusal::Rejects(&value).message(key))?;
            fields.set("stackOrder", s);
            fields.set(STACK_ORDER_CHOSEN, true);
            Ok(())
        }
        _ => Err(FieldRefusal::Unknown.message(key)),
    })
}

/// Transform: Transform Each's rows, the options, Copies, Stacking Order, the reflections and the reference point.
pub(crate) fn transform(cx: &EffectCx, _fields: &DialogFields) -> Vec<Param> {
    let lengths = cx.lengths;
    vec![
        Param::custom(TRANSFORM_ROW, lbl!("Transform"), move |ui, fields, cx| {
            let shown = transform_each::rows(ui, fields, lengths, ScaleLink::None, transform_each::STANDARD_MOVE_LIMIT);
            cx.unparsed(crate::range_note::holds_ok(ui));
            shown
        })
        .companions(["scaleH", "scaleV", "moveH", "moveV", "rotate"])
        // The row's own key holds no value.
        .on_set(|fields, key, value| match key {
            TRANSFORM_ROW => Err(FieldRefusal::Unknown.message(key)),
            _ => transform_each::set_group_number(fields, key, value),
        })
        .full_width(),
        Param::section(lbl!("Options")),
        Param::new("objects", lbl!("Transform Objects"), ParamKind::bool(true)),
        Param::new("patterns", lbl!("Transform Patterns"), ParamKind::bool(false)),
        Param::new("strokes", lbl!("Scale Strokes & Effects"), ParamKind::bool(false)),
        Param::new("copies", lbl!("Copies:"), ParamKind::int(Some(0), Some(1000), 0)),
        stack_order_param(cx),
        Param::new("reflectX", lbl!("Reflect X"), ParamKind::bool(false)),
        Param::new("reflectY", lbl!("Reflect Y"), ParamKind::bool(false)),
        Param::new("random", lbl!("Random"), ParamKind::bool(false)),
        Param::custom("reference", lbl!("Reference Point"), |ui, fields, _| transform_each::reference_point(ui, fields)).on_set(set_reference),
    ]
}

/// Zig Zag and Roughen.
pub(crate) fn distort(cx: &EffectCx, fields: &DialogFields) -> Vec<Param> {
    let roughen = cx.id == "distort.roughen";
    let second = if roughen {
        count_range("detail", lbl!("Detail:"), 10.0).unit(UnitKind::PerInch)
    } else {
        count_range("ridges", lbl!("Ridges per segment:"), 4.0)
    };
    let points: Vec<(String, Label)> = choices(&cx.id, "points")
        .unwrap_or_default()
        .iter()
        .map(|(label, value)| ((*value).to_owned(), Label::from(crate::i18n::tr_ctx(crate::i18n::current(), "effect", label).to_string())))
        .collect();
    vec![
        Param::section(lbl!("Options")),
        sized_row("size", lbl!("Size:"), if roughen { 5.0 } else { 10.0 }, is_relative(fields), cx.lengths),
        second,
        relative_radio(Label::Empty, true),
        Param::new(
            "points",
            Label::from(crate::i18n::tr_ctx(crate::i18n::current(), "effect", "Points").to_string()),
            ParamKind::radio(points, None),
        )
        .options_in_row(),
    ]
}

/// Tweak.
pub(crate) fn tweak(cx: &EffectCx, fields: &DialogFields) -> Vec<Param> {
    let relative = is_relative(fields);
    vec![
        Param::section(lbl!("Amount")),
        sized_row("h", lbl!("Horizontal:"), 10.0, relative, cx.lengths),
        sized_row("v", lbl!("Vertical:"), 10.0, relative, cx.lengths),
        relative_radio(Label::Empty, true),
        Param::section(lbl!("Modify")),
        Param::new("anchors", lbl!("Anchor Points"), ParamKind::bool(true)),
        Param::new("in", lbl!("\"In\" Control Points"), ParamKind::bool(false)),
        Param::new("out", lbl!("\"Out\" Control Points"), ParamKind::bool(false)),
    ]
}

/// Pucker & Bloat: one slider from Pucker to Bloat.
pub(crate) fn pucker_bloat(_cx: &EffectCx, _fields: &DialogFields) -> Vec<Param> {
    vec![
        Param::new("amount", lbl!("Amount:"), ParamKind::range(-200.0, 200.0, 0.0, SliderScale::Linear))
            .unit(UnitKind::Percent)
            .marks_labelled([(-200.0, lbl!("Pucker")), (200.0, lbl!("Bloat"))]),
    ]
}

/// The id of the Settings preset the values match, `custom` when none does.
fn scribble_setting(fields: &DialogFields) -> &'static str {
    let values: Map<String, Value> = fields.iter().filter_map(|(k, v)| Some((k.to_owned(), serde_json::to_value(v).ok()?))).collect();
    vectorcraft_effects::scribble_setting_id(&Value::Object(values)).unwrap_or("custom")
}

/// The values of the Settings preset `id`; `None` for `custom` and for an id that names none.
fn scribble_preset(id: &str) -> Option<&'static Map<String, Value>> {
    vectorcraft_effects::scribble_settings().iter().find(|p| p.id == id)?.params.as_object()
}

/// Writes the values of a preset to the rows that hold them.
fn fill_rows(fields: &mut DialogFields, preset: &Map<String, Value>) {
    for (key, value) in preset {
        if let Ok(value) = serde_json::from_value::<FieldValue>(value.clone()) {
            fields.set(key.as_str(), value);
        }
    }
}

/// Scribble: a Settings menu whose pick fills the other rows, then the effect's own rows.
pub(crate) fn scribble(cx: &EffectCx, fields: &DialogFields) -> Vec<Param> {
    let settings = Param::custom("__scribbleSetting", lbl!("Settings"), |ui, fields, _| {
        let presets = vectorcraft_effects::scribble_settings();
        let entries: Vec<Entry<String>> = presets
            .iter()
            .map(|p| Entry::new(p.id.to_owned(), data_label(p.label)))
            .chain([Entry::new("custom".to_owned(), lbl!("Custom"))])
            .collect();
        let picked = Select::new(lbl!("Settings"), Bind::given(scribble_setting(fields).to_owned()), &entries).show(ui);
        // The rows as the gesture found them, which a cancel puts back; Custom rows match no preset that could refill them.
        let start = picked.response.id.with("rows before");
        let saved = picked.events.ended().is_some().then(|| ui.data_mut(|d| d.remove_temp::<DialogFields>(start))).flatten();
        if picked.events.began() {
            let rows = fields.clone();
            ui.data_mut(|d| d.insert_temp(start, rows));
        }
        if let Some(before) = saved.filter(|_| picked.events.cancel_reason().is_some()) {
            for key in presets.first().and_then(|p| p.params.as_object()).into_iter().flat_map(|rows| rows.keys()) {
                match before.get(key) {
                    Some(value) => fields.set(key.as_str(), value.clone()),
                    None => {
                        fields.remove(key);
                    }
                }
            }
        } else if let Some(id) = picked.events.landed().cloned()
            && let Some(preset) = scribble_preset(&id)
        {
            fill_rows(fields, preset);
        }
        picked.response
    })
    .on_set(|fields, key, value| {
        let id = value.as_str().unwrap_or_default();
        if let Some(preset) = scribble_preset(id) {
            fill_rows(fields, preset);
        } else if id != scribble_setting(fields) {
            // Custom is the menu's answer to rows that match no setting: it names no values of its own.
            return Err(FieldRefusal::Rejects(&value).message(key));
        }
        Ok(())
    });
    std::iter::once(settings).chain(generic(cx, fields)).collect()
}

/// Drop Shadow: the generic rows with step arrows, then the Color/Darkness choice and its two fields.
pub(crate) fn drop_shadow(cx: &EffectCx, fields: &DialogFields) -> Vec<Param> {
    let shades = SHADES.iter().map(|(label, value)| ((*value).to_owned(), data_label(label))).collect();
    let rows = generic(cx, fields).into_iter().filter_map(|p| match p.key.as_str() {
        "shade" | "color" | "darkness" => None,
        "opacity" => Some(p.bounds(Some(0.0), Some(100.0)).unit(UnitKind::Percent).step_arrows(StepArrows::Leading)),
        "x" | "y" | "blur" => Some(p.step_arrows(StepArrows::Leading)),
        _ => Some(p),
    });
    rows.chain([
        Param::new("shade", Label::Empty, ParamKind::radio(shades, None)),
        Param::new("color", lbl!("Color"), ParamKind::color(None)).enabled_when("shade", "color").under_option("color"),
        Param::number("darkness", lbl!("Darkness"), 100.0, 1.0, 0)
            .bounds(Some(0.0), Some(100.0))
            .unit(UnitKind::Percent)
            .step_arrows(StepArrows::Leading)
            .enabled_when("shade", "darkness")
            .under_option("darkness"),
    ])
    .collect()
}

/// Film Grain: one whole-number slider for each of its controls.
pub(crate) fn film_grain(_cx: &EffectCx, _fields: &DialogFields) -> Vec<Param> {
    FILM_GRAIN_FIELDS
        .iter()
        .map(|(key, label, max)| Param::new(*key, data_label(label), ParamKind::range(0.0, *max, 0.0, SliderScale::Linear)).decimals(0))
        .collect()
}

/// Sets Glass' texture from outside its row.
fn set_glass_texture(fields: &mut DialogFields, key: &str, value: Value) -> Result<(), String> {
    set_texture(fields, key, &value, glass_textures)
}

/// Sets Texturizer's or Rough Pastels' texture from outside its row.
fn set_texturizer_texture(fields: &mut DialogFields, key: &str, value: Value) -> Result<(), String> {
    set_texture(fields, key, &value, texturizer_textures)
}

/// Sets a texture menu ID, ignoring case, or sets the image from a stored string or an image source object.
/// A null image is refused, because `effect.setParams` cannot take a stored image out of an effect. The texture
/// selection is its own field.
fn set_texture(fields: &mut DialogFields, key: &str, value: &Value, menu: fn(bool) -> form::Choices) -> Result<(), String> {
    use vectorcraft_effects::pixel::{TEXTURE_IMAGE, texture};
    let refused = || FieldRefusal::Rejects(value).message(key);
    if key != TEXTURE_IMAGE {
        // Loaded too when there is no image yet: a call that sets both can give the image after it.
        let table = menu(true);
        let id = value.as_str().and_then(|text| table.iter().find(|(_, id)| id.eq_ignore_ascii_case(text)));
        fields.set(key, id.ok_or_else(refused)?.1);
    } else if value.is_object() {
        let stored = vectorcraft_engine::cmd::read_texture_image(value, "ui.dialog.set").map_err(|e| format!("`{key}`: {e}"))?;
        fields.set(key, stored);
    } else {
        fields.set(key, value.as_str().filter(|image| texture(image).is_some()).ok_or_else(refused)?);
    }
    Ok(())
}

/// Glass, Texturizer and Rough Pastels: the Texture menu with the loaded texture's size, a path to load one from,
/// then the other rows. The list does not depend on the values, so one list serves the dialog and the gallery.
pub(crate) fn textured(cx: &EffectCx, fields: &DialogFields) -> Vec<Param> {
    use vectorcraft_effects::pixel::{TEXTURE_IMAGE, texture};
    let menu: fn(bool) -> form::Choices = if cx.id == GLASS { glass_textures } else { texturizer_textures };
    let exts: Vec<String> = vectorcraft_engine::cmd::fileio::read_formats()
        .filter(|f| f.raster)
        .flat_map(|f| vectorcraft_engine::cmd::fileio::read_extensions(f).iter().map(|e| e.to_string()))
        .collect();
    let exts: Vec<&str> = exts.iter().map(String::as_str).collect();
    let picker = Param::custom("texture", lbl!("Texture:"), move |ui, fields, cx| {
        let size = fields.text(TEXTURE_IMAGE).and_then(texture).map(|t| t.size());
        let table = menu(size.is_some());
        let entries: Vec<Entry<String>> = table.iter().map(|(label, value)| Entry::new((*value).to_owned(), data_label(label))).collect();
        let current = fields.text("texture").unwrap_or_default();
        let current = table.iter().find(|(_, value)| value.eq_ignore_ascii_case(current)).map_or("", |(_, value)| *value).to_owned();
        let mut picked = None;
        let shown = Row::new().show(ui, |ui, _| {
            picked = Some(Select::new(lbl!("Texture"), Bind::given(current.clone()), &entries).show(ui));
            if let Some((w, h)) = size {
                craft::ui::display::Text::new(format!("{w} × {h} px")).show(ui);
            }
        });
        let Some(picked) = picked else { return shown.output };
        if let Some(id) = picked.events.landed().cloned() {
            fields.set("texture", id);
        }
        // The pick is an edit of the rows, which the Appearance panel's editor applies.
        cx.gesture(&picked.events);
        picked.response
    })
    .companions([TEXTURE_IMAGE])
    .on_set(if cx.id == GLASS { set_glass_texture as SetRule } else { set_texturizer_texture });
    let own = ["texture", "texturePath", TEXTURE_IMAGE];
    [picker, Param::new("texturePath", lbl!("Texture File"), ParamKind::text("")).browse(PathKind::open_file(&exts))]
        .into_iter()
        .chain(generic(cx, fields).into_iter().filter(|p| !own.contains(&p.key.as_str())))
        .collect()
}

/// The Pathfinder effects: Soft Mix's Mixing Rate where it has one, then the Pathfinder Options.
pub(crate) fn pathfinder(cx: &EffectCx, fields: &DialogFields) -> Vec<Param> {
    let own: Vec<Param> = if super::effect::has_only_pathfinder_options(&cx.id) {
        Vec::new()
    } else {
        generic(cx, fields).into_iter().filter(|p| !vectorcraft_effects::PATHFINDER_OPTION_KEYS.contains(&p.key.as_str())).collect()
    };
    own.into_iter().chain(super::pathfinder_options::params()).collect()
}

/// A Blur Center coordinate kept to a hundredth of a percent of the box.
fn center_round(x: f64) -> f64 {
    (x * 1e4).round() / 1e4
}

/// Holds Radial Blur's centre inside the object's bounds, once, where the dialog opens, so OK sends the centre the
/// box shows.
pub fn clamp_blur_center(params: &mut Map<String, Value>) {
    for key in ["centerX", "centerY"] {
        if let Some(v) = params.get(key).and_then(Value::as_f64) {
            params.insert(key.into(), Value::from(v.clamp(0.0, 1.0)));
        }
    }
}

/// Whether an event leaves its control's gesture running.
fn runs<T>(event: Option<&EditEvent<T>>) -> bool {
    matches!(event, Some(EditEvent::Begin { .. } | EditEvent::Update { .. }))
}

/// Paints Radial Blur's pattern about the centre: rays for Zoom, rings for Spin.
fn blur_pattern(cx: &ContentPainterCx, rect: Rect, center: [f64; 2], zoom: bool) {
    let at = pos2(rect.left() + center[0] as f32 * rect.width(), rect.top() + center[1] as f32 * rect.height());
    let stroke = Stroke::new(1.0, cx.ink().gamma_multiply(0.4));
    let reach = rect.width() * std::f32::consts::SQRT_2;
    if zoom {
        for k in 0..24 {
            let a = k as f32 * std::f32::consts::TAU / 24.0;
            let dir = egui::vec2(a.cos(), a.sin());
            cx.painter.line_segment([at + dir * 6.0, at + dir * reach], stroke);
        }
    } else {
        for k in 1..=12 {
            cx.painter.circle_stroke(at, k as f32 * reach / 12.0, stroke);
        }
    }
}

/// The key of Radial Blur's Blur Center row.
const BLUR_CENTER_ROW: &str = "__blurCenter";

/// The labels of the fields beside the Blur Center box.
fn blur_center_labels() -> [&'static str; 2] {
    [tl!("Horizontal"), tl!("Vertical")]
}

/// The labels of the settings in the custom row `key`, in the current language, where one row holds more than its own
/// label names: the sides and angle of Transform, the fields of Radial Blur's Blur Center, the tones of Duotone and the
/// graph and points of a curve.
pub(crate) fn labels_inside(key: &str) -> Option<Vec<String>> {
    match key {
        effect_adjust::CURVE_ROW | duotone::TONE => Some(effect_adjust::curve_labels().map(str::to_owned).to_vec()),
        TRANSFORM_ROW => Some(transform_each::setting_labels()),
        duotone::TONES_ROW => Some(duotone::tone_labels().map(str::to_owned).to_vec()),
        BLUR_CENTER_ROW => Some(std::iter::once(tl!("Blur Center")).chain(blur_center_labels()).map(str::to_owned).collect()),
        _ => None,
    }
}

/// Radial Blur: Amount, Blur Method and Quality, then the Blur Center box with its Horizontal and Vertical fields.
pub(crate) fn radial_blur(cx: &EffectCx, fields: &DialogFields) -> Vec<Param> {
    let center = Param::custom(BLUR_CENTER_ROW, lbl!("Blur Center"), |ui, fields, _| {
        let c = [fields.number("centerX").unwrap_or(0.5).clamp(0.0, 1.0), fields.number("centerY").unwrap_or(0.5).clamp(0.0, 1.0)];
        let zoom = fields.text("method").is_some_and(|m| m.eq_ignore_ascii_case("zoom"));
        let mut next = c;
        let (mut running, mut committed) = ([false; 2], [false; 2]);
        let unit: RangeInclusive<f64> = 0.0..=1.0;
        let row = Row::new().show(ui, |ui, _| {
            let picker = PointPicker::new(Bind::given([Mixed::Same(c[0]), Mixed::Same(c[1])]), unit.clone(), unit.clone())
                .label(lbl!("Blur Center"))
                .id_salt("point")
                .backdrop(move |cx: &ContentPainterCx, rect: Rect| blur_pattern(cx, rect, c, zoom))
                .show(ui);
            running.fill(runs(picker.events.last()));
            committed.fill(picker.events.committed().is_some());
            if let Some([Mixed::Same(x), Mixed::Same(y)]) = picker.events.landed().cloned() {
                next = [x, y];
            }
            Stack::new().show(ui, |ui, _| {
                for (axis, label) in blur_center_labels().into_iter().enumerate() {
                    let shown = NumberField::new(label, Bind::given(Some(c[axis] * 100.0)))
                        .unit("%")
                        .range(0.0..=100.0)
                        .commit_decimals(1)
                        .id_salt(axis)
                        .show(ui);
                    running[axis] |= runs(shown.edit.events.last());
                    committed[axis] |= shown.edit.events.committed().is_some();
                    if let Some(v) = shown.edit.events.landed().cloned().flatten() {
                        next[axis] = v / 100.0;
                    }
                }
            });
        });
        // Only a committed value is rounded. While a drag or typing runs, the rows hold the exact value it proposes (the
        // control takes a rounded value for a change made outside it and ends the gesture), and a cancel puts back the
        // exact value from before. A number field commits only its own coordinate; the point picker commits both.
        for (axis, key) in ["centerX", "centerY"].into_iter().enumerate() {
            if next[axis] != c[axis] || committed[axis] {
                let v = next[axis].clamp(0.0, 1.0);
                fields.set(key, if committed[axis] && !running[axis] { center_round(v) } else { v });
            }
        }
        row.output
    })
    .companions(["centerX", "centerY"])
    // The row's own key holds no value.
    .on_set(|fields, key, value| {
        if key == BLUR_CENTER_ROW {
            return Err(FieldRefusal::Unknown.message(key));
        }
        let share = value.as_f64().filter(|share| (0.0..=1.0).contains(share)).ok_or_else(|| FieldRefusal::Rejects(&value).message(key))?;
        fields.set(key, share);
        Ok(())
    });
    let rows = generic(cx, fields).into_iter().filter(|p| !matches!(p.key.as_str(), "centerX" | "centerY"));
    rows.chain([center]).collect()
}

/// Vector Bevel (Effect › Stylize › Vector Bevel…).
pub(crate) fn vector_bevel(cx: &EffectCx, _fields: &DialogFields) -> Vec<Param> {
    let profiles: Vec<(String, Label)> =
        vectorcraft_effects::vector_bevel::PROFILES.iter().map(|(id, label)| ((*id).to_owned(), data_label(label))).collect();
    let directions = vec![("inside".to_owned(), lbl!("To Inside")), ("outside".to_owned(), lbl!("To Outside"))];
    let joins = vec![("miter".to_owned(), lbl!("Miter")), ("round".to_owned(), lbl!("Round")), ("bevel".to_owned(), lbl!("Bevel"))];
    vec![
        Param::section(lbl!("Bevel")),
        Param::new("profile", lbl!("Profile:"), ParamKind::choice(profiles, Some("flat".into()))),
        Param::new("direction", lbl!("Direction:"), ParamKind::radio(directions, Some("inside".into()))).options_in_row(),
        Param::new("join", lbl!("Corner Join:"), ParamKind::radio(joins, Some("miter".into()))).options_in_row(),
        Param::number("size", lbl!("Size:"), 12.0, 1.0, 1).bounds(Some(0.1), Some(500.0)).length(cx.lengths),
        Param::new("depth", lbl!("Depth:"), ParamKind::range(1.0, 100.0, 100.0, SliderScale::Linear)).unit(UnitKind::Percent).decimals(0),
        Param::section(lbl!("Lighting")),
        Param::new("lightAngle", lbl!("Angle:"), ParamKind::range(-180.0, 180.0, 135.0, SliderScale::Linear)).unit(UnitKind::Degrees).decimals(0),
        Param::new("lightElevation", lbl!("Elevation:"), ParamKind::range(0.0, 90.0, 35.0, SliderScale::Linear)).unit(UnitKind::Degrees).decimals(0),
        percent_range("contrast", lbl!("Contrast:"), 70.0),
        percent_range("highlight", lbl!("Highlight:"), 55.0),
        Param::new("steps", lbl!("Smoothness Steps:"), ParamKind::int(Some(1), Some(32), 8)),
    ]
}

/// What the interface's tests read of this module.
#[cfg(any(test, feature = "testing"))]
pub mod testing {
    use super::{DialogFields, EffectCx, Param};

    /// `center_round` of this module.
    pub fn center_round(x: f64) -> f64 {
        super::center_round(x)
    }

    /// `distort` of this module.
    pub fn distort(cx: &EffectCx, fields: &DialogFields) -> Vec<Param> {
        super::distort(cx, fields)
    }
}
