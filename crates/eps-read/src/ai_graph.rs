//! A live graph's records, which the legacy `.ai` writer and the editing data writer (`legacy_ai` and
//! `ai_editing` of `vectorcraft-eps`) both write around a graph's group (Adobe Illustrator File Format
//! Specification, version 7.0, §17 and appendix A): `%_Gs`, the functional records on `%_` lines
//! (`Gb`, `Gy`, `Gd`, three `Ga` … `GA` axes, `Gz`, `Gc` cells and `GC`, then `Gt` … `GT` with a
//! customization for each graph design, for each series of another type or on another axis than the
//! graph's style gives, for the paint of the axis lines, for the character style of the graph's
//! labels, and for each series painted otherwise than the graph draws it by default ([`series`])), the
//! drawn art in one group
//! with each series' group followed by `%_2 column 0 axis Go`, then `%_GS`. The setup holds each
//! design's art as a pattern definition.
//!
//! A graph is written so only when the `.ai` reader (`import::ai::read::graph`) reads every record
//! back as the same graph: one of the six graph types it reads (grouped and stacked column, line,
//! pie, scatter, area), its series of that type or of one that combines with it, the settings it
//! keeps, a table it holds, axis lines painted with one solid line, labels drawn in the character
//! styles it keeps for them ([`labels`]), and drawn art it attaches the graph
//! to (each series' group a direct member of the graph's, of paths painted with one fill or none and one
//! plain line, of one color, pattern or gradient the file holds as it is ([`inks`]), or for a line or
//! scatter graph with a 1 pt line beside marks without one, or with bands in a fill of their own beside marks
//! in the series' default color ([`marks`]), and the plot's bottom edge,
//! or the line at the zero of its value scale ([`Plot`]), and the edges of its value axes ([`axis_edges`])
//! drawn as stroked lines or, for a pie graph, the wedges of its pies), and column and marker designs
//! whose art a definition holds: groups that only group, guides, and paths of one subpath with one solid
//! fill and one plain line at most. A design comes back as those guides and paths, in one group,
//! without the names of its objects. Any other graph is written as its art, with a warning.
//!
//! A graph's value axes are given by the axis its series are measured against (`Gy`'s `whichAxis`) and by
//! `useBothAxis` (`Gd`), which has the axis without series show the other one's values (the
//! specification's appendix A). What the specification leaves open is VectorCraft's own rule: `useBothAxis`
//! gives a graph with every series on one axis its value axis on both sides, it shares the values alone and
//! not the tick marks or the text beside the numbers, and the set values of an axis that isn't shown are
//! kept with the graph.

mod designs;
mod inks;
mod labels;
mod marks;
mod series;

use std::collections::{HashMap, HashSet};
use std::f64::consts::{FRAC_PI_2, PI, TAU};
use std::fmt::Write;

use craft_geom::{Affine, PathData, Rect, SubPath};
use kurbo::{ParamCurve, PathSeg, Point, Shape, Vec2};
use vectorcraft_color::{BlendMode, Color, GradientKind, Paint};
use vectorcraft_doc::{
    Appearance, AppearanceItem, CharStyle, ColorMode, DEFAULT_FILLED_LINE_WIDTH, Dash, Document, FILLED_LINE_OUTLINE_WIDTH, FillLayer, GraphKind,
    GraphSpec, LabelRows, LabelStyles, LineCap, LineJoin, MAX_GRAPH_CATEGORIES, MAX_GRAPH_SERIES, MIN_FILLED_LINE_WIDTH, Node, NodeId, NodeKind,
    PiePosition, PieSort, SERIES_LINE_WIDTH, SeriesPaint, SeriesStrokeStyle, StrokeAlign, StrokeLayer, TextObject, TickLength, ValueAxisSide,
    default_series_color,
    graph::{graph_art_without_type, scale::zero_fraction},
    stroke_geometry::{aligned_width, ends_closed},
};

pub(crate) use self::designs::{Copies, copies_in_own_paint, design_of, draws_design, framed_by};
pub use self::designs::{Designs, definition, pattern_placement};
pub use self::inks::{EditingForm, series_patterns};
pub(crate) use self::inks::{SeriesInks, place_as_kept};
pub(crate) use self::labels::{CATEGORIES, LEGEND, PerKind, VALUES, drawn_styles};
pub(crate) use self::marks::{BandForm, DrawnPaint, Overprints, SeriesForm, SeriesMarks, SeriesStroke, keep_band_fill};
pub(crate) use self::series::{MAX_CUSTOMIZATIONS, MAX_SWATCH_NAME, default_look, default_series_fill};
use crate::ai_ops::{as_written, in_mode, paint_in_mode, plain_stroke};
use crate::ps;

/// Most cells of a graph's table, its label row and column included.
const MAX_CELLS: usize = 2_600_000;

/// Longest cell string, in bytes (appendix A, `Gc`).
const MAX_CELL_TEXT: usize = 255;

/// Most characters of the text before or after a value axis' numbers (appendix A, `Ga`, `GA`).
const MAX_AFFIX: usize = 9;

/// Most tick marks per division the reader keeps.
const MAX_TICK_MARKS: usize = 20;

/// Most divisions of a value axis with set values the reader keeps.
const MAX_DIVISIONS: usize = 100;

/// How far an axis line may be from the plot's edge, in points.
const EDGE: f64 = 0.01;

/// How far apart the centers, or the radii, of one pie's wedges may be, in points: the coordinates of
/// a file's paths are rounded.
const SAME_PIE: f64 = 0.05;

/// How far a pie's center may be from where the graph draws it, as a part of its row's share of the
/// plot's width across and of the plot's height down. VectorCraft's own limit.
const PIE_PLACE: f64 = 0.05;

/// Most values one `Gc` takes.
const CELLS_PER_RECORD: usize = 15;

/// Widest `lineShapeWidth` the records give, in points (appendix A, `Gy`).
const MAX_LINE_WIDTH: f64 = 100.0;

/// The most a rich black shows of a display channel, uncalibrated ([`outlines_band`]).
const RICH_BLACK: f32 = 0.05;

/// The most a color read from a CMYK document's file may show off a series' default color in a channel
/// and be taken as it ([`cmyk_default`]).
pub(crate) const NEAR_DEFAULT: f32 = 0.05;

/// The last line of a graph's customizations.
const END_CUSTOM: &str = "%_GT\n";

/// The warning for series gradients that follow redrawn marks differently after reopening.
pub const SERIES_GRADIENT_ANCHORING: &str = "reopening this file changes how some graph series gradients follow marks when data edits redraw them";

/// A graph's records: what goes before its group (`%_Gs` to `%_GC`, or to `%_GT` with customizations),
/// and the `Go` line that follows each series' group, by the group's id. `%_GS` follows the group.
pub struct Records {
    /// The lines before the graph's group.
    pub head: String,
    /// The `Go` line after each series' group, by the group's id.
    pub tags: HashMap<NodeId, String>,
    /// The graph designs the records name, each once: the setup holds their definitions
    /// ([`definition`]).
    pub designs: Vec<String>,
    /// The pattern paints the graph's series are drawn in, each once, whose patterns the setup defines too: in the
    /// version 7 form as the designs are, from [`Designs::pattern`], placed by [`pattern_placement`].
    pub patterns: Vec<Paint>,
    /// The graph records leave out a fill or stroke the graph keeps for a series.
    pub paint_left_out: bool,
    /// A series gradient changes how its placement follows a redrawn mark on reopen.
    pub gradient_anchoring_changes: bool,
    /// The paint and weight of the axis lines and tick marks of a graph that keeps one for them, and
    /// whether its bottom axis is a value axis: [`Self::paint_axes`] adds its customizations.
    axis_line: Option<(Paint, f64, bool)>,
    /// The character styles the graph keeps for its labels: [`Self::style_labels`] adds their customizations.
    labels: Option<labels::Kept>,
    /// The paint the graph keeps for its series: [`Self::paint_series`] adds their customizations.
    series: Vec<series::SeriesLook>,
    /// The copies the file's graphs had taken before this one took its own ([`Designs::give_back`]).
    copies_before: Copies,
}

impl Records {
    /// Add the customizations that paint the graph's axes, when it keeps a paint for them: for each axis
    /// (`Gi`) its main line (`Gx`'s target 10 for the category axis, 17 for a value axis) and every tick
    /// mark on it (23) get the stroke `color` gives the operators of, in its weight (`w`), and no fill
    /// (`Gf`, `1 Gp`).
    pub fn paint_axes(&mut self, color: impl FnOnce(&Paint) -> String) {
        let Some((paint, width, scatter)) = self.axis_line.take() else { return };
        self.open_customizations();
        let set = color(&paint);
        for line in set.lines() {
            let _ = writeln!(self.head, "%_{line}");
        }
        let _ = writeln!(self.head, "%_{} w\n%_0 1 0 {} 0 Gf\n%_1 Gp", real(width), ink_style(&set));
        for (axis, main) in [(1, if scatter { 17 } else { 10 }), (2, 17), (4, 17)] {
            let _ = writeln!(self.head, "%_{axis} Gi\n%_{main} 0 Gx\n%_GX\n%_23 0 Gx\n%_GX");
        }
        self.head.push_str(END_CUSTOM);
    }

    /// Leave the list of customizations open for more, or start it. [`END_CUSTOM`] ends it.
    fn open_customizations(&mut self) {
        if self.head.ends_with(END_CUSTOM) {
            self.head.truncate(self.head.len() - END_CUSTOM.len());
        } else {
            self.head.push_str("%_2 Gt\n");
        }
    }
}

/// `Gf`'s `fillStyle` or `strokeStyle` of the paint that the operators `ops` set: 0 black or white, 1 process, 2 pattern,
/// 3 custom color.
fn ink_style(ops: &str) -> u8 {
    match ops.split_whitespace().next_back() {
        Some("g" | "G") => 0,
        Some("k" | "K" | "Xa" | "XA") => 1,
        Some("p" | "P") => 2,
        _ => 3,
    }
}

/// Whether the wedges of pie graph `n`, or the axis lines of another graph on the edges of its plot in `axes`, are
/// where the reader takes them to be: `children` are the graph's parts, and `series` how many series it has.
fn drawn_where_read(n: &Node, children: &[std::sync::Arc<Node>], g: &GraphSpec, (axes, series): (Option<(Plot, Edges)>, usize)) -> bool {
    let Some(axes) = axes else {
        let groups = children.iter().filter_map(|c| Some((usize::try_from(c.extras().series_index?).ok()?, &**c)));
        return unmoved(n, g) && pie_layout(groups, g) == Some((g.pie_position, g.pie_sort));
    };
    let r = g.rect;
    let in_series = |c: &Node| c.extras().series_index.is_some();
    // Lines on each side of the plot are on its edges after half a turn too, which the records don't give.
    g.angle.abs() < 90.0
        && draws_axes(n, axes, &in_series)
        && !draws_any(n, r, edges_without_axis(g, series), &in_series)
        && n.geometric_bounds()
            .is_some_and(|placed| r.x0 >= placed.x0 - EDGE && r.y0 >= placed.y0 - EDGE && r.x1 <= placed.x1 + EDGE && r.y1 <= placed.y1 + EDGE)
}

/// The line that ends a graph's records, after its group.
pub const END: &str = "%_GS";

/// The records of graph `n` (a group holding [`vectorcraft_doc::NodeExtras::graph`]), its art written
/// through `to_art` and its graph designs those of `designs`; `None` when the reader would not read
/// them back as the same graph. They take the graph's copies of its designs from what the file's graphs
/// may draw: a writer that doesn't use them gives those back ([`Designs::give_back`]). `form`: what the
/// editing data, which keeps the art's opacity, writes of `n` as it is; `None` for the version 7 form.
/// `cmyk`: the file says it is a CMYK document's, so its colors are in CMYK ([`in_mode`]).
pub fn records(n: &Node, to_art: Affine, cmyk: bool, designs: &mut Designs, form: Option<&EditingForm>) -> Option<Records> {
    let kept_instances = form.map(|f| &f.kept_instances);
    let g = n.extras().graph.as_deref()?;
    let NodeKind::Group { children, clip: false } = &n.kind else { return None };
    (n.visible && n.extras().mask.is_none() && all_shown(n)).then_some(())?;
    let ty = kind_code(g.kind)?;
    let cmyk = cmyk.then(|| designs.document());
    let labels = settings_kept(g, cmyk).then(|| labels::kept(n, g)).flatten()?;
    let mut values = [axis(g.ticks, g.axis_min, g.axis_max)?, axis(g.right_ticks, g.right_axis_min, g.right_axis_max)?];
    if g.value_axis == ValueAxisSide::Right {
        // The graph's one scale is on the right.
        values.swap(0, 1);
    }
    let [(left_manual, left_min, left_max, left_step), (right_manual, right_min, right_max, right_step)] = values;
    // The table as the graph draws it: `cells` leaves out rows and series past the model's limits.
    let rows = g.rows.len();
    let width = g.rows.iter().map(Vec::len).max().unwrap_or(0);
    ((1..=MAX_GRAPH_CATEGORIES).contains(&rows) && (1..=MAX_GRAPH_SERIES).contains(&width)).then_some(())?;
    let cells = g.cells();
    cells.iter().flatten().all(|v| v.is_none_or(f64::is_finite)).then_some(())?;
    cells.iter().flatten().any(Option::is_some).then_some(())?;
    let first_row = usize::from(!g.series.is_empty());
    let first_col = usize::from(!g.categories.is_empty());
    (g.series.is_empty() || g.series.len() == width).then_some(())?;
    (g.categories.is_empty() || g.categories.len() == rows).then_some(())?;
    let (total_rows, total_cols) = (rows + first_row, width + first_col);
    total_rows.checked_mul(total_cols).filter(|c| *c <= MAX_CELLS)?;
    g.series.iter().chain(&g.categories).all(|l| l.len() <= MAX_CELL_TEXT && !l.chars().any(char::is_control)).then_some(())?;
    [&g.prefix, &g.suffix, &g.right_prefix, &g.right_suffix]
        .iter()
        .all(|a| a.chars().count() <= MAX_AFFIX && !a.chars().any(char::is_control))
        .then_some(())?;
    // The plot, and the art the reader attaches the graph to.
    let r = g.rect;
    (r.is_finite() && r.width() > 0.0 && r.height() > 0.0).then_some(())?;
    let plot = to_art.transform_rect_bbox(r);
    (plot.is_finite() && plot.width() > 0.0 && plot.height() > 0.0).then_some(())?;
    let series = width.div_ceil(columns_per_series(g.kind));
    let (right, copies_axis) = right_axis(g, series)?;
    let all_right = right.iter().all(|r| *r);
    let axes = (g.kind != GraphKind::Pie).then(|| (Plot::of(g, &cells), axis_edges(g, series)));
    let step = columns_per_series(g.kind);
    (0..series).all(|s| kind_code(g.series_kind(s)).is_some()).then_some(())?;
    let patterns = series_patterns(n);
    let defined = match form {
        Some(form) => patterns.iter().all(|p| form.patterns.contains(p)),
        None => designs.hold_patterns(&patterns, to_art),
    };
    defined.then_some(())?;
    let (tags, gradient_anchoring_changes) = series_groups(children, g, (&right, first_col), cmyk, form, to_art)?;
    drawn_where_read(n, children, g, (axes, series)).then_some(())?;
    let axis_line = match g.label_styles.axis_rows.as_ref().filter(|rows| !only_overprints(rows)) {
        None => None,
        Some(rows) => {
            // Art made of an object may hold lines the reader would take for axis lines.
            made_art_has_no_lines(designs.document(), n, kept_instances).then_some(())?;
            let (paint, width) = axes.and_then(|axes| drawn_axis_line(rows, n, axes, kept_instances))?;
            Some((paint, width, g.kind == GraphKind::Scatter))
        }
    };
    let (painted, paint_left_out) = series::looks(g, children, series, designs.document(), &patterns);
    let copies_before = designs.copies();
    let (designed, designs) = designs::customizations(g, width, designs)?;

    let mut head = String::from("%_Gs\n");
    let _ = writeln!(head, "%_{} {} {} {} Gb", real(plot.x0), real(plot.y1), real(plot.x1), real(plot.y0));
    let flag = |b: bool| u8::from(b);
    // `lineShapeWidth`: the width filled lines are drawn at, the graph's default included.
    // `pieLegendStyle`: 14 beside or across the top, 15 in the wedges, 16 none.
    let legend = match (g.legend, g.pie_legend_in_wedges) {
        (true, false) => 14,
        (true, true) => 15,
        (false, _) => 16,
    };
    // `whichAxis`: 44 left, 45 right.
    let style = |ty: u8, right: bool| {
        format!(
            "%_{ty} {} {} {legend} {} {} {} {} {} {} Gy\n",
            flag(g.drop_shadow),
            flag(g.first_row_in_front),
            flag(g.mark_points),
            flag(g.connect_points),
            flag(g.filled_lines),
            flag(g.legend_across_top),
            real(g.line_width.unwrap_or(DEFAULT_FILLED_LINE_WIDTH)),
            if right { 45 } else { 44 }
        )
    };
    head.push_str(&style(ty, all_right));
    let _ = writeln!(
        head,
        "%_10 2 {} {} {} {} {} Gd",
        flag(g.first_column_in_front),
        flag(copies_axis),
        real(g.column_width),
        real(g.cluster_width),
        flag(g.edge_to_edge)
    );
    // Tick marks per division: 0 and 1 both mean one, at the labels, and the reader reads 0 as 1.
    let (category_marks, left_marks, right_marks) = (g.category_tick_marks.max(1), g.tick_marks.max(1), g.right_tick_marks.max(1));
    // A scatter graph's bottom axis is a value axis, which it always draws with short tick marks.
    let bottom_tick = if g.kind == GraphKind::Scatter { TickLength::Short } else { g.category_tick_length };
    let _ = writeln!(head, "%_1 () Ga\n%_0 {} 0 0 0 {category_marks} {} () GA", tick(bottom_tick), flag(g.ticks_between_labels));
    let _ = writeln!(head, "%_2 {} Ga", ps::bytes(g.prefix.as_bytes()));
    let _ = writeln!(
        head,
        "%_{} {} {} {} {} {} 0 {} GA",
        flag(left_manual),
        tick(g.tick_length),
        real(left_min),
        real(left_max),
        real(left_step),
        left_marks,
        ps::bytes(g.suffix.as_bytes())
    );
    let _ = writeln!(head, "%_4 {} Ga", ps::bytes(g.right_prefix.as_bytes()));
    let _ = writeln!(
        head,
        "%_{} {} {} {} {} {} 0 {} GA",
        flag(right_manual),
        tick(g.right_tick_length),
        real(right_min),
        real(right_max),
        real(right_step),
        right_marks,
        ps::bytes(g.right_suffix.as_bytes())
    );
    let _ = writeln!(head, "%_{total_rows} {total_cols} {first_row} {first_col} Gz");
    let mut table = Table::new(&mut head);
    if first_row == 1 {
        if first_col == 1 {
            table.text("");
        }
        for s in &g.series {
            table.text(s);
        }
    }
    for (i, row) in cells.iter().enumerate() {
        if let Some(c) = g.categories.get(i) {
            table.text(c);
        }
        for v in row {
            match v {
                Some(v) => table.num(*v),
                None => table.text(""),
            }
        }
    }
    table.finish();
    head.push_str("%_GC\n");
    // `Set Series' Graph Style` (1) of one series (2) for each that isn't drawn as the graph is.
    let mut styled = String::new();
    for (s, right) in right.iter().enumerate() {
        let kind = g.series_kind(s);
        if kind != g.kind || *right != all_right {
            let _ = writeln!(styled, "%_{} Gl\n{}%_2 1 Gx\n%_GX", s * step, style(kind_code(kind)?, *right));
        }
    }
    if !styled.is_empty() || !designed.is_empty() {
        let _ = write!(head, "%_2 Gt\n{styled}{designed}{END_CUSTOM}");
    }
    Some(Records { head, tags, designs, patterns, paint_left_out, gradient_anchoring_changes, axis_line, labels, series: painted, copies_before })
}

/// Whether each of the `series` series of graph `g` is measured against the right axis, and `useBothAxis`:
/// whether the axis without series shows the other one's values. With one scale, every series is on the
/// value axis, the left one when it is on both sides. With separate scales, those the graph has on the
/// right are, and the left axis shows their values when they are all of them.
///
/// `None` for a setting the drawn graph doesn't show, which the reader would lose: series on the right
/// without separate scales, or in a scatter or pie graph, and separate scales without the value axis on both
/// sides or without a series on the right.
fn right_axis(g: &GraphSpec, series: usize) -> Option<(Vec<bool>, bool)> {
    let both = g.value_axis == ValueAxisSide::Both;
    if !g.separate_scales {
        return g.right_series.is_empty().then(|| (vec![g.value_axis == ValueAxisSide::Right; series], both));
    }
    let sides: Vec<bool> = (0..series).map(|s| g.right_series.contains(&s)).collect();
    let distinct = g.right_series.is_sorted_by(|a, b| a < b) && g.right_series.last().is_some_and(|s| *s < series);
    let all = sides.iter().all(|r| *r);
    (both && distinct && !matches!(g.kind, GraphKind::Scatter | GraphKind::Pie)).then_some((sides, all))
}

/// The plot of a graph, and the height across it that its value scale has 0 at.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Plot {
    rect: Rect,
    /// Where the horizontal axis line is drawn: at the zero of the left (or only) scale, or on the edge nearest it
    /// when the scale doesn't hold 0. That is the bottom edge unless the scale goes below 0.
    zero: f64,
}

impl Plot {
    /// The plot of graph `g` with the cells `cells`, of any type but a pie or radar graph, with the scale the graph is
    /// drawn with ([`GraphSpec::value_scales`]).
    pub(crate) fn of(g: &GraphSpec, cells: &[Vec<Option<f64>>]) -> Self {
        let [left, _] = g.value_scales(cells);
        Self { rect: g.rect, zero: g.rect.y1 - zero_fraction(left) * g.rect.height() }
    }
}

/// Edges of a graph's plot, and the line across it at the zero of its scale ([`Plot`]).
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(crate) struct Edges {
    left: bool,
    right: bool,
    bottom: bool,
    zero: bool,
}

impl Edges {
    pub(crate) fn with(self, other: Self) -> Self {
        Self { left: self.left | other.left, right: self.right | other.right, bottom: self.bottom | other.bottom, zero: self.zero | other.zero }
    }

    /// Those of these edges that a path has which is in a series' group (`in_series`) or not. A series of zeros
    /// has a line at the zero of the scale, which isn't the axis line.
    pub(crate) fn axes_of(self, in_series: bool) -> Self {
        Self { zero: self.zero && !in_series, ..self }
    }

    /// Whether these are all the edges `needed`. The line at the zero of the scale stands for the bottom edge: a
    /// graph's horizontal axis line is on either.
    pub(crate) fn cover(self, needed: Self) -> bool {
        (self.left || !needed.left) && (self.right || !needed.right) && (self.bottom || self.zero || !needed.bottom)
    }

    /// Those of these edges of plot `plot`, along which path `n` has a line, whose line `window` surely shows a
    /// part of ([`surely_shows`]).
    pub(crate) fn shown(self, n: &Node, Plot { rect, zero }: Plot, window: Window) -> Self {
        if self == Self::default() || window == UNCLIPPED {
            return self;
        }
        let shows = surely_shows(n, window);
        let line = |x0: f64, y0: f64, x1: f64, y1: f64| shows(Rect::new(x0, y0, x1, y1));
        Self {
            left: self.left && line(rect.x0, rect.y0, rect.x0, rect.y1),
            right: self.right && line(rect.x1, rect.y0, rect.x1, rect.y1),
            bottom: self.bottom && line(rect.x0, rect.y1, rect.x1, rect.y1),
            zero: self.zero && line(rect.x0, zero, rect.x1, zero),
        }
    }
}

/// Where the clip groups around an object let it show ([`members`]).
#[derive(Clone, Copy, PartialEq)]
pub(crate) struct Window {
    /// The box around all of it: nothing shows outside.
    around: Rect,
    /// A box in it that is shown whole. Empty when one of the regions isn't known to be a rectangle.
    whole: Rect,
}

/// The window of art that no clip group cuts ([`members`]).
pub(crate) const UNCLIPPED: Window = {
    let all = Rect::new(f64::NEG_INFINITY, f64::NEG_INFINITY, f64::INFINITY, f64::INFINITY);
    Window { around: all, whole: all }
};

/// Whether the strokes of path `n` may paint something inside `window` along one of its level or upright lines
/// `lines`, given by their boxes: as far beside a line as they are wide, no farther than they paint past the
/// whole path, and over the miter spikes at the lines' ends, the corners `ends` picks.
fn may_show(n: &Node, window: Window, mut lines: impl Iterator<Item = Rect>, ends: &dyn Fn(Point) -> bool) -> bool {
    let wide = |s: &StrokeLayer| (s.body(true).0.max(s.body(false).0) * s.profile_max()).max(s.arrow_reach()) + s.paint.contour_outset();
    let reach = n.appearance.painted_strokes().map(wide).fold(EDGE, f64::max);
    let painted = n.visual_bounds();
    let shows = move |b: Rect| {
        let b = b.inflate(reach, reach);
        in_window(painted.map_or(b, |p| b.intersect(p)), window.around)
    };
    if lines.any(shows) {
        return true;
    }
    let NodeKind::Path { path, .. } = &n.kind else { return false };
    // An inside stroke paints the spike of one subpath where another one's fill holds it, so the spikes are
    // those of the stroke before it is cut to its side.
    let path_closed = ends_closed(std::iter::once(path));
    // A brush draws each subpath by whether that one is closed (`own`), a plain stroke by the whole path.
    let strokes = |own: bool| -> Vec<(bool, StrokeLayer)> {
        let whole = |s: &StrokeLayer| {
            let closed = if s.brush.is_some() { own } else { path_closed };
            (closed, StrokeLayer { width: aligned_width(s, closed), align: StrokeAlign::Center, ..s.clone() })
        };
        n.appearance.painted_strokes().map(whole).collect()
    };
    let (on_open, on_closed) = (strokes(false), strokes(true));
    path.subpaths.iter().any(|sp| {
        let strokes = if sp.closed { &on_closed } else { &on_open };
        joints(sp).into_iter().filter(|(a, _)| ends(a.end())).any(|(a, b)| {
            let tips = strokes.iter().filter_map(|(closed, s)| s.miter_tip(*closed, &a, &b));
            tips.map(|tip| Rect::from_points(a.end(), tip)).any(shows)
        })
    })
}

/// Whether a height is within one of the boxes `lines`, or [`EDGE`] above or below it.
fn beside_lines(lines: &[Rect]) -> impl Fn(f64) -> bool + use<> {
    // From the top down, each with the lowest end of those up to it.
    let mut spans: Vec<(f64, f64)> = lines.iter().map(|b| (b.y0, b.y1)).collect();
    spans.sort_by(|a, b| a.0.total_cmp(&b.0));
    let mut lowest = f64::NEG_INFINITY;
    for (_, end) in &mut spans {
        lowest = lowest.max(*end);
        *end = lowest;
    }
    move |y| {
        let started = spans.partition_point(|(start, _)| *start <= y + EDGE);
        started.checked_sub(1).and_then(|i| spans.get(i)).is_some_and(|(_, end)| y <= end + EDGE)
    }
}

/// The segments of `sp` with length that meet at each of its corners, the one that ends there first.
fn joints(sp: &SubPath) -> Vec<(PathSeg, PathSeg)> {
    let mut bp = kurbo::BezPath::new();
    sp.to_bezpath_into(&mut bp);
    let segs: Vec<PathSeg> = bp.segments().filter(|seg| !matches!(seg, PathSeg::Line(l) if l.p0 == l.p1)).collect();
    let closing = segs.last().copied().zip(segs.first().copied()).filter(|_| sp.closed && segs.len() > 1);
    segs.iter().copied().zip(segs.iter().skip(1).copied()).chain(closing).collect()
}

/// Whether the strokes of path `n` surely paint something inside `window` along a level or upright line of it,
/// given by its box: half as wide as a centered stroke of one width on each side of the line, the line alone for
/// any other stroke, and nothing past the line's ends, where its cap or join may leave the window empty. A dashed
/// stroke may have a gap in a window around a part of the line, so it needs all of the line's length in it.
fn surely_shows(n: &Node, window: Window) -> impl Fn(Rect) -> bool {
    let seen = |s: &&StrokeLayer| s.opacity > 0.0 && s.width > 0.0 && s.width.is_finite();
    let half = |s: &StrokeLayer| if s.align == StrokeAlign::Center && s.profile.is_none() { s.width / 2.0 } else { 0.0 };
    // Half the width of each stroke, and whether it is dashed.
    let dashed = |s: &StrokeLayer| s.dash.as_ref().is_some_and(Dash::is_dashed);
    let strokes: Vec<(f64, bool)> = n.appearance.painted_strokes().filter(seen).map(|s| (half(s), dashed(s))).collect();
    move |line| {
        let (level, w) = (line.width() > line.height(), window.whole);
        strokes.iter().any(|&(half, dashed)| {
            let b = if level { line.inflate(0.0, half) } else { line.inflate(half, 0.0) };
            let long = if level { w.x0 <= b.x0 && b.x1 <= w.x1 } else { w.y0 <= b.y0 && b.y1 <= w.y1 };
            // A line with no width inside the window counts too.
            let meets = w.x0 < w.x1 && w.y0 < w.y1 && b.x0 < w.x1 && w.x0 < b.x1 && b.y0 < w.y1 && w.y0 < b.y1;
            meets && (long || !dashed)
        })
    }
}

/// Whether the region inside `path` is the whole box around it, `b`: one outline of level and upright lines along
/// the box's sides that goes around it once.
fn is_whole_box(path: &kurbo::BezPath, b: Rect) -> bool {
    // A region is closed also where its path isn't.
    let mut path = path.clone();
    if !matches!(path.elements().last(), None | Some(kurbo::PathEl::ClosePath)) {
        path.close_path();
    }
    let near = |v: f64, sides: [f64; 2]| sides.iter().any(|s| (v - s).abs() <= EDGE);
    let along = |s: PathSeg| match s {
        PathSeg::Line(l) => {
            let upright = (l.p0.x - l.p1.x).abs() <= EDGE && near(l.p0.x, [b.x0, b.x1]);
            upright || ((l.p0.y - l.p1.y).abs() <= EDGE && near(l.p0.y, [b.y0, b.y1]))
        }
        _ => false,
    };
    let outlines = path.elements().iter().filter(|e| matches!(e, kurbo::PathEl::MoveTo(_))).count();
    outlines == 1 && path.segments().all(along) && (path.area().abs() - b.area()).abs() <= EDGE * (b.width() + b.height())
}

/// The members of `n`, itself shown inside `window`, each with the window it is shown inside: for the art of a
/// clip group, the part of `window` in the region its clipping path gives, and an empty one when it gives none.
/// The region of a clipping object that isn't a path isn't measured here: its art may show anywhere in `window`
/// and surely shows nowhere.
pub(crate) fn members(n: &Node, window: Window) -> impl Iterator<Item = (&Node, Window)> {
    let children = n.children().map(Vec::as_slice).unwrap_or_default();
    let clip_at = n.clipping_path_index();
    // The box around the region, and whether the region fills it.
    let region = |c: &Node| match vectorcraft_effects::reshaped_clip_outline(c) {
        // The path's live effects reshape the region.
        Some(outline) => {
            let (path, _) = outline.filter(|(path, _)| !path.elements().is_empty())?;
            let b = path.bounding_box();
            Some((b, is_whole_box(&path, b)))
        }
        None => {
            let b = c.clip_box(None)?;
            Some((b, vectorcraft_effects::geometric_clip_outline(c).is_some_and(|(path, _)| is_whole_box(&path, b))))
        }
    };
    let inside = n.clipping_path().map_or(window, |c| {
        if !matches!(c.kind, NodeKind::Path { guide: false, .. } | NodeKind::Compound { .. }) {
            return Window { whole: Rect::ZERO, ..window };
        }
        let (b, fills) = region(c).unwrap_or((Rect::ZERO, false));
        Window { around: window.around.intersect(b), whole: if fills { window.whole.intersect(b) } else { Rect::ZERO } }
    });
    // The clipping path isn't cut by itself.
    children.iter().enumerate().map(move |(i, c)| (&**c, if clip_at == Some(i) { window } else { inside }))
}

/// Whether some of box `b` is inside `window` ([`members`]).
fn in_window(b: Rect, window: Rect) -> bool {
    b.x0.max(window.x0) < b.x1.min(window.x1) && b.y0.max(window.y0) < b.y1.min(window.y1)
}

/// The plot edges the art of graph `g` of `series` series has axis lines on for the reader to keep the graph:
/// the bottom one, which a line at the zero of the scale stands for ([`Edges::cover`]), and the left and the
/// right one where the value axis is. A graph with series on each of two axes needs the left one only.
pub(crate) fn axis_edges(g: &GraphSpec, series: usize) -> Edges {
    let mixed = g.separate_scales && g.right_series.len() < series;
    let right = match g.value_axis {
        ValueAxisSide::Left => false,
        ValueAxisSide::Right => true,
        ValueAxisSide::Both => !mixed,
    };
    Edges { left: g.value_axis != ValueAxisSide::Right, right, bottom: true, zero: false }
}

/// The left or right plot edge the value axis of graph `g` isn't on: its art has an axis line there only when
/// it draws an axis the graph doesn't have. None when full-length category tick marks lie on both edges: those
/// between the labels, or at the labels of a graph of `series` series that all go from edge to edge, whose first
/// and last labels are at the edges, and the label of a single category in the middle.
pub(crate) fn edges_without_axis(g: &GraphSpec, series: usize) -> Edges {
    let spans = |k| k == GraphKind::Area || (k == GraphKind::Line && g.edge_to_edge);
    let labels_at_edges = (0..series).all(|s| spans(g.series_kind(s)));
    let ticks_at_edges = if g.ticks_between_labels { !labels_at_edges } else { labels_at_edges && g.rows.len() > 1 };
    if g.category_tick_length == TickLength::Full && g.kind != GraphKind::Scatter && ticks_at_edges {
        return Edges::default();
    }
    Edges { left: g.value_axis == ValueAxisSide::Right, right: g.value_axis == ValueAxisSide::Left, ..Edges::default() }
}

/// Whether `n` has a stroke that shows: one of no width draws nothing, and the writers leave it out.
pub(crate) fn stroke_shows(n: &Node) -> bool {
    n.appearance.items.iter().any(|it| match it {
        AppearanceItem::Stroke(s) => s.visible && s.opacity > 0.0 && !s.paint.is_none() && s.width > 0.0 && s.width.is_finite(),
        AppearanceItem::Fill(_) => false,
    })
}

/// Whether `art` draws the left or right edge of plot `plot`, where `unwanted` has it, from corner to corner in
/// straight lines of shown, stroked, open paths outside its series' groups (the members `series` picks), whose
/// marks may lie on an edge. The edge may be drawn in pieces, and by lines that go on past the plot. An edge
/// whose lines clip groups hide whole along the plot ([`may_show`]) isn't drawn.
pub(crate) fn draws_any(art: &Node, plot: Rect, unwanted: Edges, series: &dyn Fn(&Node) -> bool) -> bool {
    if unwanted == Edges::default() {
        return false;
    }
    // Each edge with the pieces of it that have a line, from top to bottom, and whether any of them may show.
    let sides = [(unwanted.left, plot.x0), (unwanted.right, plot.x1)];
    let mut drawn: Vec<(f64, Vec<Rect>, bool)> = sides.into_iter().filter(|(on, _)| *on).map(|(_, x)| (x, vec![], false)).collect();
    let mut stack: Vec<(&Node, Window)> = members(art, UNCLIPPED).filter(|(c, _)| !series(c)).collect();
    while let Some((n, window)) = stack.pop() {
        if !n.visible || n.opacity <= 0.0 {
            continue;
        }
        if let NodeKind::Path { path, guide: false, .. } = &n.kind
            && stroke_shows(n)
        {
            // A side of a closed outline, such as a frame around the plot, isn't an axis line.
            let mut open = kurbo::BezPath::new();
            for sp in path.subpaths.iter().filter(|sp| !closed_outline(sp)) {
                sp.to_bezpath_into(&mut open);
            }
            for (x, pieces, shown) in &mut drawn {
                let on = |s: &PathSeg| matches!(s, PathSeg::Line(l) if (l.p0.x - *x).abs() <= EDGE && (l.p1.x - *x).abs() <= EDGE);
                // The parts of the path's lines beside the plot.
                let beside = |b: Rect| Rect::new(b.x0, b.y0.max(plot.y0), b.x1, b.y1.min(plot.y1));
                let boxes = open.segments().filter(on).map(|s| s.bounding_box()).filter(|b| b.y0 < plot.y1 && plot.y0 < b.y1);
                let lines: Vec<Rect> = boxes.map(beside).collect();
                if lines.is_empty() {
                    continue;
                }
                let level_with = beside_lines(&lines);
                let on_line = |p: Point| (p.x - *x).abs() <= EDGE && level_with(p.y);
                *shown = *shown || window == UNCLIPPED || may_show(n, window, lines.iter().copied(), &on_line);
                pieces.extend(lines);
            }
        }
        stack.extend(members(n, window));
    }
    drawn.iter_mut().filter(|(_, _, shown)| *shown).any(|(_, pieces, _)| {
        pieces.sort_by(|a, b| a.y0.total_cmp(&b.y0));
        let reached = pieces.iter().fold(plot.y0, |to, b| if b.y0 <= to + EDGE { to.max(b.y1) } else { to });
        reached >= plot.y1 - EDGE
    })
}

/// The rows a graph keeps for axis lines stroked with `paint`, `width` points wide, and not filled.
pub(crate) fn axis_rows(paint: Paint, width: f64) -> LabelRows {
    let paint = SeriesPaint { fill: Some(Paint::None), stroke: Some(paint), stroke_width: Some(width), ..SeriesPaint::default() };
    LabelRows { paint, ..LabelRows::default() }
}

/// The stroke `rows` keep for a graph's axis lines, when they keep a solid one with its weight and
/// nothing else, the only ones a paint customization gives ([`axis_rows`]).
fn kept_axis_line(rows: &LabelRows) -> Option<(Paint, f64)> {
    let paint = rows.paint.stroke.clone().filter(|p| matches!(p, Paint::Solid { .. }))?;
    let width = rows.paint.stroke_width.filter(|w| w.is_finite() && *w > 0.0)?;
    let whole = axis_rows(paint.clone(), width);
    let unfilled = LabelRows { paint: SeriesPaint { fill: None, ..whole.paint.clone() }, ..whole.clone() };
    (*rows == whole || *rows == unfilled).then_some((paint, width))
}

/// The stroke `rows` keep for the axis lines of graph `n` ([`kept_axis_line`]), when the reader finds the same
/// one on the art, on the edges of the plot it needs (`plot`). `kept_instances` as in [`records`].
fn drawn_axis_line(rows: &LabelRows, n: &Node, plot: (Plot, Edges), kept_instances: Option<&HashSet<NodeId>>) -> Option<(Paint, f64)> {
    let kept = kept_axis_line(rows)?;
    // Stroked type may be written as its outlines, which the reader reads as paths.
    let outlined = stroked_type_outlined(n);
    let art = outlined.as_ref().unwrap_or(n);
    let drawn = |counts: &dyn Fn(&Node) -> bool| axis_stroke(art, plot, &|c| c.extras().series_index.is_some(), counts).as_ref() == Some(&kept);
    // The version 7 form has no opacity, so a drop shadow's lines read back solid and count. The
    // current form keeps it, and the reader takes no stroke from a see-through group or line.
    (drawn(&|c| c.visible) && (kept_instances.is_none() || drawn(&as_drawn))).then_some(kept)
}

/// The one stroke of the axis lines and tick marks `art` draws outside its series' groups (the members
/// `series` picks): of its unfilled paths of level and upright lines, the edges of `plot` given with it
/// among them. Objects `counts` turns down, as see-through drop shadows may be, and paths that a clip
/// group hides whole ([`members`]) are passed over. `None` when the strokes differ, one is not solid, plain,
/// undashed and knocking out, or an edge is missing: a graph keeps one stroke for all of its axis lines.
pub(crate) fn axis_stroke(
    art: &Node,
    (plot, needed): (Plot, Edges),
    series: &dyn Fn(&Node) -> bool,
    counts: &dyn Fn(&Node) -> bool,
) -> Option<(Paint, f64)> {
    let mut stack: Vec<(&Node, Window)> = members(art, UNCLIPPED).filter(|(c, _)| !series(c)).collect();
    let mut edges = Edges::default();
    let mut stroke = None;
    while let Some((n, window)) = stack.pop() {
        if !counts(n) {
            continue;
        }
        stack.extend(members(n, window));
        let NodeKind::Path { path, guide: false, .. } = &n.kind else { continue };
        let path = path.to_bezpath();
        let level = |s: PathSeg| matches!(s, PathSeg::Line(l) if (l.p0.x - l.p1.x).abs() <= EDGE || (l.p0.y - l.p1.y).abs() <= EDGE);
        let filled = n.appearance.items.iter().any(|it| it.is_fill() && it.visible() && !it.paint().is_none());
        if filled || !path.segments().all(level) {
            continue;
        }
        // Two lines of a path may go around the window, so each is looked at by itself. Every corner ends one.
        if window != UNCLIPPED && !may_show(n, window, path.segments().map(|s| s.bounding_box()), &|_| true) {
            continue;
        }
        let (_, line) = plain_layers(n)?;
        let Some(line) = line else { continue };
        (drawn_line_style(n) && !line.overprint).then_some(())?;
        let this = (line.paint.clone(), line.width);
        (*stroke.get_or_insert_with(|| this.clone()) == this).then_some(())?;
        edges = edges.with(edges_drawn(n, plot).shown(n, plot, window));
    }
    stroke.filter(|_| edges.cover(needed))
}

/// Whether the art that the writers make of objects in `n`, outside series' groups, adds no lines that
/// [`axis_stroke`] counts in the file and not in `n`: that of a path or type written as several objects, of
/// inline graphics, of live objects, and of the symbol instances not in `kept` (see [`records`]).
fn made_art_has_no_lines(doc: &Document, n: &Node, kept: Option<&HashSet<NodeId>>) -> bool {
    let legacy = kept.is_none();
    if legacy && has_pattern(n) {
        return false;
    }
    let made = match &n.kind {
        // One object, or a compound path whose parts have the fill too.
        NodeKind::Path { .. } | NodeKind::Compound { .. } if filled_under_stroke(n) => true,
        NodeKind::Path { path, .. } if stroked(n) => match plain_layers(n) {
            Some((Some(_), _)) => true,
            // Each subpath is read as a path of its own, and the stroke of only level ones is compared.
            Some((None, _)) => {
                let level = |s: &PathSeg| matches!(s, PathSeg::Line(l) if (l.p0.x - l.p1.x).abs() <= EDGE || (l.p0.y - l.p1.y).abs() <= EDGE);
                let parts = parts(path);
                parts.iter().all(|p| p.iter().all(level)) || !parts.iter().any(|p| p.iter().all(level))
            }
            None => plain_strokes(n) && all_curved(path),
        },
        NodeKind::Compound { children, .. } if stroked(n) => plain_strokes(n) && children.iter().filter_map(|c| c.path_data()).all(all_curved),
        NodeKind::Text(t) => !framed(t) && t.runs.iter().filter_map(|r| r.inline.as_ref()).all(|i| symbol_has_no_lines(doc, &i.symbol, legacy)),
        NodeKind::Group { .. } | NodeKind::Image(_) => !stroked(n),
        NodeKind::Path { .. } | NodeKind::Compound { .. } => true,
        _ => return kept.is_some_and(|k| k.contains(&n.id)) || has_no_lines(doc, n, legacy),
    };
    made && n.children().into_iter().flatten().all(|c| c.extras().series_index.is_some() || made_art_has_no_lines(doc, c, kept))
}

/// Whether `n` has a visible stroke of its own.
fn stroked(n: &Node) -> bool {
    n.appearance.items.iter().any(|it| !it.is_fill() && it.visible() && !it.paint().is_none())
}

/// Whether `n`'s visible strokes are plain lines, which the writers draw along its own path: not brushed.
fn plain_strokes(n: &Node) -> bool {
    n.appearance.items.iter().all(|it| !matches!(it, AppearanceItem::Stroke(s) if s.visible && !s.paint.is_none() && !plain_stroke(s)))
}

/// Whether `n` paints an opaque color or a linear or radial gradient under one opaque plain line of a
/// color, which the writers write as one object with both.
fn filled_under_stroke(n: &Node) -> bool {
    let shown: Vec<&AppearanceItem> = n.appearance.items.iter().filter(|it| it.visible() && !it.paint().is_none()).collect();
    let [AppearanceItem::Fill(f), AppearanceItem::Stroke(s)] = shown.as_slice() else { return false };
    let direct = match &f.paint {
        Paint::Solid { .. } => true,
        Paint::Gradient(g) => matches!(g.gradient.kind, GradientKind::Linear | GradientKind::Radial) && !g.gradient.stops.is_empty(),
        _ => false,
    };
    direct
        && matches!(s.paint, Paint::Solid { .. })
        && plain_stroke(s)
        && shown.iter().all(|it| it.opacity() == 1.0 && it.blend() == BlendMode::Normal && it.effects().is_empty())
}

/// Whether `n` or its characters are painted with a pattern, whose tiles a legacy `.ai` holds as art.
fn has_pattern(n: &Node) -> bool {
    let pattern = |p: &Paint| matches!(p, Paint::Pattern { .. });
    n.appearance.items.iter().any(|it| it.visible() && pattern(it.paint()))
        || matches!(&n.kind, NodeKind::Text(t) if t.runs.iter().any(|r| pattern(&r.style.fill) || pattern(&r.style.stroke))
            || t.type_path_appearance().is_some_and(|a| a.items.iter().any(|it| it.visible() && pattern(it.paint()))))
}

/// Whether the frame or path of type `t` has a stroke, which its outlines have as a path.
fn framed(t: &TextObject) -> bool {
    t.type_path_appearance().is_some_and(|a| a.items.iter().any(|it| !it.is_fill() && it.visible() && !it.paint().is_none()))
}

/// The segments of each subpath of `path` that has any.
fn parts(path: &PathData) -> Vec<Vec<PathSeg>> {
    let segments = path.subpaths.iter().map(|sp| {
        let mut bp = kurbo::BezPath::new();
        sp.to_bezpath_into(&mut bp);
        bp.segments().collect::<Vec<_>>()
    });
    segments.filter(|s| !s.is_empty()).collect()
}

/// Whether every subpath of `path` has a curve: it draws no axis line, however it is placed.
fn all_curved(path: &PathData) -> bool {
    parts(path).iter().all(|p| p.iter().any(|s| !matches!(s, PathSeg::Line(_))))
}

/// [`has_no_lines`] for the art of symbol `name`; an unknown symbol has none.
fn symbol_has_no_lines(doc: &Document, name: &str, legacy: bool) -> bool {
    doc.symbols.iter().find(|s| s.name == name).is_none_or(|s| has_no_lines(doc, &s.art, legacy))
}

/// Whether the art of `n`, that of the symbols it uses included, however it is placed, has no unfilled
/// stroked path of only straight lines. Strokes in blends, envelopes and repeats, strokes of anything but
/// single paths, effects, an instance's own changes to its symbol's art, and in a `legacy` `.ai` patterns
/// may make such lines, so none of those pass.
fn has_no_lines(doc: &Document, n: &Node, legacy: bool) -> bool {
    // Each object with whether it is in a blend, envelope or repeat; each symbol is read once for each.
    let mut stack = vec![(n, false)];
    let mut seen = HashSet::new();
    while let Some((n, mut live)) = stack.pop() {
        if !n.appearance.effects.is_empty() || n.appearance.items.iter().any(|it| it.visible() && !it.effects().is_empty()) {
            return false;
        }
        if legacy && has_pattern(n) {
            return false;
        }
        let mut symbols: Vec<&str> = vec![];
        match &n.kind {
            NodeKind::Path { path, .. } if stroked(n) => {
                let plain = filled_under_stroke(n) || plain_strokes(n) && all_curved(path);
                if live || !plain {
                    return false;
                }
            }
            _ if stroked(n) => return false,
            NodeKind::Text(t) => {
                if framed(t) || t.runs.iter().any(|r| !r.style.stroke.is_none()) {
                    return false;
                }
                symbols.extend(t.runs.iter().filter_map(|r| r.inline.as_ref()).map(|i| i.symbol.as_str()));
            }
            NodeKind::SymbolInstance { symbol, .. } => {
                if !n.extras().symbol_overrides.is_empty() {
                    return false;
                }
                symbols.push(symbol);
            }
            NodeKind::Blend { .. } | NodeKind::Envelope { .. } | NodeKind::Repeat(_) => live = true,
            NodeKind::Path { .. } | NodeKind::Group { .. } | NodeKind::Compound { .. } | NodeKind::Image(_) | NodeKind::Mesh(_) => {}
            _ => return false,
        }
        for name in symbols {
            if seen.insert((name, live)) {
                stack.extend(doc.symbols.iter().find(|s| s.name == name).map(|s| (&*s.art, live)));
            }
        }
        // The current form keeps a hidden object hidden, and the reader passes over it.
        stack.extend(n.children().into_iter().flatten().filter(|c| legacy || c.visible).map(|c| (&**c, live)));
    }
    true
}

/// `n` with the outlines of the type in it that has a stroke, of the object or of characters, in place of
/// the type, outside series' groups. `None` when it has no such type.
fn stroked_type_outlined(n: &Node) -> Option<Node> {
    if let NodeKind::Text(t) = &n.kind {
        let own = n.appearance.items.iter().any(|it| !it.is_fill() && it.visible() && !it.paint().is_none());
        return (own || t.runs.iter().any(|r| !r.style.stroke.is_none())).then(|| vectorcraft_effects::outline_text(n)).flatten();
    }
    let outlined = |c: &Node| if c.extras().series_index.is_none() { stroked_type_outlined(c) } else { None };
    let changed: Vec<(usize, Node)> = n.children()?.iter().enumerate().filter_map(|(i, c)| Some((i, outlined(c)?))).collect();
    if changed.is_empty() {
        return None;
    }
    let mut n = n.clone();
    let children = n.children_mut()?;
    for (i, c) in changed {
        if let Some(slot) = children.get_mut(i) {
            *slot = std::sync::Arc::new(c);
        }
    }
    Some(n)
}

/// The `Gc` records of a table, its cells in rows: at most [`CELLS_PER_RECORD`] values each, one
/// string at most.
struct Table<'a> {
    out: &'a mut String,
    values: usize,
    string: bool,
}

impl<'a> Table<'a> {
    fn new(out: &'a mut String) -> Self {
        Self { out, values: 0, string: false }
    }

    fn start(&mut self, string: bool) {
        if self.values == CELLS_PER_RECORD || (string && self.string) {
            self.finish();
        }
        self.out.push_str(if self.values == 0 { "%_" } else { " " });
        self.values += 1;
        self.string |= string;
    }

    fn text(&mut self, t: &str) {
        self.start(true);
        self.out.push_str(&ps::bytes(t.as_bytes()));
    }

    fn num(&mut self, v: f64) {
        self.start(false);
        self.out.push_str(&real(v));
    }

    fn finish(&mut self) {
        if self.values > 0 {
            self.out.push_str(" Gc\n");
        }
        (self.values, self.string) = (0, false);
    }
}

/// `v` as a PostScript number that reads back as the same value.
fn real(v: f64) -> String {
    if v == 0.0 {
        "0".into()
    } else if (1e-4..1e15).contains(&v.abs()) {
        format!("{v}")
    } else {
        format!("{v:e}")
    }
}

/// `graphType`: 5 grouped column, 6 stacked column, 7 line, 8 pie, 9 scatter, 10 area; the reader
/// reads no other type.
fn kind_code(k: GraphKind) -> Option<u8> {
    match k {
        GraphKind::Column => Some(5),
        GraphKind::StackedColumn => Some(6),
        GraphKind::Line => Some(7),
        GraphKind::Pie => Some(8),
        GraphKind::Scatter => Some(9),
        GraphKind::Area => Some(10),
        _ => None,
    }
}

/// Whether a graph of type `k` draws its series as lines and markers.
pub(crate) fn draws_lines(k: GraphKind) -> bool {
    matches!(k, GraphKind::Line | GraphKind::Scatter)
}

/// How many columns of its table a series of a graph of type `k` takes: a scatter graph's series are
/// pairs of a y and an x column.
pub(crate) fn columns_per_series(k: GraphKind) -> usize {
    if k == GraphKind::Scatter { 2 } else { 1 }
}

/// `tickMarkType`: 13 none, 14 short, 15 the length of the plot.
fn tick(t: TickLength) -> u8 {
    match t {
        TickLength::None => 13,
        TickLength::Short => 14,
        TickLength::Full => 15,
    }
}

/// Whether `g`'s settings are ones the records give and the reader keeps: a legend beside or across
/// the top (a pie graph's also in its wedges, or none), every series of the graph's type or of one that
/// combines with it, lines filled only where they connect the points (the records ignore the setting
/// otherwise), a Line Width of 0.01 to [`MAX_LINE_WIDTH`] points, with filled lines no line series stroked
/// as the bands' outline ([`band_outline`]), which the reader reads as bands, a pie position and sort
/// only on a pie graph (where the art gives them, [`pie_layout`]), column and cluster widths of 1% to
/// 1000%, at most [`MAX_TICK_MARKS`] tick marks a division, and no category tick marks on a scatter graph,
/// which draws none. `cmyk`: as [`paint_as_written`] takes it.
fn settings_kept(g: &GraphSpec, cmyk: Option<&Document>) -> bool {
    let percent = |p: f64| (1.0..=1000.0).contains(&p);
    let pie = if g.kind == GraphKind::Pie {
        g.legend || !g.pie_legend_in_wedges
    } else {
        g.legend && !g.pie_legend_in_wedges && g.pie_position == PiePosition::Even && g.pie_sort == PieSort::None
    };
    let category_ticks = g.category_tick_length == TickLength::None && g.category_tick_marks <= 1;
    let outlined = |(s, p): (usize, &SeriesPaint)| {
        draws_lines(g.series_kind(s))
            && p.stroke.clone().zip(p.stroke_width).is_some_and(|(paint, width)| outlines_band(&paint_as_written(paint, cmyk), width, cmyk.is_some()))
    };
    pie && (g.kind != GraphKind::Scatter || category_ticks)
        && g.series_kinds.iter().all(|k| k.is_none_or(|k| k.combines_with(g.kind)))
        && (g.connect_points || !g.filled_lines)
        && g.line_width.is_none_or(|w| (MIN_FILLED_LINE_WIDTH..=MAX_LINE_WIDTH).contains(&w))
        && !(g.filled_lines && g.series_paints.iter().enumerate().any(outlined))
        && percent(g.column_width)
        && percent(g.cluster_width)
        && [g.tick_marks, g.right_tick_marks, g.category_tick_marks].iter().all(|m| *m <= MAX_TICK_MARKS)
}

/// Whether a graph draws labels and axis lines that keep `styles` as it draws those that keep none
/// (9 pt black type, 0.5 pt black lines, in RGB black or, as in a CMYK document, in black ink),
/// overprint and fold angles aside. The records have no place for those: the written art shows the
/// overprint, and the graph read back draws them without it once it is drawn again.
fn default_labels(styles: &LabelStyles) -> bool {
    let mut l = LabelStyles { axis_fold_angle: None, ring_fold_angle: None, ..styles.clone() };
    let blacks = [Color::BLACK, Color::cmyk(0.0, 0.0, 0.0, 1.0)].map(Paint::solid);
    let text = |st: &CharStyle| {
        let st = CharStyle { overprint_fill: false, overprint_stroke: false, ..st.clone() };
        blacks.iter().any(|black| st == CharStyle { size: 9.0, fill: black.clone(), ..CharStyle::default() })
    };
    for slot in [&mut l.values, &mut l.categories, &mut l.legend] {
        if slot.as_ref().is_some_and(text) {
            *slot = None;
        }
    }
    let line = |black: &Paint| {
        let paint = SeriesPaint { fill: Some(Paint::None), stroke: Some(black.clone()), stroke_width: Some(0.5), ..SeriesPaint::default() };
        LabelRows { paint, ..LabelRows::default() }
    };
    if let Some(mut rows) = l.axis_rows.take() {
        (rows.paint.fill_overprint, rows.paint.stroke_overprint) = (false, false);
        let default = blacks.iter().any(|black| rows == line(black));
        l.axis_rows = (!default).then_some(rows);
    }
    l == LabelStyles::default()
}

/// Whether axis lines that keep `rows` are the ones a graph draws by default but for their overprint
/// ([`default_labels`]), which no customization gives.
fn only_overprints(rows: &LabelRows) -> bool {
    (rows.paint.fill_overprint || rows.paint.stroke_overprint)
        && default_labels(&LabelStyles { axis_rows: Some(rows.clone()), ..LabelStyles::default() })
}

/// A value axis' `useManualValues`, lowest and highest value and `betweenValue`: automatic (no tick
/// count and no values), or a whole number of divisions (1 to [`MAX_DIVISIONS`]) between a lowest
/// and a higher highest value, which the reader reads back as the same count.
fn axis(ticks: usize, min: Option<f64>, max: Option<f64>) -> Option<(bool, f64, f64, f64)> {
    match (ticks, min, max) {
        (0, None, None) => Some((false, 0.0, 0.0, 0.0)),
        (1..=MAX_DIVISIONS, Some(lo), Some(hi)) if lo.is_finite() && hi.is_finite() && hi > lo => {
            let step = (hi - lo) / ticks as f64;
            let n = (hi - lo) / step;
            let exact = step > 0.0 && step.is_finite() && (n - n.round()).abs() <= 1e-6 * n.round().max(1.0) && n.round() == ticks as f64;
            exact.then_some((true, lo, hi, step))
        }
        _ => None,
    }
}

/// Whether `n` and everything in it is shown.
fn all_shown(n: &Node) -> bool {
    n.visible && n.children().is_none_or(|c| c.iter().all(|c| all_shown(c)))
}

/// Whether `n` is shown, fully opaque, in Normal mode, not isolated and without an opacity mask or
/// effects: the reader keeps a series' paint only from groups and paths drawn so.
fn as_drawn(n: &Node) -> bool {
    n.visible
        && n.opacity == 1.0
        && n.blend == BlendMode::Normal
        && !n.isolate
        && n.extras().mask.is_none()
        && !n.appearance.effects.iter().any(|e| e.visible)
}

/// The shown stroke of a series mark, as the graph keeps it for the series: its paint, weight, and
/// caps, joins, miter limit and dashes (`None` for the default ones).
pub(crate) type Line = (Paint, f64, Option<SeriesStrokeStyle>);

/// The fills and strokes of `p` that draw. The writers leave out the others, and the reader reads
/// nothing in their place.
fn drawn_items(p: &Node) -> impl Iterator<Item = &AppearanceItem> {
    p.appearance.items.iter().filter(|item| draws(item))
}

/// Whether fill or stroke `item` draws.
fn draws(item: &AppearanceItem) -> bool {
    match item {
        AppearanceItem::Fill(f) => f.visible && !f.paint.is_none(),
        AppearanceItem::Stroke(s) => s.visible && !s.paint.is_none() && s.width > 0.0 && s.width.is_finite(),
    }
}

/// Whether a series keeps every setting of the strokes that draw path `p`, one of its marks
/// ([`SeriesStrokeStyle::holds`]).
fn held_by_series(p: &Node) -> bool {
    drawn_items(p).all(|item| match item {
        AppearanceItem::Fill(_) => true,
        AppearanceItem::Stroke(s) => SeriesStrokeStyle::holds(s),
    })
}

/// The visible solid fill and [`Line`] `p` is written with as one path object ([`plain_layers`]). `None` when
/// it has other paint, or isn't one path of one subpath.
fn plain_paint(p: &Node) -> Option<(Option<Paint>, Option<Line>)> {
    plain_layers(p)?;
    mark_paint(p)
}

/// The visible fill and [`Line`] mark `p` of a series is painted with ([`layers`]). `None` when it has other
/// paint, or isn't one path of one subpath.
fn mark_paint(p: &Node) -> Option<(Option<Paint>, Option<Line>)> {
    let NodeKind::Path { path, guide: false, clipping: false, .. } = &p.kind else { return None };
    (path.subpaths.iter().filter(|sp| !sp.anchors.is_empty()).count() == 1).then_some(())?;
    let (fill, line) = layers(p)?;
    Some((fill.map(|f| f.paint.clone()), line.map(|s| (s.paint.clone(), s.width, SeriesStrokeStyle::of(s)))))
}

/// The [`layers`] of `p` when each is a solid color.
fn plain_layers(p: &Node) -> Option<(Option<&FillLayer>, Option<&StrokeLayer>)> {
    let solid = |item: &AppearanceItem| matches!(item.paint(), Paint::Solid { .. });
    if drawn_items(p).all(solid) { layers(p) } else { None }
}

/// The visible fill of `p` and the visible line over it, one written as a stroke ([`plain_stroke`]), each
/// opaque, in Normal mode and without effects of its own. `None` when it has other paint, or more than one
/// of either.
fn layers(p: &Node) -> Option<(Option<&FillLayer>, Option<&StrokeLayer>)> {
    let (mut fill, mut line) = (None, None);
    for item in drawn_items(p) {
        (item.opacity() == 1.0 && item.blend() == BlendMode::Normal && item.effects().is_empty()).then_some(())?;
        match item {
            AppearanceItem::Fill(f) if fill.is_none() && line.is_none() => fill = Some(f),
            AppearanceItem::Stroke(s) if line.is_none() && plain_stroke(s) => line = Some(s),
            _ => return None,
        }
    }
    Some((fill, line))
}

/// `paint` as the reader reads it back. `cmyk`: the CMYK document whose file says it is one, whose
/// colors are written in CMYK ([`paint_in_mode`]); `None` when the file doesn't say so.
fn paint_as_written(paint: Paint, cmyk: Option<&Document>) -> Paint {
    match cmyk {
        Some(doc) => paint_in_mode(doc, paint),
        None => paint,
    }
}

/// Whether path `p` is a column of no length, which a column graph draws as a plain rectangle in a
/// series with a column design too.
pub(crate) fn flat(p: &Node) -> bool {
    p.geometric_bounds().is_some_and(|b| b.width() <= EDGE || b.height() <= EDGE)
}

/// The `Go` line of each series' group among `children` of graph `g`: a group whose series index is one
/// of the series the table has (`right` tells for each whether it is on the right axis), each once, of
/// paths [`as_drawn`], each with one fill and one line at most ([`mark_paint`]), whose paint the graph keeps for the
/// series as the reader reads it ([`SeriesMarks::add`], [`SeriesMarks::paint`]), whose gradients are one the series
/// keeps ([`SeriesInks`]) and whose paint a file in `form` holds, that overprint alike ([`SeriesMarks::overprints`]),
/// without a setting the series would lose ([`held_by_series`]) and whose gradients the marks still share with the
/// numbers a file gives in the coordinates `to_art` takes the document to ([`SeriesInks::shared_in_file`]). A series
/// drawn with a graph design ([`draws_design`]) has a group for each copy of it. Its column is the table's: the
/// first of the columns the series takes ([`columns_per_series`]), after the label column when there is
/// one (`first_col`). The flag reports gradient anchoring changes.
/// `None` when a series has no such group. The lines are
/// compared in the colors written for them ([`paint_as_written`], which takes `cmyk`).
fn series_groups(
    children: &[std::sync::Arc<Node>],
    g: &GraphSpec,
    (right, first_col): (&[bool], usize),
    cmyk: Option<&Document>,
    form: Option<&EditingForm>,
    to_art: Affine,
) -> Option<(HashMap<NodeId, String>, bool)> {
    let file_unit = to_art.determinant().abs().sqrt().recip();
    let mut gradient_anchoring_changes = false;
    let step = columns_per_series(g.kind);
    let mut tags = HashMap::new();
    let mut seen = vec![false; right.len()];
    let cells = if g.filled_lines { g.cells() } else { vec![] };
    for c in children {
        let Some(s) = c.extras().series_index else { continue };
        let s = usize::try_from(s).ok()?;
        // `whichAxis`: 4 right, 0 none given.
        let axis = if *right.get(s)? { 4 } else { 0 };
        let line = draws_lines(g.series_kind(s));
        let slot = seen.get_mut(s)?;
        (!*slot).then_some(())?;
        *slot = true;
        let NodeKind::Group { children: paths, clip: false } = &c.kind else { return None };
        (as_drawn(c) && *c.appearance == Appearance::default() && !paths.is_empty()).then_some(())?;
        let design = draws_design(g, s);
        let inks = SeriesInks::of(paths.iter().map(|p| &**p), file_unit);
        let bands = BandForm::of(g, &cells, s);
        let mut marks = SeriesMarks::new(SeriesForm { line, bands, design }, cmyk.map(|_| 0.0));
        for p in paths {
            as_drawn(p).then_some(())?;
            if design && matches!(p.kind, NodeKind::Group { .. }) {
                continue;
            }
            held_by_series(p).then_some(())?;
            let (fill, outline) = mark_paint(p)?;
            let fill = fill.map(|paint| inks.fill(p, paint));
            let outline = outline.map(|(paint, width, style)| (paint_as_written(inks.stroke(paint), cmyk), width, style));
            marks.add(p, fill, outline)?;
        }
        marks.overprints()?;
        let DrawnPaint { fill, band_fill, stroke } = marks.paint(s)?;
        let fill = fill.or(band_fill);
        let stroke = match stroke {
            SeriesStroke::All((paint, ..)) | SeriesStroke::LinesAlone((paint, ..)) => Some(paint),
            SeriesStroke::Default | SeriesStroke::Unstroked => None,
        };
        let drawn = || paths.iter().map(|p| &**p);
        (inks.held(drawn(), fill.as_ref(), stroke.as_ref(), form) && inks.shared_in_file(drawn(), to_art, form)).then_some(())?;
        gradient_anchoring_changes |= g.series_paints.get(s).is_some_and(|slot| inks.reopen_differently(slot, drawn(), to_art, form));
        tags.insert(c.id, format!("%_2 {} 0 {axis} Go", s * step + first_col));
    }
    seen.iter().all(|s| *s).then_some((tags, gradient_anchoring_changes))
}

/// Whether series `series` of a line or scatter graph has the strokes the graph draws when the series
/// keeps none: each of its `lines` (the strokes of its paths without a fill) in the series' default
/// color of either color mode, as written, and 1 pt wide, and no stroke on its `marks` (those of its
/// filled paths). The caps, joins, miter limit and dashes are not looked at ([`drawn_line_style`]).
/// `cmyk`: the lines are as the editing data of a CMYK document holds them, which has the RGB default
/// colors in CMYK, taken as [`cmyk_default`] takes them within this much of a channel.
pub(crate) fn default_strokes(series: usize, lines: &[Option<Line>], marks: &[Option<Line>], cmyk: Option<f32>) -> bool {
    let default = |(paint, width, _): &Line| default_series_fill(series, paint, cmyk) && (width - SERIES_LINE_WIDTH).abs() < 5e-5;
    lines.iter().all(|line| line.as_ref().is_some_and(default)) && marks.iter().all(Option::is_none)
}

/// Whether `paint` is the default color of series `series` in either color mode, as written, or with `cmyk`, within
/// this much of a channel, its CMYK equivalent ([`cmyk_default`]).
pub(crate) fn default_fill(series: usize, paint: &Paint, cmyk: Option<f32>) -> bool {
    let Paint::Solid { color, swatch: None, .. } = paint else { return false };
    [ColorMode::Rgb, ColorMode::Cmyk].into_iter().any(|mode| as_written(default_series_color(series, mode)) == as_written(*color))
        || cmyk.is_some_and(|within| cmyk_default(series, paint, within))
}

/// Whether `paint` is the CMYK equivalent of the default color of series `series` in an RGB document,
/// as the editing data of a CMYK document holds it ([`in_mode`]): that color, or one of cyan, magenta
/// and yellow with any black that shows within `within` of it in each channel. The equivalent depends
/// on the CMYK profile, and a file can be read with another one than it was written with.
pub(crate) fn cmyk_default(series: usize, paint: &Paint, within: f32) -> bool {
    let Paint::Solid { color, swatch: None, .. } = paint else { return false };
    let default = in_mode(default_series_color(series, ColorMode::Rgb), ColorMode::Cmyk);
    let near = || color.to_rgb().iter().zip(default.to_rgb()).all(|(a, b)| (a - b).abs() <= within);
    *color == default || (matches!(color, Color::Cmyk { c, m, y, .. } if c.min(*m).min(*y) > 0.0) && near())
}

/// Whether path `p`'s strokes have butt caps, miter joins and no dashes, as the lines a graph draws.
fn default_line_style(p: &Node) -> bool {
    p.appearance.items.iter().all(|item| match item {
        AppearanceItem::Stroke(s) if s.visible && !s.paint.is_none() => {
            s.cap == LineCap::Butt && s.join == LineJoin::Miter && s.dash.as_ref().is_none_or(|d| !d.is_dashed())
        }
        _ => true,
    })
}

/// Whether path `p`'s strokes are drawn as a graph draws them: as [`default_line_style`] says, with
/// [`default_corners`].
pub(crate) fn drawn_line_style(p: &Node) -> bool {
    let corners = |item: &AppearanceItem| match item {
        AppearanceItem::Stroke(s) if s.visible && !s.paint.is_none() => default_corners(p, s),
        _ => true,
    };
    default_line_style(p) && p.appearance.items.iter().all(corners)
}

/// Whether stroke `s` cuts off the same corners of path `p` as with the miter limit of the lines a graph
/// draws. Files give other limits to lines without a corner sharp enough for it to matter.
fn default_corners(p: &Node, s: &StrokeLayer) -> bool {
    let drawn = StrokeLayer { miter_limit: StrokeLayer::new(Paint::None, s.width).miter_limit, ..s.clone() };
    let NodeKind::Path { path, .. } = &p.kind else { return true };
    s.miter_limit == drawn.miter_limit
        || path.subpaths.iter().all(|sp| {
            let spike = |s: &StrokeLayer, (a, b): &(PathSeg, PathSeg)| s.miter_tip(sp.closed, a, b).is_some();
            joints(sp).iter().all(|joint| spike(s, joint) == spike(&drawn, joint))
        })
}

/// The stroke a series' `lines` and `marks` ([`default_strokes`]) all have, `Some(None)` when none has
/// one; `None` when they differ.
pub(crate) fn one_stroke(lines: &[Option<Line>], marks: &[Option<Line>]) -> Option<Option<Line>> {
    let mut strokes = lines.iter().chain(marks);
    let stroke = strokes.next().cloned().flatten();
    strokes.all(|s| *s == stroke).then_some(stroke)
}

/// Whether `stroke`, a path's line, has the paint and weight of the thin black outline Draw Filled
/// Lines draws around a band, whatever the series' own line. `cmyk`: the line is as the editing data
/// of a CMYK document holds it.
pub(crate) fn band_outline(stroke: Option<&Line>, cmyk: bool) -> bool {
    stroke.is_some_and(|(paint, width, _)| outlines_band(paint, *width, cmyk))
}

/// Whether `paint` at weight `width` is the outline of a band ([`band_outline`]): black, or with
/// `cmyk` also a rich black (cyan, magenta and yellow with any black, showing at most [`RICH_BLACK`]
/// of a channel), the CMYK equivalent of black that the editing data of a CMYK document holds
/// ([`crate::ai_ops::in_mode`]).
fn outlines_band(paint: &Paint, width: f64, cmyk: bool) -> bool {
    let black = |c: &Color| {
        let shown = c.to_rgb_uncalibrated();
        let rich = cmyk && matches!(c, Color::Cmyk { c, m, y, .. } if c.min(*m).min(*y) > 0.0);
        shown == [0.0; 3] || (rich && shown.iter().all(|v| *v <= RICH_BLACK))
    };
    width == FILLED_LINE_OUTLINE_WIDTH && paint.color().is_some_and(|c| black(&c))
}

/// Whether path `p` is a square with sides along the page's axes, as a data point's default
/// marker and a legend swatch are: four straight sides, the last ending where the first starts, as wide as
/// it is tall. An open path can be one too. In a series with filled lines, every other filled path is a band.
pub(crate) fn square(p: &Node) -> bool {
    let NodeKind::Path { path, .. } = &p.kind else { return false };
    if path.subpaths.iter().filter(|sp| !sp.anchors.is_empty()).count() != 1 {
        return false;
    }
    let near = |a: f64, b: f64| (a - b).abs() <= EDGE;
    let mut sides = vec![];
    for s in path.to_bezpath().segments() {
        let PathSeg::Line(l) = s else { return false };
        if !(near(l.p0.x, l.p1.x) && near(l.p0.y, l.p1.y)) {
            sides.push(l);
        }
    }
    let [first, _, _, last] = sides.as_slice() else { return false };
    let (x0, x1) = sides.iter().fold((f64::INFINITY, f64::NEG_INFINITY), |(lo, hi), l| (lo.min(l.p0.x), hi.max(l.p0.x)));
    let (y0, y1) = sides.iter().fold((f64::INFINITY, f64::NEG_INFINITY), |(lo, hi), l| (lo.min(l.p0.y), hi.max(l.p0.y)));
    near(last.p1.x, first.p0.x)
        && near(last.p1.y, first.p0.y)
        && sides.iter().all(|l| near(l.p0.x, l.p1.x) || near(l.p0.y, l.p1.y))
        && x1 - x0 > EDGE
        && near(x1 - x0, y1 - y0)
}

/// Whether graph `n`'s art is where it was drawn from `g`, neither turned, sheared, moved nor scaled since,
/// so that `g`'s plot is the plot of the art. The pies of a pie graph don't show the plot's edges.
fn unmoved(n: &Node, g: &GraphSpec) -> bool {
    let near = |a: Rect, b: Rect| [a.x0 - b.x0, a.y0 - b.y0, a.x1 - b.x1, a.y1 - b.y1].iter().all(|d| d.abs() <= EDGE);
    let now = match g.placed_art {
        Some(_) => n.children().and_then(|c| graph_art_without_type(c)),
        None => n.geometric_bounds(),
    };
    g.angle == 0.0 && g.shear == 0.0 && g.placed_art.or(g.placed).is_none_or(|drawn| now.is_some_and(|now| near(drawn, now)))
}

/// The position and the sort of pie graph `g`, which the records don't give, from the wedges drawn in
/// its series' groups, `groups` with each one's series: [`PiePosition::Even`] when all pies are the
/// same size, else [`PiePosition::Ratio`] when their sizes follow the rows' totals, and the first
/// [`PieSort`] whose order the wedges are in. `None` when neither fits, when a value is negative, which
/// the graph draws as no wedge, or when the wedges aren't those of the graph's table: from left to
/// right one pie for each row with a value above 0, each around a center of its own, inside the plot
/// and in its row's place across it ([`PIE_PLACE`]), its wedges clockwise from the top, each as large
/// as its value. The pies of a stacked graph share a center.
pub(crate) fn pie_layout<'a>(groups: impl Iterator<Item = (usize, &'a Node)>, g: &GraphSpec) -> Option<(PiePosition, PieSort)> {
    g.rows.iter().flatten().all(|v| *v >= 0.0).then_some(())?;
    let mut wedges = vec![];
    for (series, group) in groups {
        for p in group.children().into_iter().flatten() {
            wedges.extend(wedge(p, series).ok()?);
        }
    }
    wedges.sort_by(|a, b| a.center.x.total_cmp(&b.center.x).then(a.center.y.total_cmp(&b.center.y)));
    let pies: Vec<&[Wedge]> = wedges.chunk_by(|a, b| (a.center - b.center).hypot() <= SAME_PIE).collect();
    // Each row with a pie, and the row's place in the table.
    let (places, rows): (Vec<usize>, Vec<&[f64]>) =
        g.rows.iter().map(Vec::as_slice).enumerate().filter(|(_, row)| row.iter().any(|v| *v > 0.0)).unzip();
    let first = pies.first()?.first()?.radius;
    let plot = g.rect.inflate(SAME_PIE, SAME_PIE);
    let whole = |pie: &&[Wedge]| {
        pie.first().is_some_and(|Wedge { center: c, radius: r, .. }| {
            let inside = c.x - r >= plot.x0 && c.y - r >= plot.y0 && c.x + r <= plot.x1 && c.y + r <= plot.y1;
            inside && pie.iter().all(|w| (w.radius - r).abs() <= SAME_PIE)
        })
    };
    // The graph draws a pie in the middle of its row's share of the plot's width, half way down the plot.
    let across = g.rect.width() / g.rows.len() as f64;
    let in_place = |(pie, row): (&&[Wedge], &usize)| {
        pie.first().is_some_and(|Wedge { center: c, .. }| {
            (c.x - (g.rect.x0 + across * (*row as f64 + 0.5))).abs() <= across * PIE_PLACE + SAME_PIE
                && (c.y - g.rect.center().y).abs() <= g.rect.height() * PIE_PLACE + SAME_PIE
        })
    };
    (pies.len() == rows.len() && pies.iter().all(whole) && pies.iter().zip(&places).all(in_place)).then_some(())?;
    let sort = [PieSort::None, PieSort::All, PieSort::First].into_iter().find(|sort| {
        pies.iter().zip(&rows).all(|(pie, row)| {
            let by = match sort {
                PieSort::None => None,
                PieSort::All => Some(*row),
                PieSort::First => g.rows.first().map(Vec::as_slice),
            };
            drawn_in_order(pie, row, by)
        })
    })?;
    if wedges.iter().all(|w| (w.radius - first).abs() <= SAME_PIE) {
        return Some((PiePosition::Even, sort));
    }
    // The pies by their rows' totals: a larger total never has a smaller pie, equal totals have equal pies.
    let mut sizes: Vec<(f64, f64)> = pies.iter().zip(&rows).filter_map(|(pie, row)| Some((row.iter().sum(), pie.first()?.radius))).collect();
    sizes.sort_by(|(a, _), (b, _)| a.total_cmp(b));
    let by_total = sizes.windows(2).all(|w| match *w {
        [(a, ra), (b, rb)] => rb >= ra - SAME_PIE && (a < b || rb <= ra + SAME_PIE),
        _ => true,
    });
    by_total.then_some((PiePosition::Ratio, sort))
}

/// Whether the wedges of `pie` are where the graph draws those of the table's row `row`: clockwise
/// from the top (the document's y runs down), each over its share of the row, in the order of the
/// series or, with `by`, from the series with the largest value in `by` to the smallest; one wedge for
/// each value large enough to see.
fn drawn_in_order(pie: &[Wedge], row: &[f64], by: Option<&[f64]>) -> bool {
    let value = |of: &[f64], s: usize| of.get(s).copied().unwrap_or(0.0);
    let mut order: Vec<usize> = (0..row.len()).collect();
    if let Some(by) = by {
        order.sort_by(|a, b| value(by, *b).total_cmp(&value(by, *a)));
    }
    let total: f64 = row.iter().sum();
    let mut arcs = vec![(0.0, 0.0); row.len()];
    let mut from = -FRAC_PI_2;
    for s in order {
        let sweep = value(row, s) / total * TAU;
        if let Some(arc) = arcs.get_mut(s) {
            *arc = (from, sweep);
        }
        from += sweep;
    }
    let mut drawn = vec![false; row.len()];
    let placed = pie.iter().all(|w| {
        let (Some(&(from, sweep)), Some(drawn)) = (arcs.get(w.series), drawn.get_mut(w.series)) else { return false };
        if std::mem::replace(drawn, true) {
            return false;
        }
        let slack = slack(w.radius);
        // An arc that goes around more than its value's share draws another shape between the same ends.
        if (w.turned - sweep).abs() * w.radius > slack * 2.0 {
            return false;
        }
        let at = |angle: f64, p: Point| (w.center + Vec2::from_angle(angle) * w.radius - p).hypot() <= slack;
        match w.ends {
            Some((a, b)) => {
                // Of the two arcs between the ends, the one the wedge's own arc goes through.
                let past = ((w.through - w.center).atan2() - from).rem_euclid(TAU);
                let ends = (at(from, a) && at(from + sweep, b)) || (at(from, b) && at(from + sweep, a));
                ends && (past * w.radius <= sweep * w.radius + slack || (TAU - past) * w.radius <= slack)
            }
            None => (TAU - sweep) * w.radius <= slack,
        }
    });
    // A value without a wedge is one too small to see.
    let radius = pie.first().map_or(0.0, |w| w.radius);
    placed && arcs.iter().zip(&drawn).all(|((_, sweep), drawn)| *drawn || sweep * radius <= slack(radius))
}

/// How far a point of a pie of radius `radius` may be from where the graph draws it: an arc's curves
/// only come close to a circle, and other programs round its share of the pie.
fn slack(radius: f64) -> f64 {
    SAME_PIE.max(radius * 0.01)
}

/// A wedge of a pie, as measured in the art.
struct Wedge {
    center: Point,
    radius: f64,
    series: usize,
    /// Where its arc meets its two sides; `None` for a whole circle.
    ends: Option<(Point, Point)>,
    /// A point of its arc between the ends.
    through: Point,
    /// How far its arc turns around the center, in radians, every way it goes counted.
    turned: f64,
}

/// The wedge of series `series` that path `p` draws: two straight sides of one length from the pie's
/// center, joined by an arc, or a whole circle, with or without a line to its center. `Ok(None)` for a
/// legend swatch ([`square`]) and for a wedge too thin to measure, with or without curves. `Err` for any
/// other shape, which a graph drawn again would not have.
fn wedge(p: &Node, series: usize) -> Result<Option<Wedge>, ()> {
    let NodeKind::Path { path, .. } = &p.kind else { return Err(()) };
    if path.subpaths.iter().filter(|sp| !sp.anchors.is_empty()).count() != 1 {
        return Err(());
    }
    let near = |a: Point, b: Point| (a - b).hypot() <= EDGE;
    let (mut sides, mut curves) = (vec![], vec![]);
    for s in path.to_bezpath().segments() {
        match s {
            PathSeg::Line(l) if near(l.p0, l.p1) => {}
            PathSeg::Line(l) => sides.push(l),
            _ => curves.push(s),
        }
    }
    let chord = |s: &PathSeg| (s.end() - s.start()).hypot();
    let Some(through) = curves.iter().max_by(|a, b| chord(a).total_cmp(&chord(b))).map(|s| s.eval(0.5)) else {
        // Out from the center and straight back: a wedge with next to no arc.
        let back = sides.first().zip(sides.last()).is_none_or(|(first, last)| (first.p0 - last.p1).hypot() <= SAME_PIE);
        let thin = back && sides.iter().filter(|l| (l.p1 - l.p0).hypot() > SAME_PIE).count() <= 2;
        return if thin || square(p) { Ok(None) } else { Err(()) };
    };
    let b = p.geometric_bounds().ok_or(())?;
    // Whether the path's bounds are those of a circle of radius `r`.
    let round = |r: f64| b.width() > EDGE && (b.width() - r * 2.0).abs() <= slack(r) && (b.height() - r * 2.0).abs() <= slack(r);
    let (center, radius, ends) = match sides.as_slice() {
        [] if round(b.width() / 2.0) => (b.center(), b.width() / 2.0, None),
        [one, other] => {
            let radius = (one.p1 - one.p0).hypot();
            let corners = [(one.p0, one.p1), (one.p1, one.p0)].into_iter().flat_map(|c| [(c, other.p0, other.p1), (c, other.p1, other.p0)]);
            let shared: Vec<_> = corners.filter(|((center, _), same, _)| near(*center, *same)).map(|((c, a), _, b)| (c, a, b)).collect();
            match shared.as_slice() {
                _ if (radius - (other.p1 - other.p0).hypot()).abs() > SAME_PIE => return Err(()),
                [(center, one, other)] => (*center, radius, Some((*one, *other))),
                // Both ends of the sides meet: a whole circle, with the center in the middle of its
                // bounds, or a wedge with next to no arc.
                [(p, ..), (q, ..)] if round(radius) => {
                    let off = |p: &Point| (*p - b.center()).hypot();
                    (if off(p) < off(q) { *p } else { *q }, radius, None)
                }
                [_, _] => return Ok(None),
                _ => return Err(()),
            }
        }
        _ => return Err(()),
    };
    // Each curve stays on the circle from end to end. A cubic's squared distance from the center is of
    // degree 6, so it can't stray far between this many points without straying at one of them.
    let on_circle = curves.iter().all(|s| (0..=16).all(|i| ((s.eval(f64::from(i) / 16.0) - center).hypot() - radius).abs() <= slack(radius)));
    on_circle.then_some(()).ok_or(())?;
    let angle = |s: &PathSeg, i: i32| (s.eval(f64::from(i) / 16.0) - center).atan2();
    let turn = |s: &PathSeg| (0..16).map(|i| ((angle(s, i + 1) - angle(s, i) + PI).rem_euclid(TAU) - PI).abs()).sum::<f64>();
    let turned = curves.iter().map(turn).sum();
    Ok(Some(Wedge { center, radius, series, ends, through, turned }))
}

/// Whether an opacity mask is applied to `n`, which may hide any part of it.
pub(crate) fn masked(n: &Node) -> bool {
    n.extras().mask.as_ref().is_some_and(|m| !m.disabled)
}

/// Whether `art` draws the edges `needed` of plot `plot` as straight lines, each a shown path of one
/// subpath with a plain line ([`plain_paint`]) in a shown group, as the reader finds the axes. A line under
/// an opacity mask ([`masked`]) doesn't count, nor does one at the zero of the scale in a series' group, which
/// `series` picks: a series of zeros has one there.
fn draws_axes(art: &Node, (plot, needed): (Plot, Edges), series: &dyn Fn(&Node) -> bool) -> bool {
    let mut drawn = Edges::default();
    let mut stack = vec![(art, false)];
    while let Some((n, in_series)) = stack.pop() {
        if !n.visible || n.opacity <= 0.0 || (masked(n) && !std::ptr::eq(n, art)) || drawn.cover(needed) {
            continue;
        }
        let in_series = in_series || series(n);
        match &n.kind {
            NodeKind::Group { children, clip: false } => stack.extend(children.iter().map(|c| (&**c, in_series))),
            NodeKind::Path { .. } if plain_paint(n).is_some_and(|(_, line)| line.is_some()) => {
                drawn = drawn.with(edges_drawn(n, plot).axes_of(in_series));
            }
            _ => {}
        }
    }
    drawn.cover(needed)
}

/// Which left, right, and bottom edges of `plot` (the document's y runs down) path `p` has straight segments along,
/// and whether it draws a line at the zero of the scale. The zero match excludes guides and sides of closed or filled
/// subpaths taller than [`EDGE`]. Flat subpaths can count as lines at zero.
pub(crate) fn edges_drawn(p: &Node, plot: Plot) -> Edges {
    let NodeKind::Path { path, guide, .. } = &p.kind else { return Edges::default() };
    let filled = p.appearance.has_drawn_fill();
    path.subpaths.iter().fold(Edges::default(), |edges, sp| {
        let mut line = kurbo::BezPath::new();
        sp.to_bezpath_into(&mut line);
        let along = edges_along(line.segments(), plot);
        let shape = (filled || closed_outline(sp)) && line.bounding_box().height() > EDGE;
        edges.with(Edges { zero: along.zero && !guide && !shape, ..along })
    })
}

/// Whether subpath `sp` is closed, or ends where it starts.
fn closed_outline(sp: &SubPath) -> bool {
    sp.closed || sp.anchors.first().zip(sp.anchors.last()).is_some_and(|(a, b)| a.p == b.p)
}

/// The edges of `plot` that `segments` draw as straight lines from corner to corner, and whether one goes from
/// side to side at the zero of its scale.
fn edges_along(segments: impl Iterator<Item = PathSeg>, Plot { rect: plot, zero }: Plot) -> Edges {
    let near = |a: Point, b: Point| (a - b).hypot() <= EDGE;
    let on = |s: &PathSeg, a: Point, b: Point| match s {
        PathSeg::Line(l) => (near(l.p0, a) && near(l.p1, b)) || (near(l.p0, b) && near(l.p1, a)),
        _ => false,
    };
    let (top_left, top_right) = (Point::new(plot.x0, plot.y0), Point::new(plot.x1, plot.y0));
    let (bottom_left, bottom_right) = (Point::new(plot.x0, plot.y1), Point::new(plot.x1, plot.y1));
    let (zero_left, zero_right) = (Point::new(plot.x0, zero), Point::new(plot.x1, zero));
    segments.fold(Edges::default(), |edges, s| {
        edges.with(Edges {
            left: on(&s, top_left, bottom_left),
            right: on(&s, top_right, bottom_right),
            bottom: on(&s, bottom_left, bottom_right),
            zero: on(&s, zero_left, zero_right),
        })
    })
}

/// Graphs built as the graph tools draw them, for the writers' tests.
#[cfg(any(test, feature = "work-count"))]
// A fixture for tests, here and in the crate that writes graphs.
#[allow(clippy::unwrap_used)]
pub mod sample {
    use std::sync::Arc;

    use craft_geom::{PathData, Point, Rect, shapes};
    use vectorcraft_color::{Color, Paint};
    use vectorcraft_doc::{
        ColorMode, ColumnDesign, ColumnType, Document, Fractions, GraphDesign, GraphKind, GraphSpec, LabelRows, LineCap, LineJoin, Node, NodeKind,
        PiePosition, PieSort, SeriesPaint, SeriesStrokeStyle, TickLength, ValueAxisSide,
    };

    use super::labels::sample as labels;
    use super::{Appearance, columns_per_series, draws_design, draws_lines};

    /// The default color of series `i` in an RGB document.
    fn default_series_color(i: usize) -> Color {
        super::default_series_color(i, ColorMode::Rgb)
    }

    /// A graph of kind `kind`: series East and West, categories Q1 to Q3, West blank in Q2, on the
    /// plot 100 100 300 250.
    pub fn spec(kind: GraphKind) -> GraphSpec {
        let mut g = GraphSpec {
            kind,
            rect: Rect::new(100.0, 100.0, 300.0, 250.0),
            series: vec!["East".into(), "West".into()],
            categories: vec!["Q1".into(), "Q2".into(), "Q3".into()],
            ..GraphSpec::default()
        };
        g.set_cells(vec![vec![Some(5.0), Some(3.0)], vec![Some(7.0), None], vec![Some(4.0), Some(6.0)]]);
        g
    }

    fn path(doc: &mut Document, p: PathData, fill: Paint, stroke: Paint) -> Arc<Node> {
        Arc::new(Node::path(doc.alloc_id(), p, Appearance::basic(fill, stroke, 1.0)))
    }

    /// The wedges of series `s` of pie graph `g`, one pie for each row, clockwise from the top: side by
    /// side, of one size or sized by their totals, or all on the plot's center.
    fn wedges(g: &GraphSpec, s: usize) -> Vec<PathData> {
        let r = g.rect;
        let total = |row: &[f64]| row.iter().map(|v| v.max(0.0)).sum::<f64>();
        let biggest = g.rows.iter().map(|row| total(row)).fold(0.0, f64::max);
        let across = r.width() / g.rows.len() as f64;
        let mut out = vec![];
        for (c, row) in g.rows.iter().enumerate() {
            let Some(v) = row.get(s).copied().filter(|v| *v > 0.0) else { continue };
            let size = if g.pie_position == PiePosition::Even { 1.0 } else { (total(row) / biggest).sqrt() };
            let radius = across.min(r.height()) / 2.0 * 0.9 * size;
            let center = if g.pie_position == PiePosition::Stacked { r.center() } else { Point::new(r.x0 + across * (c as f64 + 0.5), r.center().y) };
            let turn = |v: f64| v / total(row) * std::f64::consts::TAU;
            let start = turn(total(&row[..s])) - std::f64::consts::FRAC_PI_2;
            let mut bp = kurbo::BezPath::new();
            bp.move_to(center);
            bp.line_to(center + kurbo::Vec2::from_angle(start) * radius);
            kurbo::Arc::new(center, (radius, radius), start, turn(v), 0.0).to_cubic_beziers(0.01, |a, b, p| bp.curve_to(a, b, p));
            bp.close_path();
            out.push(PathData::from_bezpath(&bp));
        }
        out
    }

    /// Graph `g` drawn as a group: a group of each series' marks (one of the line or scatter type as an
    /// unfilled line, or with filled lines as an outlined band and its markers, a pie graph's as
    /// [`wedges`], the others' as filled columns), its axes but for a pie graph, a line on each edge of the
    /// plot the value axis is on and one on its bottom edge, black or with the stroke the graph keeps for
    /// them, and a legend of a swatch for each series, with the labels of each kind the graph keeps a
    /// character style for ([`labels::drawn`]); its series groups named after the series.
    pub fn graph(doc: &mut Document, g: GraphSpec) -> Node {
        let r = g.rect;
        let cells = g.cells();
        let step = columns_per_series(g.kind);
        let width = cells.first().map_or(0, Vec::len).div_ceil(step);
        let mut members = vec![];
        if g.kind != GraphKind::Pie {
            let kept = g.label_styles.axis_rows.as_ref().map(|r| &r.paint);
            let line = kept.and_then(|p| p.stroke.clone()).unwrap_or(Paint::solid(Color::BLACK));
            let line = Appearance::basic(Paint::None, line, kept.and_then(|p| p.stroke_width).unwrap_or(1.0));
            let upright = |x: f64| (Point::new(x, r.y0), Point::new(x, r.y1));
            let edges = [
                (g.value_axis != ValueAxisSide::Right).then(|| upright(r.x0)),
                (g.value_axis != ValueAxisSide::Left).then(|| upright(r.x1)),
                Some((Point::new(r.x0, r.y1), Point::new(r.x1, r.y1))),
            ];
            let axes = edges.into_iter().flatten().map(|(a, b)| Arc::new(Node::path(doc.alloc_id(), shapes::line(a, b), line.clone()))).collect();
            members.push(Arc::new(Node::group(doc.alloc_id(), axes)));
        }
        for s in 0..width {
            let gray = Paint::solid(Color::gray(0.2 + 0.3 * s as f32));
            let points: Vec<Point> = cells
                .iter()
                .enumerate()
                .filter_map(|(c, row)| {
                    let y = r.y1 - row.get(s * step).copied().flatten()? * 10.0;
                    let x = if step == 2 { row.get(s * step + 1).copied().flatten()? * 10.0 } else { 20.0 + 60.0 * c as f64 + 15.0 * s as f64 };
                    Some(Point::new(r.x0 + x, y))
                })
                .collect();
            let marks: Vec<Arc<Node>> = if g.kind == GraphKind::Pie {
                wedges(&g, s).into_iter().map(|w| path(doc, w, gray.clone(), Paint::solid(Color::WHITE))).collect()
            } else if draws_lines(g.series_kind(s)) && g.filled_lines {
                // A band around the line, as wide as the Line Width, with the thin black outline, and a
                // marker on each point.
                let half = g.filled_line_width() / 2.0;
                let mut bp = kurbo::BezPath::new();
                for (i, p) in points.iter().enumerate() {
                    if i == 0 { bp.move_to((p.x, p.y - half)) } else { bp.line_to((p.x, p.y - half)) }
                }
                for p in points.iter().rev() {
                    bp.line_to((p.x, p.y + half));
                }
                bp.close_path();
                let band = Node::path(
                    doc.alloc_id(),
                    PathData::from_bezpath(&bp),
                    Appearance::basic(gray.clone(), Paint::solid(Color::BLACK), super::FILLED_LINE_OUTLINE_WIDTH),
                );
                let mut marks = vec![Arc::new(band)];
                marks.extend(points.iter().map(|p| path(doc, shapes::rectangle(Rect::from_center_size(*p, (5.0, 5.0))), gray.clone(), Paint::None)));
                marks
            } else if draws_lines(g.series_kind(s)) {
                let mut bp = kurbo::BezPath::new();
                for (i, p) in points.iter().enumerate() {
                    if i == 0 { bp.move_to(*p) } else { bp.line_to(*p) }
                }
                vec![path(doc, PathData::from_bezpath(&bp), Paint::None, gray)]
            } else {
                points.iter().map(|p| path(doc, shapes::rectangle(Rect::new(p.x, p.y, p.x + 10.0, r.y1)), gray.clone(), Paint::None)).collect()
            };
            let mut series = Node::group(doc.alloc_id(), marks);
            series.name = Some(g.series.get(s * step).cloned().unwrap_or_else(|| format!("Series {}", s + 1)));
            series.extras_mut().series_index = Some(s as u32);
            members.push(Arc::new(series));
        }
        let mut swatches: Vec<Arc<Node>> = (0..width)
            .map(|s| {
                let y = r.y0 + 12.0 * s as f64;
                path(
                    doc,
                    shapes::rectangle(Rect::new(r.x1 + 10.0, y, r.x1 + 18.0, y + 8.0)),
                    Paint::solid(Color::gray(0.2 + 0.3 * s as f32)),
                    Paint::None,
                )
            })
            .collect();
        swatches.extend(labels::drawn(doc, &g));
        members.push(Arc::new(Node::group(doc.alloc_id(), swatches)));
        let mut n = Node::group(doc.alloc_id(), members);
        n.extras_mut().graph = Some(Box::new(g));
        n
    }

    /// Draw the horizontal axis line of `n`, a graph [`graph`] drew, at the height `y`.
    pub(super) fn move_axis_line(n: &mut Node, y: f64) {
        let axes = n.children_mut().and_then(|members| members.first_mut()).unwrap();
        let line = Arc::make_mut(axes).children_mut().and_then(|lines| lines.last_mut()).unwrap();
        let b = line.geometric_bounds().unwrap();
        if let NodeKind::Path { path, .. } = &mut Arc::make_mut(line).kind {
            *path = shapes::line(Point::new(b.x0, y), Point::new(b.x1, y));
        }
    }

    /// The graph `g` in a document as [`document`] has it, with its horizontal axis line at the height `y`.
    fn with_axis_line_at(g: GraphSpec, y: f64) -> Document {
        let mut doc = document(g);
        let layer = Arc::make_mut(&mut doc.layers[0]);
        if let Some(n) = layer.children_mut().and_then(|c| c.last_mut()) {
            move_axis_line(Arc::make_mut(n), y);
        }
        doc
    }

    /// Graphs with values or limits below 0 and their horizontal axis line where the graph tools draw it, at the zero
    /// of the scale or on the edge nearest it, and one with that line on the plot's bottom edge.
    fn kept_below_zero() -> Vec<(&'static str, Document)> {
        // The values are from -5 to 10, in steps of 5: 0 is 50 of the plot's 150 points up.
        let mixed = |kind: GraphKind| {
            let mut g = spec(kind);
            g.set_cells(vec![vec![Some(-5.0), Some(3.0)], vec![Some(10.0), None], vec![Some(4.0), Some(6.0)]]);
            g
        };
        let mut stacked = spec(GraphKind::StackedColumn);
        // The columns stack to 10 above 0 and to 5 below it.
        stacked.set_cells(vec![vec![Some(-2.0), Some(-3.0)], vec![Some(7.0), Some(3.0)], vec![Some(4.0), Some(-1.0)]]);
        let mut points = spec(GraphKind::Scatter);
        // Each point's height, then its place across.
        points.set_cells(vec![vec![Some(-5.0), Some(3.0)], vec![Some(10.0), Some(2.0)], vec![Some(4.0), Some(6.0)]]);
        let limited = |lo: f64, hi: f64| {
            let mut g = mixed(GraphKind::Line);
            (g.ticks, g.axis_min, g.axis_max) = (4, Some(lo), Some(hi));
            g
        };
        let mut right = mixed(GraphKind::Column);
        right.value_axis = ValueAxisSide::Right;
        let mut painted = mixed(GraphKind::Column);
        painted.label_styles.axis_rows = Some(painted_axes());
        vec![
            ("columns below 0", with_axis_line_at(mixed(GraphKind::Column), 200.0)),
            ("columns stacked below 0", with_axis_line_at(stacked, 200.0)),
            ("a line below 0", with_axis_line_at(mixed(GraphKind::Line), 200.0)),
            ("an area below 0", with_axis_line_at(mixed(GraphKind::Area), 200.0)),
            ("points below 0", with_axis_line_at(points, 200.0)),
            ("columns below 0 with the value axis on the right", with_axis_line_at(right, 200.0)),
            ("columns below 0 with painted axis lines", with_axis_line_at(painted, 200.0)),
            ("limits around 0", with_axis_line_at(limited(-20.0, 40.0), 200.0)),
            ("limits below 0", with_axis_line_at(limited(-40.0, -20.0), 100.0)),
            ("columns below 0 with the axis line on the bottom edge", document(mixed(GraphKind::Column))),
        ]
    }

    /// A 400 × 300 document holding `g` drawn by [`graph`] on its layer.
    pub fn document(g: GraphSpec) -> Document {
        let mut doc = Document::new(400.0, 300.0);
        let layer = doc.layers[0].id;
        let n = graph(&mut doc, g);
        doc.insert(Some(layer), usize::MAX, n).unwrap();
        doc
    }

    /// A line or scatter graph (`kind`) as the graph tools draw it by default: each series' line 1 pt
    /// wide, here in the color `color` gives it, with a marker that has no stroke.
    fn with_markers(kind: GraphKind, color: &dyn Fn(usize) -> Color) -> Document {
        with_markers_mitered(kind, color, None)
    }

    /// [`with_markers`], its lines with the miter limit `miter_limit`, or the one graphs draw.
    fn with_markers_mitered(kind: GraphKind, color: &dyn Fn(usize) -> Color, miter_limit: Option<f64>) -> Document {
        let mut doc = Document::new(400.0, 300.0);
        let mut n = graph(&mut doc, spec(kind));
        for c in n.children_mut().into_iter().flatten() {
            let Some(s) = c.extras().series_index.and_then(|s| usize::try_from(s).ok()) else { continue };
            let fill = Paint::solid(default_series_color(s));
            let marker = path(&mut doc, shapes::rectangle(Rect::new(150.0, 150.0, 155.0, 155.0)), fill, Paint::None);
            if let Some(marks) = Arc::make_mut(c).children_mut() {
                for m in marks.iter_mut() {
                    let mut line = Appearance::basic(Paint::None, Paint::solid(color(s)), 1.0);
                    if let Some((stroke, limit)) = line.stroke_mut().zip(miter_limit) {
                        stroke.miter_limit = limit;
                    }
                    Arc::make_mut(m).appearance = line.into();
                }
                marks.push(marker);
            }
        }
        let layer = doc.layers[0].id;
        doc.insert(Some(layer), usize::MAX, n).unwrap();
        doc
    }

    /// The graph `g` keeping the paints `paints` for its series, whose marks are drawn as the graph draws them by
    /// default, so that only its records tell those paints.
    pub fn painted_in_records(mut g: GraphSpec, paints: Vec<SeriesPaint>) -> Document {
        let mut doc = Document::new(400.0, 300.0);
        g.series_paints = paints;
        let filled_lines = g.filled_lines;
        let kinds: Vec<GraphKind> = (0..g.series_count()).map(|s| g.series_kind(s)).collect();
        let mut n = graph(&mut doc, g);
        for c in n.children_mut().into_iter().flatten() {
            let Some(s) = c.extras().series_index.and_then(|s| usize::try_from(s).ok()) else { continue };
            let (color, width) = (Paint::solid(default_series_color(s)), kinds[s].default_mark_stroke_width());
            let mark = if width > 0.0 {
                Appearance::basic(color.clone(), Paint::solid(Color::WHITE), width)
            } else {
                Appearance::basic(color.clone(), Paint::None, 0.0)
            };
            let line = match (draws_lines(kinds[s]), filled_lines) {
                (false, _) => None,
                (true, false) => Some(Appearance::basic(Paint::None, color, 1.0)),
                (true, true) => Some(Appearance::basic(color, Paint::solid(Color::BLACK), super::FILLED_LINE_OUTLINE_WIDTH)),
            };
            let marker = Node::path(doc.alloc_id(), shapes::rectangle(Rect::new(150.0, 150.0, 155.0, 155.0)), mark.clone());
            let Some(marks) = Arc::make_mut(c).children_mut() else { continue };
            for (i, m) in marks.iter_mut().enumerate() {
                Arc::make_mut(m).appearance = line.clone().filter(|_| i == 0).unwrap_or_else(|| mark.clone()).into();
            }
            if line.is_some() {
                marks.push(Arc::new(marker));
            }
        }
        let layer = doc.layers[0].id;
        doc.insert(Some(layer), usize::MAX, n).unwrap();
        doc
    }

    /// The graph `g`, which keeps no paint, with each path of its series painted by `look`. That is told whether the path is
    /// the line or the band of the series.
    fn repainted(g: GraphSpec, look: &dyn Fn(bool) -> Appearance) -> Document {
        let mut doc = painted_in_records(g, vec![]);
        for n in doc.layers.iter_mut().filter_map(|l| Arc::make_mut(l).children_mut()).flatten() {
            for c in Arc::make_mut(n).children_mut().into_iter().flatten().filter(|c| c.extras().series_index.is_some()) {
                for p in Arc::make_mut(c).children_mut().into_iter().flatten() {
                    let p = Arc::make_mut(p);
                    let line = p.appearance.fill().is_none_or(|f| f.paint.is_none());
                    let band = p.appearance.stroke().is_some_and(|s| s.width == super::FILLED_LINE_OUTLINE_WIDTH);
                    p.appearance = look(line || band).into();
                }
            }
        }
        doc
    }

    /// Graphs whose drawn series alone tell their paint, each with the paint that the graph keeps for its first series:
    /// series without a fill, a line beside marks without a stroke, and bands that aren't painted as their marks.
    pub fn painted_in_art() -> Vec<(&'static str, Document, SeriesPaint)> {
        let [red, blue] = [Color::rgb(1.0, 0.0, 0.0), Color::rgb(0.0, 0.0, 1.0)].map(Paint::solid);
        let default = || Paint::solid(default_series_color(0));
        let one = || {
            let mut g = spec(GraphKind::Line);
            (g.series, g.filled_lines) = (vec!["East".into()], true);
            g.set_cells(vec![vec![Some(5.0)], vec![Some(7.0)], vec![Some(4.0)]]);
            g
        };
        let band = |fill: &Paint| Appearance::basic(fill.clone(), Paint::solid(Color::BLACK), super::FILLED_LINE_OUTLINE_WIDTH);
        let stroked = |fill: &Paint| Appearance::basic(fill.clone(), blue.clone(), 2.0);
        let bare = |fill: &Paint| Appearance::basic(fill.clone(), Paint::None, 0.0);
        let bands = |fill: &Paint, mark: Appearance| repainted(one(), &|line| if line { band(fill) } else { mark.clone() });
        // The two points are 60 pt apart on a level line, so the band is a square.
        let mut level = one();
        (level.line_width, level.categories) = (Some(60.0), vec!["Q1".into(), "Q2".into()]);
        level.set_cells(vec![vec![Some(5.0)]; 2]);
        let square_band = repainted(level, &|line| if line { band(&Paint::None) } else { bare(&default()) });
        let unfilled_bands = SeriesPaint { band_fill: Some(Paint::None), ..SeriesPaint::default() };
        let blue_stroke = SeriesPaint { stroke: Some(blue.clone()), stroke_width: Some(2.0), ..SeriesPaint::default() };
        let hollow = SeriesPaint { fill: Some(Paint::None), ..blue_stroke.clone() };
        let mut cases: Vec<_> = [("columns", GraphKind::Column), ("areas", GraphKind::Area), ("wedges", GraphKind::Pie)]
            .into_iter()
            .map(|(what, kind)| (what, repainted(spec(kind), &|_| stroked(&Paint::None)), hollow.clone()))
            .collect();
        let line = Appearance::basic(Paint::None, blue.clone(), 1.0);
        for (what, fill) in [("a blue line beside red marks", red.clone()), ("a blue line beside marks without paint", Paint::None)] {
            let drawn = repainted(spec(GraphKind::Line), &|l| if l { line.clone() } else { bare(&fill) });
            cases.push((what, drawn, SeriesPaint { fill: Some(fill), stroke: Some(blue.clone()), ..SeriesPaint::default() }));
        }
        let overprinted = repainted(one(), &|line| {
            let mut ap = if line { band(&red) } else { stroked(&red) };
            if let Some(stroke) = ap.stroke_mut() {
                stroke.overprint = line;
            }
            ap
        });
        cases.extend([
            (
                "red bands beside marks in the default color",
                bands(&red, bare(&default())),
                SeriesPaint { stroke: Some(red.clone()), ..SeriesPaint::default() },
            ),
            (
                "red bands beside marks with a blue stroke",
                bands(&red, stroked(&default())),
                SeriesPaint { band_fill: Some(red.clone()), ..blue_stroke.clone() },
            ),
            ("bands without a fill", bands(&Paint::None, bare(&default())), unfilled_bands.clone()),
            ("a square band without a fill", square_band, unfilled_bands),
            ("bands and marks without a fill", bands(&Paint::None, stroked(&Paint::None)), hollow),
            ("bands with an overprinted outline", overprinted, SeriesPaint { fill: Some(red), band_overprint: Some(true), ..blue_stroke }),
        ]);
        cases
    }

    /// A paint for the first series, red with a dashed blue stroke 3 points wide, and one for the second, green
    /// without a stroke.
    pub fn by_hand() -> Vec<SeriesPaint> {
        let dash = Some(vectorcraft_doc::Dash { pattern: vec![6.0, 3.0], offset: 1.0, align_corners: false });
        vec![
            SeriesPaint {
                fill: Some(Paint::solid(Color::rgb(1.0, 0.0, 0.0))),
                stroke: Some(Paint::solid(Color::rgb(0.0, 0.0, 1.0))),
                stroke_width: Some(3.0),
                stroke_style: Some(SeriesStrokeStyle { cap: LineCap::Round, join: LineJoin::Bevel, miter_limit: 4.0, dash }),
                fill_overprint: true,
                stroke_overprint: true,
                ..SeriesPaint::default()
            },
            SeriesPaint { fill: Some(Paint::solid(Color::rgb(0.0, 1.0, 0.0))), stroke: Some(Paint::None), ..SeriesPaint::default() },
        ]
    }

    /// A graph of `kind` that keeps `paint` for its first series and draws each filled mark of it with that: its fill or,
    /// with `stroke`, its stroke 2 points wide. The second series is drawn by default.
    pub fn inked(kind: GraphKind, paint: &Paint, stroke: bool) -> Document {
        let kept = if stroke {
            SeriesPaint { stroke: Some(paint.clone()), stroke_width: Some(2.0), ..SeriesPaint::default() }
        } else {
            SeriesPaint { fill: Some(paint.clone()), ..SeriesPaint::default() }
        };
        let mut doc = painted_in_records(spec(kind), vec![kept]);
        for n in doc.layers.iter_mut().filter_map(|l| Arc::make_mut(l).children_mut()).flatten() {
            for c in Arc::make_mut(n).children_mut().into_iter().flatten().filter(|c| c.extras().series_index == Some(0)) {
                for p in Arc::make_mut(c).children_mut().into_iter().flatten() {
                    let p = Arc::make_mut(p);
                    let Some(own) = p.appearance.fill().map(|f| f.paint.clone()).filter(|own| !own.is_none()) else { continue };
                    if stroke {
                        p.appearance = Appearance::basic(own, paint.clone(), 2.0).into();
                    } else if let Some(f) = p.appearance.fill_mut() {
                        f.paint = paint.clone();
                    }
                }
            }
        }
        doc
    }

    /// Graphs of each kind of series, each series painted as [`by_hand`] says and drawn by default
    /// ([`painted_in_records`]).
    pub fn painted_kinds() -> Vec<(&'static str, Document)> {
        let mut filled = spec(GraphKind::Line);
        filled.filled_lines = true;
        let mut pairs = spec(GraphKind::Scatter);
        pairs.series = vec!["East".into(), String::new(), "West".into(), String::new()];
        pairs.set_cells(vec![vec![Some(5.0), Some(3.0), Some(1.0), Some(2.0)], vec![Some(7.0), Some(8.0), Some(4.0), Some(9.0)]]);
        pairs.categories.truncate(2);
        [
            ("column", spec(GraphKind::Column)),
            ("stacked column", spec(GraphKind::StackedColumn)),
            ("area", spec(GraphKind::Area)),
            ("pie", spec(GraphKind::Pie)),
            ("line", spec(GraphKind::Line)),
            ("filled lines", filled),
            ("scatter", pairs),
        ]
        .into_iter()
        .map(|(what, g)| (what, painted_in_records(g, by_hand())))
        .collect()
    }

    /// The name of the design the graphs [`designed`] makes use.
    const STAR: &str = "Star (é)";

    /// A design's art as it is drawn in a document: around an unpainted rectangle of 20 × 30 pt, a red
    /// ellipse with a dashed 1 pt line in a group of its own, a gray open path past the rectangle, and a
    /// guide.
    pub(crate) fn star(doc: &mut Document) -> Node {
        let frame = path(doc, shapes::rectangle(Rect::new(40.0, 50.0, 60.0, 80.0)), Paint::None, Paint::None);
        let mut body = path(
            doc,
            shapes::ellipse(Rect::new(42.0, 52.0, 58.0, 68.0)),
            Paint::solid(Color::rgb(1.0, 0.0, 0.0)),
            Paint::solid(Color::cmyk(0.0, 0.0, 0.0, 1.0)),
        );
        if let Some(st) = Arc::make_mut(&mut body).appearance.stroke_mut() {
            st.dash = Some(vectorcraft_doc::Dash { pattern: vec![4.0, 2.0], offset: 0.0, align_corners: false });
        }
        let body = Arc::new(Node::group(doc.alloc_id(), vec![body]));
        let tail = path(doc, shapes::line(Point::new(50.0, 68.0), Point::new(50.0, 85.0)), Paint::None, Paint::solid(Color::gray(0.5)));
        let mut guide = path(doc, shapes::line(Point::new(40.0, 70.0), Point::new(60.0, 70.0)), Paint::None, Paint::None);
        if let vectorcraft_doc::NodeKind::Path { guide, .. } = &mut Arc::make_mut(&mut guide).kind {
            *guide = true;
        }
        Node::group(doc.alloc_id(), vec![frame, body, tail, guide])
    }

    /// The graph of type `kind` changed by `f`, in a document whose one design, [`STAR`], has the art
    /// `art` gives. Each series drawn with a design has a group for each copy of it, a line or scatter
    /// graph's beside its line.
    fn designed(kind: GraphKind, f: &dyn Fn(&mut GraphSpec), art: &dyn Fn(&mut Document) -> Node) -> Document {
        let mut doc = Document::new(400.0, 300.0);
        let art = Arc::new(art(&mut doc));
        doc.graph_designs = vec![GraphDesign { name: STAR.into(), art }];
        let mut g = spec(kind);
        f(&mut g);
        let mut n = graph(&mut doc, g.clone());
        for c in n.children_mut().into_iter().flatten() {
            let Some(s) = c.extras().series_index.and_then(|s| usize::try_from(s).ok()) else { continue };
            if !draws_design(&g, s) {
                continue;
            }
            let Some(marks) = Arc::make_mut(c).children_mut() else { continue };
            let places: Vec<Rect> = if draws_lines(g.series_kind(s)) {
                vec![Rect::new(120.0, 120.0, 125.0, 125.0), Rect::new(180.0, 150.0, 185.0, 155.0)]
            } else {
                marks.drain(..).filter_map(|m| m.geometric_bounds()).collect()
            };
            for r in places {
                let mark = path(&mut doc, shapes::rectangle(r), Paint::solid(Color::rgb(1.0, 0.0, 0.0)), Paint::None);
                let mut copy = Node::group(doc.alloc_id(), vec![mark]);
                copy.extras_mut().graph_design_art = true;
                marks.push(Arc::new(copy));
            }
        }
        let layer = doc.layers[0].id;
        doc.insert(Some(layer), usize::MAX, n).unwrap();
        doc
    }

    /// A column design [`STAR`] of type `column_type`, the last copy of a repeating one scaled.
    fn column(column_type: ColumnType, each: f64) -> ColumnDesign {
        ColumnDesign { design: STAR.into(), column_type, each, fractions: Fractions::Scale }
    }

    /// Graphs with column and marker designs whose records and definitions read back whole.
    fn kept_designs() -> Vec<(&'static str, Document)> {
        let both = |ty: ColumnType, each: f64| move |g: &mut GraphSpec| g.series_columns = vec![Some(column(ty, each)); 2];
        let markers = |g: &mut GraphSpec| g.series_markers = vec![Some(STAR.into()); 2];
        vec![
            ("vertically scaled columns", designed(GraphKind::Column, &both(ColumnType::Vertical, 10.0), &star)),
            ("uniformly scaled columns", designed(GraphKind::StackedColumn, &both(ColumnType::Uniform, 10.0), &star)),
            ("repeating columns", designed(GraphKind::Column, &both(ColumnType::Repeating, 2.5), &star)),
            ("sliding columns", designed(GraphKind::Column, &both(ColumnType::Sliding, 10.0), &star)),
            (
                "a column design of the second series",
                designed(GraphKind::Column, &|g| g.series_columns = vec![None, Some(column(ColumnType::Vertical, 10.0))], &star),
            ),
            (
                "a column design beside a line with a marker design",
                designed(
                    GraphKind::Column,
                    &|g| {
                        g.series_kinds = vec![None, Some(GraphKind::Line)];
                        g.series_columns = vec![Some(column(ColumnType::Vertical, 10.0))];
                        g.series_markers = vec![None, Some(STAR.into())];
                    },
                    &star,
                ),
            ),
            ("markers", designed(GraphKind::Line, &markers, &star)),
            ("markers of a scatter graph", designed(GraphKind::Scatter, &|g| g.series_markers = vec![Some(STAR.into())], &star)),
            // One for the y column and one for the x column of its series.
            ("markers of every column of a scatter graph", designed(GraphKind::Scatter, &markers, &star)),
            ("designs of a type the graph doesn't draw", designed(GraphKind::Area, &markers, &star)),
            (
                "a design of one path",
                designed(GraphKind::Column, &both(ColumnType::Vertical, 10.0), &|doc| {
                    let mark = shapes::rectangle(Rect::new(0.0, 0.0, 10.0, 20.0));
                    Node::path(doc.alloc_id(), mark, Appearance::basic(Paint::solid(Color::rgb(0.0, 0.5, 1.0)), Paint::None, 0.0))
                }),
            ),
            (
                "a design of the most objects, a group of paths the first of which is its frame",
                designed(GraphKind::Column, &both(ColumnType::Vertical, 10.0), &|doc| {
                    let mark = || shapes::rectangle(Rect::new(0.0, 0.0, 10.0, 20.0));
                    let marks =
                        (1..GraphDesign::MAX_NODES).map(|_| path(doc, mark(), Paint::solid(Color::rgb(0.0, 0.5, 1.0)), Paint::None)).collect();
                    Node::group(doc.alloc_id(), marks)
                }),
            ),
        ]
    }

    /// Graphs with column and marker designs that are written as their art: a design no definition
    /// holds or names, options the records don't give, copies past the limits, and marks that aren't
    /// copies of the design.
    fn unkept_designs() -> Vec<(&'static str, Document)> {
        let vertical = |g: &mut GraphSpec| g.series_columns = vec![Some(column(ColumnType::Vertical, 10.0)); 2];
        let mut long = designed(GraphKind::Column, &vertical, &star);
        let name = "a".repeat(32);
        long.graph_designs[0].name.clone_from(&name);
        edit_graphs(&mut long, &|g| g.series_columns.iter_mut().flatten().for_each(|c| c.design.clone_from(&name)));
        let mut squares = document(spec(GraphKind::Column));
        squares.graph_designs = designed(GraphKind::Column, &vertical, &star).graph_designs;
        edit_graphs(&mut squares, &vertical);
        vec![
            ("a design with a half opaque object", designed(GraphKind::Column, &vertical, &star_with(2, |c| c.opacity = 0.5))),
            ("a design with a hidden object", designed(GraphKind::Column, &vertical, &star_with(2, |c| c.visible = false))),
            ("a design with nothing painted", designed(GraphKind::Column, &vertical, &star_of(|c| c.truncate(1)))),
            ("a design with a guide at its back", designed(GraphKind::Column, &vertical, &star_of(|c| c.rotate_right(1)))),
            ("a design with a name of 32 bytes", long),
            (
                "copies that stand for 0",
                designed(GraphKind::Column, &|g| g.series_columns = vec![Some(column(ColumnType::Repeating, 0.0)); 2], &star),
            ),
            ("copies past the limit", designed(GraphKind::Column, &|g| g.series_columns = vec![Some(column(ColumnType::Repeating, 1e-6)); 2], &star)),
            (
                "copies past the limit from the lowest of the axis' set values",
                designed(
                    GraphKind::Column,
                    &|g| {
                        g.series_columns = vec![Some(column(ColumnType::Repeating, 1.0)); 2];
                        (g.ticks, g.axis_min, g.axis_max) = (4, Some(10_000.0), Some(20_000.0));
                    },
                    &star,
                ),
            ),
            ("plain columns in a series with a design", squares),
        ]
    }

    /// Five graphs whose design has a path too long for a string of its definition, then one drawn with
    /// [`STAR`]. The copies of each come to about 180,000 objects, so those of all six are past what a
    /// file's graphs may draw.
    pub fn refused_before_a_kept_graph() -> Document {
        const ZIGZAG: &str = "Zigzag";
        // The first series' values, 5, 7 and 4, in copies of 7 objects.
        let mut doc = designed(GraphKind::Column, &|g| g.series_columns = vec![Some(column(ColumnType::Repeating, 16.0 / 25_700.0))], &star);
        let zigzag = star_with(2, |n| {
            let mut bp = kurbo::BezPath::new();
            bp.move_to((40.0, 50.0));
            (1..10_000).for_each(|i| bp.line_to((40.0 + 20.0 * f64::from(i % 2), 50.0 + 0.003 * f64::from(i))));
            if let vectorcraft_doc::NodeKind::Path { path, .. } = &mut n.kind {
                *path = PathData::from_bezpath(&bp);
            }
        });
        let art = Arc::new(zigzag(&mut doc));
        doc.graph_designs.push(GraphDesign { name: ZIGZAG.into(), art });
        let layer = doc.layers[0].id;
        let kept = doc.layers[0].children().unwrap()[0].clone();
        for _ in 0..5 {
            let mut refused = doc.reid(&kept);
            refused.extras_mut().graph.as_mut().unwrap().series_columns[0].as_mut().unwrap().design = ZIGZAG.into();
            doc.insert(Some(layer), 0, refused).unwrap();
        }
        doc
    }

    /// Changes the settings of the graphs on the layers of `doc` by `f`.
    pub(super) fn edit_graphs(doc: &mut Document, f: &dyn Fn(&mut GraphSpec)) {
        for n in doc.layers.iter_mut().filter_map(|l| Arc::make_mut(l).children_mut()).flatten() {
            if let Some(g) = Arc::make_mut(n).extras_mut().graph.as_deref_mut() {
                f(g);
            }
        }
    }

    /// [`star`] with its member `i` changed by `f`.
    fn star_with(i: usize, f: impl Fn(&mut Node)) -> impl Fn(&mut Document) -> Node {
        move |doc| {
            let mut n = star(doc);
            if let Some(c) = n.children_mut().and_then(|c| c.get_mut(i)) {
                f(Arc::make_mut(c));
            }
            n
        }
    }

    /// [`star`] with its members changed by `f`.
    fn star_of(f: impl Fn(&mut Vec<Arc<Node>>)) -> impl Fn(&mut Document) -> Node {
        move |doc| {
            let mut n = star(doc);
            if let Some(c) = n.children_mut() {
                f(c);
            }
            n
        }
    }

    /// What each graph design of `doc` looks like: its name, its frame, and each of its objects, back to
    /// front, as whether it is a guide, its bounds, its fill in RGB, and its stroke in RGB with its
    /// weight and dashes; numbers in hundredths.
    #[allow(clippy::type_complexity)]
    pub fn designs(doc: &Document) -> Vec<(String, [i64; 4], Vec<(bool, [i64; 4], Option<[i64; 3]>, Option<([i64; 3], i64, Vec<f64>)>)>)> {
        let hundredths = |v: f64| (v * 100.0).round() as i64;
        let sides = |r: Option<Rect>| r.map(|r| [r.x0, r.y0, r.x1, r.y1].map(hundredths)).unwrap_or_default();
        let rgb = |p: &Paint| p.color().map(|c| c.to_rgb_uncalibrated().map(|v| hundredths(f64::from(v))));
        let look = |d: &GraphDesign| {
            let mut objects = vec![];
            d.art.walk(&mut |n| {
                if let vectorcraft_doc::NodeKind::Path { guide, .. } = &n.kind {
                    let line = n.appearance.items.iter().find_map(|i| match i {
                        vectorcraft_doc::AppearanceItem::Stroke(s) => Some(s),
                        vectorcraft_doc::AppearanceItem::Fill(_) => None,
                    });
                    let line = line.and_then(|s| {
                        Some((
                            rgb(&s.paint)?,
                            hundredths(s.width),
                            s.dash.as_ref().filter(|d| d.is_dashed()).map(|d| d.pattern.clone()).unwrap_or_default(),
                        ))
                    });
                    objects.push((*guide, sides(n.geometric_bounds()), rgb(&n.appearance.fill_paint()), line));
                }
            });
            (d.name.clone(), sides(GraphDesign::frame(&d.art)), objects)
        };
        doc.graph_designs.iter().map(look).collect()
    }

    /// Graphs whose records read back whole: each type the records give, every setting they keep
    /// changed, labels with parentheses, backslashes and non-ASCII characters, a label of 255 bytes,
    /// a table without labels, line graphs with filled lines and Line Widths the records give, pie
    /// graphs with each legend and size of pies the records and the art give, line and scatter graphs
    /// with markers, scatter graphs of one and two series, graphs with series of other types and on the
    /// right axis, with painted axis lines, and with column and marker designs.
    pub fn kept() -> Vec<(&'static str, Document)> {
        let mut cases = vec![
            ("column", document(spec(GraphKind::Column))),
            ("stacked column", document(spec(GraphKind::StackedColumn))),
            ("line", document(spec(GraphKind::Line))),
            ("area", document(spec(GraphKind::Area))),
        ];
        let mut g = spec(GraphKind::Column);
        (g.drop_shadow, g.first_row_in_front, g.first_column_in_front, g.legend_across_top) = (true, true, true, true);
        (g.mark_points, g.connect_points, g.edge_to_edge) = (false, false, true);
        (g.column_width, g.cluster_width) = (120.0, 50.0);
        (g.tick_length, g.tick_marks, g.ticks, g.axis_min, g.axis_max) = (TickLength::Full, 3, 4, Some(0.0), Some(20.0));
        (g.right_tick_length, g.right_tick_marks, g.right_ticks, g.right_axis_min, g.right_axis_max) = (TickLength::None, 2, 5, Some(1.0), Some(6.0));
        (g.category_tick_length, g.category_tick_marks, g.ticks_between_labels) = (TickLength::Short, 2, true);
        (g.prefix, g.suffix, g.right_prefix, g.right_suffix) = ("($".into(), "\\)".into(), "é".into(), " u".into());
        cases.push(("settings", document(g)));
        let mut g = spec(GraphKind::Column);
        g.series = vec!["A (1)".into(), "B\\2".into()];
        g.categories = vec![String::new(), "naïve".into(), "a".repeat(255)];
        g.set_cells(vec![vec![Some(1.0 / 3.0), Some(1e-7)], vec![None, Some(2.5)], vec![Some(12.0), None]]);
        cases.push(("labels", document(g)));
        let mut g = spec(GraphKind::Column);
        (g.series, g.categories) = (vec![], vec![]);
        cases.push(("no labels", document(g)));
        let line = |f: &dyn Fn(&mut GraphSpec)| {
            let mut g = spec(GraphKind::Line);
            f(&mut g);
            document(g)
        };
        cases.extend([
            ("filled lines", line(&|g| g.filled_lines = true)),
            ("filled lines 8 pt wide", line(&|g| (g.filled_lines, g.line_width) = (true, Some(8.0)))),
            ("filled lines 100 pt wide", line(&|g| (g.filled_lines, g.line_width) = (true, Some(100.0)))),
            ("filled lines 0.01 pt wide", line(&|g| (g.filled_lines, g.line_width) = (true, Some(0.01)))),
            ("a Line Width without filled lines", line(&|g| g.line_width = Some(8.0))),
        ]);
        let of = |kind: GraphKind, f: &dyn Fn(&mut GraphSpec)| {
            let mut g = spec(kind);
            f(&mut g);
            document(g)
        };
        cases.extend([
            ("pie", of(GraphKind::Pie, &|_| {})),
            ("pies sized by their totals", of(GraphKind::Pie, &|g| g.pie_position = PiePosition::Ratio)),
            ("a pie with its legend in its wedges", of(GraphKind::Pie, &|g| g.pie_legend_in_wedges = true)),
            ("a pie without a legend", of(GraphKind::Pie, &|g| g.legend = false)),
            (
                "one pie",
                of(GraphKind::Pie, &|g| {
                    g.categories.truncate(1);
                    g.set_cells(vec![vec![Some(5.0), Some(3.0)]]);
                }),
            ),
            (
                // Its circle is drawn as curves a little off a true circle.
                "one pie of one value, 1,800 pt across",
                of(GraphKind::Pie, &|g| {
                    g.rect = Rect::new(0.0, 0.0, 2000.0, 2000.0);
                    g.categories.truncate(1);
                    g.set_cells(vec![vec![Some(5.0), Some(1e-7)]]);
                }),
            ),
            (
                "a pie of a row of zeros",
                of(GraphKind::Pie, &|g| g.set_cells(vec![vec![Some(5.0), Some(3.0)], vec![Some(0.0), None], vec![Some(4.0), Some(6.0)]])),
            ),
            ("line with markers", with_markers(GraphKind::Line, &default_series_color)),
            ("line with markers in black ink", with_markers(GraphKind::Line, &|s| super::default_series_color(s, ColorMode::Cmyk))),
            ("scatter with markers", with_markers(GraphKind::Scatter, &default_series_color)),
            ("a miter limit that cuts off no corner", with_markers_mitered(GraphKind::Line, &default_series_color, Some(4.0))),
            ("red lines beside markers without a stroke", with_markers(GraphKind::Line, &|_| Color::rgb(1.0, 0.0, 0.0))),
            ("lines in another series' color beside markers", with_markers(GraphKind::Line, &|s| default_series_color(s + 1))),
            // East's line turns at its second point.
            ("default lines with their corners cut off", with_markers_mitered(GraphKind::Line, &default_series_color, Some(1.0))),
            ("scatter", of(GraphKind::Scatter, &|_| {})),
            ("scatter with filled lines", of(GraphKind::Scatter, &|g| (g.filled_lines, g.line_width) = (true, Some(8.0)))),
            (
                "scatter of two series",
                of(GraphKind::Scatter, &|g| {
                    g.series = vec!["East".into(), String::new(), "West".into(), String::new()];
                    g.set_cells(vec![vec![Some(5.0), Some(3.0), Some(1.0), Some(2.0)], vec![Some(7.0), Some(8.0), Some(4.0), Some(9.0)]]);
                    g.categories.truncate(2);
                }),
            ),
        ]);
        cases.extend(kept_below_zero());
        cases.extend(kept_customizations());
        cases.extend(labels::kept());
        cases.extend(kept_designs());
        cases
    }

    /// The stroke [`kept_customizations`] paints axis lines with: magenta, 2 pt wide.
    fn painted_axes() -> LabelRows {
        super::axis_rows(Paint::solid(Color::cmyk(0.0, 1.0, 0.0, 0.25)), 2.0)
    }

    /// A graph with painted axis lines in a half opaque group: a file that keeps opacity can't hold it as a
    /// graph, and a file without opacity can.
    pub fn faded_axes() -> Document {
        let mut doc = Document::new(400.0, 300.0);
        let mut g = spec(GraphKind::Column);
        g.label_styles.axis_rows = Some(painted_axes());
        let mut n = graph(&mut doc, g);
        let axes = n.children_mut().unwrap().iter_mut().find(|c| c.extras().series_index.is_none()).unwrap();
        assert_eq!(axes.children().map(Vec::len), Some(2), "the group of the two axis lines");
        Arc::make_mut(axes).opacity = 0.5;
        let layer = doc.layers[0].id;
        doc.insert(Some(layer), usize::MAX, n).unwrap();
        doc
    }

    /// A black line `width` points wide down the plot's right edge, in a clip group that shows the box `clip`
    /// when there is one.
    fn right_line(doc: &mut Document, width: f64, clip: Option<Rect>) -> Arc<Node> {
        let edge = shapes::line(Point::new(300.0, 100.0), Point::new(300.0, 250.0));
        let line = Arc::new(Node::path(doc.alloc_id(), edge, Appearance::basic(Paint::None, Paint::solid(Color::BLACK), width)));
        let Some(clip) = clip else { return line };
        let window = path(doc, shapes::rectangle(clip), Paint::None, Paint::None);
        let mut group = Node::group(doc.alloc_id(), vec![window, line]);
        if let vectorcraft_doc::NodeKind::Group { clip, .. } = &mut group.kind {
            *clip = true;
        }
        Arc::new(group)
    }

    /// The column graph [`spec`] changed by `f`, its value axis on the left, with [`right_line`] in the group of
    /// its axis lines.
    fn with_right_line(f: &dyn Fn(&mut GraphSpec), width: f64, clip: Option<Rect>) -> Document {
        let mut doc = Document::new(400.0, 300.0);
        let mut g = spec(GraphKind::Column);
        f(&mut g);
        let mut n = graph(&mut doc, g);
        let line = right_line(&mut doc, width, clip);
        let axes = n.children_mut().unwrap().iter_mut().find(|c| c.extras().series_index.is_none()).unwrap();
        Arc::make_mut(axes).children_mut().unwrap().push(line);
        let layer = doc.layers[0].id;
        doc.insert(Some(layer), usize::MAX, n).unwrap();
        doc
    }

    /// Graphs whose series differ in type or axis, or whose axis lines are painted, and whose records read
    /// back whole.
    fn kept_customizations() -> Vec<(&'static str, Document)> {
        let of = |kind: GraphKind, f: &dyn Fn(&mut GraphSpec)| {
            let mut g = spec(kind);
            f(&mut g);
            document(g)
        };
        let right = |g: &mut GraphSpec| (g.value_axis, g.separate_scales, g.right_series) = (ValueAxisSide::Both, true, vec![1]);
        // Set values, tick marks and text, others on each axis.
        let set = |g: &mut GraphSpec| {
            (g.ticks, g.axis_min, g.axis_max, g.tick_length, g.tick_marks) = (4, Some(0.0), Some(20.0), TickLength::Full, 3);
            (g.right_ticks, g.right_axis_min, g.right_axis_max, g.right_tick_length, g.right_tick_marks) =
                (5, Some(1.0), Some(6.0), TickLength::None, 2);
            (g.prefix, g.suffix, g.right_prefix, g.right_suffix) = ("$".into(), " k".into(), "+".into(), "%".into());
        };
        // Its lines on both sides of the plot are the left value axis and the last category's tick mark.
        let mut ticked = of(GraphKind::Column, &|g| g.value_axis = ValueAxisSide::Both);
        edit_graphs(&mut ticked, &|g| {
            (g.value_axis, g.category_tick_length, g.ticks_between_labels) = (ValueAxisSide::Left, TickLength::Full, true);
        });
        // A box in the plot, away from its edges.
        let inside = Some(Rect::new(120.0, 120.0, 180.0, 180.0));
        vec![
            ("a line of no width on the plot's right edge", with_right_line(&|_| {}, 0.0, None)),
            ("a line on the plot's right edge that a clip group hides", with_right_line(&|_| {}, 1.0, inside)),
            (
                "painted axis lines beside a black one that a clip group hides",
                with_right_line(&|g| g.label_styles.axis_rows = Some(painted_axes()), 1.0, inside),
            ),
            ("a full-length category tick mark on the plot's right edge", ticked),
            ("a line in a column graph", of(GraphKind::Column, &|g| g.series_kinds = vec![None, Some(GraphKind::Line)])),
            (
                "stacked columns and an area in a line graph",
                of(GraphKind::Line, &|g| g.series_kinds = vec![Some(GraphKind::StackedColumn), Some(GraphKind::Area)]),
            ),
            (
                "a filled line in a column graph",
                of(GraphKind::Column, &|g| {
                    (g.series_kinds, g.filled_lines, g.line_width) = (vec![None, Some(GraphKind::Line)], true, Some(8.0));
                }),
            ),
            ("a series on the right axis", of(GraphKind::Column, &right)),
            (
                "a line on the right axis with values of its own",
                of(GraphKind::Column, &|g| {
                    right(g);
                    g.series_kinds = vec![None, Some(GraphKind::Line)];
                    (g.right_ticks, g.right_axis_min, g.right_axis_max) = (4, Some(0.0), Some(8.0));
                }),
            ),
            ("a value axis on the right", of(GraphKind::Column, &|g| g.value_axis = ValueAxisSide::Right)),
            (
                "a value axis on the right with values of its own, a line and painted axis lines",
                of(GraphKind::Column, &|g| {
                    set(g);
                    (g.value_axis, g.series_kinds) = (ValueAxisSide::Right, vec![None, Some(GraphKind::Line)]);
                    g.label_styles.axis_rows = Some(painted_axes());
                }),
            ),
            ("a scatter graph's value axis on the right", of(GraphKind::Scatter, &|g| g.value_axis = ValueAxisSide::Right)),
            ("a pie graph's value axis on the right", of(GraphKind::Pie, &|g| g.value_axis = ValueAxisSide::Right)),
            ("a value axis on both sides", of(GraphKind::Area, &|g| g.value_axis = ValueAxisSide::Both)),
            (
                "a value axis on both sides with values of its own and painted axis lines",
                of(GraphKind::Column, &|g| {
                    set(g);
                    g.value_axis = ValueAxisSide::Both;
                    g.label_styles.axis_rows = Some(painted_axes());
                }),
            ),
            ("a scatter graph's value axis on both sides", of(GraphKind::Scatter, &|g| g.value_axis = ValueAxisSide::Both)),
            (
                "every series on the right axis",
                of(GraphKind::Column, &|g| {
                    set(g);
                    (g.value_axis, g.separate_scales, g.right_series) = (ValueAxisSide::Both, true, vec![0, 1]);
                    g.series_kinds = vec![Some(GraphKind::Line)];
                }),
            ),
            ("painted axis lines", of(GraphKind::Column, &|g| g.label_styles.axis_rows = Some(painted_axes()))),
            ("painted axis lines of a scatter graph", of(GraphKind::Scatter, &|g| g.label_styles.axis_rows = Some(painted_axes()))),
        ]
    }

    /// Graphs whose series or axis lines the records can't give as they are.
    fn unkept_customizations() -> Vec<(&'static str, Document)> {
        let of = |f: &dyn Fn(&mut GraphSpec)| {
            let mut g = spec(GraphKind::Column);
            f(&mut g);
            document(g)
        };
        let axes = |f: &dyn Fn(&mut LabelRows)| {
            let mut rows = painted_axes();
            f(&mut rows);
            of(&|g| g.label_styles.axis_rows = Some(rows.clone()))
        };
        // Drawn with its value axis on the left alone.
        let undrawn = |side: ValueAxisSide| {
            let mut doc = document(spec(GraphKind::Column));
            edit_graphs(&mut doc, &|g| g.value_axis = side);
            doc
        };
        // Drawn with its value axis on both sides.
        let on_both = |side: ValueAxisSide| {
            let mut doc = of(&|g| g.value_axis = ValueAxisSide::Both);
            edit_graphs(&mut doc, &|g| g.value_axis = side);
            doc
        };
        // Its labels, and so its tick marks, are at the middles of the columns, away from the plot's edges.
        let mut ticked_at_labels = on_both(ValueAxisSide::Left);
        edit_graphs(&mut ticked_at_labels, &|g| g.category_tick_length = TickLength::Full);
        // The graph keeps a paint its axis lines aren't drawn with.
        let mut black = document(spec(GraphKind::Column));
        edit_graphs(&mut black, &|g| g.label_styles.axis_rows = Some(painted_axes()));
        // A level line of a drop shadow, which reads back solid from a file without opacity.
        let mut shaded = Document::new(400.0, 300.0);
        let mut n = graph(&mut shaded, {
            let mut g = spec(GraphKind::Column);
            g.label_styles.axis_rows = Some(painted_axes());
            g
        });
        let line = shapes::line(Point::new(120.0, 150.0), Point::new(180.0, 150.0));
        let mut line = Node::path(shaded.alloc_id(), line, Appearance::basic(Paint::None, Paint::solid(Color::BLACK), 1.0));
        line.opacity = 0.35;
        n.children_mut().unwrap().push(Arc::new(line));
        let layer = shaded.layers[0].id;
        shaded.insert(Some(layer), usize::MAX, n).unwrap();
        vec![
            (
                "a line on the plot's right edge that a clip group shows a part of",
                with_right_line(&|_| {}, 1.0, Some(Rect::new(250.0, 120.0, 320.0, 180.0))),
            ),
            ("a shadow's level line beside painted axis lines", shaded),
            ("a series of a type that doesn't combine", of(&|g| g.series_kinds = vec![None, Some(GraphKind::Pie)])),
            // The scatter graph draws its one series against the one scale.
            (
                "a scatter graph's series on the right of two scales",
                of(&|g| {
                    (g.kind, g.value_axis, g.separate_scales, g.right_series) = (GraphKind::Scatter, ValueAxisSide::Both, true, vec![0]);
                }),
            ),
            ("a graph turned by half with its value axis on both sides", of(&|g| (g.value_axis, g.angle) = (ValueAxisSide::Both, 180.0))),
            ("a value axis on the right that isn't drawn", undrawn(ValueAxisSide::Right)),
            ("a value axis on both sides, the right one not drawn", undrawn(ValueAxisSide::Both)),
            ("a value axis on the right, drawn on both sides", on_both(ValueAxisSide::Right)),
            ("a value axis on the left, drawn on both sides", on_both(ValueAxisSide::Left)),
            ("a value axis on the left, drawn on both sides, with full-length tick marks at the labels", ticked_at_labels),
            (
                "a series the table doesn't have on the right axis",
                of(&|g| (g.value_axis, g.separate_scales, g.right_series) = (ValueAxisSide::Both, true, vec![1, 2])),
            ),
            ("separate scales without a series on the right", of(&|g| (g.value_axis, g.separate_scales) = (ValueAxisSide::Both, true))),
            (
                "separate scales with the value axis on the right",
                of(&|g| (g.value_axis, g.separate_scales, g.right_series) = (ValueAxisSide::Right, true, vec![1])),
            ),
            ("a series on the right of one scale", of(&|g| (g.value_axis, g.right_series) = (ValueAxisSide::Both, vec![1]))),
            ("half opaque axis lines", axes(&|r| r.paint.stroke_opacity = Some(0.5))),
            ("filled axis lines", axes(&|r| r.paint.fill = Some(Paint::solid(Color::BLACK)))),
            ("axis lines painted otherwise than the graph keeps", black),
        ]
    }

    /// Graphs the records can't give as they are, which are written as their art: the three other
    /// types, settings the reader doesn't keep, a table it can't hold, and art it can't attach the
    /// graph to.
    pub fn unkept() -> Vec<(&'static str, Document)> {
        let with = |f: &dyn Fn(&mut GraphSpec)| {
            let mut g = spec(GraphKind::Column);
            f(&mut g);
            document(g)
        };
        let mut cases: Vec<(&'static str, Document)> =
            [GraphKind::Bar, GraphKind::StackedBar, GraphKind::Radar].into_iter().map(|k| (k.id(), document(spec(k)))).collect();
        cases.extend([
            ("no legend", with(&|g| g.legend = false)),
            ("a Line Width past 100 pt", with(&|g| (g.kind, g.filled_lines, g.line_width) = (GraphKind::Line, true, Some(150.0)))),
            ("a Line Width under 0.01 pt", with(&|g| (g.kind, g.filled_lines, g.line_width) = (GraphKind::Line, true, Some(0.001)))),
            ("filled lines without connected points", with(&|g| (g.kind, g.filled_lines, g.connect_points) = (GraphKind::Line, true, false))),
            (
                "filled lines with series stroked as their outline",
                with(&|g| {
                    (g.kind, g.filled_lines) = (GraphKind::Line, true);
                    g.series_paints = vec![vectorcraft_doc::SeriesPaint {
                        stroke: Some(Paint::solid(Color::BLACK)),
                        stroke_width: Some(super::FILLED_LINE_OUTLINE_WIDTH),
                        ..Default::default()
                    }];
                }),
            ),
            ("a marker design the document doesn't have", with(&|g| g.series_markers = vec![Some("Star".into())])),
            ("a column design the document doesn't have", with(&|g| g.series_columns = vec![Some(Default::default())])),
            ("a series on a right axis that isn't drawn", with(&|g| g.right_series = vec![1])),
            ("pie settings", with(&|g| g.pie_sort = PieSort::All)),
            ("a pie position on a column graph", with(&|g| g.pie_position = PiePosition::Ratio)),
            ("legends in wedges on a column graph", with(&|g| g.pie_legend_in_wedges = true)),
            ("a Sort the pies aren't drawn in", with(&|g| (g.kind, g.pie_sort) = (GraphKind::Pie, PieSort::All))),
            ("stacked pies", with(&|g| (g.kind, g.pie_position) = (GraphKind::Pie, PiePosition::Stacked))),
            ("no legend, in wedges", with(&|g| (g.kind, g.legend, g.pie_legend_in_wedges) = (GraphKind::Pie, false, true))),
            ("a pie with a negative value", with(&|g| (g.kind, g.rows[0][0]) = (GraphKind::Pie, -5.0))),
            ("a pie graph moved since it was drawn", with(&|g| (g.kind, g.placed) = (GraphKind::Pie, Some(Rect::new(0.0, 0.0, 200.0, 150.0))))),
            ("a turned pie graph", with(&|g| (g.kind, g.angle) = (GraphKind::Pie, 90.0))),
            ("a sheared pie graph", with(&|g| (g.kind, g.shear) = (GraphKind::Pie, 0.5))),
            ("a scatter graph with category ticks", with(&|g| (g.kind, g.category_tick_length) = (GraphKind::Scatter, TickLength::Short))),
            ("a scatter graph with category tick marks", with(&|g| (g.kind, g.category_tick_marks) = (GraphKind::Scatter, 3))),
            ("a manual axis without its values", with(&|g| g.ticks = 4)),
            ("values without a tick count", with(&|g| (g.axis_min, g.axis_max) = (Some(0.0), Some(10.0)))),
            ("101 divisions", with(&|g| (g.ticks, g.axis_min, g.axis_max) = (101, Some(0.0), Some(101.0)))),
            ("too many tick marks", with(&|g| g.tick_marks = 21)),
            ("a column width past 1000%", with(&|g| g.column_width = 1001.0)),
            ("a long prefix", with(&|g| g.prefix = "0123456789".into())),
            ("a line break in a label", with(&|g| g.series[0] = "East\nside".into())),
            ("a label of 256 bytes", with(&|g| g.categories[0] = "a".repeat(256))),
            ("a value that isn't finite", with(&|g| g.rows[0][0] = f64::NAN)),
            ("only blank cells", with(&|g| g.set_cells(vec![vec![None, None]; 3]))),
            ("fewer labels than series", with(&|g| g.series.truncate(1))),
        ]);
        let drawn = |what: &'static str, f: &dyn Fn(&mut Vec<Arc<Node>>)| {
            let mut doc = Document::new(400.0, 300.0);
            let mut n = graph(&mut doc, spec(GraphKind::Column));
            if let Some(c) = n.children_mut() {
                f(c);
            }
            let layer = doc.layers[0].id;
            doc.insert(Some(layer), usize::MAX, n).unwrap();
            (what, doc)
        };
        cases.extend([
            drawn("a series without its group", &|c| {
                c.remove(2);
            }),
            drawn("no axes", &|c| {
                c.remove(0);
            }),
            drawn("a hidden legend", &|c| {
                if let Some(l) = c.last_mut() {
                    Arc::make_mut(l).visible = false;
                }
            }),
            drawn("a series drawn half opaque", &|c| Arc::make_mut(&mut c[1]).opacity = 0.5),
            drawn("a series mark with a gradient", &|c| {
                let g = vectorcraft_color::Gradient::new(
                    vectorcraft_color::GradientKind::Linear,
                    vec![vectorcraft_color::GradientStop::new(0.0, Color::BLACK), vectorcraft_color::GradientStop::new(1.0, Color::WHITE)],
                );
                let series = Arc::make_mut(&mut c[1]);
                if let Some(marks) = series.children_mut() {
                    let mark = Arc::make_mut(&mut marks[0]);
                    mark.appearance = Appearance::basic(Paint::Gradient(Box::new(vectorcraft_color::GradientPaint::new(g))), Paint::None, 0.0).into();
                }
            }),
        ]);
        // The values are from -5 to 7.5: 0 is at the height 190.
        let mut below = spec(GraphKind::Column);
        below.rows[0][0] = -5.0;
        cases.push(("an axis line between the zero of the scale and the bottom edge", with_axis_line_at(below, 220.0)));
        cases.extend(unkept_customizations());
        cases.extend(labels::unkept());
        cases.extend(unkept_designs());
        cases
    }

    /// The graphs in `doc`, each with the series index of its members.
    pub fn graphs(doc: &Document) -> Vec<(GraphSpec, Vec<Option<u32>>)> {
        let mut out = vec![];
        doc.walk(|n| {
            if let Some(g) = n.extras().graph.as_deref() {
                out.push((g.clone(), n.children().map(|c| c.iter().map(|c| c.extras().series_index).collect()).unwrap_or_default()));
            }
        });
        out
    }

    /// Whether `read` is the graph `written` was: the same data and settings, the plot in the same
    /// place, its labels in the same styles ([`labels::same`]); its series' paint is the art's and its
    /// bounds are the art's as read.
    pub fn same(written: &GraphSpec, read: &GraphSpec) -> bool {
        let near = |a: Rect, b: Rect| (a.x0 - b.x0).abs() + (a.y0 - b.y0).abs() + (a.x1 - b.x1).abs() + (a.y1 - b.y1).abs() < 1e-6;
        let plain = |g: &GraphSpec| GraphSpec {
            rect: Rect::ZERO,
            rows: vec![],
            blanks: vec![],
            series_paints: vec![],
            placed: None,
            placed_art: None,
            series_kinds: vec![],
            label_styles: labels::without_styles(&g.label_styles),
            ..g.clone()
        };
        let labeled = labels::same(&written.label_styles, &read.label_styles);
        let kinds = |g: &GraphSpec| g.rows.first().map_or(vec![], |row| (0..row.len()).map(|s| g.series_kind(s)).collect());
        labeled && near(written.rect, read.rect) && written.cells() == read.cells() && kinds(written) == kinds(read) && plain(written) == plain(read)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The records of a graph of a document without graph designs.
    fn records(n: &Node, to_art: Affine) -> Option<Records> {
        super::records(n, to_art, false, &mut Designs::new(&vectorcraft_doc::Document::new(400.0, 300.0)), None)
    }

    /// A paint kept for a series drawn with a design is in the records, though none of its marks shows it. Only the part
    /// a paint style can't give, a gradient, is noted as left out.
    #[test]
    fn a_paint_a_design_covers_is_in_the_records() {
        let red = Paint::solid(vectorcraft_color::Color::rgb(1.0, 0.0, 0.0));
        let fill = vectorcraft_doc::SeriesPaint { fill: Some(red.clone()), ..Default::default() };
        let translucent = vectorcraft_doc::SeriesPaint { fill_opacity: Some(0.5), ..fill.clone() };
        let line = vectorcraft_doc::SeriesPaint { stroke: Some(red.clone()), stroke_width: Some(1.0), ..Default::default() };
        let gradient = vectorcraft_color::GradientPaint::new(vectorcraft_color::gradient::Gradient::default());
        let gradient = vectorcraft_doc::SeriesPaint { fill: Some(Paint::Gradient(Box::new(gradient))), stroke: Some(red), ..Default::default() };
        for (case, paint, given, left_out) in [
            ("vertically scaled columns", None, 0, false),
            ("vertically scaled columns", Some(&fill), 1, false),
            ("vertically scaled columns", Some(&translucent), 1, true),
            ("vertically scaled columns", Some(&line), 1, false),
            ("markers", Some(&fill), 1, false),
            // One style for the lines and one for the markers.
            ("markers", Some(&line), 2, false),
            ("markers", Some(&gradient), 2, true),
            ("column", Some(&fill), 1, false),
        ] {
            let (_, doc) = sample::kept().into_iter().find(|(what, _)| *what == case).unwrap_or_else(|| panic!("{case}"));
            let mut n = doc.layers[0].children().map(|c| Node::clone(&c[0])).unwrap_or_else(|| panic!("{case}: a graph"));
            if let Some(g) = n.extras_mut().graph.as_deref_mut() {
                g.series_paints = paint.cloned().into_iter().collect();
            }
            let mut r = super::records(&n, Affine::IDENTITY, false, &mut Designs::new(&doc), None).unwrap_or_else(|| panic!("{case}: records"));
            r.paint_series(|_, stroke| if stroke { "0 G\n".into() } else { "0 g\n".into() });
            assert_eq!((r.head.matches("%_1 Gp\n").count(), r.paint_left_out), (given, left_out), "{case}: {paint:?}");
        }
    }

    /// A line on a plot's edge that clip groups hide whole isn't drawn, also inside a clip group of its own whose
    /// clipping object isn't a path. The clipping path's region is the one its live effect makes, larger or none.
    /// A strip of a wide line that shows is drawn, also when a line across it gives the path's box, and a tick
    /// that ends where the region starts isn't.
    #[test]
    fn a_line_counts_as_drawn_when_the_region_of_its_clip_groups_shows_it() {
        use craft_geom::shapes;
        let mut doc = vectorcraft_doc::Document::new(400.0, 300.0);
        let plot = Rect::new(100.0, 100.0, 300.0, 250.0);
        let [black, red] = [vectorcraft_color::Color::BLACK, vectorcraft_color::Color::rgb(1.0, 0.0, 0.0)].map(Paint::solid);
        let mut path = |p, stroke, width| Node::path(doc.alloc_id(), p, Appearance::basic(Paint::None, stroke, width));
        let line = path(shapes::line(Point::new(300.0, 100.0), Point::new(300.0, 250.0)), black.clone(), 1.0);
        let tick = path(shapes::line(Point::new(150.0, 250.0), Point::new(150.0, 255.0)), black.clone(), 1.0);
        let axis = path(shapes::line(Point::new(100.0, 250.0), Point::new(300.0, 250.0)), red.clone(), 1.0);
        let mut crossed = kurbo::BezPath::new();
        for (from, to) in [((300.0, 100.0), (300.0, 250.0)), ((290.0, 175.0), (310.0, 175.0))] {
            crossed.move_to(from);
            crossed.line_to(to);
        }
        let crossed = path(craft_geom::PathData::from_bezpath(&crossed), black.clone(), 10.0);
        let mut lines = |points: &[(f64, f64)]| {
            let mut p = kurbo::BezPath::new();
            for (i, at) in points.iter().enumerate() {
                if i == 0 { p.move_to(*at) } else { p.line_to(*at) }
            }
            path(craft_geom::PathData::from_bezpath(&p), black.clone(), 1.0)
        };
        let [upper, lower] = [lines(&[(300.0, 100.0), (300.0, 160.0)]), lines(&[(300.0, 250.0), (300.0, 160.0)])];
        let bent = lines(&[(300.0, 100.0), (300.0, 160.0), (300.0, 250.0)]);
        let long = lines(&[(300.0, 100.0), (300.0, 300.0)]);
        // 4 pt outside `inside`, whose corners' miters stay beside it.
        let past = lines(&[(116.0, 184.0), (116.0, 116.0), (184.0, 116.0), (184.0, 184.0)]);
        // Its corner's miter spike goes on past the line's end, to a point 150 pt below.
        let mut spiked = lines(&[(300.0, 100.0), (300.0, 250.0), (301.0, 100.0)]);
        for item in &mut spiked.appearance.items {
            if let AppearanceItem::Stroke(s) = item {
                (s.join, s.miter_limit) = (LineJoin::Miter, 1000.0);
            }
        }
        // The same line with an inside stroke, in a rectangle of its own path that holds the spike.
        let mut held = spiked.clone();
        if let NodeKind::Path { path, .. } = &mut held.kind {
            path.subpaths.extend(shapes::rectangle(Rect::new(200.0, 90.0, 400.0, 500.0)).subpaths);
        }
        if let Some(s) = held.appearance.stroke_mut() {
            s.align = StrokeAlign::Inside;
        }
        // The line beside a closed path with that spike, whose stroke is outside, and an open path that holds the spike.
        // The stroke counts as open, as the last of them is. With a brush, it is twice as wide on the closed one.
        let mut joined = lines(&[(300.0, 100.0), (300.0, 250.0)]);
        if let NodeKind::Path { path, .. } = &mut joined.kind {
            let mut beside = kurbo::BezPath::new();
            for (i, at) in [(300.0, 100.0), (300.0, 250.0), (301.0, 100.0)].into_iter().enumerate() {
                if i == 0 { beside.move_to(at) } else { beside.line_to(at) }
            }
            beside.close_path();
            beside.move_to((200.0, 90.0));
            beside.line_to((200.0, 600.0));
            beside.line_to((400.0, 600.0));
            path.subpaths.extend(craft_geom::PathData::from_bezpath(&beside).subpaths);
        }
        if let Some(s) = joined.appearance.stroke_mut() {
            (s.align, s.join, s.miter_limit) = (StrokeAlign::Outside, LineJoin::Miter, 1000.0);
        }
        let mut brushed = joined.clone();
        if let Some(s) = brushed.appearance.stroke_mut() {
            s.brush = Some("Brush".into());
        }
        let mut window = |r| path(shapes::rectangle(r), Paint::None, 1.0);
        let inside = window(Rect::new(120.0, 120.0, 180.0, 180.0));
        let around = window(Rect::new(250.0, 120.0, 320.0, 180.0));
        let beside = window(Rect::new(303.0, 100.0, 320.0, 150.0));
        let around_lower = window(Rect::new(250.0, 170.0, 320.0, 240.0));
        let below = window(Rect::new(250.0, 270.0, 320.0, 290.0));
        let on_plot = window(plot);
        let on_spike = window(Rect::new(299.0, 260.0, 301.0, 262.0));
        let on_inside_spike = window(Rect::new(298.0, 450.0, 301.0, 452.0));
        let offset = |n: &Node, by: i32| {
            let mut n = n.clone();
            let params = serde_json::json!({ "offset": by });
            n.appearance.effects.push(vectorcraft_doc::Effect { id: "path.offsetPath".into(), params, visible: true });
            n
        };
        let mut group = |children: Vec<&Node>, clip| {
            let children = children.into_iter().map(|c| std::sync::Arc::new(c.clone())).collect();
            Node::new(doc.alloc_id(), NodeKind::Group { children, clip })
        };
        let by_group = group(vec![&around], false);
        let own = group(vec![&by_group, &line], true);
        let cases = [
            ("no clip group", group(vec![&line], false), true),
            ("a path around a part of it", group(vec![&around, &line], true), true),
            ("a path beside it", group(vec![&inside, &line], true), false),
            ("a path beside a clip group of its own", group(vec![&inside, &own], true), false),
            ("a path enlarged by an effect", group(vec![&offset(&inside, 130), &line], true), true),
            ("a path around it that an effect shrinks to nothing", group(vec![&offset(&around, -40), &line], true), false),
            ("a path around a strip of a wide line", group(vec![&beside, &crossed], true), true),
            ("a path around a part of its miter spike", group(vec![&on_spike, &spiked], true), true),
            ("a path around a part of an inside stroke's miter spike", group(vec![&on_inside_spike, &held], true), true),
            ("a path past the miter spike of an outside stroke", group(vec![&on_inside_spike, &joined], true), false),
            ("a path around a part of that spike with a brush", group(vec![&on_inside_spike, &brushed], true), true),
            ("one path with a point between the corners", group(vec![&bent], false), true),
            ("a path around one piece of it", group(vec![&around, &bent], true), true),
            ("two paths that meet", group(vec![&upper, &lower], false), true),
            ("a path around one of them", group(vec![&around_lower, &upper, &lower], true), true),
            ("a path around its part past the plot", group(vec![&below, &long], true), false),
            ("a part of the edge", group(vec![&upper], false), false),
        ];
        let right = Edges { right: true, ..Edges::default() };
        for (what, art, drawn) in &cases {
            let art = group(vec![art], false);
            assert_eq!(draws_any(&art, plot, right, &|_| false), *drawn, "{what}");
        }
        for (what, hidden) in [("a tick outside the region", [&on_plot, &tick]), ("a path around the region", [&inside, &past])] {
            let hidden = group(hidden.to_vec(), true);
            let art = group(vec![&axis, &hidden], false);
            let plot = Plot { rect: plot, zero: plot.y1 };
            assert_eq!(axis_stroke(&art, (plot, Edges::default()), &|_| false, &|_| true), Some((red.clone(), 1.0)), "{what}");
        }
    }

    /// The marked clipping path of a group or layer gives the region wherever it is among the members, and it
    /// is not cut itself. An open document keeps it on top of the art.
    #[test]
    fn a_clip_group_shows_its_art_in_its_clipping_path_in_either_order() {
        use craft_geom::shapes;
        let mut doc = vectorcraft_doc::Document::new(400.0, 300.0);
        let plot = Rect::new(100.0, 100.0, 300.0, 250.0);
        let black = Paint::solid(vectorcraft_color::Color::BLACK);
        let mut path = |p, stroke, width| Node::path(doc.alloc_id(), p, Appearance::basic(Paint::None, stroke, width));
        let axis = path(shapes::line(Point::new(300.0, 100.0), Point::new(300.0, 250.0)), black.clone(), 1.0);
        let [around, beside] = [Rect::new(250.0, 90.0, 320.0, 260.0), Rect::new(120.0, 120.0, 180.0, 180.0)].map(|r| {
            let mut clip = path(shapes::rectangle(r), Paint::None, 1.0);
            clip.set_clipping_path(true);
            clip
        });
        let right = Edges { right: true, ..Edges::default() };
        let plot = Plot { rect: plot, zero: plot.y1 };
        for (region, clip, shown) in [("around the line", &around, true), ("beside the line", &beside, false)] {
            for (order, members) in [("first", [clip, &axis]), ("last", [&axis, clip])] {
                let what = format!("a region {region}, its path {order}");
                let children = members.map(|n| std::sync::Arc::new(n.clone())).to_vec();
                let group = Node::new(doc.alloc_id(), NodeKind::Group { children: children.clone(), clip: true });
                let mut layer = Node::layer(doc.alloc_id(), "Axes", vectorcraft_doc::LayerColor::Preset(0));
                layer.children_mut().unwrap().extend(children);
                layer.set_clips(true);
                for clipped in [group, layer] {
                    let uncut: Vec<_> = members_uncut(&clipped);
                    assert_eq!(uncut, [clip.id], "{what}");
                    let art = Node::group(doc.alloc_id(), vec![std::sync::Arc::new(clipped)]);
                    let stroke = axis_stroke(&art, (plot, right), &|_| false, &|_| true);
                    assert_eq!(stroke, shown.then(|| (black.clone(), 1.0)), "{what}");
                    assert_eq!(draws_any(&art, plot.rect, right, &|_| false), shown, "{what}");
                }
            }
        }
    }

    /// The members of `n` that no clip cuts.
    fn members_uncut(n: &Node) -> Vec<NodeId> {
        members(n, UNCLIPPED).filter(|(_, window)| *window == UNCLIPPED).map(|(c, _)| c.id).collect()
    }

    /// An axis line that an opacity mask may hide, its own or that of the group it is in, doesn't count as drawn,
    /// unless the mask is disabled. The mask of the whole graph stays with the graph.
    #[test]
    fn an_axis_line_under_an_opacity_mask_does_not_count() {
        use craft_geom::shapes;
        let mut doc = vectorcraft_doc::Document::new(400.0, 300.0);
        let plot = Rect::new(100.0, 100.0, 300.0, 250.0);
        let black = Paint::solid(vectorcraft_color::Color::BLACK);
        let mut path = |p, fill, stroke| Node::path(doc.alloc_id(), p, Appearance::basic(fill, stroke, 1.0));
        let line = path(shapes::line(Point::new(300.0, 100.0), Point::new(300.0, 250.0)), Paint::None, black.clone());
        let hiding = path(shapes::rectangle(plot), black, Paint::None);
        let mask = |mut n: Node, disabled| {
            let mut mask = vectorcraft_doc::OpacityMask::new(hiding.clone(), true);
            mask.disabled = disabled;
            n.extras_mut().mask = Some(Box::new(mask));
            n
        };
        let mut group = |n: Node| Node::group(doc.alloc_id(), vec![std::sync::Arc::new(n)]);
        let right = Edges { right: true, ..Edges::default() };
        let axes = group(line.clone());
        for (what, art, drawn) in [
            ("no mask", group(line.clone()), true),
            ("a masked line", group(mask(line.clone(), false)), false),
            ("a masked group", group(mask(axes, false)), false),
            ("a disabled mask", group(mask(line.clone(), true)), true),
            ("a masked graph", mask(group(line.clone()), false), true),
        ] {
            assert_eq!(draws_axes(&art, (Plot { rect: plot, zero: plot.y1 }, right), &|_| false), drawn, "{what}");
        }
    }

    /// Full-length tick marks at the labels lie on both edges when the labels go from edge to edge, and in the
    /// middle when there is one label. Those between the labels lie on the edges of a graph of columns.
    #[test]
    fn category_tick_marks_explain_lines_on_the_edges_they_lie_on() {
        let right = Edges { right: true, ..Edges::default() };
        for (kind, rows, between, unwanted) in [
            (GraphKind::Area, 3, false, Edges::default()),
            (GraphKind::Area, 1, false, right),
            (GraphKind::Area, 3, true, right),
            (GraphKind::Column, 1, true, Edges::default()),
            (GraphKind::Column, 3, false, right),
        ] {
            let mut g = GraphSpec { kind, category_tick_length: TickLength::Full, ticks_between_labels: between, ..GraphSpec::default() };
            g.set_cells(vec![vec![Some(5.0)]; rows]);
            assert_eq!(edges_without_axis(&g, 1), unwanted, "{kind:?}, {rows} categories, between the labels: {between}");
        }
    }

    /// An axis line in a clip group counts as drawn only where the group surely shows it: the region is a
    /// rectangle that holds a part of the line itself, not only of the space past its end that another line of
    /// the path puts inside the path's box.
    #[test]
    fn an_axis_line_counts_only_when_its_clip_group_surely_shows_it() {
        use craft_geom::{PathData, shapes};
        let mut doc = vectorcraft_doc::Document::new(400.0, 300.0);
        let plot = Rect::new(100.0, 100.0, 300.0, 250.0);
        let black = Paint::solid(vectorcraft_color::Color::BLACK);
        let mut path = |p, stroke| Node::path(doc.alloc_id(), p, Appearance::basic(Paint::None, stroke, 10.0));
        // The right axis, and a line farther right that ends lower.
        let mut two = kurbo::BezPath::new();
        for (from, to) in [((300.0, 100.0), (300.0, 250.0)), ((320.0, 240.0), (320.0, 260.0))] {
            two.move_to(from);
            two.line_to(to);
        }
        let axes = Plot { rect: plot, zero: plot.y1 };
        let axis = path(PathData::from_bezpath(&two), black.clone());
        // An L whose box holds the axis and whose region doesn't.
        let mut l = kurbo::BezPath::new();
        l.move_to((200.0, 80.0));
        for to in [(330.0, 80.0), (330.0, 85.0), (210.0, 85.0), (210.0, 260.0), (200.0, 260.0)] {
            l.line_to(to);
        }
        l.close_path();
        let mut open = kurbo::BezPath::new();
        open.move_to((250.0, 120.0));
        for to in [(320.0, 120.0), (320.0, 180.0), (250.0, 180.0)] {
            open.line_to(to);
        }
        let right = Edges { right: true, ..Edges::default() };
        let cases = [
            ("a part of the line, by an open path", PathData::from_bezpath(&open), true),
            ("a part of the line", shapes::rectangle(Rect::new(250.0, 120.0, 320.0, 180.0)), true),
            ("half of its width", shapes::rectangle(plot), true),
            ("the space past its end", shapes::rectangle(Rect::new(290.0, 252.0, 310.0, 256.0)), false),
            ("an L beside it", PathData::from_bezpath(&l), false),
        ]
        .map(|(what, clip, shown)| (what, path(clip, Paint::None), shown));
        let mut group = |children: Vec<Node>, clip| {
            let children = children.into_iter().map(std::sync::Arc::new).collect();
            Node::new(doc.alloc_id(), NodeKind::Group { children, clip })
        };
        for (what, clip, shown) in cases {
            let clipped = group(vec![clip, axis.clone()], true);
            let art = group(vec![clipped], false);
            let stroke = axis_stroke(&art, (axes, right), &|_| false, &|_| true);
            assert_eq!(stroke, shown.then(|| (black.clone(), 10.0)), "{what}");
        }
        // A stroke on one side of a line shows where the line does, whichever side it is, a dashed
        // one for sure only where all of the line does, and a see-through one nowhere.
        let with = |f: &dyn Fn(&mut StrokeLayer)| {
            let mut n = axis.clone();
            for item in &mut n.appearance.items {
                if let AppearanceItem::Stroke(s) = item {
                    f(s);
                }
            }
            n
        };
        let outside = with(&|s| s.align = StrokeAlign::Outside);
        let dashed = with(&|s| s.dash = Some(Dash { pattern: vec![5.0, 50.0], ..Dash::default() }));
        let clear = with(&|s| s.opacity = 0.0);
        let around = plot.inflate(50.0, 50.0);
        for (what, n, whole, shown) in [
            ("an outside stroke in a region around it", &outside, around, right),
            ("an outside stroke in a region up to it", &outside, plot, Edges::default()),
            ("a dashed stroke in a region around it", &dashed, around, right),
            ("a dashed stroke in a region around a part of it", &dashed, Rect::new(250.0, 120.0, 320.0, 180.0), Edges::default()),
            ("a see-through stroke", &clear, around, Edges::default()),
        ] {
            assert_eq!(right.shown(n, axes, Window { around: whole, whole }), shown, "{what}");
        }
        // The region of a clipping group isn't measured.
        let by_group = {
            let clip = group(vec![outside], false);
            group(vec![clip, axis.clone()], true)
        };
        let art = group(vec![by_group], false);
        assert_eq!(axis_stroke(&art, (axes, right), &|_| false, &|_| true), None, "a clipping group");
    }

    /// A clip group shows the horizontal axis line where the line is: a region around the plot's bottom edge doesn't
    /// show one at the zero of the scale, nor the other way round.
    #[test]
    fn a_line_at_the_zero_of_the_scale_shows_where_it_is_drawn() {
        use craft_geom::shapes;
        let rect = Rect::new(100.0, 100.0, 300.0, 250.0);
        let plot = Plot { rect, zero: 200.0 };
        let mut doc = vectorcraft_doc::Document::new(400.0, 300.0);
        let black = Paint::solid(vectorcraft_color::Color::BLACK);
        let mut line = |y: f64| {
            let path = shapes::line(Point::new(300.0, y), Point::new(100.0, y));
            Node::path(doc.alloc_id(), path, Appearance::basic(Paint::None, black.clone(), 1.0))
        };
        let bottom = Edges { bottom: true, ..Edges::default() };
        let zero = Edges { zero: true, ..Edges::default() };
        let (above, below) = (Rect::new(50.0, 190.0, 350.0, 210.0), Rect::new(50.0, 240.0, 350.0, 260.0));
        for (what, y, edges, own, other) in [("the zero", 200.0, zero, above, below), ("the bottom edge", 250.0, bottom, below, above)] {
            let n = line(y);
            assert_eq!(edges_drawn(&n, plot), edges, "{what}");
            let needed = axis_edges(&GraphSpec::default(), 1);
            assert!(!edges.cover(needed), "{what} without the left edge");
            assert!(edges.with(Edges { left: true, ..Edges::default() }).cover(needed), "{what} and the left edge");
            assert_eq!(edges.shown(&n, plot, Window { around: own, whole: own }), edges, "{what}");
            assert_eq!(edges.shown(&n, plot, Window { around: other, whole: other }), Edges::default(), "{what}");
        }
        assert_eq!(edges_drawn(&line(225.0), plot), Edges::default(), "a line between the two");
    }

    /// A graph is in the records with its horizontal axis line at the zero of its value scale, or on the edge of its
    /// plot nearest that zero, and with one on the plot's bottom edge, whatever its scale.
    #[test]
    fn a_graphs_axis_line_is_at_the_zero_of_its_scale_or_on_the_bottom_edge() {
        // A graph's name, how it differs from the sample graph, and the height of the zero of its scale.
        type Case<'a> = (&'a str, &'a dyn Fn(&mut GraphSpec), f64);
        // The plot is from 100 at the top to 250 at the bottom.
        let limits = |lo: f64, hi: f64| move |g: &mut GraphSpec| (g.ticks, g.axis_min, g.axis_max) = (4, Some(lo), Some(hi));
        let cases: [Case; 6] = [
            // The values are from -5 to 10, in steps of 5.
            ("values on both sides of 0", &|g| g.rows[0] = vec![-5.0, 10.0], 200.0),
            // The left scale is from -5 to 10, and the right one from 0 to 6.
            (
                "a series on a right scale",
                &|g| {
                    g.rows = vec![vec![-5.0, 3.0], vec![10.0, 2.0], vec![4.0, 6.0]];
                    (g.value_axis, g.separate_scales, g.right_series) = (ValueAxisSide::Both, true, vec![1]);
                },
                200.0,
            ),
            ("limits around 0", &limits(-20.0, 40.0), 200.0),
            ("limits from 0", &limits(0.0, 40.0), 250.0),
            ("limits below 0", &limits(-40.0, -20.0), 100.0),
            ("limits above 0", &limits(20.0, 40.0), 250.0),
        ];
        for (what, change, zero) in cases {
            for (y, kept) in [(zero, true), (250.0, true), (180.0, false)] {
                let mut g = sample::spec(GraphKind::Column);
                change(&mut g);
                g.label_styles.axis_rows = Some(axis_rows(Paint::solid(vectorcraft_color::Color::rgb(1.0, 0.0, 0.0)), 2.0));
                let mut doc = vectorcraft_doc::Document::new(400.0, 300.0);
                let mut n = sample::graph(&mut doc, g);
                sample::move_axis_line(&mut n, y);
                let made = records(&n, Affine::IDENTITY);
                assert_eq!(made.and_then(|r| r.axis_line).is_some(), kept, "{what}: a line at {y}");
            }
        }
    }

    /// A series of another type and one beside it on the right axis get a graph style of their own (`Gy`, `2 1 Gx`),
    /// and painted axis lines a paint style (`1 Gp`) for each axis' line and tick marks, all in one list of
    /// customizations. A graph with none of them has no list.
    #[test]
    fn customizations_go_in_one_list() {
        let mut g = sample::spec(GraphKind::Column);
        (g.series_kinds, g.value_axis, g.separate_scales, g.right_series) = (vec![None, Some(GraphKind::Line)], ValueAxisSide::Both, true, vec![1]);
        g.label_styles.axis_rows = Some(axis_rows(Paint::solid(vectorcraft_color::Color::gray(1.0)), 2.0));
        let mut doc = vectorcraft_doc::Document::new(400.0, 300.0);
        let mut r = records(&sample::graph(&mut doc, g), Affine::IDENTITY).expect("records");
        r.paint_axes(|_| "0 G\n".into());
        let (table, customs) = r.head.split_once("%_GC\n").expect("a table");
        assert!(table.contains("%_5 ") && !table.contains(" 45 Gy"), "{table}");
        let mut lines = customs.lines();
        assert_eq!((lines.next(), lines.next()), (Some("%_2 Gt"), Some("%_1 Gl")), "{customs}");
        assert!(lines.next().is_some_and(|l| l.starts_with("%_7 ") && l.ends_with(" 45 Gy")), "{customs}");
        assert_eq!(
            lines.collect::<Vec<_>>().join(" "),
            "%_2 1 Gx %_GX %_0 G %_2 w %_0 1 0 0 0 Gf %_1 Gp \
             %_1 Gi %_10 0 Gx %_GX %_23 0 Gx %_GX %_2 Gi %_17 0 Gx %_GX %_23 0 Gx %_GX %_4 Gi %_17 0 Gx %_GX %_23 0 Gx %_GX %_GT"
        );
        let tags: std::collections::BTreeSet<&str> = r.tags.values().map(String::as_str).collect();
        assert_eq!(tags.into_iter().collect::<Vec<_>>(), ["%_2 1 0 0 Go", "%_2 2 0 4 Go"]);

        let mut r = records(&sample::graph(&mut doc, sample::spec(GraphKind::Column)), Affine::IDENTITY).expect("records");
        r.paint_axes(|_| "0 G\n".into());
        assert!(r.head.ends_with("%_GC\n"), "{}", r.head);
    }

    /// The graph style (`Gy`: `whichAxis` 44 left, 45 right), `useBothAxis` (`Gd`'s fourth value) and the left
    /// and right axes' values (`GA`) of a graph with its value axis on each side, and the axis its series
    /// are tagged on, as the version 7 specification's appendix A gives them.
    #[test]
    fn a_graphs_value_axes_are_in_its_style_and_dialog_records() {
        use ValueAxisSide::{Both, Left, Right};
        let (own, other) = (["1", "0", "20", "5"], ["1", "1", "6", "1"]);
        for (side, all_right, which, both, left, right, tags) in [
            (Left, false, "44", "0", own, other, ["%_2 1 0 0 Go", "%_2 2 0 0 Go"]),
            (Right, false, "45", "0", other, own, ["%_2 1 0 4 Go", "%_2 2 0 4 Go"]),
            (Both, false, "44", "1", own, other, ["%_2 1 0 0 Go", "%_2 2 0 0 Go"]),
            (Both, true, "45", "1", own, other, ["%_2 1 0 4 Go", "%_2 2 0 4 Go"]),
        ] {
            let what = format!("{side:?} {all_right}");
            let mut g = sample::spec(GraphKind::Column);
            (g.value_axis, g.separate_scales) = (side, all_right);
            g.right_series = if all_right { vec![0, 1] } else { vec![] };
            (g.ticks, g.axis_min, g.axis_max) = (4, Some(0.0), Some(20.0));
            (g.right_ticks, g.right_axis_min, g.right_axis_max) = (5, Some(1.0), Some(6.0));
            let mut doc = vectorcraft_doc::Document::new(400.0, 300.0);
            let r = records(&sample::graph(&mut doc, g), Affine::IDENTITY).unwrap_or_else(|| panic!("{what}: records"));
            let lines = |op: &str| -> Vec<Vec<&str>> {
                r.head.lines().filter_map(|l| l.strip_prefix("%_")?.strip_suffix(op)).map(|l| l.split_whitespace().collect()).collect()
            };
            let (styles, dialogs, axes) = (lines(" Gy"), lines(" Gd"), lines(" GA"));
            assert_eq!((styles.len(), dialogs.len(), axes.len()), (1, 1, 3), "{what}: {}", r.head);
            assert_eq!((styles[0].len(), styles[0][9]), (10, which), "{what}: whichAxis");
            assert_eq!((dialogs[0].len(), dialogs[0][3]), (7, both), "{what}: useBothAxis");
            // `useManualValues`, then after `tickMarkType` the lowest, highest and `betweenValue`.
            let values = |a: &[&'static str; 4], axis: &[&str]| assert_eq!([axis[0], axis[2], axis[3], axis[4]], *a, "{what}: {}", r.head);
            values(&left, &axes[1]);
            values(&right, &axes[2]);
            assert!(r.head.ends_with("%_GC\n"), "{what}: no style of a series' own: {}", r.head);
            let tagged: std::collections::BTreeSet<&str> = r.tags.values().map(String::as_str).collect();
            assert_eq!(tagged.into_iter().collect::<Vec<_>>(), tags, "{what}");
        }
    }

    /// Numbers are written so they read back the same, small and large ones included.
    #[test]
    fn numbers_read_back_as_written() {
        for v in [0.0, 1.0, -2.5, 1.0 / 3.0, 1e-7, 123_456_789_012_345_678.0, f64::MAX, f64::MIN_POSITIVE] {
            assert_eq!(real(v).parse::<f64>().ok(), Some(v), "{v}");
        }
    }

    /// A graph of `categories` rows of `series` values, drawn by [`sample::graph`].
    fn sized(categories: usize, series: usize) -> Node {
        let mut g = sample::spec(GraphKind::Column);
        (g.series, g.categories) = (vec![], vec![]);
        g.set_cells(vec![vec![Some(1.0); series]; categories]);
        sample::graph(&mut vectorcraft_doc::Document::new(400.0, 300.0), g)
    }

    /// The table the reader holds: up to 10,000 categories and 256 series; past them, the graph is
    /// its art.
    #[test]
    fn tables_up_to_the_readers_limits_are_written() {
        assert!(records(&sized(MAX_GRAPH_CATEGORIES, 1), Affine::IDENTITY).is_some_and(|r| r.head.contains("%_10000 1 0 0 Gz\n")));
        assert!(records(&sized(MAX_GRAPH_CATEGORIES + 1, 1), Affine::IDENTITY).is_none());
        assert!(records(&sized(1, MAX_GRAPH_SERIES), Affine::IDENTITY).is_some_and(|r| r.tags.len() == MAX_GRAPH_SERIES));
        assert!(records(&sized(1, MAX_GRAPH_SERIES + 1), Affine::IDENTITY).is_none());
    }

    /// A graph whose first series has marks stroked alike is written with its records, dashes the
    /// writers shorten to a list of six lengths at most included. Marks with other caps have no one
    /// stroke, and longer dashes are written as filled outlines, which no series is read back from.
    /// Marks whose fills or strokes all overprint are written so; a series with marks that overprint
    /// and marks that don't is not.
    #[test]
    fn series_with_one_plain_stroke_are_written() {
        use vectorcraft_doc::{Dash, LineCap, StrokeLayer};
        let written_with = |strokes: &[StrokeLayer], overprint_fills: [bool; 3]| {
            let mut n = sample::graph(&mut vectorcraft_doc::Document::new(400.0, 300.0), sample::spec(GraphKind::Column));
            let series = std::sync::Arc::make_mut(&mut n.children_mut().unwrap()[1]);
            let marks = series.children_mut().unwrap();
            assert_eq!(marks.len(), 3);
            for ((mark, stroke), overprint_fill) in marks.iter_mut().zip(strokes.iter().cycle()).zip(overprint_fills) {
                let mut ap = Appearance::basic(Paint::solid(vectorcraft_color::Color::gray(0.5)), Paint::None, 0.0);
                ap.items.retain(AppearanceItem::is_fill);
                assert_eq!(ap.items.len(), 1);
                *ap.items[0].overprint_mut() = overprint_fill;
                ap.items.push(AppearanceItem::Stroke(stroke.clone()));
                std::sync::Arc::make_mut(mark).appearance = ap.into();
            }
            records(&n, Affine::IDENTITY).is_some()
        };
        let written = |strokes: &[StrokeLayer]| written_with(strokes, [false; 3]);
        let plain = StrokeLayer::new(Paint::solid(vectorcraft_color::Color::BLACK), 2.0);
        let dashed = |pattern: Vec<f64>| StrokeLayer { dash: Some(Dash { pattern, offset: 0.0, align_corners: false }), ..plain.clone() };
        let round = StrokeLayer { cap: LineCap::Round, ..plain.clone() };
        assert!(written(std::slice::from_ref(&round)), "round caps");
        assert!(!written(&[plain.clone(), round]), "butt and round caps");
        assert!(!written(&[plain.clone(), dashed(vec![6.0, 3.0])]), "solid and dashed");
        assert!(written(&[dashed(vec![6.0, 3.0])]), "a dash and a gap");
        assert!(written(&[dashed([6.0, 3.0].repeat(4))]), "a dash and a gap four times over");
        assert!(!written(&[dashed((1..=8).map(f64::from).collect())]), "eight lengths");
        assert!(written(std::slice::from_ref(&plain)), "a solid stroke");
        assert!(written_with(std::slice::from_ref(&plain), [true; 3]), "overprinting fills");
        assert!(!written_with(std::slice::from_ref(&plain), [true, true, false]), "two overprinting fills of three");
        let over = StrokeLayer { overprint: true, ..plain.clone() };
        assert!(written(std::slice::from_ref(&over)), "overprinting strokes");
        assert!(!written(&[over, plain.clone()]), "strokes that overprint and one that doesn't");
        let hidden = StrokeLayer { overprint: true, visible: false, ..plain };
        assert!(written(&[hidden]), "an overprinting stroke that is hidden");
    }

    /// An overprint of the bands' outlines, and a fill of the bands, are in the records of a series drawn as lines with
    /// Filled Lines on. The records of a series drawn otherwise leave them out, with a note.
    #[test]
    fn what_a_series_keeps_for_its_bands_is_in_the_records_only_with_filled_lines() {
        let blue = Some(Paint::solid(Color::rgb(0.0, 0.0, 1.0)));
        let stroked = SeriesPaint { stroke: blue, stroke_width: Some(2.0), ..SeriesPaint::default() };
        let overprinted = SeriesPaint { band_overprint: Some(true), ..stroked.clone() };
        let filled = SeriesPaint { band_fill: Some(Paint::solid(Color::rgb(1.0, 0.0, 0.0))), ..stroked };
        for (what, paint) in [("overprint", overprinted), ("fill", filled)] {
            let left_out = |filled_lines, first: Option<GraphKind>| {
                let mut g = sample::spec(GraphKind::Line);
                g.filled_lines = filled_lines;
                g.series_kinds = vec![first, None];
                g.series_paints = vec![paint.clone()];
                records(&sample::graph(&mut vectorcraft_doc::Document::new(400.0, 300.0), g), Affine::IDENTITY).map(|r| r.paint_left_out)
            };
            assert_eq!(left_out(false, None), Some(true), "{what}: Filled Lines off");
            assert_eq!(left_out(true, None), Some(false), "{what}: Filled Lines on");
            assert_eq!(left_out(true, Some(GraphKind::Column)), Some(true), "{what}: a column beside filled lines");
        }
    }

    /// A graph whose labels and axis lines keep no formatting but overprint is written with its records; one whose labels
    /// are also set in another size, or whose lines are also heavier, is not. Black ink, the black of a CMYK document,
    /// counts as RGB black does.
    #[test]
    fn overprint_kept_for_labels_and_axis_lines_does_not_stop_the_records() {
        let written = |change: &dyn Fn(&mut LabelStyles)| {
            let mut g = sample::spec(GraphKind::Column);
            change(&mut g.label_styles);
            records(&sample::graph(&mut vectorcraft_doc::Document::new(400.0, 300.0), g), Affine::IDENTITY).is_some()
        };
        for black in [Color::BLACK, Color::cmyk(0.0, 0.0, 0.0, 1.0)] {
            let text = |size: f64| Some(CharStyle { size, fill: Paint::solid(black), overprint_fill: true, ..CharStyle::default() });
            let line = |width: f64| {
                let (fill, stroke) = (Some(Paint::None), Some(Paint::solid(black)));
                let paint = SeriesPaint { fill, stroke, stroke_width: Some(width), stroke_overprint: true, ..SeriesPaint::default() };
                Some(LabelRows { paint, ..LabelRows::default() })
            };
            assert!(written(&|l| (l.values, l.categories, l.legend) = (text(9.0), text(9.0), text(9.0))), "overprinting labels, {black:?}");
            assert!(written(&|l| l.axis_rows = line(0.5)), "overprinting axis lines, {black:?}");
            assert!(!written(&|l| l.values = text(12.0)), "larger labels, {black:?}");
            assert!(!written(&|l| l.axis_rows = line(2.0)), "heavier axis lines, {black:?}");
        }
    }

    /// A graph whose axis lines overprint is written with its records: only the marks of its series
    /// need a paint a series keeps.
    #[test]
    fn a_graph_with_overprinting_axes_is_written() {
        let mut n = sample::graph(&mut vectorcraft_doc::Document::new(400.0, 300.0), sample::spec(GraphKind::Column));
        let axes = std::sync::Arc::make_mut(&mut n.children_mut().unwrap()[0]).children_mut().unwrap();
        assert_eq!(axes.len(), 2);
        for axis in axes {
            let stroke = std::sync::Arc::make_mut(axis).appearance.items.iter_mut().find(|item| !item.is_fill()).unwrap();
            *stroke.overprint_mut() = true;
        }
        assert!(records(&n, Affine::IDENTITY).is_some());
    }

    /// Tick-mark counts of 0, which mean one tick mark as 1 does, are written as 1, the count the
    /// reader reads back.
    #[test]
    fn tick_mark_counts_of_0_are_written_as_1() {
        let mut g = sample::spec(GraphKind::Column);
        (g.tick_marks, g.right_tick_marks, g.category_tick_marks) = (0, 0, 0);
        let n = sample::graph(&mut vectorcraft_doc::Document::new(400.0, 300.0), g);
        let head = records(&n, Affine::IDENTITY).map(|r| r.head).unwrap_or_default();
        let marks: Vec<&str> = head.lines().filter(|l| l.ends_with(" GA")).map(|l| l.split(' ').nth(5).unwrap_or("")).collect();
        assert_eq!(marks, ["1", "1", "1"], "{head}");
    }

    /// A marker or swatch is a square along the page's axes; a band, a rotated square, a rectangle
    /// of other proportions and an open path are not.
    #[test]
    fn markers_are_squares_and_bands_are_not() {
        use craft_geom::shapes;
        let node = |p: craft_geom::PathData| Node::path(NodeId(1), p, Appearance::default());
        assert!(square(&node(shapes::rectangle(Rect::new(10.0, 10.0, 15.0, 15.0)))), "a 5 pt marker");
        assert!(!square(&node(shapes::rectangle(Rect::new(10.0, 10.0, 60.0, 13.0)))), "a band along a level line");
        let mut diamond = kurbo::BezPath::new();
        diamond.move_to((0.0, 5.0));
        diamond.line_to((5.0, 0.0));
        diamond.line_to((10.0, 5.0));
        diamond.line_to((5.0, 10.0));
        diamond.close_path();
        assert!(!square(&node(craft_geom::PathData::from_bezpath(&diamond))), "a rotated square");
        let mut open = kurbo::BezPath::new();
        open.move_to((0.0, 0.0));
        for p in [(5.0, 0.0), (5.0, 5.0), (0.0, 5.0), (0.0, 1.0)] {
            open.line_to(p);
        }
        assert!(!square(&node(craft_geom::PathData::from_bezpath(&open))), "an open path");
    }

    /// A series' lines are the graph's own in the default color of either color mode, and in a CMYK
    /// document's file also in the CMYK equivalent of the RGB default or a mix of inks that shows close
    /// to it, as another profile gives.
    #[test]
    fn default_lines_in_a_cmyk_documents_file() {
        let default = |color: Color, cmyk: Option<f32>| default_strokes(1, &[Some((Paint::solid(color), 1.0, None))], &[None], cmyk);
        let [rgb, ink] = [ColorMode::Rgb, ColorMode::Cmyk].map(|mode| default_series_color(1, mode));
        for color in [rgb, ink, Color::gray(0.45)] {
            assert!([None, Some(0.0), Some(NEAR_DEFAULT)].into_iter().all(|cmyk| default(color, cmyk)), "{color:?}");
        }
        let written = in_mode(rgb, ColorMode::Cmyk);
        assert!(default(written, Some(0.0)) && default(written, Some(NEAR_DEFAULT)), "{written:?}");
        let Color::Cmyk { c, m, y, k } = written else { panic!("{written:?}") };
        let off = |by: f32| Color::cmyk(c + 0.01, m + 0.01, y + 0.01, (k + by).min(1.0));
        assert!(!default(off(0.01), Some(0.0)) && default(off(0.01), Some(NEAR_DEFAULT)), "{:?}", off(0.01));
        assert!(!default(off(0.4), Some(NEAR_DEFAULT)), "a darker gray");
        assert!(!default(off(0.01), None), "in an RGB document's file");
    }

    /// A table's cells go fifteen to a record, with one string at most in each.
    #[test]
    fn cells_go_fifteen_to_a_record_with_one_string_each() {
        let mut out = String::new();
        let mut t = Table::new(&mut out);
        t.text("a");
        t.text("b");
        for v in 0..16 {
            t.num(f64::from(v));
        }
        t.finish();
        let records: Vec<&str> = out.lines().collect();
        assert_eq!(records[0], "%_(a) Gc");
        assert_eq!(records[1], "%_(b) 0 1 2 3 4 5 6 7 8 9 10 11 12 13 Gc");
        assert_eq!(records[2], "%_14 15 Gc");
    }
}
