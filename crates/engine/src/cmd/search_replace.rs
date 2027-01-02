//! Structured multi-condition Search & Replace across both text and vector art attributes.
//!
//! Backs the minimalist **Advanced Search & Replace** panel and extends `edit.findReplace`
//! with a structured `{ query, replace }` payload while keeping legacy `{ find, replace, ... }`
//! payloads intact. Also exposes `edit.search` (live match query) and `edit.searchSelect`
//! (select all or cycle to a single match without recording an undo step).

use std::cell::Cell;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::ops::Range;
use std::rc::Rc;
use std::time::Duration;

use craft_geom::PathData;
use regex::RegexBuilder;
use regex_syntax::is_word_character as is_word;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use vectorcraft_color::value::color_is_finite;
use vectorcraft_color::{Color, Paint};
use vectorcraft_doc::text::TypeStyles;
use vectorcraft_doc::{
    Appearance, ColorMode, Document, LockedArtboards, Node, NodeId, NodeKind, Scaling, TextKind, TextObject, TextRun, TraceMade, TransformedMasks,
};
use web_time::Instant;

use crate::inspect::char_stroke_scale;

use super::colorcmds::keeping_series_paint;
use super::gradient::run_stroke_weight;
use super::object::transform_node;
use super::paint::restore_unpainted_stroke;
use super::select::{on_artboard, select_whole, walk_selectable};
use super::stroke::STROKE_WEIGHTS;
use super::typecmd::{TYPE_SIZES, change_font, local_type_value, refresh_bounds};
use super::typemenu::replace_match;
use super::wand::{fill_of, similar_paint, stroke_of};
use super::{CommandSpec, Result, Session, bad, cmd, has_doc};

/// Hard cap on conditions in a [`SearchQuery`].
pub const MAX_CONDITIONS: usize = 5;

/// How long the regular expressions of one search may run in all.
const REGEX_TIME: Duration = Duration::from_secs(2);

/// How large one compiled regular expression may be, in bytes.
const REGEX_SIZE: usize = 2 << 20;

const NUM_EPS: f64 = 1e-6;
const MAX_SHAPE_REPLACEMENT_OBJECTS: usize = 250_000;
const OPACITY_EPS: f64 = 1e-4;
const OPACITY_RANGE: (f64, f64) = (0.0, 100.0);

const LEGACY_FIND_REPLACE_KEYS: &[&str] = &["find", "matchCase", "wholeWord", "hiddenLayers", "lockedLayers", "ids"];

/// Registers `edit.search` and `edit.searchSelect`.
pub fn specs() -> Vec<CommandSpec> {
    vec![
        cmd!(
            query "edit.search",
            "Search Art and Text",
            [],
            None,
            "{query: {scope?: {kind: \"document\"|\"selection\"}|{kind: \"artboard\", index}, conditions: [{field, op, value}], joiners?: [\"and\"|\"or\"], includeLockedHidden?: bool, roots?: [id]}} (1 to 5 conditions, joiners.len() == conditions.len()-1; value is {kind: \"text\", pattern, matchCase?, wholeWord?} | {kind: \"color\", color: color|null, tolerance?} | {kind: \"number\"|\"font\"|\"name\"|\"objectType\"|\"path\", value}; an unknown key at any level is an error) → {matched, ids}",
            has_doc,
            cmd_search
        ),
        cmd!(
            "edit.searchSelect",
            "Select Search Matches",
            [],
            None,
            "{query: SearchQuery, index?: number} or {conditions, scope?, joiners?, includeLockedHidden?, roots?, index?: number} (the keys of the query beside index) selects all matches (or the match at index % matched) with no undo entry; new art takes their paints, as after select.set → {matched, ids (all matches), selectedIds (actually selected after protection), selectedId?, bounds?}",
            has_doc,
            cmd_search_select
        ),
    ]
}

/// Which subset of the document to search.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(tag = "kind", content = "index", rename_all = "camelCase", deny_unknown_fields)]
pub enum SearchScope {
    #[default]
    /// Searches the active document.
    Document,
    /// Searches the artboard at the given index.
    Artboard(usize),
    /// Searches the selected artwork.
    Selection,
}

/// Logical connector between two adjacent conditions (`And` binds tighter than `Or`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum LogicOp {
    #[default]
    /// Requires both adjacent conditions to match.
    And,
    /// Separates alternatives in the query.
    Or,
}

/// Attribute inspected by a [`SearchCondition`].
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ConditionField {
    #[default]
    /// Compares the text content.
    Text,
    /// Compares the fill color.
    FillColor,
    /// Compares the stroke color.
    StrokeColor,
    /// Compares the stroke weight.
    StrokeWeight,
    /// Compares the object opacity.
    Opacity,
    /// Compares the font family.
    Font,
    /// Compares the font size.
    FontSize,
    /// Compares the object kind or path properties.
    Type,
    /// Compares the object name.
    Name,
}

/// Comparison operator for a [`SearchCondition`].
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ConditionOp {
    #[default]
    /// Looks for the pattern anywhere in the value.
    Contains,
    /// Looks for the pattern as the entire value.
    Equals,
    /// Looks for the pattern at the beginning of the value.
    StartsWith,
    /// Matches a regular expression.
    Regex,
    /// Matches the requested attribute.
    Is,
    /// Matches the negated attribute condition.
    IsNot,
    /// Matches paint within the given tolerance.
    Near,
    /// Matches an equal number.
    Eq,
    /// Matches an unequal number.
    Ne,
    /// Matches a greater number.
    Gt,
    /// Matches a smaller number.
    Lt,
}

/// VectorCraft object kinds exposed by the `Type` condition field.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ObjectKind {
    #[default]
    /// Matches ordinary paths.
    Path,
    /// Matches point text.
    PointText,
    /// Matches area text.
    AreaText,
    /// Matches groups.
    Group,
    /// Matches images.
    Image,
    /// Matches compound paths.
    CompoundPath,
}

impl ObjectKind {
    /// Lists the searchable object kinds.
    pub const ALL: [Self; 6] = [Self::Path, Self::PointText, Self::AreaText, Self::Group, Self::Image, Self::CompoundPath];

    /// Returns the label shown in the search panel.
    pub const fn label(self) -> &'static str {
        match self {
            Self::Path => "Path",
            Self::PointText => "Point Text",
            Self::AreaText => "Area Text",
            Self::Group => "Group",
            Self::Image => "Image",
            Self::CompoundPath => "Compound Path",
        }
    }

    /// Checks whether the node has this object kind.
    pub fn matches_node(self, n: &Node) -> bool {
        match (self, &n.kind) {
            (Self::Path, NodeKind::Path { guide: false, .. }) => true,
            (Self::PointText, NodeKind::Text(t)) => matches!(t.kind, TextKind::Point),
            (Self::AreaText, NodeKind::Text(t)) => matches!(t.kind, TextKind::Area { .. }),
            (Self::Group, NodeKind::Group { .. }) => true,
            (Self::Image, NodeKind::Image(_)) => true,
            (Self::CompoundPath, NodeKind::Compound { .. }) => true,
            _ => false,
        }
    }

    /// Returns the searchable kind for a supported node.
    pub fn from_node(n: &Node) -> Option<Self> {
        match &n.kind {
            NodeKind::Path { guide: false, .. } => Some(Self::Path),
            NodeKind::Text(t) => match t.kind {
                TextKind::Point => Some(Self::PointText),
                TextKind::Area { .. } => Some(Self::AreaText),
                TextKind::OnPath { .. } => None,
            },
            NodeKind::Group { .. } => Some(Self::Group),
            NodeKind::Image(_) => Some(Self::Image),
            NodeKind::Compound { .. } => Some(Self::CompoundPath),
            _ => None,
        }
    }
}

/// Sub-filter categories shown when `Type` is `Path`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum PathFilter {
    #[default]
    /// Uses no additional path filter.
    All,
    /// Selects the open or closed path filter.
    OpenClosed,
    /// Selects the compound or plain path filter.
    Compound,
    /// Selects the point count filter.
    PointCount,
    /// Selects the length filter.
    Length,
}

impl PathFilter {
    /// Lists the available path filters.
    pub const ALL: [Self; 5] = [Self::All, Self::OpenClosed, Self::Compound, Self::PointCount, Self::Length];

    /// Returns the label shown in the search panel.
    pub const fn label(self) -> &'static str {
        match self {
            Self::All => "All",
            Self::OpenClosed => "Open/Closed",
            Self::Compound => "Compound/Non Compound",
            Self::PointCount => "Point Count",
            Self::Length => "Length",
        }
    }
}

/// Typed path sub-filter payload used when `ConditionField::Type` targets `ObjectKind::Path`.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(tag = "mode", rename_all = "camelCase", from = "PathSubFilterSerde")]
pub enum PathSubFilter {
    #[default]
    /// Matches paths without checking their properties.
    All,
    /// Checks whether a path is closed.
    OpenClosed {
        /// Chooses closed paths when true and open paths otherwise.
        closed: bool,
    },
    /// Checks whether a path is compound.
    Compound {
        /// Chooses compound paths when true and plain paths otherwise.
        compound: bool,
    },
    /// Checks the inclusive point count bounds.
    PointCount {
        /// Sets the optional lower bound.
        min: Option<usize>,
        /// Sets the optional upper bound.
        max: Option<usize>,
    },
    /// Checks the inclusive path length bounds.
    Length {
        /// Sets the optional lower bound.
        min: Option<f64>,
        /// Sets the optional upper bound.
        max: Option<f64>,
    },
}

/// A [`PathSubFilter`] as it is read. serde ignores the other keys of a tagged variant without fields, so `All` has
/// braces here to refuse them.
#[derive(Deserialize)]
#[serde(tag = "mode", rename_all = "camelCase", deny_unknown_fields)]
enum PathSubFilterSerde {
    All {},
    OpenClosed { closed: bool },
    Compound { compound: bool },
    PointCount { min: Option<usize>, max: Option<usize> },
    Length { min: Option<f64>, max: Option<f64> },
}

impl From<PathSubFilterSerde> for PathSubFilter {
    fn from(read: PathSubFilterSerde) -> Self {
        match read {
            PathSubFilterSerde::All {} => Self::All,
            PathSubFilterSerde::OpenClosed { closed } => Self::OpenClosed { closed },
            PathSubFilterSerde::Compound { compound } => Self::Compound { compound },
            PathSubFilterSerde::PointCount { min, max } => Self::PointCount { min, max },
            PathSubFilterSerde::Length { min, max } => Self::Length { min, max },
        }
    }
}

impl PathSubFilter {
    fn validate(&self, cmd: &str) -> Result<()> {
        match *self {
            Self::Length { min, max } if min.into_iter().chain(max).any(|v| !v.is_finite() || v < 0.0) => {
                Err(bad(cmd, "path length bounds must be finite non-negative numbers"))
            }
            Self::Length { min: Some(min), max: Some(max) } if min > max => Err(bad(cmd, "path range min must not exceed max")),
            Self::PointCount { min: Some(min), max: Some(max) } if min > max => Err(bad(cmd, "path range min must not exceed max")),
            _ => Ok(()),
        }
    }
}

mod opt_color_serde {
    use serde::{Deserialize, Deserializer, Serialize, Serializer};
    use serde_json::Value;
    use vectorcraft_color::Color;
    use vectorcraft_color::value::{color_is_finite, stored_color_value};

    /// Serializes an optional color.
    pub fn serialize<S: Serializer>(color: &Option<Color>, s: S) -> std::result::Result<S::Ok, S::Error> {
        color.serialize(s)
    }

    /// Reads an optional color and rejects nonfinite components.
    pub fn deserialize<'de, D: Deserializer<'de>>(d: D) -> std::result::Result<Option<Color>, D::Error> {
        let v = Value::deserialize(d)?;
        if v.is_null() {
            return Ok(None);
        }
        let color = stored_color_value(&v).filter(color_is_finite).ok_or_else(|| serde::de::Error::custom(format!("invalid color value: {v}")))?;
        match unknown_key(&v, &color) {
            Some(key) => Err(serde::de::Error::custom(format!("unknown color key `{key}`"))),
            None => Ok(Some(color)),
        }
    }

    /// The first key of the color object `v`, read as `color`, that is neither its `model` nor one of its components.
    fn unknown_key<'a>(v: &'a Value, color: &Color) -> Option<&'a str> {
        let object = v.as_object()?;
        let components: &[&str] = match color {
            Color::Rgb { .. } => &["r", "g", "b"],
            Color::Cmyk { .. } => &["c", "m", "y", "k"],
            Color::Gray { .. } if object.contains_key("model") => &["k"],
            Color::Gray { .. } => &["gray"],
            Color::Lab { .. } => &["l", "a", "b"],
        };
        object.keys().map(String::as_str).find(|key| *key != "model" && !components.contains(key))
    }
}

/// Typed value payload for a [`SearchCondition`].
///
/// Uses struct variants for primitive/newtype payloads so JSON serialization works cleanly with
/// internal tagging (`"kind": ...`) while keeping `Text` and `Color` flat.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase", deny_unknown_fields)]
pub enum ConditionValue {
    /// Supplies a pattern and text matching options.
    Text {
        /// Holds the text or regular expression to match.
        pattern: String,
        #[serde(default, rename = "matchCase")]
        /// Controls whether matching is case sensitive.
        match_case: bool,
        #[serde(default, rename = "wholeWord")]
        /// Checks the characters before and after the match.
        whole_word: bool,
    },
    /// Supplies paint and an optional matching tolerance.
    Color {
        #[serde(default, with = "opt_color_serde")]
        /// Holds the color or represents no paint.
        color: Option<Color>,
        #[serde(default = "default_color_tolerance")]
        /// Sets the largest distance accepted by Near.
        tolerance: f64,
    },
    /// Supplies a numeric comparison value.
    Number {
        /// The number to compare.
        value: f64,
    },
    /// Supplies a font family to match.
    Font {
        /// The font family to match.
        value: String,
    },
    /// Supplies the kind of object to match.
    ObjectType {
        /// The kind of object to match.
        value: ObjectKind,
    },
    /// Supplies the path properties to match.
    Path {
        /// The path filter to apply.
        value: PathSubFilter,
    },
    /// Supplies an object name pattern.
    Name {
        /// The object name pattern to match.
        value: String,
    },
}

fn default_color_tolerance() -> f64 {
    20.0
}

impl ConditionField {
    /// `Type` is listed first (with a separator below it in the UI), followed by the remaining
    /// fields sorted alphabetically.
    pub const ALL: [Self; 9] =
        [Self::Type, Self::FillColor, Self::Font, Self::FontSize, Self::Name, Self::Opacity, Self::StrokeColor, Self::StrokeWeight, Self::Text];

    /// Returns the label shown in the search panel.
    pub const fn label(self) -> &'static str {
        match self {
            Self::Text => "Text",
            Self::FillColor => "Fill Color",
            Self::StrokeColor => "Stroke Color",
            Self::StrokeWeight => "Stroke Weight",
            Self::Opacity => "Opacity",
            Self::Font => "Font",
            Self::FontSize => "Font Size",
            Self::Type => "Type",
            Self::Name => "Name",
        }
    }

    /// Lists the comparison operators accepted by the field.
    pub const fn operators(self) -> &'static [ConditionOp] {
        match self {
            Self::Text => &[ConditionOp::Contains, ConditionOp::Equals, ConditionOp::StartsWith, ConditionOp::Regex],
            Self::FillColor | Self::StrokeColor => &[ConditionOp::Is, ConditionOp::IsNot, ConditionOp::Near],
            Self::StrokeWeight | Self::Opacity | Self::FontSize => &[ConditionOp::Eq, ConditionOp::Ne, ConditionOp::Gt, ConditionOp::Lt],
            Self::Font | Self::Type => &[ConditionOp::Is, ConditionOp::IsNot],
            Self::Name => &[ConditionOp::Contains, ConditionOp::Equals],
        }
    }

    /// Returns the initial comparison operator for the field.
    pub const fn default_op(self) -> ConditionOp {
        self.operators()[0]
    }

    /// Returns the initial condition value for the field.
    pub fn default_value(self) -> ConditionValue {
        match self {
            Self::Text => ConditionValue::Text { pattern: String::new(), match_case: false, whole_word: false },
            Self::FillColor => ConditionValue::Color { color: Some(Color::rgb(0.0, 0.0, 0.0)), tolerance: default_color_tolerance() },
            Self::StrokeColor => ConditionValue::Color { color: Some(Color::rgb(0.0, 0.0, 0.0)), tolerance: default_color_tolerance() },
            Self::StrokeWeight => ConditionValue::Number { value: 1.0 },
            Self::Opacity => ConditionValue::Number { value: 100.0 },
            Self::Font => ConditionValue::Font { value: String::new() },
            Self::FontSize => ConditionValue::Number { value: 12.0 },
            Self::Type => ConditionValue::ObjectType { value: ObjectKind::Path },
            Self::Name => ConditionValue::Name { value: String::new() },
        }
    }

    /// Returns the initial replacement action for the field.
    pub fn default_replace(self) -> ReplaceAction {
        match self {
            Self::Text => ReplaceAction::Text(String::new()),
            Self::FillColor => ReplaceAction::FillColor(Some(Color::rgb(0.0, 0.0, 0.0))),
            Self::StrokeColor => ReplaceAction::StrokeColor(Some(Color::rgb(0.0, 0.0, 0.0))),
            Self::StrokeWeight => ReplaceAction::StrokeWeight(1.0),
            Self::Opacity => ReplaceAction::Opacity(100.0),
            Self::Font => ReplaceAction::Font(String::new()),
            Self::FontSize => ReplaceAction::FontSize(12.0),
            Self::Type => ReplaceAction::None,
            Self::Name => ReplaceAction::Name(String::new()),
        }
    }
}

impl ConditionOp {
    /// Returns the label shown in the search panel.
    pub const fn label(self) -> &'static str {
        match self {
            Self::Contains => "contains",
            Self::Equals => "equals",
            Self::StartsWith => "starts with",
            Self::Regex => "regex",
            Self::Is => "is",
            Self::IsNot => "is not",
            Self::Near => "near",
            Self::Eq => "=",
            Self::Ne => "!=",
            Self::Gt => ">",
            Self::Lt => "<",
        }
    }
}

/// One condition row in a [`SearchQuery`].
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SearchCondition {
    /// Selects the attribute to search.
    pub field: ConditionField,
    /// Selects the comparison to apply.
    pub op: ConditionOp,
    /// Holds the comparison value.
    pub value: ConditionValue,
}

impl Default for SearchCondition {
    fn default() -> Self {
        Self::for_field(ConditionField::Text)
    }
}

impl SearchCondition {
    /// Creates a condition with the defaults for the field.
    pub fn for_field(field: ConditionField) -> Self {
        Self { field, op: field.default_op(), value: field.default_value() }
    }

    /// Changes the field and resets the operator and value when they do not fit the new field.
    pub fn set_field(&mut self, field: ConditionField) {
        if self.field == field {
            return;
        }
        let color_to_color = matches!(self.field, ConditionField::FillColor | ConditionField::StrokeColor)
            && matches!(field, ConditionField::FillColor | ConditionField::StrokeColor);
        self.field = field;
        if !field.operators().contains(&self.op) {
            self.op = field.default_op();
        }
        if !color_to_color {
            self.value = field.default_value();
        }
    }

    fn validate(&self, cmd: &str) -> Result<()> {
        if !self.field.operators().contains(&self.op) {
            return Err(bad(cmd, format!("operator `{}` is not valid for field `{}`", self.op.label(), self.field.label())));
        }
        let valid_value = matches!(
            (&self.field, &self.value),
            (ConditionField::Text, ConditionValue::Text { .. })
                | (ConditionField::FillColor | ConditionField::StrokeColor, ConditionValue::Color { .. })
                | (ConditionField::StrokeWeight | ConditionField::Opacity | ConditionField::FontSize, ConditionValue::Number { .. })
                | (ConditionField::Font, ConditionValue::Font { .. })
                | (ConditionField::Type, ConditionValue::ObjectType { .. } | ConditionValue::Path { .. })
                | (ConditionField::Name, ConditionValue::Name { .. })
        );
        if !valid_value {
            return Err(bad(cmd, format!("condition value does not match field `{}`", self.field.label())));
        }
        match &self.value {
            ConditionValue::Color { color, tolerance } => {
                if !tolerance.is_finite() || *tolerance < 0.0 {
                    return Err(bad(cmd, "color tolerance must be a finite non-negative number"));
                }
                if let Some(c) = color
                    && !color_is_finite(c)
                {
                    return Err(bad(cmd, "color components must be finite"));
                }
            }
            ConditionValue::Number { value } if !value.is_finite() => {
                return Err(bad(cmd, "condition number must be finite"));
            }
            ConditionValue::Path { value } => value.validate(cmd)?,
            _ => {}
        }
        Ok(())
    }
}

/// Complete multi-condition search query (1 to [`MAX_CONDITIONS`] conditions, `AND` binds tighter than `OR`).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SearchQuery {
    #[serde(default)]
    /// Selects the portion of the document to search.
    pub scope: SearchScope,
    /// Lists the conditions in query order.
    pub conditions: Vec<SearchCondition>,
    #[serde(default)]
    /// Connects adjacent conditions.
    pub joiners: Vec<LogicOp>,
    #[serde(default, rename = "includeLockedHidden")]
    /// Includes locked and hidden artwork when enabled.
    pub include_locked_hidden: bool,
    /// Optional explicit root IDs for [`SearchScope::Selection`] so navigation does not shrink
    /// the original selected scope when selecting individual matches.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub roots: Option<Vec<u64>>,
}

impl Default for SearchQuery {
    fn default() -> Self {
        Self {
            scope: SearchScope::Document,
            conditions: vec![SearchCondition::default()],
            joiners: vec![],
            include_locked_hidden: false,
            roots: None,
        }
    }
}

impl SearchQuery {
    fn validate(&self, cmd: &str) -> Result<()> {
        if self.conditions.is_empty() || self.conditions.len() > MAX_CONDITIONS {
            return Err(bad(cmd, format!("`conditions` must contain 1 to {MAX_CONDITIONS} items, got {}", self.conditions.len())));
        }
        let expected_joiners = self.conditions.len() - 1;
        if self.joiners.len() != expected_joiners {
            return Err(bad(
                cmd,
                format!("`joiners` must contain {expected_joiners} items for {} conditions, got {}", self.conditions.len(), self.joiners.len()),
            ));
        }
        for cond in &self.conditions {
            cond.validate(cmd)?;
        }
        Ok(())
    }
}

/// Single replacement action applied to all matched objects.
#[derive(Clone, Debug, Default, PartialEq, Serialize)]
#[serde(tag = "kind", content = "value", rename_all = "camelCase")]
pub enum ReplaceAction {
    #[default]
    /// Counts matches without editing them.
    None,
    /// Replaces matched text.
    Text(String),
    /// Replaces the fill with a color or no paint.
    FillColor(#[serde(with = "opt_color_serde")] Option<Color>),
    /// Replaces the stroke with a color or no paint.
    StrokeColor(#[serde(with = "opt_color_serde")] Option<Color>),
    /// Replaces the fill with a linked swatch.
    FillSwatch {
        /// Names the linked swatch.
        swatch: String,
        /// Overrides the swatch tint with a percentage.
        tint: Option<f64>,
    },
    /// Replaces the stroke with a linked swatch.
    StrokeSwatch {
        /// Names the linked swatch.
        swatch: String,
        /// Overrides the swatch tint with a percentage.
        tint: Option<f64>,
    },
    /// Replaces the stroke weight.
    StrokeWeight(f64),
    /// Replaces the object opacity.
    Opacity(f64),
    /// Replaces the font family.
    Font(String),
    /// Replaces the font size.
    FontSize(f64),
    /// Replaces the object name.
    Name(String),
    /// Replaces each matched object in place with a copy of the template node ID fitted to the
    /// target object's geometric bounds.
    Shape(u64),
}

#[derive(Deserialize)]
#[serde(tag = "kind", content = "value", rename_all = "camelCase", deny_unknown_fields)]
enum ReplaceActionSerde {
    None,
    Text(String),
    FillColor(#[serde(with = "opt_color_serde")] Option<Color>),
    StrokeColor(#[serde(with = "opt_color_serde")] Option<Color>),
    FillSwatch { swatch: String, tint: Option<f64> },
    StrokeSwatch { swatch: String, tint: Option<f64> },
    StrokeWeight(f64),
    Opacity(f64),
    Font(String),
    FontSize(f64),
    Name(String),
    Shape(u64),
}

impl<'de> Deserialize<'de> for ReplaceAction {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> std::result::Result<Self, D::Error> {
        let mut value = Value::deserialize(deserializer)?;
        // A color action whose value names a swatch is the swatch action, read by the same rules.
        let linked = match value.get("kind").and_then(Value::as_str) {
            Some("fillColor") => Some("fillSwatch"),
            Some("strokeColor") => Some("strokeSwatch"),
            _ => None,
        };
        if let Some(linked) = linked
            && value.get("value").is_some_and(|v| v.get("swatch").is_some())
        {
            value["kind"] = linked.into();
        }
        let parsed: ReplaceActionSerde = serde_json::from_value(value).map_err(serde::de::Error::custom)?;
        Ok(match parsed {
            ReplaceActionSerde::None => Self::None,
            ReplaceActionSerde::Text(v) => Self::Text(v),
            ReplaceActionSerde::FillColor(v) => Self::FillColor(v),
            ReplaceActionSerde::StrokeColor(v) => Self::StrokeColor(v),
            ReplaceActionSerde::FillSwatch { swatch, tint } => Self::FillSwatch { swatch, tint },
            ReplaceActionSerde::StrokeSwatch { swatch, tint } => Self::StrokeSwatch { swatch, tint },
            ReplaceActionSerde::StrokeWeight(v) => Self::StrokeWeight(v),
            ReplaceActionSerde::Opacity(v) => Self::Opacity(v),
            ReplaceActionSerde::Font(v) => Self::Font(v),
            ReplaceActionSerde::FontSize(v) => Self::FontSize(v),
            ReplaceActionSerde::Name(v) => Self::Name(v),
            ReplaceActionSerde::Shape(v) => Self::Shape(v),
        })
    }
}

impl ReplaceAction {
    /// Reports whether the action only counts matches.
    pub fn is_none(&self) -> bool {
        matches!(self, Self::None)
    }

    fn validate(&self, cmd: &str) -> Result<()> {
        match self {
            Self::StrokeWeight(w) if !w.is_finite() || !(STROKE_WEIGHTS.0..=STROKE_WEIGHTS.1).contains(w) => {
                Err(bad(cmd, format!("stroke weight must be from {} to {}", STROKE_WEIGHTS.0, STROKE_WEIGHTS.1)))
            }
            Self::Opacity(p) if !p.is_finite() || !(OPACITY_RANGE.0..=OPACITY_RANGE.1).contains(p) => {
                Err(bad(cmd, format!("opacity must be from {} to {}", OPACITY_RANGE.0, OPACITY_RANGE.1)))
            }
            Self::FontSize(sz) if !sz.is_finite() || !(TYPE_SIZES.0..=TYPE_SIZES.1).contains(sz) => {
                Err(bad(cmd, format!("font size must be from {} to {}", TYPE_SIZES.0, TYPE_SIZES.1)))
            }
            Self::Font(family) if family.trim().is_empty() => Err(bad(cmd, "the replacement font must be named")),
            Self::FillColor(Some(c)) | Self::StrokeColor(Some(c)) if !color_is_finite(c) => Err(bad(cmd, "color components must be finite")),
            Self::FillSwatch { swatch, tint } | Self::StrokeSwatch { swatch, tint }
                if swatch.trim().is_empty() || tint.is_some_and(|t| !t.is_finite() || !(0.0..=100.0).contains(&t)) =>
            {
                Err(bad(cmd, "swatch must be named and tint must be from 0 to 100"))
            }
            _ => Ok(()),
        }
    }
}

/// Summary returned by structured Search & Replace execution.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct SearchReplaceResult {
    /// Counts the objects the query matched.
    pub matched: usize,
    /// Counts the objects the action changed.
    pub updated: usize,
    /// Counts the matched objects the action could not change.
    pub skipped: usize,
}

enum CompiledCond {
    Text { op: ConditionOp, pattern: String, match_case: bool, whole_word: bool, regex: Option<TimedRegex> },
    FillColor { op: ConditionOp, paint: Paint, tolerance: f64 },
    StrokeColor { op: ConditionOp, paint: Paint, tolerance: f64 },
    StrokeWeight { op: ConditionOp, target: f64 },
    Opacity { op: ConditionOp, target: f64 },
    Font { op: ConditionOp, family: String },
    FontSize { op: ConditionOp, target: f64 },
    Type { op: ConditionOp, kind: ObjectKind },
    Path { op: ConditionOp, filter: PathSubFilter },
    Name { op: ConditionOp, pattern: String },
}

/// A regular expression that shares a scan time budget with the other expressions in the query.
/// Finding every match in a text can take time that grows with the square of its length.
struct TimedRegex {
    regex: regex::Regex,
    left: Rc<Cell<Duration>>,
}

impl TimedRegex {
    /// Finds matches in `text` until the shared time budget runs out.
    fn ranges(&self, text: &str) -> Vec<(usize, usize)> {
        let start = Instant::now();
        self.ranges_with_elapsed(text, || start.elapsed())
    }

    fn ranges_with_elapsed(&self, text: &str, elapsed: impl Fn() -> Duration) -> Vec<(usize, usize)> {
        let left = self.left.get();
        if left.is_zero() {
            return Vec::new();
        }
        let mut hits = Vec::new();
        for hit in self.regex.find_iter(text) {
            hits.push((hit.start(), hit.end()));
            if elapsed() >= left {
                break;
            }
        }
        // A text without a match takes time too.
        self.left.set(left.saturating_sub(elapsed()));
        hits
    }
}

/// Returns an error when the query runs out of time for regular expression scans.
fn check_regex_time(left: &Cell<Duration>, cmd: &str) -> Result<()> {
    if left.get().is_zero() {
        return Err(bad(cmd, "the regular expression takes too long on this text"));
    }
    Ok(())
}

/// Validates a regular expression pattern for the `Text` / `Regex` condition.
pub fn validate_text_regex(pattern: &str, match_case: bool, whole_word: bool) -> std::result::Result<(), String> {
    if pattern.is_empty() {
        return Ok(());
    }
    compile_text_regex(pattern, match_case, whole_word).map_err(|e| format!("Invalid regex: {e}"))?;
    Ok(())
}

fn compile_text_regex(pattern: &str, match_case: bool, whole_word: bool) -> std::result::Result<regex::Regex, String> {
    let hir = regex_syntax::ParserBuilder::new().case_insensitive(!match_case).build().parse(pattern).map_err(|e| e.to_string())?;
    if hir.properties().minimum_len().unwrap_or(0) == 0 {
        return Err("regex may match an empty string".into());
    }
    // The parsed form has no comments of the `x` flag, which could reach past the pattern.
    let expr = if whole_word { format!(r"\b{{start-half}}(?:{hir})\b{{end-half}}") } else { pattern.to_string() };
    RegexBuilder::new(&expr).case_insensitive(!match_case).size_limit(REGEX_SIZE).build().map_err(|e| e.to_string())
}

fn compile_condition(cond: &SearchCondition, regex_time: &Rc<Cell<Duration>>, cmd: &str) -> Result<CompiledCond> {
    cond.validate(cmd)?;
    match (&cond.field, &cond.value) {
        (ConditionField::Text, ConditionValue::Text { pattern, match_case, whole_word }) => {
            let regex = if cond.op == ConditionOp::Regex && !pattern.is_empty() {
                let regex = compile_text_regex(pattern, *match_case, *whole_word).map_err(|e| bad(cmd, format!("invalid regex: {e}")))?;
                Some(TimedRegex { regex, left: Rc::clone(regex_time) })
            } else {
                None
            };
            Ok(CompiledCond::Text { op: cond.op, pattern: pattern.clone(), match_case: *match_case, whole_word: *whole_word, regex })
        }
        (ConditionField::FillColor, ConditionValue::Color { color, tolerance }) => {
            let paint = color.map(Paint::solid).unwrap_or(Paint::None);
            Ok(CompiledCond::FillColor { op: cond.op, paint, tolerance: *tolerance })
        }
        (ConditionField::StrokeColor, ConditionValue::Color { color, tolerance }) => {
            let paint = color.map(Paint::solid).unwrap_or(Paint::None);
            Ok(CompiledCond::StrokeColor { op: cond.op, paint, tolerance: *tolerance })
        }
        (ConditionField::StrokeWeight, ConditionValue::Number { value }) => Ok(CompiledCond::StrokeWeight { op: cond.op, target: *value }),
        (ConditionField::Opacity, ConditionValue::Number { value }) => Ok(CompiledCond::Opacity { op: cond.op, target: *value }),
        (ConditionField::Font, ConditionValue::Font { value }) => Ok(CompiledCond::Font { op: cond.op, family: value.trim().to_string() }),
        (ConditionField::FontSize, ConditionValue::Number { value }) => Ok(CompiledCond::FontSize { op: cond.op, target: *value }),
        (ConditionField::Type, ConditionValue::ObjectType { value }) => Ok(CompiledCond::Type { op: cond.op, kind: *value }),
        (ConditionField::Type, ConditionValue::Path { value }) => Ok(CompiledCond::Path { op: cond.op, filter: value.clone() }),
        (ConditionField::Name, ConditionValue::Name { value }) => Ok(CompiledCond::Name { op: cond.op, pattern: value.clone() }),
        _ => Err(bad(cmd, "mismatched condition field and value")),
    }
}

fn compare_num(actual: f64, op: ConditionOp, target: f64, eps: f64) -> bool {
    match op {
        ConditionOp::Eq => (actual - target).abs() <= eps,
        ConditionOp::Ne => (actual - target).abs() > eps,
        ConditionOp::Gt => actual > target + eps,
        ConditionOp::Lt => actual < target - eps,
        _ => false,
    }
}

/// Checks whether fill color, stroke color and stroke weight conditions look at the node. They match no other kind.
pub fn supports_paint(n: &Node) -> bool {
    matches!(n.kind, NodeKind::Path { guide: false, .. } | NodeKind::Compound { .. } | NodeKind::Text(_))
}

fn is_art_node(n: &Node) -> bool {
    !matches!(n.kind, NodeKind::Layer { .. }) && !n.is_ruler_guide()
}

fn text_matches_eq(hay: &str, needle: &str, match_case: bool) -> bool {
    if match_case { hay == needle } else { hay.to_lowercase() == needle.to_lowercase() }
}

fn text_chars_eq(a: char, b: char, match_case: bool) -> bool {
    a == b || !match_case && a.to_lowercase().eq(b.to_lowercase())
}

fn text_starts_with(hay: &str, needle: &str, match_case: bool, whole_word: bool) -> Option<usize> {
    let nc: Vec<char> = needle.chars().collect();
    if nc.is_empty() {
        return None;
    }
    let hc: Vec<(usize, char)> = hay.char_indices().collect();
    if hc.len() < nc.len() {
        return None;
    }
    if !(0..nc.len()).all(|k| text_chars_eq(hc[k].1, nc[k], match_case)) {
        return None;
    }
    if whole_word && hc.get(nc.len()).is_some_and(|(_, c)| is_word(*c)) {
        return None;
    }
    Some(hc.get(nc.len()).map_or(hay.len(), |(idx, _)| *idx))
}

/// Advances a prefix match, falling back to the longest prefix that still fits.
fn advance_prefix(needle: &[char], prefixes: &[usize], mut matched: usize, ch: char, match_case: bool) -> usize {
    while matched > 0 && !text_chars_eq(needle[matched], ch, match_case) {
        matched = prefixes[matched - 1];
    }
    matched + usize::from(text_chars_eq(needle[matched], ch, match_case))
}

fn literal_hit_ranges(plain: &str, pattern: &str, match_case: bool, whole_word: bool) -> Vec<(usize, usize)> {
    let needle: Vec<char> = pattern.chars().collect();
    let mut prefixes = vec![0; needle.len()];
    for (i, &ch) in needle.iter().enumerate().skip(1) {
        prefixes[i] = advance_prefix(&needle, &prefixes, prefixes[i - 1], ch, match_case);
    }

    let chars: Vec<(usize, char)> = plain.char_indices().collect();
    let mut hits = Vec::new();
    let mut matched = 0;
    for (i, &(_, ch)) in chars.iter().enumerate() {
        matched = advance_prefix(&needle, &prefixes, matched, ch, match_case);
        if matched == needle.len() {
            let start = i + 1 - matched;
            let prev = start.checked_sub(1).map(|j| chars[j].1);
            let next = chars.get(i + 1);
            if !whole_word || (!prev.is_some_and(is_word) && !next.is_some_and(|&(_, c)| is_word(c))) {
                hits.push((chars[start].0, next.map_or(plain.len(), |&(byte, _)| byte)));
            }
            matched = prefixes[matched - 1];
        }
    }
    hits
}

/// Finds byte ranges in the full plain text, including overlapping literal hits.
fn text_hit_ranges(t: &TextObject, cond: &CompiledCond) -> Vec<(usize, usize)> {
    let CompiledCond::Text { op, pattern, match_case, whole_word, regex } = cond else { return vec![] };
    if pattern.is_empty() {
        return vec![];
    }
    let plain = t.plain_text();
    match op {
        ConditionOp::Contains => literal_hit_ranges(&plain, pattern, *match_case, *whole_word),
        ConditionOp::Equals => {
            if text_matches_eq(&plain, pattern, *match_case) {
                vec![(0, plain.len())]
            } else {
                vec![]
            }
        }
        ConditionOp::StartsWith => text_starts_with(&plain, pattern, *match_case, *whole_word).map(|end| vec![(0, end)]).unwrap_or_default(),
        ConditionOp::Regex => regex.as_ref().map(|regex| regex.ranges(&plain)).unwrap_or_default(),
        _ => vec![],
    }
}

fn path_arc_length(path: &PathData) -> f64 {
    use kurbo::ParamCurveArclen as _;
    path.to_bezpath().segments().map(|s| s.arclen(1e-2)).sum()
}

fn node_matches_path_filter(n: &Node, filter: &PathSubFilter, in_compound: bool) -> bool {
    let is_plain_path = matches!(n.kind, NodeKind::Path { guide: false, .. });
    match filter {
        PathSubFilter::All => is_plain_path,
        PathSubFilter::OpenClosed { closed } => is_plain_path && n.path_data().is_some_and(|p| p.is_closed() == *closed),
        PathSubFilter::Compound { compound } => {
            if *compound {
                matches!(n.kind, NodeKind::Compound { .. }) || (is_plain_path && in_compound)
            } else {
                is_plain_path && !in_compound
            }
        }
        PathSubFilter::PointCount { min, max } => {
            is_plain_path
                && n.path_data().is_some_and(|p| {
                    let count = p.anchor_count();
                    min.is_none_or(|m| count >= m) && max.is_none_or(|m| count <= m)
                })
        }
        PathSubFilter::Length { min, max } => {
            is_plain_path
                && n.path_data().is_some_and(|p| {
                    let len = path_arc_length(p);
                    min.is_none_or(|m| len + NUM_EPS >= m) && max.is_none_or(|m| len <= m + NUM_EPS)
                })
        }
    }
}

fn text_point_scale(t: &TextObject) -> f64 {
    t.style_scale().map_or(1.0, |sc| sc.points)
}

fn shown_run_stroke_weight(t: &TextObject, run: &TextRun) -> f64 {
    if run.style.stroke.is_none() { 0.0 } else { run.style.stroke_width * char_stroke_scale(t) }
}

fn local_stroke_width(t: &TextObject, width: f64, cmd: &str) -> Result<f64> {
    let k = char_stroke_scale(t);
    if !k.is_finite() || k <= 0.0 {
        return Err(bad(cmd, "text transform is collapsed or unrepresentable"));
    }
    let local = width / k;
    if !local.is_finite() || local.abs() > crate::MAX_COORD || (width != 0.0 && local == 0.0) {
        return Err(bad(cmd, "stroke weight cannot be represented with this text transform"));
    }
    Ok(local)
}

impl CompiledCond {
    fn is_per_run_style(&self) -> bool {
        matches!(self, Self::FillColor { .. } | Self::StrokeColor { .. } | Self::StrokeWeight { .. } | Self::Font { .. } | Self::FontSize { .. })
    }

    fn matches_run(&self, t: &TextObject, run: &TextRun, mode: ColorMode) -> bool {
        match self {
            Self::FillColor { op, paint, tolerance } => match op {
                ConditionOp::Is => similar_paint(&run.style.fill, paint, 0.0, mode),
                ConditionOp::IsNot => !similar_paint(&run.style.fill, paint, 0.0, mode),
                ConditionOp::Near => similar_paint(&run.style.fill, paint, *tolerance, mode),
                _ => false,
            },
            Self::StrokeColor { op, paint, tolerance } => match op {
                ConditionOp::Is => similar_paint(&run.style.stroke, paint, 0.0, mode),
                ConditionOp::IsNot => !similar_paint(&run.style.stroke, paint, 0.0, mode),
                ConditionOp::Near => similar_paint(&run.style.stroke, paint, *tolerance, mode),
                _ => false,
            },
            Self::StrokeWeight { op, target } => compare_num(shown_run_stroke_weight(t, run), *op, *target, NUM_EPS),
            Self::Font { op, family } => {
                if family.is_empty() {
                    return false;
                }
                let has = run.style.font_family.eq_ignore_ascii_case(family);
                match op {
                    ConditionOp::Is => has,
                    ConditionOp::IsNot => !has,
                    _ => false,
                }
            }
            Self::FontSize { op, target } => compare_num(run.style.size * text_point_scale(t), *op, *target, NUM_EPS),
            _ => true,
        }
    }

    /// Checks a style condition against the runs of `t`: all of them must meet a negated one (`negated`), and one of them
    /// any other. As in [`match_text_group`], an empty run counts only in empty text.
    fn matches_runs(&self, t: &TextObject, negated: bool, mode: ColorMode) -> bool {
        let empty_text = t.runs.iter().all(|r| r.text.is_empty());
        let mut runs = t.runs.iter().filter(|r| empty_text || !r.text.is_empty());
        if negated { !t.runs.is_empty() && runs.all(|r| self.matches_run(t, r, mode)) } else { runs.any(|r| self.matches_run(t, r, mode)) }
    }

    /// Checks the condition against the object. Text content is checked separately.
    fn matches_object(&self, n: &Node, mode: ColorMode, in_compound: bool) -> bool {
        match self {
            Self::Text { .. } => false,
            Self::FillColor { op, paint, tolerance } => match &n.kind {
                NodeKind::Text(t) => self.matches_runs(t, *op == ConditionOp::IsNot, mode),
                _ if supports_paint(n) => {
                    let actual = fill_of(n);
                    match op {
                        ConditionOp::Is => similar_paint(&actual, paint, 0.0, mode),
                        ConditionOp::IsNot => !similar_paint(&actual, paint, 0.0, mode),
                        ConditionOp::Near => similar_paint(&actual, paint, *tolerance, mode),
                        _ => false,
                    }
                }
                _ => false,
            },
            Self::StrokeColor { op, paint, tolerance } => match &n.kind {
                NodeKind::Text(t) => self.matches_runs(t, *op == ConditionOp::IsNot, mode),
                _ if supports_paint(n) => {
                    let (actual, _) = stroke_of(n);
                    match op {
                        ConditionOp::Is => similar_paint(&actual, paint, 0.0, mode),
                        ConditionOp::IsNot => !similar_paint(&actual, paint, 0.0, mode),
                        ConditionOp::Near => similar_paint(&actual, paint, *tolerance, mode),
                        _ => false,
                    }
                }
                _ => false,
            },
            Self::StrokeWeight { op, target } => match &n.kind {
                NodeKind::Text(t) => self.matches_runs(t, *op == ConditionOp::Ne, mode),
                _ if supports_paint(n) => {
                    let (paint, w) = stroke_of(n);
                    let actual = if paint.is_none() { 0.0 } else { w };
                    compare_num(actual, *op, *target, NUM_EPS)
                }
                _ => false,
            },
            Self::Opacity { op, target } => compare_num(f64::from(n.opacity) * 100.0, *op, *target, OPACITY_EPS),
            Self::Font { op, family } => {
                if family.is_empty() {
                    return false;
                }
                let NodeKind::Text(t) = &n.kind else { return false };
                self.matches_runs(t, *op == ConditionOp::IsNot, mode)
            }
            Self::FontSize { op, .. } => {
                let NodeKind::Text(t) = &n.kind else { return false };
                self.matches_runs(t, *op == ConditionOp::Ne, mode)
            }
            Self::Type { op, kind } => {
                let hit = kind.matches_node(n);
                match op {
                    ConditionOp::Is => hit,
                    ConditionOp::IsNot => !hit,
                    _ => false,
                }
            }
            Self::Path { op, filter } => {
                let hit = node_matches_path_filter(n, filter, in_compound);
                match op {
                    ConditionOp::Is => hit,
                    ConditionOp::IsNot => !hit,
                    _ => false,
                }
            }
            Self::Name { op, pattern } => {
                if pattern.is_empty() {
                    return false;
                }
                let hay = n.name.as_deref().unwrap_or("").to_lowercase();
                let needle = pattern.to_lowercase();
                match op {
                    ConditionOp::Contains => hay.contains(&needle),
                    ConditionOp::Equals => hay == needle,
                    _ => false,
                }
            }
        }
    }
}

/// Splits `0..count` into consecutive `AND`-linked ranges separated by [`LogicOp::Or`].
fn or_slices(count: usize, joiners: &[LogicOp]) -> Vec<Range<usize>> {
    if count == 0 {
        return Vec::new();
    }
    let mut slices = Vec::new();
    let mut start = 0;
    for (i, op) in joiners.iter().enumerate().take(count.saturating_sub(1)) {
        if *op == LogicOp::Or {
            slices.push(start..i + 1);
            start = i + 1;
        }
    }
    slices.push(start..count);
    slices
}

/// Evaluates `AND`-before-`OR` precedence by splitting on [`LogicOp::Or`] boundaries:
/// returns `true` iff any `OR`-separated slice has all of its conditions match.
pub fn eval_precedence(results: &[bool], joiners: &[LogicOp]) -> bool {
    or_slices(results.len(), joiners).into_iter().any(|r| results[r].iter().all(|&b| b))
}

/// What a query matched in a text object.
struct TextMatch {
    /// The runs that a style replacement changes, one entry for each run.
    run_mask: Vec<bool>,
    /// The bytes of the plain text that a text replacement changes, or `None` for the whole text.
    ranges: Option<Vec<(usize, usize)>>,
}

/// The bytes that each run of `t` has in its plain text.
fn run_spans(t: &TextObject) -> Vec<Range<usize>> {
    let mut start = 0;
    t.runs
        .iter()
        .map(|run| {
            let span = start..start + run.text.len();
            start = span.end;
            span
        })
        .collect()
}

/// The runs that hold a byte of `hit`, which is not empty. An empty run inside the hit holds none.
fn touched_runs(spans: &[Range<usize>], hit: (usize, usize)) -> impl Iterator<Item = usize> + '_ {
    let touched = spans.partition_point(|span| span.end <= hit.0)..spans.partition_point(|span| span.start < hit.1);
    touched.filter(|&run| !spans[run].is_empty())
}

/// The bytes of the runs in `mask`, with neighboring runs as one range.
fn masked_ranges(spans: &[Range<usize>], mask: &[bool]) -> Vec<(usize, usize)> {
    let mut ranges: Vec<(usize, usize)> = Vec::new();
    for (span, _) in spans.iter().zip(mask).filter(|(_, matched)| **matched) {
        match ranges.last_mut() {
            Some(last) if last.1 == span.start => last.1 = span.end,
            _ => ranges.push((span.start, span.end)),
        }
    }
    ranges
}

/// Keeps the first nonoverlapping hits within the allowed ranges for one condition.
fn keep_text_hits(found: &[(usize, usize)], allowed: Option<&[(usize, usize)]>, hits: &mut Vec<(usize, usize)>) {
    let mut end = 0;
    let mut allowed = allowed.map(|ranges| ranges.iter().peekable());
    for &(start, stop) in found {
        if start < end {
            continue;
        }
        if let Some(ranges) = &mut allowed {
            while ranges.peek().is_some_and(|range| range.1 <= start) {
                let _ = ranges.next();
            }
            if ranges.peek().is_none_or(|range| start < range.0 || range.1 < stop) {
                continue;
            }
        }
        hits.push((start, stop));
        end = stop;
    }
}

/// Matches runs and text hits in an `and` group that passed the object-level checks.
/// Style conditions must hold together on one run. Every run a text hit touches must meet them.
/// `group_hits` has the text hits of each condition.
fn match_text_group(t: &TextObject, group: &[CompiledCond], group_hits: &[Vec<(usize, usize)>], mode: ColorMode) -> Option<TextMatch> {
    let styles: Vec<&CompiledCond> = group.iter().filter(|cond| cond.is_per_run_style()).collect();
    let styled = !styles.is_empty();
    let spans = run_spans(t);
    // An empty run counts only in empty text, where it holds the style of what is typed next.
    let empty_text = spans.iter().all(Range::is_empty);
    let meets = |(run, span): (&TextRun, &Range<usize>)| {
        !styled || (empty_text || !span.is_empty()) && styles.iter().all(|cond| cond.matches_run(t, run, mode))
    };
    let mut run_mask: Vec<bool> = t.runs.iter().zip(&spans).map(meets).collect();
    if styled && !run_mask.contains(&true) {
        return None;
    }
    let allowed = styled.then(|| masked_ranges(&spans, &run_mask));
    let mut hits = Vec::new();
    let mut has_text = false;
    for (_, found) in group.iter().zip(group_hits).filter(|(cond, _)| matches!(cond, CompiledCond::Text { .. })) {
        has_text = true;
        let before = hits.len();
        keep_text_hits(found, allowed.as_deref(), &mut hits);
        if hits.len() == before {
            return None;
        }
    }
    let ranges = if has_text { Some(hits) } else { allowed };
    if has_text && styled {
        let mut hit_runs = vec![false; run_mask.len()];
        for hit in ranges.iter().flatten() {
            touched_runs(&spans, *hit).for_each(|run| hit_runs[run] = true);
        }
        run_mask = hit_runs;
    }
    Some(TextMatch { run_mask, ranges })
}

/// Joins what each matching `and` group of `slices` matched in `t`; `None` when no group matches. `hits` has the text hits
/// of each condition.
fn match_text(
    t: &TextObject,
    compiled: &[CompiledCond],
    hits: &[Vec<(usize, usize)>],
    slices: &[Range<usize>],
    mode: ColorMode,
) -> Option<TextMatch> {
    let mut groups = slices.iter().filter_map(|slice| match_text_group(t, &compiled[slice.clone()], &hits[slice.clone()], mode));
    let mut joined = groups.next()?;
    for group in groups {
        for (run, matched) in joined.run_mask.iter_mut().zip(group.run_mask) {
            *run |= matched;
        }
        joined.ranges = joined.ranges.zip(group.ranges).map(|(mut ranges, more)| {
            ranges.extend(more);
            ranges
        });
    }
    Some(joined)
}

/// Collects candidate node IDs for `query.scope`, skipping locked/hidden objects and descendants
/// of locked/hidden layers or groups (and locked artboards / locked ruler guides) unless
/// `query.include_locked_hidden` is true.
fn collect_candidates(s: &Session, query: &SearchQuery, cmd: &str) -> Result<Vec<NodeId>> {
    let st = s.doc()?;
    let doc = &st.doc;
    let iso = st.isolation;
    let guides_locked = s.menu.guides_locked;
    let locks = doc.locked_artboards();
    let symbols = doc.symbol_boxes();

    let artboard_rect = match query.scope {
        SearchScope::Artboard(idx) => {
            let ab = doc.artboards.get(idx).ok_or_else(|| bad(cmd, format!("no artboard at index {idx}")))?;
            Some(ab.rect)
        }
        SearchScope::Document | SearchScope::Selection => None,
    };

    let is_locked = |n: &Node, locks: &LockedArtboards<'_>| -> bool {
        n.locked || n.is_template() || (guides_locked && matches!(n.kind, NodeKind::Path { guide: true, .. })) || locks.holds_id(n.id)
    };

    let mut out = Vec::new();
    match query.scope {
        SearchScope::Selection => {
            struct SelWalk<'a, F> {
                sel: &'a HashSet<NodeId>,
                open: &'a HashSet<NodeId>,
                include_lh: bool,
                is_locked: F,
            }
            impl<F: Fn(&Node) -> bool> SelWalk<'_, F> {
                fn visit(&self, n: &Node, hidden_anc: bool, locked_anc: bool, under_sel: bool, out: &mut Vec<NodeId>) {
                    let hidden = hidden_anc || !n.visible;
                    let locked = locked_anc || (self.is_locked)(n);
                    if !self.include_lh && (hidden || locked) {
                        return;
                    }
                    let is_sel = under_sel || self.sel.contains(&n.id);
                    if is_sel && is_art_node(n) {
                        out.push(n.id);
                    }
                    if !matches!(n.kind, NodeKind::Compound { .. }) || self.open.contains(&n.id) {
                        for c in n.children().into_iter().flatten() {
                            self.visit(c, hidden, locked, is_sel, out);
                        }
                    }
                }
            }
            let sel: HashSet<NodeId> = match &query.roots {
                Some(roots) => roots.iter().copied().map(NodeId).collect(),
                None => st.selection.objects.iter().copied().collect(),
            };
            let open: HashSet<NodeId> = iso.and_then(|id| doc.ancestry(id)).into_iter().flatten().collect();
            let walker = SelWalk { sel: &sel, open: &open, include_lh: query.include_locked_hidden, is_locked: |n: &Node| is_locked(n, &locks) };
            for layer in &doc.layers {
                walker.visit(layer, false, false, false, &mut out);
            }
        }
        SearchScope::Document | SearchScope::Artboard(_) => {
            let in_scope = |n: &Node| match artboard_rect {
                Some(rect) => on_artboard(n, &symbols, rect),
                None => true,
            };
            if !query.include_locked_hidden {
                walk_selectable(doc, iso, |n| {
                    let locked_guide = guides_locked && matches!(n.kind, NodeKind::Path { guide: true, .. });
                    if is_art_node(n) && !locked_guide && in_scope(n) {
                        out.push(n.id);
                    }
                    !matches!(n.kind, NodeKind::Compound { .. })
                });
            } else {
                fn walk_all(n: &Node, in_scope: &impl Fn(&Node) -> bool, out: &mut Vec<NodeId>) {
                    if is_art_node(n) && in_scope(n) {
                        out.push(n.id);
                    }
                    if !matches!(n.kind, NodeKind::Compound { .. }) {
                        for c in n.children().into_iter().flatten() {
                            walk_all(c, in_scope, out);
                        }
                    }
                }
                for layer in &doc.layers {
                    walk_all(layer, &in_scope, &mut out);
                }
            }
        }
    }
    Ok(out)
}

/// Evaluates `query` against the active document and returns matching [`NodeId`]s in paint order.
pub fn evaluate_query(s: &Session, query: &SearchQuery) -> Result<Vec<NodeId>> {
    evaluate_query_for(s, query, "edit.search")
}

fn evaluate_query_for(s: &Session, query: &SearchQuery, cmd: &str) -> Result<Vec<NodeId>> {
    let mut ids = Vec::new();
    find_matches(s, query, cmd, |found| ids.push(found.id))?;
    Ok(ids)
}

/// Whether `node` can match an `and` group. It checks the conditions on the object first, and only then calls `scan` for each
/// Text condition and puts its hits in `hits`, which has one list for each condition of the group.
fn collect_group_hits(
    node: &Node,
    group: &[CompiledCond],
    has_text: bool,
    mode: ColorMode,
    in_compound: bool,
    hits: &mut [Vec<(usize, usize)>],
    mut scan: impl FnMut(&CompiledCond) -> Vec<(usize, usize)>,
) -> bool {
    let is_text = matches!(node.kind, NodeKind::Text(_));
    let passes_object_checks = group.iter().all(|cond| {
        matches!(cond, CompiledCond::Text { .. }) || (is_text && has_text && cond.is_per_run_style()) || cond.matches_object(node, mode, in_compound)
    });
    if !passes_object_checks {
        return false;
    }
    for (cond, found) in group.iter().zip(hits) {
        if matches!(cond, CompiledCond::Text { .. }) {
            *found = scan(cond);
            if found.is_empty() {
                return false;
            }
        }
    }
    true
}

/// Calls `found` in paint order for each matching object, including the matched runs and ranges for text.
/// An error can end the search before all matches reach `found`.
fn find_matches(s: &Session, query: &SearchQuery, cmd: &str, mut found: impl FnMut(NodeMatchInfo)) -> Result<()> {
    query.validate(cmd)?;
    let regex_time = Rc::new(Cell::new(REGEX_TIME));
    let compiled: Vec<CompiledCond> = query.conditions.iter().map(|c| compile_condition(c, &regex_time, cmd)).collect::<Result<Vec<_>>>()?;
    let candidates = collect_candidates(s, query, cmd)?;
    let st = s.doc()?;
    let mode = st.doc.color_mode;
    let groups: Vec<_> = or_slices(compiled.len(), &query.joiners)
        .into_iter()
        .map(|slice| {
            let has_text = compiled[slice.clone()].iter().any(|cond| matches!(cond, CompiledCond::Text { .. }));
            (slice, has_text)
        })
        .collect();
    let mut slices = Vec::with_capacity(groups.len());
    let mut hits = Vec::with_capacity(compiled.len());
    for id in candidates {
        let Some(node) = st.doc.node(id) else { continue };
        let in_compound = st
            .doc
            .ancestry(id)
            .into_iter()
            .flatten()
            .any(|aid| aid != id && st.doc.node(aid).is_some_and(|a| matches!(a.kind, NodeKind::Compound { .. })));
        let text = match &node.kind {
            NodeKind::Text(t) => Some(t),
            _ => None,
        };
        slices.clear();
        hits.clear();
        hits.resize_with(compiled.len(), Vec::new);
        for (slice, has_text) in &groups {
            let scan = |cond: &CompiledCond| text.map_or_else(Vec::new, |t| text_hit_ranges(t, cond));
            if collect_group_hits(node, &compiled[slice.clone()], *has_text, mode, in_compound, &mut hits[slice.clone()], scan) {
                slices.push(slice.clone());
            }
        }
        check_regex_time(&regex_time, cmd)?;
        if slices.is_empty() {
            continue;
        }
        let Some(t) = text else {
            found(NodeMatchInfo { id, run_mask: Vec::new(), text_ranges: None });
            continue;
        };
        if let Some(TextMatch { run_mask, ranges }) = match_text(t, &compiled, &hits, &slices, mode) {
            found(NodeMatchInfo { id, run_mask, text_ranges: ranges });
        }
    }
    Ok(())
}

fn merge_ranges(mut ranges: Vec<(usize, usize)>) -> Vec<(usize, usize)> {
    if ranges.len() <= 1 {
        return ranges;
    }
    ranges.sort_by_key(|&(a, b)| (a, b));
    let mut merged: Vec<(usize, usize)> = Vec::with_capacity(ranges.len());
    for (a, b) in ranges {
        if let Some(last) = merged.last_mut()
            && a < last.1
        {
            last.1 = last.1.max(b);
            continue;
        }
        merged.push((a, b));
    }
    merged
}

/// Checks whether no single run of the text holds all of the bytes `a..b`.
fn spans_runs(t: &TextObject, a: usize, b: usize) -> bool {
    let mut end = 0;
    !t.runs.iter().any(|run| {
        let start = end;
        end += run.text.len();
        start <= a && b <= end
    })
}

fn replace_text_node(t: &mut TextObject, rep: &str, text_ranges: Option<Vec<(usize, usize)>>, styles: &TypeStyles) -> bool {
    let plain = t.plain_text();
    // Empty text has no run that holds a range.
    let Some(ranges) = text_ranges.filter(|_| !plain.is_empty()) else {
        if plain == rep {
            return false;
        }
        vectorcraft_text::edit::replace_plain(t, 0, plain.len(), rep, styles);
        if t.plain_text() == plain {
            return false;
        }
        refresh_bounds(t);
        return true;
    };
    let hits: Vec<(usize, usize)> = merge_ranges(ranges).into_iter().filter(|(a, b)| plain.get(*a..*b) != Some(rep)).collect();
    if hits.is_empty() {
        return false;
    }
    let spans = hits.iter().any(|&(a, b)| spans_runs(t, a, b));
    let joins = hits.iter().any(|&(a, b)| plain.get(a..b).is_some_and(|s| s.contains('\n')));
    if (spans || joins) && !rep.contains('\n') {
        let edits: Vec<_> = hits.into_iter().map(|(a, b)| (a, b, rep)).collect();
        vectorcraft_text::edit::replace_plain_each(t, &edits, styles);
    } else {
        // Last match first: a paragraph after a break put in then takes the attributes of the one before it, not of the
        // first one, wherever the runs end. An edit can restyle the text before it, so the runs are read for each.
        for (a, b) in hits.into_iter().rev() {
            if spans || spans_runs(t, a, b) {
                vectorcraft_text::edit::replace_plain(t, a, b, rep, styles);
            } else {
                replace_match(t, a, b, rep, styles);
            }
        }
    }
    if t.plain_text() == plain {
        return false;
    }
    refresh_bounds(t);
    true
}

/// Applies `replace` to all matches of `query` in a single undo step (`"Search & Replace"`).
pub fn execute_search_replace(s: &mut Session, query: &SearchQuery, replace: &ReplaceAction) -> Result<SearchReplaceResult> {
    execute_search_replace_for(s, query, replace, "edit.findReplace")
}

enum NodeReplaceOutcome {
    Updated,
    Unchanged,
    Skipped,
}

fn replace_paint_on_node(n: &mut Node, paint: Paint, is_fill: bool, run_mask: Option<&[bool]>) -> NodeReplaceOutcome {
    if !supports_paint(n) {
        return NodeReplaceOutcome::Skipped;
    }
    match &mut n.kind {
        NodeKind::Text(t) => {
            let mut changed = false;
            let mut stroke_grown = false;
            for (ri, r) in t.runs.iter_mut().enumerate() {
                if run_mask.is_some_and(|m| !m.get(ri).copied().unwrap_or(false)) {
                    continue;
                }
                if is_fill {
                    if r.style.fill != paint {
                        r.style.fill = paint.clone();
                        changed = true;
                    }
                } else if r.style.stroke != paint {
                    let was_none = r.style.stroke.is_none();
                    r.style.stroke = paint.clone();
                    if was_none && !paint.is_none() {
                        let before_w = r.style.stroke_width;
                        run_stroke_weight(&mut r.style);
                        stroke_grown |= (r.style.stroke_width - before_w).abs() > NUM_EPS;
                    }
                    changed = true;
                }
            }
            if changed {
                vectorcraft_text::edit::normalize(&mut t.runs);
                if stroke_grown {
                    refresh_bounds(t);
                }
                NodeReplaceOutcome::Updated
            } else {
                NodeReplaceOutcome::Unchanged
            }
        }
        _ => {
            let current = if is_fill { n.appearance.fill_paint() } else { n.appearance.stroke_paint() };
            if current == paint {
                return NodeReplaceOutcome::Unchanged;
            }
            if is_fill {
                n.appearance.set_fill(paint);
            } else {
                set_object_stroke(&mut n.appearance, paint);
            }
            NodeReplaceOutcome::Updated
        }
    }
}

/// Sets the stroke of an object as `paint.setStroke` does: a stroke without paint has no weight, and painting it again
/// gives it the default one.
fn set_object_stroke(appearance: &mut Appearance, paint: Paint) {
    let cleared = paint.is_none();
    restore_unpainted_stroke(appearance, None, &paint);
    appearance.set_stroke(paint);
    if cleared && let Some(stroke) = appearance.stroke_mut() {
        stroke.width = 0.0;
    }
}

fn replace_stroke_weight_on_node(n: &mut Node, w: f64, run_mask: Option<&[bool]>, cmd: &str) -> Result<NodeReplaceOutcome> {
    if !supports_paint(n) {
        return Ok(NodeReplaceOutcome::Skipped);
    }
    match &mut n.kind {
        NodeKind::Text(t) => {
            let any_target =
                t.runs.iter().enumerate().any(|(ri, r)| !r.style.stroke.is_none() && run_mask.is_none_or(|m| m.get(ri).copied().unwrap_or(false)));
            if !any_target {
                return Ok(NodeReplaceOutcome::Skipped);
            }
            let local = local_stroke_width(t, w, cmd)?;
            let mut changed = false;
            for (ri, r) in t.runs.iter_mut().enumerate() {
                if run_mask.is_some_and(|m| !m.get(ri).copied().unwrap_or(false)) || r.style.stroke.is_none() {
                    continue;
                }
                if (r.style.stroke_width - local).abs() > NUM_EPS {
                    r.style.stroke_width = local;
                    changed = true;
                }
            }
            if changed {
                vectorcraft_text::edit::normalize(&mut t.runs);
                refresh_bounds(t);
                Ok(NodeReplaceOutcome::Updated)
            } else {
                Ok(NodeReplaceOutcome::Unchanged)
            }
        }
        _ => {
            if let Some(stroke) = n.appearance.stroke_mut().filter(|s| !s.paint.is_none()) {
                if (stroke.width - w).abs() > NUM_EPS {
                    stroke.width = w;
                    Ok(NodeReplaceOutcome::Updated)
                } else {
                    Ok(NodeReplaceOutcome::Unchanged)
                }
            } else {
                Ok(NodeReplaceOutcome::Skipped)
            }
        }
    }
}

struct NodeMatchInfo {
    id: NodeId,
    run_mask: Vec<bool>,
    text_ranges: Option<Vec<(usize, usize)>>,
}

/// Applies `replace` to `n`. `paint` is what a color or swatch replacement writes ([`replacement_paint`]).
fn apply_replace_to_node(
    n: &mut Node,
    replace: &ReplaceAction,
    paint: &Paint,
    info: &NodeMatchInfo,
    styles: &TypeStyles,
    cmd: &str,
) -> Result<NodeReplaceOutcome> {
    let run_mask = (!info.run_mask.is_empty()).then_some(info.run_mask.as_slice());
    match replace {
        ReplaceAction::None => Ok(NodeReplaceOutcome::Unchanged),
        ReplaceAction::Text(rep) => match &mut n.kind {
            NodeKind::Text(t) => {
                if replace_text_node(t, rep, info.text_ranges.clone(), styles) {
                    Ok(NodeReplaceOutcome::Updated)
                } else {
                    Ok(NodeReplaceOutcome::Unchanged)
                }
            }
            _ => Ok(NodeReplaceOutcome::Skipped),
        },
        ReplaceAction::FillColor(_) | ReplaceAction::FillSwatch { .. } => Ok(replace_paint_on_node(n, paint.clone(), true, run_mask)),
        ReplaceAction::StrokeColor(_) | ReplaceAction::StrokeSwatch { .. } => Ok(replace_paint_on_node(n, paint.clone(), false, run_mask)),
        ReplaceAction::StrokeWeight(w) => replace_stroke_weight_on_node(n, *w, run_mask, cmd),
        ReplaceAction::Opacity(pct) => {
            let target = (pct / 100.0) as f32;
            if (n.opacity - target).abs() > 1e-6 {
                n.opacity = target;
                Ok(NodeReplaceOutcome::Updated)
            } else {
                Ok(NodeReplaceOutcome::Unchanged)
            }
        }
        ReplaceAction::Font(family) => {
            let family = family.trim();
            let NodeKind::Text(t) = &mut n.kind else { return Ok(NodeReplaceOutcome::Skipped) };
            let mut changed = false;
            for (ri, r) in t.runs.iter_mut().enumerate() {
                if run_mask.is_some_and(|m| !m.get(ri).copied().unwrap_or(false)) {
                    continue;
                }
                if !r.style.font_family.eq_ignore_ascii_case(family) {
                    change_font(&mut r.style, Some(family), None);
                    changed = true;
                }
            }
            if changed {
                vectorcraft_text::edit::normalize(&mut t.runs);
                refresh_bounds(t);
                Ok(NodeReplaceOutcome::Updated)
            } else {
                Ok(NodeReplaceOutcome::Unchanged)
            }
        }
        ReplaceAction::FontSize(sz) => {
            let NodeKind::Text(t) = &mut n.kind else { return Ok(NodeReplaceOutcome::Skipped) };
            let any_target = t.runs.iter().enumerate().any(|(ri, _)| run_mask.is_none_or(|m| m.get(ri).copied().unwrap_or(false)));
            if !any_target {
                return Ok(NodeReplaceOutcome::Unchanged);
            }
            let local = local_type_value(t, *sz, TYPE_SIZES, false, cmd)?;
            let mut changed = false;
            for (ri, r) in t.runs.iter_mut().enumerate() {
                if run_mask.is_some_and(|m| !m.get(ri).copied().unwrap_or(false)) {
                    continue;
                }
                if (r.style.size - local).abs() > NUM_EPS {
                    r.style.size = local;
                    changed = true;
                }
            }
            if changed {
                vectorcraft_text::edit::normalize(&mut t.runs);
                refresh_bounds(t);
                Ok(NodeReplaceOutcome::Updated)
            } else {
                Ok(NodeReplaceOutcome::Unchanged)
            }
        }
        ReplaceAction::Name(name) => {
            let next = (!name.is_empty()).then(|| name.clone());
            if n.name != next {
                n.name = next;
                Ok(NodeReplaceOutcome::Updated)
            } else {
                Ok(NodeReplaceOutcome::Unchanged)
            }
        }
        ReplaceAction::Shape(_) => Ok(NodeReplaceOutcome::Skipped),
    }
}

fn fit_transform(from: craft_geom::Rect, to: craft_geom::Rect) -> Option<craft_geom::Affine> {
    let (sw, sh) = (from.width(), from.height());
    let (tw, th) = (to.width(), to.height());
    if !sw.is_finite() || !sh.is_finite() || !tw.is_finite() || !th.is_finite() {
        return None;
    }
    // A line has one zero dimension. Whether it is the template or the target, the copy scales by
    // the other dimension alone, and without a nonzero dimension in both there is no scale.
    let ratio = |from: f64, to: f64| (from > NUM_EPS && to > NUM_EPS).then_some(to / from);
    let s = match (ratio(sw, tw), ratio(sh, th)) {
        (Some(x), Some(y)) => x.min(y),
        (x, y) => x.or(y)?,
    };
    if !s.is_finite() || s <= NUM_EPS {
        return None;
    }
    let fc = from.center();
    let tc = to.center();
    Some(craft_geom::Affine::translate((tc.x, tc.y)) * craft_geom::Affine::scale(s) * craft_geom::Affine::translate((-fc.x, -fc.y)))
}

fn exceeds_shape_replacement_limit(objects_per_copy: usize, targets: usize) -> bool {
    objects_per_copy.saturating_mul(targets) > MAX_SHAPE_REPLACEMENT_OBJECTS
}

/// Points a copied tree's id references at the copies: an Objects on Path record names its path
/// and members by id, and fitted text names the path it follows. References to objects outside
/// the copied tree keep their ids.
fn remap_copied_refs(node: &mut Node, renamed: &HashMap<NodeId, NodeId>) {
    if let Some(bounds) = node.extras_if_any().and_then(|e| e.clip_paint_bounds.as_deref()) {
        let mut copied = bounds.clone();
        copied.rename(renamed);
        node.extras_mut().clip_paint_bounds = Some(Box::new(copied));
    }
    if let Some(on_path) = node.extras_if_any().and_then(|e| e.objects_on_path.as_mut()) {
        on_path.rename(renamed);
    }
    if let Some(connector) = node.extras_if_any().and_then(|e| e.connector.as_mut()) {
        for binding in [&mut connector.start, &mut connector.end].into_iter().flatten() {
            if let Some(id) = renamed.get(&binding.object) {
                binding.object = *id;
            }
        }
    }
    if let Some(made) = node.trace_made() {
        let mut ids = Vec::new();
        for range in made.to_json().as_array().into_iter().flatten() {
            if let Some(pair) = range.as_array()
                && let [first, last] = pair.as_slice()
                && let (Some(first), Some(last)) = (first.as_u64(), last.as_u64())
            {
                for raw in first..=last {
                    let id = NodeId(raw);
                    ids.push(renamed.get(&id).copied().unwrap_or(id));
                }
            }
        }
        node.set_trace_made(&TraceMade::of(ids));
    }
    if let NodeKind::Text(t) = &mut node.kind
        && let Some(fitted) = &mut t.fitted
        && let Some(new_path) = renamed.get(&fitted.path)
    {
        fitted.path = *new_path;
    }
    if let Some(children) = node.children_mut() {
        for child in children {
            remap_copied_refs(std::sync::Arc::make_mut(child), renamed);
        }
    }
    if let Some(mask) = node.extras_if_any().and_then(|e| e.mask.as_deref_mut()) {
        remap_copied_refs(std::sync::Arc::make_mut(&mut mask.art), renamed);
    }
}

fn is_graph_art(node: &Node) -> bool {
    let extras = node.extras();
    extras.graph.is_some() || extras.graph_design_art || extras.graph_axes
}

fn has_protected_descendant(node: &Node, locks: &LockedArtboards<'_>, guides_locked: bool) -> bool {
    node.children().into_iter().flatten().any(|child| {
        !child.visible
            || child.locked
            || child.is_template()
            || is_graph_art(child)
            || (guides_locked && matches!(child.kind, NodeKind::Path { guide: true, .. }))
            || locks.holds_id(child.id)
            || has_protected_descendant(child, locks, guides_locked)
    })
}

fn is_clipping_target(doc: &Document, id: NodeId) -> bool {
    let Some(node) = doc.node(id) else { return false };
    node.is_clipping_path()
        || doc.ancestry(id).into_iter().flatten().any(|ancestor| ancestor != id && doc.node(ancestor).is_some_and(|parent| parent.clips_by(node)))
}

/// The art of the opacity masks that more than one object of `doc` holds, as the pieces of a cut path do, and the art
/// that has an id in common with the art of another mask, as that of a piece has once the piece moves alone.
fn shared_mask_art(doc: &Document) -> HashSet<*const Node> {
    let (mut walked, mut held, mut shared) = (HashSet::new(), HashSet::new(), HashSet::new());
    // The mask art that each id was found in first.
    let mut first_art = HashMap::new();
    for art in doc.art_roots() {
        vectorcraft_doc::swatches::walk_with_masks_once(art, &mut walked, &mut |n| {
            let Some(mask) = n.extras().mask.as_deref() else { return };
            let art = std::sync::Arc::as_ptr(&mask.art);
            if !held.insert(art) {
                shared.insert(art);
                return;
            }
            mask.art.walk(&mut |n| {
                let first = *first_art.entry(n.id).or_insert(art);
                if first != art {
                    shared.extend([first, art]);
                }
            });
        });
    }
    shared
}

/// Gives `replacement`, a copy of `source`, the ids of `target` where the two trees have the same shape. The matches that
/// a blend stores name its keys by id, so each blend's matches follow. Mask art in `shared_masks` keeps its ids for the
/// other objects that hold it.
fn reuse_replacement_ids(
    source: &Node,
    replacement: &mut Node,
    target: &Node,
    shared_masks: &HashSet<*const Node>,
    copied_ids: &mut HashMap<NodeId, NodeId>,
    source_ids: &mut HashMap<NodeId, NodeId>,
) {
    replacement.remap_blend_child_ids(|replacement| reuse_ids_in(source, replacement, target, shared_masks, copied_ids, source_ids));
}

fn reuse_ids_in(
    source: &Node,
    replacement: &mut Node,
    target: &Node,
    shared_masks: &HashSet<*const Node>,
    copied_ids: &mut HashMap<NodeId, NodeId>,
    source_ids: &mut HashMap<NodeId, NodeId>,
) {
    copied_ids.insert(replacement.id, target.id);
    source_ids.insert(source.id, target.id);
    replacement.id = target.id;
    if std::mem::discriminant(&source.kind) != std::mem::discriminant(&target.kind) {
        return;
    }
    if let (Some(source_children), Some(replacement_children), Some(target_children)) =
        (source.children(), replacement.children_mut(), target.children())
        && source_children.len() == replacement_children.len()
        && source_children.len() == target_children.len()
    {
        for ((source, replacement), target) in source_children.iter().zip(replacement_children).zip(target_children) {
            reuse_replacement_ids(source, std::sync::Arc::make_mut(replacement), target, shared_masks, copied_ids, source_ids);
        }
    }
    if let (Some(source_mask), Some(replacement_mask), Some(target_mask)) =
        (source.extras().mask.as_deref(), replacement.extras_if_any().and_then(|extras| extras.mask.as_deref_mut()), target.extras().mask.as_deref())
        && !shared_masks.contains(&std::sync::Arc::as_ptr(&target_mask.art))
    {
        let replacement_art = std::sync::Arc::make_mut(&mut replacement_mask.art);
        reuse_replacement_ids(&source_mask.art, replacement_art, &target_mask.art, shared_masks, copied_ids, source_ids);
    }
}

fn restore_fitted_links(source: &Node, replacement: &mut Node, source_ids: &HashMap<NodeId, NodeId>) {
    if let (NodeKind::Text(source_text), NodeKind::Text(replacement_text)) = (&source.kind, &mut replacement.kind) {
        replacement_text.fitted = source_text.fitted.clone().and_then(|mut fitted| {
            let id = source_ids.get(&fitted.path)?;
            fitted.path = *id;
            Some(fitted)
        });
    }
}

fn can_replace_shape(doc: &Document, id: NodeId, ancestry: &[NodeId], is_plain_path_template: bool, guides_locked: bool) -> bool {
    let in_compound = ancestry
        .iter()
        .filter(|&&ancestor| ancestor != id)
        .any(|&ancestor| doc.node(ancestor).is_some_and(|node| matches!(node.kind, NodeKind::Compound { .. })));
    if in_compound && !is_plain_path_template {
        return false;
    }
    !is_clipping_target(doc, id)
        && !ancestry.iter().any(|&ancestor| doc.node(ancestor).is_some_and(is_graph_art))
        && !doc.node(id).is_some_and(|n| has_protected_descendant(n, &doc.locked_artboards(), guides_locked))
}

/// Puts `replacement`, a copy of `template` with new ids, in the place of object `id` under the ids of that object's art.
/// Its symbol sets take the Symbol Set Densities of the template's, `densities`. `shared_masks` is [`shared_mask_art`].
/// Returns whether anything changed.
fn put_replacement(
    d: &mut Document,
    id: NodeId,
    template: &Node,
    replacement: Node,
    densities: &BTreeMap<NodeId, Value>,
    shared_masks: &HashSet<*const Node>,
) -> bool {
    // The copy has its densities under its new ids, and not all of them stay in use.
    d.carry_set_densities(template, &replacement, &BTreeMap::new());
    let Some(target) = d.node(id) else { return false };
    let apart = (!shared_masks.is_empty()).then(|| in_place_of(target, template, replacement.clone(), shared_masks));
    let replacement = in_place_of(target, template, replacement, &HashSet::new());
    // An identical replacement changes nothing: leave the object and the undo history alone instead of counting an update.
    if *target == replacement && d.carried_set_densities(template, &replacement, densities) {
        return false;
    }
    // Any other one leaves the ids and the densities of shared mask art to the other objects that hold it.
    let replacement = apart.unwrap_or(replacement);
    d.carry_set_densities(template, &replacement, densities);
    if d.node(id) != Some(&replacement)
        && let Some(target) = d.node_mut(id)
    {
        *target = replacement;
    }
    true
}

/// `replacement`, a copy of `template` with new ids, as it takes the place of `target`: under the ids of its art
/// ([`reuse_replacement_ids`]), visible and locked as it is.
fn in_place_of(target: &Node, template: &Node, mut replacement: Node, shared_masks: &HashSet<*const Node>) -> Node {
    let mut copied_ids = HashMap::new();
    let mut source_ids = HashMap::new();
    reuse_replacement_ids(template, &mut replacement, target, shared_masks, &mut copied_ids, &mut source_ids);
    replacement.visible = target.visible;
    replacement.locked = target.locked;
    replacement.set_clipping_path(target.is_clipping_path());
    remap_copied_refs(&mut replacement, &copied_ids);
    if matches!(template.kind, NodeKind::Text(_)) {
        restore_fitted_links(template, &mut replacement, &source_ids);
    }
    replacement
}

fn execute_replace_with_shape(s: &mut Session, matches: &[NodeMatchInfo], template_id: u64, cmd: &str) -> Result<SearchReplaceResult> {
    let doc = &s.doc()?.doc;
    let template = doc.node(NodeId(template_id)).ok_or_else(|| bad(cmd, format!("template object {template_id} not found")))?;
    if !is_art_node(template) {
        return Err(bad(cmd, "template object must be an art object"));
    }
    let template_bounds = template.geometric_bounds_with(&doc.symbol_boxes()).ok_or_else(|| bad(cmd, "template object has no bounds"))?;
    let matched = matches.len();
    if matched == 0 {
        return Ok(SearchReplaceResult::default());
    }
    let template = template.clone();
    let is_plain_path_template = matches!(template.kind, NodeKind::Path { guide: false, .. });

    if exceeds_shape_replacement_limit(template.count_with_masks(), matched) {
        return Err(bad(cmd, format!("the replacements would hold more than {MAX_SHAPE_REPLACEMENT_OBJECTS} objects")));
    }
    let mut updated = 0usize;
    let mut skipped = 0usize;
    let guides_locked = s.menu.guides_locked;
    super::overprint::edit_counted(s, "Search & Replace", |d: &mut Document| {
        let template_ancestry = d.ancestry(NodeId(template_id)).unwrap_or_default();
        let ancestries: HashMap<NodeId, Vec<NodeId>> = matches.iter().map(|info| (info.id, d.ancestry(info.id).unwrap_or_default())).collect();
        let mut ordered_matches: Vec<&NodeMatchInfo> = matches.iter().collect();
        ordered_matches.sort_by_key(|info| ancestries.get(&info.id).map_or(0, Vec::len));
        let mut replaced_ancestors = HashSet::new();
        let densities = d.set_densities_of(std::slice::from_ref(&template));
        let shared_masks = shared_mask_art(d);
        for info in ordered_matches {
            if info.id.0 == template_id {
                continue;
            }
            let target_ancestry = ancestries.get(&info.id).map_or(&[][..], Vec::as_slice);
            if target_ancestry.iter().any(|id| replaced_ancestors.contains(id))
                || target_ancestry.contains(&NodeId(template_id))
                || template_ancestry.contains(&info.id)
                || !can_replace_shape(d, info.id, target_ancestry, is_plain_path_template, guides_locked)
            {
                skipped += 1;
                continue;
            }
            let symbols = d.symbol_boxes();
            let Some(target_bounds) = d.node(info.id).and_then(|n| n.geometric_bounds_with(&symbols)) else {
                skipped += 1;
                continue;
            };
            let Some(xf) = fit_transform(template_bounds, target_bounds) else {
                skipped += 1;
                continue;
            };
            let mut replacement = d.reid_with_connectors(&template);
            let mut masks = TransformedMasks::default();
            transform_node(&mut replacement, xf, Scaling::default(), true, &mut masks);
            replaced_ancestors.insert(info.id);
            updated += usize::from(put_replacement(d, info.id, &template, replacement, &densities, &shared_masks));
        }
        // An Intertwine group does not hold every kind of object.
        let replaced: Vec<NodeId> = replaced_ancestors.into_iter().collect();
        super::intertwine::check_placed(d, &replaced, cmd)?;
        Ok(updated)
    })?;
    Ok(SearchReplaceResult { matched, updated, skipped })
}

/// The paint that a color or swatch replacement writes: a color given in RGB takes the document's color model, as
/// `paint.setFill` stores it, and a swatch keeps its own. None for any other replacement.
fn replacement_paint(s: &Session, replace: &ReplaceAction, cmd: &str) -> Result<Paint> {
    match replace {
        ReplaceAction::FillColor(Some(color)) | ReplaceAction::StrokeColor(Some(color)) => Ok(Paint::solid(super::newart::stored_color(s, *color))),
        ReplaceAction::FillSwatch { swatch, tint } | ReplaceAction::StrokeSwatch { swatch, tint } => {
            super::paint::swatch_solid(&s.doc()?.doc, swatch, tint.map(|t| (t / 100.0) as f32))
                .map_err(|e| bad(cmd, format!("replacement swatch: {e}")))
        }
        _ => Ok(Paint::None),
    }
}

fn execute_search_replace_for(s: &mut Session, query: &SearchQuery, replace: &ReplaceAction, cmd: &str) -> Result<SearchReplaceResult> {
    replace.validate(cmd)?;
    let mut matches = Vec::new();
    find_matches(s, query, cmd, |found| matches.push(found))?;
    let matched = matches.len();
    if replace.is_none() {
        return Ok(SearchReplaceResult { matched, updated: 0, skipped: 0 });
    }

    if let ReplaceAction::Shape(template_id) = *replace {
        return execute_replace_with_shape(s, &matches, template_id, cmd);
    }

    let paint = replacement_paint(s, replace, cmd)?;
    if matched == 0 {
        return Ok(SearchReplaceResult::default());
    }

    let ids: Vec<NodeId> = matches.iter().map(|m| m.id).collect();
    let mut updated = 0usize;
    let mut skipped = 0usize;

    super::overprint::edit_counted(s, "Search & Replace", |d: &mut Document| {
        let styles = TypeStyles::of(d);
        keeping_series_paint(d, &ids, |d| {
            for info in &matches {
                let Some(n) = d.node_mut(info.id) else { continue };
                match apply_replace_to_node(n, replace, &paint, info, &styles, cmd)? {
                    NodeReplaceOutcome::Updated => updated += 1,
                    NodeReplaceOutcome::Skipped => skipped += 1,
                    NodeReplaceOutcome::Unchanged => {}
                }
            }
            Ok(updated)
        })
    })?;

    Ok(SearchReplaceResult { matched, updated, skipped })
}

fn parse_query_param(p: &Value, cmd: &str) -> Result<SearchQuery> {
    let raw = p.get("query").cloned().unwrap_or_else(|| {
        // Without `query`, its keys stand beside the `index` of `edit.searchSelect`.
        let mut keys = p.clone();
        if let Some(keys) = keys.as_object_mut() {
            keys.remove("index");
        }
        keys
    });
    let query: SearchQuery = serde_json::from_value(raw).map_err(|e| bad(cmd, format!("invalid `query`: {e}")))?;
    query.validate(cmd)?;
    Ok(query)
}

fn cmd_search(s: &mut Session, p: &Value) -> Result<Value> {
    const C: &str = "edit.search";
    let query = parse_query_param(p, C)?;
    let ids = evaluate_query_for(s, &query, C)?;
    Ok(json!({
        "matched": ids.len(),
        "ids": ids.iter().map(|id| id.0).collect::<Vec<_>>(),
    }))
}

/// The objects of `ids`, the matches of `query`, that can be selected: a search with `includeLockedHidden` also matches
/// art that is locked or hidden.
fn selectable_matches(s: &Session, query: &SearchQuery, ids: &[NodeId], cmd: &str) -> Result<HashSet<NodeId>> {
    if !query.include_locked_hidden {
        return Ok(ids.iter().copied().collect());
    }
    let open = SearchQuery { include_locked_hidden: false, ..query.clone() };
    Ok(collect_candidates(s, &open, cmd)?.into_iter().collect())
}

fn cmd_search_select(s: &mut Session, p: &Value) -> Result<Value> {
    const C: &str = "edit.searchSelect";
    let query = parse_query_param(p, C)?;
    let ids = evaluate_query_for(s, &query, C)?;
    let matched = ids.len();
    let index = match p.get("index") {
        None | Some(Value::Null) => None,
        Some(v) => Some(v.as_u64().ok_or_else(|| bad(C, "`index` must be a non-negative integer"))?),
    };
    if matched == 0 {
        if index.is_none() {
            select_whole(s, [])?;
        }
        return Ok(json!({ "matched": 0, "ids": [], "selectedIds": [], "selectedId": Value::Null }));
    }
    let selectable = selectable_matches(s, &query, &ids, C)?;
    if let Some(i) = index {
        let target = ids[(i % matched as u64) as usize];
        select_whole(s, selectable.contains(&target).then_some(target))?;
        // Selection protection drops art on a locked artboard, so report the target only if it stayed selected.
        let selected = s.doc()?.selection.objects.contains(&target);
        let selected_id = selected.then_some(target.0);
        let bounds = if selected {
            let st = s.doc()?;
            let symbols = st.doc.symbol_boxes();
            st.doc.node(target).and_then(|n| n.geometric_bounds_with(&symbols)).map(|r| json!([r.x0, r.y0, r.x1, r.y1]))
        } else {
            None
        };
        Ok(json!({
            "matched": matched,
            "ids": ids.iter().map(|id| id.0).collect::<Vec<_>>(),
            "selectedIds": selected.then_some(target.0).into_iter().collect::<Vec<_>>(),
            "selectedId": selected_id,
            "bounds": bounds,
        }))
    } else {
        select_whole(s, ids.iter().copied().filter(|id| selectable.contains(id)))?;
        let selected_ids: Vec<u64> = s.doc()?.selection.objects.iter().map(|id| id.0).collect();
        Ok(json!({
            "matched": matched,
            "ids": ids.iter().map(|id| id.0).collect::<Vec<_>>(),
            "selectedIds": selected_ids,
        }))
    }
}

/// Handles structured `{ query, replace? }` calls sent through `edit.findReplace`.
pub(crate) fn run_structured_find_replace(s: &mut Session, p: &Value) -> Result<Value> {
    const C: &str = "edit.findReplace";
    if let Some(obj) = p.as_object() {
        for &legacy in LEGACY_FIND_REPLACE_KEYS {
            if obj.contains_key(legacy) {
                return Err(bad(C, format!("cannot combine `query` with legacy parameter `{legacy}`")));
            }
        }
    }
    let query = parse_query_param(p, C)?;
    let replace = match p.get("replace") {
        None | Some(Value::Null) => ReplaceAction::None,
        Some(v) => serde_json::from_value::<ReplaceAction>(v.clone()).map_err(|e| bad(C, format!("invalid `replace`: {e}")))?,
    };
    replace.validate(C)?;
    let res = execute_search_replace_for(s, &query, &replace, C)?;
    Ok(json!({
        "matched": res.matched,
        "updated": res.updated,
        "skipped": res.skipped,
    }))
}

#[cfg(test)]
mod tests {
    use serde_json::json;
    use vectorcraft_doc::{ClipPaintBounds, ParaStyle};

    use super::*;

    fn setup_doc() -> (Session, NodeId, NodeId, NodeId, NodeId) {
        let mut s = Session::new();
        s.execute("file.new", &json!({"width": 400, "height": 300})).unwrap();

        // Red rect with 3pt black stroke, opacity 100%, name "Hero Rect"
        let r1 = NodeId(s.execute("shape.rectangle", &json!({"x": 10, "y": 10, "width": 80, "height": 40})).unwrap()["id"].as_u64().unwrap());
        s.execute("paint.setFill", &json!({"ids": [r1.0], "color": "#e53935"})).unwrap();
        s.execute("paint.setStroke", &json!({"ids": [r1.0], "color": "#000000"})).unwrap();
        s.execute("stroke.set", &json!({"ids": [r1.0], "weight": 3.0})).unwrap();
        s.execute("object.setProps", &json!({"ids": [r1.0], "name": "Hero Rect"})).unwrap();

        // Near-red rect with 1pt black stroke, opacity 40%, name "Subtle Box"
        let r2 = NodeId(s.execute("shape.rectangle", &json!({"x": 120, "y": 10, "width": 80, "height": 40})).unwrap()["id"].as_u64().unwrap());
        s.execute("paint.setFill", &json!({"ids": [r2.0], "color": "#e8403c"})).unwrap();
        s.execute("paint.setStroke", &json!({"ids": [r2.0], "color": "#000000"})).unwrap();
        s.execute("stroke.set", &json!({"ids": [r2.0], "weight": 1.0})).unwrap();
        s.execute("object.setProps", &json!({"ids": [r2.0], "opacity": 0.4, "name": "Subtle Box"})).unwrap();

        // Point text with red fill (#e53935) and "Hello World 42"
        let t1 =
            NodeId(s.execute("text.create", &json!({"x": 10, "y": 120, "text": "Hello World 42", "size": 18.0})).unwrap()["id"].as_u64().unwrap());
        s.execute("paint.setFill", &json!({"ids": [t1.0], "color": "#e53935"})).unwrap();
        s.execute("object.setProps", &json!({"ids": [t1.0], "name": "Title"})).unwrap();

        // Area text with blue fill and "hello catalog"
        let t2 = NodeId(
            s.execute("text.create", &json!({"x": 10, "y": 180, "area": {"width": 160, "height": 60}, "text": "hello catalog", "size": 12.0}))
                .unwrap()["id"]
                .as_u64()
                .unwrap(),
        );
        s.execute("paint.setFill", &json!({"ids": [t2.0], "color": "#1e88e5"})).unwrap();
        s.execute("object.setProps", &json!({"ids": [t2.0], "name": "Body"})).unwrap();

        (s, r1, r2, t1, t2)
    }

    #[test]
    fn replacement_keeps_spot_swatch_link() {
        let (mut s, target, _, _, _) = setup_doc();
        let spot = Color::from_hex("#00aa66").unwrap();
        s.edit("Add spot swatch", |d, _| {
            d.swatches.push(vectorcraft_color::Swatch { name: "Spot Green".into(), paint: Paint::solid(spot), global: true, spot: true });
            Ok(())
        })
        .unwrap();
        let query = SearchQuery {
            scope: SearchScope::Selection,
            roots: Some(vec![target.0]),
            conditions: vec![SearchCondition {
                field: ConditionField::Name,
                op: ConditionOp::Equals,
                value: ConditionValue::Name { value: "Hero Rect".into() },
            }],
            ..Default::default()
        };
        let result =
            s.execute("edit.findReplace", &json!({"query": query, "replace": {"kind": "fillColor", "value": {"swatch": "Spot Green"}}})).unwrap();
        assert_eq!(result["updated"], 1);
        let fill = s.doc().unwrap().doc.node(target).unwrap().appearance.fill_paint();
        assert!(matches!(fill, Paint::Solid { swatch: Some(name), .. } if name == "Spot Green"));
    }

    #[test]
    fn precedence_all_four_3_condition_permutations_and_shorter_queries() {
        for a in [false, true] {
            for b in [false, true] {
                for c in [false, true] {
                    assert_eq!(eval_precedence(&[a], &[]), a);
                    assert_eq!(eval_precedence(&[a, b], &[LogicOp::And]), a && b);
                    assert_eq!(eval_precedence(&[a, b], &[LogicOp::Or]), a || b);
                    assert_eq!(eval_precedence(&[a, b, c], &[LogicOp::And, LogicOp::And]), a && b && c);
                    assert_eq!(eval_precedence(&[a, b, c], &[LogicOp::Or, LogicOp::Or]), a || b || c);
                    assert_eq!(eval_precedence(&[a, b, c], &[LogicOp::And, LogicOp::Or]), (a && b) || c);
                    assert_eq!(eval_precedence(&[a, b, c], &[LogicOp::Or, LogicOp::And]), a || (b && c));
                }
            }
        }
        // 5-condition AND-before-OR: (T && F) || (T && T && T) == true
        assert!(eval_precedence(&[true, false, true, true, true], &[LogicOp::And, LogicOp::Or, LogicOp::And, LogicOp::And]));
        assert!(!eval_precedence(&[true, false, true, false, true], &[LogicOp::And, LogicOp::Or, LogicOp::And, LogicOp::And]));

        let (s, r1, r2, t1, t2) = setup_doc();
        let red = Color::from_hex("#e53935").unwrap();
        let c_red_fill = SearchCondition {
            field: ConditionField::FillColor,
            op: ConditionOp::Is,
            value: ConditionValue::Color { color: Some(red), tolerance: 0.0 },
        };
        let c_thick_stroke =
            SearchCondition { field: ConditionField::StrokeWeight, op: ConditionOp::Gt, value: ConditionValue::Number { value: 2.0 } };
        let c_point_text =
            SearchCondition { field: ConditionField::Type, op: ConditionOp::Is, value: ConditionValue::ObjectType { value: ObjectKind::PointText } };

        let q_and_and = SearchQuery {
            conditions: vec![c_red_fill.clone(), c_thick_stroke.clone(), c_point_text.clone()],
            joiners: vec![LogicOp::And, LogicOp::And],
            ..Default::default()
        };
        assert_eq!(evaluate_query(&s, &q_and_and).unwrap(), vec![]);

        let q_or_or = SearchQuery {
            conditions: vec![c_red_fill.clone(), c_thick_stroke.clone(), c_point_text.clone()],
            joiners: vec![LogicOp::Or, LogicOp::Or],
            ..Default::default()
        };
        assert_eq!(evaluate_query(&s, &q_or_or).unwrap(), vec![r1, t1]);

        let q_and_or = SearchQuery {
            conditions: vec![c_red_fill.clone(), c_thick_stroke.clone(), c_point_text.clone()],
            joiners: vec![LogicOp::And, LogicOp::Or],
            ..Default::default()
        };
        assert_eq!(evaluate_query(&s, &q_and_or).unwrap(), vec![r1, t1]);

        let c_area_text =
            SearchCondition { field: ConditionField::Type, op: ConditionOp::Is, value: ConditionValue::ObjectType { value: ObjectKind::AreaText } };
        let q_or_and =
            SearchQuery { conditions: vec![c_area_text, c_red_fill, c_thick_stroke], joiners: vec![LogicOp::Or, LogicOp::And], ..Default::default() };
        assert_eq!(evaluate_query(&s, &q_or_and).unwrap(), vec![r1, t2]);
        let _ = r2;
    }

    #[test]
    fn cross_attribute_matching_fill_stroke_numeric_and_near_color() {
        let (s, r1, r2, t1, _t2) = setup_doc();
        let red = Color::from_hex("#e53935").unwrap();

        let q_fill = SearchQuery {
            conditions: vec![SearchCondition {
                field: ConditionField::FillColor,
                op: ConditionOp::Is,
                value: ConditionValue::Color { color: Some(red), tolerance: 0.0 },
            }],
            ..Default::default()
        };
        assert_eq!(evaluate_query(&s, &q_fill).unwrap(), vec![r1, t1]);

        let q_near = SearchQuery {
            conditions: vec![SearchCondition {
                field: ConditionField::FillColor,
                op: ConditionOp::Near,
                value: ConditionValue::Color { color: Some(red), tolerance: 20.0 },
            }],
            ..Default::default()
        };
        assert_eq!(evaluate_query(&s, &q_near).unwrap(), vec![r1, r2, t1]);

        let q_weight = SearchQuery {
            conditions: vec![SearchCondition {
                field: ConditionField::StrokeWeight,
                op: ConditionOp::Gt,
                value: ConditionValue::Number { value: 2.0 },
            }],
            ..Default::default()
        };
        assert_eq!(evaluate_query(&s, &q_weight).unwrap(), vec![r1]);

        let q_opacity = SearchQuery {
            conditions: vec![SearchCondition { field: ConditionField::Opacity, op: ConditionOp::Lt, value: ConditionValue::Number { value: 50.0 } }],
            ..Default::default()
        };
        assert_eq!(evaluate_query(&s, &q_opacity).unwrap(), vec![r2]);

        let q_empty = SearchQuery::default();
        assert_eq!(evaluate_query(&s, &q_empty).unwrap(), vec![]);

        let q_bad_re = SearchQuery {
            conditions: vec![SearchCondition {
                field: ConditionField::Text,
                op: ConditionOp::Regex,
                value: ConditionValue::Text { pattern: "[unclosed".into(), match_case: false, whole_word: false },
            }],
            ..Default::default()
        };
        assert!(evaluate_query(&s, &q_bad_re).is_err());
    }

    #[test]
    fn every_condition_value_variant_roundtrips_json_through_all_three_commands() {
        let (mut s, _r1, _r2, _t1, _t2) = setup_doc();
        let red = Color::from_hex("#e53935").unwrap();
        let cases = vec![
            SearchCondition {
                field: ConditionField::Text,
                op: ConditionOp::Contains,
                value: ConditionValue::Text { pattern: "Hello".into(), match_case: true, whole_word: true },
            },
            SearchCondition {
                field: ConditionField::FillColor,
                op: ConditionOp::Is,
                value: ConditionValue::Color { color: Some(red), tolerance: 10.0 },
            },
            SearchCondition { field: ConditionField::StrokeWeight, op: ConditionOp::Gt, value: ConditionValue::Number { value: 2.0 } },
            SearchCondition { field: ConditionField::Font, op: ConditionOp::Is, value: ConditionValue::Font { value: "Arial".into() } },
            SearchCondition { field: ConditionField::Type, op: ConditionOp::Is, value: ConditionValue::ObjectType { value: ObjectKind::Path } },
            SearchCondition {
                field: ConditionField::Type,
                op: ConditionOp::Is,
                value: ConditionValue::Path { value: PathSubFilter::OpenClosed { closed: true } },
            },
            SearchCondition { field: ConditionField::Name, op: ConditionOp::Contains, value: ConditionValue::Name { value: "Hero".into() } },
        ];
        for cond in cases {
            let query = SearchQuery { conditions: vec![cond.clone()], ..Default::default() };
            let encoded = serde_json::to_value(&query).unwrap();
            let decoded: SearchQuery = serde_json::from_value(encoded.clone()).unwrap();
            assert_eq!(decoded, query);
            if matches!(cond.value, ConditionValue::Text { .. }) {
                assert!(encoded["conditions"][0]["value"].get("matchCase").is_some());
                assert!(encoded["conditions"][0]["value"].get("wholeWord").is_some());
            }
            s.execute("edit.search", &json!({ "query": encoded })).unwrap();
            s.execute("edit.searchSelect", &json!({ "query": encoded })).unwrap();
            s.execute("edit.findReplace", &json!({ "query": encoded, "replace": { "kind": "none" } })).unwrap();
        }
    }

    #[test]
    fn invalid_queries_and_replacements_error_without_mutating_document() {
        let (mut s, r1, _r2, _t1, _t2) = setup_doc();
        let before_undo = s.doc().unwrap().history.undo.len();
        let before_name = s.doc().unwrap().doc.node(r1).unwrap().name.clone();

        let bad_queries = vec![
            json!({ "conditions": [], "joiners": [] }),
            json!({
                "conditions": vec![json!({"field": "name", "op": "contains", "value": {"kind": "name", "value": "a"}}); MAX_CONDITIONS + 1],
                "joiners": vec!["and"; MAX_CONDITIONS]
            }),
            json!({
                "conditions": [
                    {"field": "name", "op": "contains", "value": {"kind": "name", "value": "a"}},
                    {"field": "name", "op": "contains", "value": {"kind": "name", "value": "b"}}
                ],
                "joiners": []
            }),
            json!({
                "conditions": [{"field": "strokeWeight", "op": "contains", "value": {"kind": "number", "value": 1.0}}],
                "joiners": []
            }),
            json!({
                "conditions": [{"field": "strokeWeight", "op": "eq", "value": {"kind": "name", "value": "bad"}}],
                "joiners": []
            }),
        ];
        for q in bad_queries {
            assert!(s.execute("edit.search", &json!({ "query": q })).is_err(), "expected error for {q}");
            assert!(s.execute("edit.findReplace", &json!({ "query": q, "replace": {"kind": "name", "value": "X"} })).is_err());
        }

        let valid_q = json!({
            "conditions": [{"field": "name", "op": "equals", "value": {"kind": "name", "value": "Hero Rect"}}],
            "joiners": []
        });
        for rep in
            [json!({"kind": "strokeWeight", "value": 5000.0}), json!({"kind": "opacity", "value": 150.0}), json!({"kind": "fontSize", "value": 0.01})]
        {
            assert!(s.execute("edit.findReplace", &json!({ "query": valid_q, "replace": rep })).is_err(), "expected error for {rep}");
        }
        assert!(s.execute("edit.findReplace", &json!({ "query": valid_q, "find": "legacy" })).is_err());
        assert_eq!(s.doc().unwrap().history.undo.len(), before_undo);
        assert_eq!(s.doc().unwrap().doc.node(r1).unwrap().name, before_name);
    }

    #[test]
    fn mixed_style_text_replaces_only_matching_runs_and_stroke_color_adds_weight() {
        let mut s = Session::new();
        s.execute("file.new", &json!({"width": 400, "height": 300})).unwrap();
        let tid = NodeId(s.execute("text.create", &json!({"x": 10, "y": 50, "text": "foo bar", "size": 12.0})).unwrap()["id"].as_u64().unwrap());
        let red = Color::from_hex("#ff0000").unwrap();
        let blue = Color::from_hex("#0000ff").unwrap();
        let green = Color::from_hex("#00ff00").unwrap();
        s.edit("Split style", |d, _| {
            let Some(NodeKind::Text(t)) = d.node_mut(tid).map(|n| &mut n.kind) else { panic!() };
            let mut r0 = t.runs[0].clone();
            let mut r1 = t.runs[0].clone();
            r0.text = "foo ".into();
            r0.style.fill = Paint::solid(red);
            r0.style.size = 20.0;
            r1.text = "bar".into();
            r1.style.fill = Paint::solid(blue);
            r1.style.size = 12.0;
            t.runs = vec![r0, r1];
            refresh_bounds(t);
            Ok(())
        })
        .unwrap();
        let q_red = SearchQuery {
            conditions: vec![SearchCondition {
                field: ConditionField::FillColor,
                op: ConditionOp::Is,
                value: ConditionValue::Color { color: Some(red), tolerance: 0.0 },
            }],
            ..Default::default()
        };
        execute_search_replace(&mut s, &q_red, &ReplaceAction::FillColor(Some(green))).unwrap();
        let NodeKind::Text(t) = &s.doc().unwrap().doc.node(tid).unwrap().kind else { panic!() };
        assert_eq!(t.runs.first().unwrap().style.fill, Paint::solid(green));
        assert_eq!(t.runs.last().unwrap().style.fill, Paint::solid(blue), "non-matching run stays blue");

        // Replacing FontSize on 20pt run leaves 12pt run untouched.
        let q_sz = SearchQuery {
            conditions: vec![SearchCondition { field: ConditionField::FontSize, op: ConditionOp::Eq, value: ConditionValue::Number { value: 20.0 } }],
            ..Default::default()
        };
        execute_search_replace(&mut s, &q_sz, &ReplaceAction::FontSize(30.0)).unwrap();
        let NodeKind::Text(t) = &s.doc().unwrap().doc.node(tid).unwrap().kind else { panic!() };
        assert!((t.runs.first().unwrap().style.size - 30.0).abs() < 1e-6);
        assert!((t.runs.last().unwrap().style.size - 12.0).abs() < 1e-6);

        // Replacing StrokeColor on unstroked text gives it weight 1.0 so it actually draws.
        execute_search_replace(&mut s, &q_sz.clone().with_cond_num(30.0), &ReplaceAction::StrokeColor(Some(red))).unwrap();
        let NodeKind::Text(t) = &s.doc().unwrap().doc.node(tid).unwrap().kind else { panic!() };
        assert_eq!(t.runs.first().unwrap().style.stroke, Paint::solid(red));
        assert!((t.runs.first().unwrap().style.stroke_width - 1.0).abs() < 1e-6);
    }

    trait WithCondNum {
        fn with_cond_num(self, value: f64) -> Self;
    }
    impl WithCondNum for SearchQuery {
        fn with_cond_num(mut self, value: f64) -> Self {
            self.conditions[0].value = ConditionValue::Number { value };
            self
        }
    }

    #[test]
    fn replace_text_handles_or_branches_run_spanning_and_empty_text() {
        let mut s = Session::new();
        s.execute("file.new", &json!({"width": 400, "height": 300})).unwrap();
        let t_foo = NodeId(s.execute("text.create", &json!({"x": 10, "y": 40, "text": "foo"})).unwrap()["id"].as_u64().unwrap());
        let t_bar = NodeId(s.execute("text.create", &json!({"x": 10, "y": 80, "text": "bar"})).unwrap()["id"].as_u64().unwrap());
        let t_span = NodeId(s.execute("text.create", &json!({"x": 10, "y": 120, "text": "foo foo"})).unwrap()["id"].as_u64().unwrap());
        s.edit("Split spanning runs", |d, _| {
            let Some(NodeKind::Text(t)) = d.node_mut(t_span).map(|n| &mut n.kind) else { panic!() };
            let mut r0 = t.runs[0].clone();
            let mut r1 = t.runs[0].clone();
            r0.text = "foo fo".into();
            r1.text = "o".into();
            r1.style.fill = Paint::solid(Color::from_hex("#ff0000").unwrap());
            t.runs = vec![r0, r1];
            refresh_bounds(t);
            Ok(())
        })
        .unwrap();
        let t_empty = NodeId(s.execute("text.create", &json!({"x": 10, "y": 160, "text": ""})).unwrap()["id"].as_u64().unwrap());
        s.execute("paint.setFill", &json!({"ids": [t_empty.0], "color": "#123456"})).unwrap();

        let q_or = SearchQuery {
            conditions: vec![
                SearchCondition {
                    field: ConditionField::Text,
                    op: ConditionOp::Contains,
                    value: ConditionValue::Text { pattern: "foo".into(), match_case: false, whole_word: false },
                },
                SearchCondition {
                    field: ConditionField::Text,
                    op: ConditionOp::Contains,
                    value: ConditionValue::Text { pattern: "bar".into(), match_case: false, whole_word: false },
                },
            ],
            joiners: vec![LogicOp::Or],
            ..Default::default()
        };
        let res = execute_search_replace(&mut s, &q_or, &ReplaceAction::Text("X".into())).unwrap();
        assert_eq!(res, SearchReplaceResult { matched: 3, updated: 3, skipped: 0 });
        let text_of = |s: &Session, id: NodeId| {
            let NodeKind::Text(t) = &s.doc().unwrap().doc.node(id).unwrap().kind else { panic!() };
            t.plain_text()
        };
        assert_eq!(text_of(&s, t_foo), "X");
        assert_eq!(text_of(&s, t_bar), "X");
        assert_eq!(text_of(&s, t_span), "X X", "both run-contained and run-spanning foo replaced");

        // Replacing text on an empty text object matched by Fill Color inserts the text.
        let q_empty = SearchQuery {
            conditions: vec![SearchCondition {
                field: ConditionField::FillColor,
                op: ConditionOp::Is,
                value: ConditionValue::Color { color: Some(Color::from_hex("#123456").unwrap()), tolerance: 0.0 },
            }],
            ..Default::default()
        };
        let r_empty = execute_search_replace(&mut s, &q_empty, &ReplaceAction::Text("New".into())).unwrap();
        assert_eq!(r_empty, SearchReplaceResult { matched: 1, updated: 1, skipped: 0 });
        assert_eq!(text_of(&s, t_empty), "New");
    }

    #[test]
    fn scaled_text_matches_and_replaces_shown_size_and_stroke_weight() {
        let mut s = Session::new();
        s.execute("file.new", &json!({"width": 400, "height": 300})).unwrap();
        let tid = NodeId(s.execute("text.create", &json!({"x": 10, "y": 50, "text": "Scaled", "size": 12.0})).unwrap()["id"].as_u64().unwrap());
        s.execute("paint.setStroke", &json!({"ids": [tid.0], "color": "#000000"})).unwrap();
        s.execute("stroke.set", &json!({"ids": [tid.0], "weight": 1.0})).unwrap();
        s.execute("object.scale", &json!({"ids": [tid.0], "sx": 200, "sy": 200, "strokes": true})).unwrap();

        let q_24 = SearchQuery {
            conditions: vec![SearchCondition { field: ConditionField::FontSize, op: ConditionOp::Eq, value: ConditionValue::Number { value: 24.0 } }],
            ..Default::default()
        };
        assert_eq!(evaluate_query(&s, &q_24).unwrap(), vec![tid], "12pt text scaled 200% matches at 24pt");

        execute_search_replace(&mut s, &q_24, &ReplaceAction::FontSize(30.0)).unwrap();
        let NodeKind::Text(t) = &s.doc().unwrap().doc.node(tid).unwrap().kind else { panic!() };
        let shown_sz = t.runs[0].style.size * text_point_scale(t);
        assert!((shown_sz - 30.0).abs() < 1e-4, "shown size should be 30pt, got {shown_sz}");

        let q_sw = SearchQuery {
            conditions: vec![SearchCondition {
                field: ConditionField::StrokeWeight,
                op: ConditionOp::Eq,
                value: ConditionValue::Number { value: 2.0 },
            }],
            ..Default::default()
        };
        assert_eq!(evaluate_query(&s, &q_sw).unwrap(), vec![tid], "1pt stroke scaled 200% matches at 2pt");
        execute_search_replace(&mut s, &q_sw, &ReplaceAction::StrokeWeight(6.0)).unwrap();
        let NodeKind::Text(t) = &s.doc().unwrap().doc.node(tid).unwrap().kind else { panic!() };
        let shown_sw = shown_run_stroke_weight(t, &t.runs[0]);
        assert!((shown_sw - 6.0).abs() < 1e-4, "shown stroke weight should be 6pt, got {shown_sw}");
    }

    #[test]
    fn graph_series_fill_replacement_survives_data_change() {
        let mut s = Session::new();
        s.execute("file.new", &json!({"width": 400, "height": 300})).unwrap();
        let gid = NodeId(
            s.execute("graph.create", &json!({"type": "column", "x": 20, "y": 20, "width": 200, "height": 140})).unwrap()["id"].as_u64().unwrap(),
        );
        s.execute("graph.setData", &json!({"id": gid.0, "rows": [[10], [20]]})).unwrap();
        let original_fill = {
            let doc = &s.doc().unwrap().doc;
            let g = doc.node(gid).unwrap();
            let mut found = None;
            fn first_bar(n: &Node, found: &mut Option<Color>) {
                if found.is_some() {
                    return;
                }
                if matches!(n.kind, NodeKind::Path { guide: false, .. })
                    && let Some(c) = n.appearance.fill_paint().color()
                {
                    *found = Some(c);
                    return;
                }
                for c in n.children().into_iter().flatten() {
                    first_bar(c, found);
                }
            }
            first_bar(g, &mut found);
            found.unwrap()
        };
        let green = Color::from_hex("#00aa44").unwrap();
        let q = SearchQuery {
            conditions: vec![SearchCondition {
                field: ConditionField::FillColor,
                op: ConditionOp::Is,
                value: ConditionValue::Color { color: Some(original_fill), tolerance: 0.0 },
            }],
            ..Default::default()
        };
        execute_search_replace(&mut s, &q, &ReplaceAction::FillColor(Some(green))).unwrap();
        s.execute("graph.setData", &json!({"id": gid.0, "rows": [[30], [15]]})).unwrap();
        let doc = &s.doc().unwrap().doc;
        let g = doc.node(gid).unwrap();
        let mut bar_fills = Vec::new();
        fn collect_fills(n: &Node, out: &mut Vec<Color>) {
            if matches!(n.kind, NodeKind::Path { guide: false, .. })
                && let Some(c) = n.appearance.fill_paint().color()
            {
                out.push(c);
            }
            for c in n.children().into_iter().flatten() {
                collect_fills(c, out);
            }
        }
        collect_fills(g, &mut bar_fills);
        assert!(bar_fills.contains(&green), "replaced series fill must survive graph.setData: {bar_fills:?}");
    }

    #[test]
    fn large_u64_search_select_index_uses_modulo_before_narrowing() {
        let mut s = Session::new();
        s.execute("file.new", &json!({"width": 400, "height": 300})).unwrap();
        let t1 = NodeId(s.execute("text.create", &json!({"x": 10, "y": 40, "text": "Hit 1"})).unwrap()["id"].as_u64().unwrap());
        let t2 = NodeId(s.execute("text.create", &json!({"x": 10, "y": 80, "text": "Hit 2"})).unwrap()["id"].as_u64().unwrap());
        let t3 = NodeId(s.execute("text.create", &json!({"x": 10, "y": 120, "text": "Hit 3"})).unwrap()["id"].as_u64().unwrap());
        let q = json!({
            "conditions": [{"field": "text", "op": "contains", "value": {"kind": "text", "pattern": "Hit"}}],
            "joiners": []
        });
        let idx = (u32::MAX as u64) + 1; // 4294967296 % 3 == 1
        let out = s.execute("edit.searchSelect", &json!({ "query": q, "index": idx })).unwrap();
        assert_eq!(out["selectedId"].as_u64(), Some(t2.0), "expected index 1 (t2), got {out:?} (t1={}, t3={})", t1.0, t3.0);
    }

    #[test]
    fn scopes_and_locked_hidden_protection() {
        let mut s = Session::new();
        s.execute("file.new", &json!({"width": 400, "height": 300})).unwrap();
        s.execute("artboard.new", &json!({"x": 500, "y": 0, "width": 400, "height": 300})).unwrap();

        let on_ab0 = NodeId(s.execute("shape.rectangle", &json!({"x": 20, "y": 20, "width": 50, "height": 50})).unwrap()["id"].as_u64().unwrap());
        let on_ab1 = NodeId(s.execute("shape.rectangle", &json!({"x": 520, "y": 20, "width": 50, "height": 50})).unwrap()["id"].as_u64().unwrap());
        let hidden_rect =
            NodeId(s.execute("shape.rectangle", &json!({"x": 30, "y": 30, "width": 50, "height": 50})).unwrap()["id"].as_u64().unwrap());
        let in_locked_group =
            NodeId(s.execute("shape.rectangle", &json!({"x": 40, "y": 40, "width": 50, "height": 50})).unwrap()["id"].as_u64().unwrap());
        let in_sel_group =
            NodeId(s.execute("shape.rectangle", &json!({"x": 50, "y": 50, "width": 50, "height": 50})).unwrap()["id"].as_u64().unwrap());

        for id in [on_ab0, on_ab1, hidden_rect, in_locked_group, in_sel_group] {
            s.execute("paint.setFill", &json!({"ids": [id.0], "color": "#00aa00"})).unwrap();
        }
        s.execute("object.setProps", &json!({"ids": [hidden_rect.0], "visible": false})).unwrap();
        let locked_grp = NodeId(s.execute("object.group", &json!({"ids": [in_locked_group.0]})).unwrap()["id"].as_u64().unwrap());
        s.execute("object.setProps", &json!({"ids": [locked_grp.0], "locked": true})).unwrap();
        let sel_grp = NodeId(s.execute("object.group", &json!({"ids": [in_sel_group.0]})).unwrap()["id"].as_u64().unwrap());

        let green = Color::from_hex("#00aa00").unwrap();
        let cond = SearchCondition {
            field: ConditionField::FillColor,
            op: ConditionOp::Is,
            value: ConditionValue::Color { color: Some(green), tolerance: 0.0 },
        };

        let doc_hits =
            evaluate_query(&s, &SearchQuery { scope: SearchScope::Document, conditions: vec![cond.clone()], ..Default::default() }).unwrap();
        assert_eq!(doc_hits, vec![on_ab0, on_ab1, in_sel_group]);

        let ab1_hits =
            evaluate_query(&s, &SearchQuery { scope: SearchScope::Artboard(1), conditions: vec![cond.clone()], ..Default::default() }).unwrap();
        assert_eq!(ab1_hits, vec![on_ab1]);

        s.select(|_, sel| sel.set([sel_grp])).unwrap();
        let sel_hits = evaluate_query(&s, &SearchQuery { scope: SearchScope::Selection, conditions: vec![cond], ..Default::default() }).unwrap();
        assert_eq!(sel_hits, vec![in_sel_group]);
    }

    #[test]
    fn replace_text_and_attributes_single_undo_and_skips_incompatible() {
        let (mut s, r1, _r2, t1, t2) = setup_doc();
        let base_undo = s.doc().unwrap().history.undo.len();

        let q_re = SearchQuery {
            conditions: vec![SearchCondition {
                field: ConditionField::Text,
                op: ConditionOp::Regex,
                value: ConditionValue::Text { pattern: r"\d+".into(), match_case: false, whole_word: false },
            }],
            ..Default::default()
        };
        let res = execute_search_replace(&mut s, &q_re, &ReplaceAction::Text("99".into())).unwrap();
        assert_eq!(res, SearchReplaceResult { matched: 1, updated: 1, skipped: 0 });
        assert_eq!(s.doc().unwrap().history.undo.len(), base_undo + 1);
        assert_eq!(s.doc().unwrap().history.undo.last().unwrap().label, "Search & Replace");
        let NodeKind::Text(t) = &s.doc().unwrap().doc.node(t1).unwrap().kind else { panic!("expected text") };
        assert_eq!(t.plain_text(), "Hello World 99");

        s.execute("edit.undo", &json!({})).unwrap();
        let NodeKind::Text(t) = &s.doc().unwrap().doc.node(t1).unwrap().kind else { panic!("expected text") };
        assert_eq!(t.plain_text(), "Hello World 42");

        let red = Color::from_hex("#e53935").unwrap();
        let q_red = SearchQuery {
            conditions: vec![SearchCondition {
                field: ConditionField::FillColor,
                op: ConditionOp::Is,
                value: ConditionValue::Color { color: Some(red), tolerance: 0.0 },
            }],
            ..Default::default()
        };
        let res = execute_search_replace(&mut s, &q_red, &ReplaceAction::FontSize(24.0)).unwrap();
        assert_eq!(res, SearchReplaceResult { matched: 2, updated: 1, skipped: 1 });
        assert_eq!(s.doc().unwrap().history.undo.len(), base_undo + 1);
        let NodeKind::Text(t) = &s.doc().unwrap().doc.node(t1).unwrap().kind else { panic!("expected text") };
        assert!((t.runs[0].style.size - 24.0).abs() < 1e-6);

        s.execute("edit.undo", &json!({})).unwrap();
        let NodeKind::Text(t) = &s.doc().unwrap().doc.node(t1).unwrap().kind else { panic!("expected text") };
        assert!((t.runs[0].style.size - 18.0).abs() < 1e-6);

        let out = s
            .execute(
                "edit.findReplace",
                &json!({
                    "query": {
                        "scope": { "kind": "document" },
                        "conditions": [{
                            "field": "text",
                            "op": "contains",
                            "value": { "kind": "text", "pattern": "Hello", "matchCase": true, "wholeWord": true }
                        }],
                        "joiners": []
                    },
                    "replace": { "kind": "text", "value": "Greetings" }
                }),
            )
            .unwrap();
        assert_eq!(out, json!({ "matched": 1, "updated": 1, "skipped": 0 }));
        let NodeKind::Text(t1_node) = &s.doc().unwrap().doc.node(t1).unwrap().kind else { panic!() };
        let NodeKind::Text(t2_node) = &s.doc().unwrap().doc.node(t2).unwrap().kind else { panic!() };
        assert_eq!(t1_node.plain_text(), "Greetings World 42");
        assert_eq!(t2_node.plain_text(), "hello catalog", "case-sensitive match left lowercase text untouched");
        let _ = r1;
    }

    #[test]
    fn path_sub_filters_open_closed_compound_point_count_and_length() {
        let mut s = Session::new();
        s.execute("file.new", &json!({"width": 400, "height": 300})).unwrap();

        let line = NodeId(s.execute("shape.line", &json!({"x1": 10, "y1": 10, "x2": 60, "y2": 10})).unwrap()["id"].as_u64().unwrap());
        let rect = NodeId(s.execute("shape.rectangle", &json!({"x": 10, "y": 40, "width": 80, "height": 40})).unwrap()["id"].as_u64().unwrap());
        let c1 = NodeId(s.execute("shape.rectangle", &json!({"x": 120, "y": 40, "width": 20, "height": 20})).unwrap()["id"].as_u64().unwrap());
        let c2 = NodeId(s.execute("shape.rectangle", &json!({"x": 160, "y": 40, "width": 20, "height": 20})).unwrap()["id"].as_u64().unwrap());
        let compound = NodeId(s.execute("object.compoundPath.make", &json!({"ids": [c1.0, c2.0]})).unwrap()["id"].as_u64().unwrap());

        let q = |op: ConditionOp, filter: PathSubFilter| SearchQuery {
            conditions: vec![SearchCondition { field: ConditionField::Type, op, value: ConditionValue::Path { value: filter } }],
            ..Default::default()
        };

        assert_eq!(evaluate_query(&s, &q(ConditionOp::Is, PathSubFilter::OpenClosed { closed: false })).unwrap(), vec![line]);
        assert_eq!(evaluate_query(&s, &q(ConditionOp::Is, PathSubFilter::OpenClosed { closed: true })).unwrap(), vec![rect]);
        assert_eq!(evaluate_query(&s, &q(ConditionOp::Is, PathSubFilter::Compound { compound: true })).unwrap(), vec![compound]);
        assert_eq!(evaluate_query(&s, &q(ConditionOp::Is, PathSubFilter::Compound { compound: false })).unwrap(), vec![line, rect]);
        assert_eq!(evaluate_query(&s, &q(ConditionOp::Is, PathSubFilter::PointCount { min: Some(2), max: Some(3) })).unwrap(), vec![line]);
        assert_eq!(evaluate_query(&s, &q(ConditionOp::Is, PathSubFilter::PointCount { min: Some(4), max: None })).unwrap(), vec![rect]);
        assert_eq!(evaluate_query(&s, &q(ConditionOp::Is, PathSubFilter::Length { min: Some(40.0), max: Some(60.0) })).unwrap(), vec![line]);
        assert_eq!(evaluate_query(&s, &q(ConditionOp::Is, PathSubFilter::Length { min: Some(200.0), max: None })).unwrap(), vec![rect]);
        assert_eq!(evaluate_query(&s, &q(ConditionOp::IsNot, PathSubFilter::OpenClosed { closed: true })).unwrap(), vec![line, compound]);
    }

    #[test]
    fn shared_color_formats_and_non_finite_rejection() {
        let (mut s, r1, _r2, t1, _t2) = setup_doc();
        // Hex string query matches r1 and t1 (#e53935).
        let out = s
            .execute(
                "edit.search",
                &json!({ "query": { "conditions": [{ "field": "fillColor", "op": "is", "value": { "kind": "color", "color": "#e53935" } }], "joiners": [] } }),
            )
            .unwrap();
        assert_eq!(out["ids"], json!([r1.0, t1.0]));

        // RGB array + untagged CMYK/Gray/Lab objects + null all parse cleanly.
        for c in [
            json!([1.0, 0.0, 0.0]),
            json!({"c": 0.0, "m": 1.0, "y": 1.0, "k": 0.0}),
            json!({"gray": 0.5}),
            json!({"l": 50.0, "a": 10.0, "b": -20.0}),
            Value::Null,
        ] {
            s.execute(
                "edit.findReplace",
                &json!({
                    "query": { "conditions": [{ "field": "fillColor", "op": "is", "value": { "kind": "color", "color": c } }], "joiners": [] },
                    "replace": { "kind": "fillColor", "value": c }
                }),
            )
            .unwrap();
        }

        // Non-finite color components are rejected in both query and replacement.
        assert!(
            s.execute(
                "edit.search",
                &json!({ "query": { "conditions": [{ "field": "fillColor", "op": "is", "value": { "kind": "color", "color": { "model": "rgb", "r": 1e300, "g": 0.0, "b": 0.0 } } }], "joiners": [] } })
            )
            .is_err()
        );
        assert!(
            s.execute(
                "edit.findReplace",
                &json!({
                    "query": { "conditions": [{ "field": "fillColor", "op": "is", "value": { "kind": "color", "color": "#e53935" } }], "joiners": [] },
                    "replace": { "kind": "fillColor", "value": { "model": "rgb", "r": 1e300, "g": 0.0, "b": 0.0 } }
                })
            )
            .is_err()
        );
    }

    #[test]
    fn adjacent_overlapping_and_noop_text_replacements() {
        let mut s = Session::new();
        s.execute("file.new", &json!({"width": 400, "height": 300})).unwrap();
        let t_adj = NodeId(s.execute("text.create", &json!({"x": 10, "y": 40, "text": "foofoo"})).unwrap()["id"].as_u64().unwrap());
        let t_ov = NodeId(s.execute("text.create", &json!({"x": 10, "y": 80, "text": "abc"})).unwrap()["id"].as_u64().unwrap());
        let text_of = |s: &Session, id: NodeId| {
            let NodeKind::Text(t) = &s.doc().unwrap().doc.node(id).unwrap().kind else { panic!() };
            t.plain_text()
        };

        let q_foo = SearchQuery {
            conditions: vec![SearchCondition {
                field: ConditionField::Text,
                op: ConditionOp::Contains,
                value: ConditionValue::Text { pattern: "foo".into(), match_case: false, whole_word: false },
            }],
            ..Default::default()
        };
        // No-op replacement leaves text unchanged with zero undo steps.
        let base_undo = s.doc().unwrap().history.undo.len();
        let noop = execute_search_replace(&mut s, &q_foo, &ReplaceAction::Text("foo".into())).unwrap();
        assert_eq!(noop, SearchReplaceResult { matched: 1, updated: 0, skipped: 0 });
        assert_eq!(s.doc().unwrap().history.undo.len(), base_undo);
        assert_eq!(text_of(&s, t_adj), "foofoo");

        // Adjacent hits stay separate: foofoo -> XX.
        execute_search_replace(&mut s, &q_foo, &ReplaceAction::Text("X".into())).unwrap();
        assert_eq!(text_of(&s, t_adj), "XX");

        // Overlapping OR hits still merge: "ab" OR "bc" in "abc" -> "X".
        let q_ov = SearchQuery {
            conditions: vec![
                SearchCondition {
                    field: ConditionField::Text,
                    op: ConditionOp::Contains,
                    value: ConditionValue::Text { pattern: "ab".into(), match_case: false, whole_word: false },
                },
                SearchCondition {
                    field: ConditionField::Text,
                    op: ConditionOp::Contains,
                    value: ConditionValue::Text { pattern: "bc".into(), match_case: false, whole_word: false },
                },
            ],
            joiners: vec![LogicOp::Or],
            ..Default::default()
        };
        execute_search_replace(&mut s, &q_ov, &ReplaceAction::Text("X".into())).unwrap();
        assert_eq!(text_of(&s, t_ov), "X");
    }

    #[test]
    fn rejects_regexes_that_match_empty_text() {
        assert!(validate_text_regex("^", true, false).is_err());
        assert!(validate_text_regex("^", true, true).is_err());
        assert!(validate_text_regex(r"\b", true, false).is_err());
        assert!(validate_text_regex(r"\b", true, true).is_err());
        assert!(validate_text_regex("a*", true, false).is_err());
        validate_text_regex("cat", true, false).unwrap();
    }

    #[test]
    fn shape_copy_limit_uses_saturating_total_object_count() {
        assert!(!exceeds_shape_replacement_limit(250_000, 1));
        assert!(exceeds_shape_replacement_limit(1_000, 1_000));
        assert!(exceeds_shape_replacement_limit(usize::MAX, 2));
    }

    #[test]
    fn select_all_clears_on_no_match_and_locked_artboard_reports_null() {
        let mut s = Session::new();
        s.execute("file.new", &json!({"width": 400, "height": 300})).unwrap();
        let r = NodeId(s.execute("shape.rectangle", &json!({"x": 20, "y": 20, "width": 60, "height": 40})).unwrap()["id"].as_u64().unwrap());
        s.execute("object.setProps", &json!({"ids": [r.0], "name": "Keep"})).unwrap();
        s.select(|_, sel| sel.set([r])).unwrap();

        let no_match = json!({
            "conditions": [{ "field": "name", "op": "equals", "value": { "kind": "name", "value": "Missing" } }],
            "joiners": []
        });
        let out = s.execute("edit.searchSelect", &json!({ "query": no_match })).unwrap();
        assert_eq!(out["matched"], json!(0));
        assert!(s.doc().unwrap().selection.objects.is_empty(), "Select All with 0 matches must clear selection");

        // Lock artboard 0, then query with includeLockedHidden + index.
        s.execute("artboard.setProps", &json!({ "index": 0, "locked": true })).unwrap();
        let locked_q = json!({
            "conditions": [{ "field": "name", "op": "equals", "value": { "kind": "name", "value": "Keep" } }],
            "joiners": [],
            "includeLockedHidden": true
        });
        let locked_out = s.execute("edit.searchSelect", &json!({ "query": locked_q, "index": 0 })).unwrap();
        assert_eq!(locked_out["matched"], json!(1));
        assert_eq!(locked_out["selectedId"], Value::Null);
        assert_eq!(locked_out["bounds"], Value::Null);
        assert_eq!(locked_out["selectedIds"], json!([]));
        let locked_all = s.execute("edit.searchSelect", &json!({ "query": locked_q })).unwrap();
        assert_eq!(locked_all["ids"], json!([r.0]));
        assert_eq!(locked_all["selectedIds"], json!([]));
    }

    #[test]
    fn selection_search_excludes_groups_on_locked_artboards() {
        let mut s = Session::new();
        s.execute("file.new", &json!({"width": 400, "height": 300})).unwrap();
        let child = NodeId(s.execute("shape.rectangle", &json!({"x": 20, "y": 20, "width": 40, "height": 30})).unwrap()["id"].as_u64().unwrap());
        let group = NodeId(s.execute("object.group", &json!({"ids": [child.0]})).unwrap()["id"].as_u64().unwrap());
        s.execute("object.setProps", &json!({"ids": [group.0], "name": "Locked group"})).unwrap();
        s.execute("artboard.setProps", &json!({"index": 0, "locked": true})).unwrap();
        let query = SearchQuery {
            scope: SearchScope::Selection,
            roots: Some(vec![group.0]),
            conditions: vec![SearchCondition {
                field: ConditionField::Name,
                op: ConditionOp::Equals,
                value: ConditionValue::Name { value: "Locked group".into() },
            }],
            ..Default::default()
        };
        assert!(evaluate_query(&s, &query).unwrap().is_empty());
        let result = execute_search_replace(&mut s, &query, &ReplaceAction::Name("Changed".into())).unwrap();
        assert_eq!(result, SearchReplaceResult { matched: 0, updated: 0, skipped: 0 });
        assert_eq!(s.doc().unwrap().doc.node(group).unwrap().name.as_deref(), Some("Locked group"));
    }

    #[test]
    fn search_skips_guide_paths_while_guides_are_locked() {
        let mut s = Session::new();
        s.execute("file.new", &json!({"width": 400, "height": 300})).unwrap();
        let id = NodeId(s.execute("shape.line", &json!({"x1": 20, "y1": 20, "x2": 80, "y2": 20})).unwrap()["id"].as_u64().unwrap());
        s.execute("object.setProps", &json!({"ids": [id.0], "name": "Guide path"})).unwrap();
        s.edit("Mark guide", |d, _| {
            if let NodeKind::Path { guide, .. } = &mut d.node_mut(id).unwrap().kind {
                *guide = true;
            }
            Ok(())
        })
        .unwrap();
        let query = SearchQuery {
            conditions: vec![SearchCondition {
                field: ConditionField::Name,
                op: ConditionOp::Equals,
                value: ConditionValue::Name { value: "Guide path".into() },
            }],
            ..Default::default()
        };
        assert_eq!(evaluate_query(&s, &query).unwrap(), vec![id]);
        s.menu.guides_locked = true;
        assert!(evaluate_query(&s, &query).unwrap().is_empty());
        let artboard_query = SearchQuery { scope: SearchScope::Artboard(0), ..query.clone() };
        assert!(evaluate_query(&s, &artboard_query).unwrap().is_empty());
        let result = execute_search_replace(&mut s, &query, &ReplaceAction::Name("Changed".into())).unwrap();
        assert_eq!(result.matched, 0);
        assert_eq!(s.doc().unwrap().doc.node(id).unwrap().name.as_deref(), Some("Guide path"));
    }

    #[test]
    fn shape_replacement_respects_lock_guides_for_group_descendants() {
        let mut s = Session::new();
        s.execute("file.new", &json!({"width": 400, "height": 300})).unwrap();
        let guide = NodeId(s.execute("shape.line", &json!({"x1": 20, "y1": 20, "x2": 80, "y2": 20})).unwrap()["id"].as_u64().unwrap());
        s.edit("Mark guide", |d, _| {
            if let NodeKind::Path { guide, .. } = &mut d.node_mut(guide).unwrap().kind {
                *guide = true;
            }
            Ok(())
        })
        .unwrap();
        let target = NodeId(s.execute("object.group", &json!({"ids": [guide.0]})).unwrap()["id"].as_u64().unwrap());
        s.execute("object.setProps", &json!({"ids": [target.0], "name": "Guide holder"})).unwrap();
        let template = NodeId(s.execute("shape.rectangle", &json!({"x": 100, "y": 20, "width": 40, "height": 30})).unwrap()["id"].as_u64().unwrap());
        let query = SearchQuery {
            conditions: vec![SearchCondition {
                field: ConditionField::Name,
                op: ConditionOp::Equals,
                value: ConditionValue::Name { value: "Guide holder".into() },
            }],
            ..Default::default()
        };
        s.menu.guides_locked = true;
        let locked = execute_search_replace(&mut s, &query, &ReplaceAction::Shape(template.0)).unwrap();
        assert_eq!(locked.skipped, 1);
        assert!(matches!(s.doc().unwrap().doc.node(target).unwrap().kind, NodeKind::Group { .. }));
        s.menu.guides_locked = false;
        let unlocked = execute_search_replace(&mut s, &query, &ReplaceAction::Shape(template.0)).unwrap();
        assert_eq!(unlocked.updated, 1);
        assert!(matches!(s.doc().unwrap().doc.node(target).unwrap().kind, NodeKind::Path { .. }));
    }

    #[test]
    fn replace_with_template_shape_fits_bounds_skips_self_and_undoes() {
        let mut s = Session::new();
        s.execute("file.new", &json!({"width": 400, "height": 300})).unwrap();
        let r1 = NodeId(s.execute("shape.rectangle", &json!({"x": 10, "y": 10, "width": 80, "height": 40})).unwrap()["id"].as_u64().unwrap());
        let r2 = NodeId(s.execute("shape.rectangle", &json!({"x": 120, "y": 10, "width": 40, "height": 40})).unwrap()["id"].as_u64().unwrap());
        let template = NodeId(s.execute("shape.ellipse", &json!({"x": 10, "y": 120, "width": 20, "height": 20})).unwrap()["id"].as_u64().unwrap());
        s.execute("paint.setFill", &json!({"ids": [r1.0, r2.0], "color": "#ff0000"})).unwrap();
        s.execute("paint.setFill", &json!({"ids": [template.0], "color": "#0000ff"})).unwrap();

        let base_undo = s.doc().unwrap().history.undo.len();
        let q = SearchQuery {
            conditions: vec![SearchCondition {
                field: ConditionField::FillColor,
                op: ConditionOp::Is,
                value: ConditionValue::Color { color: Some(Color::from_hex("#ff0000").unwrap()), tolerance: 0.0 },
            }],
            ..Default::default()
        };
        let res = execute_search_replace(&mut s, &q, &ReplaceAction::Shape(template.0)).unwrap();
        assert_eq!(res, SearchReplaceResult { matched: 2, updated: 2, skipped: 0 });
        assert_eq!(s.doc().unwrap().history.undo.len(), base_undo + 1);
        let b1 = s.doc().unwrap().doc.node(r1).unwrap().geometric_bounds().unwrap();
        assert!((b1.center().x - 50.0).abs() < 1e-3 && (b1.center().y - 30.0).abs() < 1e-3);
        assert_eq!(s.doc().unwrap().doc.node(r1).unwrap().appearance.fill_paint().color(), Color::from_hex("#0000ff"));

        // Self-match skips replacing the template object with itself.
        let q_self = SearchQuery {
            conditions: vec![SearchCondition {
                field: ConditionField::FillColor,
                op: ConditionOp::Is,
                value: ConditionValue::Color { color: Some(Color::from_hex("#0000ff").unwrap()), tolerance: 0.0 },
            }],
            ..Default::default()
        };
        // The targets already hold the fitted template: repeating the replacement changes
        // nothing, counts no updates and adds no undo step. The template itself is skipped.
        let undo_before_repeat = s.doc().unwrap().history.undo.len();
        let self_res = execute_search_replace(&mut s, &q_self, &ReplaceAction::Shape(template.0)).unwrap();
        assert_eq!(self_res.updated, 0, "identical leaf replacements are not updates");
        assert_eq!(s.doc().unwrap().history.undo.len(), undo_before_repeat, "identical replacements record no undo step");

        s.execute("edit.undo", &json!({})).unwrap();
        assert_eq!(s.doc().unwrap().doc.node(r1).unwrap().appearance.fill_paint().color(), Color::from_hex("#ff0000"));
    }

    #[test]
    fn text_and_style_conditions_must_match_the_same_run() {
        let mut s = Session::new();
        s.execute("file.new", &json!({"width": 400, "height": 300})).unwrap();
        let id = NodeId(s.execute("text.create", &json!({"x": 10, "y": 50, "text": "red blue", "size": 12.0})).unwrap()["id"].as_u64().unwrap());
        let red = Color::from_hex("#ff0000").unwrap();
        s.edit("Split text styles", |d, _| {
            let Some(NodeKind::Text(t)) = d.node_mut(id).map(|n| &mut n.kind) else { panic!() };
            let mut first = t.runs[0].clone();
            let mut second = t.runs[0].clone();
            first.text = "red ".into();
            first.style.fill = Paint::solid(red);
            first.style.size = 12.0;
            second.text = "blue".into();
            second.style.fill = Paint::solid(Color::from_hex("#0000ff").unwrap());
            second.style.size = 20.0;
            t.runs = vec![first, second];
            refresh_bounds(t);
            Ok(())
        })
        .unwrap();
        let query = SearchQuery {
            conditions: vec![
                SearchCondition {
                    field: ConditionField::FillColor,
                    op: ConditionOp::Is,
                    value: ConditionValue::Color { color: Some(red), tolerance: 0.0 },
                },
                SearchCondition { field: ConditionField::FontSize, op: ConditionOp::Eq, value: ConditionValue::Number { value: 20.0 } },
            ],
            joiners: vec![LogicOp::And],
            ..Default::default()
        };
        assert!(evaluate_query(&s, &query).unwrap().is_empty());
        let result = execute_search_replace(&mut s, &query, &ReplaceAction::Name("incorrect match".into())).unwrap();
        assert_eq!(result.matched, 0);
        assert_eq!(s.doc().unwrap().doc.node(id).unwrap().name, None);
    }

    #[test]
    fn text_replacement_only_changes_runs_matching_the_query_style() {
        let mut s = Session::new();
        s.execute("file.new", &json!({"width": 400, "height": 300})).unwrap();
        let id = NodeId(s.execute("text.create", &json!({"x": 10, "y": 50, "text": "foo foo", "size": 12.0})).unwrap()["id"].as_u64().unwrap());
        let red = Color::from_hex("#ff0000").unwrap();
        s.edit("Split text styles", |d, _| {
            let Some(NodeKind::Text(t)) = d.node_mut(id).map(|n| &mut n.kind) else { panic!() };
            let mut first = t.runs[0].clone();
            let mut second = t.runs[0].clone();
            first.text = "foo ".into();
            first.style.fill = Paint::solid(red);
            second.text = "foo".into();
            second.style.fill = Paint::solid(Color::from_hex("#0000ff").unwrap());
            t.runs = vec![first, second];
            refresh_bounds(t);
            Ok(())
        })
        .unwrap();
        let text_and_red = SearchQuery {
            conditions: vec![
                SearchCondition {
                    field: ConditionField::Text,
                    op: ConditionOp::Contains,
                    value: ConditionValue::Text { pattern: "foo".into(), match_case: false, whole_word: false },
                },
                SearchCondition {
                    field: ConditionField::FillColor,
                    op: ConditionOp::Is,
                    value: ConditionValue::Color { color: Some(red), tolerance: 0.0 },
                },
            ],
            joiners: vec![LogicOp::And],
            ..Default::default()
        };
        let replaced = execute_search_replace(&mut s, &text_and_red, &ReplaceAction::Text("X".into())).unwrap();
        assert_eq!(replaced.updated, 1);
        let text = match &s.doc().unwrap().doc.node(id).unwrap().kind {
            NodeKind::Text(t) => t.plain_text(),
            _ => panic!(),
        };
        assert_eq!(text, "X foo", "the space is not part of the match");

        let style_only = SearchQuery { conditions: vec![text_and_red.conditions[1].clone()], ..Default::default() };
        execute_search_replace(&mut s, &style_only, &ReplaceAction::Text("Y".into())).unwrap();
        let text = match &s.doc().unwrap().doc.node(id).unwrap().kind {
            NodeKind::Text(t) => t.plain_text(),
            _ => panic!(),
        };
        assert_eq!(text, "Yfoo");
    }

    /// A document whose only text object has one run for each `(text, fill, size)`.
    fn text_of_runs(runs: &[(&str, &str, f64)]) -> (Session, NodeId) {
        let mut s = Session::new();
        s.execute("file.new", &json!({"width": 400, "height": 300})).unwrap();
        let made = s.execute("text.create", &json!({"x": 10, "y": 50, "text": "text"})).unwrap();
        let id = NodeId(made["id"].as_u64().unwrap());
        s.edit("Set Runs", |d, _| {
            let Some(NodeKind::Text(t)) = d.node_mut(id).map(|n| &mut n.kind) else { panic!("expected text") };
            let first = t.runs[0].clone();
            t.runs = runs
                .iter()
                .map(|(text, fill, size)| {
                    let mut run = first.clone();
                    run.text = (*text).into();
                    run.style.fill = Paint::solid(Color::from_hex(fill).unwrap());
                    run.style.size = *size;
                    run
                })
                .collect();
            refresh_bounds(t);
            Ok(())
        })
        .unwrap();
        (s, id)
    }

    /// The text and the size of each run of `id`.
    fn sized_runs(s: &Session, id: NodeId) -> Vec<(String, f64)> {
        let NodeKind::Text(t) = &s.doc().unwrap().doc.node(id).unwrap().kind else { panic!("expected text") };
        t.runs.iter().map(|run| (run.text.to_string(), run.style.size)).collect()
    }

    fn plain_text(s: &Session, id: NodeId) -> String {
        sized_runs(s, id).into_iter().map(|(text, _)| text).collect()
    }

    fn contains(pattern: &str) -> SearchCondition {
        let value = ConditionValue::Text { pattern: pattern.into(), match_case: false, whole_word: false };
        SearchCondition { field: ConditionField::Text, op: ConditionOp::Contains, value }
    }

    fn filled(hex: &str) -> SearchCondition {
        let value = ConditionValue::Color { color: Color::from_hex(hex), tolerance: 0.0 };
        SearchCondition { field: ConditionField::FillColor, op: ConditionOp::Is, value }
    }

    fn named(name: &str) -> SearchCondition {
        SearchCondition { field: ConditionField::Name, op: ConditionOp::Equals, value: ConditionValue::Name { value: name.into() } }
    }

    fn joined(conditions: Vec<SearchCondition>, joiner: LogicOp) -> SearchQuery {
        SearchQuery { joiners: vec![joiner; conditions.len() - 1], conditions, ..Default::default() }
    }

    const RED: &str = "#ff0000";
    const BLUE: &str = "#0000ff";

    #[test]
    fn an_overlapping_hit_can_pass_the_style_filter() {
        let (mut s, id) = text_of_runs(&[("a", BLUE, 12.0), ("a", RED, 12.0), ("a", RED, 20.0)]);
        let query = joined(vec![contains("aa"), filled(RED)], LogicOp::And);
        let mut ranges = None;
        find_matches(&s, &query, "edit.search", |info| ranges = info.text_ranges).unwrap();
        assert_eq!(ranges, Some(vec![(1, 3)]));
        let result = execute_search_replace(&mut s, &query, &ReplaceAction::Text("X".into())).unwrap();
        assert_eq!(result, SearchReplaceResult { matched: 1, updated: 1, skipped: 0 });
        assert_eq!(plain_text(&s, id), "aX");
    }

    #[test]
    fn text_only_contains_keeps_nonoverlapping_byte_ranges() {
        for (text, pattern, expected) in [("aaaa", "aa", vec![(0, 2), (2, 4)]), ("🙂ÉK靴", "ék靴", vec![(4, 12)])] {
            let (s, _) = text_of_runs(&[(text, RED, 12.0)]);
            let query = joined(vec![contains(pattern)], LogicOp::And);
            let mut ranges = None;
            find_matches(&s, &query, "edit.search", |info| ranges = info.text_ranges).unwrap();
            assert_eq!(ranges, Some(expected));
        }
    }

    #[test]
    fn a_rejected_object_condition_prevents_text_scans_in_its_group() {
        let (s, id) = text_of_runs(&[("aaa", RED, 12.0)]);
        let doc = &s.doc().unwrap().doc;
        let node = doc.node(id).unwrap();
        let condition = SearchCondition { op: ConditionOp::Regex, ..contains("a") };
        let budget = Rc::new(Cell::new(REGEX_TIME));
        for conditions in [[condition.clone(), named("Other")], [named("Other"), condition.clone()]] {
            let group: Vec<_> = conditions.iter().map(|cond| compile_condition(cond, &budget, "edit.search").unwrap()).collect();
            let mut hits = [Vec::new(), Vec::new()];
            let mut scans = 0;
            let matched = collect_group_hits(node, &group, true, doc.color_mode, false, &mut hits, |_| {
                scans += 1;
                vec![(0, 1)]
            });
            assert!(!matched);
            assert_eq!(scans, 0);
        }
    }

    #[test]
    fn whole_word_checks_only_characters_outside_a_hit() {
        for (op, pattern) in [(ConditionOp::Regex, r"C\+\+"), (ConditionOp::Regex, r"(?x) C \+\+ # comment"), (ConditionOp::Contains, "C++")] {
            let value = ConditionValue::Text { pattern: pattern.into(), match_case: true, whole_word: true };
            let query = joined(vec![SearchCondition { field: ConditionField::Text, op, value }], LogicOp::And);
            let (s, _) = text_of_runs(&[("C++ code C++x xC++ C++\u{301}", RED, 12.0)]);
            let mut ranges = None;
            find_matches(&s, &query, "edit.search", |info| ranges = info.text_ranges).unwrap();
            assert_eq!(ranges, Some(vec![(0, 3)]));
            let (s, _) = text_of_runs(&[("C++x", RED, 12.0)]);
            assert!(evaluate_query(&s, &query).unwrap().is_empty());
        }
    }

    #[test]
    fn replacing_an_unpainted_stroke_restores_the_set_stroke_width() {
        let (mut s, target, reference, _, _) = setup_doc();
        let query = joined(vec![named("Hero Rect")], LogicOp::And);
        execute_search_replace(&mut s, &query, &ReplaceAction::StrokeColor(None)).unwrap();
        s.execute("paint.setStroke", &json!({"ids": [reference.0], "none": true})).unwrap();

        let result = s.execute("edit.findReplace", &json!({"query": query, "replace": {"kind": "strokeColor", "value": RED}})).unwrap();
        assert_eq!(result, json!({"matched": 1, "updated": 1, "skipped": 0}));
        s.execute("paint.setStroke", &json!({"ids": [reference.0], "color": RED})).unwrap();
        let doc = &s.doc().unwrap().doc;
        let (paint, width) = stroke_of(doc.node(target).unwrap());
        assert!(width > 0.0);
        assert_eq!((paint, width), stroke_of(doc.node(reference).unwrap()));
    }

    #[test]
    fn shape_replacement_skips_a_group_containing_a_live_graph() {
        let (mut s, template, sibling, _, _) = setup_doc();
        let graph =
            s.execute("graph.create", &json!({"type": "column", "x": 20, "y": 20, "width": 200, "height": 140})).unwrap()["id"].as_u64().unwrap();
        s.execute("graph.setData", &json!({"id": graph, "rows": [[10], [20]]})).unwrap();
        let group = s.execute("object.group", &json!({"ids": [graph, sibling.0]})).unwrap()["id"].as_u64().unwrap();
        s.execute("object.setProps", &json!({"ids": [group], "name": "Graph container"})).unwrap();

        let query = joined(vec![named("Graph container")], LogicOp::And);
        let result = execute_search_replace(&mut s, &query, &ReplaceAction::Shape(template.0)).unwrap();
        assert_eq!(result, SearchReplaceResult { matched: 1, updated: 0, skipped: 1 });
        let doc = &s.doc().unwrap().doc;
        assert_eq!(doc.parent_of(NodeId(graph)), Some(NodeId(group)));
        assert!(doc.node(NodeId(graph)).unwrap().extras().graph.is_some());
    }

    #[test]
    fn invalid_path_bounds_are_errors_for_both_operators() {
        let (s, _, _, _, _) = setup_doc();
        for op in [ConditionOp::Is, ConditionOp::IsNot] {
            for filter in [
                PathSubFilter::PointCount { min: Some(5), max: Some(2) },
                PathSubFilter::Length { min: Some(30.0), max: Some(10.0) },
                PathSubFilter::Length { min: Some(-1.0), max: None },
                PathSubFilter::Length { min: None, max: Some(-1.0) },
                PathSubFilter::Length { min: Some(f64::NAN), max: None },
                PathSubFilter::Length { min: None, max: Some(f64::INFINITY) },
            ] {
                let condition = SearchCondition { field: ConditionField::Type, op, value: ConditionValue::Path { value: filter } };
                let query = joined(vec![condition], LogicOp::And);
                assert!(evaluate_query(&s, &query).is_err(), "{query:?}");
            }
        }
    }

    /// A misspelled bound would leave the range open and change more paths than the query asks for.
    #[test]
    fn a_misspelled_key_and_an_empty_font_change_nothing() {
        let (mut s, target, _, _, _) = setup_doc();
        let before = s.doc().unwrap().doc.node(target).unwrap().clone();
        let length = json!({"field": "type", "op": "is", "value": {"kind": "path", "value": {"mode": "length", "minn": 50}}});
        let name = json!({"field": "name", "op": "equals", "value": {"kind": "name", "value": "Hero Rect"}});
        for (condition, replace) in [
            (length, json!({"kind": "opacity", "value": 50})),
            (name.clone(), json!({"kind": "fillColor", "value": {"swatch": "Black", "tnt": 50}})),
            (name, json!({"kind": "font", "value": " "})),
        ] {
            let params = json!({"query": {"conditions": [condition]}, "replace": replace});
            assert!(s.execute("edit.findReplace", &params).is_err(), "{params}");
        }
        assert_eq!(*s.doc().unwrap().doc.node(target).unwrap(), before);
    }

    #[test]
    fn an_unknown_key_of_a_replacement_is_an_error_that_names_it() {
        for (key, replace) in [
            ("tnt", json!({"kind": "fillSwatch", "value": {"swatch": "Ink", "tnt": 50}})),
            ("tnt", json!({"kind": "strokeSwatch", "value": {"swatch": "Ink", "tnt": 50}})),
            ("tnt", json!({"kind": "fillColor", "value": {"swatch": "Ink", "tnt": 50}})),
            ("tnt", json!({"kind": "strokeColor", "value": {"swatch": "Ink", "tnt": 50}})),
            ("tint", json!({"kind": "fillColor", "value": {"swatch": "Ink"}, "tint": 50})),
            ("unit", json!({"kind": "strokeWeight", "value": 2, "unit": "mm"})),
            ("alpha", json!({"kind": "fillColor", "value": {"model": "rgb", "r": 1, "g": 0, "b": 0, "alpha": 0}})),
        ] {
            let error = serde_json::from_value::<ReplaceAction>(replace.clone()).unwrap_err().to_string();
            assert!(error.contains(key), "{replace}: {error}");
        }
        let ink = |tint| ReplaceAction::StrokeSwatch { swatch: "Ink".into(), tint };
        for kind in ["strokeSwatch", "strokeColor"] {
            let read = |value: Value| serde_json::from_value::<ReplaceAction>(json!({"kind": kind, "value": value})).unwrap();
            assert_eq!(read(json!({"swatch": "Ink"})), ink(None), "{kind}");
            assert_eq!(read(json!({"swatch": "Ink", "tint": 50})), ink(Some(50.0)), "{kind}");
        }
    }

    #[test]
    fn an_unknown_key_of_a_query_is_an_error_that_names_it() {
        let (mut s, target, _, _, _) = setup_doc();
        let name = json!({"field": "name", "op": "equals", "value": {"kind": "name", "value": "Hero Rect"}});
        let valued = |field: &str, op: &str, value: Value| json!({"conditions": [{"field": field, "op": op, "value": value}]});
        for (key, query) in [
            ("includeLocked", json!({"conditions": [name], "includeLocked": true})),
            ("ids", json!({"conditions": [name], "scope": {"kind": "selection", "ids": [target.0]}})),
            ("matchCase", json!({"conditions": [{"field": "name", "op": "equals", "value": name["value"], "matchCase": true}]})),
            ("matchcase", valued("text", "contains", json!({"kind": "text", "pattern": "hello", "matchcase": true}))),
            ("tolerence", valued("fillColor", "near", json!({"kind": "color", "color": "#e53935", "tolerence": 1}))),
            ("k", valued("fillColor", "is", json!({"kind": "color", "color": {"gray": 0.5, "k": 1}}))),
            ("unit", valued("strokeWeight", "eq", json!({"kind": "number", "value": 3, "unit": "mm"}))),
            ("closed", valued("type", "is", json!({"kind": "path", "value": {"mode": "all", "closed": true}}))),
        ] {
            let error = s.execute("edit.search", &json!({"query": query})).unwrap_err().to_string();
            assert!(error.contains(&format!("`{key}`")) || error.contains(&format!("\"{key}\"")), "{query}: {error}");
        }
        let all = valued("type", "is", json!({"kind": "path", "value": {"mode": "all"}}));
        assert_eq!(s.execute("edit.search", &json!({"query": all})).unwrap()["matched"], 2);
        for color in [json!({"model": "gray", "k": 0.5}), json!({"model": "lab", "l": 50, "a": 10, "b": -20})] {
            let near = valued("fillColor", "near", json!({"kind": "color", "color": color, "tolerance": 0}));
            assert_eq!(s.execute("edit.search", &json!({"query": near})).unwrap()["matched"], 0, "{color}");
        }
        // The keys of the query can stand beside `index`.
        let found = s.execute("edit.searchSelect", &json!({"conditions": [name], "index": 0})).unwrap();
        assert_eq!(found["selectedId"], target.0);
    }

    #[test]
    fn replacement_references_are_checked_even_when_nothing_matches() {
        let (mut s, _, _, _, _) = setup_doc();
        let query = joined(vec![named("No object by this name")], LogicOp::And);
        let swatch = ReplaceAction::FillSwatch { swatch: "No swatch by this name".into(), tint: None };
        let error = execute_search_replace(&mut s, &query, &swatch).unwrap_err();
        assert!(error.to_string().contains("replacement swatch"));
        let error = execute_search_replace(&mut s, &query, &ReplaceAction::Shape(u64::MAX)).unwrap_err();
        assert!(error.to_string().contains("template object"));
    }

    #[test]
    fn replacement_none_returns_the_match_count_without_editing() {
        let (mut s, _, _, _, _) = setup_doc();
        let query = joined(vec![contains("hello")], LogicOp::And);
        let before = s.doc().unwrap().history.undo.len();
        let result = execute_search_replace(&mut s, &query, &ReplaceAction::None).unwrap();
        assert_eq!(result, SearchReplaceResult { matched: 2, updated: 0, skipped: 0 });
        assert_eq!(s.doc().unwrap().history.undo.len(), before);
    }

    #[test]
    fn a_non_path_template_skips_a_member_of_an_isolated_compound() {
        let (mut s, target, sibling, template, _) = setup_doc();
        s.execute("select.set", &json!({"ids": [target.0, sibling.0]})).unwrap();
        let compound = s.execute("object.compoundPath.make", &json!({})).unwrap()["id"].as_u64().unwrap();
        s.execute("object.isolate", &json!({"id": compound})).unwrap();
        let query = joined(vec![named("Hero Rect")], LogicOp::And);

        let result = execute_search_replace(&mut s, &query, &ReplaceAction::Shape(template.0)).unwrap();
        assert_eq!(result, SearchReplaceResult { matched: 1, updated: 0, skipped: 1 });
        let doc = &s.doc().unwrap().doc;
        assert_eq!(doc.parent_of(target), Some(NodeId(compound)));
        assert!(doc.node(target).unwrap().path_data().is_some());
    }

    #[test]
    fn search_rejects_an_artboard_index_missing_from_the_document() {
        let (mut s, _, _, _, _) = setup_doc();
        let mut query = joined(vec![contains("hello")], LogicOp::And);
        query.scope = SearchScope::Artboard(s.doc().unwrap().doc.artboards.len());
        let error = s.execute("edit.search", &json!({"query": query})).unwrap_err();
        assert!(error.to_string().contains("no artboard at index"));
    }

    #[test]
    fn malformed_search_select_indices_leave_the_selection_unchanged() {
        let (mut s, selected, _, _, _) = setup_doc();
        s.execute("select.set", &json!({"ids": [selected.0]})).unwrap();
        let query = joined(vec![contains("hello")], LogicOp::And);
        for index in [json!(-1), json!(0.5), json!("0")] {
            let error = s.execute("edit.searchSelect", &json!({"query": query, "index": index})).unwrap_err();
            assert!(error.to_string().contains("non-negative integer"));
            assert_eq!(s.doc().unwrap().selection.objects, vec![selected]);
        }
    }

    #[test]
    fn an_or_branch_that_matches_the_object_replaces_its_whole_text() {
        for other in [filled(RED), contains("foo")] {
            let (mut s, id) = text_of_runs(&[("foo ", RED, 12.0), ("bar", BLUE, 12.0)]);
            s.execute("object.setProps", &json!({"ids": [id.0], "name": "Target"})).unwrap();
            let query = joined(vec![named("Target"), other], LogicOp::Or);
            let replaced = execute_search_replace(&mut s, &query, &ReplaceAction::Text("X".into())).unwrap();
            assert_eq!(replaced, SearchReplaceResult { matched: 1, updated: 1, skipped: 0 });
            assert_eq!(plain_text(&s, id), "X");
        }
    }

    #[test]
    fn a_hit_over_several_runs_of_the_searched_style_matches() {
        let (mut s, id) = text_of_runs(&[("He", RED, 12.0), ("llo", RED, 20.0), (" Hello", BLUE, 12.0)]);
        let query = joined(vec![contains("Hello"), filled(RED)], LogicOp::And);
        assert_eq!(evaluate_query(&s, &query).unwrap(), vec![id]);
        execute_search_replace(&mut s, &query, &ReplaceAction::Text("Bye".into())).unwrap();
        assert_eq!(plain_text(&s, id), "Bye Hello");

        let (s, _) = text_of_runs(&[("He", RED, 12.0), ("llo", BLUE, 12.0)]);
        assert_eq!(evaluate_query(&s, &query).unwrap(), vec![], "half of the hit is blue");
    }

    #[test]
    fn a_negated_style_in_a_text_group_checks_only_the_runs_the_hit_touches() {
        let not_blue = SearchCondition { op: ConditionOp::IsNot, ..filled(BLUE) };
        let query = joined(vec![contains("Hello"), not_blue.clone()], LogicOp::And);
        let (s, id) = text_of_runs(&[("Hel", RED, 12.0), ("lo", RED, 12.0), (" there", BLUE, 12.0)]);
        assert_eq!(evaluate_query(&s, &query).unwrap(), vec![id]);
        let style_only = joined(vec![not_blue], LogicOp::And);
        assert!(evaluate_query(&s, &style_only).unwrap().is_empty());

        let (s, _) = text_of_runs(&[("Hel", RED, 12.0), ("lo", BLUE, 12.0), (" there", RED, 12.0)]);
        assert!(evaluate_query(&s, &query).unwrap().is_empty());
    }

    #[test]
    fn an_empty_run_neither_blocks_a_hit_nor_matches_on_its_own() {
        let (s, id) = text_of_runs(&[("He", RED, 12.0), ("", BLUE, 12.0), ("llo", RED, 12.0)]);
        let hello_in = |color| joined(vec![contains("Hello"), filled(color)], LogicOp::And);
        assert_eq!(evaluate_query(&s, &hello_in(RED)).unwrap(), vec![id]);
        assert_eq!(evaluate_query(&s, &joined(vec![filled(BLUE)], LogicOp::And)).unwrap(), vec![], "no blue text shows");
    }

    /// An empty run with the excluded style does not rule out text that shows none of it. In empty text the runs count.
    #[test]
    fn a_negated_style_alone_ignores_the_empty_runs_of_text() {
        let not_blue = SearchCondition { op: ConditionOp::IsNot, ..filled(BLUE) };
        let not_20_pt = SearchCondition { field: ConditionField::FontSize, op: ConditionOp::Ne, value: ConditionValue::Number { value: 20.0 } };
        for condition in [not_blue, not_20_pt] {
            let query = joined(vec![condition], LogicOp::And);
            let (s, id) = text_of_runs(&[("He", RED, 12.0), ("", BLUE, 20.0), ("llo", RED, 12.0)]);
            assert_eq!(evaluate_query(&s, &query).unwrap(), vec![id], "{query:?}");
            let (s, _) = text_of_runs(&[("He", RED, 12.0), ("llo", BLUE, 20.0)]);
            assert_eq!(evaluate_query(&s, &query).unwrap(), vec![], "{query:?}");
            let (s, _) = text_of_runs(&[("", BLUE, 20.0)]);
            assert_eq!(evaluate_query(&s, &query).unwrap(), vec![], "{query:?}: empty text");
        }
    }

    #[test]
    fn text_put_in_place_of_an_inline_graphic_is_plain_text() {
        for (replacement, text) in [("X", "aXb"), ("", "ab")] {
            let mut s = Session::new();
            s.execute("file.new", &json!({"width": 400, "height": 300})).unwrap();
            let shape = s.execute("shape.rectangle", &json!({"x": 0, "y": 0, "width": 20, "height": 20})).unwrap();
            s.execute("symbol.new", &json!({"ids": [shape["id"]], "name": "Dot"})).unwrap();
            let made = s.execute("text.create", &json!({"x": 10, "y": 50, "text": "ab"})).unwrap();
            let id = NodeId(made["id"].as_u64().unwrap());
            s.execute("text.insertInline", &json!({"id": id.0, "at": 1, "symbol": "Dot"})).unwrap();
            // The leading makes room for the graphic.
            s.edit("Set Leading", |d, _| {
                let Some(NodeKind::Text(t)) = d.node_mut(id).map(|n| &mut n.kind) else { panic!("expected text") };
                t.runs.iter_mut().filter(|run| run.inline.is_some()).for_each(|run| run.style.leading = Some(80.0));
                refresh_bounds(t);
                Ok(())
            })
            .unwrap();
            let graphics = |s: &Session| {
                let NodeKind::Text(t) = &s.doc().unwrap().doc.node(id).unwrap().kind else { panic!("expected text") };
                let count = |which: fn(&TextRun) -> bool| t.runs.iter().filter(|run| which(run)).count();
                (count(|run| run.inline.is_some()), count(|run| run.style.leading == Some(80.0)))
            };
            assert_eq!(graphics(&s), (1, 1));

            let value = ConditionValue::Text { pattern: "\u{fffc}".into(), match_case: false, whole_word: false };
            let query = joined(vec![SearchCondition { field: ConditionField::Text, op: ConditionOp::Regex, value }], LogicOp::And);
            let result = execute_search_replace(&mut s, &query, &ReplaceAction::Text(replacement.into())).unwrap();
            assert_eq!(result, SearchReplaceResult { matched: 1, updated: 1, skipped: 0 });
            assert_eq!((plain_text(&s, id).as_str(), graphics(&s)), (text, (0, 0)));
        }
    }

    /// The copy of a symbol set takes the Symbol Set Density of the template under the id of the object it replaces, and
    /// leaves no record of the ids it had before.
    #[test]
    fn shape_replacement_takes_the_density_of_the_templates_symbol_set() {
        let mut s = Session::new();
        s.execute("file.new", &json!({"width": 400, "height": 300})).unwrap();
        let shape = s.execute("shape.rectangle", &json!({"x": 0, "y": 0, "width": 20, "height": 20})).unwrap();
        s.execute("symbol.new", &json!({"ids": [shape["id"]], "name": "Dot"})).unwrap();
        s.select(|_, sel| sel.clear()).unwrap();
        let sprayed = s.execute("symbol.spray", &json!({"name": "Dot", "points": [[100, 100], [160, 100]], "radius": 4})).unwrap();
        let template = NodeId(sprayed["id"].as_u64().unwrap());
        s.execute("select.set", &json!({"ids": [template.0]})).unwrap();
        s.execute("edit.copy", &json!({})).unwrap();
        s.execute("edit.pasteInPlace", &json!({})).unwrap();
        let [target] = s.doc().unwrap().selection.objects[..] else { panic!("one pasted set") };
        assert_ne!(target, template);
        s.edit("Set Densities", |d, _| {
            d.unknown.insert(Document::SYMBOL_SET_DENSITY_KEY.into(), json!({ template.0.to_string(): 2.0, target.0.to_string(): 9.0 }));
            Ok(())
        })
        .unwrap();

        let group =
            SearchCondition { field: ConditionField::Type, op: ConditionOp::Is, value: ConditionValue::ObjectType { value: ObjectKind::Group } };
        let query = SearchQuery { scope: SearchScope::Selection, roots: Some(vec![target.0]), ..joined(vec![group], LogicOp::And) };
        // The set is in the same place, so the second time nothing is left to change.
        for updated in [1, 0] {
            let result = execute_search_replace(&mut s, &query, &ReplaceAction::Shape(template.0)).unwrap();
            assert_eq!(result, SearchReplaceResult { matched: 1, updated, skipped: 0 });
            let densities = &s.doc().unwrap().doc.unknown[Document::SYMBOL_SET_DENSITY_KEY];
            assert_eq!(densities, &json!({ template.0.to_string(): 2.0, target.0.to_string(): 2.0 }));
        }
    }

    /// An object whose opacity mask has the same art as that of a replaced one keeps the ids and the density of
    /// that art, also when the art of the replaced one has moved since. An object that is the same as the template
    /// keeps its ids too.
    #[test]
    fn shape_replacement_leaves_a_mask_that_another_object_shares() {
        for (moved, same) in [(false, false), (true, false), (false, true), (true, true)] {
            let mut s = Session::new();
            s.execute("file.new", &json!({"width": 400, "height": 300})).unwrap();
            let [template, target, other] = [10, 100, 200]
                .map(|x| NodeId(s.execute("shape.rectangle", &json!({"x": x, "y": 10, "width": 40, "height": 40})).unwrap()["id"].as_u64().unwrap()));
            let mask_art = |s: &Session, id: NodeId| s.doc().unwrap().doc.node(id).unwrap().extras().mask.as_ref().unwrap().art.clone();
            s.edit("Set Masks", |d, _| {
                let (own, shared) = (d.alloc_id(), d.alloc_id());
                for (set, ids) in [(own, &[template][..]), (shared, &[target, other][..])] {
                    let mask = vectorcraft_doc::OpacityMask::new(Node::group(set, vec![]), true);
                    for id in ids {
                        d.node_mut(*id).unwrap().extras_mut().mask = Some(Box::new(mask.clone()));
                    }
                }
                let record = json!({ own.0.to_string(): 2.0, shared.0.to_string(): if same { 2.0 } else { 9.0 } });
                d.unknown.insert(Document::SYMBOL_SET_DENSITY_KEY.into(), record);
                Ok(())
            })
            .unwrap();
            if moved {
                s.execute("object.move", &json!({"ids": [target.0], "dx": 5, "dy": 5})).unwrap();
            }
            assert_eq!(std::sync::Arc::ptr_eq(&mask_art(&s, target), &mask_art(&s, other)), !moved);
            let (own, shared) = (mask_art(&s, template).id, mask_art(&s, other).id);
            assert_eq!(mask_art(&s, target).id, shared);

            let value = ConditionValue::ObjectType { value: ObjectKind::Path };
            let path = SearchCondition { field: ConditionField::Type, op: ConditionOp::Is, value };
            let query = SearchQuery { scope: SearchScope::Selection, roots: Some(vec![target.0]), ..joined(vec![path], LogicOp::And) };
            let steps = s.doc().unwrap().history.undo.len();
            let result = execute_search_replace(&mut s, &query, &ReplaceAction::Shape(template.0)).unwrap();
            assert_eq!(result, SearchReplaceResult { matched: 1, updated: usize::from(!same), skipped: 0 }, "moved: {moved}");
            assert_eq!(s.doc().unwrap().history.undo.len(), steps + usize::from(!same), "moved: {moved}");
            let copied = mask_art(&s, target).id;
            if same {
                assert_eq!(copied, shared, "moved: {moved}: nothing changed");
                continue;
            }
            assert!(copied != own && copied != shared, "moved: {moved}: the copy has mask art of its own");
            assert_eq!(mask_art(&s, other).id, shared, "moved: {moved}");
            let densities = &s.doc().unwrap().doc.unknown[Document::SYMBOL_SET_DENSITY_KEY];
            let want = json!({ own.0.to_string(): 2.0, shared.0.to_string(): 9.0, copied.0.to_string(): 2.0 });
            assert_eq!(densities, &want, "moved: {moved}");
        }
    }

    /// Two objects in a replaced group whose opacity masks have the same art each take the density of the template's
    /// mask at the same place. The masks stay as they are when both have that density already.
    #[test]
    fn shape_replacement_compares_the_density_of_each_mask_that_shares_its_art() {
        for (own, changed) in [([9.0, 2.0], true), ([2.0, 9.0], true), ([9.0, 9.0], false)] {
            let mut s = Session::new();
            s.execute("file.new", &json!({"width": 400, "height": 300})).unwrap();
            let [template, target] = [10, 210].map(|x| {
                let parts = [x, x + 50].map(|x| {
                    let made = s.execute("shape.rectangle", &json!({"x": x, "y": 10, "width": 40, "height": 40})).unwrap();
                    NodeId(made["id"].as_u64().unwrap())
                });
                s.execute("select.set", &json!({"ids": parts.map(|id| id.0)})).unwrap();
                let group = s.execute("object.group", &json!({})).unwrap();
                (NodeId(group["id"].as_u64().unwrap()), parts)
            });
            s.edit("Set Masks", |d, _| {
                let sets = [d.alloc_id(), d.alloc_id()];
                let shared = d.alloc_id();
                let [first, second, both] = [sets[0], sets[1], shared].map(|set| vectorcraft_doc::OpacityMask::new(Node::group(set, vec![]), true));
                for (id, mask) in template.1.into_iter().zip([first, second]).chain(target.1.map(|id| (id, both.clone()))) {
                    d.node_mut(id).unwrap().extras_mut().mask = Some(Box::new(mask));
                }
                let record = json!({ sets[0].0.to_string(): own[0], sets[1].0.to_string(): own[1], shared.0.to_string(): 9.0 });
                d.unknown.insert(Document::SYMBOL_SET_DENSITY_KEY.into(), record);
                Ok(())
            })
            .unwrap();
            let masks = |s: &Session| target.1.map(|id| s.doc().unwrap().doc.node(id).unwrap().extras().mask.as_ref().unwrap().art.id);
            let densities = |s: &Session| {
                let record = &s.doc().unwrap().doc.unknown[Document::SYMBOL_SET_DENSITY_KEY];
                masks(s).map(|id| record[id.0.to_string()].clone())
            };
            let shared = masks(&s);
            assert_eq!(shared[0], shared[1]);
            assert_eq!(densities(&s), [json!(9.0), json!(9.0)]);

            let value = ConditionValue::ObjectType { value: ObjectKind::Group };
            let group = SearchCondition { field: ConditionField::Type, op: ConditionOp::Is, value };
            let query = SearchQuery { scope: SearchScope::Selection, roots: Some(vec![target.0.0]), ..joined(vec![group], LogicOp::And) };
            // The second time nothing is left to change.
            for updated in [usize::from(changed), 0] {
                let steps = s.doc().unwrap().history.undo.len();
                let result = execute_search_replace(&mut s, &query, &ReplaceAction::Shape(template.0.0)).unwrap();
                assert_eq!(result, SearchReplaceResult { matched: 1, updated, skipped: 0 }, "{own:?}");
                assert_eq!(s.doc().unwrap().history.undo.len(), steps + updated, "{own:?}");
                assert_eq!(densities(&s), own.map(|density| json!(density)), "{own:?}");
                let now = masks(&s);
                assert_eq!((now[0] != now[1], now == shared), (changed, !changed), "{own:?}: {now:?}");
            }
        }
    }

    #[test]
    fn neighboring_runs_of_the_searched_style_are_replaced_as_one() {
        let (mut s, id) = text_of_runs(&[("He", RED, 12.0), ("llo", RED, 20.0), (" there", BLUE, 12.0)]);
        execute_search_replace(&mut s, &joined(vec![filled(RED)], LogicOp::And), &ReplaceAction::Text("Bye".into())).unwrap();
        assert_eq!(plain_text(&s, id), "Bye there");
    }

    #[test]
    fn paragraph_breaks_put_in_keep_the_same_attributes_wherever_the_runs_end() {
        let one_run = [("a\nb\nc", RED, 12.0)];
        let run_per_paragraph = [("a\n", RED, 12.0), ("b\n", BLUE, 12.0), ("c", RED, 12.0)];
        for runs in [&one_run[..], &run_per_paragraph[..]] {
            let (mut s, id) = text_of_runs(runs);
            s.edit("Set Indents", |d, _| {
                let Some(NodeKind::Text(t)) = d.node_mut(id).map(|n| &mut n.kind) else { panic!("expected text") };
                let base = t.para.clone();
                t.set_paragraph_styles([1.0, 2.0, 3.0].map(|left_indent| ParaStyle { left_indent, ..base.clone() }).to_vec());
                Ok(())
            })
            .unwrap();
            let value = ConditionValue::Text { pattern: "\\n.".into(), match_case: false, whole_word: false };
            let query = joined(vec![SearchCondition { field: ConditionField::Text, op: ConditionOp::Regex, value }], LogicOp::And);

            let result = execute_search_replace(&mut s, &query, &ReplaceAction::Text("\nX\n".into())).unwrap();
            assert_eq!(result, SearchReplaceResult { matched: 1, updated: 1, skipped: 0 });
            assert_eq!(plain_text(&s, id), "a\nX\n\nX\n");
            let NodeKind::Text(t) = &s.doc().unwrap().doc.node(id).unwrap().kind else { panic!("expected text") };
            let indents: Vec<f64> = t.paragraph_styles().iter().map(|p| p.left_indent).collect();
            assert_eq!(indents, [1.0, 1.0, 1.0, 2.0, 2.0], "{} runs", runs.len());
        }
    }

    #[test]
    fn a_style_replacement_changes_only_the_runs_with_a_text_hit() {
        let (mut s, id) = text_of_runs(&[("foo", RED, 12.0), (" - ", BLUE, 12.0), ("bar", RED, 12.0)]);
        let query = joined(vec![contains("foo"), filled(RED)], LogicOp::And);
        execute_search_replace(&mut s, &query, &ReplaceAction::FontSize(30.0)).unwrap();
        assert_eq!(sized_runs(&s, id), [("foo".to_owned(), 30.0), (" - ".to_owned(), 12.0), ("bar".to_owned(), 12.0)]);
    }

    #[test]
    fn five_conditions_join_and_before_or() {
        let (mut s, r1, ..) = setup_doc();
        let conditions = vec![named("Hero Rect"), contains("no such text"), named("no such name"), named("Hero Rect"), filled("#e53935")];
        let mut query = SearchQuery { joiners: vec![LogicOp::And, LogicOp::Or, LogicOp::Or, LogicOp::And], conditions, ..Default::default() };
        assert_eq!(evaluate_query(&s, &query).unwrap(), vec![r1]);
        let found = s.execute("edit.search", &json!({ "query": query })).unwrap();
        assert_eq!(found["ids"], json!([r1.0]));
        query.joiners[2] = LogicOp::And;
        assert_eq!(evaluate_query(&s, &query).unwrap(), vec![]);

        let stated = format!("1 to {MAX_CONDITIONS} conditions");
        for id in ["edit.search", "edit.findReplace"] {
            let spec = crate::cmd::command_specs().iter().find(|spec| spec.id == id).unwrap();
            assert!(spec.params.contains(&stated), "{id} states the limit");
        }
    }

    #[test]
    fn an_rgb_replacement_in_a_cmyk_document_is_stored_as_set_fill_stores_it() {
        let mut s = Session::new();
        s.execute("file.new", &json!({"width": 400, "height": 300, "colorMode": "cmyk"})).unwrap();
        let ids = [10, 100].map(|x| {
            let made = s.execute("shape.rectangle", &json!({"x": x, "y": 10, "width": 30, "height": 30})).unwrap();
            made["id"].as_u64().unwrap()
        });
        s.execute("object.setProps", &json!({"ids": [ids[0]], "name": "Target"})).unwrap();
        s.execute("paint.setFill", &json!({"ids": [ids[1]], "color": "#2050a0"})).unwrap();
        let query = joined(vec![named("Target")], LogicOp::And);
        execute_search_replace(&mut s, &query, &ReplaceAction::FillColor(Color::from_hex("#2050a0"))).unwrap();
        let [replaced, set] = ids.map(|id| s.doc().unwrap().doc.node(NodeId(id)).unwrap().appearance.fill_paint());
        assert!(matches!(set.color(), Some(Color::Cmyk { .. })));
        assert_eq!(replaced, set);
    }

    #[test]
    fn a_swatch_tint_that_is_not_a_number_is_an_error() {
        let read = |tint: Value| serde_json::from_value::<ReplaceAction>(json!({"kind": "fillColor", "value": {"swatch": "Ink", "tint": tint}}));
        assert!(read(json!("50")).is_err());
        assert_eq!(read(json!(50)).unwrap(), ReplaceAction::FillSwatch { swatch: "Ink".into(), tint: Some(50.0) });
        assert_eq!(read(Value::Null).unwrap(), ReplaceAction::FillSwatch { swatch: "Ink".into(), tint: None });
    }

    #[test]
    fn a_regex_that_runs_out_of_time_is_an_error_and_not_a_partial_result() {
        let timed = |time| {
            let left = Rc::new(Cell::new(time));
            (TimedRegex { regex: compile_text_regex("a", true, false).unwrap(), left: Rc::clone(&left) }, left)
        };
        let (regex, left) = timed(Duration::ZERO);
        assert!(regex.ranges("aaa").is_empty());
        assert!(check_regex_time(&left, "edit.search").is_err());
        let budget = Duration::from_secs(1);
        let (regex, left) = timed(budget);
        assert_eq!(regex.ranges_with_elapsed("aaa", || budget), [(0, 1)]);
        assert!(check_regex_time(&left, "edit.search").is_err());
        let (regex, left) = timed(budget);
        assert!(regex.ranges_with_elapsed("zzz", || budget).is_empty());
        assert!(check_regex_time(&left, "edit.search").is_err(), "a text without a match takes time too");
        let (regex, left) = timed(Duration::from_secs(3600));
        assert_eq!(regex.ranges("aaa"), [(0, 1), (1, 2), (2, 3)]);
        check_regex_time(&left, "edit.search").unwrap();
    }

    #[test]
    fn the_regexes_of_a_query_share_their_time() {
        let left = Rc::new(Cell::new(REGEX_TIME));
        let condition = SearchCondition { op: ConditionOp::Regex, ..contains("a") };
        let regexes: Vec<CompiledCond> = (0..2).map(|_| compile_condition(&condition, &left, "edit.search").unwrap()).collect();
        left.set(Duration::ZERO);
        for cond in &regexes {
            let CompiledCond::Text { regex: Some(regex), .. } = cond else { panic!("expected a regex") };
            assert!(regex.left.get().is_zero());
        }
    }

    #[test]
    fn a_regex_that_compiles_too_large_is_an_error() {
        assert!(validate_text_regex(r"((\w{100}){100}){100}", false, false).is_err());
        validate_text_regex(r"\w{3,8}@\w+", false, true).unwrap();
        assert!(validate_text_regex("a)|(b", false, true).is_err(), "the whole word form must not balance the parentheses");
    }

    #[test]
    fn reused_ids_keep_the_matches_of_a_blend_inside_a_group() {
        let mut s = Session::new();
        s.execute("file.new", &json!({"width": 400, "height": 300})).unwrap();
        // A blend of two live rectangles stores no matches: its steps are live rectangles.
        s.execute("shape.polygon", &json!({"cx": 30, "cy": 30, "radius": 20, "sides": 6})).unwrap();
        s.execute("shape.ellipse", &json!({"x": 100, "y": 10, "width": 30, "height": 30})).unwrap();
        s.execute("select.all", &json!({})).unwrap();
        s.execute("object.blend.make", &json!({})).unwrap();
        s.execute("select.all", &json!({})).unwrap();
        let group = NodeId(s.execute("object.group", &json!({})).unwrap()["id"].as_u64().unwrap());
        let mut doc = (*s.doc().unwrap().doc).clone();
        let source = doc.node(group).unwrap().clone();
        let target = doc.reid(&source);
        let mut copy = doc.reid(&source);
        reuse_replacement_ids(&source, &mut copy, &target, &HashSet::new(), &mut HashMap::new(), &mut HashMap::new());

        let blend = |group: &Node| {
            let NodeKind::Blend { children, spec } = &group.children().unwrap()[0].kind else { panic!("expected a blend") };
            ([children[0].id, children[1].id], spec.matches.clone())
        };
        let (keys, matches) = blend(&copy);
        assert_eq!(keys, blend(&target).0);
        assert_eq!(matches.iter().map(|pair| pair.keys).collect::<Vec<_>>(), [keys]);
        assert_eq!(matches[0].contours, blend(&source).1[0].contours);
    }

    /// New art takes the paints of the matches selected, as it does after `select.set`.
    #[test]
    fn selecting_matches_loads_their_paints_for_new_art() {
        let (mut s, red, _, _, _) = setup_doc();
        let blue = NodeId(s.execute("shape.rectangle", &json!({"x": 10, "y": 80, "width": 20, "height": 20})).unwrap()["id"].as_u64().unwrap());
        s.execute("paint.setFill", &json!({"ids": [blue.0], "color": BLUE})).unwrap();
        s.execute("object.setProps", &json!({"ids": [blue.0], "name": "Blue Box"})).unwrap();
        let query = joined(vec![named("Blue Box")], LogicOp::And);
        for index in [json!(0), Value::Null] {
            s.execute("select.set", &json!({"ids": [red.0]})).unwrap();
            assert_eq!(s.paint.fill.color().map(|c| c.to_hex()).as_deref(), Some("#e53935"));
            s.execute("edit.searchSelect", &json!({"query": query, "index": index})).unwrap();
            assert_eq!(s.doc().unwrap().selection.objects, [blue]);
            assert_eq!(s.paint.fill.color().map(|c| c.to_hex()).as_deref(), Some(BLUE), "index {index}");
        }
    }

    #[test]
    fn select_leaves_out_matches_that_are_locked_or_hidden() {
        let (mut s, ..) = setup_doc();
        let made = ["open", "locked", "hidden"].map(|_| {
            let made = s.execute("shape.rectangle", &json!({"x": 20, "y": 200, "width": 20, "height": 20})).unwrap();
            let id = made["id"].as_u64().unwrap();
            s.execute("object.setProps", &json!({"ids": [id], "name": "Same"})).unwrap();
            id
        });
        let [open, locked, hidden] = made;
        s.edit("Protect", |d, _| {
            d.node_mut(NodeId(locked)).unwrap().locked = true;
            d.node_mut(NodeId(hidden)).unwrap().visible = false;
            Ok(())
        })
        .unwrap();
        let query = SearchQuery { include_locked_hidden: true, ..joined(vec![named("Same")], LogicOp::And) };
        let all = s.execute("edit.searchSelect", &json!({ "query": query })).unwrap();
        assert_eq!((&all["ids"], &all["selectedIds"]), (&json!(made), &json!([open])));
        let one = s.execute("edit.searchSelect", &json!({ "query": query, "index": 1 })).unwrap();
        assert_eq!((&one["matched"], &one["selectedId"]), (&json!(3), &Value::Null));
        assert!(s.doc().unwrap().selection.objects.is_empty());
    }

    #[test]
    fn shape_replacement_remaps_clip_paint_bounds_to_copied_children() {
        let mut s = Session::new();
        s.execute("file.new", &json!({"width": 400, "height": 300})).unwrap();
        let clip_path = NodeId(s.execute("shape.rectangle", &json!({"x": 10, "y": 10, "width": 20, "height": 20})).unwrap()["id"].as_u64().unwrap());
        let clip = NodeId(s.execute("object.group", &json!({"ids": [clip_path.0]})).unwrap()["id"].as_u64().unwrap());
        s.edit("Make clipping child", |d, _| {
            d.node_mut(clip).unwrap().set_clips(true);
            Ok(())
        })
        .unwrap();
        let paint = NodeId(s.execute("shape.rectangle", &json!({"x": 40, "y": 10, "width": 20, "height": 20})).unwrap()["id"].as_u64().unwrap());
        let template = NodeId(s.execute("object.group", &json!({"ids": [clip.0, paint.0]})).unwrap()["id"].as_u64().unwrap());
        let target = NodeId(s.execute("shape.rectangle", &json!({"x": 100, "y": 10, "width": 40, "height": 40})).unwrap()["id"].as_u64().unwrap());
        let red = Color::from_hex("#ff0000").unwrap();
        s.execute("paint.setFill", &json!({"ids": [target.0], "color": "#ff0000"})).unwrap();
        s.edit("Set clip bounds metadata", |d, _| {
            d.node_mut(template).unwrap().extras_mut().clip_paint_bounds = Some(Box::new(ClipPaintBounds { clip, paint: vec![paint] }));
            Ok(())
        })
        .unwrap();
        let query = SearchQuery {
            conditions: vec![SearchCondition {
                field: ConditionField::FillColor,
                op: ConditionOp::Is,
                value: ConditionValue::Color { color: Some(red), tolerance: 0.0 },
            }],
            ..Default::default()
        };
        execute_search_replace(&mut s, &query, &ReplaceAction::Shape(template.0)).unwrap();
        let replacement = s.doc().unwrap().doc.node(target).unwrap();
        let bounds = replacement.clip_paint_bounds().expect("copied clip paint bounds stay attached");
        assert_ne!(bounds.clip, clip);
        assert_ne!(bounds.paint[0], paint);
        let mut copied_ids = Vec::new();
        replacement.walk(&mut |n| copied_ids.push(n.id));
        assert!(copied_ids.contains(&bounds.clip));
        assert!(copied_ids.contains(&bounds.paint[0]));
    }

    #[test]
    fn shape_replacement_remaps_internal_connector_bindings() {
        use vectorcraft_doc::connector::{Binding, Connector, Port, Route};

        let mut s = Session::new();
        s.execute("file.new", &json!({"width": 400, "height": 300})).unwrap();
        let left = NodeId(s.execute("shape.rectangle", &json!({"x": 10, "y": 10, "width": 20, "height": 20})).unwrap()["id"].as_u64().unwrap());
        let right = NodeId(s.execute("shape.rectangle", &json!({"x": 50, "y": 10, "width": 20, "height": 20})).unwrap()["id"].as_u64().unwrap());
        let wire = NodeId(s.execute("shape.line", &json!({"x1": 30, "y1": 20, "x2": 50, "y2": 20})).unwrap()["id"].as_u64().unwrap());
        s.edit("Bind template connector", |d, _| {
            d.node_mut(wire).unwrap().extras_mut().connector = Some(Connector {
                route: Route::Straight,
                start: Some(Binding { object: left, port: Port::Right }),
                end: Some(Binding { object: right, port: Port::Left }),
                keep_copied_route: false,
            });
            Ok(())
        })
        .unwrap();
        let template = NodeId(s.execute("object.group", &json!({"ids": [left.0, right.0, wire.0]})).unwrap()["id"].as_u64().unwrap());
        let target = NodeId(s.execute("shape.rectangle", &json!({"x": 100, "y": 10, "width": 100, "height": 60})).unwrap()["id"].as_u64().unwrap());
        let query = SearchQuery {
            scope: SearchScope::Selection,
            roots: Some(vec![target.0]),
            conditions: vec![SearchCondition {
                field: ConditionField::Type,
                op: ConditionOp::Is,
                value: ConditionValue::ObjectType { value: ObjectKind::Path },
            }],
            ..Default::default()
        };
        let result = execute_search_replace(&mut s, &query, &ReplaceAction::Shape(template.0)).unwrap();
        assert_eq!(result.updated, 1);
        let mut copied_ids = HashSet::new();
        let replacement = s.doc().unwrap().doc.node(target).unwrap();
        replacement.walk(&mut |n| {
            copied_ids.insert(n.id);
        });
        let connector = {
            let mut found = None;
            replacement.walk(&mut |n| {
                if let Some(connector) = n.extras().connector {
                    found = Some(connector);
                }
            });
            found.expect("copied connector")
        };
        assert!(copied_ids.contains(&connector.start.unwrap().object));
        assert!(copied_ids.contains(&connector.end.unwrap().object));
        assert_ne!(connector.start.unwrap().object, left);
        assert_ne!(connector.end.unwrap().object, right);
    }

    #[test]
    fn shape_replacement_preserves_target_clipping_roles() {
        let mut s = Session::new();
        s.execute("file.new", &json!({"width": 400, "height": 300})).unwrap();
        let clipped_target =
            NodeId(s.execute("shape.rectangle", &json!({"x": 10, "y": 10, "width": 20, "height": 20})).unwrap()["id"].as_u64().unwrap());
        let plain_target =
            NodeId(s.execute("shape.rectangle", &json!({"x": 40, "y": 10, "width": 20, "height": 20})).unwrap()["id"].as_u64().unwrap());
        let template = NodeId(s.execute("shape.ellipse", &json!({"x": 100, "y": 10, "width": 20, "height": 20})).unwrap()["id"].as_u64().unwrap());
        s.edit("Mark clip paths", |d, _| {
            d.node_mut(clipped_target).unwrap().set_clipping_path(true);
            d.node_mut(template).unwrap().set_clipping_path(true);
            Ok(())
        })
        .unwrap();
        s.execute("paint.setFill", &json!({"ids": [clipped_target.0, plain_target.0], "color": "#ff0000"})).unwrap();
        s.execute("paint.setFill", &json!({"ids": [template.0], "color": "#0000ff"})).unwrap();
        let query = SearchQuery {
            conditions: vec![SearchCondition {
                field: ConditionField::FillColor,
                op: ConditionOp::Is,
                value: ConditionValue::Color { color: Some(Color::from_hex("#ff0000").unwrap()), tolerance: 0.0 },
            }],
            ..Default::default()
        };
        let result = execute_search_replace(&mut s, &query, &ReplaceAction::Shape(template.0)).unwrap();
        assert_eq!(result, SearchReplaceResult { matched: 2, updated: 1, skipped: 1 });
        let doc = &s.doc().unwrap().doc;
        assert!(doc.node(clipped_target).unwrap().is_clipping_path());
        assert!(!doc.node(plain_target).unwrap().is_clipping_path());
        assert!(doc.node(template).unwrap().is_clipping_path());
    }

    #[test]
    fn shape_replacement_skips_unmarked_first_clipping_child() {
        let mut s = Session::new();
        s.execute("file.new", &json!({"width": 400, "height": 300})).unwrap();
        let clip = NodeId(s.execute("shape.rectangle", &json!({"x": 10, "y": 10, "width": 30, "height": 30})).unwrap()["id"].as_u64().unwrap());
        s.execute("object.setProps", &json!({"ids": [clip.0], "name": "Implicit clip"})).unwrap();
        let painted = NodeId(s.execute("shape.rectangle", &json!({"x": 50, "y": 10, "width": 30, "height": 30})).unwrap()["id"].as_u64().unwrap());
        let holder = NodeId(s.execute("object.group", &json!({"ids": [clip.0, painted.0]})).unwrap()["id"].as_u64().unwrap());
        s.edit("Make clipping group", |d, _| {
            d.node_mut(holder).unwrap().set_clips(true);
            Ok(())
        })
        .unwrap();
        let template = NodeId(s.execute("shape.ellipse", &json!({"x": 100, "y": 10, "width": 20, "height": 20})).unwrap()["id"].as_u64().unwrap());
        let query = SearchQuery {
            conditions: vec![SearchCondition {
                field: ConditionField::Name,
                op: ConditionOp::Equals,
                value: ConditionValue::Name { value: "Implicit clip".into() },
            }],
            ..Default::default()
        };
        let result = execute_search_replace(&mut s, &query, &ReplaceAction::Shape(template.0)).unwrap();
        assert_eq!(result, SearchReplaceResult { matched: 1, updated: 0, skipped: 1 });
        assert!(matches!(s.doc().unwrap().doc.node(clip).unwrap().kind, NodeKind::Path { .. }));
    }

    #[test]
    fn shape_replacement_skips_groups_with_hidden_descendants_and_repeated_groups_are_noops() {
        let mut s = Session::new();
        s.execute("file.new", &json!({"width": 400, "height": 300})).unwrap();
        let template_child =
            NodeId(s.execute("shape.rectangle", &json!({"x": 10, "y": 10, "width": 20, "height": 20})).unwrap()["id"].as_u64().unwrap());
        let template = NodeId(s.execute("object.group", &json!({"ids": [template_child.0]})).unwrap()["id"].as_u64().unwrap());
        let target_child =
            NodeId(s.execute("shape.rectangle", &json!({"x": 80, "y": 10, "width": 40, "height": 30})).unwrap()["id"].as_u64().unwrap());
        let target = NodeId(s.execute("object.group", &json!({"ids": [target_child.0]})).unwrap()["id"].as_u64().unwrap());
        let protected_child =
            NodeId(s.execute("shape.rectangle", &json!({"x": 150, "y": 10, "width": 30, "height": 30})).unwrap()["id"].as_u64().unwrap());
        let protected = NodeId(s.execute("object.group", &json!({"ids": [protected_child.0]})).unwrap()["id"].as_u64().unwrap());
        s.edit("Hide group child", |d, _| {
            d.node_mut(protected_child).unwrap().visible = false;
            d.node_mut(protected_child).unwrap().locked = true;
            Ok(())
        })
        .unwrap();
        let query = SearchQuery {
            scope: SearchScope::Selection,
            roots: Some(vec![target.0, protected.0]),
            conditions: vec![SearchCondition {
                field: ConditionField::Type,
                op: ConditionOp::Is,
                value: ConditionValue::ObjectType { value: ObjectKind::Group },
            }],
            ..Default::default()
        };
        let result = execute_search_replace(&mut s, &query, &ReplaceAction::Shape(template.0)).unwrap();
        assert_eq!(result, SearchReplaceResult { matched: 2, updated: 1, skipped: 1 });
        assert!(!s.doc().unwrap().doc.node(protected_child).unwrap().visible);

        let undo_before_repeat = s.doc().unwrap().history.undo.len();
        let repeated = execute_search_replace(&mut s, &query, &ReplaceAction::Shape(template.0)).unwrap();
        assert_eq!(repeated.updated, 0);
        assert_eq!(s.doc().unwrap().history.undo.len(), undo_before_repeat);
    }

    #[test]
    fn shape_replacement_skips_ancestors_and_descendants_of_template() {
        let mut s = Session::new();
        s.execute("file.new", &json!({"width": 400, "height": 300})).unwrap();
        let child = NodeId(s.execute("shape.rectangle", &json!({"x": 10, "y": 10, "width": 20, "height": 20})).unwrap()["id"].as_u64().unwrap());
        s.execute("object.setProps", &json!({"ids": [child.0], "name": "Template child"})).unwrap();
        let template = NodeId(s.execute("object.group", &json!({"ids": [child.0]})).unwrap()["id"].as_u64().unwrap());
        let sibling = NodeId(s.execute("shape.rectangle", &json!({"x": 50, "y": 10, "width": 20, "height": 20})).unwrap()["id"].as_u64().unwrap());
        let parent = NodeId(s.execute("object.group", &json!({"ids": [template.0, sibling.0]})).unwrap()["id"].as_u64().unwrap());
        s.execute("object.setProps", &json!({"ids": [parent.0], "name": "Template parent"})).unwrap();

        let ancestor_query = SearchQuery {
            conditions: vec![SearchCondition {
                field: ConditionField::Name,
                op: ConditionOp::Equals,
                value: ConditionValue::Name { value: "Template parent".into() },
            }],
            ..Default::default()
        };
        let ancestor_result = execute_search_replace(&mut s, &ancestor_query, &ReplaceAction::Shape(template.0)).unwrap();
        assert_eq!(ancestor_result, SearchReplaceResult { matched: 1, updated: 0, skipped: 1 });
        assert!(matches!(s.doc().unwrap().doc.node(parent).unwrap().kind, NodeKind::Group { .. }));
        assert!(s.doc().unwrap().doc.node(template).is_some());

        let descendant_query = SearchQuery {
            conditions: vec![SearchCondition {
                field: ConditionField::Name,
                op: ConditionOp::Equals,
                value: ConditionValue::Name { value: "Template child".into() },
            }],
            ..Default::default()
        };
        let descendant_result = execute_search_replace(&mut s, &descendant_query, &ReplaceAction::Shape(template.0)).unwrap();
        assert_eq!(descendant_result, SearchReplaceResult { matched: 1, updated: 0, skipped: 1 });
        assert!(matches!(s.doc().unwrap().doc.node(child).unwrap().kind, NodeKind::Path { .. }));
    }

    #[test]
    fn replacing_a_matched_ancestor_skips_its_descendant_matches() {
        let mut s = Session::new();
        s.execute("file.new", &json!({"width": 400, "height": 300})).unwrap();
        let child = NodeId(s.execute("shape.rectangle", &json!({"x": 10, "y": 10, "width": 20, "height": 20})).unwrap()["id"].as_u64().unwrap());
        let target = NodeId(s.execute("object.group", &json!({"ids": [child.0]})).unwrap()["id"].as_u64().unwrap());
        let template = NodeId(s.execute("shape.ellipse", &json!({"x": 100, "y": 10, "width": 30, "height": 30})).unwrap()["id"].as_u64().unwrap());
        let query = SearchQuery {
            scope: SearchScope::Selection,
            roots: Some(vec![target.0]),
            conditions: vec![
                SearchCondition { field: ConditionField::Type, op: ConditionOp::Is, value: ConditionValue::ObjectType { value: ObjectKind::Group } },
                SearchCondition { field: ConditionField::Type, op: ConditionOp::Is, value: ConditionValue::ObjectType { value: ObjectKind::Path } },
            ],
            joiners: vec![LogicOp::Or],
            ..Default::default()
        };
        let result = execute_search_replace(&mut s, &query, &ReplaceAction::Shape(template.0)).unwrap();
        assert_eq!(result, SearchReplaceResult { matched: 2, updated: 1, skipped: 1 });
        assert!(s.doc().unwrap().doc.node(child).is_none());
    }

    #[test]
    fn fit_transform_scales_a_line_template_by_its_nonzero_dimension() {
        // Horizontal template 20 x 0 into a 10 x 40 target: scale by width alone (0.5), so the
        // fitted copy stays 10 wide instead of keeping the template's 20.
        let xf = fit_transform(craft_geom::Rect::new(0.0, 0.0, 20.0, 0.0), craft_geom::Rect::new(0.0, 0.0, 10.0, 40.0)).unwrap();
        let end = xf * craft_geom::Point::new(20.0, 0.0);
        assert!((end.x - 10.0).abs() < 1e-9, "fitted end x is {end:?}");
        // Vertical template 0 x 20 into a 40 x 10 target: scale by height alone (0.5).
        let xf = fit_transform(craft_geom::Rect::new(0.0, 0.0, 0.0, 20.0), craft_geom::Rect::new(0.0, 0.0, 40.0, 10.0)).unwrap();
        let end = xf * craft_geom::Point::new(0.0, 20.0);
        assert!((end.y - 10.0).abs() < 1e-9, "fitted end y is {end:?}");
        // Both dimensions nonzero keep the minimum ratio.
        let xf = fit_transform(craft_geom::Rect::new(0.0, 0.0, 20.0, 20.0), craft_geom::Rect::new(0.0, 0.0, 10.0, 40.0)).unwrap();
        let end = xf * craft_geom::Point::new(20.0, 20.0);
        assert!((end.x - 10.0).abs() < 1e-9 && (end.y - 25.0).abs() < 1e-9, "fitted end is {end:?}");
    }

    #[test]
    fn fit_transform_fits_a_line_target_by_its_nonzero_dimension() {
        let template = craft_geom::Rect::new(0.0, 0.0, 20.0, 10.0);
        // A 60 x 0 target: the copy is 60 wide, 30 high and centered on the line.
        let xf = fit_transform(template, craft_geom::Rect::new(20.0, 20.0, 80.0, 20.0)).unwrap();
        let end = xf * craft_geom::Point::new(20.0, 10.0);
        assert!((end.x - 80.0).abs() < 1e-9 && (end.y - 35.0).abs() < 1e-9, "fitted end is {end:?}");
        // A 0 x 40 target: the copy is 80 wide and 40 high.
        let xf = fit_transform(template, craft_geom::Rect::new(20.0, 20.0, 20.0, 60.0)).unwrap();
        let end = xf * craft_geom::Point::new(20.0, 10.0);
        assert!((end.x - 60.0).abs() < 1e-9 && (end.y - 60.0).abs() < 1e-9, "fitted end is {end:?}");
        // A point, and a line across a line template, give no scale.
        assert_eq!(fit_transform(template, craft_geom::Rect::new(20.0, 20.0, 20.0, 20.0)), None);
        assert_eq!(fit_transform(craft_geom::Rect::new(0.0, 0.0, 20.0, 0.0), craft_geom::Rect::new(20.0, 20.0, 20.0, 60.0)), None);
    }
}
