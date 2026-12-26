use std::collections::HashSet;

use super::axis::LABEL_SIZE;
use super::columns::{Allowance, ColumnArt};
use super::markers::fit_design;
use super::series::{default_gray, default_series_color, default_series_paint, series_marks};
use super::{
    Affine, Appearance, Arc, BezPath, CharStyle, Color, ColorMode, Document, GraphKind, GraphSpec, Justify, Node, NodeId, NodeKind, Paint, PathData,
    Point, Rect, TextObject, default_black, default_white, refresh_bounds, shapes,
};

pub(super) struct Gen<'a> {
    pub(super) d: &'a mut Document,
    pub(super) out: Vec<Arc<Node>>,
    /// The graph drawn, for its labels' kept character styles and paragraph attributes.
    pub(super) g: &'a GraphSpec,
    /// What the column designs may still add.
    pub(super) columns: Allowance,
    /// The Filled Lines bands drawn so far ([`Self::data_line`]), whose outline is not their series' stroke.
    pub(super) bands: HashSet<NodeId>,
}

/// What a graph label shows, for its kept character style.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum Role {
    Value,
    Category,
    Legend,
}

/// The color a graph draws a part with by default, in an RGB document and in a CMYK one.
#[derive(Clone, Copy)]
pub struct Defaults {
    rgb: Color,
    cmyk: Color,
}

impl Defaults {
    fn of(color: impl Fn(ColorMode) -> Color) -> Self {
        Self { rgb: color(ColorMode::Rgb), cmyk: color(ColorMode::Cmyk) }
    }

    /// The default that `paint` is, in either color mode.
    pub fn shown(self, paint: &Paint) -> Option<Color> {
        [self.rgb, self.cmyk].into_iter().find(|c| *paint == Paint::solid(*c))
    }

    /// The default of the color mode that `color`'s model is for.
    pub fn like(self, color: &Color) -> Option<Color> {
        match color {
            Color::Rgb { .. } => Some(self.rgb),
            Color::Cmyk { .. } => Some(self.cmyk),
            _ => None,
        }
    }
}

/// `visit` each paint graph `g` keeps for its series, labels and lines, with the default colors of the part it paints. A
/// kept paint equal to one of them can be there only because the graph keeps a size, a weight or an opacity with it. Paints
/// that have no default, and a legend fill of the labels' own, come without.
pub fn each_kept_paint(g: &mut GraphSpec, visit: &mut dyn FnMut(&mut Paint, Option<Defaults>)) {
    let kinds: Vec<GraphKind> = (0..g.series_paints.len()).map(|i| g.series_kind(i)).collect();
    for ((i, p), kind) in g.series_paints.iter_mut().enumerate().zip(kinds) {
        let gray = Defaults::of(|mode| default_series_color(i, mode));
        for fill in [&mut p.fill, &mut p.band_fill].into_iter().flatten() {
            visit(fill, Some(gray));
        }
        let stroke = match kind {
            GraphKind::Line | GraphKind::Scatter | GraphKind::Radar => Some(gray),
            GraphKind::StackedColumn | GraphKind::StackedBar | GraphKind::Area | GraphKind::Pie => Some(Defaults::of(default_white)),
            GraphKind::Column | GraphKind::Bar => None,
        };
        if let Some(paint) = &mut p.stroke {
            visit(paint, stroke);
        }
    }
    let styles = &mut g.label_styles;
    let black = Defaults::of(default_black);
    let legend = (!styles.legend_fill_is_own()).then_some(black);
    for (st, fill) in [(&mut styles.values, Some(black)), (&mut styles.categories, Some(black)), (&mut styles.legend, legend)] {
        let Some(st) = st else { continue };
        visit(&mut st.fill, fill);
        visit(&mut st.stroke, None);
    }
    for (rows, stroke) in [
        (&mut styles.values_rows, None),
        (&mut styles.categories_rows, None),
        (&mut styles.legend_rows, None),
        (&mut styles.axis_rows, Some(Defaults::of(|mode| Line::Axis.default_color(mode)))),
        (&mut styles.ring_rows, Some(Defaults::of(|mode| Line::Ring.default_color(mode)))),
    ] {
        let Some(rows) = rows else { continue };
        if let Some(fill) = &mut rows.paint.fill {
            visit(fill, None);
        }
        if let Some(paint) = &mut rows.paint.stroke {
            visit(paint, stroke);
        }
    }
}

/// Give the default colors that graph `g` keeps for either color mode those of `mode`, the mode of the document that is
/// about to draw `g` again. Every way a graph with the other mode's defaults comes to be in a document goes through here:
/// a paste, a placed file or a library, also in the art of a symbol, pattern, brush or graph design; Document Color Mode
/// without a conversion; and a file saved before the defaults followed the color mode.
pub fn defaults_in_mode(g: &mut GraphSpec, mode: ColorMode) {
    each_kept_paint(g, &mut |paint, defaults| {
        if let Some(d) = defaults
            && d.shown(paint).is_some()
        {
            *paint = Paint::solid(match mode {
                ColorMode::Rgb => d.rgb,
                ColorMode::Cmyk => d.cmyk,
            });
        }
    });
}

/// The least type size and leading of a graph's labels, in points as they show on the page.
const MIN_SHOWN_SIZE: f64 = 0.01;

/// How much taller the slant of graph `g` draws the type of its labels than the graph keeps it along its own axes. The
/// type is drawn as much narrower.
pub(super) fn type_stretch(g: &GraphSpec) -> f64 {
    g.shear.hypot(1.0)
}

/// The character style labels of `role` of graph `g` are set in, in a document of color mode `mode`: the kept one, else
/// 9 pt in the mode's black.
pub(super) fn label_style(g: &GraphSpec, role: Role, mode: ColorMode) -> CharStyle {
    let styles = &g.label_styles;
    let kept = match role {
        Role::Value => &styles.values,
        Role::Category => &styles.categories,
        Role::Legend => &styles.legend,
    };
    let mut st = kept.clone().unwrap_or_else(|| CharStyle { size: LABEL_SIZE, fill: Paint::solid(default_black(mode)), ..CharStyle::default() });
    // A file's style within the limits the Character controls keep to (it is copied onto every label). A sheared graph
    // keeps type shorter and wider than its labels show it, so the least size and leading and the greatest horizontal
    // scale are those the labels show. The least size is below the controls' 0.1 pt: a graph sheared back to straight
    // shows the shorter sizes it kept. No kept scale is over the greatest coordinate, as the type commands keep it. `min`
    // also leaves out a slant that is not a number.
    let within = |v: f64, lo: f64, hi: f64, or: f64| if v.is_finite() { v.clamp(lo, hi) } else { or };
    let stretch = type_stretch(g);
    let least = (MIN_SHOWN_SIZE / stretch).min(MIN_SHOWN_SIZE);
    let widest = (10000.0 * stretch).min(vectorcraft_doc::MAX_COORD);
    st.size = within(st.size, least, 1296.0, LABEL_SIZE);
    st.leading = st.leading.map(|l| within(l, least, 5000.0, LABEL_SIZE * 1.2));
    st.tracking = within(st.tracking, -1000.0, 10000.0, 0.0);
    st.h_scale = within(st.h_scale, 1.0, widest, 100.0);
    st.v_scale = within(st.v_scale, 1.0, 10000.0, 100.0);
    st.stroke_width = within(st.stroke_width, 0.0, 1000.0, 0.0);
    st.font_family = st.font_family.chars().take(256).collect();
    st.font_style = st.font_style.chars().take(256).collect();
    st
}

/// The paragraph attributes labels of `role` are set with: the kept ones, else the defaults. The caller sets the
/// alignment.
pub(super) fn label_para(styles: &vectorcraft_doc::LabelStyles, role: Role) -> vectorcraft_doc::ParaStyle {
    let mut para = kept_para(styles, role).cloned().unwrap_or_default();
    // A file's attributes within the limits the Paragraph controls keep to (they are copied onto every label).
    para.keep_spacing_in_range();
    para
}

/// The paragraph attributes labels of `role` keep, if any.
fn kept_para(styles: &vectorcraft_doc::LabelStyles, role: Role) -> Option<&vectorcraft_doc::ParaStyle> {
    match role {
        Role::Value => styles.values_para.as_ref(),
        Role::Category => styles.categories_para.as_ref(),
        Role::Legend => styles.legend_para.as_ref(),
    }
}

/// The anti-aliasing method labels of `role` are drawn with: the kept one, else Sharp.
pub(super) fn label_anti_alias(styles: &vectorcraft_doc::LabelStyles, role: Role) -> vectorcraft_doc::text::TypeAntiAlias {
    let kept = match role {
        Role::Value => styles.values_anti_alias,
        Role::Category => styles.categories_anti_alias,
        Role::Legend => styles.legend_anti_alias,
    };
    kept.unwrap_or_default()
}

/// The object rows labels of `role` keep, if any.
fn kept_rows(styles: &vectorcraft_doc::LabelStyles, role: Role) -> Option<&vectorcraft_doc::LabelRows> {
    match role {
        Role::Value => styles.values_rows.as_ref(),
        Role::Category => styles.categories_rows.as_ref(),
        Role::Legend => styles.legend_rows.as_ref(),
    }
}

/// What a graph line is, for the rows it keeps: an axis line or tick mark, or a ring of a radar graph.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum Line {
    /// An axis line or tick mark.
    Axis,
    /// A radar ring.
    Ring,
}

impl Line {
    /// The stroke and weight a graph in a document of color mode `mode` draws lines of this kind with when they keep no
    /// rows. They have no fill.
    fn default_stroke(self, mode: ColorMode) -> (Paint, f64) {
        let width = match self {
            Line::Axis => 0.5,
            Line::Ring => 0.25,
        };
        (Paint::solid(self.default_color(mode)), width)
    }

    /// The color of [`Self::default_stroke`].
    pub(super) fn default_color(self, mode: ColorMode) -> Color {
        match self {
            Line::Axis => default_black(mode),
            Line::Ring => default_gray(0.6, 0.4, mode),
        }
    }

    /// The rows ([`super::series::label_rows`]) a line of this kind shows as the graph draws it with no kept rows in a
    /// document of color mode `mode`.
    pub(super) fn default_rows(self, mode: ColorMode) -> vectorcraft_doc::LabelRows {
        let (stroke, width) = self.default_stroke(mode);
        let paint = vectorcraft_doc::SeriesPaint { fill: Some(Paint::None), stroke: Some(stroke), stroke_width: Some(width), ..Default::default() };
        vectorcraft_doc::LabelRows { paint, ..Default::default() }
    }

    /// Are `rows` how a graph draws lines of this kind with no kept rows, in a document of either color mode? The lines
    /// keep the other mode's default until the graph is drawn again ([`defaults_in_mode`]).
    pub(super) fn shows_default(self, rows: &vectorcraft_doc::LabelRows) -> bool {
        [ColorMode::Rgb, ColorMode::Cmyk].into_iter().any(|mode| *rows == self.default_rows(mode))
    }
}

/// The rows lines of kind `line` keep, if any.
pub fn kept_line_rows(styles: &vectorcraft_doc::LabelStyles, line: Line) -> Option<&vectorcraft_doc::LabelRows> {
    match line {
        Line::Axis => styles.axis_rows.as_ref(),
        Line::Ring => styles.ring_rows.as_ref(),
    }
}

/// The slot of `styles` that holds the rows lines of kind `line` keep.
pub fn line_slot(styles: &mut vectorcraft_doc::LabelStyles, line: Line) -> &mut Option<vectorcraft_doc::LabelRows> {
    match line {
        Line::Axis => &mut styles.axis_rows,
        Line::Ring => &mut styles.ring_rows,
    }
}

/// The fold angle lines of kind `line` keep, if any.
pub(super) fn kept_line_angle(styles: &vectorcraft_doc::LabelStyles, line: Line) -> Option<f64> {
    match line {
        Line::Axis => styles.axis_fold_angle,
        Line::Ring => styles.ring_fold_angle,
    }
}

/// Give label or graph line `n` the object rows `kept` keeps: a fill row and a stroke row for the kept paints, in their
/// kept order and place relative to the contents, and the object opacity and blend mode. An opacity read from a file is
/// held to 0..1 and a weight to 0..1000 pt; one that is not a number is left out (a stroke then takes 1 pt).
fn apply_label_rows(n: &mut Node, kept: &vectorcraft_doc::LabelRows) {
    use vectorcraft_doc::{AppearanceItem, FillLayer, StrokeLayer};
    let rows = &kept.paint;
    let unit = |o: Option<f32>| o.filter(|o| o.is_finite()).map(|o| o.clamp(0.0, 1.0));
    let fill = rows.fill.as_ref().map(|paint| {
        let mut f = FillLayer::new(paint.clone());
        f.opacity = unit(rows.fill_opacity).unwrap_or(1.0);
        f.blend = rows.fill_blend.unwrap_or_default();
        f.overprint = rows.fill_overprint;
        AppearanceItem::Fill(f)
    });
    let stroke = rows.stroke.as_ref().map(|paint| {
        let width = rows.stroke_width.filter(|w| w.is_finite()).map_or(1.0, |w| w.clamp(0.0, 1000.0));
        let mut st = StrokeLayer::new(paint.clone(), width);
        st.opacity = unit(rows.stroke_opacity).unwrap_or(1.0);
        st.blend = rows.stroke_blend.unwrap_or_default();
        st.overprint = rows.stroke_overprint;
        AppearanceItem::Stroke(st)
    });
    let items: Vec<AppearanceItem> = if kept.stroke_under { [stroke, fill] } else { [fill, stroke] }.into_iter().flatten().collect();
    let mut ap = Appearance::clone(&n.appearance);
    ap.items = items;
    ap.set_contents_at(usize::from(kept.below.unwrap_or(0)));
    n.appearance = ap.into();
    n.opacity = unit(rows.opacity).unwrap_or(1.0);
    n.blend = rows.blend.unwrap_or_default();
}

/// How big labels of `role` of graph `g` are set: a kept style's size, else 9 pt. The labels' spacing follows it.
pub(super) fn label_size(g: &GraphSpec, role: Role) -> f64 {
    // The size is the same in both color modes.
    label_style(g, role, ColorMode::default()).size
}

impl Gen<'_> {
    pub(super) fn path(&mut self, pd: PathData, fill: Paint, stroke: Paint, w: f64) -> Arc<Node> {
        Arc::new(Node::path(self.d.alloc_id(), pd, Appearance::basic(fill, stroke, w)))
    }
    pub(super) fn line(&mut self, a: Point, b: Point) -> Arc<Node> {
        let mut bp = BezPath::new();
        bp.move_to(a);
        bp.line_to(b);
        self.kept_line(Line::Axis, PathData::from_bezpath(&bp))
    }
    /// A ring of a radar graph through `pd`.
    pub(super) fn ring(&mut self, pd: PathData) -> Arc<Node> {
        self.kept_line(Line::Ring, pd)
    }
    /// A graph line of kind `line` through `pd`, with the rows lines of its kind keep, else its default stroke, and the
    /// fold angle they keep.
    fn kept_line(&mut self, line: Line, pd: PathData) -> Arc<Node> {
        let (stroke, width) = line.default_stroke(self.d.color_mode);
        let mut n = Node::path(self.d.alloc_id(), pd, Appearance::basic(Paint::None, stroke, width));
        if let Some(rows) = kept_line_rows(&self.g.label_styles, line) {
            apply_label_rows(&mut n, rows);
        }
        if let Some(angle) = kept_line_angle(&self.g.label_styles, line) {
            crate::fold_angle::draw(&mut n, angle);
        }
        Arc::new(n)
    }
    pub(super) fn text(&mut self, role: Role, at: Point, s: &str, justify: Justify) -> Arc<Node> {
        let t = self.text_object(role, at, s, justify);
        self.label_node(role, t)
    }
    /// Label text `t` of `role` as a node, with the object rows its kind keeps.
    fn label_node(&mut self, role: Role, t: TextObject) -> Arc<Node> {
        let mut n = Node::new(self.d.alloc_id(), NodeKind::Text(Box::new(t)));
        if let Some(rows) = kept_rows(&self.g.label_styles, role) {
            apply_label_rows(&mut n, rows);
        }
        Arc::new(n)
    }
    /// Label `s` of `role` set at `at` and laid out, not yet in the document.
    fn text_object(&self, role: Role, at: Point, s: &str, justify: Justify) -> TextObject {
        let style = label_style(self.g, role, self.d.color_mode);
        let mut t = TextObject::point(at, s, style);
        t.para = label_para(&self.g.label_styles, role);
        t.anti_alias = label_anti_alias(&self.g.label_styles, role);
        t.para.justify = justify;
        t.system_layout = self.d.setup.system_layout;
        refresh_bounds(&mut t);
        t
    }
    /// A category or series label: a `|` in it starts a new line (Add graph labels), as does a line break a quoted CSV
    /// cell keeps. `middle`: the lines are centred on `at` (labels beside an axis or in a wedge) instead of running down
    /// from it.
    pub(super) fn label(&mut self, role: Role, at: Point, s: &str, justify: Justify, middle: bool) -> Arc<Node> {
        let text = s.replace('|', "\n");
        let lines = text.split('\n').count();
        // Default leading puts the first and last baselines this far above and below `at`.
        let half = (lines - 1) as f64 * label_size(self.g, role) * 1.2 / 2.0;
        let start = if middle { Point::new(at.x, at.y - half) } else { at };
        let mut t = self.text_object(role, start, &text, justify);
        // Kept leading or paragraph spacing moves the lines: put the middle of the first and last baselines on `at`. An
        // empty line has no baseline: an empty first or last line leaves the label where the default leading puts it.
        if middle && kept_para(&self.g.label_styles, role).is_some() {
            let ys: Vec<f64> = t.baselines().map(|(a, _)| a.y).collect();
            let ends_set = text.split('\n').next().is_some_and(|l| !l.is_empty()) && text.split('\n').next_back().is_some_and(|l| !l.is_empty());
            let set = text.split('\n').filter(|l| !l.is_empty()).count();
            if let (Some(first), Some(last), true) = (ys.first(), ys.last(), ends_set && ys.len() == set) {
                t.xf = Affine::translate((0.0, half - (first + last) / 2.0)) * t.xf;
            }
        }
        self.label_node(role, t)
    }
    pub(super) fn group(&mut self, name: &str, children: Vec<Arc<Node>>) -> Arc<Node> {
        let mut g = Node::group(self.d.alloc_id(), children);
        g.name = Some(name.into());
        Arc::new(g)
    }
    pub(super) fn axes(&mut self, children: Vec<Arc<Node>>) -> Arc<Node> {
        let mut axes = self.group("Axes", children);
        Arc::make_mut(&mut axes).extras_mut().graph_axes = true;
        axes
    }
    /// A series' line joining its data points (Connect Data Points): a 1 pt stroke in the series colour, or with Draw
    /// Filled Lines a band as wide as the graph's Line Width ([`GraphSpec::filled_line_width`]) filled with it and outlined
    /// in black.
    pub(super) fn data_line(&mut self, g: &GraphSpec, s: usize, pd: PathData, filled: bool) -> Arc<Node> {
        let mode = self.d.color_mode;
        let band = if filled {
            craft_pathops::outline_stroke(&pd, g.filled_line_width(), craft_pathops::Cap::Butt, craft_pathops::Join::Miter, 4.0)
        } else {
            PathData::default()
        };
        // A run the outline can't be made for (its points all in one place) stays a thin line.
        if !band.is_empty() {
            // The band takes the series' color, set as a fill, kept for the bands alone or, on a thin line, as a stroke with
            // paint; a thin black outline.
            let slot = g.series_paints.get(s);
            let fill = slot
                .and_then(|p| p.fill.clone().or_else(|| p.band_fill.clone()).or_else(|| p.stroke.clone().filter(|st| !st.is_none())))
                .unwrap_or_else(|| default_series_paint(s, mode));
            let n = self.path(band, fill, Paint::solid(default_black(mode)), vectorcraft_doc::FILLED_LINE_OUTLINE_WIDTH);
            self.bands.insert(n.id);
            return n;
        }
        let (fill, stroke, w) = series_marks(g, s, false, default_series_paint(s, mode), vectorcraft_doc::SERIES_LINE_WIDTH, mode);
        self.path(pd, fill, stroke, w)
    }
    /// A data point's marker filling `cell`: the series' marker design, else the default square in the series' paint.
    pub(super) fn marker(&mut self, design: Option<&Arc<Node>>, cell: Rect, (fill, stroke, w): (Paint, Paint, f64)) -> Arc<Node> {
        match design.and_then(|a| fit_design(self.d, a, cell)) {
            Some(n) => self.design_copy(n),
            None => self.path(shapes::rectangle(cell), fill, stroke, w),
        }
    }
    /// A legend swatch filling `cell`: the series' column design with its totals left out, else, and when the design
    /// draws nothing else, its [`Self::marker`].
    pub(super) fn swatch(&mut self, column: Option<&ColumnArt>, marker: Option<&Arc<Node>>, cell: Rect, paint: (Paint, Paint, f64)) -> Arc<Node> {
        let fitted = match column.and_then(|c| Some((c, c.legend.as_ref()?))) {
            Some((c, legend)) if self.columns.take(copy_cost(legend)) => c.fit(self.d, legend, cell),
            _ => None,
        };
        match fitted {
            Some(n) => self.design_copy(n),
            None => self.marker(marker, cell, paint),
        }
    }
    /// A copy of design art drawn in a series: a single path gets a group of its own, as painting a series paints the
    /// paths directly inside its group and the design keeps its own paint ([`copy_cost`]).
    fn design_copy(&mut self, n: Arc<Node>) -> Arc<Node> {
        let mut n = if matches!(n.kind, NodeKind::Path { .. }) { Arc::new(Node::group(self.d.alloc_id(), vec![n])) } else { n };
        Arc::make_mut(&mut n).extras_mut().graph_design_art = true;
        n
    }
    /// A series group. Empty series are omitted by the caller; the index is stored on the group
    /// so later paint edits find the series without counting siblings.
    pub(super) fn series(&mut self, name: &str, index: usize, children: Vec<Arc<Node>>) -> Arc<Node> {
        let mut g = Node::group(self.d.alloc_id(), children);
        g.name = Some(name.into());
        g.extras_mut().series_index = u32::try_from(index).ok();
        Arc::new(g)
    }
}

/// How many objects a copy of design art `art` adds to a graph ([`Gen::design_copy`]): those of the art, the art of its
/// opacity masks included, and the group a single path gets.
pub(super) fn copy_cost(art: &Node) -> usize {
    art.count_with_masks().saturating_add(usize::from(matches!(art.kind, NodeKind::Path { .. })))
}

/// Add Drop Shadow: how far the shadow sits down and right of its mark, and how dark it is.
const SHADOW_OFFSET: f64 = 2.0;

pub(super) const SHADOW_OPACITY: f32 = 0.35;

const FILLED_LINE_BUDGET: usize = 20_000;

/// Does graph `g`, with `series` series, draw Filled Lines (up to FILLED_LINE_BUDGET data points)?
pub(super) fn filled_lines_on(g: &GraphSpec, series: usize) -> bool {
    g.filled_lines && g.rows.len().saturating_mul(series) <= FILLED_LINE_BUDGET
}

/// Most marks a graph draws shadows for (each is a copy).
pub(super) const SHADOW_BUDGET: usize = 200_000;

/// Mark `n`'s shadow: a black copy moved down and right, its fill and stroke (whichever it has) black, the stroke with
/// the mark's weight, caps, joins, miter limit and dashes.
pub(super) fn shadow_of(d: &mut Document, n: &Node) -> Arc<Node> {
    let style = n.appearance.stroke().and_then(vectorcraft_doc::SeriesStrokeStyle::of);
    let mut c = n.clone();
    c.transform(Affine::translate((SHADOW_OFFSET, SHADOW_OFFSET)), false);
    let black = Paint::solid(default_black(d.color_mode));
    let fill = if c.appearance.fill_paint().is_none() { Paint::None } else { black.clone() };
    let stroke = if c.appearance.stroke_paint().is_none() { Paint::None } else { black };
    c.appearance = Appearance::basic(fill, stroke, c.appearance.stroke_width()).into();
    if let (Some(style), Some(st)) = (style, c.appearance.stroke_mut()) {
        style.apply(st);
    }
    Arc::new(d.reid(&c))
}

/// The bounds of legend label `s` of graph `g` set from the origin with paragraph attributes `para` and the document's
/// System Layout setting `system_layout`, as [`Gen::text`] sets it, without adding it to a document.
fn legend_label_bounds(g: &GraphSpec, s: &str, para: vectorcraft_doc::ParaStyle, system_layout: bool) -> Option<Rect> {
    // The bounds are the same in both color modes.
    let style = label_style(g, Role::Legend, ColorMode::default());
    let mut t = TextObject::point(Point::ZERO, &s.replace('|', "\n"), style);
    t.para = para;
    t.para.justify = Justify::Left;
    t.system_layout = system_layout;
    refresh_bounds(&mut t);
    Node::new(NodeId(0), NodeKind::Text(Box::new(t))).geometric_bounds()
}

/// How far legend label `s` of graph `g` reaches right of where it starts (its widest line and any indent), after the
/// legend moves it right by [`label_shift`], without adding it to a document.
pub(super) fn label_width(g: &GraphSpec, s: &str, system_layout: bool) -> f64 {
    legend_label_bounds(g, s, label_para(&g.label_styles, Role::Legend), system_layout)
        .map_or(0.0, |b| (b.x1 + label_shift(g, s, system_layout).0).max(0.0))
}

/// The bounds of legend label `s` of graph `g` set with its kept paragraph attributes and with the defaults, when it has
/// kept ones.
fn kept_and_default_bounds(g: &GraphSpec, s: &str, system_layout: bool) -> Option<(Rect, Rect)> {
    g.label_styles.legend_para.as_ref()?;
    Some((
        legend_label_bounds(g, s, label_para(&g.label_styles, Role::Legend), system_layout)?,
        legend_label_bounds(g, s, vectorcraft_doc::ParaStyle::default(), system_layout)?,
    ))
}

/// How much further left and further up legend label `s` of graph `g` reaches with its kept paragraph attributes than
/// with the defaults (a negative indent or negative spacing), so the legend moves it right and down by that much and it
/// stays clear of its swatch and of the entries before it.
pub(super) fn label_shift(g: &GraphSpec, s: &str, system_layout: bool) -> (f64, f64) {
    kept_and_default_bounds(g, s, system_layout)
        .map_or((0.0, 0.0), |(kept, default)| ((default.x0 - kept.x0).max(0.0), (default.y0 - kept.y0).max(0.0)))
}

/// How much further down legend label `s` of graph `g` reaches with its kept paragraph attributes than with the defaults
/// (more leading, or space before or after), after the legend moves it down by [`label_shift`], so the legend makes room
/// for it.
pub(super) fn label_extra_height(g: &GraphSpec, s: &str, system_layout: bool) -> f64 {
    kept_and_default_bounds(g, s, system_layout).map_or(0.0, |(kept, default)| (kept.y1 + (default.y0 - kept.y0).max(0.0) - default.y1).max(0.0))
}

/// A label with nothing to show (empty, or only `|` line breaks).
pub(super) fn blank_label(s: &str) -> bool {
    s.chars().all(|c| c == '|')
}

/// Text node `t` with characters in color mode `mode`'s white whose fill knocks out: a white that overprints does not show
/// in print.
pub(super) fn whiten_text(t: &Arc<Node>, mode: ColorMode) -> Arc<Node> {
    let mut n = (**t).clone();
    if let NodeKind::Text(text) = &mut n.kind {
        for run in &mut text.runs {
            run.style.fill = Paint::solid(default_white(mode));
            run.style.overprint_fill = false;
        }
    }
    Arc::new(n)
}

/// The stretches of two or more points between blank cells, which a line connects.
pub(super) fn runs(pts: &[Option<Point>]) -> Vec<Vec<Point>> {
    pts.split(Option::is_none).map(|r| r.iter().flatten().copied().collect::<Vec<_>>()).filter(|r| r.len() > 1).collect()
}

pub(super) fn polyline(pts: &[Point], closed: bool) -> PathData {
    let mut bp = BezPath::new();
    for (i, p) in pts.iter().enumerate() {
        if i == 0 {
            bp.move_to(*p);
        } else {
            bp.line_to(*p);
        }
    }
    if closed {
        bp.close_path();
    }
    PathData::from_bezpath(&bp)
}
