//! The paint styles a graph's customizations give its series (version 7 specification, appendix A.3), and the paint the
//! graph keeps from them.
//!
//! The drawn art of a customized series shows its paint, and the graph keeps that. Where the art shows a series as the
//! graph draws it by default ([`default_look`]), the graph keeps the paint of the customizations of the whole series
//! or of its marks, and draws the series with it the next time. An unfilled line series with no drawn fill takes its
//! fill from the marks' style or, when absent, from the whole-series style. Unstroked marks without a drawn connecting
//! line can keep a default-width connecting line style alongside their drawn fill. A series drawn with filled lines whose
//! art shows its bands without marks, or marks without bands, keeps the paint of the part the art doesn't show.

use std::collections::HashSet;
use std::ops::Range;
use std::rc::Rc;

use vectorcraft_color::Color;
use vectorcraft_doc::{ColorMode, GraphKind, GraphSpec, SERIES_LINE_WIDTH, SeriesPaint, SeriesStrokeStyle, StrokeLayer, default_series_color};

use super::super::ops::{FilePatterns, dashes, line_cap, line_join, miter_limit};
use super::super::types::line_width;
use super::super::{Dash, LineCap, LineJoin, Named, Paint, V, obj, paint};
use super::{NEAR_DEFAULT, Parts, flag};
use crate::ai_graph::{MAX_SWATCH_NAME, default_look, default_series_fill, draws_design, draws_lines, keep_band_fill};

/// Most operands of a color operator: the CMYK and RGB values of a color, its name, its tint and its type. Those of a
/// pattern are fewer: its name, nine numbers and its matrix.
const MAX_COLOR_OPERANDS: usize = 12;

/// Numbers of a pattern's matrix.
const MATRIX_NUMBERS: usize = 6;

/// Longest name of a color or pattern as the file encodes it, in bytes. Each series may get a copy of the name. The longest one
/// that a graph's records have ([`MAX_SWATCH_NAME`]) fits in any encoding.
const MAX_ENCODED_NAME: usize = 4 * MAX_SWATCH_NAME;

/// What the file's color operators paint with.
pub(super) struct FileInks<'a> {
    pub(super) names: &'a mut obj::Names,
    /// Gets the named colors used.
    pub(super) spots: &'a mut Vec<Named>,
    pub(super) patterns: FilePatterns<'a>,
    /// Gets the names of the patterns used, as the file gives them.
    pub(super) painted_patterns: &'a mut HashSet<String>,
    /// Whether a pattern requested by a kept style could not be painted.
    pub(super) pattern_unread: bool,
}

/// A color operator, or one that paints with a pattern, and its operands, whose name is read when a graph keeps the paint.
#[derive(Debug, PartialEq)]
struct ColorOp {
    op: &'static str,
    vals: Vec<V>,
}

impl ColorOp {
    /// Keeps an unreadable pattern with empty operands so the reader can warn if the graph uses the style.
    fn read(op: &'static str, vals: &[V]) -> Option<Rc<Self>> {
        let pattern = Self::is_pattern(op);
        let number = |v: &V| matches!(v, V::Num(n) if n.is_finite());
        let sound = |v: &V| match v {
            V::Str(s) => s.len() <= MAX_ENCODED_NAME,
            V::Name(n) => n.len() <= MAX_ENCODED_NAME,
            V::Arr(a) => pattern && a.len() == MATRIX_NUMBERS && a.iter().all(number),
            v => number(v),
        };
        if vals.len() <= MAX_COLOR_OPERANDS
            && vals.iter().all(sound)
            && (!pattern || matches!(vals, [V::Str(_), controls @ .., V::Arr(_)] if controls.iter().all(number)))
        {
            Some(Rc::new(ColorOp { op, vals: vals.to_vec() }))
        } else {
            pattern.then(|| Rc::new(ColorOp { op, vals: vec![] }))
        }
    }

    /// Whether `op` paints with a pattern.
    fn is_pattern(op: &str) -> bool {
        matches!(op, "p" | "P")
    }

    /// The paint, a color or a pattern the file defines, and the named color it uses.
    fn paint_with(&self, inks: &mut FileInks) -> Option<(Paint, Option<Named>)> {
        if !Self::is_pattern(self.op) {
            return paint::color_op_in(self.op, &self.vals, inks.names);
        }
        let Some((name, paint)) = inks.patterns.paint(&self.vals, inks.names) else {
            inks.pattern_unread = true;
            return None;
        };
        inks.painted_patterns.insert(name);
        Some((paint, None))
    }

    /// The paint ([`Self::paint_with`]), whose named color [`FileInks::spots`] gets.
    fn paint(&self, inks: &mut FileInks) -> Option<Paint> {
        let (paint, named) = self.paint_with(inks)?;
        inks.spots.extend(named);
        Some(paint)
    }
}

/// The paint style set so far in a graph's customizations. Each setting stays until another one is given. A width or a
/// color of `--`, which the file leaves out, is none, and so is a pattern the file doesn't define.
#[derive(Clone, Debug, Default, PartialEq)]
pub(super) struct PaintStyle {
    /// Whether a valid `Gf` specifies if the part is filled and stroked.
    given: bool,
    fills: bool,
    strokes: bool,
    fill: Option<Rc<ColorOp>>,
    stroke: Option<Rc<ColorOp>>,
    fill_overprint: bool,
    stroke_overprint: bool,
    width: Option<f64>,
    cap: LineCap,
    join: LineJoin,
    miter_limit: Option<f64>,
    dash: Option<Dash>,
}

impl PaintStyle {
    /// Take operator `w` with its operands `vals` when it is one of a paint style.
    pub(super) fn set(&mut self, w: &str, vals: &[V]) {
        const FILLS: [&str; 8] = ["g", "k", "x", "Xa", "Xx", "Xk", "Xs", "p"];
        const STROKES: [&str; 8] = ["G", "K", "X", "XA", "XX", "XK", "XS", "P"];
        let on = |v: Option<&V>| v.and_then(V::num) == Some(1.0);
        match w {
            "Gf" => {
                if let [fill, stroke, _, _, _] = vals
                    && let (Some(fill), Some(stroke)) = (flag(fill), flag(stroke))
                {
                    (self.given, self.fills, self.strokes) = (true, fill, stroke);
                }
            }
            "O" => self.fill_overprint = on(vals.last()),
            "R" => self.stroke_overprint = on(vals.last()),
            "w" => self.width = vals.last().and_then(V::num).filter(|v| v.is_finite() && *v >= 0.0),
            "J" => self.cap = line_cap(vals),
            "j" => self.join = line_join(vals),
            "M" => self.miter_limit = miter_limit(vals),
            "d" => self.dash = dashes(vals),
            _ => {
                if let Some(op) = FILLS.into_iter().find(|op| *op == w) {
                    self.fill = ColorOp::read(op, vals);
                } else if let Some(op) = STROKES.into_iter().find(|op| *op == w) {
                    self.stroke = ColorOp::read(op, vals);
                }
            }
        }
    }

    /// Give `slot` this fill, or none when the part has none.
    fn keep_fill(&self, slot: &mut SeriesPaint, inks: &mut FileInks) {
        if !self.fills {
            (slot.fill, slot.fill_overprint) = (Some(Paint::None), false);
            return;
        }
        slot.fill_overprint = self.fill_overprint;
        if let Some(paint) = self.fill.as_ref().and_then(|op| op.paint(inks)) {
            slot.fill = Some(paint);
        }
    }

    /// The fill of this style and the named color it uses: [`Paint::None`] when the part has none, and `None` when the style
    /// gives no paint for it.
    fn fill_with(&self, inks: &mut FileInks) -> Option<(Paint, Option<Named>)> {
        if self.fills { self.fill.as_ref()?.paint_with(inks) } else { Some((Paint::None, None)) }
    }

    /// Give `slot` this stroke, using its drawn paint or a connecting line's default color when the style supplies no color.
    fn keep_stroke(&self, slot: &mut SeriesPaint, kind: GraphKind, default_color: Option<Color>, inks: &mut FileInks) {
        if !self.strokes {
            (slot.stroke, slot.stroke_width, slot.stroke_style, slot.stroke_overprint) = (Some(Paint::None), None, None, false);
            return;
        }
        let paint = self.stroke.as_ref().and_then(|op| op.paint(inks)).or_else(|| slot.stroke.as_ref().filter(|p| !p.is_none()).cloned());
        let uses_default = paint.is_none() && slot.stroke.is_none();
        let paint = if uses_default { default_color.map(Paint::solid) } else { paint };
        let Some(paint) = paint else { return };
        let mark_width = kind.default_mark_stroke_width();
        let default_width = if mark_width > 0.0 { mark_width } else { SERIES_LINE_WIDTH };
        let mut line = StrokeLayer::new(paint, self.width.map_or(default_width, line_width));
        (line.cap, line.join, line.dash) = (self.cap, self.join, self.dash.clone());
        line.miter_limit = self.miter_limit.unwrap_or(line.miter_limit);
        let style = SeriesStrokeStyle::of(&line);
        if uses_default && line.width == SERIES_LINE_WIDTH && style.is_none() && !self.stroke_overprint {
            return;
        }
        slot.stroke_style = style;
        (slot.stroke, slot.stroke_width, slot.stroke_overprint) = (Some(line.paint), Some(line.width), self.stroke_overprint);
    }
}

/// The paint styles set for one series: for all of it with its legend, and after that for its marks and its legend's.
#[derive(Clone, Debug, Default)]
struct Painted {
    whole: Option<Rc<PaintStyle>>,
    marks: Option<Rc<PaintStyle>>,
}

/// How a graph draws one of its series.
#[derive(Clone, Copy, Debug)]
struct Drawing {
    series: usize,
    kind: GraphKind,
    /// As lines or scattered points.
    lines: bool,
    /// As lines drawn as filled shapes.
    bands: bool,
    /// The graph connects the points of its lines.
    connected: bool,
    /// The parts of the series that the art shows.
    parts: Parts,
    /// In a CMYK document's file: how near a default color its CMYK equivalent is read.
    cmyk: Option<f32>,
}

impl Painted {
    /// Whether the series or its marks have a style.
    fn any(&self) -> bool {
        self.whole.is_some() || self.marks.is_some()
    }

    /// Give `slot`, the paint of the art of a series drawn as `of`, the paint of these styles ([`SeriesStyles::keep`]).
    fn keep(&self, of: Drawing, slot: &mut SeriesPaint, inks: &mut FileInks) {
        let Self { whole, marks } = self;
        let Drawing { series, kind, lines, bands, connected, parts, cmyk } = of;
        let default = slot.band_fill.is_none() && default_look(series, slot, (kind, bands), cmyk);
        if bands && !default {
            self.keep_undrawn(of, slot, inks);
            self.unset_thin_line_width(parts, slot);
            return;
        }
        let fill = match (lines, bands, default) {
            (true, false, true) => marks.as_ref().or(whole.as_ref()),
            (false, _, true) => whole.as_ref(),
            (true, false, false) if slot.fill.is_none() => marks.as_ref().or(whole.as_ref()),
            _ => None,
        };
        if let Some(style) = fill {
            style.keep_fill(slot, inks);
        }
        let bare_marks = marks.as_ref().is_some_and(|style| !style.strokes);
        let missing_line = lines && !bands && !parts.line;
        let default_line = whole
            .as_ref()
            .filter(|style| missing_line && bare_marks && style.strokes && style.width.map_or(SERIES_LINE_WIDTH, line_width) == SERIES_LINE_WIDTH);
        if !default && (default_line.is_none() || slot.stroke.is_some()) {
            return;
        }
        let stroke = match (lines, bands, connected) {
            // A thin line shows the stroke that the series has.
            (true, true, _) => marks.as_ref().filter(|style| style.strokes && !parts.thin_line),
            (true, false, false) => default_line.or(marks.as_ref().filter(|style| style.strokes || whole.is_some())).or(whole.as_ref()),
            _ => whole.as_ref(),
        };
        if let Some(style) = stroke {
            let mode = if cmyk.is_some() { ColorMode::Cmyk } else { ColorMode::Rgb };
            let default_color = (lines && !bands).then(|| default_series_color(series, mode));
            style.keep_stroke(slot, kind, default_color, inks);
            // The connecting line uses its default width, and the marks use theirs.
            if lines && !bands && bare_marks && slot.stroke_width == Some(SERIES_LINE_WIDTH) {
                slot.stroke_width = None;
            }
        }
        if bands {
            self.keep_outline_overprint(parts.thin_line, slot);
            self.keep_band_fill(of, slot, inks);
        }
    }

    /// [`Self::keep`] for a series drawn with a graph design, whose copies don't show the paint the series is drawn in
    /// without the design. The paint shown beside them stays: that of a connecting line, a band or a flat column. Bands
    /// show no paint of the marks alone. A fill, or the stroke of a series that isn't drawn as lines, that is the
    /// graph's default is as if the graph kept none, except the fill of bands beside a stroke.
    fn keep_under_design(&self, of: Drawing, slot: &mut SeriesPaint, inks: &mut FileInks) {
        if !self.any() {
            return;
        }
        let Drawing { series, kind, lines, bands, cmyk, .. } = of;
        self.keep(of, slot, inks);
        // Bands without a fill of their own take the color of the stroke.
        let covers_stroke = bands && slot.stroke.as_ref().is_some_and(|paint| !paint.is_none());
        let covers = slot.fill_overprint || covers_stroke;
        if !covers && slot.fill.as_ref().is_some_and(|paint| default_series_fill(series, paint, cmyk)) {
            slot.fill = None;
        }
        let unfilled = SeriesPaint { fill: None, fill_overprint: false, ..slot.clone() };
        if !lines && default_look(series, &unfilled, (kind, bands), cmyk) {
            (slot.stroke, slot.stroke_width, slot.stroke_style, slot.stroke_overprint) = (None, None, None, false);
        }
    }

    /// Keep the whole-series fill when there is no marks' style, or the shared fill when the bands and marks agree.
    /// The bands can also have a fill of their own beside marks in the series' default color. The marks' style alone gives
    /// its fill to a series whose art shows no band. Bands the art shows in the default color keep it as their fill beside
    /// a stroke, when these styles give them no other.
    fn keep_band_fill(&self, of: Drawing, slot: &mut SeriesPaint, inks: &mut FileInks) {
        self.keep_recorded_band_fill(of, slot, inks);
        if of.parts.band && Self::stroke_over_bands(slot).is_some_and(|stroke| !self.bands_take(stroke, inks)) {
            Self::keep_default_band_fill(of, slot);
        }
    }

    /// The paint of the stroke that colors the bands of `slot`: one with paint, in a slot that keeps no fill for them.
    fn stroke_over_bands(slot: &SeriesPaint) -> Option<&Paint> {
        slot.stroke.as_ref().filter(|paint| !paint.is_none() && slot.fill.is_none() && slot.band_fill.is_none())
    }

    /// Keep the default color as the fill of `slot` when a stroke would color its bands ([`Self::stroke_over_bands`]).
    fn keep_default_band_fill(of: Drawing, slot: &mut SeriesPaint) {
        if Self::stroke_over_bands(slot).is_some() {
            let mode = if of.cmyk.is_some() { ColorMode::Cmyk } else { ColorMode::Rgb };
            slot.fill = Some(Paint::solid(default_series_color(of.series, mode)));
        }
    }

    /// Whether the whole-series style fills bands with `stroke`, the paint of the series' stroke.
    fn bands_take(&self, stroke: &Paint, inks: &mut FileInks) -> bool {
        self.whole.as_deref().is_some_and(|whole| whole.fill_with(inks).is_some_and(|(band, _)| band == *stroke))
    }

    /// [`Self::keep_band_fill`] as these styles give it.
    fn keep_recorded_band_fill(&self, of: Drawing, slot: &mut SeriesPaint, inks: &mut FileInks) {
        let Drawing { series, parts, cmyk, .. } = of;
        let (whole, marks) = match (self.whole.as_deref(), self.marks.as_deref()) {
            (Some(whole), Some(marks)) => (whole, marks),
            (Some(whole), None) => return whole.keep_fill(slot, inks),
            (None, Some(marks)) if !parts.band => return marks.keep_fill(slot, inks),
            (None, _) => return,
        };
        if whole.fills && marks.fills && whole.fill_overprint != marks.fill_overprint {
            return;
        }
        if !marks.fills {
            if !whole.fills {
                marks.keep_fill(slot, inks);
            }
            return;
        }
        let ((band, band_named), (mark, mark_named)) = match (whole.fill_with(inks), marks.fill_with(inks)) {
            (Some(band), Some(mark)) => (band, mark),
            (None, None) => {
                slot.fill_overprint = marks.fill_overprint;
                return;
            }
            _ => return,
        };
        if band == mark {
            slot.fill = Some(mark);
            slot.fill_overprint = marks.fill_overprint;
            inks.spots.extend(mark_named);
        } else if default_series_fill(series, &mark, cmyk.map(|_| 0.0)) {
            (slot.fill, slot.fill_overprint) = (None, marks.fill_overprint);
            inks.spots.extend(band_named);
            keep_band_fill(slot, (band, false), !marks.strokes && !parts.thin_line);
        }
    }

    /// Give the outline of the bands of `slot` the overprint of the whole-series style: the series' own, or one apart from
    /// it when the marks or a thin line (`thin_line`) have a stroke with another. An overprint that the art shows on the
    /// outline alone stays.
    fn keep_outline_overprint(&self, thin_line: bool, slot: &mut SeriesPaint) {
        if slot.band_overprint.is_some() {
            return;
        }
        let Some(on) = self.whole.as_deref().filter(|style| style.strokes).map(|style| style.stroke_overprint) else { return };
        let stroked = slot.stroke.as_ref().map_or(thin_line, |paint| !paint.is_none() && (thin_line || slot.stroke_width.is_some()));
        if stroked {
            slot.band_overprint = (on != slot.stroke_overprint).then_some(on);
        } else {
            slot.stroke_overprint = on;
        }
    }

    /// [`Self::keep`] for a series with bands whose art shows paint of its own on its bands alone or on its marks alone: the
    /// part it doesn't show takes its paint from these styles, where the graph can keep it beside the paint that shows. A
    /// thin line shows the stroke of the series, also in its default paint, so the marks then give it no other.
    fn keep_undrawn(&self, of: Drawing, slot: &mut SeriesPaint, inks: &mut FileInks) {
        let Drawing { series, kind, parts, cmyk, .. } = of;
        let is_default = |paint: &Paint| default_series_fill(series, paint, cmyk);
        match (parts.band, parts.mark, self.marks.as_deref(), self.whole.as_deref()) {
            (true, false, Some(marks), _) => {
                let outline = slot.band_overprint.unwrap_or(slot.stroke_overprint);
                if marks.strokes && slot.stroke.is_none() && !parts.thin_line {
                    marks.keep_stroke(slot, kind, None, inks);
                    slot.band_overprint = (slot.stroke_overprint != outline).then_some(outline);
                }
                // Bands shown in the default color of a CMYK document's file leave the slot without a fill. A recorded
                // color that shows as the default one is the one they have.
                if Self::stroke_over_bands(slot).is_some() {
                    let whole = self.whole.as_deref().filter(|whole| whole.fills);
                    slot.fill = whole.and_then(|whole| whole.fill_with(inks)).map(|(band, _)| band).filter(is_default);
                }
                Self::keep_default_band_fill(of, slot);
                if marks.fills
                    && (marks.fill_overprint == slot.fill_overprint || slot.fill.as_ref().is_some_and(Paint::is_none))
                    && slot.fill.as_ref().is_some_and(|band| !is_default(band))
                    && marks.fill_with(inks).is_some_and(|(mark, _)| is_default(&mark))
                    && let Some(band) = slot.fill.take()
                {
                    let unit_box = std::mem::take(&mut slot.fill_unit_box);
                    slot.fill_overprint = marks.fill_overprint;
                    keep_band_fill(slot, (band, unit_box), !marks.strokes && !parts.thin_line);
                }
            }
            (false, true, _, Some(whole)) => {
                self.keep_outline_overprint(parts.thin_line, slot);
                if (!whole.fills || whole.fill_overprint == slot.fill_overprint)
                    && slot.fill.as_ref().is_none_or(is_default)
                    && let Some((band, named)) = whole.fill_with(inks)
                    && !is_default(&band)
                {
                    slot.fill = None;
                    inks.spots.extend(named);
                    keep_band_fill(slot, (band, false), !parts.thin_line);
                }
            }
            (false, false, _, Some(_)) if parts.thin_line => {
                self.keep_outline_overprint(parts.thin_line, slot);
                self.keep_recorded_band_fill(of, slot, inks);
            }
            _ => {}
        }
    }

    /// Leave out the default weight of a thin line that the art of a series with bands shows without marks, when the
    /// marks' style has no stroke: marks take a stroke only from a series that keeps a weight.
    fn unset_thin_line_width(&self, parts: Parts, slot: &mut SeriesPaint) {
        let bare_marks = self.marks.as_ref().is_some_and(|style| !style.strokes);
        if parts.thin_line && !parts.mark && bare_marks && slot.stroke_width == Some(SERIES_LINE_WIDTH) {
            slot.stroke_width = None;
        }
    }
}

/// The paint styles the customizations set for each series.
#[derive(Debug, Default)]
pub(super) struct SeriesStyles(Vec<Painted>);

impl SeriesStyles {
    /// Set `style` for the series `picked` of a graph of `count` series, or for their marks alone (`marks`).
    /// One without a `Gf` before it sets nothing.
    pub(super) fn set(&mut self, count: usize, picked: Range<usize>, marks: bool, style: &PaintStyle) {
        if !style.given {
            return;
        }
        self.0.resize_with(count, Painted::default);
        let style = Rc::new(style.clone());
        for painted in self.0.get_mut(picked).into_iter().flatten() {
            if marks {
                painted.marks = Some(style.clone());
            } else {
                *painted = Painted { whole: Some(style.clone()), marks: None };
            }
        }
    }

    /// Give `spec` the paint of these styles for each series whose art, which `spec` has the paint of, shows it as the
    /// graph draws it by default. The fill of a series drawn as lines comes from its marks' style when it also fits
    /// any bands, or from the whole-series style when the marks have no style of their own. The same fill selection
    /// applies to unfilled lines with no drawn fill, even when they have a custom drawn stroke.
    /// With filled lines the stroke comes from the marks, and the band outline supplies its own overprint. The bands keep a
    /// fill of their own when the marks use the default fill, as the stroke color when the marks have no stroke. Art that
    /// shows paint of its own on the bands alone or on the marks alone leaves the other part to these styles
    /// ([`Painted::keep_undrawn`]).
    /// With unfilled lines, the whole-series stroke applies when points are connected or the marks have no style
    /// of their own. If the art shows no connecting line and the marks' style turns off their stroke, the whole-series
    /// stroke at the default line width applies even if the marks have a custom drawn fill, provided they have no drawn stroke.
    /// Without a whole-series style, unstroked marks leave the connecting line at its default paint.
    /// A series drawn with a graph design keeps the paint it is drawn in without the design
    /// ([`Painted::keep_under_design`]). `cmyk`: the file says it is a CMYK document's. `inks`: what the styles paint with.
    /// `parts`: what the art shows of each series.
    pub(super) fn keep(&self, spec: &mut GraphSpec, parts: &[Parts], cmyk: bool, inks: &mut FileInks) {
        for (s, painted) in self.0.iter().enumerate() {
            let kind = spec.series_kind(s);
            let lines = draws_lines(kind);
            let (bands, connected) = (lines && spec.filled_lines, spec.connect_points);
            let parts = parts.get(s).copied().unwrap_or_default();
            let of = Drawing { series: s, kind, lines, bands, connected, parts, cmyk: cmyk.then_some(NEAR_DEFAULT) };
            let design = draws_design(spec, s);
            let Some(slot) = spec.series_paints.get_mut(s) else { continue };
            if design {
                painted.keep_under_design(of, slot, inks);
            } else {
                painted.keep(of, slot, inks);
            }
        }
    }

    /// Whether the graph can keep the styles of series `s` under a design. A series drawn without lines uses one style.
    pub(super) fn styles(&self, s: usize, lines: bool) -> bool {
        self.0.get(s).is_some_and(|p| p.any() && (lines || p.marks.is_none() || p.marks == p.whole))
    }
}
