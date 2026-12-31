//! Structured multi-condition Search & Replace across both text and vector art attributes.
//!
//! Backs the minimalist **Advanced Search & Replace** panel and extends `edit.findReplace`
//! with a structured `{ query, replace }` payload while keeping legacy `{ find, replace, ... }`
//! payloads intact. Also exposes `edit.search` (live match query) and `edit.searchSelect`
//! (select all or cycle to a single match without recording an undo step).

use std::collections::{HashMap, HashSet};
use std::ops::Range;

use craft_geom::PathData;
use regex::RegexBuilder;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use vectorcraft_color::value::color_is_finite;
use vectorcraft_color::{Color, Paint};
use vectorcraft_doc::text::TypeStyles;
use vectorcraft_doc::{
    ColorMode, Document, LockedArtboards, Node, NodeId, NodeKind, Scaling, TextKind, TextObject, TextRun, TraceMade, TransformedMasks,
};

use crate::inspect::char_stroke_scale;

use super::colorcmds::keeping_series_paint;
use super::gradient::run_stroke_weight;
use super::object::transform_node;
use super::select::{on_artboard, select_whole, walk_selectable};
use super::stroke::STROKE_WEIGHTS;
use super::typecmd::{TYPE_SIZES, change_font, local_type_value, refresh_bounds};
use super::typemenu::{is_word, replace_match};
use super::wand::{fill_of, similar_paint, stroke_of};
use super::{CommandSpec, Result, Session, bad, cmd, has_doc};

/// Hard cap on conditions in a [`SearchQuery`].
pub const MAX_CONDITIONS: usize = 3;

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
            "{query: {scope?: {kind: \"document\"|\"selection\"}|{kind: \"artboard\", index}, conditions: [{field, op, value}], joiners?: [\"and\"|\"or\"], includeLockedHidden?: bool, roots?: [id]}} (1..=3 conditions, joiners.len() == conditions.len()-1; value is {kind: \"text\", pattern, matchCase?, wholeWord?} | {kind: \"color\", color: color|null, tolerance?} | {kind: \"number\"|\"font\"|\"name\"|\"objectType\"|\"path\", value}) → {matched, ids}",
            has_doc,
            cmd_search
        ),
        cmd!(
            "edit.searchSelect",
            "Select Search Matches",
            [],
            None,
            "{query: SearchQuery, index?: number} selects all matches (or the match at index % matched) with no undo entry → {matched, ids (all matches), selectedIds (actually selected after protection), selectedId?, bounds?}",
            has_doc,
            cmd_search_select
        ),
    ]
}

/// Which subset of the document to search.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(tag = "kind", content = "index", rename_all = "camelCase")]
pub enum SearchScope {
    #[default]
    Document,
    Artboard(usize),
    Selection,
}

/// Logical connector between two adjacent conditions (`And` binds tighter than `Or`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum LogicOp {
    #[default]
    And,
    Or,
}

/// Attribute inspected by a [`SearchCondition`].
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ConditionField {
    #[default]
    Text,
    FillColor,
    StrokeColor,
    StrokeWeight,
    Opacity,
    Font,
    FontSize,
    Type,
    Name,
}

/// Comparison operator for a [`SearchCondition`].
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ConditionOp {
    #[default]
    Contains,
    Equals,
    StartsWith,
    Regex,
    Is,
    IsNot,
    Near,
    Eq,
    Ne,
    Gt,
    Lt,
}

/// VectorCraft object kinds exposed by the `Type` condition field.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ObjectKind {
    #[default]
    Path,
    PointText,
    AreaText,
    Group,
    Image,
    CompoundPath,
}

impl ObjectKind {
    pub const ALL: [Self; 6] = [Self::Path, Self::PointText, Self::AreaText, Self::Group, Self::Image, Self::CompoundPath];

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
    All,
    OpenClosed,
    Compound,
    PointCount,
    Length,
}

impl PathFilter {
    pub const ALL: [Self; 5] = [Self::All, Self::OpenClosed, Self::Compound, Self::PointCount, Self::Length];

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
#[derive(Clone, Debug, Default, PartialEq, Serialize)]
#[serde(tag = "mode", rename_all = "camelCase")]
pub enum PathSubFilter {
    #[default]
    All,
    OpenClosed {
        closed: bool,
    },
    Compound {
        compound: bool,
    },
    PointCount {
        min: Option<usize>,
        max: Option<usize>,
    },
    Length {
        min: Option<f64>,
        max: Option<f64>,
    },
}

mod opt_color_serde {
    use serde::{Deserialize, Deserializer, Serialize, Serializer};
    use serde_json::Value;
    use vectorcraft_color::Color;
    use vectorcraft_color::value::{color_is_finite, stored_color_value};

    pub fn serialize<S: Serializer>(color: &Option<Color>, s: S) -> std::result::Result<S::Ok, S::Error> {
        color.serialize(s)
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(d: D) -> std::result::Result<Option<Color>, D::Error> {
        let v = Value::deserialize(d)?;
        if v.is_null() {
            return Ok(None);
        }
        stored_color_value(&v).filter(color_is_finite).map(Some).ok_or_else(|| serde::de::Error::custom(format!("invalid color value: {v}")))
    }
}

/// Typed value payload for a [`SearchCondition`].
///
/// Uses struct variants for primitive/newtype payloads so JSON serialization works cleanly with
/// internal tagging (`"kind": ...`) while keeping `Text` and `Color` flat.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum ConditionValue {
    Text {
        pattern: String,
        #[serde(default, rename = "matchCase")]
        match_case: bool,
        #[serde(default, rename = "wholeWord")]
        whole_word: bool,
    },
    Color {
        #[serde(default, with = "opt_color_serde")]
        color: Option<Color>,
        #[serde(default = "default_color_tolerance")]
        tolerance: f64,
    },
    Number {
        value: f64,
    },
    Font {
        value: String,
    },
    ObjectType {
        value: ObjectKind,
    },
    Path {
        value: PathSubFilter,
    },
    Name {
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

    pub const fn operators(self) -> &'static [ConditionOp] {
        match self {
            Self::Text => &[ConditionOp::Contains, ConditionOp::Equals, ConditionOp::StartsWith, ConditionOp::Regex],
            Self::FillColor | Self::StrokeColor => &[ConditionOp::Is, ConditionOp::IsNot, ConditionOp::Near],
            Self::StrokeWeight | Self::Opacity | Self::FontSize => &[ConditionOp::Eq, ConditionOp::Ne, ConditionOp::Gt, ConditionOp::Lt],
            Self::Font | Self::Type => &[ConditionOp::Is, ConditionOp::IsNot],
            Self::Name => &[ConditionOp::Contains, ConditionOp::Equals],
        }
    }

    pub const fn default_op(self) -> ConditionOp {
        self.operators()[0]
    }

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
pub struct SearchCondition {
    pub field: ConditionField,
    pub op: ConditionOp,
    pub value: ConditionValue,
}

impl Default for SearchCondition {
    fn default() -> Self {
        Self::for_field(ConditionField::Text)
    }
}

impl SearchCondition {
    pub fn for_field(field: ConditionField) -> Self {
        Self { field, op: field.default_op(), value: field.default_value() }
    }

    /// Clamps `op` and swaps `value` whenever `field` changes so invalid queries cannot be built.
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
            ConditionValue::Path { value: PathSubFilter::Length { min, max } }
                if min.is_some_and(|v| !v.is_finite()) || max.is_some_and(|v| !v.is_finite()) =>
            {
                return Err(bad(cmd, "path length bounds must be finite"));
            }
            _ => {}
        }
        Ok(())
    }
}

/// Complete multi-condition search query (`1..=3` conditions, `AND` binds tighter than `OR`).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct SearchQuery {
    #[serde(default)]
    pub scope: SearchScope,
    pub conditions: Vec<SearchCondition>,
    #[serde(default)]
    pub joiners: Vec<LogicOp>,
    #[serde(default, rename = "includeLockedHidden")]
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
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", content = "value", rename_all = "camelCase")]
pub enum ReplaceAction {
    #[default]
    None,
    Text(String),
    FillColor(#[serde(with = "opt_color_serde")] Option<Color>),
    StrokeColor(#[serde(with = "opt_color_serde")] Option<Color>),
    FillSwatch {
        swatch: String,
        tint: Option<f64>,
    },
    StrokeSwatch {
        swatch: String,
        tint: Option<f64>,
    },
    StrokeWeight(f64),
    Opacity(f64),
    Font(String),
    FontSize(f64),
    Name(String),
    /// Replaces each matched object in place with a copy of the template node ID fitted to the
    /// target object's geometric bounds.
    Shape(u64),
}

#[derive(Deserialize)]
#[serde(tag = "kind", content = "value", rename_all = "camelCase")]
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
        let value = Value::deserialize(deserializer)?;
        if let Some(kind) = value.get("kind").and_then(Value::as_str)
            && matches!(kind, "fillColor" | "strokeColor")
            && let Some(swatch) = value.get("value").and_then(|v| v.get("swatch")).and_then(Value::as_str)
        {
            let tint = value.get("value").and_then(|v| v.get("tint")).and_then(Value::as_f64);
            return Ok(if kind == "fillColor" {
                Self::FillSwatch { swatch: swatch.to_owned(), tint }
            } else {
                Self::StrokeSwatch { swatch: swatch.to_owned(), tint }
            });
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
    pub matched: usize,
    pub updated: usize,
    pub skipped: usize,
}

enum CompiledCond {
    Text { op: ConditionOp, pattern: String, match_case: bool, whole_word: bool, regex: Option<regex::Regex> },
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

/// Validates a regular expression pattern for the `Text` / `Regex` condition.
pub fn validate_text_regex(pattern: &str, match_case: bool, whole_word: bool) -> std::result::Result<(), String> {
    if pattern.is_empty() {
        return Ok(());
    }
    compile_text_regex(pattern, match_case, whole_word).map_err(|e| format!("Invalid regex: {e}"))?;
    Ok(())
}

fn compile_text_regex(pattern: &str, match_case: bool, whole_word: bool) -> std::result::Result<regex::Regex, String> {
    let expr = if whole_word { format!(r"\b(?:{pattern})\b") } else { pattern.to_string() };
    let re = RegexBuilder::new(&expr).case_insensitive(!match_case).build().map_err(|e| e.to_string())?;
    let hir = regex_syntax::ParserBuilder::new().case_insensitive(!match_case).build().parse(&expr).map_err(|e| e.to_string())?;
    if hir.properties().minimum_len().unwrap_or(0) == 0 {
        return Err("regex may match an empty string".into());
    }
    Ok(re)
}

fn compile_condition(cond: &SearchCondition, cmd: &str) -> Result<CompiledCond> {
    cond.validate(cmd)?;
    match (&cond.field, &cond.value) {
        (ConditionField::Text, ConditionValue::Text { pattern, match_case, whole_word }) => {
            let regex = if cond.op == ConditionOp::Regex && !pattern.is_empty() {
                Some(compile_text_regex(pattern, *match_case, *whole_word).map_err(|e| bad(cmd, format!("invalid regex: {e}")))?)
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

fn supports_paint(n: &Node) -> bool {
    matches!(n.kind, NodeKind::Path { guide: false, .. } | NodeKind::Compound { .. } | NodeKind::Text(_))
}

fn is_art_node(n: &Node) -> bool {
    !matches!(n.kind, NodeKind::Layer { .. }) && !n.is_ruler_guide()
}

fn text_matches_eq(hay: &str, needle: &str, match_case: bool) -> bool {
    if match_case { hay == needle } else { hay.to_lowercase() == needle.to_lowercase() }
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
    let eq = |a: char, b: char| if match_case { a == b } else { a == b || a.to_lowercase().eq(b.to_lowercase()) };
    if !(0..nc.len()).all(|k| eq(hc[k].1, nc[k])) {
        return None;
    }
    if whole_word && hc.get(nc.len()).is_some_and(|(_, c)| is_word(*c)) {
        return None;
    }
    Some(hc.get(nc.len()).map_or(hay.len(), |(idx, _)| *idx))
}

/// Byte ranges in `t.plain_text()` matched by a `CompiledCond::Text`.
///
/// Scans the full plain text once in reading order so run-contained and run-spanning occurrences
/// are both found cleanly without duplicates.
fn text_hit_ranges(t: &TextObject, cond: &CompiledCond) -> Vec<(usize, usize)> {
    let CompiledCond::Text { op, pattern, match_case, whole_word, regex } = cond else { return vec![] };
    if pattern.is_empty() {
        return vec![];
    }
    let plain = t.plain_text();
    match op {
        ConditionOp::Contains => {
            let mut hits = vec![];
            let nc: Vec<char> = pattern.chars().collect();
            let hc: Vec<(usize, char)> = plain.char_indices().collect();
            let eq = |a: char, b: char| if *match_case { a == b } else { a == b || a.to_lowercase().eq(b.to_lowercase()) };
            let mut i = 0;
            while i + nc.len() <= hc.len() {
                if (0..nc.len()).all(|k| eq(hc[i + k].1, nc[k])) {
                    let prev = i.checked_sub(1).and_then(|j| hc.get(j).map(|x| x.1));
                    let next = hc.get(i + nc.len()).map(|x| x.1);
                    if !*whole_word || (!prev.is_some_and(is_word) && !next.is_some_and(is_word)) {
                        let start = hc[i].0;
                        let end = hc.get(i + nc.len()).map_or(plain.len(), |x| x.0);
                        hits.push((start, end));
                        i += nc.len();
                        continue;
                    }
                }
                i += 1;
            }
            hits
        }
        ConditionOp::Equals => {
            if text_matches_eq(&plain, pattern, *match_case) {
                vec![(0, plain.len())]
            } else {
                vec![]
            }
        }
        ConditionOp::StartsWith => text_starts_with(&plain, pattern, *match_case, *whole_word).map(|end| vec![(0, end)]).unwrap_or_default(),
        ConditionOp::Regex => {
            let Some(re) = regex else { return vec![] };
            re.find_iter(&plain).filter(|m| m.start() < m.end()).map(|m| (m.start(), m.end())).collect()
        }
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

    fn matches(&self, n: &Node, mode: ColorMode, in_compound: bool) -> bool {
        match self {
            Self::Text { .. } => {
                let NodeKind::Text(t) = &n.kind else { return false };
                !text_hit_ranges(t, self).is_empty()
            }
            Self::FillColor { op, paint, tolerance } => match &n.kind {
                NodeKind::Text(t) => {
                    if t.runs.is_empty() {
                        return false;
                    }
                    if *op == ConditionOp::IsNot {
                        t.runs.iter().all(|r| self.matches_run(t, r, mode))
                    } else {
                        t.runs.iter().any(|r| self.matches_run(t, r, mode))
                    }
                }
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
                NodeKind::Text(t) => {
                    if t.runs.is_empty() {
                        return false;
                    }
                    if *op == ConditionOp::IsNot {
                        t.runs.iter().all(|r| self.matches_run(t, r, mode))
                    } else {
                        t.runs.iter().any(|r| self.matches_run(t, r, mode))
                    }
                }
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
                NodeKind::Text(t) => {
                    if t.runs.is_empty() {
                        return false;
                    }
                    if *op == ConditionOp::Ne {
                        t.runs.iter().all(|r| self.matches_run(t, r, mode))
                    } else {
                        t.runs.iter().any(|r| self.matches_run(t, r, mode))
                    }
                }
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
                if t.runs.is_empty() {
                    return false;
                }
                if *op == ConditionOp::IsNot {
                    t.runs.iter().all(|r| self.matches_run(t, r, mode))
                } else {
                    t.runs.iter().any(|r| self.matches_run(t, r, mode))
                }
            }
            Self::FontSize { op, .. } => {
                let NodeKind::Text(t) = &n.kind else { return false };
                if t.runs.is_empty() {
                    return false;
                }
                if *op == ConditionOp::Ne {
                    t.runs.iter().all(|r| self.matches_run(t, r, mode))
                } else {
                    t.runs.iter().any(|r| self.matches_run(t, r, mode))
                }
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

fn matching_slices(results: &[bool], joiners: &[LogicOp]) -> Vec<Range<usize>> {
    or_slices(results.len(), joiners).into_iter().filter(|r| results[r.clone()].iter().all(|&b| b)).collect()
}

/// A text slice whose conditions inspect run styles must match those conditions on one run.
fn matching_text_slices(t: &TextObject, compiled: &[CompiledCond], slices: Vec<Range<usize>>, mode: ColorMode) -> Vec<Range<usize>> {
    slices
        .into_iter()
        .filter(|slice| {
            let group = &compiled[slice.clone()];
            let style_conds: Vec<&CompiledCond> = group.iter().filter(|c| c.is_per_run_style()).collect();
            if style_conds.is_empty() {
                return true;
            }
            let matching_runs: Vec<bool> = t.runs.iter().map(|run| style_conds.iter().all(|c| c.matches_run(t, run, mode))).collect();
            group
                .iter()
                .filter(|c| matches!(c, CompiledCond::Text { .. }))
                .all(|cond| !text_ranges_in_runs(t, text_hit_ranges(t, cond), &matching_runs).is_empty())
        })
        .collect()
}

fn text_ranges_in_runs(t: &TextObject, ranges: Vec<(usize, usize)>, run_mask: &[bool]) -> Vec<(usize, usize)> {
    ranges
        .into_iter()
        .filter(|(start, end)| {
            let mut offset = 0usize;
            t.runs.iter().enumerate().any(|(index, run)| {
                let run_end = offset + run.text.len();
                let contained = *start >= offset && *end <= run_end && run_mask.get(index).copied().unwrap_or(false);
                offset = run_end;
                contained
            })
        })
        .collect()
}

/// Computes which runs of `t` match the query's matching `OR`-slices.
fn matching_runs_for_text(t: &TextObject, compiled: &[CompiledCond], slices: &[Range<usize>], mode: ColorMode) -> Vec<bool> {
    let n = t.runs.len();
    let mut mask = vec![false; n];
    for slice in slices {
        let style_conds: Vec<&CompiledCond> = compiled[slice.clone()].iter().filter(|c| c.is_per_run_style()).collect();
        if style_conds.is_empty() {
            mask.fill(true);
            return mask;
        }
        for (ri, run) in t.runs.iter().enumerate() {
            if !mask[ri] && style_conds.iter().all(|c| c.matches_run(t, run, mode)) {
                mask[ri] = true;
            }
        }
    }
    mask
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
    query.validate(cmd)?;
    let compiled: Vec<CompiledCond> = query.conditions.iter().map(|c| compile_condition(c, cmd)).collect::<Result<Vec<_>>>()?;
    let candidates = collect_candidates(s, query, cmd)?;
    let st = s.doc()?;
    let mode = st.doc.color_mode;
    let mut matches = Vec::new();
    let mut flags = Vec::with_capacity(compiled.len());
    for id in candidates {
        let Some(node) = st.doc.node(id) else { continue };
        let in_compound = st
            .doc
            .ancestry(id)
            .into_iter()
            .flatten()
            .any(|aid| aid != id && st.doc.node(aid).is_some_and(|a| matches!(a.kind, NodeKind::Compound { .. })));
        flags.clear();
        for cond in &compiled {
            flags.push(cond.matches(node, mode, in_compound));
        }
        let mut slices = matching_slices(&flags, &query.joiners);
        if let NodeKind::Text(t) = &node.kind {
            slices = matching_text_slices(t, &compiled, slices, mode);
        }
        if !slices.is_empty() {
            matches.push(id);
        }
    }
    Ok(matches)
}

fn stored_paint(opt: Option<Color>, mode: ColorMode) -> Paint {
    match opt {
        None => Paint::None,
        Some(c) => {
            let stored = match mode {
                ColorMode::Cmyk if !matches!(c, Color::Cmyk { .. }) => {
                    let [cy, m, y, k] = c.to_cmyk();
                    Color::Cmyk { c: cy, m, y, k }
                }
                _ => c,
            };
            Paint::solid(stored)
        }
    }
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

fn replace_text_node(t: &mut TextObject, rep: &str, text_ranges: Option<Vec<(usize, usize)>>, styles: &TypeStyles) -> bool {
    let plain = t.plain_text();
    let Some(ranges) = text_ranges else {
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
    let spans_runs = |a: usize, b: usize| -> bool {
        let mut base = 0;
        for r in &t.runs {
            let end = base + r.text.len();
            if a >= base && b <= end {
                return false;
            }
            base = end;
        }
        true
    };
    let multi_run = hits.iter().any(|(a, b)| spans_runs(*a, *b));
    if multi_run || hits.iter().any(|(a, b)| plain.get(*a..*b).is_some_and(|s| s.contains('\n'))) && !rep.contains('\n') {
        let edits: Vec<_> = hits.into_iter().map(|(a, b)| (a, b, rep)).collect();
        vectorcraft_text::edit::replace_plain_each(t, &edits, styles);
    } else {
        for (a, b) in hits.into_iter().rev() {
            replace_match(t, a, b, rep, styles);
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
                n.appearance.set_stroke(paint);
            }
            NodeReplaceOutcome::Updated
        }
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

fn apply_replace_to_node(
    n: &mut Node,
    replace: &ReplaceAction,
    resolved_paint: Option<&Paint>,
    info: &NodeMatchInfo,
    mode: ColorMode,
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
        ReplaceAction::FillColor(opt_color) => {
            Ok(replace_paint_on_node(n, resolved_paint.cloned().unwrap_or_else(|| stored_paint(*opt_color, mode)), true, run_mask))
        }
        ReplaceAction::StrokeColor(opt_color) => {
            Ok(replace_paint_on_node(n, resolved_paint.cloned().unwrap_or_else(|| stored_paint(*opt_color, mode)), false, run_mask))
        }
        ReplaceAction::FillSwatch { .. } => Ok(replace_paint_on_node(n, resolved_paint.cloned().unwrap_or(Paint::None), true, run_mask)),
        ReplaceAction::StrokeSwatch { .. } => Ok(replace_paint_on_node(n, resolved_paint.cloned().unwrap_or(Paint::None), false, run_mask)),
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
            if family.is_empty() {
                return Ok(NodeReplaceOutcome::Skipped);
            }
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
    if !sw.is_finite() || !sh.is_finite() || !tw.is_finite() || !th.is_finite() || (sw <= NUM_EPS && sh <= NUM_EPS) {
        return None;
    }
    let sx = if sw > NUM_EPS { tw / sw } else { 1.0 };
    let sy = if sh > NUM_EPS { th / sh } else { 1.0 };
    // A line-like template (one zero dimension) scales by its nonzero dimension alone: the
    // fallback 1.0 for the zero dimension must not win over the real ratio.
    let s = if sw > NUM_EPS && sh > NUM_EPS {
        sx.min(sy)
    } else if sw > NUM_EPS {
        sx
    } else {
        sy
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

fn has_protected_descendant(node: &Node, locks: &LockedArtboards<'_>, guides_locked: bool) -> bool {
    node.children().into_iter().flatten().any(|child| {
        !child.visible
            || child.locked
            || child.is_template()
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

fn reuse_replacement_ids(
    source: &Node,
    replacement: &mut Node,
    target: &Node,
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
            reuse_replacement_ids(source, std::sync::Arc::make_mut(replacement), target, copied_ids, source_ids);
        }
    }
    if let (Some(source_mask), Some(replacement_mask), Some(target_mask)) =
        (source.extras().mask.as_deref(), replacement.extras_if_any().and_then(|extras| extras.mask.as_deref_mut()), target.extras().mask.as_deref())
    {
        reuse_replacement_ids(&source_mask.art, std::sync::Arc::make_mut(&mut replacement_mask.art), &target_mask.art, copied_ids, source_ids);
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

fn execute_replace_with_shape(s: &mut Session, matches: &[NodeMatchInfo], template_id: u64, cmd: &str) -> Result<SearchReplaceResult> {
    let (template, template_bounds) = {
        let doc = &s.doc()?.doc;
        let symbols = doc.symbol_boxes();
        let node = doc.node(NodeId(template_id)).ok_or_else(|| bad(cmd, format!("template object {template_id} not found")))?;
        if !is_art_node(node) {
            return Err(bad(cmd, "template object must be an art object"));
        }
        let bounds = node.geometric_bounds_with(&symbols).ok_or_else(|| bad(cmd, "template object has no bounds"))?;
        (node.clone(), bounds)
    };
    let is_plain_path_template = matches!(template.kind, NodeKind::Path { guide: false, .. });

    let matched = matches.len();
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
        for info in ordered_matches {
            if info.id.0 == template_id {
                continue;
            }
            let target_ancestry = ancestries.get(&info.id).cloned().unwrap_or_default();
            if target_ancestry.iter().any(|id| replaced_ancestors.contains(id)) {
                skipped += 1;
                continue;
            }
            if target_ancestry.contains(&NodeId(template_id)) || template_ancestry.contains(&info.id) {
                skipped += 1;
                continue;
            }
            let in_compound = d
                .ancestry(info.id)
                .into_iter()
                .flatten()
                .any(|aid| aid != info.id && d.node(aid).is_some_and(|a| matches!(a.kind, NodeKind::Compound { .. })));
            if in_compound && !is_plain_path_template {
                skipped += 1;
                continue;
            }
            let protected = d.node(info.id).is_some_and(|n| has_protected_descendant(n, &d.locked_artboards(), guides_locked));
            if protected {
                skipped += 1;
                continue;
            }
            if is_clipping_target(d, info.id) {
                skipped += 1;
                continue;
            }
            let graph_owned = d
                .ancestry(info.id)
                .into_iter()
                .flatten()
                .any(|id| d.node(id).is_some_and(|n| n.extras().graph.is_some() || n.extras().graph_design_art || n.extras().graph_axes));
            if graph_owned {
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
            if let Some(target) = d.node_mut(info.id) {
                let mut copied_ids = HashMap::new();
                let mut source_ids = HashMap::new();
                replacement.remap_blend_child_ids(|replacement| {
                    reuse_replacement_ids(&template, replacement, target, &mut copied_ids, &mut source_ids);
                });
                replacement.visible = target.visible;
                replacement.locked = target.locked;
                replacement.set_clipping_path(target.is_clipping_path());
                remap_copied_refs(&mut replacement, &copied_ids);
                if matches!(template.kind, NodeKind::Text(_)) {
                    restore_fitted_links(&template, &mut replacement, &source_ids);
                }
                replaced_ancestors.insert(info.id);
                // An identical replacement changes nothing: leave the object and the undo
                // history alone instead of counting an update.
                if *target != replacement {
                    *target = replacement;
                    updated += 1;
                }
            }
        }
        Ok(updated)
    })?;
    Ok(SearchReplaceResult { matched, updated, skipped })
}

fn execute_search_replace_for(s: &mut Session, query: &SearchQuery, replace: &ReplaceAction, cmd: &str) -> Result<SearchReplaceResult> {
    query.validate(cmd)?;
    replace.validate(cmd)?;
    let compiled: Vec<CompiledCond> = query.conditions.iter().map(|c| compile_condition(c, cmd)).collect::<Result<Vec<_>>>()?;
    let candidates = collect_candidates(s, query, cmd)?;
    let mut matches: Vec<NodeMatchInfo> = Vec::new();
    {
        let st = s.doc()?;
        let mode = st.doc.color_mode;
        let mut flags = Vec::with_capacity(compiled.len());
        for id in candidates {
            let Some(node) = st.doc.node(id) else { continue };
            let in_compound = st
                .doc
                .ancestry(id)
                .into_iter()
                .flatten()
                .any(|aid| aid != id && st.doc.node(aid).is_some_and(|a| matches!(a.kind, NodeKind::Compound { .. })));
            flags.clear();
            for cond in &compiled {
                flags.push(cond.matches(node, mode, in_compound));
            }
            let mut slices = matching_slices(&flags, &query.joiners);
            if let NodeKind::Text(t) = &node.kind {
                slices = matching_text_slices(t, &compiled, slices, mode);
            }
            if slices.is_empty() {
                continue;
            }
            let (run_mask, text_ranges) = match &node.kind {
                NodeKind::Text(t) => {
                    let mask = matching_runs_for_text(t, &compiled, &slices, mode);
                    let mut ranges = Vec::new();
                    let mut saw_text_cond = false;
                    for slice in &slices {
                        let group = &compiled[slice.clone()];
                        let has_style_cond = group.iter().any(CompiledCond::is_per_run_style);
                        let group_mask = matching_runs_for_text(t, &compiled, std::slice::from_ref(slice), mode);
                        let mut group_ranges = Vec::new();
                        for cond in group {
                            if matches!(cond, CompiledCond::Text { .. }) {
                                saw_text_cond = true;
                                group_ranges.extend(text_hit_ranges(t, cond));
                            }
                        }
                        if has_style_cond {
                            if group_ranges.is_empty() {
                                let mut offset = 0usize;
                                for (index, run) in t.runs.iter().enumerate() {
                                    let end = offset + run.text.len();
                                    if group_mask[index] {
                                        group_ranges.push((offset, end));
                                    }
                                    offset = end;
                                }
                            } else {
                                group_ranges = text_ranges_in_runs(t, group_ranges, &group_mask);
                            }
                        }
                        ranges.extend(group_ranges);
                    }
                    if saw_text_cond && ranges.is_empty() {
                        continue;
                    }
                    let scoped_to_runs =
                        saw_text_cond || slices.iter().any(|slice| compiled[slice.clone()].iter().any(CompiledCond::is_per_run_style));
                    (mask, scoped_to_runs.then_some(ranges))
                }
                _ => (Vec::new(), None),
            };
            matches.push(NodeMatchInfo { id, run_mask, text_ranges });
        }
    }

    let matched = matches.len();
    if matched == 0 || replace.is_none() {
        return Ok(SearchReplaceResult { matched, updated: 0, skipped: 0 });
    }

    if let ReplaceAction::Shape(template_id) = *replace {
        return execute_replace_with_shape(s, &matches, template_id, cmd);
    }

    let replacement_paint = match replace {
        ReplaceAction::FillSwatch { swatch, tint } | ReplaceAction::StrokeSwatch { swatch, tint } => Some(
            super::paint::swatch_solid(&s.doc()?.doc, swatch, tint.map(|t| (t / 100.0) as f32))
                .map_err(|e| bad(cmd, format!("replacement swatch: {e}")))?,
        ),
        _ => None,
    };

    let ids: Vec<NodeId> = matches.iter().map(|m| m.id).collect();
    let mut updated = 0usize;
    let mut skipped = 0usize;

    super::overprint::edit_counted(s, "Search & Replace", |d: &mut Document| {
        let mode = d.color_mode;
        let styles = TypeStyles::of(d);
        keeping_series_paint(d, &ids, |d| {
            for info in &matches {
                let Some(n) = d.node_mut(info.id) else { continue };
                match apply_replace_to_node(n, replace, replacement_paint.as_ref(), info, mode, &styles, cmd)? {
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
    let raw = p.get("query").unwrap_or(p);
    let query: SearchQuery = serde_json::from_value(raw.clone()).map_err(|e| bad(cmd, format!("invalid `query`: {e}")))?;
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
    if let Some(i) = index {
        let target = ids[(i % matched as u64) as usize];
        select_whole(s, [target])?;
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
        select_whole(s, ids.iter().copied())?;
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
    use vectorcraft_doc::ClipPaintBounds;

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
            d.swatches.push(vectorcraft_doc::Swatch { name: "Spot Green".into(), paint: Paint::solid(spot), global: true, spot: true });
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
        assert!(validate_text_regex("cat", true, false).is_ok());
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
        assert_eq!(text, "Xfoo");

        let style_only = SearchQuery { conditions: vec![text_and_red.conditions[1].clone()], ..Default::default() };
        execute_search_replace(&mut s, &style_only, &ReplaceAction::Text("Y".into())).unwrap();
        let text = match &s.doc().unwrap().doc.node(id).unwrap().kind {
            NodeKind::Text(t) => t.plain_text(),
            _ => panic!(),
        };
        assert_eq!(text, "Yfoo");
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
}
