//! What the dialogs and panels of this crate use of the app's `dialogs::para_style_options`.

use super::char_style_options;
use super::char_style_options::{TabIds, Values, canonical_map, to_fields};
use craft::ui::patterns::form_dialogs::DialogFields;
use serde_json::{Map, Value, json};
use vectorcraft_doc::{Document, HyphenationOptions, JustificationOptions, TabAlign, TabStop, Unit};
use vectorcraft_engine::cmd::textstyles::StyleAttrs;

/// The ids of the character formatting tabs; `basic` is Basic Paragraph Formats.
const CHARACTER_TABS: TabIds = TabIds { basic: "charBasic", advanced: "charAdvanced", color: "charColor", opentype: "opentype" };

/// The alignments of a tab stop with the names the `tabs` field gives them, in the Tabs panel's order.
pub const TAB_ALIGNS: [(TabAlign, &str); 4] =
    [(TabAlign::Left, "left"), (TabAlign::Center, "center"), (TabAlign::Right, "right"), (TabAlign::Decimal, "decimal")];

/// The distance fields of Basic Paragraph Formats, which are also the attributes they set.
pub const DISTANCES: [&str; 5] = ["left_indent", "right_indent", "first_line_indent", "space_before", "space_after"];

/// The range of the indents, the space before and after, and the Hyphenation Zone (pt), as
/// `text.setFormat` keeps them.
const MAX_DISTANCE: f64 = 1296.0;

/// The composers that take a Hyphenation Zone. With Composition unset, the style follows the
/// paragraph's composer and the zone stays available.
pub const SINGLE_LINE_COMPOSERS: [&str; 2] = ["singleLine", "standardSingleLine"];

/// The whole-number fields of Hyphenation: (field, `hyphenation` key, range).
pub const COUNTS: [(&str, &str, (f64, f64)); 4] = [
    ("words_longer_than", "words_longer_than", (1.0, 25.0)),
    ("after_first", "after_first", (1.0, 15.0)),
    ("before_last", "before_last", (1.0, 15.0)),
    ("hyphen_limit", "hyphen_limit", (0.0, 25.0)),
];

/// The fields of Hyphenation that make up the `hyphenation` attribute.
const HYPHENATION_FIELDS: [&str; 6] =
    ["words_longer_than", "after_first", "before_last", "hyphen_limit", "hyphenation_zone", "hyphenate_capitalized"];

/// The spacing rows of Justification: (field prefix, `justification` key, range).
pub const ROWS: [(&str, &str, (f64, f64)); 3] = [
    ("word", "word_spacing", JustificationOptions::WORD_SPACING),
    ("letter", "letter_spacing", JustificationOptions::LETTER_SPACING),
    ("glyph", "glyph_scaling", JustificationOptions::GLYPH_SCALING),
];

/// The columns of a spacing row: Minimum, Desired and Maximum.
pub const COLUMNS: [&str; 3] = ["min", "desired", "max"];

/// The fields of Justification that make up the `justification` attribute.
const JUSTIFICATION_FIELDS: [&str; 11] = [
    "word_min",
    "word_desired",
    "word_max",
    "letter_min",
    "letter_desired",
    "letter_max",
    "glyph_min",
    "glyph_desired",
    "glyph_max",
    "auto_leading",
    "single_word",
];

/// The values of the Alignment field (`justify`), in the Paragraph panel's order after Auto.
pub const JUSTIFY_VALUES: [&str; 8] = ["Auto", "Left", "Center", "Right", "JustifyLeft", "JustifyCenter", "JustifyRight", "JustifyAll"];

/// The values of the Single Word Justification field.
pub const SINGLE_WORD_VALUES: [&str; 4] = ["fullJustify", "alignLeft", "alignCenter", "alignRight"];

/// What a paragraph style dialog opened with.
pub struct Opening {
    /// The style's name when the dialog opened; empty for a new style.
    pub style: String,
    /// The style's paragraph attributes when the dialog opened.
    pub(crate) attrs: Map<String, Value>,
    /// What the character formatting tabs opened with: the character attributes the style gives.
    pub chars: char_style_options::Opening,
    /// The unit distances are shown and typed in.
    pub unit: Unit,
    /// Whether the selected type is vertical, where Tabs names a stop's position Y.
    pub vertical: bool,
}

impl Opening {
    /// The opening of style `name` of `doc` with the attributes `style`, its distances shown in `unit`.
    pub fn new(name: &str, style: StyleAttrs, doc: &Document, unit: Unit, vertical: bool) -> Opening {
        let swatches = char_style_options::swatch_choices(doc);
        let chars = char_style_options::Opening::new(name, style.chars, &doc.setup, swatches).tab_ids(CHARACTER_TABS);
        Opening { style: name.into(), attrs: style.attrs, chars, unit, vertical }
    }

    /// The dialog's values at opening, for a style called `name`. No paragraph field has the key of a character field.
    pub fn fields(&self, name: &str) -> DialogFields {
        let mut fields = self.chars.fields(name);
        for (key, value) in to_fields(&fields_from_attrs(&self.attrs, self.unit)).iter() {
            fields.set(key, value.clone());
        }
        fields
    }
}

/// The `tabs` field for a style's `tabs` attribute: unset (null) when the style leaves it out,
/// otherwise one entry per stop ([`stop_field`]).
fn tabs_field(value: Option<&Value>, unit: Unit) -> Value {
    let Some(stops) = value.and_then(Value::as_array) else { return Value::Null };
    Value::Array(stops.iter().filter_map(|s| serde_json::from_value::<TabStop>(s.clone()).ok()).map(|s| stop_field(&s, unit)).collect())
}

/// A tab stop's entry in the `tabs` field: its position as text in `unit`, its alignment, leader
/// and Align On character, and the position in points it shows (`__pt`), which a position still as
/// it shows keeps exactly.
pub fn stop_field(s: &TabStop, unit: Unit) -> Value {
    let align = TAB_ALIGNS.iter().find(|(a, _)| *a == s.align).map_or("left", |(_, key)| *key);
    json!({"position": unit.format(s.position), "align": align, "leader": s.leader, "alignOn": s.align_on.to_string(), "__pt": s.position})
}

/// The position in points of a `tabs` entry: its `__pt` while its text is as that shows in `unit`,
/// else the text read in `unit`; `None` when the text is not a distance.
pub fn stop_position(row: &Value, unit: Unit) -> Option<f64> {
    let text = row.get("position").and_then(Value::as_str).map_or("", str::trim);
    row.get("__pt").and_then(Value::as_f64).filter(|pt| pt.is_finite() && unit.format(*pt) == text).or_else(|| unit.parse(text))
}

/// The tab stop a `tabs` entry sets, or why it sets none: its position must be a distance from 0 to
/// 100000 pt (`label` names the field), its alignment one of [`TAB_ALIGNS`], its leader text of at
/// most eight characters and its Align On character one character. A leader or Align On character
/// left out is none or a period.
fn read_stop(row: &Value, unit: Unit, label: &str) -> Result<TabStop, String> {
    let position = stop_position(row, unit).ok_or_else(|| format!("{label} must be a number"))?;
    if !(0.0..=TabStop::MAX_POSITION).contains(&position) {
        let (min, max) = (unit.format(0.0), unit.format(TabStop::MAX_POSITION));
        return Err(format!("{label} must be a number from {min} to {max}"));
    }
    let other = match row.get("align") {
        None | Some(Value::Null) => "left",
        Some(v) => v.as_str().unwrap_or(""),
    };
    let align = TAB_ALIGNS.iter().find(|(_, key)| *key == other).map(|(a, _)| *a).ok_or_else(|| format!("unknown align `{other}`"))?;
    let leader = match row.get("leader") {
        None | Some(Value::Null) => "",
        Some(Value::String(s)) => s.as_str(),
        Some(_) => {
            let key = "leader";
            return Err(format!("`{key}` must be a string"));
        }
    };
    let (label, max) = (caption(tl_later!("Leader:")), TabStop::MAX_LEADER);
    if leader.chars().count() > max {
        return Err(format!("{label} must be at most {max} characters"));
    }
    let label = caption(tl_later!("Align On:"));
    let align_on = match row.get("alignOn") {
        None | Some(Value::Null) => '.',
        Some(Value::String(s)) => {
            let mut chars = s.chars();
            match (chars.next(), chars.next()) {
                (Some(c), None) => c,
                _ => return Err(format!("{label} must be one character")),
            }
        }
        Some(_) => return Err(format!("{label} must be one character")),
    };
    Ok(TabStop { position, align, leader: leader.into(), align_on })
}

/// A distance in points as its field shows it in `unit`.
fn distance_field(value: Option<&Value>, unit: Unit) -> Value {
    value.and_then(Value::as_f64).map_or_else(|| json!(""), |pt| json!(unit.format(pt)))
}

/// A number as its field shows it, or empty.
fn number_field(value: Option<&Value>) -> Value {
    value.and_then(Value::as_f64).map_or_else(|| json!(""), |n| json!(format_number(n)))
}

fn format_number(n: f64) -> String {
    let s = format!("{n:.3}");
    let s = s.trim_end_matches('0').trim_end_matches('.');
    if s == "-0" { "0".into() } else { s.into() }
}

/// The fields for a style's `attrs` in `unit`: an attribute the style does not set is an empty
/// field or an unset checkbox or menu.
pub(crate) fn fields_from_attrs(attrs: &Map<String, Value>, unit: Unit) -> Map<String, Value> {
    let mut fields = Map::new();
    fields.insert("justify".into(), attrs.get("justify").filter(|v| v.is_string()).cloned().unwrap_or(Value::Null));
    // An explicit Auto direction (a stored null) differs from leaving direction out of the style.
    let direction = match attrs.get("direction") {
        Some(Value::Null) => json!("auto"),
        Some(v @ Value::String(_)) => v.clone(),
        _ => Value::Null,
    };
    fields.insert("direction".into(), direction);
    for key in DISTANCES {
        fields.insert(key.into(), distance_field(attrs.get(key), unit));
    }
    fields.insert("composer".into(), attrs.get("composer").filter(|v| v.is_string()).cloned().unwrap_or(Value::Null));
    for key in ["roman_hanging", "hyphenate", "bunri_kinshi", "korean_line_break_anywhere"] {
        fields.insert(key.into(), attrs.get(key).filter(|v| v.is_boolean()).cloned().unwrap_or(Value::Null));
    }
    let hyphenation = attrs.get("hyphenation");
    for (field, key, _) in COUNTS {
        fields.insert(field.into(), number_field(hyphenation.and_then(|h| h.get(key))));
    }
    fields.insert("hyphenation_zone".into(), distance_field(hyphenation.and_then(|h| h.get("zone")), unit));
    fields.insert(
        "hyphenate_capitalized".into(),
        hyphenation.and_then(|h| h.get("capitalized")).filter(|v| v.is_boolean()).cloned().unwrap_or(Value::Null),
    );
    let justification = attrs.get("justification");
    for (prefix, key, _) in ROWS {
        for (i, column) in COLUMNS.iter().enumerate() {
            fields.insert(format!("{prefix}_{column}"), number_field(justification.and_then(|j| j.get(key)).and_then(|v| v.get(i))));
        }
    }
    fields.insert("auto_leading".into(), number_field(justification.and_then(|j| j.get("auto_leading"))));
    fields.insert("single_word".into(), justification.and_then(|j| j.get("single_word")).filter(|v| v.is_string()).cloned().unwrap_or(Value::Null));
    fields.insert("tabs".into(), tabs_field(attrs.get("tabs"), unit));
    fields
}

/// A field's caption without its colon, for messages that name it.
pub fn caption(label: &str) -> &str {
    label.trim_end().trim_end_matches([':', '：']).trim_end()
}

/// The caption of the number or distance field `key`, as the dialog shows it.
pub fn label_of(key: &str) -> &'static str {
    tl!(english_label_of(key))
}

/// The English text of [`label_of`], for the reason of a refusal.
fn english_label_of(key: &str) -> &'static str {
    match key {
        "left_indent" => tl_later!("Left Indent"),
        "right_indent" => tl_later!("Right Indent"),
        "first_line_indent" => tl_later!("First-line Left Indent"),
        "space_before" => tl_later!("Space Before Paragraph"),
        "space_after" => tl_later!("Space After Paragraph"),
        "words_longer_than" => tl_later!("Words Longer Than:"),
        "after_first" => tl_later!("After First:"),
        "before_last" => tl_later!("Before Last:"),
        "hyphen_limit" => tl_later!("Hyphen Limit:"),
        "hyphenation_zone" => tl_later!("Hyphenation Zone:"),
        "auto_leading" => tl_later!("Auto Leading:"),
        k if k.starts_with("word") => tl_later!("Word Spacing:"),
        k if k.starts_with("letter") => tl_later!("Letter Spacing:"),
        _ => tl_later!("Glyph Scaling:"),
    }
}

/// The text of field `key`, trimmed; `None` when it is empty or unset.
pub fn typed<'a>(d: &'a Values, key: &str) -> Option<&'a str> {
    d.get(key).and_then(Value::as_str).map(str::trim).filter(|s| !s.is_empty())
}

/// The distance typed in field `key` (in `unit` unless it names its own), in points: `None` when
/// the field is empty, an error when it is not a distance or is outside `lo..=hi` points.
fn distance(d: &Values, key: &str, unit: Unit, lo: f64, hi: f64) -> Result<Option<f64>, String> {
    let Some(s) = typed(d, key) else { return Ok(None) };
    let label = caption(english_label_of(key));
    let pt = unit.parse(s).ok_or_else(|| format!("{label} must be a number"))?;
    if !(lo..=hi).contains(&pt) {
        let (min, max) = (unit.format(lo), unit.format(hi));
        return Err(format!("{label} must be a number from {min} to {max}"));
    }
    Ok(Some(pt))
}

/// The number typed in field `key`: `None` when the field is empty, an error when it is not a
/// number or is outside `lo..=hi`.
fn number(d: &Values, key: &str, lo: f64, hi: f64) -> Result<Option<f64>, String> {
    let Some(s) = typed(d, key) else { return Ok(None) };
    let label = caption(english_label_of(key));
    let n = vectorcraft_doc::parse_number(s.trim_end_matches('%').trim_end()).filter(|n| n.is_finite());
    let n = n.ok_or_else(|| format!("{label} must be a number"))?;
    if !(lo..=hi).contains(&n) {
        let (min, max) = (format_number(lo), format_number(hi));
        return Err(format!("{label} must be a number from {min} to {max}"));
    }
    Ok(Some(n))
}

/// The whole number typed in field `key`: `None` when it is empty, an error when it is not a whole
/// number from `lo` to `hi`.
fn count(d: &Values, key: &str, lo: f64, hi: f64) -> Result<Option<u32>, String> {
    let Some(n) = number(d, key, lo, hi)? else { return Ok(None) };
    if n.fract() != 0.0 {
        let (label, min, max) = (caption(english_label_of(key)), format_number(lo), format_number(hi));
        return Err(format!("{label} must be a whole number from {min} to {max}"));
    }
    // A whole number within `lo..=hi` (at most 25) is exact as a `u32`.
    Ok(Some(n as u32))
}

/// The style's paragraph and character attributes as the dialog's `fields` set them, or why they are
/// refused.
pub fn edited_style(fields: &DialogFields, opening: &Opening) -> Result<StyleAttrs, String> {
    Ok(StyleAttrs { attrs: edited_attrs(fields, opening)?, chars: char_style_options::edited_attrs(fields, &opening.chars)? })
}

/// The style's paragraph attributes as the dialog's `fields` set them. A field still as it opened keeps its
/// stored value without a check, so a style read from a file with a value out of range can still
/// be renamed; a tab that was reset writes its unset fields as unset.
fn edited_attrs(fields: &DialogFields, opening: &Opening) -> Result<Map<String, Value>, String> {
    let d = Values::new(fields);
    let original = &opening.attrs;
    let unit = opening.unit;
    let original_fields = canonical_map(fields_from_attrs(original, unit));
    // A disabled field with an invalid value keeps the style's value (none after a reset of
    // Hyphenation), so the field cannot block OK.
    let blocked: Vec<&str> = HYPHENATION_FIELDS
        .into_iter()
        .filter(|key| !field_enabled(&d, key) && d.get(key) != original_fields.get(*key) && !valid(&d, key, unit))
        .collect();
    let normalized;
    let d = if blocked.is_empty() {
        d
    } else {
        let mut kept = fields.clone();
        for key in blocked {
            match original_fields.get(key).and_then(Value::as_str).filter(|_| !d.reset("hyphenation")) {
                Some(stored) => kept.set(key, stored),
                None => {
                    kept.remove(key);
                }
            }
        }
        normalized = kept;
        Values::new(&normalized)
    };
    let mut attrs = original.clone();
    let unchanged = |key: &str, tab: &str| !d.reset(tab) && d.get(key) == original_fields.get(key);
    let keep_or = |attrs: &mut Map<String, Value>, key: &str, unchanged: bool, value: Option<Value>| {
        attrs.remove(key);
        let value = if unchanged { original.get(key).cloned() } else { value };
        if let Some(value) = value {
            attrs.insert(key.into(), value);
        }
    };
    let choice = |key: &str| d.get(key).filter(|v| v.is_string()).cloned();
    let switch = |key: &str| d.get(key).filter(|v| v.is_boolean()).cloned();

    let same = unchanged("justify", "basic");
    keep_or(&mut attrs, "justify", same, choice("justify").filter(|v| v.as_str().is_some_and(|v| JUSTIFY_VALUES.contains(&v))));
    let same = unchanged("direction", "basic");
    let direction = match d.get("direction").and_then(Value::as_str) {
        Some("auto") => Some(Value::Null),
        Some("leftToRight" | "rightToLeft") => choice("direction"),
        _ => None,
    };
    keep_or(&mut attrs, "direction", same, direction);
    for key in DISTANCES {
        let same = unchanged(key, "basic");
        let value = if same { None } else { distance(&d, key, unit, -MAX_DISTANCE, MAX_DISTANCE)?.map(Value::from) };
        keep_or(&mut attrs, key, same, value);
    }

    let same = unchanged("composer", "composition");
    keep_or(
        &mut attrs,
        "composer",
        same,
        choice("composer").filter(|v| {
            matches!(v.as_str(), Some("singleLine" | "everyLine" | "balanced" | "standardSingleLine" | "standardEveryLine" | "standardBalanced"))
        }),
    );
    let same = unchanged("roman_hanging", "composition");
    keep_or(&mut attrs, "roman_hanging", same, switch("roman_hanging"));

    let same = unchanged("hyphenate", "hyphenation");
    keep_or(&mut attrs, "hyphenate", same, switch("hyphenate"));
    let same = HYPHENATION_FIELDS.iter().all(|key| unchanged(key, "hyphenation"));
    let value = if same { None } else { hyphenation(&d, original, &original_fields, unit)? };
    keep_or(&mut attrs, "hyphenation", same, value);

    let same = JUSTIFICATION_FIELDS.iter().all(|key| unchanged(key, "justification"));
    let value = if same { None } else { justification(&d, original, &original_fields)? };
    keep_or(&mut attrs, "justification", same, value);

    let same = unchanged("tabs", "tabs");
    let value = if same { None } else { tab_stops(&d, original, opening)? };
    keep_or(&mut attrs, "tabs", same, value);

    for key in ["bunri_kinshi", "korean_line_break_anywhere"] {
        let same = unchanged(key, "eastAsian");
        keep_or(&mut attrs, key, same, switch(key));
    }
    Ok(attrs)
}

/// The `tabs` attribute the Tabs section sets: none while the list is unset; otherwise its stops
/// sorted by position. Of stops within 1e-6 pt of each other, the one edited last (`__tabEdited`)
/// is kept, else the first in the list. A stop as the style has it is kept without a check, and any
/// other is read by [`read_stop`]. An error when the list has more than 256 stops and more than the
/// style has.
fn tab_stops(d: &Values, original: &Map<String, Value>, opening: &Opening) -> Result<Option<Value>, String> {
    let unit = opening.unit;
    let rows = match d.get("tabs") {
        None | Some(Value::Null) => return Ok(None),
        Some(Value::Array(rows)) => rows,
        Some(_) => {
            let key = "tabs";
            return Err(format!("`{key}` must be an array"));
        }
    };
    let kept: Vec<TabStop> =
        original.get("tabs").and_then(Value::as_array).into_iter().flatten().filter_map(|s| serde_json::from_value(s.clone()).ok()).collect();
    let max = TabStop::MAX_STOPS;
    if rows.len() > max.max(kept.len()) {
        return Err(format!("at most {max} tab stops"));
    }
    let label = caption(if opening.vertical { tl_later!("Y:") } else { tl_later!("X:") });
    let kept_rows: Vec<Value> = kept.iter().map(|s| stop_field(s, unit)).collect();
    let mut stops = Vec::with_capacity(rows.len());
    for row in rows {
        match kept_rows.iter().position(|k| k == row) {
            Some(i) => stops.push(kept[i].clone()),
            None => stops.push(read_stop(row, unit, label)?),
        }
    }
    let edited = d.dialog.int("__tabEdited").and_then(|i| usize::try_from(i).ok());
    let mut order: Vec<usize> = (0..stops.len()).collect();
    order.sort_by(|&a, &b| stops[a].position.total_cmp(&stops[b].position).then(a.cmp(&b)));
    let mut keep: Vec<usize> = Vec::with_capacity(order.len());
    for i in order {
        match keep.last_mut() {
            Some(last) if (stops[*last].position - stops[i].position).abs() < 1e-6 => {
                if Some(i) == edited {
                    *last = i;
                }
            }
            _ => keep.push(i),
        }
    }
    let stops: Vec<TabStop> = keep.into_iter().map(|i| stops[i].clone()).collect();
    Ok(Some(serde_json::to_value(stops).map_err(|e| e.to_string())?))
}

/// The `hyphenation` attribute the Hyphenation fields set: none when every field is empty or
/// unset; otherwise the style's options (or the defaults) with each changed field written over
/// them, an empty one at its default.
fn hyphenation(d: &Values, original: &Map<String, Value>, original_fields: &Map<String, Value>, unit: Unit) -> Result<Option<Value>, String> {
    let empty = |key: &str| typed(d, key).is_none() && !d.get(key).is_some_and(Value::is_boolean);
    if HYPHENATION_FIELDS.iter().all(|key| empty(key)) {
        return Ok(None);
    }
    let reset = d.reset("hyphenation");
    let mut h: HyphenationOptions =
        if reset { None } else { original.get("hyphenation").and_then(|v| serde_json::from_value(v.clone()).ok()) }.unwrap_or_default();
    let defaults = HyphenationOptions::default();
    let changed = |key: &str| reset || d.get(key) != original_fields.get(key);
    for (field, key, (lo, hi)) in COUNTS {
        if !changed(field) {
            continue;
        }
        let given = count(d, field, lo, hi)?;
        let value = match key {
            "words_longer_than" => &mut h.words_longer_than,
            "after_first" => &mut h.after_first,
            "before_last" => &mut h.before_last,
            _ => &mut h.hyphen_limit,
        };
        let default = match key {
            "words_longer_than" => defaults.words_longer_than,
            "after_first" => defaults.after_first,
            "before_last" => defaults.before_last,
            _ => defaults.hyphen_limit,
        };
        *value = given.unwrap_or(default);
    }
    if changed("hyphenation_zone") {
        h.zone = distance(d, "hyphenation_zone", unit, 0.0, MAX_DISTANCE)?.unwrap_or(defaults.zone);
    }
    if changed("hyphenate_capitalized") {
        h.capitalized = d.get("hyphenate_capitalized").and_then(Value::as_bool).unwrap_or(defaults.capitalized);
    }
    Ok(Some(serde_json::to_value(h).map_err(|e| e.to_string())?))
}

/// The `justification` attribute the Justification fields set, as [`hyphenation`] builds its
/// own; an error when a row with a changed field has a Minimum above its Desired value or a
/// Desired value above its Maximum. A row left as it was keeps the style's values.
fn justification(d: &Values, original: &Map<String, Value>, original_fields: &Map<String, Value>) -> Result<Option<Value>, String> {
    if JUSTIFICATION_FIELDS.iter().all(|key| typed(d, key).is_none()) {
        return Ok(None);
    }
    let reset = d.reset("justification");
    let mut j: JustificationOptions =
        if reset { None } else { original.get("justification").and_then(|v| serde_json::from_value(v.clone()).ok()) }.unwrap_or_default();
    let defaults = JustificationOptions::default();
    let changed = |key: &str| reset || d.get(key) != original_fields.get(key);
    for (prefix, key, (lo, hi)) in ROWS {
        let (values, default) = match key {
            "word_spacing" => (&mut j.word_spacing, defaults.word_spacing),
            "letter_spacing" => (&mut j.letter_spacing, defaults.letter_spacing),
            _ => (&mut j.glyph_scaling, defaults.glyph_scaling),
        };
        let mut row_changed = false;
        for (i, column) in COLUMNS.iter().enumerate() {
            let field = format!("{prefix}_{column}");
            if changed(&field) {
                values[i] = number(d, &field, lo, hi)?.unwrap_or(default[i]);
                row_changed = true;
            }
        }
        if row_changed && !(values[0] <= values[1] && values[1] <= values[2]) {
            return Err(tl_later!("Minimum must not exceed Desired, nor Desired Maximum.").to_string());
        }
    }
    if changed("auto_leading") {
        let (lo, hi) = JustificationOptions::AUTO_LEADING;
        j.auto_leading = number(d, "auto_leading", lo, hi)?.unwrap_or(defaults.auto_leading);
    }
    if changed("single_word") {
        let given = d.get("single_word").and_then(Value::as_str).filter(|v| SINGLE_WORD_VALUES.contains(v));
        j.single_word = match given {
            Some(v) => serde_json::from_value(json!(v)).map_err(|e| e.to_string())?,
            None => defaults.single_word,
        };
    }
    Ok(Some(serde_json::to_value(j).map_err(|e| e.to_string())?))
}

/// Whether Hyphenation Zone needs Composition unset or a single-line composer to take input.
pub fn needs_single_line(key: &str) -> bool {
    key == "hyphenation_zone"
}

/// Whether field `key` takes input: the Hyphenation options while Hyphenation is on, and
/// Hyphenation Zone only while Composition is also unset or a single-line composer. Every other
/// field takes input.
fn field_enabled(d: &Values, key: &str) -> bool {
    if !HYPHENATION_FIELDS.contains(&key) {
        return true;
    }
    d.get("hyphenate").and_then(Value::as_bool) == Some(true)
        && (!needs_single_line(key)
            || d.get("composer").and_then(Value::as_str).is_none_or(|composer| composer.is_empty() || SINGLE_LINE_COMPOSERS.contains(&composer)))
}

/// Whether the text of Hyphenation field `key` is a value the field accepts.
fn valid(d: &Values, key: &str, unit: Unit) -> bool {
    match COUNTS.iter().find(|(field, _, _)| *field == key) {
        Some((field, _, (lo, hi))) => count(d, field, *lo, *hi).is_ok(),
        None if key == "hyphenation_zone" => distance(d, key, unit, 0.0, MAX_DISTANCE).is_ok(),
        None => true,
    }
}

/// What the interface's tests read of this module.
#[cfg(any(test, feature = "testing"))]
pub mod testing {

    /// `JUSTIFICATION_FIELDS` of this module.
    pub const JUSTIFICATION_FIELDS: [&str; 11] = super::JUSTIFICATION_FIELDS;
}
