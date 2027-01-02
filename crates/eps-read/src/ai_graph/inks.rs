//! The gradients and patterns a live graph's series are painted with. The specification has a paint style for a pattern
//! and none for a gradient (version 7, appendix A.3), so a gradient is in the drawn art alone: one that every mark of a
//! series has is the series' own ([`SeriesInks`]).

use std::collections::HashSet;

use craft_geom::{Affine, PathData, PathEl, Rect};
use vectorcraft_color::{GradientGeom, GradientKind, GradientPaint, Paint};
use vectorcraft_doc::stroke_geometry::stretched::HAIRLINE;
use vectorcraft_doc::{AppearanceItem, GraphicStyle, MAX_GRAPH_SERIES, Node, NodeId, NodeKind, SeriesPaint};

use super::{EDGE, drawn_items, draws};

/// How far apart the aspects of two radial gradients that are the same may be.
const SAME_ASPECT: f64 = 1e-3;

/// How far off one gradient on two marks may be placed, as a part of the longer side of the second mark's box: the
/// place on it is worked out from the numbers written for the first one.
const SAME_PLACE: f64 = 1e-4;

/// The ramp-relative limit on endpoint differences, as a fraction of the shorter ramp.
const SAME_RAMP_PLACE: f64 = 0.01;

/// The step between coordinates and lengths written with four decimal places.
const PRINTED_STEP: f64 = 0.0001;

/// The minimum supported ramp length in file coordinates.
const MIN_RAMP_LENGTH: f64 = PRINTED_STEP;

/// The minimum radius that keeps each axis of a radial matrix writable.
const MIN_RADIAL_RADIUS: f64 = 3.0 * PRINTED_STEP;

/// Four-decimal rounding changes the aspect by about two half steps divided by the major radius per mark.
/// Two marks give four half steps, so divide two printed steps by the reader's aspect tolerance.
const MIN_ELLIPSE_MAJOR_RADIUS: f64 = 2.0 * PRINTED_STEP / SAME_ASPECT;

/// The allowance in file units for rounding the box, ramp start, and ramp length on both marks. The box and start each
/// contribute up to a half step per coordinate, and the length adds a half step along the ramp.
const MIN_SAME_PLACE: f64 = 5.0 * PRINTED_STEP;

/// How far, in file units, rounding a file's numbers can move a focal point across the edge of its ellipse: the numbers of
/// the point and of the ellipse's matrix are each off by up to a half step.
const FOCAL_ROUNDING: f64 = 2.0 * PRINTED_STEP;

/// The aspects of a radial gradient that the reader keeps.
const ASPECTS: std::ops::RangeInclusive<f64> = 0.01..=100.0;

/// What the editing data writes of a graph as it is and the version 7 form doesn't.
#[derive(Debug, Default)]
pub struct EditingForm {
    /// The symbol instances in the graph that stay instances there, where the graph keeps a stroke for its axis lines.
    pub kept_instances: HashSet<NodeId>,
    /// Whether a gradient on a stroke is written as a gradient.
    pub gradient_strokes: bool,
    /// The paints of [`series_patterns`] eligible for a pattern definition in the file.
    pub patterns: Vec<Paint>,
}

/// Each pattern paint, once, that a series of graph `n` is drawn with: of the marks of a series, the first pattern on a
/// fill and the first one on a stroke, as the marks of a series written with records share their paint. A pattern the
/// graph keeps for a series and doesn't draw is none of them, as its definition would take room from the drawn art.
pub fn series_patterns(n: &Node) -> Vec<Paint> {
    let pattern = |paint: &&Paint| matches!(paint, Paint::Pattern { .. });
    let groups = n.children().into_iter().flatten().filter(|c| c.extras().series_index.is_some()).take(MAX_GRAPH_SERIES);
    let drawn = groups.flat_map(|c| {
        [true, false].into_iter().filter_map(move |fill| {
            let marks = c.children().into_iter().flatten().filter(|p| matches!(p.kind, NodeKind::Path { .. }));
            marks.flat_map(|p| drawn_items(p)).filter(|item| item.is_fill() == fill).map(AppearanceItem::paint).find(pattern)
        })
    });
    let mut found: Vec<Paint> = vec![];
    for paint in drawn {
        if !found.contains(paint) {
            found.push(paint.clone());
        }
    }
    found
}

/// A gradient that every mark of a series has, as the graph keeps it.
#[derive(Debug)]
struct Shared {
    paint: Paint,
    /// Whether it is placed relative to the unit box ([`vectorcraft_doc::SeriesPaint::fill_unit_box`]).
    unit_box: bool,
    /// Whether rounding the marks' numbers in a file can give a radial gradient's vector another direction.
    uncertain: bool,
}

/// The gradients the marks of one series share, on their fills and on their strokes.
#[derive(Debug)]
pub(crate) struct SeriesInks {
    fill: Option<Shared>,
    stroke: Option<Shared>,
    file_unit: f64,
}

impl SeriesInks {
    /// Those of the paths among `marks`. A file coordinate unit is `file_unit` document units.
    pub(crate) fn of<'a>(marks: impl Iterator<Item = &'a Node> + Clone, file_unit: f64) -> Self {
        Self { fill: series_gradient(marks.clone(), true, file_unit), stroke: series_gradient(marks, false, file_unit), file_unit }
    }

    /// Those that `marks` give once a file in `form` (`None`: the version 7 form) has rounded their numbers. `to_art`
    /// takes the document to the file's coordinates.
    fn read_back<'a>(marks: impl Iterator<Item = &'a Node>, to_art: Affine, form: Option<&EditingForm>, file_unit: f64) -> Self {
        let written: Vec<Node> = marks.filter_map(|p| as_printed(p, to_art, file_unit, form.is_none())).collect();
        Self::of(written.iter(), file_unit)
    }

    /// The fill `paint` of mark `p` as the series keeps it. A mark with no fill area can also take the shared gradient
    /// when its own fill is a solid color.
    pub(crate) fn fill(&self, p: &Node, paint: Paint) -> Paint {
        let Some(shared) = &self.fill else { return paint };
        let flat_color = matches!(paint, Paint::Solid { .. }) && p.geometric_bounds().is_some_and(no_area);
        if matches!(paint, Paint::Gradient(_)) || flat_color { shared.paint.clone() } else { paint }
    }

    /// The stroke `paint` of a mark as the series keeps it.
    pub(crate) fn stroke(&self, paint: Paint) -> Paint {
        match &self.stroke {
            Some(shared) if matches!(paint, Paint::Gradient(_)) => shared.paint.clone(),
            _ => paint,
        }
    }

    /// Whether the gradient the marks' fills share is kept relative to the unit box.
    pub(crate) fn fill_unit_box(&self) -> bool {
        self.fill.as_ref().is_some_and(|shared| shared.unit_box)
    }

    /// Whether the gradient the marks' strokes share is kept relative to the unit box.
    pub(crate) fn stroke_unit_box(&self) -> bool {
        self.stroke.as_ref().is_some_and(|shared| shared.unit_box)
    }

    /// Whether [`Self::anchoring_changes`] with these inks of `marks`, or, when one of them is so thin that the rounding of
    /// a file's numbers can leave it flat or change its proportions, with the ones the file gives ([`Self::read_back`],
    /// which takes `to_art` and `form`).
    pub(super) fn reopen_differently<'a>(
        &self,
        slot: &SeriesPaint,
        marks: impl Iterator<Item = &'a Node> + Clone,
        to_art: Affine,
        form: Option<&EditingForm>,
    ) -> bool {
        let thin = |on: Rect| !no_area(on) && on.width().min(on.height()) <= PRINTED_STEP * self.file_unit;
        self.anchoring_changes(slot)
            || (marks.clone().flat_map(gradients_on).any(|(.., on)| thin(on))
                && Self::read_back(marks, to_art, form, self.file_unit).anchoring_changes(slot))
    }

    /// Whether a shared gradient changes how its placement follows a redrawn mark when the graph reopens.
    fn anchoring_changes(&self, slot: &SeriesPaint) -> bool {
        let changes = |paint: Option<&Paint>, unit_box: bool, inferred: &Option<Shared>| {
            let Some(Paint::Gradient(g)) = paint else { return false };
            let Some(Shared { paint: Paint::Gradient(kept), unit_box: kept_unit_box, uncertain }) = inferred else { return false };
            if *uncertain {
                return true;
            }
            let on_page = g.geom.is_some() && !unit_box;
            let kept_on_page = kept.geom.is_some() && !*kept_unit_box;
            if on_page || kept_on_page {
                return on_page != kept_on_page;
            }
            // The marks draw a negative aspect ratio as its size, so the series is compared with that.
            let placed = |g: &GradientPaint| g.geom.map(|geom| geom.drawn_as(g.gradient.kind));
            if let (Some(a), Some(b)) = (placed(g), placed(kept)) {
                return !follow_alike(g.gradient.kind, &a, &b);
            }
            let resolve = |g: &GradientPaint, on| placed(g).map_or_else(|| g.resolve(on), |geom| from_unit_box(geom, on));
            !alike_on_boxes(g.gradient.kind, |on| resolve(g, on), |on| resolve(kept, on))
        };
        changes(slot.fill.as_ref(), slot.fill_unit_box, &self.fill) || changes(slot.stroke.as_ref(), slot.stroke_unit_box, &self.stroke)
    }

    /// Whether `marks`, whose inks these are, still share a gradient on their fills and on their strokes, where they do
    /// now, once a file in `form` (`None`: the version 7 form) has rounded their numbers. `to_art` takes the document to
    /// the file's coordinates.
    pub(super) fn shared_in_file<'a>(&self, marks: impl Iterator<Item = &'a Node>, to_art: Affine, form: Option<&EditingForm>) -> bool {
        if self.fill.is_none() && self.stroke.is_none() {
            return true;
        }
        let read = Self::read_back(marks, to_art, form, self.file_unit);
        (self.fill.is_none() || read.fill.is_some()) && (self.stroke.is_none() || read.stroke.is_some())
    }

    /// Whether `marks` painted with `fill` and `stroke`, which these gave, are read back with the same paint from a file
    /// in `form` (`None`: the version 7 form) that defines their patterns: a color, a pattern, or a gradient the marks
    /// share and the form holds ([`holds_gradient`], [`placed`]).
    pub(super) fn held<'a>(
        &self,
        marks: impl Iterator<Item = &'a Node> + Clone,
        fill: Option<&Paint>,
        stroke: Option<&Paint>,
        form: Option<&EditingForm>,
    ) -> bool {
        let holds = |paint: Option<&Paint>, shared: &Option<Shared>, stroke: bool| match paint {
            None | Some(Paint::None | Paint::Solid { .. } | Paint::Pattern { .. }) => true,
            Some(Paint::Gradient(g)) => shared.is_some() && holds_gradient(g, stroke, form),
        };
        holds(fill, &self.fill, false)
            && holds(stroke, &self.stroke, true)
            && (!matches!(fill, Some(Paint::Gradient(_)))
                || marks.clone().flat_map(gradients_on).any(|(fill, _, on)| {
                    // At least one gradient-filled box must be large enough for the reader to infer the placement.
                    fill && on.width().min(on.height()) >= PRINTED_STEP * self.file_unit
                }))
            && marks.flat_map(gradients_on).all(
                |(fill, g, on)| {
                    if no_area(on) { holds_gradient(g, !fill, form) } else { placed(g, on, form, self.file_unit) }
                },
            )
    }
}

/// Whether a file in `form` holds the ramp of gradient `g` as it is: a linear or radial one of stops the reader reads,
/// mixed directly, without dither and ending at its stops. The version 7 form has no opacity for a stop, and no gradient
/// on a stroke.
fn holds_gradient(g: &GradientPaint, stroke: bool, form: Option<&EditingForm>) -> bool {
    let ramp = &g.gradient;
    let plain = matches!(ramp.kind, GradientKind::Linear | GradientKind::Radial) && ramp.method.is_classic() && !ramp.is_spread() && !ramp.dither;
    plain
        && (1..=crate::import::MAX_GRADIENT_STOPS).contains(&ramp.stops.len())
        && match form {
            Some(form) => form.gradient_strokes || !stroke,
            None => !stroke && ramp.stops.iter().all(|s| s.opacity >= 1.0),
        }
}

/// Whether a file in `form` holds the place of gradient `g` on the box `on` of its mark. A radial gradient needs two
/// writable radii and a focal point inside its ellipse, which is a circle in the version 7 form.
fn placed(g: &GradientPaint, on: Rect, form: Option<&EditingForm>, file_unit: f64) -> bool {
    let geom = g.resolve(on);
    let length = geom.length();
    let has_length = length >= MIN_RAMP_LENGTH * file_unit;
    if !has_length {
        return false;
    }
    if g.gradient.kind != GradientKind::Radial {
        return true;
    }
    let across = length * geom.aspect;
    let has_radii = length.min(across) >= MIN_RADIAL_RADIUS * file_unit
        && (form.is_none() || geom.aspect == 1.0 || length.max(across) >= MIN_ELLIPSE_MAJOR_RADIUS * file_unit);
    let shape = if form.is_some() { ASPECTS.contains(&geom.aspect) } else { (geom.aspect - 1.0).abs() <= 1e-6 };
    has_radii && shape && focal_inside(&geom)
}

/// Whether the radial placement has no focal point or has one within its ellipse.
fn focal_inside(geom: &GradientGeom) -> bool {
    focal_reach_and_margin(geom, 0.0).is_none_or(|(reach, _)| reach <= 1.0)
}

/// The focal reach in the unit ellipse and how much a document-space error can change it along that direction.
fn focal_reach_and_margin(geom: &GradientGeom, error: f64) -> Option<(f64, f64)> {
    let focal = geom.focal?;
    let Some(frame) = geom.unit_frame() else { return Some((f64::INFINITY, 0.0)) };
    let q = (frame.inverse() * focal).to_vec2();
    let reach = q.hypot();
    let length = geom.length();
    let across = length * geom.aspect;
    let margin = if error != 0.0 && reach > 0.0 && reach.is_finite() && length > 0.0 && across > 0.0 {
        error * (q.x / reach / length).hypot(q.y / reach / across)
    } else {
        0.0
    };
    Some((reach, margin))
}

/// Moves the shared focal point inside on marks whose own focal points are inside within rounding error.
/// Returns `None` if the point stays, as it does where a mark has its own focal point clearly outside: the moved one
/// would take that mark's highlight inside too.
fn with_focal_inside(
    kept: GradientGeom,
    drawn: &[(&GradientPaint, GradientGeom, Rect)],
    file_unit: f64,
    place: impl Fn(GradientGeom, Rect) -> GradientGeom,
) -> Option<GradientGeom> {
    let focal = kept.focal?;
    let error = FOCAL_ROUNDING * file_unit;
    let mut outside = false;
    let mut most = 1.0_f64;
    for (_, own, on) in drawn {
        if focal_reach_and_margin(own, error).is_some_and(|(reach, margin)| reach > 1.0 + margin) {
            return None;
        }
        let (reach, margin) = focal_reach_and_margin(&place(kept, *on), error)?;
        if margin >= 1.0 {
            return None;
        }
        outside |= reach > 1.0;
        most = most.max(reach / (1.0 - margin));
    }
    (outside && most.is_finite()).then(|| GradientGeom { focal: Some(kept.start + (focal - kept.start) / most), ..kept })
}

fn no_area(on: Rect) -> bool {
    on.width() == 0.0 || on.height() == 0.0
}

/// The gradients that paint mark `p`, a path: whether each is a fill's, and the box it fills there, the path's for a fill
/// and the one its stroke paints for a stroke.
fn gradients_on(p: &Node) -> impl Iterator<Item = (bool, &GradientPaint, Rect)> {
    let mut bounds = None;
    drawn_items(p).filter_map(move |item| {
        let Paint::Gradient(g) = item.paint() else { return None };
        if !matches!(p.kind, NodeKind::Path { .. }) {
            return None;
        }
        let bounds = (*bounds.get_or_insert_with(|| p.geometric_bounds()))?;
        let on = match item {
            AppearanceItem::Fill(_) => bounds,
            AppearanceItem::Stroke(s) => s.paint_bounds(bounds),
        };
        Some((item.is_fill(), &**g, on))
    })
}

/// Mark `p`, a path, with the numbers a file gives back for its points, its stroke widths and the places of its
/// gradients: they are written with four decimals in the coordinates `to_art` takes the document to, a unit of which is
/// `file_unit` document units. `by_angle`: as in [`printed_place`]. `None` for a mark without bounds.
fn as_printed(p: &Node, to_art: Affine, file_unit: f64, by_angle: bool) -> Option<Node> {
    let path = p.path_data()?;
    let bounds = p.geometric_bounds()?;
    let round = |q: kurbo::Point| kurbo::Point::new(crate::ps::written(q.x), crate::ps::written(q.y));
    let mut look = (*p.appearance).clone();
    for item in &mut look.items {
        let on = match &*item {
            AppearanceItem::Fill(_) => bounds,
            AppearanceItem::Stroke(s) => s.paint_bounds(bounds),
        };
        if let Paint::Gradient(g) = item.paint_mut() {
            g.geom = Some(printed_place(g.gradient.kind, &g.resolve(on), to_art, by_angle));
        }
        if let AppearanceItem::Stroke(s) = item
            && s.width > 0.0
        {
            // A width written as 0 is read as a hairline.
            let width = crate::ps::written(s.width / file_unit);
            s.width = file_unit * if width > 0.0 { width } else { HAIRLINE };
        }
    }
    let mut outline = path.to_bezpath();
    outline.apply_affine(to_art);
    let outline: kurbo::BezPath = outline
        .iter()
        .map(|el| match el {
            PathEl::MoveTo(a) => PathEl::MoveTo(round(a)),
            PathEl::LineTo(a) => PathEl::LineTo(round(a)),
            PathEl::QuadTo(a, b) => PathEl::QuadTo(round(a), round(b)),
            PathEl::CurveTo(a, b, c) => PathEl::CurveTo(round(a), round(b), round(c)),
            PathEl::ClosePath => PathEl::ClosePath,
        })
        .collect();
    Some(Node::path(p.id, PathData::from_bezpath(&(to_art.inverse() * outline)), look))
}

/// The place `geom` of a gradient of `kind` as a file gives it back, with numbers written with four decimals in the
/// coordinates `to_art` takes the document to. The editing data has a matrix with the start, the vector and the one across
/// it, and the version 7 form (`by_angle`) the start, the angle and the length of a circle or a ramp. Both have the way
/// from the start to the focal point.
fn printed_place(kind: GradientKind, geom: &GradientGeom, to_art: Affine, by_angle: bool) -> GradientGeom {
    let written = crate::ps::written;
    let (to_doc, radial) = (to_art.inverse(), kind == GradientKind::Radial);
    let (u, aspect) = (geom.end - geom.start, if radial { geom.aspect } else { 1.0 });
    let frame = to_art * Affine::new([u.x, u.y, -u.y * aspect, u.x * aspect, geom.start.x, geom.start.y]);
    let [a, b, c, d, x, y] = frame.as_coeffs().map(written);
    let numbers = if by_angle {
        let [a, b, ..] = frame.as_coeffs();
        let u = kurbo::Vec2::new(a, b);
        let u = kurbo::Vec2::from_angle(written(u.atan2().to_degrees()).to_radians()) * written(u.hypot());
        Affine::new([u.x, u.y, -u.y, u.x, x, y])
    } else {
        Affine::new([a, b, c, d, x, y])
    };
    let [a, b, c, d, x, y] = (to_doc * numbers).as_coeffs();
    let (start, along, across) = (kurbo::Point::new(x, y), kurbo::Vec2::new(a, b), kurbo::Vec2::new(c, d));
    if !radial {
        // The reader runs a ramp square to its bands.
        let square = kurbo::Vec2::new(-across.y, across.x).normalize();
        return GradientGeom { start, end: start + square * along.dot(square), aspect: 1.0, focal: None };
    }
    let (major, minor) = crate::import::principal_axes(along, across);
    let focal = geom.focal.and_then(|f| {
        let way = to_art * f - to_art * geom.start;
        let way = kurbo::Vec2::new(written(way.x), written(way.y));
        (way.hypot() > 1e-9).then(|| to_doc * (to_art * start + way))
    });
    GradientGeom { start, end: start + major, aspect: (minor.hypot() / major.hypot()).clamp(0.01, 100.0), focal }
}

/// Whether the ellipse of radial placement `g` is a circle, whose axes don't show.
fn circle(g: &GradientGeom) -> bool {
    (g.aspect - 1.0).abs() <= SAME_ASPECT
}

/// The ellipse of radial placement `g` with its vector along the axis across it.
fn on_other_axis(g: GradientGeom) -> GradientGeom {
    let u = g.end - g.start;
    GradientGeom { end: g.start + kurbo::Vec2::new(-u.y, u.x) * g.aspect, aspect: g.aspect.recip(), ..g }
}

/// Placement `g` of a gradient of `kind` as a file gives it back: the ellipse of a radial one has its vector along its
/// longer axis.
fn as_read(kind: GradientKind, g: GradientGeom) -> GradientGeom {
    if kind == GradientKind::Radial && g.aspect > 1.0 { on_other_axis(g) } else { g }
}

/// Placement `geom`, kept relative to the unit box, on box `on`.
fn from_unit_box(mut geom: GradientGeom, on: Rect) -> GradientGeom {
    geom.rebase(GraphicStyle::UNIT_BOX, on);
    geom
}

/// Whether two placements of a gradient of `kind`, each given for a box, are the same on the unit box and on boxes twice as
/// wide and twice as high.
fn alike_on_boxes(kind: GradientKind, a: impl Fn(Rect) -> GradientGeom, b: impl Fn(Rect) -> GradientGeom) -> bool {
    [GraphicStyle::UNIT_BOX, Rect::new(0.0, 0.0, 2.0, 1.0), Rect::new(0.0, 0.0, 1.0, 2.0)].into_iter().all(|on| {
        // Scale the unit-box rounding allowance with the test box.
        let within = MIN_SAME_PLACE * on.width().max(on.height());
        near(kind, &as_read(kind, a(on)), &as_read(kind, b(on)), within)
    })
}

/// Whether placements `a` and `b` of a gradient of `kind`, both relative to the unit box, follow the boxes of marks alike.
fn follow_alike(kind: GradientKind, a: &GradientGeom, b: &GradientGeom) -> bool {
    // The radius follows a much longer box by a part of the vector that hardly shows on the boxes compared.
    if kind == GradientKind::Radial {
        let (u, v) = (a.end - a.start, b.end - b.start);
        if (u.x.abs() - v.x.abs()).abs().max((u.y.abs() - v.y.abs()).abs()) > MIN_SAME_PLACE {
            return false;
        }
    }
    alike_on_boxes(kind, |on| from_unit_box(*a, on), |on| from_unit_box(*b, on))
}

/// How the place on one mark's box is taken to the others.
#[derive(Clone, Copy, PartialEq)]
enum Reuse {
    /// Fitted to each box, or in one place on the page.
    Same,
    /// In one place relative to each box, for a vector whose direction is `uncertain` ([`Shared::uncertain`]) or not.
    OnBoxes { uncertain: bool },
    /// In one place relative to each box, with a circle's radii alike within the allowance for the rounding of a file's
    /// numbers.
    OnBoxesExactly,
}

/// The placements that draw a gradient of `kind` on box `on` as `geom` ([`as_read`]) does, and that can follow the box of
/// each mark in `drawn` differently, in the order they are tried. The radius of a radial one follows a box along its
/// vector. The vector of an ellipse is on one of its axes, which rounding turns the more the closer the ellipse is to a
/// circle, so the axes are also taken in the direction that gives the radius on another mark ([`vector_direction`]). A
/// circle's vector can point anywhere: it is taken to the right or down when that gives the radii of all marks exactly,
/// else in the direction that gives the radius on another mark.
fn box_placements(
    kind: GradientKind,
    geom: GradientGeom,
    on: Rect,
    drawn: &[(&GradientPaint, GradientGeom, Rect)],
    file_unit: f64,
) -> Vec<(GradientGeom, Reuse)> {
    let on_boxes = |uncertain| Reuse::OnBoxes { uncertain };
    if kind != GradientKind::Radial {
        return vec![(geom, on_boxes(false))];
    }
    let radius = geom.length();
    let direction = vector_direction(radius, on, drawn, file_unit);
    // The two axes of a circle differ by the rounding of the numbers written for them.
    let radii_apart = (1.0 - geom.aspect).abs() * radius;
    if radii_apart > 2.0 * PRINTED_STEP * file_unit {
        let axes = [geom, on_other_axis(geom)];
        // How far, in radians, rounding a matrix whose numbers are each off by half a step turns the axes.
        let turn = PRINTED_STEP * file_unit / radii_apart;
        let mut placements: Vec<_> = axes.into_iter().map(|g| (g, on_boxes(turn > SAME_RAMP_PLACE))).collect();
        if let Some((d, change)) = direction {
            let turned = turned_axes(axes, d).into_iter().map(|g| (g, on_boxes(change > SAME_RAMP_PLACE)));
            // The more exact of the two directions is tried first.
            let first = if change < turn { 0 } else { placements.len() };
            placements.splice(first..first, turned);
        }
        return placements;
    }
    let (right, down) = ((1.0, 0.0), (0.0, 1.0));
    let mut directions = vec![(right, Reuse::OnBoxesExactly), (down, Reuse::OnBoxesExactly)];
    directions.extend(direction.map(|(d, change)| (d, on_boxes(change > SAME_RAMP_PLACE))));
    directions.extend([(right, on_boxes(true)), (down, on_boxes(true))]);
    let along = |d| GradientGeom { end: geom.start + kurbo::Vec2::from(d) * radius, aspect: 1.0, ..geom };
    directions.into_iter().map(|(d, reuse)| (along(d), reuse)).collect()
}

/// The two placements of one ellipse in `axes`, whose vectors are on its longer and its shorter axis, each with its vector
/// turned to the direction (x, y) or its mirror image, whichever is closer to it. The one that turns less comes first.
fn turned_axes(axes: [GradientGeom; 2], (x, y): (f64, f64)) -> [GradientGeom; 2] {
    let turned = |g: GradientGeom| {
        let u = g.end - g.start;
        let d = kurbo::Vec2::new(x.copysign(u.x), y.copysign(u.y));
        (d.dot(u) / u.hypot(), GradientGeom { end: g.start + d * u.hypot(), ..g })
    };
    let [(on_longer, longer), (on_shorter, shorter)] = axes.map(turned);
    if on_shorter > on_longer { [shorter, longer] } else { [longer, shorter] }
}

/// The direction (x, y), neither negative, of the vector of a radial gradient whose ellipse has the longer radius `radius`
/// on box `on` and, on each other box of `drawn`, the one that the vector gives it there. It is worked out from the mark
/// that rounded numbers give it best for: a radius `long` times as long on a box `wide` times as wide and `high` times as
/// high gives `long² = high² + x² (wide² - high²)`. It comes with how far the rounding of a file's numbers can change x or
/// y. `None` when every box has the proportions of `on`.
fn vector_direction(radius: f64, on: Rect, drawn: &[(&GradientPaint, GradientGeom, Rect)], file_unit: f64) -> Option<((f64, f64), f64)> {
    let (exact, x2) = drawn
        .iter()
        .filter_map(|(_, own, b)| {
            let (wide, high, long) = (b.width() / on.width(), b.height() / on.height(), own.length() / radius);
            let differs = wide * wide - high * high;
            // The larger, the less an error in the two radii changes the direction.
            let exact = differs.abs() / (long * (1.0 + long));
            (exact > 0.0 && exact.is_finite()).then_some((exact, ((long * long - high * high) / differs).clamp(0.0, 1.0)))
        })
        .max_by(|(a, _), (b, _)| a.total_cmp(b))?;
    let error = 2.0 * MIN_SAME_PLACE * file_unit / (radius * exact);
    let change = |part: f64| (part + error).sqrt() - part.sqrt();
    Some(((x2.sqrt(), (1.0 - x2).sqrt()), change(x2).max(change(1.0 - x2))))
}

/// The one gradient that the fills (`fill`) or the strokes of the paths among `marks` painted with gradients have, as the
/// graph draws it again on each mark. It is fitted to each mark's box, else in the same place relative to each box, else
/// in the same place on the page. The focal point of a radial one is inside the ellipse on the marks where all of them
/// have theirs inside and the allowances permit it. The placements are compared as a file gives them back ([`as_read`]), so that
/// the marks of a graph and those read from its file share the same one. Paint boxes without area count for ramp matching
/// only.
/// `None` when no placement can be found or the ramps differ.
fn series_gradient<'a>(marks: impl Iterator<Item = &'a Node>, fill: bool, file_unit: f64) -> Option<Shared> {
    let painted = marks.flat_map(gradients_on).filter(|(is_fill, ..)| *is_fill == fill);
    let gradients: Vec<_> = painted.map(|(_, g, on)| (g, on)).collect();
    let long = |b: &Rect| b.width().max(b.height());
    let short = |b: &Rect| b.width().min(b.height());
    let drawn: Vec<_> =
        gradients.iter().copied().filter(|(_, on)| short(on) > 0.0).map(|(g, on)| (g, as_read(g.gradient.kind, g.resolve(on)), on)).collect();
    // The place on the largest box is the most exact.
    let (g, geom, on) = *drawn.iter().max_by(|(.., a), (.., b)| short(a).total_cmp(&short(b)).then(long(a).total_cmp(&long(b))))?;
    let kind = g.gradient.kind;
    let same = |o: &GradientPaint| o.gradient == g.gradient && o.swatch == g.swatch && o.freeform == g.freeform && o.contour == g.contour;
    gradients.iter().all(|(o, _)| same(o)).then_some(())?;
    // With `rounded`, whether the marks can be at the place once their numbers are rounded. The place on another box can
    // be the most exact one then, so two marks can differ by twice the allowance.
    let all_at = |place: &dyn Fn(&Rect) -> GradientGeom, reuse: Reuse, rounded: bool| {
        drawn.iter().all(|(_, own, b)| {
            let placed = place(b);
            // Reusing the reference placement scales its rounding error along each side of the box with that side.
            let floor = |scale: f64| MIN_SAME_PLACE * file_unit * scale.max(1.0);
            let ramp = own.length().min(placed.length()) * SAME_RAMP_PLACE;
            let allowance = |scale: f64| {
                let within = EDGE.max(long(b) * SAME_PLACE).min(ramp).max(floor(scale));
                if rounded { 2.0 * within + floor(scale) } else { within }
            };
            let on_boxes = reuse != Reuse::Same;
            let (wide, high) = if on_boxes { (b.width() / on.width(), b.height() / on.height()) } else { (1.0, 1.0) };
            let point = (allowance(wide), allowance(high));
            let end = if kind != GradientKind::Radial {
                point
            } else if circle(&placed) {
                // A circle's radius scales it as the radius itself, however the direction of its vector was found.
                let scale = if on_boxes { placed.length() / geom.length() } else { 1.0 };
                let radius = match (reuse, rounded) {
                    (Reuse::OnBoxesExactly, false) => floor(scale),
                    (Reuse::OnBoxesExactly, true) => 2.0 * floor(scale),
                    _ => allowance(scale),
                };
                (radius, radius)
            } else if placed.aspect > 1.0 {
                // The longer axis is worked out from the shorter one, a quarter turn from it.
                (allowance(high.max(1.0) * placed.aspect), allowance(wide.max(1.0) * placed.aspect))
            } else {
                point
            };
            near_within(kind, own, &as_read(kind, placed), point, end)
        })
    };
    let shared = |geom: Option<GradientGeom>, angle: f64, unit_box: bool, uncertain: bool| {
        let paint = Paint::Gradient(Box::new(GradientPaint { geom, angle, ..g.clone() }));
        Some(Shared { paint, unit_box, uncertain })
    };
    // The direction of a circle doesn't show, and a file doesn't keep it.
    let turned = if kind == GradientKind::Radial { 0.0 } else { geom.angle_deg() };
    // An angle read from a file's rounded numbers is taken to a hundredth of a degree when that fits too.
    let rounded = (turned * 100.0).round() / 100.0;
    for angle in [rounded, turned] {
        if all_at(&|b| GradientGeom::fit(kind, *b, angle), Reuse::Same, false) {
            return shared(None, angle, false, false);
        }
    }
    // The placements that don't fit these marks and can fit them once their numbers are rounded.
    let mut near_misses: Vec<GradientGeom> = vec![];
    for (mut unit, reuse) in box_placements(kind, geom, on, &drawn, file_unit) {
        unit.rebase(on, GraphicStyle::UNIT_BOX);
        let on_box = |b: &Rect| from_unit_box(unit, *b);
        if all_at(&on_box, reuse, false) {
            let uncertain = reuse == Reuse::OnBoxes { uncertain: true } || near_misses.iter().any(|m| !follow_alike(kind, m, &unit));
            // The move adds up to an allowance to the difference that the marks had.
            let inside =
                with_focal_inside(unit, &drawn, file_unit, from_unit_box).filter(|moved| all_at(&|b| from_unit_box(*moved, *b), reuse, true));
            return shared(Some(inside.unwrap_or(unit)), g.angle, true, uncertain);
        }
        if all_at(&on_box, reuse, true) {
            near_misses.push(unit);
        }
    }
    if !all_at(&|_| geom, Reuse::Same, false) {
        return None;
    }
    let inside = with_focal_inside(geom, &drawn, file_unit, |place, _| place).filter(|moved| all_at(&|_| *moved, Reuse::Same, true));
    shared(Some(inside.unwrap_or(geom)), g.angle, false, false)
}

/// Give the gradients that draw `mark`, a path of a series whose paint is `slot`, the place that the graph gives them when
/// it draws the mark again. The marks read from a file have the file's rounded numbers, and `slot` a place worked out from
/// them. A mark whose focal point that place would move out of the ellipse keeps its own gradient.
pub(crate) fn place_as_kept(mark: &mut Node, slot: &SeriesPaint) {
    let Some(bounds) = mark.geometric_bounds() else { return };
    for item in mark.appearance.items.iter_mut().filter(|item| draws(item)) {
        let (kept, unit_box, on) = match &*item {
            AppearanceItem::Fill(_) => (&slot.fill, slot.fill_unit_box, bounds),
            AppearanceItem::Stroke(s) => (&slot.stroke, slot.stroke_unit_box, s.paint_bounds(bounds)),
        };
        let Some(Paint::Gradient(kept)) = kept else { continue };
        if let Paint::Gradient(g) = item.paint_mut()
            && g.gradient == kept.gradient
        {
            let mut placed = kept.clone();
            if unit_box {
                placed.rebase(GraphicStyle::UNIT_BOX, on);
            }
            if g.gradient.kind != GradientKind::Radial || focal_inside(&placed.resolve(on)) || !focal_inside(&g.resolve(on)) {
                *g = placed;
            }
        }
    }
}

/// Whether `a` and `b` place a gradient of `kind` alike, with a point tolerance of `within`. Linear ramps must point in
/// the same direction. Radial ellipses can point either way along their axis, whose direction counts the less the closer
/// they are to circles, and circles compare by radius.
fn near(kind: GradientKind, a: &GradientGeom, b: &GradientGeom, within: f64) -> bool {
    near_within(kind, a, b, (within, within), (within, within))
}

/// [`near`] with tolerances of their own across and down: `point` for the start, focal point, and radius across an
/// ellipse's vector, and `end` for the end or a circle's radius.
fn near_within(kind: GradientKind, a: &GradientGeom, b: &GradientGeom, point: (f64, f64), end: (f64, f64)) -> bool {
    let at = |p: kurbo::Point, q: kurbo::Point, (x, y): (f64, f64)| ((p.x - q.x) / x).hypot((p.y - q.y) / y) <= 1.0;
    if kind == GradientKind::Linear {
        return at(a.start, b.start, point) && at(a.end, b.end, end) && (a.end - a.start).dot(b.end - b.start) > 0.0;
    }
    // Two circles, or ellipses that differ from one by no more than the tolerance, are alike whatever way they point.
    let radii = [a.length(), a.length() * a.aspect, b.length(), b.length() * b.aspect];
    let [a_along, a_across, b_along, b_across] = radii;
    let (least, most) = radii.iter().fold((f64::INFINITY, 0.0_f64), |(least, most), r| (least.min(*r), most.max(*r)));
    let within = end.0.min(end.1);
    let circles = kind == GradientKind::Radial && most - least <= within;
    // Turning an ellipse moves its edge by no more than the turn times the difference of its radii.
    let same_ellipse = || {
        let turn = (a.end - a.start).cross(b.end - b.start).abs() / (a_along * b_along);
        (a_along - b_along).abs() <= within && (a_across - b_across).abs() <= within && turn * (b_along - b_across).abs() <= within
    };
    let ends = circles || {
        let same_end = at(a.end, b.end, end) || (kind == GradientKind::Radial && (at(a.end, b.start - (b.end - b.start), end) || same_ellipse()));
        // The radius across the vector follows a box, and scales its rounding, as the vector does, so either of the two
        // tolerances can apply to it whatever way the ellipse lies.
        let same_across = kind != GradientKind::Radial || (a_across - b_across).abs() <= point.0.max(point.1);
        same_end && same_across && (a.aspect - b.aspect).abs() <= SAME_ASPECT
    };
    at(a.start, b.start, point) && ends && at(a.focal.unwrap_or(a.start), b.focal.unwrap_or(b.start), point)
}

#[cfg(test)]
mod tests {
    use craft_geom::shapes;
    use kurbo::Point;
    use vectorcraft_color::{Color, Gradient, GradientStop};
    use vectorcraft_doc::{Appearance, Document, FillLayer};

    use super::*;

    fn gradient(kind: GradientKind) -> GradientPaint {
        GradientPaint::new(Gradient::new(kind, vec![GradientStop::new(0.0, Color::WHITE), GradientStop::new(1.0, Color::BLACK)]))
    }

    /// Three columns of heights 50, 40 and 20, each with the fill and the stroke, 2 points wide, that `paint` gives for its
    /// box, or the box its stroke paints (`true`).
    fn columns(paint: &dyn Fn(Rect, bool) -> Paint) -> Vec<Node> {
        let mut doc = Document::new(100.0, 100.0);
        let boxes = [Rect::new(0.0, 0.0, 10.0, 50.0), Rect::new(20.0, 10.0, 30.0, 50.0), Rect::new(40.0, 30.0, 50.0, 50.0)];
        let column = |r: Rect| {
            let look = Appearance::basic(paint(r, false), paint(r.inflate(1.0, 1.0), true), 2.0);
            Node::path(doc.alloc_id(), shapes::rectangle(r), look)
        };
        boxes.into_iter().map(column).collect()
    }

    /// The geometry, angle and unit box flag of the gradient the fills or the strokes of `marks` share.
    fn shared(marks: &[Node], fill: bool) -> Option<(Option<GradientGeom>, f64, bool)> {
        let inks = SeriesInks::of(marks.iter(), 1.0);
        let (unit_box, shared) = if fill { (inks.fill_unit_box(), inks.fill) } else { (inks.stroke_unit_box(), inks.stroke) };
        let Paint::Gradient(g) = shared?.paint else { return None };
        Some((g.geom, g.angle, unit_box))
    }

    fn at(start: (f64, f64), end: (f64, f64)) -> GradientGeom {
        GradientGeom { start: Point::from(start), end: Point::from(end), aspect: 1.0, focal: None }
    }

    #[test]
    fn thin_fills_are_checked_and_flat_fills_can_share_the_ramp() {
        let linear = Paint::Gradient(Box::new(GradientPaint { angle: 90.0, ..gradient(GradientKind::Linear) }));
        let conic = Paint::Gradient(Box::new(gradient(GradientKind::Conic)));
        let mut other = gradient(GradientKind::Linear);
        other.gradient.stops[0].color = Color::BLACK;
        let other = Paint::Gradient(Box::new(other));
        let solid = Paint::solid(Color::BLACK);
        let column = |id, x, height, fill| {
            Node::path(NodeId(id), shapes::rectangle(Rect::new(x, 0.0, x + 10.0, height)), Appearance::basic(fill, Paint::None, 0.0))
        };
        let shares_fill = |height, fill: &Paint| {
            let marks = [column(1, 0.0, 50.0, linear.clone()), column(2, 20.0, height, fill.clone())];
            let inks = SeriesInks::of(marks.iter(), 1.0);
            let first = inks.fill(&marks[0], linear.clone());
            first == inks.fill(&marks[1], fill.clone()) && inks.held(marks.iter(), Some(&first), None, None)
        };
        assert!(shares_fill(0.005, &linear));
        assert!(!shares_fill(0.005, &conic));
        assert!(!shares_fill(0.005, &solid));
        assert!(shares_fill(0.0, &linear));
        assert!(shares_fill(0.0, &solid));
        assert!(!shares_fill(0.0, &conic));
        assert!(!shares_fill(0.0, &other));
    }

    #[test]
    fn thin_strokes_must_share_the_ramp_and_placement() {
        let geom = Some(at((0.0, 0.0), (30.0, 20.0)));
        let common = GradientPaint { geom, ..gradient(GradientKind::Linear) };
        let marks = |line: GradientPaint| {
            let stroke = |g| Appearance::basic(Paint::None, Paint::Gradient(Box::new(g)), 0.005);
            [
                Node::path(NodeId(1), shapes::rectangle(Rect::new(0.0, 0.0, 10.0, 10.0)), stroke(common.clone())),
                Node::path(NodeId(2), shapes::line(Point::new(5.0, 5.0), Point::new(25.0, 5.0)), stroke(line)),
            ]
        };
        assert!(shared(&marks(common.clone()), false).is_some());
        let shifted = GradientPaint { geom: Some(at((0.0, 10.0), (30.0, 30.0))), ..common.clone() };
        assert!(shared(&marks(shifted), false).is_none());
        let mut other = common.clone();
        other.gradient.stops[0].color = Color::rgb(1.0, 0.0, 0.0);
        assert!(shared(&marks(other), false).is_none());
    }

    #[test]
    fn short_ramps_on_long_marks_must_align() {
        let mark = |id, x, offset| {
            let geom = Some(at((0.0, offset), (0.0, offset + 0.5)));
            let fill = Paint::Gradient(Box::new(GradientPaint { geom, ..gradient(GradientKind::Linear) }));
            let bounds = Rect::new(x, 0.0, x + 10.0, 10_000.0);
            Node::path(NodeId(id), shapes::rectangle(bounds), Appearance::basic(fill, Paint::None, 0.0))
        };
        assert!(shared(&[mark(1, 0.0, 0.0), mark(2, 20.0, 0.0)], true).is_some());
        assert_eq!(shared(&[mark(1, 0.0, 0.0), mark(2, 20.0, 0.75)], true), None);
    }

    #[test]
    fn columns_keep_a_shared_short_ramp() {
        let geom = Some(at((0.0, 0.0), (0.005, 0.0)));
        let paint = Paint::Gradient(Box::new(GradientPaint { geom, ..gradient(GradientKind::Linear) }));
        let marks = columns(&|_, stroke| if stroke { Paint::None } else { paint.clone() });
        let inks = SeriesInks::of(marks.iter(), 1.0);
        let fill = inks.fill(&marks[0], paint);
        let editing = EditingForm::default();
        for form in [Some(&editing), None] {
            assert!(inks.held(marks.iter(), Some(&fill), None, form));
        }
    }

    #[test]
    fn horizontal_gradient_fills_need_a_box_that_survives_rounding() {
        let paint = Paint::Gradient(Box::new(gradient(GradientKind::Linear)));
        let column = |id, x, height| {
            let bounds = Rect::new(x, 0.0, x + 10.0, height);
            Node::path(NodeId(id), shapes::rectangle(bounds), Appearance::basic(paint.clone(), Paint::None, 0.0))
        };
        let file_unit = 10.0;
        let step = PRINTED_STEP * file_unit;
        for (height, held) in [(step / 4.0, false), (2.0 * step, true)] {
            let marks = [column(1, 0.0, step / 4.0), column(2, 20.0, height)];
            let inks = SeriesInks::of(marks.iter(), file_unit);
            assert_eq!(inks.held(marks.iter(), Some(&paint), None, None), held, "height: {height}");
        }
    }

    /// Two columns whose fitted ramps are each just under the tolerance off the middle share the gradient until a file
    /// rounds the second one past it. Ramps on the middle still share it then, in either direction of the file's y axis.
    #[test]
    fn a_shared_ramp_must_fit_the_numbers_a_file_gives() {
        let column = |id, bounds: Rect, y: f64| {
            let geom = Some(at((bounds.x0, y), (bounds.x1, y)));
            let fill = Paint::Gradient(Box::new(GradientPaint { geom, ..gradient(GradientKind::Linear) }));
            Node::path(NodeId(id), shapes::rectangle(bounds), Appearance::basic(fill, Paint::None, 0.0))
        };
        let (first, second) = (Rect::new(120.0, 200.0, 130.0, 210.0), Rect::new(140.0, 200.00002, 150.0, 210.0001));
        for (ys, kept) in [((204.990001, 205.010059), false), ((205.0, 205.00006), true)] {
            let marks = [column(1, first, ys.0), column(2, second, ys.1)];
            let inks = SeriesInks::of(marks.iter(), 1.0);
            assert!(shared(&marks, true).is_some(), "{ys:?}");
            let editing = EditingForm::default();
            for (to_art, form) in [(Affine::IDENTITY, Some(&editing)), (Affine::FLIP_Y, Some(&editing)), (Affine::FLIP_Y, None)] {
                // GUARDS: the graph was kept, and a reader found no gradient that the two columns share.
                assert_eq!(inks.shared_in_file(marks.iter(), to_art, form), kept, "{ys:?}, {form:?}");
            }
        }
    }

    /// Strokes so thin that a file gives them no width come back as hairlines, which still share their gradient.
    #[test]
    fn strokes_written_without_a_width_still_share_their_gradient() {
        let column = |id, x: f64| {
            let stroke = Paint::Gradient(Box::new(gradient(GradientKind::Linear)));
            Node::path(NodeId(id), shapes::rectangle(Rect::new(x, 0.0, x + 10.0, 50.0)), Appearance::basic(Paint::None, stroke, 0.00001))
        };
        let marks = [column(1, 0.0), column(2, 20.0)];
        let inks = SeriesInks::of(marks.iter(), 1.0);
        assert!(shared(&marks, false).is_some());
        // GUARDS: a stroke of no width had no gradient to share.
        assert!(inks.shared_in_file(marks.iter(), Affine::IDENTITY, Some(&EditingForm::default())));
    }

    /// The version 7 form rounds a ramp's angle and length, and the editing data the numbers of its vector. An ellipse in
    /// the editing data comes back with its vector on its longer axis, whichever one it had.
    #[test]
    fn a_printed_place_is_rounded_as_each_form_writes_it() {
        let ramp = at((0.0, 0.0), (1000.0, 0.00004));
        let end = |by_angle| printed_place(GradientKind::Linear, &ramp, Affine::IDENTITY, by_angle).end;
        assert_eq!((end(true).y, end(false).y), (0.0, 0.0));
        let ramp = at((0.0, 0.0), (1000.0, 0.0004));
        let end = |by_angle| printed_place(GradientKind::Linear, &ramp, Affine::IDENTITY, by_angle).end;
        // An angle of 0.00002 degrees is written as none.
        assert_eq!(end(true).y, 0.0);
        assert!((end(false).y - 0.0004).abs() < 1e-9, "{:?}", end(false));
        let ellipse = GradientGeom { aspect: 2.0, ..at((50.0, 50.0), (50.0, 60.0)) };
        let read = printed_place(GradientKind::Radial, &ellipse, Affine::FLIP_Y, false);
        assert!((read.length() - 20.0).abs() < 1e-9 && (read.aspect - 0.5).abs() < 1e-9, "{read:?}");
        assert!((read.end.y - 50.0).abs() < 1e-9, "{read:?}");
    }

    #[test]
    fn columns_share_a_short_ramp_after_rounding() {
        let rounded = crate::ps::written;
        let column = |id, x, file_unit| {
            let bounds = Rect::new(rounded(x) * file_unit, 0.0, rounded(x + 10.0) * file_unit, 50.0 * file_unit);
            let start = rounded(x + 0.00003) * file_unit;
            let geom = Some(at((start, 0.0), (start + rounded(0.005) * file_unit, 0.0)));
            let fill = Paint::Gradient(Box::new(GradientPaint { geom, ..gradient(GradientKind::Linear) }));
            Node::path(NodeId(id), shapes::rectangle(bounds), Appearance::basic(fill, Paint::None, 0.0))
        };
        for file_unit in [1.0, 10.0] {
            let marks = [column(1, 0.00004, file_unit), column(2, 20.00006, file_unit)];
            assert!(SeriesInks::of(marks.iter(), file_unit).fill_unit_box(), "file unit: {file_unit}");
        }
    }

    #[test]
    fn short_box_relative_ramps_share_placement_after_rounding_on_a_wider_mark() {
        let mark = |id, width, height, offset| {
            let bounds = Rect::new(offset, 0.0, offset + width, height);
            let x = crate::ps::written(offset + width * 0.333334);
            let geom = Some(at((x, 0.0), (x, height * 0.001)));
            let fill = Paint::Gradient(Box::new(GradientPaint { geom, ..gradient(GradientKind::Linear) }));
            Node::path(NodeId(id), shapes::rectangle(bounds), Appearance::basic(fill, Paint::None, 0.0))
        };
        let marks = [mark(1, 10.0, 50.0, 0.0), mark(2, 200.0, 5.0, 20.0)];
        assert!(SeriesInks::of(marks.iter(), 1.0).fill_unit_box());
    }

    #[test]
    fn box_relative_ramps_keep_separate_rounding_allowances_for_each_axis() {
        for horizontal in [false, true] {
            let mark = |id, width, height, length| {
                let bounds = if horizontal { Rect::new(0.0, 0.0, height, width) } else { Rect::new(0.0, 0.0, width, height) };
                let geom = Some(if horizontal { at((0.0, 0.0), (length, 0.0)) } else { at((0.0, 0.0), (0.0, length)) });
                let fill = Paint::Gradient(Box::new(GradientPaint { geom, ..gradient(GradientKind::Linear) }));
                Node::path(NodeId(id), shapes::rectangle(bounds), Appearance::basic(fill, Paint::None, 0.0))
            };
            let marks = [mark(1, 10.0, 100.0, 50.0), mark(2, 10_000.0, 9.0, 4.8)];
            assert!(shared(&marks, true).is_none(), "horizontal: {horizontal}");
        }
    }

    #[test]
    fn columns_reject_opposing_short_ramps() {
        let column = |id, x, start, end| {
            let bounds = Rect::new(x, 0.0, x + 10.0, 50.0);
            let geom = Some(at((x + start, 0.0), (x + end, 0.0)));
            let fill = Paint::Gradient(Box::new(GradientPaint { geom, ..gradient(GradientKind::Linear) }));
            Node::path(NodeId(id), shapes::rectangle(bounds), Appearance::basic(fill, Paint::None, 0.0))
        };
        let marks = [column(1, 0.0, 0.0, 0.0002), column(2, 20.0, 0.0002, 0.0)];
        assert!(shared(&marks, true).is_none());
    }

    #[test]
    fn columns_share_a_radial_gradient_when_one_highlight_rounds_to_the_center() {
        let kind = GradientKind::Radial;
        let marks = columns(&|on, stroke| {
            if stroke {
                return Paint::None;
            }
            let mut geom = GradientGeom::fit(kind, on, 0.0);
            geom.focal = (on.x0 > 0.0).then(|| geom.start + kurbo::Vec2::new(PRINTED_STEP, 0.0));
            Paint::Gradient(Box::new(GradientPaint { geom: Some(geom), ..gradient(kind) }))
        });
        assert_eq!(shared(&marks, true), Some((None, 0.0, false)));
    }

    #[test]
    fn a_unit_box_diagonal_and_a_fit_follow_resized_marks_differently() {
        let square = Rect::new(0.0, 0.0, 10.0, 10.0);
        for (angle, changes) in [(-45.0, true), (0.0, false), (90.0, false)] {
            let kind = GradientKind::Linear;
            let mut geom = GradientGeom::fit(kind, square, angle);
            let paint = |geom| Paint::Gradient(Box::new(GradientPaint { geom: Some(geom), ..gradient(kind) }));
            let mark = Node::path(NodeId(1), shapes::rectangle(square), Appearance::basic(paint(geom), Paint::None, 0.0));
            geom.rebase(square, GraphicStyle::UNIT_BOX);
            let slot = SeriesPaint { fill: Some(paint(geom)), fill_unit_box: true, ..SeriesPaint::default() };
            let inks = SeriesInks::of(std::iter::once(&mark), 1.0);
            assert!(matches!(inks.fill.as_ref().map(|shared| &shared.paint), Some(Paint::Gradient(g)) if g.geom.is_none()));
            assert_eq!(inks.anchoring_changes(&slot), changes, "angle: {angle}");
        }
    }

    #[test]
    fn unit_box_gradients_are_compared_on_resized_marks() {
        let horizontal = at((0.5, 0.5), (0.75, 0.5));
        let vertical = at((0.5, 0.5), (0.5, 0.75));
        let rounded = at((0.50004, 0.5), (0.75004, 0.5));
        let minor_axis = GradientGeom { aspect: 2.0, ..horizontal };
        let major_axis = GradientGeom { aspect: 0.5, ..at((0.5, 0.5), (0.5, 1.0)) };
        let reversed = GradientGeom { end: Point::new(0.5, 0.0), ..major_axis };
        for (kind, original, inferred, changes) in [
            (GradientKind::Radial, minor_axis, minor_axis, false),
            (GradientKind::Radial, minor_axis, major_axis, true),
            (GradientKind::Radial, major_axis, major_axis, false),
            (GradientKind::Radial, major_axis, reversed, false),
            (GradientKind::Radial, vertical, vertical, false),
            (GradientKind::Radial, vertical, horizontal, true),
            (GradientKind::Radial, rounded, horizontal, false),
            (GradientKind::Linear, rounded, horizontal, false),
        ] {
            let paint = |geom| Paint::Gradient(Box::new(GradientPaint { geom: Some(geom), ..gradient(kind) }));
            let slot = SeriesPaint { fill: Some(paint(original)), fill_unit_box: true, ..SeriesPaint::default() };
            let fill = Shared { paint: paint(inferred), unit_box: true, uncertain: false };
            let inks = SeriesInks { fill: Some(fill), stroke: None, file_unit: 1.0 };
            assert_eq!(inks.anchoring_changes(&slot), changes, "{kind:?}: {original:?} to {inferred:?}");
        }
    }

    #[test]
    fn a_radial_stroke_gradient_needs_its_focal_point_in_its_ellipse() {
        let editing = EditingForm { gradient_strokes: true, ..EditingForm::default() };
        let path = shapes::line(Point::ORIGIN, Point::new(20.0, 20.0));
        for (focal, held) in [(Some(Point::new(1.0, 0.0)), true), (Some(Point::new(4.0, -4.0)), false), (Some(Point::ORIGIN), true), (None, true)] {
            let geom = GradientGeom { focal, aspect: 0.5, ..at((0.0, 0.0), (4.0, 4.0)) };
            let paint = Paint::Gradient(Box::new(GradientPaint { geom: Some(geom), ..gradient(GradientKind::Radial) }));
            let mark = Node::path(NodeId(1), path.clone(), Appearance::basic(Paint::None, paint.clone(), 2.0));
            let marks = std::iter::once(&mark);
            let inks = SeriesInks::of(marks.clone(), 1.0);
            assert_eq!(inks.held(marks, None, Some(&paint), Some(&editing)), held);
        }
    }

    #[test]
    fn a_radial_placement_needs_writable_radii_and_a_stable_aspect() {
        let on = Rect::new(0.0, 0.0, 10.0, 10.0);
        let editing = EditingForm::default();
        for file_unit in [1.0, 10.0] {
            for (radius, aspect, writable) in
                [(0.0002, 1.0, false), (0.001, 1.0, true), (0.0010498, 0.5, false), (0.0010502, 0.5, false), (0.25, 0.02, true), (0.125, 2.0, true)]
            {
                let geom = GradientGeom { aspect, ..at((0.0, 0.0), (radius * file_unit, 0.0)) };
                let g = GradientPaint { geom: Some(geom), ..gradient(GradientKind::Radial) };
                assert_eq!(placed(&g, on, Some(&editing), file_unit), writable, "radius: {radius}, file unit: {file_unit}");
            }
        }
    }

    /// Marks each with a gradient fitted to its box share one without a place, at its angle; on strokes the box is the one
    /// the stroke paints.
    #[test]
    fn gradients_fitted_to_each_mark_are_one() {
        for (kind, angle, want) in [(GradientKind::Linear, 90.0, 90.0), (GradientKind::Linear, 30.0, 30.0), (GradientKind::Radial, 45.0, 0.0)] {
            let marks = columns(&|on, _| {
                let geom = Some(GradientGeom::fit(kind, on, angle));
                Paint::Gradient(Box::new(GradientPaint { geom, ..gradient(kind) }))
            });
            assert_eq!(shared(&marks, true), Some((None, want, false)), "{kind:?} at {angle}");
            assert_eq!(shared(&marks, false), Some((None, want, false)), "{kind:?} at {angle}");
        }
    }

    /// A gradient over the upper half of each mark's box is kept relative to the unit box, and one in one place on the
    /// page there. Gradients placed otherwise are none, and so are two with other stops.
    #[test]
    fn gradients_placed_alike_are_one_and_others_none() {
        let placed = |geom: GradientGeom| Paint::Gradient(Box::new(GradientPaint { geom: Some(geom), ..gradient(GradientKind::Linear) }));
        let upper = columns(&|on, _| placed(at((on.x0, on.y0), (on.x0, on.center().y))));
        let (geom, _, unit_box) = shared(&upper, true).expect("one gradient");
        let geom = geom.expect("a place");
        assert!(unit_box && near(GradientKind::Linear, &geom, &at((0.0, 0.0), (0.0, 0.5)), 1e-9), "{geom:?}");
        let page = columns(&|_, _| placed(at((0.0, 0.0), (50.0, 50.0))));
        assert_eq!(shared(&page, true), Some((Some(at((0.0, 0.0), (50.0, 50.0))), 0.0, false)));
        let mixed = columns(&|on, _| placed(at((on.x0, on.y0), (on.x0, if on.x0 < 10.0 { on.y1 } else { on.center().y }))));
        assert_eq!(shared(&mixed, true), None);
        let other = columns(&|on, _| {
            let mut g = gradient(GradientKind::Linear);
            if on.x0 > 10.0 {
                g.gradient.stops[0].color = Color::rgb(1.0, 0.0, 0.0);
            }
            Paint::Gradient(Box::new(g))
        });
        assert_eq!(shared(&other, true), None);
    }

    /// A radial gradient in one place relative to the box of each mark, whatever axis of its ellipse its vector lies on and
    /// whatever way a circle's points, is kept relative to the unit box, also as a file gives it back: its numbers rounded
    /// and its vector along its longer axis, a circle's to the right.
    #[test]
    fn radial_gradients_placed_alike_on_marks_of_different_sizes_are_one() {
        let kind = GradientKind::Radial;
        let radial = |end, aspect| GradientGeom { aspect, focal: Some(Point::new(0.52, 0.55)), ..at((0.5, 0.5), end) };
        let cases = [
            ("a circle's vector across", radial((0.9, 0.5), 1.0)),
            ("a circle's vector down", radial((0.5, 0.7), 1.0)),
            ("a circle's vector on a slant", radial((0.2, 0.7), 1.0)),
            ("an ellipse's vector on its longer axis", radial((0.7, 0.8), 0.4)),
            ("an ellipse's vector on its shorter axis", radial((0.8, 0.6), 2.5)),
        ];
        let rounded = |p: Point| Point::new(crate::ps::written(p.x), crate::ps::written(p.y));
        for (what, unit) in cases {
            for read in [false, true] {
                let marks = columns(&|on, _| {
                    let mut geom = unit;
                    geom.rebase(GraphicStyle::UNIT_BOX, on);
                    if read {
                        geom = as_read(kind, geom);
                        if circle(&geom) {
                            geom.end = geom.start + kurbo::Vec2::new(geom.length(), 0.0);
                        }
                        (geom.start, geom.end, geom.focal) = (rounded(geom.start), rounded(geom.end), geom.focal.map(rounded));
                    }
                    Paint::Gradient(Box::new(GradientPaint { geom: Some(geom), ..gradient(kind) }))
                });
                for fill in [true, false] {
                    let Some((Some(kept), _, true)) = shared(&marks, fill) else { panic!("{what}, read: {read}, fill: {fill}") };
                    for on in [GraphicStyle::UNIT_BOX, Rect::new(0.0, 0.0, 2.0, 1.0), Rect::new(0.0, 0.0, 1.0, 2.0)] {
                        let [own, kept] = [unit, kept].map(|mut geom| {
                            geom.rebase(GraphicStyle::UNIT_BOX, on);
                            as_read(kind, geom)
                        });
                        assert!(near(kind, &own, &kept, 1e-3), "{what}, read: {read}, fill: {fill}: {own:?} and {kept:?}");
                    }
                }
            }
        }
    }

    /// A small part of a circle's vector along the height of narrow columns is kept, as a much higher column shows it.
    #[test]
    fn a_circle_vector_nearly_across_keeps_its_slant() {
        let marks = columns(&|on, _| {
            let mut geom = at((0.5, 0.5), (0.9, 0.502));
            geom.rebase(GraphicStyle::UNIT_BOX, on);
            let end = geom.start + kurbo::Vec2::new(crate::ps::written(geom.length()), 0.0);
            Paint::Gradient(Box::new(GradientPaint { geom: Some(GradientGeom { end, ..geom }), ..gradient(GradientKind::Radial) }))
        });
        let Some((Some(kept), _, true)) = shared(&marks, true) else { panic!("no gradient") };
        let down = (kept.end - kept.start).y;
        assert!((down - 0.002).abs() < 3e-4, "{down}");
    }

    /// Circles that follow the heights of two columns warn when the heights are so alike that rounded radii also fit the
    /// columns' widths.
    #[test]
    fn a_circle_vector_that_rounding_can_turn_warns() {
        for (height, changes) in [(10.0051, true), (12.0, false)] {
            let unit = at((0.5, 0.5), (0.5, 0.6));
            let paint = |geom| Paint::Gradient(Box::new(GradientPaint { geom: Some(geom), ..gradient(GradientKind::Radial) }));
            let mark = |id, x, height| {
                let on = Rect::new(x, 0.0, x + 10.0, height);
                let mut geom = unit;
                geom.rebase(GraphicStyle::UNIT_BOX, on);
                Node::path(NodeId(id), shapes::rectangle(on), Appearance::basic(paint(geom), Paint::None, 0.0))
            };
            let marks = [mark(1, 0.0, 10.0), mark(2, 20.0, height)];
            let slot = SeriesPaint { fill: Some(paint(unit)), fill_unit_box: true, ..SeriesPaint::default() };
            assert_eq!(SeriesInks::of(marks.iter(), 1.0).anchoring_changes(&slot), changes, "height: {height}");
        }
    }

    /// Columns `width` wide and `heights` high, 60 apart with their lower sides at 400, each filled with the radial gradient
    /// at `unit` relative to its box. With `read`, the boxes and ellipses are those that a file's rounded numbers give.
    fn radial_columns(unit: GradientGeom, width: f64, heights: &[f64], read: bool) -> Vec<Node> {
        let rounded = crate::ps::written;
        let column = |(i, height): (usize, &f64)| {
            let x = 60.0 * i as f64;
            let mut on = Rect::new(x, 400.0 - height, x + width, 400.0);
            let mut geom = from_unit_box(unit, on);
            if read {
                on = Rect::new(rounded(on.x0), rounded(on.y0), rounded(on.x1), rounded(on.y1));
                // The matrix that takes the unit circle onto the ellipse, and the longer axis of what it gives.
                let u = geom.end - geom.start;
                let along = kurbo::Vec2::new(rounded(u.x), rounded(u.y));
                let across = kurbo::Vec2::new(rounded(-u.y * geom.aspect), rounded(u.x * geom.aspect));
                let (xx, yy, xy) = (along.x.powi(2) + across.x.powi(2), along.y.powi(2) + across.y.powi(2), along.x * along.y + across.x * across.y);
                let (mean, spread) = (0.5 * (xx + yy), (0.25 * (xx - yy).powi(2) + xy * xy).sqrt());
                let (longer, shorter) = ((mean + spread).sqrt(), (mean - spread).sqrt());
                let start = Point::new(rounded(geom.start.x), rounded(geom.start.y));
                let end = start + kurbo::Vec2::from_angle(0.5 * (2.0 * xy).atan2(xx - yy)) * longer;
                geom = GradientGeom { start, end, aspect: shorter / longer, focal: None };
            }
            let fill = Paint::Gradient(Box::new(GradientPaint { geom: Some(geom), ..gradient(GradientKind::Radial) }));
            Node::path(NodeId(i as u64 + 1), shapes::rectangle(on), Appearance::basic(fill, Paint::None, 0.0))
        };
        heights.iter().enumerate().map(column).collect()
    }

    /// The radial gradient at `unit` relative to the unit box, as a series keeps it on its fills.
    fn radial_slot(unit: GradientGeom) -> SeriesPaint {
        let fill = Paint::Gradient(Box::new(GradientPaint { geom: Some(unit), ..gradient(GradientKind::Radial) }));
        SeriesPaint { fill: Some(fill), fill_unit_box: true, ..SeriesPaint::default() }
    }

    /// A column so low that a file's rounded numbers leave it flat, or change its proportions, can be the only one that
    /// shows a circle's vector.
    #[test]
    fn losing_a_thin_column_can_change_radial_anchoring() {
        let unit = at((0.5, 0.5), (0.8, 0.7));
        let marks = radial_columns(unit, 30.0, &[50.0, 0.00004], false);
        let slot = radial_slot(unit);
        let inks = SeriesInks::of(marks.iter(), 1.0);
        assert!(inks.fill_unit_box());
        assert!(!inks.anchoring_changes(&slot));
        assert!(inks.reopen_differently(&slot, marks.iter(), Affine::IDENTITY, Some(&EditingForm::default())));

        // Columns that come back with their area, in other proportions.
        let unit = at((0.5, 0.5), (0.8, 100.5));
        let marks = radial_columns(unit, 30.0, &[0.01004, 0.00006], false);
        let slot = radial_slot(unit);
        let inks = SeriesInks::of(marks.iter(), 1.0);
        assert!(!inks.anchoring_changes(&slot));
        assert!(inks.reopen_differently(&slot, marks.iter(), Affine::IDENTITY, Some(&EditingForm::default())));
    }

    /// A column that a file's numbers leave one step high still shows a circle's vector, so the save doesn't warn. In a
    /// file whose coordinates start elsewhere the same column can come back flat.
    #[test]
    fn a_thin_column_that_a_file_keeps_does_not_warn() {
        let unit = at((0.5, 0.5), (0.8, 0.7));
        let marks = radial_columns(unit, 30.0, &[50.0, 0.00006], false);
        let slot = radial_slot(unit);
        let inks = SeriesInks::of(marks.iter(), 1.0);
        for form in [None, Some(&EditingForm::default())] {
            for (down, warns) in [(0.0, false), (0.00004, true)] {
                let to_art = Affine::translate((0.0, down));
                assert_eq!(inks.reopen_differently(&slot, marks.iter(), to_art, form), warns, "{form:?}, {down} down");
            }
        }
    }

    /// A slanted ellipse that is nearly a circle is found from the rounded numbers of a file, which turn its axes, with the
    /// vector it was drawn with, and without a warning.
    #[test]
    fn a_slanted_ellipse_nearly_a_circle_is_found_after_rounding() {
        for aspect in [0.99, 0.998, 0.999, 0.9995, 1.0005, 1.001, 1.01] {
            let unit = GradientGeom { aspect, ..at((0.5, 0.5), (0.8, 0.7)) };
            for read in [false, true] {
                let marks = radial_columns(unit, 28.35, &[141.7323, 96.3, 51.7], read);
                let Some((Some(kept), _, true)) = shared(&marks, true) else { panic!("aspect: {aspect}, read: {read}") };
                assert!(follow_alike(GradientKind::Radial, &unit, &kept), "aspect: {aspect}, read: {read}: {kept:?}");
                assert!(!SeriesInks::of(marks.iter(), 1.0).anchoring_changes(&radial_slot(unit)), "aspect: {aspect}, read: {read}");
            }
        }
    }

    /// An ellipse that follows the heights of two columns by its shorter axis warns when the heights are so alike that the
    /// longer axis fits the columns too once their numbers are rounded.
    #[test]
    fn an_ellipse_vector_that_rounding_can_turn_warns() {
        let unit = GradientGeom { aspect: 2.644, ..at((0.5, 0.5), (0.5, 1.0549)) };
        for (height, changes) in [(105.0717, true), (140.0, false)] {
            let marks = radial_columns(unit, 81.563, &[105.0645, height], false);
            let inks = SeriesInks::of(marks.iter(), 1.0);
            assert!(inks.fill_unit_box(), "height: {height}");
            assert_eq!(inks.anchoring_changes(&radial_slot(unit)), changes, "height: {height}");
        }
    }

    /// A small turn of the vector of an ellipse that is nearly a circle hardly shows on the marks, but changes the radius on
    /// a much higher one, so a series that keeps the turned vector warns.
    #[test]
    fn a_small_turn_of_a_nearly_circular_ellipse_warns() {
        let across = GradientGeom { aspect: 0.998, ..at((0.5, 0.5), (0.9, 0.5)) };
        let turned = GradientGeom { aspect: 0.998, ..at((0.5, 0.5), (0.9, 0.508)) };
        let marks = radial_columns(across, 100.0, &[100.0, 60.0], false);
        let inks = SeriesInks::of(marks.iter(), 1.0);
        for (unit, changes) in [(across, false), (turned, true)] {
            assert_eq!(inks.anchoring_changes(&radial_slot(unit)), changes, "{unit:?}");
        }
    }

    /// A series that keeps an ellipse with a negative aspect ratio doesn't warn, since its marks draw the ratio's size. One
    /// that keeps an ellipse of another width does.
    #[test]
    fn a_negative_aspect_ratio_that_a_series_keeps_does_not_warn() {
        let ellipse = |aspect| GradientGeom { aspect, ..at((0.5, 0.5), (0.9, 0.5)) };
        for drawn in [0.5, -0.5] {
            let marks = radial_columns(ellipse(drawn), 100.0, &[100.0, 60.0], false);
            let inks = SeriesInks::of(marks.iter(), 1.0);
            assert!(inks.fill_unit_box(), "drawn with {drawn}");
            let warns = [0.5, -0.5, -0.4].map(|kept| inks.anchoring_changes(&radial_slot(ellipse(kept))));
            assert_eq!(warns, [false, false, true], "drawn with {drawn}");
        }
    }

    /// The marks read from a file show exactly the gradient that the series keeps on each of their boxes, or fitted to
    /// them.
    #[test]
    fn marks_take_the_gradient_their_series_keeps() {
        let follows_height = at((0.5, 0.5), (0.5, 0.7));
        let mut marks = radial_columns(follows_height, 30.0, &[50.0, 66.6667, 33.3333], true);
        let Some((Some(kept), _, true)) = shared(&marks, true) else { panic!("no gradient") };
        let slot = radial_slot(kept);
        for mark in &mut marks {
            place_as_kept(mark, &slot);
            let on = mark.geometric_bounds().unwrap();
            let Paint::Gradient(g) = mark.appearance.fill_paint() else { panic!("no gradient") };
            assert_eq!(g.geom, Some(from_unit_box(kept, on)));
        }
        let fitted = SeriesPaint { fill: Some(Paint::Gradient(Box::new(gradient(GradientKind::Radial)))), ..SeriesPaint::default() };
        for mark in &mut marks {
            place_as_kept(mark, &fitted);
            assert_eq!(Some(mark.appearance.fill_paint()), fitted.fill);
        }
    }

    /// Mark `id`, 100 wide and `height` high from `x`, filled with a circle of `radius` in the middle of its box whose
    /// highlight is `offset` to the right.
    fn highlighted(id: u64, x: f64, height: f64, radius: f64, offset: f64) -> Node {
        let on = Rect::new(x, 0.0, x + 100.0, height);
        let start = on.center();
        let end = start + kurbo::Vec2::new(radius, 0.0);
        let focal = Some(start + kurbo::Vec2::new(offset, 0.0));
        let geom = Some(GradientGeom { start, end, focal, aspect: 1.0 });
        let fill = Paint::Gradient(Box::new(GradientPaint { geom, ..gradient(GradientKind::Radial) }));
        Node::path(NodeId(id), shapes::rectangle(on), Appearance::basic(fill, Paint::None, 0.0))
    }

    /// Highlights near the edge of circles are alike within the tolerance. The one that the series keeps is inside the
    /// circle of each mark, so the graph draws the marks again with it and still saves live.
    #[test]
    fn the_shared_highlight_is_inside_the_circle_of_each_mark() {
        for (first, second) in [(8.005, 7.999), (8.0099, 8.0)] {
            let mut marks = [highlighted(1, 0.0, 50.0, 10.0, first), highlighted(2, 120.0, 40.0, 8.0, second)];
            let Some((Some(kept), _, true)) = shared(&marks, true) else { panic!("no box-relative gradient") };
            let slot = radial_slot(kept);
            for mark in &mut marks {
                place_as_kept(mark, &slot);
                let on = mark.geometric_bounds().unwrap();
                let Paint::Gradient(g) = mark.appearance.fill_paint() else { panic!("no gradient") };
                assert_eq!(g.geom, Some(from_unit_box(kept, on)));
                assert!(focal_inside(&g.resolve(on)), "{g:?}");
            }
            let form = EditingForm::default();
            assert!(SeriesInks::of(marks.iter(), 1.0).held(marks.iter(), slot.fill.as_ref(), None, Some(&form)));
        }
    }

    /// A highlight in one place on the page is also kept inside the circles it draws, and one that is clearly outside on
    /// every mark or on one of them stays there.
    #[test]
    fn a_highlight_moves_inside_only_for_the_marks_that_have_it_inside() {
        let place = |offset| GradientGeom { focal: Some(Point::new(offset, 0.0)), ..at((0.0, 0.0), (10.0, 0.0)) };
        let paint = gradient(GradientKind::Radial);
        let on = Rect::new(0.0, 0.0, 100.0, 50.0);
        let moved = |own| with_focal_inside(place(10.004), &[(&paint, place(own), on)], 1.0, |kept, _| kept);
        assert_eq!(moved(10.004), None);
        let focal = moved(9.999).and_then(|kept| kept.focal).unwrap();
        assert!(focal.x < 10.0 && focal.x > 9.999, "{focal:?}");
        for own in [[9.999, 10.004], [10.004, 9.999]] {
            let marks = own.map(|own| (&paint, place(own), on));
            assert_eq!(with_focal_inside(place(10.004), &marks, 1.0, |kept, _| kept), None, "{own:?}");
        }
    }

    /// A highlight just inside its circle that a file's rounded numbers put just outside is inside again as the graph keeps
    /// it, and stays inside when the graph is saved and read once more.
    #[test]
    fn a_highlight_that_rounding_moves_out_of_its_circle_is_kept_inside() {
        let mut mark = highlighted(1, 0.0, 40.0, 8.0, 7.999992);
        if let AppearanceItem::Fill(fill) = &mut mark.appearance.items[0]
            && let Paint::Gradient(g) = &mut fill.paint
            && let Some(geom) = &mut g.geom
        {
            geom.focal = geom.focal.map(|f| f + kurbo::Vec2::new(0.0, 0.001));
        }
        let on = mark.geometric_bounds().unwrap();
        let inside = |n: &Node| {
            let Paint::Gradient(g) = n.appearance.fill_paint() else { panic!("no gradient") };
            focal_inside(&g.resolve(on))
        };
        let read_back = |n: &Node| as_printed(n, Affine::IDENTITY, 1.0, false).unwrap();
        assert!(inside(&mark));
        let mut read = read_back(&mark);
        assert!(!inside(&read));
        let Some((Some(kept), _, true)) = shared(std::slice::from_ref(&read), true) else { panic!("no box-relative gradient") };
        place_as_kept(&mut read, &radial_slot(kept));
        assert!(inside(&read));
        assert!(inside(&read_back(&read)));
    }

    #[test]
    fn a_highlight_that_rounding_moves_out_of_its_flat_ellipse_is_kept_inside() {
        let on = Rect::new(0.0, 0.0, 100.0, 100.0);
        let geom = GradientGeom { aspect: 0.015 / 1.000049, focal: Some(Point::new(1.00002, 0.00006)), ..at((0.0, 0.0), (1.000049, 0.0)) };
        let fill = Paint::Gradient(Box::new(GradientPaint { geom: Some(geom), ..gradient(GradientKind::Radial) }));
        let mark = Node::path(NodeId(1), shapes::rectangle(on), Appearance::basic(fill, Paint::None, 0.0));
        let inside = |n: &Node| {
            let Paint::Gradient(g) = n.appearance.fill_paint() else { panic!("no gradient") };
            focal_inside(&g.resolve(on))
        };
        let read_back = |n: &Node| as_printed(n, Affine::IDENTITY, 1.0, false).unwrap();
        assert!(inside(&mark));
        let mut read = read_back(&mark);
        assert!(!inside(&read));
        let Some((Some(kept), _, true)) = shared(std::slice::from_ref(&read), true) else { panic!("no box-relative gradient") };
        place_as_kept(&mut read, &radial_slot(kept));
        assert!(inside(&read));
        assert!(inside(&read_back(&read)));
    }

    /// A mark whose highlight the kept placement would move out of its circle keeps its own gradient.
    #[test]
    fn a_mark_keeps_its_gradient_if_the_shared_focal_point_falls_outside() {
        let mut mark = highlighted(1, 0.0, 40.0, 8.0, 7.999);
        let own = mark.appearance.fill_paint();
        // The radius follows the height of the box, 8 here, and the highlight its width.
        let unit = GradientGeom { focal: Some(Point::new(0.58005, 0.5)), ..at((0.5, 0.5), (0.5, 0.7)) };
        place_as_kept(&mut mark, &radial_slot(unit));
        assert_eq!(mark.appearance.fill_paint(), own);
    }

    /// A hidden fill keeps its own gradient, as the series' paint comes from the fills that draw.
    #[test]
    fn only_the_visible_fill_takes_the_kept_gradient() {
        let paint = |geom| Paint::Gradient(Box::new(GradientPaint { geom: Some(geom), ..gradient(GradientKind::Linear) }));
        let shown = paint(at((0.0, 0.0), (5.0, 0.0)));
        let hidden = FillLayer { visible: false, ..FillLayer::new(paint(at((0.0, 2.0), (5.0, 2.0)))) };
        let mut appearance = Appearance::basic(shown, Paint::None, 0.0);
        appearance.items.insert(1, AppearanceItem::Fill(hidden.clone()));
        let mut mark = Node::path(NodeId(1), shapes::rectangle(Rect::new(0.0, 0.0, 10.0, 10.0)), appearance);
        let slot = SeriesPaint { fill: Some(paint(at((0.0, 1.0), (5.0, 1.0)))), ..SeriesPaint::default() };
        place_as_kept(&mut mark, &slot);
        assert_eq!(Some(mark.appearance.items[0].paint()), slot.fill.as_ref());
        assert_eq!(mark.appearance.items[1], AppearanceItem::Fill(hidden));
    }

    /// A circle and an ellipse of nearly its size in the same place are two gradients when their radii are visibly apart.
    #[test]
    fn a_large_circle_and_a_flatter_ellipse_are_not_alike() {
        let circle = at((0.0, 0.0), (1000.0, 0.0));
        let flatter = GradientGeom { aspect: 0.9985, ..circle };
        assert!(!near(GradientKind::Radial, &circle, &flatter, 0.1));
        assert!(near(GradientKind::Radial, &circle, &at((0.0, 0.0), (0.0, 1000.05)), 0.1));
    }

    /// Flat ellipses on one long axis are two gradients when their short radii are visibly apart.
    #[test]
    fn ellipses_with_the_same_major_axis_must_have_nearby_minor_radii() {
        let a = GradientGeom { aspect: 0.01, ..at((0.0, 0.0), (1000.0, 0.0)) };
        let farther = GradientGeom { aspect: 0.0109, ..a };
        let closer = GradientGeom { aspect: 0.01005, ..a };
        assert!(!near(GradientKind::Radial, &a, &farther, 0.1));
        assert!(near(GradientKind::Radial, &a, &closer, 0.1));
        assert!(!near_within(GradientKind::Radial, &a, &farther, (0.05, 0.1), (10.0, 10.0)));
        assert!(near_within(GradientKind::Radial, &a, &closer, (0.025, 0.1), (10.0, 10.0)));
    }

    /// An ellipse in one place on the page keeps its axis when it is nearly a circle.
    #[test]
    fn an_ellipse_nearly_a_circle_keeps_its_axis() {
        let geom = GradientGeom { aspect: 0.9995, ..at((25.0, 25.0), (25.0, 45.0)) };
        let marks = columns(&|_, _| Paint::Gradient(Box::new(GradientPaint { geom: Some(geom), ..gradient(GradientKind::Radial) })));
        assert_eq!(shared(&marks, true), Some((Some(geom), 0.0, false)));
    }

    /// Circles in the center of each mark whose radii no vector relative to the boxes gives are none.
    #[test]
    fn radial_gradients_of_unrelated_radii_are_none() {
        for (radii, one) in [([10.0, 8.0, 4.0], true), ([10.0, 8.0, 9.0], false), ([10.0, 12.0, 4.0], false)] {
            let marks = columns(&|on, stroke| {
                if stroke {
                    return Paint::None;
                }
                let radius = if on.x0 < 10.0 { radii[0] } else { radii[if on.x0 < 30.0 { 1 } else { 2 }] };
                let c = on.center();
                let geom = Some(at((c.x, c.y), (c.x + radius, c.y)));
                Paint::Gradient(Box::new(GradientPaint { geom, ..gradient(GradientKind::Radial) }))
            });
            assert_eq!(shared(&marks, true).is_some(), one, "{radii:?}");
        }
    }

    /// What each form holds: the editing data holds a stop's opacity and, from version 16 on, a gradient on a stroke, and
    /// the version 7 form neither. Neither holds a conic gradient.
    #[test]
    fn each_form_holds_its_gradients() {
        let editing = |gradient_strokes: bool| EditingForm { gradient_strokes, ..EditingForm::default() };
        let mut faded = gradient(GradientKind::Linear);
        faded.gradient.stops[1].opacity = 0.5;
        let [linear, conic] = [gradient(GradientKind::Linear), gradient(GradientKind::Conic)];
        for (what, g, stroke, held) in [
            ("a fill", &linear, false, [true, true, true]),
            ("a stroke", &linear, true, [true, false, false]),
            ("a faded fill", &faded, false, [true, true, false]),
            ("a conic fill", &conic, false, [false, false, false]),
        ] {
            let forms = [Some(editing(true)), Some(editing(false)), None];
            assert_eq!(forms.map(|form| holds_gradient(g, stroke, form.as_ref())), held, "{what}");
        }
    }
}
