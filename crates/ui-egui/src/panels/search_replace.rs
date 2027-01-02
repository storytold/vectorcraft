//! Minimalist **Advanced Search & Replace** panel: progressive-disclosure floating/dockable
//! panel supporting 1 to [`MAX_CONDITIONS`] conditions with `AND` / `OR` precedence (`AND` binds
//! tighter than `OR`) across both text and vector object attributes.
//!
//! Backed by `edit.search`, `edit.searchSelect`, and structured `edit.findReplace` in
//! `vectorcraft_engine::cmd::search_replace`.
//!
//! The color of a condition and the Replace color are color fields ([`crate::color_fields`]): the one clicked or focused
//! last takes the swatches clicked in the Swatch Strip and the Swatches panel, its eyedropper takes a color from the art,
//! and a color dragged from a panel onto a field sets it.

use std::collections::HashSet;
use std::ops::Range;
use std::sync::Arc;

use craft::behavior::{ColumnWidth, IconId, Mixed, NavShape};
use craft::color_ui::ui::DropperButton;
use craft::keymap::CommandRef;
use craft::theme::variant::Tone;
use craft::theme::{ControlSize, Variant};
use craft::ui::buttons::{Button, IconButton, ToggleButton};
use craft::ui::choice::{Radio, RadioGroup, Segmented, Swatch, SwatchFill};
use craft::ui::contract::{Bind, Entry, Props as _, Scroll, Show as _, ShowContainer as _, Sizing};
use craft::ui::display::{Badge, Divider, Shade, Text};
use craft::ui::form::Field;
use craft::ui::layout::{CellAlign, RowAlign};
use craft::ui::layout_components::{Grid, Row, Stack};
use craft::ui::menu::PanelRow;
use craft::ui::notices::{Notice, NoticeLayout};
use craft::ui::pickers::{Select, SelectLook};
use craft::ui::primitives::IconSpec;
use craft::ui::runtime::commands::{CommandState, CommandStates};
use craft::ui::runtime::env::{Env, LengthUnits};
use craft::ui::sections::DropAction;
use craft::ui::style::TypeRole;
use craft::ui::text::{NumberField, TextField};
use egui::{Pos2, Stroke, Ui, pos2};
use serde_json::{Value, json};
use vectorcraft_color::{Color, Paint};
use vectorcraft_doc::{ColorMode, Node, NodeId, NodeKind};
use vectorcraft_engine::DocState;
use vectorcraft_engine::cmd::find_replace_art::stroke_width_shown;
use vectorcraft_engine::cmd::search_replace::{
    ConditionField, ConditionOp, ConditionValue, LogicOp, MAX_CONDITIONS, ObjectKind, PathFilter, PathSubFilter, ReplaceAction, SearchCondition,
    SearchQuery, SearchScope, evaluate_query, supports_paint, validate_text_regex,
};
use vectorcraft_engine::cmd::wand::similar_paint;

use crate::VectorcraftApp;
use crate::canvas::rulers::{general_lengths, stroke_lengths, type_lengths};
use crate::color_fields::{self, AreaOf, ColorField, ColorPick};
use crate::i18n::{fmt as i18n_fmt, tn};
use crate::paint_preview;
use crate::panel_drag::PanelDrag;

use super::magic_wand::color_max;

/// The panel's id (`window.panel {panel: "advancedSearchReplace"}`).
pub const ID: &str = "advancedSearchReplace";

/// The most objects that Highlight outlines on the canvas.
pub const HIGHLIGHT_LIMIT: usize = 500;

/// Panel menu command toggling the optional `Highlight` footer button.
const TOGGLE_HIGHLIGHT_CMD: &str = "ui.advancedSearchReplace.highlightOption";

/// Fixed width reserved for the compact left `and ▾` bracket gutter on every condition group when
/// 2+ conditions exist, so standalone `OR` rows stay pixel-aligned with `AND`-linked groups.
const GUTTER_W: f32 = 58.0;
/// The least width of the panel's body at which a condition's field, operator, value and Remove button share one line.
const ONE_LINE_WIDTH: f32 = 400.0;
const GROUP_COLS: [ColumnWidth; 2] = [ColumnWidth::Fixed(GUTTER_W), ColumnWidth::fill(1.0).giving_way()];
const HEADER_COLS: [ColumnWidth; 3] = [ColumnWidth::fill(1.0).giving_way(), ColumnWidth::Content, ColumnWidth::Content];

/// Search scope shown in the panel header.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ScopeChoice {
    #[default]
    /// Searches the active document.
    Document,
    /// Searches the active artboard.
    Artboard,
    /// Searches the selected artwork.
    Selection,
}

impl ScopeChoice {
    const ALL: [Self; 3] = [Self::Document, Self::Artboard, Self::Selection];

    const fn icon(self) -> &'static str {
        match self {
            Self::Document => "file",
            Self::Artboard => "dc-alignto-artboard",
            Self::Selection => "dc-alignto-selection",
        }
    }

    const fn tooltip(self) -> &'static str {
        match self {
            Self::Document => "Search in Document",
            Self::Artboard => "Search in Artboard",
            Self::Selection => "Search in Selection",
        }
    }

    fn to_engine(self, active_artboard: usize) -> SearchScope {
        match self {
            Self::Document => SearchScope::Document,
            Self::Artboard => SearchScope::Artboard(active_artboard),
            Self::Selection => SearchScope::Selection,
        }
    }
}

/// Target attribute for the single `Replace with` row.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ReplaceField {
    #[default]
    /// Selects matches without replacing them.
    None,
    /// Replaces text content.
    Text,
    /// Replaces the fill color.
    FillColor,
    /// Replaces the stroke color.
    StrokeColor,
    /// Replaces the stroke weight.
    StrokeWeight,
    /// Replaces the object opacity.
    Opacity,
    /// Replaces the font family.
    Font,
    /// Replaces the font size.
    FontSize,
    /// Replaces the object name.
    Name,
    /// Replaces the object with a fitted template.
    Shape,
}

impl ReplaceField {
    const ALL: [Self; 10] = [
        Self::None,
        Self::Text,
        Self::FillColor,
        Self::StrokeColor,
        Self::StrokeWeight,
        Self::Opacity,
        Self::Font,
        Self::FontSize,
        Self::Name,
        Self::Shape,
    ];

    const fn label(self) -> &'static str {
        match self {
            Self::None => "None (Select only)",
            Self::Text => "Text",
            Self::FillColor => "Fill Color",
            Self::StrokeColor => "Stroke Color",
            Self::StrokeWeight => "Stroke Weight",
            Self::Opacity => "Opacity",
            Self::Font => "Font",
            Self::FontSize => "Font Size",
            Self::Name => "Name",
            Self::Shape => "Shape (from Selection)",
        }
    }

    /// Returns the replacement field corresponding to a search field.
    pub fn from_condition_field(field: ConditionField) -> Self {
        match field {
            ConditionField::Text => Self::Text,
            ConditionField::FillColor => Self::FillColor,
            ConditionField::StrokeColor => Self::StrokeColor,
            ConditionField::StrokeWeight => Self::StrokeWeight,
            ConditionField::Opacity => Self::Opacity,
            ConditionField::Font => Self::Font,
            ConditionField::FontSize => Self::FontSize,
            ConditionField::Type => Self::None,
            ConditionField::Name => Self::Name,
        }
    }
}

/// UI state for a single condition row (`[Field] [Operator] [Value]`).
#[derive(Clone, Debug, PartialEq)]
pub struct ConditionRow {
    /// Identifies the row across edits.
    pub id: u64,
    /// Selects the attribute to search.
    pub field: ConditionField,
    /// Selects how to compare the attribute.
    pub op: ConditionOp,
    /// Holds the text search pattern.
    pub text: String,
    /// Controls whether text matching is case sensitive.
    pub match_case: bool,
    /// Requires a word boundary on each side of a text hit.
    pub whole_word: bool,
    /// Exact color stored directly (no lossy hex round-trip) so CMYK/Gray/Spot/RGB match identically.
    pub color: Option<Color>,
    /// Stores the Near tolerance across documents.
    pub tolerance: f64,
    /// Holds the optional numeric condition value.
    pub number: Option<f64>,
    /// Holds the font family to search for.
    pub font: String,
    /// Selects the object kind to search for.
    pub object_type: ObjectKind,
    /// Selects the path properties to check.
    pub path_filter: PathFilter,
    /// Selects closed paths when true and open paths otherwise.
    pub path_closed: bool,
    /// Selects compound paths when true and plain paths otherwise.
    pub path_compound: bool,
    /// Holds the optional minimum point count.
    pub path_points_min: Option<f64>,
    /// Holds the optional maximum point count.
    pub path_points_max: Option<f64>,
    /// Holds the optional minimum path length in points.
    pub path_len_min: Option<f64>,
    /// Holds the optional maximum path length in points.
    pub path_len_max: Option<f64>,
    /// Holds the object name search pattern.
    pub name: String,
    regex_check: Option<RegexCheck>,
}

/// The error of the last regular expression that a row checked, so that a frame does not compile it again.
#[derive(Clone, Debug, PartialEq)]
struct RegexCheck {
    pattern: String,
    match_case: bool,
    whole_word: bool,
    error: Option<String>,
}

impl ConditionRow {
    /// Creates a row with the default values for its field.
    pub fn new(id: u64, field: ConditionField) -> Self {
        let mut row = Self {
            id,
            field,
            op: field.default_op(),
            text: String::new(),
            match_case: false,
            whole_word: false,
            color: Some(Color::BLACK),
            tolerance: 20.0,
            number: Some(default_number_for(field)),
            font: String::new(),
            object_type: ObjectKind::Path,
            path_filter: PathFilter::All,
            path_closed: false,
            path_compound: true,
            path_points_min: None,
            path_points_max: None,
            path_len_min: None,
            path_len_max: None,
            name: String::new(),
            regex_check: None,
        };
        row.op = field.default_op();
        row
    }

    /// Changes the row's field, clamping its operator and resetting incompatible values.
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
            match field {
                ConditionField::Text => {
                    self.text.clear();
                    self.match_case = false;
                    self.whole_word = false;
                }
                ConditionField::FillColor | ConditionField::StrokeColor => {
                    self.color = Some(Color::BLACK);
                    self.tolerance = 20.0;
                }
                ConditionField::StrokeWeight | ConditionField::Opacity | ConditionField::FontSize => {
                    self.number = Some(default_number_for(field));
                }
                ConditionField::Font => self.font.clear(),
                ConditionField::Type => {
                    self.object_type = ObjectKind::Path;
                    self.path_filter = PathFilter::All;
                    self.path_closed = false;
                    self.path_compound = true;
                    self.path_points_min = None;
                    self.path_points_max = None;
                    self.path_len_min = None;
                    self.path_len_max = None;
                }
                ConditionField::Name => self.name.clear(),
            }
        }
    }

    fn path_sub_filter(&self) -> PathSubFilter {
        match self.path_filter {
            PathFilter::All => PathSubFilter::All,
            PathFilter::OpenClosed => PathSubFilter::OpenClosed { closed: self.path_closed },
            PathFilter::Compound => PathSubFilter::Compound { compound: self.path_compound },
            PathFilter::PointCount => PathSubFilter::PointCount {
                min: self.path_points_min.map(|v| v.max(0.0).round() as usize),
                max: self.path_points_max.map(|v| v.max(0.0).round() as usize),
            },
            PathFilter::Length => PathSubFilter::Length { min: self.path_len_min, max: self.path_len_max },
        }
    }

    fn to_condition(&self, color_max: f64) -> Result<SearchCondition, String> {
        let value = match self.field {
            ConditionField::Text => ConditionValue::Text { pattern: self.text.clone(), match_case: self.match_case, whole_word: self.whole_word },
            ConditionField::FillColor | ConditionField::StrokeColor => {
                ConditionValue::Color { color: self.color, tolerance: self.effective_tolerance(color_max) }
            }
            ConditionField::StrokeWeight | ConditionField::Opacity | ConditionField::FontSize => {
                ConditionValue::Number { value: self.number.ok_or_else(|| tl!("Enter a number for this condition").to_string())? }
            }
            ConditionField::Font => ConditionValue::Font { value: self.font.clone() },
            ConditionField::Type => {
                if self.object_type == ObjectKind::Path && self.path_filter != PathFilter::All {
                    ConditionValue::Path { value: self.path_sub_filter() }
                } else {
                    ConditionValue::ObjectType { value: self.object_type }
                }
            }
            ConditionField::Name => ConditionValue::Name { value: self.name.clone() },
        };
        Ok(SearchCondition { field: self.field, op: self.op, value })
    }

    fn effective_tolerance(&self, color_max: f64) -> f64 {
        self.tolerance.clamp(0.0, color_max)
    }

    /// Compact human-readable clause for the live precedence summary.
    pub fn summary(&self) -> String {
        match self.field {
            ConditionField::Text => {
                let pat = if self.text.is_empty() { "…" } else { self.text.as_str() };
                match self.op {
                    ConditionOp::Contains => i18n_fmt(tl!("Text contains \"{pattern}\""), &[("pattern", pat)]),
                    ConditionOp::Equals => i18n_fmt(tl!("Text = \"{pattern}\""), &[("pattern", pat)]),
                    ConditionOp::StartsWith => i18n_fmt(tl!("Text starts with \"{pattern}\""), &[("pattern", pat)]),
                    ConditionOp::Regex => i18n_fmt(tl!("Text /{pattern}/"), &[("pattern", pat)]),
                    _ => i18n_fmt(tl!("Text \"{pattern}\""), &[("pattern", pat)]),
                }
            }
            ConditionField::FillColor | ConditionField::StrokeColor => {
                let color_label = self.color.map_or_else(|| tl!("none").to_string(), format_color_hex);
                let is_fill = self.field == ConditionField::FillColor;
                match (is_fill, self.op) {
                    (true, ConditionOp::Is) => i18n_fmt(tl!("Fill {color}"), &[("color", &color_label)]),
                    (true, ConditionOp::IsNot) => i18n_fmt(tl!("Fill != {color}"), &[("color", &color_label)]),
                    (true, ConditionOp::Near) => i18n_fmt(tl!("Fill ~ {color}"), &[("color", &color_label)]),
                    (false, ConditionOp::Is) => i18n_fmt(tl!("Stroke {color}"), &[("color", &color_label)]),
                    (false, ConditionOp::IsNot) => i18n_fmt(tl!("Stroke != {color}"), &[("color", &color_label)]),
                    (false, ConditionOp::Near) => i18n_fmt(tl!("Stroke ~ {color}"), &[("color", &color_label)]),
                    (true, _) => i18n_fmt(tl!("Fill {color}"), &[("color", &color_label)]),
                    (false, _) => i18n_fmt(tl!("Stroke {color}"), &[("color", &color_label)]),
                }
            }
            ConditionField::StrokeWeight => {
                let v = fmt_num(self.number.unwrap_or(1.0));
                i18n_fmt(tl!("Stroke {op} {value} pt"), &[("op", tl!(self.op.label())), ("value", &v)])
            }
            ConditionField::Opacity => {
                let v = fmt_num(self.number.unwrap_or(100.0));
                i18n_fmt(tl!("Opacity {op} {value}%"), &[("op", tl!(self.op.label())), ("value", &v)])
            }
            ConditionField::Font => {
                let fam = if self.font.trim().is_empty() { tl!("any") } else { self.font.trim() };
                i18n_fmt(tl!("Font {op} {font}"), &[("op", tl!(self.op.label())), ("font", fam)])
            }
            ConditionField::FontSize => {
                let v = fmt_num(self.number.unwrap_or(12.0));
                i18n_fmt(tl!("Font Size {op} {value} pt"), &[("op", tl!(self.op.label())), ("value", &v)])
            }
            ConditionField::Type => {
                let base = if self.object_type == ObjectKind::Path {
                    match self.path_filter {
                        PathFilter::All => tl!("Path").to_string(),
                        PathFilter::OpenClosed => {
                            let state = if self.path_closed { tl!("Closed") } else { shape_word("Open") };
                            i18n_fmt(tl!("Path ({state})"), &[("state", state)])
                        }
                        PathFilter::Compound => {
                            let state = if self.path_compound { shape_word("Compound") } else { tl!("Non Compound") };
                            i18n_fmt(tl!("Path ({state})"), &[("state", state)])
                        }
                        PathFilter::PointCount => {
                            let lo = self.path_points_min.map(fmt_num);
                            let hi = self.path_points_max.map(fmt_num);
                            match (lo, hi) {
                                (Some(a), Some(b)) => i18n_fmt(tl!("Path ({min}-{max} pts)"), &[("min", &a), ("max", &b)]),
                                (Some(a), None) => i18n_fmt(tl!("Path (>= {min} pts)"), &[("min", &a)]),
                                (None, Some(b)) => i18n_fmt(tl!("Path (<= {max} pts)"), &[("max", &b)]),
                                (None, None) => tl!("Path (Points)").to_string(),
                            }
                        }
                        PathFilter::Length => {
                            let lo = self.path_len_min.map(fmt_num);
                            let hi = self.path_len_max.map(fmt_num);
                            match (lo, hi) {
                                (Some(a), Some(b)) => i18n_fmt(tl!("Path ({min}-{max} pt)"), &[("min", &a), ("max", &b)]),
                                (Some(a), None) => i18n_fmt(tl!("Path (>= {min} pt)"), &[("min", &a)]),
                                (None, Some(b)) => i18n_fmt(tl!("Path (<= {max} pt)"), &[("max", &b)]),
                                (None, None) => tl!("Path (Length)").to_string(),
                            }
                        }
                    }
                } else {
                    shape_word(self.object_type.label()).to_string()
                };
                match self.op {
                    ConditionOp::Is => base,
                    ConditionOp::IsNot => i18n_fmt(tl!("not {type}"), &[("type", &base)]),
                    _ => base,
                }
            }
            ConditionField::Name => {
                let pat = if self.name.is_empty() { "…" } else { self.name.as_str() };
                i18n_fmt(tl!("Name {op} \"{pattern}\""), &[("op", tl!(self.op.label())), ("pattern", pat)])
            }
        }
    }
}

/// A word about the kind or the state of an object, in the `shape` context: several languages use another word for it
/// than for the command or the heading with the same English text.
fn shape_word(word: &'static str) -> &'static str {
    crate::i18n::tr_ctx(crate::i18n::current(), "shape", word)
}

fn default_number_for(field: ConditionField) -> f64 {
    match field {
        ConditionField::StrokeWeight => 1.0,
        ConditionField::Opacity => 100.0,
        ConditionField::FontSize => 12.0,
        _ => 0.0,
    }
}

fn fmt_num(v: f64) -> String {
    if (v - v.round()).abs() < 1e-6 { format!("{}", v.round() as i64) } else { v.to_string() }
}

fn format_color_hex(c: Color) -> String {
    let [r, g, b] = c.to_rgb();
    format!(
        "#{:02X}{:02X}{:02X}",
        (r.clamp(0.0, 1.0) * 255.0).round() as u8,
        (g.clamp(0.0, 1.0) * 255.0).round() as u8,
        (b.clamp(0.0, 1.0) * 255.0).round() as u8
    )
}

type DocStateKey = (u64, u64, Option<NodeId>, bool, usize);

#[derive(Clone, Debug)]
struct MatchCache {
    doc_key: DocStateKey,
    query: SearchQuery,
    result: Result<Arc<[u64]>, String>,
}

/// Persistent UI state for the **Advanced Search & Replace** panel (not saved to disk).
#[derive(Clone, Debug)]
pub struct SearchReplaceUi {
    /// Selects the portion of the document to search.
    pub scope: ScopeChoice,
    /// Stores the condition rows in display order.
    pub conditions: Vec<ConditionRow>,
    /// Stores the logical connectors between adjacent rows.
    pub joiners: Vec<LogicOp>,
    next_id: u64,
    /// Selects the attribute to replace.
    pub replace_field: ReplaceField,
    /// Holds the replacement text.
    pub replace_text: String,
    /// The Replace color, with its link to a swatch.
    pub(crate) replace_pick: ColorPick,
    /// Holds the optional numeric replacement value.
    pub replace_number: Option<f64>,
    /// Holds the replacement font family.
    pub replace_font: String,
    /// Holds the replacement object name.
    pub replace_name: String,
    /// Identifies the captured template object.
    pub replace_shape_id: Option<u64>,
    /// Holds the display name of the captured template object.
    pub replace_shape_label: Option<String>,
    /// The uid and the revert count of the document the Shape capture came from. An object id names
    /// that object only there, and only until File > Revert.
    pub replace_shape_doc: Option<(u64, u64)>,
    /// Tracks the index to use for Find Next.
    pub find_cursor: usize,
    /// Identifies the last match reached by Find Next.
    pub last_found_id: Option<u64>,
    /// Selection captured when entering Selection scope (or when the user changes selection),
    /// kept separate from matches selected by Find Next / Select All.
    selection_roots: Option<Vec<u64>>,
    /// The selection `selection_roots` still holds for: the one they were taken from, or the one that Find Next or
    /// Select All made since.
    seen_selection: Option<SeenSelection>,
    /// Whether the panel menu item `Add <Highlight> option` is checked.
    pub show_highlight: bool,
    /// Whether canvas highlight outlines are currently shown.
    pub highlight_active: bool,
    /// Document uid whose art is highlighted.
    pub highlighted_doc: Option<u64>,
    /// Document revision for `highlighted_ids`.
    pub highlighted_revision: u64,
    /// Matched node ids currently highlighted on the canvas.
    pub highlighted_ids: Arc<[u64]>,
    /// Stores the message shown below the search controls.
    pub status: Option<(Tone, String)>,
    cache: Option<MatchCache>,
    /// The uid and the revert count of the document the panel showed last.
    last_doc: Option<(u64, u64)>,
}

impl Default for SearchReplaceUi {
    fn default() -> Self {
        Self {
            scope: ScopeChoice::Document,
            conditions: vec![ConditionRow::new(1, ConditionField::Text)],
            joiners: Vec::new(),
            next_id: 2,
            replace_field: ReplaceField::None,
            replace_text: String::new(),
            replace_pick: ColorPick::color(Color::BLACK),
            replace_number: Some(1.0),
            replace_font: String::new(),
            replace_name: String::new(),
            replace_shape_id: None,
            replace_shape_label: None,
            replace_shape_doc: None,
            find_cursor: 0,
            last_found_id: None,
            selection_roots: None,
            seen_selection: None,
            show_highlight: false,
            highlight_active: false,
            highlighted_doc: None,
            highlighted_revision: 0,
            highlighted_ids: Arc::default(),
            status: None,
            cache: None,
            last_doc: None,
        }
    }
}

impl SearchReplaceUi {
    /// Whether the panel has fewer than [`MAX_CONDITIONS`] conditions.
    pub fn can_add_condition(&self) -> bool {
        self.conditions.len() < MAX_CONDITIONS
    }

    /// Appends a new condition row (up to `MAX_CONDITIONS`) linked with `AND`.
    pub fn add_condition(&mut self) {
        if !self.can_add_condition() {
            return;
        }
        let next_field = self.pick_unused_field();
        let id = self.next_id;
        self.next_id += 1;
        self.conditions.push(ConditionRow::new(id, next_field));
        self.joiners.push(LogicOp::And);
        self.invalidate_cache();
    }

    /// Removes the condition at `idx`, except the last one left, with one of the joiners beside it: an `and` when there is
    /// one, so that an `or` still separates the groups on its two sides.
    pub fn remove_condition(&mut self, idx: usize) {
        if self.conditions.len() <= 1 || idx >= self.conditions.len() {
            return;
        }
        self.conditions.remove(idx);
        let before = idx.checked_sub(1);
        let beside = [before, Some(idx)].into_iter().flatten().filter(|at| *at < self.joiners.len());
        if let Some(at) = beside.min_by_key(|at| self.joiners[*at] == LogicOp::Or) {
            self.joiners.remove(at);
        }
        self.invalidate_cache();
    }

    /// Changes row `idx`'s field, clamping its operator and value.
    pub fn set_row_field(&mut self, idx: usize, field: ConditionField) {
        if let Some(row) = self.conditions.get_mut(idx) {
            row.set_field(field);
        }
        self.invalidate_cache();
    }

    /// Sets the `Replace with` target field.
    pub fn set_replace_field(&mut self, field: ReplaceField) {
        if self.replace_field == field {
            return;
        }
        self.replace_field = field;
        self.reset_replace_value_default(field);
    }

    fn reset_replace_value_default(&mut self, field: ReplaceField) {
        match field {
            ReplaceField::StrokeWeight => self.replace_number = Some(1.0),
            ReplaceField::Opacity => self.replace_number = Some(100.0),
            ReplaceField::FontSize => self.replace_number = Some(12.0),
            _ => {}
        }
    }

    fn pick_unused_field(&self) -> ConditionField {
        let used: HashSet<ConditionField> = self.conditions.iter().map(|c| c.field).collect();
        [
            ConditionField::FillColor,
            ConditionField::StrokeWeight,
            ConditionField::Type,
            ConditionField::StrokeColor,
            ConditionField::Opacity,
            ConditionField::Font,
            ConditionField::FontSize,
            ConditionField::Name,
            ConditionField::Text,
        ]
        .into_iter()
        .find(|f| !used.contains(f))
        .unwrap_or(ConditionField::FillColor)
    }

    /// Clears the canvas highlight and its recorded matches.
    pub fn clear_highlight(&mut self) {
        self.highlight_active = false;
        self.highlighted_doc = None;
        self.highlighted_revision = 0;
        self.highlighted_ids = Arc::default();
    }

    /// Discards the cached search result.
    pub fn invalidate_cache(&mut self) {
        self.cache = None;
    }

    /// Populates up to [`MAX_CONDITIONS`] common traits across `nodes` linked with `AND`.
    /// When a single node is given, delegates to [`Self::populate_from_node`]. When multiple nodes
    /// share no common trait (default `100%` opacity is excluded so unrelated opaque objects do not
    /// trivially match), falls back to up to [`MAX_CONDITIONS`] deduplicated per-object traits
    /// linked with `OR`.
    pub fn populate_from_nodes(&mut self, nodes: &[&Node], mode: ColorMode) {
        const NUM_EPS: f64 = 1e-6;
        const OPACITY_EPS: f64 = 1e-4;

        let Some(&first) = nodes.first() else { return };
        if nodes.len() == 1 {
            self.populate_from_node(first);
            return;
        }

        let mut rows: Vec<ConditionRow> = Vec::new();
        let mut alloc = |field: ConditionField| {
            let id = self.next_id;
            self.next_id += 1;
            ConditionRow::new(id, field)
        };
        fn primary_run(node: &Node) -> Option<(&vectorcraft_doc::TextObject, &vectorcraft_doc::TextRun)> {
            match &node.kind {
                NodeKind::Text(t) => t.runs.iter().find(|r| !r.text.is_empty()).or_else(|| t.runs.first()).map(|r| (t.as_ref(), r)),
                _ => None,
            }
        }
        let paints_of = |node: &Node| {
            if let Some((_, run)) = primary_run(node) {
                (run.style.fill.clone(), run.style.stroke.clone())
            } else if supports_paint(node) {
                crate::color_fields::paints(node)
            } else {
                (Paint::None, Paint::None)
            }
        };
        let stroke_w_of = |node: &Node| {
            if let Some((t, run)) = primary_run(node) {
                if run.style.stroke.is_none() {
                    0.0
                } else {
                    let mean = || vectorcraft_doc::Scaling::factor(t.xf).filter(|k| k.is_finite() && *k > 1e-12);
                    let k = t.stroke_scale().filter(|k| k.is_finite() && *k > 0.0).or_else(mean).unwrap_or(1.0);
                    run.style.stroke_width * k
                }
            } else {
                stroke_width_shown(node)
            }
        };

        // 1. Common traits across all selected objects (`AND`, capped at `MAX_CONDITIONS`).
        if let Some(kind) = ObjectKind::from_node(first)
            && nodes[1..].iter().all(|n| ObjectKind::from_node(n) == Some(kind))
        {
            let mut r = alloc(ConditionField::Type);
            r.object_type = kind;
            rows.push(r);
        }

        let (first_fill, first_stroke) = paints_of(first);
        let first_stroke_w = stroke_w_of(first);
        if rows.len() < MAX_CONDITIONS
            && supports_paint(first)
            && let Some(c) = first_fill.color()
            && nodes[1..].iter().all(|n| supports_paint(n) && similar_paint(&paints_of(n).0, &first_fill, 0.0, mode))
        {
            let mut r = alloc(ConditionField::FillColor);
            r.color = Some(c);
            rows.push(r);
        }

        if rows.len() < MAX_CONDITIONS
            && supports_paint(first)
            && let Some(sc) = first_stroke.color()
            && nodes[1..].iter().all(|n| supports_paint(n) && similar_paint(&paints_of(n).1, &first_stroke, 0.0, mode))
        {
            let mut r = alloc(ConditionField::StrokeColor);
            r.color = Some(sc);
            rows.push(r);
        }

        if rows.len() < MAX_CONDITIONS
            && supports_paint(first)
            && !first_stroke.is_none()
            && first_stroke_w > 0.0
            && nodes[1..].iter().all(|n| supports_paint(n) && !paints_of(n).1.is_none() && (stroke_w_of(n) - first_stroke_w).abs() <= NUM_EPS)
        {
            let mut r = alloc(ConditionField::StrokeWeight);
            r.number = Some(first_stroke_w);
            rows.push(r);
        }

        if rows.len() < MAX_CONDITIONS
            && let Some((_, first_run)) = primary_run(first)
            && !first_run.style.font_family.trim().is_empty()
            && nodes[1..]
                .iter()
                .all(|n| primary_run(n).is_some_and(|(_, r)| r.style.font_family.eq_ignore_ascii_case(first_run.style.font_family.trim())))
        {
            let mut r = alloc(ConditionField::Font);
            r.font = first_run.style.font_family.clone();
            rows.push(r);
        }

        if rows.len() < MAX_CONDITIONS
            && let Some((first_text, first_run)) = primary_run(first)
        {
            let shown_size =
                |t: &vectorcraft_doc::TextObject, r: &vectorcraft_doc::TextRun| r.style.size * t.style_scale().map_or(1.0, |sc| sc.points);
            let first_size = shown_size(first_text, first_run);
            if nodes[1..].iter().all(|n| primary_run(n).is_some_and(|(t, r)| (shown_size(t, r) - first_size).abs() <= NUM_EPS)) {
                let mut r = alloc(ConditionField::FontSize);
                r.number = Some(first_size);
                rows.push(r);
            }
        }

        if rows.len() < MAX_CONDITIONS
            && let Some(first_name) = first.name.as_deref().filter(|s| !s.is_empty())
            && nodes[1..].iter().all(|n| n.name.as_deref().is_some_and(|s| s.to_lowercase() == first_name.to_lowercase()))
        {
            let mut r = alloc(ConditionField::Name);
            r.op = ConditionOp::Equals;
            r.name = first_name.to_string();
            rows.push(r);
        }

        let first_op = f64::from(first.opacity) * 100.0;
        if rows.len() < MAX_CONDITIONS
            && (first_op - 100.0).abs() > OPACITY_EPS
            && nodes[1..].iter().all(|n| (f64::from(n.opacity) * 100.0 - first_op).abs() <= OPACITY_EPS)
        {
            let mut r = alloc(ConditionField::Opacity);
            r.number = Some(first_op);
            rows.push(r);
        }

        let joiner = if !rows.is_empty() {
            LogicOp::And
        } else {
            // 2. No shared trait found: build deduplicated per-object alternatives (`OR`).
            for &node in nodes {
                if rows.len() >= MAX_CONDITIONS {
                    break;
                }
                let candidate = if let Some(kind) = ObjectKind::from_node(node) {
                    let mut r = alloc(ConditionField::Type);
                    r.object_type = kind;
                    Some(r)
                } else {
                    let (fill, stroke) = paints_of(node);
                    let stroke_w = stroke_w_of(node);
                    if let Some(c) = fill.color() {
                        let mut r = alloc(ConditionField::FillColor);
                        r.color = Some(c);
                        Some(r)
                    } else if let Some((_, run)) = primary_run(node)
                        && !run.style.font_family.trim().is_empty()
                    {
                        let mut r = alloc(ConditionField::Font);
                        r.font = run.style.font_family.clone();
                        Some(r)
                    } else if let Some(sc) = stroke.color() {
                        let mut r = alloc(ConditionField::StrokeColor);
                        r.color = Some(sc);
                        Some(r)
                    } else if !stroke.is_none() && stroke_w > 0.0 {
                        let mut r = alloc(ConditionField::StrokeWeight);
                        r.number = Some(stroke_w);
                        Some(r)
                    } else if let Some(name) = node.name.as_deref().filter(|s| !s.is_empty()) {
                        let mut r = alloc(ConditionField::Name);
                        r.op = ConditionOp::Equals;
                        r.name = name.to_string();
                        Some(r)
                    } else {
                        let op = f64::from(node.opacity) * 100.0;
                        ((op - 100.0).abs() > OPACITY_EPS).then(|| {
                            let mut r = alloc(ConditionField::Opacity);
                            r.number = Some(op);
                            r
                        })
                    }
                };
                if let Some(candidate) = candidate {
                    let dup = rows.iter().any(|existing| {
                        existing.field == candidate.field
                            && existing.op == candidate.op
                            && match candidate.field {
                                ConditionField::Type => existing.object_type == candidate.object_type,
                                ConditionField::FillColor | ConditionField::StrokeColor => existing
                                    .color
                                    .zip(candidate.color)
                                    .is_some_and(|(a, b)| similar_paint(&Paint::solid(a), &Paint::solid(b), 0.0, mode)),
                                ConditionField::Font => existing.font.eq_ignore_ascii_case(&candidate.font),
                                ConditionField::StrokeWeight | ConditionField::FontSize => {
                                    existing.number.zip(candidate.number).is_some_and(|(a, b)| (a - b).abs() <= NUM_EPS)
                                }
                                ConditionField::Opacity => existing.number.zip(candidate.number).is_some_and(|(a, b)| (a - b).abs() <= OPACITY_EPS),
                                ConditionField::Name => existing.name.to_lowercase() == candidate.name.to_lowercase(),
                                ConditionField::Text => existing.text == candidate.text,
                            }
                    });
                    if !dup {
                        rows.push(candidate);
                    }
                }
            }
            if rows.is_empty() {
                let mut r = alloc(ConditionField::Opacity);
                r.number = Some(f64::from(first.opacity) * 100.0);
                rows.push(r);
            }
            LogicOp::Or
        };

        self.joiners = vec![joiner; rows.len().saturating_sub(1)];
        self.conditions = rows;
        self.status = None;
        self.invalidate_cache();
    }

    /// Populates up to 3 core traits (`Type`, `Fill Color`, and `Stroke Color` / `Stroke Weight` / `Font`)
    /// from the primary selected node, linked with `AND`. Stores exact `Color` values so CMYK, Gray,
    /// Spot, and RGB colors match identically without lossy hex conversion. A group, an image and other art that paint
    /// conditions never match gives none of them.
    pub fn populate_from_node(&mut self, node: &Node) {
        let mut rows = Vec::new();
        let mut alloc = |field: ConditionField| {
            let id = self.next_id;
            self.next_id += 1;
            ConditionRow::new(id, field)
        };

        if let Some(kind) = ObjectKind::from_node(node) {
            let mut r = alloc(ConditionField::Type);
            r.object_type = kind;
            rows.push(r);
        }

        let (fill, stroke_paint) = if supports_paint(node) { crate::color_fields::paints(node) } else { (Paint::None, Paint::None) };
        let stroke_width = stroke_width_shown(node);
        if let Some(c) = fill.color()
            && rows.len() < MAX_CONDITIONS
        {
            let mut r = alloc(ConditionField::FillColor);
            r.color = Some(c);
            rows.push(r);
        }

        if rows.len() < MAX_CONDITIONS {
            if let NodeKind::Text(t) = &node.kind
                && let Some(run) = t.runs.first()
            {
                let mut r = alloc(ConditionField::Font);
                r.font = run.style.font_family.clone();
                rows.push(r);
            } else if let Some(sc) = stroke_paint.color() {
                let mut r = alloc(ConditionField::StrokeColor);
                r.color = Some(sc);
                rows.push(r);
            } else if !stroke_paint.is_none() && stroke_width > 0.0 {
                let mut r = alloc(ConditionField::StrokeWeight);
                r.number = Some(stroke_width);
                rows.push(r);
            }
        }

        if rows.is_empty() {
            let mut r = alloc(ConditionField::Opacity);
            r.number = Some(f64::from(node.opacity) * 100.0);
            rows.push(r);
        }

        self.joiners = vec![LogicOp::And; rows.len().saturating_sub(1)];
        self.conditions = rows;
        self.status = None;
        self.invalidate_cache();
    }

    /// Splits `0..conditions.len()` into consecutive `AND`-linked ranges separated by `OR`.
    pub fn and_groups(&self) -> Vec<Range<usize>> {
        if self.conditions.is_empty() {
            return Vec::new();
        }
        let mut groups = Vec::new();
        let mut start = 0;
        for (i, op) in self.joiners.iter().enumerate() {
            if *op == LogicOp::Or {
                groups.push(start..i + 1);
                start = i + 1;
            }
        }
        groups.push(start..self.conditions.len());
        groups
    }

    /// Single-line muted summary showing explicit `AND`-before-`OR` precedence when 2+ conditions exist.
    pub fn live_summary(&self) -> String {
        let and_sep = format!(" {} ", tl!("and"));
        let or_sep = format!(" {} ", tl!("or"));
        let groups = self.and_groups();
        let multi_groups = groups.len() > 1;
        groups
            .into_iter()
            .map(|range| {
                let parts: Vec<String> = self.conditions[range.clone()].iter().map(ConditionRow::summary).collect();
                let joined = parts.join(&and_sep);
                if multi_groups && parts.len() > 1 { format!("({joined})") } else { joined }
            })
            .collect::<Vec<_>>()
            .join(&or_sep)
    }

    fn build_query(&self, active_artboard: usize, color_max: f64) -> Result<SearchQuery, String> {
        let mut conditions = Vec::with_capacity(self.conditions.len());
        for row in &self.conditions {
            conditions.push(row.to_condition(color_max)?);
        }
        let roots = (self.scope == ScopeChoice::Selection).then(|| self.selection_roots.clone()).flatten();
        Ok(SearchQuery {
            scope: self.scope.to_engine(active_artboard),
            conditions,
            joiners: self.joiners.clone(),
            include_locked_hidden: false,
            roots,
        })
    }

    /// Converts the replacement controls into an engine action.
    pub fn build_replace(&self) -> Result<ReplaceAction, String> {
        Ok(match self.replace_field {
            ReplaceField::None => ReplaceAction::None,
            ReplaceField::Text => ReplaceAction::Text(self.replace_text.clone()),
            ReplaceField::FillColor => self.replace_color_action(true),
            ReplaceField::StrokeColor => self.replace_color_action(false),
            ReplaceField::StrokeWeight => {
                ReplaceAction::StrokeWeight(self.replace_number.ok_or_else(|| tl!("Enter a replacement number").to_string())?)
            }
            ReplaceField::Opacity => ReplaceAction::Opacity(self.replace_number.ok_or_else(|| tl!("Enter a replacement number").to_string())?),
            ReplaceField::Font if self.replace_font.trim().is_empty() => return Err(tl!("Select a replacement font").to_string()),
            ReplaceField::Font => ReplaceAction::Font(self.replace_font.clone()),
            ReplaceField::FontSize => ReplaceAction::FontSize(self.replace_number.ok_or_else(|| tl!("Enter a replacement number").to_string())?),
            ReplaceField::Name => ReplaceAction::Name(self.replace_name.clone()),
            ReplaceField::Shape => {
                let id = self.replace_shape_id.ok_or_else(|| tl!("Capture a shape from the selection first").to_string())?;
                ReplaceAction::Shape(id)
            }
        })
    }

    fn replace_color_action(&self, fill: bool) -> ReplaceAction {
        let color = self.replace_pick.paint().color();
        if let Some((swatch, tint)) = self.replace_pick.swatch_choice() {
            let swatch = swatch.to_owned();
            if fill { ReplaceAction::FillSwatch { swatch, tint } } else { ReplaceAction::StrokeSwatch { swatch, tint } }
        } else if fill {
            ReplaceAction::FillColor(color)
        } else {
            ReplaceAction::StrokeColor(color)
        }
    }
}

fn document_and_system_fonts(app: &VectorcraftApp, current: &str) -> Vec<Entry<String>> {
    let mut seen = HashSet::from([String::new()]);
    let mut entries = vec![Entry::new(String::new(), tl!("Select font…").to_string())];
    if let Some(st) = app.session.active() {
        st.doc.walk(|n| {
            if let NodeKind::Text(t) = &n.kind {
                for r in &t.runs {
                    let fam = r.style.font_family.trim();
                    if !fam.is_empty() && seen.insert(fam.to_string()) {
                        entries.push(Entry::new(fam.to_string(), fam.to_string()));
                    }
                }
            }
        });
    }
    for fam in vectorcraft_text::FontDb::global().family_list().iter() {
        if seen.insert(fam.clone()) {
            entries.push(Entry::new(fam.clone(), fam.clone()));
        }
    }
    let cur = current.trim();
    if !cur.is_empty() && seen.insert(cur.to_string()) {
        entries.push(Entry::new(cur.to_string(), cur.to_string()));
    }
    entries
}

/// A document's selection: its count of selection changes and the selected ids. The count tells a selection apart from an
/// earlier one of the same objects, with other selections between them.
type SeenSelection = (u64, Vec<u64>);

/// Undo, Redo and a canceled undo group count as a selection change even when they bring back the same selection. They
/// count as a restore too, so the restores are taken off.
fn current_selection(st: &DocState) -> SeenSelection {
    (st.selections.wrapping_sub(st.history_restores), st.selection.objects.iter().map(|id| id.0).collect())
}

/// Keeps the Selection scope after the panel itself changed the selection.
fn keep_selection_roots(app: &mut VectorcraftApp) {
    if app.ui.search_replace_panel.scope == ScopeChoice::Selection {
        app.ui.search_replace_panel.seen_selection = app.session.active().map(current_selection);
    }
}

fn sync_selection_roots(app: &mut VectorcraftApp) {
    let Some(st) = app.session.active() else {
        app.ui.search_replace_panel.selection_roots = None;
        app.ui.search_replace_panel.seen_selection = None;
        return;
    };
    let document = Some((st.uid, st.reverts));
    let current = current_selection(st);
    let panel = &mut app.ui.search_replace_panel;
    if panel.last_doc != document {
        panel.last_doc = document;
        panel.find_cursor = 0;
        panel.last_found_id = None;
        panel.selection_roots = None;
        panel.seen_selection = None;
        panel.cache = None;
        // The id of a captured Shape can name a different object now.
        panel.replace_shape_id = None;
        panel.replace_shape_label = None;
        panel.replace_shape_doc = None;
    }
    if panel.scope != ScopeChoice::Selection {
        panel.selection_roots = None;
        panel.seen_selection = None;
        return;
    }
    if panel.selection_roots.is_none() || panel.seen_selection.as_ref() != Some(&current) {
        panel.selection_roots = Some(current.1.clone());
        panel.seen_selection = Some(current);
        panel.find_cursor = 0;
        panel.last_found_id = None;
        panel.cache = None;
    }
}

fn cached_matches(app: &mut VectorcraftApp, active_artboard: usize) -> Result<Arc<[u64]>, String> {
    let Some(st) = app.session.active() else {
        return Ok(Arc::default());
    };
    let doc_key: DocStateKey = (st.uid, st.revision, st.isolation, app.session.guides_locked(), active_artboard);
    sync_selection_roots(app);

    let query = app.ui.search_replace_panel.build_query(active_artboard, color_max(app))?;
    if let Some(cached) = app.ui.search_replace_panel.cache.as_ref()
        && cached.query == query
        && (cached.doc_key == doc_key || app.session.in_interaction())
    {
        return cached.result.clone();
    }

    let result: Result<Arc<[u64]>, String> =
        evaluate_query(&app.session, &query).map(|ids| ids.into_iter().map(|id| id.0).collect()).map_err(|e| e.to_string());
    if let Ok(ids) = &result {
        let panel = &mut app.ui.search_replace_panel;
        if let Some(last) = panel.last_found_id {
            if let Some(pos) = ids.iter().position(|&id| id == last) {
                panel.find_cursor = (pos + 1) % ids.len();
            } else {
                panel.find_cursor = 0;
                panel.last_found_id = None;
            }
        } else if panel.find_cursor >= ids.len() {
            panel.find_cursor = 0;
        }
    }
    app.ui.search_replace_panel.cache = Some(MatchCache { doc_key, query, result: result.clone() });
    result
}

/// Applies a color picked from the Color Picker or Swatches panel to a condition row or Replace well.
pub(crate) fn set_color(app: &mut VectorcraftApp, row_id: u64, replace: bool, pick: ColorPick) {
    let panel = &mut app.ui.search_replace_panel;
    if replace {
        panel.replace_pick = pick;
    } else if let Some(row) = panel.conditions.iter_mut().find(|r| r.id == row_id) {
        row.color = pick.paint().color();
        panel.invalidate_cache();
    }
    panel.status = None;
}

/// Updates the Replace color when its swatch is renamed or removed.
pub(crate) fn follow_swatch_edit(app: &mut VectorcraftApp, uid: u64, edit: &vectorcraft_engine::swatch_state::SwatchEdit) {
    let panel = &mut app.ui.search_replace_panel;
    if let Some(pick) = panel.replace_pick.after_swatch_edit(uid, edit) {
        panel.replace_pick = pick;
    }
}

/// Keeps the Replace color without its swatch, after more swatch edits than the session keeps notices of: the picked name
/// may belong to another swatch now.
pub(crate) fn forget_swatch_picks(app: &mut VectorcraftApp) {
    let panel = &mut app.ui.search_replace_panel;
    if let Some(pick) = panel.replace_pick.without_swatch() {
        panel.replace_pick = pick;
    }
}

fn refresh_replace_swatch(app: &mut VectorcraftApp) {
    if let Some(pick) = app.ui.search_replace_panel.replace_pick.refreshed(app) {
        app.ui.search_replace_panel.replace_pick = pick;
    }
}

/// The rows of the panel's (≡) menu.
pub(crate) fn menu_rows(_app: &VectorcraftApp) -> Vec<PanelRow> {
    vec![PanelRow::Command(CommandRef::new(TOGGLE_HIGHLIGHT_CMD))]
}

/// Titles, checks, and enabled state of the panel menu's rows.
pub(crate) fn menu_states(app: &VectorcraftApp, states: &mut CommandStates) {
    let on = app.ui.search_replace_panel.show_highlight;
    states.set(CommandRef::new(TOGGLE_HIGHLIGHT_CMD), CommandState::new().title(tl!("Add <Highlight> option")).checked(on).enabled(true));
}

/// Runs the panel menu command.
pub(crate) fn run(app: &mut VectorcraftApp, id: &str, _params: &Value) -> Option<Result<Value, String>> {
    if id != TOGGLE_HIGHLIGHT_CMD {
        return None;
    }
    let panel = &mut app.ui.search_replace_panel;
    panel.show_highlight = !panel.show_highlight;
    if !panel.show_highlight {
        panel.clear_highlight();
    }
    Some(Ok(json!({ "showHighlight": panel.show_highlight })))
}

/// What the color wells reported in one pass.
#[derive(Default)]
struct ColorWellAction {
    activate: Option<ColorField>,
    /// The eyedropper of a field was turned on or off.
    sample: Option<(ColorField, bool)>,
    open_picker: Option<(ColorField, Option<Color>)>,
    /// A drag from a panel was dropped on a field.
    dropped: Option<(ColorField, PanelDrag)>,
    shown: Vec<(ColorField, egui::Rect)>,
}

/// What a color well needs to know of the app.
#[derive(Clone, Copy, Default)]
struct WellState {
    active: Option<ColorField>,
    sampling: bool,
    /// The uid and the revert count of the active document.
    document: Option<(u64, u64)>,
}

impl WellState {
    fn of(app: &VectorcraftApp) -> Self {
        let document = app.session.active().map(|st| (st.uid, st.reverts));
        WellState { active: color_fields::active(app), sampling: color_fields::sampling(app), document }
    }
}

#[derive(Default)]
struct BodyClicks {
    from_selection: bool,
    capture_replace_shape: bool,
    add_condition: bool,
    remove_idx: Option<usize>,
    find_next: bool,
    color_actions: ColorWellAction,
}

#[derive(Default)]
struct FooterClicks {
    find_next: bool,
    select_all: bool,
    highlight: bool,
    replace_all: bool,
}

/// The chip and the eyedropper of `field`, which shows `pick`. A click on the chip opens the Color Picker. It and keyboard
/// focus make the field active, so that clicks in the Swatch Strip and the Swatches panel set it. A color or None dragged
/// from a panel sets it too.
fn show_color_well(ui: &mut Ui, field: ColorField, pick: &ColorPick, state: WellState, actions: &mut ColorWellAction) {
    let ColorField::SearchReplace { row, replace } = field;
    let (label, dropper_label) = if replace {
        (tl!("Pick Replace Color"), tl!("Take the Replace color from the art"))
    } else {
        (tl!("Pick Find Color"), tl!("Take the Find color from the art"))
    };
    let color = pick.paint().color();
    let active = state.active == Some(field);
    let slot = DropAction::<PanelDrag>::new(move |drag| color_fields::takes_drag(drag, state.document));
    let slot = slot.id_salt(("sr-color", row, replace)).show(ui, |ui, _| {
        Row::new().wrap(false).show(ui, |ui, _| {
            let fill = color.map_or(SwatchFill::None, |c| SwatchFill::Color(Mixed::Same(crate::panels::srgba(&c))));
            let mut chip = Swatch::with_fill(label, fill)
                .size(ControlSize::Sm)
                .selected(active)
                .tooltip(tl!("Click to choose a color"))
                .description(pick.text())
                .id_salt("sr-chip");
            if color.is_some() {
                chip = chip.face(paint_preview::rect_face(pick.paint()));
            }
            let chip = chip.show(ui);
            // A click's own focus comes with its press, before the click says what it does.
            let by_pointer = ui.input(|i| i.pointer.any_down() || i.pointer.any_released());
            if chip.clicked {
                actions.open_picker = Some((field, color));
            }
            if chip.clicked || chip.response.gained_focus() && !by_pointer {
                actions.activate = Some(field);
            }
            if let Some(on) = DropperButton::new(dropper_label, Bind::given(active && state.sampling)).show(ui).edit.value() {
                actions.sample = Some((field, *on));
            }
        });
    });
    if let Some(drag) = slot.output.dropped {
        actions.dropped = Some((field, drag));
    }
    if !ui.is_sizing_pass() {
        actions.shown.push((field, slot.output.response.rect.intersect(ui.clip_rect())));
    }
}

/// Carries out what the color wells reported in this pass of `ui`.
fn run_color_actions(app: &mut VectorcraftApp, ui: &Ui, actions: ColorWellAction) {
    let ColorWellAction { activate, sample, open_picker, dropped, shown } = actions;
    if activate.is_some() || sample.is_some() || dropped.is_some() {
        ui.ctx().request_repaint();
    }
    for (field, rect) in shown {
        color_fields::note_area(app, ui, AreaOf::Field(field), rect);
    }
    if let Some(field) = activate {
        color_fields::activate(app, field);
    }
    if let Some((field, on)) = sample {
        color_fields::set_sampling(app, field, on);
    }
    if let Some((field, drag)) = dropped {
        color_fields::take_drop(app, field, &drag);
    }
    if let Some((ColorField::SearchReplace { row, replace }, color)) = open_picker
        && let Err(err) = crate::dialogs::color_picker::open_for_search_replace(app, row, replace, color)
    {
        app.ui.search_replace_panel.status = Some((Tone::Bad, err));
    }
}

/// The units that each kind of length is shown and typed in.
#[derive(Clone, Copy)]
struct PanelLengths {
    /// For stroke weights.
    stroke: LengthUnits,
    /// For font sizes.
    font: LengthUnits,
    /// For path lengths.
    path: LengthUnits,
}

impl PanelLengths {
    fn of(app: &VectorcraftApp) -> Self {
        Self { stroke: stroke_lengths(app), font: type_lengths(app), path: general_lengths(app) }
    }
}

struct RowRenderCtx<'a> {
    can_remove: bool,
    /// Whether the value and the Remove button take a line of their own under the field and the operator.
    two_lines: bool,
    color_max: f64,
    lengths: PanelLengths,
    fonts: &'a [Entry<String>],
    wells: WellState,
}

fn show_condition_row(
    ui: &mut Ui,
    idx: usize,
    row: &mut ConditionRow,
    ctx: &RowRenderCtx<'_>,
    row_regex_err: Option<&str>,
    clicks: &mut BodyClicks,
) -> Option<ConditionField> {
    let mut changed_field = None;
    Stack::new().id_salt(("sr-row-stack", row.id)).fill_width().show(ui, |ui, _| {
        // The value and the Remove button follow the field and the operator on the same line, or on the next one in a
        // narrow panel.
        Row::new().id_salt(("sr-row", row.id)).fill_width().wrap(false).show(ui, |ui, _| {
            changed_field = show_field_and_operator(ui, row);
            if !ctx.two_lines {
                show_condition_value(ui, idx, row, ctx, row_regex_err, clicks);
            }
        });
        if ctx.two_lines {
            Row::new().id_salt(("sr-row-value", row.id)).fill_width().wrap(false).show(ui, |ui, _| {
                show_condition_value(ui, idx, row, ctx, row_regex_err, clicks);
            });
        }
        show_path_filter(ui, row, ctx, clicks);
    });
    changed_field
}

/// The field and operator choices of a condition; the field when the person chose another one.
fn show_field_and_operator(ui: &mut Ui, row: &mut ConditionRow) -> Option<ConditionField> {
    let mut field_entries: Vec<Entry<ConditionField>> = Vec::with_capacity(ConditionField::ALL.len() + 1);
    for (i, f) in ConditionField::ALL.into_iter().enumerate() {
        field_entries.push(Entry::new(f, shape_word(f.label())));
        if i == 0 {
            field_entries.push(Entry::separator());
        }
    }
    let op_entries: Vec<Entry<ConditionOp>> = row.field.operators().iter().copied().map(|o| Entry::new(o, tl!(o.label()))).collect();
    let mut selected_field = row.field;
    Select::new(tl!("Field"), Bind::bound(&mut selected_field), &field_entries).look(SelectLook::Caption).id_salt(("sr-field", row.id)).show(ui);
    Select::new(tl!("Operator"), Bind::bound(&mut row.op), &op_entries).look(SelectLook::Caption).id_salt(("sr-op", row.id)).show(ui);
    (selected_field != row.field).then_some(selected_field)
}

/// The value a condition compares with, and the button that removes the condition.
fn show_condition_value(
    ui: &mut Ui,
    idx: usize,
    row: &mut ConditionRow,
    ctx: &RowRenderCtx<'_>,
    row_regex_err: Option<&str>,
    clicks: &mut BodyClicks,
) {
    let RowRenderCtx { can_remove, color_max, lengths, fonts, wells, .. } = *ctx;
    match row.field {
        ConditionField::Text => {
            let mut field = TextField::new(tl!("Search text"), Bind::bound(&mut row.text))
                .role(TypeRole::Caption)
                .compact()
                .submits()
                .placeholder(if row.op == ConditionOp::Regex { tl!("Regex…") } else { tl!("Text…") })
                .sizing(Sizing::FillWidth)
                .id_salt(("sr-text", row.id));
            if let Some(err) = row_regex_err {
                field = field.unparsed(err.to_owned());
            }
            if field.show(ui).submitted {
                clicks.find_next = true;
            }
            ToggleButton::new("Aa", Bind::bound(&mut row.match_case))
                .size(ControlSize::Sm)
                .tooltip(tl!("Match Case"))
                .id_salt(("sr-case", row.id))
                .show(ui);
            ToggleButton::new("W", Bind::bound(&mut row.whole_word))
                .size(ControlSize::Sm)
                .tooltip(tl!("Whole Word"))
                .id_salt(("sr-word", row.id))
                .show(ui);
        }
        ConditionField::FillColor | ConditionField::StrokeColor => {
            let field = ColorField::SearchReplace { row: row.id, replace: false };
            let pick = row.color.map_or_else(ColorPick::none, ColorPick::color);
            show_color_well(ui, field, &pick, wells, &mut clicks.color_actions);
            if row.op == ConditionOp::Near {
                show_tolerance(ui, row, color_max, clicks);
            }
        }
        ConditionField::StrokeWeight => {
            let out = NumberField::length(tl!("Stroke Weight"), Bind::bound(&mut row.number), lengths.stroke)
                .size(ControlSize::Sm)
                .range(0.0..=1000.0)
                .id_salt(("sr-sw", row.id))
                .show(ui);
            if out.submitted {
                clicks.find_next = true;
            }
        }
        ConditionField::Opacity => {
            let out = NumberField::new(tl!("Opacity %"), Bind::bound(&mut row.number))
                .size(ControlSize::Sm)
                .range(0.0..=100.0)
                .unit("%")
                .id_salt(("sr-op-num", row.id))
                .show(ui);
            if out.submitted {
                clicks.find_next = true;
            }
        }
        ConditionField::Font => {
            Select::new(tl!("Font"), Bind::bound(&mut row.font), fonts).look(SelectLook::Caption).id_salt(("sr-font", row.id)).show(ui);
        }
        ConditionField::FontSize => {
            let out = NumberField::length(tl!("Font Size"), Bind::bound(&mut row.number), lengths.font)
                .size(ControlSize::Sm)
                .range(0.1..=1296.0)
                .id_salt(("sr-fs", row.id))
                .show(ui);
            if out.submitted {
                clicks.find_next = true;
            }
        }
        ConditionField::Type => {
            let entries: Vec<Entry<ObjectKind>> = ObjectKind::ALL.into_iter().map(|k| Entry::new(k, shape_word(k.label()))).collect();
            Select::new(shape_word("Type"), Bind::bound(&mut row.object_type), &entries)
                .look(SelectLook::Caption)
                .id_salt(("sr-type", row.id))
                .show(ui);
            if row.object_type == ObjectKind::Path {
                let path_entries = vec![
                    Entry::new(PathFilter::All, tl!(PathFilter::All.label())),
                    Entry::separator(),
                    Entry::new(PathFilter::OpenClosed, tl!(PathFilter::OpenClosed.label())),
                    Entry::new(PathFilter::Compound, tl!(PathFilter::Compound.label())),
                    Entry::new(PathFilter::PointCount, tl!(PathFilter::PointCount.label())),
                    Entry::new(PathFilter::Length, tl!(PathFilter::Length.label())),
                ];
                Select::new(tl!("Path filter"), Bind::bound(&mut row.path_filter), &path_entries)
                    .look(SelectLook::Caption)
                    .id_salt(("sr-path-filter", row.id))
                    .show(ui);
            }
        }
        ConditionField::Name => {
            let out = TextField::new(tl!("Object name"), Bind::bound(&mut row.name))
                .role(TypeRole::Caption)
                .compact()
                .submits()
                .placeholder(tl!("Name…"))
                .sizing(Sizing::FillWidth)
                .id_salt(("sr-name", row.id))
                .show(ui);
            if out.submitted {
                clicks.find_next = true;
            }
        }
    }

    if can_remove
        && IconButton::new(IconSpec::svg(IconId::new("x")))
            .label(tl!("Remove condition"))
            .tooltip(tl!("Remove condition"))
            .size(ControlSize::Sm)
            .id_salt(("sr-rm", row.id))
            .show(ui)
            .clicked()
    {
        clicks.remove_idx = Some(idx);
    }
}

/// The tolerance of a Near condition. It shows the value that the search uses in this document, and an edit stores a new one.
fn show_tolerance(ui: &mut Ui, row: &mut ConditionRow, color_max: f64, clicks: &mut BodyClicks) {
    let shown = Some(row.effective_tolerance(color_max));
    let mut tolerance = shown;
    let out = NumberField::new(tl!("Tolerance"), Bind::bound(&mut tolerance))
        .size(ControlSize::Sm)
        .range(0.0..=color_max)
        .id_salt(("sr-tol", row.id))
        .show(ui);
    if !out.events.is_empty()
        && tolerance != shown
        && let Some(value) = tolerance
    {
        row.tolerance = value;
    }
    if out.submitted {
        clicks.find_next = true;
    }
}

/// The controls of the chosen Path filter, under a condition whose type is Path.
fn show_path_filter(ui: &mut Ui, row: &mut ConditionRow, ctx: &RowRenderCtx<'_>, clicks: &mut BodyClicks) {
    let lengths = ctx.lengths.path;
    if row.field == ConditionField::Type && row.object_type == ObjectKind::Path {
        match row.path_filter {
            PathFilter::All => {}
            PathFilter::OpenClosed => {
                RadioGroup::new(tl!("Open/Closed"), Bind::bound(&mut row.path_closed)).nav(NavShape::Spatial).id_salt(("sr-path-oc-g", row.id)).show(
                    ui,
                    |ui, _| {
                        Row::new().wrap(true).id_salt(("sr-path-oc-r", row.id)).show(ui, |ui, _| {
                            Radio::new(false).label(shape_word("Open")).show(ui);
                            Radio::new(true).label(tl!("Closed")).show(ui);
                        });
                    },
                );
            }
            PathFilter::Compound => {
                RadioGroup::new(tl!("Compound/Non Compound"), Bind::bound(&mut row.path_compound))
                    .nav(NavShape::Spatial)
                    .id_salt(("sr-path-cmp-g", row.id))
                    .show(ui, |ui, _| {
                        Row::new().wrap(true).id_salt(("sr-path-cmp-r", row.id)).show(ui, |ui, _| {
                            Radio::new(true).label(shape_word("Compound")).show(ui);
                            Radio::new(false).label(tl!("Non Compound")).show(ui);
                        });
                    });
            }
            PathFilter::PointCount => {
                Row::new().wrap(true).fill_width().id_salt(("sr-path-pts", row.id)).show(ui, |ui, _| {
                    Field::new(tl!("Min:")).id_salt(("sr-pts-min-f", row.id)).show(ui, |ui, _| {
                        let out = NumberField::new(tl!("Min:"), Bind::bound(&mut row.path_points_min))
                            .size(ControlSize::Sm)
                            .range(0.0..=100_000.0)
                            .commit_decimals(0)
                            .id_salt(("sr-pts-min", row.id))
                            .show(ui);
                        if out.submitted {
                            clicks.find_next = true;
                        }
                    });
                    Field::new(tl!("Max:")).id_salt(("sr-pts-max-f", row.id)).show(ui, |ui, _| {
                        let out = NumberField::new(tl!("Max:"), Bind::bound(&mut row.path_points_max))
                            .size(ControlSize::Sm)
                            .range(0.0..=100_000.0)
                            .commit_decimals(0)
                            .id_salt(("sr-pts-max", row.id))
                            .show(ui);
                        if out.submitted {
                            clicks.find_next = true;
                        }
                    });
                });
            }
            PathFilter::Length => {
                Row::new().wrap(true).fill_width().id_salt(("sr-path-len", row.id)).show(ui, |ui, _| {
                    Field::new(tl!("Min:")).id_salt(("sr-len-min-f", row.id)).show(ui, |ui, _| {
                        let out = NumberField::length(tl!("Min:"), Bind::bound(&mut row.path_len_min), lengths)
                            .size(ControlSize::Sm)
                            .range(0.0..=1_000_000.0)
                            .id_salt(("sr-len-min", row.id))
                            .show(ui);
                        if out.submitted {
                            clicks.find_next = true;
                        }
                    });
                    Field::new(tl!("Max:")).id_salt(("sr-len-max-f", row.id)).show(ui, |ui, _| {
                        let out = NumberField::length(tl!("Max:"), Bind::bound(&mut row.path_len_max), lengths)
                            .size(ControlSize::Sm)
                            .range(0.0..=1_000_000.0)
                            .id_salt(("sr-len-max", row.id))
                            .show(ui);
                        if out.submitted {
                            clicks.find_next = true;
                        }
                    });
                });
            }
        }
    }
}

/// Compact theme-aware `and` / `or` selector using craft `Select`.
fn show_logic_pill(ui: &mut Ui, idx: usize, op: &mut LogicOp) -> egui::Rect {
    let entries = [Entry::new(LogicOp::And, tl!("and")), Entry::new(LogicOp::Or, tl!("or"))];
    let out = Row::new().align(RowAlign::Center).id_salt(("sr-join-wrap", idx)).show(ui, |ui, _| {
        Select::new(tl!("Logic"), Bind::bound(op), &entries).look(SelectLook::Caption).id_salt(("sr-join-pill", idx)).show(ui);
    });
    out.output.rect
}

/// Renders an `OR` boundary divider line with the centered `or ▾` pill sitting on it.
fn show_or_divider(ui: &mut Ui, idx: usize, op: &mut LogicOp) {
    let line_rect = ui.available_rect_before_wrap();
    let mut pill_rect = egui::Rect::NOTHING;
    let out = Row::new().fill_width().align(RowAlign::Center).id_salt(("sr-or-row", idx)).show(ui, |ui, _| {
        pill_rect = show_logic_pill(ui, idx, op);
    });
    if !ui.is_sizing_pass() && pill_rect.is_positive() {
        let c = Env::of(ui).tokens.tokens().color.line.divider;
        let stroke = Stroke::new(1.0, egui::Color32::from_rgba_unmultiplied(c.0[0], c.0[1], c.0[2], c.0[3]));
        let y = pill_rect.center().y;
        let full_left = out.output.rect.min.x.min(line_rect.min.x);
        let full_right = out.output.rect.max.x.max(line_rect.max.x);
        let gap = 6.0;
        let painter = ui.painter();
        if pill_rect.min.x - gap > full_left {
            painter.line_segment([pos2(full_left, y), pos2(pill_rect.min.x - gap, y)], stroke);
        }
        if full_right > pill_rect.max.x + gap {
            painter.line_segment([pos2(pill_rect.max.x + gap, y), pos2(full_right, y)], stroke);
        }
    }
}

/// Paints the bracket that joins the rows of an `and` group: one line down the end of the gutter, beside the
/// `and` choices, with a mark at each row.
fn paint_and_bracket(ui: &Ui, row_rects: &[egui::Rect]) {
    if ui.is_sizing_pass() || row_rects.len() < 2 {
        return;
    }
    let c = Env::of(ui).tokens.tokens().color.status.good.border;
    let color = egui::Color32::from_rgba_unmultiplied(c.0[0], c.0[1], c.0[2], c.0[3]);
    let stroke = Stroke::new(1.5, color);
    let painter = ui.painter();

    let rows_x = row_rects.iter().map(|r| r.min.x).fold(f32::INFINITY, f32::min);
    let rail_x = rows_x - 4.0;
    painter.vline(rail_x, row_rects[0].center().y..=row_rects[row_rects.len() - 1].center().y, stroke);
    for row in row_rects {
        painter.hline(rail_x..=rows_x + 3.0, row.center().y, stroke);
    }
}

fn pan_into_view_if_offscreen(app: &mut VectorcraftApp, bounds: [f64; 4]) {
    let [x0, y0, x1, y1] = bounds;
    let target_center = craft_geom::Point::new((x0 + x1) * 0.5, (y0 + y1) * 0.5);
    let visible = app.canvas_view().is_some_and(|cv| {
        let p0 = cv.to_screen(craft_geom::Point::new(x0, y0));
        let p1 = cv.to_screen(craft_geom::Point::new(x1, y1));
        let obj_rect = egui::Rect::from_two_pos(Pos2::new(p0.x, p0.y), Pos2::new(p1.x, p1.y));
        cv.rect.intersects(obj_rect)
    });
    if !visible && let Some(v) = app.view_mut() {
        v.center = target_center;
        v.fitted = true;
    }
}

fn row_regex_error(row: &mut ConditionRow) -> Option<String> {
    if row.field != ConditionField::Text || row.op != ConditionOp::Regex || row.text.is_empty() {
        return None;
    }
    let (match_case, whole_word) = (row.match_case, row.whole_word);
    let known = |check: &&RegexCheck| check.pattern == row.text && check.match_case == match_case && check.whole_word == whole_word;
    if let Some(check) = row.regex_check.as_ref().filter(known) {
        return check.error.clone();
    }
    let error = validate_text_regex(&row.text, match_case, whole_word).err();
    row.regex_check = Some(RegexCheck { pattern: row.text.clone(), match_case, whole_word, error: error.clone() });
    error
}

struct FooterState<'a> {
    scope: ScopeChoice,
    match_count: usize,
    can_replace: bool,
    show_highlight: bool,
    highlight_active: bool,
    error: Option<&'a str>,
    status: Option<&'a (Tone, String)>,
}

fn show_footer(ui: &mut Ui, state: FooterState<'_>) -> FooterClicks {
    let FooterState { scope, match_count, can_replace, show_highlight, highlight_active, error, status } = state;
    let mut clicks = FooterClicks::default();
    Divider::horizontal().show(ui);
    if let Some(err) = error {
        Notice::new(Tone::Bad, err.to_owned()).layout(NoticeLayout::Inline).show(ui);
    } else if let Some((tone, msg)) = status {
        Notice::new(*tone, msg.clone()).layout(NoticeLayout::Inline).show(ui);
    }

    let badge_label = match scope {
        ScopeChoice::Document => tn(match_count as u64, "{n} match", "{n} matches"),
        ScopeChoice::Artboard => tn(match_count as u64, "{n} match in artboard", "{n} matches in artboard"),
        ScopeChoice::Selection => tn(match_count as u64, "{n} match in selection", "{n} matches in selection"),
    };
    Row::new().fill_width().align(RowAlign::SpaceBetween).wrap(true).show(ui, |ui, _| {
        Badge::new(badge_label.clone()).show(ui);
        Row::new().wrap(false).show(ui, |ui, _| {
            if Button::new(tl!("Find Next"))
                .variant(Variant::SECONDARY)
                .text_role(TypeRole::Caption)
                .enabled(match_count > 0)
                .id_salt("sr-find-next")
                .show(ui)
                .clicked()
            {
                clicks.find_next = true;
            }
            if Button::new(tl!("Select All"))
                .variant(Variant::SECONDARY)
                .text_role(TypeRole::Caption)
                .enabled(match_count > 0)
                .id_salt("sr-select-all")
                .show(ui)
                .clicked()
            {
                clicks.select_all = true;
            }
            if show_highlight {
                let highlight_btn =
                    if highlight_active { Button::new(tl!("Clear Highlight")).variant(Variant::PRIMARY) } else { Button::new(tl!("Highlight")) };
                if highlight_btn
                    .text_role(TypeRole::Caption)
                    .enabled(match_count > 0 || highlight_active)
                    .id_salt("sr-highlight-btn")
                    .show(ui)
                    .clicked()
                {
                    clicks.highlight = true;
                }
            }
            if Button::new(tl!("Replace All"))
                .variant(Variant::PRIMARY)
                .text_role(TypeRole::Caption)
                .enabled(can_replace)
                .id_salt("sr-replace-all")
                .show(ui)
                .clicked()
            {
                clicks.replace_all = true;
            }
        });
    });
    clicks
}

struct ReplaceSectionCtx<'a> {
    lengths: PanelLengths,
    fonts: &'a [Entry<String>],
    wells: WellState,
    has_single_selection: bool,
    /// Whether the new value takes a line of its own under the choice of what to replace.
    two_lines: bool,
}

fn show_replace_section(ui: &mut Ui, panel: &mut SearchReplaceUi, ctx: &ReplaceSectionCtx<'_>, clicks: &mut BodyClicks) -> Option<ReplaceField> {
    let replace_entries: Vec<Entry<ReplaceField>> = ReplaceField::ALL.into_iter().map(|f| Entry::new(f, tl!(f.label()))).collect();
    let mut selected_replace = panel.replace_field;
    let two_lines = ctx.two_lines && panel.replace_field != ReplaceField::None;
    Field::new(tl!("Replace with")).id_salt("sr-rep-field-wrapper").show(ui, |ui, _| {
        Stack::new().fill_width().id_salt("sr-rep-stack").show(ui, |ui, _| {
            Row::new().fill_width().wrap(false).id_salt("sr-rep-row").show(ui, |ui, _| {
                Select::new(tl!("Replace with"), Bind::bound(&mut selected_replace), &replace_entries)
                    .look(SelectLook::Caption)
                    .id_salt("sr-rep-field")
                    .show(ui);
                if !two_lines {
                    show_replace_value(ui, panel, ctx, clicks);
                }
            });
            if two_lines {
                Row::new().fill_width().wrap(false).id_salt("sr-rep-row-value").show(ui, |ui, _| show_replace_value(ui, panel, ctx, clicks));
            }
        });
    });
    (selected_replace != panel.replace_field).then_some(selected_replace)
}

/// The control for the value that Replace All gives the matches.
fn show_replace_value(ui: &mut Ui, panel: &mut SearchReplaceUi, ctx: &ReplaceSectionCtx<'_>, clicks: &mut BodyClicks) {
    let ReplaceSectionCtx { lengths, fonts, wells, has_single_selection, .. } = *ctx;
    let submitted = &mut clicks.find_next;
    let capture_shape = &mut clicks.capture_replace_shape;
    let color_actions = &mut clicks.color_actions;
    match panel.replace_field {
        ReplaceField::None => {}
        ReplaceField::Text => {
            let out = TextField::new(tl!("Replacement text"), Bind::bound(&mut panel.replace_text))
                .role(TypeRole::Caption)
                .compact()
                .submits()
                .placeholder(tl!("Replacement text…"))
                .sizing(Sizing::FillWidth)
                .id_salt("sr-rep-text")
                .show(ui);
            if out.submitted {
                *submitted = true;
            }
        }
        ReplaceField::FillColor | ReplaceField::StrokeColor => {
            let field = ColorField::SearchReplace { row: 0, replace: true };
            show_color_well(ui, field, &panel.replace_pick, wells, color_actions);
        }
        ReplaceField::StrokeWeight => {
            let out = NumberField::length(tl!("New Stroke Weight"), Bind::bound(&mut panel.replace_number), lengths.stroke)
                .size(ControlSize::Sm)
                .range(0.0..=1000.0)
                .id_salt("sr-rep-sw")
                .show(ui);
            if out.submitted {
                *submitted = true;
            }
        }
        ReplaceField::Opacity => {
            let out = NumberField::new(tl!("New Opacity %"), Bind::bound(&mut panel.replace_number))
                .size(ControlSize::Sm)
                .range(0.0..=100.0)
                .unit("%")
                .id_salt("sr-rep-op")
                .show(ui);
            if out.submitted {
                *submitted = true;
            }
        }
        ReplaceField::Font => {
            Select::new(tl!("New Font"), Bind::bound(&mut panel.replace_font), fonts).look(SelectLook::Caption).id_salt("sr-rep-font").show(ui);
        }
        ReplaceField::FontSize => {
            let out = NumberField::length(tl!("New Font Size"), Bind::bound(&mut panel.replace_number), lengths.font)
                .size(ControlSize::Sm)
                .range(0.1..=1296.0)
                .id_salt("sr-rep-fs")
                .show(ui);
            if out.submitted {
                *submitted = true;
            }
        }
        ReplaceField::Name => {
            let out = TextField::new(tl!("New Name"), Bind::bound(&mut panel.replace_name))
                .role(TypeRole::Caption)
                .compact()
                .submits()
                .placeholder(tl!("New name…"))
                .sizing(Sizing::FillWidth)
                .id_salt("sr-rep-name")
                .show(ui);
            if out.submitted {
                *submitted = true;
            }
        }
        ReplaceField::Shape => {
            if Button::new(tl!("Capture Selection"))
                .variant(Variant::SECONDARY)
                .text_role(TypeRole::Caption)
                .enabled(has_single_selection)
                .tooltip(tl!("Capture the selected shape to fit into each match"))
                .id_salt("sr-rep-shape-cap")
                .show(ui)
                .clicked()
            {
                *capture_shape = true;
            }
            let label = panel.replace_shape_label.clone().unwrap_or_else(|| tl!("No shape captured").to_string());
            Text::new(label).role(TypeRole::Caption).shade(Shade::Muted).show(ui);
        }
    }
}

fn run_find_next(app: &mut VectorcraftApp, active_artboard: usize) {
    sync_selection_roots(app);
    match app.ui.search_replace_panel.build_query(active_artboard, color_max(app)) {
        Ok(query) => {
            let idx = app.ui.search_replace_panel.find_cursor;
            match app.run("edit.searchSelect", json!({ "query": query, "index": idx })) {
                Ok(v) => {
                    keep_selection_roots(app);
                    let matched = v["matched"].as_u64().unwrap_or(0) as usize;
                    if matched > 0 {
                        app.ui.search_replace_panel.last_found_id = v["selectedId"].as_u64();
                        app.ui.search_replace_panel.find_cursor = (idx + 1) % matched;
                        let b: Vec<f64> = v["bounds"].as_array().into_iter().flatten().filter_map(Value::as_f64).collect();
                        if let [x0, y0, x1, y1] = b.as_slice() {
                            pan_into_view_if_offscreen(app, [*x0, *y0, *x1, *y1]);
                        }
                        let display_idx = ((idx % matched) + 1).to_string();
                        let total = matched.to_string();
                        app.ui.search_replace_panel.status =
                            Some((Tone::Neutral, i18n_fmt(tl!("Match {index} of {total}"), &[("index", &display_idx), ("total", &total)])));
                    } else {
                        app.ui.search_replace_panel.status = Some((Tone::Neutral, tl!("No matches").to_string()));
                    }
                }
                Err(e) => app.ui.search_replace_panel.status = Some((Tone::Bad, e)),
            }
        }
        Err(e) => app.ui.search_replace_panel.status = Some((Tone::Bad, e)),
    }
}

fn run_select_all(app: &mut VectorcraftApp, active_artboard: usize) {
    sync_selection_roots(app);
    match app.ui.search_replace_panel.build_query(active_artboard, color_max(app)) {
        Ok(query) => match app.run("edit.searchSelect", json!({ "query": query })) {
            Ok(v) => {
                keep_selection_roots(app);
                let selected = v["selectedIds"].as_array().map_or(0, Vec::len) as u64;
                let msg = tn(selected, "Selected {n} object.", "Selected {n} objects.");
                app.ui.search_replace_panel.status = Some((Tone::Neutral, msg));
            }
            Err(e) => app.ui.search_replace_panel.status = Some((Tone::Bad, e)),
        },
        Err(e) => app.ui.search_replace_panel.status = Some((Tone::Bad, e)),
    }
}

fn run_replace_all(app: &mut VectorcraftApp, active_artboard: usize) {
    sync_selection_roots(app);
    match (app.ui.search_replace_panel.build_query(active_artboard, color_max(app)), app.ui.search_replace_panel.build_replace()) {
        (Ok(query), Ok(replace)) => match app.run("edit.findReplace", json!({ "query": query, "replace": replace })) {
            Ok(v) => {
                let matched = v["matched"].as_u64().unwrap_or(0).to_string();
                let updated = v["updated"].as_u64().unwrap_or(0).to_string();
                let skipped_n = v["skipped"].as_u64().unwrap_or(0);
                let msg = if skipped_n > 0 {
                    let skipped = skipped_n.to_string();
                    i18n_fmt(
                        tl!("{matched} matched · {updated} updated · {skipped} skipped"),
                        &[("matched", &matched), ("updated", &updated), ("skipped", &skipped)],
                    )
                } else {
                    i18n_fmt(tl!("{matched} matched · {updated} updated"), &[("matched", &matched), ("updated", &updated)])
                };
                app.ui.search_replace_panel.status = Some((Tone::Neutral, msg));
                app.ui.search_replace_panel.invalidate_cache();
            }
            Err(e) => app.ui.search_replace_panel.status = Some((Tone::Bad, e)),
        },
        (Err(e), _) | (_, Err(e)) => app.ui.search_replace_panel.status = Some((Tone::Bad, e)),
    }
}

/// Draws the Advanced Search & Replace panel and handles its actions.
pub fn show(app: &mut VectorcraftApp, ui: &mut Ui) {
    refresh_replace_swatch(app);
    let Some((doc_uid, doc_reverts, doc_revision)) = app.session.active().map(|st| (st.uid, st.reverts, st.revision)) else {
        super::empty_state(ui, "search", tl!("No document"), tl!("Open a document to search and replace text and art."));
        return;
    };

    let active_artboard = app.view().map_or(0, |v| v.artboard);
    let sel_len = app.session.active().map_or(0, |st| st.selection.objects.len());
    let has_selection = sel_len > 0;
    let has_single_selection = sel_len == 1;
    let color_max = color_max(app);
    let lengths = PanelLengths::of(app);
    let wells = WellState::of(app);

    // Only enumerate system/document fonts when a Font selector is actually visible.
    let needs_fonts = app.ui.search_replace_panel.replace_field == ReplaceField::Font
        || app.ui.search_replace_panel.conditions.iter().any(|r| r.field == ConditionField::Font);
    let fonts = if needs_fonts { document_and_system_fonts(app, &app.ui.search_replace_panel.replace_font) } else { Vec::new() };

    let preview = cached_matches(app, active_artboard);
    let match_count = preview.as_ref().map_or(0, |ids| ids.len());
    let preview_err = preview.as_ref().err().cloned();
    let replace_err =
        (app.ui.search_replace_panel.replace_field != ReplaceField::Shape).then(|| app.ui.search_replace_panel.build_replace().err()).flatten();
    let footer_err = preview_err.or(replace_err);
    let replace_ready = match app.ui.search_replace_panel.replace_field {
        ReplaceField::None => false,
        ReplaceField::Shape => {
            let panel = &app.ui.search_replace_panel;
            panel.replace_shape_id.is_some() && panel.replace_shape_doc == Some((doc_uid, doc_reverts))
        }
        _ => true,
    };
    let can_replace = preview.is_ok() && footer_err.is_none() && match_count > 0 && replace_ready;
    let scope = app.ui.search_replace_panel.scope;
    let show_highlight = app.ui.search_replace_panel.show_highlight;
    let highlight_active = app.ui.search_replace_panel.highlight_active;

    let mut body_clicks = BodyClicks::default();
    let mut footer_clicks = FooterClicks::default();
    let mut field_changes: Vec<(usize, ConditionField)> = Vec::new();
    let mut new_replace_field: Option<ReplaceField> = None;

    let scope_entries: Vec<Entry<ScopeChoice>> =
        ScopeChoice::ALL.into_iter().map(|s| Entry::new(s, tl!(s.tooltip())).icon(IconId::new(s.icon()))).collect();
    let status = app.ui.search_replace_panel.status.clone();

    Stack::new()
        .fill()
        .footer(|ui, _| {
            footer_clicks = show_footer(
                ui,
                FooterState {
                    scope,
                    match_count,
                    can_replace,
                    show_highlight,
                    highlight_active,
                    error: footer_err.as_deref(),
                    status: status.as_ref(),
                },
            );
        })
        .show(ui, |ui, _| {
            Stack::new().label(tl!("Advanced Search & Replace")).fill().scroll(Scroll::vertical()).show(ui, |ui, _| {
                // Header row: title text and close button removed; "From Selection" and right-aligned "Search in:" scope picker.
                Grid::new(&HEADER_COLS).fill_width().cells(CellAlign::Center).id_salt("sr-header").show(ui, |ui, _| {
                    Stack::new().id_salt("sr-header-spacer").show(ui, |_, _| {});
                    Row::new().align(RowAlign::End).wrap(false).id_salt("sr-header-sel").show(ui, |ui, _| {
                        if Button::new(tl!("From Selection"))
                            .variant(Variant::PRIMARY)
                            .text_role(TypeRole::Caption)
                            .enabled(has_selection)
                            .tooltip(tl!("Populate conditions from the current selection"))
                            .id_salt("sr-from-sel")
                            .show(ui)
                            .clicked()
                        {
                            body_clicks.from_selection = true;
                        }
                    });
                    Stack::new().id_salt("sr-header-scope").show(ui, |ui, _| {
                        Segmented::new(tl!("Search in:"), Bind::bound(&mut app.ui.search_replace_panel.scope), &scope_entries)
                            .id_salt("sr-scope")
                            .show(ui);
                    });
                });

                Divider::horizontal().show(ui);

                // Progressive-disclosure conditions:
                // - Default state (1 condition): full-width row with no gutter clutter.
                // - Expanded state (2 or more conditions): fixed left gutter holds the `and ▾` pill(s) beside a
                //   bracket connecting consecutive AND rows; `or ▾` sits centered on a divider line.
                // - In a panel narrower than `ONE_LINE_WIDTH` each value takes a line of its own.
                let panel = &mut app.ui.search_replace_panel;
                let groups = panel.and_groups();
                let total_rows = panel.conditions.len();
                let can_remove = total_rows > 1;
                let two_lines = ui.available_width() < ONE_LINE_WIDTH;
                let row_ctx = RowRenderCtx { can_remove, two_lines, color_max, lengths, fonts: &fonts, wells };
                let regex_errs: Vec<Option<String>> = panel.conditions.iter_mut().map(row_regex_error).collect();

                if total_rows == 1 {
                    if let Some(changed) = show_condition_row(ui, 0, &mut panel.conditions[0], &row_ctx, regex_errs[0].as_deref(), &mut body_clicks) {
                        field_changes.push((0, changed));
                    }
                } else {
                    for (gi, group) in groups.iter().enumerate() {
                        if gi > 0 {
                            let or_idx = group.start - 1;
                            if let Some(op) = panel.joiners.get_mut(or_idx) {
                                show_or_divider(ui, or_idx, op);
                            }
                        }

                        let grouped_and = group.len() > 1;
                        let mut row_rects: Vec<egui::Rect> = Vec::new();
                        let join_range = group.start..group.end.saturating_sub(1);
                        let joiners = &mut panel.joiners;
                        let conditions = &mut panel.conditions;

                        // Both cells MUST be craft::ui containers so Grid advances column 0 -> column 1.
                        Grid::new(&GROUP_COLS).fill_width().cells(CellAlign::Center).id_salt(("sr-grp", gi)).show(ui, |ui, _| {
                            // Cell 0: Left gutter (centered `and ▾` pill(s) for AND groups, blank for standalone OR rows).
                            Stack::new().fill_width().id_salt(("sr-gutter", gi)).show(ui, |ui, _| {
                                if grouped_and {
                                    for j_idx in join_range.clone() {
                                        if let Some(op) = joiners.get_mut(j_idx) {
                                            Row::new().fill_width().align(RowAlign::Center).id_salt(("sr-and-row", j_idx)).show(ui, |ui, _| {
                                                show_logic_pill(ui, j_idx, op);
                                            });
                                        }
                                    }
                                }
                            });

                            // Cell 1: Condition rows stacked vertically, all aligned at the exact same x.
                            Stack::new().fill_width().id_salt(("sr-grp-col", gi)).show(ui, |ui, _| {
                                for idx in group.clone() {
                                    let row_out = Stack::new().fill_width().id_salt(("sr-row-wrap", conditions[idx].id)).show(ui, |ui, _| {
                                        if let Some(changed) =
                                            show_condition_row(ui, idx, &mut conditions[idx], &row_ctx, regex_errs[idx].as_deref(), &mut body_clicks)
                                        {
                                            field_changes.push((idx, changed));
                                        }
                                    });
                                    row_rects.push(row_out.output.rect);
                                }
                            });
                        });

                        if grouped_and {
                            paint_and_bracket(ui, &row_rects);
                        }
                    }
                }

                // Footer metadata row under conditions: `+ Add condition (N/max)` or `Max N conditions`,
                // plus muted live precedence summary on the right when 2+ conditions exist.
                Row::new().fill_width().align(RowAlign::SpaceBetween).wrap(true).id_salt("sr-meta-row").show(ui, |ui, _| {
                    if panel.can_add_condition() {
                        let count = panel.conditions.len().to_string();
                        let max = MAX_CONDITIONS.to_string();
                        let add_label = i18n_fmt(tl!("+ Add condition ({count}/{max})"), &[("count", &count), ("max", &max)]);
                        if Button::new(add_label).variant(Variant::GHOST).text_role(TypeRole::Caption).id_salt("sr-add-cond").show(ui).clicked() {
                            body_clicks.add_condition = true;
                        }
                    } else {
                        let max = MAX_CONDITIONS.to_string();
                        Text::new(i18n_fmt(tl!("Max {max} conditions"), &[("max", &max)])).role(TypeRole::Caption).shade(Shade::Muted).show(ui);
                    }
                    if panel.conditions.len() >= 2 {
                        Text::new(panel.live_summary()).role(TypeRole::Caption).shade(Shade::Muted).show(ui);
                    }
                });

                Divider::horizontal().show(ui);

                if let Some(changed) = show_replace_section(
                    ui,
                    panel,
                    &ReplaceSectionCtx { lengths, fonts: &fonts, wells, has_single_selection, two_lines },
                    &mut body_clicks,
                ) {
                    new_replace_field = Some(changed);
                }
            });
        });

    run_color_actions(app, ui, body_clicks.color_actions);

    // Apply structural edits after layout.
    let mut repaint = false;
    for (idx, field) in field_changes {
        app.ui.search_replace_panel.set_row_field(idx, field);
        repaint = true;
    }
    if let Some(field) = new_replace_field {
        app.ui.search_replace_panel.set_replace_field(field);
        repaint = true;
    }
    if let Some(idx) = body_clicks.remove_idx {
        app.ui.search_replace_panel.remove_condition(idx);
        repaint = true;
    }
    if body_clicks.add_condition {
        app.ui.search_replace_panel.add_condition();
        repaint = true;
    }
    if body_clicks.from_selection {
        let picked = app
            .session
            .active()
            .map(|st| (st.doc.color_mode, st.selection.objects.iter().filter_map(|&id| st.doc.node(id).cloned()).collect::<Vec<Node>>()));
        if let Some((mode, nodes)) = picked {
            let refs: Vec<&Node> = nodes.iter().collect();
            if !refs.is_empty() {
                app.ui.search_replace_panel.populate_from_nodes(&refs, mode);
                repaint = true;
            }
        }
    }
    if body_clicks.capture_replace_shape {
        let primary =
            app.session.active().and_then(|st| st.selection.objects.first().copied()).and_then(|id| app.session.active()?.doc.node(id).cloned());
        if let Some(node) = primary {
            let label = node
                .name
                .clone()
                .filter(|n| !n.is_empty())
                .or_else(|| ObjectKind::from_node(&node).map(|k| shape_word(k.label()).to_string()))
                .unwrap_or_else(|| format!("#{}", node.id.0));
            let panel = &mut app.ui.search_replace_panel;
            panel.replace_shape_id = Some(node.id.0);
            panel.replace_shape_label = Some(label);
            panel.replace_shape_doc = Some((doc_uid, doc_reverts));
            panel.status = None;
            repaint = true;
        }
    }

    // Keep live canvas highlights synced with document revision and query matches.
    let matched_ids: Arc<[u64]> = preview.as_ref().cloned().unwrap_or_default();
    if footer_clicks.highlight {
        let panel = &mut app.ui.search_replace_panel;
        if panel.highlight_active {
            panel.clear_highlight();
            panel.status = Some((Tone::Neutral, tl!("Highlight cleared.").to_string()));
        } else {
            let n = matched_ids.len();
            panel.highlight_active = true;
            panel.highlighted_doc = Some(doc_uid);
            panel.highlighted_revision = doc_revision;
            panel.highlighted_ids = matched_ids;
            let msg = if n > HIGHLIGHT_LIMIT {
                let limit = HIGHLIGHT_LIMIT.to_string();
                let total = n.to_string();
                i18n_fmt(tl!("Highlighted the first {limit} of {total} objects."), &[("limit", &limit), ("total", &total)])
            } else {
                tn(n as u64, "{n} object highlighted", "{n} objects highlighted")
            };
            panel.status = Some((Tone::Neutral, msg));
        }
        repaint = true;
    } else if app.ui.search_replace_panel.highlight_active {
        let panel = &mut app.ui.search_replace_panel;
        panel.highlighted_doc = Some(doc_uid);
        panel.highlighted_revision = doc_revision;
        panel.highlighted_ids = matched_ids;
    }

    if body_clicks.find_next || footer_clicks.find_next {
        run_find_next(app, active_artboard);
        repaint = true;
    }
    if footer_clicks.select_all {
        run_select_all(app, active_artboard);
        repaint = true;
    }
    if footer_clicks.replace_all {
        run_replace_all(app, active_artboard);
        repaint = true;
    }

    if repaint {
        ui.ctx().request_repaint();
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;
    use vectorcraft_engine::Session;

    use super::*;
    use vectorcraft_engine::cmd::wand::color_tolerance_max;

    /// The Remove button ends each condition's row and the eyedropper ends the Replace row, so a row whose last control
    /// is inside the panel is not cut off.
    #[test]
    fn every_condition_fits_the_narrowest_panel() {
        use crate::panel_docking::PANEL_MIN_WIDTH;
        use crate::tests::panel_harness::Panel;

        for field in ConditionField::ALL {
            let mut s = Session::new();
            s.execute("file.new", &json!({"width": 400, "height": 300})).unwrap();
            let mut panel = Panel::showing(VectorcraftApp::new(s, Default::default()), show);
            {
                let mut app = panel.app();
                let state = &mut app.ui.search_replace_panel;
                state.add_condition();
                state.set_row_field(1, field);
                state.conditions[1].op = field.operators()[0];
                state.set_replace_field(ReplaceField::FillColor);
            }
            panel.room(egui::vec2(PANEL_MIN_WIDTH, 600.0));
            panel.frame();
            panel.frame();
            let ends = [panel.rects("Remove condition"), panel.rects("Take the Replace color from the art")].concat();
            assert_eq!(ends.len(), 3, "{field:?}: {ends:?}");
            for end in ends {
                assert!(end.max.x <= PANEL_MIN_WIDTH, "{field:?}: a row runs past the panel's {PANEL_MIN_WIDTH} points: {end:?}");
            }
        }
    }

    /// The icons of the custom toolbars' buttons are registered only when a toolbar holds one, so a scope button cannot
    /// use them.
    #[test]
    fn every_scope_has_an_icon_that_is_always_registered() {
        crate::icons::register();
        for scope in ScopeChoice::ALL {
            let name = scope.icon();
            assert!(craft::ui::primitives::has_icon(&IconId::new(name)), "{name}");
            assert!(!crate::custom_toolbars::icons::COMMAND_ICONS.icons.iter().any(|(own, _)| *own == name), "{name}");
        }
    }

    #[test]
    fn adding_and_removing_conditions_caps_at_five_and_trims_joiners() {
        let mut ui = SearchReplaceUi::default();
        assert_eq!(ui.conditions.len(), 1);
        assert!(ui.joiners.is_empty());
        assert!(ui.can_add_condition());

        for expected_len in 2..=5 {
            ui.add_condition();
            assert_eq!(ui.conditions.len(), expected_len);
            assert_eq!(ui.joiners.len(), expected_len - 1);
        }
        assert!(!ui.can_add_condition());
        ui.add_condition();
        assert_eq!((ui.conditions.len(), ui.joiners.len()), (5, 4));

        // Removing Row 0 shifts Row 1 into Row 0 and trims joiner 0, keeping Replace as None by default.
        ui.joiners = vec![LogicOp::Or, LogicOp::And, LogicOp::And, LogicOp::Or];
        let second_field = ui.conditions[1].field;
        ui.remove_condition(0);
        assert_eq!(ui.conditions.len(), 4);
        assert_eq!(ui.conditions[0].field, second_field);
        assert_eq!(ui.joiners, vec![LogicOp::And, LogicOp::And, LogicOp::Or]);
        assert_eq!(ui.replace_field, ReplaceField::None);

        // Removing down to 1 keeps the last row intact.
        for _ in 0..5 {
            ui.remove_condition(0);
        }
        assert_eq!(ui.conditions.len(), 1);
        assert!(ui.joiners.is_empty());
    }

    #[test]
    fn removing_middle_condition_preserves_or_joiner_for_all_pairs() {
        for left in [LogicOp::And, LogicOp::Or] {
            for right in [LogicOp::And, LogicOp::Or] {
                let mut ui = SearchReplaceUi::default();
                ui.add_condition();
                ui.add_condition();
                ui.joiners = vec![left, right];
                ui.remove_condition(1);
                let kept = if [left, right].contains(&LogicOp::Or) { LogicOp::Or } else { LogicOp::And };
                assert_eq!(ui.joiners, vec![kept], "{left:?} {right:?}");
            }
        }
    }

    /// With any joiners between five rows, removing one leaves the `and` groups of the others as they were.
    #[test]
    fn removing_any_of_five_conditions_keeps_the_groups_of_the_others() {
        let group_ids = |ui: &SearchReplaceUi| -> Vec<Vec<u64>> {
            ui.and_groups().into_iter().map(|group| ui.conditions[group].iter().map(|row| row.id).collect()).collect()
        };
        for bits in 0..16 {
            for removed in 0..5 {
                let mut ui = SearchReplaceUi::default();
                (0..4).for_each(|_| ui.add_condition());
                ui.joiners = (0..4).map(|at| if bits >> at & 1 == 1 { LogicOp::Or } else { LogicOp::And }).collect();
                let id = ui.conditions[removed].id;
                let mut expected = group_ids(&ui);
                expected.iter_mut().for_each(|group| group.retain(|other| *other != id));
                expected.retain(|group| !group.is_empty());
                let joiners = ui.joiners.clone();
                ui.remove_condition(removed);
                assert_eq!(group_ids(&ui), expected, "row {removed} of {joiners:?}");
            }
        }
    }

    #[test]
    fn a_regex_is_checked_again_only_when_it_changes() {
        let mut row = ConditionRow::new(1, ConditionField::Text);
        row.op = ConditionOp::Regex;
        row.text = "(".into();
        let error = row_regex_error(&mut row).expect("the parenthesis is open");
        row.regex_check.as_mut().unwrap().error = Some("kept".into());
        assert_eq!(row_regex_error(&mut row).as_deref(), Some("kept"));
        row.whole_word = true;
        assert_ne!(row_regex_error(&mut row).as_deref(), Some("kept"));
        row.whole_word = false;
        assert_eq!(row_regex_error(&mut row), Some(error));
        row.text = "a+".into();
        assert_eq!(row_regex_error(&mut row), None);
    }

    #[test]
    fn changing_field_clamps_operator_and_swaps_value_and_syncs_replace() {
        let mut ui = SearchReplaceUi::default();
        assert_eq!(ui.conditions[0].field, ConditionField::Text);
        assert_eq!(ui.conditions[0].op, ConditionOp::Contains);
        assert_eq!(ui.replace_field, ReplaceField::None);

        ui.set_row_field(0, ConditionField::StrokeWeight);
        assert_eq!(ui.conditions[0].op, ConditionOp::Eq);
        assert_eq!(ui.conditions[0].number, Some(1.0));
        assert_eq!(ui.replace_field, ReplaceField::None);

        ui.set_row_field(0, ConditionField::FillColor);
        assert_eq!(ui.conditions[0].op, ConditionOp::Is);
        assert_eq!(ui.conditions[0].color, Some(Color::BLACK));
        assert_eq!(ui.replace_field, ReplaceField::None);

        // Explicit replace selection works cleanly.
        ui.set_replace_field(ReplaceField::Text);
        assert_eq!(ui.replace_field, ReplaceField::Text);
        ui.set_replace_field(ReplaceField::None);
        ui.set_row_field(0, ConditionField::Opacity);
        assert_eq!(ui.conditions[0].op, ConditionOp::Eq);
        assert_eq!(ui.conditions[0].number, Some(100.0));
        assert_eq!(ui.replace_field, ReplaceField::None);
    }

    #[test]
    fn from_selection_populates_traits_and_live_summary_reflects_precedence() {
        let mut s = Session::new();
        s.execute("file.new", &json!({"width": 400, "height": 300})).unwrap();
        let id = NodeId(s.execute("shape.rectangle", &json!({"x": 10, "y": 10, "width": 80, "height": 40})).unwrap()["id"].as_u64().unwrap());
        s.execute("paint.setFill", &json!({"ids": [id.0], "color": "#e53935"})).unwrap();
        s.execute("paint.setStroke", &json!({"ids": [id.0], "color": "#000000"})).unwrap();
        s.execute("stroke.set", &json!({"ids": [id.0], "weight": 2.0})).unwrap();

        let node = s.doc().unwrap().doc.node(id).unwrap().clone();
        let mut ui = SearchReplaceUi::default();
        ui.populate_from_node(&node);
        assert_eq!(ui.conditions.len(), 3);
        assert_eq!(ui.conditions[0].field, ConditionField::Type);
        assert_eq!(ui.conditions[0].object_type, ObjectKind::Path);
        assert_eq!(ui.conditions[1].field, ConditionField::FillColor);
        assert_eq!(ui.conditions[1].color.map(format_color_hex).as_deref(), Some("#E53935"));
        assert_eq!(ui.conditions[2].field, ConditionField::StrokeColor);
        assert_eq!(ui.conditions[2].color.map(format_color_hex).as_deref(), Some("#000000"));
        assert_eq!(ui.joiners, vec![LogicOp::And, LogicOp::And]);
        assert_eq!(evaluate_query(&s, &ui.build_query(0, color_tolerance_max(s.doc().unwrap().doc.color_mode)).unwrap()).unwrap(), vec![id]);

        // Regression test: white-filled rectangle with default black stroke matches itself
        // in both RGB and CMYK documents (no lossy hex conversion!).
        for mode in ["rgb", "cmyk"] {
            let mut doc_s = Session::new();
            doc_s.execute("file.new", &json!({"width": 400, "height": 300, "colorMode": mode})).unwrap();
            let rect_id =
                NodeId(doc_s.execute("shape.rectangle", &json!({"x": 10, "y": 10, "width": 80, "height": 40})).unwrap()["id"].as_u64().unwrap());
            doc_s.execute("paint.setFill", &json!({"ids": [rect_id.0], "color": "#ffffff"})).unwrap();
            let rect_node = doc_s.doc().unwrap().doc.node(rect_id).unwrap().clone();
            let mut r_ui = SearchReplaceUi::default();
            r_ui.populate_from_node(&rect_node);
            assert_eq!(
                evaluate_query(&doc_s, &r_ui.build_query(0, color_tolerance_max(doc_s.doc().unwrap().doc.color_mode)).unwrap()).unwrap(),
                vec![rect_id],
                "mode={mode}"
            );
        }

        // Live precedence summary parenthesizes AND groups at OR boundaries.
        let mut q_ui = SearchReplaceUi {
            conditions: vec![
                {
                    let mut r = ConditionRow::new(1, ConditionField::FillColor);
                    r.color = Color::from_hex("#E53935");
                    r
                },
                {
                    let mut r = ConditionRow::new(2, ConditionField::StrokeWeight);
                    r.op = ConditionOp::Gt;
                    r.number = Some(2.0);
                    r
                },
                {
                    let mut r = ConditionRow::new(3, ConditionField::Type);
                    r.object_type = ObjectKind::PointText;
                    r
                },
            ],
            joiners: vec![LogicOp::And, LogicOp::Or],
            ..Default::default()
        };
        assert_eq!(q_ui.and_groups(), vec![0..2, 2..3]);
        assert_eq!(q_ui.live_summary(), "(Fill #E53935 and Stroke > 2 pt) or Point Text");

        q_ui.joiners = vec![LogicOp::Or, LogicOp::And];
        assert_eq!(q_ui.and_groups(), vec![0..1, 1..3]);
        assert_eq!(q_ui.live_summary(), "Fill #E53935 or (Stroke > 2 pt and Point Text)");
    }

    #[test]
    fn drawing_in_cmyk_caps_near_for_search_without_lowering_the_stored_tolerance() {
        use crate::tests::panel_harness::Panel;

        let mut s = Session::new();
        s.execute("file.new", &json!({"width": 400, "height": 300, "colorMode": "cmyk"})).unwrap();
        let mut app = VectorcraftApp::new(s, Default::default());
        let panel = &mut app.ui.search_replace_panel;
        panel.set_row_field(0, ConditionField::FillColor);
        panel.conditions[0].op = ConditionOp::Near;
        panel.conditions[0].tolerance = 180.0;
        let mut panel = Panel::showing(app, show);
        panel.frame();

        let app = panel.app();
        let panel = &app.ui.search_replace_panel;
        assert_eq!(panel.conditions[0].tolerance, 180.0);
        let ConditionValue::Color { tolerance, .. } = &panel.cache.as_ref().unwrap().query.conditions[0].value else {
            panic!("expected a color condition");
        };
        assert_eq!(*tolerance, 100.0);
    }

    #[test]
    fn panel_renders_progressive_disclosure_and_executes_find_select_replace() {
        use crate::tests::panel_harness::Panel;

        let mut s = Session::new();
        s.execute("file.new", &json!({"width": 400, "height": 300})).unwrap();
        let t1 = NodeId(s.execute("text.create", &json!({"x": 10, "y": 40, "text": "Alpha One"})).unwrap()["id"].as_u64().unwrap());
        let t2 = NodeId(s.execute("text.create", &json!({"x": 10, "y": 90, "text": "Alpha Two"})).unwrap()["id"].as_u64().unwrap());

        let app = VectorcraftApp::new(s, Default::default());
        let mut panel = Panel::showing(app, show);
        // Header text is removed; options remain. Default state shows "+ Add condition (1/5)" and no Highlight button.
        let names = panel.names();
        assert!(names.iter().any(|n| n == "+ Add condition (1/5)"), "missing add link in {names:?}");
        assert!(names.iter().any(|n| n == "0 matches"), "missing match badge in {names:?}");
        assert!(!names.iter().any(|n| n == "Highlight"), "Highlight should be hidden until enabled via panel menu");

        // Panel menu item "Add <Highlight> option" toggles the Highlight button after Select All.
        let mut states = CommandStates::new();
        menu_states(&panel.app(), &mut states);
        assert_eq!(
            states.get(&CommandRef::new(TOGGLE_HIGHLIGHT_CMD)),
            Some(&CommandState::new().title(tl!("Add <Highlight> option")).checked(false).enabled(true))
        );
        assert!(run(&mut panel.app(), TOGGLE_HIGHLIGHT_CMD, &json!({})).is_some());
        panel.frame();
        let names = panel.names();
        assert!(names.iter().any(|n| n == "Highlight"), "missing Highlight button in {names:?}");

        // Enter text pattern -> live match count updates to "2 matches".
        panel.app().ui.search_replace_panel.conditions[0].text = "Alpha".into();
        panel.app().ui.search_replace_panel.replace_text = "Beta".into();
        panel.frame();
        let names = panel.names();
        assert!(names.iter().any(|n| n == "2 matches"), "expected '2 matches' in {names:?}");

        // Find Next cycles through t1 then t2 even with a frame drawn between clicks (zero undo entries).
        let base_undo = panel.app().session.doc().unwrap().history.undo.len();
        run_find_next(&mut panel.app(), 0);
        assert_eq!(panel.app().session.doc().unwrap().selection.objects, vec![t1]);
        panel.frame();
        run_find_next(&mut panel.app(), 0);
        assert_eq!(panel.app().session.doc().unwrap().selection.objects, vec![t2]);
        assert_eq!(panel.app().session.doc().unwrap().history.undo.len(), base_undo);

        // Select All selects both without adding an undo entry.
        run_select_all(&mut panel.app(), 0);
        assert_eq!(panel.app().session.doc().unwrap().selection.objects, vec![t1, t2]);
        assert_eq!(panel.app().session.doc().unwrap().history.undo.len(), base_undo);

        // Replace All is disabled while Replace with is None (Select only), even with 2 matches.
        assert!(!panel.enabled("Replace All"), "Replace All must be disabled when Replace with is None");

        // Replace All updates both in a single undo step once a target field is selected.
        panel.app().ui.search_replace_panel.set_replace_field(ReplaceField::Text);
        panel.frame();
        assert!(panel.enabled("Replace All"));
        run_replace_all(&mut panel.app(), 0);
        assert_eq!(panel.app().session.doc().unwrap().history.undo.len(), base_undo + 1);
        assert_eq!(panel.app().ui.search_replace_panel.status, Some((Tone::Neutral, "2 matched · 2 updated".into())));

        // Scope-aware match badge for Artboard and Selection.
        panel.app().ui.search_replace_panel.scope = ScopeChoice::Artboard;
        panel.frame();
        assert!(panel.names().iter().any(|n| n == "0 matches in artboard"), "expected artboard badge in {:?}", panel.names());
        panel.app().session.select(|_, sel| sel.set([t1])).unwrap();
        panel.app().ui.search_replace_panel.scope = ScopeChoice::Selection;
        panel.app().ui.search_replace_panel.conditions[0].text = "Beta".into();
        panel.frame();
        assert!(panel.names().iter().any(|n| n == "1 match in selection"), "expected selection badge in {:?}", panel.names());
    }

    #[test]
    fn field_order_is_type_then_alphabetical_and_path_sub_filters_build_correctly() {
        assert_eq!(ConditionField::ALL[0], ConditionField::Type);
        let rest: Vec<&str> = ConditionField::ALL[1..].iter().map(|f| f.label()).collect();
        let mut sorted = rest.clone();
        sorted.sort();
        assert_eq!(rest, sorted, "fields after Type must be alphabetically sorted");

        let mut row = ConditionRow::new(1, ConditionField::Type);
        row.object_type = ObjectKind::Path;
        assert_eq!(row.to_condition(255.0).unwrap().value, ConditionValue::ObjectType { value: ObjectKind::Path });
        assert_eq!(row.summary(), "Path");

        row.path_filter = PathFilter::OpenClosed;
        row.path_closed = true;
        assert_eq!(row.to_condition(255.0).unwrap().value, ConditionValue::Path { value: PathSubFilter::OpenClosed { closed: true } });
        assert_eq!(row.summary(), "Path (Closed)");

        row.path_filter = PathFilter::Compound;
        row.path_compound = false;
        assert_eq!(row.to_condition(255.0).unwrap().value, ConditionValue::Path { value: PathSubFilter::Compound { compound: false } });
        assert_eq!(row.summary(), "Path (Non Compound)");

        row.path_filter = PathFilter::PointCount;
        row.path_points_min = Some(2.0);
        row.path_points_max = Some(8.0);
        assert_eq!(row.to_condition(255.0).unwrap().value, ConditionValue::Path { value: PathSubFilter::PointCount { min: Some(2), max: Some(8) } });
        assert_eq!(row.summary(), "Path (2-8 pts)");

        row.path_filter = PathFilter::Length;
        row.path_len_min = Some(50.0);
        row.path_len_max = None;
        assert_eq!(row.to_condition(255.0).unwrap().value, ConditionValue::Path { value: PathSubFilter::Length { min: Some(50.0), max: None } });
        assert_eq!(row.summary(), "Path (>= 50 pt)");
    }

    #[test]
    fn empty_numeric_fields_are_validation_errors() {
        let mut row = ConditionRow::new(1, ConditionField::StrokeWeight);
        row.number = None;
        assert!(row.to_condition(255.0).unwrap_err().contains("number"));

        let mut panel = SearchReplaceUi { replace_field: ReplaceField::StrokeWeight, replace_number: None, ..SearchReplaceUi::default() };
        assert!(panel.build_replace().unwrap_err().contains("number"));
        panel.replace_field = ReplaceField::Opacity;
        assert!(panel.build_replace().unwrap_err().contains("number"));
        panel.replace_field = ReplaceField::FontSize;
        assert!(panel.build_replace().unwrap_err().contains("number"));
        panel.replace_field = ReplaceField::Font;
        assert!(panel.build_replace().unwrap_err().contains("font"));
        panel.replace_font = "Inter".into();
        assert_eq!(panel.build_replace(), Ok(ReplaceAction::Font("Inter".into())));
    }

    #[test]
    fn stroke_weight_summary_keeps_fractional_precision() {
        let mut row = ConditionRow::new(1, ConditionField::StrokeWeight);
        row.number = Some(0.25);
        assert_eq!(row.summary(), "Stroke = 0.25 pt");
    }

    /// A panel that searches a document with the type "needle" and has captured a shape of it.
    fn panel_with_a_captured_shape() -> crate::tests::panel_harness::Panel {
        use crate::tests::panel_harness::Panel;

        let mut session = Session::new();
        session.execute("file.new", &json!({"width": 400, "height": 300})).unwrap();
        session.execute("text.create", &json!({"x": 20, "y": 40, "text": "needle"})).unwrap();
        session.execute("shape.rectangle", &json!({"x": 100, "y": 100, "width": 40, "height": 40})).unwrap();
        let app = VectorcraftApp::new(session, Default::default());
        let mut panel = Panel::showing(app, show);
        {
            let state = &mut panel.app().ui.search_replace_panel;
            state.replace_field = ReplaceField::Shape;
            state.conditions[0].text = "needle".into();
        }
        panel.frame();
        panel.click("Capture Selection");
        panel.frame();
        assert!(panel.enabled("Replace All"));
        panel
    }

    fn assert_no_captured_shape(panel: &crate::tests::panel_harness::Panel) {
        assert!(panel.shows("1 match"), "{:?}", panel.names());
        assert!(!panel.enabled("Replace All"));
        let app = panel.app();
        let state = &app.ui.search_replace_panel;
        assert_eq!((state.replace_shape_id, &state.replace_shape_label, state.replace_shape_doc), (None, &None, None));
    }

    #[test]
    fn captured_shape_is_cleared_after_document_switch() {
        let mut panel = panel_with_a_captured_shape();
        panel.app().session.execute("file.new", &json!({"width": 400, "height": 300})).unwrap();
        panel.app().session.execute("text.create", &json!({"x": 20, "y": 40, "text": "needle"})).unwrap();
        (0..2).for_each(|_| panel.frame());
        assert_no_captured_shape(&panel);
    }

    /// File > Revert keeps the document's uid and can give the captured id to another object.
    #[test]
    fn captured_shape_is_cleared_after_a_revert() {
        let mut panel = panel_with_a_captured_shape();
        panel.app().session.doc_mut().unwrap().reverts += 1;
        (0..2).for_each(|_| panel.frame());
        assert_no_captured_shape(&panel);
    }

    /// An object that gives no type, fill or stroke condition gives its opacity as it is stored.
    #[test]
    fn from_selection_keeps_fractional_opacity_exact() {
        let mut s = Session::new();
        s.execute("file.new", &json!({"width": 400, "height": 300})).unwrap();
        let shape = s.execute("shape.rectangle", &json!({"x": 10, "y": 10, "width": 40, "height": 30})).unwrap();
        let made = s.execute("symbol.new", &json!({"ids": [shape["id"]], "name": "Dot"})).unwrap();
        let id = NodeId(made["id"].as_u64().unwrap());
        s.execute("object.setProps", &json!({"ids": [id.0], "opacity": 42.5})).unwrap();
        let mut ui = SearchReplaceUi::default();
        let node = s.doc().unwrap().doc.node(id).unwrap();
        ui.populate_from_node(node);
        let [row] = ui.conditions.as_slice() else { panic!("one condition: {:?}", ui.conditions) };
        assert_eq!((row.field, row.number), (ConditionField::Opacity, Some(f64::from(node.opacity) * 100.0)));
        assert_eq!(evaluate_query(&s, &ui.build_query(0, color_tolerance_max(s.doc().unwrap().doc.color_mode)).unwrap()).unwrap(), vec![id]);
    }

    /// Paint conditions match no group and no symbol instance, so a fill or stroke of its own gives no condition.
    #[test]
    fn from_selection_gives_no_paint_condition_for_art_they_never_match() {
        for (command, field) in [("object.group", ConditionField::Type), ("symbol.new", ConditionField::Opacity)] {
            let mut s = Session::new();
            s.execute("file.new", &json!({"width": 400, "height": 300})).unwrap();
            let shape = s.execute("shape.rectangle", &json!({"x": 10, "y": 10, "width": 40, "height": 30})).unwrap();
            let made = s.execute(command, &json!({"ids": [shape["id"]]})).unwrap();
            let id = NodeId(made["id"].as_u64().unwrap());
            s.execute("appearance.addFill", &json!({"ids": [id.0]})).unwrap();
            s.execute("appearance.addStroke", &json!({"ids": [id.0]})).unwrap();
            let node = s.doc().unwrap().doc.node(id).unwrap();
            let (fill, stroke) = crate::color_fields::paints(node);
            assert_eq!((fill.color().is_some(), stroke.color().is_some()), (true, true), "{command}: the art has its own paints");

            let mut ui = SearchReplaceUi::default();
            ui.populate_from_node(node);
            assert_eq!(ui.conditions.iter().map(|row| row.field).collect::<Vec<_>>(), [field], "{command}");
            let query = ui.build_query(0, color_tolerance_max(s.doc().unwrap().doc.color_mode)).unwrap();
            assert_eq!(evaluate_query(&s, &query).unwrap(), [id], "{command}");
        }
    }

    /// Two selected rectangles with a 2 pt stroke, and a panel that searches the selection for that weight to make it 5 pt.
    fn panel_over_two_selected_strokes() -> (crate::tests::panel_harness::Panel, [NodeId; 2]) {
        use crate::tests::panel_harness::Panel;

        let mut s = Session::new();
        s.execute("file.new", &json!({"width": 400, "height": 300})).unwrap();
        let r1 = NodeId(s.execute("shape.rectangle", &json!({"x": 10, "y": 10, "width": 40, "height": 40})).unwrap()["id"].as_u64().unwrap());
        let r2 = NodeId(s.execute("shape.rectangle", &json!({"x": 70, "y": 10, "width": 40, "height": 40})).unwrap()["id"].as_u64().unwrap());
        for id in [r1, r2] {
            s.execute("paint.setStroke", &json!({"ids": [id.0], "color": "#000000"})).unwrap();
            s.execute("stroke.set", &json!({"ids": [id.0], "weight": 2.0})).unwrap();
        }
        s.select(|_, sel| sel.set([r1, r2])).unwrap();

        let app = VectorcraftApp::new(s, Default::default());
        let mut panel = Panel::showing(app, show);
        {
            let p = &mut panel.app().ui.search_replace_panel;
            p.scope = ScopeChoice::Selection;
            p.set_row_field(0, ConditionField::StrokeWeight);
            p.conditions[0].op = ConditionOp::Eq;
            p.conditions[0].number = Some(2.0);
            p.set_replace_field(ReplaceField::StrokeWeight);
            p.replace_number = Some(5.0);
        }
        panel.frame();
        (panel, [r1, r2])
    }

    #[test]
    fn find_next_with_stroke_weight_and_selection_scope_preserves_roots() {
        let (mut panel, [r1, r2]) = panel_over_two_selected_strokes();

        // Find Next twice with frames in between visits both selected objects without shrinking scope.
        run_find_next(&mut panel.app(), 0);
        assert_eq!(panel.app().session.doc().unwrap().selection.objects, vec![r1]);
        panel.frame();
        run_find_next(&mut panel.app(), 0);
        assert_eq!(panel.app().session.doc().unwrap().selection.objects, vec![r2]);
        panel.frame();

        // Replace All still updates both originally selected objects.
        run_replace_all(&mut panel.app(), 0);
        assert_eq!(panel.app().ui.search_replace_panel.status, Some((Tone::Neutral, "2 matched · 2 updated".into())));
    }

    /// Selections made while the panel is hidden end its scope, also when the last one is what Find Next had selected.
    #[test]
    fn a_selection_made_outside_the_panel_becomes_the_scope() {
        let (panel, [r1, r2]) = panel_over_two_selected_strokes();
        run_find_next(&mut panel.app(), 0);
        assert_eq!(panel.app().session.doc().unwrap().selection.objects, vec![r1]);
        for id in [r2, r1] {
            panel.app().session.select(|_, sel| sel.set([id])).unwrap();
        }
        run_replace_all(&mut panel.app(), 0);
        assert_eq!(panel.app().ui.search_replace_panel.status, Some((Tone::Neutral, "1 matched · 1 updated".into())));
    }

    /// Undo brings back the selection that Find Next made, which is no selection of other objects.
    #[test]
    fn undo_of_a_replacement_keeps_the_selection_scope() {
        let (mut panel, [r1, _]) = panel_over_two_selected_strokes();
        run_find_next(&mut panel.app(), 0);
        run_replace_all(&mut panel.app(), 0);
        panel.app().run("edit.undo", json!({})).unwrap();
        panel.frame();
        assert_eq!(panel.app().session.doc().unwrap().selection.objects, vec![r1]);
        run_replace_all(&mut panel.app(), 0);
        assert_eq!(panel.app().ui.search_replace_panel.status, Some((Tone::Neutral, "2 matched · 2 updated".into())));
    }

    #[test]
    fn select_all_keeps_the_selection_scope() {
        let (mut panel, [r1, r2]) = panel_over_two_selected_strokes();
        panel.app().session.execute("stroke.set", &json!({"ids": [r2.0], "weight": 3.0})).unwrap();
        run_select_all(&mut panel.app(), 0);
        assert_eq!(panel.app().session.doc().unwrap().selection.objects, vec![r1]);
        panel.frame();

        // The other rectangle is still in the scope.
        panel.app().ui.search_replace_panel.conditions[0].number = Some(3.0);
        run_replace_all(&mut panel.app(), 0);
        assert_eq!(panel.app().ui.search_replace_panel.status, Some((Tone::Neutral, "1 matched · 1 updated".into())));
    }

    /// Stroke weights take the Stroke unit, font sizes the Type unit and path lengths the document's units.
    #[test]
    fn each_length_field_reads_a_number_in_its_own_unit() {
        use crate::tests::panel_harness::Panel;

        let mut s = Session::new();
        s.execute("file.new", &json!({"width": 400, "height": 300})).unwrap();
        s.execute("document.setUnits", &json!({"units": "in"})).unwrap();
        let mut app = VectorcraftApp::new(s, Default::default());
        app.session.prefs.units_stroke = "millimeters".into();
        app.session.prefs.units_type = "points".into();
        let mut panel = Panel::showing(app, show);
        let assert_points = |shown: Option<f64>, want: f64, field: &str| {
            assert!(shown.is_some_and(|v| (v - want).abs() < 1e-6), "{field}: {shown:?} is not {want} pt");
        };

        panel.app().ui.search_replace_panel.set_row_field(0, ConditionField::StrokeWeight);
        panel.type_into("Stroke Weight", "25.4");
        assert_points(panel.app().ui.search_replace_panel.conditions[0].number, 72.0, "Stroke Weight");
        panel.app().ui.search_replace_panel.set_replace_field(ReplaceField::StrokeWeight);
        panel.type_into("New Stroke Weight", "25.4");
        assert_points(panel.app().ui.search_replace_panel.replace_number, 72.0, "New Stroke Weight");

        panel.app().ui.search_replace_panel.set_row_field(0, ConditionField::FontSize);
        panel.type_into("Font Size", "14");
        assert_points(panel.app().ui.search_replace_panel.conditions[0].number, 14.0, "Font Size");
        panel.app().ui.search_replace_panel.set_replace_field(ReplaceField::FontSize);
        panel.type_into("New Font Size", "14");
        assert_points(panel.app().ui.search_replace_panel.replace_number, 14.0, "New Font Size");

        {
            let state = &mut panel.app().ui.search_replace_panel;
            state.set_row_field(0, ConditionField::Type);
            state.conditions[0].object_type = ObjectKind::Path;
            state.conditions[0].path_filter = PathFilter::Length;
        }
        panel.type_into("Min:", "1");
        panel.type_into("Max:", "2");
        let (min, max) = {
            let row = &panel.app().ui.search_replace_panel.conditions[0];
            (row.path_len_min, row.path_len_max)
        };
        assert_points(min, 72.0, "Min:");
        assert_points(max, 144.0, "Max:");
    }

    #[test]
    fn from_selection_finds_common_properties_or_falls_back_to_or() {
        let mut s = Session::new();
        s.execute("file.new", &json!({"width": 400, "height": 300})).unwrap();
        let make_rect = |s: &mut Session, x: f64, fill: &str, stroke: &str, weight: f64, opacity: f64| {
            let id = NodeId(s.execute("shape.rectangle", &json!({"x": x, "y": 10, "width": 40, "height": 30})).unwrap()["id"].as_u64().unwrap());
            s.execute("paint.setFill", &json!({"ids": [id.0], "color": fill})).unwrap();
            s.execute("paint.setStroke", &json!({"ids": [id.0], "color": stroke})).unwrap();
            s.execute("stroke.set", &json!({"ids": [id.0], "weight": weight})).unwrap();
            s.execute("object.setProps", &json!({"ids": [id.0], "opacity": opacity})).unwrap();
            id
        };
        let mode = s.doc().unwrap().doc.color_mode;
        let tol = color_tolerance_max(mode);

        // 1. Two rectangles sharing 5 common properties (Type, Fill, Stroke, Stroke Weight, non-default Opacity).
        let r1 = make_rect(&mut s, 10.0, "#e53935", "#000000", 2.0, 75.0);
        let r2 = make_rect(&mut s, 70.0, "#e53935", "#000000", 2.0, 75.0);
        let _r_other = make_rect(&mut s, 130.0, "#1e88e5", "#000000", 2.0, 75.0);
        let mut ui = SearchReplaceUi::default();
        let n1 = s.doc().unwrap().doc.node(r1).unwrap().clone();
        let n2 = s.doc().unwrap().doc.node(r2).unwrap().clone();
        ui.populate_from_nodes(&[&n1, &n2], mode);
        assert_eq!(
            ui.conditions.iter().map(|r| r.field).collect::<Vec<_>>(),
            vec![ConditionField::Type, ConditionField::FillColor, ConditionField::StrokeColor, ConditionField::StrokeWeight, ConditionField::Opacity,]
        );
        assert_eq!(ui.joiners, vec![LogicOp::And; 4]);
        assert_eq!(evaluate_query(&s, &ui.build_query(0, tol).unwrap()).unwrap(), vec![r1, r2]);

        // 2. Partial overlap keeps only the shared properties (`Type` + `StrokeColor`) linked with `AND`.
        let r3 = make_rect(&mut s, 190.0, "#43a047", "#000000", 4.0, 100.0);
        let n3 = s.doc().unwrap().doc.node(r3).unwrap().clone();
        ui.populate_from_nodes(&[&n1, &n3], mode);
        assert_eq!(ui.conditions.iter().map(|r| r.field).collect::<Vec<_>>(), vec![ConditionField::Type, ConditionField::StrokeColor]);
        assert_eq!(ui.joiners, vec![LogicOp::And]);

        // 3. No common traits (default 100% opacity excluded): falls back to deduplicated `OR` alternatives.
        let r_opaque = make_rect(&mut s, 250.0, "#e53935", "#ff0000", 1.0, 100.0);
        let t_pt = NodeId(s.execute("text.create", &json!({"x": 10, "y": 100, "text": "Hello", "size": 12.0})).unwrap()["id"].as_u64().unwrap());
        s.execute("paint.setFill", &json!({"ids": [t_pt.0], "color": "#1e88e5"})).unwrap();
        let nr = s.doc().unwrap().doc.node(r_opaque).unwrap().clone();
        let nt = s.doc().unwrap().doc.node(t_pt).unwrap().clone();
        ui.populate_from_nodes(&[&nr, &nt], mode);
        assert_eq!(
            ui.conditions.iter().map(|r| (r.field, r.object_type)).collect::<Vec<_>>(),
            vec![(ConditionField::Type, ObjectKind::Path), (ConditionField::Type, ObjectKind::PointText),]
        );
        assert_eq!(ui.joiners, vec![LogicOp::Or]);
        let matched = evaluate_query(&s, &ui.build_query(0, tol).unwrap()).unwrap();
        assert!(matched.contains(&r_opaque) && matched.contains(&t_pt));
        assert_eq!(matched.len(), 6); // 5 paths + 1 point text

        // 4. Multiple distinct text objects sharing Type + Font + FontSize (including scaled text).
        let t1 = NodeId(s.execute("text.create", &json!({"x": 10, "y": 150, "text": "A", "size": 12.0})).unwrap()["id"].as_u64().unwrap());
        let t2 = NodeId(s.execute("text.create", &json!({"x": 10, "y": 200, "text": "B", "size": 6.0})).unwrap()["id"].as_u64().unwrap());
        s.execute("object.scale", &json!({"ids": [t2.0], "sx": 200, "sy": 200, "strokes": true})).unwrap();
        let nt1 = s.doc().unwrap().doc.node(t1).unwrap().clone();
        let nt2 = s.doc().unwrap().doc.node(t2).unwrap().clone();
        ui.populate_from_nodes(&[&nt1, &nt2], mode);
        assert!(ui.joiners.iter().all(|&j| j == LogicOp::And));
        assert!(ui.conditions.iter().any(|r| r.field == ConditionField::Type && r.object_type == ObjectKind::PointText));
        assert!(ui.conditions.iter().any(|r| r.field == ConditionField::Font));
        assert!(ui.conditions.iter().any(|r| r.field == ConditionField::FontSize && r.number.is_some_and(|v| (v - 12.0).abs() < 1e-6)));
        let matched_text = evaluate_query(&s, &ui.build_query(0, tol).unwrap()).unwrap();
        assert!(matched_text.contains(&t1) && matched_text.contains(&t2));
    }

    #[test]
    fn from_selection_shared_name_matches_selected_objects() {
        let mut s = Session::new();
        s.execute("file.new", &json!({"width": 400, "height": 300})).unwrap();
        let make_named_rect = |s: &mut Session, x: f64, fill: &str, name: &str| {
            let id = NodeId(s.execute("shape.rectangle", &json!({"x": x, "y": 10, "width": 40, "height": 30})).unwrap()["id"].as_u64().unwrap());
            s.execute("paint.setFill", &json!({"ids": [id.0], "color": fill})).unwrap();
            s.execute("object.setProps", &json!({"ids": [id.0], "name": name})).unwrap();
            id
        };
        let r1 = make_named_rect(&mut s, 10.0, "#e53935", "Badge");
        let r2 = make_named_rect(&mut s, 70.0, "#1e88e5", "badge");
        let r_other = make_named_rect(&mut s, 130.0, "#43a047", "Other");
        let mode = s.doc().unwrap().doc.color_mode;
        let tol = color_tolerance_max(mode);

        let n1 = s.doc().unwrap().doc.node(r1).unwrap().clone();
        let n2 = s.doc().unwrap().doc.node(r2).unwrap().clone();
        let mut ui = SearchReplaceUi::default();
        ui.populate_from_nodes(&[&n1, &n2], mode);
        let name_row = ui.conditions.iter().find(|r| r.field == ConditionField::Name).expect("expected shared Name condition");
        assert_eq!(name_row.name, "Badge");
        assert_eq!(ui.joiners, vec![LogicOp::And; ui.conditions.len() - 1]);

        let matched = evaluate_query(&s, &ui.build_query(0, tol).unwrap()).unwrap();
        assert_eq!(matched, vec![r1, r2]);
        assert!(!matched.contains(&r_other));
    }

    #[test]
    fn from_selection_or_fallback_omits_default_opacity() {
        let mut s = Session::new();
        s.execute("file.new", &json!({"width": 400, "height": 300})).unwrap();
        let path_id = NodeId(s.execute("shape.rectangle", &json!({"x": 10, "y": 10, "width": 40, "height": 30})).unwrap()["id"].as_u64().unwrap());
        let src = NodeId(s.execute("shape.rectangle", &json!({"x": 70, "y": 10, "width": 20, "height": 20})).unwrap()["id"].as_u64().unwrap());
        let sym_id = NodeId(s.execute("symbol.new", &json!({"ids": [src.0]})).unwrap()["id"].as_u64().unwrap());
        let other_text = NodeId(s.execute("text.create", &json!({"x": 10, "y": 90, "text": "Unrelated"})).unwrap()["id"].as_u64().unwrap());
        let mode = s.doc().unwrap().doc.color_mode;
        let tol = color_tolerance_max(mode);

        let n_path = s.doc().unwrap().doc.node(path_id).unwrap().clone();
        let mut n_sym = s.doc().unwrap().doc.node(sym_id).unwrap().clone();
        n_sym.name = None;
        let mut ui = SearchReplaceUi::default();
        ui.populate_from_nodes(&[&n_path, &n_sym], mode);
        assert!(!ui.conditions.iter().any(|r| r.field == ConditionField::Opacity), "default opacity must not enter OR fallback: {:?}", ui.conditions);
        let matched = evaluate_query(&s, &ui.build_query(0, tol).unwrap()).unwrap();
        assert!(matched.contains(&path_id));
        assert!(!matched.contains(&other_text));

        // Named symbol instance without shared traits uses its name rather than default opacity.
        n_sym.name = Some("LogoMark".into());
        ui.populate_from_nodes(&[&n_path, &n_sym], mode);
        assert!(ui.conditions.iter().any(|r| r.field == ConditionField::Name && r.name == "LogoMark"));
        assert!(!ui.conditions.iter().any(|r| r.field == ConditionField::Opacity));
        assert_eq!(ui.joiners, vec![LogicOp::Or]);
    }

    #[test]
    fn from_selection_reads_text_paint_and_font_from_primary_run() {
        let mut s = Session::new();
        s.execute("file.new", &json!({"width": 400, "height": 300})).unwrap();
        let t1 = NodeId(s.execute("text.create", &json!({"x": 10, "y": 40, "text": "A", "size": 12.0})).unwrap()["id"].as_u64().unwrap());
        let t2 = NodeId(s.execute("text.create", &json!({"x": 10, "y": 90, "text": "A", "size": 12.0})).unwrap()["id"].as_u64().unwrap());
        let mode = s.doc().unwrap().doc.color_mode;
        let tol = color_tolerance_max(mode);
        let red = Color::from_hex("#e53935").unwrap();
        let blue = Color::from_hex("#1e88e5").unwrap();
        let green = Color::from_hex("#43a047").unwrap();

        for id in [t1, t2] {
            let NodeKind::Text(t) = &mut Arc::make_mut(&mut s.doc_mut().unwrap().doc).node_mut(id).unwrap().kind else { panic!("expected text") };
            let mut empty = t.runs[0].clone();
            empty.text.clear();
            empty.style.fill = Paint::solid(red);
            empty.style.stroke = Paint::solid(green);
            empty.style.stroke_width = 4.0;
            empty.style.size = 12.0;

            let mut run_a = t.runs[0].clone();
            run_a.text = "A".into();
            run_a.style.fill = Paint::solid(blue);
            run_a.style.stroke = Paint::solid(red);
            run_a.style.stroke_width = 2.0;
            run_a.style.size = 12.0;

            let mut run_b = t.runs[0].clone();
            run_b.text = "B".into();
            run_b.style.fill = Paint::solid(red);
            run_b.style.stroke = Paint::None;
            run_b.style.stroke_width = 0.0;
            run_b.style.size = 24.0;

            t.runs = vec![empty, run_a, run_b];
        }

        let n1 = s.doc().unwrap().doc.node(t1).unwrap().clone();
        let n2 = s.doc().unwrap().doc.node(t2).unwrap().clone();
        let mut ui = SearchReplaceUi::default();
        ui.populate_from_nodes(&[&n1, &n2], mode);
        let fill_row = ui.conditions.iter().find(|r| r.field == ConditionField::FillColor).expect("expected FillColor");
        assert_eq!(fill_row.color, Some(blue));
        let stroke_row = ui.conditions.iter().find(|r| r.field == ConditionField::StrokeColor).expect("expected StrokeColor");
        assert_eq!(stroke_row.color, Some(red));
        let weight_row = ui.conditions.iter().find(|r| r.field == ConditionField::StrokeWeight).expect("expected StrokeWeight");
        assert!(weight_row.number.is_some_and(|w| (w - 2.0).abs() < 1e-6));
        assert_eq!(evaluate_query(&s, &ui.build_query(0, tol).unwrap()).unwrap(), vec![t1, t2]);
    }

    #[test]
    fn from_selection_matches_equivalent_colors_across_models() {
        let mut s = Session::new();
        s.execute("file.new", &json!({"width": 400, "height": 300, "colorMode": "rgb"})).unwrap();
        let p_gray = NodeId(s.execute("shape.rectangle", &json!({"x": 10, "y": 10, "width": 40, "height": 30})).unwrap()["id"].as_u64().unwrap());
        let p_rgb = NodeId(s.execute("shape.rectangle", &json!({"x": 70, "y": 10, "width": 40, "height": 30})).unwrap()["id"].as_u64().unwrap());
        let p_blue = NodeId(s.execute("shape.rectangle", &json!({"x": 130, "y": 10, "width": 40, "height": 30})).unwrap()["id"].as_u64().unwrap());
        for id in [p_gray, p_rgb, p_blue] {
            s.execute("paint.setStroke", &json!({"ids": [id.0], "none": true})).unwrap();
        }
        {
            let doc = Arc::make_mut(&mut s.doc_mut().unwrap().doc);
            doc.node_mut(p_gray).unwrap().appearance.set_fill(Paint::solid(Color::gray(0.5)));
            doc.node_mut(p_rgb).unwrap().appearance.set_fill(Paint::solid(Color::rgb(0.5, 0.5, 0.5)));
        }
        s.execute("paint.setFill", &json!({"ids": [p_blue.0], "color": "#1e88e5"})).unwrap();

        let mode = s.doc().unwrap().doc.color_mode;
        let tol = color_tolerance_max(mode);
        let n_gray = s.doc().unwrap().doc.node(p_gray).unwrap().clone();
        let n_rgb = s.doc().unwrap().doc.node(p_rgb).unwrap().clone();
        let mut ui = SearchReplaceUi::default();
        ui.populate_from_nodes(&[&n_gray, &n_rgb], mode);
        assert!(
            ui.conditions.iter().any(|r| r.field == ConditionField::FillColor),
            "equivalent gray fills must share FillColor: {:?}",
            ui.conditions
        );
        assert_eq!(ui.joiners, vec![LogicOp::And; ui.conditions.len() - 1]);
        let matched = evaluate_query(&s, &ui.build_query(0, tol).unwrap()).unwrap();
        assert_eq!(matched, vec![p_gray, p_rgb]);
        assert!(!matched.contains(&p_blue));
    }

    #[test]
    fn from_selection_button_uses_all_selected_objects() {
        use crate::tests::panel_harness::Panel;

        let mut s = Session::new();
        s.execute("file.new", &json!({"width": 400, "height": 300})).unwrap();
        let r1 = NodeId(s.execute("shape.rectangle", &json!({"x": 10, "y": 10, "width": 40, "height": 30})).unwrap()["id"].as_u64().unwrap());
        let r2 = NodeId(s.execute("shape.rectangle", &json!({"x": 70, "y": 10, "width": 40, "height": 30})).unwrap()["id"].as_u64().unwrap());
        s.execute("paint.setFill", &json!({"ids": [r1.0], "color": "#e53935"})).unwrap();
        s.execute("paint.setFill", &json!({"ids": [r2.0], "color": "#1e88e5"})).unwrap();
        for id in [r1, r2] {
            s.execute("paint.setStroke", &json!({"ids": [id.0], "color": "#000000"})).unwrap();
            s.execute("stroke.set", &json!({"ids": [id.0], "weight": 2.0})).unwrap();
        }
        s.select(|_, sel| sel.set([r1, r2])).unwrap();

        let mut panel = Panel::showing(VectorcraftApp::new(s, Default::default()), show);
        panel.frame();
        panel.click("From Selection");
        panel.frame();

        let app = panel.app();
        let ui = &app.ui.search_replace_panel;
        assert!(ui.conditions.iter().any(|r| r.field == ConditionField::StrokeColor && r.color.map(format_color_hex).as_deref() == Some("#000000")));
        assert!(!ui.conditions.iter().any(|r| r.field == ConditionField::FillColor), "differing fills must not appear: {:?}", ui.conditions);
    }
}
