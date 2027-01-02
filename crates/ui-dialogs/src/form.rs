//! The parameter lists of the dialogs: the generic form dialogs' rows ([`grid_params`]), a plug-in's rows from its
//! manifest ([`plugin_params`]) and the JSON ↔ dialog values pair ([`fields_of`], [`json_of`]) that hosted parameter
//! dialogs use.

use std::collections::HashMap;

use craft::ui::contract::{Bind, Show as _, ShowContainer as _};
use craft::ui::layout_components::Stack;
use craft::ui::patterns::form_dialogs::{DialogFields, FieldValue, Param, ParamKind, ParamTab};
use craft::ui::runtime::env::{Label, LengthUnits, UnitKind};
use craft::ui::runtime::measure;
use craft::ui::text::TextField;
use craft::ui::value_drag::SliderScale;
use serde_json::{Map, Value, json};
use vectorcraft_plugins::{Manifest, Param as PluginParam, ParamSpec};

use crate::i18n::LangExt as _;
use crate::row_color::{ColorForm, same_color};

/// The fields of the form dialogs ([`grid_params`]) that are distances, by dialog kind.
fn lengths(kind: &str) -> &'static [&'static str] {
    match kind {
        "move" => &["dx", "dy", "distance"],
        "rectangle" | "ellipse" | "rectangularGrid" | "polarGrid" => &["width", "height"],
        "roundedRectangle" => &["width", "height", "radius"],
        "polygon" | "spiral" => &["radius"],
        "star" => &["radius1", "radius2"],
        "lineSegment" => &["length"],
        "arc" => &["lengthX", "lengthY"],
        "offsetPath" => &["offset"],
        _ => &[],
    }
}

/// The fields of the form dialogs ([`grid_params`]) that are angles or percentages, with their unit: fields that
/// ↑/↓ step by one (Shift: ten) and that do math, as the distances do.
fn unit_of(kind: &str, key: &str) -> Option<UnitKind> {
    match (kind, key) {
        ("rotate" | "shear" | "reflect" | "move" | "lineSegment", "angle") | ("shear", "axisAngle") => Some(UnitKind::Degrees),
        ("scale", "sx" | "sy") | ("spiral", "decay") => Some(UnitKind::Percent),
        _ => None,
    }
}

/// The bounds for a count row.
fn count_range(kind: &str, key: &str) -> Option<(i64, i64)> {
    match (kind, key) {
        ("rectangularGrid", "rows" | "columns") | ("polarGrid", "concentric" | "radial") => Some((0, 999)),
        ("polygon", "sides") => Some((3, 1000)),
        ("star", "points") | ("spiral", "segments") | ("ellipse", "anchors") => Some((2, 1000)),
        _ => None,
    }
}

/// An integer row kind with the dialog's count bounds and opening default.
pub fn count_kind(kind: &str, key: &str, default: i64) -> ParamKind {
    let range = count_range(kind, key);
    ParamKind::int(range.map(|(least, _)| least), range.map(|(_, most)| most), default)
}

/// The fields of the form dialogs ([`grid_params`]) that the dialog's own body draws, by dialog kind.
fn own_rows(kind: &str) -> &'static [&'static str] {
    match kind {
        // The grids' Reference Point is their 9-point locator.
        "rectangularGrid" | "polarGrid" => &["reference"],
        "polygon" | "star" => &["edgeLength"],
        _ => &[],
    }
}

/// The fields of the form dialogs ([`grid_params`]) that come first, in this order (the others follow by
/// name).
fn order(kind: &str) -> &'static [&'static str] {
    match kind {
        "move" => &["dx", "dy", "distance", "angle"],
        "offsetPath" => &["offset", "joins", "miterLimit"],
        "rectangularGrid" => &["width", "height", "rows", "rowSkew", "columns", "columnSkew"],
        "polarGrid" => &["width", "height", "concentric", "concentricSkew", "radial", "radialSkew"],
        "spiral" => &["radius", "decay", "segments"],
        "artboardOptions" => &["name", "width", "height"],
        "lineSegment" => &["length", "angle"],
        "shear" => &["angle", "axis", "axisAngle"],
        _ => &[],
    }
}

/// The fields of the form dialogs ([`grid_params`]) that share a line ([`paired`]), by dialog kind.
fn pairs(kind: &str) -> &'static [(&'static str, &'static str)] {
    match kind {
        "move" => &[("dx", "dy"), ("distance", "angle")],
        "scale" => &[("sx", "sy")],
        "rectangularGrid" | "polarGrid" => &[("width", "height")],
        _ => &[],
    }
}

/// `rows` with the two rows of each of `pairs` on one line, or one under the other where the dialog is too narrow for
/// both. A pair counts only where its second row follows its first in `rows`; every other row stays as it is.
pub fn paired(rows: Vec<Param>, pairs: &[(&str, &str)]) -> Vec<Param> {
    let mut rest = rows.into_iter().peekable();
    let mut out = Vec::with_capacity(rest.len());
    while let Some(row) = rest.next() {
        let next = rest.next_if(|next| pairs.contains(&(row.key.as_str(), next.key.as_str())));
        match next {
            // A line that starts with a check box starts where the fields do, past the captions.
            Some(next) if matches!(row.kind, ParamKind::Bool { .. }) => out.extend([row, next.beside_previous()]),
            Some(next) => out.extend([row.beside_next(), next]),
            None => out.push(row),
        }
    }
    out
}

/// The form dialog ([`grid_params`]) fields that are a grid tool's divider skew, a slider in percent: the
/// words at the two ends of its rail (where the dividers crowd to), in the UI language.
fn skew_ends(kind: &str, key: &str) -> Option<(&'static str, &'static str)> {
    match (kind, key) {
        ("rectangularGrid", "rowSkew") => Some((tl!("Bottom"), tl!("Top"))),
        // The radial dividers gather on that side of the top one.
        ("rectangularGrid", "columnSkew") | ("polarGrid", "radialSkew") => Some((tl!("Left"), tl!("Right"))),
        ("polarGrid", "concentricSkew") => Some((tl!("Inside"), tl!("Outside"))),
        _ => None,
    }
}

/// The choices of a form dialog's ([`grid_params`]) dropdown field, as (value, label in the UI
/// language); empty for a field typed as text.
fn choices(kind: &str, key: &str) -> Vec<(&'static str, &'static str)> {
    // The axes in the "axis" context: some languages read the plain Horizontal and Vertical as
    // type orientations.
    let axis = |value, label| (value, crate::i18n::tr_ctx(crate::i18n::current(), "axis", label));
    match (kind, key) {
        ("offsetPath", "joins") => vec![("miter", tl!("Miter")), ("round", tl!("Round")), ("bevel", tl!("Bevel"))],
        ("average", "axis") => vec![axis("horizontal", "Horizontal"), axis("vertical", "Vertical"), axis("both", "Both")],
        ("reflect" | "shear", "axis") => vec![axis("horizontal", "Horizontal"), axis("vertical", "Vertical"), axis("angle", "Angle")],
        _ => vec![],
    }
}

/// A row's label from its text: the parameter rows draw the colon themselves.
pub fn label(text: &str) -> Label {
    Label::from(text.trim_end_matches([':', '：', ' ', '\u{a0}']).to_owned())
}

/// The generic form dialog's rows ([`order`]ed; positions, indices, UI-only keys, booleans and the kind's
/// [`own_rows`] left out): the distances in `units`, the [`choices`] as dropdowns, the [`skew_ends`] fields as
/// sliders and the [`pairs`] on one line. A dialog adds its own rows after the returned list.
pub fn grid_params(kind: &str, fields: &Map<String, Value>, units: LengthUnits) -> Vec<Param> {
    let (distances, first, own) = (lengths(kind), order(kind), own_rows(kind));
    let mut rows: Vec<(&String, &Value)> = fields
        .iter()
        .filter(|(k, v)| !matches!(k.as_str(), "x" | "y" | "origin" | "index") && !k.starts_with("__") && !v.is_boolean())
        .filter(|(k, _)| !own.contains(&k.as_str()))
        .collect();
    // Stable: the fields `order` doesn't name keep their order after the ones it does.
    rows.sort_by_key(|(k, _)| first.iter().position(|f| *f == k.as_str()).unwrap_or(first.len()));
    let rows = rows
        .into_iter()
        .map(|(k, value)| {
            let key = k.as_str();
            let number = value.as_f64().unwrap_or(0.0);
            let name = match (kind, key) {
                ("shear", "axisAngle") => tl!("Axis Angle").to_owned(),
                ("rectangularGrid", "rows") => tl!("Horizontal Dividers:").to_owned(),
                ("rectangularGrid", "columns") => tl!("Vertical Dividers:").to_owned(),
                ("polarGrid", "concentric") => tl!("Concentric Dividers:").to_owned(),
                ("polarGrid", "radial") => tl!("Radial Dividers:").to_owned(),
                _ => humanized(key),
            };
            let options = choices(kind, key);
            if distances.contains(&key) {
                Param::number(key, label(&name), number, 1.0, 3).length(units)
            } else if let Some(unit) = unit_of(kind, key) {
                let row = Param::number(key, label(&name), number, 1.0, 3).unit(unit);
                // Shear's Axis Angle is the axis while the Angle axis is chosen, and keeps its value otherwise.
                if (kind, key) == ("shear", "axisAngle") { row.enabled_when("axis", "angle") } else { row }
            } else if let Some((low, high)) = skew_ends(kind, key) {
                let max = craft_geom::shapes::GRID_SKEW_MAX;
                Param::new(key, label(tl!("Skew:")), ParamKind::range(-max, max, number, SliderScale::Linear))
                    .unit(UnitKind::Percent)
                    .marks_labelled([(-max, low.to_owned()), (max, high.to_owned())])
            } else if !options.is_empty() {
                let entries = options.iter().map(|(v, l)| ((*v).to_owned(), Label::from((*l).to_owned()))).collect();
                Param::new(key, label(&name), ParamKind::choice(entries, value.as_str().map(str::to_owned)))
            } else if let Some(count) = value.as_i64() {
                // PLAN: the sheet types every other field as text; a numeric value stays a number so the command
                // reads the integer it was given.
                Param::new(key, label(&name), count_kind(kind, key, count))
            } else if value.is_number() {
                Param::number(key, label(&name), number, 1.0, 3)
            } else {
                Param::new(key, label(&name), ParamKind::text(value.as_str().unwrap_or_default()))
            }
        })
        .collect();
    paired(rows, pairs(kind))
}

/// Whether `id` is a flag option offered by `row`.
fn is_flag_id(row: Option<&Param>, id: &str) -> bool {
    matches!(id, "true" | "false")
        && row.is_some_and(|row| matches!(&row.kind, ParamKind::Radio { options, .. } if options.iter().any(|(option, _)| option == id)))
}

/// The dialog value of the JSON `value` of the row `row` (`None` for a key no row has), a color in the form `colors`.
fn field_value(colors: ColorForm, row: Option<&Param>, value: &Value) -> Option<FieldValue> {
    match row.map(|p| &p.kind) {
        Some(ParamKind::Range { .. } | ParamKind::Number { .. } | ParamKind::Angle { .. } | ParamKind::OptionalNumber { .. }) => {
            value.as_f64().map(FieldValue::Number)
        }
        // A recorded count can be 3.0.
        Some(ParamKind::Int { .. }) if whole_number(value).is_some() => whole_number(value).map(FieldValue::Int),
        Some(ParamKind::Color { .. }) => colors.shown(value).map(FieldValue::Color),
        Some(ParamKind::Point { .. }) => match value.as_array()?.as_slice() {
            [x, y] => Some(FieldValue::Point([x.as_f64()?, y.as_f64()?])),
            _ => None,
        },
        // A pair of radio buttons over a flag (Relative / Absolute): the ids are "true" and "false".
        Some(ParamKind::Radio { .. }) if value.is_boolean() => {
            let flag = value.as_bool()?;
            let id = if flag { "true" } else { "false" };
            Some(if is_flag_id(row, id) { FieldValue::Text(id.into()) } else { FieldValue::Bool(flag) })
        }
        // Use the renderer's mode for each spelling, including Normal for unknown names and the effect's default for
        // a legacy value that is not text.
        Some(ParamKind::Blend { default, .. }) => value
            .as_str()
            .map(|s| vectorcraft_effects::blend_mode_id(vectorcraft_effects::blend_mode(s)))
            .or_else(|| default.clone())
            .map(FieldValue::Text),
        // A custom row's list, and one a key no row has carries through (an export's `artboards: [0, 1]`), stay JSON: a
        // list of whole numbers would read back as a grid, and one of two or three as a point or colour.
        Some(ParamKind::Custom(_)) | None if value.is_array() => Some(FieldValue::Json(value.clone())),
        _ => serde_json::from_value(value.clone()).ok(),
    }
}

/// The JSON value of the dialog value `value` of the row `row`: a number is encoded as [`typed_number`] does, and a color
/// in the form `colors`.
pub(crate) fn json_value(colors: ColorForm, row: Option<&Param>, value: &FieldValue) -> Value {
    match value {
        FieldValue::Number(x) => typed_number(*x),
        FieldValue::Color(rgb) => colors.stored(*rgb),
        FieldValue::Text(id) if is_flag_id(row, id) => json!(id == "true"),
        FieldValue::Json(json) => json.clone(),
        other => serde_json::to_value(other).unwrap_or_default(),
    }
}

/// The dialog values of the JSON `json`, each by its row's kind in `params`; a key no row has passes through.
pub fn fields_of(params: &[Param], json: &Map<String, Value>) -> DialogFields {
    fields_in(ColorForm::Working, params, json)
}

/// [`fields_of`] for the JSON of parameters that hold their colors in the form `colors`.
pub fn fields_in(colors: ColorForm, params: &[Param], json: &Map<String, Value>) -> DialogFields {
    let mut fields = DialogFields::new();
    for (key, value) in json {
        if let Some(v) = field_value(colors.of_param(key), params.iter().find(|p| p.key == *key), value) {
            fields.set(key.as_str(), v);
        }
    }
    fields
}

/// The non-null values that [`fields_of`] leaves out, any value but a boolean on a check box row, text matching a flag
/// radio option that [`json_of`] would write as a boolean, and arrays on choice, radio or integer rows.
pub(crate) fn unread_of(params: &[Param], json: &Map<String, Value>) -> Map<String, Value> {
    let read = fields_of(params, json);
    let is_unread = |key: &str, value: &Value| {
        let row = || params.iter().find(|p| p.key == key);
        match value {
            Value::Null => false,
            _ if !read.contains(key) => true,
            _ if matches!(row().map(|p| &p.kind), Some(ParamKind::Bool { .. })) => !value.is_boolean(),
            Value::String(id) => is_flag_id(row(), id),
            Value::Array(_) => {
                matches!(row().map(|p| &p.kind), Some(ParamKind::Choice { .. } | ParamKind::Radio { .. } | ParamKind::Int { .. }))
            }
            _ => false,
        }
    };
    json.iter().filter(|(key, value)| is_unread(key, value)).map(|(key, value)| (key.clone(), value.clone())).collect()
}

/// Shows `body` in a `Stack` as rows of a custom dialog row that edit `fields`. The stack may run its body more than
/// once in a pass: every run edits a copy of the values as they stand here, and the copy of the run that is not a
/// measuring run replaces them after the stack.
pub fn stacked(ui: &mut egui::Ui, fields: &mut DialogFields, mut body: impl FnMut(&mut egui::Ui, &mut DialogFields)) -> egui::Response {
    let before = fields.clone();
    let mut edited = None;
    let shown = Stack::new().show(ui, |ui, _| {
        let mut run = before.clone();
        body(ui, &mut run);
        if measure::effect(ui.ctx(), "dialog rows edit their values") {
            edited = Some(run);
        }
    });
    if let Some(edited) = edited {
        *fields = edited;
    }
    shown.output
}

/// The command or effect parameters of the dialog values `fields`: the UI-only keys (`__*`, `preview`) are dropped.
pub fn json_of(params: &[Param], fields: &DialogFields) -> Map<String, Value> {
    json_in(ColorForm::Working, params, fields)
}

/// [`json_of`] for parameters that hold their colors in the form `colors`.
pub fn json_in(colors: ColorForm, params: &[Param], fields: &DialogFields) -> Map<String, Value> {
    fields
        .iter()
        .filter(|(k, _)| !k.starts_with("__") && *k != "preview")
        .map(|(k, v)| (k.to_owned(), json_value(colors.of_param(k), params.iter().find(|p| p.key == k), v)))
        .collect()
}

/// The recorded colors that a dialog's color rows show, to keep until their rows show another color: a color row writes
/// the RGB color that shows as the one it holds, for every color. The default keeps nothing.
#[derive(Default)]
pub struct RecordedColors {
    /// The key of each color row, its recorded color, and the display color that it opened on.
    colors: Vec<(String, Value, [f32; 3])>,
}

impl RecordedColors {
    /// The values of `recorded` that have a color row in `rows`, which the dialog opens on the values `opening`.
    pub fn new(rows: &[Param], recorded: Map<String, Value>, opening: &DialogFields) -> Self {
        let has_row = |key: &str| rows.iter().any(|row| row.key == key && matches!(row.kind, ParamKind::Color { .. }));
        let shown = |(key, value): (String, Value)| opening.color(&key).map(|shown| (key, value, shown));
        Self { colors: recorded.into_iter().filter(|(key, _)| has_row(key)).filter_map(shown).collect() }
    }

    /// The colors of `recorded`, the parameters in the form `colors` that a dialog opens its `rows` on.
    pub fn of(colors: ColorForm, rows: &[Param], recorded: &Map<String, Value>) -> Self {
        Self::new(rows, recorded.clone(), &fields_in(colors, rows, recorded))
    }

    /// Puts the recorded colors back into `params`, which the rows write for `fields`, where a row still shows the color
    /// it opened on.
    pub fn restore(&self, params: &mut Map<String, Value>, fields: &DialogFields) {
        for (key, recorded, opened) in &self.colors {
            if let Some(value) = params.get_mut(key)
                && fields.color(key).is_some_and(|shown| same_color(shown, *opened))
            {
                *value = recorded.clone();
            }
        }
    }
}

/// The (label, value) choices of a parameter that picks one of some values.
pub type Choices = &'static [(&'static str, &'static str)];

/// The label of one of an effect dialog's choices in the UI language, in the "effect" context: some
/// languages read the plain Soft, Horizontal and Vertical (Grain's types) as type settings.
pub fn choice_label(label: &'static str) -> &'static str {
    crate::i18n::tr_ctx(crate::i18n::current(), "effect", label)
}

/// A number typed in a command's dialog as JSON: a whole number as an integer, as counts are read
/// (`as_u64`: Object Mosaic's columns and rows, #1000), which `12.0` isn't; a fraction stays one.
/// Commands that take any number read either.
pub fn typed_number(x: f64) -> Value {
    if x.fract() == 0.0 && x.abs() < 1e15 { json!(x as i64) } else { json!(x) }
}

/// The whole number `value` holds, written as `3` or `3.0`.
pub fn whole_number(value: &Value) -> Option<i64> {
    value.as_i64().or_else(|| typed_number(value.as_f64()?).as_i64())
}

/// The unit a plug-in names, as the framework spells it; `None` for a unit it has no kind for.
fn unit_kind(unit: &str) -> Option<UnitKind> {
    match unit {
        "px" => Some(UnitKind::Pixels),
        "%" => Some(UnitKind::Percent),
        "°" => Some(UnitKind::Degrees),
        "pt" => Some(UnitKind::Points),
        "in" => Some(UnitKind::Inches),
        "cm" => Some(UnitKind::Centimetres),
        "mm" => Some(UnitKind::Millimetres),
        _ => None,
    }
}

/// A row of a text field whose text `read` turns into the row's value (`None`: the text is not a value and the row
/// keeps what it had), shown by `shown`; for the values no framework row types: a number list, a whole number past
/// what a number field holds exactly, a text with a length limit.
fn text_row(
    key: &str,
    name: Label,
    limit: Option<usize>,
    start: FieldValue,
    shown: fn(&FieldValue) -> String,
    read: impl Fn(&str) -> Option<FieldValue> + Send + Sync + 'static,
) -> Param {
    let (owned, field_name) = (key.to_owned(), name.clone());
    Param::custom(key, name, move |ui, fields, _| {
        let text = fields.get(&owned).map(shown).unwrap_or_default();
        let out = TextField::new(field_name.clone(), Bind::given(text)).limit(limit).show(ui);
        if let Some(value) = out.value().and_then(|typed| read(typed)) {
            fields.set(owned.as_str(), value);
        }
        out.response
    })
    .opens_with(start)
}

/// The UI language's code, which a plug-in's translations are looked up under.
fn plugin_lang() -> &'static str {
    crate::i18n::current().code()
}

/// Plug-in text `s` as a dialog shows it: each line with its control and bidirectional characters
/// escaped ([`vectorcraft_plugins::permissions::display_text`]), so a label or help can't reorder
/// the text around it.
fn plugin_text(s: &str) -> String {
    let lines: Vec<String> =
        s.split('\n').map(|l| vectorcraft_plugins::permissions::display_text(l, vectorcraft_plugins::dialog::MAX_HELP)).collect();
    lines.join("\n")
}

/// Parameter `k`'s `label` in manifest `m`, in the UI language as dialogs show it ([`plugin_text`]);
/// `None` when it gives none.
pub(crate) fn plugin_param_label(m: &Manifest, k: &str) -> Option<String> {
    m.param_label_in(k, plugin_lang()).map(plugin_text)
}

/// Parameter `k`'s `help` in manifest `m`, in the UI language as dialogs show it.
pub(crate) fn plugin_param_help(m: &Manifest, k: &str) -> Option<String> {
    m.param_help_in(k, plugin_lang()).map(plugin_text)
}

/// The label of value `option` of choice `k` in manifest `m`, in the UI language as dialogs show it.
pub(crate) fn plugin_option_label(m: &Manifest, k: &str, option: &str) -> String {
    plugin_text(m.option_label_in(k, option, plugin_lang()))
}

/// The row of the plug-in parameter `key` of manifest `m`, without its visibility. Its label, help and choices are
/// the plug-in's text in the UI language ([`vectorcraft_plugins::translations`]), escaped as [`plugin_text`] shows it.
fn plugin_row(m: &Manifest, key: &str, p: &PluginParam) -> Param {
    let unit_text = p.ui.unit.as_deref().unwrap_or_default();
    let unit = unit_kind(unit_text);
    let base = plugin_param_label(m, key).unwrap_or_else(|| humanize(key));
    let base = base.trim_end_matches(':');
    // A unit the framework has no kind for stays in the label, so the plug-in's own unit is still shown.
    let name = Label::from(if unit.is_none() && !unit_text.is_empty() { format!("{base} ({unit_text})") } else { base.to_owned() });
    let mut row = match &p.spec {
        ParamSpec::Number { min, max, default } => Param::new(key, name, ParamKind::range(*min, *max, *default, SliderScale::Linear)),
        ParamSpec::Int { min, max, default } => {
            // An f64 holds every whole number up to 2^53, so the number field (arrows, wheel, arithmetic) is exact
            // there. Past it, the number typed is read as an integer.
            const EXACT: i64 = 1 << 53;
            let start = (*default).max(*min).min(*max);
            if let Some(range) = p.ui.slider_range(&p.spec) {
                // A slider over the whole numbers of the range, as the framework's range row with no decimals.
                Param::new(key, name, ParamKind::range(*range.start(), *range.end(), start as f64, SliderScale::Linear)).decimals(0)
            } else if -EXACT <= *min && *max <= EXACT {
                Param::new(key, name, ParamKind::int(Some(*min), Some(*max), start))
            } else {
                let (min, max) = (*min, *max);
                text_row(
                    key,
                    name,
                    None,
                    FieldValue::Int(start),
                    |v| match v {
                        FieldValue::Int(i) => i.to_string(),
                        FieldValue::Json(j) => j.as_i64().map(|i| i.to_string()).unwrap_or_default(),
                        _ => String::new(),
                    },
                    move |text| text.trim().parse::<i64>().ok().map(|x| FieldValue::Int(x.max(min).min(max))),
                )
            }
        }
        ParamSpec::Bool { default } => Param::new(key, name, ParamKind::bool(*default)),
        ParamSpec::Choice { options, default } => {
            let entries = options.iter().map(|o| (o.clone(), Label::from(plugin_option_label(m, key, o)))).collect();
            Param::new(key, name, ParamKind::choice(entries, default.clone()))
        }
        ParamSpec::Text { default, max_length } => text_row(
            key,
            name,
            Some(*max_length),
            FieldValue::Text(default.clone()),
            |v| if let FieldValue::Text(s) = v { s.clone() } else { String::new() },
            |text| Some(FieldValue::Text(text.to_owned())),
        ),
        ParamSpec::NumberList { .. } => {
            let (spec, start) = (p.spec.clone(), p.spec.default_value());
            text_row(
                key,
                name,
                None,
                FieldValue::Json(start),
                |v| if let FieldValue::Json(list) = v { number_list_text(list) } else { String::new() },
                move |text| read_number_list(text, &spec).map(FieldValue::Json),
            )
        }
        ParamSpec::Color { default } => Param::new(key, name, ParamKind::color(ColorForm::DisplayText.shown(default))),
        ParamSpec::File { max_files, .. } => super::file_row::row(key, name, *max_files > 1),
    };
    if p.ui.widget == Some(vectorcraft_plugins::dialog::Widget::PopupSlider) {
        let decimals = if matches!(&p.spec, ParamSpec::Int { .. }) { 0 } else { 12 };
        row = row.popup_slider_under_thumb().popup_slider_close_on_enter().typed_decimals(decimals);
    }
    if let Some(unit) = unit {
        row = row.unit(unit);
    }
    if let Some(help) = plugin_param_help(m, key) {
        row = row.tooltip(help);
    }
    if let Some(url) = &p.ui.help_url {
        row = row.help_link(url.clone());
    }
    row
}

/// A flat list of plug-in parameter rows from its manifest: a row each, labeled
/// as the manifest says in the UI language (else from the parameter's name), with its help on the label and on a help
/// button that opens its page ([`open_help`]). Parameters outside any group come first, then each group as a section
/// that folds ([`Manifest::sections`]), headed by the group's text in the UI language.
///
/// A parameter whose `visibleWhen` the values don't meet is hidden by its row, as [`Manifest::visible`] decides it:
/// shown only when every parameter it names is itself shown, so a row carries its own conditions and those of the
/// parameters they name. `visibleWhen` names only earlier parameters, so one pass in declaration order has each
/// one's conditions ready.
// PLAN: the values are not read here (the rows hide themselves from the dialog's values); the contract's signature
// keeps the parameter.
pub fn plugin_params(manifest: &Manifest, _fields: &Map<String, Value>) -> Vec<Param> {
    plugin_section_rows(manifest, manifest.sections(), &mut plugin_conditions(manifest), false)
}

/// Native shared rows and tab contents, with all conditional rows present so pair identities survive hiding.
pub fn plugin_layout(manifest: &Manifest) -> (Vec<Param>, Vec<ParamTab>) {
    let mut conditions = plugin_conditions(manifest);
    let mut shared = Vec::new();
    let mut tabs = Vec::new();
    for (tab, sections) in manifest.tab_sections() {
        let rows = plugin_section_rows(manifest, sections, &mut conditions, true);
        if let Some(tab) = tab {
            tabs.push(ParamTab::new(Label::from(plugin_text(manifest.tab_in(tab, plugin_lang()))), rows).key(tab));
        } else {
            shared = rows;
        }
    }
    (shared, tabs)
}

type PluginConditions<'a> = HashMap<&'a str, Vec<(String, Vec<FieldValue>)>>;

fn plugin_conditions(manifest: &Manifest) -> PluginConditions<'_> {
    let mut conditions = PluginConditions::new();
    for (name, p) in &manifest.params {
        let mut own: Vec<(String, Vec<FieldValue>)> =
            p.ui.visible_when
                .iter()
                .map(|(other, allowed)| (other.clone(), allowed.iter().filter_map(|v| serde_json::from_value(v.clone()).ok()).collect()))
                .collect();
        for other in p.ui.visible_when.keys() {
            for (key, allowed) in conditions.get(other.as_str()).into_iter().flatten() {
                if let Some((_, values)) = own.iter_mut().find(|(name, _)| name == key) {
                    values.retain(|value| allowed.contains(value));
                } else {
                    own.push((key.clone(), allowed.clone()));
                }
            }
        }
        conditions.insert(name.as_str(), own);
    }
    conditions
}

fn plugin_section_rows(
    manifest: &Manifest,
    sections: Vec<vectorcraft_plugins::dialog::Section<'_>>,
    conditions: &mut PluginConditions<'_>,
    pair_fields: bool,
) -> Vec<Param> {
    let mut rows = Vec::new();
    for (group, members) in sections {
        if let Some(group) = group {
            let mut head = Param::group(Label::from(plugin_text(manifest.group_in(group, plugin_lang()))));
            head.key = format!("section:{group}");
            rows.push(head);
        }
        for (key, p) in members {
            let when = conditions.remove(key.as_str()).unwrap_or_default();
            let row = plugin_row(manifest, key, p);
            let row = if pair_fields && p.ui.beside_next { row.beside_next() } else { row };
            rows.push(when.into_iter().fold(row, |row, (other, allowed)| row.visible_when_in(other, allowed)));
        }
    }
    rows
}

/// Opens the help page `link` of a plug-in parameter (`ParamRowsOutput::help_link`). The browser is another app: a
/// click automation sent opens nothing.
pub fn open_help(app: &mut crate::VectorcraftApp, link: &str) {
    if app.refuse_automation("the plug-in help button").is_ok() {
        app.open_url(link);
    }
}

/// A `numberList` value as its field shows it: "45, 135".
pub(crate) fn number_list_text(cur: &Value) -> String {
    let numbers: Vec<String> = cur.as_array().into_iter().flatten().filter_map(Value::as_f64).map(number_text).collect();
    numbers.join(", ")
}

/// The list typed in a `numberList` parameter's field: numbers separated by commas, semicolons or
/// spaces, each clamped into the parameter's range. `None` (the value stays as it was) when a
/// number doesn't read, there are too few or too many, or `spec` isn't a number list.
pub(crate) fn read_number_list(text: &str, spec: &ParamSpec) -> Option<Value> {
    let ParamSpec::NumberList { min, max, min_items, max_items, .. } = spec else { return None };
    let parts = text.split([',', ';', ' ']).filter(|p| !p.trim().is_empty());
    let list: Vec<f64> = parts.map(|p| vectorcraft_doc::parse_number(p).filter(|x| x.is_finite())).collect::<Option<_>>()?;
    (*min_items..=*max_items).contains(&list.len()).then(|| json!(list.into_iter().map(|x| x.clamp(*min, *max)).collect::<Vec<f64>>()))
}

/// A number of a list as its field shows it: at most 4 decimals, without trailing zeros.
fn number_text(x: f64) -> String {
    let s = format!("{x:.4}");
    if s.contains('.') { s.trim_end_matches('0').trim_end_matches('.').to_string() } else { s }
}

/// A field label from its camelCase key (`miterLimit` → "Miter Limit:").
pub fn humanize(k: &str) -> String {
    let mut s = String::new();
    for (i, c) in k.chars().enumerate() {
        if i == 0 {
            s.extend(c.to_uppercase());
        } else if c.is_uppercase() {
            s.push(' ');
            s.push(c);
        } else {
            s.push(c);
        }
    }
    match s.as_str() {
        "Ppi" => "Resolution:".into(),
        "Dx" => "Horizontal".into(),
        "Dy" => "Vertical".into(),
        "Sx" => "Horizontal %".into(),
        "Sy" => "Vertical %".into(),
        "Radius1" => "Radius 1".into(),
        "Radius2" => "Radius 2".into(),
        "Dash1" => "Dash 1:".into(),
        "Dash2" => "Dash 2:".into(),
        "Dash3" => "Dash 3:".into(),
        "Dash4" => "Dash 4:".into(),
        "Dash5" => "Dash 5:".into(),
        "Gap1" => "Gap 1:".into(),
        "Gap2" => "Gap 2:".into(),
        "Gap3" => "Gap 3:".into(),
        "Gap4" => "Gap 4:".into(),
        "Gap5" => "Gap 5:".into(),
        "Align Corners" => "Align to Corners and Ends:".into(),
        "Max Radius" => "Max. Radius:".into(),
        "Blur Mode" => "Mode:".into(),
        "Channel1" => "Channel 1:".into(),
        "Channel2" => "Channel 2:".into(),
        "Channel3" => "Channel 3:".into(),
        "Channel4" => "Channel 4:".into(),
        "Light Dark Balance" => "Light/Dark Balance:".into(),
        "Include Cmy Blacks" => "Include Blacks with CMY:".into(),
        "Align To Path" => "Align to Path:".into(),
        "Overlap Variation" | "Curviness Variation" | "Spacing Variation" => "Variation:".into(),
        "Create" => "Create New Fields by:".into(),
        "Height Width" => "Height/Width:".into(),
        "Traps With Process Color" => "Traps with Process Color:".into(),
        "Cols" => "Columns:".into(),
        "Flip Cols" => "Flip Columns:".into(),
        "Each" => "One per Object:".into(),
        _ => format!("{s}:"),
    }
}

/// A style attribute as the style dialogs list it: the [`humanized`] key, then its value.
pub fn attribute_line(key: &str, value: &Value) -> String {
    format!("{} {value}", humanized(key))
}

/// [`humanize`] translated where it is painted: the ":" stays outside the translated text and is
/// written as the UI language writes a label's colon ([`crate::i18n::colon`]).
pub(crate) fn humanized(k: &str) -> String {
    let h = humanize(k);
    match h.strip_suffix(':') {
        Some(base) => crate::i18n::colon(tl!(base)),
        None => tl!(&h).to_string(),
    }
}

#[cfg(test)]
mod plugin_field_tests {
    use std::sync::Arc;

    use vectorcraft_color::{Color, cms};

    use super::*;
    use crate::row_color::shown;

    /// [`json_of`] reads back what [`fields_of`] took in: numbers as the command reads them, a flag pair as a bool,
    /// unknown keys through, UI-only keys dropped.
    #[test]
    fn fields_and_json_round_trip_by_row_kind() {
        let flag = ParamKind::radio(vec![("true".into(), Label::from("Relative")), ("false".into(), Label::from("Absolute"))], None);
        let params = [Param::new("size", "Size", ParamKind::range(0.0, 10.0, 1.0, SliderScale::Linear)), Param::new("relative", "Mode", flag)];
        let Value::Object(json) = json!({"size": 3, "relative": false, "other": "x", "__effect": "e", "preview": true}) else { panic!("an object") };
        assert_eq!(Value::Object(json_of(&params, &fields_of(&params, &json))), json!({"size": 3, "relative": false, "other": "x"}));
    }

    /// [`unread_of`] reports a flag's text or array. A non-flag radio row carries flag-like text and booleans through.
    #[test]
    fn unread_values_are_those_of_another_type_than_their_row_takes() {
        let flag = || ParamKind::radio(vec![("true".into(), Label::from("On")), ("false".into(), Label::from("Off"))], None);
        let range = || ParamKind::range(0.0, 10.0, 1.0, SliderScale::Linear);
        let preserve =
            ParamKind::radio(vec![("appearance".into(), Label::from("Appearance")), ("editability".into(), Label::from("Editability"))], None);
        let rows = [("size", range()), ("depth", range()), ("width", range()), ("lossless", flag()), ("relative", flag()), ("preserve", preserve)];
        let params = rows.map(|(key, kind)| Param::new(key, key, kind));
        let json = json!({"size": "bad", "depth": null, "width": 3, "lossless": "false", "relative": false, "preserve": "false", "other": "x"});
        let Value::Object(mut json) = json else { panic!("an object") };
        assert_eq!(Value::Object(unread_of(&params, &json)), json!({"size": "bad", "lossless": "false"}));
        assert_eq!(json_of(&params, &fields_of(&params, &json))["preserve"], "false");

        json.insert("relative".into(), json!([1, 0, 0]));
        json.insert("preserve".into(), json!(false));
        assert_eq!(Value::Object(unread_of(&params, &json)), json!({"size": "bad", "lossless": "false", "relative": [1, 0, 0]}));
        assert_eq!(fields_of(&params, &json).get("preserve"), Some(&FieldValue::Bool(false)));
    }

    /// A check box reads a bool. Text, a number, a list and an object are left as they were given.
    #[test]
    fn a_check_box_reads_no_value_but_a_bool() {
        let params = [Param::new("box", "Box", ParamKind::bool(true))];
        for (value, unread) in [
            (json!(true), false),
            (json!(false), false),
            (Value::Null, false),
            (json!("false"), true),
            (json!(0), true),
            (json!([true]), true),
            (json!({"on": true}), true),
        ] {
            let json = Map::from_iter([("box".to_owned(), value.clone())]);
            let left = if unread { json.clone() } else { Map::new() };
            assert_eq!(unread_of(&params, &json), left, "{value}");
        }
    }

    #[test]
    fn a_color_row_reads_the_forms_the_commands_take() {
        let params = [Param::new("color", "Color", ParamKind::color(None))];
        let read = |color: Value| fields_in(ColorForm::Command, &params, &Map::from_iter([("color".to_owned(), color)])).color("color");
        for red in
            [json!("#ff0000"), json!("#ff000080"), json!("rgb 255 0 0"), json!([1, 0.0, 0]), json!({"model": "rgb", "r": 1.0, "g": 0.0, "b": 0.0})]
        {
            assert_eq!(read(red.clone()), Some([1.0, 0.0, 0.0]), "{red}");
        }
        assert_eq!(read(json!({"gray": 0})).unwrap(), read(json!({"model": "gray", "k": 0.0})).unwrap());
        assert_eq!(
            read(json!({"c": 0, "m": 100, "y": 100, "k": 0})).unwrap(),
            read(json!({"model": "cmyk", "c": 0.0, "m": 1.0, "y": 1.0, "k": 0.0})).unwrap()
        );
        assert_eq!(
            read(json!({"model": "cmyk", "c": 10, "m": 90, "y": 20, "k": 0})).unwrap(),
            read(json!({"model": "cmyk", "c": 0.1, "m": 0.9, "y": 0.2, "k": 0.0})).unwrap()
        );
        for bad in [json!([1, 0]), json!([1, "0", 0]), json!("red-ish")] {
            assert_eq!(read(bad.clone()), None, "{bad}");
        }
    }

    /// Only a color row that is edited replaces the recorded color; the other rows' values are written as they are.
    #[test]
    fn an_unedited_color_row_keeps_the_recorded_color() {
        let map = |value: Value| value.as_object().cloned().unwrap();
        let rows = [("color", ParamKind::color(None)), ("mode", ParamKind::text(""))].map(|(key, kind)| Param::new(key, key, kind));
        let values = map(json!({"color": "#ff000080", "mode": "CMYK", "size": 3}));
        let opening = fields_of(&rows, &map(json!({"color": "#ff0000", "mode": "cmyk", "size": 3, "clip": true})));
        let recorded = RecordedColors::new(&rows, values, &opening);
        let written = |recorded: &RecordedColors, edits: Value| {
            let mut fields = opening.clone();
            for (key, value) in fields_of(&rows, &map(edits)).iter() {
                fields.set(key, value.clone());
            }
            let mut params = json_of(&rows, &fields);
            recorded.restore(&mut params, &fields);
            Value::Object(params)
        };

        assert_eq!(written(&recorded, json!({"size": 4})), json!({"color": "#ff000080", "mode": "cmyk", "size": 4, "clip": true}));
        assert_eq!(written(&recorded, json!({"color": "#00ff00"}))["color"], "#00ff00", "an edited color is written");
        let rows_alone = written(&RecordedColors::default(), json!({}));
        assert_eq!(rows_alone, json!({"color": "#ff0000", "mode": "cmyk", "size": 3, "clip": true}), "without recorded colors the rows' values stay");
    }

    /// In a working space wider than sRGB, a color row shows the color that its stored numbers draw. An edit of another row
    /// keeps the stored numbers, also when the working space changes meanwhile, and a picked color is stored in the numbers
    /// that show as it.
    #[test]
    fn a_color_row_shows_and_keeps_the_stored_color_in_a_wide_space() {
        let size = ParamKind::range(0.0, 10.0, 1.0, SliderScale::Linear);
        let rows = [("color", ParamKind::color(None)), ("size", size)].map(|(key, kind)| Param::new(key, key, kind));
        let stored = Map::from_iter([("color".to_owned(), json!("#2a7b9d")), ("size".to_owned(), json!(3))]);
        let raw = Color::from_hex("#2a7b9d").unwrap();
        let in_space = |rgb: &str| Arc::new(cms::Cms::new(&cms::ColorSettings { rgb: rgb.into(), ..Default::default() }).unwrap());
        cms::with_active(in_space(cms::DISPLAY_P3), || {
            let recorded = RecordedColors::of(ColorForm::Working, &rows, &stored);
            let written = |fields: &DialogFields| {
                let mut params = json_of(&rows, fields);
                recorded.restore(&mut params, fields);
                params
            };
            let mut fields = fields_of(&rows, &stored);
            assert_eq!(fields.color("color"), Some(shown(&raw)));
            assert_ne!(shown(&raw), raw.to_rgb_uncalibrated(), "the stored numbers are not the numbers of the color on screen");

            fields.set("size", 4.0);
            let kept = json!({"color": "#2a7b9d", "size": 4});
            assert_eq!(Value::Object(written(&fields)), kept);
            assert_eq!(Value::Object(cms::with_active(in_space(cms::SRGB), || written(&fields))), kept, "another working space");

            let picked = [0.2, 0.4, 0.6];
            fields.set("color", FieldValue::Color(picked));
            let params = written(&fields);
            assert_ne!(params["color"], "#336699", "the numbers of the color on screen are not the numbers to store");
            assert_eq!(fields_of(&rows, &params).color("color"), Some(picked));
        });
    }

    #[test]
    fn number_lists_read_as_typed_within_their_limits() {
        let spec = ParamSpec::NumberList { min: 0.0, max: 360.0, default: vec![45.0], min_items: 1, max_items: 3 };
        assert_eq!(number_list_text(&json!([45.0, 135.5, 0.125])), "45, 135.5, 0.125");
        assert_eq!(read_number_list("10; 400 20", &spec), Some(json!([10.0, 360.0, 20.0])), "separators, and clamped");
        assert_eq!(read_number_list(" 90 , 2*45 ", &spec), Some(json!([90.0, 90.0])));
        for bad in ["", "1, 2, 3, 4", "1, x", "1, inf"] {
            assert_eq!(read_number_list(bad, &spec), None, "{bad:?}");
        }
        assert_eq!(read_number_list("1", &ParamSpec::Bool { default: false }), None, "not a list");
    }
}

#[cfg(test)]
mod paired_tests {
    use super::*;

    fn number(key: &str) -> Param {
        Param::new(key, "Number", ParamKind::int(Some(1), None, 1))
    }

    fn check(key: &str) -> Param {
        Param::new(key, "Check", ParamKind::bool(false))
    }

    const PAIRS: [(&str, &str); 2] = [("rows", "cols"), ("fill", "stroke")];

    /// Two fields join as a pair, and two check boxes as a line of single rows.
    #[test]
    fn rows_that_follow_each_other_share_a_line() {
        let rows = vec![number("rows"), number("cols"), number("highlight"), check("fill"), check("stroke")];
        let expected = vec![number("rows").beside_next(), number("cols"), number("highlight"), check("fill"), check("stroke").beside_previous()];
        assert_eq!(paired(rows, &PAIRS), expected);
    }

    /// A row whose partner is missing, comes first or stands farther on does not join another row.
    #[test]
    fn a_row_without_its_partner_after_it_keeps_its_line() {
        for keys in [["rows", "appearance", "fill"], ["cols", "rows", "fill"], ["rows", "fill", "cols"]] {
            assert_eq!(paired(keys.map(number).into(), &PAIRS), keys.map(number), "{keys:?}");
        }
    }
}

#[cfg(test)]
mod typed_number_tests {
    use super::*;

    #[test]
    fn whole_numbers_are_integers_and_fractions_stay_fractions() {
        // Whatever the field held before: a count typed after a fraction is a count again.
        assert_eq!(typed_number(24.0).as_u64(), Some(24));
        assert_eq!(typed_number(-4.0), json!(-4));
        assert_eq!(typed_number(0.0), json!(0));
        assert_eq!(typed_number(2.5), json!(2.5));
        // Numbers past exact integers stay floats.
        assert!(typed_number(1e20).is_f64());
    }
}
