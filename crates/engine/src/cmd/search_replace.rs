//! Structured multi-condition Search & Replace across both text and vector art attributes.
//!
//! Backs the minimalist **Advanced Search & Replace** panel and extends `edit.findReplace`
//! with a structured `{ query, replace }` payload while keeping legacy `{ find, replace, ... }`
//! payloads intact. Also exposes `edit.search` (live match query) and `edit.searchSelect`
//! (select all or cycle to a single match without recording an undo step).

use std::collections::HashSet;

use craft_geom::PathData;
use regex::RegexBuilder;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use vectorcraft_color::{Color, Paint};
use vectorcraft_doc::text::TypeStyles;
use vectorcraft_doc::{ColorMode, Document, LockedArtboards, Node, NodeId, NodeKind, TextKind, TextObject};

use super::select::{on_artboard, walk_selectable};
use super::typecmd::{change_font, refresh_bounds};
use super::typemenu::{find_in_run, is_word, replace_match};
use super::wand::{fill_of, similar_paint, stroke_of};
use super::{CommandSpec, Result, Session, bad, cmd, has_doc};

/// Hard cap on conditions in a [`SearchQuery`].
pub const MAX_CONDITIONS: usize = 3;

const NUM_EPS: f64 = 1e-6;
const OPACITY_EPS: f64 = 1e-4;

/// Registers `edit.search` and `edit.searchSelect`.
pub fn specs() -> Vec<CommandSpec> {
    vec![
        cmd!(
            query "edit.search",
            "Search Art and Text",
            [],
            None,
            "{query: SearchQuery} → {matched, ids}",
            has_doc,
            cmd_search
        ),
        cmd!(
            "edit.searchSelect",
            "Select Search Matches",
            [],
            None,
            "{query: SearchQuery, index?: number} selects all matches (or the match at index % matched) with no undo entry → {matched, ids, selectedId?, bounds?}",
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
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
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

/// Typed value payload for a [`SearchCondition`].
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum ConditionValue {
    Text {
        pattern: String,
        #[serde(default)]
        match_case: bool,
        #[serde(default)]
        whole_word: bool,
    },
    Color {
        color: Option<Color>,
        #[serde(default = "default_color_tolerance")]
        tolerance: f64,
    },
    Number(f64),
    Font(String),
    ObjectType(ObjectKind),
    Path(PathSubFilter),
    Name(String),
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
            Self::StrokeWeight => ConditionValue::Number(1.0),
            Self::Opacity => ConditionValue::Number(100.0),
            Self::Font => ConditionValue::Font(String::new()),
            Self::FontSize => ConditionValue::Number(12.0),
            Self::Type => ConditionValue::ObjectType(ObjectKind::Path),
            Self::Name => ConditionValue::Name(String::new()),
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

    /// Ensures `op` and `value` match `field` (for deserialized JSON queries).
    pub fn normalize(&mut self) {
        if !self.field.operators().contains(&self.op) {
            self.op = self.field.default_op();
        }
        let valid_value = matches!(
            (&self.field, &self.value),
            (ConditionField::Text, ConditionValue::Text { .. })
                | (ConditionField::FillColor | ConditionField::StrokeColor, ConditionValue::Color { .. })
                | (ConditionField::StrokeWeight | ConditionField::Opacity | ConditionField::FontSize, ConditionValue::Number(_))
                | (ConditionField::Font, ConditionValue::Font(_))
                | (ConditionField::Type, ConditionValue::ObjectType(_) | ConditionValue::Path(_))
                | (ConditionField::Name, ConditionValue::Name(_))
        );
        if !valid_value {
            self.value = self.field.default_value();
        }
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
    #[serde(default)]
    pub include_locked_hidden: bool,
}

impl Default for SearchQuery {
    fn default() -> Self {
        Self { scope: SearchScope::Document, conditions: vec![SearchCondition::default()], joiners: vec![], include_locked_hidden: false }
    }
}

impl SearchQuery {
    /// Clamps `conditions` to `1..=MAX_CONDITIONS` and aligns `joiners.len() == conditions.len() - 1`.
    pub fn normalized(&self) -> Self {
        let mut q = self.clone();
        if q.conditions.is_empty() {
            q.conditions.push(SearchCondition::default());
        }
        q.conditions.truncate(MAX_CONDITIONS);
        for c in &mut q.conditions {
            c.normalize();
        }
        let needed = q.conditions.len().saturating_sub(1);
        q.joiners.truncate(needed);
        while q.joiners.len() < needed {
            q.joiners.push(LogicOp::And);
        }
        q
    }
}

/// Single replacement action applied to all matched objects.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", content = "value", rename_all = "camelCase")]
pub enum ReplaceAction {
    #[default]
    None,
    Text(String),
    FillColor(Option<Color>),
    StrokeColor(Option<Color>),
    StrokeWeight(f64),
    Opacity(f64),
    Font(String),
    FontSize(f64),
    Name(String),
}

impl ReplaceAction {
    pub fn is_none(&self) -> bool {
        matches!(self, Self::None)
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
    let expr = if whole_word { format!(r"\b(?:{pattern})\b") } else { pattern.to_string() };
    RegexBuilder::new(&expr).case_insensitive(!match_case).build().map(|_| ()).map_err(|e| format!("Invalid regex: {e}"))
}

fn compile_condition(cond: &SearchCondition, cmd: &str) -> Result<CompiledCond> {
    match (&cond.field, &cond.value) {
        (ConditionField::Text, ConditionValue::Text { pattern, match_case, whole_word }) => {
            let regex = if cond.op == ConditionOp::Regex && !pattern.is_empty() {
                let expr = if *whole_word { format!(r"\b(?:{pattern})\b") } else { pattern.clone() };
                let compiled =
                    RegexBuilder::new(&expr).case_insensitive(!*match_case).build().map_err(|e| bad(cmd, format!("invalid regex: {e}")))?;
                Some(compiled)
            } else {
                None
            };
            Ok(CompiledCond::Text { op: cond.op, pattern: pattern.clone(), match_case: *match_case, whole_word: *whole_word, regex })
        }
        (ConditionField::FillColor, ConditionValue::Color { color, tolerance }) => {
            let paint = color.map(Paint::solid).unwrap_or(Paint::None);
            Ok(CompiledCond::FillColor { op: cond.op, paint, tolerance: tolerance.max(0.0) })
        }
        (ConditionField::StrokeColor, ConditionValue::Color { color, tolerance }) => {
            let paint = color.map(Paint::solid).unwrap_or(Paint::None);
            Ok(CompiledCond::StrokeColor { op: cond.op, paint, tolerance: tolerance.max(0.0) })
        }
        (ConditionField::StrokeWeight, ConditionValue::Number(n)) => Ok(CompiledCond::StrokeWeight { op: cond.op, target: *n }),
        (ConditionField::Opacity, ConditionValue::Number(n)) => Ok(CompiledCond::Opacity { op: cond.op, target: *n }),
        (ConditionField::Font, ConditionValue::Font(family)) => Ok(CompiledCond::Font { op: cond.op, family: family.trim().to_string() }),
        (ConditionField::FontSize, ConditionValue::Number(n)) => Ok(CompiledCond::FontSize { op: cond.op, target: *n }),
        (ConditionField::Type, ConditionValue::ObjectType(kind)) => Ok(CompiledCond::Type { op: cond.op, kind: *kind }),
        (ConditionField::Type, ConditionValue::Path(filter)) => Ok(CompiledCond::Path { op: cond.op, filter: filter.clone() }),
        (ConditionField::Name, ConditionValue::Name(pattern)) => Ok(CompiledCond::Name { op: cond.op, pattern: pattern.clone() }),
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

/// Byte ranges in `t.plain_text()` matched by a `CompiledCond::Text` (staying within runs for
/// `Contains` / `StartsWith` / `Regex` when possible so per-run formatting is preserved).
fn text_hit_ranges(t: &TextObject, cond: &CompiledCond) -> Vec<(usize, usize)> {
    let CompiledCond::Text { op, pattern, match_case, whole_word, regex } = cond else { return vec![] };
    if pattern.is_empty() {
        return vec![];
    }
    match op {
        ConditionOp::Contains => {
            let mut hits = vec![];
            let mut base = 0;
            for (ri, r) in t.runs.iter().enumerate() {
                if r.inline.is_none() {
                    hits.extend(find_in_run(&t.runs, ri, pattern, *match_case, *whole_word).into_iter().map(|(a, b)| (base + a, base + b)));
                }
                base += r.text.len();
            }
            // Fallback across plain text if a match spans across a run boundary.
            if hits.is_empty() {
                let plain = t.plain_text();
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
            }
            hits
        }
        ConditionOp::Equals => {
            let plain = t.plain_text();
            if text_matches_eq(&plain, pattern, *match_case) { vec![(0, plain.len())] } else { vec![] }
        }
        ConditionOp::StartsWith => {
            let plain = t.plain_text();
            text_starts_with(&plain, pattern, *match_case, *whole_word).map(|end| vec![(0, end)]).unwrap_or_default()
        }
        ConditionOp::Regex => {
            let Some(re) = regex else { return vec![] };
            let plain = t.plain_text();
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

impl CompiledCond {
    fn matches(&self, n: &Node, mode: ColorMode, in_compound: bool) -> bool {
        match self {
            Self::Text { .. } => {
                let NodeKind::Text(t) = &n.kind else { return false };
                !text_hit_ranges(t, self).is_empty()
            }
            Self::FillColor { op, paint, tolerance } => {
                if !supports_paint(n) {
                    return false;
                }
                let actual = fill_of(n);
                match op {
                    ConditionOp::Is => similar_paint(&actual, paint, 0.0, mode),
                    ConditionOp::IsNot => !similar_paint(&actual, paint, 0.0, mode),
                    ConditionOp::Near => similar_paint(&actual, paint, *tolerance, mode),
                    _ => false,
                }
            }
            Self::StrokeColor { op, paint, tolerance } => {
                if !supports_paint(n) {
                    return false;
                }
                let (actual, _) = stroke_of(n);
                match op {
                    ConditionOp::Is => similar_paint(&actual, paint, 0.0, mode),
                    ConditionOp::IsNot => !similar_paint(&actual, paint, 0.0, mode),
                    ConditionOp::Near => similar_paint(&actual, paint, *tolerance, mode),
                    _ => false,
                }
            }
            Self::StrokeWeight { op, target } => {
                if !supports_paint(n) {
                    return false;
                }
                let (paint, w) = stroke_of(n);
                let actual = if paint.is_none() { 0.0 } else { w };
                compare_num(actual, *op, *target, NUM_EPS)
            }
            Self::Opacity { op, target } => compare_num(f64::from(n.opacity) * 100.0, *op, *target, OPACITY_EPS),
            Self::Font { op, family } => {
                if family.is_empty() {
                    return false;
                }
                let NodeKind::Text(t) = &n.kind else { return false };
                let has = t.runs.iter().any(|r| r.style.font_family.eq_ignore_ascii_case(family));
                match op {
                    ConditionOp::Is => has,
                    ConditionOp::IsNot => !has,
                    _ => false,
                }
            }
            Self::FontSize { op, target } => {
                let NodeKind::Text(t) = &n.kind else { return false };
                if t.runs.is_empty() {
                    return false;
                }
                match op {
                    ConditionOp::Ne => t.runs.iter().all(|r| compare_num(r.style.size, *op, *target, NUM_EPS)),
                    _ => t.runs.iter().any(|r| compare_num(r.style.size, *op, *target, NUM_EPS)),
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

/// Evaluates `AND`-before-`OR` precedence by splitting on [`LogicOp::Or`] boundaries:
/// returns `true` iff any `OR`-separated slice has all of its conditions match.
pub fn eval_precedence(results: &[bool], joiners: &[LogicOp]) -> bool {
    if results.is_empty() {
        return false;
    }
    let mut slice_ok = results[0];
    for (i, &res) in results.iter().enumerate().skip(1) {
        let op = joiners.get(i - 1).copied().unwrap_or(LogicOp::And);
        match op {
            LogicOp::And => slice_ok = slice_ok && res,
            LogicOp::Or => {
                if slice_ok {
                    return true;
                }
                slice_ok = res;
            }
        }
    }
    slice_ok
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
        n.locked || n.is_template() || (guides_locked && n.is_ruler_guide()) || (!n.is_container() && locks.holds_id(n.id))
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
            let sel: HashSet<NodeId> = st.selection.objects.iter().copied().collect();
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
                    if is_art_node(n) && !(guides_locked && n.is_ruler_guide()) && in_scope(n) {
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
    let q = query.normalized();
    let compiled: Vec<CompiledCond> = q.conditions.iter().map(|c| compile_condition(c, cmd)).collect::<Result<Vec<_>>>()?;
    let candidates = collect_candidates(s, &q, cmd)?;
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
        if eval_precedence(&flags, &q.joiners) {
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

fn replace_text_node(t: &mut TextObject, rep: &str, text_cond: Option<&CompiledCond>, styles: &TypeStyles) -> bool {
    let plain = t.plain_text();
    let ranges: Vec<(usize, usize)> = match text_cond {
        Some(cond) => text_hit_ranges(t, cond),
        None => {
            if plain == rep {
                return false;
            }
            vec![(0, plain.len())]
        }
    };
    let hits: Vec<(usize, usize)> = ranges.into_iter().filter(|(a, b)| plain.get(*a..*b) != Some(rep)).collect();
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
    if multi_run || (text_cond.is_some() && hits.iter().any(|(a, b)| plain.get(*a..*b).is_some_and(|s| s.contains('\n'))) && !rep.contains('\n')) {
        let edits: Vec<_> = hits.into_iter().map(|(a, b)| (a, b, rep)).collect();
        vectorcraft_text::edit::replace_plain_each(t, &edits, styles);
    } else {
        for (a, b) in hits.into_iter().rev() {
            replace_match(t, a, b, rep, styles);
        }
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

fn replace_paint_on_node(n: &mut Node, paint: Paint, is_fill: bool) -> NodeReplaceOutcome {
    if !supports_paint(n) {
        return NodeReplaceOutcome::Skipped;
    }
    match &mut n.kind {
        NodeKind::Text(t) => {
            let mut changed = false;
            for r in &mut t.runs {
                let slot = if is_fill { &mut r.style.fill } else { &mut r.style.stroke };
                if *slot != paint {
                    *slot = paint.clone();
                    changed = true;
                }
            }
            if changed { NodeReplaceOutcome::Updated } else { NodeReplaceOutcome::Unchanged }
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

fn replace_stroke_weight_on_node(n: &mut Node, w: f64) -> NodeReplaceOutcome {
    if !supports_paint(n) {
        return NodeReplaceOutcome::Skipped;
    }
    let width = w.clamp(0.0, 1000.0);
    match &mut n.kind {
        NodeKind::Text(t) => {
            let mut any_stroked = false;
            let mut changed = false;
            for r in &mut t.runs {
                if !r.style.stroke.is_none() {
                    any_stroked = true;
                    if (r.style.stroke_width - width).abs() > NUM_EPS {
                        r.style.stroke_width = width;
                        changed = true;
                    }
                }
            }
            if !any_stroked {
                NodeReplaceOutcome::Skipped
            } else if changed {
                refresh_bounds(t);
                NodeReplaceOutcome::Updated
            } else {
                NodeReplaceOutcome::Unchanged
            }
        }
        _ => {
            if let Some(stroke) = n.appearance.stroke_mut().filter(|s| !s.paint.is_none()) {
                if (stroke.width - width).abs() > NUM_EPS {
                    stroke.width = width;
                    NodeReplaceOutcome::Updated
                } else {
                    NodeReplaceOutcome::Unchanged
                }
            } else {
                NodeReplaceOutcome::Skipped
            }
        }
    }
}

fn apply_replace_to_node(
    n: &mut Node,
    replace: &ReplaceAction,
    first_text_cond: Option<&CompiledCond>,
    mode: ColorMode,
    styles: &TypeStyles,
) -> NodeReplaceOutcome {
    match replace {
        ReplaceAction::None => NodeReplaceOutcome::Unchanged,
        ReplaceAction::Text(rep) => match &mut n.kind {
            NodeKind::Text(t) => {
                if replace_text_node(t, rep, first_text_cond, styles) {
                    NodeReplaceOutcome::Updated
                } else {
                    NodeReplaceOutcome::Unchanged
                }
            }
            _ => NodeReplaceOutcome::Skipped,
        },
        ReplaceAction::FillColor(opt_color) => replace_paint_on_node(n, stored_paint(*opt_color, mode), true),
        ReplaceAction::StrokeColor(opt_color) => replace_paint_on_node(n, stored_paint(*opt_color, mode), false),
        ReplaceAction::StrokeWeight(w) => replace_stroke_weight_on_node(n, *w),
        ReplaceAction::Opacity(pct) => {
            let target = (pct.clamp(0.0, 100.0) / 100.0) as f32;
            if (n.opacity - target).abs() > 1e-6 {
                n.opacity = target;
                NodeReplaceOutcome::Updated
            } else {
                NodeReplaceOutcome::Unchanged
            }
        }
        ReplaceAction::Font(family) => {
            let family = family.trim();
            if family.is_empty() {
                return NodeReplaceOutcome::Skipped;
            }
            let NodeKind::Text(t) = &mut n.kind else { return NodeReplaceOutcome::Skipped };
            let mut changed = false;
            for r in &mut t.runs {
                if !r.style.font_family.eq_ignore_ascii_case(family) {
                    change_font(&mut r.style, Some(family), None);
                    changed = true;
                }
            }
            if changed {
                vectorcraft_text::edit::normalize(&mut t.runs);
                refresh_bounds(t);
                NodeReplaceOutcome::Updated
            } else {
                NodeReplaceOutcome::Unchanged
            }
        }
        ReplaceAction::FontSize(sz) => {
            let size = sz.clamp(0.1, 1296.0);
            let NodeKind::Text(t) = &mut n.kind else { return NodeReplaceOutcome::Skipped };
            let mut changed = false;
            for r in &mut t.runs {
                if (r.style.size - size).abs() > NUM_EPS {
                    r.style.size = size;
                    changed = true;
                }
            }
            if changed {
                refresh_bounds(t);
                NodeReplaceOutcome::Updated
            } else {
                NodeReplaceOutcome::Unchanged
            }
        }
        ReplaceAction::Name(name) => {
            let next = (!name.is_empty()).then(|| name.clone());
            if n.name != next {
                n.name = next;
                NodeReplaceOutcome::Updated
            } else {
                NodeReplaceOutcome::Unchanged
            }
        }
    }
}

fn execute_search_replace_for(s: &mut Session, query: &SearchQuery, replace: &ReplaceAction, cmd: &str) -> Result<SearchReplaceResult> {
    let q = query.normalized();
    let compiled: Vec<CompiledCond> = q.conditions.iter().map(|c| compile_condition(c, cmd)).collect::<Result<Vec<_>>>()?;
    let ids = evaluate_query_for(s, &q, cmd)?;
    let matched = ids.len();
    if matched == 0 || replace.is_none() {
        return Ok(SearchReplaceResult { matched, updated: 0, skipped: 0 });
    }

    let first_text_cond = compiled.iter().find(|c| matches!(c, CompiledCond::Text { .. }));
    let mut updated = 0usize;
    let mut skipped = 0usize;

    super::overprint::edit_counted(s, "Search & Replace", |d: &mut Document| {
        let mode = d.color_mode;
        let styles = TypeStyles::of(d);
        for &id in &ids {
            let Some(n) = d.node_mut(id) else { continue };
            match apply_replace_to_node(n, replace, first_text_cond, mode, &styles) {
                NodeReplaceOutcome::Updated => updated += 1,
                NodeReplaceOutcome::Skipped => skipped += 1,
                NodeReplaceOutcome::Unchanged => {}
            }
        }
        Ok(updated)
    })?;

    Ok(SearchReplaceResult { matched, updated, skipped })
}

fn parse_query_param(p: &Value, cmd: &str) -> Result<SearchQuery> {
    let raw = p.get("query").unwrap_or(p);
    serde_json::from_value::<SearchQuery>(raw.clone()).map_err(|e| bad(cmd, format!("invalid `query`: {e}")))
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
        Some(v) => Some(v.as_u64().ok_or_else(|| bad(C, "`index` must be a non-negative integer"))? as usize),
    };
    if matched == 0 {
        return Ok(json!({ "matched": 0, "ids": [], "selectedId": Value::Null }));
    }
    if let Some(i) = index {
        let target = ids[i % matched];
        s.select(|_, sel| sel.set([target]))?;
        let bounds = s.doc()?.doc.node(target).and_then(|n| n.geometric_bounds()).map(|r| json!([r.x0, r.y0, r.x1, r.y1]));
        Ok(json!({
            "matched": matched,
            "ids": ids.iter().map(|id| id.0).collect::<Vec<_>>(),
            "selectedId": target.0,
            "bounds": bounds,
        }))
    } else {
        s.select(|_, sel| sel.set(ids.iter().copied()))?;
        Ok(json!({
            "matched": matched,
            "ids": ids.iter().map(|id| id.0).collect::<Vec<_>>(),
        }))
    }
}

/// Handles structured `{ query, replace? }` calls sent through `edit.findReplace`.
pub(crate) fn run_structured_find_replace(s: &mut Session, p: &Value) -> Result<Value> {
    const C: &str = "edit.findReplace";
    let query = parse_query_param(p, C)?;
    let replace = match p.get("replace") {
        None | Some(Value::Null) => ReplaceAction::None,
        Some(v) => serde_json::from_value::<ReplaceAction>(v.clone()).map_err(|e| bad(C, format!("invalid `replace`: {e}")))?,
    };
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

        // Blue point text with red fill (#e53935) and "Hello World 42"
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
    fn precedence_all_four_3_condition_permutations_and_shorter_queries() {
        // Pure boolean truth-table verification for AND binding tighter than OR.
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

        // Document-level verification of all 4 joiner permutations on 3 conditions.
        let (s, r1, r2, t1, t2) = setup_doc();
        let red = Color::from_hex("#e53935").unwrap();
        let c_red_fill = SearchCondition {
            field: ConditionField::FillColor,
            op: ConditionOp::Is,
            value: ConditionValue::Color { color: Some(red), tolerance: 0.0 },
        };
        let c_thick_stroke = SearchCondition { field: ConditionField::StrokeWeight, op: ConditionOp::Gt, value: ConditionValue::Number(2.0) };
        let c_point_text =
            SearchCondition { field: ConditionField::Type, op: ConditionOp::Is, value: ConditionValue::ObjectType(ObjectKind::PointText) };

        // AND / AND: red fill AND stroke > 2 AND point text => none
        let q_and_and = SearchQuery {
            conditions: vec![c_red_fill.clone(), c_thick_stroke.clone(), c_point_text.clone()],
            joiners: vec![LogicOp::And, LogicOp::And],
            ..Default::default()
        };
        assert_eq!(evaluate_query(&s, &q_and_and).unwrap(), vec![]);

        // OR / OR: red fill (r1, t1) OR stroke > 2 (r1) OR point text (t1) => [r1, t1]
        let q_or_or = SearchQuery {
            conditions: vec![c_red_fill.clone(), c_thick_stroke.clone(), c_point_text.clone()],
            joiners: vec![LogicOp::Or, LogicOp::Or],
            ..Default::default()
        };
        assert_eq!(evaluate_query(&s, &q_or_or).unwrap(), vec![r1, t1]);

        // AND / OR: (red fill AND stroke > 2) OR point text => [r1, t1]
        let q_and_or = SearchQuery {
            conditions: vec![c_red_fill.clone(), c_thick_stroke.clone(), c_point_text.clone()],
            joiners: vec![LogicOp::And, LogicOp::Or],
            ..Default::default()
        };
        assert_eq!(evaluate_query(&s, &q_and_or).unwrap(), vec![r1, t1]);

        // OR / AND: area text OR (red fill AND stroke > 2) => [r1, t2] (NOT t1!)
        let c_area_text =
            SearchCondition { field: ConditionField::Type, op: ConditionOp::Is, value: ConditionValue::ObjectType(ObjectKind::AreaText) };
        let q_or_and =
            SearchQuery { conditions: vec![c_area_text, c_red_fill, c_thick_stroke], joiners: vec![LogicOp::Or, LogicOp::And], ..Default::default() };
        assert_eq!(evaluate_query(&s, &q_or_and).unwrap(), vec![r1, t2]);
        let _ = r2;
    }

    #[test]
    fn cross_attribute_matching_fill_stroke_numeric_and_near_color() {
        let (s, r1, r2, t1, _t2) = setup_doc();
        let red = Color::from_hex("#e53935").unwrap();

        // Fill Color `is` matches BOTH path r1 and text t1 identically.
        let q_fill = SearchQuery {
            conditions: vec![SearchCondition {
                field: ConditionField::FillColor,
                op: ConditionOp::Is,
                value: ConditionValue::Color { color: Some(red), tolerance: 0.0 },
            }],
            ..Default::default()
        };
        assert_eq!(evaluate_query(&s, &q_fill).unwrap(), vec![r1, t1]);

        // Fill Color `near` with tolerance 20 also catches r2 (#e8403c).
        let q_near = SearchQuery {
            conditions: vec![SearchCondition {
                field: ConditionField::FillColor,
                op: ConditionOp::Near,
                value: ConditionValue::Color { color: Some(red), tolerance: 20.0 },
            }],
            ..Default::default()
        };
        assert_eq!(evaluate_query(&s, &q_near).unwrap(), vec![r1, r2, t1]);

        // Numeric comparisons: Stroke Weight > 2pt => r1; Opacity < 50% => r2.
        let q_weight = SearchQuery {
            conditions: vec![SearchCondition { field: ConditionField::StrokeWeight, op: ConditionOp::Gt, value: ConditionValue::Number(2.0) }],
            ..Default::default()
        };
        assert_eq!(evaluate_query(&s, &q_weight).unwrap(), vec![r1]);

        let q_opacity = SearchQuery {
            conditions: vec![SearchCondition { field: ConditionField::Opacity, op: ConditionOp::Lt, value: ConditionValue::Number(50.0) }],
            ..Default::default()
        };
        assert_eq!(evaluate_query(&s, &q_opacity).unwrap(), vec![r2]);

        // Empty text query does not match anything.
        let q_empty = SearchQuery::default();
        assert_eq!(evaluate_query(&s, &q_empty).unwrap(), vec![]);

        // Invalid regex returns an Err instead of panicking.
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

        // Document scope skips hidden_rect and in_locked_group.
        let doc_hits =
            evaluate_query(&s, &SearchQuery { scope: SearchScope::Document, conditions: vec![cond.clone()], ..Default::default() }).unwrap();
        assert_eq!(doc_hits, vec![on_ab0, on_ab1, in_sel_group]);

        // Artboard 1 scope finds only on_ab1.
        let ab1_hits =
            evaluate_query(&s, &SearchQuery { scope: SearchScope::Artboard(1), conditions: vec![cond.clone()], ..Default::default() }).unwrap();
        assert_eq!(ab1_hits, vec![on_ab1]);

        // Selection scope on sel_grp finds its unlocked visible child in_sel_group.
        s.select(|_, sel| sel.set([sel_grp])).unwrap();
        let sel_hits = evaluate_query(&s, &SearchQuery { scope: SearchScope::Selection, conditions: vec![cond], ..Default::default() }).unwrap();
        assert_eq!(sel_hits, vec![in_sel_group]);
    }

    #[test]
    fn replace_text_and_attributes_single_undo_and_skips_incompatible() {
        let (mut s, r1, _r2, t1, t2) = setup_doc();
        let base_undo = s.doc().unwrap().history.undo.len();

        // Regex text replace across t1 ("Hello World 42" -> "Hello World 99").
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

        // Undo restores original text cleanly.
        s.execute("edit.undo", &json!({})).unwrap();
        let NodeKind::Text(t) = &s.doc().unwrap().doc.node(t1).unwrap().kind else { panic!("expected text") };
        assert_eq!(t.plain_text(), "Hello World 42");

        // Attribute replace across mixed matches: red fill (r1 + t1) -> replace Font Size skips r1 (path) and updates t1 (text) in 1 undo step.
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

        // Structured edit.findReplace JSON round-trip + undo restores everything.
        s.execute("edit.undo", &json!({})).unwrap();
        let NodeKind::Text(t) = &s.doc().unwrap().doc.node(t1).unwrap().kind else { panic!("expected text") };
        assert!((t.runs[0].style.size - 18.0).abs() < 1e-6);

        // Whole-word case-sensitive replace via structured edit.findReplace command.
        let out = s
            .execute(
                "edit.findReplace",
                &json!({
                    "query": {
                        "scope": { "kind": "document" },
                        "conditions": [{
                            "field": "text",
                            "op": "contains",
                            "value": { "kind": "text", "pattern": "Hello", "match_case": true, "whole_word": true }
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

        // Open 2-point line, length 50 pt.
        let line = NodeId(s.execute("shape.line", &json!({"x1": 10, "y1": 10, "x2": 60, "y2": 10})).unwrap()["id"].as_u64().unwrap());
        // Closed 4-point rectangle, perimeter 2*(80+40) = 240 pt.
        let rect = NodeId(s.execute("shape.rectangle", &json!({"x": 10, "y": 40, "width": 80, "height": 40})).unwrap()["id"].as_u64().unwrap());
        // Compound path made of two small rectangles.
        let c1 = NodeId(s.execute("shape.rectangle", &json!({"x": 120, "y": 40, "width": 20, "height": 20})).unwrap()["id"].as_u64().unwrap());
        let c2 = NodeId(s.execute("shape.rectangle", &json!({"x": 160, "y": 40, "width": 20, "height": 20})).unwrap()["id"].as_u64().unwrap());
        let compound = NodeId(s.execute("object.compoundPath.make", &json!({"ids": [c1.0, c2.0]})).unwrap()["id"].as_u64().unwrap());

        let q = |op: ConditionOp, filter: PathSubFilter| SearchQuery {
            conditions: vec![SearchCondition { field: ConditionField::Type, op, value: ConditionValue::Path(filter) }],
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
}
