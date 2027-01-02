//! The rows of the 3D and Materials effects: Extrude & Bevel, Revolve, Inflate and Rotate, and Extrude & Bevel
//! (Classic), Revolve (Classic) and Rotate (Classic), whose own rows are in `three_d_classic`. The dialog
//! ([`super::three_d`]) and the 3D and Materials panel show the same list; the object and the rotation and light
//! gizmos live on the artboard.

use std::sync::{Arc, RwLock};

use craft::behavior::{DisplayOrder, IconId, ItemSource, Mixed};
use craft::theme::Srgba;
use craft::ui::buttons::{Button, IconButton};
use craft::ui::choice::Swatch;
use craft::ui::contract::Entry;
use craft::ui::contract::{Bind, Gap, Props as _, Show as _, ShowCollection as _, ShowContainer as _, clicked};
use craft::ui::dialog::FieldRefusal;
use craft::ui::form::SliderFieldLayout;
use craft::ui::layout_components::{Row, Stack};
use craft::ui::patterns::form_dialogs::{CustomContext, DialogFields, FieldValue, HostedParamDialog, Param, ParamKind, ParamRows};
use craft::ui::pickers::Select;
use craft::ui::runtime::env::UnitKind;
use craft::ui::sections::{DialogRole, FooterButton};
use craft::ui::tabs::{Tab, TabKind, TabStrip};
use craft::ui::value_drag::SliderScale;
use serde_json::{Value, json};
use vectorcraft_doc::Unit;
use vectorcraft_effects::{BEVEL_NAME, BEVEL_PROFILE, CLASSIC_EXTRUDE, CLASSIC_REVOLVE, EXTRUDE, INFLATE, REVOLVE, ROTATION_PRESETS};
use vectorcraft_three_d::DEFAULT_LIGHT;

use super::form::json_of;
use super::set_rules::{SetRule, number_in, set_count_in, set_number_in};
use super::three_d::Data;
use crate::VectorcraftApp;
use crate::tab_picks::picked_tab;

/// Where the rows are shown: the dialog has the gizmos' companions (Show axis, Reset all); the panel adds Materials.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Place {
    /// The effect dialog.
    Dialog,
    /// The 3D and Materials panel.
    Panel,
}

impl Place {
    /// `row` as the Lighting page shows it here: in the panel a slider and its number take only the width they need, so
    /// that they stand on their label's line at the width the panel opens at. Rows of other kinds stay as they are.
    pub(crate) fn lighting_row(self, row: Param) -> Param {
        if self == Place::Panel { row.short_slider() } else { row }
    }
}

/// `s` as the 3D effects mean it (a solid's cap, not a stroke's; a bevelled edge, not a join).
pub(crate) fn c3(s: &'static str) -> &'static str {
    crate::i18n::tr_ctx(crate::i18n::current(), "3d", s)
}

/// The pages of `effect`'s rows, as (key, title).
pub fn pages(effect: &str, place: Place) -> Vec<(&'static str, &'static str)> {
    let mut pages = vec![];
    if [EXTRUDE, INFLATE, CLASSIC_EXTRUDE, CLASSIC_REVOLVE].contains(&effect) {
        pages.push(("object", tl!("Object")));
    }
    pages.push(("rotation", tl!("Rotation")));
    if place == Place::Panel {
        pages.push(("materials", tl!("Materials")));
    }
    pages.push(("lighting", tl!("Lighting")));
    pages
}

/// The index in `pages` of the page `fields["__page"]` names; the first when it names none.
fn page_at(fields: &DialogFields, pages: &[(&'static str, &'static str)]) -> usize {
    fields.text("__page").and_then(|p| pages.iter().position(|(k, _)| *k == p)).unwrap_or(0)
}

/// The titles of the page strip, keyed by position.
struct Titles(Vec<String>);

impl DisplayOrder<usize> for Titles {
    fn len(&self) -> usize {
        self.0.len()
    }
    fn key(&self, at: usize) -> usize {
        at
    }
    fn index_of(&self, key: &usize) -> Option<usize> {
        (*key < self.0.len()).then_some(*key)
    }
    fn text(&self, at: usize) -> Option<std::borrow::Cow<'_, str>> {
        self.0.get(at).map(|t| std::borrow::Cow::Borrowed(t.as_str()))
    }
}

impl ItemSource<usize> for Titles {}

/// The row of page tabs; a pick writes `__page`.
fn page_row(pages: Vec<(&'static str, &'static str)>) -> Param {
    Param::custom("__page", "", move |ui, fields, _| {
        page_tabs(ui, fields, &pages);
        ui.response()
    })
    .full_width()
}

/// The strip of page tabs over `fields`.
fn page_tabs(ui: &mut egui::Ui, fields: &mut DialogFields, pages: &[(&'static str, &'static str)]) {
    let titles = Titles(pages.iter().map(|(_, t)| (*t).to_string()).collect());
    let shown = page_at(fields, pages);
    let strip = TabStrip::new(tl!("Page")).id_salt("three-d-page").kind(TabKind::Text).shown(shown);
    let out = strip.show_items(ui, &titles, &mut |k, _| Tab::new(titles.0[*k].clone()).id_salt(("tab", *k)));
    if let Some((key, _)) = picked_tab(out, Some(&shown)).and_then(|k| pages.get(k)) {
        fields.set("__page", (*key).to_string());
    }
}

/// A field's value as JSON: structured values as stored, scalars by their kind.
fn value_of(fields: &DialogFields, key: &str) -> Option<Value> {
    match fields.get(key)? {
        FieldValue::Json(v) => Some(v.clone()),
        _ => fields.bool(key).map(Value::from).or_else(|| fields.number(key).map(Value::from)).or_else(|| fields.text(key).map(Value::from)),
    }
}

/// The value a row keeps for JSON `value`; none for `null`.
fn field_value(value: &Value) -> Option<FieldValue> {
    Some(match value {
        Value::Null => return None,
        Value::Bool(b) => FieldValue::from(*b),
        Value::Number(n) => FieldValue::from(n.as_f64().unwrap_or_default()),
        Value::String(s) => FieldValue::from(s.clone()),
        other => FieldValue::Json(other.clone()),
    })
}

/// Stores JSON `value` under `key` the way a row keeps it; `null` removes the key.
fn set_value(fields: &mut DialogFields, key: &str, value: &Value) {
    match field_value(value) {
        Some(v) => fields.set(key, v),
        None => {
            fields.remove(key);
        }
    }
}

/// Store scalar settings in the form their rows and dependent controls read, even from another page.
/// Structured custom values keep their JSON form for engine validation; null restores the default.
fn set_dialog_field(fields: &mut DialogFields, key: &str, value: Value) -> Result<(), String> {
    set_value(fields, key, &value);
    Ok(())
}

/// The field whose keys are the settings a preset or a reset set while the dialog edits an applied effect, which gives
/// them to every object, also where the first object had the value already. Without it ([`keep_given`]) none are kept.
const GIVEN: &str = "__given";

/// Among the [`given`] settings, that a script set a custom bevel's name or points.
pub const BEVEL_SET: &str = "__bevelSet";

/// Starts keeping the [`given`] settings of `fields`.
pub fn keep_given(fields: &mut DialogFields) {
    fields.set(GIVEN, FieldValue::Json(json!({})));
}

/// The settings, as keys, that presets and resets set in `fields` since [`keep_given`], and [`BEVEL_SET`].
pub fn given(fields: &DialogFields) -> serde_json::Map<String, Value> {
    match fields.get(GIVEN) {
        Some(FieldValue::Json(Value::Object(kept))) => kept.clone(),
        _ => serde_json::Map::new(),
    }
}

/// Adds `keys` to the [`given`] settings of `fields`, when it keeps them.
fn note_given<'a>(fields: &mut DialogFields, keys: impl IntoIterator<Item = &'a str>) {
    if fields.contains(GIVEN) {
        let mut kept = given(fields);
        kept.extend(keys.into_iter().map(|key| (key.to_owned(), json!(true))));
        fields.set(GIVEN, FieldValue::Json(Value::Object(kept)));
    }
}

/// A select over `titles`: the index chosen this pass, not one only highlighted. `at` is the shown entry (none shows a
/// placeholder).
fn pick(ui: &mut egui::Ui, label: &str, titles: &[String], at: Option<usize>, default: Option<usize>) -> Option<usize> {
    let entries: Vec<Entry<usize>> = titles.iter().enumerate().map(|(i, t)| Entry::new(i, t.clone())).collect();
    let mut bind = Bind::given(at.unwrap_or(usize::MAX));
    if let Some(d) = default {
        bind = bind.reset(d);
    }
    Select::new(label.to_owned(), bind, &entries).id_salt(label).show(ui).events.committed().copied()
}

/// A select row of JSON `options` (value, title) for `key`.
fn select_row(key: &str, label: &'static str, options: Vec<(Value, String)>, default: Value) -> Param {
    let key_owned = key.to_owned();
    Param::custom(key, label, move |ui, fields, _| {
        let titles: Vec<String> = options.iter().map(|(_, t)| t.clone()).collect();
        let shown = (!fields.is_mixed(&key_owned)).then(|| value_of(fields, &key_owned).unwrap_or_else(|| default.clone()));
        let at = shown.and_then(|v| options.iter().position(|(o, _)| *o == v));
        let default_at = options.iter().position(|(o, _)| *o == default);
        if let Some((value, _)) = pick(ui, label, &titles, at, default_at).and_then(|i| options.get(i)) {
            set_value(fields, &key_owned, value);
        }
        ui.response()
    })
}

/// The Cap row of a solid: Solid or Hollow, kept as the JSON Boolean the effect stores.
pub(crate) fn cap_row() -> Param {
    select_row("cap", c3(tl_later!("Cap")), vec![(json!(true), c3("Solid").into()), (json!(false), c3("Hollow").into())], json!(true)).on_set(
        |fields, key, value| {
            let solid = value.as_bool().ok_or_else(|| FieldRefusal::Rejects(&value).message(key))?;
            fields.set(key, solid);
            Ok(())
        },
    )
}

// The number rows and the tabs use the same bounds.
pub(crate) const DEPTH_RANGE: (f64, f64) = (0.0, 2000.0);
const TWIST_RANGE: (f64, f64) = (0.0, 360.0);
const TAPER_RANGE: (f64, f64) = (1.0, 100.0);
pub(crate) const PERCENT_RANGE: (f64, f64) = (0.0, 100.0);
const BEVEL_SIZE_RANGE: (f64, f64) = (0.0, 1000.0);
const BEVEL_REPEAT_RANGE: (f64, f64) = (1.0, 32.0);
const BEVEL_SPACE_RANGE: (f64, f64) = (0.0, 90.0);
const SEGMENTS_RANGE: (f64, f64) = (8.0, 128.0);
pub(crate) const SWEEP_RANGE: (f64, f64) = (0.0, 360.0);
const OFFSET_RANGE: (f64, f64) = (0.0, 100000.0);
const PERSPECTIVE_RANGE: (f64, f64) = (0.0, 160.0);
const AMBIENT_RANGE: (f64, f64) = (0.0, 200.0);
const ENVIRONMENT_ROTATION_RANGE: (f64, f64) = (-180.0, 180.0);
const ENVIRONMENT_INTENSITY_RANGE: (f64, f64) = (0.0, 200.0);
const SHADOW_BOUNDS_RANGE: (f64, f64) = (10.0, 400.0);
const LIGHT_ROTATION_RANGE: (f64, f64) = (-180.0, 180.0);
const LIGHT_HEIGHT_RANGE: (f64, f64) = (0.0, 90.0);
pub(crate) const CLASSIC_BEVEL_HEIGHT_RANGE: (f64, f64) = (1.0, 100.0);
pub(crate) const CLASSIC_OFFSET_RANGE: (f64, f64) = (0.0, 1000.0);
pub(crate) const BLEND_STEPS_RANGE: (f64, f64) = (1.0, 256.0);

/// The bounds of a numeric row, including those that differ between effects.
fn number_range(effect: Option<&str>, key: &str) -> Option<(f64, f64)> {
    Some(match key {
        "rotationX" | "rotationY" | "rotationZ" if effect == Some(REVOLVE) => REVOLVE_ROTATION,
        "rotationX" | "rotationY" | "rotationZ" => VIEW_ROTATION,
        "perspectiveAngle" => PERSPECTIVE_RANGE,
        "angle" => SWEEP_RANGE,
        "offset" if effect == Some(CLASSIC_REVOLVE) => CLASSIC_OFFSET_RANGE,
        "offset" => OFFSET_RANGE,
        "depth" => DEPTH_RANGE,
        "twist" => TWIST_RANGE,
        "taper" => TAPER_RANGE,
        "bevelHeight" if effect == Some(CLASSIC_EXTRUDE) => CLASSIC_BEVEL_HEIGHT_RANGE,
        "bevelWidth" | "bevelHeight" => BEVEL_SIZE_RANGE,
        "bevelRepeat" => BEVEL_REPEAT_RANGE,
        "bevelSpace" => BEVEL_SPACE_RANGE,
        "segments" => SEGMENTS_RANGE,
        "ambient" if effect.is_some_and(vectorcraft_effects::is_classic_three_d) => PERCENT_RANGE,
        "ambient" => AMBIENT_RANGE,
        "volume" | "highlightIntensity" | "highlightSize" | "shadowDistance" | "lightIntensity" | "lightSoftness" => PERCENT_RANGE,
        "environmentRotation" => ENVIRONMENT_ROTATION_RANGE,
        "environmentIntensity" => ENVIRONMENT_INTENSITY_RANGE,
        "shadowBounds" => SHADOW_BOUNDS_RANGE,
        "blendSteps" => BLEND_STEPS_RANGE,
        "lightRotation" => LIGHT_ROTATION_RANGE,
        "lightHeight" => LIGHT_HEIGHT_RANGE,
        _ => return None,
    })
}

/// Sets a field from another page. Numeric values use the same bounds as their rows, and the custom shading color takes
/// what its row takes.
fn set_from_tabs(fields: &mut DialogFields, key: &str, value: Value) -> Result<(), String> {
    if value.is_null() && key != "cap" {
        return set_dialog_field(fields, key, value);
    }
    if key == super::three_d_classic::SHADING_CUSTOM {
        return super::three_d_classic::set_shading_custom(fields, key, value);
    }
    let effect = fields.text("__effect");
    if let Some(range) = number_range(effect, key) {
        return set_number_in(fields, key, &value, range);
    }
    let default = effect.and_then(vectorcraft_effects::default_params).and_then(|p| p.get(key).cloned());
    if default.is_some_and(|d| (d.is_boolean() && !value.is_boolean()) || (d.is_number() && !value.is_number())) {
        return Err(FieldRefusal::Rejects(&value).message(key));
    }
    set_dialog_field(fields, key, value)
}

/// The built-in choices of `effect`'s `key`, as a choice row's options.
fn choices(effect: &str, key: &str) -> Vec<(String, craft::ui::runtime::env::Label)> {
    super::effect_params::own_choices(effect, key, false)
        .unwrap_or_default()
        .into_iter()
        .map(|(label, value)| (value.to_string(), label.into()))
        .collect()
}

/// The numeric and flag rows of one effect, with the defaults it resets to.
struct Rows<'a> {
    defaults: &'a Value,
    unit: Unit,
    bare_points: bool,
}

impl Rows<'_> {
    fn default_number(&self, key: &str) -> f64 {
        self.defaults.get(key).and_then(Value::as_f64).unwrap_or(0.0)
    }

    fn range(&self, key: &str, label: &'static str, range: (f64, f64), decimals: u32, unit: UnitKind) -> Param {
        self.plain(key, label, range, decimals).unit(unit)
    }

    /// A slider over a number shown with no unit after it, such as a count.
    fn plain(&self, key: &str, label: &'static str, (lo, hi): (f64, f64), decimals: u32) -> Param {
        Param::new(key, label, ParamKind::range(lo, hi, self.default_number(key), SliderScale::Linear)).decimals(decimals).resettable()
    }

    fn degrees(&self, key: &str, label: &'static str, range: (f64, f64), decimals: u32) -> Param {
        self.range(key, label, range, decimals, UnitKind::Degrees)
    }

    /// A Rotation X, Y or Z row: a typed angle keeps a thousandth of a degree, and the arrow keys, wheel and scrub
    /// step by `step` degrees.
    fn rotation(&self, key: &str, label: &'static str, range: (f64, f64), step: f64) -> Param {
        self.degrees(key, label, range, ROTATION_DECIMALS).arrow_step(step)
    }

    fn percent(&self, key: &str, label: &'static str, range: (f64, f64)) -> Param {
        self.range(key, label, range, 1, UnitKind::Percent)
    }

    /// A length in points, shown in the general unit as [`length_units`](super::three_d_classic::length_units) says.
    fn length(&self, key: &str, label: &'static str, range: (f64, f64)) -> Param {
        let lengths = super::three_d_classic::length_units(self.unit, self.bare_points);
        let row = Param::new(key, label, ParamKind::range(range.0, range.1, self.default_number(key), SliderScale::Linear)).resettable();
        super::three_d_classic::as_length(row, lengths)
    }

    fn flag(&self, key: &str, label: &'static str) -> Param {
        Param::new(key, label, ParamKind::bool(self.defaults.get(key).and_then(Value::as_bool).unwrap_or(false))).resettable()
    }

    fn choice(&self, effect: &str, key: &str, label: &'static str) -> Param {
        let default = self.defaults.get(key).and_then(Value::as_str).map(str::to_owned);
        Param::new(key, label, ParamKind::choice(choices(effect, key), default)).resettable()
    }
}

/// The rows of `data.effect` for `fields["__page"]`: the page tabs and the page's rows.
pub fn params(data: &Data, fields: &DialogFields, place: Place) -> Vec<Param> {
    let Some(effect) = data.effect.as_deref() else { return vec![] };
    let classic = vectorcraft_effects::is_classic_three_d(effect);
    let defaults = vectorcraft_effects::default_params(effect).unwrap_or(json!({}));
    let rows = Rows { defaults: &defaults, unit: data.unit, bare_points: data.bare_points };
    let pages = pages(effect, place);
    // Map Art takes the place of the tabs until its Done.
    if vectorcraft_effects::takes_map_art(effect) && fields.text("__page") == Some("mapArt") {
        return super::three_d_classic::map_art_params(data, fields, effect);
    }
    let page = pages.get(page_at(fields, &pages)).map_or("rotation", |p| p.0);
    let mut out = vec![];
    match page {
        "object" => out.extend(object_rows(data, &rows, effect, place)),
        "materials" => {
            if defaults.get(vectorcraft_effects::MATERIAL).is_some() {
                out.push(Param::section(tl!("Properties")));
                out.push(super::three_d_materials::properties_row());
            }
            out.push(super::three_d_materials::row(Arc::new(RwLock::new(data.clone()))));
        }
        "lighting" if classic => out.extend(super::three_d_classic::surface_params(data, fields, place, effect)),
        "lighting" => out.extend(lighting_rows(data, fields, &rows, place, effect)),
        _ if effect == REVOLVE => out.extend(revolve_rows(&rows, effect, place)),
        _ => out.extend(view_rows(&rows, effect, classic)),
    }
    // In the dialog automation sets every setting Reset all puts back: the page's rows keep the keys they take, the
    // tabs take the others.
    let tabs = match place {
        Place::Dialog => {
            let free: Vec<String> = reset_defaults(effect)
                .into_iter()
                .filter(|(k, v)| !out.iter().any(|row| row.key == *k || field_value(v).is_some_and(|v| row.accepts(k, &v))))
                .map(|(k, _)| k)
                .collect();
            page_row(pages).companions(free).on_set(set_from_tabs)
        }
        Place::Panel => page_row(pages),
    };
    out.insert(0, tabs);
    out
}

/// The labels, in the current language, of the settings `place` shows for `data.effect` with `values`, on every page the
/// dialog has: the pages' rows, those that Shadows and a custom Shading Color add and the settings of a light. Headings,
/// the page tabs, Map Art and the panel's Materials page are left out.
pub fn setting_labels(data: &Data, values: &serde_json::Map<String, Value>, place: Place) -> Vec<String> {
    let Some(effect) = data.effect.as_deref() else { return vec![] };
    let mut fields = super::form::fields_of(&params(data, &DialogFields::new(), place), values);
    fields.set("shadow", true);
    fields.set("shadingColor", "custom".to_string());
    let mut labels = vec![];
    for (page, _) in pages(effect, Place::Dialog) {
        fields.set("__page", page.to_string());
        for row in params(data, &fields, place) {
            let heading = matches!(row.kind, ParamKind::Section) || row.key == BEVEL_HEADING;
            if !row.shown || heading || row.label.as_str().is_empty() {
                continue;
            }
            labels.push(row.label.as_str().to_string());
            if row.key == LIGHTS_ROW {
                labels.extend(light_rows(vectorcraft_effects::is_classic_three_d(effect)).iter().map(|r| r.label.as_str().to_string()));
            }
        }
    }
    labels
}

/// The Object page of `effect`.
fn object_rows(data: &Data, rows: &Rows, effect: &str, place: Place) -> Vec<Param> {
    match effect {
        CLASSIC_EXTRUDE => return super::three_d_classic::object_params(data, place, effect),
        CLASSIC_REVOLVE => return super::three_d_classic::revolve_params(data, place, effect),
        _ => {}
    }
    let mut out = vec![
        Param::section(tl!("Object")),
        rows.length("depth", tl!("Depth"), DEPTH_RANGE),
        rows.degrees("twist", tl!("Twist"), TWIST_RANGE, 1),
        rows.percent("taper", tl!("Taper"), TAPER_RANGE),
        cap_row(),
    ];
    if effect == INFLATE {
        out.push(rows.percent("volume", tl!("Volume"), PERCENT_RANGE));
        out.push(rows.flag("bothSides", tl!("Both sides")));
        return out;
    }
    // Every option but None takes the bevel's size settings.
    let mut shaped: Vec<String> = choices(effect, "bevel").into_iter().map(|(v, _)| v).filter(|v| v != "none").collect();
    if !shaped.iter().any(|v| v == "custom") {
        shaped.push("custom".into());
    }
    let sized = |p: Param| p.enabled_when_in("bevel", shaped.clone());
    out.push(bevel_heading());
    out.push(bevel_row(data, effect, place));
    out.push(sized(rows.length("bevelWidth", tl!("Width"), BEVEL_SIZE_RANGE)));
    out.push(sized(rows.length("bevelHeight", tl!("Height"), BEVEL_SIZE_RANGE)));
    out.push(sized(rows.plain("bevelRepeat", tl!("Repeat"), BEVEL_REPEAT_RANGE, 0)));
    out.push(sized(rows.percent("bevelSpace", c3(tl_later!("Space")), BEVEL_SPACE_RANGE)));
    out.push(sized(rows.flag("bevelInside", tl!("Bevel Inside"))));
    out.push(sized(rows.flag("bevelBothSides", tl!("Bevel both sides"))));
    out
}

/// A Button of `label` that reports a press.
fn pressed(ui: &mut egui::Ui, label: &str, enabled: bool, tip: Option<&str>) -> bool {
    let mut button = Button::new(label.to_owned()).enabled(enabled);
    if let Some(tip) = tip {
        button = button.tooltip(tip.to_owned());
    }
    clicked(&button.show(ui))
}

/// The key of the [`bevel_heading`] row.
const BEVEL_HEADING: &str = "__bevelHeading";

/// The Bevel heading with its Reset button, which puts every bevel setting back to its default and leaves the other
/// settings as they are. The button is off while every bevel setting is at its default.
fn bevel_heading() -> Param {
    let defaults = bevel_defaults();
    let keys: Vec<String> = defaults.keys().cloned().collect();
    Param::custom(BEVEL_HEADING, c3("Bevel"), move |ui, fields, _| {
        let mut reset = false;
        let changed = differs_from(fields, &defaults);
        let shown = crate::panels::section(c3("Bevel"))
            .id_salt("bevel")
            .controls(|ui, _| reset = pressed(ui, tl!("Reset"), changed, None))
            .show(ui, |_, _| {});
        if reset {
            defaults.iter().for_each(|(k, v)| set_value(fields, k, v));
            note_given(fields, defaults.keys().map(String::as_str));
        }
        shown.output.response
    })
    .companions(keys)
    .on_set(set_from_tabs)
    .full_width()
}

/// A Bevel Shape menu entry: (shown label, value, the custom bevel's name and points).
pub(crate) type BevelChoice = (String, Value, Option<(String, Value)>);

/// The entries of the Bevel Shape menu for form `fields`, and how many are built in. The built-in labels are
/// translated; custom bevels show their names as they are. The effect's own custom bevel in `fields` (the 3D and
/// Materials panel gives the first selected effect's settings, unmarked by a mixed selection) is listed unless the
/// file lists it by name with the same points; while another entry has its label, " (document)" is added to it.
pub fn bevel_options(app: &VectorcraftApp, fields: &serde_json::Map<String, Value>, effect: &str) -> (Vec<BevelChoice>, usize) {
    let mut options: Vec<BevelChoice> = super::effect_params::own_choices(effect, "bevel", false)
        .unwrap_or_default()
        .into_iter()
        .map(|(label, value)| (tl!(label).to_string(), json!(value), None))
        .collect();
    let builtin = options.len();
    for b in app.session().bevels.bevels() {
        options.push((b.name.clone(), json!("custom"), Some((b.name.clone(), b.profile_json()))));
    }
    let custom = fields.get("bevel").and_then(Value::as_str) == Some("custom");
    let own = fields
        .get(BEVEL_PROFILE)
        .filter(|p| custom && !p.is_null())
        .map(|p| (fields.get(BEVEL_NAME).and_then(Value::as_str).unwrap_or_default().to_string(), p.clone()));
    if let Some((n, p)) = own
        && !options[builtin..].iter().any(|(_, _, c)| c.as_ref().is_some_and(|(cn, cp)| *cn == n && *cp == p))
    {
        let mut shown = if n.is_empty() { tl!("Custom").to_string() } else { n.clone() };
        // Each pass makes the label longer, so this ends once no entry has it.
        while options.iter().any(|(l, _, _)| *l == shown) {
            shown = crate::i18n::fmt(tl!("{name} (document)"), &[("name", &shown)]);
        }
        options.push((shown, json!("custom"), Some((n, p))));
    }
    (options, builtin)
}

/// The Bevel Shape menu of Extrude & Bevel and Extrude & Bevel (Classic) (`effect`): None and the built-in shapes,
/// then the custom bevels of the bevels file, and the effect's own custom bevel when the file does not list it. Picking
/// a custom bevel stores its name and a copy of its points. In the panel, Edit Bevels… opens the bevels file
/// (`__editBevels`, which the panel runs).
pub(crate) fn bevel_row(data: &Data, effect: &str, place: Place) -> Param {
    let options = data.bevels.clone();
    let file = data.bevels_file;
    let default = vectorcraft_effects::default_params(effect).and_then(|p| p.get("bevel").cloned()).unwrap_or(Value::Null);
    let label = c3(tl_later!("Bevel Shape"));
    Param::custom("bevel", label, move |ui, fields, _| {
        // Marked by index, not label: a custom bevel's name can match another entry's label.
        let builtin = options.iter().take_while(|(_, _, c)| c.is_none()).count();
        let name = fields.text(BEVEL_NAME).unwrap_or_default().to_owned();
        let points = value_of(fields, BEVEL_PROFILE).filter(|v| !v.is_null());
        let current = if fields.is_mixed("bevel") {
            None
        } else if fields.text("bevel") == Some("custom") {
            options[builtin..]
                .iter()
                .position(|(_, _, c)| c.as_ref().is_some_and(|(n, p)| *n == name && Some(p) == points.as_ref()))
                .map(|i| i + builtin)
        } else {
            let value = fields.text("bevel").map_or_else(|| default.clone(), |t| json!(t));
            options[..builtin].iter().position(|(_, v, _)| *v == value)
        };
        let default_at = options[..builtin].iter().position(|(_, v, _)| *v == default);
        let titles: Vec<String> = options.iter().map(|(l, _, _)| l.clone()).collect();
        // The row's body may run more than once in a pass: it reports the pick and the press, which apply after it.
        let (mut picked, mut edit) = (None, false);
        let row = Row::new().show(ui, |ui, _| {
            picked = pick(ui, label, &titles, current, default_at);
            edit = place == Place::Panel && pressed(ui, tl!("Edit Bevels…"), file, None);
        });
        if let Some((_, v, c)) = picked.and_then(|i| options.get(i)) {
            set_value(fields, "bevel", v);
            if let Some((n, p)) = c {
                set_value(fields, BEVEL_NAME, &json!(n));
                set_value(fields, BEVEL_PROFILE, p);
            }
        }
        if edit {
            fields.set("__editBevels", true);
        }
        row.output
    })
    .companions([BEVEL_NAME, BEVEL_PROFILE, "__editBevels"])
    .on_set(|fields, key, value| {
        if [BEVEL_NAME, BEVEL_PROFILE].contains(&key) {
            note_given(fields, [BEVEL_SET]);
        }
        set_dialog_field(fields, key, value)
    })
}

/// Extrude & Bevel's bevel settings (every parameter named `bevel…`) with their defaults.
fn bevel_defaults() -> serde_json::Map<String, Value> {
    match vectorcraft_effects::default_params(EXTRUDE) {
        Some(Value::Object(m)) => m.into_iter().filter(|(k, _)| k.starts_with("bevel")).collect(),
        _ => serde_json::Map::new(),
    }
}

/// Does any setting in `defaults` differ from its default in `fields`? A setting the panel's selected effects hold with
/// different values (mixed) counts as changed.
fn differs_from(fields: &DialogFields, defaults: &serde_json::Map<String, Value>) -> bool {
    defaults.iter().any(|(k, v)| {
        fields.is_mixed(k)
            || match v.as_f64() {
                Some(default) => (fields.number(k).unwrap_or(default) - default).abs() > 1e-6,
                None => value_of(fields, k).is_some_and(|f| f != *v),
            }
    })
}

/// The decimals the Rotation X, Y and Z rows keep: a thousandth of a degree, so a typed 35.264° stays as typed.
const ROTATION_DECIMALS: u32 = 3;

/// Revolve's Rotation page: shape, view and the advanced settings.
fn revolve_rows(rows: &Rows, effect: &str, place: Place) -> Vec<Param> {
    let mut advanced = vec![rows.plain("segments", tl!("Segments"), SEGMENTS_RANGE, 0)];
    if place == Place::Dialog {
        advanced.push(rows.flag("__showAxis", tl!("Show axis")));
    }
    let keep = rows.flag("expandVisibleOnly", tl!("Keep visible surfaces only when expanding")).tooltip(tl!(
        "Trim covered geometry on Expand Appearance. Live preview keeps the full surface. Transparent paints and surfaces exceeding visibility limits retain all faces."
    ));
    let cap =
        rows.flag("cap", c3(tl_later!("Cap"))).tooltip(tl!("Close the circular ends of open profiles. Partial sweeps also close their cut sides."));
    let mut out = vec![
        Param::section(tl!("Shape")),
        rows.degrees("angle", tl!("Revolve angle"), SWEEP_RANGE, 1),
        rows.choice(effect, "edge", tl!("Axis side")),
        rows.length("offset", tl!("Offset"), OFFSET_RANGE),
        cap,
        Param::section(tl!("View")),
        presets_row(|fields, key, value| set_rotation(fields, key, &value, REVOLVE_ROTATION)),
        rows.rotation("rotationX", tl!("Rotation X"), REVOLVE_ROTATION, 0.1),
        rows.rotation("rotationY", tl!("Rotation Y"), REVOLVE_ROTATION, 0.1),
        rows.rotation("rotationZ", tl!("Rotation Z"), REVOLVE_ROTATION, 0.1),
        rows.degrees("perspectiveAngle", tl!("Perspective"), PERSPECTIVE_RANGE, 1),
        Param::group(tl!("Advanced")).initially_open(false),
    ];
    out.extend(advanced);
    out.push(keep);
    out
}

/// Rotation presets, rotation and perspective for Extrude & Bevel, Inflate and Rotate, and the classic 3D effects,
/// which have the track cube below the presets.
fn view_rows(rows: &Rows, effect: &str, classic: bool) -> Vec<Param> {
    let _ = effect;
    let mut out = vec![Param::section(tl!("Rotation")), presets_row(|fields, key, value| set_rotation(fields, key, &value, VIEW_ROTATION))];
    if classic {
        out.push(super::track_cube::row());
    }
    for (key, name) in [("rotationX", tl!("Rotation X")), ("rotationY", tl!("Rotation Y")), ("rotationZ", tl!("Rotation Z"))] {
        out.push(rows.rotation(key, name, VIEW_ROTATION, 0.01));
    }
    out.push(rows.degrees("perspectiveAngle", tl!("Perspective"), PERSPECTIVE_RANGE, 1));
    out
}

/// The fields a rotation preset writes.
const ROTATION_KEYS: [&str; 3] = ["rotationX", "rotationY", "rotationZ"];
/// The degrees Revolve's Rotation X, Y and Z rows take, and those the other effects' rows take.
const REVOLVE_ROTATION: (f64, f64) = (-360.0, 360.0);
const VIEW_ROTATION: (f64, f64) = (-180.0, 180.0);

/// Sets a rotation from outside the rows: degrees in `range`. The presets row, which is listed before the rotations,
/// takes their fields; its own key holds no value.
fn set_rotation(fields: &mut DialogFields, key: &str, value: &Value, range: (f64, f64)) -> Result<(), String> {
    if !ROTATION_KEYS.contains(&key) {
        return Err(FieldRefusal::Unknown.message(key));
    }
    set_number_in(fields, key, value, range)
}

/// The rotation presets by name, then Custom for angles none of them has. `rule` is [`set_rotation`] over the range of
/// the rows under it.
fn presets_row(rule: SetRule) -> Param {
    let names = [
        tl!("Front"),
        tl!("Back"),
        tl!("Left"),
        tl!("Right"),
        tl!("Top"),
        tl!("Bottom"),
        tl!("Off-Axis Front"),
        tl!("Off-Axis Back"),
        tl!("Off-Axis Left"),
        tl!("Off-Axis Right"),
        tl!("Off-Axis Top"),
        tl!("Off-Axis Bottom"),
        tl!("Isometric Left"),
        tl!("Isometric Right"),
        tl!("Isometric Top"),
        tl!("Isometric Bottom"),
    ];
    Param::custom("__rotationPreset", tl!("Presets"), move |ui, fields, _| {
        let current = if ROTATION_KEYS.iter().any(|key| fields.is_mixed(key)) {
            None
        } else {
            let angles = ROTATION_KEYS.map(|key| fields.number(key).unwrap_or(0.0));
            ROTATION_PRESETS.iter().position(|(_, preset)| preset.iter().zip(angles).all(|(a, b)| (a - b).abs() < 0.005))
        };
        let mut titles: Vec<String> = names.iter().map(|n| (*n).to_string()).collect();
        titles.push(tl!("Custom").to_string());
        let at = current.unwrap_or(names.len());
        if let Some((_, angles)) = pick(ui, tl!("Presets"), &titles, Some(at), None).and_then(|i| ROTATION_PRESETS.get(i)) {
            for (key, angle) in ROTATION_KEYS.into_iter().zip(angles) {
                fields.set(key, *angle);
            }
            note_given(fields, ROTATION_KEYS);
        }
        ui.response()
    })
    .companions(ROTATION_KEYS)
    .on_set(rule)
}

/// The Lighting page of the effects that shade (the classic ones have `three_d_classic::surface_params`).
fn lighting_rows(data: &Data, fields: &DialogFields, rows: &Rows, place: Place, effect: &str) -> Vec<Param> {
    // A mixed Shading leaves the light settings on.
    let shaded = |p: Param| if fields.is_mixed("shade") { p } else { p.enabled_when("shade", true) };
    let mut out = vec![
        rows.flag("shade", tl!("Shading")),
        shaded(lighting_presets_row(effect)),
        shaded(light_editor(data, place, false)),
        shaded(place.lighting_row(rows.percent("ambient", tl!("Ambient Light"), AMBIENT_RANGE))),
    ];
    let environment = [
        shaded(rows.choice(effect, "environment", tl!("Environment")).tooltip(tl!(
            "The surroundings the surface reflects, scaled by Ambient Light. A rendered image shows Studio as even light without reflections."
        ))),
        shaded(place.lighting_row(rows.degrees("environmentRotation", tl!("Environment Rotation"), ENVIRONMENT_ROTATION_RANGE, 1))),
        shaded(place.lighting_row(rows.percent("environmentIntensity", tl!("Environment Intensity"), ENVIRONMENT_INTENSITY_RANGE))),
    ];
    if place == Place::Panel {
        // A frame's rows have a label column of their own: in the page's, these long labels would put every label of the
        // page above its slider at the width the panel opens at.
        out.push(Param::framed(""));
        out.extend(environment);
        out.push(Param::section_end("environmentEnd"));
    } else {
        out.extend(environment);
    }
    out.push(shaded(rows.flag("shadow", tl!("Shadows"))));
    if fields.bool("shadow").unwrap_or(false) || fields.is_mixed("shadow") {
        out.push(shaded(rows.choice(effect, "shadowPosition", tl!("Position"))));
        out.push(shaded(place.lighting_row(rows.percent("shadowDistance", tl!("Distance from Object"), PERCENT_RANGE))));
        out.push(shaded(place.lighting_row(rows.percent("shadowBounds", tl!("Shadow Bounds"), SHADOW_BOUNDS_RANGE))));
    }
    out
}

/// The lighting presets by name, then Custom for settings none of them has; a pick writes the preset's patch.
fn lighting_presets_row(effect: &str) -> Param {
    let keys: Vec<String> =
        vectorcraft_effects::default_params(effect).and_then(|p| p.as_object().map(|m| m.keys().cloned().collect())).unwrap_or_default();
    Param::custom("__lightingPreset", tl!("Presets"), move |ui, fields, _| {
        let names = [tl!("Standard"), tl!("Diffuse"), tl!("Top Left"), tl!("Right")];
        let params: serde_json::Map<String, Value> = keys.iter().filter_map(|k| value_of(fields, k).map(|v| (k.clone(), v))).collect();
        let current = vectorcraft_effects::matching_lighting_preset(&Value::Object(params));
        let mut titles: Vec<String> = names.iter().map(|n| (*n).to_string()).collect();
        titles.push(tl!("Custom").to_string());
        let at = current.unwrap_or(names.len());
        if let Some(preset) = pick(ui, tl!("Presets"), &titles, Some(at), None).and_then(|i| vectorcraft_effects::LIGHTING_PRESETS.get(i))
            && let Some(patch) = preset.params().as_object()
        {
            patch.iter().for_each(|(k, v)| set_value(fields, k, v));
            note_given(fields, patch.keys().map(String::as_str));
            fields.set("__light", 0i64);
        }
        ui.response()
    })
    .companions(["__light"])
    .on_set(|fields, key, value| match key {
        "__light" => set_light_index(fields, key, &value),
        _ => Err(FieldRefusal::Unknown.message(key)),
    })
}

/// The id of the footer's Reset all button.
pub const RESET_ALL: &str = "resetAll";

/// What Reset all puts back: the effect's defaults but the mapped graphics, Map Art with its options and the render
/// settings, which stay.
fn reset_defaults(effect: &str) -> serde_json::Map<String, Value> {
    let mut kept = vectorcraft_effects::default_params(effect).and_then(|d| d.as_object().cloned()).unwrap_or_default();
    for key in [
        vectorcraft_effects::GRAPHICS,
        vectorcraft_effects::RENDER,
        vectorcraft_effects::MAP_ART,
        vectorcraft_effects::MAP_RUNS,
        vectorcraft_effects::MAP_SHADE,
        vectorcraft_effects::MAP_INVISIBLE,
    ] {
        kept.remove(key);
    }
    kept
}

/// The dialog's Reset all, in its footer beside the page's hint as production placed it, so it stays in view however
/// long the page: off while every setting it puts back is at its default; none on the Map Art page.
pub fn reset_all_button(effect: &str, fields: &DialogFields) -> Option<(String, FooterButton)> {
    (fields.text("__page") != Some("mapArt")).then(|| {
        let tip =
            if effect == REVOLVE { tl!("Reset all Revolve settings to their defaults.") } else { tl!("Reset all 3D settings to their defaults.") };
        let enabled = differs_from(fields, &reset_defaults(effect));
        (RESET_ALL.to_owned(), FooterButton::new(tl!("Reset all"), DialogRole::Other).enabled(enabled).tooltip(tip).stays_open(true))
    })
}

/// Reset all's press: the shape, view and light back to their defaults, the first light selected.
pub fn reset_all(dialog: &mut HostedParamDialog, effect: &str) {
    let kept = reset_defaults(effect);
    let mut fields = dialog.fields().clone();
    kept.iter().for_each(|(k, v)| set_value(&mut fields, k, v));
    fields.set("__light", 0i64);
    note_given(&mut fields, kept.keys().map(String::as_str));
    for key in kept.keys().map(String::as_str).chain(["__light", GIVEN]) {
        match fields.get(key) {
            Some(value) if dialog.fields().get(key) != Some(value) => dialog.set_field(key, value.clone()),
            Some(_) => {}
            None => dialog.clear_field(key),
        }
    }
}

/// Drops from `params` the light settings `effect` doesn't take: the light editor lists all six, and the classic effects
/// take neither a colour nor a softness.
pub fn drop_untaken_light_keys(effect: &str, params: &mut serde_json::Map<String, Value>) {
    for (_, key) in LIGHT_KEYS {
        if let Some(value) = params.get(key)
            && vectorcraft_engine::cmd::params::check_effect_params(
                "effect.apply",
                effect,
                &Value::Object([(key.to_owned(), value.clone())].into_iter().collect()),
            )
            .is_err()
        {
            params.remove(key);
        }
    }
}

/// Each setting of a light in a list, with the effect parameter that holds it for the single light.
pub const LIGHT_KEYS: [(&str, &str); 6] = [
    ("color", "lightColor"),
    ("intensity", "lightIntensity"),
    ("rotation", "lightRotation"),
    ("height", "lightHeight"),
    ("softness", "lightSoftness"),
    ("behind", "lightBehind"),
];

/// The explicit lights of `fields`, when it has a usable list.
pub(crate) fn explicit_lights(fields: &DialogFields) -> Option<Vec<Value>> {
    let list: Vec<Value> = match fields.get("lights")? {
        FieldValue::Json(Value::Array(a)) => a.clone(),
        // A list of objects reads back as a list of `Json` values.
        FieldValue::List(items) => items
            .iter()
            .map(|i| match i {
                FieldValue::Json(v) => v.clone(),
                other => serde_json::to_value(other).unwrap_or(Value::Null),
            })
            .collect(),
        _ => return None,
    };
    (!list.is_empty() && list.len() <= vectorcraft_three_d::MAX_LIGHTS).then_some(list)
}

/// Selects a light from the explicit list, or the single light when there is no list.
fn set_light_index(fields: &mut DialogFields, key: &str, value: &Value) -> Result<(), String> {
    let last = explicit_lights(fields).map_or(0, |lights| lights.len() as i64 - 1);
    set_count_in(fields, key, value, (0, last))
}

fn light_index(fields: &DialogFields, count: usize) -> usize {
    fields.int("__light").and_then(|v| usize::try_from(v).ok()).unwrap_or(0).min(count.saturating_sub(1))
}

/// The Intensity, in percent, that every 3D effect draws a light of an explicit list with when the light gives none.
fn list_light_intensity() -> f64 {
    vectorcraft_three_d::Light::default().intensity * 100.0
}

/// Overlays the selected light's settings. For omitted settings the effect supports, use the light-list defaults,
/// which match modern Revolve's defaults. Selecting another light creates no document history.
pub(crate) fn selected_light(fields: &DialogFields) -> DialogFields {
    let mut selected = fields.clone();
    selected.remove("lights");
    if let Some(list) = explicit_lights(fields)
        && let Some(light) = list.get(light_index(fields, list.len()))
    {
        let effect_defaults = fields.text("__effect").and_then(vectorcraft_effects::default_params);
        let list_defaults = vectorcraft_effects::default_params(REVOLVE);
        for (key, field) in LIGHT_KEYS {
            let default = list_defaults.as_ref().and_then(|defaults| defaults.get(field));
            let supported = effect_defaults.as_ref().and_then(|defaults| defaults.get(field));
            if let Some(value) = light.get(key).or(supported.and(default)) {
                set_value(&mut selected, field, value);
            }
        }
    }
    selected
}

/// The selected light's options, as the gizmo reads them.
pub fn light_options(fields: &DialogFields) -> vectorcraft_three_d::Revolve {
    vectorcraft_effects::revolve_options(&Value::Object(json_of(&[], &selected_light(fields))))
}

/// The six settings of a light held in `fields`, as a light record.
pub(crate) fn light_record(fields: &DialogFields) -> Value {
    Value::Object(LIGHT_KEYS.iter().filter_map(|(key, field)| value_of(fields, field).map(|v| ((*key).into(), v))).collect())
}

/// Writes the selected light's settings from `selected` back into `fields`.
pub(crate) fn store_selected(fields: &mut DialogFields, selected: &DialogFields) {
    if let Some(mut list) = explicit_lights(fields) {
        let index = light_index(fields, list.len());
        if let Some(light) = list.get_mut(index) {
            *light = light_record(selected);
        }
        fields.set("lights", FieldValue::Json(Value::Array(list)));
    } else {
        for (_, key) in LIGHT_KEYS {
            if let Some(value) = value_of(selected, key) {
                set_value(fields, key, &value);
            }
        }
    }
}

/// Sets one setting of the selected light.
pub(crate) fn set_light_value(fields: &mut DialogFields, key: &str, value: Value) {
    let mut selected = selected_light(fields);
    set_value(&mut selected, key, &value);
    store_selected(fields, &selected);
}

/// Set as mixed in the selected light's rows when the selected objects show different colors for that light of their lists.
/// `lightColor` keeps the first object's color there, which the rows write back with the light's other settings.
const LIGHT_COLOR_MIXED: &str = "__lightColorMixed";

/// Picker request keys indexed by light, so the answer goes to the light the picker opened for. The 3D and Materials
/// panel marks a key as mixed when the selected objects show different colors for that light.
pub const LIGHT_PICKS: [&str; vectorcraft_three_d::MAX_LIGHTS] = [
    "__lightPick0",
    "__lightPick1",
    "__lightPick2",
    "__lightPick3",
    "__lightPick4",
    "__lightPick5",
    "__lightPick6",
    "__lightPick7",
    "__lightPick8",
    "__lightPick9",
];

/// The light list, or the single light's six settings, for the light targeted by `key`. A missing target has no snapshot.
pub fn picked_lights(host: &craft::ui::dialog::DialogHost, parent: craft::ui::dialog::DialogId, key: &str) -> Option<Value> {
    let index = LIGHT_PICKS.iter().position(|&pick| pick == key)?;
    let fields = host.get_by_id::<HostedParamDialog>(parent)?.fields();
    if let Some(list) = explicit_lights(fields) {
        list.get(index)?.as_object()?;
        Some(Value::Array(list))
    } else {
        (index == 0).then(|| light_record(fields))
    }
}

/// Writes the picker answer to the light it opened for, on any page, while the opening lights still match.
pub fn answer_light_color(
    host: &mut craft::ui::dialog::DialogHost,
    parent: craft::ui::dialog::DialogId,
    key: &str,
    opened: Option<&Value>,
    color: Srgba,
) -> Option<()> {
    let lights = picked_lights(host, parent, key)?;
    if Some(&lights) != opened {
        return None;
    }
    let dialog = host.get_mut_by_id::<HostedParamDialog>(parent)?;
    let hex = color.with_alpha(1.0).to_hex();
    if let Value::Array(mut list) = lights {
        let index = LIGHT_PICKS.iter().position(|&pick| pick == key)?;
        let light = list.get_mut(index)?.as_object_mut()?;
        if light.get("color").and_then(Value::as_str).is_some_and(|stored| stored.eq_ignore_ascii_case(&hex))
            || (hex == "#ffffff" && !light.contains_key("color"))
        {
            return Some(());
        }
        light.insert("color".into(), Value::String(hex));
        dialog.set_field("lights", FieldValue::Json(Value::Array(list)));
    } else if dialog.fields().text("lightColor").is_none_or(|stored| !stored.eq_ignore_ascii_case(&hex)) {
        dialog.set_field("lightColor", FieldValue::Text(hex));
    }
    Some(())
}

/// Parses a stored light or custom shading color in the engine's opaque `#rrggbb` form.
pub fn parse_rgb_hex(hex: &str) -> Option<Srgba> {
    let digits = hex.strip_prefix('#')?;
    if digits.len() != 6 || !digits.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    Srgba::from_hex(hex)
}

/// The color swatch of the light in `light`: the color to open the picker with once it is pressed, and its response.
fn light_swatch(ui: &mut egui::Ui, light: &DialogFields, cx: &CustomContext) -> (Option<Srgba>, egui::Response) {
    let color = light.text("lightColor").and_then(parse_rgb_hex).unwrap_or(Srgba::rgb(1.0, 1.0, 1.0));
    let mixed = light.is_mixed("lightColor") || light.is_mixed(LIGHT_COLOR_MIXED);
    let fill = if mixed { Mixed::Mixed } else { Mixed::Same(color) };
    let swatch = Swatch::new(tl!("Color"), fill).tooltip(tl!("Color")).drawn(cx.drawn_color(color)).show(ui);
    (swatch.clicked.then_some(color), swatch.response)
}

/// The light's color swatch asks for the picker, which [`light_editor`] passes on under the light's own key.
fn light_color_row() -> Param {
    Param::custom("lightColor", tl!("Color"), |ui, fields, cx| {
        let (pressed, response) = light_swatch(ui, fields, cx);
        if let Some(color) = pressed {
            cx.pick_color("lightColor", color);
        }
        response
    })
    .opens_with("#ffffff")
}

/// The selected light's settings as the editor shows them: marked mixed in color where the selected objects differ.
fn editor_light(fields: &DialogFields) -> DialogFields {
    let mut selected = selected_light(fields);
    let index = light_index(fields, explicit_lights(fields).map_or(1, |list| list.len()));
    if LIGHT_PICKS.get(index).is_some_and(|key| fields.is_mixed(key)) {
        selected.set_mixed(LIGHT_COLOR_MIXED);
    }
    selected
}

/// The default Rotation as the Rotation row holds it: the row rounds to a tenth of a degree, and the default has more digits.
fn default_rotation_in_row() -> f64 {
    super::revolve_lights::round(DEFAULT_LIGHT.0)
}

/// Gives the Rotation row of `selected` the default Rotation in the row's own tenths, so its reset mark is clear.
/// Returns the Rotation from before, for [`rotation_from_row`]; none while it is mixed.
fn rotation_to_row(selected: &mut DialogFields) -> Option<f64> {
    let stored = selected.number("lightRotation");
    if stored == Some(DEFAULT_LIGHT.0) {
        selected.set("lightRotation", default_rotation_in_row());
    }
    stored
}

/// Stores the exact default Rotation when the row shows it: after a reset, and when the row left the default as it was.
/// `stored` is what [`rotation_to_row`] returned; the row's rounded default stored in a file stays until an edit.
fn rotation_from_row(selected: &mut DialogFields, stored: Option<f64>) {
    let shown = Some(default_rotation_in_row());
    if stored != shown && selected.number("lightRotation") == shown {
        selected.set("lightRotation", DEFAULT_LIGHT.0);
    }
}

/// The rows of one light's settings. The classic effects' lights have no color.
fn light_rows(classic: bool) -> Vec<Param> {
    let settings = [
        light_color_row(),
        Param::new(
            "lightIntensity",
            tl!("Intensity"),
            ParamKind::range(PERCENT_RANGE.0, PERCENT_RANGE.1, if classic { 100.0 } else { list_light_intensity() }, SliderScale::Linear),
        )
        .decimals(1)
        .unit(UnitKind::Percent)
        .resettable(),
        Param::new(
            "lightRotation",
            tl!("Rotation"),
            ParamKind::range(LIGHT_ROTATION_RANGE.0, LIGHT_ROTATION_RANGE.1, default_rotation_in_row(), SliderScale::Linear),
        )
        .decimals(1)
        .unit(UnitKind::Degrees)
        .resettable(),
        Param::new("lightHeight", tl!("Height"), ParamKind::range(LIGHT_HEIGHT_RANGE.0, LIGHT_HEIGHT_RANGE.1, DEFAULT_LIGHT.1, SliderScale::Linear))
            .decimals(1)
            .unit(UnitKind::Degrees)
            .resettable(),
        Param::new("lightSoftness", tl!("Softness"), ParamKind::range(PERCENT_RANGE.0, PERCENT_RANGE.1, 0.0, SliderScale::Linear))
            .decimals(1)
            .unit(UnitKind::Percent)
            .resettable(),
        Param::new("lightBehind", tl!("Light behind the object"), ParamKind::bool(false)).resettable(),
    ];
    settings.into_iter().filter(|p| !(classic && p.key == "lightColor")).collect()
}

/// The key of the [`light_editor`] row.
const LIGHTS_ROW: &str = "lights";

/// The lights: the list with Add and Delete, the sphere (the panel and the classic dialogs; the other dialogs move
/// lights with the rings on the artboard) and the selected light's settings, without the Color row in the panel, whose
/// list has the swatch.
pub(crate) fn light_editor(_data: &Data, place: Place, classic: bool) -> Param {
    let rows = light_rows(classic).into_iter().filter(|row| !(place == Place::Panel && row.key == "lightColor"));
    let settings: Vec<Param> = rows.map(|row| place.lighting_row(row)).collect();
    Param::custom(LIGHTS_ROW, tl!("Lights"), move |ui, fields, cx| {
        // The list with its buttons and sphere, then the selected light's settings, a stack gap apart.
        super::form::stacked(ui, fields, |ui, fields| {
            Stack::new().gap(Gap::Stack).show(ui, |ui, _| {
                Stack::new().show(ui, |ui, _| light_list(ui, fields, cx, place, classic));
                let mut selected = editor_light(fields);
                let before = light_record(&selected);
                let rotation = rotation_to_row(&mut selected);
                let pick = LIGHT_PICKS.get(light_index(fields, explicit_lights(fields).map_or(1, |list| list.len())));
                // Explicit lights share the rendered Light defaults, including for Classic effects.
                // The legacy single-light Classic fields retain their own intensity default of 100.
                let list_settings = (classic && explicit_lights(fields).is_some()).then(|| {
                    let mut rows = settings.clone();
                    if let Some(intensity) = rows.iter_mut().find(|row| row.key == "lightIntensity") {
                        intensity.kind = ParamKind::range(PERCENT_RANGE.0, PERCENT_RANGE.1, list_light_intensity(), SliderScale::Linear);
                    }
                    rows
                });
                // The light's rows share the page's label column, and their sliders stand beside their captions as the
                // page's do.
                let mut rows = ParamRows::new(tl!("Light Settings"), list_settings.as_deref().unwrap_or(&settings), Bind::bound(&mut selected))
                    .joined(true)
                    .sliders(SliderFieldLayout::Inline);
                if let Some(drawn) = cx.drawn_colors() {
                    rows = rows.drawn_colors(drawn);
                }
                let out = rows.show(ui);
                cx.gesture(&out.events);
                // The nested rows report the swatch's press to this row, which passes it on to the host.
                if let (Some(request), Some(key)) = (out.pick_color, pick) {
                    cx.pick_color(key, request.color.unwrap_or(Srgba::rgb(1.0, 1.0, 1.0)));
                }
                rotation_from_row(&mut selected, rotation);
                if light_record(&selected) != before {
                    store_selected(fields, &selected);
                }
            });
        })
    })
    .companions(LIGHT_KEYS.iter().map(|(_, k)| *k).chain(["__light"]))
    .on_set(set_light_field)
    .full_width()
}

/// An icon Button named `label`, in its tooltip too, that reports a press.
fn icon_pressed(ui: &mut egui::Ui, icon: &'static str, label: &'static str, enabled: bool) -> bool {
    IconButton::new(IconId::new(icon)).label(label).tooltip(label).enabled(enabled).show(ui).clicked()
}

/// The light list with Add Light and Delete Light, and the sphere where `place` and `classic` show it. The panel is
/// narrow and shows the whole page at once, so there the light's color is on the list's line, and Add Light and Delete
/// Light are icons on one line with the button that moves the light to the other side of the object.
fn light_list(ui: &mut egui::Ui, fields: &mut DialogFields, cx: &mut CustomContext, place: Place, classic: bool) {
    let mut list = explicit_lights(fields).unwrap_or_else(|| vec![light_record(fields)]);
    let mut index = light_index(fields, list.len());
    let titles: Vec<String> = (1..=list.len()).map(|i| format!("{} {i}", c3("Light"))).collect();
    // Add Light is off while a setting of the single light is mixed.
    let mixed = explicit_lights(fields).is_none() && LIGHT_KEYS.iter().any(|(_, key)| fields.is_mixed(key));
    let (can_add, can_delete) = (list.len() < vectorcraft_three_d::MAX_LIGHTS && !mixed, list.len() > 1);
    // A row's body may run more than once in a pass: it reports the presses, which apply after it.
    let (mut next, mut color, mut add, mut delete, mut turn) = (None, None, false, false, false);
    if place == Place::Panel {
        let shown = editor_light(fields);
        Row::new().wrap(true).show(ui, |ui, _| {
            next = next.or(pick(ui, tl!("Lights"), &titles, Some(index), None));
            if !classic {
                color = color.or(light_swatch(ui, &shown, cx).0);
            }
        });
        Row::new().wrap(true).show(ui, |ui, _| {
            add |= icon_pressed(ui, "plus", tl!("Add Light"), can_add);
            delete |= icon_pressed(ui, "trash", tl!("Delete Light"), can_delete);
            turn |= super::revolve_lights::side_button(ui, fields, classic);
        });
    } else {
        next = pick(ui, tl!("Lights"), &titles, Some(index), None);
        Row::new().show(ui, |ui, _| {
            add |= pressed(ui, tl!("Add Light"), can_add, None);
            delete |= pressed(ui, tl!("Delete Light"), can_delete, None);
        });
    }
    if let (Some(color), Some(key)) = (color, LIGHT_PICKS.get(index)) {
        cx.pick_color(key, color);
    }
    if let Some(next) = next {
        index = next;
    }
    if add {
        let mut added = selected_light(fields);
        let defaults = vectorcraft_effects::default_params(fields.text("__effect").unwrap_or_default()).unwrap_or(json!({}));
        for (_, key) in LIGHT_KEYS {
            if let Some(value) = defaults.get(key) {
                set_value(&mut added, key, value);
            }
        }
        // A light in a list starts at the intensity its reset gives, in the classic effects too.
        set_value(&mut added, "lightIntensity", &json!(list_light_intensity()));
        set_value(&mut added, "lightRotation", &json!(0.0));
        set_value(&mut added, "lightHeight", &json!(90.0));
        list.push(light_record(&added));
        index = list.len() - 1;
        fields.set("lights", FieldValue::Json(Value::Array(list.clone())));
    }
    if delete && index < list.len() {
        list.remove(index);
        index = index.min(list.len().saturating_sub(1));
        fields.set("lights", FieldValue::Json(Value::Array(list.clone())));
    }
    fields.set("__light", i64::try_from(index).unwrap_or(0));
    if place == Place::Panel || classic {
        super::revolve_lights::sphere(ui, fields, cx, classic);
        // The panel has this button beside Add Light and Delete Light.
        turn |= place == Place::Dialog && super::revolve_lights::side_button(ui, fields, classic);
    }
    if turn {
        super::revolve_lights::turn_side(fields, cx, classic);
    }
}

/// The light editor's set-time rule: a light setting set from outside goes to the selected light, as its rows do.
fn set_light_field(fields: &mut DialogFields, key: &str, value: Value) -> Result<(), String> {
    if key == "__light" {
        return set_light_index(fields, key, &value);
    }
    if LIGHT_KEYS.iter().any(|(_, k)| *k == key) {
        if !value.is_null()
            && let Some(range) = number_range(fields.text("__effect"), key)
        {
            number_in(key, &value, range)?;
        }
        set_light_value(fields, key, value);
    } else {
        set_value(fields, key, &value);
    }
    Ok(())
}

/// What the interface's tests read of this module.
#[cfg(any(test, feature = "testing"))]
pub mod testing {
    use super::{DialogFields, Value};

    /// `default_rotation_in_row` of this module.
    pub fn default_rotation_in_row() -> f64 {
        super::default_rotation_in_row()
    }

    /// `explicit_lights` of this module.
    pub fn explicit_lights(fields: &DialogFields) -> Option<Vec<Value>> {
        super::explicit_lights(fields)
    }

    /// `page_tabs` of this module.
    pub fn page_tabs(ui: &mut egui::Ui, fields: &mut DialogFields, pages: &[(&'static str, &'static str)]) {
        super::page_tabs(ui, fields, pages)
    }

    /// `rotation_from_row` of this module.
    pub fn rotation_from_row(selected: &mut DialogFields, stored: Option<f64>) {
        super::rotation_from_row(selected, stored)
    }

    /// `rotation_to_row` of this module.
    pub fn rotation_to_row(selected: &mut DialogFields) -> Option<f64> {
        super::rotation_to_row(selected)
    }

    /// `selected_light` of this module.
    pub fn selected_light(fields: &DialogFields) -> DialogFields {
        super::selected_light(fields)
    }
}
