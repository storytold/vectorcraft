//! The parameter rows of the effects whose dialogs are more than the generic list: Transform, Zig Zag, Roughen,
//! Tweak, Pucker & Bloat, Scribble, Drop Shadow, Film Grain, Glass, Texturizer, Rough Pastels, the Pathfinder
//! effects and Radial Blur. Each builder runs every pass; a row that depends on one other value says so with
//! `visible_when`/`enabled_when`, one that depends on several branches here.

use std::ops::RangeInclusive;

use craft::behavior::{EditEvent, Mixed};
use craft::ui::contract::{Bind, Entry, Props as _, Show as _, ShowContainer as _};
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
pub(super) fn relative_radio(label: impl Into<Label>, default: bool) -> Param {
    let options = vec![("true".to_owned(), lbl!("Relative")), ("false".to_owned(), lbl!("Absolute"))];
    Param::new("relative", label, ParamKind::radio(options, Some(default.to_string()))).options_in_row()
}

/// Whether the pair's rows are shares of the object's size.
pub(super) fn is_relative(fields: &DialogFields) -> bool {
    fields.text("relative").is_none_or(|id| id == "true")
}

/// The key of the row that holds Transform's Scale, Move and Rotate groups.
const TRANSFORM_ROW: &str = "transform";

/// Transform: Transform Each's rows, the options, Copies, the reflections and the reference point.
pub(super) fn transform(cx: &EffectCx, _fields: &DialogFields) -> Vec<Param> {
    let lengths = cx.lengths;
    vec![
        Param::custom(TRANSFORM_ROW, lbl!("Transform"), move |ui, fields, _| {
            transform_each::rows(ui, fields, lengths, ScaleLink::None, transform_each::STANDARD_MOVE_LIMIT)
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
        Param::new("reflectX", lbl!("Reflect X"), ParamKind::bool(false)),
        Param::new("reflectY", lbl!("Reflect Y"), ParamKind::bool(false)),
        Param::new("random", lbl!("Random"), ParamKind::bool(false)),
        Param::custom("reference", lbl!("Reference Point"), |ui, fields, _| transform_each::reference_point(ui, fields)).on_set(set_reference),
    ]
}

/// Zig Zag and Roughen.
pub(super) fn distort(cx: &EffectCx, fields: &DialogFields) -> Vec<Param> {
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
pub(super) fn tweak(cx: &EffectCx, fields: &DialogFields) -> Vec<Param> {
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
pub(super) fn pucker_bloat(_cx: &EffectCx, _fields: &DialogFields) -> Vec<Param> {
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

/// Scribble: a Settings menu whose pick fills the other rows, then the effect's own rows.
pub(super) fn scribble(cx: &EffectCx, fields: &DialogFields) -> Vec<Param> {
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
            && let Some(preset) = presets.iter().find(|p| p.id == id).and_then(|p| p.params.as_object())
        {
            for (key, value) in preset {
                if let Ok(value) = serde_json::from_value::<FieldValue>(value.clone()) {
                    fields.set(key.as_str(), value);
                }
            }
        }
        picked.response
    });
    std::iter::once(settings).chain(generic(cx, fields)).collect()
}

/// Drop Shadow: the generic rows with step arrows, then the Color/Darkness choice and its two fields.
pub(super) fn drop_shadow(cx: &EffectCx, fields: &DialogFields) -> Vec<Param> {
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
pub(super) fn film_grain(_cx: &EffectCx, _fields: &DialogFields) -> Vec<Param> {
    FILM_GRAIN_FIELDS
        .iter()
        .map(|(key, label, max)| Param::new(*key, data_label(label), ParamKind::range(0.0, *max, 0.0, SliderScale::Linear)).decimals(0))
        .collect()
}

/// Glass, Texturizer and Rough Pastels: the Texture menu with the loaded texture's size, a path to load one from,
/// then the other rows. The list does not depend on the values, so one list serves the dialog and the gallery.
pub(super) fn textured(cx: &EffectCx, fields: &DialogFields) -> Vec<Param> {
    use vectorcraft_effects::pixel::{TEXTURE_IMAGE, texture};
    let menu: fn(bool) -> form::Choices = if cx.id == GLASS { glass_textures } else { texturizer_textures };
    let exts: Vec<String> = vectorcraft_engine::cmd::fileio::FORMATS
        .iter()
        .filter(|f| f.read && f.raster)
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
    .companions([TEXTURE_IMAGE]);
    let own = ["texture", "texturePath", TEXTURE_IMAGE];
    [picker, Param::new("texturePath", lbl!("Texture File"), ParamKind::text("")).browse(PathKind::open_file(&exts))]
        .into_iter()
        .chain(generic(cx, fields).into_iter().filter(|p| !own.contains(&p.key.as_str())))
        .collect()
}

/// The Pathfinder effects: Soft Mix's Mixing Rate where it has one, then the Pathfinder Options.
pub(super) fn pathfinder(cx: &EffectCx, fields: &DialogFields) -> Vec<Param> {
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
pub(super) fn clamp_blur_center(params: &mut Map<String, Value>) {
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
pub(super) fn labels_inside(key: &str) -> Option<Vec<String>> {
    match key {
        effect_adjust::CURVE_ROW | duotone::TONE => Some(effect_adjust::curve_labels().map(str::to_owned).to_vec()),
        TRANSFORM_ROW => Some(transform_each::setting_labels()),
        duotone::TONES_ROW => Some(duotone::tone_labels().map(str::to_owned).to_vec()),
        BLUR_CENTER_ROW => Some(std::iter::once(tl!("Blur Center")).chain(blur_center_labels()).map(str::to_owned).collect()),
        _ => None,
    }
}

/// Radial Blur: Amount, Blur Method and Quality, then the Blur Center box with its Horizontal and Vertical fields.
pub(super) fn radial_blur(cx: &EffectCx, fields: &DialogFields) -> Vec<Param> {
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
pub(super) fn vector_bevel(cx: &EffectCx, _fields: &DialogFields) -> Vec<Param> {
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

#[cfg(test)]
mod tests {
    use super::super::effect_params::{GAUSSIAN_BLUR, GLASS, RADIAL_BLUR, ROUGH_PASTELS, SCRIBBLE, SMART_BLUR, TEXTURIZER};
    use super::super::tests_warp::{json_fields, set};
    use crate::tests::panel_harness::Panel;
    use craft::ui::contract::Role;
    use craft::ui::dialog::DialogId;
    use craft::ui::patterns::form_dialogs::HostedParamDialog;
    use egui::{Key, Modifiers, Ui};
    use serde_json::{Value, json};
    use vectorcraft_doc::NodeId;

    fn draw(app: &mut crate::VectorcraftApp, ui: &mut Ui) {
        if let Some(dialogs) = app.dialogs() {
            dialogs.with(|host| host.run(ui));
        }
        super::super::host::pump(app, ui.ctx());
    }

    /// The dialog of `effect` opened live over a new rectangle, with the rectangle's id.
    fn open(effect: &str) -> (Panel, DialogId, NodeId) {
        let mut app = crate::testing::windowed(crate::VectorcraftApp::new(vectorcraft_engine::Session::new(), Default::default()));
        app.run("file.new", json!({"width": 300, "height": 200})).unwrap();
        let id = NodeId(app.run("shape.rectangle", json!({"x": 20, "y": 20, "width": 60, "height": 40})).unwrap()["id"].as_u64().unwrap());
        let mut panel = Panel::new(app, draw);
        panel.room(egui::vec2(900.0, 800.0));
        panel.app().run("effect.dialog", json!({"effect": effect, "item": null})).unwrap();
        panel.frame();
        let dialog = panel.app().effect_dialogs.effect.as_ref().unwrap().id;
        (panel, dialog, id)
    }

    /// The parameters of the live `effect` on the node `id`.
    fn live(panel: &Panel, id: NodeId, effect: &str) -> Value {
        let app = panel.app();
        let node = app.session.active().unwrap().doc.node(id).unwrap().clone();
        node.appearance.effects.iter().find(|e| e.id == effect).map(|e| e.params.clone()).unwrap_or(Value::Null)
    }

    fn still_open(panel: &Panel, dialog: DialogId) -> bool {
        panel.app().effect_dialogs.effect.as_ref().is_some_and(|d| d.id == dialog)
    }

    #[test]
    fn texture_escape_restores_the_texture_the_keys_highlighted() {
        let (mut panel, dialog, id) = open(TEXTURIZER);
        let original = json_fields(&panel.app(), dialog)["texture"].clone();
        panel.click_role("Texture", Role::COMBO_BOX);
        panel.key(Key::ArrowDown, Modifiers::NONE);
        let highlighted = json_fields(&panel.app(), dialog)["texture"].clone();
        assert_ne!(highlighted, original, "the key highlight previews the next texture");
        panel.key(Key::Escape, Modifiers::NONE);
        assert!(still_open(&panel, dialog), "Escape closes the list and leaves the dialog open");
        assert_eq!(json_fields(&panel.app(), dialog)["texture"], original, "Escape restores the texture");
        assert_eq!(live(&panel, id, TEXTURIZER)["texture"], original, "Escape restores the live effect's texture");

        panel.click_role("Texture", Role::COMBO_BOX);
        panel.key(Key::ArrowDown, Modifiers::NONE);
        panel.key(Key::Enter, Modifiers::NONE);
        assert!(still_open(&panel, dialog));
        assert_eq!(json_fields(&panel.app(), dialog)["texture"], highlighted, "Enter keeps the picked texture");
    }

    /// Scaling and Relief have a slider over the range the effect draws in every dialog with a texture surface. Their
    /// number fields take a fraction and a number past the slider's ends, which rests the slider at the nearer end; OK
    /// stores the number, and the dialog shows it again.
    #[test]
    fn texture_scaling_and_relief_have_a_slider_and_keep_numbers_past_its_ends() {
        let scaling = ("Scaling", "scaling", 50.0, 200.0, [("120.5", 120.5, 120.5), ("20", 20.0, 50.0), ("300.25", 300.25, 200.0)]);
        let relief = ("Relief", "relief", 0.0, 50.0, [("7.5", 7.5, 7.5), ("-3", -3.0, 0.0), ("80.25", 80.25, 50.0)]);
        for (effect, rows) in [
            (GLASS, vec![scaling]),
            (TEXTURIZER, vec![scaling, relief]),
            (ROUGH_PASTELS, vec![scaling, relief]),
            ("artistic.underpainting", vec![scaling, relief]),
            ("sketch.conteCrayon", vec![scaling, relief]),
        ] {
            let (mut panel, dialog, id) = open(effect);
            for (label, key, low, high, typed) in &rows {
                assert!(panel.shows_role(label, Role::SLIDER), "{effect}: {label} has a slider");
                assert_eq!(panel.numeric_role(label, Role::SLIDER).map(|n| n.range), Some(*low..=*high), "{effect}: {label}");
                for (by, end) in [(300.0, *high), (-300.0, *low)] {
                    panel.drag_hold_role(label, Role::SLIDER, egui::vec2(by, 0.0));
                    panel.release();
                    assert_eq!(json_fields(&panel.app(), dialog)[*key].as_f64(), Some(end), "{effect}: {label} dragged to an end");
                    assert_eq!(live(&panel, id, effect)[*key].as_f64(), Some(end), "{effect}: {label} dragged in the preview");
                }
                for (text, number, thumb) in typed {
                    panel.click_role(label, Role::SPIN_BUTTON);
                    panel.key(Key::A, Modifiers::COMMAND);
                    panel.type_text(text);
                    panel.key(Key::Tab, Modifiers::NONE);
                    assert_eq!(json_fields(&panel.app(), dialog)[*key].as_f64(), Some(*number), "{effect}: {text} typed in {label}");
                    assert_eq!(live(&panel, id, effect)[*key].as_f64(), Some(*number), "{effect}: {text} in the preview");
                    assert_eq!(panel.numeric_role(label, Role::SPIN_BUTTON).and_then(|n| n.value), Some(*number), "{effect}: {label} shows {text}");
                    assert_eq!(panel.numeric_role(label, Role::SLIDER).and_then(|n| n.value), Some(*thumb), "{effect}: the slider at {text}");
                }
            }
            panel.click("OK");
            panel.frame();
            panel.frame();
            assert!(!still_open(&panel, dialog), "{effect}");
            let stored = live(&panel, id, effect);
            let undo = panel.app().session.active().unwrap().history.undo.len();

            panel.app().run("effect.dialog", json!({"effect": effect, "index": 0, "item": null})).unwrap();
            panel.frame();
            let dialog = panel.app().effect_dialogs.effect.as_ref().unwrap().id;
            for (label, key, _, high, typed) in &rows {
                let last = typed[2].1;
                assert_eq!(stored[*key].as_f64(), Some(last), "{effect}: OK stores {label}");
                assert_eq!(panel.numeric_role(label, Role::SPIN_BUTTON).and_then(|n| n.value), Some(last), "{effect}: {label} reopens");
                assert_eq!(panel.numeric_role(label, Role::SLIDER).and_then(|n| n.value), Some(*high), "{effect}: {label}'s slider");
            }
            panel.click("OK");
            panel.frame();
            panel.frame();
            assert!(!still_open(&panel, dialog), "{effect}");
            assert_eq!(live(&panel, id, effect), stored, "{effect}: OK without an edit keeps the stored numbers");
            assert_eq!(panel.app().session.active().unwrap().history.undo.len(), undo, "{effect}: OK without an edit adds no undo step");
        }
    }

    /// Gaussian Blur's Radius, Radial Blur's Amount and Smart Blur's Radius and Threshold have a slider beside their
    /// number field. A drag to an end gives that end, so the radius never becomes 0, and the live preview follows. A
    /// field refuses a number that the effect draws as another one, and Gaussian Blur's field takes a radius past the
    /// slider. OK stores the number, and the dialog shows it again.
    #[test]
    fn blur_dialogs_have_a_slider_beside_their_field() {
        // The text typed last, the number it stores and the slider's value at it.
        let radius = ("Radius", "radius", 0.1, 250.0, 5.0, ("600 pt", 600.0, 250.0), (1000.0, 1001.0));
        let amount = ("Amount", "amount", 1.0, 100.0, 10.0, ("12.5", 12.5, 12.5), (100.0, 101.0));
        let smart_radius = ("Radius", "radius", 0.1, 100.0, 3.0, ("62.5 pt", 62.5, 62.5), (100.0, 101.0));
        let threshold = ("Threshold", "threshold", 1.0, 100.0, 25.0, ("12.25", 12.25, 12.25), (100.0, 101.0));
        for (effect, row) in [(GAUSSIAN_BLUR, radius), (RADIAL_BLUR, amount), (SMART_BLUR, smart_radius), (SMART_BLUR, threshold)] {
            let (label, key, low, high, default, (text, typed, thumb), (most, past)) = row;
            let (mut panel, dialog, id) = open(effect);
            let near = |value: Option<f64>, want: f64| value.is_some_and(|v| (v - want).abs() < 1e-6);
            let slider = |panel: &Panel| panel.numeric_role(label, Role::SLIDER).and_then(|n| n.value);
            assert!(panel.shows_role(label, Role::SLIDER), "{effect}: {label} has a slider");
            assert_eq!(panel.numeric_role(label, Role::SLIDER).map(|n| n.range), Some(low..=high), "{effect}");
            assert!(near(slider(&panel), default), "{effect}: the slider opens at {:?}", slider(&panel));

            for (by, end) in [(400.0, high), (-400.0, low)] {
                panel.drag_hold_role(label, Role::SLIDER, egui::vec2(by, 0.0));
                panel.release();
                let field = json_fields(&panel.app(), dialog)[key].as_f64();
                assert!(near(field, end), "{effect}: {label} dragged to {end} gives {field:?}");
                let drawn = live(&panel, id, effect)[key].as_f64();
                assert!(near(drawn, end), "{effect}: {label} dragged to {end} previews {drawn:?}");
            }

            let ctx = panel.app().ui_ctx.clone().unwrap();
            let refused = |panel: &Panel, value: f64| {
                let app = panel.app();
                app.dialogs().unwrap().with(|h| h.set_json_field(&ctx, dialog, key, json!(value))).is_err()
            };
            assert!(refused(&panel, past), "{effect}: {label} refuses {past}");
            assert!(refused(&panel, -1.0), "{effect}: {label} refuses -1");
            set(&panel.app(), dialog, key, json!(most));
            assert_eq!(json_fields(&panel.app(), dialog)[key].as_f64(), Some(most), "{effect}: {label} takes {most}");
            panel.frame();

            panel.click_role(label, Role::SPIN_BUTTON);
            panel.key(Key::A, Modifiers::COMMAND);
            panel.type_text(text);
            panel.key(Key::Tab, Modifiers::NONE);
            assert!(near(json_fields(&panel.app(), dialog)[key].as_f64(), typed), "{effect}: {text} typed in {label}");
            assert!(near(slider(&panel), thumb), "{effect}: the slider at {text} is {:?}", slider(&panel));
            panel.click("OK");
            panel.frame();
            panel.frame();
            assert!(!still_open(&panel, dialog), "{effect}");
            assert!(near(live(&panel, id, effect)[key].as_f64(), typed), "{effect}: OK stores {label}");

            panel.app().run("effect.dialog", json!({"effect": effect, "index": 0, "item": null})).unwrap();
            panel.frame();
            let dialog = panel.app().effect_dialogs.effect.as_ref().unwrap().id;
            assert!(near(json_fields(&panel.app(), dialog)[key].as_f64(), typed), "{effect}: {label} reopens");
            assert!(near(slider(&panel), thumb), "{effect}: {label}'s slider reopens at {:?}", slider(&panel));
        }
    }

    /// Smart Blur's Threshold moves by a whole level on an arrow key in its field or on its slider, and a drag of the
    /// slider stops at whole levels. The field also takes the levels below 1 that the effect draws, down to 0.1.
    #[test]
    fn smart_blurs_threshold_moves_by_whole_levels() {
        let (mut panel, dialog, _) = open(SMART_BLUR);
        let threshold = |panel: &Panel| json_fields(&panel.app(), dialog)["threshold"].as_f64().unwrap();
        assert_eq!(threshold(&panel), 25.0);
        panel.click_role("Threshold", Role::SPIN_BUTTON);
        panel.key(Key::ArrowUp, Modifiers::NONE);
        assert_eq!(threshold(&panel), 26.0);

        let rail = panel.rect_role("Threshold", Role::SLIDER);
        panel.drag_hold_between(rail.center(), egui::pos2(rail.left() + rail.width() * 0.313, rail.center().y));
        panel.release();
        let dragged = threshold(&panel);
        assert!(dragged > 1.0 && dragged < 50.0 && dragged.fract() == 0.0, "{dragged}");
        panel.access_role("Threshold", Role::SLIDER, craft::ui::testing::focus::AccessActionKind::Focus);
        panel.key(Key::ArrowRight, Modifiers::NONE);
        assert_eq!(threshold(&panel), dragged + 1.0);

        set(&panel.app(), dialog, "threshold", json!(0.1));
        assert_eq!(threshold(&panel), 0.1);
        assert!(refuses(&panel, dialog, "threshold", 0.0));
    }

    /// Near the left end of Gaussian Blur's slider, a drag reaches the radii below a point.
    #[test]
    fn gaussian_blurs_slider_reaches_radii_below_a_point() {
        let (mut panel, dialog, _) = open(GAUSSIAN_BLUR);
        let rail = panel.rect_role("Radius", Role::SLIDER);
        panel.drag_hold_between(rail.center(), egui::pos2(rail.left() + rail.width() * 0.15, rail.center().y));
        panel.release();
        let radius = json_fields(&panel.app(), dialog)["radius"].as_f64().unwrap();
        assert!(radius > 0.1 && radius < 1.0, "{radius}");
    }

    /// A rectangle that has `effect` with `params` over its own, with its id and no dialog open.
    fn saved(effect: &str, params: &Value) -> (Panel, NodeId) {
        let (mut panel, dialog, id) = open(effect);
        panel.click("OK");
        panel.frame();
        panel.frame();
        assert!(!still_open(&panel, dialog), "{effect}");
        {
            let mut app = panel.app();
            let state = app.session.doc_mut().unwrap();
            let doc = std::sync::Arc::make_mut(&mut state.doc);
            let stored = &mut doc.node_mut(id).unwrap().appearance.effects[0].params;
            for (key, value) in params.as_object().unwrap() {
                stored[key] = value.clone();
            }
        }
        (panel, id)
    }

    /// The dialog that edits the first effect of the selection, an `effect`.
    fn edit(panel: &mut Panel, effect: &str) -> DialogId {
        panel.app().run("effect.dialog", json!({"effect": effect, "index": 0, "item": null})).unwrap();
        panel.frame();
        panel.app().effect_dialogs.effect.as_ref().unwrap().id
    }

    /// Whether the dialog refuses `value` for its field `key`, as `ui.dialog.set` gives it.
    fn refuses(panel: &Panel, dialog: DialogId, key: &str, value: f64) -> bool {
        let app = panel.app();
        let ctx = app.ui_ctx.clone().unwrap();
        app.dialogs().unwrap().with(|h| h.set_json_field(&ctx, dialog, key, json!(value))).is_err()
    }

    /// Crystallize's Cell Size goes from 3 to 300 points: a size typed past an end becomes that end, which the live
    /// preview draws and OK stores, and `ui.dialog.set` is refused.
    #[test]
    fn a_distance_typed_past_its_range_becomes_the_nearer_end() {
        const CRYSTALLIZE: &str = "pixelate.crystallize";
        let (mut panel, dialog, id) = open(CRYSTALLIZE);
        for (text, end) in [("900", 300.0), ("1", 3.0)] {
            panel.click_role("Cell Size", Role::SPIN_BUTTON);
            panel.key(Key::A, Modifiers::COMMAND);
            panel.type_text(text);
            panel.key(Key::Tab, Modifiers::NONE);
            assert_eq!(json_fields(&panel.app(), dialog)["cellSize"].as_f64(), Some(end), "{text} typed");
            assert_eq!(live(&panel, id, CRYSTALLIZE)["cellSize"].as_f64(), Some(end), "{text} in the preview");
        }
        assert!(refuses(&panel, dialog, "cellSize", 301.0));
        assert!(refuses(&panel, dialog, "cellSize", 2.0));
        set(&panel.app(), dialog, "cellSize", json!(300.0));
        panel.frame();
        panel.click("OK");
        panel.frame();
        panel.frame();
        assert!(!still_open(&panel, dialog));
        assert_eq!(live(&panel, id, CRYSTALLIZE)["cellSize"].as_f64(), Some(300.0));
    }

    /// A tile that Scale Strokes & Effects took past its range can be set up to the size reached and no further. The
    /// same number stored without that record leaves the documented range.
    #[test]
    fn a_scaled_tile_keeps_the_sizes_up_to_the_one_reached() {
        const MOSAIC: &str = "texture.mosaicTiles";
        let (mut panel, _) = saved(MOSAIC, &json!({"tileSize": 240.0, "_scaled": {"tileSize": 240.0}}));
        let dialog = edit(&mut panel, MOSAIC);
        assert!(!refuses(&panel, dialog, "tileSize", 200.0));
        assert!(refuses(&panel, dialog, "tileSize", 241.0));
        let (mut panel, _) = saved(MOSAIC, &json!({"tileSize": 240.0}));
        let dialog = edit(&mut panel, MOSAIC);
        assert!(refuses(&panel, dialog, "tileSize", 200.0));
        assert!(!refuses(&panel, dialog, "tileSize", 100.0));
    }

    /// An effect saved with a number past what its field takes keeps it when OK is clicked without an edit.
    #[test]
    fn dialogs_keep_a_stored_number_past_their_field() {
        for (effect, key, stored) in [
            (GAUSSIAN_BLUR, "radius", 5000.0),
            (RADIAL_BLUR, "amount", 250.0),
            (SMART_BLUR, "radius", 400.0),
            (SMART_BLUR, "threshold", 250.0),
            ("pixelate.crystallize", "cellSize", 900.0),
        ] {
            let (mut panel, id) = saved(effect, &json!({key: stored}));
            let undo = panel.app().session.active().unwrap().history.undo.len();
            let dialog = edit(&mut panel, effect);
            panel.click("OK");
            panel.frame();
            panel.frame();
            assert!(!still_open(&panel, dialog), "{effect}");
            assert_eq!(live(&panel, id, effect)[key].as_f64(), Some(stored), "{effect}: the stored {key} stays");
            assert_eq!(panel.app().session.active().unwrap().history.undo.len(), undo, "{effect}: no undo step");
        }
    }

    /// The Scribble rows that a Settings preset fills.
    fn scribble_rows(fields: &Value) -> Vec<Option<f64>> {
        ["angle", "overlap", "overlapVariation", "strokeWidth", "curviness", "curvinessVariation", "spacing", "spacingVariation"]
            .iter()
            .map(|key| fields[*key].as_f64())
            .collect()
    }

    #[test]
    fn scribble_settings_escape_restores_the_rows_the_keys_highlighted() {
        let (mut panel, dialog, id) = open(SCRIBBLE);
        let original = scribble_rows(&json_fields(&panel.app(), dialog));
        panel.click_role("Settings", Role::COMBO_BOX);
        panel.key(Key::ArrowDown, Modifiers::NONE);
        let highlighted = scribble_rows(&json_fields(&panel.app(), dialog));
        assert_ne!(highlighted, original, "the key highlight previews the next preset's rows");
        panel.key(Key::Escape, Modifiers::NONE);
        assert!(still_open(&panel, dialog), "Escape closes the list and leaves the dialog open");
        assert_eq!(scribble_rows(&json_fields(&panel.app(), dialog)), original, "Escape restores the preset's rows");
        assert_eq!(scribble_rows(&live(&panel, id, SCRIBBLE)), original, "Escape restores the live effect");

        panel.click_role("Settings", Role::COMBO_BOX);
        panel.key(Key::ArrowDown, Modifiers::NONE);
        panel.key(Key::Enter, Modifiers::NONE);
        assert!(still_open(&panel, dialog));
        assert_eq!(scribble_rows(&json_fields(&panel.app(), dialog)), highlighted, "Enter keeps the picked preset's rows");
    }

    #[test]
    fn scribble_settings_escape_restores_custom_rows() {
        let (mut panel, dialog, id) = open(SCRIBBLE);
        set(&panel.app(), dialog, "angle", json!(37.0));
        panel.frame();
        let original = scribble_rows(&json_fields(&panel.app(), dialog));
        assert_eq!(original[0], Some(37.0));
        panel.click_role("Settings", Role::COMBO_BOX);
        panel.key(Key::ArrowUp, Modifiers::NONE);
        assert_ne!(scribble_rows(&json_fields(&panel.app(), dialog)), original, "the key highlight previews a preset's rows");
        panel.key(Key::Escape, Modifiers::NONE);
        assert!(still_open(&panel, dialog), "Escape closes the list and leaves the dialog open");
        assert_eq!(scribble_rows(&json_fields(&panel.app(), dialog)), original, "Escape restores the custom rows");
        assert_eq!(scribble_rows(&live(&panel, id, SCRIBBLE)), original, "Escape restores the live effect");
    }

    fn center(fields: &Value) -> (Value, Value) {
        (fields["centerX"].clone(), fields["centerY"].clone())
    }

    #[test]
    fn the_blur_center_takes_only_a_share_from_0_to_1() {
        let (panel, dialog, _) = open(RADIAL_BLUR);
        let original = center(&json_fields(&panel.app(), dialog));
        for value in [json!(1.5), json!(-0.01), json!("0.5"), Value::Null] {
            let r = crate::testing::control_reply(&mut panel.app(), "ui.dialog.set", json!({"field": "centerX", "value": value}));
            assert_eq!(r["error"], format!("`centerX` can't take {value}"), "{r}");
        }
        assert_eq!(center(&json_fields(&panel.app(), dialog)), original);
        set(&panel.app(), dialog, "centerX", json!(1.0));
        assert_eq!(center(&json_fields(&panel.app(), dialog)).0.as_f64(), Some(1.0));
    }

    #[test]
    fn blur_center_escape_restores_the_center_during_a_held_drag() {
        let (mut panel, dialog, id) = open(RADIAL_BLUR);
        // A click on the well puts the point there, so the drags below start on the point.
        panel.click_role("Blur Center", Role::GROUP);
        let original = center(&json_fields(&panel.app(), dialog));
        panel.drag_hold_role("Blur Center", Role::GROUP, egui::vec2(20.0, 15.0));
        assert_ne!(center(&json_fields(&panel.app(), dialog)), original, "a held drag previews the new center");
        panel.key(Key::Escape, Modifiers::NONE);
        panel.release();
        assert!(still_open(&panel, dialog), "Escape ends the drag and leaves the dialog open");
        assert_eq!(center(&json_fields(&panel.app(), dialog)), original, "Escape restores the center");
        assert_eq!(center(&live(&panel, id, RADIAL_BLUR)), original, "Escape restores the live effect's center");

        panel.drag_hold_role("Blur Center", Role::GROUP, egui::vec2(20.0, 15.0));
        let (x, y) = center(&json_fields(&panel.app(), dialog));
        panel.release();
        let dragged = (json!(super::center_round(x.as_f64().unwrap())), json!(super::center_round(y.as_f64().unwrap())));
        assert_ne!(dragged, original);
        assert_eq!(center(&json_fields(&panel.app(), dialog)), dragged, "releasing the drag keeps the new center, rounded");
    }

    #[test]
    fn blur_center_cancel_restores_a_stored_center_without_rounding_it() {
        let mut app = crate::testing::windowed(crate::VectorcraftApp::new(vectorcraft_engine::Session::new(), Default::default()));
        app.run("file.new", json!({"width": 300, "height": 200})).unwrap();
        let id = NodeId(app.run("shape.rectangle", json!({"x": 20, "y": 20, "width": 60, "height": 40})).unwrap()["id"].as_u64().unwrap());
        app.run("effect.apply", json!({"effect": RADIAL_BLUR, "params": {"centerX": 0.123456, "centerY": 0.654321}})).unwrap();
        let mut panel = Panel::new(app, draw);
        panel.room(egui::vec2(900.0, 800.0));
        panel.app().run("effect.dialog", json!({"effect": RADIAL_BLUR, "index": 0})).unwrap();
        panel.frame();
        let dialog = panel.app().effect_dialogs.effect.as_ref().unwrap().id;
        let original = center(&json_fields(&panel.app(), dialog));
        assert_eq!(original, (json!(0.123456), json!(0.654321)));
        panel.click_role("Horizontal", Role::SPIN_BUTTON);
        panel.key(Key::A, Modifiers::COMMAND);
        panel.type_text("80");
        assert_eq!(json_fields(&panel.app(), dialog)["centerX"], json!(0.8), "typing previews the new center");
        panel.type_text("q");
        panel.key(Key::Tab, Modifiers::NONE);
        assert!(still_open(&panel, dialog));
        assert_eq!(center(&json_fields(&panel.app(), dialog)), original, "the cancel restores the stored center exactly");
        assert_eq!(center(&live(&panel, id, RADIAL_BLUR)), original);
    }

    #[test]
    fn editing_one_radial_blur_center_axis_keeps_the_other_exact() {
        let initial = [0.234567891, 0.123456789];
        for (axis, label, action) in [
            (0, "Horizontal", "unchanged"),
            (0, "Horizontal", "cancel"),
            (1, "Vertical", "cancel"),
            (0, "Horizontal", "apply"),
            (1, "Vertical", "apply"),
        ] {
            let mut app = crate::testing::windowed(crate::VectorcraftApp::new(vectorcraft_engine::Session::new(), Default::default()));
            app.run("file.new", json!({"width": 200, "height": 200})).unwrap();
            let id = NodeId(app.run("shape.rectangle", json!({"x": 10, "y": 10, "width": 50, "height": 50})).unwrap()["id"].as_u64().unwrap());
            app.run("effect.apply", json!({"effect": RADIAL_BLUR, "params": {"amount": 20, "centerX": initial[0], "centerY": initial[1]}})).unwrap();
            let original = app.session.active().unwrap().doc.clone();
            let undo = app.session.active().unwrap().history.undo.len();
            let mut panel = Panel::new(app, draw);
            panel.room(egui::vec2(900.0, 800.0));
            panel.app().run("effect.dialog", json!({"effect": RADIAL_BLUR, "index": 0})).unwrap();
            panel.frame();
            let dialog = panel.app().effect_dialogs.effect.as_ref().unwrap().id;
            assert!(panel.app().dialogs().unwrap().with(|host| host.get::<HostedParamDialog>().unwrap().is_previewing()));
            assert_eq!(center(&json_fields(&panel.app(), dialog)), (json!(initial[0]), json!(initial[1])));
            let mut expected = initial;
            if action != "unchanged" {
                panel.click_role(label, Role::SPIN_BUTTON);
                panel.key(Key::A, Modifiers::COMMAND);
                panel.type_text("37.8");
                panel.key(Key::Tab, Modifiers::NONE);
                expected[axis] = 0.378;
                let expected_center = (json!(expected[0]), json!(expected[1]));
                let draft = json_fields(&panel.app(), dialog);
                assert_eq!(draft[["centerX", "centerY"][axis]], json!(expected[axis]), "{label}: the typed percentage reaches the edited axis");
                assert_eq!(center(&draft), expected_center, "{label}: only the edited axis changes");
                assert_eq!(center(&live(&panel, id, RADIAL_BLUR)), expected_center, "{label}: the live preview keeps the other axis exact");
            }
            panel.click(if action == "cancel" { "Cancel" } else { "OK" });
            panel.frame();
            panel.frame();
            assert!(!still_open(&panel, dialog));
            if action == "apply" {
                assert_eq!(center(&live(&panel, id, RADIAL_BLUR)), (json!(expected[0]), json!(expected[1])));
                assert_eq!(panel.app().session.active().unwrap().history.undo.len(), undo + 1);
                panel.app().run("edit.undo", json!({})).unwrap();
            } else {
                assert_eq!(panel.app().session.active().unwrap().history.undo.len(), undo);
            }
            assert_eq!(panel.app().session.active().unwrap().doc, original);
        }
    }

    #[test]
    fn blur_center_fields_leaving_unreadable_text_restores_the_center_typing_previewed() {
        for (label, key) in [("Horizontal", "centerX"), ("Vertical", "centerY")] {
            let (mut panel, dialog, id) = open(RADIAL_BLUR);
            let original = json_fields(&panel.app(), dialog)[key].clone();
            let shown = panel.value_role(label, Role::SPIN_BUTTON);
            panel.click_role(label, Role::SPIN_BUTTON);
            panel.key(Key::A, Modifiers::COMMAND);
            panel.type_text("80");
            assert_eq!(json_fields(&panel.app(), dialog)[key], json!(0.8), "{label}: typing previews the new center");
            panel.type_text("q");
            panel.key(Key::Tab, Modifiers::NONE);
            assert!(still_open(&panel, dialog), "{label}: Tab leaves the field and the dialog open");
            assert_eq!(panel.value_role(label, Role::SPIN_BUTTON), shown, "{label}: the field shows the center again");
            assert_eq!(json_fields(&panel.app(), dialog)[key], original, "{label}: leaving unreadable text restores the center");
            assert_eq!(live(&panel, id, RADIAL_BLUR)[key], original, "{label}: leaving unreadable text restores the live effect's center");

            panel.click_role(label, Role::SPIN_BUTTON);
            panel.key(Key::A, Modifiers::COMMAND);
            panel.type_text("80");
            panel.key(Key::Tab, Modifiers::NONE);
            assert!(still_open(&panel, dialog));
            assert_eq!(json_fields(&panel.app(), dialog)[key], json!(0.8), "{label}: leaving the field keeps the typed center");
        }
    }
}
