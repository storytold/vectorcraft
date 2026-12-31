//! Advanced Find & Replace Art panel: single unified, non-modal dockable panel for finding,
//! highlighting, selecting, and replacing art attributes across the Document, Active Artboard, or
//! Selection.
//!
//! Powered by the engine commands `art.find` (query/select) and `art.replace` (single-undo edit). The panel shows what
//! the filters find as they change, and keeps the last search ([`Search`]) until something it reads changes.

use std::collections::HashSet;
use std::sync::Arc;

use craft::behavior::{IconId, NavShape};
use craft::theme::variant::Tone;
use craft::theme::{ControlSize, Variant};
use craft::ui::buttons::{Button, IconButton};
use craft::ui::choice::{Checkbox, Radio, RadioGroup, Segmented};
use craft::ui::contract::{Bind, Entry, Politeness, Props as _, Scroll, Show as _, ShowContainer as _};
use craft::ui::display::{Divider, Shade, Text};
use craft::ui::form::Field;
use craft::ui::layout::RowAlign;
use craft::ui::layout_components::{Row, Stack};
use craft::ui::notices::{Notice, NoticeLayout};
use craft::ui::pickers::{Select, SelectLook};
use craft::ui::primitives::IconSpec;
use craft::ui::runtime::env::LengthUnits;
use craft::ui::style::TypeRole;
use craft::ui::text::{NumberField, TextField};
use egui::Ui;
use serde_json::{Map, Value, json};
use vectorcraft_color::BlendMode;
use vectorcraft_doc::{NodeId, NodeKind};
use vectorcraft_engine::cmd::find_replace_art::{matching_art, stroke_width_shown};
use vectorcraft_engine::cmd::wand::color_tolerance_max;

use crate::VectorcraftApp;
use crate::canvas::stroke_lengths;
use crate::color_fields::ColorPick;
use crate::i18n::{fmt, msg_n, tn};

mod colors;

/// The panel's id (`window.panel {panel: "findReplaceArt"}`).
pub const ID: &str = "findReplaceArt";

/// Maximum number of matched objects highlighted on the canvas at once.
pub const HIGHLIGHT_LIMIT: usize = 500;

/// Search scope for `art.find` / `art.replace`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ScopeChoice {
    /// The whole document, or what is isolated.
    #[default]
    Document,
    /// The active artboard.
    Artboard,
    /// The selected objects and what they hold.
    Selection,
}

impl ScopeChoice {
    fn param(self) -> &'static str {
        match self {
            Self::Document => "document",
            Self::Artboard => "artboard",
            Self::Selection => "selection",
        }
    }
}

/// Combinator for multiple condition rows.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum MatchChoice {
    /// An object meets every condition.
    #[default]
    All,
    /// An object meets one condition or more.
    Any,
}

impl MatchChoice {
    const ALL: [Self; 2] = [Self::All, Self::Any];

    fn param(self) -> &'static str {
        match self {
            Self::All => "all",
            Self::Any => "any",
        }
    }

    fn label(self) -> &'static str {
        match self {
            Self::All => "All",
            Self::Any => "Any",
        }
    }
}

/// Available object types in the `Object Type` selector.
/// `Open Path` and `Closed Path` are intentionally folded into the `Path type:` checkboxes under `Path`.
const OBJECT_TYPES: [(&str, &str); 11] = [
    ("any", "Any"),
    ("path", "Path"),
    ("strayPoint", "Stray Point"),
    ("compound", "Compound Path"),
    ("group", "Group"),
    ("clippingMask", "Clipping Mask"),
    ("text", "Text"),
    ("image", "Image"),
    ("symbol", "Symbol Instance"),
    ("blend", "Blend"),
    ("envelope", "Envelope"),
];

const FILL_TYPES: [(&str, &str); 5] = [("any", "Any"), ("none", "No Fill"), ("solid", "Solid"), ("gradient", "Gradient"), ("pattern", "Pattern")];
const STROKE_TYPES: [(&str, &str); 6] =
    [("any", "Any"), ("none", "No Stroke"), ("solid", "Solid"), ("gradient", "Gradient"), ("pattern", "Pattern"), ("dashed", "Dashed")];
const STROKE_CAPS: [(&str, &str); 4] = [("any", "Any"), ("butt", "Butt"), ("round", "Round"), ("square", "Square")];
const STROKE_JOINS: [(&str, &str); 4] = [("any", "Any"), ("miter", "Miter"), ("round", "Round"), ("bevel", "Bevel")];
const REPLACE_CAPS: [(&str, &str); 4] = [("keep", "No Change"), ("butt", "Butt"), ("round", "Round"), ("square", "Square")];
const REPLACE_JOINS: [(&str, &str); 4] = [("keep", "No Change"), ("miter", "Miter"), ("round", "Round"), ("bevel", "Bevel")];
const OVERPRINT_FILTERS: [(&str, &str); 5] =
    [("any", "Any"), ("either", "Fill or Stroke"), ("fill", "Overprint Fill"), ("stroke", "Overprint Stroke"), ("none", "No Overprint")];

/// Attribute kind for a single condition row.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ConditionKind {
    Color,
    FillType,
    StrokeType,
    StrokeWidth,
    StrokeCap,
    StrokeJoin,
    Opacity,
    BlendMode,
    Overprint,
    Points,
    Font,
    FontSize,
    GraphicStyle,
    BlendSteps,
    Name,
    Note,
}

impl ConditionKind {
    fn label(self) -> &'static str {
        match self {
            Self::Color => "Color",
            Self::FillType => "Fill Type",
            Self::StrokeType => "Stroke Type",
            Self::StrokeWidth => "Stroke Width",
            Self::StrokeCap => "Stroke Cap",
            Self::StrokeJoin => "Stroke Join",
            Self::Opacity => "Opacity",
            Self::BlendMode => "Blend Mode",
            Self::Overprint => "Overprint",
            Self::Points => "Anchor Points",
            Self::Font => "Font",
            Self::FontSize => "Font Size",
            Self::GraphicStyle => "Graphic Style",
            Self::BlendSteps => "Blend Steps",
            Self::Name => "Name",
            Self::Note => "Note",
        }
    }

    /// Conditions relevant to the chosen `object_type`.
    pub fn allowed_for(object_type: &str) -> &'static [Self] {
        match object_type {
            "path" => &[
                Self::Color,
                Self::FillType,
                Self::StrokeType,
                Self::StrokeWidth,
                Self::StrokeCap,
                Self::StrokeJoin,
                Self::Points,
                Self::Opacity,
                Self::BlendMode,
                Self::Overprint,
                Self::GraphicStyle,
                Self::Name,
                Self::Note,
            ],
            "compound" => &[
                Self::Color,
                Self::FillType,
                Self::StrokeType,
                Self::StrokeWidth,
                Self::StrokeCap,
                Self::StrokeJoin,
                Self::Opacity,
                Self::BlendMode,
                Self::Overprint,
                Self::GraphicStyle,
                Self::Name,
                Self::Note,
            ],
            "text" => &[
                Self::Color,
                Self::FillType,
                Self::StrokeType,
                Self::StrokeWidth,
                Self::Font,
                Self::FontSize,
                Self::Opacity,
                Self::BlendMode,
                Self::Overprint,
                Self::GraphicStyle,
                Self::Name,
                Self::Note,
            ],
            "blend" => &[Self::BlendSteps, Self::Opacity, Self::BlendMode, Self::GraphicStyle, Self::Name, Self::Note],
            "strayPoint" | "image" => &[Self::Opacity, Self::BlendMode, Self::Name, Self::Note],
            "group" | "clippingMask" | "symbol" | "envelope" => &[Self::Opacity, Self::BlendMode, Self::GraphicStyle, Self::Name, Self::Note],
            _ => &[
                Self::Color,
                Self::FillType,
                Self::StrokeType,
                Self::StrokeWidth,
                Self::StrokeCap,
                Self::StrokeJoin,
                Self::Opacity,
                Self::BlendMode,
                Self::Overprint,
                Self::Points,
                Self::Font,
                Self::FontSize,
                Self::GraphicStyle,
                Self::BlendSteps,
                Self::Name,
                Self::Note,
            ],
        }
    }
}

/// One searchable (and optionally replaceable) condition row. It uses the fields of its kind only. An empty text, `None`,
/// `"any"` and `"keep"` neither filter nor replace. Lengths are in points and opacities in percent.
#[derive(Clone, Debug)]
pub struct ConditionRow {
    /// The row's own number, which a color field keeps.
    pub id: u64,
    /// The attribute it compares.
    pub kind: ConditionKind,
    // Color
    /// Whether the color is one of a fill.
    pub match_fills: bool,
    /// Whether the color is one of a stroke.
    pub match_strokes: bool,
    /// The color to find, as text: a color, `none` or the name of a linked swatch.
    pub find_color: String,
    /// The new color, as `find_color`.
    pub replace_color: String,
    /// The color picked for `find_color`, which counts while the text still shows it.
    find_pick: Option<ColorPick>,
    /// The color picked for `replace_color`, as `find_pick`.
    replace_pick: Option<ColorPick>,
    // Fill / Stroke type
    pub fill_type: &'static str,
    pub stroke_type: &'static str,
    // Stroke width
    pub stroke_min: Option<f64>,
    pub stroke_max: Option<f64>,
    pub replace_stroke_width: Option<f64>,
    // Stroke cap / join
    pub stroke_cap: &'static str,
    pub replace_stroke_cap: &'static str,
    pub stroke_join: &'static str,
    pub replace_stroke_join: &'static str,
    // Opacity
    pub opacity_min: Option<f64>,
    pub opacity_max: Option<f64>,
    pub replace_opacity: Option<f64>,
    // Blend mode
    pub blend_mode: String,
    pub replace_blend_mode: String,
    // Overprint
    pub overprint: &'static str,
    // Path points
    pub min_points: Option<f64>,
    pub max_points: Option<f64>,
    // Font
    pub font_family: String,
    pub font_style: String,
    pub replace_font_family: String,
    pub replace_font_style: String,
    // Font size
    pub font_size_min: Option<f64>,
    pub font_size_max: Option<f64>,
    pub replace_font_size: Option<f64>,
    // Graphic style
    pub graphic_style: String,
    // Blend steps
    pub blend_steps: Option<f64>,
    pub replace_blend_steps: Option<f64>,
    // Name / Note
    pub text: String,
    pub replace_text: String,
}

impl ConditionRow {
    fn new(id: u64, kind: ConditionKind) -> Self {
        Self {
            id,
            kind,
            match_fills: true,
            match_strokes: true,
            find_color: String::new(),
            replace_color: String::new(),
            find_pick: None,
            replace_pick: None,
            fill_type: "any",
            stroke_type: "any",
            stroke_min: None,
            stroke_max: None,
            replace_stroke_width: None,
            stroke_cap: "any",
            replace_stroke_cap: "keep",
            stroke_join: "any",
            replace_stroke_join: "keep",
            opacity_min: None,
            opacity_max: None,
            replace_opacity: None,
            blend_mode: String::new(),
            replace_blend_mode: String::new(),
            overprint: "any",
            min_points: None,
            max_points: None,
            font_family: String::new(),
            font_style: String::new(),
            replace_font_family: String::new(),
            replace_font_style: String::new(),
            font_size_min: None,
            font_size_max: None,
            replace_font_size: None,
            graphic_style: String::new(),
            blend_steps: None,
            replace_blend_steps: None,
            text: String::new(),
            replace_text: String::new(),
        }
    }

    fn has_replace(&self) -> bool {
        match self.kind {
            ConditionKind::Color => !self.replace_color.trim().is_empty() && (self.match_fills || self.match_strokes),
            ConditionKind::StrokeWidth => self.replace_stroke_width.is_some(),
            ConditionKind::StrokeCap => self.replace_stroke_cap != "keep",
            ConditionKind::StrokeJoin => self.replace_stroke_join != "keep",
            ConditionKind::Opacity => self.replace_opacity.is_some(),
            ConditionKind::BlendMode => !self.replace_blend_mode.is_empty(),
            ConditionKind::Font => !self.replace_font_family.trim().is_empty() || !self.replace_font_style.trim().is_empty(),
            ConditionKind::FontSize => self.replace_font_size.is_some(),
            ConditionKind::BlendSteps => self.replace_blend_steps.is_some(),
            ConditionKind::Name | ConditionKind::Note => !self.replace_text.is_empty(),
            ConditionKind::FillType | ConditionKind::StrokeType | ConditionKind::Overprint | ConditionKind::Points | ConditionKind::GraphicStyle => {
                false
            }
        }
    }

    /// Whether the condition filters: its fields are not all empty, and a color is for fills or strokes.
    fn has_filter(&self) -> bool {
        let mut map = Map::new();
        self.apply_filter(&mut map);
        !map.is_empty()
    }

    fn apply_filter(&self, map: &mut Map<String, Value>) {
        match self.kind {
            ConditionKind::Color => {
                if let Some(color) = self.color_param(false) {
                    match (self.match_fills, self.match_strokes) {
                        (true, true) => {
                            map.insert("anyColor".into(), color);
                        }
                        (true, false) => {
                            map.insert("fillColor".into(), color);
                        }
                        (false, true) => {
                            map.insert("strokeColor".into(), color);
                        }
                        (false, false) => {}
                    }
                }
            }
            ConditionKind::FillType if self.fill_type != "any" => {
                map.insert("fillType".into(), json!(self.fill_type));
            }
            ConditionKind::StrokeType if self.stroke_type != "any" => {
                map.insert("strokeType".into(), json!(self.stroke_type));
            }
            ConditionKind::StrokeWidth => {
                if let Some(v) = self.stroke_min {
                    map.insert("strokeMin".into(), json!(v));
                }
                if let Some(v) = self.stroke_max {
                    map.insert("strokeMax".into(), json!(v));
                }
            }
            ConditionKind::StrokeCap if self.stroke_cap != "any" => {
                map.insert("strokeCap".into(), json!(self.stroke_cap));
            }
            ConditionKind::StrokeJoin if self.stroke_join != "any" => {
                map.insert("strokeJoin".into(), json!(self.stroke_join));
            }
            ConditionKind::Opacity => {
                if let Some(v) = self.opacity_min {
                    map.insert("opacityMin".into(), json!(v));
                }
                if let Some(v) = self.opacity_max {
                    map.insert("opacityMax".into(), json!(v));
                }
            }
            ConditionKind::BlendMode if !self.blend_mode.is_empty() => {
                map.insert("blendMode".into(), json!(self.blend_mode));
            }
            ConditionKind::Overprint if self.overprint != "any" => {
                map.insert("overprint".into(), json!(self.overprint));
            }
            ConditionKind::Points => {
                if let Some(v) = self.min_points {
                    map.insert("minPoints".into(), json!(v.max(0.0).round() as u32));
                }
                if let Some(v) = self.max_points {
                    map.insert("maxPoints".into(), json!(v.max(0.0).round() as u32));
                }
            }
            ConditionKind::Font => {
                if !self.font_family.trim().is_empty() {
                    map.insert("fontFamily".into(), json!(self.font_family.trim()));
                }
                if !self.font_style.trim().is_empty() {
                    map.insert("fontStyle".into(), json!(self.font_style.trim()));
                }
            }
            ConditionKind::FontSize => {
                if let Some(v) = self.font_size_min {
                    map.insert("fontSizeMin".into(), json!(v));
                }
                if let Some(v) = self.font_size_max {
                    map.insert("fontSizeMax".into(), json!(v));
                }
            }
            ConditionKind::GraphicStyle if !self.graphic_style.trim().is_empty() => {
                map.insert("graphicStyle".into(), json!(self.graphic_style.trim()));
            }
            ConditionKind::BlendSteps => {
                if let Some(steps) = self.blend_steps.filter(|s| *s >= 1.0) {
                    map.insert("blendSteps".into(), json!(steps.round() as u32));
                }
            }
            ConditionKind::Name if !self.text.trim().is_empty() => {
                map.insert("name".into(), json!(self.text.trim()));
            }
            ConditionKind::Note if !self.text.trim().is_empty() => {
                map.insert("note".into(), json!(self.text.trim()));
            }
            _ => {}
        }
    }

    fn apply_replace(&self, map: &mut Map<String, Value>) {
        match self.kind {
            ConditionKind::Color => {
                if let Some(color) = self.color_param(true) {
                    let target = match (self.match_fills, self.match_strokes) {
                        (true, true) => Some("both"),
                        (true, false) => Some("fill"),
                        (false, true) => Some("stroke"),
                        (false, false) => None,
                    };
                    if let Some(target) = target {
                        map.insert("replaceColor".into(), color);
                        map.insert("colorTarget".into(), json!(target));
                    }
                }
            }
            ConditionKind::StrokeWidth => {
                if let Some(w) = self.replace_stroke_width {
                    map.insert("replaceStrokeWidth".into(), json!(w));
                }
            }
            ConditionKind::StrokeCap if self.replace_stroke_cap != "keep" => {
                map.insert("replaceStrokeCap".into(), json!(self.replace_stroke_cap));
            }
            ConditionKind::StrokeJoin if self.replace_stroke_join != "keep" => {
                map.insert("replaceStrokeJoin".into(), json!(self.replace_stroke_join));
            }
            ConditionKind::Opacity => {
                if let Some(o) = self.replace_opacity {
                    map.insert("replaceOpacity".into(), json!(o));
                }
            }
            ConditionKind::BlendMode if !self.replace_blend_mode.is_empty() => {
                map.insert("replaceBlendMode".into(), json!(self.replace_blend_mode));
            }
            ConditionKind::Font => {
                if !self.replace_font_family.trim().is_empty() {
                    map.insert("replaceFontFamily".into(), json!(self.replace_font_family.trim()));
                }
                if !self.replace_font_style.trim().is_empty() {
                    map.insert("replaceFontStyle".into(), json!(self.replace_font_style.trim()));
                }
            }
            ConditionKind::FontSize => {
                if let Some(sz) = self.replace_font_size {
                    map.insert("replaceFontSize".into(), json!(sz));
                }
            }
            ConditionKind::BlendSteps => {
                if let Some(steps) = self.replace_blend_steps.filter(|s| *s >= 1.0) {
                    map.insert("replaceBlendSteps".into(), json!(steps.round() as u32));
                }
            }
            ConditionKind::Name if !self.replace_text.is_empty() => {
                map.insert("replaceName".into(), json!(self.replace_text));
            }
            ConditionKind::Note if !self.replace_text.is_empty() => {
                map.insert("replaceNote".into(), json!(self.replace_text));
            }
            _ => {}
        }
    }
}

/// UI state kept by the Advanced Find & Replace Art panel.
#[derive(Clone, Debug)]
pub struct FindReplaceArtUi {
    /// Where the panel looks.
    pub scope: ScopeChoice,
    /// Whether an object has to meet every condition or one.
    pub combinator: MatchChoice,
    /// Whether hidden art counts.
    pub hidden_layers: bool,
    /// Whether locked art counts.
    pub locked_layers: bool,
    /// The kind of object, a value of `OBJECT_TYPES`.
    pub object_type: &'static str,
    /// Whether the type `path` takes open paths.
    pub path_open: bool,
    /// Whether the type `path` takes closed paths.
    pub path_closed: bool,
    /// Whether a linked swatch matches every tint.
    pub include_tints: bool,
    /// The color tolerance as it was set; a CMYK document uses at most 100 of it.
    pub tolerance: f64,
    /// The largest tolerance of the active document.
    color_max: f64,
    /// Whether names and notes match in the same letter case only.
    pub case_sensitive: bool,
    /// Whether names and notes match whole words only.
    pub whole_word: bool,
    /// The conditions, one of each kind at most.
    pub conditions: Vec<ConditionRow>,
    next_id: u64,
    /// Whether Highlight is on.
    pub highlight_active: bool,
    /// The document whose art is highlighted.
    pub highlighted_doc: Option<u64>,
    /// The revision of that document that `highlighted_ids` were found in.
    pub highlighted_revision: u64,
    /// The objects found for Highlight, of which the canvas outlines [`HIGHLIGHT_LIMIT`].
    pub highlighted_ids: Arc<[u64]>,
    /// The notice under the buttons.
    pub status: Option<Status>,
    search: Option<Search>,
}

/// What the notice under the buttons says.
#[derive(Clone, Debug, PartialEq)]
pub enum Status {
    /// A message in English; [`crate::i18n::msg`] shows it.
    Message(Tone, String),
    /// The Find color of the condition `row`, or with `replace` its Replace color, as it is now. Nothing shows while that
    /// color is empty, or while the condition is gone or of another kind.
    Color {
        /// The id of the condition.
        row: u64,
        /// Whether it is the Replace color.
        replace: bool,
    },
}

/// What the panel finds: the ids of the objects, or why the search failed.
type Found = Result<Arc<[u64]>, String>;

/// The last search of the panel, and what its result depends on.
#[derive(Clone, Debug)]
struct Search {
    document: u64,
    /// The state of that document: its revision, which the selection changes too, the isolated object and Lock Guides.
    state: (u64, Option<NodeId>, bool),
    params: Value,
    found: Found,
}

impl Default for FindReplaceArtUi {
    fn default() -> Self {
        Self {
            scope: ScopeChoice::Document,
            combinator: MatchChoice::All,
            hidden_layers: false,
            locked_layers: false,
            object_type: "any",
            path_open: true,
            path_closed: true,
            include_tints: true,
            tolerance: 0.0,
            color_max: color_tolerance_max(Default::default()),
            case_sensitive: false,
            whole_word: false,
            conditions: vec![ConditionRow::new(1, ConditionKind::Color)],
            next_id: 2,
            highlight_active: false,
            highlighted_doc: None,
            highlighted_revision: 0,
            highlighted_ids: Arc::default(),
            status: None,
            search: None,
        }
    }
}

impl FindReplaceArtUi {
    /// Clears all conditions and highlights while preserving scope.
    pub fn clear(&mut self) {
        let scope = self.scope;
        *self = Self { scope, ..Default::default() };
    }

    /// Puts `message`, in English, under the buttons.
    fn say(&mut self, tone: Tone, message: impl Into<String>) {
        self.status = Some(Status::Message(tone, message.into()));
    }

    /// The notice under the buttons, in the language of the app.
    pub(crate) fn notice(&self) -> Option<(Tone, String)> {
        match self.status.as_ref()? {
            Status::Message(tone, message) => Some((*tone, crate::i18n::msg(message))),
            Status::Color { row, replace } => {
                let row = self.conditions.iter().find(|r| r.id == *row && r.kind == ConditionKind::Color)?;
                let text = row.color_text(*replace)?;
                Some((Tone::Neutral, format!("{} {text}", if *replace { tl!("Replace:") } else { tl!("Find:") })))
            }
        }
    }

    /// Ensures only conditions allowed for `object_type` remain, adding a default row if empty.
    pub fn prune_conditions(&mut self) {
        let allowed = ConditionKind::allowed_for(self.object_type);
        self.conditions.retain(|row| allowed.contains(&row.kind));
        if self.conditions.is_empty()
            && let Some(&first) = allowed.first()
        {
            self.push_condition(first);
        }
    }

    /// Appends a new condition row of `kind`.
    pub fn push_condition(&mut self, kind: ConditionKind) {
        let id = self.next_id;
        self.next_id = self.next_id.saturating_add(1);
        self.conditions.push(ConditionRow::new(id, kind));
    }

    /// Adds the first unused condition allowed for the selected `object_type`.
    pub fn add_condition(&mut self) {
        let allowed = ConditionKind::allowed_for(self.object_type);
        if let Some(kind) = allowed.iter().copied().find(|k| !self.conditions.iter().any(|c| c.kind == *k)) {
            self.push_condition(kind);
        }
    }

    /// Whether another unused condition kind is available for `object_type`.
    pub fn can_add_condition(&self) -> bool {
        ConditionKind::allowed_for(self.object_type).iter().any(|k| !self.conditions.iter().any(|c| c.kind == *k))
    }

    /// Returns `true` when `Object Type` is `Path` and neither `Open` nor `Closed` is checked, or a Color condition has
    /// neither `Fills` nor `Strokes` checked and no other condition can make a match.
    pub fn matches_nothing(&self) -> bool {
        let no_path = self.object_type == "path" && !self.path_open && !self.path_closed;
        let no_paint = self.conditions.iter().any(|row| row.kind == ConditionKind::Color && !row.match_fills && !row.match_strokes);
        no_path || (no_paint && (self.combinator == MatchChoice::All || !self.conditions.iter().any(ConditionRow::has_filter)))
    }

    /// Builds the `art.find` / `art.replace` filter object from scope, object type, and conditions.
    pub fn filter_params(&self, artboard: usize) -> Value {
        let mut map = Map::new();
        map.insert("scope".into(), json!(self.scope.param()));
        if self.scope == ScopeChoice::Artboard {
            map.insert("artboard".into(), json!(artboard));
        }
        map.insert("match".into(), json!(self.combinator.param()));
        map.insert("hiddenLayers".into(), json!(self.hidden_layers));
        map.insert("lockedLayers".into(), json!(self.locked_layers));
        let obj_param = if self.object_type == "path" {
            match (self.path_open, self.path_closed) {
                (true, false) => "openPath",
                (false, true) => "closedPath",
                _ => "path",
            }
        } else {
            self.object_type
        };
        if obj_param != "any" {
            map.insert("objectType".into(), json!(obj_param));
        }
        if self.conditions.iter().any(|r| r.kind == ConditionKind::Color) {
            map.insert("includeTints".into(), json!(self.include_tints));
            if self.tolerance > 0.0 {
                map.insert("tolerance".into(), json!(self.tolerance.min(self.color_max)));
            }
        }
        if self.conditions.iter().any(|r| matches!(r.kind, ConditionKind::Name | ConditionKind::Note)) {
            if self.case_sensitive {
                map.insert("caseSensitive".into(), json!(true));
            }
            if self.whole_word {
                map.insert("wholeWord".into(), json!(true));
            }
        }
        for row in &self.conditions {
            row.apply_filter(&mut map);
        }
        Value::Object(map)
    }

    /// Builds `art.replace` params combining active filter and replacement fields.
    pub fn replace_params(&self, artboard: usize) -> Value {
        let mut params = self.filter_params(artboard);
        if let Some(map) = params.as_object_mut() {
            for row in &self.conditions {
                row.apply_replace(map);
            }
        }
        params
    }

    fn has_replace_action(&self) -> bool {
        self.conditions.iter().any(ConditionRow::has_replace)
    }
}

/// Populates the panel's object type and conditions from the first selected object.
fn load_from_selection(app: &mut VectorcraftApp) {
    let Some(st) = app.session.active() else { return };
    let Some(first_id) = st.selection.objects.first().copied() else { return };
    let Some(node) = st.doc.node(first_id) else { return };
    let (fill, stroke) = crate::color_fields::paints(node);
    let width = stroke_width_shown(node);
    let panel = &mut app.ui.find_replace_art_panel;
    panel.conditions.clear();
    match &node.kind {
        _ if node.is_clipping_path() => panel.object_type = "clippingMask",
        NodeKind::Path { path, guide: false, .. } => {
            panel.object_type = "path";
            let has_open = path.subpaths.iter().any(|sp| !sp.closed);
            let has_closed = path.subpaths.iter().any(|sp| sp.closed);
            panel.path_open = has_open || !has_closed;
            panel.path_closed = has_closed || !has_open;
        }
        NodeKind::Compound { .. } => panel.object_type = "compound",
        NodeKind::Group { .. } => panel.object_type = "group",
        NodeKind::Text(_) => panel.object_type = "text",
        NodeKind::Image(_) => panel.object_type = "image",
        NodeKind::SymbolInstance { .. } => panel.object_type = "symbol",
        NodeKind::Blend { .. } => panel.object_type = "blend",
        NodeKind::Envelope { .. } => panel.object_type = "envelope",
        _ => panel.object_type = "any",
    }

    let allowed = ConditionKind::allowed_for(panel.object_type);
    let pick = |paint| ColorPick::of_paint(st.uid, &st.doc, paint);
    if allowed.contains(&ConditionKind::Color)
        && let Some((pick, is_fill)) = pick(&fill).map(|pick| (pick, true)).or_else(|| pick(&stroke).map(|pick| (pick, false)))
    {
        panel.push_condition(ConditionKind::Color);
        if let Some(row) = panel.conditions.last_mut() {
            row.match_fills = is_fill;
            row.match_strokes = !is_fill;
            row.set_pick(false, pick);
        }
    }
    if allowed.contains(&ConditionKind::StrokeWidth) && !stroke.is_none() {
        panel.push_condition(ConditionKind::StrokeWidth);
        if let Some(row) = panel.conditions.last_mut() {
            row.stroke_min = Some(width);
            row.stroke_max = Some(width);
        }
    }
    if allowed.contains(&ConditionKind::Font)
        && let NodeKind::Text(t) = &node.kind
        && let Some(r) = t.runs.first()
    {
        panel.push_condition(ConditionKind::Font);
        if let Some(row) = panel.conditions.last_mut() {
            row.font_family = r.style.font_family.clone();
            row.font_style = r.style.font_style.clone();
        }
    }
    panel.prune_conditions();
    panel.status = None;
    crate::color_fields::deactivate(app);
}

/// Shows `pick` in the Find color of the condition `row`, or with `replace` in its Replace color. The panel's notice says
/// so: the pick can come from another panel, which keeps the focus.
pub(crate) fn set_color(app: &mut VectorcraftApp, row: u64, replace: bool, pick: ColorPick) {
    let panel = &mut app.ui.find_replace_art_panel;
    if let Some(condition) = panel.conditions.iter_mut().find(|r| r.id == row) {
        condition.set_pick(replace, pick);
        panel.status = Some(Status::Color { row, replace });
    }
}

/// Updates picked colors when a swatch is renamed or removed.
pub(crate) fn follow_swatch_edit(app: &mut VectorcraftApp, uid: u64, edit: &vectorcraft_engine::swatch_state::SwatchEdit) {
    for row in &mut app.ui.find_replace_art_panel.conditions {
        row.follow_swatch_edit(uid, edit);
    }
}

/// Keeps the color of each picked swatch without its swatch, after more swatch edits than the session keeps notices of:
/// the picked name may belong to another swatch now.
pub(crate) fn forget_swatch_picks(app: &mut VectorcraftApp) {
    for row in &mut app.ui.find_replace_art_panel.conditions {
        row.forget_swatches();
    }
}

/// The empty choice, each of `items` once in their order, and `current` when they lack it.
fn select_entries(empty_label: &str, items: &[String], current: &str) -> Vec<Entry<String>> {
    let mut listed = HashSet::from([""]);
    let mut entries = vec![Entry::new(String::new(), empty_label.to_string())];
    for item in items.iter().map(String::as_str).chain([current.trim()]) {
        if listed.insert(item) {
            entries.push(Entry::new(item.to_string(), item.to_string()));
        }
    }
    entries
}

fn font_style_entries(empty_label: &str, family: &str, current: &str) -> Vec<Entry<String>> {
    let styles = if family.trim().is_empty() { Vec::new() } else { vectorcraft_text::FontDb::global().styles(family.trim()) };
    select_entries(empty_label, &styles, current)
}

fn reset_incompatible_style(family: &str, style: &mut String) {
    if family.trim().is_empty() || style.trim().is_empty() {
        return;
    }
    let styles = vectorcraft_text::FontDb::global().styles(family.trim());
    if !styles.iter().any(|s| s.eq_ignore_ascii_case(style.trim())) {
        style.clear();
    }
}

fn show_condition_row(
    ui: &mut Ui,
    row: &mut ConditionRow,
    allowed: &[ConditionKind],
    lengths: LengthUnits,
    graphic_styles: &[String],
    live: colors::Live,
    color_actions: &mut Vec<colors::ColorAction>,
) -> bool {
    let mut remove = false;
    let kind_entries: Vec<Entry<ConditionKind>> = allowed.iter().copied().map(|k| Entry::new(k, tl!(k.label()))).collect();
    Row::new().fill_width().align(RowAlign::SpaceBetween).show(ui, |ui, _| {
        Select::new(tl!("Condition"), Bind::bound(&mut row.kind), &kind_entries)
            .look(SelectLook::Caption)
            .id_salt(format!("fra-cond-kind-{}", row.id))
            .show(ui);
        if IconButton::new(IconSpec::svg(IconId::new("x")))
            .label(tl!("Remove Condition"))
            .id_salt(format!("fra-cond-rm-{}", row.id))
            .show(ui)
            .clicked()
        {
            remove = true;
        }
    });

    match row.kind {
        ConditionKind::Color => {
            Row::new().wrap(true).show(ui, |ui, _| {
                Checkbox::new(Bind::bound(&mut row.match_fills)).label(tl!("Fills")).id_salt(format!("fra-fills-{}", row.id)).show(ui);
                Checkbox::new(Bind::bound(&mut row.match_strokes)).label(tl!("Strokes")).id_salt(format!("fra-strokes-{}", row.id)).show(ui);
            });
            colors::show(ui, row, live, color_actions);
        }
        ConditionKind::FillType => {
            let entries: Vec<Entry<&'static str>> = FILL_TYPES.into_iter().map(|(v, l)| Entry::new(v, tl!(l))).collect();
            Field::new(tl!("Fill:")).show(ui, |ui, _| {
                Select::new(tl!("Fill:"), Bind::bound(&mut row.fill_type), &entries)
                    .look(SelectLook::Caption)
                    .id_salt(format!("fra-fill-type-{}", row.id))
                    .show(ui);
            });
        }
        ConditionKind::StrokeType => {
            let entries: Vec<Entry<&'static str>> = STROKE_TYPES.into_iter().map(|(v, l)| Entry::new(v, tl!(l))).collect();
            Field::new(tl!("Stroke:")).show(ui, |ui, _| {
                Select::new(tl!("Stroke:"), Bind::bound(&mut row.stroke_type), &entries)
                    .look(SelectLook::Caption)
                    .id_salt(format!("fra-stroke-type-{}", row.id))
                    .show(ui);
            });
        }
        ConditionKind::StrokeWidth => {
            Row::new().wrap(false).fill_width().show(ui, |ui, _| {
                Field::new(tl!("Min:")).id_salt(format!("fra-sw-min-{}", row.id)).show(ui, |ui, _| {
                    NumberField::length(tl!("Min:"), Bind::bound(&mut row.stroke_min), lengths)
                        .size(ControlSize::Sm)
                        .id_salt(format!("fra-sw-min-n-{}", row.id))
                        .range(0.0..=1000.0)
                        .show(ui);
                });
                Field::new(tl!("Max:")).id_salt(format!("fra-sw-max-{}", row.id)).show(ui, |ui, _| {
                    NumberField::length(tl!("Max:"), Bind::bound(&mut row.stroke_max), lengths)
                        .size(ControlSize::Sm)
                        .id_salt(format!("fra-sw-max-n-{}", row.id))
                        .range(0.0..=1000.0)
                        .show(ui);
                });
            });
            Field::new(tl!("Replace:")).id_salt(format!("fra-sw-rep-{}", row.id)).show(ui, |ui, _| {
                NumberField::length(tl!("Replace:"), Bind::bound(&mut row.replace_stroke_width), lengths)
                    .id_salt(format!("fra-sw-rep-n-{}", row.id))
                    .range(0.0..=1000.0)
                    .show(ui);
            });
        }
        ConditionKind::StrokeCap => {
            let find: Vec<Entry<&'static str>> = STROKE_CAPS.into_iter().map(|(v, l)| Entry::new(v, tl!(l))).collect();
            let rep: Vec<Entry<&'static str>> = REPLACE_CAPS.into_iter().map(|(v, l)| Entry::new(v, tl!(l))).collect();
            Row::new().wrap(true).show(ui, |ui, _| {
                Field::new(tl!("Find:")).id_salt(format!("fra-cap-f-{}", row.id)).show(ui, |ui, _| {
                    Select::new(tl!("Find:"), Bind::bound(&mut row.stroke_cap), &find)
                        .look(SelectLook::Caption)
                        .id_salt(format!("fra-cap-fs-{}", row.id))
                        .show(ui);
                });
                Field::new(tl!("Replace:")).id_salt(format!("fra-cap-r-{}", row.id)).show(ui, |ui, _| {
                    Select::new(tl!("Replace:"), Bind::bound(&mut row.replace_stroke_cap), &rep)
                        .look(SelectLook::Caption)
                        .id_salt(format!("fra-cap-rs-{}", row.id))
                        .show(ui);
                });
            });
        }
        ConditionKind::StrokeJoin => {
            let find: Vec<Entry<&'static str>> = STROKE_JOINS.into_iter().map(|(v, l)| Entry::new(v, tl!(l))).collect();
            let rep: Vec<Entry<&'static str>> = REPLACE_JOINS.into_iter().map(|(v, l)| Entry::new(v, tl!(l))).collect();
            Row::new().wrap(true).show(ui, |ui, _| {
                Field::new(tl!("Find:")).id_salt(format!("fra-join-f-{}", row.id)).show(ui, |ui, _| {
                    Select::new(tl!("Find:"), Bind::bound(&mut row.stroke_join), &find)
                        .look(SelectLook::Caption)
                        .id_salt(format!("fra-join-fs-{}", row.id))
                        .show(ui);
                });
                Field::new(tl!("Replace:")).id_salt(format!("fra-join-r-{}", row.id)).show(ui, |ui, _| {
                    Select::new(tl!("Replace:"), Bind::bound(&mut row.replace_stroke_join), &rep)
                        .look(SelectLook::Caption)
                        .id_salt(format!("fra-join-rs-{}", row.id))
                        .show(ui);
                });
            });
        }
        ConditionKind::Opacity => {
            Row::new().wrap(false).fill_width().show(ui, |ui, _| {
                Field::new(tl!("Min:")).id_salt(format!("fra-op-min-{}", row.id)).show(ui, |ui, _| {
                    NumberField::new(tl!("Min:"), Bind::bound(&mut row.opacity_min))
                        .size(ControlSize::Sm)
                        .id_salt(format!("fra-op-min-n-{}", row.id))
                        .range(0.0..=100.0)
                        .unit("%")
                        .show(ui);
                });
                Field::new(tl!("Max:")).id_salt(format!("fra-op-max-{}", row.id)).show(ui, |ui, _| {
                    NumberField::new(tl!("Max:"), Bind::bound(&mut row.opacity_max))
                        .size(ControlSize::Sm)
                        .id_salt(format!("fra-op-max-n-{}", row.id))
                        .range(0.0..=100.0)
                        .unit("%")
                        .show(ui);
                });
            });
            Field::new(tl!("Replace:")).id_salt(format!("fra-op-rep-{}", row.id)).show(ui, |ui, _| {
                NumberField::new(tl!("Replace:"), Bind::bound(&mut row.replace_opacity))
                    .id_salt(format!("fra-op-rep-n-{}", row.id))
                    .range(0.0..=100.0)
                    .unit("%")
                    .show(ui);
            });
        }
        ConditionKind::BlendMode => {
            let mut find = vec![Entry::new(String::new(), tl!("Any"))];
            let mut rep = vec![Entry::new(String::new(), tl!("No Change"))];
            for b in BlendMode::ALL {
                find.push(Entry::new(b.label().to_string(), tl!(b.label())));
                rep.push(Entry::new(b.label().to_string(), tl!(b.label())));
            }
            Field::new(tl!("Find:")).show(ui, |ui, _| {
                Select::new(tl!("Find:"), Bind::bound(&mut row.blend_mode), &find)
                    .look(SelectLook::Caption)
                    .id_salt(format!("fra-blend-f-{}", row.id))
                    .show(ui);
            });
            Field::new(tl!("Replace:")).show(ui, |ui, _| {
                Select::new(tl!("Replace:"), Bind::bound(&mut row.replace_blend_mode), &rep)
                    .look(SelectLook::Caption)
                    .id_salt(format!("fra-blend-r-{}", row.id))
                    .show(ui);
            });
        }
        ConditionKind::Overprint => {
            let entries: Vec<Entry<&'static str>> = OVERPRINT_FILTERS.into_iter().map(|(v, l)| Entry::new(v, tl!(l))).collect();
            Field::new(tl!("Overprint:")).show(ui, |ui, _| {
                Select::new(tl!("Overprint:"), Bind::bound(&mut row.overprint), &entries)
                    .look(SelectLook::Caption)
                    .id_salt(format!("fra-ov-{}", row.id))
                    .show(ui);
            });
        }
        ConditionKind::Points => {
            Row::new().wrap(false).fill_width().show(ui, |ui, _| {
                Field::new(tl!("Min:")).id_salt(format!("fra-pts-min-{}", row.id)).show(ui, |ui, _| {
                    NumberField::new(tl!("Min:"), Bind::bound(&mut row.min_points))
                        .size(ControlSize::Sm)
                        .id_salt(format!("fra-pts-min-n-{}", row.id))
                        .range(0.0..=100_000.0)
                        .commit_decimals(0)
                        .show(ui);
                });
                Field::new(tl!("Max:")).id_salt(format!("fra-pts-max-{}", row.id)).show(ui, |ui, _| {
                    NumberField::new(tl!("Max:"), Bind::bound(&mut row.max_points))
                        .size(ControlSize::Sm)
                        .id_salt(format!("fra-pts-max-n-{}", row.id))
                        .range(0.0..=100_000.0)
                        .commit_decimals(0)
                        .show(ui);
                });
            });
        }
        ConditionKind::Font => {
            let families = vectorcraft_text::FontDb::global().family_list();
            let find_families = select_entries(tl!("Any"), &families, &row.font_family);
            let rep_families = select_entries(tl!("No Change"), &families, &row.replace_font_family);
            let prev_find = row.font_family.clone();
            let prev_rep = row.replace_font_family.clone();
            Row::new().wrap(true).show(ui, |ui, _| {
                Field::new(tl!("Find:")).id_salt(format!("fra-ff-{}", row.id)).show(ui, |ui, _| {
                    Select::new(tl!("Find:"), Bind::bound(&mut row.font_family), &find_families)
                        .look(SelectLook::Caption)
                        .id_salt(format!("fra-ff-s-{}", row.id))
                        .show(ui);
                });
                if row.font_family != prev_find {
                    reset_incompatible_style(&row.font_family, &mut row.font_style);
                }
                let find_styles = font_style_entries(tl!("Any"), &row.font_family, &row.font_style);
                Field::new(tl!("Style:")).id_salt(format!("fra-fst-{}", row.id)).show(ui, |ui, _| {
                    Select::new(tl!("Style:"), Bind::bound(&mut row.font_style), &find_styles)
                        .look(SelectLook::Caption)
                        .id_salt(format!("fra-fst-s-{}", row.id))
                        .show(ui);
                });
            });
            Row::new().wrap(true).show(ui, |ui, _| {
                Field::new(tl!("Replace:")).id_salt(format!("fra-rff-{}", row.id)).show(ui, |ui, _| {
                    Select::new(tl!("Replace:"), Bind::bound(&mut row.replace_font_family), &rep_families)
                        .look(SelectLook::Caption)
                        .id_salt(format!("fra-rff-s-{}", row.id))
                        .show(ui);
                });
                if row.replace_font_family != prev_rep {
                    reset_incompatible_style(&row.replace_font_family, &mut row.replace_font_style);
                }
                let rep_styles = font_style_entries(tl!("No Change"), &row.replace_font_family, &row.replace_font_style);
                Field::new(tl!("Style:")).id_salt(format!("fra-rfst-{}", row.id)).show(ui, |ui, _| {
                    Select::new(tl!("Style:"), Bind::bound(&mut row.replace_font_style), &rep_styles)
                        .look(SelectLook::Caption)
                        .id_salt(format!("fra-rfst-s-{}", row.id))
                        .show(ui);
                });
            });
        }
        ConditionKind::FontSize => {
            Row::new().wrap(false).fill_width().show(ui, |ui, _| {
                Field::new(tl!("Min:")).id_salt(format!("fra-fs-min-{}", row.id)).show(ui, |ui, _| {
                    NumberField::length(tl!("Min:"), Bind::bound(&mut row.font_size_min), lengths)
                        .size(ControlSize::Sm)
                        .id_salt(format!("fra-fs-min-n-{}", row.id))
                        .range(0.0..=1296.0)
                        .show(ui);
                });
                Field::new(tl!("Max:")).id_salt(format!("fra-fs-max-{}", row.id)).show(ui, |ui, _| {
                    NumberField::length(tl!("Max:"), Bind::bound(&mut row.font_size_max), lengths)
                        .size(ControlSize::Sm)
                        .id_salt(format!("fra-fs-max-n-{}", row.id))
                        .range(0.0..=1296.0)
                        .show(ui);
                });
            });
            Field::new(tl!("Replace:")).id_salt(format!("fra-fs-rep-{}", row.id)).show(ui, |ui, _| {
                NumberField::length(tl!("Replace:"), Bind::bound(&mut row.replace_font_size), lengths)
                    .id_salt(format!("fra-fs-rep-n-{}", row.id))
                    .range(0.1..=1296.0)
                    .show(ui);
            });
        }
        ConditionKind::GraphicStyle => {
            let entries = select_entries(tl!("Any"), graphic_styles, &row.graphic_style);
            Field::new(tl!("Style:")).show(ui, |ui, _| {
                Select::new(tl!("Style:"), Bind::bound(&mut row.graphic_style), &entries)
                    .look(SelectLook::Caption)
                    .id_salt(format!("fra-gs-{}", row.id))
                    .show(ui);
            });
        }
        ConditionKind::BlendSteps => {
            Row::new().wrap(true).show(ui, |ui, _| {
                Field::new(tl!("Find:")).id_salt(format!("fra-bs-f-{}", row.id)).show(ui, |ui, _| {
                    NumberField::new(tl!("Find:"), Bind::bound(&mut row.blend_steps))
                        .id_salt(format!("fra-bs-fn-{}", row.id))
                        .range(1.0..=1000.0)
                        .commit_decimals(0)
                        .show(ui);
                });
                Field::new(tl!("Replace:")).id_salt(format!("fra-bs-r-{}", row.id)).show(ui, |ui, _| {
                    NumberField::new(tl!("Replace:"), Bind::bound(&mut row.replace_blend_steps))
                        .id_salt(format!("fra-bs-rn-{}", row.id))
                        .range(1.0..=1000.0)
                        .commit_decimals(0)
                        .show(ui);
                });
            });
        }
        ConditionKind::Name | ConditionKind::Note => {
            Field::new(tl!("Find:")).show(ui, |ui, _| {
                TextField::new(tl!("Find:"), Bind::bound(&mut row.text)).role(TypeRole::Caption).id_salt(format!("fra-txt-f-{}", row.id)).show(ui);
            });
            Field::new(tl!("Replace:")).show(ui, |ui, _| {
                TextField::new(tl!("Replace:"), Bind::bound(&mut row.replace_text))
                    .role(TypeRole::Caption)
                    .id_salt(format!("fra-txt-r-{}", row.id))
                    .show(ui);
            });
        }
    }
    Divider::horizontal().show(ui);
    remove
}

#[derive(Default)]
struct BodyClicks {
    from_selection: bool,
    clear: bool,
    add_condition: bool,
    remove_id: Option<u64>,
    colors: Vec<colors::ColorAction>,
}

#[derive(Default)]
struct FooterClicks {
    select: bool,
    highlight: bool,
    replace: bool,
}

fn show_body(
    ui: &mut Ui,
    state: &mut FindReplaceArtUi,
    has_selection: bool,
    color_max: f64,
    lengths: LengthUnits,
    graphic_styles: &[String],
    live: colors::Live,
) -> BodyClicks {
    let mut clicks = BodyClicks::default();
    RadioGroup::new(tl!("Scope"), Bind::bound(&mut state.scope)).nav(NavShape::Spatial).show(ui, |ui, _| {
        Row::new().wrap(true).show(ui, |ui, _| {
            Radio::new(ScopeChoice::Document).label(tl!("Document")).show(ui);
            Radio::new(ScopeChoice::Artboard).label(tl!("Artboard")).show(ui);
            Radio::new(ScopeChoice::Selection).label(tl!("Selection")).show(ui);
        });
    });

    Row::new().wrap(true).show(ui, |ui, _| {
        Checkbox::new(Bind::bound(&mut state.hidden_layers)).label(tl!("Hidden Layers")).id_salt("fra-hidden").show(ui);
        Checkbox::new(Bind::bound(&mut state.locked_layers)).label(tl!("Locked Layers")).id_salt("fra-locked").show(ui);
    });

    Divider::horizontal().show(ui);

    let obj_entries: Vec<Entry<&'static str>> = OBJECT_TYPES.into_iter().map(|(v, l)| Entry::new(v, tl!(l))).collect();
    let prev_type = state.object_type;
    Field::new(tl!("Object Type:")).show(ui, |ui, _| {
        Select::new(tl!("Object Type:"), Bind::bound(&mut state.object_type), &obj_entries).look(SelectLook::Caption).id_salt("fra-object").show(ui);
    });
    if state.object_type != prev_type {
        if state.object_type == "path" {
            state.path_open = true;
            state.path_closed = true;
        }
        state.prune_conditions();
    }

    if state.object_type == "path" {
        Field::new(tl!("Path type:")).show(ui, |ui, _| {
            Row::new().wrap(true).show(ui, |ui, _| {
                Checkbox::new(Bind::bound(&mut state.path_open)).label(tl!("Open")).id_salt("fra-path-open").show(ui);
                Checkbox::new(Bind::bound(&mut state.path_closed)).label(tl!("Closed")).id_salt("fra-path-closed").show(ui);
            });
        });
    }

    Divider::horizontal().show(ui);

    Row::new().wrap(true).show(ui, |ui, _| {
        if Button::new(tl!("From Selection")).text_role(TypeRole::Caption).enabled(has_selection).show(ui).clicked() {
            clicks.from_selection = true;
        }
        if Button::new(tl!("Clear")).text_role(TypeRole::Caption).show(ui).clicked() {
            clicks.clear = true;
        }
    });

    if state.conditions.len() > 1 {
        let matches: Vec<Entry<MatchChoice>> = MatchChoice::ALL.into_iter().map(|m| Entry::new(m, tl!(m.label()))).collect();
        Segmented::new(tl!("Match"), Bind::bound(&mut state.combinator), &matches).id_salt("fra-match").show(ui);
    }

    Divider::horizontal().show(ui);

    let allowed = ConditionKind::allowed_for(state.object_type);
    let used_kinds: Vec<ConditionKind> = state.conditions.iter().map(|r| r.kind).collect();
    let has_color = used_kinds.contains(&ConditionKind::Color);
    let has_text_meta = used_kinds.iter().any(|k| matches!(k, ConditionKind::Name | ConditionKind::Note));
    for row in &mut state.conditions {
        let row_allowed: Vec<ConditionKind> = allowed.iter().copied().filter(|k| *k == row.kind || !used_kinds.contains(k)).collect();
        if show_condition_row(ui, row, &row_allowed, lengths, graphic_styles, live, &mut clicks.colors) {
            clicks.remove_id = Some(row.id);
        }
    }

    if has_color {
        Row::new().fill_width().align(RowAlign::SpaceBetween).wrap(true).show(ui, |ui, _| {
            Checkbox::new(Bind::bound(&mut state.include_tints)).label(tl!("Include Tints")).id_salt("fra-tints").show(ui);
            Field::new(tl!("Tolerance:")).id_salt("fra-tol").show(ui, |ui, _| {
                if let Some(v) = NumberField::new(tl!("Tolerance:"), Bind::given(Some(state.tolerance.min(color_max))))
                    .size(ControlSize::Sm)
                    .id_salt("fra-tol-num")
                    .range(0.0..=color_max)
                    .show(ui)
                    .value()
                    .copied()
                    .flatten()
                {
                    state.tolerance = v;
                }
            });
        });
    }
    if has_text_meta {
        Row::new().wrap(true).show(ui, |ui, _| {
            Checkbox::new(Bind::bound(&mut state.case_sensitive)).label(tl!("Case Sensitive")).id_salt("fra-case").show(ui);
            Checkbox::new(Bind::bound(&mut state.whole_word)).label(tl!("Whole Word")).id_salt("fra-word").show(ui);
        });
    }

    let can_add = state.can_add_condition();
    if Button::new(tl!("Add Condition")).text_role(TypeRole::Caption).enabled(can_add).id_salt("fra-add-condition").show(ui).clicked() {
        clicks.add_condition = true;
    }
    clicks
}

fn show_footer(
    ui: &mut Ui,
    match_count: u64,
    preview_err: Option<&str>,
    has_matches: bool,
    can_replace: bool,
    highlight_active: bool,
    notice: Option<&(Tone, String)>,
) -> FooterClicks {
    let mut clicks = FooterClicks::default();
    Divider::horizontal().show(ui);
    if let Some(err) = preview_err {
        Notice::new(Tone::Bad, crate::i18n::msg(err)).layout(NoticeLayout::Inline).announce(Politeness::Polite).show(ui);
    } else {
        let label = match match_count {
            0 => tl!("No matching objects").to_string(),
            n => tn(n, "{n} object matches", "{n} objects match"),
        };
        Text::new(label).role(TypeRole::Caption).shade(Shade::Muted).show(ui);
    }

    Row::new().wrap(true).show(ui, |ui, _| {
        if Button::new(tl!("Select")).text_role(TypeRole::Caption).enabled(has_matches).id_salt("fra-select-btn").show(ui).clicked() {
            clicks.select = true;
        }
        let highlight_btn =
            if highlight_active { Button::new(tl!("Clear Highlight")).variant(Variant::PRIMARY) } else { Button::new(tl!("Highlight")) };
        if highlight_btn.text_role(TypeRole::Caption).enabled(has_matches || highlight_active).id_salt("fra-highlight-btn").show(ui).clicked() {
            clicks.highlight = true;
        }
        if Button::new(tl!("Replace")).text_role(TypeRole::Caption).enabled(can_replace).id_salt("fra-replace-btn").show(ui).clicked() {
            clicks.replace = true;
        }
    });

    if let Some((tone, text)) = notice {
        Notice::new(*tone, text.clone()).layout(NoticeLayout::Inline).announce(Politeness::Polite).show(ui);
    }
    clicks
}

/// What the filters of the panel find in the active document. While art is dragged or typed, the last result for the same
/// filters stands until that ends.
fn search(app: &mut VectorcraftApp, active_artboard: usize) -> Found {
    let panel = &app.ui.find_replace_art_panel;
    let Some(st) = app.session.active().filter(|_| !panel.matches_nothing()) else { return Ok(Arc::default()) };
    let params = panel.filter_params(active_artboard);
    let (document, state) = (st.uid, (st.revision, st.isolation, app.session.guides_locked()));
    if let Some(last) = panel.search.as_ref().filter(|last| last.document == document && last.params == params)
        && (last.state == state || app.session.in_interaction())
    {
        return last.found.clone();
    }
    let found = matching_art(&app.session, &params).map(|ids| ids.into_iter().map(|id| id.0).collect()).map_err(|err| err.to_string());
    app.ui.find_replace_art_panel.search = Some(Search { document, state, params, found: found.clone() });
    found
}

/// Shows the panel for the active document and runs what is clicked in it.
pub fn show(app: &mut VectorcraftApp, ui: &mut Ui) {
    let active_doc = app.session.active().map(|st| (st.uid, st.revision));
    let Some((doc_uid, doc_revision)) = active_doc else {
        super::empty_state(ui, "search", tl!("No document"), tl!("Open a document to search and replace art attributes."));
        return;
    };
    let live = colors::Live::of(app);
    let mut conditions = std::mem::take(&mut app.ui.find_replace_art_panel.conditions);
    conditions.iter_mut().for_each(|row| row.refresh_picks(app));
    app.ui.find_replace_art_panel.conditions = conditions;
    let active_artboard = app.view().map_or(0, |v| v.artboard);
    let has_selection = app.session.active().is_some_and(|st| !st.selection.objects.is_empty());
    let color_max = color_tolerance_max(app.session.active().map(|d| d.doc.color_mode).unwrap_or_default());
    app.ui.find_replace_art_panel.color_max = color_max;
    let lengths = stroke_lengths(app);
    let graphic_styles: Vec<String> =
        app.session.active().map(|st| st.doc.graphic_styles.iter().map(|g| g.name.clone()).collect()).unwrap_or_default();

    let preview = search(app, active_artboard);
    let matches_nothing = app.ui.find_replace_art_panel.matches_nothing();
    let match_count = preview.as_ref().map_or(0, |ids| ids.len()) as u64;
    let preview_err = preview.as_ref().err().map(String::as_str);
    let has_matches = match_count > 0;
    let can_replace = preview.is_ok() && !matches_nothing && app.ui.find_replace_art_panel.has_replace_action();
    let highlight_active = app.ui.find_replace_art_panel.highlight_active;
    let notice = app.ui.find_replace_art_panel.notice();

    let mut body_clicks = BodyClicks::default();
    let mut footer_clicks = FooterClicks::default();
    Stack::new()
        .fill()
        .footer(|ui, _| {
            footer_clicks = show_footer(ui, match_count, preview_err, has_matches, can_replace, highlight_active, notice.as_ref());
        })
        .show(ui, |ui, _| {
            Stack::new().label(tl!("Find & Replace Art")).fill().scroll(Scroll::vertical()).show(ui, |ui, _| {
                body_clicks = show_body(ui, &mut app.ui.find_replace_art_panel, has_selection, color_max, lengths, &graphic_styles, live);
            });
        });

    let mut query_changed = false;
    if let Err(err) = colors::run(app, ui, body_clicks.colors) {
        app.ui.find_replace_art_panel.say(Tone::Bad, err);
    }
    if let Some(id) = body_clicks.remove_id {
        app.ui.find_replace_art_panel.conditions.retain(|row| row.id != id);
        query_changed = true;
    }
    if body_clicks.add_condition {
        app.ui.find_replace_art_panel.add_condition();
        query_changed = true;
    }
    if body_clicks.from_selection {
        load_from_selection(app);
        query_changed = true;
    }
    if body_clicks.clear {
        app.ui.find_replace_art_panel.clear();
        // The new first condition has the id of an old one.
        crate::color_fields::deactivate(app);
        query_changed = true;
    }

    if query_changed {
        ui.ctx().request_repaint();
    }
    // The body may have changed a filter in this pass.
    let matched_ids = if footer_clicks.highlight || app.ui.find_replace_art_panel.highlight_active {
        search(app, active_artboard).unwrap_or_default()
    } else {
        Arc::default()
    };
    if app.ui.find_replace_art_panel.highlight_active {
        app.ui.find_replace_art_panel.highlighted_doc = Some(doc_uid);
        app.ui.find_replace_art_panel.highlighted_revision = doc_revision;
        app.ui.find_replace_art_panel.highlighted_ids = matched_ids.clone();
    }

    let matches_nothing = app.ui.find_replace_art_panel.matches_nothing();
    apply_actions(
        app,
        PanelAction {
            doc_uid,
            doc_revision,
            active_artboard,
            matches_nothing,
            highlight: footer_clicks.highlight,
            select: footer_clicks.select,
            replace: footer_clicks.replace,
        },
        matched_ids,
    );
}

struct PanelAction {
    doc_uid: u64,
    doc_revision: u64,
    active_artboard: usize,
    matches_nothing: bool,
    highlight: bool,
    select: bool,
    replace: bool,
}

/// `one` for a count of 1, else `other`, with `{n}`; with `locked` or `hidden` art left out, `one_less` or `other_less`,
/// which name those counts too.
fn count_message(n: u64, [one, other]: [&str; 2], [one_less, other_less]: [&str; 2], left_out: &Value) -> String {
    let [locked, hidden] = ["locked", "hidden"].map(|key| left_out[key].as_u64().unwrap_or(0));
    if locked == 0 && hidden == 0 {
        return msg_n(n, one, other, &[]);
    }
    msg_n(n, one_less, other_less, &[("locked", &locked.to_string()), ("hidden", &hidden.to_string())])
}

fn apply_actions(app: &mut VectorcraftApp, act: PanelAction, matched_ids: Arc<[u64]>) {
    if act.highlight {
        let panel = &mut app.ui.find_replace_art_panel;
        if panel.highlight_active {
            panel.highlight_active = false;
            panel.highlighted_doc = None;
            panel.highlighted_revision = 0;
            panel.highlighted_ids = Arc::default();
            panel.say(Tone::Neutral, "Highlight cleared.");
        } else {
            let n = matched_ids.len();
            panel.highlight_active = true;
            panel.highlighted_doc = Some(act.doc_uid);
            panel.highlighted_revision = act.doc_revision;
            panel.highlighted_ids = matched_ids;
            let msg = if n > HIGHLIGHT_LIMIT {
                let (shown, all) = (HIGHLIGHT_LIMIT.to_string(), n.to_string());
                fmt("Highlighted the first {shown} of {n} objects.", &[("shown", &shown), ("n", &all)])
            } else {
                msg_n(n as u64, "{n} object highlighted", "{n} objects highlighted", &[])
            };
            panel.say(Tone::Neutral, msg);
        }
    }

    if act.select {
        if act.matches_nothing {
            app.ui.find_replace_art_panel.say(Tone::Neutral, "No matching objects");
        } else {
            let mut params = app.ui.find_replace_art_panel.filter_params(act.active_artboard);
            if let Some(m) = params.as_object_mut() {
                m.insert("mode".into(), json!("replace"));
            }
            match app.run("art.find", params) {
                Ok(v) => {
                    let msg = count_message(
                        v["count"].as_u64().unwrap_or(0),
                        ["Selected {n} object.", "Selected {n} objects."],
                        [
                            "Selected {n} object. Not selected: {locked} locked, {hidden} hidden.",
                            "Selected {n} objects. Not selected: {locked} locked, {hidden} hidden.",
                        ],
                        &v["notSelected"],
                    );
                    app.ui.find_replace_art_panel.say(Tone::Neutral, msg);
                }
                Err(err) => {
                    app.ui.find_replace_art_panel.say(Tone::Bad, err);
                }
            }
        }
    }

    if act.replace {
        let params = app.ui.find_replace_art_panel.replace_params(act.active_artboard);
        match app.run("art.replace", params) {
            Ok(v) => {
                let msg = count_message(
                    v["changed"].as_u64().unwrap_or(0),
                    ["Updated {n} object.", "Updated {n} objects."],
                    [
                        "Updated {n} object. Not changed: {locked} locked, {hidden} hidden.",
                        "Updated {n} objects. Not changed: {locked} locked, {hidden} hidden.",
                    ],
                    &v["notChanged"],
                );
                app.ui.find_replace_art_panel.say(Tone::Neutral, msg);
            }
            Err(err) => {
                app.ui.find_replace_art_panel.say(Tone::Bad, err);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;
    use vectorcraft_engine::Session;

    use super::*;
    use crate::tests::panel_harness::Panel;

    fn sample_app() -> VectorcraftApp {
        let mut s = Session::new();
        s.execute("file.new", &json!({"width": 400, "height": 300})).unwrap();
        let a = s.execute("shape.rectangle", &json!({"x": 10, "y": 10, "width": 40, "height": 40})).unwrap()["id"].as_u64().unwrap();
        s.execute("paint.setFill", &json!({"ids": [a], "color": "#ff0000"})).unwrap();
        s.execute("paint.setStroke", &json!({"ids": [a], "color": "#000000"})).unwrap();
        s.execute("stroke.set", &json!({"ids": [a], "weight": 2.0})).unwrap();
        s.execute("object.setProps", &json!({"ids": [a], "name": "Hero"})).unwrap();
        let b = s.execute("shape.rectangle", &json!({"x": 60, "y": 10, "width": 40, "height": 40})).unwrap()["id"].as_u64().unwrap();
        s.execute("paint.setFill", &json!({"ids": [b], "color": "#ff0000"})).unwrap();
        s.execute("paint.setStroke", &json!({"ids": [b], "color": "#000000"})).unwrap();
        s.execute("stroke.set", &json!({"ids": [b], "weight": 6.0})).unwrap();
        let c = s.execute("shape.ellipse", &json!({"x": 120, "y": 10, "width": 40, "height": 40})).unwrap()["id"].as_u64().unwrap();
        s.execute("paint.setFill", &json!({"ids": [c], "color": "#0000ff"})).unwrap();
        s.execute("paint.setStroke", &json!({"ids": [c], "none": true})).unwrap();
        VectorcraftApp::new(s, Default::default())
    }

    #[test]
    fn unified_panel_has_no_tabs_and_three_action_buttons() {
        use craft::behavior::Mixed;
        use craft::ui::contract::Role;
        let app = sample_app();
        let panel = Panel::new(app, show);
        assert_eq!(panel.count_named("Used"), 0);
        assert_eq!(panel.count_named("Add Condition"), 1);
        assert!(panel.shows_role("Select", Role::BUTTON));
        assert!(panel.shows_role("Highlight", Role::BUTTON));
        assert!(panel.shows_role("Replace", Role::BUTTON));
        assert_eq!(panel.count_named("Select Matches"), 0);
        assert_eq!(panel.count_named("Highlight Matches"), 0);
        assert_eq!(panel.count_named("Replace Matches"), 0);
        assert_eq!(panel.count_named("3 objects match"), 1);
        assert!(OBJECT_TYPES.iter().all(|(k, _)| *k != "openPath" && *k != "closedPath"));
        assert!(panel.shows_role("Document", Role::RADIO_BUTTON));
        assert!(panel.shows_role("Artboard", Role::RADIO_BUTTON));
        assert!(panel.shows_role("Selection", Role::RADIO_BUTTON));
        assert_eq!(panel.toggled_role("Document", Role::RADIO_BUTTON), Some(Mixed::Same(true)));
        assert_eq!(panel.toggled_role("Artboard", Role::RADIO_BUTTON), Some(Mixed::Same(false)));
        assert_eq!(panel.toggled_role("Selection", Role::RADIO_BUTTON), Some(Mixed::Same(false)));
        assert!(panel.shows_role("Hidden Layers", Role::CHECK_BOX));
        assert!(panel.shows_role("Locked Layers", Role::CHECK_BOX));
        assert_eq!(panel.count_named("Pick Find Color"), 1);
        assert_eq!(panel.count_named("Pick Replace Color"), 1);
        assert!(panel.count_named("Object Type:") >= 1);
    }

    #[test]
    fn path_object_type_shows_open_and_closed_checkboxes_both_checked() {
        use craft::behavior::Mixed;
        use craft::ui::contract::Role;
        let mut app = sample_app();
        app.ui.find_replace_art_panel.object_type = "path";
        assert!(app.ui.find_replace_art_panel.path_open);
        assert!(app.ui.find_replace_art_panel.path_closed);
        assert_eq!(app.ui.find_replace_art_panel.filter_params(0)["objectType"], json!("path"));

        app.ui.find_replace_art_panel.path_closed = false;
        assert_eq!(app.ui.find_replace_art_panel.filter_params(0)["objectType"], json!("openPath"));
        app.ui.find_replace_art_panel.path_open = false;
        app.ui.find_replace_art_panel.path_closed = true;
        assert_eq!(app.ui.find_replace_art_panel.filter_params(0)["objectType"], json!("closedPath"));
        app.ui.find_replace_art_panel.path_closed = false;
        assert!(app.ui.find_replace_art_panel.matches_nothing());

        app.ui.find_replace_art_panel.path_open = true;
        app.ui.find_replace_art_panel.path_closed = true;
        let panel = Panel::new(app, show);
        // The caption, and the field that it names.
        assert_eq!(panel.count_named("Path type:"), 2);
        assert!(panel.shows_role("Open", Role::CHECK_BOX));
        assert!(panel.shows_role("Closed", Role::CHECK_BOX));
        assert!(!panel.shows_role("Both", Role::RADIO_BUTTON));
        assert_eq!(panel.toggled_role("Open", Role::CHECK_BOX), Some(Mixed::Same(true)));
        assert_eq!(panel.toggled_role("Closed", Role::CHECK_BOX), Some(Mixed::Same(true)));

        let allowed = ConditionKind::allowed_for("path");
        assert!(allowed.contains(&ConditionKind::Points));
        assert!(!allowed.contains(&ConditionKind::Font));
        assert!(!allowed.contains(&ConditionKind::BlendSteps));
    }

    #[test]
    fn path_with_no_type_checked_matches_nothing() {
        let mut app = sample_app();
        app.ui.find_replace_art_panel.object_type = "path";
        app.ui.find_replace_art_panel.path_open = false;
        app.ui.find_replace_art_panel.path_closed = false;
        let panel = Panel::new(app, show);
        assert_eq!(panel.count_named("No matching objects"), 1);
        assert!(!panel.enabled("Select"));
        assert!(!panel.enabled("Highlight"));
    }

    #[test]
    fn highlight_button_switches_to_clear_highlight_when_active() {
        let mut app = sample_app();
        app.ui.find_replace_art_panel.object_type = "path";
        app.ui.find_replace_art_panel.path_open = false;
        app.ui.find_replace_art_panel.path_closed = false;
        app.ui.find_replace_art_panel.highlight_active = true;
        let panel = Panel::new(app, show);
        assert_eq!(panel.count_named("Highlight"), 0);
        assert_eq!(panel.count_named("Clear Highlight"), 1);
        assert!(panel.enabled("Clear Highlight"), "stays clickable to clear active highlight even with 0 matches");
        assert!(!panel.enabled("Select"));
    }

    #[test]
    fn multi_condition_filter_replace_and_highlight() {
        let mut app = sample_app();
        let first_id = app.session.active().unwrap().doc.selectable_art()[0];
        app.session.execute("select.set", &json!({"ids": [first_id.0]})).unwrap();
        load_from_selection(&mut app);
        assert_eq!(app.ui.find_replace_art_panel.object_type, "path");
        assert!(!app.ui.find_replace_art_panel.path_open);
        assert!(app.ui.find_replace_art_panel.path_closed);
        assert_eq!(app.ui.find_replace_art_panel.conditions.len(), 2, "color + stroke width loaded");
        assert_eq!(app.ui.find_replace_art_panel.conditions[0].find_color, "#ff0000");

        app.ui.find_replace_art_panel.conditions[1].stroke_min = Some(1.0);
        app.ui.find_replace_art_panel.conditions[1].stroke_max = Some(3.0);
        let found = app.session.execute("art.find", &app.ui.find_replace_art_panel.filter_params(0)).unwrap();
        assert_eq!(found["count"], json!(1));

        app.ui.find_replace_art_panel.conditions[0].replace_color = "#00ff00".into();
        let replaced = app.run("art.replace", app.ui.find_replace_art_panel.replace_params(0)).unwrap();
        assert_eq!(replaced["changed"], json!(1));

        // Add Condition appends another path-allowed condition.
        let before = app.ui.find_replace_art_panel.conditions.len();
        app.ui.find_replace_art_panel.add_condition();
        assert_eq!(app.ui.find_replace_art_panel.conditions.len(), before + 1);

        // Switching to Image prunes incompatible path/color conditions.
        app.ui.find_replace_art_panel.object_type = "image";
        app.ui.find_replace_art_panel.prune_conditions();
        assert!(
            app.ui.find_replace_art_panel.conditions.iter().all(|c| ConditionKind::allowed_for("image").contains(&c.kind)),
            "only image-relevant conditions remain"
        );
    }

    #[test]
    fn font_and_graphic_style_conditions_use_select_menus() {
        use craft::ui::contract::Role;
        let mut app = sample_app();
        app.ui.find_replace_art_panel.object_type = "text";
        app.ui.find_replace_art_panel.conditions.clear();
        app.ui.find_replace_art_panel.push_condition(ConditionKind::Font);
        app.ui.find_replace_art_panel.push_condition(ConditionKind::GraphicStyle);
        let panel = Panel::new(app, show);
        assert!(panel.shows_role("Find:", Role::COMBO_BOX));
        assert!(panel.shows_role("Replace:", Role::COMBO_BOX));
        assert!(panel.shows_role("Style:", Role::COMBO_BOX));
        assert!(!panel.shows_role("Find:", Role::TEXT_INPUT));
        assert!(!panel.shows_role("Replace:", Role::TEXT_INPUT));
        assert!(!panel.shows_role("Style:", Role::TEXT_INPUT));
        assert!(panel.shows_role("Select", Role::BUTTON));
        assert!(panel.shows_role("Highlight", Role::BUTTON));
        assert!(panel.shows_role("Replace", Role::BUTTON));
    }

    /// The panel searches again when the filters, the document, the selection or Lock Guides change, and not otherwise.
    #[test]
    fn the_last_search_stands_until_something_it_reads_changes() {
        let mut app = sample_app();
        let ids = |app: &mut VectorcraftApp| search(app, 0).unwrap();
        let first = ids(&mut app);
        assert_eq!(first.len(), 3);
        assert!(Arc::ptr_eq(&first, &ids(&mut app)), "nothing changed");

        app.ui.find_replace_art_panel.conditions[0].find_color = "#ff0000".into();
        let red = ids(&mut app);
        assert_eq!(*red, first[..2]);
        app.run("paint.setFill", json!({"ids": [first[2]], "color": "#ff0000"})).unwrap();
        let painted = ids(&mut app);
        assert_eq!(painted, first);
        app.ui.find_replace_art_panel.scope = ScopeChoice::Selection;
        for id in first.iter() {
            app.run("select.set", json!({"ids": [id]})).unwrap();
            assert_eq!(*ids(&mut app), [*id]);
        }

        app.ui.find_replace_art_panel.scope = ScopeChoice::Document;
        app.run("view.guides.make", json!({})).unwrap();
        app.ui.find_replace_art_panel.conditions[0].find_color.clear();
        app.run("view.guides.lock", json!({"locked": false})).unwrap();
        assert_eq!(ids(&mut app).len(), 3);
        app.run("view.guides.lock", json!({"locked": true})).unwrap();
        assert_eq!(*ids(&mut app), first[..2]);
        app.run("file.new", json!({"width": 100, "height": 100})).unwrap();
        assert!(ids(&mut app).is_empty(), "another document");
    }

    /// While art is dragged the last result stands, and the end of the drag searches again.
    #[test]
    fn a_drag_does_not_search() {
        let mut app = sample_app();
        app.ui.find_replace_art_panel.conditions[0].find_color = "#0000ff".into();
        let before = search(&mut app, 0).unwrap();
        app.session.begin_interaction("Recolor").unwrap();
        app.session.preview("paint.setFill", &json!({"ids": [before[0]], "color": "#00ff00"})).unwrap();
        assert!(Arc::ptr_eq(&before, &search(&mut app, 0).unwrap()));
        app.session.commit_interaction().unwrap();
        assert!(search(&mut app, 0).unwrap().is_empty());
    }

    /// A Color condition for neither fills nor strokes finds nothing, so Replace is off too.
    #[test]
    fn a_color_for_no_paint_matches_nothing() {
        let mut app = sample_app();
        let row = &mut app.ui.find_replace_art_panel.conditions[0];
        (row.match_fills, row.match_strokes) = (false, false);
        row.find_color = "#ff0000".into();
        app.ui.find_replace_art_panel.push_condition(ConditionKind::Opacity);
        app.ui.find_replace_art_panel.conditions[1].replace_opacity = Some(50.0);
        let mut panel = Panel::new(app, show);
        assert_eq!(panel.count_named("No matching objects"), 1);
        assert!(!panel.enabled("Select") && !panel.enabled("Replace"));
        // With Any, another condition that filters finds its art.
        panel.app().ui.find_replace_art_panel.combinator = MatchChoice::Any;
        panel.frame();
        assert_eq!(panel.count_named("No matching objects"), 1, "no other condition filters");
        panel.app().ui.find_replace_art_panel.conditions[1].opacity_min = Some(50.0);
        panel.frame();
        assert_eq!(panel.count_named("3 objects match"), 1);
    }

    /// The notice after Select names the locked and hidden art that was left out, and the one after Replace what stayed.
    #[test]
    fn the_notices_count_the_art_left_out() {
        let mut app = sample_app();
        let ids = search(&mut app, 0).unwrap();
        app.run("object.setProps", json!({"ids": [ids[0]], "locked": true})).unwrap();
        app.run("object.setProps", json!({"ids": [ids[1]], "visible": false})).unwrap();
        let state = &mut app.ui.find_replace_art_panel;
        (state.hidden_layers, state.locked_layers) = (true, true);
        state.push_condition(ConditionKind::Opacity);
        state.conditions[1].replace_opacity = Some(50.0);
        let mut panel = Panel::new(app, show);
        assert_eq!(panel.count_named("3 objects match"), 1);
        for (button, notice) in [
            ("Select", "Selected 1 object. Not selected: 1 locked, 1 hidden."),
            ("Highlight", "3 objects highlighted"),
            ("Replace", "Updated 1 object. Not changed: 1 locked, 1 hidden."),
        ] {
            panel.click_role(button, craft::ui::contract::Role::BUTTON);
            panel.frame();
            assert_eq!(panel.app().ui.find_replace_art_panel.status, Some(Status::Message(Tone::Neutral, notice.to_string())));
            assert!(panel.shows(notice), "{notice}");
        }
        assert_eq!(panel.app().session.doc().unwrap().selection.objects, [NodeId(ids[2])]);
    }

    /// From Selection takes the stroke width that scaled type is drawn with, so the search finds the type.
    #[test]
    fn from_selection_reads_the_stroke_of_scaled_type_as_it_shows() {
        let mut app = sample_app();
        let text = app.run("text.create", json!({"x": 50, "y": 150, "text": "Hi"})).unwrap()["id"].clone();
        app.run("text.setRangeStyle", json!({"id": text, "stroke": "#000000", "strokeWidth": 1})).unwrap();
        app.run("object.scale", json!({"ids": [text], "sx": 300, "sy": 300, "strokes": true})).unwrap();
        app.run("select.set", json!({"ids": [text]})).unwrap();
        load_from_selection(&mut app);
        let state = &app.ui.find_replace_art_panel;
        let width = state.conditions.iter().find(|row| row.kind == ConditionKind::StrokeWidth).and_then(|row| row.stroke_min).unwrap();
        assert!(width > 2.0, "{width}");
        assert_eq!(json!(*search(&mut app, 0).unwrap()), json!([text]));
    }

    #[test]
    fn select_entries_keeps_empty_and_missing_current_value() {
        let items = vec!["Default".to_string(), "Neon".to_string(), "Neon".to_string()];
        let entries = select_entries("Any", &items, "Legacy");
        let vals: Vec<&str> = entries.iter().filter_map(|e| e.value().map(String::as_str)).collect();
        assert_eq!(vals, vec!["", "Default", "Neon", "Legacy"]);
    }
}
