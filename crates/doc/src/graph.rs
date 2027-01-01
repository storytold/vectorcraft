//! Graphs (Illustrator's graph tools): a group whose art is generated from a [`GraphSpec`].

pub mod scale;

use std::collections::HashSet;

use craft_geom::{Affine, Rect, Vec2};
use serde::{Deserialize, Serialize};
use vectorcraft_color::Color;

use crate::{ColorMode, Dash, LineCap, LineJoin, StrokeAlign, StrokeLayer};

/// Most categories (rows) and series (columns) a graph's data grid holds: the grid is built in full for drawing and
/// for the data window, so a file can't make it allocate without bound.
pub const MAX_GRAPH_CATEGORIES: usize = 10_000;
pub const MAX_GRAPH_SERIES: usize = 256;

/// Most bytes of CSV one data set value of a graph variable holds (files and MCP payloads are untrusted).
pub const MAX_GRAPH_CSV: usize = 256 * 1024;

/// The nine graph types, in the Graph tool group's order.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum GraphKind {
    #[default]
    Column,
    StackedColumn,
    Bar,
    StackedBar,
    Line,
    Area,
    Scatter,
    Pie,
    Radar,
}

impl GraphKind {
    pub const ALL: [GraphKind; 9] = [
        GraphKind::Column,
        GraphKind::StackedColumn,
        GraphKind::Bar,
        GraphKind::StackedBar,
        GraphKind::Line,
        GraphKind::Area,
        GraphKind::Scatter,
        GraphKind::Pie,
        GraphKind::Radar,
    ];
    pub fn id(self) -> &'static str {
        match self {
            GraphKind::Column => "column",
            GraphKind::StackedColumn => "stackedColumn",
            GraphKind::Bar => "bar",
            GraphKind::StackedBar => "stackedBar",
            GraphKind::Line => "line",
            GraphKind::Area => "area",
            GraphKind::Scatter => "scatter",
            GraphKind::Pie => "pie",
            GraphKind::Radar => "radar",
        }
    }
    /// Parse an id, also accepting the tool ids (`columnGraph`, `stackedBarGraph`…).
    pub fn parse(s: &str) -> Option<Self> {
        let s = s.strip_suffix("Graph").unwrap_or(s);
        Self::ALL.into_iter().find(|k| k.id().eq_ignore_ascii_case(s))
    }
    pub fn label(self) -> &'static str {
        match self {
            GraphKind::Column => "Column",
            GraphKind::StackedColumn => "Stacked Column",
            GraphKind::Bar => "Bar",
            GraphKind::StackedBar => "Stacked Bar",
            GraphKind::Line => "Line",
            GraphKind::Area => "Area",
            GraphKind::Scatter => "Scatter",
            GraphKind::Pie => "Pie",
            GraphKind::Radar => "Radar",
        }
    }
    /// Whether a series of this type can be drawn in a graph of type `graph` (Combine different graph types): the
    /// column, stacked column, line and area types share a vertical value axis, the bar types a horizontal one.
    /// Scatter, pie and radar lay their data out on their own and take no other types.
    pub fn combines_with(self, graph: GraphKind) -> bool {
        use GraphKind::*;
        let vertical = |k| matches!(k, Column | StackedColumn | Line | Area);
        let horizontal = |k| matches!(k, Bar | StackedBar);
        self == graph || (vertical(self) && vertical(graph)) || (horizontal(self) && horizontal(graph))
    }

    /// The weight in points of the white line around the filled marks of a series of this type that keeps no stroke of
    /// its own: between stacked segments, area bands and pie wedges. 0 for the types whose marks have none.
    pub fn default_mark_stroke_width(self) -> f64 {
        match self {
            GraphKind::StackedColumn | GraphKind::StackedBar | GraphKind::Area => 0.25,
            GraphKind::Pie => 0.5,
            GraphKind::Column | GraphKind::Bar | GraphKind::Line | GraphKind::Scatter | GraphKind::Radar => 0.0,
        }
    }
}

/// A graph design (Object › Graph › Design…): named art that graphs draw in place of their default marks.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct GraphDesign {
    pub name: String,
    pub art: std::sync::Arc<crate::Node>,
}

impl GraphDesign {
    /// Most designs a document keeps, objects in one design's art, and characters in a design's name.
    pub const MAX: usize = 1000;
    pub const MAX_NODES: usize = 2000;
    pub const MAX_NAME: usize = 64;

    /// A design name cleaned up: trimmed, without control characters, at most [`Self::MAX_NAME`] long; `None` when
    /// nothing is left.
    pub fn clean_name(name: &str) -> Option<String> {
        let n: String = name.trim().chars().filter(|c| !c.is_control()).take(Self::MAX_NAME).collect();
        Some(n.trim().to_string()).filter(|n| !n.is_empty())
    }

    /// The start of the numbered variants of the design name `name` (`Coin` of `Coin 2`): `name`, cut so that a
    /// variant is no longer than [`Self::MAX_NAME`].
    pub fn numbered_stem(name: &str) -> &str {
        // A space and the number. Two documents hold at most twice as many designs as one can.
        const NUMBER: usize = 5;
        if name.chars().count() + NUMBER <= Self::MAX_NAME {
            return name;
        }
        let end = name.char_indices().nth(Self::MAX_NAME - NUMBER).map_or(name.len(), |(at, _)| at);
        name[..end].trim_end()
    }

    /// `art` as plain design art: a graph inside it becomes the plain group it draws as, so a marker never holds a
    /// graph of its own (that its commands would then edit).
    pub fn plain_art(art: &crate::Node) -> crate::Node {
        let mut n = art.clone();
        {
            let mut e = n.extras_mut();
            e.graph = None;
            e.series_index = None;
            e.graph_design_art = false;
            e.filled_line = None;
        }
        if let Some(ch) = n.children_mut() {
            let old = std::mem::take(ch);
            *ch = old.iter().map(|c| std::sync::Arc::new(Self::plain_art(c))).collect();
        }
        n
    }

    /// The frame design art `art` is drawn around: its backmost object's bounds (the whole art's when the design is a
    /// single object). `None` for art with no area.
    pub fn frame(art: &crate::Node) -> Option<Rect> {
        let usable = |b: &Rect| b.width() > 1e-9 && b.height() > 1e-9 && b.width().is_finite() && b.height().is_finite();
        let group = matches!(art.kind, crate::NodeKind::Group { .. });
        let backmost = art.children().filter(|_| group).and_then(|c| c.first()).and_then(|c| c.geometric_bounds()).filter(usable);
        backmost.or_else(|| art.geometric_bounds().filter(usable))
    }
}

impl crate::Document {
    /// Whether a node is a direct child of a graph with a valid series index.
    pub fn is_graph_series_group(&self, n: &crate::Node) -> bool {
        let Some(index) = n.extras().series_index.and_then(|i| usize::try_from(i).ok()) else { return false };
        let graph = self.parent_of(n.id).and_then(|parent| self.node(parent)).and_then(|parent| parent.extras().graph.as_deref());
        graph.is_some_and(|spec| index < MAX_GRAPH_SERIES && (index == 0 || spec.rows.iter().any(|row| row.len() > index)))
    }

    /// Whether a graph regenerates this object's appearance from a design.
    /// A path directly in a series group is a mark whose own paint can be edited.
    pub fn is_graph_design_art(&self, id: crate::NodeId) -> bool {
        self.is_graph_design_art_with(id, |n| self.is_graph_series_group(n))
    }

    /// Whether `id` belongs to a generated design, with `is_series_group` available to reuse group checks in a batch.
    pub fn is_graph_design_art_with(&self, id: crate::NodeId, mut is_series_group: impl FnMut(&crate::Node) -> bool) -> bool {
        let Some(chain) = self.ancestry(id) else { return false };
        let Some(at) = chain.iter().position(|a| self.node(*a).is_some_and(&mut is_series_group)) else { return false };
        match chain.len() - at {
            1 => false,
            2 => self.node(id).is_some_and(|n| !matches!(n.kind, crate::NodeKind::Path { .. })),
            _ => true,
        }
    }

    /// The graph designs a file gave, made safe to list and draw: at most [`GraphDesign::MAX`], each with a clean,
    /// unique name, art of at most [`GraphDesign::MAX_NODES`] objects and no graph inside.
    pub fn tidy_graph_designs(&mut self) {
        let mut kept: Vec<GraphDesign> = vec![];
        for d in std::mem::take(&mut self.graph_designs) {
            if kept.len() >= GraphDesign::MAX {
                break;
            }
            let Some(name) = GraphDesign::clean_name(&d.name) else { continue };
            if kept.iter().any(|k| k.name == name) || d.art.count_with_masks() > GraphDesign::MAX_NODES {
                continue;
            }
            kept.push(GraphDesign { name, art: std::sync::Arc::new(GraphDesign::plain_art(&d.art)) });
        }
        self.graph_designs = kept;
    }
}

/// The character style and anti-aliasing method a graph's labels keep through regeneration once formatted (Format
/// the text in graphs): the value axis numbers, the category labels (category axis, radar spokes, pie names) and the
/// legend labels (beside or across the top, or in pie wedges). `None` draws the default 9 pt black. The `*_para`
/// fields are the paragraph attributes each kind keeps the same way (`None`: the defaults); the graph still sets each
/// label's alignment. [`Self::axis_rows`] and [`Self::ring_rows`] are the rows the graph's lines keep the same way.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct LabelStyles {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub values: Option<crate::CharStyle>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub categories: Option<crate::CharStyle>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub legend: Option<crate::CharStyle>,
    /// The fill of [`Self::legend`] was set on the legend labels, so it is drawn on every pie wedge with Legends in
    /// Wedges. `false`: a black fill there is the default, and the labels on dark wedges are drawn white.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub legend_fill_set: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub values_para: Option<crate::ParaStyle>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub categories_para: Option<crate::ParaStyle>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub legend_para: Option<crate::ParaStyle>,
    /// The anti-aliasing method the value axis numbers keep once set (Character panel › Anti-aliasing Method).
    /// `None` draws them Sharp.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub values_anti_alias: Option<crate::text::TypeAntiAlias>,
    /// The anti-aliasing method the category labels keep once set. `None` draws them Sharp.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub categories_anti_alias: Option<crate::text::TypeAntiAlias>,
    /// The anti-aliasing method the legend labels keep once set. `None` draws them Sharp.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub legend_anti_alias: Option<crate::text::TypeAntiAlias>,
    /// The object fill and stroke rows the value axis numbers keep once set with the Appearance controls ([`LabelRows`]).
    /// `None`: no rows, opaque and Normal.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub values_rows: Option<LabelRows>,
    /// The object fill and stroke rows the category labels keep, as [`Self::values_rows`].
    #[serde(skip_serializing_if = "Option::is_none")]
    pub categories_rows: Option<LabelRows>,
    /// The object fill and stroke rows the legend labels keep, as [`Self::values_rows`].
    #[serde(skip_serializing_if = "Option::is_none")]
    pub legend_rows: Option<LabelRows>,
    /// The object rows the axis lines and tick marks keep once set with the paint, stroke or Appearance controls
    /// ([`LabelRows`]). They replace the default 0.5 pt black stroke; kept rows without paint draw none. `None`: the
    /// default stroke.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub axis_rows: Option<LabelRows>,
    /// The object rows the rings of a radar graph keep, as [`Self::axis_rows`]. `None`: the default 0.25 pt gray stroke.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub ring_rows: Option<LabelRows>,
    /// The fold angle, in degrees from -180 to 180, of the axis lines and tick marks. `None`: each folds at its role's
    /// angle.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub axis_fold_angle: Option<f64>,
    /// The fold angle of the rings of a radar graph, as [`Self::axis_fold_angle`].
    #[serde(skip_serializing_if = "Option::is_none")]
    pub ring_fold_angle: Option<f64>,
}

impl LabelStyles {
    fn is_default(&self) -> bool {
        *self == Self::default()
    }

    /// Is the kept legend fill the legend labels' own: set on them ([`Self::legend_fill_set`]), or not the default black
    /// of either color mode (a file saved without the mark)? Otherwise it is the default black, which edits that map the
    /// kept paints leave as it is and which the graph draws in the document's color mode. An RGB color with no component
    /// above 0 is that black too: a reader keeps one so until it knows the color mode.
    pub fn legend_fill_is_own(&self) -> bool {
        use vectorcraft_color::Paint;
        let black = |c: Color| c == Color::cmyk(0.0, 0.0, 0.0, 1.0) || matches!(c, Color::Rgb { r, g, b } if r <= 0.0 && g <= 0.0 && b <= 0.0);
        let default = |fill: &Paint| fill.color().is_some_and(|c| black(c) && *fill == Paint::solid(c));
        self.legend.as_ref().is_some_and(|st| self.legend_fill_set || !default(&st.fill))
    }

    /// Mark a kept legend fill that is the labels' own ([`Self::legend_fill_is_own`]) as set on them, before an edit
    /// that maps the kept paints can turn it black.
    pub fn mark_own_legend_fill(&mut self) {
        self.legend_fill_set = self.legend_fill_is_own();
    }
}

/// Graph Type › Position for pie graphs with several pies: the same size (Even), sized by their totals (Ratio), or
/// stacked one on another, sized by their totals (Stacked).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum PiePosition {
    #[default]
    Even,
    Ratio,
    Stacked,
}

/// Graph Type › Sort for pie graphs: wedges in data order (None), largest first in each pie (All), or in the first
/// pie's largest-first order in every pie (First).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum PieSort {
    #[default]
    None,
    All,
    First,
}

macro_rules! ids {
    ($t:ty { $($v:ident => $id:literal),* }) => {
        impl $t {
            pub fn id(self) -> &'static str {
                match self { $(Self::$v => $id),* }
            }
            pub fn parse(s: &str) -> Option<Self> {
                [$(Self::$v),*].into_iter().find(|k| k.id().eq_ignore_ascii_case(s))
            }
            fn is_default(&self) -> bool {
                *self == Self::default()
            }
        }
    };
}
ids!(PiePosition { Even => "even", Ratio => "ratio", Stacked => "stacked" });
ids!(PieSort { None => "none", All => "all", First => "first" });

/// Object › Graph › Column › Column Type: how a column design fills a column or bar. Vertically Scaled stretches it
/// along the value axis to the column's length at the column's width; Uniformly Scaled scales it both ways to that
/// length, centered on the column; Repeating stacks copies that each stand for [`ColumnDesign::each`]; Sliding scales the
/// part above its guide line (in a bar, right of it) in proportion to the column's width and stretches the rest.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ColumnType {
    #[default]
    Vertical,
    Uniform,
    Repeating,
    Sliding,
}

/// Object › Graph › Column › For Fractions: a repeating design's last copy, for the part of a value less than one
/// design, is cut off (Chop) or scaled down along the value axis (Scale).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Fractions {
    #[default]
    Chop,
    Scale,
}

ids!(ColumnType { Vertical => "vertical", Uniform => "uniform", Repeating => "repeating", Sliding => "sliding" });
ids!(Fractions { Chop => "chop", Scale => "scale" });

/// Object › Graph › Column: the graph design a series' columns or bars are drawn with, and how it fills them.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct ColumnDesign {
    pub design: String,
    #[serde(skip_serializing_if = "ColumnType::is_default")]
    pub column_type: ColumnType,
    /// Repeating: the value one copy of the design stands for (Each Design Represents).
    pub each: f64,
    #[serde(skip_serializing_if = "Fractions::is_default")]
    pub fractions: Fractions,
}

impl ColumnDesign {
    /// Each Design Represents for a new column design.
    pub const EACH: f64 = 10.0;
}

impl Default for ColumnDesign {
    fn default() -> Self {
        Self { design: String::new(), column_type: ColumnType::Vertical, each: Self::EACH, fractions: Fractions::Chop }
    }
}

/// Graph Type › Value Axis: which side of the plot the value axis is drawn on.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ValueAxisSide {
    #[default]
    Left,
    Right,
    Both,
}

impl ValueAxisSide {
    pub fn id(self) -> &'static str {
        match self {
            ValueAxisSide::Left => "left",
            ValueAxisSide::Right => "right",
            ValueAxisSide::Both => "both",
        }
    }
    pub fn parse(s: &str) -> Option<Self> {
        [ValueAxisSide::Left, ValueAxisSide::Right, ValueAxisSide::Both].into_iter().find(|k| k.id().eq_ignore_ascii_case(s))
    }
    fn is_left(&self) -> bool {
        *self == ValueAxisSide::Left
    }
}

/// Graph Type › Tick Marks › Length: no tick marks, short ones outside the axis, or lines across the whole plot.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum TickLength {
    None,
    #[default]
    Short,
    Full,
}

impl TickLength {
    pub fn id(self) -> &'static str {
        match self {
            TickLength::None => "none",
            TickLength::Short => "short",
            TickLength::Full => "full",
        }
    }
    pub fn parse(s: &str) -> Option<Self> {
        [TickLength::None, TickLength::Short, TickLength::Full].into_iter().find(|k| k.id().eq_ignore_ascii_case(s))
    }
    fn is_short(&self) -> bool {
        *self == TickLength::Short
    }
    fn is_none(&self) -> bool {
        *self == TickLength::None
    }
}

/// The caps, joins, miter limit and dashes of a series' stroke ([`SeriesPaint::stroke_style`]).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct SeriesStrokeStyle {
    #[serde(skip_serializing_if = "crate::skip::is_default")]
    pub cap: LineCap,
    #[serde(skip_serializing_if = "crate::skip::is_default")]
    pub join: LineJoin,
    #[serde(skip_serializing_if = "is_default_miter_limit")]
    pub miter_limit: f64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub dash: Option<Dash>,
}

/// The miter limit of a new stroke.
const DEFAULT_MITER_LIMIT: f64 = 10.0;

fn is_default_miter_limit(limit: &f64) -> bool {
    *limit == DEFAULT_MITER_LIMIT
}

impl Default for SeriesStrokeStyle {
    fn default() -> Self {
        SeriesStrokeStyle { cap: LineCap::default(), join: LineJoin::default(), miter_limit: DEFAULT_MITER_LIMIT, dash: None }
    }
}

/// Most dash and gap lengths a series keeps. Every mark of the series gets a copy of them, so a file can't make the marks
/// allocate without bound.
const MAX_SERIES_DASHES: usize = 64;

/// Whether a series keeps `dash`: at most [`MAX_SERIES_DASHES`] lengths that draw ([`Dash::is_dashed`]) and a finite offset.
fn keeps_dash(dash: &Dash) -> bool {
    dash.pattern.len() <= MAX_SERIES_DASHES && dash.offset.is_finite() && dash.is_dashed()
}

/// `dash` when a series keeps it ([`keeps_dash`]).
fn series_dash(dash: Option<&Dash>) -> Option<Dash> {
    dash.filter(|d| keeps_dash(d)).cloned()
}

impl SeriesStrokeStyle {
    /// The style of `stroke`, or `None` for the default one. Dashes a series doesn't keep ([`keeps_dash`]) count as none.
    pub fn of(stroke: &StrokeLayer) -> Option<Self> {
        let style =
            SeriesStrokeStyle { cap: stroke.cap, join: stroke.join, miter_limit: stroke.miter_limit, dash: series_dash(stroke.dash.as_ref()) };
        (style != SeriesStrokeStyle::default()).then_some(style)
    }

    /// Give `stroke` this style. A miter limit read from a file is held to 1 or more, and one that is not finite is the
    /// default. Dashes a series doesn't keep ([`keeps_dash`]) are left out.
    pub fn apply(&self, stroke: &mut StrokeLayer) {
        (stroke.cap, stroke.join) = (self.cap, self.join);
        stroke.miter_limit = if self.miter_limit.is_finite() { self.miter_limit.max(1.0) } else { DEFAULT_MITER_LIMIT };
        stroke.dash = series_dash(self.dash.as_ref());
    }

    /// Whether a series can draw the line of `stroke` again: it is centered on its path, has no arrowheads, width
    /// profile, brush or gradient along or across it, and draws no dashes a series doesn't keep ([`keeps_dash`]). The
    /// stroke's overprint, opacity, blend mode and effects are not looked at.
    pub fn holds(stroke: &StrokeLayer) -> bool {
        stroke.align == StrokeAlign::Center
            && stroke.start_arrow.is_none()
            && stroke.end_arrow.is_none()
            && stroke.profile.is_none()
            && stroke.brush.is_none()
            && stroke.path_gradient().is_none()
            && stroke.dash.as_ref().is_none_or(|d| !d.is_dashed() || keeps_dash(d))
    }
}

/// The fill and stroke captured from one series' generated marks. An absent paint keeps whatever
/// the generator draws for that part (greyscale for a series fill, the part's own stroke otherwise).
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct SeriesPaint {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub fill: Option<vectorcraft_color::Paint>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub stroke: Option<vectorcraft_color::Paint>,
    /// Stroke weight in points, kept with [`Self::stroke`].
    #[serde(skip_serializing_if = "Option::is_none")]
    pub stroke_width: Option<f64>,
    /// Caps, joins, miter limit and dashes, kept with [`Self::stroke`]. Absent: butt caps, miter joins, a miter limit of
    /// 10 and no dashes. Graph labels and lines keep none here.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub stroke_style: Option<SeriesStrokeStyle>,
    /// Opacity (0..1) of the topmost fill of each path directly in the series group (graph designs keep their own),
    /// taken from the topmost fill row edited on one of them. Absent: fully opaque.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub fill_opacity: Option<f32>,
    /// Opacity (0..1) of the topmost stroke of each path directly in the series group, as [`Self::fill_opacity`].
    #[serde(skip_serializing_if = "Option::is_none")]
    pub stroke_opacity: Option<f32>,
    /// Blend mode of the topmost fill of each path directly in the series group, as [`Self::fill_opacity`]. Absent: Normal.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub fill_blend: Option<vectorcraft_color::BlendMode>,
    /// Blend mode of the topmost stroke of each path directly in the series group, as [`Self::fill_opacity`]. Absent:
    /// Normal.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub stroke_blend: Option<vectorcraft_color::BlendMode>,
    /// The topmost fill of each path directly in the series group overprints, as [`Self::fill_opacity`]. Absent: it knocks
    /// out.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub fill_overprint: bool,
    /// The topmost stroke of each path directly in the series group overprints, as [`Self::fill_opacity`]. Absent: it
    /// knocks out.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub stroke_overprint: bool,
    /// Object opacity (0..1) of each path directly in the series group, taken from the object opacity set on one of them.
    /// Absent: fully opaque.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub opacity: Option<f32>,
    /// Object blend mode of each path directly in the series group, as [`Self::opacity`]. Absent: Normal.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub blend: Option<vectorcraft_color::BlendMode>,
    /// Object opacity (0..1) of the series group itself, taken from the transparency set on the group. Absent: fully opaque.
    /// Graph labels keep none.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub group_opacity: Option<f32>,
    /// Object blend mode of the series group itself, as [`Self::group_opacity`]. Absent: Normal.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub group_blend: Option<vectorcraft_color::BlendMode>,
    /// Isolate Blending of the series group itself, as [`Self::group_opacity`]. Absent: off.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub group_isolate: bool,
    /// Knockout Group state of the series group itself, as [`Self::group_opacity`]. Absent: neutral.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub group_knockout: Option<crate::Knockout>,
    /// Knockout Shape of the series group itself, as [`Self::group_opacity`]. Absent: off.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub group_knockout_shape: bool,
    /// A gradient in [`Self::fill`] is placed relative to the unit box (0, 0)–(1, 1), and each mark takes it on its own
    /// geometric bounds. False: the gradient is in document coordinates, and every mark takes it unchanged.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub fill_unit_box: bool,
    /// A gradient in [`Self::stroke`] is placed relative to the unit box, as [`Self::fill_unit_box`], and each mark takes
    /// it on its stroke's box (the geometric bounds grown by half the weight).
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub stroke_unit_box: bool,
    /// The series is drawn with lines and had an empty stroke as columns, areas or wedges: a change of the graph's type
    /// back to those gives it the empty stroke again, unless [`Self::stroke`] is set by then.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub no_outline: bool,
    /// The series is drawn as columns, areas or wedges and its line had the empty stroke in [`Self::stroke`]: a change of
    /// the graph's type back to one with lines leaves the line empty.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub no_line: bool,
    /// The fill of the series' Filled Lines bands while [`Self::stroke`] is the stroke of its markers and legend swatch
    /// alone and [`Self::fill`] is absent. Absent: the bands take [`Self::fill`], else [`Self::stroke`]. Graph labels and
    /// lines keep none here.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub band_fill: Option<vectorcraft_color::Paint>,
    /// A gradient in [`Self::band_fill`] is placed relative to the unit box, as [`Self::fill_unit_box`].
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub band_unit_box: bool,
    /// Whether the outline of the series' Filled Lines bands overprints. Absent: the outline takes
    /// [`Self::stroke_overprint`], like the markers and legend swatch. Graph labels and lines keep none here.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub band_overprint: Option<bool>,
    /// The fold angle, in degrees from -180 to 180, of each path directly in the series group, taken from the angle set on
    /// one of them. Absent: each folds at its role's angle. Graph labels and lines keep none here.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub fold_angle: Option<f64>,
}

/// The object rows one kind of graph label keeps ([`LabelStyles::values_rows`]): the paint, weight, opacity, blend mode
/// and overprint of a label's topmost visible fill and stroke row (an absent paint: no row of that kind), the label's
/// object opacity and blend mode, and where the two rows paint relative to each other and to the characters.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct LabelRows {
    #[serde(flatten)]
    pub paint: SeriesPaint,
    /// How many of the kept rows paint below the characters, counted from the bottom. Absent: none.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub below: Option<u8>,
    /// The stroke row paints below the fill row.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub stroke_under: bool,
}

/// Graph data and options. `rows` are categories (one per row of the Graph Data window), each
/// holding one value per series; `series` are the legend labels (the first row of the window).
/// Scatter graphs read each series as (y, x) column pairs, like Illustrator.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct GraphSpec {
    /// Paint taken from the series' marks (Group Selection). One entry per series index; missing
    /// entries keep the generator's own fill and stroke.
    pub series_paints: Vec<SeriesPaint>,
    pub kind: GraphKind,
    /// Graph types chosen for single series (Combine different graph types), by series index; `None` and missing
    /// entries draw as [`Self::kind`].
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub series_kinds: Vec<Option<GraphKind>>,
    /// The plot rectangle (the area the graph tool dragged), document points.
    pub rect: Rect,
    pub series: Vec<String>,
    pub categories: Vec<String>,
    pub rows: Vec<Vec<f64>>,
    /// Blank cells as `[category, series]`: their `rows` entry is a 0 placeholder, so a file still reads (as zeros)
    /// in a version that doesn't know blanks. Cells past the end of a short row are blank too.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub blanks: Vec<[usize; 2]>,
    /// Column/bar width as a % of the available category width (90); past 100 the columns overlap.
    pub column_width: f64,
    /// Cluster width as a % (80); past 100 the clusters overlap.
    pub cluster_width: f64,
    /// Legend on the right (Graph Type options: Add Legend Across Top = false).
    pub legend: bool,
    /// Value axis: tick count override (0 = automatic), min/max override.
    pub ticks: usize,
    pub axis_min: Option<f64>,
    pub axis_max: Option<f64>,
    /// Graph Type › Value Axis side. Column, stacked column, line, area and scatter graphs (the bar graphs' value axis
    /// runs along the bottom and stays there).
    #[serde(skip_serializing_if = "ValueAxisSide::is_left")]
    pub value_axis: ValueAxisSide,
    /// Graph Type › Separate Scales: with the value axis on both sides, the series on the right axis
    /// ([`Self::right_series`]) get a scale of their own there.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub separate_scales: bool,
    /// Indexes of the series assigned to the right value axis.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub right_series: Vec<usize>,
    /// The right value axis' tick values, used with separate scales: tick count (0 = automatic) and min/max override.
    #[serde(skip_serializing_if = "is_zero")]
    pub right_ticks: usize,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub right_axis_min: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub right_axis_max: Option<f64>,
    /// The labels' character styles, kept from formatting them.
    #[serde(skip_serializing_if = "LabelStyles::is_default")]
    pub label_styles: LabelStyles,
    /// Graph Type › First Row in Front (each series' first category drawn over the next when columns overlap) and
    /// First Column in Front (the first series drawn over the others); Draw Filled Lines (lines as filled bands).
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub first_row_in_front: bool,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub first_column_in_front: bool,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub filled_lines: bool,
    /// Graph Type › Line Width: how wide Draw Filled Lines draws a line, in points. `None` draws
    /// [`DEFAULT_FILLED_LINE_WIDTH`]; see [`Self::filled_line_width`].
    #[serde(skip_serializing_if = "Option::is_none")]
    pub line_width: Option<f64>,
    /// Graph Type › Add Drop Shadow (behind columns, bars, lines and pie wedges) and Add Legend Across Top (the
    /// legend in rows above the plot instead of a column on its right).
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub drop_shadow: bool,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub legend_across_top: bool,
    /// Pie graphs: Legends in Wedges (the series labels inside their wedges instead of a legend beside the pies),
    /// Position and Sort.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub pie_legend_in_wedges: bool,
    #[serde(skip_serializing_if = "PiePosition::is_default")]
    pub pie_position: PiePosition,
    #[serde(skip_serializing_if = "PieSort::is_default")]
    pub pie_sort: PieSort,
    /// Object › Graph › Marker: the graph design each series' data points (and legend swatch) are drawn with, by
    /// series index, for line, scatter and radar series; `None` and missing entries draw the default square.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub series_markers: Vec<Option<String>>,
    /// Object › Graph › Column: the graph design each series' columns or bars (and legend swatch) are drawn with, by
    /// series index, for column, stacked column, bar and stacked bar series; `None` and missing entries draw plain
    /// columns.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub series_columns: Vec<Option<ColumnDesign>>,
    /// Graph Type › Tick Marks for the value axis (the left one, or the bottom one of bar graphs) and the right one:
    /// length, and tick marks per division (0 and 1 = one, at the labels).
    #[serde(skip_serializing_if = "TickLength::is_short")]
    pub tick_length: TickLength,
    #[serde(skip_serializing_if = "at_most_one")]
    pub tick_marks: usize,
    #[serde(skip_serializing_if = "TickLength::is_short")]
    pub right_tick_length: TickLength,
    #[serde(skip_serializing_if = "at_most_one")]
    pub right_tick_marks: usize,
    /// Tick Marks for the category axis (none by default), and Draw Tick Marks Between Labels.
    #[serde(skip_serializing_if = "TickLength::is_none")]
    pub category_tick_length: TickLength,
    #[serde(skip_serializing_if = "at_most_one")]
    pub category_tick_marks: usize,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub ticks_between_labels: bool,
    /// Graph Type › Add Labels: text before and after the value axes' numbers.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub prefix: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub suffix: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub right_prefix: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub right_suffix: String,
    /// Line, scatter and radar graphs: mark data points, connect them.
    pub mark_points: bool,
    pub connect_points: bool,
    /// Line graphs: run the lines from edge to edge of the plot; off (the default for new graphs), the points sit
    /// at the centres of their categories, like the columns of a column graph. Graphs saved before the option
    /// existed were drawn edge to edge and keep it.
    #[serde(default = "edge_to_edge_before_the_option")]
    pub edge_to_edge: bool,
    /// Bounds of the art when it was last generated (detects moves/scales of the graph group).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub placed: Option<Rect>,
    /// Bounds of the art other than type when it was last generated ([`graph_art_without_type`]). Moves and scales of the graph
    /// group are measured on these when present; graphs saved without them are measured on [`Self::placed`].
    #[serde(skip_serializing_if = "Option::is_none")]
    pub placed_art: Option<Rect>,
    /// The angle (counter-clockwise degrees) of the axes the graph's art is drawn along: 0 for a graph square to
    /// the page, and turned with the art when the graph is rotated ([`Node::transform`](crate::Node::transform)), but not
    /// by a change to its bounding box alone. [`Self::rect`], [`Self::placed`] and [`Self::placed_art`] are measured
    /// along these axes ([`Self::axes`]).
    #[serde(skip_serializing_if = "is_unset")]
    pub angle: f64,
    /// How far the graph's y axis slants along its x axis, per point down: 0 while the axes are perpendicular. A shear
    /// of the graph sets it, and so does an uneven scale along other axes than its own.
    #[serde(skip_serializing_if = "is_unset")]
    pub shear: f64,
}

fn is_unset(v: &f64) -> bool {
    *v == 0.0
}

fn at_most_one(n: &usize) -> bool {
    *n <= 1
}

fn is_zero(n: &usize) -> bool {
    *n == 0
}

/// Graph Type › Line Width: the width Draw Filled Lines draws a line at when the graph sets none, and the least and
/// greatest widths a graph takes, in points.
pub const DEFAULT_FILLED_LINE_WIDTH: f64 = 3.0;
pub const MIN_FILLED_LINE_WIDTH: f64 = 0.01;
pub const MAX_FILLED_LINE_WIDTH: f64 = 1000.0;

/// Most data points, rows times series, of a graph that Draw Filled Lines draws with bands.
const FILLED_LINE_BUDGET: usize = 20_000;

/// The weight of the black outline Draw Filled Lines draws around each band, in points.
pub const FILLED_LINE_OUTLINE_WIDTH: f64 = 0.25;

/// A [`GraphSpec::shear`] no greater than this is what rounding leaves of perpendicular axes, the rounding of
/// [`transformed_angle`](crate::orient::transformed_angle) included.
const EPS_SHEAR: f64 = 2e-8;

/// The weight of the line joining a series' data points when the series keeps no stroke of its own, in points.
pub const SERIES_LINE_WIDTH: f64 = 1.0;

/// A gray a graph draws with by default: `level` of red, green and blue, or in a CMYK document `ink` of black alone.
pub fn default_gray(level: f32, ink: f32, mode: ColorMode) -> Color {
    match mode {
        ColorMode::Rgb => Color::rgb(level, level, level),
        ColorMode::Cmyk => Color::cmyk(0.0, 0.0, 0.0, ink),
    }
}

/// The level and ink of each default series color ([`default_gray`]): black, then grays (graphs start in grayscale).
pub const SERIES_GRAYS: [(f32, f32); 8] = [(0.0, 1.0), (0.55, 0.45), (0.8, 0.2), (0.3, 0.7), (0.68, 0.32), (0.15, 0.85), (0.9, 0.1), (0.42, 0.58)];

/// The color of series `i` when it keeps no paint of its own, in a document of color mode `mode`: [`SERIES_GRAYS`] in
/// turn.
pub fn default_series_color(i: usize, mode: ColorMode) -> Color {
    let (level, ink) = SERIES_GRAYS[i % SERIES_GRAYS.len()];
    default_gray(level, ink, mode)
}

impl GraphSpec {
    /// The frame of the graph's own axes → the page: the slant of its y axis ([`Self::shear`]), then the turn of both
    /// axes about the page origin ([`Self::angle`]). The identity for a graph square to the page.
    pub fn axes(&self) -> Affine {
        let turn = if self.angle == 0.0 { Affine::IDENTITY } else { Affine::rotate(-self.angle.to_radians()) };
        if self.shear == 0.0 { turn } else { turn * Affine::new([1.0, 0.0, self.shear, 1.0, 0.0, 0.0]) }
    }

    /// Takes the graph's axes ([`Self::axes`]) to where `a`, a transform of its art, moves them. What is left of `a` in
    /// the new frame is a move and a scale along each axis. A transform that flattens the graph to a line leaves the
    /// slant as it is, whichever axis it collapses.
    pub fn transform_axes(&mut self, a: Affine) {
        let [xx, xy, yx, yy, _, _] = a.as_coeffs();
        if (xx, xy, yx, yy) == (1.0, 0.0, 0.0, 1.0) {
            return;
        }
        let [ax, ay, x, y, _, _] = self.axes().as_coeffs();
        let moved = |x: f64, y: f64| Vec2::new(xx * x + yx * y, xy * x + yy * y);
        let (along, down) = (moved(ax, ay), moved(x, y));
        self.angle = crate::orient::transformed_angle(self.angle, a);
        let (sin, cos) = (-self.angle.to_radians()).sin_cos();
        let (slide, drop) = (down.x * cos + down.y * sin, down.y * cos - down.x * sin);
        // An x axis no longer than this has no direction, and [`crate::orient::transformed_angle`] keeps the angle.
        // A transform with no area flattens the graph also where the rounded angle leaves the y axis a little beside it.
        if a.determinant() != 0.0 && along.hypot() > 1e-12 && drop.abs() > 1e-9 * down.hypot() {
            let shear = slide / drop;
            self.shear = if shear.abs() <= EPS_SHEAR { 0.0 } else { shear };
        }
    }

    /// The number of series drawn from the rows, bounded by the supported graph size.
    pub fn series_count(&self) -> usize {
        self.rows.iter().map(Vec::len).max().unwrap_or(0).clamp(1, MAX_GRAPH_SERIES)
    }

    /// The names of the designs that the series name for their markers and their columns.
    pub fn design_names(&self) -> impl Iterator<Item = &str> {
        let columns = self.series_columns.iter().flatten().map(|c| c.design.as_str());
        self.series_markers.iter().flatten().map(String::as_str).chain(columns)
    }

    /// Visit the name of each design that a series names for its markers or its columns, to change it. `None` gives
    /// the series its default marks.
    pub fn map_designs(&mut self, mut f: impl FnMut(&mut Option<String>)) {
        self.series_markers.iter_mut().filter(|marker| marker.is_some()).for_each(&mut f);
        for series in &mut self.series_columns {
            let Some(column) = series else { continue };
            let mut design = Some(std::mem::take(&mut column.design));
            f(&mut design);
            match design {
                Some(design) => column.design = design,
                None => *series = None,
            }
        }
    }

    /// How wide Draw Filled Lines draws a line, in points: [`Self::line_width`], else [`DEFAULT_FILLED_LINE_WIDTH`]. A
    /// width a file gives outside [`MIN_FILLED_LINE_WIDTH`] to [`MAX_FILLED_LINE_WIDTH`], or not finite, draws the
    /// default.
    pub fn filled_line_width(&self) -> f64 {
        self.line_width.filter(|w| (MIN_FILLED_LINE_WIDTH..=MAX_FILLED_LINE_WIDTH).contains(w)).unwrap_or(DEFAULT_FILLED_LINE_WIDTH)
    }

    /// Whether Draw Filled Lines is on and the table has no more than [`FILLED_LINE_BUDGET`] data points. The graph draws
    /// thin lines otherwise.
    pub fn draws_filled_lines(&self) -> bool {
        self.filled_lines && self.rows.len().saturating_mul(self.series_count()) <= FILLED_LINE_BUDGET
    }
}

/// Edge-to-Edge Lines for a graph saved before the option existed: on, as it was drawn then.
fn edge_to_edge_before_the_option() -> bool {
    true
}

/// The geometric bounds of a graph's art `children` leaving out their type: the plot, axes, tick marks and legend
/// swatches without the labels. None when there is nothing else. [`GraphSpec::placed_art`] keeps these.
pub fn graph_art_without_type(children: &[std::sync::Arc<crate::Node>]) -> Option<Rect> {
    children.iter().filter_map(|c| without_type(c).0).reduce(|a, b| a.union(b))
}

/// The geometric bounds of `n` leaving out the type in it, and whether its own geometric bounds depend on that type. A
/// group without such type gives its own bounds, and a clipping group whose clip does not depend on type gives the
/// bounds of its clip. Objects other than groups, layers and compound paths, blends, envelopes and repeats among them,
/// give their own bounds.
fn without_type(n: &crate::Node) -> (Option<Rect>, bool) {
    use crate::NodeKind::{Compound, Group, Layer, Text};
    if matches!(n.kind, Text(_)) {
        return (None, true);
    }
    let children: &[std::sync::Arc<crate::Node>] = match &n.kind {
        Group { clip: true, children } | Layer { clip: true, children, .. } => children,
        Group { .. } | Layer { .. } | Compound { .. } => n.editing_children(),
        _ => return (n.geometric_bounds(), false),
    };
    let mut bounds: Option<Rect> = None;
    let mut had_type = false;
    let mut clip_has_type = false;
    let clip = matches!(n.kind, Group { clip: true, .. } | Layer { clip: true, .. });
    let clip_at = if clip { crate::clipping_path_in(children) } else { None };
    let hidden_layer_member = |c: &crate::Node| !c.visible && matches!(n.kind, Layer { clip: false, .. });
    for (i, c) in children.iter().enumerate().filter(|(_, c)| !hidden_layer_member(c)) {
        let (b, t) = without_type(c);
        had_type |= t;
        clip_has_type |= Some(i) == clip_at && t;
        bounds = match (bounds, b) {
            (Some(a), Some(b)) => Some(a.union(b)),
            (a, b) => a.or(b),
        };
    }
    if had_type && (!clip || clip_has_type) { (bounds, true) } else { (n.geometric_bounds(), false) }
}

impl GraphSpec {
    /// The type series `s` is drawn as: its own type when it combines with the graph's, else the graph's.
    pub fn series_kind(&self, s: usize) -> GraphKind {
        self.series_kinds.get(s).copied().flatten().filter(|k| k.combines_with(self.kind)).unwrap_or(self.kind)
    }

    /// Does the graph pick the fill of its legend labels itself, white on a dark wedge and black on the others: a pie
    /// with Legends in Wedges whose legend labels keep no fill of their own ([`LabelStyles::legend_fill_is_own`])? Only
    /// then is a black legend fill it keeps the default, which edits that map the kept paints leave as it is; other
    /// graphs draw the kept fill as it is.
    pub fn picks_legend_fill(&self) -> bool {
        self.kind == GraphKind::Pie && self.legend && self.pie_legend_in_wedges && !self.label_styles.legend_fill_is_own()
    }

    /// Whether `other` has the same series labels, category labels and cells, whichever way each stores its blank cells.
    pub fn has_same_data(&self, other: &Self) -> bool {
        self.series == other.series
            && self.categories == other.categories
            && ((self.rows == other.rows && self.blanks == other.blanks) || self.cells() == other.cells())
    }

    /// The data with blank cells as `None`, every row as long as the longest (at most [`MAX_GRAPH_CATEGORIES`] rows
    /// of [`MAX_GRAPH_SERIES`] cells).
    pub fn cells(&self) -> Vec<Vec<Option<f64>>> {
        let width = self.rows.iter().map(Vec::len).max().unwrap_or(0).min(MAX_GRAPH_SERIES);
        let blank: HashSet<[usize; 2]> = self.blanks.iter().copied().collect();
        self.rows
            .iter()
            .take(MAX_GRAPH_CATEGORIES)
            .enumerate()
            .map(|(c, r)| (0..width).map(|s| r.get(s).copied().filter(|_| !blank.contains(&[c, s]))).collect())
            .collect()
    }

    /// Store `cells`, a blank (`None`) as a 0 placeholder listed in `blanks`.
    pub fn set_cells(&mut self, cells: Vec<Vec<Option<f64>>>) {
        self.blanks =
            cells.iter().enumerate().flat_map(|(c, r)| r.iter().enumerate().filter(|(_, v)| v.is_none()).map(move |(s, _)| [c, s])).collect();
        self.rows = cells.into_iter().map(|r| r.into_iter().map(|v| v.unwrap_or(0.0)).collect()).collect();
    }

    /// CSV of this graph's data (header row with series names, then category + values), as Graph
    /// Data and `graph.setData` use. Always writes a header so a blank first category isn't
    /// misread as one.
    pub fn to_csv(&self) -> String {
        let cells = self.cells();
        let mut out = String::new();
        for line in csv_lines(&self.series, &self.categories, &cells) {
            out.push_str(&line);
            out.push('\n');
        }
        out
    }
}

/// The lines of the CSV that [`GraphSpec::to_csv`] writes for `series`, `categories` and `cells`, without their line
/// breaks. Each row is as long as the longest one.
fn csv_lines(series: &[String], categories: &[String], cells: &[Vec<Option<f64>>]) -> impl Iterator<Item = String> {
    // Quote a label holding a separator, quote or line break (inner quotes doubled), or one with
    // surrounding spaces; `always` also quotes blank and numeric labels so they stay labels.
    let field = |c: &str, always: bool| {
        let special = c.contains([',', '\t', '"', '\n', '\r']) || c != c.trim();
        if special || (always && (c.trim().is_empty() || c.trim().parse::<f64>().is_ok())) {
            format!("\"{}\"", c.replace('"', "\"\""))
        } else {
            c.to_string()
        }
    };
    let width = cells.iter().map(Vec::len).max().unwrap_or(0);
    let names = (0..width.max(series.len())).map(|s| field(series.get(s).map(String::as_str).unwrap_or_default(), false));
    let header = format!(",{}", names.collect::<Vec<_>>().join(","));
    let labelled = !categories.is_empty();
    let rows = cells.iter().enumerate().map(move |(i, r)| {
        let value = |s: usize| r.get(s).copied().flatten().map(|v| v.to_string()).unwrap_or_default();
        let line = (0..width).map(value).collect::<Vec<_>>().join(",");
        if labelled {
            format!("{},{line}", field(categories.get(i).map(String::as_str).unwrap_or_default(), true))
        } else if line.is_empty() {
            // A lone blank value would be an empty line, which readers skip; a quoted empty field keeps the row.
            "\"\"".to_string()
        } else {
            line
        }
    });
    std::iter::once(header).chain(rows)
}

/// One CSV cell: its text, and whether it was in straight quotes (a quoted number is a label, not a value).
struct CsvCell {
    text: String,
    quoted: bool,
}

impl CsvCell {
    /// A cell wholly in quotes keeps its inner text (`""` = `"`), others are trimmed.
    fn read(c: &str) -> Self {
        let c = c.trim();
        match c.strip_prefix('"').and_then(|c| c.strip_suffix('"')) {
            Some(inner) => Self { text: inner.replace("\"\"", "\""), quoted: true },
            None => Self { text: c.trim_matches('"').to_string(), quoted: false },
        }
    }

    fn number(&self) -> Option<f64> {
        if self.quoted { None } else { self.text.parse::<f64>().ok().filter(|v| v.is_finite()) }
    }
}

/// Split `s` at each `sep` outside straight quotes (a `""` inside quotes toggles twice, so stays inside).
fn split_unquoted(s: &str, sep: char) -> Vec<&str> {
    let mut parts = vec![];
    let mut quoted = false;
    let mut start = 0;
    for (i, ch) in s.char_indices() {
        if ch == '"' {
            quoted = !quoted;
        } else if ch == sep && !quoted {
            parts.push(s.get(start..i).unwrap_or_default());
            start = i + ch.len_utf8();
        }
    }
    parts.push(s.get(start..).unwrap_or_default());
    parts
}

/// The series, categories and rows of graph data given as CSV or tab-separated text, as Graph Data and
/// `graph.setData` read it ([`GraphSpec::to_csv`] writes it): a blank cell is `None`, and without labels there are no
/// series or no categories.
pub fn parse_csv(csv: &str) -> (Vec<String>, Vec<String>, Vec<Vec<Option<f64>>>) {
    let csv = csv.strip_prefix('\u{feff}').unwrap_or(csv);
    // Records end at line breaks outside quotes; a record is tab-separated if it has a tab outside quotes.
    let rows: Vec<Vec<CsvCell>> = split_unquoted(csv, '\n')
        .into_iter()
        .map(|l| l.trim_end_matches('\r'))
        .filter(|l| !l.trim().is_empty())
        .map(|l| {
            // A lone `""` line is a single blank value (`to_csv` writes it so the row isn't dropped as empty).
            if l.trim() == "\"\"" {
                return vec![CsvCell { text: String::new(), quoted: false }];
            }
            let tabs = split_unquoted(l, '\t');
            let parts = if tabs.len() > 1 { tabs } else { split_unquoted(l, ',') };
            parts.into_iter().map(CsvCell::read).collect()
        })
        .collect();
    let Some(first) = rows.first() else { return (vec![], vec![], vec![]) };
    // A label is quoted or doesn't read as a number; an empty unquoted cell is a blank value.
    let label = |c: &CsvCell| c.quoted || (c.number().is_none() && !c.text.is_empty());
    // A header row has an empty first cell or a label after it, or is a label followed only by empty cells (`Year,,`).
    // All-empty series names mean no legend.
    let empty = |c: &CsvCell| c.text.is_empty() && !c.quoted;
    let header = first.first().is_some_and(empty)
        || first.iter().skip(1).any(label)
        || (first.len() > 1 && first.first().is_some_and(label) && first.iter().skip(1).all(empty));
    let mut series: Vec<String> = if header { first.iter().skip(1).map(|c| c.text.clone()).collect() } else { vec![] };
    if series.iter().all(String::is_empty) {
        series.clear();
    }
    let data = rows.get(usize::from(header)..).unwrap_or_default();
    // The first column holds the category labels if any row starts with one; then it does for every row, so a
    // row with an empty label doesn't shift its values one place left.
    let labelled = data.iter().any(|r| r.first().is_some_and(label));
    let mut categories = vec![];
    let mut values = vec![];
    for r in data {
        if labelled {
            categories.push(r.first().map(|c| c.text.clone()).unwrap_or_default());
        }
        values.push(r.iter().skip(labelled as usize).map(CsvCell::number).collect());
    }
    (series, categories, values)
}

/// Take off what a graph doesn't keep of the data it is given: the blank series names at the end, and the rows with
/// neither a number nor a category.
pub fn drop_blank_data(series: &mut Vec<String>, categories: &mut Vec<String>, rows: &mut Vec<Vec<Option<f64>>>) {
    while series.last().is_some_and(String::is_empty) {
        series.pop();
    }
    let keep: Vec<bool> =
        rows.iter().enumerate().map(|(i, r)| r.iter().any(Option::is_some) || categories.get(i).is_some_and(|l| !l.is_empty())).collect();
    let mut kept = keep.iter();
    rows.retain(|_| kept.next().copied().unwrap_or(false));
    let mut kept = keep.iter();
    categories.retain(|_| kept.next().copied().unwrap_or(false));
}

/// Whether a graph given the data `csv` holds `held`, a graph's data as [`GraphSpec::to_csv`] writes it. A graph keeps
/// neither blank data ([`drop_blank_data`]) nor cells past [`MAX_GRAPH_CATEGORIES`] rows and [`MAX_GRAPH_SERIES`]
/// series. The lines are compared up to the first one that differs.
pub(crate) fn csv_gives(csv: &str, held: &str) -> bool {
    let (mut series, mut categories, mut rows) = parse_csv(csv);
    rows.truncate(MAX_GRAPH_CATEGORIES);
    rows.iter_mut().for_each(|r| r.truncate(MAX_GRAPH_SERIES));
    drop_blank_data(&mut series, &mut categories, &mut rows);
    csv_lines(&series, &categories, &rows).try_fold(held, |rest, line| rest.strip_prefix(line.as_str())?.strip_prefix('\n')) == Some("")
}

/// The data set value of a graph variable that holds `series`, `categories` and `rows`: their CSV as
/// [`GraphSpec::to_csv`] writes it, which is also how the value of a captured graph is written. `None` for more than
/// [`MAX_GRAPH_CATEGORIES`] rows or [`MAX_GRAPH_SERIES`] series (what a graph holds), and for CSV longer than
/// [`MAX_GRAPH_CSV`] bytes.
pub fn value_csv(series: Vec<String>, categories: Vec<String>, rows: Vec<Vec<Option<f64>>>) -> Option<String> {
    let width = rows.iter().map(Vec::len).max().unwrap_or(0);
    // Every row is as long as the longest, with a separator or a line break after each cell.
    if rows.len() > MAX_GRAPH_CATEGORIES || width.max(series.len()) > MAX_GRAPH_SERIES || rows.len() * width > MAX_GRAPH_CSV {
        return None;
    }
    // A number of a few characters can be hundreds of digits long.
    let mut room = MAX_GRAPH_CSV;
    for v in rows.iter().flatten().flatten() {
        room = room.checked_sub(v.to_string().len())?;
    }
    let mut graph = GraphSpec { series, categories, ..GraphSpec::default() };
    graph.set_cells(rows);
    let csv = graph.to_csv();
    (csv.len() <= MAX_GRAPH_CSV).then_some(csv)
}

impl Default for GraphSpec {
    fn default() -> Self {
        Self {
            series_paints: vec![],
            kind: GraphKind::Column,
            series_kinds: vec![],
            rect: Rect::new(0.0, 0.0, 200.0, 150.0),
            series: vec![],
            categories: vec![],
            rows: vec![vec![1.0]],
            blanks: vec![],
            column_width: 90.0,
            cluster_width: 80.0,
            legend: true,
            ticks: 0,
            axis_min: None,
            axis_max: None,
            value_axis: ValueAxisSide::Left,
            separate_scales: false,
            right_series: vec![],
            right_ticks: 0,
            right_axis_min: None,
            right_axis_max: None,
            series_markers: vec![],
            series_columns: vec![],
            label_styles: LabelStyles::default(),
            first_row_in_front: false,
            first_column_in_front: false,
            filled_lines: false,
            line_width: None,
            drop_shadow: false,
            legend_across_top: false,
            pie_legend_in_wedges: false,
            pie_position: PiePosition::Even,
            pie_sort: PieSort::None,
            tick_length: TickLength::Short,
            tick_marks: 1,
            right_tick_length: TickLength::Short,
            right_tick_marks: 1,
            category_tick_length: TickLength::None,
            category_tick_marks: 1,
            ticks_between_labels: false,
            prefix: String::new(),
            suffix: String::new(),
            right_prefix: String::new(),
            right_suffix: String::new(),
            mark_points: true,
            connect_points: true,
            edge_to_edge: false,
            placed: None,
            placed_art: None,
            angle: 0.0,
            shear: 0.0,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn graph_data_compares_blank_cells_and_labels() {
        let short = GraphSpec { rows: vec![vec![1.0], vec![2.0, 3.0]], ..GraphSpec::default() };
        let mut marked = short.clone();
        marked.set_cells(vec![vec![Some(1.0), None], vec![Some(2.0), Some(3.0)]]);
        assert!(short.has_same_data(&marked), "a short row and a marked blank have the same cells");
        marked.categories.push("Q3".into());
        assert!(!short.has_same_data(&marked), "a category label changes the data");
        marked.categories.clear();
        marked.blanks.clear();
        assert!(!short.has_same_data(&marked), "a zero differs from a blank");
    }

    fn linear(a: Affine) -> [f64; 4] {
        let [xx, xy, yx, yy, _, _] = a.as_coeffs();
        [xx, xy, yx, yy]
    }

    /// After a transform of a graph, all that is left of it in the frame of the graph's new axes is a scale along each
    /// of them, whatever turn and slant the graph had before.
    #[test]
    fn a_graphs_axes_take_the_turn_and_slant_of_a_transform() {
        let uneven = Affine::scale_non_uniform(1.5, 1.0);
        let down = Affine::new([1.0, 0.4, 0.0, 1.0, 0.0, 0.0]);
        let mirror = Affine::scale_non_uniform(-1.0, 1.0);
        let mut g = GraphSpec::default();
        for (step, a) in
            [("a turn", Affine::rotate(-0.5)), ("an uneven scale", uneven), ("a shear", down), ("a mirror", mirror), ("a turn", Affine::rotate(2.0))]
        {
            let before = g.axes();
            g.transform_axes(a);
            let [_, across, along, _] = linear(g.axes().inverse() * a * before);
            assert!(across.abs() < 1e-7 && along.abs() < 1e-7, "{step} leaves {across} and {along} off the axes {g:?}");
        }
        assert!(g.shear.abs() > 0.1, "{g:?}");
    }

    /// Turns, moves and scales along the graph's own axes leave them perpendicular with no rounding kept, a shear and
    /// its inverse leave no slant, and a transform that flattens the graph keeps the slant it has.
    #[test]
    fn a_graphs_axes_slant_only_under_a_shear() {
        let turn = Affine::rotate(-0.3);
        let slant = Affine::new([1.0, 0.0, -0.7, 1.0, 5.0, 5.0]);
        let mut g = GraphSpec::default();
        for a in [turn, Affine::translate((40.0, 7.0)), Affine::scale(3.0), turn * Affine::scale_non_uniform(2.0, 0.3) * turn.inverse()] {
            g.transform_axes(a);
            assert_eq!(g.shear, 0.0, "{a:?}");
        }
        g.transform_axes(slant);
        let slanted = g.shear;
        assert!(slanted.abs() > 0.1, "{g:?}");
        g.transform_axes(Affine::scale(0.0));
        assert_eq!(g.shear, slanted, "flattened to a point");
        // The x axis collapses to a point while the y axis stays as long and points another way.
        let mut square = GraphSpec::default();
        square.transform_axes(Affine::new([0.0, 0.0, 1.0, 1.0, 0.0, 0.0]));
        assert_eq!((square.angle, square.shear), (0.0, 0.0), "flattened to a line across the axes");
        // Both axes land on one line, which is too close to the x axis for the angle to turn to it.
        square.transform_axes(Affine::new([1.0, 1e-8, 1.0, 1e-8, 0.0, 0.0]));
        assert_eq!(square.shear, 0.0, "flattened to a line along the x axis");
        g.transform_axes(slant.inverse());
        assert_eq!(g.shear, 0.0);
        assert!((g.angle - 0.3_f64.to_degrees()).abs() < 1e-6, "{g:?}");
    }
}
