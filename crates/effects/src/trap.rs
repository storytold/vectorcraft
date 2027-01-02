//! Pathfinder › Trap, shared by the Pathfinder panel's Trap command (`object.pathfinder.trap`) and
//! the live effect Effect › Pathfinder › Trap ([`TRAP`]).
//!
//! Where two colours printed from separate plates meet, a press that registers the plates slightly
//! off leaves a sliver of paper showing between them. A trap closes that gap: a thin extra shape
//! along the edge where the colours meet, lying over the darker colour, painted with the lighter
//! colour and set to overprint, so the lighter colour seems to spread into the darker one (a
//! lighter object on a darker background) or to choke it (a lighter background around a darker
//! object). The options:
//!
//! - **Thickness** (0.01–5000 pt): how far the lighter colour reaches into the darker one across
//!   vertical edges.
//! - **Height/Width** (%): the reach across horizontal edges as a percentage of the vertical one
//!   (100%: the same everywhere), for paper that stretches more one way on press.
//! - **Tint Reduction** (%): the trap paints the lighter colour at this percentage of its tint
//!   (100: at full strength), so two light colours don't print a dark border where they overlap.
//! - **Traps with Process Color**: a trap of a swatch colour (a spot colour) is painted with the
//!   equivalent CMYK process colour instead of the swatch.
//! - **Reverse Traps**: the darker colour spreads into the lighter one instead; not when the
//!   darker colour is a rich black (100% K with other inks), which stays where it is.
//! - **Precision** and **Remove Redundant Points** (the effect only): the tolerance in points the
//!   trap's outline is refitted to, and whether anchors that don't change its shape are dropped.
//!
//! Objects filled with a solid colour, a gradient or a pattern take part ([`can_trap`]); each
//! object's visible part (what the objects above leave of it) is what traps, so a trap follows the
//! edges that actually show. Two objects filled with the same colour need no trap. The lighter
//! colour is the one with the higher CIE lightness (L*); between colours of equal lightness, the
//! one with less ink. A trap has the opacity of the object it spreads from, times that of its fill.
//!
//! Gradients and patterns, by VectorCraft's own rules:
//!
//! - A gradient counts as the average of its colors along the shared edge, as they look on white
//!   paper, so the whole edge between two objects traps one way. A trap that spreads a gradient is
//!   painted with that gradient at its place in the source, its stops at the Tint Reduction
//!   percentage; one that repeats and ends at the edge goes on with its last color. An edge where
//!   the two fills have the same colors, from the same swatches, needs no trap, and neither do two
//!   objects painted with one gradient at one place: the trap would have the colors that are there
//!   already. Freeform and contour gradients don't trap.
//! - A pattern has no single color to compare, so it spreads into the color or gradient next to
//!   it: the trap goes on with the same tiles, at the Tint Reduction percentage as its opacity,
//!   which adds the same ink as a tint does. Where the tiles leave a gap, nothing is added. Between
//!   two patterns, the one in front spreads: the one that an Intertwine raises over the other wherever
//!   their overlap shows, else the later one in the stack. Traps with Process Color leaves a pattern's
//!   inks alone.
//!
//! A trap of one solid colour into another only adds ink. In a file, an overprinting ink takes the place
//! of the same ink below it, so where the colour it lies on has as much of an ink, the trap has the most of
//! each ink that either has, and an edge where that adds nothing gets no trap. Neither does an edge with
//! paper white, on which no plate can leave a gap. An object that overprints shows the inks of the objects
//! below it too, so its traps keep clear of those with more of an ink than the trap.
//!
//! A trap of or into a gradient is made only where it adds an ink along the edge, too. An ink that a gradient
//! has at any stop replaces the same ink all along it, so between a gradient and a solid colour, a trap that
//! has less of an ink than one of the colours it is made from is that gradient with the most of each ink at its
//! stops. Between two gradients, and where the amounts below are not known, it leaves out an ink that it would
//! lower along the edge, as it does with a spot ink. A gradient of RGB or Lab colours, or one that is not
//! Classic, spreads as it is, since its plates are not known. These traps do not look at the objects below the
//! one they lie on.
//!
//! Behaviour from the public descriptions only:
//! <https://helpx.adobe.com/illustrator/using/trapping.html> and
//! <https://helpx.adobe.com/illustrator/using/pathfinder-panel-overview.html> (feature names and
//! option ranges; the defaults of 0.25 pt, 100% and 40% are VectorCraft's own choices, the pages
//! give none).

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};

use craft_geom::kurbo::{ParamCurve, ParamCurveArclen, ParamCurveNearest, PathSeg, Shape};
use craft_geom::{FillRule, PathData, Point, Rect};
use craft_pathops as po;
use serde_json::{Value, json};
use vectorcraft_doc::color::gradient::MAX_SPREAD_STOPS;
use vectorcraft_doc::color::swatch::REGISTRATION;
use vectorcraft_doc::color::{BlendMode, Color, GradientGeom, GradientKind, GradientMethod, GradientSpread, GradientStop, Paint};
use vectorcraft_doc::inks::{ink_amount, process_plate, spot_color};
use vectorcraft_doc::{Appearance, AppearanceItem, Document, Effect, FillLayer, Node, NodeId};
use vectorcraft_three_d::{spend_boolean_work, within_geometry_work};

use crate::util::{flag, num};

/// Effect id of Effect › Pathfinder › Trap.
pub const TRAP: &str = "pathfinder.trap";

/// Undo label and name of the Pathfinder panel's Trap.
pub const TRAP_LABEL: &str = "Trap";

/// Parameter documentation of the effect (the panel command `object.pathfinder.trap` documents the
/// same keys but precision and removeRedundantPoints).
pub const EFFECT_PARAMS_DOC: &str = "{thickness?: pt 0.01..5000 (0.25; how far the lighter colour reaches into the darker one across vertical edges), heightWidth?: % 1..1000 (100; the reach across horizontal edges as a percentage of the vertical one), tintReduction?: % 0..100 (40; the trap paints the lighter colour at this percentage of its tint), trapsWithProcessColor?: bool (false; a swatch (spot) colour's trap is painted with its CMYK process equivalent), reverseTraps?: bool (false; the darker colour spreads into the lighter one, except a rich black), precision?: pt 0.001..10 (0.01; the tolerance the trap's outline is refitted to), removeRedundantPoints?: bool (true)} adds overprinting traps where the members' visible areas of different fills meet (solid colours, gradients, which count as their average color along the shared edge, and patterns, which without reverseTraps spread into the color or gradient next to them; not freeform or contour gradients), each at the opacity of the shape whose fill it spreads (groups and layers: live Pathfinder over the members)";

/// The options of a trap; [`TrapOptions::from_params`] reads and bounds them.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct TrapOptions {
    /// Reach across vertical edges, in points (0.01..=5000).
    pub thickness: f64,
    /// Reach across horizontal edges as a fraction of `thickness` (0.01..=10).
    pub height_width: f64,
    /// The fraction of the lighter colour's tint the trap paints with (0..=1).
    pub tint: f32,
    /// Paint traps of swatch colours with their CMYK equivalent.
    pub process: bool,
    /// Spread the darker colour into the lighter one.
    pub reverse: bool,
    /// Refit tolerance of the trap outline, in points (0.001..=10).
    pub precision: f64,
    /// Drop anchors that don't change the trap's shape.
    pub remove_redundant: bool,
}

impl Default for TrapOptions {
    fn default() -> Self {
        TrapOptions {
            thickness: 0.25,
            height_width: 1.0,
            tint: 0.4,
            process: false,
            reverse: false,
            precision: po::DEFAULT_PRECISION,
            remove_redundant: true,
        }
    }
}

impl TrapOptions {
    /// The options in `p` (keys of [`EFFECT_PARAMS_DOC`]): a missing or non-numeric value takes its
    /// default and a value out of range its nearest bound, so a live effect always evaluates.
    pub fn from_params(p: &Value) -> Self {
        let d = TrapOptions::default();
        let (hw_min, hw_max) = po::TRAP_HEIGHT_WIDTH_RANGE;
        TrapOptions {
            thickness: num(p, "thickness", d.thickness).clamp(po::TRAP_MIN_WIDTH, po::TRAP_MAX_WIDTH),
            height_width: (num(p, "heightWidth", d.height_width * 100.0) / 100.0).clamp(hw_min, hw_max),
            tint: (num(p, "tintReduction", f64::from(d.tint) * 100.0) / 100.0).clamp(0.0, 1.0) as f32,
            process: flag(p, "trapsWithProcessColor", d.process),
            reverse: flag(p, "reverseTraps", d.reverse),
            precision: num(p, "precision", d.precision).clamp(0.001, 10.0),
            remove_redundant: flag(p, "removeRedundantPoints", d.remove_redundant),
        }
    }
}

/// The Pathfinder panel Trap dialog's fields, at their defaults.
pub fn command_defaults() -> Value {
    let d = TrapOptions::default();
    json!({
        "thickness": d.thickness,
        "heightWidth": d.height_width * 100.0,
        "tintReduction": (f64::from(d.tint) * 100.0).round(),
        "trapsWithProcessColor": d.process,
        "reverseTraps": d.reverse,
    })
}

/// The Effect › Pathfinder › Trap dialog's fields, at their defaults.
pub fn effect_defaults() -> Value {
    let d = TrapOptions::default();
    let mut v = command_defaults();
    if let Some(o) = v.as_object_mut() {
        o.insert("precision".into(), json!(d.precision));
        o.insert("removeRedundantPoints".into(), json!(d.remove_redundant));
    }
    v
}

/// One object taking part in a trap, back to front: its outline and its fill.
#[derive(Clone, Debug)]
pub struct TrapSource {
    pub path: PathData,
    pub rule: FillRule,
    pub fill: Paint,
    /// The opacity the fill is drawn at, which a trap that spreads it has too: that of the object times that
    /// of the fill.
    pub opacity: f32,
    /// Whether the fill overprints what is below it.
    pub overprint: bool,
    /// Whether the fill's swatch is a spot colour, which prints in its own ink or on the process plate it is
    /// named for.
    pub spot: bool,
    /// The spot colours among the swatches of a gradient's stops, by name. The color is that of the ink as the
    /// document shows it: `None` without a document, and for a swatch that prints on the process plate it is
    /// named for.
    pub stop_spots: BTreeMap<String, Option<Color>>,
    /// What the fill shows of the art below it: more than [`Cover::Opaque`] also for a gradient with transparent
    /// stops and a pattern.
    pub cover: Cover,
}

/// How an object, with its opacity, blend mode, opacity mask and effects, shows the art below it. Of two that
/// apply to the same art, the later one holds.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord)]
pub enum Cover {
    /// Not at all.
    #[default]
    Opaque,
    /// Through it, with no more of an ink than its own color or the art below has.
    Clear,
    /// Multiplied: an ink that both have adds up.
    Multiplied,
    /// Mixed by another blend mode: what it gives over other art is not known.
    Mixed,
    /// Changed by a raster effect: how much ink the object itself has is not known.
    Changed,
}

impl Cover {
    /// That of object `n` for the art in it.
    pub fn of(n: &Node) -> Self {
        Self::blended(n.opacity, n.blend).max(Self::masked(n))
    }

    fn blended(opacity: f32, blend: BlendMode) -> Self {
        match blend {
            BlendMode::Normal if opacity >= 1.0 => Cover::Opaque,
            // The most, or no more than the least, of each ink of the two in a CMYK document.
            BlendMode::Normal | BlendMode::Darken | BlendMode::Lighten | BlendMode::Screen => Cover::Clear,
            BlendMode::Multiply => Cover::Multiplied,
            _ => Cover::Mixed,
        }
    }

    /// For the opacity mask of `n` and the effects on its pixels.
    fn masked(n: &Node) -> Self {
        let mask = n.extras().mask.as_ref().is_some_and(|m| !m.disabled);
        Self::of_effects(&n.appearance.effects).max(if mask { Cover::Clear } else { Cover::Opaque })
    }

    fn of_effects(effects: &[Effect]) -> Self {
        let cover = |e: &Effect| match &*e.id {
            // They only draw around the art.
            "stylize.dropShadow" | "stylize.outerGlow" => Cover::Opaque,
            "stylize.feather" => Cover::Clear,
            id if crate::is_raster(id) => Cover::Changed,
            _ => Cover::Opaque,
        };
        effects.iter().filter(|e| e.visible).map(cover).max().unwrap_or_default()
    }
}

/// Adds how `art` and the objects in it show the art below them, in the groups around `art` that do so as
/// `around`, to `out`, by id.
pub(crate) fn add_covers(art: &Node, around: Cover, out: &mut HashMap<NodeId, Cover>) {
    let cover = around.max(Cover::of(art));
    if cover != Cover::Opaque {
        let known = out.entry(art.id).or_default();
        *known = cover.max(*known);
    }
    art.children().into_iter().flatten().for_each(|c| add_covers(c, cover, out));
}

impl TrapSource {
    /// `path`, that of object `n`, with the top fill of appearance `a` that draws and the swatches of `doc`.
    /// Without a document, any swatch counts as a spot colour. An object at 0% opacity has no fill to trap or
    /// to hide others with.
    pub fn of(path: PathData, rule: FillRule, n: &Node, a: &Appearance, doc: Option<&Document>) -> Self {
        let top = top_item(a).filter(|_| n.opacity > 0.0);
        let fill = top.map_or(Paint::None, |i| i.paint().clone());
        let whole = match &fill {
            Paint::Solid { .. } => true,
            Paint::Gradient(g) => g.gradient.stops.iter().all(|s| s.opacity >= 1.0),
            Paint::None | Paint::Pattern { .. } => false,
        };
        let item = top.map(|i| Cover::blended(i.opacity(), i.blend()).max(Cover::of_effects(i.effects())));
        let cover = Cover::of(n).max(item.unwrap_or_default()).max(if whole { Cover::Opaque } else { Cover::Clear });
        let spot = |name: &String| doc.is_none_or(|d| d.swatch(name).is_some_and(|s| s.spot && s.paint.color().is_some()));
        let ink = |name: String| {
            let color = doc.and_then(|d| spot_color(d, &name));
            (name, color)
        };
        let stop_spots = match &fill {
            Paint::Gradient(g) => g.gradient.stops.iter().filter_map(|s| s.swatch.clone()).filter(|name| spot(name)).map(ink).collect(),
            Paint::None | Paint::Solid { .. } | Paint::Pattern { .. } => BTreeMap::new(),
        };
        let spot = matches!(&fill, Paint::Solid { swatch: Some(name), .. } if spot(name));
        let opacity = n.opacity * top.map_or(1.0, AppearanceItem::opacity);
        TrapSource { path, rule, fill, opacity, overprint: top.is_some_and(AppearanceItem::overprint), spot, stop_spots, cover }
    }

    /// Is swatch `name` of the fill a spot colour?
    fn is_spot(&self, name: &str) -> bool {
        match self.fill {
            Paint::Solid { .. } => self.spot,
            Paint::Gradient(_) => self.stop_spots.contains_key(name),
            Paint::None | Paint::Pattern { .. } => false,
        }
    }

    /// The spot inks with a plate of their own in `fill`, which is that of the source or made from it.
    fn own_spots<'a>(&self, fill: &'a Paint) -> Vec<&'a str> {
        links(fill).into_iter().filter(|name| process_plate(name).is_none() && self.is_spot(name)).collect()
    }
}

/// One trap: its outline, its paint (the spreading fill, tinted) with its opacity, and the sources
/// it spreads from and into (indices into the sources given to [`traps`]).
#[derive(Clone, Debug)]
pub struct TrapPiece {
    pub path: PathData,
    pub paint: Paint,
    /// That of the source it spreads from ([`TrapSource::opacity`]). For a pattern, which has no tint of its own,
    /// it is multiplied by the tint.
    pub opacity: f32,
    pub from: usize,
    pub into: usize,
}

/// The fill that an object with appearance `a` traps with: its top one that draws. A hidden fill, one
/// of no paint, one at 0% opacity and a gradient whose stops are all at 0% don't.
fn top_item(a: &Appearance) -> Option<&AppearanceItem> {
    let clear = |p: &Paint| matches!(p, Paint::Gradient(g) if g.gradient.stops.iter().all(|s| s.opacity <= 0.0));
    let draws = |i: &&AppearanceItem| i.is_fill() && i.opacity() > 0.0 && crate::paints(i) && !clear(i.paint());
    a.items.iter().rev().find(draws)
}

/// Can an object filled with `p` trap? Not one without a fill, with Registration (as a gradient
/// stop too), with a gradient that draws nothing, or with a freeform or contour gradient, whose
/// colors depend on the size or the outline of what it paints, so a trap could not go on with them.
pub fn can_trap(p: &Paint) -> bool {
    match p {
        Paint::None => false,
        Paint::Solid { .. } => !p.is_registration(),
        Paint::Gradient(g) => {
            let stops = &g.gradient.stops;
            !matches!(g.gradient.kind, GradientKind::Freeform | GradientKind::Contour)
                && stops.iter().any(|s| s.opacity > 0.0)
                && !stops.iter().any(|s| s.swatch.as_deref() == Some(REGISTRATION))
        }
        Paint::Pattern { .. } => true,
    }
}

/// The fill a source traps with, a gradient fixed to its place on the source's box. `None` when it
/// can't trap ([`can_trap`]).
fn placed_fill(s: &TrapSource) -> Option<Paint> {
    if !can_trap(&s.fill) {
        return None;
    }
    let mut fill = s.fill.clone();
    if let Paint::Gradient(g) = &mut fill {
        g.pin(s.path.bounds().filter(|_| finite(&s.path))?);
    }
    Some(fill)
}

/// How many points around the strip along a shared edge are tried.
const EDGE_SAMPLES: usize = 128;

/// Points along the edge where `a` and `b` meet or face each other across a gap within the trap's
/// reach, each on the outline of `a` and on that of `b`. Empty when they don't meet. An error when no strip
/// shows whether they do, because one can't be made.
fn edge_points(a: &PathData, b: &PathData, o: &TrapOptions) -> Result<(Vec<Point>, Vec<Point>), po::PathOpsError> {
    let precision = o.precision.min(po::DEFAULT_PRECISION);
    let strip = |a, b| po::try_trap_band(a, FillRule::NonZero, b, FillRule::NonZero, o.thickness, o.height_width, precision);
    let mut band = strip(a, b);
    if !band.as_ref().is_ok_and(|band| !band.is_empty()) {
        // A sharp corner of `b` can reach `a` across a gap that `a` doesn't reach across.
        let back = strip(b, a)?;
        if !back.is_empty() {
            band = Ok(back);
        }
    }
    let band = band?;
    let Some(near) = band.bounds() else { return Ok(Default::default()) };
    let near = near.inflate(o.thickness + precision, o.thickness * o.height_width + precision);
    let segments = |p: &PathData| p.to_bezpath().segments().map(|s| (s, s.bounding_box())).filter(|(_, b)| b.overlaps(near)).collect::<Vec<_>>();
    let (a, b) = (segments(a), segments(b));
    // The nearest point on `segments`; those whose box is farther than one already found are skipped,
    // so detailed art costs one box check a segment.
    let onto = |segments: &[(PathSeg, Rect)], p: Point| {
        let mut best: Option<(f64, Point)> = None;
        for (s, b) in segments {
            let (dx, dy) = ((b.x0 - p.x).max(p.x - b.x1).max(0.0), (b.y0 - p.y).max(p.y - b.y1).max(0.0));
            if best.is_none_or(|(d, _)| dx * dx + dy * dy < d) {
                let n = s.nearest(p, 1e-6);
                if best.is_none_or(|(d, _)| n.distance_sq < d) {
                    best = Some((n.distance_sq, s.eval(n.t)));
                }
            }
        }
        best.map(|(_, p)| p)
    };
    // The strip also has sides and an edge deep in `b`. All of it is brought to the edge that
    // faces `a`; its sides end up at the corners, which count once.
    let mut pairs: Vec<(Point, Point)> = vec![];
    for p in around(&band) {
        let Some(on_a) = onto(&a, p) else { continue };
        let Some(on_b) = onto(&b, on_a) else { continue };
        if pairs.last().is_none_or(|(pa, pb)| pa.distance(on_a) > 1e-6 || pb.distance(on_b) > 1e-6) {
            pairs.push((on_a, on_b));
        }
    }
    Ok(pairs.into_iter().unzip())
}

/// [`EDGE_SAMPLES`] points spread evenly along the outline of `band`.
fn around(band: &PathData) -> Vec<Point> {
    let segments: Vec<_> = band.to_bezpath().segments().map(|s| (s, s.arclen(1e-3))).collect();
    let step = segments.iter().map(|(_, len)| len).sum::<f64>() / EDGE_SAMPLES as f64;
    if !(step.is_finite() && step > 0.0) {
        return vec![];
    }
    let mut points = Vec::with_capacity(EDGE_SAMPLES);
    // How far into the segment the next point lies.
    let mut next = step / 2.0;
    for (s, len) in segments {
        while next < len && points.len() < EDGE_SAMPLES {
            points.push(s.eval(s.inv_arclen(next, 1e-3)));
            next += step;
        }
        next -= len;
    }
    points
}

/// How near the end of a run, in fractions of one, an edge of a repeating gradient at most still
/// lies on it ([`seam_slack`]).
const SEAM_SLACK: f64 = 0.01;

/// How far a circle drawn with four curves strays from a round one, in parts of its radius.
const ROUND_ERROR: f64 = 3e-4;

/// The last ring of a repeating gradient that a trap can go on with: the offsets of stops farther out
/// run together.
const MAX_HELD_RING: f64 = 10_000.0;

/// How far from an edge, in points, at most [`ends_at_seam`] looks for the object, and a run that ends
/// at the edge can end by the precision of the visible areas.
const SEAM_STEP: f64 = 4.0 * po::DEFAULT_PRECISION;

/// `p` moved `by` points the way the runs of a gradient follow each other there.
fn along_runs(geom: &GradientGeom, kind: GradientKind, p: Point, by: f64) -> Point {
    let middle = geom.focal.filter(|_| kind == GradientKind::Radial).unwrap_or(geom.start);
    let along = if kind == GradientKind::Linear { geom.end - geom.start } else { p - middle };
    p + along * (by / along.hypot())
}

/// How near the end of a run, in fractions of one, `points` count as on it: as near as the precision of
/// the visible areas and of circles puts an edge drawn there. `run_at` gives the run at a point.
fn seam_slack(geom: &GradientGeom, kind: GradientKind, points: &[Point], run_at: impl Fn(Point) -> f64) -> f64 {
    let round = if kind == GradientKind::Linear { 0.0 } else { ROUND_ERROR };
    let slack = |p: &Point| (run_at(along_runs(geom, kind, *p, SEAM_STEP)) - run_at(*p)).abs() + round * run_at(*p).abs();
    points.iter().map(slack).fold(1e-6, f64::max).min(SEAM_SLACK)
}

/// Where one run of a gradient ends and the next starts along `points`, does the area `visible` that
/// it paints lie on the side of the run that ends? Looked for next to the points, since other parts
/// of the object can lie anywhere.
fn ends_at_seam(geom: &GradientGeom, kind: GradientKind, visible: &PathData, points: &[Point]) -> bool {
    let outline = visible.to_bezpath();
    let inside = |by: f64| {
        let moved = |p: &Point| along_runs(geom, kind, *p, by);
        let holds = |p: &Point| p.x.is_finite() && p.y.is_finite() && craft_geom::hit::fill_contains(&outline, FillRule::NonZero, *p);
        points.iter().map(moved).filter(holds).count()
    };
    // The nearest side counts: a longer step can cross a thin object or reach another part.
    let mut sides = [0.01, 0.1, 1.0].into_iter().map(|part| (inside(-SEAM_STEP * part), inside(SEAM_STEP * part)));
    sides.find(|(before, past)| before != past).is_none_or(|(before, past)| before > past)
}

/// `fill`, on the area `visible`, with a gradient that repeats cut down to the runs its edge along
/// `points` shows, so that where a run ends at the edge it goes on with its last color past it
/// instead of starting over. One that would need more than [`MAX_SPREAD_STOPS`] stops for that is a
/// [`TrapFailure`].
fn held(fill: &Paint, visible: &PathData, points: &[Point]) -> Result<Paint, TrapFailure> {
    let Paint::Gradient(g) = fill else { return Ok(fill.clone()) };
    let (kind, runs) = (g.gradient.kind, f64::from(g.gradient.repeat_count()));
    let (Some(geom), Some(start), Some(end)) = (g.geom, g.gradient.stops.first(), g.gradient.stops.last()) else { return Ok(fill.clone()) };
    if g.gradient.spread != GradientSpread::Repeat || kind == GradientKind::Conic {
        return Ok(fill.clone());
    }
    let run_at = |p: Point| geom.param_at(kind, p) * runs;
    let (low, high) = points.iter().map(|p| run_at(*p)).fold((f64::INFINITY, f64::NEG_INFINITY), |(l, h), r| (l.min(r), h.max(r)));
    let slack = seam_slack(&geom, kind, points, run_at);
    // No run ends in the middle of the rings.
    let on_seam = |run: f64| (run - run.round()).abs() <= slack && (kind == GradientKind::Linear || run.round() > 0.0);
    if !on_seam(low) && !on_seam(high) {
        return Ok(fill.clone()); // No run ends at the edge: the gradient repeats past it as in the object.
    }
    // Rounding can put the end of a run a hair past it.
    let (mut first, mut last) = ((low + 1e-6).floor(), (high - 1e-6).ceil());
    let seam = low.round();
    if on_seam(low) && on_seam(high) && high.round() == seam {
        // The whole edge lies where one run ends and the next starts: the object shows one of them.
        (first, last) = if ends_at_seam(&geom, kind, visible, points) { (seam - 1.0, seam) } else { (seam, seam + 1.0) };
    }
    if kind != GradientKind::Linear {
        (first, last) = (first.max(0.0), last.max(1.0)); // Nothing lies inside the middle of the rings.
    }
    let count = last - first;
    if !(count.is_finite() && count >= 1.0) {
        return Ok(fill.clone());
    }
    let count = count as u32; // Clamped where it is far past the limit below.
    let at = |offset: f64, s: &GradientStop| GradientStop { offset: offset as f32, ..s.clone() };
    // Each run has a stop at both of its ends.
    let (before, after) = ((start.offset > 0.0).then(|| at(0.0, start)), (end.offset < 1.0).then(|| at(1.0, end)));
    let run: Vec<GradientStop> = before.into_iter().chain(g.gradient.stops.iter().cloned()).chain(after).collect();
    let far = kind != GradientKind::Linear && last > MAX_HELD_RING;
    if far || (count as usize).saturating_mul(run.len()) > MAX_SPREAD_STOPS {
        return Err(TrapFailure::TooManyStops);
    }
    // The rings start at the middle, so the runs the edge shows are the outer ones of the rings up to
    // the last. Inside them the first color goes on.
    let (skipped, whole, placed) = if kind == GradientKind::Linear {
        let vector = geom.end - geom.start;
        let (start, end) = (geom.start + vector * (first / runs), geom.start + vector * (last / runs));
        (0.0, f64::from(count), GradientGeom { start, end, ..geom })
    } else {
        (first, last, geom.levels_scaled(kind, last / runs))
    };
    let stops = (0..count)
        .flat_map(|k| run.iter().map(move |s| (f64::from(k), s)))
        .map(|(k, s)| at((skipped + k + f64::from(s.offset)) / whole, s))
        .collect();
    let mut g = g.clone();
    g.geom = Some(placed);
    g.gradient.stops = stops;
    (g.gradient.spread, g.gradient.repeats, g.swatch) = (GradientSpread::Pad, 1, None);
    Ok(Paint::Gradient(g))
}

/// The colors and opacities `fill` has at `points`: a solid color's one, and a placed gradient's one
/// for each point. `None` for a pattern.
fn colors_at(fill: &Paint, points: &[Point]) -> Option<Vec<(Color, f32)>> {
    match fill {
        Paint::Solid { color, .. } => Some(vec![(*color, 1.0)]),
        // The box only matters to a gradient without a place of its own.
        Paint::Gradient(g) => g.colors_at(Rect::ZERO, points),
        Paint::None | Paint::Pattern { .. } => None,
    }
}

/// The names of the swatches the colors of `fill` are linked to.
fn links(fill: &Paint) -> BTreeSet<&str> {
    match fill {
        Paint::Solid { swatch, .. } => swatch.as_deref().into_iter().collect(),
        Paint::Gradient(g) => g.gradient.stops.iter().filter_map(|s| s.swatch.as_deref()).collect(),
        Paint::None | Paint::Pattern { .. } => BTreeSet::new(),
    }
}

/// `fill` with each color replaced by how much of swatch `name` it puts down, as a gray.
fn share_of(fill: &Paint, name: &str) -> Paint {
    let mut shares = fill.clone();
    shares.map_links(&mut |color, swatch, tint| {
        *color = Color::gray(if swatch.as_deref() == Some(name) { ink_amount(*tint) } else { 0.0 });
        true
    });
    if let Paint::Gradient(g) = &mut shares {
        g.gradient.method = GradientMethod::Classic;
    }
    shares
}

fn finite(p: &PathData) -> bool {
    p.subpaths.iter().flat_map(|sp| sp.anchors.iter()).all(|a| a.p.x.is_finite() && a.p.y.is_finite())
}

/// Is `a` lighter than `b`, each on average and as it looks on white paper? Higher L*; at equal
/// lightness, less ink.
fn lighter(a: &[(Color, f32)], b: &[(Color, f32)]) -> bool {
    let mean = |v: &[(Color, f32)], f: &dyn Fn(Color) -> f32| v.iter().map(|(c, o)| f(*c) * o).sum::<f32>() / v.len().max(1) as f32;
    // How much darker than paper.
    let dark = |c: Color| 100.0 - c.to_lab().l;
    let (da, db) = (mean(a, &dark), mean(b, &dark));
    if (da - db).abs() > 1e-3 {
        return da < db;
    }
    let ink = |c: Color| c.to_cmyk().iter().sum::<f32>();
    mean(a, &ink) < mean(b, &ink)
}

/// Does `fill`, that of `source`, print 100% black with other inks under it at one of `points` where it shows?
fn rich_black_at(source: &TrapSource, fill: &Paint, points: &[Point]) -> bool {
    let Some(process) = colors_at(&process_fill(source, fill), points) else { return false };
    let spots: Vec<_> = source.own_spots(fill).into_iter().filter_map(|name| colors_at(&share_of(fill, name), points)).collect();
    process.iter().enumerate().any(|(at, (color, opacity))| {
        let spot: f32 = spots.iter().filter_map(|tints| tints.get(at)).map(|(tint, _)| inks_of(*tint)[3]).sum();
        shows(*opacity) && matches!(*color, Color::Cmyk { c, m, y, k } if k >= 0.995 && c + m + y + spot > 0.005)
    })
}

/// Is a colour at `opacity` there at all, to a level of 255?
fn shows(opacity: f32) -> bool {
    opacity >= 1.0 / 255.0
}

/// Are the colors `a` and `b` along a shared edge the same on average, to a level of 255 where one
/// is a `gradient`'s?
fn alike(a: &[(Color, f32)], b: &[(Color, f32)], gradient: bool) -> bool {
    let n = a.len().max(b.len());
    let near = if gradient { 1.0 / 255.0 } else { 1e-4 };
    let mut off = [0.0_f32; 5];
    for ((x, ox), (y, oy)) in a.iter().cycle().zip(b.iter().cycle()).take(n) {
        // The formula for inks tells an RGB color next to black from black by whole inks.
        let on_screen = gradient && ![x, y].iter().any(|c| matches!(c, Color::Cmyk { .. }));
        let channels = |c: &Color| {
            let [r, g, b] = c.to_rgb();
            if on_screen { [r, g, b, 0.0] } else { c.to_cmyk() }
        };
        for (sum, (x, y)) in off.iter_mut().zip(channels(x).iter().chain([ox]).zip(channels(y).iter().chain([oy]))) {
            *sum += (x - y).abs();
        }
    }
    off.iter().all(|sum| sum / (n as f32) < near)
}

/// `fill` with each color replaced by the process inks it prints together with its spot ink.
fn plates_of(fill: &Paint) -> Paint {
    let mut plates = fill.clone();
    match &mut plates {
        Paint::Solid { color, .. } => *color = Color::cmyk(0.0, 0.0, 0.0, 0.0),
        Paint::Gradient(g) => {
            g.gradient.method = GradientMethod::Classic;
            for s in &mut g.gradient.stops {
                let [c, m, y, k] = s.plates.take().unwrap_or_default();
                (s.color, s.swatch, s.tint) = (Color::cmyk(c, m, y, k), None, 1.0);
            }
        }
        Paint::None | Paint::Pattern { .. } => {}
    }
    plates
}

/// Do two fills, each given with its points along their shared edge, print the same there (no trap
/// needed): the same colors, from the same swatches and with the same process inks beside them?
fn same_color(a: (&Paint, &[Point]), b: (&Paint, &[Point])) -> bool {
    let has_plates = |f: &Paint| matches!(f, Paint::Gradient(g) if g.gradient.stops.iter().any(|s| s.plates.is_some()));
    let plates = has_plates(a.0) || has_plates(b.0);
    let gradient = [a.0, b.0].iter().any(|f| matches!(f, Paint::Gradient(_)));
    let same = |fa: &Paint, fb: &Paint| match (colors_at(fa, a.1), colors_at(fb, b.1)) {
        (Some(ca), Some(cb)) => alike(&ca, &cb, gradient),
        _ => false,
    };
    same(a.0, b.0)
        && links(a.0).union(&links(b.0)).all(|name| same(&share_of(a.0, name), &share_of(b.0, name)))
        && (!plates || same(&plates_of(a.0), &plates_of(b.0)))
}

/// The inks a solid fill prints: cyan, magenta, yellow and black, or a spot ink by its name. A spot ink
/// named like a process plate prints its tint on that plate ([`vectorcraft_doc::inks::inks`]).
#[derive(Clone, Copy, Debug)]
struct Inks<'a> {
    process: [f32; 4],
    spot: Option<(&'a str, f32)>,
    /// Whether these are the amounts that print. The plates of an RGB or Lab color are only known once it
    /// is converted.
    exact: bool,
}

/// Amounts of an ink this near are the same.
const SAME_INK: f32 = 1e-4;

impl<'a> Inks<'a> {
    fn of(fill: &'a Paint, spot: bool) -> Self {
        match fill {
            Paint::Solid { swatch: Some(name), tint, .. } if spot => {
                let tint = ink_amount(*tint);
                match process_plate(name) {
                    Some(plate) => Inks { process: std::array::from_fn(|i| if i == plate { tint } else { 0.0 }), spot: None, exact: true },
                    None => Inks { process: [0.0; 4], spot: Some((name, tint)), exact: true },
                }
            }
            _ => {
                let color = fill.color();
                let exact = matches!(color, Some(Color::Cmyk { .. } | Color::Gray { .. }));
                Inks { process: color.map_or([0.0; 4], |c| c.to_cmyk()), spot: None, exact }
            }
        }
    }

    /// Is it the paper?
    fn none(&self) -> bool {
        self.process.iter().chain(self.spot.iter().map(|(_, tint)| tint)).all(|ink| *ink <= SAME_INK)
    }

    /// Those that it has more of than `below`, and no others.
    fn over(&self, below: &Inks) -> Self {
        let mut process = self.process;
        for (ink, there) in process.iter_mut().zip(below.process) {
            if *ink <= there + SAME_INK {
                *ink = 0.0;
            }
        }
        let has = |(name, tint): &(&str, f32)| below.spot.is_some_and(|(there, amount)| there == *name && *tint <= amount + SAME_INK);
        Inks { process, spot: self.spot.filter(|ink| !has(ink)), exact: self.exact }
    }
}

/// The paint of a trap that spreads source `from` into source `into`, which covers the art below it as `cover`
/// says. When `into` has as much of one of its
/// inks, it is the process color with the most of each ink that either has, or without those inks where the
/// amounts of `into` are not known: they are less than its color has when the art below shows through it.
/// `None` when it adds no ink, or when how much `into` has is not known for a raster effect.
fn added_paint(from: &TrapSource, into: &TrapSource, cover: Cover, o: &TrapOptions) -> Option<Paint> {
    let below = Inks::of(&into.fill, into.spot);
    if cover == Cover::Changed || below.none() {
        return None;
    }
    // The process color of a spot swatch can have inks that the plate the swatch prints on does not.
    let converted = o.process && from.spot && links(&from.fill) != links(&into.fill);
    if !converted && Inks::of(&from.fill, from.spot).over(&below).none() {
        return None;
    }
    let paint = trap_paint(&from.fill, o).0;
    let whole = Inks::of(&paint, from.spot);
    let added = whole.over(&below);
    if added.none() {
        return None;
    }
    // A trap of a color whose plates are not known, or one that only has inks to add, stays as it is.
    if added.process == whole.process || !whole.exact {
        return Some(paint);
    }
    // A shared ink that is left out stays in a file with overprint mode 1. Others, such as PDF/A-2, replace
    // it by 0%, so the trap has it itself where its amount is known.
    let known = cover == Cover::Opaque && below.exact;
    let [c, m, y, k] = std::array::from_fn(|i| if known { whole.process[i].max(below.process[i]) } else { added.process[i] });
    Some(Paint::solid(Color::cmyk(c, m, y, k)))
}

/// The process inks of `color`, a gray as black ink.
fn inks_of(color: Color) -> [f32; 4] {
    match color {
        Color::Gray { k } => [0.0, 0.0, 0.0, k],
        c => c.to_cmyk(),
    }
}

/// How much of an ink prints where two amounts of it are printed over each other.
fn layered(a: f32, b: f32) -> f32 {
    1.0 - (1.0 - a) * (1.0 - b)
}

/// The process inks that stop `s` of a gradient of `source` prints. `None` for an RGB or Lab color, whose
/// plates are only known once it is converted.
fn stop_process(source: &TrapSource, s: &GradientStop) -> Option<[f32; 4]> {
    let Some(name) = s.swatch.as_deref().filter(|name| source.is_spot(name)) else {
        return matches!(s.color, Color::Cmyk { .. } | Color::Gray { .. }).then(|| inks_of(s.color).map(ink_amount));
    };
    let mut inks = s.plates.unwrap_or_default().map(ink_amount);
    if let Some(plate) = process_plate(name) {
        inks[plate] = layered(inks[plate], ink_amount(s.tint));
    }
    Some(inks)
}

/// `fill`, that of `source` or made from it, with each color whose process inks are known replaced by them,
/// without its spot inks.
fn process_fill(source: &TrapSource, fill: &Paint) -> Paint {
    let mut process = fill.clone();
    match &mut process {
        Paint::Solid { color, .. } => {
            let inks = Inks::of(fill, source.spot);
            if inks.exact {
                let [c, m, y, k] = inks.process;
                *color = Color::cmyk(c, m, y, k);
            }
        }
        Paint::Gradient(g) => {
            for s in &mut g.gradient.stops {
                if let Some([c, m, y, k]) = stop_process(source, s) {
                    s.color = Color::cmyk(c, m, y, k);
                }
            }
        }
        Paint::None | Paint::Pattern { .. } => {}
    }
    process
}

/// Are the amounts of ink that `fill`, that of `source` or made from it, prints known? They are not for a
/// pattern, for an RGB or Lab color, and between the stops of a gradient that does not mix them as inks.
fn known_inks(source: &TrapSource, fill: &Paint) -> bool {
    match fill {
        Paint::Solid { .. } => Inks::of(fill, source.spot).exact,
        Paint::Gradient(g) => g.gradient.method == GradientMethod::Classic && g.gradient.stops.iter().all(|s| stop_process(source, s).is_some()),
        Paint::None | Paint::Pattern { .. } => false,
    }
}

/// A process ink by its place in cyan, magenta, yellow and black, or a spot ink with a plate of its own by
/// its name.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Ink<'a> {
    Process(usize),
    Spot(&'a str),
}

/// How much of each ink a fill has at some points: at each of them, or once for a solid color.
struct InksAt<'a> {
    process: Vec<[f32; 4]>,
    spots: Vec<(&'a str, Vec<f32>)>,
}

impl<'a> InksAt<'a> {
    /// Those of `fill`, that of `source` or made from it, at `points`. A color that has faded out has none.
    fn of(source: &TrapSource, fill: &'a Paint, points: &[Point]) -> Self {
        let read = |fill: &Paint| -> Vec<[f32; 4]> {
            let colors = colors_at(fill, points).unwrap_or_default();
            colors.into_iter().map(|(color, opacity)| if shows(opacity) { inks_of(color).map(ink_amount) } else { [0.0; 4] }).collect()
        };
        let tints = |name| read(&share_of(fill, name)).into_iter().map(|[_, _, _, tint]| tint).collect();
        let spots = source.own_spots(fill).into_iter().map(|name| (name, tints(name))).collect();
        InksAt { process: read(&process_fill(source, fill)), spots }
    }

    /// The amounts of `ink`.
    fn amounts(&self, ink: Ink) -> Vec<f32> {
        match ink {
            Ink::Process(plate) => self.process.iter().map(|inks| inks[plate]).collect(),
            Ink::Spot(name) => self.spots.iter().find(|(there, _)| *there == name).map_or_else(|| vec![0.0], |(_, tints)| tints.clone()),
        }
    }

    /// Has it more of `ink` than `other` at some point?
    fn more_than(&self, other: &InksAt, ink: Ink) -> bool {
        let (a, b) = (self.amounts(ink), other.amounts(ink));
        a.iter().cycle().zip(b.iter().cycle()).take(a.len().max(b.len())).any(|(a, b)| *a > b + SAME_INK)
    }

    /// Has it more of any ink than `other` at some point?
    fn adds_to(&self, other: &InksAt) -> bool {
        (0..4).map(Ink::Process).chain(self.spots.iter().map(|(name, _)| Ink::Spot(name))).any(|ink| self.more_than(other, ink))
    }
}

/// The process inks of each color of `paint`, that of `source` or made from it, where they are known.
fn stops_process(source: &TrapSource, paint: &Paint) -> Vec<[f32; 4]> {
    match paint {
        Paint::Solid { .. } => vec![Inks::of(paint, source.spot).process],
        Paint::Gradient(g) => g.gradient.stops.iter().filter_map(|s| stop_process(source, s)).collect(),
        Paint::None | Paint::Pattern { .. } => vec![],
    }
}

/// The inks that `paint`, made from the fill of `source`, puts down. In a file, a gradient replaces each ink
/// that one of its stops has, however little, also where it has none of it.
fn inks_put_down<'a>(source: &TrapSource, paint: &'a Paint) -> Vec<Ink<'a>> {
    let stops = stops_process(source, paint);
    let process = (0..4).filter(|plate| stops.iter().any(|inks| inks[*plate] > 0.0)).map(Ink::Process);
    process.chain(source.own_spots(paint).into_iter().map(Ink::Spot)).collect()
}

/// `paint`, made from the fill of `source`, without the spot inks `names`: only the process inks beside them
/// are left.
fn without_spots(source: &TrapSource, paint: &Paint, names: &[&str]) -> Paint {
    let mut paint = paint.clone();
    match &mut paint {
        Paint::Solid { swatch: Some(name), .. } if names.contains(&name.as_str()) => paint = Paint::solid(Color::cmyk(0.0, 0.0, 0.0, 0.0)),
        Paint::Gradient(g) if !names.is_empty() => {
            g.swatch = None;
            for s in g.gradient.stops.iter_mut().filter(|s| s.swatch.as_deref().is_some_and(|name| names.contains(&name))) {
                let [c, m, y, k] = stop_process(source, s).unwrap_or_default();
                s.set_color(Color::cmyk(c, m, y, k), None);
            }
        }
        _ => {}
    }
    paint
}

/// `paint`, made from the fill of `source`, with the process inks of each of its colors changed by `change`.
fn with_process(source: &TrapSource, paint: &Paint, change: impl Fn([f32; 4]) -> [f32; 4]) -> Paint {
    let mut paint = paint.clone();
    match &mut paint {
        Paint::Solid { .. } => {
            let [c, m, y, k] = change(Inks::of(&paint, source.spot).process);
            paint = Paint::solid(Color::cmyk(c, m, y, k));
        }
        Paint::Gradient(g) => {
            for s in &mut g.gradient.stops {
                let Some(before) = stop_process(source, s) else { continue };
                let inks = change(before);
                if inks == before {
                    continue;
                }
                g.swatch = None;
                let Some(name) = s.swatch.clone().filter(|name| process_plate(name).is_none() && source.is_spot(name)) else {
                    let [c, m, y, k] = inks;
                    s.set_color(Color::cmyk(c, m, y, k), None);
                    continue;
                };
                // The color of the stop shows its process inks layered over the tint of its spot ink.
                if let Some(color) = source.stop_spots.get(&name).copied().flatten() {
                    let cms = vectorcraft_doc::color::cms::active();
                    let ink = cms.to_cmyk(&color.tinted(ink_amount(s.tint)), cms.settings().intent);
                    let [c, m, y, k] = std::array::from_fn(|i| layered(ink[i], inks[i]));
                    let tint = s.tint;
                    s.set_color(Color::cmyk(c, m, y, k), Some((name, tint)));
                }
                s.plates = Some(inks);
            }
        }
        Paint::None | Paint::Pattern { .. } => {}
    }
    paint
}

/// The points where the inks of two fills are compared in the trap `band`: points around it and the corners of
/// each of its contours, however short.
fn trap_points(band: &PathData) -> Vec<Point> {
    around(band).into_iter().chain(band.subpaths.iter().flat_map(|contour| contour.anchors.iter().map(|a| a.p))).collect()
}

/// The paint of a trap that spreads `spreads`, the fill of source `from`, into `fill`, that of source `into`,
/// where one of the two is a gradient or a pattern. `band` is the outline of the trap, and `cover` tells how
/// `into` covers the art below it. `None` when it adds no ink there, or when how much `into` has is not known
/// for a raster effect. A pattern, and a gradient whose plates are not known, stay as they are.
///
/// A gradient beside a solid color can have less of an ink than the other at one of its stops. The trap is then
/// that gradient with the most of each ink that either has at its stops, so it has less nowhere. Between two
/// gradients, and where the amounts of `fill` are not known, it leaves out an ink that it would lower at one of
/// the points compared.
fn added_along(
    (from, spreads): (&TrapSource, &Paint),
    (into, fill): (&TrapSource, &Paint),
    cover: Cover,
    band: &PathData,
    o: &TrapOptions,
) -> Option<Paint> {
    let paint = trap_paint(spreads, o).0;
    if [spreads, fill].iter().any(|f| matches!(f, Paint::Pattern { .. })) {
        return Some(paint);
    }
    if cover == Cover::Changed {
        return None;
    }
    let exact = known_inks(from, &paint);
    if !exact && matches!(paint, Paint::Gradient(_)) {
        return Some(paint);
    }
    let points = &trap_points(band);
    let below = InksAt::of(into, fill, points);
    // The process color of a spot swatch can have inks that the plate the swatch prints on does not.
    let converted = o.process && !links(spreads).is_empty() && links(spreads) != links(fill);
    if !converted && !InksAt::of(from, spreads, points).adds_to(&below) {
        return None;
    }
    let trap = InksAt::of(from, &paint, points);
    if !trap.adds_to(&below) {
        return None;
    }
    if !exact {
        return Some(paint);
    }
    let gradients = [&paint, fill].iter().all(|f| matches!(f, Paint::Gradient(_)));
    let known = cover == Cover::Opaque && known_inks(into, fill) && !gradients;
    let (own, there) = (stops_process(from, &paint), stops_process(into, fill));
    let has_less = |plate: usize| own.iter().any(|a| there.iter().any(|b| a[plate] + SAME_INK < b[plate]));
    let is_lowered = |ink: &Ink| match ink {
        Ink::Process(plate) if known => has_less(*plate),
        ink => below.more_than(&trap, *ink),
    };
    let lowered: Vec<Ink> = inks_put_down(from, &paint).into_iter().filter(is_lowered).collect();
    let spots: Vec<&str> = lowered.iter().filter_map(|ink| if let Ink::Spot(name) = ink { Some(*name) } else { None }).collect();
    let kept = without_spots(from, &paint, &spots);
    let lowers = |plate: usize| lowered.contains(&Ink::Process(plate));
    let most = |a: [f32; 4], b: [f32; 4]| std::array::from_fn(|i| a[i].max(b[i]));
    let made = match (&kept, fill) {
        _ if !(0..4).any(lowers) => kept,
        (Paint::Solid { .. }, Paint::Gradient(_)) if known => {
            let added = Inks::of(&kept, from.spot).process;
            return Some(with_process(into, &without_spots(into, fill, &into.own_spots(fill)), |inks| most(inks, added)));
        }
        (Paint::Gradient(_), Paint::Solid { .. }) if known => {
            let there = Inks::of(fill, into.spot).process;
            with_process(from, &kept, |inks| most(inks, there))
        }
        _ => with_process(from, &kept, |inks| std::array::from_fn(|i| if lowers(i) { 0.0 } else { inks[i] })),
    };
    InksAt::of(from, &made, points).adds_to(&below).then_some(made)
}

/// The sources of traps, for what lies below one ([`clear_of_inks_below`]).
struct Stack<'a> {
    sources: &'a [TrapSource],
    /// The bounds of the sources that draw.
    boxes: Vec<Option<Rect>>,
    /// Those that pass over each other, where which one is in front depends on the place.
    woven: &'a HashSet<usize>,
}

/// `band`, a trap painted with `paint` that lies on source `into` of `stack`, without what lies on sources below
/// `into` that show through it, for its overprint or because it is not opaque, and give more of an ink there
/// than the trap has. `cover` tells how a source shows the art below it, and `through` how `into` shows a given
/// source below it. Fails when a cut can't be made, and when the cuts take more steps than a check of a 3D
/// effect has left.
fn clear_of_inks_below(
    mut band: PathData,
    (paint, spot): (&Paint, bool),
    stack: &Stack,
    into: usize,
    (cover, through): (impl Fn(usize) -> Cover, impl Fn(usize) -> Cover),
) -> Result<PathData, TrapFailure> {
    let opaque = cover(into) == Cover::Opaque;
    let Some(over) = stack.sources.get(into).filter(|s| s.overprint || !opaque) else { return Ok(band) };
    let Some(bounds) = band.bounds() else { return Ok(band) };
    // `into` is in front all over the band, so a later source that is there is raised under it.
    let woven = |i: usize| stack.woven.contains(&i);
    let under = |i: usize| i < into || (i > into && woven(into) && woven(i));
    let near =
        |(i, (s, b)): (usize, (_, &Option<Rect>))| (under(i) && b.is_some_and(|b| b.overlaps(bounds))).then(|| (s, cover(i), through(i), woven(i)));
    let below: Vec<(&TrapSource, Cover, Cover, bool)> = stack.sources.iter().zip(&stack.boxes).enumerate().rev().filter_map(near).collect();
    let cut = |a: &PathData, b: &PathData, rule, op| {
        if !spend_boolean_work([a, b]) {
            return Err(TrapFailure::TooManyPairs);
        }
        po::try_boolean(a, FillRule::NonZero, b, rule, op, po::DEFAULT_PRECISION).map_err(TrapFailure::Refused)
    };
    let (trap, own) = (Inks::of(paint, spot), Inks::of(&over.fill, over.spot));
    // How much of an ink another fill has: the process ink `Ok(i)`, or the spot ink of the trap.
    let amount = |of: &Inks, ink: Result<usize, &str>| match ink {
        Ok(i) => of.process.get(i).copied().unwrap_or_default(),
        Err(name) => of.spot.filter(|(there, _)| *there == name).map_or(0.0, |(_, amount)| amount),
    };
    for ink in (0..4).map(Ok).chain(trap.spot.map(|(name, _)| Err(name))) {
        let (most, own) = (amount(&trap, ink), amount(&own, ink));
        // An ink of an opaque `into` itself takes the place of the same one below it.
        if most <= SAME_INK || (opaque && own > SAME_INK) {
            continue;
        }
        // Where the ink of the art below still shows, from the top down.
        let mut shows = band.clone();
        for (s, cover, through, woven) in &below {
            if shows.is_empty() || band.is_empty() {
                break;
            }
            // A gradient or pattern can have any amount of it.
            let known = matches!(s.fill, Paint::Solid { .. }) && !s.fill.is_registration();
            let there = if known { amount(&Inks::of(&s.fill, s.spot), ink) } else { f32::INFINITY };
            // Two amounts that multiply give more than either.
            let mixed = [(*through, own > SAME_INK && there > SAME_INK), (*cover, there > SAME_INK)];
            let mixed = mixed.iter().any(|(cover, both)| *cover >= Cover::Mixed || (*cover == Cover::Multiplied && *both));
            let hidden = *through == Cover::Opaque && (!over.overprint || own > SAME_INK);
            if !hidden && (mixed || there > most + SAME_INK) {
                let hit = cut(&shows, &s.path, s.rule, po::BoolOp::Intersect)?;
                band = cut(&band, &hit, FillRule::NonZero, po::BoolOp::Difference)?;
            }
            // An opaque fill hides the ink below it when it has some itself, and all inks when it doesn't
            // overprint. Which of two is in front is not known here where they pass over each other.
            if !*woven && *cover == Cover::Opaque && (!s.overprint || there > SAME_INK) {
                shows = cut(&shows, &s.path, s.rule, po::BoolOp::Difference)?;
            }
        }
    }
    Ok(band)
}

/// The paint of a trap that spreads the fill `p`, and its opacity.
fn trap_paint(p: &Paint, o: &TrapOptions) -> (Paint, f32) {
    let mut paint = p.clone();
    if matches!(p, Paint::Pattern { .. }) {
        return (paint, o.tint);
    }
    // A colour linked to a swatch shows it at `tint` already, so tinting it again gives the swatch
    // at `tint × t` ([`Color::tinted`] multiplies in every model).
    let mut changed = o.tint < 1.0;
    paint.map_links(&mut |color, swatch, tint| {
        *color = color.tinted(o.tint);
        if swatch.is_some() && o.process {
            let [c, m, y, k] = color.to_cmyk();
            (*color, *swatch, changed) = (Color::cmyk(c, m, y, k), None, true);
        } else if swatch.is_some() {
            *tint = ink_amount(*tint) * o.tint;
        }
        true
    });
    if let Paint::Gradient(g) = &mut paint {
        for plate in g.gradient.stops.iter_mut().filter_map(|s| s.plates.as_mut()).flatten() {
            *plate *= o.tint;
        }
        if changed {
            // No longer the gradient of its swatch.
            g.swatch = None;
        }
    }
    (paint, 1.0)
}

/// Where some sources are raised over others, for a stack of the sources with the given indices.
pub(crate) type WeavesOf<'a> = &'a dyn Fn(&[usize]) -> Vec<po::Weave>;

/// What shows of the sources ([`visible`]).
struct Visible {
    /// The visible part of each source: the faces of their arrangement that it is the top one of.
    parts: Vec<PathData>,
    /// The pairs `(i, j)` of patterns where `i` shows in front of `j` in some place, whichever comes later in the
    /// stack. There are none without weaves, where the later one always is in front.
    over: HashSet<(usize, usize)>,
    /// The sources that the weaves let pass over each other, with those between them in the stack, which a
    /// raised one passes over too.
    woven: HashSet<usize>,
}

/// What shows of `sources`. Those that paint no fill hide nothing and have no visible part. `weaves` raise some
/// of them over others. Fails when the part of one of them can't be found.
fn visible(sources: &[TrapSource], weaves: WeavesOf) -> Result<Visible, po::PathOpsError> {
    let is_pattern = |i: usize| sources.get(i).is_some_and(|s| matches!(s.fill, Paint::Pattern { .. }));
    let mut over = HashSet::new();
    let mut shapes = vec![];
    let mut kept = vec![];
    for (i, s) in sources.iter().enumerate() {
        if !s.fill.is_none() && !s.path.is_empty() && finite(&s.path) {
            shapes.push(po::Shape::new(s.path.clone(), s.rule, i as u64));
            kept.push(i);
        }
    }
    let mut faces: Vec<Vec<PathData>> = vec![vec![]; sources.len()];
    let weaves = weaves(&kept);
    for r in po::try_regions_woven(&shapes, &weaves, po::DEFAULT_PRECISION, po::WovenSplit::Front)? {
        let mut stack = r.sources.iter().filter_map(|&si| shapes.get(si)).map(|s| s.key as usize).rev();
        if let Some(front) = stack.next().filter(|&i| !weaves.is_empty() && is_pattern(i)) {
            over.extend(stack.filter(|&j| is_pattern(j)).map(|j| (front, j)));
        }
        if let Some(face) = r.sources.last().and_then(|&si| shapes.get(si)).and_then(|s| faces.get_mut(s.key as usize)) {
            face.push(r.path);
        }
    }
    let parts = united(faces)?;
    let span = |w: &po::Weave| w.parts.iter().map(|p| p.start).min().unwrap_or(0)..w.parts.iter().map(|p| p.end).max().unwrap_or(0);
    let woven = weaves.iter().flat_map(span).filter_map(|i| kept.get(i).copied()).collect();
    Ok(Visible { parts, over, woven })
}

/// The `faces` of each source as one path. Fails when those of one of them can't be united.
fn united(faces: Vec<Vec<PathData>>) -> Result<Vec<PathData>, po::PathOpsError> {
    let part = |mut faces: Vec<PathData>| match faces.len() {
        0 => Ok(PathData::default()),
        1 => Ok(faces.pop().unwrap_or_default()),
        _ => po::try_unite_all(&faces.iter().map(|p| (p, FillRule::NonZero)).collect::<Vec<_>>()),
    };
    faces.into_iter().map(part).collect()
}

/// Has [`visible`] given no areas at all, though one of `sources` has some? The shapes are then too
/// complex to find the visible areas of. A shape about as thin as the precision doesn't count.
fn lost(sources: &[TrapSource], visible: &[PathData]) -> bool {
    let shows = |s: &TrapSource| {
        let Some(b) = s.path.bounds().filter(|_| !s.fill.is_none() && finite(&s.path)) else { return false };
        po::try_area(&s.path, s.rule).map_or(true, |area| area > 4.0 * po::DEFAULT_PRECISION * (b.width() + b.height()))
    };
    visible.iter().all(PathData::is_empty) && sources.iter().any(shows)
}

/// The pairs `(i, j)`, `i < j`, in ascending order, of `rects` (`None`: left out) that come within
/// `reach_x` of each other across x and `reach_y` across y. A sweep over the rects sorted by their
/// left edge, so shapes spread over the page cost about one check each rather than one per pair.
/// `None` when there are more than [`MAX_NEAR_PAIRS`] (many shapes all within reach of each other
/// make the pair list grow with the square of their count) or the sweep examines more than
/// `MAX_NEAR_SCAN` pairs (many shapes sharing an x range, far apart in y).
fn near_pairs(rects: &[Option<Rect>], reach_x: f64, reach_y: f64) -> Option<Vec<(usize, usize)>> {
    near_pairs_within(rects, reach_x, reach_y, MAX_NEAR_SCAN)
}

fn near_pairs_within(rects: &[Option<Rect>], reach_x: f64, reach_y: f64, max_scan: usize) -> Option<Vec<(usize, usize)>> {
    let mut order: Vec<(usize, Rect)> = rects.iter().enumerate().filter_map(|(i, r)| r.map(|r| (i, r))).collect();
    order.sort_unstable_by(|a, b| a.1.x0.total_cmp(&b.1.x0).then(a.0.cmp(&b.0)));
    let mut pairs = vec![];
    let mut scanned = 0usize;
    for (k, &(i, a)) in order.iter().enumerate() {
        // Later rects start at or right of `a`, so only how far right they start can rule them out.
        for &(j, b) in order[k + 1..].iter().take_while(|(_, b)| b.x0 <= a.x1 + reach_x) {
            // Rects sharing an x range but far apart in y are examined without being stored.
            scanned += 1;
            if scanned > max_scan {
                return None;
            }
            if b.y0 <= a.y1 + reach_y && a.y0 <= b.y1 + reach_y {
                if pairs.len() >= MAX_NEAR_PAIRS {
                    return None;
                }
                pairs.push((i.min(j), i.max(j)));
            }
        }
    }
    pairs.sort_unstable();
    Some(pairs)
}

/// Most pairs the sweep in `near_pairs` examines, stored or not (a plain bounds check each).
const MAX_NEAR_SCAN: usize = 1 << 27;

/// Most candidate pairs one trap evaluation keeps; past it no traps are made (the art draws as is).
/// Each pair costs a boolean trap band, so real art stays far below this.
pub const MAX_NEAR_PAIRS: usize = 1 << 20;

/// The traps between `sources` (back to front) with options `o`: for each two sources of
/// fills that can trap ([`can_trap`]) and differ where their visible parts meet, the strip of the darker
/// one's visible part next to the lighter one's, or of the one next to a pattern (the other way
/// round with [`TrapOptions::reverse`]), painted per [`trap_paint`].
/// Empty when no visible edges of different colours meet, or when there are more
/// than [`MAX_NEAR_PAIRS`] candidate pairs, the pair scan is too long, or the visible areas can't be
/// found or a strip can't be made (see [`try_traps`] to tell those apart).
pub fn traps(sources: &[TrapSource], o: &TrapOptions) -> Vec<TrapPiece> {
    try_traps(sources, o).unwrap_or_default()
}

/// [`traps`], but `None` for a [`TrapFailure`], as opposed to `Some` of an empty list when no edges
/// meet or those that do get no trap ([`TrapFailure::NoInk`]).
pub fn try_traps(sources: &[TrapSource], o: &TrapOptions) -> Option<Vec<TrapPiece>> {
    try_woven_traps(sources, &|_| vec![], o)
}

/// Why no traps could be made.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TrapFailure {
    /// There are more than [`MAX_NEAR_PAIRS`] candidate pairs, or the scan for them is too long
    /// (`MAX_NEAR_SCAN` pairs examined), or the traps take more steps than a check of a 3D effect
    /// has left.
    TooManyPairs,
    /// The visible areas of the shapes can't be found, as when the shapes are too complex.
    NoAreas,
    /// The thickness, height-to-width ratio, or precision is non-finite, or the strip along an edge
    /// could not be made or cut to the part visible above the artwork below.
    Refused(po::PathOpsError),
    /// A gradient that repeats needs more than [`MAX_SPREAD_STOPS`] stops to go on past its edge, or
    /// more than 10,000 rings.
    TooManyStops,
    /// Where edges of different colors meet, a trap is not needed, is thinner than the precision or is not known to
    /// add ink, or one of the fills can't trap ([`can_trap`]). Also when it takes too many steps to find out
    /// whether they meet.
    NoInk,
}

/// [`try_traps`] of only the pairs of sources that `wanted` holds for. The other sources still hide
/// the art below them. `around` tells how the groups that a source is in, but not the traps between the two
/// given ones, nor the last source given, show the art below it. The list is empty only when no edges of
/// different colors meet: [`TrapFailure::NoInk`] stands for edges that meet and get no trap.
pub fn try_traps_between(
    sources: &[TrapSource],
    o: &TrapOptions,
    wanted: impl Fn(usize, usize) -> bool,
    around: impl Fn(usize, (usize, usize), Option<usize>) -> Cover,
) -> Result<Vec<TrapPiece>, TrapFailure> {
    woven_traps_between(sources, &|_| vec![], o, wanted, around, Some(MAX_MEET_WORK))
}

/// [`try_traps`] of sources that `weaves` raise over each other in some areas: the traps follow the edges
/// that show there.
pub(crate) fn try_woven_traps(sources: &[TrapSource], weaves: WeavesOf, o: &TrapOptions) -> Option<Vec<TrapPiece>> {
    woven_traps_between(sources, weaves, o, |_, _| true, |_, _, _| Cover::Opaque, None).ok()
}

/// [`try_traps_between`] of sources that `weaves` raise over each other in some areas. With `explain`, it takes at
/// most that many steps of geometry to find out whether edges that get no trap meet. Without it, the list is empty
/// instead of [`TrapFailure::NoInk`].
fn woven_traps_between(
    sources: &[TrapSource],
    weaves: WeavesOf,
    o: &TrapOptions,
    wanted: impl Fn(usize, usize) -> bool,
    around: impl Fn(usize, (usize, usize), Option<usize>) -> Cover,
    explain: Option<u64>,
) -> Result<Vec<TrapPiece>, TrapFailure> {
    let (w, r) = (o.thickness, o.height_width);
    if ![w, r, o.precision].iter().all(|size| size.is_finite()) {
        return Err(TrapFailure::Refused(po::PathOpsError::NonFinite));
    }
    if w <= 0.0 || r <= 0.0 {
        return Ok(vec![]); // `try_trap_band` cuts nothing with these.
    }
    let fills: Vec<Option<Paint>> = sources.iter().map(placed_fill).collect();
    if fills.iter().flatten().count() < 2 && !(explain.is_some() && sources.iter().any(is_barred)) {
        return Ok(vec![]);
    }
    let Visible { parts: vis, over, woven } = visible(sources, weaves).map_err(|_| TrapFailure::NoAreas)?;
    if lost(sources, &vis) {
        return Err(TrapFailure::NoAreas);
    }
    // Only pairs whose visible parts come within the trap's reach can trap (`try_trap_band` rejects
    // the rest by the same bounds), so find those first instead of trying every pair. The hair
    // keeps rounding from rejecting a pair `try_trap_band` would keep.
    let rects: Vec<Option<Rect>> =
        vis.iter().zip(&fills).map(|(p, f)| f.as_ref().and(p.bounds()).filter(|b| [b.x0, b.y0, b.x1, b.y1].iter().all(|v| v.is_finite()))).collect();
    let (w, r) = (w.clamp(po::TRAP_MIN_WIDTH, po::TRAP_MAX_WIDTH), r.clamp(po::TRAP_HEIGHT_WIDTH_RANGE.0, po::TRAP_HEIGHT_WIDTH_RANGE.1));
    let extent = rects.iter().flatten().flat_map(|b| [b.x0, b.y0, b.x1, b.y1]).fold(0.0_f64, |m, v| m.max(v.abs()));
    let hair = 1e-9 * (1.0 + extent + w * r.max(1.0));
    let whole = |s: &TrapSource| s.path.bounds().filter(|_| !s.fill.is_none() && finite(&s.path));
    let stack = Stack { sources, boxes: sources.iter().map(whole).collect(), woven: &woven };
    let mut out = vec![];
    // The pairs of sources whose colors differ where they meet, if they do.
    let mut differ: Vec<(usize, usize)> = vec![];
    let pairs = near_pairs(&rects, w + hair, w * r + hair).ok_or(TrapFailure::TooManyPairs)?;
    for (i, j) in pairs {
        let (Some(fi), Some(fj)) = (&fills[i], &fills[j]) else { continue };
        // A trap goes on with the fill at its place, so between two objects with one fill it would
        // have the colors that are there already.
        if vis[i].is_empty() || vis[j].is_empty() || fi == fj || !wanted(i, j) {
            continue;
        }
        let reads_edge = [fi, fj].iter().any(|f| matches!(f, Paint::Gradient(_)));
        let (pi, pj) = if reads_edge { edge_points(&vis[i], &vis[j], o).map_err(TrapFailure::Refused)? } else { Default::default() };
        if reads_edge && pi.is_empty() {
            // The edge can be too thin to read.
            differ.push((i, j));
            continue;
        }
        let (held_i, held_j) = (held(fi, &vis[i], &pi), held(fj, &vis[j], &pj));
        // One too long to go on with can still take a trap. Its edge shows more than one run, so its
        // own colors tell the two fills apart.
        let (fi, fj) = (held_i.as_ref().unwrap_or(fi), held_j.as_ref().unwrap_or(fj));
        let (ci, cj) = (colors_at(fi, &pi), colors_at(fj, &pj));
        // A gradient that has faded out at the edge has no color there to spread or to trap.
        let clear = |c: &Option<Vec<(Color, f32)>>| c.as_ref().is_some_and(|c| !c.iter().any(|(_, opacity)| shows(*opacity)));
        if clear(&ci) || clear(&cj) {
            continue;
        }
        let back_spreads = match (&ci, &cj) {
            (Some(_), Some(_)) if same_color((fi, &pi), (fj, &pj)) => continue,
            (Some(ci), Some(cj)) => lighter(ci, cj),
            // A pattern spreads, the front one of two.
            (None, Some(_)) => true,
            (None, None) => over.contains(&(i, j)) && !over.contains(&(j, i)),
            (_, None) => false,
        };
        differ.push((i, j));
        let (mut from, mut into) = if back_spreads { (i, j) } else { (j, i) };
        let (dark, along) = if back_spreads { (fj, &pj) } else { (fi, &pi) };
        if o.reverse && !rich_black_at(&sources[into], dark, along) {
            (from, into) = (into, from);
        }
        let solid = |i: usize| matches!(sources[i].fill, Paint::Solid { .. });
        let paper = |i: usize| solid(i) && Inks::of(&sources[i].fill, sources[i].spot).none();
        // At a tint of 0%, no fill has ink to add.
        if o.tint <= 0.0 || paper(from) || paper(into) {
            continue;
        }
        let cover = |source: usize| sources[source].cover.max(around(source, (i, j), None));
        // How `into` shows a source below it: a group that holds both draws them together before its own opacity.
        let over = |below: usize| sources[into].cover.max(around(into, (i, j), Some(below)));
        let added = if solid(from) && solid(into) {
            let Some(paint) = added_paint(&sources[from], &sources[into], cover(into), o) else { continue };
            Some(paint)
        } else {
            None
        };
        // Each band counts before it is cut, for a check of a 3D effect that limits its geometry.
        if !spend_boolean_work([&vis[from], &vis[into]]) {
            return Err(TrapFailure::TooManyPairs);
        }
        let strip = po::try_trap_band(&vis[from], FillRule::NonZero, &vis[into], FillRule::NonZero, o.thickness, o.height_width, o.precision);
        let mut band = strip.map_err(TrapFailure::Refused)?;
        if let Some(paint) = &added {
            band = clear_of_inks_below(band, (paint, sources[from].spot), &stack, into, (cover, over))?;
        }
        if o.remove_redundant {
            band = po::remove_redundant_points(&band, o.precision);
        }
        if covers_nothing(&band) {
            continue;
        }
        let spreads = if from == i { &held_i } else { &held_j };
        let (paint, opacity) = match added {
            Some(paint) => (paint, 1.0),
            None => {
                let spreads = spreads.as_ref().map_err(|failure| *failure)?;
                let below = (&sources[into], fills[into].as_ref().unwrap_or(&Paint::None));
                let Some(paint) = added_along((&sources[from], spreads), below, cover(into), &band, o) else { continue };
                (paint, trap_paint(spreads, o).1)
            }
        };
        if opacity <= 0.0 {
            continue; // Pattern tiles at a tint of 0% draw nothing.
        }
        let opacity = opacity * sources[from].opacity;
        out.push(TrapPiece { path: band, paint, opacity, from, into });
    }
    let meet = |&(i, j): &(usize, usize)| edges_meet(&vis[i], &vis[j], w, r);
    // Too many of these pairs to list count as edges that meet.
    let barred = || barred_pairs(sources, &vis, &wanted, (w + hair, w * r + hair)).is_none_or(|pairs| pairs.iter().any(meet));
    if explain.is_some_and(|steps| out.is_empty() && within_geometry_work(steps, || differ.iter().any(meet) || barred())) {
        return Err(TrapFailure::NoInk);
    }
    Ok(out)
}

/// Most steps of geometry that one evaluation takes to find out whether edges without a trap meet, about 7,000
/// pairs of rectangles.
const MAX_MEET_WORK: u64 = 1 << 23;

/// Do the edges of `a` and `b` meet, for a trap that reaches `w` across x and `w * r` across y? They do not where
/// the strips from both sides can be made and cover nothing. They count as meeting when too few steps of geometry
/// are left for the strips.
fn edges_meet(a: &PathData, b: &PathData, w: f64, r: f64) -> bool {
    // A sweep leaves out a strip thinner than its precision, so that is at most a tenth of the trap's reach.
    let precision = po::DEFAULT_PRECISION.min(0.1 * w * r.min(1.0));
    let apart = |a: &PathData, b: &PathData| {
        spend_boolean_work([a, b])
            && po::try_trap_band(a, FillRule::NonZero, b, FillRule::NonZero, w, r, precision).is_ok_and(|strip| covers_nothing(&strip))
    };
    !(apart(a, b) && apart(b, a))
}

/// Does `s` have a fill that draws and can't trap ([`can_trap`])?
fn is_barred(s: &TrapSource) -> bool {
    !s.fill.is_none() && !can_trap(&s.fill)
}

/// The pairs of sources that `wanted` holds for and that get no trap because one of them [`is_barred`]. Their
/// visible parts, in `vis`, come within `reach_x` of each other across x and `reach_y` across y. Two sources with the
/// same tint of Registration have one color and are left out. `None` when there are too many, as in [`near_pairs`].
fn barred_pairs(
    sources: &[TrapSource],
    vis: &[PathData],
    wanted: impl Fn(usize, usize) -> bool,
    (reach_x, reach_y): (f64, f64),
) -> Option<Vec<(usize, usize)>> {
    if !sources.iter().any(is_barred) {
        return Some(vec![]);
    }
    let rects: Vec<Option<Rect>> = vis.iter().map(|p| p.bounds().filter(Rect::is_finite)).collect();
    let mut pairs = near_pairs(&rects, reach_x, reach_y)?;
    let one_color = |a: &TrapSource, b: &TrapSource| a.fill.is_registration() && a.fill == b.fill;
    let barred = |a: &TrapSource, b: &TrapSource| (is_barred(a) || is_barred(b)) && !one_color(a, b);
    pairs.retain(|&(i, j)| barred(&sources[i], &sources[j]) && wanted(i, j));
    Some(pairs)
}

/// Whether the trap `band` is empty or has no area worth a trap. One too complex to measure is still drawn.
fn covers_nothing(band: &PathData) -> bool {
    band.is_empty() || po::try_area(band, FillRule::NonZero).is_ok_and(|area| area <= 1e-9)
}

/// A trap's appearance: one overprinting fill of `paint` at `opacity`, no stroke.
pub fn trap_appearance(paint: Paint, opacity: f32) -> Appearance {
    Appearance { items: vec![AppearanceItem::Fill(FillLayer { overprint: true, opacity, ..FillLayer::new(paint) })], ..Default::default() }
}

/// A trap as a path object with id `id`.
pub fn trap_node(id: NodeId, piece: TrapPiece) -> Node {
    Node::path(id, piece.path, trap_appearance(piece.paint, piece.opacity))
}

#[cfg(test)]
mod tests {
    use craft_geom::shapes::rectangle;
    use craft_geom::{Affine, Rect};
    use vectorcraft_doc::color::{Gradient, GradientPaint};

    use super::*;

    fn src(r: Rect, c: Color) -> TrapSource {
        filled(r, Paint::solid(c))
    }

    /// An opaque rectangle filled with `fill`, whose swatches are not spot colors.
    fn filled(r: Rect, fill: Paint) -> TrapSource {
        let (path, rule) = (rectangle(r), FillRule::NonZero);
        TrapSource { path, rule, fill, opacity: 1.0, overprint: false, spot: false, stop_spots: BTreeMap::new(), cover: Cover::Opaque }
    }

    fn yellow() -> Color {
        Color::cmyk(0.0, 0.0, 1.0, 0.0)
    }

    fn blue() -> Color {
        Color::cmyk(1.0, 0.6, 0.0, 0.0)
    }

    fn near(a: f64, b: f64) -> bool {
        (a - b).abs() < 0.02
    }

    fn abutting() -> Vec<TrapSource> {
        vec![src(Rect::new(0.0, 0.0, 50.0, 40.0), yellow()), src(Rect::new(50.0, 0.0, 100.0, 40.0), blue())]
    }

    /// 1,100 bars across and 1,100 down: 4,840,000 pairs of their edges can cross, more than a path
    /// operation takes.
    fn grid() -> PathData {
        let bars = |i: u32| {
            let at = f64::from(i) * 0.5;
            [Rect::new(0.0, at, 550.0, at + 0.25), Rect::new(at, 0.0, at + 0.25, 550.0)]
        };
        PathData::new((0..1100).flat_map(bars).flat_map(|bar| rectangle(bar).subpaths).collect())
    }

    /// 2,000 thin bars side by side from x = 0, each 550 high and none touching another. They combine with other
    /// paths, but the outlines around them of a trap as wide as the row cross too often.
    fn bars() -> PathData {
        let bar = |i: u32| rectangle(Rect::new(f64::from(i) * 0.5, 0.0, f64::from(i) * 0.5 + 0.25, 550.0)).subpaths;
        PathData::new((0..2000).flat_map(bar).collect())
    }

    /// A strip that cannot be made and non-finite dimensions both return a refusal.
    #[test]
    fn a_strip_that_cannot_be_made_is_a_failure() {
        let o = TrapOptions { thickness: 1000.0, ..Default::default() };
        let s = [TrapSource { path: bars(), ..src(LEFT, yellow()) }, src(Rect::new(-10.0, 0.0, 0.0, 550.0), blue())];
        let made = try_traps_between(&s, &o, |_, _| true, |_, _, _| Cover::Opaque);
        assert_eq!(made.err(), Some(TrapFailure::Refused(po::PathOpsError::TooComplex)));
        // Sizes that are not finite are wrong also for a shape alone, which makes no trap.
        let count = |s: &[TrapSource], o: TrapOptions| try_traps_between(s, &o, |_, _| true, |_, _, _| Cover::Opaque).map(|t| t.len());
        let wrong = || Err::<usize, _>(TrapFailure::Refused(po::PathOpsError::NonFinite));
        for o in
            [TrapOptions { thickness: f64::NAN, ..o }, TrapOptions { height_width: f64::INFINITY, ..o }, TrapOptions { precision: f64::NAN, ..o }]
        {
            assert_eq!([count(&s, o), count(&s[..1], o)], [wrong(), wrong()], "{o:?}");
        }
        assert_eq!(count(&s, TrapOptions { thickness: 0.0, ..o }), Ok(0));
        // The edge is then read from its other side. Where that can't be done either, it is a failure too.
        let read = |a: &PathData, b: &PathData| edge_points(a, b, &o).map(|(on_a, on_b)| (on_a.is_empty(), on_b.is_empty()));
        assert_eq!(read(&s[0].path, &s[1].path), Ok((false, false)));
        assert_eq!(read(&s[0].path, &s[0].path), Err(po::PathOpsError::TooComplex));
    }

    /// Art that a trap can't be kept clear of, and shapes whose visible areas can't be found, are failures as well.
    #[test]
    fn art_too_complex_to_cut_a_trap_by_is_a_failure() {
        let pale = TrapSource { path: grid(), ..src(LEFT, yellow()) };
        let sources = [pale, TrapSource { overprint: true, ..src(LEFT, blue()) }];
        let none = HashSet::new();
        let stack = Stack { sources: &sources, boxes: sources.iter().map(|s| s.path.bounds()).collect(), woven: &none };
        let paint = Paint::solid(Color::cmyk(0.0, 0.0, 0.5, 0.0));
        let clear = clear_of_inks_below(rectangle(LEFT), (&paint, false), &stack, 1, (|_| Cover::Opaque, |_| Cover::Opaque));
        assert_eq!(clear.err(), Some(TrapFailure::Refused(po::PathOpsError::TooComplex)));
        assert_eq!(visible(&sources, &|_| vec![]).err(), Some(po::PathOpsError::TooComplex));
        assert_eq!(united(vec![vec![], vec![rectangle(LEFT)], vec![grid(), rectangle(LEFT)]]).err(), Some(po::PathOpsError::TooComplex));
        let made = try_traps_between(&sources, &TrapOptions::default(), |_, _| true, |_, _, _| Cover::Opaque);
        assert_eq!(made.err(), Some(TrapFailure::NoAreas));
    }

    /// A trap has the opacity of the source it spreads from, which is that of its object times that of its fill.
    #[test]
    fn a_trap_has_the_opacity_of_what_it_spreads() {
        let mut n = trap_node(NodeId(7), TrapPiece { path: rectangle(LEFT), paint: Paint::solid(yellow()), opacity: 0.5, from: 0, into: 1 });
        n.opacity = 0.5;
        let faint = TrapSource::of(rectangle(LEFT), FillRule::NonZero, &n, &n.appearance, None);
        assert_eq!(faint.opacity, 0.25);
        let faint = TrapSource { overprint: false, cover: Cover::Opaque, ..faint };
        let o = TrapOptions { thickness: 2.0, tint: 0.5, ..Default::default() };
        let opacity = |s: &[TrapSource], o: &TrapOptions| traps(s, o).iter().map(|t| (t.from, t.opacity)).collect::<Vec<_>>();
        let pair = [faint.clone(), src(RIGHT, blue())];
        assert_eq!(opacity(&pair, &o), [(0, 0.25)]);
        assert_eq!(opacity(&pair, &TrapOptions { reverse: true, ..o }), [(1, 1.0)], "that of the other source does not count");
        let dots = TrapSource { opacity: 0.25, ..pattern(LEFT, "Dots") };
        assert_eq!(opacity(&[dots, src(RIGHT, blue())], &o), [(0, 0.125)], "times the tint for a pattern");
    }

    /// A band too complex to measure is kept as a trap; an empty one and one without area are not.
    #[test]
    fn a_band_too_complex_to_measure_is_still_a_trap() {
        let grid = grid();
        assert_eq!(po::try_area(&grid, FillRule::NonZero), Err(po::PathOpsError::TooComplex));
        assert!(!covers_nothing(&grid));
        assert!(!covers_nothing(&rectangle(Rect::new(0.0, 0.0, 10.0, 0.25))));
        assert!(covers_nothing(&PathData::default()));
        assert!(covers_nothing(&rectangle(Rect::new(0.0, 0.0, 10.0, 0.0))));
    }

    /// A trap counts as steps of 3D geometry before it is cut; past the steps left there are none.
    #[test]
    fn a_trap_counts_its_cut() {
        let o = TrapOptions::default();
        let before = vectorcraft_three_d::geometry_work();
        assert_eq!(try_traps(&abutting(), &o).map(|t| t.len()), Some(1));
        // Eight segments of 8 steps, and the corners of each rectangle as pairs of 64.
        assert!(vectorcraft_three_d::geometry_work() - before >= 8 * 8 + 8 * 64);
        assert!(vectorcraft_three_d::within_geometry_work(1, || try_traps(&abutting(), &o)).is_none());
        // The cuts for what lies below an overprinting object count too.
        let work = |s: &[TrapSource]| {
            let before = vectorcraft_three_d::geometry_work();
            traps(s, &o);
            vectorcraft_three_d::geometry_work() - before
        };
        let mut s = abutting();
        s.insert(0, src(Rect::new(20.0, 10.0, 80.0, 30.0), Color::cmyk(0.0, 0.0, 1.0, 0.2)));
        let whole = work(&s);
        s[2].overprint = true;
        assert!(work(&s) > whole + 3 * 8 * 8, "the cuts count");
    }

    #[test]
    fn the_lighter_colour_spreads_into_the_darker_along_the_shared_edge() {
        let o = TrapOptions { thickness: 3.0, tint: 1.0, ..Default::default() };
        let t = traps(&abutting(), &o);
        assert_eq!(t.len(), 1);
        let b = t[0].path.bounds().unwrap();
        assert!(near(b.x0, 50.0) && near(b.x1, 53.0) && near(b.y0, 0.0) && near(b.y1, 40.0), "inside the blue, 3 pt wide: {b:?}");
        assert_eq!((t[0].from, t[0].into), (0, 1));
        assert_eq!(t[0].paint.color(), Some(yellow()));
        let n = trap_node(NodeId(7), t[0].clone());
        assert!(n.appearance.fill().is_some_and(|f| f.overprint), "the trap overprints");
        assert!(n.appearance.stroke_paint().is_none());
    }

    #[test]
    fn reverse_traps_spread_the_darker_colour() {
        let o = TrapOptions { thickness: 2.0, reverse: true, tint: 1.0, ..Default::default() };
        let t = traps(&abutting(), &o);
        assert_eq!(t.len(), 1);
        let b = t[0].path.bounds().unwrap();
        assert!(near(b.x0, 48.0) && near(b.x1, 50.0), "inside the yellow: {b:?}");
        assert_eq!(t[0].paint.color(), Some(blue()));
    }

    #[test]
    fn reverse_traps_leave_rich_black_alone() {
        let rich = Color::cmyk(0.6, 0.4, 0.2, 1.0);
        let s = vec![src(Rect::new(0.0, 0.0, 50.0, 40.0), yellow()), src(Rect::new(50.0, 0.0, 100.0, 40.0), rich)];
        let t = traps(&s, &TrapOptions { reverse: true, ..Default::default() });
        assert_eq!(t[0].from, 0, "the yellow still spreads into the rich black");
    }

    /// A spot swatch prints on one plate whatever its color is, so it is no rich black unless its gradient
    /// stop also prints full black beside it.
    #[test]
    fn a_spot_swatch_that_looks_rich_black_spreads_in_a_reversed_trap() {
        let rich = Color::cmyk(0.6, 0.4, 0.2, 1.0);
        let solid =
            |name: &str, spot| TrapSource { fill: Paint::Solid { color: rich, swatch: Some(name.into()), tint: 1.0 }, spot, ..src(RIGHT, rich) };
        let stops = |plates| {
            let mut s = ramp_of(GradientKind::Linear, RIGHT, rich, rich);
            for stop in &mut gradient_mut(&mut s.fill).gradient.stops {
                (stop.swatch, stop.plates) = (Some("Deep".into()), plates);
            }
            s.stop_spots.insert("Deep".into(), Some(rich));
            s
        };
        for (what, dark, from) in [
            ("a spot swatch", solid("Deep", true), 1),
            ("a spot swatch that prints on the black plate", solid("Black", true), 1),
            ("a global swatch", solid("Deep", false), 0),
            ("a gradient of a spot swatch", stops(None), 1),
            ("a gradient of a spot swatch over full black", stops(Some([0.0, 0.0, 0.0, 1.0])), 0),
        ] {
            let made = traps(&[src(LEFT, yellow()), dark], &TrapOptions { reverse: true, ..Default::default() });
            assert_eq!(made.iter().map(|t| t.from).collect::<Vec<_>>(), [from], "{what}");
        }
    }

    #[test]
    fn tint_reduction_tints_the_trap_and_keeps_a_swatch_unless_process_colour() {
        let mut s = abutting();
        s[0].fill = Paint::Solid { color: yellow(), swatch: Some("PANTONE Yellow".into()), tint: 1.0 };
        let t = traps(&s, &TrapOptions { tint: 0.5, ..Default::default() });
        match &t[0].paint {
            Paint::Solid { color, swatch, tint } => {
                assert_eq!(swatch.as_deref(), Some("PANTONE Yellow"));
                assert!((tint - 0.5).abs() < 1e-6);
                assert!((color.to_cmyk()[2] - 0.5).abs() < 1e-4, "{color:?}");
            }
            p => panic!("{p:?}"),
        }
        let t = traps(&s, &TrapOptions { tint: 0.5, process: true, ..Default::default() });
        match &t[0].paint {
            Paint::Solid { color, swatch: None, .. } => assert!(matches!(color, Color::Cmyk { .. })),
            p => panic!("{p:?}"),
        }
    }

    /// The paint of the trap between a square filled with `a` and one with `b` beside it.
    fn trap_between(a: &TrapSource, b: &TrapSource, o: &TrapOptions) -> Option<Paint> {
        let beside = TrapSource { path: rectangle(Rect::new(50.0, 0.0, 100.0, 40.0)), ..b.clone() };
        let made = traps(&[TrapSource { path: rectangle(Rect::new(0.0, 0.0, 50.0, 40.0)), ..a.clone() }, beside], o);
        assert!(made.len() < 2);
        made.first().map(|t| t.paint.clone())
    }

    /// A trap has no less of an ink than the colour it lies on, unless it has none, and there is no trap
    /// where it adds nothing: at paper white, and between colours whose lighter one has no ink of its own.
    #[test]
    fn a_trap_never_takes_ink_away() {
        let one = |c: Color| src(Rect::ZERO, c);
        let cmyk = |c, m, y, k| one(Color::cmyk(c, m, y, k));
        let spot = |name: &str, tint| TrapSource {
            fill: Paint::Solid { color: Color::cmyk(0.0, 0.9, 0.8, 0.0).tinted(tint), swatch: Some(name.into()), tint },
            spot: true,
            ..one(Color::BLACK)
        };
        let global = TrapSource { spot: false, ..spot("Global red", 1.0) };
        // It prints on the process plate of its name, at its tint whatever its color is.
        let plate = |tint| TrapSource {
            fill: Paint::Solid { color: Color::rgb(1.0, 1.0, 0.0).tinted(tint), swatch: Some("Yellow".into()), tint },
            ..spot("", 1.0)
        };
        let cyan_plate =
            TrapSource { fill: Paint::Solid { color: Color::cmyk(0.5, 0.0, 0.0, 0.0), swatch: Some("Yellow".into()), tint: 1.0 }, ..plate(1.0) };
        let white_ink =
            TrapSource { fill: Paint::Solid { color: Color::cmyk(0.0, 0.0, 0.0, 0.0), swatch: Some("White".into()), tint: 1.0 }, ..spot("", 1.0) };
        let o = TrapOptions::default();
        let reverse = TrapOptions { reverse: true, ..o };
        let process = TrapOptions { process: true, ..o };
        let solid = |c, m, y, k| Some(Paint::solid(Color::cmyk(c, m, y, k)));
        for (what, a, b, o, want) in [
            ("white and cyan", cmyk(0.0, 0.0, 0.0, 0.0), cmyk(1.0, 0.0, 0.0, 0.0), o, None),
            ("white and cyan, reversed", cmyk(0.0, 0.0, 0.0, 0.0), cmyk(1.0, 0.0, 0.0, 0.0), reverse, None),
            ("RGB white and black", one(Color::rgb(1.0, 1.0, 1.0)), one(Color::rgb(0.0, 0.0, 0.0)), o, None),
            ("yellow and red", cmyk(0.0, 0.0, 1.0, 0.0), cmyk(0.0, 1.0, 1.0, 0.0), o, None),
            ("yellow and red, reversed", cmyk(0.0, 0.0, 1.0, 0.0), cmyk(0.0, 1.0, 1.0, 0.0), reverse, solid(0.0, 0.4, 1.0, 0.0)),
            ("green and orange", cmyk(0.5, 0.0, 1.0, 0.0), cmyk(0.0, 1.0, 0.5, 0.2), o, solid(0.2, 1.0, 0.5, 0.2)),
            ("less of an ink below", cmyk(0.0, 0.0, 1.0, 0.0), cmyk(0.0, 1.0, 0.1, 0.0), o, solid(0.0, 0.0, 0.4, 0.0)),
            ("green and RGB red", cmyk(0.5, 0.0, 1.0, 0.0), one(Color::rgb(1.0, 0.0, 0.0)), o, solid(0.2, 0.0, 0.0, 0.0)),
            ("two tints of a spot", spot("Red", 0.4), spot("Red", 1.0), o, None),
            ("two tints of a spot, in process inks", spot("Red", 0.4), spot("Red", 1.0), process, None),
            (
                "a spot and red",
                spot("Red", 1.0),
                cmyk(0.0, 1.0, 1.0, 0.5),
                o,
                Some(Paint::Solid { color: Color::cmyk(0.0, 0.9, 0.8, 0.0).tinted(0.4), swatch: Some("Red".into()), tint: 0.4 }),
            ),
            ("a spot and red, in process inks", spot("Red", 1.0), cmyk(0.0, 1.0, 1.0, 0.5), process, None),
            ("a global swatch and red", global, cmyk(0.0, 1.0, 1.0, 0.5), o, None),
            ("the spot Yellow and red", plate(1.0), cmyk(0.0, 1.0, 1.0, 0.0), o, None),
            ("the spot Yellow and RGB red", plate(1.0), one(Color::rgb(1.0, 0.0, 0.0)), o, None),
            ("a tint of the spot Yellow above 1 and a red with half the yellow", plate(2.0), cmyk(0.0, 1.0, 0.5, 0.0), o, None),
            ("the spot Yellow and a red with less yellow", plate(1.0), cmyk(0.0, 1.0, 0.1, 0.0), o, Some(plate(0.4).fill)),
            ("two tints of the spot Yellow, in process inks", plate(0.4), plate(1.0), process, None),
            ("a pale cyan spot Yellow and red, in process inks", cyan_plate, cmyk(0.0, 1.0, 1.0, 0.0), process, solid(0.2, 0.0, 0.0, 0.0)),
            ("green and the spot Yellow, reversed", cmyk(0.5, 0.0, 1.0, 0.0), plate(1.0), reverse, solid(0.2, 0.0, 1.0, 0.0)),
        ] {
            assert_eq!(trap_between(&a, &b, &o), want, "{what}");
        }
        let white = trap_between(&white_ink, &cmyk(1.0, 0.0, 0.0, 0.0), &o);
        assert!(matches!(white, Some(Paint::Solid { swatch: Some(name), .. }) if name == "White"), "a white spot ink is an ink");
    }

    /// Only a spot swatch of a solid color is an ink, and its tint is an amount from 0 to 1, as in the
    /// separations of the document.
    #[test]
    fn a_swatch_named_for_a_process_plate_has_the_inks_of_its_separation() {
        let fill = |tint| Paint::Solid { color: Color::cmyk(0.0, 1.0, 0.0, 0.0), swatch: Some("Yellow".into()), tint };
        let stops = vec![GradientStop::new(0.0, yellow()), GradientStop::new(1.0, blue())];
        let gradient = Paint::Gradient(Box::new(GradientPaint::new(Gradient::new(GradientKind::Linear, stops))));
        for (what, swatch, spot, tint, want) in [
            ("a solid spot swatch", Paint::solid(yellow()), true, 0.5, [0.0, 0.0, 0.5, 0.0]),
            ("a tint above 1", Paint::solid(yellow()), true, 2.0, [0.0, 0.0, 1.0, 0.0]),
            ("a tint that is no number", Paint::solid(yellow()), true, f32::NAN, [0.0; 4]),
            ("a gradient swatch", gradient, true, 1.0, [0.0, 1.0, 0.0, 0.0]),
            ("a global process swatch", Paint::solid(yellow()), false, 1.0, [0.0, 1.0, 0.0, 0.0]),
        ] {
            let mut d = Document::new(100.0, 100.0);
            d.swatches.clear();
            d.swatches.push(vectorcraft_doc::color::Swatch { name: "Yellow".into(), paint: swatch, global: true, spot });
            let n = Node::path(NodeId(1), rectangle(Rect::new(0.0, 0.0, 10.0, 10.0)), Appearance::basic(fill(tint), Paint::None, 0.0));
            let source = TrapSource::of(PathData::default(), FillRule::NonZero, &n, &n.appearance, Some(&d));
            let inks = Inks::of(&source.fill, source.spot);
            assert_eq!((inks.process, inks.spot), (want, None), "{what}");
        }
    }

    /// Where the art below shows through an object, the trap leaves out the inks they share, as the amount
    /// there is less than the object's color has, and it keeps clear of the ink below as on one that
    /// overprints.
    #[test]
    fn a_trap_on_an_object_that_is_not_opaque_only_has_the_inks_it_adds() {
        let green = src(Rect::ZERO, Color::cmyk(0.5, 0.0, 1.0, 0.0));
        let orange = src(Rect::ZERO, Color::cmyk(0.0, 1.0, 0.5, 0.2));
        let o = TrapOptions::default();
        assert_eq!(trap_between(&green, &orange, &o), Some(Paint::solid(Color::cmyk(0.2, 1.0, 0.5, 0.2))));
        let clear = |s: TrapSource| TrapSource { cover: Cover::Clear, ..s };
        assert_eq!(trap_between(&green, &clear(orange), &o), Some(Paint::solid(Color::cmyk(0.2, 0.0, 0.0, 0.0))));
        let right = |c| clear(src(Rect::new(40.0, 0.0, 100.0, 40.0), c));
        let cyan = Color::cmyk(1.0, 0.0, 0.0, 0.0);
        let left = |w| src(Rect::new(0.0, 0.0, w, 40.0), yellow());
        assert_eq!(traps(&[left(40.0), right(cyan)], &o).len(), 1);
        assert!(traps(&[left(60.0), right(cyan)], &o).is_empty(), "the yellow shows through the cyan");
        // Another one between them does not hide the yellow either.
        let ground = src(Rect::new(40.0, 0.0, 100.0, 40.0), yellow());
        assert!(traps(&[ground.clone(), right(blue()), left(40.0), right(cyan)], &o).is_empty());
        let hidden = traps(&[ground, TrapSource { cover: Cover::Opaque, ..right(blue()) }, left(40.0), right(cyan)], &o);
        assert_eq!(hidden.len(), 1);
    }

    /// Where inks mix below a trap or in the object it lies on, their amount is not known, so the trap keeps clear
    /// of them, but not of an ink that only one of them has.
    #[test]
    fn a_trap_keeps_clear_of_inks_that_mix_below_it() {
        let (page, left, right) = (Rect::new(0.0, 0.0, 100.0, 40.0), Rect::new(0.0, 0.0, 40.0, 40.0), Rect::new(40.0, 0.0, 100.0, 40.0));
        let pale = |r| src(r, Color::cmyk(0.0, 0.0, 0.3, 0.0));
        let cyan = |y| src(right, Color::cmyk(1.0, 0.0, y, 0.0));
        let with = |cover, s| TrapSource { cover, ..s };
        let count = |s: &[TrapSource]| traps(s, &TrapOptions::default()).len();
        // 30% yellow twice is less than the 40% of the trap when each hides the other, and 51% multiplied.
        for (cover, want) in [(Cover::Opaque, 1), (Cover::Clear, 1), (Cover::Multiplied, 0), (Cover::Mixed, 0), (Cover::Changed, 0)] {
            let over = TrapSource { overprint: true, ..cyan(0.0) };
            assert_eq!(count(&[pale(page), with(cover, pale(right)), src(left, yellow()), over]), want, "{cover:?} below");
            assert_eq!(count(&[pale(page), src(left, yellow()), with(cover, cyan(0.3))]), want, "{cover:?} into");
        }
        assert_eq!(count(&[pale(page), src(left, yellow()), with(Cover::Multiplied, cyan(0.0))]), 1, "one yellow");
        assert_eq!(count(&[pale(page), src(left, yellow()), with(Cover::Mixed, cyan(0.0))]), 0, "any blend mode");
        assert_eq!(count(&[src(left, yellow()), with(Cover::Mixed, cyan(0.0))]), 1, "nothing below it");
        assert_eq!(count(&[src(left, yellow()), with(Cover::Changed, cyan(0.0))]), 0, "a raster effect");
    }

    /// A later source that an Intertwine puts below the one a trap lies on counts as below it.
    #[test]
    fn a_trap_on_a_raised_object_keeps_the_ink_of_the_one_it_passes_over() {
        let over = TrapSource { overprint: true, ..src(Rect::new(40.0, 0.0, 100.0, 40.0), Color::cmyk(1.0, 0.0, 0.0, 0.0)) };
        let later = src(Rect::new(40.0, 0.0, 70.0, 40.0), yellow());
        let s = [src(Rect::new(0.0, 0.0, 40.0, 40.0), yellow()), over, later];
        let raised = vec![po::Raised { part: 0, area: rectangle(Rect::new(30.0, -10.0, 80.0, 50.0)), rule: FillRule::NonZero }];
        let woven = |s: &[TrapSource]| {
            let made = try_woven_traps(s, &|_| vec![po::Weave { parts: vec![1..2, 2..3], raised: raised.clone() }], &TrapOptions::default()).unwrap();
            made.iter().filter(|t| (t.from, t.into) == (0, 1)).count()
        };
        assert_eq!(woven(&s), 0, "the trap has less yellow than the later object under it");
        let [left, over, later] = s;
        let magenta = TrapSource { fill: Paint::solid(Color::cmyk(0.0, 1.0, 0.0, 0.0)), ..later };
        assert_eq!(woven(&[left, over, magenta]), 1);
        // An object outside of the weave hides the yellow below it as elsewhere.
        let page = Rect::new(0.0, 0.0, 100.0, 40.0);
        let hidden = [src(page, yellow()), src(page, blue()), src(Rect::new(0.0, 0.0, 40.0, 40.0), yellow())];
        let below = |s: &[TrapSource]| {
            let parts = vec![3..4, 4..5];
            let made = try_woven_traps(s, &|_| vec![po::Weave { parts: parts.clone(), raised: raised.clone() }], &TrapOptions::default()).unwrap();
            made.iter().filter(|t| (t.from, t.into) == (2, 3)).count()
        };
        let over = TrapSource { overprint: true, ..src(Rect::new(40.0, 0.0, 100.0, 40.0), Color::cmyk(1.0, 0.0, 0.0, 0.0)) };
        let later = src(Rect::new(40.0, 0.0, 70.0, 40.0), Color::cmyk(0.0, 1.0, 0.0, 0.0));
        let s: Vec<TrapSource> = hidden.into_iter().chain([over, later]).collect();
        assert_eq!(below(&s), 1);
        // One between the two in the stack is under the raised one as well.
        let [left, over, magenta] = [2, 3, 4].map(|i| s[i].clone());
        let between = src(Rect::new(40.0, 0.0, 70.0, 40.0), yellow());
        let made = |s: &[TrapSource]| {
            let made = try_woven_traps(s, &|_| vec![po::Weave { parts: vec![1..2, 3..4], raised: raised.clone() }], &TrapOptions::default()).unwrap();
            made.iter().filter(|t| (t.from, t.into) == (0, 1)).count()
        };
        assert_eq!(made(&[left, over, between, magenta]), 0);
    }

    /// An object at 0% opacity gives no trap and hides none.
    #[test]
    fn an_object_at_zero_opacity_takes_no_part_in_a_trap() {
        let mut n = Node::path(NodeId(1), rectangle(Rect::new(0.0, 0.0, 10.0, 10.0)), Appearance::basic(Paint::solid(yellow()), Paint::None, 0.0));
        let fill = |n: &Node| TrapSource::of(PathData::default(), FillRule::NonZero, n, &n.appearance, None).fill;
        assert_eq!(fill(&n), Paint::solid(yellow()));
        n.opacity = 0.0;
        assert_eq!(fill(&n), Paint::None);
    }

    /// The inks below an object that overprints show in it, so its traps keep clear of the objects there
    /// that have more of an ink than the trap.
    #[test]
    fn a_trap_on_an_overprinting_object_keeps_the_ink_below_it() {
        let cyan = Color::cmyk(1.0, 0.0, 0.0, 0.0);
        let over = TrapSource { overprint: true, ..src(Rect::new(40.0, 0.0, 100.0, 40.0), cyan) };
        let o = TrapOptions { thickness: 3.0, ..Default::default() };
        // The yellow goes on under the overprinting cyan, up to 60.
        let under = src(Rect::new(0.0, 0.0, 60.0, 40.0), yellow());
        assert!(traps(&[under.clone(), over.clone()], &o).is_empty());
        assert_eq!(traps(&[under.clone(), TrapSource { overprint: false, ..over.clone() }], &o).len(), 1);
        // An opaque object between the two hides the yellow below it.
        let between = src(Rect::new(40.0, 0.0, 100.0, 40.0), Color::cmyk(0.0, 1.0, 0.0, 0.0));
        let t = traps(&[under, between, over.clone()], &o);
        assert_eq!(t.iter().map(|t| (t.from, t.into)).collect::<Vec<_>>(), [(0, 2)]);
        // An ink that the overprinting object has itself takes the place of the one below it.
        let ground = src(Rect::new(0.0, 0.0, 100.0, 40.0), cyan);
        let light = src(Rect::new(0.0, 0.0, 40.0, 40.0), Color::cmyk(0.5, 0.0, 1.0, 0.0));
        let magenta = src(Rect::new(40.0, 0.0, 100.0, 40.0), Color::cmyk(0.1, 1.0, 0.0, 0.0));
        assert_eq!(traps(&[ground, light, TrapSource { overprint: true, ..magenta }], &o).len(), 1);
        // So does a spot ink, and one that another overprinting object between them has.
        let red = |r: Rect, tint| TrapSource {
            fill: Paint::Solid { color: Color::cmyk(0.0, 1.0, 1.0, 0.0).tinted(tint), swatch: Some("Red".into()), tint },
            spot: true,
            ..src(r, cyan)
        };
        let page = Rect::new(0.0, 0.0, 100.0, 40.0);
        let right = Rect::new(40.0, 0.0, 100.0, 40.0);
        let left = Rect::new(0.0, 0.0, 40.0, 40.0);
        let light = TrapSource { overprint: true, ..red(right, 0.2) };
        assert_eq!(traps(&[red(page, 1.0), red(left, 1.0), light], &TrapOptions { reverse: true, ..o }).len(), 1);
        let pale = TrapSource { overprint: true, ..src(right, Color::cmyk(0.0, 0.0, 0.1, 0.0)) };
        let ground = src(right, yellow());
        let t = traps(&[ground, pale, src(left, yellow()), over.clone()], &o);
        assert_eq!(t.iter().map(|t| (t.from, t.into)).collect::<Vec<_>>(), [(2, 3)], "the pale yellow has replaced the full one");
        // The yellow beside it traps, but not where another yellow lies under it.
        let half = src(Rect::new(40.0, 20.0, 100.0, 40.0), yellow());
        let beside = src(left, yellow());
        // Nor where the yellow beside it is a spot swatch that prints on the Yellow plate.
        let plate = TrapSource { fill: Paint::Solid { color: yellow(), swatch: Some("Yellow".into()), tint: 1.0 }, spot: true, ..beside.clone() };
        for beside in [beside, plate] {
            let t = traps(&[half.clone(), beside, over.clone()], &o);
            assert_eq!(t.len(), 1);
            let b = t[0].path.bounds().unwrap();
            assert!(near(b.x0, 40.0) && near(b.x1, 43.0) && near(b.y0, 0.0) && near(b.y1, 20.0), "{b:?}");
        }
    }

    #[test]
    fn a_lighter_object_on_a_darker_background_spreads_all_round() {
        // Yellow square on top of a blue background: a ring around the yellow, inside the blue.
        let s = vec![src(Rect::new(0.0, 0.0, 100.0, 100.0), blue()), src(Rect::new(40.0, 40.0, 60.0, 60.0), yellow())];
        let t = traps(&s, &TrapOptions { thickness: 1.0, ..Default::default() });
        assert_eq!(t.len(), 1);
        let b = t[0].path.bounds().unwrap();
        assert!(near(b.x0, 39.0) && near(b.x1, 61.0) && near(b.y0, 39.0) && near(b.y1, 61.0), "{b:?}");
        assert!(near(po::area(&t[0].path, FillRule::NonZero), 22.0 * 22.0 - 400.0));
    }

    #[test]
    fn the_pair_scan_is_bounded_even_when_no_pair_is_near() {
        // Eleven rects share an x range but lie far apart in y: 55 pairs are examined, none stored.
        let rects: Vec<Option<Rect>> = (0..11).map(|k| Some(Rect::new(0.0, k as f64 * 1000.0, 10.0, k as f64 * 1000.0 + 10.0))).collect();
        assert_eq!(near_pairs_within(&rects, 1.0, 1.0, 100), Some(vec![]));
        assert_eq!(near_pairs_within(&rects, 1.0, 1.0, 54), None);
    }

    #[test]
    fn shapes_without_any_visible_area_are_told_from_shapes_too_complex_to_trap() {
        let s = abutting();
        assert!(!lost(&s, &visible(&s, &|_| vec![]).unwrap().parts));
        assert!(lost(&s, &[PathData::default(), PathData::default()]));
        let flat = vec![src(Rect::new(0.0, 0.0, 50.0, 0.0), yellow()), src(Rect::new(0.0, 0.0, 0.0, 40.0), blue())];
        assert!(!lost(&flat, &visible(&flat, &|_| vec![]).unwrap().parts), "neither shape has an area to see");
        let hair = vec![src(Rect::new(0.0, 0.0, 2000.0, 0.004), yellow())];
        assert!(!lost(&hair, &[PathData::default()]), "thinner than the precision");
    }

    /// Pairs that aren't wanted give no trap, and a shape in no wanted pair still hides art below it.
    #[test]
    fn only_the_wanted_pairs_trap() {
        let mut s = abutting();
        s.push(src(Rect::new(0.0, 20.0, 100.0, 60.0), Color::cmyk(0.0, 1.0, 0.2, 0.0)));
        let o = TrapOptions { thickness: 3.0, ..Default::default() };
        assert_eq!(try_traps(&s, &o).unwrap().len(), 3);
        let t = try_traps_between(&s, &o, |i, j| (i, j) == (0, 1), |_, _, _| Cover::Opaque).unwrap();
        assert_eq!(t.iter().map(|t| (t.from, t.into)).collect::<Vec<_>>(), [(0, 1)]);
        let b = t[0].path.bounds().unwrap();
        assert!(near(b.y0, 0.0) && near(b.y1, 20.0), "only where the shape in front doesn't hide the edge: {b:?}");
    }

    #[test]
    fn no_trap_without_adjoining_edges_of_different_colours() {
        let apart = vec![src(Rect::new(0.0, 0.0, 10.0, 10.0), yellow()), src(Rect::new(30.0, 0.0, 40.0, 10.0), blue())];
        assert!(traps(&apart, &TrapOptions::default()).is_empty());
        assert_eq!(try_traps(&apart, &TrapOptions::default()).map(|t| t.len()), Some(0), "no edges meet: empty, not over the cap");
        let same = vec![src(Rect::new(0.0, 0.0, 10.0, 10.0), blue()), src(Rect::new(10.0, 0.0, 20.0, 10.0), blue())];
        assert!(traps(&same, &TrapOptions::default()).is_empty());
        let mut unfilled = abutting();
        unfilled[1].fill = Paint::None;
        assert!(traps(&unfilled, &TrapOptions::default()).is_empty());
    }

    /// The command tells edges that meet and get no trap from edges that do not meet. For the live effect,
    /// neither is a failure.
    #[test]
    fn edges_that_meet_without_a_trap_are_told_from_edges_that_do_not_meet() {
        let normal = TrapOptions { thickness: 2.0, ..Default::default() };
        let (reverse, no_tint) = (TrapOptions { reverse: true, ..normal }, TrapOptions { tint: 0.0, ..normal });
        let (left, right) = (src(LEFT, yellow()), src(RIGHT, blue()));
        let (rgb_yellow, rgb_blue) = (Color::rgb(1.0, 1.0, 0.0), Color::rgb(0.0, 0.0, 1.0));
        let dots = vec![pattern(LEFT, "Dots"), right.clone()];
        let paper = |r| src(r, Color::cmyk(0.0, 0.0, 0.0, 0.0));
        let overprints = TrapSource { overprint: true, ..right.clone() };
        let blurred = TrapSource { cover: Cover::Changed, ..right.clone() };
        // A strip of 0.0025 pt along the lower edge of the left rectangle.
        let (thin, below) = (TrapOptions { height_width: 0.01, ..Default::default() }, src(Rect::new(0.0, 40.0, 50.0, 80.0), blue()));
        // Its box meets the left rectangle, and its two parts are 10 pt away from it.
        let mut apart = src(Rect::new(60.0, 0.0, 100.0, 40.0), blue());
        apart.path.subpaths.extend(rectangle(Rect::new(0.0, 50.0, 50.0, 80.0)).subpaths);
        // Its box meets the left rectangle, and its lower part is 0.05 pt below it.
        let mut beyond = src(Rect::new(60.0, 0.0, 100.0, 40.0), blue());
        beyond.path.subpaths.extend(rectangle(Rect::new(0.0, 40.05, 50.0, 80.0)).subpaths);
        let middle = 11.2 / std::f64::consts::SQRT_2;
        let around = Rect::new(40.0 + middle, 30.0 + middle, 60.0 + middle, 50.0 + middle);
        let mut disc = ramp_of(GradientKind::Linear, around, blue(), Color::cmyk(1.0, 0.8, 0.0, 0.2));
        disc.path = craft_geom::shapes::ellipse(around);
        let corner = TrapOptions { thickness: 1.0, ..no_tint };
        // 2,000 upright bars from x = `from`. They can be combined, but their outlines at 1,000 pt overlap too often.
        let bars = |from: f64, color: Color| {
            let bar = |i: u32| rectangle(Rect::new(from + f64::from(i) * 0.5, 0.0, from + f64::from(i) * 0.5 + 0.25, 550.0)).subpaths;
            TrapSource { path: PathData::new((0..2000).flat_map(bar).collect()), ..src(LEFT, color) }
        };
        let wide = TrapOptions { thickness: 1000.0, ..no_tint };
        let mut faded = ramp(yellow(), yellow());
        gradient_mut(&mut faded.fill).gradient.stops[1].opacity = 0.0;
        let no_ink = Err(TrapFailure::NoInk);
        for (what, sources, o, want) in [
            ("yellow and blue", vec![left.clone(), right.clone()], normal, Ok(1)),
            ("both beside paper", vec![paper(Rect::new(0.0, 40.0, 100.0, 80.0)), left.clone(), right.clone()], normal, Ok(1)),
            ("a tint of 0%", vec![left.clone(), right.clone()], no_tint, no_ink),
            ("RGB colors at 0%", vec![src(LEFT, rgb_yellow), src(RIGHT, rgb_blue)], no_tint, no_ink),
            ("a gradient at 0%", vec![ramp(yellow(), yellow()), right.clone()], no_tint, no_ink),
            ("an RGB gradient", vec![ramp(rgb_yellow, rgb_yellow), right.clone()], normal, Ok(1)),
            ("an RGB gradient at 0%", vec![ramp(rgb_yellow, rgb_yellow), right.clone()], no_tint, no_ink),
            ("a pattern at 0%", dots.clone(), no_tint, no_ink),
            ("a reverse trap on a pattern", dots.clone(), reverse, Ok(1)),
            ("a reverse trap on a pattern at 0%", dots, TrapOptions { reverse: true, ..no_tint }, no_ink),
            ("paper", vec![paper(LEFT), right.clone()], normal, no_ink),
            ("a reverse trap on paper", vec![paper(LEFT), right.clone()], reverse, no_ink),
            ("as much yellow", vec![left.clone(), src(RIGHT, Color::cmyk(0.0, 1.0, 1.0, 0.0))], normal, no_ink),
            ("more yellow below an overprinting blue", vec![src(RIGHT, yellow()), left.clone(), overprints], normal, no_ink),
            ("a raster effect", vec![left.clone(), blurred], normal, no_ink),
            ("a trap thinner than the precision", vec![left.clone(), below.clone()], thin, no_ink),
            ("a gradient beside it", vec![ramp(yellow(), yellow()), below.clone()], thin, no_ink),
            ("a thin trap at 0%", vec![left.clone(), below], TrapOptions { tint: 0.0, ..thin }, no_ink),
            ("a gap wider than a thin trap", vec![left.clone(), beyond], thin, Ok(0)),
            ("a corner behind a disc at 0%", vec![left.clone(), disc.clone()], corner, no_ink),
            ("a corner in front of a disc at 0%", vec![disc, left.clone()], corner, no_ink),
            ("a refused strip at 0%", vec![bars(0.0, yellow()), bars(-999.75, blue())], wide, no_ink),
            ("apart", vec![left.clone(), apart.clone()], normal, Ok(0)),
            ("apart at 0%", vec![left.clone(), apart.clone()], no_tint, Ok(0)),
            ("one color at 0%", vec![left.clone(), src(RIGHT, yellow())], no_tint, Ok(0)),
            ("a gradient beside the same color", vec![ramp(yellow(), yellow()), src(RIGHT, yellow())], normal, Ok(0)),
            ("a gradient beside the same color at 0%", vec![ramp(yellow(), yellow()), src(RIGHT, yellow())], no_tint, Ok(0)),
            ("a gradient faded out at the edge", vec![faded.clone(), right.clone()], normal, Ok(0)),
            ("a gradient faded out at the edge at 0%", vec![faded, right.clone()], no_tint, Ok(0)),
        ] {
            let made = try_traps_between(&sources, &o, |_, _| true, |_, _, _| Cover::Opaque).map(|t| t.len());
            assert_eq!(made, want, "{what}");
            assert_eq!(try_traps(&sources, &o).map(|t| t.len()), Some(want.unwrap_or_default()), "{what}: the live effect");
        }
        let unwanted = try_traps_between(&[left.clone(), right], &no_tint, |_, _| false, |_, _, _| Cover::Opaque);
        assert_eq!(unwanted.map(|t| t.len()), Ok(0), "a pair that is not wanted");
        // Without any steps to find out whether the edges meet, they count as meeting.
        let limited = woven_traps_between(&[left, apart], &|_| vec![], &no_tint, |_, _| true, |_, _, _| Cover::Opaque, Some(0));
        assert_eq!(limited.map(|t| t.len()), no_ink, "past the limit");
    }

    /// An edge next to a fill that can't trap is also one that meets and gets no trap. The fill does not keep other
    /// traps away. Two objects with the same tint of Registration have no edge between different colors.
    #[test]
    fn edges_that_meet_a_fill_that_cannot_trap_are_told_from_edges_that_do_not_meet() {
        let o = TrapOptions { thickness: 2.0, ..Default::default() };
        let (left, right, far) = (src(LEFT, yellow()), src(RIGHT, blue()), src(Rect::new(200.0, 0.0, 250.0, 40.0), blue()));
        let freeform = |r| ramp_of(GradientKind::Freeform, r, cyan(), blue());
        let contour = ramp_of(GradientKind::Contour, RIGHT, cyan(), blue());
        let registration = |r, tint| filled(r, Paint::Solid { color: Color::BLACK, swatch: Some(REGISTRATION.into()), tint });
        let mut marks = ramp_of(GradientKind::Linear, RIGHT, Color::BLACK, blue());
        gradient_mut(&mut marks.fill).gradient.stops[0].swatch = Some(REGISTRATION.into());
        // Its box meets the left rectangle, and its two parts are 10 pt away from it.
        let mut apart = freeform(Rect::new(60.0, 0.0, 100.0, 40.0));
        apart.path.subpaths.extend(rectangle(Rect::new(0.0, 50.0, 50.0, 80.0)).subpaths);
        let whole = Rect::new(0.0, 0.0, 100.0, 80.0);
        let no_ink = Err(TrapFailure::NoInk);
        for (what, sources, want) in [
            ("a freeform gradient", vec![left.clone(), freeform(RIGHT)], no_ink),
            ("a freeform gradient behind", vec![freeform(RIGHT), left.clone()], no_ink),
            ("a contour gradient", vec![left.clone(), contour], no_ink),
            ("Registration", vec![left.clone(), registration(RIGHT, 1.0)], no_ink),
            ("a gradient with a Registration stop", vec![left.clone(), marks], no_ink),
            ("a freeform gradient and Registration", vec![freeform(LEFT), registration(RIGHT, 1.0)], no_ink),
            ("one freeform gradient that fits each of two objects", vec![freeform(LEFT), freeform(RIGHT)], no_ink),
            ("two tints of Registration", vec![registration(LEFT, 1.0), registration(RIGHT, 0.5)], no_ink),
            ("one tint of Registration", vec![registration(LEFT, 1.0), registration(RIGHT, 1.0)], Ok(0)),
            ("a freeform gradient next to one of two colors", vec![left.clone(), freeform(RIGHT), far], no_ink),
            ("a freeform gradient below a trap", vec![freeform(whole), left.clone(), right], Ok(1)),
            ("a freeform gradient that hides the color", vec![left.clone(), freeform(whole)], Ok(0)),
            ("a freeform gradient apart", vec![left.clone(), apart], Ok(0)),
            ("a freeform gradient alone", vec![freeform(LEFT)], Ok(0)),
        ] {
            let made = try_traps_between(&sources, &o, |_, _| true, |_, _, _| Cover::Opaque).map(|t| t.len());
            assert_eq!(made, want, "{what}");
            assert_eq!(try_traps(&sources, &o).map(|t| t.len()), Some(want.unwrap_or_default()), "{what}: the live effect");
        }
        let unwanted = try_traps_between(&[left, freeform(RIGHT)], &o, |_, _| false, |_, _, _| Cover::Opaque);
        assert_eq!(unwanted.map(|t| t.len()), Ok(0), "a pair that is not wanted");
    }

    fn cyan() -> Color {
        Color::cmyk(0.5, 0.0, 0.0, 0.0)
    }

    fn gray() -> Color {
        Color::cmyk(0.0, 0.0, 0.0, 0.5)
    }

    /// A trap of or into a gradient has no less of an ink than the color it lies on, where it lies, and there
    /// is none where it adds nothing.
    #[test]
    fn a_trap_beside_a_gradient_takes_no_ink_away() {
        let cmyk = Color::cmyk;
        let (green, orange, red) = (cmyk(0.5, 0.0, 1.0, 0.0), cmyk(0.0, 1.0, 0.5, 0.2), cmyk(0.0, 1.0, 1.0, 0.0));
        let one = |c: Color| src(LEFT, c);
        // From magenta at the top of the shared edge to red at its bottom.
        let along = |a, b| {
            let mut s = ramp(a, b);
            gradient_mut(&mut s.fill).geom =
                Some(GradientGeom { start: Point::new(50.0, 0.0), end: Point::new(50.0, 40.0), aspect: 1.0, focal: None });
            s
        };
        let magenta = cmyk(0.0, 1.0, 0.0, 0.0);
        let down = along(magenta, red);
        // Of these two, each has more yellow at one end of the edge.
        let (fading, growing) = (along(yellow(), cmyk(0.0, 0.0, 0.0, 0.0)), along(gray(), cmyk(0.0, 0.0, 1.0, 0.5)));
        // Two plates in the gradient, and a stronger tint of its spot ink beside it.
        let mut gold = ramp(cmyk(0.3, 0.0, 0.1, 0.0), cmyk(0.3, 0.0, 0.1, 0.0));
        for stop in &mut gradient_mut(&mut gold.fill).gradient.stops {
            (stop.swatch, stop.tint, stop.plates) = (Some("Gold".into()), 0.4, Some([0.5, 0.0, 0.0, 0.0]));
        }
        gold.stop_spots.insert("Gold".into(), None);
        // Its tint of 16% in the trap lies over 20% of black.
        let mut on_black = ramp(cmyk(0.2, 0.0, 0.0, 0.3), cmyk(0.2, 0.0, 0.0, 0.3));
        for stop in &mut gradient_mut(&mut on_black.fill).gradient.stops {
            (stop.swatch, stop.tint, stop.plates) = (Some("Black".into()), 0.4, Some([0.5, 0.0, 0.0, 0.5]));
        }
        on_black.stop_spots.insert("Black".into(), None);
        let mut perceptual = ramp(green, green);
        gradient_mut(&mut perceptual.fill).gradient.method = GradientMethod::Perceptual;
        // Its cyan is a dot 0.2 pt wide in the middle of the trap, which no point around the trap shows.
        let mut dot = ramp_of(GradientKind::Radial, RIGHT, cmyk(1.0, 1.0, 0.0, 0.0), magenta);
        let g = gradient_mut(&mut dot.fill);
        g.gradient.stops[1].offset = 0.01;
        g.geom = Some(GradientGeom { start: Point::new(50.12, 20.0), end: Point::new(60.12, 20.0), aspect: 1.0, focal: None });
        let trace = cmyk(0.00005, 0.0, 1.0, 0.0);
        let full_gold =
            TrapSource { fill: Paint::Solid { color: cmyk(0.0, 0.6, 1.0, 0.3), swatch: Some("Gold".into()), tint: 1.0 }, spot: true, ..one(red) };
        let covered = |cover| TrapSource { cover, ..one(orange) };
        let only_cyan = [0.2, 0.0, 0.0, 0.0];
        let whole = [0.2, 1.0, 0.5, 0.2];
        for (what, a, b, want) in [
            ("yellow and a gradient with full yellow", one(yellow()), ramp(red, cmyk(0.0, 0.8, 1.0, 0.0)), vec![]),
            ("yellow and a gradient without yellow", one(yellow()), ramp(magenta, magenta), vec![[0.0, 0.0, 0.4, 0.0]]),
            ("yellow and a gradient with yellow at its far end", one(yellow()), ramp(magenta, red), vec![[0.0, 1.0, 0.4, 0.0], [0.0, 1.0, 1.0, 0.0]]),
            ("yellow and a gradient that turns yellow along the edge", one(yellow()), down, vec![[0.0, 1.0, 0.4, 0.0], [0.0, 1.0, 1.0, 0.0]]),
            ("green and a gradient with a cyan dot in the trap", one(green), dot, vec![[1.0, 1.0, 0.4, 0.0], [0.2, 1.0, 0.4, 0.0]]),
            ("green and a gradient with stops past 100%", one(green), ramp(cmyk(0.0, 1.0, 2.0, 0.0), red), vec![[0.2, 1.0, 1.0, 0.0]; 2]),
            ("RGB red and a dark red gradient", one(Color::rgb(1.0, 0.0, 0.0)), ramp(cmyk(0.0, 1.0, 1.0, 0.5), cmyk(0.0, 1.0, 1.0, 0.5)), vec![]),
            ("a yellow gradient with a trace of cyan and blue", ramp(yellow(), trace), one(blue()), vec![[1.0, 0.6, 0.4, 0.0]; 2]),
            ("a yellow gradient and red", ramp(cmyk(0.0, 0.0, 0.5, 0.0), yellow()), one(red), vec![]),
            ("a green gradient and orange", ramp(green, green), one(orange), vec![whole; 2]),
            ("a green gradient and RGB red", ramp(green, green), one(Color::rgb(1.0, 0.0, 0.0)), vec![only_cyan; 2]),
            ("a Perceptual gradient and orange", perceptual, one(orange), vec![[0.2, 0.0, 0.4, 0.0]; 2]),
            ("RGB green and a magenta gradient", one(Color::rgb(0.0, 1.0, 0.0)), ramp(magenta, magenta), vec![[0.4, 0.0, 0.4, 0.0]]),
            ("a gradient with a spot that prints on the black plate", on_black, one(cmyk(1.0, 0.6, 0.0, 0.1)), vec![[1.0, 0.6, 0.0, 0.328]; 2]),
            ("two gradients", ramp(green, green), ramp(orange, orange), vec![only_cyan; 2]),
            ("two gradients that each have more yellow at one end", fading, growing, vec![]),
            ("an RGB gradient and orange with a raster effect", ramp(Color::rgb(0.0, 1.0, 0.0), yellow()), covered(Cover::Changed), vec![]),
            ("a green gradient and see-through orange", ramp(green, green), covered(Cover::Clear), vec![only_cyan; 2]),
            ("a green gradient and orange with a raster effect", ramp(green, green), covered(Cover::Changed), vec![]),
            ("a gradient with a spot ink and more of that ink", gold, full_gold, vec![only_cyan; 2]),
        ] {
            let paint = trap_between(&a, &b, &TrapOptions::default());
            let got: Vec<[f32; 4]> = match &paint {
                None => vec![],
                Some(Paint::Gradient(g)) => {
                    let linked = g.gradient.stops.iter().filter(|s| s.swatch.is_some() || s.plates.is_some()).count();
                    assert_eq!(linked, 0, "{what}: {paint:?}");
                    g.gradient.stops.iter().map(|s| s.color.to_cmyk()).collect()
                }
                Some(paint) => paint.color().iter().map(Color::to_cmyk).collect(),
            };
            assert_eq!(got.len(), want.len(), "{what}: {paint:?}");
            let same = got.iter().flatten().zip(want.iter().flatten()).filter(|(got, want)| (**got - **want).abs() < 1e-5).count();
            assert_eq!(same, 4 * want.len(), "{what}: {paint:?} is not {want:?}");
        }
    }

    /// The process color of a spot swatch can add an ink where the plate that the swatch prints on adds none.
    #[test]
    fn a_spot_gradient_in_process_inks_adds_those_of_its_color() {
        let mut s = ramp(cyan(), cyan());
        for stop in &mut gradient_mut(&mut s.fill).gradient.stops {
            stop.swatch = Some("Yellow".into());
        }
        s.stop_spots.insert("Yellow".into(), None);
        let red = src(RIGHT, Color::cmyk(0.0, 1.0, 1.0, 0.0));
        assert_eq!(trap_between(&s, &red, &TrapOptions::default()), None);
        let paint = trap_between(&s, &red, &TrapOptions { process: true, ..Default::default() }).unwrap();
        let stops: Vec<Color> = gradient(&paint).gradient.stops.iter().map(|s| s.color).collect();
        assert_eq!(stops, [cyan().tinted(0.4); 2]);
    }

    /// Two gradients are compared only where the trap lies, not in the gap between two of its strips.
    #[test]
    fn a_trap_between_gradients_keeps_its_ink_on_separate_strips() {
        let green = Color::cmyk(0.5, 0.0, 0.5, 0.0);
        let black = Color::cmyk(0.0, 0.0, 0.0, 0.85);
        let mut light = ramp_of(GradientKind::Linear, Rect::new(0.0, 0.0, 50.0, 10.0), green, green);
        light.path.subpaths.extend(rectangle(Rect::new(0.0, 30.0, 50.0, 40.0)).subpaths);
        let mut dark = ramp_of(GradientKind::Linear, RIGHT, black, black);
        let g = gradient_mut(&mut dark.fill);
        g.geom = Some(GradientGeom { start: Point::new(50.0, 0.0), end: Point::new(50.0, 40.0), aspect: 1.0, focal: None });
        // The extra yellow lies between y = 18 and y = 22, well outside both strips.
        for (offset, color) in [(0.45, black), (0.5, Color::cmyk(0.0, 0.0, 1.0, 0.85)), (0.55, black)] {
            g.gradient.stops.insert(g.gradient.stops.len() - 1, GradientStop::new(offset, color));
        }
        let made = traps(&[light, dark], &TrapOptions::default());
        assert_eq!(made.len(), 1);
        assert_eq!((made[0].from, made[0].into, made[0].path.subpaths.len()), (0, 1, 2));
        let stops = &gradient(&made[0].paint).gradient.stops;
        assert_eq!(stops.len(), 2);
        for stop in stops {
            assert_eq!(stop.color.to_cmyk(), [0.2, 0.0, 0.2, 0.0]);
        }
    }

    /// A spot ink of a gradient stays in its trap, over the process inks of the color below.
    #[test]
    fn a_trap_of_a_spot_gradient_keeps_its_ink_and_the_process_inks_below() {
        let mut s = ramp(cyan(), cyan());
        for stop in &mut gradient_mut(&mut s.fill).gradient.stops {
            (stop.swatch, stop.plates) = (Some("Pale".into()), Some([0.0, 0.5, 0.0, 0.0]));
        }
        s.stop_spots.insert("Pale".into(), Some(cyan()));
        let paint = trap_between(&s, &src(RIGHT, Color::cmyk(0.0, 0.8, 0.0, 0.5)), &TrapOptions::default()).unwrap();
        let stops = &gradient(&paint).gradient.stops;
        assert_eq!(stops.len(), 2);
        for stop in stops {
            assert_eq!((stop.swatch.as_deref(), stop.plates), (Some("Pale"), Some([0.0, 0.8, 0.0, 0.5])));
            assert!((stop.tint - 0.4).abs() < 1e-6);
            // Its color shows the cyan look of the ink at its tint under those plates.
            let shown = stop.color.to_cmyk().iter().zip([0.2, 0.8, 0.0, 0.5]).filter(|(got, want)| (**got - want).abs() < 1e-5).count();
            assert_eq!(shown, 4, "{stop:?}");
        }
    }

    /// A rectangle filled with a gradient of `kind` from `a` to `b`, fitted to it on each render.
    fn ramp_of(kind: GradientKind, r: Rect, a: Color, b: Color) -> TrapSource {
        let g = Gradient::new(kind, vec![GradientStop::new(0.0, a), GradientStop::new(1.0, b)]);
        filled(r, Paint::Gradient(Box::new(GradientPaint::new(g))))
    }

    /// The left square of [`abutting`], filled with a linear gradient from `a` at its left to `b` at
    /// the edge the two share.
    fn ramp(a: Color, b: Color) -> TrapSource {
        ramp_of(GradientKind::Linear, LEFT, a, b)
    }

    const LEFT: Rect = Rect::new(0.0, 0.0, 50.0, 40.0);
    const RIGHT: Rect = Rect::new(50.0, 0.0, 100.0, 40.0);

    fn gradient(p: &Paint) -> &GradientPaint {
        match p {
            Paint::Gradient(g) => g,
            p => panic!("{p:?}"),
        }
    }

    fn gradient_mut(p: &mut Paint) -> &mut GradientPaint {
        match p {
            Paint::Gradient(g) => g,
            p => panic!("{p:?}"),
        }
    }

    fn pattern(r: Rect, name: &str) -> TrapSource {
        filled(r, Paint::Pattern { pattern: name.into(), xf: Affine::translate((3.0, 4.0)) })
    }

    #[test]
    fn a_gradient_spreads_at_its_place_in_the_source_with_tinted_stops() {
        let s = vec![ramp(Color::cmyk(0.0, 0.0, 0.4, 0.0), yellow()), src(RIGHT, blue())];
        let t = traps(&s, &TrapOptions { thickness: 3.0, tint: 0.5, ..Default::default() });
        assert_eq!(t.len(), 1);
        assert_eq!((t[0].from, t[0].into), (0, 1));
        let b = t[0].path.bounds().unwrap();
        assert!(near(b.x0, 50.0) && near(b.x1, 53.0), "inside the blue: {b:?}");
        let g = gradient(&t[0].paint);
        assert_eq!(g.geom, Some(gradient(&s[0].fill).resolve(LEFT)), "fitted to the source, not to the trap");
        let y: Vec<f32> = g.gradient.stops.iter().map(|s| s.color.to_cmyk()[2]).collect();
        assert!((y[0] - 0.2).abs() < 1e-4 && (y[1] - 0.5).abs() < 1e-4, "each stop at half its tint: {y:?}");
        assert_eq!(t[0].opacity, 1.0);
    }

    #[test]
    fn the_colors_of_a_gradient_along_the_edge_decide_which_side_spreads() {
        // The same two stops either way round: only the end at the edge can tell the two apart.
        let from = |s: TrapSource, o: &TrapOptions| {
            let t = traps(&[s, src(RIGHT, Color::cmyk(0.0, 0.7, 0.0, 0.0))], o);
            assert_eq!(t.len(), 1);
            t[0].from
        };
        let o = TrapOptions { thickness: 1.0, tint: 1.0, ..Default::default() };
        assert_eq!(from(ramp(blue(), yellow()), &o), 0, "yellow at the edge spreads into the pink");
        assert_eq!(from(ramp(yellow(), blue()), &o), 1, "blue at the edge takes the pink's trap");
        let reverse = TrapOptions { reverse: true, ..o };
        assert_eq!(from(ramp(yellow(), blue()), &reverse), 0);
        let rich = Color::cmyk(0.6, 0.4, 0.2, 1.0);
        assert_eq!(from(ramp(yellow(), rich), &reverse), 1, "a rich black at the edge stays where it is");
        assert_eq!(from(ramp(rich, blue()), &reverse), 0, "one at the far end does not matter");
    }

    #[test]
    fn a_gradient_traps_across_a_gap_wider_than_the_edge_reading() {
        let s = [ramp(blue(), yellow()), src(Rect::new(50.5, 0.0, 100.0, 40.0), blue())];
        let t = traps(&s, &TrapOptions { thickness: 1.0, ..Default::default() });
        assert_eq!(t.iter().map(|t| (t.from, t.into)).collect::<Vec<_>>(), [(0, 1)]);
    }

    #[test]
    fn one_gradient_over_two_objects_makes_no_trap_across_a_gap() {
        // A trap would be painted with the gradient at its place, as the object it lies in is.
        let mut s = [ramp(yellow(), blue()), ramp_of(GradientKind::Linear, Rect::new(50.5, 0.0, 100.0, 40.0), yellow(), blue())];
        assert_eq!(traps(&s, &TrapOptions { thickness: 1.0, ..Default::default() }).len(), 1, "fitted to each object, blue faces yellow");
        for s in &mut s {
            gradient_mut(&mut s.fill).pin(Rect::new(50.0, 0.0, 51.0, 40.0));
        }
        assert!(traps(&s, &TrapOptions { thickness: 1.0, ..Default::default() }).is_empty(), "yellow at one edge, halfway to blue at the other");
    }

    #[test]
    fn a_gradient_that_meets_its_neighbor_at_a_corner_is_compared_to_a_level() {
        // Reversed, since a trap of the paler blue would add no ink.
        let o = TrapOptions { thickness: 1.0, tint: 1.0, reverse: true, ..Default::default() };
        let corner = |cyan: f32| [ramp(yellow(), blue()), src(Rect::new(50.0, 40.0, 100.0, 80.0), Color::cmyk(cyan, 0.6, 0.0, 0.0))];
        assert!(traps(&corner(0.998), &o).is_empty(), "less than a level of 255 from the blue at the corner");
        assert_eq!(traps(&corner(0.9), &o).len(), 1);
    }

    #[test]
    fn fills_with_the_same_colors_along_the_edge_need_no_trap() {
        let o = TrapOptions { thickness: 1.0, ..Default::default() };
        assert!(traps(&[ramp(yellow(), blue()), src(RIGHT, blue())], &o).is_empty(), "the gradient ends in its neighbor's color");
        assert!(traps(&[src(RIGHT, blue()), ramp(yellow(), blue())], &o).is_empty(), "in either order");
        assert!(traps(&[pattern(LEFT, "Dots"), pattern(RIGHT, "Dots")], &o).is_empty(), "one pattern goes on across the edge");
        // The same gradient placed once across both objects goes on across the edge too.
        let mut whole = [ramp(yellow(), blue()), ramp_of(GradientKind::Linear, RIGHT, yellow(), blue())];
        assert_eq!(traps(&whole, &o).len(), 1, "fitted to each object, blue meets yellow");
        for s in &mut whole {
            gradient_mut(&mut s.fill).pin(Rect::new(0.0, 0.0, 100.0, 40.0));
        }
        assert!(traps(&whole, &o).is_empty());
    }

    #[test]
    fn a_pattern_spreads_into_its_neighbor_with_the_same_tiles() {
        let o = TrapOptions { thickness: 2.0, tint: 0.4, ..Default::default() };
        for other in [src(RIGHT, yellow()), src(RIGHT, blue()), ramp_of(GradientKind::Linear, RIGHT, yellow(), blue())] {
            let s = [other, pattern(LEFT, "Dots")];
            let t = traps(&s, &o);
            assert_eq!(t.iter().map(|t| (t.from, t.into)).collect::<Vec<_>>(), [(1, 0)]);
            assert_eq!(t[0].paint, s[1].fill);
            let n = trap_node(NodeId(7), t[0].clone());
            assert!(n.appearance.fill().is_some_and(|f| f.overprint && f.opacity == 0.4), "Tint Reduction is the fill's opacity");
        }
        assert!(traps(&[pattern(LEFT, "Dots"), src(RIGHT, blue())], &TrapOptions { tint: 0.0, ..o }).is_empty(), "nothing at 0%");
        let reverse = TrapOptions { reverse: true, ..o };
        let t = traps(&[pattern(LEFT, "Dots"), src(RIGHT, blue())], &reverse);
        assert_eq!((t[0].from, t[0].opacity), (1, 1.0), "the blue spreads into the pattern");
        let t = traps(&[pattern(LEFT, "Dots"), src(RIGHT, Color::cmyk(0.6, 0.4, 0.2, 1.0))], &reverse);
        assert_eq!(t[0].from, 0, "but not a rich black");
        let two = [pattern(LEFT, "Dots"), pattern(RIGHT, "Lines")];
        assert_eq!(traps(&two, &o)[0].from, 1, "the front one of two patterns spreads");
        assert_eq!(traps(&two, &reverse)[0].from, 0);
    }

    /// Of two patterns that overlap, the one raised over the whole overlap is in front and spreads past its
    /// own far edge. One raised in only a part of the overlap leaves the later one in the stack to spread.
    #[test]
    fn a_raised_pattern_spreads_into_the_one_it_passes_over() {
        let two = [pattern(Rect::new(0.0, 0.0, 60.0, 40.0), "Dots"), pattern(Rect::new(40.0, 0.0, 100.0, 40.0), "Lines")];
        let o = TrapOptions { thickness: 2.0, tint: 0.4, ..Default::default() };
        let raised_to = |bottom: f64, o: &TrapOptions| {
            let area = rectangle(Rect::new(30.0, -10.0, 70.0, bottom));
            let raised = vec![po::Raised { part: 0, area, rule: FillRule::NonZero }];
            let made = try_woven_traps(&two, &|_| vec![po::Weave { parts: vec![0..1, 1..2], raised: raised.clone() }], o).unwrap();
            assert_eq!(made.len(), 1);
            (made[0].from, made[0].into, made[0].path.bounds().unwrap())
        };
        let (from, into, b) = raised_to(50.0, &o);
        assert_eq!((from, into), (0, 1));
        assert!(near(b.x0, 60.0) && near(b.x1, 62.0), "past the far edge of the raised one: {b:?}");
        let (from, into, _) = raised_to(50.0, &TrapOptions { reverse: true, ..o });
        assert_eq!((from, into), (1, 0));
        let (from, into, _) = raised_to(20.0, &o);
        assert_eq!((from, into), (1, 0), "raised in the upper half");
    }

    #[test]
    fn swatch_links_of_gradient_stops_are_tinted_or_turned_to_process() {
        let mut s = [ramp(blue(), yellow()), src(RIGHT, gray())];
        s[0].stop_spots.insert("Spot".into(), Some(blue()));
        let g = gradient_mut(&mut s[0].fill);
        g.swatch = Some("Sunrise".into());
        let stop = &mut g.gradient.stops[1];
        (stop.swatch, stop.tint, stop.plates) = (Some("Spot".into()), 0.8, Some([0.2, 0.0, 0.0, 0.0]));
        let paint = |o: TrapOptions| traps(&s, &o)[0].paint.clone();
        let half = paint(TrapOptions { tint: 0.5, ..Default::default() });
        let stop = &gradient(&half).gradient.stops[1];
        assert_eq!(stop.swatch.as_deref(), Some("Spot"));
        assert!((stop.tint - 0.4).abs() < 1e-6 && stop.plates.is_some_and(|p| (p[0] - 0.1).abs() < 1e-6), "{stop:?}");
        assert_eq!(gradient(&half).swatch, None, "no longer the swatch's gradient");
        let process = paint(TrapOptions { tint: 1.0, process: true, ..Default::default() });
        let stop = &gradient(&process).gradient.stops[1];
        assert_eq!((stop.swatch.as_deref(), stop.tint, stop.plates), (None, 1.0, None));
        assert!(matches!(stop.color, Color::Cmyk { .. }));
        assert_eq!(gradient(&process).swatch, None);
        let full = paint(TrapOptions { tint: 1.0, ..Default::default() });
        assert_eq!(gradient(&full).swatch.as_deref(), Some("Sunrise"), "unchanged, it stays linked");
    }

    #[test]
    fn a_repeating_gradient_goes_on_with_its_last_color() {
        // A run ends at the edge: the only one, the last of three, the second past the vector's start,
        // and the first of two.
        for (repeats, end) in [(1, 50.0), (3, 50.0), (1, 25.0), (2, 100.0)] {
            let mut s = [ramp(blue(), yellow()), src(RIGHT, gray())];
            let g = gradient_mut(&mut s[0].fill);
            (g.gradient.spread, g.gradient.repeats) = (GradientSpread::Repeat, repeats);
            g.geom = Some(GradientGeom { start: Point::new(0.0, 20.0), end: Point::new(end, 20.0), aspect: 1.0, focal: None });
            let t = traps(&s, &TrapOptions { thickness: 1.0, tint: 1.0, ..Default::default() });
            assert_eq!(t.iter().map(|t| (t.from, t.into)).collect::<Vec<_>>(), [(0, 1)], "{repeats} runs to {end}");
            // Next to the edge it is the same gradient; past the edge it does not start over.
            let at = [Point::new(40.0, 20.0), Point::new(45.0, 20.0), Point::new(50.5, 20.0)];
            let got = gradient(&t[0].paint).colors_at(LEFT, &at).unwrap();
            let want = gradient(&s[0].fill).colors_at(LEFT, &at[..2]).unwrap();
            for (got, want) in got.iter().zip([want[0].0, want[1].0, yellow()]) {
                let same = got.0.to_cmyk().iter().zip(want.to_cmyk()).all(|(g, w)| (g - w).abs() < 1e-3);
                assert!(same, "{repeats} runs to {end}: {got:?} is not {want:?}");
            }
        }
        // Half a run past the end of fifty, the color there is the one in the middle of a run.
        let mut s = [ramp(blue(), yellow()), src(RIGHT, blue())];
        let g = gradient_mut(&mut s[0].fill);
        (g.gradient.spread, g.gradient.repeats) = (GradientSpread::Repeat, 50);
        g.geom = Some(GradientGeom { start: Point::new(-50.5, 20.0), end: Point::new(49.0, 20.0), aspect: 1.0, focal: None });
        let held = held(&s[0].fill, &s[0].path, &[Point::new(50.0, 20.0)]).unwrap();
        let shown = colors_at(&held, &[Point::new(50.0, 20.0)]).unwrap()[0].0.to_cmyk();
        assert!((shown[2] - 0.5).abs() < 0.01, "{shown:?}");
    }

    #[test]
    fn a_repeating_radial_gradient_goes_on_past_a_round_edge() {
        let mut disc = ramp_of(GradientKind::Radial, Rect::new(30.0, 30.0, 70.0, 70.0), blue(), yellow());
        disc.path = craft_geom::shapes::ellipse(Rect::new(30.0, 30.0, 70.0, 70.0));
        let (center, rim) = (Point::new(50.0, 50.0), Point::new(70.0, 50.0));
        let g = gradient_mut(&mut disc.fill);
        g.gradient.spread = GradientSpread::Repeat;
        g.geom = Some(GradientGeom { start: center, end: rim, aspect: 1.0, focal: None });
        let s = [src(Rect::new(0.0, 0.0, 100.0, 100.0), gray()), disc];
        let t = traps(&s, &TrapOptions { thickness: 1.0, tint: 1.0, ..Default::default() });
        assert_eq!(t.iter().map(|t| (t.from, t.into)).collect::<Vec<_>>(), [(1, 0)], "the yellow rim spreads");
        let past = gradient(&t[0].paint).colors_at(LEFT, &[Point::new(70.5, 50.0)]).unwrap();
        assert_eq!(past[0].0, yellow(), "and does not start over at the blue");
    }

    #[test]
    fn an_off_center_radial_gradient_goes_on_past_the_edge_of_its_first_ring() {
        // Off center toward the right, the first of two rings runs from (35, 30) to (75, 70).
        let ring = Rect::new(35.0, 30.0, 75.0, 70.0);
        let mut disc = ramp_of(GradientKind::Radial, ring, blue(), yellow());
        disc.path = craft_geom::shapes::ellipse(ring);
        let g = gradient_mut(&mut disc.fill);
        (g.gradient.spread, g.gradient.repeats) = (GradientSpread::Repeat, 2);
        let geom = GradientGeom { start: Point::new(50.0, 50.0), end: Point::new(90.0, 50.0), aspect: 1.0, focal: Some(Point::new(60.0, 50.0)) };
        g.geom = Some(geom);
        let s = [src(Rect::new(0.0, 0.0, 100.0, 100.0), gray()), disc];
        let t = traps(&s, &TrapOptions { thickness: 1.0, tint: 1.0, ..Default::default() });
        assert_eq!(t.iter().map(|t| (t.from, t.into)).collect::<Vec<_>>(), [(1, 0)], "the yellow rim spreads");
        let made = gradient(&t[0].paint);
        assert_eq!(made.colors_at(LEFT, &[Point::new(75.5, 50.0)]).unwrap()[0].0, yellow(), "past the rim");
        let inner = [Point::new(70.0, 50.0), Point::new(55.0, 60.0)];
        let (got, want) = (made.colors_at(LEFT, &inner).unwrap(), gradient(&s[1].fill).colors_at(LEFT, &inner).unwrap());
        assert_eq!(got.len(), 2);
        for ((got, _), (want, _)) in got.iter().zip(&want) {
            assert!(got.to_cmyk().iter().zip(want.to_cmyk()).all(|(g, w)| (g - w).abs() < 1e-3), "{got:?} is not {want:?}");
        }
    }

    #[test]
    fn a_seam_is_read_on_the_side_of_the_part_that_touches_the_neighbor() {
        // A run ends at the edge of the left part. The right one puts the middle of the object past it.
        let mut s = [ramp(blue(), yellow()), src(Rect::new(50.0, 0.0, 80.0, 40.0), cyan())];
        gradient_mut(&mut s[0].fill).pin(LEFT);
        gradient_mut(&mut s[0].fill).gradient.spread = GradientSpread::Repeat;
        s[0].path.subpaths.extend(rectangle(Rect::new(90.0, 0.0, 200.0, 40.0)).subpaths);
        let t = traps(&s, &TrapOptions { thickness: 1.0, ..Default::default() });
        assert_eq!(t.iter().map(|t| (t.from, t.into)).collect::<Vec<_>>(), [(0, 1)], "the yellow end spreads into the cyan");
    }

    #[test]
    fn a_long_repeating_gradient_is_not_written_out_past_the_stop_limit() {
        let along = [Point::new(0.0, 0.0), Point::new(50.0, 0.0)];
        let stops = |count: u16| {
            let mut fill = ramp(blue(), yellow()).fill;
            let g = gradient_mut(&mut fill);
            g.pin(LEFT);
            (g.gradient.spread, g.gradient.repeats) = (GradientSpread::Repeat, 100);
            g.gradient.stops = (0..count).map(|k| GradientStop::new(f32::from(k) / f32::from(count - 1), blue())).collect();
            held(&fill, &rectangle(LEFT), &along).map(|held| gradient(&held).gradient.stops.len())
        };
        assert_eq!((stops(2), stops(2000)), (Ok(200), Err(TrapFailure::TooManyStops)));
    }

    #[test]
    fn a_gradient_past_the_stop_limit_still_takes_the_trap_of_a_pattern() {
        // Its only run ends at the edge.
        let mut long = ramp_of(GradientKind::Linear, RIGHT, blue(), blue());
        let g = gradient_mut(&mut long.fill);
        g.geom = Some(GradientGeom { start: Point::new(100.0, 20.0), end: Point::new(50.0, 20.0), aspect: 1.0, focal: None });
        g.gradient.spread = GradientSpread::Repeat;
        g.gradient.stops = (0..20_000_u16).map(|k| GradientStop::new(f32::from(k) / 19_999.0, blue())).collect();
        let pieces = |left: TrapSource, o: TrapOptions| try_traps_between(&[left, long.clone()], &o, |_, _| true, |_, _, _| Cover::Opaque);
        let made = pieces(pattern(LEFT, "Dots"), TrapOptions::default()).map(|t| t.iter().map(|t| (t.from, t.into)).collect::<Vec<_>>());
        assert_eq!(made, Ok(vec![(0, 1)]));
        let dark = src(LEFT, Color::cmyk(0.6, 0.4, 0.2, 1.0));
        assert_eq!(pieces(dark.clone(), TrapOptions::default()).err(), Some(TrapFailure::TooManyStops), "it would have to spread itself");
        let no_tint = TrapOptions { tint: 0.0, ..Default::default() };
        assert_eq!(pieces(dark, no_tint).err(), Some(TrapFailure::NoInk), "at 0% it has nothing to spread");
    }

    #[test]
    fn an_edge_near_the_middle_of_the_rings_lies_on_the_first() {
        // The rim of the small disc is less than a hundredth of the first ring from its middle.
        let disc = craft_geom::shapes::ellipse(Rect::new(49.9, 19.9, 50.1, 20.1));
        let mut fill = ramp_of(GradientKind::Radial, LEFT, blue(), yellow()).fill;
        let g = gradient_mut(&mut fill);
        g.geom = Some(GradientGeom { start: Point::new(50.0, 20.0), end: Point::new(150.0, 20.0), aspect: 1.0, focal: None });
        g.gradient.spread = GradientSpread::Repeat;
        let rim = [Point::new(50.1, 20.0), Point::new(49.9, 20.0)];
        let held = held(&fill, &disc, &rim).unwrap();
        let shown = colors_at(&held, &rim).unwrap()[0].0.to_cmyk();
        assert!(shown.iter().zip(blue().to_cmyk()).all(|(s, b)| (s - b).abs() < 0.01), "{shown:?}");
    }

    #[test]
    fn a_strip_thinner_than_the_seam_step_shows_the_run_it_lies_on() {
        let geom = GradientGeom { start: Point::new(0.0, 20.0), end: Point::new(50.0, 20.0), aspect: 1.0, focal: None };
        let edge = [Point::new(50.0, 10.0), Point::new(50.0, 30.0)];
        let ends = |x0: f64, x1: f64| ends_at_seam(&geom, GradientKind::Linear, &rectangle(Rect::new(x0, 0.0, x1, 40.0)), &edge);
        assert!(ends(49.97, 50.0), "before the seam");
        assert!(!ends(50.0, 50.03), "past the seam");
        let mut parts = rectangle(Rect::new(49.97, 0.0, 50.0, 40.0));
        parts.subpaths.extend(rectangle(Rect::new(50.035, 0.0, 50.07, 40.0)).subpaths);
        assert!(ends_at_seam(&geom, GradientKind::Linear, &parts, &edge), "a part near the edge does not touch it");
    }

    #[test]
    fn only_the_rings_at_the_edge_of_a_long_radial_gradient_are_written_out() {
        // The edge is the end of the last of fifty rings, which has 1,000 stops.
        let mut fill = ramp_of(GradientKind::Radial, LEFT, blue(), yellow()).fill;
        let g = gradient_mut(&mut fill);
        g.geom = Some(GradientGeom { start: Point::new(0.0, 20.0), end: Point::new(50.0, 20.0), aspect: 1.0, focal: None });
        (g.gradient.spread, g.gradient.repeats) = (GradientSpread::Repeat, 50);
        let color = |k: u16| if k < 999 { blue() } else { yellow() };
        g.gradient.stops = (0..1000).map(|k| GradientStop::new(f32::from(k) / 999.0, color(k))).collect();
        let edge = [Point::new(50.0, 20.0)];
        let held = held(&fill, &rectangle(LEFT), &edge).unwrap();
        assert_eq!(gradient(&held).gradient.stops.len(), 1000);
        assert_eq!(colors_at(&held, &edge).unwrap()[0].0, yellow(), "the last color of the last ring");
        gradient_mut(&mut fill).geom = Some(GradientGeom { start: Point::new(0.0, 20.0), end: Point::new(0.001, 20.0), aspect: 1.0, focal: None });
        assert_eq!(super::held(&fill, &rectangle(LEFT), &edge), Err(TrapFailure::TooManyStops), "too far out");
    }

    #[test]
    fn a_gradient_with_no_run_that_ends_at_the_edge_goes_on_repeating() {
        // The edge at x = 50 lies in the middle of a run, and a quarter point past the end of one.
        for (start, end) in [(49.5, 50.5), (-0.25, 49.75)] {
            let mut fill = ramp(blue(), yellow()).fill;
            let g = gradient_mut(&mut fill);
            g.geom = Some(GradientGeom { start: Point::new(start, 20.0), end: Point::new(end, 20.0), aspect: 1.0, focal: None });
            g.gradient.spread = GradientSpread::Repeat;
            assert_eq!(held(&fill, &rectangle(LEFT), &[Point::new(50.0, 20.0)]), Ok(fill), "a run from {start} to {end}");
        }
    }

    #[test]
    fn a_corner_across_a_gap_traps_in_either_stacking_order() {
        // The corner at (50, 40) is 1.2 pt from the disc: a trap 1 pt wide reaches across from the
        // corner, but not from the disc.
        let middle = 11.2 / std::f64::consts::SQRT_2;
        let around = Rect::new(40.0 + middle, 30.0 + middle, 60.0 + middle, 50.0 + middle);
        let mut disc = ramp_of(GradientKind::Linear, around, blue(), Color::cmyk(1.0, 0.8, 0.0, 0.2));
        disc.path = craft_geom::shapes::ellipse(around);
        let square = src(LEFT, yellow());
        let o = TrapOptions { thickness: 1.0, ..Default::default() };
        let made = |s: &[TrapSource]| traps(s, &o).iter().map(|t| (t.from, t.into)).collect::<Vec<_>>();
        assert_eq!(made(&[square.clone(), disc.clone()]), [(0, 1)]);
        assert_eq!(made(&[disc, square]), [(1, 0)]);
    }

    #[test]
    fn gradients_with_other_process_inks_beside_one_spot_ink_trap() {
        // Both show one color at the edge, from the same tint of one spot ink.
        let spot = |r: Rect, plates: [f32; 4]| {
            let mut s = ramp_of(GradientKind::Linear, r, blue(), blue());
            for stop in &mut gradient_mut(&mut s.fill).gradient.stops {
                (stop.swatch, stop.plates) = (Some("Spot".into()), Some(plates));
            }
            s.stop_spots.insert("Spot".into(), Some(blue()));
            s
        };
        let made = |plates| traps(&[spot(LEFT, [0.2, 0.0, 0.0, 0.0]), spot(RIGHT, plates)], &TrapOptions::default()).len();
        assert_eq!(made([0.2, 0.0, 0.0, 0.0]), 0, "the same inks need no trap");
        assert_eq!(made([0.0, 0.4, 0.0, 0.0]), 1);
    }

    #[test]
    fn an_edge_that_only_reaches_a_seam_keeps_the_runs_on_both_sides() {
        let mut fill = ramp_of(GradientKind::Radial, LEFT, blue(), yellow()).fill;
        let g = gradient_mut(&mut fill);
        g.geom = Some(GradientGeom { start: Point::new(0.0, 20.0), end: Point::new(20.0, 20.0), aspect: 1.0, focal: None });
        g.gradient.spread = GradientSpread::Repeat;
        // From just before the end of the first ring into the second.
        let edge = [Point::new(19.99, 20.0), Point::new(24.0, 20.0)];
        let held = held(&fill, &rectangle(LEFT), &edge).unwrap();
        assert_eq!(gradient(&held).gradient.stops.len(), 4);
        let near = colors_at(&held, &edge).unwrap()[0].0.to_cmyk();
        assert!(near.iter().zip(yellow().to_cmyk()).all(|(n, y)| (n - y).abs() < 0.02), "{near:?}");
    }

    #[test]
    fn an_edge_is_sampled_evenly_whatever_the_speed_of_its_curves() {
        // The curve starts slowly: at half its parameter it is a quarter of the way along.
        let mut band = craft_geom::BezPath::new();
        band.move_to((0.0, 0.0));
        band.curve_to((10.0, 0.0), (20.0, 0.0), (100.0, 0.0));
        band.close_path();
        let points = around(&PathData::from_bezpath(&band));
        assert_eq!(points.len(), EDGE_SAMPLES);
        let step = 200.0 / EDGE_SAMPLES as f64;
        for (k, p) in points.iter().take(EDGE_SAMPLES / 2).enumerate() {
            assert!((p.x - step * (k as f64 + 0.5)).abs() < 0.02, "sample {k} at {p:?}");
        }
    }

    #[test]
    fn an_uneven_gap_is_read_along_its_whole_length() {
        // The gradient runs along the edge from yellow at the top to blue. The cyan touches it at the
        // top only and draws half a point away toward the bottom.
        let mut s = [src(LEFT, cyan()), ramp_of(GradientKind::Linear, RIGHT, yellow(), blue())];
        gradient_mut(&mut s[1].fill).geom =
            Some(GradientGeom { start: Point::new(50.0, 0.0), end: Point::new(50.0, 10.0), aspect: 1.0, focal: None });
        s[0].path.subpaths[0].anchors.iter_mut().filter(|a| a.p == Point::new(50.0, 40.0)).for_each(|a| a.p.x = 49.5);
        let t = traps(&s, &TrapOptions { thickness: 1.0, ..Default::default() });
        assert_eq!(t.iter().map(|t| (t.from, t.into)).collect::<Vec<_>>(), [(0, 1)], "most of the edge is blue, so the cyan spreads");
    }

    #[test]
    fn a_gradient_faded_out_at_the_edge_makes_no_trap() {
        let count = |opacity: f32| {
            let mut s = [ramp(yellow(), yellow()), src(RIGHT, blue())];
            gradient_mut(&mut s[0].fill).gradient.stops[1].opacity = opacity;
            traps(&s, &TrapOptions::default()).len()
        };
        assert_eq!((count(0.5), count(0.0)), (1, 0));
    }

    #[test]
    fn a_rich_black_that_has_faded_out_does_not_stop_reverse_traps() {
        // Down the edge the gradient is blue, and turns to a rich black at the bottom, where it has
        // the given opacity.
        let from = |opacity: f32| {
            let mut s = [src(LEFT, yellow()), ramp_of(GradientKind::Linear, RIGHT, blue(), blue())];
            let g = gradient_mut(&mut s[1].fill);
            g.geom = Some(GradientGeom { start: Point::new(50.0, 0.0), end: Point::new(50.0, 36.0), aspect: 1.0, focal: None });
            let end = |offset, color| GradientStop { opacity, ..GradientStop::new(offset, color) };
            g.gradient.stops[1].offset = 0.8;
            g.gradient.stops.extend([end(0.9, blue()), end(1.0, Color::cmyk(0.6, 0.4, 0.2, 1.0))]);
            traps(&s, &TrapOptions { reverse: true, ..Default::default() })[0].from
        };
        assert_eq!((from(1.0), from(0.0)), (0, 1));
    }

    #[test]
    fn an_rgb_gradient_that_ends_in_black_needs_no_trap_with_black() {
        let mut s = [ramp(Color::rgb(1.0, 0.0, 0.0), Color::BLACK), src(RIGHT, Color::BLACK)];
        // Its end lies a hair past the edge, where its color is black but for a trace of red.
        gradient_mut(&mut s[0].fill).geom =
            Some(GradientGeom { start: Point::new(0.0, 20.0), end: Point::new(50.01, 20.0), aspect: 1.0, focal: None });
        assert!(traps(&s, &TrapOptions::default()).is_empty());
    }

    #[test]
    fn a_swatch_shared_at_the_edge_needs_no_trap_whatever_the_far_stops_are() {
        let spot = |s: &mut GradientStop| (s.color, s.swatch) = (blue(), Some("Spot".into()));
        let mut s = [ramp(yellow(), blue()), src(RIGHT, blue())];
        assert!(traps(&s, &TrapOptions::default()).is_empty());
        spot(&mut gradient_mut(&mut s[0].fill).gradient.stops[1]);
        s[0].stop_spots.insert("Spot".into(), Some(blue()));
        assert_eq!(traps(&s, &TrapOptions::default()).len(), 1, "the spot ink meets process blue");
        s[1].fill = Paint::Solid { color: blue(), swatch: Some("Spot".into()), tint: 1.0 };
        assert!(traps(&s, &TrapOptions::default()).is_empty(), "the spot ink meets itself");
    }

    #[test]
    fn the_edge_is_read_next_to_the_neighbor_at_any_size_gap_and_precision() {
        // 10 pt wide, the ramp changes fast enough to tell the edge from a tenth of a point inside.
        let narrow = |a, b| ramp_of(GradientKind::Linear, Rect::new(50.0, 0.0, 60.0, 40.0), a, b);
        assert!(traps(&[src(LEFT, blue()), narrow(blue(), yellow())], &TrapOptions::default()).is_empty());
        // Across a gap and with a trap as wide as the ramp, its near end still decides.
        let apart = src(Rect::new(0.0, 0.0, 49.5, 40.0), cyan());
        let t = traps(&[apart, narrow(yellow(), blue())], &TrapOptions { thickness: 20.0, ..Default::default() });
        assert_eq!(t.iter().map(|t| (t.from, t.into)).collect::<Vec<_>>(), [(1, 0)]);
        // A trap thinner than the default precision, cut at a finer one, is made as for a solid.
        let below = Rect::new(0.0, 40.0, 50.0, 80.0);
        let o = TrapOptions { height_width: 0.02, precision: 0.001, ..Default::default() };
        assert_eq!(traps(&[src(LEFT, yellow()), src(below, blue())], &o).len(), 1);
        assert_eq!(traps(&[ramp(yellow(), yellow()), src(below, blue())], &o).len(), 1);
    }

    #[test]
    fn gradients_that_cannot_go_on_past_their_object_make_no_trap() {
        let o = TrapOptions::default();
        let with = |change: &dyn Fn(&mut Gradient)| {
            let mut s = [ramp(blue(), yellow()), src(RIGHT, blue())];
            change(&mut gradient_mut(&mut s[0].fill).gradient);
            (can_trap(&s[0].fill), traps(&s, &o).len())
        };
        assert_eq!(with(&|_| {}), (true, 1));
        assert_eq!(with(&|g| g.kind = GradientKind::Contour), (false, 0));
        assert_eq!(with(&|g| g.kind = GradientKind::Freeform), (false, 0));
        assert_eq!(with(&|g| g.stops[0].swatch = Some(REGISTRATION.into())), (false, 0));
        assert_eq!(with(&|g| g.stops.iter_mut().for_each(|s| s.opacity = 0.0)), (false, 0));
        assert_eq!(with(&|g| g.stops.clear()), (false, 0));
        assert!(!can_trap(&Paint::None));
    }

    #[test]
    fn options_are_bounded_and_bad_numbers_take_defaults() {
        let o = TrapOptions::from_params(&json!({"thickness": 1e300, "heightWidth": -5, "tintReduction": 400, "precision": "x"}));
        assert_eq!(o.thickness, po::TRAP_MAX_WIDTH);
        assert_eq!(o.height_width, po::TRAP_HEIGHT_WIDTH_RANGE.0);
        assert_eq!(o.tint, 1.0);
        assert_eq!(o.precision, po::DEFAULT_PRECISION);
        let o = TrapOptions::from_params(&json!({"thickness": "NaN"}));
        assert_eq!(o.thickness, TrapOptions::default().thickness);
        // The widest trap still stays inside the darker shape.
        let t = traps(&abutting(), &TrapOptions { thickness: f64::NAN, ..Default::default() });
        assert!(t.is_empty(), "a NaN thickness traps nothing");
        let t = traps(&abutting(), &TrapOptions { thickness: po::TRAP_MAX_WIDTH, ..Default::default() });
        let b = t[0].path.bounds().unwrap();
        assert!(near(b.x0, 50.0) && near(b.x1, 100.0), "{b:?}");
    }

    #[test]
    fn nan_coordinates_are_left_out() {
        let mut s = abutting();
        s[1].path.subpaths[0].anchors[0].p.x = f64::NAN;
        assert!(traps(&s, &TrapOptions::default()).is_empty());
    }

    /// 2,000 separated 10 pt squares in alternating colours on a 20 pt grid, then a yellow square
    /// abutting the first (blue) one's right edge.
    fn many_apart_and_one_abutting() -> Vec<TrapSource> {
        let mut s: Vec<TrapSource> = (0..2000)
            .map(|k| {
                let (x, y) = (f64::from(k % 50) * 20.0, f64::from(k / 50) * 20.0);
                src(Rect::new(x, y, x + 10.0, y + 10.0), if (k + k / 50) % 2 == 0 { blue() } else { yellow() })
            })
            .collect();
        s.push(src(Rect::new(10.0, 0.0, 15.0, 10.0), yellow()));
        s
    }

    #[test]
    fn only_shapes_within_reach_are_paired() {
        let s = many_apart_and_one_abutting();
        let rects: Vec<Option<Rect>> = s.iter().map(|t| t.path.bounds()).collect();
        assert_eq!(near_pairs(&rects, 1.0, 1.0), Some(vec![(0, 2000)]), "the squares 10 pt apart are never paired");
        // Reaching 10 pt, neighbours in a row pair, in ascending order; left-out rects never do.
        let row: Vec<Option<Rect>> = [3, 1, 0, 2].iter().map(|&k| s[k].path.bounds()).chain([None]).collect();
        assert_eq!(near_pairs(&row, 10.0, 10.0), Some(vec![(0, 3), (1, 2), (1, 3)]));
        // Past the allowance the pair list stops growing instead of being built.
        let packed = vec![Some(Rect::new(0.0, 0.0, 1.0, 1.0)); 1500];
        assert_eq!(near_pairs(&packed, 1.0, 1.0), None);
        let t = traps(&s, &TrapOptions { thickness: 1.0, ..Default::default() });
        assert_eq!(t.len(), 1, "only the abutting pair traps");
        assert_eq!((t[0].from, t[0].into), (2000, 0));
        let b = t[0].path.bounds().unwrap();
        assert!(near(b.x0, 9.0) && near(b.x1, 10.0) && near(b.y0, 0.0) && near(b.y1, 10.0), "{b:?}");
    }

    #[test]
    fn pairing_by_bounds_keeps_every_trap_in_order() {
        // Shapes abutting across x and y, overlapping, and half a point apart (within a 1 pt trap),
        // none of them hiding another's edges: the traps are those of each pair alone.
        let s = vec![
            src(Rect::new(0.0, 0.0, 100.0, 100.0), blue()),
            src(Rect::new(40.0, 40.0, 60.0, 60.0), yellow()),
            src(Rect::new(100.0, 0.0, 120.0, 50.0), yellow()),
            src(Rect::new(0.0, 100.5, 50.0, 120.0), yellow()),
            src(Rect::new(55.0, 100.0, 80.0, 130.0), Color::cmyk(0.0, 1.0, 0.2, 0.0)),
        ];
        let o = TrapOptions { thickness: 1.0, ..Default::default() };
        let got: Vec<(usize, usize)> = traps(&s, &o).iter().map(|t| (t.from, t.into)).collect();
        let mut want = vec![];
        for i in 0..s.len() {
            for j in i + 1..s.len() {
                if let Some(t) = traps(&[s[i].clone(), s[j].clone()], &o).first() {
                    want.push(if t.from == 0 { (i, j) } else { (j, i) });
                }
            }
        }
        assert_eq!(want.len(), 4, "{want:?}");
        assert_eq!(got, want);
    }
}
