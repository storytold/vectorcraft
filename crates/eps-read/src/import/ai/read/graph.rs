//! A graph's records (version 7 specification §17 and appendix A) and the live graph they give.
//!
//! A graph is `%_Gs`, its functional records on `%_` lines (`Gb`, `Gy`, `Gd`, any `Gj`, three
//! `Ga` … `GA` axes, any `Gw`, `Gz`, `Gc` cells and `GC`), any `version Gt` … `GT` customizations, its
//! drawn art in one group (objects followed by `%_… Go`), then `%_GS`. The drawn art is always
//! read as it is. The group also keeps the graph's data and settings ([`GraphSpec`]) when every
//! record has the shape and values appendix A gives and the model holds each setting, the table
//! has data, the art draws the plot's bottom edge, or the line at the zero of its value scale ([`Plot`]),
//! and the edges of its value axes ([`axis_edges`]) and no line on a side without one
//! ([`edges_without_axis`]; a pie graph's art draws the wedges of its pies in the plot instead), and each
//! series' group is tagged, is one of the graph's own groups and paints its paths with one fill and
//! one stroke, which the graph keeps as the series' paint, with the stroke's weight, caps, joins, miter
//! limit and dashes and the overprint of both. A line or scatter graph's series may instead have
//! the line the graph draws by default beside marks without a stroke. A series drawn as the graph draws it
//! by default has the paint the customizations give it, when they do ([`paints`]).
//!
//! The customizations the model holds, each applied by `Gx` and `GX`, are:
//! - Column and mark designs set for a series or for all of them (`Gl`, `GD`, `Ge`). A design is named
//!   after a pattern definition of the setup (§3.4), whose art and tile become a graph design of the
//!   document; a series drawn with one has a group for each copy of it.
//! - The graph style of a series or of all of them (`Gy`): a type that combines with the graph's, and the
//!   axis the series is measured against ([`Records::series_styles`]).
//! - The paint style (`1 Gp`) of a series, its marks or its legend's, which the drawn art has or, for a
//!   series drawn by default, the customization of all of it or of its marks gives, and that of axis lines
//!   and tick marks, when the art draws all of them with one stroke ([`axis_stroke`]). The paint and type
//!   operators that give it go on `%_` lines too.
//! - The paint style and the character style (`10 Gp`) of value labels, category labels and legends, when
//!   the art draws all labels of the kind in one style ([`drawn_styles`]).
//!
//! Any other graph stays plain art, with a note.

mod paints;

use std::collections::{BTreeMap, HashMap, HashSet};
use std::sync::Arc;

use vectorcraft_color::swatch::Swatch;
use vectorcraft_doc::swatches::walk_with_masks;
use vectorcraft_doc::{
    Appearance, ColorMode, ColumnDesign, ColumnType, DEFAULT_FILLED_LINE_WIDTH, Document, Fractions, GraphDesign, GraphKind, GraphSpec,
    MAX_GRAPH_CATEGORIES, MAX_GRAPH_SERIES, MIN_FILLED_LINE_WIDTH, PatternDef, SeriesPaint, SeriesStrokeStyle, TickLength, ValueAxisSide,
    default_series_color,
};

use self::paints::{FileInks, PaintStyle, SeriesStyles};
use super::directives::holds_text_slot;
use super::legacy_object::only_kept;
use super::ops::FilePatterns;
use super::types::{APPEARANCE_LEFT_OUT, GRAPH_OPS, GRAPH_PATTERN_UNREAD, GRAPH_PLAIN, GRAPH_UNENDED, Kind, STYLES_PAST_LIMIT};
use super::{Affine, AppearanceItem, BlendMode, Global, Node, NodeId, NodeKind, Paint, Reader, Rect, V, obj};
use crate::ai_graph::{
    BandForm, CATEGORIES, DrawnPaint, Edges, LEGEND, Line, MAX_CUSTOMIZATIONS, NEAR_DEFAULT, Overprints, PerKind, Plot, SeriesForm, SeriesInks,
    SeriesMarks, SeriesStroke, UNCLIPPED, VALUES, axis_edges, axis_rows, axis_stroke, cmyk_default, columns_per_series, copies_in_own_paint,
    default_series_fill, design_of, drawn_styles, draws_any, draws_design, draws_lines, edges_drawn, edges_without_axis, framed_by, keep_band_fill,
    masked, members, pie_layout, place_as_kept, stroke_shows,
};
use crate::ai_ops::in_mode;

/// What the note of a graph without its design starts with ([`Reader::design_room`]).
pub(super) const DRAWN: &str = "a graph keeps its drawn art because";

/// Most cells of a graph's table, its label row and column included.
const MAX_CELLS: usize = 2_600_000;

/// Longest cell string (appendix A, `Gc`).
const MAX_CELL_TEXT: usize = 255;

/// Most characters of an axis label's text before or after its numbers (appendix A, `Ga`, `GA`).
const MAX_AFFIX: usize = 9;

/// Most tick marks per division a graph draws.
const MAX_TICK_MARKS: usize = 20;

/// Most divisions of a value axis with set values.
const MAX_DIVISIONS: f64 = 100.0;

/// How far an axis line may be from the plot's edge, in points.
const EDGE: f64 = 0.01;

/// The axes in the order the records give them: bottom, left, right.
const AXES: [i64; 3] = [1, 2, 4];

/// The `Go` targets appendix A lists.
const TARGETS: [i64; 11] = [1, 2, 4, 5, 6, 8, 9, 10, 15, 20, 22];

/// The version of a graph's customizations (appendix A, `Gt`).
const CUSTOM_VERSION: i64 = 2;

/// `Gx`'s customizations: one of the parts of the drawn art that `Gp` names, a series' graph style, its
/// column design and its mark design.
const PART: usize = 0;
const GRAPH_STYLE: usize = 1;
const COLUMN_DESIGN: usize = 2;
const MARK_DESIGN: usize = 3;

/// `Gp`'s paint style and character style.
const PAINT_STYLE: usize = 1;
const CHARACTER_STYLE: usize = 10;

/// The operators of a paint style and of a text style (the specification's syntax summary, `<paint style>`
/// and `<text style>`, with the global process and Registration colors later versions add), which
/// customizations use on `%_` lines for the paint and type of a part of the graph.
const STYLE_OPS: &[&str] = &[
    "g", "G", "k", "K", "x", "X", "Xa", "XA", "Xx", "XX", "Xk", "XK", "Xs", "XS", "p", "P", "O", "R", "d", "D", "i", "j", "J", "M", "w", "Tr", "Tf",
    "Ts", "Tz", "Tt", "TA", "TC", "TW", "Ti", "Ta", "Tq", "Tl", "TV", "Tv", "Ty", "TY", "TG", "Tg", "Xu",
];

/// `Go`'s target for one series, including its legend.
const SERIES: i64 = 2;

/// A graph being read (`%_Gs` … `%_GS`).
#[derive(Debug)]
pub(super) struct Graph {
    /// Between `Gt` and `GT`, where the graph's settings may use paint and type operators on `%_`
    /// lines too.
    pub(super) settings: bool,
    /// How many frames were open at its `Gs`: a layer that ends with fewer ends the graph.
    pub(super) frames: usize,
    /// How many objects the innermost frame held at `Gs`: the drawn art is the one after them.
    siblings: usize,
    /// The records read so far, while they can still give a live graph.
    live: Option<Box<Records>>,
}

/// Where the records are, in the order appendix A gives.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
enum Stage {
    #[default]
    Bounds,
    Style,
    Dialog,
    /// Before the `Ga` of axis `n`.
    Axis(usize),
    /// Before the `GA` of axis `n`.
    AxisEnd(usize),
    Widths,
    Cells,
    /// After `GC`: customizations, then the drawn art.
    Done,
    /// Between `Gt` and `GT`.
    Custom,
}

/// One axis: `whichAxis beforeString Ga` and `useManualValues tickMarkType minimumValue maximumValue
/// betweenValue smallTicksPerValue drawMarksBetweenLabels afterString GA`.
#[derive(Debug, Default)]
struct Axis {
    before: Vec<u8>,
    manual: bool,
    tick: TickLength,
    min: f64,
    max: f64,
    between: f64,
    small: usize,
    between_labels: bool,
    after: Vec<u8>,
}

/// A cell of the table (`Gc`).
#[derive(Debug)]
enum Cell {
    Num(f64),
    Text(Vec<u8>),
}

/// The records of a graph read so far.
#[derive(Debug, Default)]
struct Records {
    stage: Stage,
    spec: GraphSpec,
    /// `Gd`'s `useBothAxis`: with every series on one axis, the other axis shows that one's values too.
    copies_axis: bool,
    axes: [Axis; 3],
    /// `Gw`: the first column and how many widths.
    widths: Vec<(usize, usize)>,
    /// `Gz`: rows, columns, first data row and first data column.
    size: Option<[usize; 4]>,
    cells: Vec<Cell>,
    /// The groups `Go` tags as one series, the column each names, and whether the axis it names, if any, is the right one.
    series: Vec<(NodeId, usize, Option<bool>)>,
    /// The customizations' parameters.
    custom: Custom,
    /// The graph's style (`Gy` before the table), and those the customizations set for its series.
    style: Option<Style>,
    styles: PerSeries<Style>,
    /// The series the customizations paint.
    painted: PerSeries<()>,
    /// The series with paint customizations outside the whole series or all its marks.
    other_paint: PerSeries<()>,
    /// Whether the customizations paint the axis lines.
    axes_painted: bool,
    /// The paint styles the customizations give whole series and their marks.
    paints: SeriesStyles,
    /// The labels the customizations style.
    labels: StyledLabels,
    /// The column design and the mark design the customizations set for each series.
    columns: Vec<Option<Column>>,
    markers: Vec<Option<Arc<[u8]>>>,
}

/// The labels of a graph that its customizations give a paint style or a character style.
#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct StyledLabels {
    kinds: PerKind<bool>,
    /// Those of the bottom axis: value labels in a scatter graph, else category labels.
    bottom: bool,
    /// The legend has a paint style.
    legend_painted: bool,
}

impl StyledLabels {
    /// Take the paint style (`painted`) or character style of the labels that `Gx`'s target `target` names
    /// on axis `axis`, for a legend only when the table has the column `column` tells (`true`): the labels of
    /// an axis or one of them (13, 14), all legends or one (15, 16), all category labels or one (20, 21).
    /// `None` for another target or axis.
    fn take(&mut self, target: usize, axis: i64, column: bool, painted: bool) -> Option<()> {
        let kind = match (target, axis) {
            (13 | 14, 1) => {
                self.bottom = true;
                return Some(());
            }
            (13 | 14, 2 | 4) => VALUES,
            (20 | 21, _) => CATEGORIES,
            (15, _) => LEGEND,
            (16, _) if column => LEGEND,
            _ => return None,
        };
        *self.kinds.get_mut(kind)? = true;
        self.legend_painted |= kind == LEGEND && painted;
        Some(())
    }

    /// Give `spec` the styles its labels of these kinds have in its drawn art `art`, outside the groups of
    /// its series, which `series` picks ([`drawn_styles`]). `false` when the art doesn't show them.
    fn keep(self, art: &Node, spec: &mut GraphSpec, series: &dyn Fn(&Node) -> bool) -> bool {
        let mut kinds = self.kinds;
        if let Some(kind) = kinds.get_mut(if spec.kind == GraphKind::Scatter { VALUES } else { CATEGORIES }) {
            *kind |= self.bottom;
        }
        let Some([values, categories, legend]) = drawn_styles(art, spec, kinds, series) else { return false };
        let in_wedges = spec.kind == GraphKind::Pie && spec.pie_legend_in_wedges;
        let styles = &mut spec.label_styles;
        (styles.values, styles.categories, styles.legend) = (values, categories, legend);
        // Without the mark, a graph draws a black legend white on its dark wedges.
        styles.legend_fill_set = styles.legend.is_some() && (self.legend_painted || in_wedges || styles.legend_fill_is_own());
        true
    }

    fn any(self) -> bool {
        self.bottom || self.kinds != [false; 3]
    }
}

/// The graphs whose labels get their styles once the document has its type ([`settle_label_styles`]).
#[derive(Debug, Default)]
pub(crate) struct GraphLabels {
    /// Each graph's group and the labels its customizations style.
    pub(super) styled: Vec<(NodeId, StyledLabels)>,
    /// The patterns only graphs use, which the document has as graph designs, each with its design's name.
    pub(super) patterns: Vec<(String, PatternDef)>,
}

/// Give each graph of `doc` that `labels` names the styles its labels have, once the document has its type.
/// A graph whose labels don't show them becomes the plain group it draws as, with a note in `notes`, and the
/// designs only such graphs used are patterns with swatches again.
pub(crate) fn settle_label_styles(doc: &mut Document, labels: GraphLabels, notes: &mut Vec<String>) {
    let GraphLabels { styled, patterns } = labels;
    let designs = |g: &GraphSpec| -> Vec<String> {
        let columns = g.series_columns.iter().flatten().map(|c| &c.design);
        columns.chain(g.series_markers.iter().flatten()).cloned().collect()
    };
    let mut plain = false;
    let mut unused: HashSet<String> = HashSet::new();
    let at = doc.index_paths(styled.iter().map(|(id, _)| *id));
    for (id, labels) in styled {
        let Some(path) = at.get(&id) else { continue };
        let Some(n) = doc.node_at(path) else { continue };
        let Some(mut spec) = n.extras().graph.clone() else { continue };
        let live = labels.keep(n, &mut spec, &|c| c.extras().series_index.is_some());
        let Some(n) = doc.node_mut_at(path) else { continue };
        if live {
            n.extras_mut().graph = Some(spec);
        } else {
            *n = GraphDesign::plain_art(n);
            unused.extend(designs(&spec));
            plain = true;
        }
    }
    if plain && !notes.iter().any(|n| n == GRAPH_PLAIN) {
        notes.push(GRAPH_PLAIN.to_string());
    }
    if unused.is_empty() {
        return;
    }
    for layer in &doc.layers {
        walk_with_masks(layer, &mut |n| {
            for name in n.extras().graph.as_deref().map(designs).into_iter().flatten() {
                unused.remove(&name);
            }
        });
    }
    doc.graph_designs.retain(|d| !unused.contains(&d.name));
    let mut free = doc.free_swatch_names();
    let mut taken: HashSet<String> = doc.patterns.iter().map(|p| p.name.clone()).collect();
    for (_, mut pattern) in patterns.into_iter().filter(|(design, _)| unused.contains(design)) {
        // Page art may have brought another pattern of the name.
        if taken.contains(&pattern.name)
            && let Some(name) = (2..).map(|i| format!("{} {i}", pattern.name)).find(|name| !taken.contains(name))
        {
            pattern.name = name;
        }
        taken.insert(pattern.name.clone());
        let name = free.take(&pattern.name);
        let paint = Paint::Pattern { pattern: pattern.name.clone(), xf: Affine::IDENTITY };
        doc.swatches.push(Swatch { name, paint, global: false, spot: false });
        doc.patterns.push(pattern);
    }
}

/// The parameters of a graph's customizations (`Gt` … `GT`): each keeps the value set last until
/// another one is given, and `GX` applies a customization with the values they have then.
#[derive(Debug, Default)]
struct Custom {
    /// `Gx`: what is customized, and how.
    target: usize,
    customization: usize,
    /// `Gl`: the column, 0 the first one with values.
    column: usize,
    /// `GD`.
    design: Option<Design>,
    /// `Ge`: the value one copy of a repeating design stands for.
    each: f64,
    /// `Gy`: a series' graph style.
    style: Option<Style>,
    /// `Gp`: the part customized, and `G+`: whether it adds to the customization the part had.
    part: usize,
    adds: bool,
    /// `Gi`: the axis.
    axis: i64,
    /// `Gf` and the paint operators.
    paint: PaintStyle,
    /// A parameter was given since the last `GX`.
    open: bool,
    /// How many `GX` there were.
    applied: usize,
}

/// `designName designType repeatPartialType rotateLegend GD`.
#[derive(Debug)]
struct Design {
    name: Arc<[u8]>,
    /// 6 vertically scaled, 7 uniformly scaled, 8 repeating, 9 sliding.
    kind: usize,
    /// For repeating designs, 16 chops the last copy off and 17 scales it.
    partial: usize,
    /// Its legend swatch is turned.
    turned: bool,
}

/// A series' column design, named as in the file.
#[derive(Clone, Debug)]
struct Column {
    design: Arc<[u8]>,
    column_type: ColumnType,
    each: f64,
    fractions: Fractions,
}

/// What customizations set for the series of a graph: a value for all of them, and one of its own for
/// some, whichever was set last.
#[derive(Debug)]
struct PerSeries<T> {
    all: Option<T>,
    own: BTreeMap<usize, T>,
}

impl<T> Default for PerSeries<T> {
    fn default() -> Self {
        PerSeries { all: None, own: BTreeMap::new() }
    }
}

impl<T> PerSeries<T> {
    /// Set `value` for series `series`, or for all of them.
    fn set(&mut self, series: Option<usize>, value: T) {
        match series {
            Some(s) => {
                self.own.insert(s, value);
            }
            None => {
                self.own.clear();
                self.all = Some(value);
            }
        }
    }

    fn get(&self, series: usize) -> Option<&T> {
        self.own.get(&series).or(self.all.as_ref())
    }
}

/// The values `Gy` gives, for a graph or for one of its series.
#[derive(Clone, Copy, Debug)]
struct Style {
    kind: GraphKind,
    shadow: bool,
    first_row_in_front: bool,
    legend: bool,
    legend_in_wedges: bool,
    marks: bool,
    lines: bool,
    /// Lines drawn as shapes; without connected points the flag is ignored.
    filled: bool,
    across_top: bool,
    /// `lineShapeWidth`.
    width: f64,
    /// Measured against the right axis.
    right: bool,
}

impl Style {
    /// `graphType shadow dataPointOrder pieLegendStyle drawMarks drawLines drawLinesAsShapes
    /// drawLegendsAcrossTop lineShapeWidth whichAxis [piePercentage piePctDigits] Gy`.
    fn read(vals: &[V]) -> Option<Self> {
        let (base, pie) = match vals.len() {
            10 => (vals, None),
            12 => vals.split_at_checked(10).map(|(b, p)| (b, Some(p)))?,
            _ => return None,
        };
        let [ty, shadow, order, legend, marks, lines, shapes, across, width, axis] = base else { return None };
        let kind = kind(ty)?;
        // 14: legends as in bar and line graphs; 15 (in wedges) and 16 (none) are pie styles.
        let (legend, legend_in_wedges) = match int(legend)? {
            14 => (true, false),
            15 if kind == GraphKind::Pie => (true, true),
            16 if kind == GraphKind::Pie => (false, false),
            _ => return None,
        };
        if let Some([percentage, digits]) = pie {
            // Pie percentages, which only pie graphs show; shown (1) isn't kept.
            (!flag(percentage)?).then_some(())?;
            int(digits).filter(|d| *d >= 0)?;
        }
        let lines = flag(lines)?;
        Some(Style {
            kind,
            shadow: flag(shadow)?,
            first_row_in_front: flag(order)?,
            legend,
            legend_in_wedges,
            marks: flag(marks)?,
            lines,
            filled: flag(shapes)? && lines,
            across_top: flag(across)?,
            width: finite(width).filter(|w| (0.0..=100.0).contains(w))?,
            right: match int(axis)? {
                44 => false,
                45 => true,
                _ => return None,
            },
        })
    }

    /// The Line Width of the model: from 0.01 points, 3 points being its default. A smaller width is
    /// left out while the lines aren't filled; `None` for one with filled lines.
    fn line_width(&self) -> Option<Option<f64>> {
        if self.width == DEFAULT_FILLED_LINE_WIDTH {
            Some(None)
        } else if self.width >= MIN_FILLED_LINE_WIDTH {
            Some(Some(self.width))
        } else {
            (!self.filled).then_some(None)
        }
    }
}

impl Custom {
    /// Set the parameter `w` gives with its operands `vals`. One the model doesn't use is passed over
    /// when its operands are numbers, and so are the type operators ([`STYLE_OPS`]), whose type the drawn art
    /// has, and `0 A`, which locks nothing. The paint operators and `Gf` set the paint style
    /// ([`PaintStyle::set`]). `None` for other operators and operands.
    fn set(&mut self, w: &str, vals: &[V]) -> Option<()> {
        match (w, vals) {
            ("Gx", [target, customization]) => (self.target, self.customization) = (count(target, 25)?, count(customization, 3)?),
            ("Gl", [column]) => self.column = count(column, MAX_CELLS)?,
            ("GD", [V::Str(name), kind, partial, turned]) if (1..=MAX_CELL_TEXT).contains(&name.len()) => {
                self.design = Some(Design {
                    name: name.as_slice().into(),
                    kind: count(kind, 9).filter(|k| *k >= 6)?,
                    partial: count(partial, 17).filter(|p| matches!(p, 0 | 16 | 17))?,
                    turned: flag(turned)?,
                });
            }
            ("Ge", [each]) => self.each = finite(each)?,
            ("Gy", _) => self.style = Some(Style::read(vals)?),
            ("Gp", [part]) => self.part = count(part, 11)?,
            ("G+", [adds]) => self.adds = flag(adds)?,
            ("Gi", [axis]) => self.axis = int(axis)?,
            // The one parameter that goes after `GX`: the value of the tick mark or label it customized.
            ("Gv", [value]) => return finite(value).map(|_| ()),
            ("Gr" | "G1" | "Gf" | "Gm", _) => vals.iter().all(|v| finite(v).is_some()).then_some(())?,
            // The model has no lock for a part.
            ("A", [locked]) => (!flag(locked)?).then_some(())?,
            _ if STYLE_OPS.contains(&w) => {}
            _ => return None,
        }
        self.paint.set(w, vals);
        self.open = true;
        Some(())
    }
}

/// A whole number.
fn int(v: &V) -> Option<i64> {
    v.num().filter(|x| x.is_finite() && x.fract() == 0.0 && x.abs() < 1e15).map(|x| x as i64)
}

/// 0 or 1.
fn flag(v: &V) -> Option<bool> {
    match int(v)? {
        0 => Some(false),
        1 => Some(true),
        _ => None,
    }
}

fn finite(v: &V) -> Option<f64> {
    v.num().filter(|x| x.is_finite())
}

/// A count from 0 to `max`.
fn count(v: &V, max: usize) -> Option<usize> {
    usize::try_from(int(v)?).ok().filter(|n| *n <= max)
}

/// `tickMarkType`: 13 none, 14 short, 15 the length of the plot.
fn tick(v: &V) -> Option<TickLength> {
    match int(v)? {
        13 => Some(TickLength::None),
        14 => Some(TickLength::Short),
        15 => Some(TickLength::Full),
        _ => None,
    }
}

/// `graphType`: 5 grouped column, 6 stacked column, 7 line, 8 pie, 9 scatter, 10 area. Other values
/// are not graph types.
fn kind(v: &V) -> Option<GraphKind> {
    match int(v)? {
        5 => Some(GraphKind::Column),
        6 => Some(GraphKind::StackedColumn),
        7 => Some(GraphKind::Line),
        8 => Some(GraphKind::Pie),
        9 => Some(GraphKind::Scatter),
        10 => Some(GraphKind::Area),
        _ => None,
    }
}

/// A percentage of the available width, 1 to 1000.
fn percent(v: &V) -> Option<f64> {
    finite(v).filter(|p| (1.0..=1000.0).contains(p))
}

/// The tick count and values of an axis: with set values (`useManualValues` 1), the divisions
/// between its lowest and highest value, a whole number of `betweenValue` steps from the lowest up.
fn values(a: &Axis) -> Option<(usize, Option<f64>, Option<f64>)> {
    if !a.manual {
        return Some((0, None, None));
    }
    let n = (a.max - a.min) / a.between;
    let whole = n.round();
    let exact = (n - whole).abs() <= 1e-6 * whole.max(1.0);
    (a.between > 0.0 && a.max > a.min && exact && (1.0..=MAX_DIVISIONS).contains(&whole)).then_some((whole as usize, Some(a.min), Some(a.max)))
}

impl Records {
    /// Take the record `w` with its operands `vals`; `None` when its shape, values or place aren't
    /// those appendix A gives, or the model doesn't hold a value it sets. `to_doc` takes art space
    /// to the document.
    fn step(&mut self, w: &str, vals: &[V], to_doc: Affine) -> Option<()> {
        match (w, self.stage) {
            ("Gb", Stage::Bounds) => {
                let [l, t, r, b] = vals else { return None };
                let [l, t, r, b] = [finite(l)?, finite(t)?, finite(r)?, finite(b)?];
                let plot = to_doc.transform_rect_bbox(Rect::new(l, b, r, t));
                let sound = r > l && t > b && plot.width() > 0.0 && plot.height() > 0.0 && plot.width().is_finite() && plot.height().is_finite();
                sound.then_some(())?;
                self.spec.rect = plot;
                self.stage = Stage::Style;
            }
            ("Gy", Stage::Style) => {
                let style = Style::read(vals)?;
                self.spec.kind = style.kind;
                self.style = Some(style);
                self.stage = Stage::Dialog;
            }
            ("Gd", Stage::Dialog) => {
                let [col_width, precision, series_order, both_axes, bar, group, edge] = vals else { return None };
                count(col_width, 20).filter(|w| *w >= 3)?;
                count(precision, 10)?;
                self.copies_axis = flag(both_axes)?;
                self.spec.first_column_in_front = flag(series_order)?;
                self.spec.column_width = percent(bar)?;
                self.spec.cluster_width = percent(group)?;
                self.spec.edge_to_edge = flag(edge)?;
                self.stage = Stage::Axis(0);
            }
            ("Ga", Stage::Axis(n)) if n < AXES.len() => {
                let [axis, V::Str(before)] = vals else { return None };
                (int(axis)? == *AXES.get(n)?).then_some(())?;
                self.axes.get_mut(n)?.before = before.clone();
                self.stage = Stage::AxisEnd(n);
            }
            ("GA", Stage::AxisEnd(n)) => {
                let [manual, ticks, min, max, between, small, between_labels, V::Str(after)] = vals else { return None };
                let a = self.axes.get_mut(n)?;
                (a.manual, a.tick) = (flag(manual)?, tick(ticks)?);
                (a.min, a.max, a.between) = (finite(min)?, finite(max)?, finite(between)?);
                a.small = count(small, 1000)?;
                a.between_labels = flag(between_labels)?;
                a.after = after.clone();
                self.stage = Stage::Axis(n + 1);
            }
            ("Gw", Stage::Axis(3) | Stage::Widths) => {
                // `col width1 … widthX numParams Gw`: numParams counts `col` and the 1 to 14 widths.
                let (params, rest) = vals.split_last()?;
                let params = count(params, 15).filter(|p| *p >= 2 && *p == rest.len())?;
                let (col, widths) = rest.split_first()?;
                let col = count(col, MAX_CELLS)?;
                widths.iter().all(|w| int(w).is_some_and(|w| w == -1 || (3..=20).contains(&w))).then_some(())?;
                self.widths.push((col, params - 1));
                self.stage = Stage::Widths;
            }
            ("Gz", Stage::Axis(3) | Stage::Widths) => {
                let [rows, cols, first_row, first_col] = vals else { return None };
                let (rows, cols) = (count(rows, MAX_CELLS)?, count(cols, MAX_CELLS)?);
                let (first_row, first_col) = (usize::from(flag(first_row)?), usize::from(flag(first_col)?));
                rows.checked_sub(first_row).filter(|c| (1..=MAX_GRAPH_CATEGORIES).contains(c))?;
                cols.checked_sub(first_col).filter(|s| (1..=MAX_GRAPH_SERIES).contains(s))?;
                rows.checked_mul(cols).filter(|n| *n <= MAX_CELLS)?;
                self.widths.iter().all(|(col, n)| col.checked_add(*n).is_some_and(|end| end <= cols)).then_some(())?;
                self.size = Some([rows, cols, first_row, first_col]);
                self.stage = Stage::Cells;
            }
            ("Gc", Stage::Cells) => {
                // One to fifteen values, at most one of them a string.
                let strings = vals.iter().filter(|v| matches!(v, V::Str(_))).count();
                ((1..=15).contains(&vals.len()) && strings <= 1).then_some(())?;
                let [rows, cols, ..] = self.size?;
                (self.cells.len() + vals.len() <= rows * cols).then_some(())?;
                for v in vals {
                    self.cells.push(match v {
                        V::Str(s) if s.len() <= MAX_CELL_TEXT => Cell::Text(s.clone()),
                        _ => Cell::Num(finite(v)?),
                    });
                }
            }
            ("GC", Stage::Cells) if vals.is_empty() => self.stage = Stage::Done,
            // `version Gt`, of version 2. Customizations are edits made after the graph was built. One the
            // model doesn't hold can't be replayed, and the graph stays plain.
            ("Gt", Stage::Done) => {
                let [version] = vals else { return None };
                (int(version)? == CUSTOM_VERSION).then_some(())?;
                self.stage = Stage::Custom;
            }
            ("GT", Stage::Custom) if vals.is_empty() && !self.custom.open => self.stage = Stage::Done,
            ("GX", Stage::Custom) if vals.is_empty() => self.customize()?,
            (w, Stage::Custom) => self.custom.set(w, vals)?,
            _ => return None,
        }
        Some(())
    }

    /// `GX`: apply the customization its parameters give: a graph style (1), a column design (2) or a mark
    /// design (3) set for every series or for one, or a paint style (0 with `1 Gp`) that isn't added to
    /// another, of one or all series, of a series' marks or its legend's, or of axis lines and tick marks.
    /// The paint is the drawn art's, which has to be the same in the whole series, or on all axis lines, for
    /// the graph to keep it. A paint style of whole series, or of all their marks, is also kept for a series
    /// the art shows as the graph draws it by default ([`SeriesStyles::keep`]). So is the paint style or character style (`10 Gp`) of labels
    /// ([`StyledLabels::take`]), one of all labels of a kind. `None` for another customization or target,
    /// such as a design for one column or for a series without its legend, and for a design turned in the
    /// legend: the model holds none of them.
    fn customize(&mut self) -> Option<()> {
        let [_, cols, _, first_col] = self.size?;
        // The model has a design for each column of the table, also where a series takes two.
        let width = cols - first_col;
        let step = columns_per_series(self.spec.kind);
        let series = width.div_ceil(step);
        let c = &mut self.custom;
        (c.applied < MAX_CUSTOMIZATIONS).then_some(())?;
        c.applied += 1;
        c.open = false;
        let one = Some(c.column).filter(|c| c % step == 0).map(|c| c / step).filter(|s| *s < series);
        if c.customization == GRAPH_STYLE {
            let style = c.style?;
            match c.target {
                // The whole graph, all series, or one of them.
                0 => (self.style, self.styles) = (Some(style), PerSeries::default()),
                1 => self.styles.set(None, style),
                2 => self.styles.set(Some(one?), style),
                _ => return None,
            }
            return Some(());
        }
        if c.customization == PART {
            let painted = c.part == PAINT_STYLE;
            ((painted || c.part == CHARACTER_STYLE) && !c.adds).then_some(())?;
            match c.target {
                13..=16 | 20 | 21 => self.labels.take(c.target, c.axis, one.is_some(), painted)?,
                _ if !painted => return None,
                // All series, or all their marks.
                1 | 5 => {
                    self.painted.set(None, ());
                    self.paints.set(series, 0..series, c.target == 5, &c.paint);
                }
                // One series, with or without its legend, one of its columns or lines, its marks with or
                // without the legend's, one of them, or its legend's.
                2..=4 | 6..=8 | 19 => {
                    let one = one?;
                    self.painted.set(Some(one), ());
                    if matches!(c.target, 2 | 6) {
                        self.paints.set(series, one..one + 1, c.target == 6, &c.paint);
                    } else {
                        self.other_paint.set(Some(one), ());
                    }
                }
                // The category axis' line; an axis' major tick marks, one of them, a value axis' line, and an
                // axis' tick marks, the minor ones, or one of these.
                10 => self.axes_painted = true,
                11 | 12 | 17 | 23..=25 if AXES.contains(&c.axis) => self.axes_painted = true,
                _ => return None,
            }
            return Some(());
        }
        let picked = match (c.customization, c.target) {
            // The whole graph, and all its series; for mark designs also all its marks.
            (COLUMN_DESIGN | MARK_DESIGN, 0 | 1) | (MARK_DESIGN, 5) => 0..width,
            // One series; for mark designs also one series' marks and its legend's.
            (COLUMN_DESIGN | MARK_DESIGN, 2) | (MARK_DESIGN, 6) => one.map(|s| s..s + 1)?,
            _ => return None,
        };
        let design = c.design.as_ref().filter(|d| !d.turned)?;
        if c.customization == MARK_DESIGN {
            self.markers.resize(width, None);
            self.markers.get_mut(picked)?.fill(Some(design.name.clone()));
            return Some(());
        }
        let column_type = match design.kind {
            6 => ColumnType::Vertical,
            7 => ColumnType::Uniform,
            8 => ColumnType::Repeating,
            _ => ColumnType::Sliding,
        };
        // `repeatPartialType` and `repeatEachValue` mean something for a repeating design only, which
        // needs both.
        let repeats = column_type == ColumnType::Repeating;
        let fractions = match design.partial {
            16 => Fractions::Chop,
            17 => Fractions::Scale,
            _ if !repeats => Fractions::Chop,
            _ => return None,
        };
        let each = Some(c.each).filter(|v| *v > 0.0).or((!repeats).then_some(ColumnDesign::EACH))?;
        self.columns.resize(width, None);
        self.columns.get_mut(picked)?.fill(Some(Column { design: design.name.clone(), column_type, each, fractions }));
        Some(())
    }

    /// Set what the graph's style and those of its `series` series give in `spec`: the graph's type, each
    /// series' type and axis, and the settings the model has once for the whole graph. `None` when the series differ in
    /// one of these (the drop shadow, the order of the rows and the legend, and among the series drawn as
    /// lines the marks, the connecting lines and their shapes), when a type doesn't combine with the
    /// graph's, and when the series of a scatter or pie graph are on both axes.
    ///
    /// With every series on one axis, that axis is the graph's value axis, or with `useBothAxis` both are
    /// and show its values. The model's one scale of such a graph is the left axis' of its settings, so
    /// `true` says that the right axis' values go there. A graph that shows the right axis' values on both
    /// sides keeps them as the right axis' with separate scales, except a scatter or pie graph, whose
    /// series the model has on the left.
    fn series_styles(&self, series: usize, spec: &mut GraphSpec) -> Option<bool> {
        // A style set for all series gives the graph's type.
        let base = self.styles.all.or(self.style)?;
        base.kind.combines_with(spec.kind).then_some(())?;
        spec.kind = base.kind;
        // One series' value is a placeholder: the legend's place is the whole graph's.
        spec.legend_across_top = self.style?.across_top;
        let styles: Vec<Style> = (0..series).map(|s| self.styles.get(s).copied().unwrap_or(base)).collect();
        styles.iter().all(|s| s.kind.combines_with(base.kind)).then_some(())?;
        let whole = |s: &Style| (s.shadow, s.first_row_in_front, s.legend, s.legend_in_wedges);
        let first = styles.first()?;
        styles.iter().all(|s| whole(s) == whole(first)).then_some(())?;
        (spec.drop_shadow, spec.first_row_in_front, spec.legend, spec.pie_legend_in_wedges) = whole(first);
        // `lineShapeWidth` means something for lines drawn as shapes only.
        let drawn = |s: &Style| (s.marks, s.lines, s.filled, s.filled.then_some(s.width));
        let mut lines = styles.iter().filter(|s| draws_lines(s.kind));
        let line = lines.next().unwrap_or(&base);
        lines.all(|s| drawn(s) == drawn(line)).then_some(())?;
        (spec.mark_points, spec.connect_points, spec.filled_lines) = (line.marks, line.lines, line.filled);
        spec.line_width = if line.filled { line.line_width()? } else { Style { filled: false, ..base }.line_width()? };

        spec.series_kinds = styles.iter().map(|s| (s.kind != base.kind).then_some(s.kind)).collect();
        spec.series_kinds.truncate(spec.series_kinds.iter().rposition(Option::is_some).map_or(0, |s| s + 1));
        spec.right_series = styles.iter().enumerate().filter(|(_, s)| s.right).map(|(s, _)| s).collect();
        let one_scale = matches!(base.kind, GraphKind::Scatter | GraphKind::Pie);
        let (right, all_right) = (!spec.right_series.is_empty(), spec.right_series.len() == series);
        (spec.value_axis, spec.separate_scales) = match (right, all_right, self.copies_axis) {
            // `useBothAxis` means nothing while each axis has series.
            (true, false, _) if one_scale => return None,
            (true, false, _) => (ValueAxisSide::Both, true),
            (true, true, true) => (ValueAxisSide::Both, !one_scale),
            (true, true, false) => (ValueAxisSide::Right, false),
            (false, _, true) => (ValueAxisSide::Both, false),
            (false, _, false) => (ValueAxisSide::Left, false),
        };
        if !spec.separate_scales {
            spec.right_series.clear();
        }
        Some(right && !spec.separate_scales)
    }

    /// The graph's data and settings, its strings read as names in `names`; `None` when the table
    /// or an axis holds what the model can't.
    fn finish(&self, names: &mut obj::Names) -> Option<GraphSpec> {
        let [rows, cols, first_row, first_col] = self.size?;
        let mut spec = self.spec.clone();
        let right_values = self.series_styles((cols - first_col).div_ceil(columns_per_series(spec.kind)), &mut spec)?;
        let text = |names: &mut obj::Names, b: &[u8], max: usize| {
            let t = names.quiet(b);
            (t.chars().count() <= max && !t.chars().any(char::is_control)).then(|| names.bytes(b))
        };
        // Axes: the bottom one is the category axis, the others are value axes; one that isn't drawn keeps its
        // settings too.
        let [bottom, left, right] = &self.axes;
        (bottom.before.is_empty() && bottom.after.is_empty() && !bottom.manual).then_some(())?;
        (!left.between_labels && !right.between_labels).then_some(())?;
        if spec.kind == GraphKind::Scatter {
            // A scatter graph's bottom axis is a value axis, which the graph draws with one short tick
            // mark at each value.
            (bottom.tick == TickLength::Short && bottom.small <= 1).then_some(())?;
        } else {
            (spec.category_tick_length, spec.category_tick_marks) = (bottom.tick, bottom.small.max(1));
        }
        spec.ticks_between_labels = bottom.between_labels;
        (spec.tick_length, spec.tick_marks) = (left.tick, left.small.max(1));
        (spec.right_tick_length, spec.right_tick_marks) = (right.tick, right.small.max(1));
        (spec.category_tick_marks <= MAX_TICK_MARKS && spec.tick_marks <= MAX_TICK_MARKS && spec.right_tick_marks <= MAX_TICK_MARKS).then_some(())?;
        let (shown, other) = if right_values { (right, left) } else { (left, right) };
        (spec.ticks, spec.axis_min, spec.axis_max) = values(shown)?;
        (spec.right_ticks, spec.right_axis_min, spec.right_axis_max) = values(other)?;
        spec.prefix = text(names, &left.before, MAX_AFFIX)?;
        spec.suffix = text(names, &left.after, MAX_AFFIX)?;
        spec.right_prefix = text(names, &right.before, MAX_AFFIX)?;
        spec.right_suffix = text(names, &right.after, MAX_AFFIX)?;
        // The table, row by row; cells left out at its end are empty.
        let cell = |r: usize, c: usize| self.cells.get(r * cols + c);
        let label = |names: &mut obj::Names, r: usize, c: usize| match cell(r, c) {
            None => Some(String::new()),
            Some(Cell::Text(t)) => text(names, t, MAX_CELL_TEXT),
            Some(Cell::Num(_)) => None,
        };
        // The corner of a table with both label row and label column holds nothing.
        let corner_empty = match cell(0, 0) {
            None => true,
            Some(Cell::Text(t)) => t.is_empty(),
            Some(Cell::Num(_)) => false,
        };
        if first_row == 1 && first_col == 1 && !corner_empty {
            return None;
        }
        spec.series = if first_row == 1 { (first_col..cols).map(|c| label(names, 0, c)).collect::<Option<_>>()? } else { vec![] };
        spec.categories = if first_col == 1 { (first_row..rows).map(|r| label(names, r, 0)).collect::<Option<_>>()? } else { vec![] };
        let mut data = Vec::with_capacity(rows - first_row);
        for r in first_row..rows {
            let row = (first_col..cols)
                .map(|c| match cell(r, c) {
                    None => Some(None),
                    Some(Cell::Text(t)) if t.is_empty() => Some(None),
                    Some(Cell::Text(_)) => None,
                    Some(Cell::Num(v)) => Some(Some(*v)),
                })
                .collect::<Option<Vec<_>>>()?;
            data.push(row);
        }
        data.iter().flatten().any(Option::is_some).then_some(())?;
        spec.set_cells(data);
        Some(spec)
    }

    /// The series index of each group `Go` tagged as one series, by id: every series once, its
    /// columns counted in the table or among the series alike. A scatter graph's series, a pair of
    /// columns each, are tagged by the first column of the pair or by their number. `None` when the
    /// tags are missing, repeated or out of range: the series' paint is read from its group.
    fn series_tags(&self) -> Option<HashMap<NodeId, u32>> {
        let [_, cols, _, first_col] = self.size?;
        let pair = columns_per_series(self.spec.kind);
        let n = (cols - first_col).div_ceil(pair);
        let ids: HashSet<NodeId> = self.series.iter().map(|(id, ..)| *id).collect();
        (ids.len() == self.series.len() && self.series.len() == n).then_some(())?;
        let indexes = |(offset, step): (usize, usize)| -> Option<HashMap<NodeId, u32>> {
            let mut seen = HashSet::new();
            let tags: HashMap<NodeId, u32> = self
                .series
                .iter()
                .map(|(id, col, _)| {
                    let s = col.checked_sub(offset).filter(|c| c % step == 0).map(|c| c / step).filter(|s| *s < n && seen.insert(*s))?;
                    Some((*id, u32::try_from(s).ok()?))
                })
                .collect::<Option<_>>()?;
            Some(tags)
        };
        // With a label column, the columns read as the table's or as the series' are told apart by the
        // set they make; without one, they are the same. So are a pair's first column and its number.
        let mut read = [(0, 1), (first_col, 1), (0, pair), (first_col, pair)].into_iter().filter_map(indexes);
        let tags = read.next()?;
        read.all(|other| other == tags).then_some(tags)
    }

    /// Whether each group tagged on an axis, by `tags` one series, is of a series whose graph style is measured
    /// against that axis.
    fn tagged_as_measured(&self, tags: &HashMap<NodeId, u32>) -> bool {
        let on_right = |id: &NodeId| {
            let series = tags.get(id).and_then(|s| usize::try_from(*s).ok());
            series.and_then(|s| self.styles.get(s).or(self.style.as_ref())).is_some_and(|s| s.right)
        };
        self.series.iter().all(|(id, _, tagged)| tagged.is_none_or(|right| right == on_right(id)))
    }
}

/// Whether `art` draws the edges `needed` of the plot `plot` as straight stroked lines: the value axes, drawn on
/// the plot's edges, and the category axis, drawn on its bottom edge or at the zero of its scale. A line at that zero in
/// a series' group, which `series` picks, is not an axis.
fn draws_axes(art: &Node, (plot, needed): (Plot, Edges), series: &dyn Fn(&Node) -> bool) -> bool {
    let mut drawn = Edges::default();
    let mut stack = vec![(art, UNCLIPPED, false)];
    while let Some((n, window, in_series)) = stack.pop() {
        // Only shown objects draw the axes, those that an opacity mask may hide aside, and a path only with a
        // stroke that a clip group doesn't hide. The whole graph's mask stays with it.
        if !n.visible || n.opacity <= 0.0 || (masked(n) && !std::ptr::eq(n, art)) || drawn.cover(needed) {
            continue;
        }
        let in_series = in_series || series(n);
        if stroke_shows(n) {
            drawn = drawn.with(edges_drawn(n, plot).axes_of(in_series).shown(n, plot, window));
        }
        stack.extend(members(n, window).map(|(c, window)| (c, window, in_series)));
    }
    drawn.cover(needed)
}

/// Give the groups among `n`'s children that `tags` holds their series index, and mark the groups in
/// those of a series `designed` with a graph design as copies of it.
fn tag_series(n: &mut Node, tags: &HashMap<NodeId, u32>, designed: &dyn Fn(usize) -> bool) {
    for c in n.children_mut().into_iter().flatten() {
        let Some(i) = tags.get(&c.id) else { continue };
        let c = Arc::make_mut(c);
        c.extras_mut().series_index = Some(*i);
        if usize::try_from(*i).is_ok_and(designed) {
            for copy in c.children_mut().into_iter().flatten().filter(|m| matches!(m.kind, NodeKind::Group { .. })) {
                Arc::make_mut(copy).extras_mut().graph_design_art = true;
            }
        }
    }
}

/// Give the gradients on the paths of the series groups among `art`'s children that `tags` holds the place that the series
/// keeps for them in `paints` ([`place_as_kept`]), so that a mark edited later shows the placement its series keeps.
fn place_series_gradients(art: &mut Node, tags: &HashMap<NodeId, u32>, paints: &[SeriesPaint]) {
    let gradient = |paint: &Option<Paint>| matches!(paint, Some(Paint::Gradient(_)));
    for group in art.children_mut().into_iter().flatten() {
        let slot = tags.get(&group.id).and_then(|i| usize::try_from(*i).ok()).and_then(|i| paints.get(i));
        let Some(slot) = slot.filter(|slot| gradient(&slot.fill) || gradient(&slot.stroke)) else { continue };
        for mark in Arc::make_mut(group).children_mut().into_iter().flatten().filter(|m| matches!(m.kind, NodeKind::Path { .. })) {
            place_as_kept(Arc::make_mut(mark), slot);
        }
    }
}

/// Whether every node `tags` holds is a group among `n`'s children: the graph draws its series
/// groups again as its own children.
fn tags_groups(n: &Node, tags: &HashMap<NodeId, u32>) -> bool {
    let found = n.children().into_iter().flatten().filter(|c| tags.contains_key(&c.id) && matches!(c.kind, NodeKind::Group { .. })).count();
    found == tags.len()
}

/// The paint of the shown fill (`fill`) or stroke of `p`, with a stroke's weight, caps, joins, miter
/// limit and dashes; `None` when it has none. `Err` when it has more than one, or that fill or stroke
/// has an opacity, a blend mode, effects, or stroke settings of its own that a series' paint doesn't
/// hold ([`SeriesStrokeStyle::holds`]).
fn shown(p: &Node, fill: bool) -> Result<Option<Line>, ()> {
    let mut items = p.appearance.items.iter().filter(|it| it.is_fill() == fill && it.visible());
    let Some(item) = items.next() else { return Ok(None) };
    if items.next().is_some() || item.opacity() != 1.0 || item.blend() != BlendMode::Normal || !item.effects().is_empty() {
        return Err(());
    }
    if item.paint().is_none() {
        return Ok(None);
    }
    let (width, style) = match item {
        AppearanceItem::Stroke(s) if !SeriesStrokeStyle::holds(s) => return Err(()),
        AppearanceItem::Stroke(s) => (s.width, SeriesStrokeStyle::of(s)),
        AppearanceItem::Fill(_) => (0.0, None),
    };
    Ok(Some((item.paint().clone(), width, style)))
}

/// Whether `n` is shown, fully opaque, in Normal mode, not isolated and without an opacity mask:
/// the graph draws its series groups and their marks so.
fn as_drawn(n: &Node) -> bool {
    n.visible && n.opacity == 1.0 && n.blend == BlendMode::Normal && !n.isolate && n.extras().mask.is_none()
}

/// How a series is drawn: as lines, as lines drawn as shapes, with a graph design, and with a paint
/// style a customization gave it.
#[derive(Clone, Copy, Debug, Default)]
struct Drawn<'a> {
    line: bool,
    bands: Option<BandForm>,
    design: bool,
    painted: bool,
    /// The design's art, when the paint style says how the series is painted ([`SeriesStyles::styles`]).
    under: Option<&'a Node>,
}

/// Which parts of a series the art shows in its paint: its bands, its marks (not the copies of a graph design), the
/// connecting line of one drawn without filled lines, and a thin line of one with filled lines, drawn through points that
/// are all in one place.
#[derive(Clone, Copy, Debug, Default)]
struct Parts {
    band: bool,
    mark: bool,
    line: bool,
    thin_line: bool,
}

/// The paint a CMYK document's file shows for a series taken for its default one ([`cmyk_default`]) without being equal
/// to it: another CMYK profile gives such inks, and so does a mix set by hand.
#[derive(Clone, Debug, Default)]
struct NearDefault {
    /// Of the marks and bands.
    fill: Option<Paint>,
    /// Of the stroke of the lines.
    line: Option<Paint>,
}

impl NearDefault {
    /// Of series `series`, whose marks and bands are filled with `fill` and whose lines are stroked with `line`.
    fn of(series: usize, fill: Option<Paint>, line: Option<Paint>) -> Self {
        let near = |paint: &Paint| !default_series_fill(series, paint, Some(0.0));
        Self { fill: fill.filter(near), line: line.filter(near) }
    }

    /// Keep these inks in `slot` where the customizations gave the series no paint. The line keeps the width it has by
    /// default. A thin line beside bands (`bands`) stays the default one: the records can't tell its stroke from one of
    /// the marks, and bands without a fill of their own take its color.
    fn keep(self, slot: &mut SeriesPaint, bands: bool) {
        if slot.stroke.is_some() {
            return;
        }
        if slot.fill.is_none() && slot.band_fill.is_none() {
            slot.fill = self.fill;
        }
        if !bands {
            slot.stroke = self.line;
        }
    }
}

/// Each series' paint, which of its parts show it and the inks near its default ones, read from its group (`tags`),
/// which holds paths only, one at least, that a graph draws again in the paint it keeps for the series
/// ([`SeriesMarks::add`], [`SeriesMarks::paint`]).
/// Gradients placed alike on each path are one ([`SeriesInks`]).
/// `drawn` tells how each series is drawn. The outline of its bands gives no stroke. A series drawn as lines whose lines,
/// if any, and marks have the strokes the graph draws by default, and a
/// series with a band, no thin line and no stroke on its marks, keep no stroke at all: the graph draws their lines
/// in its own color and 1 pt wide, and their marks without a stroke, unless [`keep_empty_lines`] keeps the
/// line of a series of marks alone empty. Bands in a fill of their own keep it ([`keep_band_fill`]). In a CMYK
/// document's file the marks of a series in the default strokes keep no fill
/// either when it is the CMYK equivalent of the default color, or shows near it beside a line or a band
/// ([`cmyk_default`]): [`NearDefault`] has it then.
/// A series drawn with a graph design (`design`) has a group for
/// each copy of it, which gives no paint, beside its lines and bands or its flat columns; with copies
/// alone it keeps no paint but such an empty line. `None` when the graph would draw the paths otherwise, the group, its own appearance or a member is
/// drawn otherwise than [`as_drawn`], a path has an effect, or a series a customization paints (`painted`) has copies of a design and no paint
/// style the graph can keep under it (`under`), or copies in another paint than the design's own ([`copies_in_own_paint`]).
/// `cmyk`: the file says it is a CMYK document's.
fn series_paints<'a>(
    art: &Node,
    tags: &HashMap<NodeId, u32>,
    drawn: &dyn Fn(usize) -> Drawn<'a>,
    cmyk: bool,
    file_unit: f64,
) -> Option<Vec<(SeriesPaint, (Parts, NearDefault))>> {
    let mut paints = vec![(SeriesPaint::default(), (Parts::default(), NearDefault::default())); tags.len()];
    for group in art.children().into_iter().flatten() {
        let Some(series) = tags.get(&group.id).and_then(|i| usize::try_from(*i).ok()) else { continue };
        let Some((slot, (parts, near))) = paints.get_mut(series) else { continue };
        (as_drawn(group) && *group.appearance == Appearance::default()).then_some(())?;
        let Drawn { line, bands, design, painted, under } = drawn(series);
        let members = group.children().map_or(&[][..], |c| c.as_slice());
        let (copies, paths): (Vec<&Arc<Node>>, Vec<&Arc<Node>>) = members.iter().partition(|p| design && matches!(p.kind, NodeKind::Group { .. }));
        // The graph draws copies with the design's own paint, not with one given to the series.
        let own_paint = || under.is_some_and(|design| copies_in_own_paint(copies.iter().map(|c| &***c), design));
        (!members.is_empty() && (copies.is_empty() || !painted || own_paint()) && copies.iter().all(|c| as_drawn(c))).then_some(())?;
        paths.iter().all(|p| matches!(p.kind, NodeKind::Path { .. })).then_some(())?;
        if paths.is_empty() {
            continue;
        }
        let inks = SeriesInks::of(paths.iter().map(|p| &***p), file_unit);
        let mut marks = SeriesMarks::new(SeriesForm { line, bands, design }, cmyk.then_some(NEAR_DEFAULT));
        for p in &paths {
            // A series' paint holds no effect, on a hidden fill or stroke either, and the graph would draw
            // the mark again without it.
            let plain = p.appearance.effects.is_empty() && p.appearance.items.iter().all(|i| i.effects().is_empty());
            (as_drawn(p) && plain).then_some(())?;
            let filled = shown(p, true).ok()?.map(|(paint, ..)| inks.fill(p, paint));
            let outline = shown(p, false).ok()?.map(|(paint, width, style)| (inks.stroke(paint), width, style));
            marks.add(p, filled, outline)?;
        }
        *parts = Parts { band: marks.has_bands(), mark: marks.has_marks(), line: false, thin_line: bands.is_some() && marks.has_lines() };
        (*slot, *near) = drawn_slot(series, &marks, &inks, cmyk)?;
    }
    Some(paints)
}

/// What a series keeps from the art drawn as `marks` with the gradients `inks` ([`series_paints`]), and its inks taken for
/// the default ones.
fn drawn_slot(series: usize, marks: &SeriesMarks, inks: &SeriesInks, cmyk: bool) -> Option<(SeriesPaint, NearDefault)> {
    let Overprints { fill: fill_overprint, stroke: stroke_overprint, band: band_overprint } = marks.overprints()?;
    let DrawnPaint { fill, band_fill, stroke } = marks.paint(series)?;
    let fill_unit_box = inks.fill_unit_box() && matches!(fill, Some(Paint::Gradient(_)));
    let mut slot = SeriesPaint { fill, fill_unit_box, fill_overprint, stroke_overprint, band_overprint, ..SeriesPaint::default() };
    let mut near = NearDefault::default();
    (slot.stroke, slot.stroke_width, slot.stroke_style) = match stroke {
        // Marks alone without a stroke have the graph's own strokes too.
        SeriesStroke::Default => {
            // Marks in the CMYK equivalent of the default color stay the color of the lines when the graph
            // draws both again. Marks without a line or a band keep another color that shows
            // the same or near it.
            let default = || Paint::solid(in_mode(default_series_color(series, ColorMode::Rgb), ColorMode::Cmyk));
            let own = |fill: &Paint| {
                if marks.has_lines() || marks.has_bands() { cmyk_default(series, fill, NEAR_DEFAULT) } else { *fill == default() }
            };
            if cmyk {
                let fill = slot.fill.take_if(|fill| own(fill));
                near = NearDefault::of(series, fill, marks.line_paint());
            }
            (None, None, None)
        }
        SeriesStroke::All((paint, width, style)) => (Some(paint), Some(width), style),
        SeriesStroke::LinesAlone((paint, _, style)) => (Some(paint), None, style),
        // Beside bands, only a thin line without paint shows that the series keeps an empty stroke.
        SeriesStroke::Unstroked if marks.has_bands() && !marks.has_lines() => (None, None, None),
        SeriesStroke::Unstroked => (Some(Paint::None), None, None),
    };
    slot.stroke_unit_box = inks.stroke_unit_box() && matches!(slot.stroke, Some(Paint::Gradient(_)));
    if let Some(band) = band_fill {
        keep_band_fill(&mut slot, (band, false), !marks.has_lines());
    }
    Some((slot, near))
}

/// Keep an empty stroke for each series of graph `spec` drawn as lines whose group in `art` (`tags`) shows only marks
/// without a stroke or copies of a graph design, though the series joins two neighboring values, or a scatter series two
/// neighboring points in different places, with a line: the graph draws that line again without paint. Leave the stroke
/// unset when no neighboring values join. With filled lines the graph draws bands, which take no stroke. Note in `parts`
/// the series whose connecting lines appear in the art when Connect Points is on and Filled Lines is off.
fn keep_empty_lines(spec: &mut GraphSpec, art: &Node, tags: &HashMap<NodeId, u32>, parts: &mut [Parts]) {
    if !spec.connect_points || spec.filled_lines {
        return;
    }
    let cells = spec.cells();
    let step = columns_per_series(spec.kind);
    for group in art.children().into_iter().flatten() {
        let Some(i) = tags.get(&group.id).and_then(|i| usize::try_from(*i).ok()) else { continue };
        if !draws_lines(spec.series_kind(i)) {
            continue;
        }
        if group.children().into_iter().flatten().any(|p| matches!(p.kind, NodeKind::Path { .. }) && matches!(shown(p, true), Ok(None))) {
            if let Some(parts) = parts.get_mut(i) {
                parts.line = true;
            }
            continue;
        }
        let Some(slot) = spec.series_paints.get_mut(i).filter(|slot| slot.stroke.is_none()) else { continue };
        let point = |row: &[Option<f64>]| (0..step).map(|c| row.get(i * step + c).copied().flatten()).collect::<Option<Vec<f64>>>();
        let joined = |a: &[Option<f64>], b: &[Option<f64>]| point(a).zip(point(b)).is_some_and(|(a, b)| step == 1 || a != b);
        if cells.windows(2).any(|rows| matches!(rows, [a, b] if joined(a, b))) {
            slot.stroke = Some(Paint::None);
        }
    }
}

impl<'a> Reader<'a> {
    /// A graph's records: `%_Gs` starts the graph on a layer, `GS` ends it, and its data and settings
    /// (the operators in [`GRAPH_OPS`], and any operator on a `%_` line between `Gt` and `GT`) are
    /// taken with their operands `vals`. Its drawn art, and anything else, is read as usual. `true`
    /// when `w` was one of them. `ended`: whether a group and a mesh had just ended before `w`, which
    /// a `Go` tag after them leaves so.
    pub(super) fn graph_record(&mut self, w: &str, vals: &[V], hidden: bool, ended: (bool, bool)) -> bool {
        let depth = self.frames.len();
        let Some(g) = self.graph.as_mut() else {
            // Outside a graph, its operators stay ones the reader doesn't know.
            if w == "Gs" && hidden && !self.frames.is_empty() {
                let siblings = self.frames.last().map_or(0, |f| f.children.len());
                // A graph is live only where its art is in the document's space, in a layer or a group.
                let placed = self.pattern.is_none()
                    && self.symbol.is_none()
                    && vals.is_empty()
                    && matches!(self.frames.last().map(|f| &f.kind), Some(Kind::Layer(_) | Kind::Group | Kind::Clip));
                self.graph = Some(Graph { settings: false, frames: depth, siblings, live: placed.then(Box::default) });
                return true;
            }
            return false;
        };
        // The frame the graph started in closed: its art isn't where it was.
        if depth < g.frames {
            self.graph_plain();
        }
        let Some(g) = self.graph.as_mut() else { return false };
        let stage = g.live.as_ref().map(|r| r.stage);
        match w {
            // A graph doesn't start inside another: the one being read goes on.
            "Gs" => {
                self.graph_plain();
                self.warn(GRAPH_UNENDED);
            }
            "GS" => self.graph_end(vals.is_empty() && hidden),
            "Gt" | "GT" => {
                g.settings = w == "Gt";
                self.graph_step(w, vals, hidden);
            }
            "Go" => {
                self.graph_tag(vals, hidden);
                (self.group_ended, self.mesh_ended) = ended;
            }
            _ if GRAPH_OPS.contains(&w) => self.graph_step(w, vals, hidden),
            // The paint and type of a customization; another operator keeps the graph plain.
            _ if hidden && g.settings => self.graph_step(w, vals, hidden),
            _ => {
                // Before its table ends, a graph has only its records.
                if !matches!(stage, None | Some(Stage::Done)) {
                    self.graph_plain();
                }
                return false;
            }
        }
        true
    }

    /// The graph being read can't be live: its art stays plain, with a note.
    pub(super) fn graph_plain(&mut self) {
        if let Some(g) = self.graph.as_mut() {
            g.live = None;
        }
        self.warn(GRAPH_PLAIN);
    }

    /// Take a functional record or customization on a `%_` line.
    fn graph_step(&mut self, w: &str, vals: &[V], hidden: bool) {
        if self.graph.as_ref().is_none_or(|g| g.live.is_none()) {
            return;
        }
        let to_doc = if w == "Gb" { self.space() } else { Affine::IDENTITY };
        let ok = hidden && self.graph.as_mut().and_then(|g| g.live.as_mut()).and_then(|r| r.step(w, vals, to_doc)).is_some();
        if !ok {
            self.graph_plain();
        }
    }

    /// `target column row whichAxis Go` after an object of the drawn art: a group tagged as one
    /// series is kept with the column it names.
    fn graph_tag(&mut self, vals: &[V], hidden: bool) {
        let depth = self.frames.len();
        let last = self
            .after_object
            .then(|| self.frames.last().and_then(|f| f.children.last()))
            .flatten()
            .map(|n| (n.id, matches!(n.kind, NodeKind::Group { .. })));
        let Some(g) = self.graph.as_mut() else { return };
        let inside = depth > g.frames;
        let Some(r) = g.live.as_mut() else { return };
        let tag = match vals {
            [target, column, row, axis] if hidden && r.stage == Stage::Done => {
                let (row, axis) = (int(row), int(axis));
                // A series is the whole column, measured on the left axis (2), on the right one (4) or with no
                // axis given (0): the model keeps no series on a row.
                let right = match axis {
                    Some(0) if row == Some(0) => Some(None),
                    Some(axis @ (2 | 4)) if row == Some(0) => Some(Some(axis == 4)),
                    _ => None,
                };
                int(target).filter(|t| TARGETS.contains(t) && row.is_some() && axis.is_some()).zip(int(column)).map(|(t, c)| (t, c, right))
            }
            _ => None,
        };
        let ok = match (tag, last) {
            (Some((SERIES, column, Some(right))), Some((id, true))) if inside => {
                usize::try_from(column).ok().map(|c| r.series.push((id, c, right))).is_some()
            }
            (Some((SERIES, ..)), _) => false,
            (Some(_), Some(_)) => true,
            _ => false,
        };
        if !ok {
            self.graph_plain();
        }
    }

    /// `GS`: the graph ends. Its drawn art is the one object its frame gained, a group; it keeps the
    /// graph's data and settings when they read whole (`whole`) and the art is registered on its plot.
    fn graph_end(&mut self, whole: bool) {
        let Some(g) = self.graph.take() else { return };
        let depth = self.frames.len();
        let live = g.live.filter(|r| whole && r.stage == Stage::Done && depth == g.frames);
        let copies = self.design_copies;
        let spec = live.as_ref().and_then(|r| {
            let (mut spec, tags) = r.finish(&mut self.names).zip(r.series_tags())?;
            r.tagged_as_measured(&tags).then_some(())?;
            let designs = self.designs_used(r, &mut spec)?;
            Some((spec, tags, designs))
        });
        let (spec, designs) = spec.map(|(spec, tags, designs)| ((spec, tags), designs)).unzip();
        let axes_painted = live.as_ref().is_some_and(|r| r.axes_painted);
        // [`settle_label_styles`] doesn't reach the graphs in opacity masks.
        let in_mask = self.in_mask();
        let space = if spec.is_some() && !self.frames.is_empty() { self.space() } else { Affine::IDENTITY };
        let file_unit = space.determinant().abs().sqrt();
        let mut pattern_unread = false;
        let attached = spec.is_some_and(|(mut spec, tags)| {
            let Some(f) = self.frames.last_mut() else { return false };
            let at = only_kept(&f.children, g.siblings, &self.legacy_left_out);
            let Some(art) = at.and_then(|at| f.children.get_mut(at)) else { return false };
            if !matches!(art.kind, NodeKind::Group { clip: false, .. }) || !tags_groups(art, &tags) {
                return false;
            }
            let Some(placed) = art.geometric_bounds().filter(|b| b.width() > 0.0 && b.height() > 0.0) else { return false };
            if spec.kind == GraphKind::Pie {
                // A pie graph draws no axes: its pies are in the plot, and show their position and sort.
                let series = art.children().into_iter().flatten().filter_map(|c| Some((usize::try_from(*tags.get(&c.id)?).ok()?, &**c)));
                let Some(layout) = pie_layout(series, &spec) else { return false };
                (spec.pie_position, spec.pie_sort) = layout;
            } else {
                let r = spec.rect;
                let within = r.x0 >= placed.x0 - EDGE && r.y0 >= placed.y0 - EDGE && r.x1 <= placed.x1 + EDGE && r.y1 <= placed.y1 + EDGE;
                let (plot, edges) = (Plot::of(&spec, &spec.cells()), axis_edges(&spec, tags.len()));
                let series = |n: &Node| tags.contains_key(&n.id);
                if !within || !draws_axes(art, (plot, edges), &series) || draws_any(art, r, edges_without_axis(&spec, tags.len()), &series) {
                    return false;
                }
                if axes_painted {
                    let Some((paint, width)) = axis_stroke(art, (plot, edges), &series, &as_drawn) else { return false };
                    spec.label_styles.axis_rows = Some(axis_rows(paint, width));
                }
            }
            let cells = if spec.filled_lines { spec.cells() } else { vec![] };
            let drawn = |s: usize| {
                let line = draws_lines(spec.series_kind(s));
                let painted = live.as_ref().is_some_and(|r| r.painted.get(s).is_some());
                let name = design_of(&spec, s);
                let made = designs.iter().flatten().map(|(_, design, _)| design);
                let under = name.filter(|_| live.as_ref().is_some_and(|r| r.other_paint.get(s).is_none() && r.paints.styles(s, line)));
                let under = under.and_then(|name| made.chain(&self.doc.graph_designs).find(|d| d.name == name));
                let bands = BandForm::of(&spec, &cells, s);
                Drawn { line, bands, design: name.is_some(), painted, under: under.map(|d| d.art.as_ref()) }
            };
            let Some(paints) = series_paints(art, &tags, &drawn, self.cmyk_header, file_unit) else { return false };
            let (paints, shown): (Vec<SeriesPaint>, Vec<(Parts, NearDefault)>) = paints.into_iter().unzip();
            let (mut parts, near): (Vec<Parts>, Vec<NearDefault>) = shown.into_iter().unzip();
            spec.series_paints = paints;
            keep_empty_lines(&mut spec, art, &tags, &mut parts);
            spec.placed = Some(placed);
            spec.placed_art = art.children().and_then(|c| vectorcraft_doc::graph::graph_art_without_type(c));
            if let Some(labels) = live.as_ref().map(|r| r.labels).filter(|labels| labels.any()) {
                if holds_text_slot(art, 0) {
                    if in_mask {
                        return false;
                    }
                    // The labels come from the text document, which the import reads after the art.
                    self.graph_labels.styled.push((art.id, labels));
                } else if !labels.keep(art, &mut spec, &|n| tags.contains_key(&n.id)) {
                    return false;
                }
            }
            if let Some(r) = &live {
                let patterns = FilePatterns { tiles: &self.pattern_tiles, v7: &self.v7_patterns, shown: &self.global_names, space };
                let painted_patterns = &mut self.painted_patterns;
                let mut inks = FileInks { names: &mut self.names, spots: &mut self.spots, patterns, painted_patterns, pattern_unread: false };
                r.paints.keep(&mut spec, &parts, self.cmyk_header, &mut inks);
                pattern_unread = inks.pattern_unread;
            }
            for ((slot, near), parts) in spec.series_paints.iter_mut().zip(near).zip(&parts) {
                near.keep(slot, parts.band);
            }
            place_series_gradients(art, &tags, &spec.series_paints);
            tag_series(art, &tags, &|s| draws_design(&spec, s));
            art.extras_mut().graph = Some(Box::new(spec));
            true
        });
        match designs {
            Some(designs) if attached => {
                if pattern_unread {
                    self.warn(GRAPH_PATTERN_UNREAD);
                }
                for (file_name, d, objects) in designs {
                    // The design keeps this definition's art when a later one replaces the pattern.
                    let pattern = self.global_names.get(Global::Pattern, &file_name);
                    let past_limit = self.pattern_styles_past_limit.contains(pattern);
                    if self.pattern_appearance_left_out.contains(pattern) {
                        self.warn(APPEARANCE_LEFT_OUT);
                    }
                    if past_limit {
                        self.warn(STYLES_PAST_LIMIT);
                    }
                    self.graph_designs.insert(file_name, (d.name.clone(), objects));
                    self.doc.graph_designs.push(d);
                }
            }
            _ => {
                // Plain art draws no copies.
                self.design_copies = copies;
                self.warn(GRAPH_PLAIN);
            }
        }
    }

    /// Set the column and marker designs `r` gives in `spec`, each by the name the document has it by:
    /// the design made from the pattern definition of the name the records give, once for all graphs.
    /// The designs no graph has used so far, each with its name in the file and how many objects a copy
    /// of it makes, the art of its opacity masks included. `None` when the file doesn't define a design,
    /// or its art or the graph's copies of it are past the limits.
    fn designs_used(&mut self, r: &Records, spec: &mut GraphSpec) -> Option<Vec<(String, GraphDesign, usize)>> {
        let mut made: Vec<(String, GraphDesign, usize)> = vec![];
        let mut used: HashMap<Arc<[u8]>, (String, usize)> = HashMap::new();
        for name in r.columns.iter().flatten().map(|c| &c.design).chain(r.markers.iter().flatten()) {
            if used.contains_key(name) {
                continue;
            }
            let file_name = self.names.bytes(name);
            // Two spellings of a name in the file read as one name are one design.
            let known = made.iter().find(|(f, ..)| *f == file_name).map(|(_, d, objects)| (d.name.clone(), *objects));
            let design = match known.or_else(|| self.graph_designs.get(&file_name).cloned()) {
                Some(design) => design,
                None => {
                    (self.doc.graph_designs.len() + made.len() < GraphDesign::MAX).then_some(())?;
                    let (art, objects) = self.built_design(&file_name)?;
                    let base = GraphDesign::clean_name(&file_name)?;
                    let taken: HashSet<&str> = self.doc.graph_designs.iter().chain(made.iter().map(|(_, d, _)| d)).map(|d| d.name.as_str()).collect();
                    let mut shown = base.clone();
                    let mut number = 2;
                    while taken.contains(shown.as_str()) {
                        let suffix = format!(" {number}");
                        shown = base.chars().take(GraphDesign::MAX_NAME - suffix.len()).collect::<String>().trim_end().to_string() + &suffix;
                        number += 1;
                    }
                    made.push((file_name, GraphDesign { name: shown.clone(), art }, objects));
                    (shown, objects)
                }
            };
            used.insert(name.clone(), design);
        }
        let shown = |name: &Arc<[u8]>| used.get(name).map(|(shown, _)| shown.clone());
        spec.series_columns = r
            .columns
            .iter()
            .map(|c| {
                let c = c.as_ref()?;
                Some(ColumnDesign { design: shown(&c.design)?, column_type: c.column_type, each: c.each, fractions: c.fractions })
            })
            .collect();
        spec.series_markers = r.markers.iter().map(|m| shown(m.as_ref()?)).collect();
        // The model's lists end at the last series with a design.
        spec.series_columns.truncate(spec.series_columns.iter().rposition(Option::is_some).map_or(0, |i| i + 1));
        spec.series_markers.truncate(spec.series_markers.iter().rposition(Option::is_some).map_or(0, |i| i + 1));
        let objects: HashMap<&str, usize> = used.values().map(|(shown, objects)| (shown.as_str(), *objects)).collect();
        self.design_copies.take(spec, |name| objects.get(name).copied().unwrap_or(0)).then_some(made)
    }

    /// The graph design art of the pattern the file names `name` and how many objects it holds, the art of
    /// its opacity masks included ([`Self::design_from`]): made once, whether or not the graphs that name
    /// it stay live, since each making counts towards the file's objects. `None` when it makes none.
    fn built_design(&mut self, name: &str) -> Option<(Arc<Node>, usize)> {
        (!self.designs_plain).then_some(())?;
        if let Some(built) = self.built_designs.get(name) {
            return built.clone();
        }
        let (art, tile) = self.design_art.get(name).cloned()?;
        let built = self.design_from(&art, tile).map(|art| {
            let objects = art.count_with_masks();
            (Arc::new(art), objects)
        });
        self.built_designs.insert(name.to_string(), built.clone());
        built
    }

    /// Graph design art made from a pattern definition's art `art` and its tile `tile` (y down), which is
    /// the design's frame: the art's one object, or a group of its objects. Art drawn around another
    /// frame gets the tile as an unpainted rectangle behind it. Returns `None` when the design does not fit.
    fn design_from(&mut self, art: &[Arc<Node>], tile: Rect) -> Option<Node> {
        let objects = art.iter().map(|n| n.count_with_masks()).fold(0, usize::saturating_add);
        // A group around several objects is one more.
        let whole_art = objects.saturating_add(usize::from(art.len() != 1));
        self.design_room(whole_art)?;
        let mut members: Vec<Arc<Node>> = art.iter().map(|n| Arc::new(self.copy_of(&GraphDesign::plain_art(n)))).collect();
        let whole = |members: Vec<Arc<Node>>, id: NodeId| match <[_; 1]>::try_from(members) {
            Ok([alone]) => Arc::unwrap_or_clone(alone),
            Err(members) => Node::group(id, members),
        };
        let id = self.doc.alloc_id();
        let design = whole(members.clone(), id);
        if framed_by(&design, tile) {
            self.nodes += whole_art;
            self.design_objects += whole_art;
            return Some(design);
        }
        // The rectangle is one more, in a group with the art.
        let with_tile = objects.saturating_add(2);
        self.design_room(with_tile)?;
        self.nodes += with_tile;
        self.design_objects += with_tile;
        members.insert(0, Arc::new(Node::path(self.doc.alloc_id(), craft_geom::shapes::rectangle(tile), Appearance::default())));
        Some(whole(members, id)).filter(|design| framed_by(design, tile))
    }

    /// Returns `None` when the design exceeds its object limit or the file has no room for its objects.
    fn design_room(&mut self, objects: usize) -> Option<()> {
        let nodes = self.nodes.saturating_add(objects);
        if nodes > self.node_room.most {
            self.design_past_limit = true;
            return None;
        }
        (objects <= GraphDesign::MAX_NODES).then_some(())?;
        let mut room = self.node_room;
        if let Err(why) = room.check(nodes) {
            self.design_past_limit = true;
            self.warn(&format!("{DRAWN} {why} with its design"));
            return None;
        }
        self.node_room = room;
        Some(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use craft_geom::shapes;
    use vectorcraft_color::Color;
    use vectorcraft_doc::{ColorMode, Dash, FILLED_LINE_OUTLINE_WIDTH, LineCap, LineJoin, StrokeLayer};

    /// The default color of series `i` in an RGB document.
    fn default_series_color(i: usize) -> Color {
        vectorcraft_doc::default_series_color(i, ColorMode::Rgb)
    }

    /// A band 3 points wide.
    const ONE_BAND: BandForm = BandForm { width: 3.0, count: 1, thin_line: false };

    /// The paints of the series of a graph without graph designs, in a file that doesn't say it is a CMYK
    /// document's.
    fn series_paints(art: &Node, tags: &HashMap<NodeId, u32>, line: bool, bands: bool) -> Option<Vec<SeriesPaint>> {
        let drawn = |_: usize| Drawn { line, bands: bands.then_some(ONE_BAND), ..Drawn::default() };
        Some(super::series_paints(art, tags, &drawn, false, 1.0)?.into_iter().map(|(slot, _)| slot).collect())
    }

    /// Only in a CMYK document's file is a mark outlined in a thin rich black a band, whose outline is
    /// not the series' stroke.
    #[test]
    fn a_thin_rich_black_outline_is_a_bands_in_cmyk_documents_alone() {
        let red = Paint::solid(Color::rgb(1.0, 0.0, 0.0));
        let rich = Paint::solid(Color::cmyk(0.75, 0.68, 0.67, 0.9));
        let marks = art(Appearance::basic(red, rich.clone(), FILLED_LINE_OUTLINE_WIDTH), |_| {});
        let tags = HashMap::from([(NodeId(2), 0)]);
        let bands = |_: usize| Drawn { line: true, bands: Some(ONE_BAND), ..Drawn::default() };
        let stroke = |cmyk: bool| super::series_paints(&marks, &tags, &bands, cmyk, 1.0).expect("one mark")[0].0.stroke.clone();
        assert_eq!((stroke(true), stroke(false)), (None, Some(rich)));
    }

    /// A graph's art: one series group (id 2) holding one mark painted `ap`, the group changed by
    /// `group`.
    fn art(ap: Appearance, group: impl Fn(&mut Node)) -> Node {
        let mark = Arc::new(Node::path(NodeId(3), shapes::rectangle(Rect::new(0.0, 0.0, 10.0, 10.0)), ap));
        let mut series = Node::group(NodeId(2), vec![mark]);
        group(&mut series);
        Node::group(NodeId(1), vec![Arc::new(series)])
    }

    /// A series whose mark has two fills has no one paint, so the graph can't draw it again.
    #[test]
    fn a_series_mark_with_two_fills_has_no_series_paint() {
        let red = Paint::solid(Color::rgb(1.0, 0.0, 0.0));
        let one = Appearance::basic(red.clone(), Paint::None, 0.0);
        let mut two = one.clone();
        two.items.extend(one.items.iter().find(|i| i.is_fill()).cloned());
        let tags = HashMap::from([(NodeId(2), 0)]);
        let kept = series_paints(&art(one, |_| {}), &tags, false, false).expect("one fill");
        assert_eq!((kept[0].fill.as_ref(), kept[0].stroke.as_ref()), (Some(&red), Some(&Paint::None)));
        assert!(series_paints(&art(two, |_| {}), &tags, false, false).is_none());
    }

    /// A series whose mark has an effect, on the object or on a fill, shown or hidden, isn't drawn again so.
    #[test]
    fn a_series_mark_with_an_effect_has_no_series_paint() {
        let plain = Appearance::basic(Paint::solid(Color::rgb(1.0, 0.0, 0.0)), Paint::None, 0.0);
        // A hidden fill beside the mark's own.
        let mut unseen = plain.items.iter().find(|i| i.is_fill()).cloned().expect("a fill");
        if let AppearanceItem::Fill(f) = &mut unseen {
            f.visible = false;
        }
        let beside = |hidden: AppearanceItem| {
            let mut mark = plain.clone();
            mark.items.push(hidden);
            mark
        };
        let tags = HashMap::from([(NodeId(2), 0)]);
        assert!(series_paints(&art(plain.clone(), |_| {}), &tags, false, false).is_some());
        assert!(series_paints(&art(beside(unseen.clone()), |_| {}), &tags, false, false).is_some(), "a hidden fill without an effect");
        for (id, params) in [
            ("warp.arc", serde_json::json!({"bend": 40.0})),
            ("path.offsetPath", serde_json::json!({"offset": 3.0})),
            ("distort.zigZag", serde_json::json!({"size": 3.0})),
            ("stylize.dropShadow", serde_json::json!({})),
        ] {
            let effect = vectorcraft_doc::Effect { id: id.into(), params, visible: true };
            let (mut object, mut fill) = (plain.clone(), plain.clone());
            object.effects.push(effect.clone());
            for item in fill.items.iter_mut().filter(|i| i.is_fill()) {
                item.effects_mut().push(effect.clone());
            }
            assert!(series_paints(&art(object, |_| {}), &tags, false, false).is_none(), "{id} on the object");
            assert!(series_paints(&art(fill, |_| {}), &tags, false, false).is_none(), "{id} on the fill");
            let mut hidden = unseen.clone();
            hidden.effects_mut().push(effect);
            assert!(series_paints(&art(beside(hidden), |_| {}), &tags, false, false).is_none(), "{id} on a hidden fill");
        }
    }

    /// With filled lines, a band's thin black outline is not the series' stroke: its markers' stroke
    /// is, and with unstroked markers or none the series keeps no stroke. A band outlined otherwise
    /// than its markers has no one stroke.
    #[test]
    fn a_filled_line_bands_outline_is_not_its_series_stroke() {
        let red = Paint::solid(Color::rgb(1.0, 0.0, 0.0));
        let series = |band: Appearance, marker: Appearance| {
            let band = Arc::new(Node::path(NodeId(3), shapes::rectangle(Rect::new(0.0, 0.0, 50.0, 3.0)), band));
            let marker = Arc::new(Node::path(NodeId(4), shapes::rectangle(Rect::new(0.0, 0.0, 5.0, 5.0)), marker));
            Node::group(NodeId(1), vec![Arc::new(Node::group(NodeId(2), vec![band, marker]))])
        };
        let tags = HashMap::from([(NodeId(2), 0)]);
        let outlined = Appearance::basic(red.clone(), Paint::solid(Color::cmyk(0.0, 0.0, 0.0, 1.0)), FILLED_LINE_OUTLINE_WIDTH);
        let marker = Appearance::basic(red.clone(), Paint::None, 0.0);
        let kept = series_paints(&series(outlined.clone(), marker.clone()), &tags, true, true).expect("a band and a marker");
        assert_eq!((kept[0].fill.as_ref(), kept[0].stroke.as_ref(), kept[0].stroke_width), (Some(&red), None, None));
        let blue = Paint::solid(Color::rgb(0.0, 0.0, 1.0));
        let stroked = Appearance::basic(red.clone(), blue.clone(), 2.0);
        let kept = series_paints(&series(outlined.clone(), stroked), &tags, true, true).expect("a band and a stroked marker");
        assert_eq!((kept[0].stroke.as_ref(), kept[0].stroke_width), (Some(&blue), Some(2.0)));
        let bands_only = Node::group(
            NodeId(1),
            vec![Arc::new(Node::group(
                NodeId(2),
                vec![Arc::new(Node::path(NodeId(3), shapes::rectangle(Rect::new(0.0, 0.0, 50.0, 3.0)), outlined.clone()))],
            ))],
        );
        let kept = series_paints(&bands_only, &tags, true, true).expect("a band alone");
        assert_eq!((kept[0].stroke.as_ref(), kept[0].stroke_width), (None, None), "a band alone");
        // A band as long as it is wide is a square, and still a band: its outline is not the series' stroke.
        let square_band = |marker: Appearance| {
            let band = Arc::new(Node::path(NodeId(3), shapes::rectangle(Rect::new(0.0, 0.0, 3.0, 3.0)), outlined.clone()));
            let marker = Arc::new(Node::path(NodeId(4), shapes::rectangle(Rect::new(10.0, 0.0, 15.0, 5.0)), marker));
            Node::group(NodeId(1), vec![Arc::new(Node::group(NodeId(2), vec![band, marker]))])
        };
        let kept = series_paints(&square_band(marker.clone()), &tags, true, true).expect("a square band and a marker");
        assert_eq!((kept[0].stroke.as_ref(), kept[0].stroke_width), (None, None), "a square band");
        assert!(series_paints(&series(outlined, marker.clone()), &tags, true, false).is_none(), "lines not filled");
        let thick = Appearance::basic(red.clone(), Paint::solid(Color::BLACK), 1.0);
        assert!(series_paints(&series(thick, marker), &tags, true, true).is_none(), "a 1 pt outline");
        // A band outlined as its markers are stroked is drawn again with the thin black outline.
        assert!(series_paints(&series(stroked_like(&blue), stroked_like(&blue)), &tags, true, true).is_none(), "a band outlined in blue");
    }

    /// A line graph's series whose lines are in the series' default color and 1 pt wide, beside
    /// markers without a stroke, keeps no stroke: the graph draws both so by default. A 1 pt line of
    /// another color or line style, or one whose miter limit cuts off a corner the graph draws pointed, is the
    /// series' stroke without a weight, which the graph draws on the line alone. A line of another weight, or a
    /// marker with a stroke of its own, has no one stroke.
    #[test]
    fn a_default_line_beside_unstroked_markers_keeps_no_stroke() {
        let blue = Paint::solid(Color::rgb(0.0, 0.0, 1.0));
        let marker = Appearance::basic(blue.clone(), Paint::None, 0.0);
        // The lines turn at the middle point of three.
        let mut bent = kurbo::BezPath::new();
        bent.move_to((0.0, 0.0));
        bent.line_to((50.0, 20.0));
        bent.line_to((100.0, 0.0));
        let bent = craft_geom::PathData::from_bezpath(&bent);
        // The second series of two: its default color isn't black.
        let kept = |line: Appearance, marker: &Appearance| {
            let series = |group: u64, line: &Appearance| {
                let line = Node::path(NodeId(group + 1), bent.clone(), line.clone());
                let marker = Node::path(NodeId(group + 2), shapes::rectangle(Rect::new(0.0, 0.0, 5.0, 5.0)), marker.clone());
                Arc::new(Node::group(NodeId(group), vec![Arc::new(line), Arc::new(marker)]))
            };
            let first = Appearance::basic(Paint::None, Paint::solid(default_series_color(0)), 1.0);
            let marks = Node::group(NodeId(1), vec![series(10, &first), series(20, &line)]);
            series_paints(&marks, &HashMap::from([(NodeId(10), 0), (NodeId(20), 1)]), true, false)
        };
        let line = |color: Color, width: f64| Appearance::basic(Paint::None, Paint::solid(color), width);
        let paints = kept(line(default_series_color(1), 1.0), &marker).expect("a default line");
        assert_eq!(paints.len(), 2);
        for p in &paints {
            assert_eq!((p.fill.as_ref(), p.stroke.as_ref(), p.stroke_width), (Some(&blue), None, None));
        }
        let ink = kept(line(vectorcraft_doc::default_series_color(1, ColorMode::Cmyk), 1.0), &marker).expect("the default color in black ink");
        assert_eq!((ink[1].stroke.as_ref(), ink[1].stroke_width), (None, None));
        assert!(kept(line(default_series_color(1), 2.0), &marker).is_none(), "2 pt wide");
        let mitered = |limit: f64| {
            let mut line = line(default_series_color(1), 1.0);
            line.stroke_mut().expect("a stroke").miter_limit = limit;
            line
        };
        let mut dashed = line(default_series_color(1), 1.0);
        let dash = Some(Dash { pattern: vec![4.0, 2.0], offset: 0.0, align_corners: false });
        dashed.stroke_mut().expect("a stroke").dash.clone_from(&dash);
        let mut round = line(default_series_color(1), 1.0);
        round.stroke_mut().expect("a stroke").cap = LineCap::Round;
        for (what, line, color, style) in [
            ("the first series' color", line(default_series_color(0), 1.0), 0, None),
            ("dashed", dashed, 1, Some(SeriesStrokeStyle { dash, ..SeriesStrokeStyle::default() })),
            ("round caps", round, 1, Some(SeriesStrokeStyle { cap: LineCap::Round, ..SeriesStrokeStyle::default() })),
            ("a miter limit that cuts off the corner", mitered(1.0), 1, Some(SeriesStrokeStyle { miter_limit: 1.0, ..SeriesStrokeStyle::default() })),
        ] {
            let paints = kept(line, &marker).unwrap_or_else(|| panic!("{what}"));
            let slot = &paints[1];
            let stroke = Paint::solid(default_series_color(color));
            assert_eq!((slot.stroke.as_ref(), slot.stroke_width, slot.stroke_style.as_ref()), (Some(&stroke), None, style.as_ref()), "{what}");
        }
        let paints = kept(mitered(4.0), &marker).expect("a miter limit that leaves the corner pointed");
        assert_eq!((paints[1].stroke.as_ref(), paints[1].stroke_width), (None, None), "a miter limit of 4");
        let stroked = Appearance::basic(blue.clone(), blue.clone(), 1.0);
        assert!(kept(line(default_series_color(1), 1.0), &stroked).is_none(), "a stroked marker");
    }

    /// A red mark stroked 2 pt in `paint`.
    fn stroked_like(paint: &Paint) -> Appearance {
        Appearance::basic(Paint::solid(Color::rgb(1.0, 0.0, 0.0)), paint.clone(), 2.0)
    }

    /// A graph's art: one series group (id 2) holding a mark for each of `strokes`, a red 5 pt square with that stroke or
    /// none.
    fn stroked_marks(strokes: &[Option<StrokeLayer>]) -> Node {
        let marks = (3u32..).zip(strokes).map(|(id, stroke)| {
            let mut ap = Appearance::basic(Paint::solid(Color::rgb(1.0, 0.0, 0.0)), Paint::None, 0.0);
            ap.items.retain(AppearanceItem::is_fill);
            ap.items.extend(stroke.clone().map(AppearanceItem::Stroke));
            Arc::new(Node::path(NodeId(u64::from(id)), shapes::rectangle(Rect::new(0.0, 0.0, 5.0, 5.0)), ap))
        });
        Node::group(NodeId(1), vec![Arc::new(Node::group(NodeId(2), marks.collect()))])
    }

    /// Marks that share a stroke setting a series keeps no value for have no series paint: the graph would draw them again
    /// without it.
    #[test]
    fn marks_with_a_setting_a_series_does_not_keep_have_no_series_paint() {
        use vectorcraft_color::{Gradient, GradientKind, GradientPaint, GradientStop};
        use vectorcraft_doc::{Arrowhead, StrokeAlign, StrokeGradientMode, WidthProfile};
        let tags = HashMap::from([(NodeId(2), 0)]);
        let kept = |art: &Node| series_paints(art, &tags, false, false).is_some();
        let stroke = |change: &dyn Fn(&mut StrokeLayer)| {
            let mut st = StrokeLayer::new(Paint::solid(Color::rgb(0.0, 0.0, 1.0)), 2.0);
            change(&mut st);
            kept(&stroked_marks(&[Some(st.clone()), Some(st)]))
        };
        let gradient = |st: &mut StrokeLayer, mode: StrokeGradientMode| {
            let stops = vec![GradientStop::new(0.0, Color::BLACK), GradientStop::new(1.0, Color::WHITE)];
            st.paint = Paint::Gradient(Box::new(GradientPaint::new(Gradient::new(GradientKind::Linear, stops))));
            st.gradient_mode = mode;
        };
        assert!(stroke(&|_| {}), "a plain stroke");
        assert!(stroke(&|st| gradient(st, StrokeGradientMode::Within)), "a gradient within the stroke");
        assert!(!stroke(&|st| gradient(st, StrokeGradientMode::Along)), "a gradient along the stroke");
        assert!(!stroke(&|st| gradient(st, StrokeGradientMode::Across)), "a gradient across the stroke");
        assert!(!stroke(&|st| st.align = StrokeAlign::Inside), "a stroke inside its path");
        assert!(!stroke(&|st| st.start_arrow = Some(Arrowhead::Triangle)), "a start arrowhead");
        assert!(!stroke(&|st| st.end_arrow = Some(Arrowhead::Triangle)), "an end arrowhead");
        assert!(!stroke(&|st| st.profile = Some(WidthProfile { points: vec![(0.0, 1.0, 1.0), (1.0, 0.0, 0.0)] })), "a width profile");
        assert!(!stroke(&|st| st.brush = Some("Charcoal".into())), "a brush");
    }

    /// A series keeps the overprint of its marks' fills and strokes when they all have it, each kind of row on its own.
    /// Marks that overprint beside marks that don't have no series paint.
    #[test]
    fn a_series_keeps_the_overprint_its_marks_share() {
        let tags = HashMap::from([(NodeId(2), 0)]);
        let read = |marks: [(bool, bool); 2]| {
            let mut art = stroked_marks(
                &marks.map(|(_, stroke)| Some(StrokeLayer { overprint: stroke, ..StrokeLayer::new(Paint::solid(Color::rgb(0.0, 0.0, 1.0)), 2.0) })),
            );
            let group = Arc::make_mut(&mut art.children_mut().unwrap()[0]);
            for (mark, (fill, _)) in group.children_mut().unwrap().iter_mut().zip(marks) {
                *Arc::make_mut(mark).appearance.items[0].overprint_mut() = fill;
            }
            series_paints(&art, &tags, false, false).map(|paints| (paints[0].fill_overprint, paints[0].stroke_overprint))
        };
        assert_eq!(read([(false, false); 2]), Some((false, false)));
        assert_eq!(read([(true, false); 2]), Some((true, false)), "overprinting fills");
        assert_eq!(read([(false, true); 2]), Some((false, true)), "overprinting strokes");
        assert_eq!(read([(true, true); 2]), Some((true, true)), "both");
        assert_eq!(read([(true, false), (false, false)]), None, "one overprinting fill of two");
        assert_eq!(read([(false, false), (false, true)]), None, "one overprinting stroke of two");
    }

    /// With filled lines, the series keeps the overprint of the markers' strokes, and that of the bands' outlines apart
    /// from it when they differ.
    #[test]
    fn a_series_keeps_the_overprint_of_its_band_and_of_its_markers() {
        let tags = HashMap::from([(NodeId(2), 0)]);
        let red = || Paint::solid(Color::rgb(1.0, 0.0, 0.0));
        let read = |outline: bool, marker: bool| {
            let mut band = Appearance::basic(red(), Paint::solid(Color::BLACK), FILLED_LINE_OUTLINE_WIDTH);
            let mut square = Appearance::basic(red(), Paint::solid(Color::rgb(0.0, 0.0, 1.0)), 2.0);
            for (ap, on) in [(&mut band, outline), (&mut square, marker)] {
                *ap.items.iter_mut().find(|it| !it.is_fill()).unwrap().overprint_mut() = on;
            }
            let marks = vec![
                Arc::new(Node::path(NodeId(3), shapes::rectangle(Rect::new(0.0, 0.0, 50.0, 3.0)), band)),
                Arc::new(Node::path(NodeId(4), shapes::rectangle(Rect::new(0.0, 0.0, 5.0, 5.0)), square)),
            ];
            let art = Node::group(NodeId(1), vec![Arc::new(Node::group(NodeId(2), marks))]);
            series_paints(&art, &tags, true, true).map(|paints| (paints[0].stroke_overprint, paints[0].band_overprint))
        };
        assert_eq!(read(false, false), Some((false, None)));
        assert_eq!(read(true, true), Some((true, None)));
        assert_eq!(read(true, false), Some((false, Some(true))), "only the band's outline overprints");
        assert_eq!(read(false, true), Some((true, Some(false))), "only the marker's stroke overprints");
    }

    /// A series keeps the caps, joins, miter limit and dashes its marks share. Marks that differ in one of them have no
    /// one stroke.
    #[test]
    fn a_series_keeps_the_caps_joins_miter_limit_and_dashes_its_marks_share() {
        let tags = HashMap::from([(NodeId(2), 0)]);
        let plain = StrokeLayer::new(Paint::solid(Color::rgb(0.0, 0.0, 1.0)), 2.0);
        let dash = Some(Dash { pattern: vec![6.0, 3.0], offset: 1.0, align_corners: false });
        let look = StrokeLayer { cap: LineCap::Round, join: LineJoin::Bevel, miter_limit: 4.0, dash: dash.clone(), ..plain.clone() };
        let kept = |strokes: &[&StrokeLayer]| {
            let strokes: Vec<_> = strokes.iter().map(|s| Some((*s).clone())).collect();
            series_paints(&stroked_marks(&strokes), &tags, false, false).map(|k| k[0].clone())
        };
        let slot = kept(&[&look, &look]).expect("marks stroked alike");
        assert_eq!((slot.stroke.as_ref(), slot.stroke_width), (Some(&plain.paint), Some(2.0)));
        assert_eq!(slot.stroke_style, Some(SeriesStrokeStyle { cap: LineCap::Round, join: LineJoin::Bevel, miter_limit: 4.0, dash: dash.clone() }));
        assert_eq!(kept(&[&plain, &plain]).expect("plain marks").stroke_style, None, "the default style is not stored");
        for (what, other) in [
            ("caps", StrokeLayer { cap: LineCap::Butt, ..look.clone() }),
            ("joins", StrokeLayer { join: LineJoin::Round, ..look.clone() }),
            ("miter limit", StrokeLayer { miter_limit: 5.0, ..look.clone() }),
            ("dashes", StrokeLayer { dash: None, ..look.clone() }),
        ] {
            assert!(kept(&[&look, &other]).is_none(), "marks with other {what}");
        }
        for (count, held) in [(64, true), (65, false)] {
            let dashed = StrokeLayer { dash: Some(Dash { pattern: vec![1.0; count], offset: 0.0, align_corners: false }), ..plain.clone() };
            assert_eq!(kept(&[&dashed, &dashed]).is_some(), held, "dashes of {count} lengths");
        }
    }

    /// Marks without a stroke keep an empty stroke in a graph without lines, whose own outline would show otherwise. In a
    /// line graph, a series of such marks alone keeps no stroke, so its line is the graph's own.
    #[test]
    fn a_line_graph_series_of_unstroked_marks_keeps_no_stroke() {
        let tags = HashMap::from([(NodeId(2), 0)]);
        let marks = stroked_marks(&[None, None]);
        let columns = series_paints(&marks, &tags, false, false).expect("columns");
        assert_eq!((columns[0].stroke.as_ref(), columns[0].stroke_width), (Some(&Paint::None), None));
        let line = series_paints(&marks, &tags, true, false).expect("a line graph's markers");
        assert_eq!((line[0].stroke.as_ref(), line[0].stroke_width), (None, None));
        assert!(line[0].fill.is_some());
    }

    /// A band whose outline is dashed would be drawn again without its dashes, so the series is not kept.
    #[test]
    fn a_filled_line_band_with_a_dashed_outline_has_no_series_paint() {
        let tags = HashMap::from([(NodeId(2), 0)]);
        let outline = StrokeLayer::new(Paint::solid(Color::BLACK), FILLED_LINE_OUTLINE_WIDTH);
        assert!(series_paints(&stroked_marks(&[Some(outline.clone())]), &tags, true, true).is_some(), "a solid outline");
        let dash = Some(Dash { pattern: vec![1.0], offset: 0.0, align_corners: false });
        assert!(series_paints(&stroked_marks(&[Some(StrokeLayer { dash, ..outline })]), &tags, true, true).is_none(), "a dashed outline");
    }

    /// Nor is a series whose band has caps, joins or a miter limit that the graph wouldn't draw its outline with. A
    /// limit that cuts off no corner of the band is no difference.
    #[test]
    fn a_filled_line_band_outlined_in_another_line_style_has_no_series_paint() {
        let tags = HashMap::from([(NodeId(2), 0)]);
        let outline = StrokeLayer::new(Paint::solid(Color::BLACK), FILLED_LINE_OUTLINE_WIDTH);
        for (what, style, held) in [
            ("round caps", StrokeLayer { cap: LineCap::Round, ..outline.clone() }, false),
            ("bevel joins", StrokeLayer { join: LineJoin::Bevel, ..outline.clone() }, false),
            ("a miter limit of 1", StrokeLayer { miter_limit: 1.0, ..outline.clone() }, false),
            ("a miter limit of 4", StrokeLayer { miter_limit: 4.0, ..outline }, true),
        ] {
            assert_eq!(series_paints(&stroked_marks(&[Some(style)]), &tags, true, true).is_some(), held, "{what}");
        }
    }

    /// Inks near the default color go into what the records leave without paint: nothing beside a stroke that they give,
    /// no fill beside a fill of the bands, and no stroke for a thin line beside bands.
    #[test]
    fn inks_near_the_default_color_are_kept_where_the_records_give_no_paint() {
        let [fill, line, red] = [[0.5, 0.0, 0.0], [0.0, 0.5, 0.0], [1.0, 0.0, 0.0]].map(|[r, g, b]| Paint::solid(Color::rgb(r, g, b)));
        let none = SeriesPaint::default;
        let both = SeriesPaint { fill: Some(fill.clone()), stroke: Some(line.clone()), ..none() };
        let stroked = SeriesPaint { stroke: Some(red.clone()), ..none() };
        let filled = SeriesPaint { fill: Some(red.clone()), ..none() };
        let band_filled = SeriesPaint { band_fill: Some(red.clone()), ..none() };
        for (what, records, bands, want) in [
            ("no paint", none(), false, both),
            ("no paint, beside bands", none(), true, SeriesPaint { fill: Some(fill.clone()), ..none() }),
            ("a stroke", stroked.clone(), false, stroked),
            ("a fill", filled.clone(), false, SeriesPaint { stroke: Some(line.clone()), ..filled }),
            ("a fill of the bands", band_filled.clone(), true, band_filled),
        ] {
            let mut slot = records;
            NearDefault { fill: Some(fill.clone()), line: Some(line.clone()) }.keep(&mut slot, bands);
            assert_eq!(slot, want, "{what}");
        }
    }

    /// A series group that is hidden, see-through or in another blending mode is not drawn again so.
    #[test]
    fn a_series_group_drawn_otherwise_has_no_series_paint() {
        let ap = || Appearance::basic(Paint::solid(Color::rgb(1.0, 0.0, 0.0)), Paint::None, 0.0);
        let tags = HashMap::from([(NodeId(2), 0)]);
        assert!(series_paints(&art(ap(), |g| g.visible = false), &tags, false, false).is_none(), "hidden");
        assert!(series_paints(&art(ap(), |g| g.opacity = 0.5), &tags, false, false).is_none(), "50% opaque");
        assert!(series_paints(&art(ap(), |g| g.blend = BlendMode::Multiply), &tags, false, false).is_none(), "Multiply");
    }
}
