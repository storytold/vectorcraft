//! What a graph keeps for a series from the paths its group is drawn with, which the writers and the reader work out
//! alike: a graph is written with its records only where the reader keeps the paint its series are drawn in.

use vectorcraft_color::Paint;
use vectorcraft_doc::{AppearanceItem, GraphSpec, Node, NodeKind, SERIES_LINE_WIDTH, SeriesPaint};

use super::{
    EDGE, Line, band_outline, columns_per_series, default_series_fill, default_strokes, drawn_items, drawn_line_style, draws, draws_lines, flat,
    one_stroke, square,
};

/// How a series is drawn.
#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct SeriesForm {
    /// As lines or scattered points.
    pub line: bool,
    /// As lines drawn as filled shapes.
    pub bands: Option<BandForm>,
    /// With a graph design.
    pub design: bool,
}

/// How a graph with filled lines draws the lines of one series.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct BandForm {
    /// How wide the bands are, in points.
    pub width: f64,
    /// How many bands there are: one for each run of points between blank cells that aren't all in one place.
    pub count: usize,
    /// Whether VectorCraft draws a run as a thin line without a band: two or more points that are all in one place, or
    /// any run of a graph with too many points for bands ([`GraphSpec::draws_filled_lines`]), which `count` still counts
    /// for the art of other files.
    pub thin_line: bool,
}

impl BandForm {
    /// The form of the bands of series `s` of graph `g`, whose table has the cells `cells` ([`GraphSpec::cells`]). `None`
    /// when `g` doesn't fill the lines of the series.
    pub(crate) fn of(g: &GraphSpec, cells: &[Vec<Option<f64>>], s: usize) -> Option<Self> {
        (g.filled_lines && draws_lines(g.series_kind(s))).then_some(())?;
        let mut form = Self { width: g.filled_line_width(), count: 0, thin_line: false };
        if !g.connect_points {
            return Some(form);
        }
        let step = columns_per_series(g.kind);
        let points: Vec<Option<[f64; 2]>> = cells
            .iter()
            .map(|row| {
                let cell = |c: usize| row.get(s * step + c).copied().flatten();
                // The points of a line graph are side by side.
                Some([cell(0)?, if step == 2 { cell(1)? } else { 0.0 }])
            })
            .collect();
        let thin = !g.draws_filled_lines();
        for run in points.split(Option::is_none).filter(|run| run.len() > 1) {
            let band = step == 1 || run.windows(2).any(|pair| matches!(pair, [a, b] if a != b));
            form.count += usize::from(band);
            form.thin_line |= thin || !band;
        }
        Some(form)
    }
}

/// The paths of one series, its bands apart from its marks and lines.
#[derive(Debug)]
pub(crate) struct SeriesMarks<'a> {
    form: SeriesForm,
    /// In the editing data of a CMYK document: how near a default color its CMYK equivalent is read.
    cmyk: Option<f32>,
    bands: Vec<&'a Node>,
    others: Vec<&'a Node>,
    band_fills: Vec<Paint>,
    fills: Vec<Paint>,
    /// The strokes of the paths without a fill in a series drawn as lines, bands and hollow marks aside.
    lines: Vec<Option<Line>>,
    /// The strokes of the other paths, bands aside.
    marks: Vec<Option<Line>>,
    /// A closed path without a fill in a series drawn as lines is a [`square`] mark, not a line.
    hollow: bool,
}

/// The stroke of a series' lines and marks.
#[derive(Debug, PartialEq)]
pub(crate) enum SeriesStroke {
    /// The one the graph draws for a series that keeps none ([`default_strokes`]).
    Default,
    /// This one on all of them.
    All(Line),
    /// This one on the lines, at the weight they have when the series keeps none, and none on the marks.
    LinesAlone(Line),
    /// None on any of them.
    Unstroked,
}

/// The paint the paths of a series are drawn in, as the graph keeps it.
#[derive(Debug, PartialEq)]
pub(crate) struct DrawnPaint {
    pub fill: Option<Paint>,
    /// The fill of the bands, when it isn't `fill`.
    pub band_fill: Option<Paint>,
    pub stroke: SeriesStroke,
}

/// What of a series overprints.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Overprints {
    pub fill: bool,
    pub stroke: bool,
    /// The outline of the bands, when it isn't as `stroke`.
    pub band: Option<bool>,
}

impl<'a> SeriesMarks<'a> {
    pub(crate) fn new(form: SeriesForm, cmyk: Option<f32>) -> Self {
        Self { form, cmyk, bands: vec![], others: vec![], band_fills: vec![], fills: vec![], lines: vec![], marks: vec![], hollow: false }
    }

    /// Add path `p` of the series, painted with `fill` and `outline`. With filled lines a path outlined as
    /// [`band_outline`] says is a band when it is filled, or closed and no [`square`]. A closed [`square`] without a fill is
    /// one too when it is as wide as the bands, among as many as the graph draws ([`BandForm`]) and before any mark, as the
    /// graph draws the marks of a series over its bands. `None` when the graph wouldn't draw the path so again: a band with
    /// another outline or line style ([`drawn_line_style`]), an open path without a fill in a series that isn't drawn as
    /// lines, and with a graph design any mark but a [`flat`] column. With filled lines a closed path without a fill is a
    /// line only when it is [`flat`], as one through points that are all in one place is.
    pub(crate) fn add(&mut self, p: &'a Node, fill: Option<Paint>, outline: Option<Line>) -> Option<()> {
        let SeriesForm { line, bands: form, design } = self.form;
        let bands = form.is_some();
        let closed = closed(p);
        let square = ((bands && fill.is_some()) || (line && closed && fill.is_none())) && square(p);
        let outlined = bands && band_outline(outline.as_ref(), self.cmyk.is_some());
        let square_band = |form: BandForm| {
            let as_wide = p.geometric_bounds().is_some_and(|b| (b.width() - form.width).abs() <= EDGE);
            self.marks.is_empty() && self.bands.len() < form.count && as_wide
        };
        if outlined && (fill.is_some() || (closed && (!square || form.is_some_and(square_band)))) {
            drawn_line_style(p).then_some(())?;
            self.bands.push(p);
            self.band_fills.push(fill.unwrap_or(Paint::None));
            return Some(());
        }
        let mark = fill.is_some() || !line;
        (line || fill.is_some() || closed).then_some(())?;
        let redrawn = match (mark, design) {
            (true, true) => !line && flat(p),
            (true, false) => !bands || square,
            (false, _) => !bands || !closed || square || flat(p),
        };
        redrawn.then_some(())?;
        // An open line through four corners and back to the first is a `square` too.
        let hollow = !mark && closed && square;
        let strokes = if mark || hollow { &mut self.marks } else { &mut self.lines };
        strokes.push(outline);
        self.hollow |= hollow;
        self.others.push(p);
        self.fills.extend(fill);
        Some(())
    }

    /// Whether the series has bands.
    pub(crate) fn has_bands(&self) -> bool {
        !self.bands.is_empty()
    }

    /// Whether the series has marks.
    pub(crate) fn has_marks(&self) -> bool {
        !self.marks.is_empty()
    }

    /// Whether the series has paths without a fill beside its bands and marks.
    pub(crate) fn has_lines(&self) -> bool {
        !self.lines.is_empty()
    }

    /// The stroke paint of those paths, when they all have one stroke.
    pub(crate) fn line_paint(&self) -> Option<Paint> {
        one_stroke(&self.lines, &[]).flatten().map(|(paint, ..)| paint)
    }

    /// The paint of series `series`, drawn as these paths. `None` when a graph can't draw them all alike again: they need
    /// one fill, or bands of one fill beside marks in the series' default color ([`Self::fills`]), and either the
    /// strokes of a series that keeps none ([`default_strokes`]), one stroke, or one on the lines alone
    /// ([`Self::line_beside_bare_marks`]). Either all marks and bands of a series have the fill or none has, and all paths
    /// of one that isn't drawn as lines are marks.
    pub(crate) fn paint(&self, series: usize) -> Option<DrawnPaint> {
        let line = self.form.line;
        let unfilled = self.hollow || !line;
        let filled = self.fills.len() == self.others.len() || (!self.hollow && line);
        (filled || (self.fills.is_empty() && self.band_fills.iter().all(Paint::is_none))).then_some(())?;
        let (fill, band_fill) = self.fills(series)?;
        let fill = if unfilled { fill.or(Some(Paint::None)) } else { fill };
        let styled = self.bands.iter().chain(&self.others).all(|p| drawn_line_style(p));
        // The graph strokes marks without a fill only in a stroke the series keeps.
        let default = line && styled && !self.hollow && default_strokes(series, &self.lines, &self.marks, self.cmyk);
        let stroke = if default {
            SeriesStroke::Default
        } else {
            match one_stroke(&self.lines, &self.marks) {
                Some(Some(stroke)) => SeriesStroke::All(stroke),
                Some(None) => SeriesStroke::Unstroked,
                None => SeriesStroke::LinesAlone(self.line_beside_bare_marks()?),
            }
        };
        Some(DrawnPaint { fill, band_fill, stroke })
    }

    /// The fill the series keeps, and the one it keeps for its bands when that is another: a series has a fill for its
    /// bands alone only while its marks have its default color, and a gradient on them isn't told from one on the marks.
    fn fills(&self, series: usize) -> Option<(Option<Paint>, Option<Paint>)> {
        let one = |fills: &[Paint]| fills.iter().all(|fill| fills.first() == Some(fill)).then(|| fills.first().cloned());
        match (one(&self.band_fills)?, one(&self.fills)?) {
            (Some(band), Some(mark)) if band != mark => {
                let kept = !matches!(band, Paint::Gradient(_)) && default_series_fill(series, &mark, self.cmyk);
                kept.then_some((None, Some(band)))
            }
            (band, mark) => Some((mark.or(band), None)),
        }
    }

    /// The stroke of the lines when they have one, as wide as the graph draws the lines of a series that keeps no
    /// weight, beside marks that have none: a graph draws the marks of such a series without a stroke.
    fn line_beside_bare_marks(&self) -> Option<Line> {
        let line = one_stroke(&self.lines, &[])??;
        let bare = !self.marks.is_empty() && self.marks.iter().all(Option::is_none);
        (bare && (line.1 - SERIES_LINE_WIDTH).abs() < 5e-5).then_some(line)
    }

    /// What of the series overprints. `None` when some of its fills do and others don't, or some of the outlines of its
    /// bands, or some of its other strokes. Bands without a stroke beside them give the series the overprint of theirs.
    pub(crate) fn overprints(&self) -> Option<Overprints> {
        let fill = series_overprint(self.bands.iter().chain(&self.others), true)?;
        let (band, stroke) = (series_overprint(self.bands.iter(), false)?, series_overprint(self.others.iter(), false)?);
        let stroked = self.others.iter().flat_map(|p| p.appearance.items.iter()).any(|item| !item.is_fill() && draws(item));
        Some(match (self.has_bands(), stroked) {
            (false, _) => Overprints { fill, stroke, band: None },
            (true, false) => Overprints { fill, stroke: band, band: None },
            (true, true) => Overprints { fill, stroke, band: (band != stroke).then_some(band) },
        })
    }
}

/// Whether the fills (`fill`) or strokes that draw `paths` overprint, `None` when some do and others don't.
fn series_overprint<'a>(paths: impl Iterator<Item = &'a &'a Node>, fill: bool) -> Option<bool> {
    let mut rows = paths.flat_map(|p| drawn_items(p)).filter(|item| item.is_fill() == fill).map(AppearanceItem::overprint);
    let first = rows.next().unwrap_or(false);
    rows.all(|on| on == first).then_some(first)
}

/// Whether every part of path `p` is closed.
fn closed(p: &Node) -> bool {
    matches!(&p.kind, NodeKind::Path { path, .. } if path.subpaths.iter().all(|sp| sp.anchors.is_empty() || sp.closed))
}

/// Give `slot`, which keeps no fill, the fill `band` for its bands. Bands in the color of the series' stroke follow it
/// and keep none. Those of a series whose marks have no stroke (`bare`) give the stroke their color, without a weight,
/// except a gradient, whose place on the box of a mark (`unit_box`) isn't a stroke's.
pub(crate) fn keep_band_fill(slot: &mut SeriesPaint, (band, unit_box): (Paint, bool), bare: bool) {
    if !band.is_none() && slot.stroke.as_ref() == Some(&band) {
        return;
    }
    let unstroked = slot.stroke.as_ref().is_none_or(Paint::is_none);
    if bare && unstroked && matches!(band, Paint::Solid { .. } | Paint::Pattern { .. }) {
        (slot.stroke, slot.stroke_width, slot.stroke_style, slot.stroke_unit_box) = (Some(band), None, None, false);
    } else {
        (slot.band_fill, slot.band_unit_box) = (Some(band), unit_box);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use craft_geom::{PathData, shapes};
    use kurbo::{BezPath, Point};
    use vectorcraft_color::Color;
    use vectorcraft_doc::{Appearance, ColorMode, FILLED_LINE_OUTLINE_WIDTH, FillLayer, GraphKind, NodeId, StrokeLayer, default_series_color};

    const LINES: SeriesForm = SeriesForm { line: true, bands: None, design: false };
    const FILLED: SeriesForm = SeriesForm { line: true, bands: Some(BandForm { width: 3.0, count: 3, thin_line: false }), design: false };

    /// The color of the paths other than the series' default.
    fn red() -> Paint {
        Paint::solid(Color::rgb(1.0, 0.0, 0.0))
    }

    /// The default color of the first series.
    fn default() -> Paint {
        Paint::solid(default_series_color(0, ColorMode::Rgb))
    }

    fn path(shape: PathData, fill: Option<Paint>, stroke: Option<(Paint, f64)>) -> Node {
        let fill = fill.map(|paint| AppearanceItem::Fill(FillLayer::new(paint)));
        let stroke = stroke.map(|(paint, width)| AppearanceItem::Stroke(StrokeLayer::new(paint, width)));
        let mut n = Node::path(NodeId(1), shape, Appearance::default());
        n.appearance = Appearance { items: fill.into_iter().chain(stroke).collect(), ..Appearance::default() }.into();
        n
    }

    /// A band filled with `fill`, in its thin black outline.
    fn band(fill: Option<Paint>) -> Node {
        path(shapes::rectangle(craft_geom::Rect::new(0.0, 0.0, 90.0, 3.0)), fill, Some((Paint::solid(Color::BLACK), FILLED_LINE_OUTLINE_WIDTH)))
    }

    /// A square mark.
    fn mark(fill: Option<Paint>, stroke: Option<(Paint, f64)>) -> Node {
        path(shapes::rectangle(craft_geom::Rect::new(0.0, 0.0, 6.0, 6.0)), fill, stroke)
    }

    /// The paths `nodes` of the first series, drawn as `form`.
    fn marks(form: SeriesForm, nodes: &[Node]) -> Option<SeriesMarks<'_>> {
        let mut marks = SeriesMarks::new(form, None);
        for n in nodes {
            let paint = |fill: bool| n.appearance.items.iter().find(|item| item.is_fill() == fill);
            let line = paint(false).and_then(|item| match item {
                AppearanceItem::Stroke(s) => Some((s.paint.clone(), s.width, None)),
                AppearanceItem::Fill(_) => None,
            });
            marks.add(n, paint(true).map(|item| item.paint().clone()), line)?;
        }
        Some(marks)
    }

    /// The paint of the first series, drawn as `form` with `nodes`.
    fn painted(form: SeriesForm, nodes: &[Node]) -> Option<DrawnPaint> {
        marks(form, nodes)?.paint(0)
    }

    /// Bands in a fill of their own beside marks in the default color are kept apart, with a fill or without one, and
    /// bands beside marks in another color are not.
    #[test]
    fn bands_have_a_fill_of_their_own_only_beside_marks_in_the_default_color() {
        let both = |band_fill: Option<Paint>, mark_fill: Paint| painted(FILLED, &[band(band_fill), mark(Some(mark_fill), None)]);
        let kept = |fill, band_fill| Some(DrawnPaint { fill, band_fill, stroke: SeriesStroke::Default });
        assert_eq!(both(Some(red()), default()), kept(None, Some(red())), "red bands");
        assert_eq!(both(None, default()), kept(None, Some(Paint::None)), "bands without a fill");
        assert_eq!(both(Some(red()), red()), kept(Some(red()), None), "red bands and marks");
        assert_eq!(both(Some(default()), red()), None, "red marks beside default bands");
        assert_eq!(both(None, red()), None, "red marks beside bands without a fill");
    }

    /// The paths of columns, areas and wedges can all be without a fill, but not some of them.
    #[test]
    fn a_series_of_columns_has_a_fill_on_every_path_or_on_none() {
        let line = || Some((red(), 2.0));
        let stroke = || SeriesStroke::All((red(), 2.0, None));
        let columns = |fills: [Option<Paint>; 2]| painted(SeriesForm::default(), &fills.map(|fill| mark(fill, line())));
        assert_eq!(columns([None, None]), Some(DrawnPaint { fill: Some(Paint::None), band_fill: None, stroke: stroke() }), "no fill");
        assert_eq!(columns([Some(red()), Some(red())]), Some(DrawnPaint { fill: Some(red()), band_fill: None, stroke: stroke() }), "one fill");
        assert_eq!(columns([Some(red()), None]), None, "a fill on one of two");
        let open = path(shapes::line(Point::ZERO, Point::new(0.0, 20.0)), None, line());
        assert_eq!(painted(SeriesForm::default(), &[open]), None, "an open path");
    }

    /// Lines in a stroke of their own beside marks without one are kept at the weight the graph gives them alone.
    #[test]
    fn a_line_beside_marks_without_a_stroke_is_kept_at_one_point() {
        let line = |width: f64| path(shapes::line(Point::ZERO, Point::new(50.0, 20.0)), None, Some((red(), width)));
        let stroke = |nodes: &[Node]| painted(LINES, nodes).map(|paint| paint.stroke);
        let bare = || mark(Some(default()), None);
        assert_eq!(stroke(&[line(1.0), bare()]), Some(SeriesStroke::LinesAlone((red(), 1.0, None))), "1 pt");
        assert_eq!(stroke(&[line(2.0), bare()]), None, "2 pt");
        let stroked = mark(Some(default()), Some((red(), 2.0)));
        assert_eq!(stroke(&[line(2.0), stroked.clone()]), Some(SeriesStroke::All((red(), 2.0, None))), "2 pt on both");
        assert_eq!(stroke(&[line(1.0), stroked]), None, "another weight on the marks");
    }

    /// A square mark without a fill isn't taken for a line: beside filled marks or bands the graph can't draw it again,
    /// and a series whose marks are all without a fill keeps none, with their stroke.
    #[test]
    fn square_marks_without_a_fill_are_no_lines() {
        let line = |color: Paint| path(shapes::line(Point::ZERO, Point::new(50.0, 20.0)), None, Some((color, 1.0)));
        let hollow = |color: Paint| mark(None, Some((color, 1.0)));
        let kept = |color: Paint| Some(DrawnPaint { fill: Some(Paint::None), band_fill: None, stroke: SeriesStroke::All((color, 1.0, None)) });
        for color in [red(), default()] {
            assert_eq!(painted(LINES, &[hollow(color.clone()), mark(Some(default()), None)]), None, "beside a filled mark: {color:?}");
            assert_eq!(painted(FILLED, &[band(Some(red())), hollow(color.clone())]), None, "beside a filled band: {color:?}");
            assert_eq!(painted(LINES, &[line(color.clone()), hollow(color.clone())]), kept(color.clone()), "beside a line: {color:?}");
            assert_eq!(painted(FILLED, &[band(None), hollow(color.clone())]), kept(color.clone()), "beside an unfilled band: {color:?}");
        }
    }

    /// A band without a fill that is as long as it is wide is a square, and still a band. A square of another size, one
    /// drawn after a mark, or one past the bands the graph draws is a mark.
    #[test]
    fn a_square_band_without_a_fill_is_a_band() {
        let outline = || Some((Paint::solid(Color::BLACK), FILLED_LINE_OUTLINE_WIDTH));
        let square = |side: f64| path(shapes::rectangle(craft_geom::Rect::new(0.0, 0.0, side, side)), None, outline());
        let bare = || mark(Some(default()), None);
        let kept = |fill: Option<Paint>, band_fill: Option<Paint>, stroke: SeriesStroke| Some(DrawnPaint { fill, band_fill, stroke });
        let beside_bands = || kept(None, Some(Paint::None), SeriesStroke::Default);
        assert_eq!(painted(FILLED, &[square(3.0), bare(), bare()]), beside_bands(), "one square band");
        assert_eq!(painted(FILLED, &[square(3.0), band(None), square(3.0), bare()]), beside_bands(), "bands of two shapes");
        let stroked = mark(Some(default()), Some((red(), 2.0)));
        let stroke = SeriesStroke::All((red(), 2.0, None));
        assert_eq!(painted(FILLED, &[square(3.0), stroked]), kept(None, Some(Paint::None), stroke), "beside a stroked mark");
        assert_eq!(painted(FILLED, &[square(6.0), bare()]), None, "a square of another size");
        assert_eq!(painted(FILLED, &[square(3.0), bare(), square(3.0)]), None, "a square after a mark");
        let nodes = [square(3.0), square(3.0)];
        let drawn = |count: usize, design: bool| {
            let form = SeriesForm { bands: Some(BandForm { width: 3.0, count, thin_line: false }), design, ..FILLED };
            let marks = marks(form, &nodes).expect("two squares");
            (marks.has_bands(), marks.has_marks())
        };
        assert_eq!([drawn(0, false), drawn(1, false), drawn(2, false)], [(false, true), (true, true), (true, false)], "bands and marks");
        assert_eq!(drawn(2, true), (true, false), "under a design");
    }

    /// Each run of points between blank cells is a band, but one whose points are all in one place, which is a thin line.
    /// A lone point and points that aren't connected have neither. A run of a graph with too many points for bands is a
    /// thin line.
    #[test]
    fn each_run_of_points_in_different_places_is_a_band() {
        let form = |kind: GraphKind, connect_points: bool, cells: &[[Option<f64>; 2]]| {
            let mut g = GraphSpec { kind, connect_points, filled_lines: true, line_width: Some(8.0), ..GraphSpec::default() };
            g.set_cells(cells.iter().map(|row| row.to_vec()).collect());
            BandForm::of(&g, &g.cells(), 0).map(|form| (form.width, form.count, form.thin_line))
        };
        let (five, six, blank) = ([Some(5.0); 2], [Some(6.0); 2], [None; 2]);
        assert_eq!(form(GraphKind::Line, true, &[five, five, blank, six, five, blank, five]), Some((8.0, 2, false)), "a line graph");
        assert_eq!(form(GraphKind::Scatter, true, &[five, five, blank, six, five, blank, five]), Some((8.0, 1, true)), "a scatter graph");
        assert_eq!(form(GraphKind::Line, false, &[five, six]), Some((8.0, 0, false)), "points not connected");
        assert_eq!(form(GraphKind::Column, true, &[five, six]), None, "columns");
        let most: Vec<_> = [five, six].into_iter().cycle().take(10_000).collect();
        let more: Vec<_> = [five, six].into_iter().cycle().take(10_001).collect();
        assert_eq!(form(GraphKind::Line, true, &most), Some((8.0, 1, false)), "two series of 10,000 points");
        assert_eq!(form(GraphKind::Line, true, &more), Some((8.0, 1, true)), "too many points for bands");
    }

    /// An open line through the corners of a square and back to the first is a line, not a hollow mark.
    #[test]
    fn a_line_that_traces_a_square_is_a_line() {
        let mut corners = BezPath::new();
        corners.move_to((0.0, 0.0));
        for p in [(90.0, 0.0), (90.0, 90.0), (0.0, 90.0), (0.0, 0.0)] {
            corners.line_to(p);
        }
        let stroke = |color: Paint| {
            let line = path(PathData::from_bezpath(&corners), None, Some((color, 1.0)));
            painted(LINES, &[line, mark(Some(default()), None)]).map(|paint| paint.stroke)
        };
        assert_eq!(stroke(default()), Some(SeriesStroke::Default), "the default stroke");
        assert_eq!(stroke(red()), Some(SeriesStroke::LinesAlone((red(), 1.0, None))), "a red stroke");
    }

    /// Marks without a fill or a stroke are kept so beside a line, which keeps its stroke.
    #[test]
    fn a_line_beside_marks_without_paint_keeps_its_stroke() {
        let line = |width: f64| path(shapes::line(Point::ZERO, Point::new(50.0, 20.0)), None, Some((red(), width)));
        let kept = DrawnPaint { fill: Some(Paint::None), band_fill: None, stroke: SeriesStroke::LinesAlone((red(), 1.0, None)) };
        assert_eq!(painted(LINES, &[line(1.0), mark(None, None)]), Some(kept), "1 pt");
        assert_eq!(painted(LINES, &[line(2.0), mark(None, None)]), None, "2 pt");
    }

    /// The graph outlines each band in the same thin black, so a band with another outline isn't drawn again, with a fill
    /// or without one. A line through points that are all in one place is no band.
    #[test]
    fn bands_with_another_outline_are_not_drawn_again() {
        let shape = |width: f64, height: f64| shapes::rectangle(craft_geom::Rect::new(0.0, 0.0, width, height));
        for fill in [None, Some(red())] {
            assert_eq!(painted(FILLED, &[path(shape(90.0, 3.0), fill.clone(), Some((red(), 2.0)))]), None, "{fill:?}");
        }
        let in_place = path(shape(0.0, 0.0), None, Some((default(), 1.0)));
        assert_eq!(painted(FILLED, &[in_place]).map(|paint| paint.stroke), Some(SeriesStroke::Default), "in one place");
    }

    /// The outline of the bands can overprint without the strokes of the marks, and gives the series its overprint when
    /// the marks have none.
    #[test]
    fn the_outline_of_bands_overprints_apart_from_the_marks() {
        let overprints = |band_on: bool, stroked: bool, mark_on: bool| {
            let mut nodes = [band(Some(red())), mark(Some(red()), stroked.then(|| (red(), 2.0)))];
            for (n, on) in nodes.iter_mut().zip([band_on, mark_on]) {
                let mut ap = (*n.appearance).clone();
                ap.items.iter_mut().filter(|item| !item.is_fill()).for_each(|item| *item.overprint_mut() = on);
                n.appearance = ap.into();
            }
            marks(FILLED, &nodes)?.overprints().map(|o| (o.stroke, o.band))
        };
        assert_eq!(overprints(true, true, true), Some((true, None)), "both");
        assert_eq!(overprints(true, true, false), Some((false, Some(true))), "the bands");
        assert_eq!(overprints(false, true, true), Some((true, Some(false))), "the marks");
        assert_eq!(overprints(true, false, false), Some((true, None)), "the bands beside marks without a stroke");
    }

    /// Bands in the color of the stroke follow it, those beside marks without a stroke give it their color, and others
    /// are kept apart.
    #[test]
    fn a_band_fill_is_kept_apart_from_the_stroke_only_where_it_differs() {
        let slot = |stroke: Option<Paint>, bare: bool, band: Paint| {
            let mut slot = SeriesPaint { stroke_width: stroke.as_ref().map(|_| 2.0), stroke, ..SeriesPaint::default() };
            keep_band_fill(&mut slot, (band, false), bare);
            (slot.stroke, slot.stroke_width, slot.band_fill)
        };
        assert_eq!(slot(Some(red()), false, red()), (Some(red()), Some(2.0), None), "the stroke's color");
        assert_eq!(slot(Some(red()), false, default()), (Some(red()), Some(2.0), Some(default())), "another color");
        assert_eq!(slot(None, true, red()), (Some(red()), None, None), "marks without a stroke");
        assert_eq!(slot(None, false, red()), (None, None, Some(red())), "a line in the default stroke");
        assert_eq!(slot(None, true, Paint::None), (None, None, Some(Paint::None)), "no fill");
    }
}
